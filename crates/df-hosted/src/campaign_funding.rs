//! Funding readiness reads the finance owner's persisted allocations and consent.
//! A wallet balance or a campaign's sponsor intention never substitutes for that consent.

use std::{
    ops::{Deref, DerefMut},
    sync::atomic::{AtomicUsize, Ordering},
};

use tokio::sync::{Mutex, MutexGuard};
use tokio_postgres::Config;

use df_campaign::{
    errors::{StoreError, StoreResult},
    lobby_state::StartReadiness,
    store::FundingDirectory,
};
use df_finance::host_funding::HostFunding;
use df_persistence::postgres_tls::PostgresTransport;
use df_types::{AccountId, CampaignId, SessionId};

use crate::database::{Connection, Pool};

const FEED_BATCH: i64 = 256;

struct HostSlot {
    funding: Option<HostFunding>,
    _driver: Option<crate::database::Driver>,
}

struct HostFundingPool {
    slots: Vec<Mutex<HostSlot>>,
    next: AtomicUsize,
    dial: Option<(Config, PostgresTransport)>,
}

struct HostFundingGuard<'a>(MutexGuard<'a, HostSlot>);

impl Deref for HostFundingGuard<'_> {
    type Target = HostFunding;

    fn deref(&self) -> &Self::Target {
        self.0
            .funding
            .as_ref()
            .expect("host funding guard always holds a handle")
    }
}

impl DerefMut for HostFundingGuard<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.0
            .funding
            .as_mut()
            .expect("host funding guard always holds a handle")
    }
}

impl HostFundingPool {
    async fn open(
        config: Config,
        transport: PostgresTransport,
        size: usize,
    ) -> Result<Self, crate::database::DatabaseError> {
        let first = Connection::open(&config, &transport).await?;
        let Connection { client, driver } = first;
        let size = size.max(1);
        let mut slots = Vec::with_capacity(size);
        slots.push(Mutex::new(HostSlot {
            funding: Some(HostFunding::new(client)),
            _driver: Some(driver),
        }));
        for _ in 1..size {
            slots.push(Mutex::new(HostSlot {
                funding: None,
                _driver: None,
            }));
        }
        Ok(Self {
            slots,
            next: AtomicUsize::new(0),
            dial: Some((config, transport)),
        })
    }

    async fn acquire(&self) -> StoreResult<HostFundingGuard<'_>> {
        let len = self.slots.len();
        let start = self.next.fetch_add(1, Ordering::Relaxed) % len;
        let mut slot = {
            let mut chosen = None;
            for offset in 0..len {
                let candidate = &self.slots[(start + offset) % len];
                if let Ok(guard) = candidate.try_lock() {
                    chosen = Some(guard);
                    break;
                }
            }
            match chosen {
                Some(guard) => guard,
                None => self.slots[start].lock().await,
            }
        };
        if slot.funding.is_none() {
            let Some((config, transport)) = &self.dial else {
                return Err(StoreError::Unavailable);
            };
            let Connection { client, driver } = Connection::open(config, transport)
                .await
                .map_err(|_| StoreError::Unavailable)?;
            slot.funding = Some(HostFunding::new(client));
            slot._driver = Some(driver);
        }
        Ok(HostFundingGuard(slot))
    }
}

/// The funding adapter: the feed on a bounded pool and host funding (readiness, opening, ending a
/// lobby) through a bounded pool of finance owner handles.
pub(super) struct Funding {
    feed: Pool,
    host: HostFundingPool,
}

impl Funding {
    pub(super) async fn open_pooled(
        feed: Pool,
        config: Config,
        transport: PostgresTransport,
        host_pool_size: usize,
    ) -> Result<Self, crate::database::DatabaseError> {
        let host = HostFundingPool::open(config, transport, host_pool_size).await?;
        Ok(Self { feed, host })
    }

