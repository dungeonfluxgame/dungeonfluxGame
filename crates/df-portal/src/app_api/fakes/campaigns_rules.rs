//! The membership, draft and lobby rules of the fake campaign directory (TODO(S1)).

use df_account_app::wire_campaign::FundingNote;
use df_account_app::{
    wire::{ErrorCode, PacePreset, PresetOffer, Refusal},
    wire_campaign::{
        CampaignCard, CampaignDraft, CampaignOverview, CampaignRole, ContentRating, DashboardView,
        FundingModel, HeroChoice, InvitationRow, JoinMode, JoinRequestRow, LobbyMember, LobbyView,
        MemberRow, PictureDefault, Reason, RoomCodeState, StartBlocker, WizardCatalog,
    },
};
use df_types::{AccountId, CampaignId, SessionId};

use super::{
    campaigns::{Campaign, Lobby, Member, State, fresh_code},
    fresh_hex,
};
use crate::app_api::{
    ids::hex,
    ports::{Actor, FundingTarget, PortError, PortResult, TablePhase, TableScope},
};

const MAXIMUM_SEATS: u8 = 6;
const LOBBY_POLL_SECONDS: u32 = 3;
const CUSTOM_MINIMUM_CENTS_PER_HOUR: u32 = 100;
const CUSTOM_MAXIMUM_CENTS_PER_HOUR: u32 = 5_000;

const fn code_for(reason: Reason) -> ErrorCode {
    match reason {
        Reason::Expired
        | Reason::Revoked
        | Reason::Exhausted
        | Reason::NoLongerValid
        | Reason::NotTakingRequests => ErrorCode::NotFound,
        Reason::Full
        | Reason::ContributorsFull
        | Reason::AlreadyJoined
        | Reason::RequestsFull
        | Reason::AllowBackFirst
        | Reason::DisplayLimit => ErrorCode::Invalid,
        Reason::StaleRevision
        | Reason::NotOpenable
        | Reason::IntentOpen
        | Reason::OperationReused => ErrorCode::StaleForm,
        Reason::AccountClosing | Reason::NotManager | Reason::NotFunded => ErrorCode::Forbidden,
        Reason::EmailUnverified => ErrorCode::NotVerified,
    }
}

pub(super) const fn because(reason: Reason) -> PortError {
    PortError::Because(code_for(reason), reason)
}

pub(super) fn default_draft() -> CampaignDraft {
    CampaignDraft {
        name: String::new(),
        adventure_id: None,
        content_rating: None,
        seat_count: 4,
        hero_choice: HeroChoice::InLobby,
        has_voice: true,
        pictures: PictureDefault::Automatic,
        pace: PacePreset::Story,
        custom_ceiling_cents_per_hour: None,
        co_hosts_can_invite: false,
        co_hosts_can_start: true,
        co_hosts_can_export: false,
        join_mode: JoinMode::LinkOnly,
        funding: FundingModel::Sponsor,
    }
}

/// The launcher settings a new campaign starts with in the fake: the full table, with video (the
/// costly part) off until the host turns it on.
pub(super) fn default_launcher_settings() -> df_account_app::wire_campaign::LauncherSettings {
    use df_account_app::wire_campaign::{PictureQuality, StoryTone, ViolenceDescription};
    df_account_app::wire_campaign::LauncherSettings {
        storyteller: true,
        story_memory: true,
        music: true,
        talk_to_characters: true,
        choice_hints: true,
        picture_quality: PictureQuality::Medium,
        scene_video: false,
        tone: StoryTone::Heroic,
        humour: 1,
        violence: ViolenceDescription::Implied,
        novice_help: false,
        lines: Vec::new(),
        veils: Vec::new(),
    }
}

