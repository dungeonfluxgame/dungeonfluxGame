//! Native account API adapters; missing owner contracts refuse without changing state.

use df_account_app::{
    wire::PlaySessionsView,
    wire_campaign::{
        CampaignDraft, CampaignOverview, CampaignRole, DashboardView, FundingState,
        InvitationCreated, InvitationKind, InvitePreview, JoinRequested, LobbyView,
    },
};
use df_campaign::{
    service::{CampaignService, Ports as ServicePorts},
    store::{SessionDirectory, SessionPhase},
};
use df_portal::app_api::ports::{
    Actor, CampaignDirectory, FundingTarget, HostedTable, PortError, PortResult, RequestDecision,
    TablePhase, TableScope,
};
use df_types::{AccountId, CampaignId, OperationId, SessionId};

pub(crate) struct Campaigns<
    S: crate::campaign_media::CampaignStorage = crate::campaign_media::Storage,
> {
    service: CampaignService<Owners>,
    sessions: crate::campaign_sessions::Sessions,
    storage: S,
    /// The ledger, for what each played session cost the account. Set once at composition
    /// ([`Campaigns::connect_finance`]).
    finance: std::sync::OnceLock<crate::finance::Finance>,
}
struct Owners;

impl ServicePorts for Owners {
    type Store = crate::campaign_store::PgCampaignStore;
    type Accounts = crate::campaign_accounts::Accounts;
    type Sessions = crate::campaign_sessions::Sessions;
    type Funding = crate::campaign_funding::Funding;
    type Time = df_campaign::clock::SystemClock;
}

fn funding_target(campaign: crate::campaign_sessions::FundingCampaign) -> FundingTarget {
    FundingTarget {
        campaign: campaign.campaign,
        name: campaign.name,
        can_choose_pace: campaign.is_host,
        live_session: campaign.live_session,
    }
}

/// How many sessions one page of the play history holds.
const PLAY_HISTORY_PAGE: i64 = 50;

/// The most campaigns the spending page lists, most recently active first. An account is a member
/// of far fewer than this; the bound keeps the read and the page small however many it were.
const FUNDING_TARGET_LIMIT: i64 = 500;

impl<S: crate::campaign_media::CampaignStorage> Campaigns<S> {
    /// Gives the adapter the ledger it reads session spend from. Called once at composition; a
    /// second call changes nothing.
    pub(crate) fn connect_finance(&self, finance: crate::finance::Finance) {
        let _ = self.finance.set(finance);
    }

    /// The name and table pace of each of `campaigns` that exists, for the credit pages.
    pub(crate) async fn campaign_labels(
        &self,
        campaigns: &[CampaignId],
    ) -> PortResult<Vec<crate::campaign_sessions::CampaignLabel>> {
        self.sessions
            .campaign_labels(campaigns)
            .await
            .map_err(|_| PortError::Unavailable)
    }

    /// Changes the table pace of a campaign the account hosts and keeps every other setting as it
    /// is. A custom pace keeps the campaign's session ceiling when that covers the hour, and
    /// otherwise raises it to one hour, so the settings stay valid. The write carries the revision
    /// the settings were read at (a campaign changed meanwhile is a stale-revision refusal, never
    /// overwritten) and the operation, recorded as a receipt in the same transaction.
    pub(crate) async fn set_table_pace(
        &self,
        account: AccountId,
        campaign: CampaignId,
        spend_preset: df_campaign::draft::SpendPreset,
        custom_hourly_micro_dollars: Option<u64>,
        operation: OperationId,
    ) -> PortResult<()> {
        let view = self
            .service
            .overview(account, campaign)
            .await
            .map_err(failure)?;
        if !view.can_edit_settings {
            return Err(PortError::Forbidden);
        }
        let session_ceiling_micro_dollars = custom_hourly_micro_dollars.map(|hourly| {
            view.settings
                .session_ceiling_micro_dollars
                .unwrap_or(0)
                .max(hourly)
        });
        let update = df_campaign::draft::SettingsUpdate {
            expected_revision: Some(view.campaign.revision),
            // The receipt is written with the change, in its transaction under the campaign row
            // lock: a repeat of the operation answers as applied and never applies over a later
            // change, and two copies of it return one result.
            receipt: Some(df_campaign::draft::SettingsReceipt {
                operation,
                fingerprint: df_commerce::digest::business_key(
                    "change_pace",
                    &[
                        campaign.as_bytes(),
                        spend_preset.text().as_bytes(),
                        &custom_hourly_micro_dollars.unwrap_or(0).to_be_bytes(),
                    ],
                ),
            }),
            name: view.campaign.name,
            content_rating: view.campaign.content_rating,
            seat_count: view.campaign.seat_count,
            room_codes: view.campaign.room_codes,
            default_co_host_delegations: view.campaign.default_co_host_delegations,
            settings: df_campaign::draft::CampaignSettings {
                spend_preset,
                custom_hourly_micro_dollars,
                session_ceiling_micro_dollars,
                ..view.settings
            },
        };
        self.service
            .update_settings(account, campaign, update)
            .await
            .map_err(|error| match error {
                // Someone changed the campaign since this page read it: say so, change nothing.
                df_campaign::errors::Failure::Refused(
                    df_campaign::errors::Refusal::StaleRevision,
                ) => PortError::STALE_REVISION,
                df_campaign::errors::Failure::Refused(
                    df_campaign::errors::Refusal::OperationConflict,
                ) => PortError::OPERATION_REUSED,
                other => failure(other),
            })
    }