    async fn consume(&self, campaign: CampaignId) -> StoreResult<()> {
        // The connection owns this bounded transaction; cancellation rolls it back on drop.
        let mut connection = self
            .feed
            .acquire()
            .await
            .map_err(|_| StoreError::Unavailable)?;
        let tx = connection.client.transaction().await.map_err(failure)?;
        let head = tx
            .query_opt(
                "SELECT feed_epoch FROM campaigns.campaign WHERE campaign_id = $1",
                &[&campaign.as_bytes().as_slice()],
            )
            .await
            .map_err(failure)?
            .ok_or(StoreError::InvalidRecord)?;
        let epoch: Vec<u8> = head.try_get(0).map_err(|_| StoreError::InvalidRecord)?;
        tx.execute(
            "INSERT INTO finance.funding_feed_position \
             (campaign_id, last_event_seq, feed_epoch, updated_at_ms) \
             VALUES ($1, 0, $2, 0) ON CONFLICT DO NOTHING",
            &[&campaign.as_bytes().as_slice(), &epoch],
        )
        .await
        .map_err(failure)?;
        let position = tx
            .query_one(
                "SELECT last_event_seq, feed_epoch FROM finance.funding_feed_position \
                 WHERE campaign_id = $1 FOR UPDATE",
                &[&campaign.as_bytes().as_slice()],
            )
            .await
            .map_err(failure)?;
        let after: i64 = position.try_get(0).map_err(|_| StoreError::InvalidRecord)?;
        let previous: Vec<u8> = position.try_get(1).map_err(|_| StoreError::InvalidRecord)?;
        if epoch != previous {
            return Err(StoreError::InvalidRecord);
        }
        let events = tx
            .query(
                "SELECT event_seq, kind, member_id, feed_epoch FROM campaigns.campaign_event \
                 WHERE campaign_id = $1 AND event_seq > $2 ORDER BY event_seq LIMIT $3",
                &[&campaign.as_bytes().as_slice(), &after, &FEED_BATCH],
            )
            .await
            .map_err(failure)?;
        let mut next = after;
        for event in events {
            let seq: i64 = event.try_get(0).map_err(|_| StoreError::InvalidRecord)?;
            let kind: &str = event.try_get(1).map_err(|_| StoreError::InvalidRecord)?;
            let kind =
                df_campaign::records::EventKind::parse(kind).ok_or(StoreError::InvalidRecord)?;
            let event_epoch: Vec<u8> = event.try_get(3).map_err(|_| StoreError::InvalidRecord)?;
            if event_epoch != epoch {
                return Err(StoreError::InvalidRecord);
            }
            if next.checked_add(1) != Some(seq) {
                return Err(StoreError::InvalidRecord);
            }
            if matches!(
                kind,
                df_campaign::records::EventKind::Left | df_campaign::records::EventKind::Removed
            ) {
                let member: Option<Vec<u8>> =
                    event.try_get(2).map_err(|_| StoreError::InvalidRecord)?;
                let member = member.ok_or(StoreError::InvalidRecord)?;
                let allocation = tx
                    .query_one(
                        "SELECT EXISTS (SELECT 1 FROM finance.allocation a \
                         JOIN finance.session_funding s USING (session_id) \
                         JOIN campaigns.campaign_member m \
                         ON m.account_id = a.payer_account_id AND m.campaign_id = s.campaign_id \
                         WHERE s.campaign_id = $1 AND m.member_id = $2 AND a.status = 'active')",
                        &[&campaign.as_bytes().as_slice(), &member],
                    )
                    .await
                    .map_err(failure)?;
                if allocation
                    .try_get::<_, bool>(0)
                    .map_err(|_| StoreError::InvalidRecord)?
                {
                    // FIN-08: only finance's departure flow may release unreserved credit.
                    return Err(StoreError::Unavailable);
                }
            }
            tx.execute(
                "INSERT INTO finance.funding_effect \
                 (campaign_id, event_seq, effect, applied_at_ms) \
                 VALUES ($1, $2, 'none', (extract(epoch FROM clock_timestamp()) * 1000)::bigint) \
                 ON CONFLICT DO NOTHING",
                &[&campaign.as_bytes().as_slice(), &seq],
            )
            .await
            .map_err(failure)?;
            next = seq;
        }
        tx.execute(
            "UPDATE finance.funding_feed_position \
             SET last_event_seq = $2, \
             updated_at_ms = (extract(epoch FROM clock_timestamp()) * 1000)::bigint \
             WHERE campaign_id = $1",
            &[&campaign.as_bytes().as_slice(), &next],
        )
        .await
        .map_err(failure)?;
        tx.commit().await.map_err(|error| {
            failure(error);
            StoreError::Unknown
        })?;
        if next > after {
            df_observe::record_audit_line(
                "hosted.funding_feed_applied",
                format!(
                    "SPEND funding_feed_applied campaign={} event_seq={next}",
                    df_commerce::finance_ids::hex(campaign.as_bytes())
                ),
            );
        }
        Ok(())
    }
}

fn failure(error: tokio_postgres::Error) -> StoreError {
    df_observe::record_audit_line(
        "hosted.funding_store_failed",
        format!(
            "SPEND funding_store_failed sqlstate={}",
            error.code().map_or("connection", |code| code.code())
        ),
    );
    StoreError::Unavailable
}