impl State {
    pub(super) fn create_campaign(
        &mut self,
        host: &Actor,
        name: &str,
        seats: u8,
        rating: ContentRating,
        has_room_code: bool,
        now_ms: u64,
    ) -> CampaignId {
        let id = loop {
            if let Ok(id) = CampaignId::from_hex(&fresh_hex()) {
                break id;
            }
        };
        self.campaigns.insert(
            id,
            Campaign {
                id,
                name: name.to_owned(),
                settings: CampaignDraft {
                    name: name.to_owned(),
                    content_rating: Some(rating),
                    seat_count: seats,
                    ..default_draft()
                },
                launcher: default_launcher_settings(),
                members: vec![Member {
                    account: host.account,
                    name: host.display_name.clone(),
                    role: CampaignRole::Host,
                }],
                invitations: Vec::new(),
                requests: Vec::new(),
                room_code: has_room_code.then(fresh_code),
                seats,
                rating,
                live_session: None,
                had_session: false,
                last_saved_at_ms: Some(now_ms),
            },
        );
        id
    }

    /// The campaign and the caller's membership; anything else is `not_found`.
    pub(super) fn membership(
        &self,
        who: &Actor,
        campaign: CampaignId,
    ) -> PortResult<(&Campaign, &Member)> {
        let found = self.campaigns.get(&campaign).ok_or(PortError::NotFound)?;
        let member = found
            .members
            .iter()
            .find(|member| member.account == who.account)
            .ok_or(PortError::NotFound)?;
        Ok((found, member))
    }

    pub(super) fn managed(
        &mut self,
        who: &Actor,
        campaign: CampaignId,
    ) -> PortResult<&mut Campaign> {
        let (_, member) = self.membership(who, campaign)?;
        if !member.can_manage() {
            return Err(PortError::Forbidden);
        }
        self.campaigns.get_mut(&campaign).ok_or(PortError::NotFound)
    }

    pub(super) fn dashboard(&self, who: &Actor) -> PortResult<DashboardView> {
        let mut campaigns: Vec<CampaignCard> = self
            .campaigns
            .values()
            .filter_map(|campaign| {
                let member = campaign
                    .members
                    .iter()
                    .find(|member| member.account == who.account)?;
                Some(CampaignCard {
                    campaign_id: hex(campaign.id.as_bytes()),
                    name: campaign.name.clone(),
                    role: member.role,
                    host_name: host_name(campaign),
                    party_size: seated(campaign),
                    last_played_at_ms: None,
                    last_saved_at_ms: campaign.last_saved_at_ms,
                    live_session_id: campaign.live_session.map(|id| hex(id.as_bytes())),
                    is_archived: false,
                })
            })
            .collect();
        campaigns.sort_by(|left, right| left.name.cmp(&right.name));
        Ok(DashboardView {
            campaigns,
            adventures: crate::app_api::adventures::options(&bundled_catalog()?)?,
            can_create: who.is_verified,
        })
    }

    pub(super) fn funding_targets(&self, account: AccountId) -> Vec<FundingTarget> {
        let mut targets: Vec<FundingTarget> = self
            .campaigns
            .values()
            .filter_map(|campaign| {
                let member = campaign
                    .members
                    .iter()
                    .find(|member| member.account == account)?;
                Some(FundingTarget {
                    campaign: campaign.id,
                    name: campaign.name.clone(),
                    can_choose_pace: member.role == CampaignRole::Host,
                    live_session: campaign.live_session,
                })
            })
            .collect();
        targets.sort_by(|left, right| left.name.cmp(&right.name));
        targets
    }

    pub(super) fn hosted_names(&self, account: AccountId) -> Vec<String> {
        self.campaigns
            .values()
            .filter(|campaign| {
                campaign
                    .members
                    .iter()
                    .any(|member| member.account == account && member.role == CampaignRole::Host)
            })
            .map(|campaign| campaign.name.clone())
            .collect()
    }

    pub(super) fn wizard_catalog() -> PortResult<WizardCatalog> {
        Ok(WizardCatalog {
            adventures: crate::app_api::adventures::options(&bundled_catalog()?)?,
            maximum_seats: MAXIMUM_SEATS,
            presets: [
                (PacePreset::Story, Some(300)),
                (PacePreset::Immersive, Some(800)),
                (PacePreset::Cinematic, Some(2_000)),
                (PacePreset::Custom, None),
            ]
            .map(|(preset, ceiling_cents_per_hour)| PresetOffer {
                preset,
                ceiling_cents_per_hour,
            })
            .to_vec(),
            is_proposed_pricing: true,
            custom_minimum_cents_per_hour: CUSTOM_MINIMUM_CENTS_PER_HOUR,
            custom_maximum_cents_per_hour: CUSTOM_MAXIMUM_CENTS_PER_HOUR,
        })
    }

