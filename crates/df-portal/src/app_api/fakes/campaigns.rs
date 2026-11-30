//! Fake campaign directory (TODO(S1): replaced by `df-campaign`). Campaigns, invitations, room
//! codes, the lobby and display pairing in memory, with the membership rules the screens
//! depend on: only members see a campaign, only the host or a co-host invites or starts, a
//! foreign id is `not_found`, and every invitation failure carries a closed reason.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use df_account_app::{
    wire::{PlaySessionRow, PlaySessionsView},
    wire_campaign::{
        CampaignDraft, CampaignOverview, CampaignRole, ContentRating, DashboardView,
        InvitationCreated, InvitationKind, InvitePreview, JoinRequested, LobbyView,
    },
};
use df_customer::Clock;
use df_types::{AccountId, CampaignId, OperationId, SessionId};

use super::{Receipts, fresh_hex, lock};
use crate::app_api::ports::{
    Actor, CampaignDirectory, FundingTarget, HostedTable, PortError, PortResult,
    ReplacementBinding, RequestDecision,
};

/// The most cancelled sessions the fake remembers (so a page open on one still reads "ended").
const MAXIMUM_ENDED_SESSIONS: usize = 256;

#[derive(Clone)]
pub(super) struct Member {
    pub account: AccountId,
    pub name: String,
    pub role: CampaignRole,
}

impl Member {
    pub(super) const fn has_seat(&self) -> bool {
        !matches!(self.role, CampaignRole::Contributor)
    }

    pub(super) const fn can_manage(&self) -> bool {
        matches!(self.role, CampaignRole::Host | CampaignRole::CoHost)
    }

    /// Whether this member may open and start tables: the host, or a co-host the campaign allows
    /// to start sessions (the delegated `StartOrPauseSession` rule).
    pub(super) fn can_start(&self, campaign: &Campaign) -> bool {
        match self.role {
            CampaignRole::Host => true,
            CampaignRole::CoHost => campaign.settings.co_hosts_can_start,
            CampaignRole::Player | CampaignRole::Contributor => false,
        }
    }
}

pub(super) struct Invitation {
    pub id: String,
    pub kind: InvitationKind,
    pub token: String,
    pub uses: u32,
    pub maximum_uses: u32,
    pub expires_at_ms: u64,
    pub is_revoked: bool,
}

pub(super) struct JoinRequest {
    pub id: String,
    pub account: AccountId,
    pub name: String,
    pub requested_at_ms: u64,
}

pub(super) struct Campaign {
    pub id: CampaignId,
    pub name: String,
    pub settings: CampaignDraft,
    /// The game launcher's settings (#2021).
    pub launcher: df_account_app::wire_campaign::LauncherSettings,
    pub members: Vec<Member>,
    pub invitations: Vec<Invitation>,
    pub requests: Vec<JoinRequest>,
    pub room_code: Option<String>,
    pub seats: u8,
    pub rating: ContentRating,
    pub live_session: Option<SessionId>,
    /// Whether the campaign has ever had a session (Play now opens a campaign only once).
    pub had_session: bool,
    pub last_saved_at_ms: Option<u64>,
}

pub(super) struct Lobby {
    pub campaign: CampaignId,
    pub has_started: bool,
    /// The host asked to start and the session's run funding is being settled.
    pub is_preparing: bool,
}

#[derive(Clone)]
pub(super) enum Receipt {
    Invitation(InvitationCreated),
    Joined(CampaignId),
    Requested(JoinRequested),
}

#[derive(Default)]
pub(super) struct State {
    pub campaigns: HashMap<CampaignId, Campaign>,
    pub lobbies: HashMap<SessionId, Lobby>,
    pub receipts: Receipts<Receipt>,
    pub last_ratings: HashMap<AccountId, ContentRating>,
    /// Sessions that ended (cancelled or over), with their campaign, so the table page still
    /// answers a member with the stop instead of "not found".
    pub ended: HashMap<SessionId, CampaignId>,
    /// The order `ended` was filled in, so the oldest is dropped at the bound.
    pub ended_order: std::collections::VecDeque<SessionId>,
    pub fail_next_open: bool,
    /// Play history per account, newest first (seeded; S1's real adapter reads its store).
    pub play_sessions: Vec<(AccountId, PlaySessionRow)>,
}

pub struct FakeCampaigns {
    ledger: Mutex<super::Ledger>,
    bindings: Mutex<HashMap<(AccountId, OperationId), (String, ReplacementBinding)>>,
    pub(super) origin: String,
    clock: Arc<dyn Clock>,
    state: Mutex<State>,
}

