//! The hosted deployment's table placement until the real placement owner (A1) lands: a table is
//! never open, so the session page says "Tables are not open for play yet" and offers nothing; an
//! ended session says it ended. It reads only `Campaigns::table_scope` (membership, phase, the
//! delegation to start sessions and the host's funding), once per call, never the lobby, so a
//! lobby problem cannot hide a stop. Its revisions come from one counter and move whenever what
//! the page would show for the session changes, so one revision is one state.

use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use df_account_app::wire_campaign::{FundingState, PlacementView, StartView, StopReason};
use df_portal::app_api::ports::{
    Actor, PortError, PortResult, TablePhase, TablePlacement, TableSnapshot,
};
use df_types::{OperationId, SessionId};

use crate::campaigns::Campaigns;

/// Revisions are never given twice within the process.
static REVISIONS: AtomicU64 = AtomicU64::new(1);

/// The most sessions whose revision is remembered; an evicted session is given a new one.
const MAXIMUM_SESSIONS: usize = 1_024;

/// What the page shows for a session besides who is looking: its phase and the host's funding
/// decide the table, the start flag and the offer, so a change in either moves the revision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Shown {
    phase: TablePhase,
    funding: FundingState,
}

#[derive(Default)]
struct Revisions {
    by_session: HashMap<SessionId, (Shown, u64)>,
    order: VecDeque<SessionId>,
}

impl Revisions {
    fn of(&mut self, session: SessionId, shown: Shown) -> u64 {
        if let Some((known, revision)) = self.by_session.get_mut(&session) {
            if *known != shown {
                *known = shown;
                *revision = REVISIONS.fetch_add(1, Ordering::Relaxed);
            }
            return *revision;
        }
        if self.order.len() >= MAXIMUM_SESSIONS
            && let Some(oldest) = self.order.pop_front()
        {
            self.by_session.remove(&oldest);
        }
        let revision = REVISIONS.fetch_add(1, Ordering::Relaxed);
        self.order.push_back(session);
        self.by_session.insert(session, (shown, revision));
        revision
    }
}

pub(crate) struct HostedPlacement {
    campaigns: Arc<Campaigns>,
    revisions: Mutex<Revisions>,
}

impl HostedPlacement {
    pub(crate) fn new(campaigns: Arc<Campaigns>) -> Self {
        Self {
            campaigns,
            revisions: Mutex::new(Revisions::default()),
        }
    }
}

impl TablePlacement for HostedPlacement {
    async fn table(&self, who: &Actor, session: SessionId) -> PortResult<TableSnapshot> {
        let (scope, funding) = self.campaigns.table_scope(who, session).await?;
        let is_ended = scope.phase == TablePhase::Ended;
        let revision = self
            .revisions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .of(
                session,
                Shown {
                    phase: scope.phase,
                    funding,
                },
            );
        Ok(TableSnapshot {
            revision,
            table: if is_ended {
                PlacementView::Stopped {
                    reason: StopReason::Ended,
                }
            } else {
                PlacementView::NotOpened
            },
            start: StartView::NotRequested,
            funding,
            scope,
            change_in_progress: false,
            is_simulated: false,
            reports_seen: false,
            placement_available: false,
            links: None,
        })
    }

    async fn open_table(
        &self,
        who: &Actor,
        session: SessionId,
        _operation: OperationId,
        _revision: u64,
    ) -> PortResult<TableSnapshot> {
        self.refuse(who, session).await
    }

    async fn restart_table(
        &self,
        who: &Actor,
        session: SessionId,
        _operation: OperationId,
        _revision: u64,
    ) -> PortResult<TableSnapshot> {
        self.refuse(who, session).await
    }
}

impl HostedPlacement {
    /// Authorises first (a non-member is `NotFound`, a person who cannot manage is `NotManager`),
    /// then says the table cannot be opened.
    async fn refuse(&self, who: &Actor, session: SessionId) -> PortResult<TableSnapshot> {
        let (scope, _) = self.campaigns.table_scope(who, session).await?;
        Err(if scope.can_manage {
            PortError::NOT_OPENABLE
        } else {
            PortError::NOT_MANAGER
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(byte: u8) -> SessionId {
        SessionId::from_bytes(&[byte; 16]).unwrap()
    }

    fn shown(phase: TablePhase, funding: FundingState) -> Shown {
        Shown { phase, funding }
    }

    #[test]
    fn a_revision_names_one_state_of_one_session() {
        let mut revisions = Revisions::default();
        let lobby = shown(TablePhase::Lobby, FundingState::Ready);
        let first = revisions.of(session(1), lobby);
        assert_eq!(
            revisions.of(session(1), lobby),
            first,
            "unchanged, unchanged"
        );
        assert_ne!(
            revisions.of(session(2), lobby),
            first,
            "another session, another revision"
        );
        // The phase alone changes what the page shows (the start flag, the offer).
        let preparing = revisions.of(
            session(1),
            shown(TablePhase::Preparing, FundingState::Ready),
        );
        assert_ne!(preparing, first);
        let consent = revisions.of(
            session(1),
            shown(TablePhase::Preparing, FundingState::ConsentNeeded),
        );
        assert_ne!(consent, preparing, "funding moves it too");
        let ended = revisions.of(session(1), shown(TablePhase::Ended, FundingState::Ready));
        assert!(
            ended > consent && consent > preparing && preparing > first,
            "monotonic"
        );
    }

    #[test]
    fn the_remembered_sessions_are_bounded() {
        let mut revisions = Revisions::default();
        for index in 0..=MAXIMUM_SESSIONS {
            let bytes = u32::try_from(index).unwrap().to_be_bytes();
            let mut id = [7_u8; 16];
            id[..4].copy_from_slice(&bytes);
            revisions.of(
                SessionId::from_bytes(&id).unwrap(),
                shown(TablePhase::Lobby, FundingState::Ready),
            );
        }
        assert!(revisions.by_session.len() <= MAXIMUM_SESSIONS);
        assert_eq!(revisions.order.len(), revisions.by_session.len());
    }
}
