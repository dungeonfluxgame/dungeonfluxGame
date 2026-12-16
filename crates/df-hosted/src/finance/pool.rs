//! Bounded finance connection pool, lazy dialing, reconnect cooldown, and shared state.

use std::{
    ops::{Deref, DerefMut},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use df_persistence::account_store::PostgresAccountStore;
use df_portal::app_api::ports::{PortError, PortResult};
use df_types::AccountId;

use super::backend;

/// Opening a replacement finance connection, settings included, gives up after this long.
const RECONNECT_DEADLINE: std::time::Duration = std::time::Duration::from_secs(10);
/// After a failed opening, callers are refused at once for this long.
const RECONNECT_COOLDOWN: std::time::Duration = std::time::Duration::from_secs(2);

/// Opens a fresh finance database connection.
pub(crate) type Reconnect = Arc<
    dyn Fn() -> std::pin::Pin<
            Box<
                dyn std::future::Future<
                        Output = Result<
                            crate::database::Connection,
                            crate::database::DatabaseError,
                        >,
                    > + Send,
            >,
        > + Send
        + Sync,
>;

#[derive(Clone)]
pub(crate) struct Finance {
    pub(super) inner: Arc<Inner>,
}

struct FinanceSlot {
    service: Option<backend::Service>,
    /// The reader task of the finance connection; replaced with it when it is rebuilt.
    driver: Option<crate::database::Driver>,
}

pub(super) struct FinanceGuard<'a>(tokio::sync::MutexGuard<'a, FinanceSlot>);

impl Deref for FinanceGuard<'_> {
    type Target = backend::Service;

    fn deref(&self) -> &Self::Target {
        self.0
            .service
            .as_ref()
            .expect("finance guard always holds a service")
    }
}

impl DerefMut for FinanceGuard<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.0
            .service
            .as_mut()
            .expect("finance guard always holds a service")
    }
}

pub(super) struct Inner {
    slots: Vec<tokio::sync::Mutex<FinanceSlot>>,
    slot_open: Vec<AtomicBool>,
    next: AtomicUsize,
    /// Opens a new finance connection when a slot is empty or its connection has closed.
    reconnect: Option<Reconnect>,
    /// Held while a replacement connection is being opened: one opener at a time.
    reconnecting: tokio::sync::Mutex<()>,
    /// When the last attempt to open a replacement failed.
    reconnect_failed_at: std::sync::Mutex<Option<std::time::Instant>>,
    pub(super) accounts: PostgresAccountStore,
    /// The campaign owner, for the campaign names and table paces the credit pages show. Set once
    /// at composition ([`Finance::connect_campaigns`]).
    pub(super) campaigns: std::sync::OnceLock<std::sync::Weak<crate::campaigns::Campaigns>>,
    /// Where the next worker pass continues (the last account of a full batch).
    pub(super) trial_cursor: std::sync::Mutex<Option<AccountId>>,
}

impl Finance {
    /// The ledger adapter over one finance connection and the account store. Without
    /// [`Self::with_reconnect`] or [`Self::with_pool`] a closed connection stays closed and every
    /// ledger call fails `Unavailable`. The trial key comes from the account store
    /// (`with_email_grant_key`).
    pub(crate) fn new(
        connection: crate::database::Connection,
        accounts: PostgresAccountStore,
    ) -> PortResult<Self> {
        Ok(Self {
            inner: Arc::new(Inner {
                slots: vec![tokio::sync::Mutex::new(FinanceSlot {
                    service: Some(backend::create(connection.client)?),
                    driver: Some(connection.driver),
                })],
                slot_open: vec![AtomicBool::new(true)],
                next: AtomicUsize::new(0),
                reconnect: None,
                reconnecting: tokio::sync::Mutex::new(()),
                reconnect_failed_at: std::sync::Mutex::new(None),
                accounts,
                campaigns: std::sync::OnceLock::new(),
                trial_cursor: std::sync::Mutex::default(),
            }),
        })
    }