    async fn campaign_of(&self, session: SessionId) -> PortResult<CampaignId> {
        self.sessions
            .session(session)
            .await
            .map_err(|_| PortError::Unavailable)?
            .map(|facts| facts.campaign)
            .ok_or(PortError::NotFound)
    }

    /// The narrow read behind the session page: the campaign's name, how far the session has got,
    /// whether this person may open and start tables now and, while the session still needs it,
    /// the host's funding. One membership read, one campaign read, one session read and one
    /// funding read (`CampaignService::table_scope`); nothing of the lobby and no roster
    /// profiles, so an unrelated blocker never hides a table that ended.
    pub(crate) async fn table_scope(
        &self,
        who: &Actor,
        session: SessionId,
    ) -> PortResult<(TableScope, FundingState)> {
        let rows = self
            .service
            .table_scope(who.account, session)
            .await
            .map_err(failure)?;
        Ok((
            TableScope {
                campaign: rows.campaign,
                campaign_name: rows.campaign_name,
                phase: match rows.phase {
                    SessionPhase::Lobby => TablePhase::Lobby,
                    SessionPhase::PreparingFundingClosed | SessionPhase::PreparingFundingOpen => {
                        TablePhase::Preparing
                    }
                    SessionPhase::Playing => TablePhase::Playing,
                    SessionPhase::Ended => TablePhase::Ended,
                },
                can_manage: rows.can_start,
                poll_seconds: df_campaign::config::Tunables::default().feed_poll_seconds,
            },
            match rows.funding_ready {
                Some(false) => FundingState::ConsentNeeded,
                Some(true) | None => FundingState::Ready,
            },
        ))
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
            finance: std::sync::OnceLock::new(),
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

    /// Hosted campaigns do not keep launcher settings yet (#2021 needs a df-campaign column and
    /// migration): the read and the save say so instead of answering with values nobody stored.
    async fn launcher_settings(
        &self,
        _who: &Actor,
        _campaign: CampaignId,
    ) -> PortResult<df_account_app::wire_campaign::LauncherSettingsView> {
        Err(PortError::Unavailable)
    }

    async fn save_launcher_settings(
        &self,
        _who: &Actor,
        _campaign: CampaignId,
        _settings: df_account_app::wire_campaign::LauncherSettings,
    ) -> PortResult<df_account_app::wire_campaign::LauncherSettingsView> {
        Err(PortError::Unavailable)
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
        account: AccountId,
        cursor: Option<&str>,
    ) -> PortResult<PlaySessionsView> {
        let after = cursor
            .map(|text| {
                let (at, session) = text.split_once('.').ok_or(PortError::NotFound)?;
                Ok::<_, PortError>((
                    at.parse::<i64>().map_err(|_| PortError::NotFound)?,
                    SessionId::from_hex(session).map_err(|_| PortError::NotFound)?,
                ))
            })
            .transpose()?;
        let mut played = self
            .sessions
            .played_sessions(account, after, PLAY_HISTORY_PAGE + 1)
            .await
            .map_err(|_| PortError::Unavailable)?;
        let has_more = played.len() > PLAY_HISTORY_PAGE as usize;
        played.truncate(PLAY_HISTORY_PAGE as usize);
        let next_cursor = has_more
            .then(|| played.last())
            .flatten()
            .map(|last| format!("{}.{}", last.started_at_ms, hex(last.session.as_bytes())));
        let now_ms = self.service.now_ms();
        let spends = self
            .finance
            .get()
            .ok_or(PortError::Unavailable)?
            .session_spends(
                account,
                &played.iter().map(|row| row.session).collect::<Vec<_>>(),
            )
            .await?;
        Ok(PlaySessionsView {
            sessions: played
                .into_iter()
                .map(|row| {
                    let started = u64::try_from(row.started_at_ms).unwrap_or(0);
                    let ended = row.ended_at_ms.and_then(|at| u64::try_from(at).ok());
                    Ok(df_account_app::wire::PlaySessionRow {
                        session_id: hex(row.session.as_bytes()),
                        campaign_id: hex(row.campaign.as_bytes()),
                        campaign_name: row.campaign_name,
                        started_at_ms: started,
                        ended_at_ms: ended,
                        duration_seconds: ended.unwrap_or(now_ms).saturating_sub(started) / 1000,
                        players: u32::try_from(row.players).map_err(|_| PortError::Unavailable)?,
                        spent_micro_dollars: spends
                            .iter()
                            .find(|(session, _)| *session == row.session)
                            .map_or(0, |(_, spent)| *spent),
                    })
                })
                .collect::<PortResult<Vec<_>>>()?,
            next_cursor,
        })
    }

    async fn funding_targets(&self, account: AccountId) -> PortResult<Vec<FundingTarget>> {
        // One read for the campaigns and their open tables, not the dashboard's capped list:
        // every campaign the account belongs to has its spending controls, up to the bound.
        Ok(self
            .sessions
            .funding_campaigns(account, FUNDING_TARGET_LIMIT, None, None)
            .await
            .map_err(|_| PortError::Unavailable)?
            .into_iter()
            .map(funding_target)
            .collect())
    }

    async fn funding_target_of_session(
        &self,
        account: AccountId,
        session: SessionId,
    ) -> PortResult<Option<FundingTarget>> {
        Ok(self
            .sessions
            .funding_campaigns(account, 1, None, Some(session))
            .await
            .map_err(|_| PortError::Unavailable)?
            .into_iter()
            .next()
            .map(funding_target))
    }

    async fn funding_target_of_campaign(
        &self,
        account: AccountId,
        campaign: CampaignId,
    ) -> PortResult<Option<FundingTarget>> {
        Ok(self
            .sessions
            .funding_campaigns(account, 1, Some(campaign), None)
            .await
            .map_err(|_| PortError::Unavailable)?
            .into_iter()
            .next()
            .map(funding_target))
    }

    async fn closure_blockers(&self, account: AccountId) -> PortResult<Vec<String>> {
        self.sessions
            .hosted_campaign_names(account)
            .await
            .map_err(|_| PortError::Unavailable)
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
        let facts = self
            .sessions
            .session(session)
            .await
            .map_err(|_| PortError::Unavailable)?
            .ok_or(PortError::NotFound)?;
        if facts.phase == SessionPhase::Ended {
            // An ended session has nothing to show but that it ended: no lobby rows, no funding.
            let (scope, _) = self.table_scope(who, session).await?;
            let campaign = facts.campaign;
            return Ok(LobbyView {
                session_id: hex(session.as_bytes()),
                campaign_id: hex(campaign.as_bytes()),
                campaign_name: scope.campaign_name,
                can_manage: false,
                start_blockers: vec![
                    df_account_app::wire_campaign::StartBlocker::SessionNotInLobby,
                ],
                members: Vec::new(),
                funding_note: df_account_app::wire_campaign::FundingNote::NoChargeUntilHostStarts,
                has_started: false,
                poll_seconds: scope.poll_seconds,
            });
        }
        let campaign = self.campaign_of(session).await?;
        super::campaign_views::lobby(
            self.service
                .lobby_view(who.account, campaign, session)
                .await
                .map_err(failure)?,
        )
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
