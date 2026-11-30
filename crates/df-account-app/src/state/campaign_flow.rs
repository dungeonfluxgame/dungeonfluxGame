//! Campaign membership, invitations, joining, and the lobby over S1's JSON API. S1 enforces every
//! rule; the app shows what S1 returns.

use super::{
    Effect, Field, FocusTarget, Form, History, Intent, Model, OperationSlot, Remote, Screen, Submit,
};
use crate::{
    api::{ApiCall, JoinDecision, Reply},
    route::Route,
    wire::{ApiError, Refusal},
    wire_campaign::{
        ApproveRequestBody, CampaignDraft, CampaignOverview, CreateInvitationRequest, FundingModel,
        InvitationCreated, InvitationKind, InvitePreview, JoinAcceptRequest, JoinMode,
        JoinRequested, LobbyView, OperationRequest, PlayNowRequest, RoomCodeJoinRequest,
        RoomCodeLookupRequest, SaveDraftRequest, TokenBody,
    },
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CampaignSettingsScreen {
    pub draft: CampaignDraft,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CampaignScreen {
    pub campaign_id: String,
    pub overview: Remote<CampaignOverview>,
    pub operation: Remote<String>,
    pub action: Submit,
    pub created_link: Option<InvitationCreated>,
    pub is_confirming_leave: bool,
    pub settings: Option<Box<CampaignSettingsScreen>>,
    pub settings_error: Option<ApiError>,
    pub can_edit_settings: bool,
}

/// A host's answer to a room-code request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RequestDecision {
    Approve(InvitationKind),
    Deny,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct JoinScreen {
    /// The invitation link's token, held in memory only; it was removed from the address bar.
    pub token: Option<String>,
    /// What the link's preview said (present only when the page opened with a token).
    pub preview: Option<Remote<InvitePreview>>,
    pub code: String,
    /// What a typed room code resolved to.
    pub code_preview: Option<InvitePreview>,
    pub operation: Remote<String>,
    pub submit: Submit,
    /// Where to go once the server remembered the invitation (sign in or sign up).
    pub after_hold: Option<Route>,
    /// The table whose host was asked to approve this person.
    pub requested: Option<JoinRequested>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LobbyScreen {
    pub session_id: String,
    pub lobby: Remote<LobbyView>,
    pub operation: Remote<String>,
    pub action: Submit,
    pub consent_checked: bool,
}

/// The pre-game launcher for a started session: the table screen, the player screen and the room code.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlayScreen {
    pub session_id: String,
    pub launch: Remote<crate::wire_campaign::GameLaunchView>,
    /// How many times the page has asked while the started game was not reachable yet.
    pub waiting_polls: u32,
    pub waiting_elapsed_ms: u32,
    pub next_poll_delay_ms: u32,
    pub polling_timed_out: bool,
}

/// After about two minutes of unanswered checks the page says the game is slow to start.
pub const SLOW_START_POLLS: u32 = 6;
/// Maximum elapsed time before launcher polling stops and offers a manual retry.
pub const MAXIMUM_GAME_START_WAIT_MS: u32 = 10 * 60 * 1_000;
const MAXIMUM_GAME_START_POLL_DELAY_MS: u32 = 30_000;

impl Model {
    pub(super) fn enter_campaign(&mut self, route: Route) -> Vec<Effect> {
        match route {
            Route::Campaign { campaign_id } => {
                self.screen = Screen::Campaign(CampaignScreen {
                    campaign_id: campaign_id.clone(),
                    overview: Remote::Loading,
                    operation: Remote::Loading,
                    action: Submit::Idle,
                    created_link: None,
                    is_confirming_leave: false,
                    settings: None,
                    settings_error: None,
                    can_edit_settings: false,
                });
                vec![
                    self.api(ApiCall::Campaign {
                        campaign_id: campaign_id.clone(),
                    }),
                    self.api(ApiCall::CampaignSettings {
                        campaign_id: campaign_id.clone(),
                    }),
                    self.issue_operation(OperationSlot::Primary),
                ]
            }
            Route::Lobby { session_id } => {
                self.screen = Screen::Lobby(LobbyScreen {
                    session_id: session_id.clone(),
                    lobby: Remote::Loading,
                    operation: Remote::Loading,
                    action: Submit::Idle,
                    consent_checked: false,
                });
                vec![
                    self.api(ApiCall::Lobby { session_id }),
                    self.issue_operation(OperationSlot::Primary),
                ]
            }
            Route::Play { session_id } => {
                self.screen = Screen::Play(PlayScreen {
                    session_id: session_id.clone(),
                    launch: Remote::Loading,
                    waiting_polls: 0,
                    waiting_elapsed_ms: 0,
                    next_poll_delay_ms: 0,
                    polling_timed_out: false,
                });
                vec![self.api(ApiCall::GameLaunch { session_id })]
            }
            Route::Join { token } => {
                let mut effects = Vec::new();
                if let Some(token) = &token {
                    effects.push(self.api(ApiCall::JoinPreview(TokenBody {
                        token: token.clone(),
                    })));
                }
                if self.account().is_some() {
                    effects.push(self.issue_operation(OperationSlot::Primary));
                }
                self.screen = Screen::Join(JoinScreen {
                    preview: token.is_some().then_some(Remote::Loading),
                    token,
                    code: String::new(),
                    code_preview: None,
                    operation: Remote::Loading,
                    submit: Submit::Idle,
                    after_hold: None,
                    requested: None,
                });
                effects
            }
            _ => Vec::new(),
        }
    }

    pub(super) fn campaign_intent(&mut self, intent: Intent) -> Vec<Effect> {
        match &self.screen {
            Screen::Join(_) => self.join_intent(intent),
            Screen::Lobby(_) => self.lobby_intent(intent),
            Screen::Campaign(_) => self.overview_intent(intent),
            Screen::Dashboard(_) => match intent {
                Intent::AcceptPendingInvitation => self.accept_pending_invitation(),
                Intent::CopyText(text) => vec![Effect::CopyText(text)],
                _ => Vec::new(),
            },
            _ => match intent {
                Intent::CopyText(text) => vec![Effect::CopyText(text)],
                _ => Vec::new(),
            },
        }
    }

    fn accept_pending_invitation(&mut self) -> Vec<Effect> {
        let generation = self.generation;
        let Screen::Dashboard(screen) = &mut self.screen else {
            return Vec::new();
        };
        let Some(operation) = screen.join_operation.ready().cloned() else {
            return Vec::new();
        };
        if screen.join.is_sending() {
            return Vec::new();
        }
        screen.join = Submit::Sending;
        vec![Effect::Api {
            generation,
            call: ApiCall::JoinAccept(JoinAcceptRequest {
                token: None,
                operation,
            }),
        }]
    }

    fn join_intent(&mut self, intent: Intent) -> Vec<Effect> {
        let generation = self.generation;
        let is_signed_in = self.account().is_some();
        let Screen::Join(screen) = &mut self.screen else {
            return Vec::new();
        };
        let call = match intent {
            Intent::AcceptInvitation if is_signed_in => {
                let Some(operation) = take_operation(&mut screen.operation, &mut screen.submit)
                else {
                    return Vec::new();
                };
                ApiCall::JoinAccept(JoinAcceptRequest {
                    token: screen.token.clone(),
                    operation,
                })
            }
            Intent::HoldInvitation { then } if !is_signed_in => {
                let Some(token) = screen.token.clone() else {
                    return Vec::new();
                };
                if screen.submit.is_sending() {
                    return Vec::new();
                }
                screen.submit = Submit::Sending;
                screen.after_hold = Some(then);
                ApiCall::JoinHold(TokenBody { token })
            }
            Intent::AskToJoin if is_signed_in => {
                if screen.code_preview.is_none() {
                    return Vec::new();
                }
                let Some(operation) = take_operation(&mut screen.operation, &mut screen.submit)
                else {
                    return Vec::new();
                };
                ApiCall::CodeRequest(RoomCodeJoinRequest {
                    code: screen.code.trim().to_owned(),
                    operation,
                })
            }
            Intent::ClearCodeLookup => {
                screen.code_preview = None;
                screen.submit = Submit::Idle;
                return Vec::new();
            }
            _ => return Vec::new(),
        };
        vec![Effect::Api { generation, call }]
    }

    fn overview_intent(&mut self, intent: Intent) -> Vec<Effect> {
        let generation = self.generation;
        let Screen::Campaign(screen) = &mut self.screen else {
            return Vec::new();
        };
        let campaign_id = screen.campaign_id.clone();
        let call = match intent {
            Intent::CopyText(text) => return vec![Effect::CopyText(text)],
            Intent::AskLeave => {
                screen.is_confirming_leave = true;
                return Vec::new();
            }
            Intent::CancelEdit => {
                screen.is_confirming_leave = false;
                return Vec::new();
            }
            intent => {
                let Some(operation) = take_operation(&mut screen.operation, &mut screen.action)
                else {
                    return Vec::new();
                };
                match intent {
                    Intent::CreateInvitation(kind) => ApiCall::CreateInvitation {
                        campaign_id,
                        request: CreateInvitationRequest { kind, operation },
                    },
                    Intent::RevokeInvitation { invitation_id } => ApiCall::RevokeInvitation {
                        campaign_id,
                        invitation_id,
                        request: OperationRequest { operation },
                    },
                    Intent::RotateCode => ApiCall::RotateCode {
                        campaign_id,
                        request: OperationRequest { operation },
                    },
                    Intent::DecideRequest {
                        request_id,
                        decision,
                    } => ApiCall::DecideJoinRequest {
                        campaign_id,
                        request_id,
                        decision: match decision {
                            RequestDecision::Approve(role) => {
                                JoinDecision::Approve(ApproveRequestBody { role, operation })
                            }
                            RequestDecision::Deny => {
                                JoinDecision::Deny(OperationRequest { operation })
                            }
                        },
                    },
                    Intent::LeaveCampaign => ApiCall::LeaveCampaign {
                        campaign_id,
                        request: OperationRequest { operation },
                    },
                    Intent::OpenLobby => ApiCall::OpenLobby {
                        campaign_id,
                        request: OperationRequest { operation },
                    },
                    _ => {
                        // Not an action of this screen: give the id back.
                        screen.operation = Remote::Ready(operation);
                        screen.action = Submit::Idle;
                        return Vec::new();
                    }
                }
            }
        };
        vec![Effect::Api { generation, call }]
    }

    fn lobby_intent(&mut self, intent: Intent) -> Vec<Effect> {
        let opens_game = intent == Intent::StartSession;
        let generation = self.generation;
        let Screen::Lobby(screen) = &mut self.screen else {
            return Vec::new();
        };
        if let Intent::CopyText(text) = intent {
            return vec![Effect::CopyText(text)];
        }
        if !matches!(intent, Intent::StartSession | Intent::CancelLobby) {
            return Vec::new();
        }
        let Some(operation) = take_operation(&mut screen.operation, &mut screen.action) else {
            return Vec::new();
        };
        let session_id = screen.session_id.clone();
        let request = OperationRequest { operation };
        let call = if opens_game {
            ApiCall::StartSession {
                session_id,
                request,
            }
        } else {
            ApiCall::CancelLobby {
                session_id,
                request,
            }
        };
        vec![Effect::Api { generation, call }]
    }

    pub(super) fn edit_campaign(&mut self, field: Field, value: &str) -> bool {
        if let Screen::Campaign(screen) = &mut self.screen
            && screen.can_edit_settings
            && let Some(settings) = screen.settings.as_mut()
        {
            match field {
                Field::JoinModeChoice => {
                    settings.draft.join_mode = if value == "code" {
                        JoinMode::LinkAndRoomCode
                    } else {
                        JoinMode::LinkOnly
                    };
                    return true;
                }
                Field::FundingChoice => {
                    settings.draft.funding = if value == "shared" {
                        FundingModel::SharedPot
                    } else {
                        FundingModel::Sponsor
                    };
                    return true;
                }
                _ => {}
            }
        }
        match (&mut self.screen, field) {
            (Screen::Join(screen), Field::RoomCode) => value.clone_into(&mut screen.code),
            _ => return false,
        }
        true
    }

    pub(super) fn toggle_campaign(&mut self, field: Field, is_on: bool) {
        if let Screen::Lobby(screen) = &mut self.screen {
            if field == Field::FundingChoice {
                screen.consent_checked = is_on;
            }
            return;
        }
        if let Screen::Campaign(screen) = &mut self.screen
            && screen.can_edit_settings
            && let Some(settings) = screen.settings.as_mut()
        {
            match field {
                Field::CoHostsCanInvite => settings.draft.co_hosts_can_invite = is_on,
                Field::CoHostsCanStart => settings.draft.co_hosts_can_start = is_on,
                Field::CoHostsCanExport => settings.draft.co_hosts_can_export = is_on,
                _ => {}
            }
        }
    }

    pub(super) fn submit_campaign(&mut self, form: Form) -> Vec<Effect> {
        let generation = self.generation;
        let is_signed_in = self.account().is_some();
        let call = match (&mut self.screen, form) {
            (Screen::Campaign(screen), Form::CampaignSettings) => {
                if !screen.can_edit_settings || screen.action.is_sending() {
                    return Vec::new();
                }
                let Some(settings) = screen.settings.as_ref() else {
                    return Vec::new();
                };
                screen.action = Submit::Sending;
                ApiCall::SaveCampaignSettings {
                    campaign_id: screen.campaign_id.clone(),
                    request: SaveDraftRequest {
                        draft: settings.draft.clone(),
                    },
                }
            }
            (Screen::Lobby(screen), Form::Action) => {
                let Some(LobbyView {
                    funding_note: crate::wire_campaign::FundingNote::HostCredit(quote),
                    ..
                }) = screen.lobby.ready()
                else {
                    return Vec::new();
                };
                if !screen.consent_checked || quote.consented_at_ms.is_some() {
                    return Vec::new();
                }
                let quote = *quote;
                let Some(operation) = take_operation(&mut screen.operation, &mut screen.action)
                else {
                    return Vec::new();
                };
                ApiCall::ConsentHostFunding {
                    session_id: screen.session_id.clone(),
                    request: crate::wire_campaign::HostConsentRequest {
                        price_version: quote.price_version,
                        hourly_micro_dollars: quote.hourly_micro_dollars,
                        cap_micro_dollars: quote.cap_micro_dollars,
                        terms_version: quote.terms_version,
                        operation,
                    },
                }
            }
            (Screen::Join(screen), Form::CodeLookup) if is_signed_in => {
                if screen.code.trim().is_empty() {
                    screen.submit = Submit::Refused(ApiError::refused(Refusal::CodeRequired));
                    return vec![Effect::Focus(FocusTarget::ErrorSummary)];
                }
                if screen.submit.is_sending() {
                    return Vec::new();
                }
                screen.submit = Submit::Sending;
                ApiCall::CodeLookup(RoomCodeLookupRequest {
                    code: screen.code.trim().to_owned(),
                })
            }
            (_, form) => return self.submit_admin(form),
        };
        vec![Effect::Api { generation, call }]
    }

    pub(super) fn campaign_reply(&mut self, reply: Reply) -> Vec<Effect> {
        match reply {
            Reply::PlayNow(result) => return self.play_now_reply(result),
            Reply::CampaignSettings(result) => {
                if let Screen::Campaign(screen) = &mut self.screen {
                    screen.action = Submit::Idle;
                    match result {
                        Ok(view) => {
                            screen.can_edit_settings = view.can_edit;
                            screen.settings_error = None;
                            screen.settings =
                                Some(Box::new(CampaignSettingsScreen { draft: view.draft }));
                        }
                        Err(error) => screen.settings_error = Some(error),
                    }
                }
                return Vec::new();
            }
            Reply::LobbyCancelled(result) => {
                return match result {
                    Ok(_) => self.navigate(Route::Dashboard, History::Push),
                    Err(error) => self.refused_and_reissue(error),
                };
            }
            _ => {}
        }
        match (reply, &self.screen) {
            (
                reply @ (Reply::Campaign(_)
                | Reply::InvitationCreated(_)
                | Reply::Left(_)
                | Reply::LobbyOpened(_)),
                _,
            ) => self.overview_reply(reply),
            (reply @ Reply::Lobby(_), _) => self.lobby_reply(reply),
            (reply @ Reply::GameLaunch(_), _) => self.play_reply(reply),
            (
                reply @ (Reply::JoinPreview(_)
                | Reply::JoinHeld(_)
                | Reply::Joined(_)
                | Reply::CodeRequested(_)
                | Reply::JoinPending(_)),
                _,
            ) => self.join_reply(reply),
            _ => Vec::new(),
        }
    }

    fn overview_reply(&mut self, reply: Reply) -> Vec<Effect> {
        let Screen::Campaign(screen) = &mut self.screen else {
            return Vec::new();
        };
        match reply {
            Reply::Campaign(result) => {
                let was_action = screen.action.is_sending();
                match result {
                    Ok(overview) => {
                        screen.overview = Remote::Ready(overview);
                        screen.action = Submit::Idle;
                        screen.is_confirming_leave = false;
                    }
                    Err(error) if was_action => return self.refused_and_reissue(error),
                    Err(error) => screen.overview = Remote::Failed(error),
                }
                if was_action {
                    return vec![self.issue_operation(OperationSlot::Primary)];
                }
                Vec::new()
            }
            Reply::InvitationCreated(result) => match result {
                Ok(created) => {
                    screen.created_link = Some(created);
                    screen.action = Submit::Idle;
                    let campaign_id = screen.campaign_id.clone();
                    vec![
                        self.issue_operation(OperationSlot::Primary),
                        self.api(ApiCall::Campaign { campaign_id }),
                    ]
                }
                Err(error) => self.refused_and_reissue(error),
            },
            Reply::Left(result) => match result {
                Ok(_) => self.navigate(Route::Dashboard, History::Push),
                Err(error) => {
                    screen.is_confirming_leave = false;
                    self.refused_and_reissue(error)
                }
            },
            Reply::LobbyOpened(result) => match result {
                Ok(opened) => self.navigate(
                    Route::Lobby {
                        session_id: opened.session_id,
                    },
                    History::Push,
                ),
                Err(error) => self.refused_and_reissue(error),
            },
            _ => Vec::new(),
        }
    }

    fn lobby_reply(&mut self, reply: Reply) -> Vec<Effect> {
        let generation = self.generation;
        let Screen::Lobby(screen) = &mut self.screen else {
            return Vec::new();
        };
        match reply {
            Reply::Lobby(result) => {
                let was_action = screen.action.is_sending();
                let mut effects = Vec::new();
                match result {
                    Ok(lobby) => {
                        if screen.lobby.ready().map(|old| old.funding_note)
                            != Some(lobby.funding_note)
                        {
                            screen.consent_checked = false;
                        }
                        let started_now = was_action && lobby.has_started;
                        if was_action {
                            screen.action = Submit::Idle;
                            effects.push(Effect::IssueOperation {
                                generation,
                                slot: OperationSlot::Primary,
                            });
                        }
                        let poll_ms = lobby.poll_seconds.saturating_mul(1_000).max(1_000);
                        let is_open = !lobby.has_started;
                        let session_id = screen.session_id.clone();
                        screen.lobby = Remote::Ready(lobby);
                        if started_now {
                            // The host just started it: go on to the pre-game launcher.
                            return self.navigate(Route::Play { session_id }, History::Push);
                        }
                        if is_open && !was_action {
                            effects.push(Effect::After {
                                generation,
                                delay_ms: poll_ms,
                            });
                        }
                    }
                    Err(error) if was_action => return self.refused_and_reissue(error),
                    Err(error) => screen.lobby = Remote::Failed(error),
                }
                effects
            }
            _ => Vec::new(),
        }
    }

    fn join_reply(&mut self, reply: Reply) -> Vec<Effect> {
        match (reply, &mut self.screen) {
            (Reply::JoinPreview(result), Screen::Join(screen)) => {
                if screen.token.is_some() {
                    screen.preview = Some(Remote::from_result(result));
                    return Vec::new();
                }
                match result {
                    Ok(preview) => {
                        screen.submit = Submit::Idle;
                        screen.code_preview = Some(preview);
                        vec![Effect::Focus(FocusTarget::Heading)]
                    }
                    Err(error) => refused(&mut screen.submit, error),
                }
            }
            (Reply::JoinHeld(result), Screen::Join(screen)) => match result {
                Ok(_) => {
                    screen.submit = Submit::Idle;
                    let then = screen.after_hold.take().unwrap_or(Route::SignIn);
                    // The token has done its job: the server remembers the invitation now.
                    screen.token = None;
                    self.navigate(then, History::Push)
                }
                Err(error) => refused(&mut screen.submit, error),
            },
            (Reply::CodeRequested(result), Screen::Join(screen)) => match result {
                Ok(requested) => {
                    screen.submit = Submit::Idle;
                    screen.requested = Some(requested);
                    screen.code_preview = None;
                    vec![
                        self.issue_operation(OperationSlot::Primary),
                        Effect::Focus(FocusTarget::Heading),
                    ]
                }
                Err(error) => self.refused_and_reissue(error),
            },
            (Reply::Joined(result), Screen::Join(_)) => match result {
                Ok(accepted) => self.navigate(
                    Route::Campaign {
                        campaign_id: accepted.campaign_id,
                    },
                    History::Push,
                ),
                Err(error) => self.refused_and_reissue(error),
            },
            (Reply::Joined(result), Screen::Dashboard(screen)) => match result {
                Ok(accepted) => self.navigate(
                    Route::Campaign {
                        campaign_id: accepted.campaign_id,
                    },
                    History::Push,
                ),
                Err(error) => {
                    screen.join = Submit::Refused(error);
                    vec![
                        self.issue_operation(OperationSlot::Secondary),
                        Effect::Focus(FocusTarget::ErrorSummary),
                    ]
                }
            },
            (Reply::JoinPending(result), Screen::Dashboard(screen)) => {
                let has_invitation = result
                    .as_ref()
                    .is_ok_and(|pending| pending.preview.is_some());
                screen.pending = Remote::from_result(result);
                if has_invitation {
                    vec![self.issue_operation(OperationSlot::Secondary)]
                } else {
                    Vec::new()
                }
            }
            _ => Vec::new(),
        }
    }

    /// A refused mutation spent its operation id: mark the screen's form refused and ask for a
    /// new id so the person can send it again.
    fn refused_and_reissue(&mut self, error: ApiError) -> Vec<Effect> {
        let submit = match &mut self.screen {
            Screen::Campaign(screen) => &mut screen.action,
            Screen::Lobby(screen) => &mut screen.action,
            Screen::Join(screen) => &mut screen.submit,
            _ => return Vec::new(),
        };
        *submit = Submit::Refused(error);
        vec![
            self.issue_operation(OperationSlot::Primary),
            Effect::Focus(FocusTarget::ErrorSummary),
        ]
    }

    pub(super) fn refresh_lobby(&mut self) -> Vec<Effect> {
        let Screen::Lobby(screen) = &self.screen else {
            return Vec::new();
        };
        vec![self.api(ApiCall::Lobby {
            session_id: screen.session_id.clone(),
        })]
    }
}

/// Takes the screen's operation id for one mutation and marks the screen sending; the next
/// mutation waits for a new id (each id is used once).
fn take_operation(operation: &mut Remote<String>, submit: &mut Submit) -> Option<String> {
    if submit.is_sending() || operation.ready().is_none() {
        return None;
    }
    let Remote::Ready(id) = std::mem::replace(operation, Remote::Loading) else {
        return None;
    };
    *submit = Submit::Sending;
    Some(id)
}

fn refused(submit: &mut Submit, error: ApiError) -> Vec<Effect> {
    *submit = Submit::Refused(error);
    vec![Effect::Focus(FocusTarget::ErrorSummary)]
}

impl Model {
    /// The price the dashboard shows beside Play now: the quote of the host's open table, if one
    /// is loaded. Consent is recorded only for this quote.
    fn displayed_quote(&self) -> Option<crate::wire_campaign::SeenQuote> {
        let Screen::Dashboard(screen) = &self.screen else {
            return None;
        };
        match &screen.resume_lobby {
            Remote::Ready(lobby) => match lobby.funding_note {
                crate::wire_campaign::FundingNote::HostCredit(quote) => {
                    Some(crate::wire_campaign::SeenQuote {
                        session_id: lobby.session_id.clone(),
                        price_version: quote.price_version,
                        hourly_micro_dollars: quote.hourly_micro_dollars,
                        cap_micro_dollars: quote.cap_micro_dollars,
                        terms_version: quote.terms_version,
                    })
                }
                _ => None,
            },
            _ => None,
        }
    }

    pub(super) fn play_now_intent(
        &mut self,
        adventure_id: Option<String>,
        replace_open_table: bool,
    ) -> Vec<Effect> {
        // Replacing names the exact lobby the dashboard offered to close, or, when the same
        // replacement was sent and its result is unknown, that same lobby again (the old lobby may
        // be closed by now, so the open table cannot be read from the screen).
        let repeated = self
            .play_replace
            .clone()
            .filter(|_| self.play_adventure == adventure_id);
        // A different press while a replacement's result is unknown never reuses its key: the
        // pending replacement is dropped and a new key is issued (the press is made again).
        if self.play_replace.is_some()
            && !self.play_now.is_sending()
            && !(replace_open_table && repeated.is_some())
        {
            self.play_replace = None;
            self.play_now = Submit::Idle;
            self.play_operation = Remote::Loading;
            return vec![self.issue_operation(OperationSlot::Primary)];
        }
        let replace_session_id = match (replace_open_table, &self.screen) {
            (false, _) => None,
            (true, _) if repeated.is_some() => repeated,
            (true, Screen::Dashboard(screen)) => match &screen.resume_lobby {
                Remote::Ready(lobby) => Some(lobby.session_id.clone()),
                _ => return Vec::new(),
            },
            (true, _) => return Vec::new(),
        };
        if !self.account().is_some_and(|account| account.is_verified) || self.play_now.is_sending()
        {
            return Vec::new();
        }
        let Some(operation) = self.play_operation.ready().cloned() else {
            return Vec::new();
        };
        self.play_now = Submit::Sending;
        self.play_adventure.clone_from(&adventure_id);
        self.play_replace.clone_from(&replace_session_id);
        // Only Play now's own control carries the price and limit it displays; a named adventure
        // card or a replacement opens the table and never approves credit.
        let quote = if replace_open_table || adventure_id.is_some() {
            None
        } else {
            self.displayed_quote()
        };
        vec![self.api(ApiCall::PlayNow(PlayNowRequest {
            operation,
            adventure_id,
            quote,
            replace_session_id,
        }))]
    }

    fn play_reply(&mut self, reply: Reply) -> Vec<Effect> {
        let generation = self.generation;
        let (Reply::GameLaunch(result), Screen::Play(screen)) = (reply, &mut self.screen) else {
            return Vec::new();
        };
        match result {
            Ok(view) => {
                let waiting = view.has_started && view.can_manage && view.launcher_url.is_none();
                if waiting && screen.next_poll_delay_ms == 0 {
                    screen.next_poll_delay_ms = view.poll_seconds.saturating_mul(1_000).max(1_000);
                }
                let delay_ms = if waiting && !screen.polling_timed_out {
                    screen
                        .next_poll_delay_ms
                        .min(MAXIMUM_GAME_START_WAIT_MS.saturating_sub(screen.waiting_elapsed_ms))
                } else {
                    0
                };
                if delay_ms > 0 {
                    screen.waiting_elapsed_ms = screen.waiting_elapsed_ms.saturating_add(delay_ms);
                    screen.waiting_polls = screen.waiting_polls.saturating_add(1);
                    screen.next_poll_delay_ms = screen
                        .next_poll_delay_ms
                        .saturating_mul(2)
                        .min(MAXIMUM_GAME_START_POLL_DELAY_MS);
                } else if waiting {
                    screen.polling_timed_out = true;
                }
                screen.launch = Remote::Ready(view);
                if delay_ms > 0 {
                    vec![Effect::After {
                        generation,
                        delay_ms,
                    }]
                } else {
                    Vec::new()
                }
            }
            Err(error) => {
                screen.launch = Remote::Failed(error);
                Vec::new()
            }
        }
    }

    pub(super) fn refresh_play(&mut self) -> Vec<Effect> {
        let session_id = {
            let Screen::Play(screen) = &mut self.screen else {
                return Vec::new();
            };
            if screen.waiting_elapsed_ms >= MAXIMUM_GAME_START_WAIT_MS {
                screen.polling_timed_out = true;
                return Vec::new();
            }
            screen.session_id.clone()
        };
        vec![self.api(ApiCall::GameLaunch { session_id })]
    }

    fn play_now_reply(
        &mut self,
        result: Result<crate::wire_campaign::PlayNowView, ApiError>,
    ) -> Vec<Effect> {
        match result {
            Ok(view) => {
                self.play_now = Submit::Idle;
                self.play_replace = None;
                self.play_operation = Remote::Loading;
                let session_id = view.lobby.session_id.clone();
                // Started: the pre-game launcher. Still waiting for funding: the session page.
                self.navigate(
                    if view.lobby.has_started {
                        Route::Play { session_id }
                    } else {
                        Route::Lobby { session_id }
                    },
                    History::Push,
                )
            }
            Err(error) => {
                use crate::wire::Refusal;
                let refusal = error.refusal;
                self.play_now = Submit::Refused(error);
                // Keep the same operation for an unknown outcome: retry cannot create another campaign.
                let mut effects = vec![Effect::Focus(FocusTarget::ErrorSummary)];
                match refusal {
                    // What is on screen is stale (the quote, or which table is open): reload the
                    // dashboard, whose reply reloads the open table, so the next press (or the
                    // replace offer) is built from what is open now.
                    Some(
                        Refusal::PriceChanged | Refusal::TableAlreadyOpen | Refusal::TableRunning,
                    ) => {
                        // A definite answer: the screen is reloaded and the next press gets a
                        // fresh key, so a conflicting earlier binding can never block it.
                        self.play_replace = None;
                        self.play_operation = Remote::Loading;
                        effects.push(self.issue_operation(OperationSlot::Primary));
                        effects.push(self.api(ApiCall::Dashboard));
                    }
                    // The host's credit does not cover the limit: the dashboard is reloaded so the
                    // balance shown is current, and the copy says to add credit.
                    Some(Refusal::InsufficientCredit) => {
                        effects.push(self.api(ApiCall::Dashboard));
                    }
                    // The operation's table was withdrawn: it never replays, so ask for a new one,
                    // and reload the dashboard, whose open table may be the one that ended.
                    Some(Refusal::TableWithdrawn) => {
                        self.play_replace = None;
                        self.play_operation = Remote::Loading;
                        effects.push(self.issue_operation(OperationSlot::Primary));
                        effects.push(self.api(ApiCall::Dashboard));
                    }
                    _ => {}
                }
                effects
            }
        }
    }
}