    pub(super) fn overview(
        &self,
        who: &Actor,
        campaign: CampaignId,
    ) -> PortResult<CampaignOverview> {
        let (found, me) = self.membership(who, campaign)?;
        let manages = me.can_manage();
        Ok(CampaignOverview {
            campaign_id: hex(found.id.as_bytes()),
            name: found.name.clone(),
            my_role: me.role,
            can_invite: manages,
            can_open_lobby: manages && found.live_session.is_none(),
            members: found
                .members
                .iter()
                .map(|member| MemberRow {
                    display_name: member.name.clone(),
                    role: member.role,
                    is_me: member.account == who.account,
                })
                .collect(),
            invitations: if manages {
                found
                    .invitations
                    .iter()
                    .filter(|invitation| !invitation.is_revoked)
                    .map(|invitation| InvitationRow {
                        invitation_id: invitation.id.clone(),
                        kind: invitation.kind,
                        uses: invitation.uses,
                        maximum_uses: invitation.maximum_uses,
                        expires_at_ms: invitation.expires_at_ms,
                    })
                    .collect()
            } else {
                Vec::new()
            },
            join_requests: if manages {
                found
                    .requests
                    .iter()
                    .map(|request| JoinRequestRow {
                        request_id: request.id.clone(),
                        display_name: request.name.clone(),
                        requested_at_ms: request.requested_at_ms,
                    })
                    .collect()
            } else {
                Vec::new()
            },
            room_code: match (&found.room_code, manages) {
                (Some(code), true) => RoomCodeState::Active { code: code.clone() },
                _ => RoomCodeState::Off,
            },
            live_session_id: found.live_session.map(|id| hex(id.as_bytes())),
            last_saved_at_ms: found.last_saved_at_ms,
            storage: df_account_app::wire_campaign::StorageView::Known {
                committed_bytes: 0,
                reserved_bytes: 0,
            },
        })
    }

    pub(super) fn leave(&mut self, who: &Actor, campaign: CampaignId) -> PortResult<()> {
        let (_, me) = self.membership(who, campaign)?;
        if me.role == CampaignRole::Host {
            return Err(PortError::Forbidden);
        }
        let found = self
            .campaigns
            .get_mut(&campaign)
            .ok_or(PortError::NotFound)?;
        found.members.retain(|member| member.account != who.account);
        Ok(())
    }

    pub(super) fn open_lobby_for(&mut self, campaign: CampaignId) -> Option<SessionId> {
        let found = self.campaigns.get_mut(&campaign)?;
        if let Some(live) = found.live_session {
            return Some(live);
        }
        let session = SessionId::from_hex(&fresh_hex()).ok()?;
        found.live_session = Some(session);
        found.had_session = true;
        self.lobbies.insert(
            session,
            Lobby {
                campaign,
                has_started: false,
                is_preparing: false,
            },
        );
        Some(session)
    }

    pub(super) fn open_lobby_as(
        &mut self,
        who: &Actor,
        campaign: CampaignId,
    ) -> PortResult<SessionId> {
        self.managed(who, campaign)?;
        if self.fail_next_open {
            self.fail_next_open = false;
            return Err(PortError::Unavailable);
        }
        self.open_lobby_for(campaign).ok_or(PortError::Unavailable)
    }

    /// The lobby and its campaign, for a caller who is a member of that campaign.
    pub(super) fn lobby_for(
        &self,
        who: &Actor,
        session: SessionId,
    ) -> PortResult<(&Lobby, &Campaign, &Member)> {
        let lobby = self.lobbies.get(&session).ok_or(PortError::NotFound)?;
        let (campaign, member) = self.membership(who, lobby.campaign)?;
        Ok((lobby, campaign, member))
    }