    /// Gives the adapter the campaign owner it reads campaign names and table paces from, and
    /// changes paces through. Called once at composition; a second call changes nothing.
    pub(crate) fn connect_campaigns(&self, campaigns: &Arc<crate::campaigns::Campaigns>) {
        let _ = self.inner.campaigns.set(Arc::downgrade(campaigns));
    }

    /// Lets the adapter open a new finance connection when the current one has closed (see
    /// [`Self::ensure_connected`]). Call it before the adapter is cloned.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn with_reconnect(mut self, reconnect: Reconnect) -> Self {
        if let Some(inner) = Arc::get_mut(&mut self.inner) {
            inner.reconnect = Some(reconnect);
        }
        self
    }

    /// Configures a bounded pool of `size` finance connections that open lazily and reconnect via
    /// `reconnect` when closed. Call it before the adapter is cloned.
    pub(crate) fn with_pool(mut self, size: usize, reconnect: Reconnect) -> Self {
        if let Some(inner) = Arc::get_mut(&mut self.inner) {
            let target = size.max(1);
            while inner.slots.len() < target {
                inner.slots.push(tokio::sync::Mutex::new(FinanceSlot {
                    service: None,
                    driver: None,
                }));
                inner.slot_open.push(AtomicBool::new(false));
            }
            inner.reconnect = Some(reconnect);
        }
        self
    }

    async fn dial_slot(&self, slot_index: usize, replacing_closed: bool) -> PortResult<()> {
        let Some(reconnect) = &self.inner.reconnect else {
            return Err(PortError::Unavailable);
        };
        let _only_opener = self.inner.reconnecting.lock().await;
        {
            let guard = self.inner.slots[slot_index].lock().await;
            if guard
                .service
                .as_ref()
                .is_some_and(|svc| !svc.client().is_closed())
            {
                self.inner.slot_open[slot_index].store(true, Ordering::Release);
                return Ok(());
            }
        }
        if self
            .inner
            .reconnect_failed_at
            .lock()
            .is_ok_and(|failed| failed.is_some_and(|at| at.elapsed() < RECONNECT_COOLDOWN))
        {
            return Err(PortError::Unavailable);
        }
        let opened = tokio::time::timeout(RECONNECT_DEADLINE, reconnect()).await;
        let Ok(Ok(connection)) = opened else {
            if let Ok(mut failed) = self.inner.reconnect_failed_at.lock() {
                *failed = Some(std::time::Instant::now());
            }
            return Err(PortError::Unavailable);
        };
        let service = backend::create(connection.client)?;
        let mut guard = self.inner.slots[slot_index].lock().await;
        guard.service = Some(service);
        guard.driver = Some(connection.driver);
        self.inner.slot_open[slot_index].store(true, Ordering::Release);
        if replacing_closed {
            df_observe::record_audit_line(
                "hosted.finance_reconnected",
                "HOSTED finance_reconnected".to_owned(),
            );
        }
        Ok(())
    }

    fn first_open_slot_from(&self, start: usize) -> Option<usize> {
        let len = self.inner.slots.len();
        (0..len)
            .map(|offset| (start + offset) % len)
            .find(|&idx| self.inner.slot_open[idx].load(Ordering::Acquire))
    }

    async fn wait_for_open_slot(
        &self,
        start: usize,
        failed_index: usize,
    ) -> Option<FinanceGuard<'_>> {
        let len = self.inner.slots.len();
        // First check if any open slot became idle while the dial was in flight.
        for offset in 0..len {
            let idx = (start + offset) % len;
            if let Ok(guard) = self.inner.slots[idx].try_lock()
                && guard
                    .service
                    .as_ref()
                    .is_some_and(|svc| !svc.client().is_closed())
            {
                self.inner.slot_open[idx].store(true, Ordering::Release);
                return Some(FinanceGuard(guard));
            }
        }
        // Otherwise wait on another slot known to hold an open connection.
        for offset in 0..len {
            let idx = (start + offset) % len;
            if idx == failed_index || !self.inner.slot_open[idx].load(Ordering::Acquire) {
                continue;
            }
            let guard = self.inner.slots[idx].lock().await;
            if guard
                .service
                .as_ref()
                .is_some_and(|svc| !svc.client().is_closed())
            {
                return Some(FinanceGuard(guard));
            }
            self.inner.slot_open[idx].store(false, Ordering::Release);
        }
        None
    }

    /// Checks out a connected finance service slot from the bounded pool, preferring already-open
    /// idle slots, dialing lazily without holding any slot mutex during connect, and falling back
    /// to waiting on an already-open slot if dialing an additional slot fails.
    pub(super) async fn acquire(&self) -> PortResult<FinanceGuard<'_>> {
        let len = self.inner.slots.len();
        let start = self.inner.next.fetch_add(1, Ordering::Relaxed) % len;
        // Pass 1: prefer an already-open, non-closed idle slot before dialing an un-opened slot.
        for offset in 0..len {
            let idx = (start + offset) % len;
            if let Ok(guard) = self.inner.slots[idx].try_lock() {
                if guard
                    .service
                    .as_ref()
                    .is_some_and(|svc| !svc.client().is_closed())
                {
                    self.inner.slot_open[idx].store(true, Ordering::Release);
                    return Ok(FinanceGuard(guard));
                }
                self.inner.slot_open[idx].store(false, Ordering::Release);
            }
        }
        // Pass 2: claim any unlocked slot to dial/reconnect, or await an already-open slot.
        let (slot_index, guard) = {
            let mut chosen = None;
            for offset in 0..len {
                let idx = (start + offset) % len;
                if let Ok(guard) = self.inner.slots[idx].try_lock() {
                    chosen = Some((idx, guard));
                    break;
                }
            }
            match chosen {
                Some(found) => found,
                None => {
                    let wait_idx = self.first_open_slot_from(start).unwrap_or(start);
                    (wait_idx, self.inner.slots[wait_idx].lock().await)
                }
            }
        };
        let (needs_dial, replacing_closed) = match &guard.service {
            Some(svc) if !svc.client().is_closed() => (false, false),
            Some(_) => (true, true),
            None => (true, false),
        };
        if !needs_dial {
            self.inner.slot_open[slot_index].store(true, Ordering::Release);
            return Ok(FinanceGuard(guard));
        }
        self.inner.slot_open[slot_index].store(false, Ordering::Release);
        drop(guard);
        if let Err(err) = self.dial_slot(slot_index, replacing_closed).await {
            if let Some(fallback) = self.wait_for_open_slot(start, slot_index).await {
                return Ok(fallback);
            }
            return Err(err);
        }
        let guard = self.inner.slots[slot_index].lock().await;
        if guard
            .service
            .as_ref()
            .is_none_or(|svc| svc.client().is_closed())
        {
            self.inner.slot_open[slot_index].store(false, Ordering::Release);
            drop(guard);
            if let Some(fallback) = self.wait_for_open_slot(start, slot_index).await {
                return Ok(fallback);
            }
            return Err(PortError::Unavailable);
        }
        self.inner.slot_open[slot_index].store(true, Ordering::Release);
        Ok(FinanceGuard(guard))
    }

    /// Ensures at least one pooled finance connection is open, repairing a closed connection
    /// within [`RECONNECT_DEADLINE`] and respecting [`RECONNECT_COOLDOWN`].
    pub(super) async fn ensure_connected(&self) -> PortResult<()> {
        for slot in &self.inner.slots {
            if let Ok(guard) = slot.try_lock()
                && guard
                    .service
                    .as_ref()
                    .is_some_and(|svc| !svc.client().is_closed())
            {
                return Ok(());
            }
        }
        let _guard = self.acquire().await?;
        Ok(())
    }
}