impl FakeCampaigns {
    pub fn new(origin: &str, clock: Arc<dyn Clock>) -> Self {
        Self {
            ledger: Mutex::new(Arc::default()),
            bindings: Mutex::default(),
            origin: origin.to_owned(),
            clock,
            state: Mutex::new(State::default()),
        }
    }

    /// Shares the finance fake's ledger: its cancellations remove this fake's lobbies.
    pub(super) fn share_ledger(&self, ledger: super::Ledger) {
        *lock(&self.ledger) = ledger;
    }

    pub(super) fn run<T>(
        &self,
        work: impl FnOnce(&mut State, &Self, u64) -> PortResult<T>,
    ) -> PortResult<T> {
        let mut state = lock(&self.state);
        self.drain_ended(&mut state);
        work(&mut state, self, self.clock.now_ms())
    }

    /// Takes the sessions finance ended since the last look and removes their lobbies. The
    /// placement fake calls it again once it holds the finance lock, so a cancellation that landed
    /// in between is seen with the funding it left behind.
    pub(super) fn drain_ended(&self, state: &mut State) {
        let ended = std::mem::take(&mut lock(&lock(&self.ledger)).ended);
        for session in ended {
            if let Some(lobby) = state.lobbies.remove(&session) {
                state.ended.insert(session, lobby.campaign);
                state.ended_order.push_back(session);
                while state.ended_order.len() > MAXIMUM_ENDED_SESSIONS {
                    if let Some(oldest) = state.ended_order.pop_front() {
                        state.ended.remove(&oldest);
                    }
                }
                for campaign in state.campaigns.values_mut() {
                    if campaign.live_session == Some(session) {
                        campaign.live_session = None;
                    }
                }
            }
        }
    }

    pub fn fail_next_open(&self) {
        lock(&self.state).fail_next_open = true;
    }

    /// Puts an open session in or out of the phase where the host has asked to start (its run
    /// funding is being settled), so a test or the preview reaches the Preparing policy cases.
    pub fn set_session_preparing(&self, session: SessionId, is_preparing: bool) {
        if let Some(lobby) = lock(&self.state).lobbies.get_mut(&session) {
            lobby.is_preparing = is_preparing;
        }
    }

    /// Whether co-hosts may open and start tables of the campaign (the delegation to start or
    /// pause sessions).
    pub fn set_co_hosts_can_start(&self, campaign: CampaignId, is_allowed: bool) {
        if let Some(campaign) = lock(&self.state).campaigns.get_mut(&campaign) {
            campaign.settings.co_hosts_can_start = is_allowed;
        }
    }

    /// Creates an active campaign of `SEEDED_SEATS` seats hosted by `host` and returns its id.
    /// Like every campaign Play now creates, it plays a catalog adventure: the first that seats
    /// that many, so its settings are valid as seeded.
    pub fn seed_campaign(&self, host: &Actor, name: &str) -> CampaignId {
        const SEEDED_SEATS: u8 = 4;
        let now_ms = self.clock.now_ms();
        let adventure = super::campaigns_rules::bundled_catalog()
            .expect("the bundled adventure catalog loads")
            .adventures()
            .iter()
            .find(|adventure| {
                u32::from(SEEDED_SEATS) >= adventure.seats.minimum
                    && u32::from(SEEDED_SEATS) <= adventure.seats.maximum
            })
            .map(|adventure| adventure.id.clone())
            .expect("a bundled adventure seats the seeded campaign");
        let mut state = lock(&self.state);
        let campaign =
            state.create_campaign(host, name, SEEDED_SEATS, ContentRating::Teen, false, now_ms);
        if let Some(created) = state.campaigns.get_mut(&campaign) {
            created.settings.adventure_id = Some(adventure);
        }
        campaign
    }

    pub fn seed_member(&self, campaign: CampaignId, member: &Actor, role: CampaignRole) {
        if let Some(campaign) = lock(&self.state).campaigns.get_mut(&campaign) {
            campaign.members.push(Member {
                account: member.account,
                name: member.display_name.clone(),
                role,
            });
        }
    }

    /// Opens the campaign's lobby as its host.
    pub fn seed_lobby(&self, campaign: CampaignId) -> Option<SessionId> {
        lock(&self.state).open_lobby_for(campaign)
    }

    /// Creates an invitation the way the host would and returns its once-shown link.
    pub fn seed_invitation(&self, campaign: CampaignId, kind: InvitationKind) -> Option<String> {
        let now_ms = self.clock.now_ms();
        lock(&self.state).add_invitation(campaign, kind, now_ms, &self.origin)
    }

