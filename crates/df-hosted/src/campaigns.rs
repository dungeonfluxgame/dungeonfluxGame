//! Native account API adapters; missing owner contracts refuse without changing state.

use df_account_app::{
    wire::PlaySessionsView,
    wire_campaign::{
        CampaignDraft, CampaignOverview, CampaignRole, DashboardView, InvitationCreated,
        InvitationKind, InvitePreview, JoinRequested, LobbyView,
    },
};
use df_campaign::{
    service::{CampaignService, Ports as ServicePorts},
    store::*,
};
use df_portal::app_api::ports::*;
use df_types::{AccountId, CampaignId, OperationId, SessionId};

pub(crate) struct Campaigns<
    S: crate::campaign_media::CampaignStorage = crate::campaign_media::Storage,
> {
    service: CampaignService<Owners>,
    sessions: crate::campaign_sessions::Sessions,
    storage: S,
}
struct Owners;

impl ServicePorts for Owners {
    type Store = crate::campaign_store::PgCampaignStore;
    type Accounts = crate::campaign_accounts::Accounts;
    type Sessions = crate::campaign_sessions::Sessions;
    type Funding = crate::campaign_funding::Funding;
    type Time = df_campaign::clock::SystemClock;
}

impl<S: crate::campaign_media::CampaignStorage> Campaigns<S> {
    async fn campaign_of(&self, session: SessionId) -> PortResult<CampaignId> {
        self.sessions
            .session(session)
            .await
            .map_err(|_| PortError::Unavailable)?
            .map(|facts| facts.campaign)
            .ok_or(PortError::NotFound)
    }

    pub(crate) fn new(
        store: crate::campaign_store::PgCampaignStore,
        accounts: crate::campaign_accounts::Accounts,
        keys: df_campaign::service::ServiceKeys,
        sessions: crate::campaign_sessions::Sessions,
        funding: crate::campaign_funding::Funding,
        catalog: df_campaign::catalog::AdventureCatalog,
        storage: S,
    ) -> Self {
        Self {
            service: CampaignService::new(
                store,
                accounts,
                sessions.clone(),
                funding,
                df_campaign::clock::SystemClock,
                df_campaign::service::ServiceSettings {
                    tunables: df_campaign::config::Tunables::default(),
                    catalog,
                    keys,
                },
            ),
            sessions,
            storage,
        }
    }
}

fn failure(error: df_campaign::errors::Failure) -> PortError {
    match error {
        df_campaign::errors::Failure::Store(df_campaign::errors::StoreError::Unknown) => {
            PortError::UnknownOutcome
        }
        df_campaign::errors::Failure::Store(df_campaign::errors::StoreError::TableOpen) => {
            PortError::Refused(df_account_app::wire::Refusal::TableAlreadyOpen)
        }
        df_campaign::errors::Failure::Store(df_campaign::errors::StoreError::PriceChanged) => {
            PortError::Refused(df_account_app::wire::Refusal::PriceChanged)
        }
        df_campaign::errors::Failure::Store(
            df_campaign::errors::StoreError::InsufficientCredit,
        ) => PortError::Refused(df_account_app::wire::Refusal::InsufficientCredit),
        // Consent is recorded by the Play now press itself; reloading the quote and pressing again
        // is the whole recovery, as for a changed price.
        df_campaign::errors::Failure::Store(df_campaign::errors::StoreError::ConsentRequired) => {
            PortError::Refused(df_account_app::wire::Refusal::PriceChanged)
        }
        df_campaign::errors::Failure::Store(_) => PortError::Unavailable,
        df_campaign::errors::Failure::Refused(df_campaign::errors::Refusal::PlayNowWithdrawn) => {
            PortError::Refused(df_account_app::wire::Refusal::TableWithdrawn)
        }
        df_campaign::errors::Failure::Refused(df_campaign::errors::Refusal::NotFound) => {
            PortError::NotFound
        }
        df_campaign::errors::Failure::Refused(
            df_campaign::errors::Refusal::AdventureUnavailable,
        ) => PortError::Refused(df_account_app::wire::Refusal::AdventureUnavailable),
        df_campaign::errors::Failure::Refused(_) => PortError::Forbidden,
    }
}