impl FundingDirectory for Funding {
    async fn membership_event(&self, campaign: CampaignId, _event_seq: u64) {
        if self.consume(campaign).await.is_err() {
            df_observe::record_audit_line(
                "hosted.funding_feed_pending",
                format!(
                    "SPEND funding_feed_pending campaign={}",
                    df_commerce::finance_ids::hex(campaign.as_bytes())
                ),
            );
        }
    }

    async fn start_readiness(
        &self,
        campaign: CampaignId,
        session: SessionId,
    ) -> StoreResult<StartReadiness> {
        self.consume(campaign).await?;
        let ready = {
            match self
                .host
                .acquire()
                .await?
                .start_fundable(
                    df_commerce::finance_ids::CampaignKey::from_array(*campaign.as_bytes()),
                    df_commerce::finance_ids::SessionKey::from_array(*session.as_bytes()),
                    now_ms()?,
                )
                .await
            {
                Ok(ready) => ready,
                Err(df_finance::host_funding::Error::Finance(error)) => {
                    df_observe::record_audit_line(
                        "hosted.funding_unavailable",
                        format!(
                            "SPEND funding_unavailable sqlstate={}",
                            error.sqlstate().unwrap_or("connection")
                        ),
                    );
                    return Err(StoreError::Unavailable);
                }
                Err(_) => false,
            }
        };
        Ok(StartReadiness {
            ready,
            waiting_for_sponsor: !ready,
            no_charge_until_start: true,
        })
    }

    async fn end_lobby(
        &self,
        actor: AccountId,
        campaign: CampaignId,
        session: SessionId,
    ) -> StoreResult<()> {
        use df_finance::host_funding::Error;
        let mut funding = self.host.acquire().await?;
        let key = df_commerce::finance_ids::SessionKey::from_array(*session.as_bytes());
        let host = funding
            .host_of(df_commerce::finance_ids::CampaignKey::from_array(
                *campaign.as_bytes(),
            ))
            .await
            .map_err(|_| StoreError::Unavailable)?;
        df_observe::record_audit_line(
            "hosted.lobby_ended_for_owner",
            format!(
                "SPEND lobby_ended_for_owner session={} actor={}",
                df_commerce::finance_ids::hex(session.as_bytes()),
                df_commerce::finance_ids::hex(actor.as_bytes())
            ),
        );
        match funding.cancel_lobby(key, host, now_ms()?).await {
            // Ended by this or an earlier call, or ended on its own: nothing is left to end.
            Ok(()) | Err(Error::Closed) => Ok(()),
            Err(Error::Finance(_)) => Err(StoreError::Unknown),
            Err(_) => Err(StoreError::Unavailable),
        }
    }

    async fn open_session_funding(
        &self,
        campaign: CampaignId,
        session: SessionId,
    ) -> StoreResult<()> {
        self.consume(campaign).await?;
        self.host
            .acquire()
            .await?
            .open(
                df_commerce::finance_ids::CampaignKey::from_array(*campaign.as_bytes()),
                df_commerce::finance_ids::SessionKey::from_array(*session.as_bytes()),
                now_ms()?,
            )
            .await
            .map_err(|error| {
                let sqlstate = match &error {
                    df_finance::host_funding::Error::Finance(error) => {
                        error.sqlstate().unwrap_or("connection")
                    }
                    _ => "refused",
                };
                df_observe::record_audit_line(
                    "hosted.host_funding_refused",
                    format!(
                        "SPEND host_funding_refused session={} sqlstate={sqlstate}",
                        df_commerce::finance_ids::hex(session.as_bytes())
                    ),
                );
                match error {
                    df_finance::host_funding::Error::Finance(
                        df_finance::service::FinanceError::Database(_),
                    ) => StoreError::Unknown,
                    df_finance::host_funding::Error::StalePriceVersion => StoreError::PriceChanged,
                    df_finance::host_funding::Error::InsufficientCredit => {
                        StoreError::InsufficientCredit
                    }
                    df_finance::host_funding::Error::ConsentRequired
                    | df_finance::host_funding::Error::InvalidConsent => {
                        StoreError::ConsentRequired
                    }
                    _ => StoreError::Unavailable,
                }
            })?;
        df_observe::record_audit_line(
            "hosted.host_funding_opened",
            format!(
                "SPEND host_funding_opened session={}",
                df_commerce::finance_ids::hex(session.as_bytes())
            ),
        );
        Ok(())
    }
}

fn now_ms() -> StoreResult<i64> {
    i64::try_from(df_customer::Clock::now_ms(&df_customer::SystemClock))
        .map_err(|_| StoreError::InvalidRecord)
}