    pub fn seed_join_request(&self, campaign: CampaignId, requester: &Actor) {
        let now_ms = self.clock.now_ms();
        lock(&self.state).add_request(campaign, requester, now_ms);
    }

    /// Seeds one finished or running play session in an account's history.
    pub fn seed_play_session(&self, account: AccountId, row: PlaySessionRow) {
        let mut state = lock(&self.state);
        state.play_sessions.push((account, row));
        state
            .play_sessions
            .sort_by_key(|(_, row)| std::cmp::Reverse(row.started_at_ms));
    }

    /// The room code of a campaign that takes join requests by code.
    pub fn room_code(&self, campaign: CampaignId) -> Option<String> {
        lock(&self.state)
            .campaigns
            .get(&campaign)
            .and_then(|campaign| campaign.room_code.clone())
    }
}

impl CampaignDirectory for FakeCampaigns {
    async fn play_now_campaign(
        &self,
        who: &Actor,
        operation: OperationId,
        adventure: Option<&str>,
    ) -> PortResult<CampaignId> {
        self.run(|state, _, now_ms| {
            if let Some(Receipt::Joined(campaign)) = state.receipts.replay(who.account, operation) {
                return Ok(campaign);
            }
            let catalog = super::campaigns_rules::bundled_catalog()?;
            let chosen = match adventure {
                Some(id) => catalog.get(id).ok_or(PortError::Forbidden)?,
                None => catalog.default_adventure(),
            };
            let mut settings = super::campaigns_rules::default_draft();
            settings.name = chosen.title.clone();
            settings.adventure_id = Some(chosen.id.clone());
            // Hosted play stays Mature, as the real service does.
            settings.content_rating = Some(ContentRating::Mature);
            settings.seat_count =
                u8::try_from(chosen.seats.maximum).map_err(|_| PortError::Unavailable)?;
            settings.pace = df_account_app::wire::PacePreset::Immersive;
            settings.join_mode = df_account_app::wire_campaign::JoinMode::LinkAndRoomCode;
            let campaign = state.create_campaign(
                who,
                &settings.name,
                settings.seat_count,
                settings.content_rating.ok_or(PortError::Unavailable)?,
                true,
                now_ms,
            );
            if let Some(created) = state.campaigns.get_mut(&campaign) {
                created.settings = settings;
            }
            state
                .receipts
                .record(who.account, operation, Receipt::Joined(campaign));
            Ok(campaign)
        })
    }

    async fn bind_replacement(
        &self,
        who: &Actor,
        operation: OperationId,
        old_session: SessionId,
        adventure_id: &str,
        campaign: CampaignId,
    ) -> PortResult<ReplacementBinding> {
        let request = format!(
            "{adventure_id}|{}",
            crate::app_api::ids::hex(old_session.as_bytes())
        );
        let mut bindings = lock(&self.bindings);
        let (stored, binding) = bindings.entry((who.account, operation)).or_insert((
            request.clone(),
            ReplacementBinding {
                campaign,
                opened: None,
                had_session: false,
            },
        ));
        if *stored == request {
            Ok(ReplacementBinding {
                had_session: binding.opened.is_some(),
                ..*binding
            })
        } else {
            Err(PortError::Forbidden)
        }
    }

    async fn replacement(
        &self,
        who: &Actor,
        operation: OperationId,
        old_session: SessionId,
        adventure_id: &str,
    ) -> PortResult<Option<ReplacementBinding>> {
        let request = format!(
            "{adventure_id}|{}",
            crate::app_api::ids::hex(old_session.as_bytes())
        );
        match lock(&self.bindings).get(&(who.account, operation)) {
            None => Ok(None),
            Some((stored, binding)) if *stored == request => Ok(Some(ReplacementBinding {
                had_session: binding.opened.is_some(),
                ..*binding
            })),
            Some(_) => Err(PortError::Forbidden),
        }
    }

    async fn replacement_opened(
        &self,
        who: &Actor,
        operation: OperationId,
        _old_session: SessionId,
        _adventure_id: &str,
        session: SessionId,
    ) -> PortResult<()> {
        match lock(&self.bindings).get_mut(&(who.account, operation)) {
            Some((_, binding)) => {
                binding.opened.get_or_insert(session);
                Ok(())
            }
            None => Err(PortError::NotFound),
        }
    }

    async fn lists_adventure(&self, adventure_id: &str) -> PortResult<bool> {
        Ok(super::campaigns_rules::bundled_catalog()?
            .get(adventure_id)
            .is_some())
    }

