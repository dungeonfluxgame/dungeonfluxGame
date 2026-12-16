//! Dashboard overview, trial-credit polling, play sessions, assets, and live-session launch.

use super::super::{
    Effect, Field, FocusTarget, Intent, Model, OperationSlot, Remote, Screen, Submit,
};
use crate::{
    api::{ApiCall, Reply},
    wire::{
        ApiError, AssetKind, AssetRow, ErrorCode, LiveSessionRequest, LiveSessionView,
        OverviewView, PlaySessionRow, TableTokenRequest, TableTokenView, TrialView,
    },
    wire_campaign::{CampaignRole, DashboardView, LobbyView, PendingInvitation},
};

/// Waits between overview reads while the free play credit is still being added.
pub const TRIAL_POLL_DELAYS_MS: [u32; 6] = [2_000, 3_000, 5_000, 8_000, 10_000, 10_000];
/// After those the wait doubles from [`TRIAL_POLL_BACKOFF_FIRST_MS`] up to
/// [`TRIAL_POLL_LONGEST_MS`] and stays there: the server retries a failed grant with a growing
/// pause (up to fifteen minutes), so a later read may show it added or refused. Reads go on
/// until the credit reaches a final state or the person leaves the dashboard.
pub const TRIAL_POLL_BACKOFF_FIRST_MS: u32 = 15_000;
/// The longest wait between overview reads while the free play credit may still change.
pub const TRIAL_POLL_LONGEST_MS: u32 = 60_000;

/// The wait before overview read number `polls` (counting from zero) while the credit is
/// pending or delayed.
fn trial_poll_delay(polls: usize) -> u32 {
    TRIAL_POLL_DELAYS_MS.get(polls).copied().unwrap_or_else(|| {
        let doublings = polls - TRIAL_POLL_DELAYS_MS.len();
        TRIAL_POLL_BACKOFF_FIRST_MS
            .saturating_mul(
                1_u32
                    .checked_shl(u32::try_from(doublings).unwrap_or(u32::MAX))
                    .unwrap_or(u32::MAX),
            )
            .min(TRIAL_POLL_LONGEST_MS)
    })
}

/// Whether a failed read is worth asking for again: the server was busy, unreachable or did not
/// say what happened.
fn is_transient(error: &ApiError) -> bool {
    matches!(
        error.code,
        ErrorCode::Unavailable | ErrorCode::Busy | ErrorCode::UnknownOutcome | ErrorCode::Throttled
    )
}

/// Whether a later read can still change what the dashboard says about the free play credit.
fn trial_may_change(trial: TrialView) -> bool {
    matches!(trial, TrialView::Pending | TrialView::Delayed)
}