impl<S: crate::campaign_media::CampaignStorage> CampaignDirectory for Campaigns<S> {
    async fn play_now_campaign(
        &self,
        who: &Actor,
        operation: OperationId,
        adventure: Option<&str>,
    ) -> PortResult<CampaignId> {
        self.service
            .play_now(who.account, operation, adventure)
            .await
            .map(|campaign| campaign.id)
            .map_err(failure)
    }

    async fn bind_replacement(
        &self,
        who: &Actor,
        operation: OperationId,
        old_session: SessionId,
        adventure_id: &str,
        campaign: CampaignId,
    ) -> PortResult<df_portal::app_api::ports::ReplacementBinding> {
        self.service
            .bind_replacement(who.account, operation, old_session, adventure_id, campaign)
            .await
            .map(|bound| df_portal::app_api::ports::ReplacementBinding {
                campaign: bound.campaign,
                opened: bound.opened,
                had_session: bound.had_session,
            })
            .map_err(failure)
    }

    async fn replacement(
        &self,
        who: &Actor,
        operation: OperationId,
        old_session: SessionId,
        adventure_id: &str,
    ) -> PortResult<Option<df_portal::app_api::ports::ReplacementBinding>> {
        Ok(self
            .service
            .replacement(who.account, operation, old_session, adventure_id)
            .await
            .map_err(failure)?
            .map(|bound| df_portal::app_api::ports::ReplacementBinding {
                campaign: bound.campaign,
                opened: bound.opened,
                had_session: bound.had_session,
            }))
    }

    async fn replacement_opened(
        &self,
        who: &Actor,
        operation: OperationId,
        old_session: SessionId,
        adventure_id: &str,
        session: SessionId,
    ) -> PortResult<()> {
        self.service
            .replacement_opened(who.account, operation, old_session, adventure_id, session)
            .await
            .map_err(failure)
    }

    async fn lists_adventure(&self, adventure_id: &str) -> PortResult<bool> {
        Ok(self.service.catalog().get(adventure_id).is_some())
    }

    async fn hosted_table(&self, who: &Actor) -> PortResult<Option<HostedTable>> {
        Ok(self
            .service
            .hosted_table(who.account)
            .await
            .map_err(failure)?
            .map(|table| HostedTable {
                campaign: table.campaign,
                session: table.session,
                has_started: !matches!(
                    table.phase,
                    df_campaign::store::SessionPhase::Lobby
                        | df_campaign::store::SessionPhase::Ended
                ),
            }))
    }

    async fn discard_new_campaign(&self, who: &Actor, campaign: CampaignId) -> PortResult<()> {
        // The store decides under the campaign lock that no session was ever opened.
        self.service
            .discard_unopened(who.account, campaign)
            .await
            .map_err(failure)
    }

    async fn campaign_settings(
        &self,
        who: &Actor,
        campaign: CampaignId,
    ) -> PortResult<df_account_app::wire_campaign::CampaignSettingsView> {
        let view = self
            .service
            .overview(who.account, campaign)
            .await
            .map_err(failure)?;
        Ok(df_account_app::wire_campaign::CampaignSettingsView {
            draft: super::campaign_views::settings(&view)?,
            catalog: super::campaign_views::catalog(self.service.catalog())?,
            can_edit: view.can_edit_settings,
        })
    }

    async fn save_campaign_settings(
        &self,
        who: &Actor,
        campaign: CampaignId,
        draft: CampaignDraft,
    ) -> PortResult<df_account_app::wire_campaign::CampaignSettingsView> {
        let update = super::campaign_views::settings_update(draft, who.account)?;
        self.service
            .update_settings(who.account, campaign, update)
            .await
            .map_err(failure)?;
        self.campaign_settings(who, campaign).await
    }