    async fn hosted_table(&self, who: &Actor) -> PortResult<Option<HostedTable>> {
        self.run(|state, _, _| {
            let mut tables = Vec::new();
            for found in state.campaigns.values() {
                let hosts = found.members.iter().any(|member| {
                    member.account == who.account && member.role == CampaignRole::Host
                });
                let Some(session) = found.live_session.filter(|_| hosts) else {
                    continue;
                };
                tables.push(HostedTable {
                    campaign: found.id,
                    session,
                    has_started: state
                        .lobbies
                        .get(&session)
                        .is_some_and(|lobby| lobby.has_started),
                });
            }
            tables.sort_by_key(|table| !table.has_started);
            Ok(tables.first().copied())
        })
    }

    async fn discard_new_campaign(&self, who: &Actor, campaign: CampaignId) -> PortResult<()> {
        self.run(|state, _, _| {
            let (found, me) = state.membership(who, campaign)?;
            if !me.can_manage() || found.live_session.is_some() {
                return Err(PortError::Forbidden);
            }
            state.campaigns.remove(&campaign);
            Ok(())
        })
    }

    async fn campaign_settings(
        &self,
        who: &Actor,
        campaign: CampaignId,
    ) -> PortResult<df_account_app::wire_campaign::CampaignSettingsView> {
        self.run(|state, _, _| {
            let (found, me) = state.membership(who, campaign)?;
            Ok(df_account_app::wire_campaign::CampaignSettingsView {
                draft: found.settings.clone(),
                catalog: State::wizard_catalog()?,
                can_edit: me.role == CampaignRole::Host,
            })
        })
    }

    async fn save_campaign_settings(
        &self,
        who: &Actor,
        campaign: CampaignId,
        draft: CampaignDraft,
    ) -> PortResult<df_account_app::wire_campaign::CampaignSettingsView> {
        self.run(|state, _, _| {
            let (_, me) = state.membership(who, campaign)?;
            if me.role != CampaignRole::Host {
                return Err(PortError::Forbidden);
            }
            super::campaigns_rules::validate_settings(&draft)?;
            let rating = draft.content_rating.ok_or(PortError::Refused(
                df_account_app::wire::Refusal::ContentRatingRequired,
            ))?;
            let found = state.managed(who, campaign)?;
            if draft.seat_count < super::campaigns_rules::seated(found) {
                return Err(PortError::Refused(
                    df_account_app::wire::Refusal::SeatsOutOfRange,
                ));
            }
            found.name = draft.name.trim().to_owned();
            found.rating = rating;
            found.seats = draft.seat_count;
            if draft.join_mode == df_account_app::wire_campaign::JoinMode::LinkAndRoomCode {
                if found.room_code.is_none() {
                    found.room_code = Some(fresh_code());
                }
            } else {
                found.room_code = None;
            }
            found.settings = draft;
            state.last_ratings.insert(who.account, rating);
            Ok(())
        })?;
        self.campaign_settings(who, campaign).await
    }

    async fn launcher_settings(
        &self,
        who: &Actor,
        campaign: CampaignId,
    ) -> PortResult<df_account_app::wire_campaign::LauncherSettingsView> {
        self.run(|state, _, _| {
            let (found, me) = state.membership(who, campaign)?;
            Ok(df_account_app::wire_campaign::LauncherSettingsView {
                settings: found.launcher.clone(),
                can_edit: me.role == CampaignRole::Host,
            })
        })
    }

    async fn save_launcher_settings(
        &self,
        who: &Actor,
        campaign: CampaignId,
        settings: df_account_app::wire_campaign::LauncherSettings,
    ) -> PortResult<df_account_app::wire_campaign::LauncherSettingsView> {
        self.run(|state, _, _| {
            let (found, me) = state.membership(who, campaign)?;
            if me.role != CampaignRole::Host {
                return Err(PortError::Forbidden);
            }
            // Before the game only: which settings may change mid-game is the owner's open
            // question (#2021), so none do yet.
            let has_started = found
                .live_session
                .and_then(|session| state.lobbies.get(&session))
                .is_some_and(|lobby| lobby.has_started);
            if has_started {
                return Err(PortError::Forbidden);
            }
            state.managed(who, campaign)?.launcher = settings;
            Ok(())
        })?;
        self.launcher_settings(who, campaign).await
    }

    async fn dashboard(&self, who: &Actor) -> PortResult<DashboardView> {
        self.run(|state, _, _| state.dashboard(who))
    }