/// Whether the dashboard's overview should be polled again when its timer fires.
pub(super) fn should_poll_overview(overview: &Remote<OverviewView>) -> bool {
    match overview {
        Remote::Ready(view) => trial_may_change(view.trial),
        Remote::Failed(error) => is_transient(error),
        Remote::Loading => false,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DashboardScreen {
    pub overview: Remote<OverviewView>,
    /// Overview reads made while the free play credit was still being added.
    pub trial_polls: usize,
    pub campaigns: Remote<DashboardView>,
    pub resume_lobby: Remote<LobbyView>,
    /// The invitation remembered in the join cookie, offered after signing in (S1 P-3).
    pub pending: Remote<PendingInvitation>,
    pub resend: Submit,
    pub is_resent: bool,
    pub join_operation: Remote<String>,
    pub join: Submit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaySessionsScreen {
    pub sessions: Remote<Vec<PlaySessionRow>>,
    pub next_cursor: Option<String>,
    pub more: Submit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetsScreen {
    pub assets: Remote<Vec<AssetRow>>,
    pub next_cursor: Option<String>,
    pub total: u64,
    pub kind: Option<AssetKind>,
    pub more: Submit,
}

impl Model {
    /// Mints a short-lived signed `DFACCT1:...` grant token and navigates into `/play` with the
    /// account pre-authenticated via the URL fragment.
    pub(in crate::state) fn enter_live_play(&mut self) -> Vec<Effect> {
        if self.account().is_none() || self.entering_live_play.is_sending() {
            return Vec::new();
        }
        self.entering_live_play = Submit::Sending;
        vec![self.api(ApiCall::TableToken(TableTokenRequest::default()))]
    }

    pub(in crate::state) fn live_play_token(
        &mut self,
        result: Result<TableTokenView, ApiError>,
    ) -> Vec<Effect> {
        match result {
            Ok(view) => {
                self.entering_live_play = Submit::Idle;
                vec![Effect::Leave(format!("/play#account_token={}", view.token))]
            }
            // When the portal has no table grant secret configured yet, still let the tester enter
            // the live `/play` surface directly rather than trapping them on the dashboard.
            Err(error) if error.code == ErrorCode::Unavailable => {
                self.entering_live_play = Submit::Idle;
                vec![Effect::Leave("/play".to_owned())]
            }
            Err(error) => {
                self.entering_live_play = Submit::Refused(error);
                vec![Effect::Focus(FocusTarget::ErrorSummary)]
            }
        }
    }

    /// Starts (or refreshes) an isolated live game session (`/s/<session_id>/tv` and
    /// `/s/<session_id>/play`) with session-bound host and display tokens.
    pub(in crate::state) fn start_live_session(
        &mut self,
        session_id: Option<String>,
        adventure_id: Option<String>,
    ) -> Vec<Effect> {
        if self.account().is_none() || self.starting_live_session.is_sending() {
            return Vec::new();
        }
        self.starting_live_session = Submit::Sending;
        vec![self.api(ApiCall::LiveSession(LiveSessionRequest {
            session_id,
            adventure_id,
        }))]
    }

    pub(in crate::state) fn live_session_started(
        &mut self,
        result: Result<LiveSessionView, ApiError>,
    ) -> Vec<Effect> {
        match result {
            Ok(view) => {
                self.starting_live_session = Submit::Idle;
                self.live_session = Some(view);
                vec![Effect::Focus(FocusTarget::LiveSession)]
            }
            Err(error) => {
                self.starting_live_session = Submit::Refused(error);
                vec![Effect::Focus(FocusTarget::ErrorSummary)]
            }
        }
    }

    /// The first page of the assets of one kind. The generation moves on and pagination starts
    /// over, so a late answer for the kind just left can neither replace nor extend this list.
    pub(super) fn load_assets(&mut self, kind: Option<AssetKind>) -> Vec<Effect> {
        let Screen::Assets(screen) = &mut self.screen else {
            return Vec::new();
        };
        screen.kind = kind;
        screen.assets = Remote::Loading;
        screen.next_cursor = None;
        screen.total = 0;
        screen.more = Submit::Idle;
        self.generation += 1;
        vec![
            Effect::CancelPending,
            self.api(ApiCall::Assets { kind, cursor: None }),
        ]
    }

    pub(super) fn enter_dashboard(&mut self) -> Vec<Effect> {
        self.screen = Screen::Dashboard(DashboardScreen {
            trial_polls: 0,
            overview: Remote::Loading,
            campaigns: Remote::Loading,
            resume_lobby: Remote::Failed(ApiError::of(ErrorCode::NotFound)),
            pending: Remote::Loading,
            resend: Submit::Idle,
            is_resent: false,
            join_operation: Remote::Loading,
            join: Submit::Idle,
        });
        vec![
            self.api(ApiCall::Overview),
            self.issue_operation(OperationSlot::Primary),
            self.api(ApiCall::Dashboard),
            self.api(ApiCall::JoinPending),
        ]
    }

    pub(super) fn enter_play_sessions(&mut self) -> Vec<Effect> {
        self.screen = Screen::PlaySessions(PlaySessionsScreen {
            sessions: Remote::Loading,
            next_cursor: None,
            more: Submit::Idle,
        });
        vec![
            self.api(ApiCall::PlaySessions { cursor: None }),
            self.issue_operation(OperationSlot::Primary),
        ]
    }

    pub(super) fn enter_assets(&mut self) -> Vec<Effect> {
        self.screen = Screen::Assets(AssetsScreen {
            assets: Remote::Loading,
            next_cursor: None,
            total: 0,
            kind: None,
            more: Submit::Idle,
        });
        vec![self.api(ApiCall::Assets {
            kind: None,
            cursor: None,
        })]
    }

    pub(super) fn dashboard_intent(&mut self, intent: Intent) -> Vec<Effect> {
        match (intent, &mut self.screen) {
            (Intent::LoadOlderPlaySessions, Screen::PlaySessions(screen)) => {
                let Some(cursor) = screen.next_cursor.clone() else {
                    return Vec::new();
                };
                if screen.more.is_sending() {
                    return Vec::new();
                }
                screen.more = Submit::Sending;
                vec![self.api(ApiCall::PlaySessions {
                    cursor: Some(cursor),
                })]
            }
            (Intent::SetAssetKind(kind), Screen::Assets(_)) => self.load_assets(kind),
            (Intent::LoadOlderAssets, Screen::Assets(screen)) => {
                let Some(cursor) = screen.next_cursor.clone() else {
                    return Vec::new();
                };
                if screen.more.is_sending() {
                    return Vec::new();
                }
                screen.more = Submit::Sending;
                let kind = screen.kind;
                vec![self.api(ApiCall::Assets {
                    kind,
                    cursor: Some(cursor),
                })]
            }
            (intent, _) => self.campaign_intent(intent),
        }
    }

    pub(super) fn edit_assets(&mut self, field: Field, value: &str) -> bool {
        let (Screen::Assets(screen), Field::AssetKindFilter) = (&mut self.screen, field) else {
            return false;
        };
        screen.kind = match value {
            "portrait" => Some(AssetKind::Portrait),
            "scene" => Some(AssetKind::Scene),
            "music" => Some(AssetKind::Music),
            "video" => Some(AssetKind::Video),
            _ => None,
        };
        true
    }

    pub(super) fn dashboard_reply(&mut self, reply: Reply) -> Vec<Effect> {
        let generation = self.generation;
        match (reply, &mut self.screen) {
            (Reply::Overview(result), Screen::Dashboard(screen)) => {
                // A failed read keeps the overview already shown (and the polling it called for)
                // instead of replacing a balance with an error.
                let may_change = match (&result, &screen.overview) {
                    (Ok(view), _) => trial_may_change(view.trial),
                    (Err(_), Remote::Ready(held)) => trial_may_change(held.trial),
                    // A first read that failed for a reason that passes is asked for again.
                    (Err(error), _) => is_transient(error),
                };
                if result.is_ok() || !matches!(screen.overview, Remote::Ready(_)) {
                    screen.overview = Remote::from_result(result);
                }
                if may_change {
                    let delay_ms = trial_poll_delay(screen.trial_polls);
                    screen.trial_polls = screen.trial_polls.saturating_add(1);
                    vec![Effect::After {
                        generation,
                        delay_ms,
                    }]
                } else {
                    Vec::new()
                }
            }
            (Reply::Dashboard(result), Screen::Dashboard(screen)) => {
                let resume_session_id = result.as_ref().ok().and_then(|view| {
                    view.campaigns
                        .iter()
                        .find(|campaign| {
                            campaign.role == CampaignRole::Host
                                && !campaign.is_archived
                                && campaign.live_session_id.is_some()
                        })
                        .and_then(|campaign| campaign.live_session_id.clone())
                });
                screen.campaigns = Remote::from_result(result);
                if let Some(session_id) = resume_session_id {
                    screen.resume_lobby = Remote::Loading;
                    vec![self.api(ApiCall::Lobby { session_id })]
                } else {
                    screen.resume_lobby = Remote::Failed(ApiError::of(ErrorCode::NotFound));
                    Vec::new()
                }
            }
            (Reply::Dashboard(result), Screen::LauncherNew(_)) => self.launcher_dashboard(result),
            (Reply::Lobby(result), Screen::Dashboard(screen)) => {
                screen.resume_lobby = Remote::from_result(result);
                Vec::new()
            }
            (
                Reply::PlaySessions {
                    is_continuation,
                    result,
                },
                Screen::PlaySessions(screen),
            ) => {
                match result {
                    Ok(page) => {
                        let mut sessions = match (is_continuation, &mut screen.sessions) {
                            (true, Remote::Ready(rows)) => std::mem::take(rows),
                            _ => Vec::new(),
                        };
                        sessions.extend(page.sessions);
                        screen.next_cursor = page.next_cursor;
                        screen.sessions = Remote::Ready(sessions);
                        screen.more = Submit::Idle;
                    }
                    Err(error) if is_continuation => screen.more = Submit::Refused(error),
                    Err(error) => screen.sessions = Remote::Failed(error),
                }
                Vec::new()
            }
            (
                Reply::Assets {
                    is_continuation,
                    result,
                },
                Screen::Assets(screen),
            ) => {
                match result {
                    Ok(page) => {
                        let mut assets = match (is_continuation, &mut screen.assets) {
                            (true, Remote::Ready(rows)) => std::mem::take(rows),
                            _ => Vec::new(),
                        };
                        assets.extend(page.assets);
                        screen.total = page.total;
                        screen.next_cursor = page.next_cursor;
                        screen.assets = Remote::Ready(assets);
                        screen.more = Submit::Idle;
                    }
                    Err(error) if is_continuation => screen.more = Submit::Refused(error),
                    Err(error) => screen.assets = Remote::Failed(error),
                }
                Vec::new()
            }
            (reply, _) => self.campaign_reply(reply),
        }
    }
}