    async fn dashboard(&self, who: &Actor) -> PortResult<DashboardView> {
        let dashboard = self.service.dashboard(who.account).await.map_err(failure)?;
        // The host's table comes from the exact lookup, so its card always shows it (and is
        // listed) however many campaigns the host has; the bounded per-card lookups cover the rest.
        let table = self
            .service
            .hosted_table(who.account)
            .await
            .map_err(failure)?;
        let mut campaigns = Vec::with_capacity(dashboard.campaigns.len());
        let mut listed_table = false;
        for entry in dashboard.campaigns {
            // The app's view has no Unknown session variant; never report an unreadable session as
            // absent. A campaign whose session was not asked about (an archived one, or one past
            // the bounded lookups) is shown without a live table instead of failing the dashboard.
            let mut live = match entry.session {
                df_campaign::service::SessionReading::Live(live) => {
                    Some((live.session, live.phase))
                }
                df_campaign::service::SessionReading::None
                | df_campaign::service::SessionReading::NotChecked => None,
                df_campaign::service::SessionReading::Unknown => {
                    return Err(PortError::Unavailable);
                }
            };
            if let Some(table) = table.filter(|table| table.campaign == entry.row.id) {
                live = Some((table.session, table.phase));
                listed_table = true;
            }
            // A host who signed up with an email only has no display name; the card still shows.
            let host_name = self
                .service
                .host_display_name(who.account, entry.row.id)
                .await
                .map_err(failure)?
                .unwrap_or_else(|| "Host".to_owned());
            campaigns.push(super::campaign_views::card(entry.row, host_name, live)?);
        }
        if let Some(table) = table.filter(|_| !listed_table) {
            let overview = self
                .service
                .overview(who.account, table.campaign)
                .await
                .map_err(failure)?;
            let host_name = overview
                .roster
                .iter()
                .find(|member| member.member.role == df_campaign::roles::CampaignRole::Host)
                .map_or_else(
                    || "Host".to_owned(),
                    |member| {
                        member
                            .display_name
                            .clone()
                            .unwrap_or_else(|| "Host".to_owned())
                    },
                );
            let row = df_campaign::records::DashboardRow {
                id: overview.campaign.id,
                name: overview.campaign.name,
                status: overview.campaign.status,
                content_rating: overview.campaign.content_rating,
                seat_count: overview.campaign.seat_count,
                seats_in_use: overview.seats_in_use,
                planned_session_at_ms: overview.campaign.planned_session_at_ms,
                scheduled_delete_at_ms: overview.campaign.scheduled_delete_at_ms,
                last_event_at_ms: overview.campaign.last_event_at_ms,
                role: overview.me.role,
                is_owner: overview.is_owner,
            };
            campaigns.push(super::campaign_views::card(
                row,
                host_name,
                Some((table.session, table.phase)),
            )?);
        }
        Ok(DashboardView {
            campaigns,
            adventures: df_portal::app_api::adventures::options(self.service.catalog())?,
            can_create: who.is_verified,
        })
    }

    async fn play_sessions(
        &self,
        _account: AccountId,
        _cursor: Option<&str>,
    ) -> PortResult<PlaySessionsView> {
        crate::ports::unavailable("S1")
    }

    async fn funding_targets(&self, _account: AccountId) -> PortResult<Vec<FundingTarget>> {
        crate::ports::unavailable("S1")
    }

    async fn closure_blockers(&self, _account: AccountId) -> PortResult<Vec<String>> {
        crate::ports::unavailable("S1")
    }