    async fn play_sessions(
        &self,
        account: AccountId,
        cursor: Option<&str>,
    ) -> PortResult<PlaySessionsView> {
        let start = match cursor {
            None => 0,
            Some(text) => text.parse::<usize>().map_err(|_| PortError::NotFound)?,
        };
        self.run(|state, _, _| {
            let rows: Vec<PlaySessionRow> = state
                .play_sessions
                .iter()
                .filter(|(owner, _)| *owner == account)
                .map(|(_, row)| row.clone())
                .collect();
            let page: Vec<PlaySessionRow> = rows.iter().skip(start).take(20).cloned().collect();
            let end = start + page.len();
            Ok(PlaySessionsView {
                next_cursor: (end < rows.len()).then(|| end.to_string()),
                sessions: page,
            })
        })
    }

    async fn funding_targets(&self, account: AccountId) -> PortResult<Vec<FundingTarget>> {
        self.run(|state, _, _| Ok(state.funding_targets(account)))
    }

    async fn closure_blockers(&self, account: AccountId) -> PortResult<Vec<String>> {
        self.run(|state, _, _| Ok(state.hosted_names(account)))
    }

    async fn campaign(&self, who: &Actor, campaign: CampaignId) -> PortResult<CampaignOverview> {
        self.run(|state, _, _| state.overview(who, campaign))
    }

    async fn create_invitation(
        &self,
        who: &Actor,
        campaign: CampaignId,
        kind: InvitationKind,
        operation: OperationId,
    ) -> PortResult<InvitationCreated> {
        self.run(|state, fake, now_ms| {
            state.create_invitation(who, campaign, kind, operation, now_ms, &fake.origin)
        })
    }

    async fn revoke_invitation(
        &self,
        who: &Actor,
        campaign: CampaignId,
        invitation_id: &str,
    ) -> PortResult<CampaignOverview> {
        self.run(|state, _, _| state.revoke_invitation(who, campaign, invitation_id))
    }

    async fn rotate_code(&self, who: &Actor, campaign: CampaignId) -> PortResult<CampaignOverview> {
        self.run(|state, _, _| state.rotate_code(who, campaign))
    }

    async fn decide_join_request(
        &self,
        who: &Actor,
        campaign: CampaignId,
        request_id: &str,
        decision: RequestDecision,
    ) -> PortResult<CampaignOverview> {
        self.run(|state, _, _| state.decide_request(who, campaign, request_id, decision))
    }

    async fn leave(&self, who: &Actor, campaign: CampaignId) -> PortResult<()> {
        self.run(|state, _, _| state.leave(who, campaign))
    }

    async fn open_lobby(&self, who: &Actor, campaign: CampaignId) -> PortResult<SessionId> {
        let session = self.run(|state, _, _| state.open_lobby_as(who, campaign))?;
        lock(&lock(&self.ledger))
            .opened
            .push((who.account, session));
        Ok(session)
    }

    async fn open_play_now_lobby(
        &self,
        who: &Actor,
        campaign: CampaignId,
    ) -> PortResult<SessionId> {
        // One decision under the state lock, as the owner decides it under the campaign lock.
        let session = self.run(|state, _, _| {
            let (found, _) = state.membership(who, campaign)?;
            if found.live_session.is_none() && found.had_session {
                return Err(PortError::Refused(
                    df_account_app::wire::Refusal::TableWithdrawn,
                ));
            }
            state.open_lobby_as(who, campaign)
        })?;
        lock(&lock(&self.ledger))
            .opened
            .push((who.account, session));
        Ok(session)
    }

    async fn lobby(&self, who: &Actor, session: SessionId) -> PortResult<LobbyView> {
        self.run(|state, _, _| state.lobby_view(who, session))
    }

    async fn join_preview(&self, token: &str) -> PortResult<InvitePreview> {
        self.run(|state, _, now_ms| state.preview_invitation(token, now_ms).map(|found| found.1))
    }

    async fn join_accept(
        &self,
        who: &Actor,
        token: &str,
        operation: OperationId,
    ) -> PortResult<CampaignId> {
        self.run(|state, _, now_ms| state.accept_invitation(who, token, operation, now_ms))
    }

    async fn code_lookup(&self, who: &Actor, code: &str) -> PortResult<InvitePreview> {
        self.run(|state, _, _| state.lookup_code(who, code).map(|found| found.1))
    }

    async fn code_request(
        &self,
        who: &Actor,
        code: &str,
        operation: OperationId,
    ) -> PortResult<JoinRequested> {
        self.run(|state, _, now_ms| state.request_by_code(who, code, operation, now_ms))
    }
}

/// `ABCD-EFGH` style code from random hex digits (the real directory uses an unambiguous alphabet).
pub(super) fn fresh_code() -> String {
    let digits = fresh_hex().to_ascii_uppercase();
    format!("{}-{}", &digits[..4], &digits[4..8])
}