    pub(super) fn lobby_view(&self, who: &Actor, session: SessionId) -> PortResult<LobbyView> {
        let (lobby, campaign, me) = self.lobby_for(who, session)?;
        let seated_members: Vec<&Member> = campaign
            .members
            .iter()
            .filter(|member| member.has_seat())
            .collect();
        let mut start_blockers = Vec::new();
        if lobby.has_started {
            start_blockers.push(StartBlocker::SessionNotInLobby);
        }
        if seated_members.is_empty() {
            start_blockers.push(StartBlocker::NoSeatedMembers);
        }
        Ok(LobbyView {
            session_id: hex(session.as_bytes()),
            campaign_id: hex(campaign.id.as_bytes()),
            campaign_name: campaign.name.clone(),
            can_manage: me.can_start(campaign),
            start_blockers,
            members: seated_members
                .iter()
                .map(|member| LobbyMember {
                    display_name: member.name.clone(),
                    is_me: member.account == who.account,
                })
                .collect(),
            funding_note: FundingNote::NoChargeUntilHostStarts,
            has_started: lobby.has_started,
            poll_seconds: LOBBY_POLL_SECONDS,
        })
    }

    /// What the session page needs, for a member of the session's campaign. An ended session
    /// answers with its stop, not with "not found".
    pub(super) fn table_scope(&self, who: &Actor, session: SessionId) -> PortResult<TableScope> {
        if let Some(campaign) = self.ended.get(&session) {
            let (found, me) = self.membership(who, *campaign)?;
            return Ok(TableScope {
                campaign: found.id,
                campaign_name: found.name.clone(),
                phase: TablePhase::Ended,
                can_manage: me.can_start(found),
                poll_seconds: LOBBY_POLL_SECONDS,
            });
        }
        let (lobby, campaign, me) = self.lobby_for(who, session)?;
        Ok(TableScope {
            campaign: campaign.id,
            campaign_name: campaign.name.clone(),
            phase: if lobby.has_started {
                TablePhase::Playing
            } else if lobby.is_preparing {
                TablePhase::Preparing
            } else {
                TablePhase::Lobby
            },
            can_manage: me.can_start(campaign),
            poll_seconds: LOBBY_POLL_SECONDS,
        })
    }
}

pub(super) fn seated(campaign: &Campaign) -> u8 {
    let count = campaign
        .members
        .iter()
        .filter(|member| member.has_seat())
        .count();
    u8::try_from(count).unwrap_or(u8::MAX)
}

/// The product catalog, which the preview fakes offer and validate against.
pub(super) fn bundled_catalog() -> PortResult<df_campaign::catalog::AdventureCatalog> {
    Ok(df_campaign::fakes::product_catalog())
}

pub(super) fn host_name(campaign: &Campaign) -> String {
    campaign
        .members
        .iter()
        .find(|member| member.role == CampaignRole::Host)
        .map_or_else(String::new, |member| member.name.clone())
}

pub(super) fn validate_settings(draft: &CampaignDraft) -> PortResult<()> {
    let catalog = State::wizard_catalog()?;
    let adventure = catalog
        .adventures
        .iter()
        .find(|adventure| Some(&adventure.adventure_id) == draft.adventure_id.as_ref())
        .ok_or(PortError::Refused(Refusal::AdventureRequired))?;
    let rating = draft
        .content_rating
        .ok_or(PortError::Refused(Refusal::ContentRatingRequired))?;
    if !adventure.ratings.contains(&rating) {
        return Err(PortError::Refused(Refusal::ContentRatingRequired));
    }
    if draft.name.trim().is_empty() {
        return Err(PortError::Refused(Refusal::CampaignNameRequired));
    }
    if draft.name.trim().chars().count() > 60 {
        return Err(PortError::Refused(Refusal::CampaignNameTooLong));
    }
    if !(adventure.min_seats..=adventure.max_seats.min(MAXIMUM_SEATS)).contains(&draft.seat_count) {
        return Err(PortError::Refused(Refusal::SeatsOutOfRange));
    }
    if draft.pace == PacePreset::Custom {
        if !draft.custom_ceiling_cents_per_hour.is_some_and(|amount| {
            (CUSTOM_MINIMUM_CENTS_PER_HOUR..=CUSTOM_MAXIMUM_CENTS_PER_HOUR).contains(&amount)
        }) {
            return Err(PortError::Refused(Refusal::CeilingOutOfRange));
        }
    } else if draft.custom_ceiling_cents_per_hour.is_some() {
        return Err(PortError::Refused(Refusal::CeilingOutOfRange));
    }
    Ok(())
}