    async fn campaign(&self, who: &Actor, campaign: CampaignId) -> PortResult<CampaignOverview> {
        let view = self
            .service
            .overview(who.account, campaign)
            .await
            .map_err(failure)?;
        let live_session_id = match view.session {
            df_campaign::service::SessionReading::Live(live) => Some(hex(live.session.as_bytes())),
            df_campaign::service::SessionReading::None => None,
            _ => return Err(PortError::Unavailable),
        };
        let role = |role| match role {
            df_campaign::roles::CampaignRole::Host => Ok(CampaignRole::Host),
            df_campaign::roles::CampaignRole::CoHost => Ok(CampaignRole::CoHost),
            df_campaign::roles::CampaignRole::Player => Ok(CampaignRole::Player),
            df_campaign::roles::CampaignRole::Contributor => Ok(CampaignRole::Contributor),
            _ => Err(PortError::Unavailable),
        };
        Ok(CampaignOverview {
            campaign_id: hex(campaign.as_bytes()),
            name: view.campaign.name,
            my_role: role(view.me.role)?,
            can_invite: view.can_invite,
            can_open_lobby: view.can_start && live_session_id.is_none(),
            members: view
                .roster
                .into_iter()
                .map(|entry| {
                    Ok(df_account_app::wire_campaign::MemberRow {
                        display_name: entry.display_name.unwrap_or_else(|| "Player".to_owned()),
                        role: role(entry.member.role)?,
                        is_me: entry.member.account == who.account,
                    })
                })
                .collect::<PortResult<Vec<_>>>()?,
            invitations: Vec::new(),
            join_requests: Vec::new(),
            room_code: df_account_app::wire_campaign::RoomCodeState::Off,
            live_session_id,
            last_saved_at_ms: super::campaign_views::saved_at(view.campaign.last_event_at_ms),
            storage: crate::campaign_media::view(
                crate::campaign_media::CampaignStorage::usage(&self.storage, campaign).await,
            ),
        })
    }

    async fn create_invitation(
        &self,
        _who: &Actor,
        _campaign: CampaignId,
        _kind: InvitationKind,
        _operation: OperationId,
    ) -> PortResult<InvitationCreated> {
        crate::ports::unavailable("S1")
    }

    async fn revoke_invitation(
        &self,
        _who: &Actor,
        _campaign: CampaignId,
        _invitation_id: &str,
    ) -> PortResult<CampaignOverview> {
        crate::ports::unavailable("S1")
    }

    async fn rotate_code(
        &self,
        _who: &Actor,
        _campaign: CampaignId,
    ) -> PortResult<CampaignOverview> {
        crate::ports::unavailable("S1")
    }

    async fn decide_join_request(
        &self,
        _who: &Actor,
        _campaign: CampaignId,
        _request_id: &str,
        _decision: RequestDecision,
    ) -> PortResult<CampaignOverview> {
        crate::ports::unavailable("S1")
    }

    async fn leave(&self, _who: &Actor, _campaign: CampaignId) -> PortResult<()> {
        crate::ports::unavailable("S1")
    }

    async fn open_lobby(&self, who: &Actor, campaign: CampaignId) -> PortResult<SessionId> {
        self.service
            .open_lobby(who.account, campaign)
            .await
            .map(|(id, _)| id)
            .map_err(failure)
    }

    async fn open_play_now_lobby(
        &self,
        who: &Actor,
        campaign: CampaignId,
    ) -> PortResult<SessionId> {
        self.service
            .open_first_lobby(who.account, campaign)
            .await
            .map(|(id, _)| id)
            .map_err(failure)
    }

    async fn lobby(&self, who: &Actor, session: SessionId) -> PortResult<LobbyView> {
        let campaign = self.campaign_of(session).await?;
        super::campaign_views::lobby(
            self.service
                .lobby_view(who.account, campaign, session)
                .await
                .map_err(failure)?,
        )
    }

    async fn start_session(&self, who: &Actor, session: SessionId) -> PortResult<LobbyView> {
        let campaign = self.campaign_of(session).await?;
        self.service
            .start_session(who.account, campaign, session)
            .await
            .map_err(failure)?;
        self.lobby(who, session).await
    }

    async fn join_preview(&self, _token: &str) -> PortResult<InvitePreview> {
        crate::ports::unavailable("S1")
    }

    async fn join_accept(
        &self,
        _who: &Actor,
        _token: &str,
        _operation: OperationId,
    ) -> PortResult<CampaignId> {
        crate::ports::unavailable("S1")
    }

    async fn code_lookup(&self, _who: &Actor, _code: &str) -> PortResult<InvitePreview> {
        crate::ports::unavailable("S1")
    }

    async fn code_request(
        &self,
        _who: &Actor,
        _code: &str,
        _operation: OperationId,
    ) -> PortResult<JoinRequested> {
        crate::ports::unavailable("S1")
    }
}

fn hex(bytes: &[u8; 16]) -> String {
    df_commerce::finance_ids::hex(bytes)
}
