use super::*;
use crate::{
    api::JoinDecision,
    wire::Accepted,
    wire_campaign::{
        ApproveRequestBody, CampaignOverview, CampaignRole, ContentRating, FundingNote,
        InvitePreview, JoinAcceptRequest, JoinAccepted, LobbyOpened, LobbyView, MemberRow,
        PendingInvitation, PlayNowRequest, Reason, RoomCodeLookupRequest, RoomCodeState, TokenBody,
    },
};

fn overview() -> CampaignOverview {
    CampaignOverview {
        campaign_id: "0c".to_owned(),
        name: "The Drowned Lantern".to_owned(),
        my_role: CampaignRole::Host,
        can_invite: true,
        can_open_lobby: true,
        members: vec![MemberRow {
            display_name: "Ana".to_owned(),
            role: CampaignRole::Host,
            is_me: true,
        }],
        invitations: Vec::new(),
        join_requests: Vec::new(),
        room_code: RoomCodeState::Off,
        live_session_id: None,
        last_saved_at_ms: None,
        storage: crate::wire_campaign::StorageView::Unavailable,
    }
}

fn campaign_model() -> Model {
    let mut model = booted(
        Route::Campaign {
            campaign_id: "0c".to_owned(),
        },
        signed_in(true),
    );
    deliver(&mut model, Reply::Campaign(Ok(overview())));
    issue(&mut model, OperationSlot::Primary, "op-1");
    model
}

#[test]
fn an_invitation_link_is_kept_only_in_memory_for_the_screen_and_a_new_id_is_requested() {
    let mut model = campaign_model();

    let effects = click(
        &mut model,
        Intent::CreateInvitation(crate::wire_campaign::InvitationKind::Player),
    );
    let done = deliver(
        &mut model,
        Reply::InvitationCreated(Ok(crate::wire_campaign::InvitationCreated {
            invitation_id: "i1".to_owned(),
            link: "https://example.test/app/join#token=0a".to_owned(),
        })),
    );

    assert!(matches!(
        first_call(&effects),
        Some(ApiCall::CreateInvitation { .. })
    ));
    assert!(done.iter().any(|effect| matches!(
        effect,
        Effect::IssueOperation {
            slot: OperationSlot::Primary,
            ..
        }
    )));
    assert_eq!(
        calls(&done),
        vec![&ApiCall::Campaign {
            campaign_id: "0c".to_owned()
        }]
    );
}

#[test]
fn each_operation_id_is_used_for_one_action_only() {
    let mut model = campaign_model();

    let first = click(&mut model, Intent::OpenLobby);
    deliver(
        &mut model,
        Reply::LobbyOpened(Err(ApiError::because(
            ErrorCode::Forbidden,
            Reason::StaleRevision,
        ))),
    );
    // The refusal asked for a new id, which has not arrived: nothing can be sent yet.
    let blocked = click(&mut model, Intent::OpenLobby);
    issue(&mut model, OperationSlot::Primary, "op-2");
    let retried = click(&mut model, Intent::OpenLobby);

    assert!(first_call(&first).is_some());
    assert!(calls(&blocked).is_empty());
    let Some(ApiCall::OpenLobby { request, .. }) = first_call(&retried) else {
        panic!("a second lobby request");
    };
    assert_eq!(request.operation, "op-2");
}

#[test]
fn leaving_asks_first_and_a_refusal_names_the_reason() {
    let mut model = campaign_model();

    let asked = click(&mut model, Intent::AskLeave);
    assert!(calls(&asked).is_empty());
    let sent = click(&mut model, Intent::LeaveCampaign);
    deliver(
        &mut model,
        Reply::Left(Err(ApiError::of(ErrorCode::Forbidden))),
    );

    assert!(matches!(
        first_call(&sent),
        Some(ApiCall::LeaveCampaign { .. })
    ));
    let Screen::Campaign(screen) = &model.screen else {
        panic!("campaign");
    };
    assert!(!screen.is_confirming_leave);
    assert!(matches!(screen.action, Submit::Refused(_)));
}

#[test]
fn approving_a_room_code_request_sends_the_chosen_role() {
    let mut model = campaign_model();

    let effects = click(
        &mut model,
        Intent::DecideRequest {
            request_id: "r1".to_owned(),
            decision: RequestDecision::Approve(crate::wire_campaign::InvitationKind::Contributor),
        },
    );

    assert_eq!(
        first_call(&effects),
        Some(&ApiCall::DecideJoinRequest {
            campaign_id: "0c".to_owned(),
            request_id: "r1".to_owned(),
            decision: JoinDecision::Approve(ApproveRequestBody {
                role: crate::wire_campaign::InvitationKind::Contributor,
                operation: "op-1".to_owned(),
            }),
        })
    );
}

fn preview() -> InvitePreview {
    InvitePreview {
        campaign_name: "The Drowned Lantern".to_owned(),
        host_name: "Ana".to_owned(),
        scheduled_at_ms: None,
        content_rating: ContentRating::Teen,
    }
}

fn join_route(token: &str) -> Route {
    Route::Join {
        token: Some(token.to_owned()),
    }
}

#[test]
fn opening_an_invitation_reads_its_preview_with_the_token_in_the_body() {
    let mut model = Model::default();
    model.update(Msg::Started {
        route: join_route("0a1b"),
        offset_east_minutes: 0,
    });

    let effects = deliver(&mut model, Reply::Session(Ok(anonymous())));

    assert_eq!(
        first_call(&effects),
        Some(&ApiCall::JoinPreview(TokenBody {
            token: "0a1b".to_owned()
        }))
    );
    assert_eq!(model.route, join_route("0a1b"));
}

#[test]
fn a_signed_out_invitee_has_the_invitation_remembered_then_goes_to_sign_up() {
    let mut model = booted(join_route("0a1b"), anonymous());
    deliver(&mut model, Reply::JoinPreview(Ok(preview())));

    let held = click(
        &mut model,
        Intent::HoldInvitation {
            then: Route::SignUp,
        },
    );
    let went = deliver(&mut model, Reply::JoinHeld(Ok(Accepted { accepted: true })));

    assert_eq!(
        first_call(&held),
        Some(&ApiCall::JoinHold(TokenBody {
            token: "0a1b".to_owned()
        }))
    );
    assert!(matches!(model.screen, Screen::SignUp(_)));
    assert!(has_effect(
        &went,
        &Effect::PushUrl("/app/sign-up".to_owned())
    ));
}

#[test]
fn a_signed_out_person_cannot_accept_an_invitation_directly() {
    let mut model = booted(join_route("0a1b"), anonymous());

    assert!(calls(&click(&mut model, Intent::AcceptInvitation)).is_empty());
}

#[test]
fn a_signed_in_invitee_accepts_with_the_link_token_and_lands_on_the_campaign() {
    let mut model = booted(join_route("0a1b"), signed_in(true));
    issue(&mut model, OperationSlot::Primary, "op-join");
    deliver(&mut model, Reply::JoinPreview(Ok(preview())));

    let effects = click(&mut model, Intent::AcceptInvitation);
    deliver(
        &mut model,
        Reply::Joined(Ok(JoinAccepted {
            campaign_id: "0c".to_owned(),
        })),
    );

    assert_eq!(
        first_call(&effects),
        Some(&ApiCall::JoinAccept(JoinAcceptRequest {
            token: Some("0a1b".to_owned()),
            operation: "op-join".to_owned(),
        }))
    );
    assert!(matches!(model.screen, Screen::Campaign(_)));
}

#[test]
fn a_refused_invitation_keeps_only_the_reason_and_no_table_details() {
    let mut model = booted(join_route("0a1b"), anonymous());
    let error = ApiError::because(ErrorCode::NotFound, Reason::Revoked);

    deliver(&mut model, Reply::JoinPreview(Err(error)));

    let Screen::Join(screen) = &model.screen else {
        panic!("join");
    };
    assert_eq!(screen.preview, Some(Remote::Failed(error)));
    assert_eq!(screen.code_preview, None);
}

#[test]
fn a_room_code_is_looked_up_then_requested_and_the_host_approves_it() {
    let mut model = booted(Route::Join { token: None }, signed_in(true));
    issue(&mut model, OperationSlot::Primary, "op-code");
    type_into(&mut model, Field::RoomCode, " 7KQ3MZ ");

    let looked_up = submit(&mut model, Form::CodeLookup);
    deliver(&mut model, Reply::JoinPreview(Ok(preview())));
    let asked = click(&mut model, Intent::AskToJoin);
    deliver(
        &mut model,
        Reply::CodeRequested(Ok(crate::wire_campaign::JoinRequested {
            campaign_name: "The Drowned Lantern".to_owned(),
        })),
    );

    assert_eq!(
        first_call(&looked_up),
        Some(&ApiCall::CodeLookup(RoomCodeLookupRequest {
            code: "7KQ3MZ".to_owned()
        }))
    );
    assert!(matches!(first_call(&asked), Some(ApiCall::CodeRequest(_))));
    let Screen::Join(screen) = &model.screen else {
        panic!("join");
    };
    assert!(screen.requested.is_some());
}

#[test]
fn a_room_code_cannot_be_looked_up_while_signed_out() {
    let mut model = booted(Route::Join { token: None }, anonymous());
    type_into(&mut model, Field::RoomCode, "7KQ3MZ");

    assert!(calls(&submit(&mut model, Form::CodeLookup)).is_empty());
}

#[test]
fn scanning_a_qr_room_code_populates_and_submits_lookup_and_cancel_stops_camera() {
    let mut model = booted(Route::Join { token: None }, signed_in(true));
    let opened = click(&mut model, Intent::OpenQrScanner);
    assert!(has_effect(
        &opened,
        &Effect::StartQrScanner {
            generation: model.generation
        }
    ));
    let cancelled = click(&mut model, Intent::CancelQrScanner);
    assert!(has_effect(&cancelled, &Effect::StopQrScanner));

    click(&mut model, Intent::OpenQrScanner);
    let scanned = model.update(Msg::QrScanOutcome {
        generation: model.generation,
        outcome: crate::qr_scan::QrScanOutcome::Scanned(crate::qr_scan::ScannedQr::RoomCode(
            "PJHDX4".to_owned(),
        )),
    });
    assert!(has_effect(&scanned, &Effect::StopQrScanner));
    assert_eq!(
        first_call(&scanned),
        Some(&ApiCall::CodeLookup(RoomCodeLookupRequest {
            code: "PJHDX4".to_owned(),
        }))
    );
    let Screen::Join(screen) = &model.screen else {
        panic!("join");
    };
    assert_eq!(screen.code, "PJHDX4");
    assert_eq!(screen.qr_scan, crate::qr_scan::QrScanState::Closed);
}

#[test]
fn scanning_a_same_origin_session_url_leaves_to_that_session_and_stops_camera() {
    let mut model = booted(Route::Join { token: None }, signed_in(true));
    click(&mut model, Intent::OpenQrScanner);
    let url = "/s/876409b8c17f8e6e82b84440d40df575/play?code=PJHDX4".to_owned();
    let effects = model.update(Msg::QrScanOutcome {
        generation: model.generation,
        outcome: crate::qr_scan::QrScanOutcome::Scanned(crate::qr_scan::ScannedQr::Navigate(
            url.clone(),
        )),
    });
    assert!(has_effect(&effects, &Effect::StopQrScanner));
    assert!(has_effect(&effects, &Effect::Leave(url)));
}

#[test]
fn scanning_a_portal_invite_url_navigates_in_app_and_loads_preview() {
    let mut model = booted(Route::Join { token: None }, signed_in(true));
    click(&mut model, Intent::OpenQrScanner);
    let effects = model.update(Msg::QrScanOutcome {
        generation: model.generation,
        outcome: crate::qr_scan::QrScanOutcome::Scanned(crate::qr_scan::ScannedQr::Navigate(
            "/app/join#token=0a1b2c".to_owned(),
        )),
    });
    assert!(has_effect(&effects, &Effect::StopQrScanner));
    assert_eq!(
        first_call(&effects),
        Some(&ApiCall::JoinPreview(TokenBody {
            token: "0a1b2c".to_owned(),
        }))
    );
}

#[test]
fn the_dashboard_offers_the_remembered_invitation_and_accepts_it_without_a_token() {
    let mut model = booted(Route::Dashboard, signed_in(true));
    let effects = deliver(
        &mut model,
        Reply::JoinPending(Ok(PendingInvitation {
            preview: Some(preview()),
        })),
    );
    assert!(effects.iter().any(|effect| matches!(
        effect,
        Effect::IssueOperation {
            slot: OperationSlot::Secondary,
            ..
        }
    )));
    issue(&mut model, OperationSlot::Secondary, "op-pending");

    let accepted = click(&mut model, Intent::AcceptPendingInvitation);

    assert_eq!(
        first_call(&accepted),
        Some(&ApiCall::JoinAccept(JoinAcceptRequest {
            token: None,
            operation: "op-pending".to_owned(),
        }))
    );
}

fn lobby_view(poll_seconds: u32, has_started: bool) -> LobbyView {
    LobbyView {
        session_id: "5e".to_owned(),
        campaign_id: "0c".to_owned(),
        campaign_name: "The Drowned Lantern".to_owned(),
        can_manage: true,
        start_blockers: Vec::new(),
        members: Vec::new(),

        funding_note: FundingNote::NoChargeUntilHostStarts,
        has_started,
        poll_seconds,
    }
}

fn lobby_model() -> Model {
    let mut model = booted(
        Route::Lobby {
            session_id: "5e".to_owned(),
        },
        signed_in(true),
    );
    deliver(&mut model, Reply::Lobby(Ok(lobby_view(5, false))));
    issue(&mut model, OperationSlot::Primary, "op-lobby");
    model
}

#[test]
fn an_open_lobby_reads_itself_again_after_the_poll_interval_and_a_started_one_stops() {
    let mut open = booted(
        Route::Lobby {
            session_id: "5e".to_owned(),
        },
        signed_in(true),
    );
    let mut started = open.clone();

    let waiting = deliver(&mut open, Reply::Lobby(Ok(lobby_view(5, false))));
    let stopped = deliver(&mut started, Reply::Lobby(Ok(lobby_view(5, true))));
    let refreshed = open.update(Msg::TimerFired {
        generation: open.generation,
    });

    assert!(waiting.iter().any(|effect| matches!(
        effect,
        Effect::After {
            delay_ms: 5_000,
            ..
        }
    )));
    assert!(stopped.is_empty());
    assert_eq!(
        first_call(&refreshed),
        Some(&ApiCall::Lobby {
            session_id: "5e".to_owned()
        })
    );
}

#[test]
fn opening_the_lobby_from_the_campaign_goes_to_the_lobby_screen() {
    let mut model = campaign_model();
    click(&mut model, Intent::OpenLobby);

    deliver(
        &mut model,
        Reply::LobbyOpened(Ok(LobbyOpened {
            session_id: "5e".to_owned(),
        })),
    );

    assert!(matches!(model.screen, Screen::Lobby(_)));
}

fn host_quote() -> crate::wire_campaign::HostCreditView {
    crate::wire_campaign::HostCreditView {
        price_version: [7; 16],
        hourly_micro_dollars: 3_000_000,
        available_micro_dollars: 10_000_000,
        cap_micro_dollars: 3_000_000,
        terms_version: 1,
        consented_at_ms: None,
        is_fundable: false,
    }
}

#[test]
fn fundinghook_consent_requires_an_explicit_tick_and_posts_the_displayed_version() {
    let mut model = lobby_model();
    let mut lobby = lobby_view(3, false);
    lobby.funding_note = FundingNote::HostCredit(host_quote());
    deliver(&mut model, Reply::Lobby(Ok(lobby)));
    assert!(click(&mut model, Intent::Submit(Form::Action)).is_empty());
    model.update(Msg::Toggle(Field::FundingChoice, true));
    let effects = click(&mut model, Intent::Submit(Form::Action));
    assert!(
        matches!(first_call(&effects),Some(ApiCall::ConsentHostFunding { request, .. })
        if request.price_version == [7;16] && request.cap_micro_dollars == 3_000_000
        && request.terms_version == 1)
    );
    assert!(click(&mut model, Intent::Submit(Form::Action)).is_empty());
}

#[test]
fn fundinghook_a_changed_quote_clears_the_previous_tick() {
    let mut model = lobby_model();
    let mut lobby = lobby_view(3, false);
    lobby.funding_note = FundingNote::HostCredit(host_quote());
    deliver(&mut model, Reply::Lobby(Ok(lobby.clone())));
    model.update(Msg::Toggle(Field::FundingChoice, true));
    let mut changed = host_quote();
    changed.price_version = [8; 16];
    lobby.funding_note = FundingNote::HostCredit(changed);
    deliver(&mut model, Reply::Lobby(Ok(lobby)));
    assert!(click(&mut model, Intent::Submit(Form::Action)).is_empty());
    assert!(matches!(&model.screen,Screen::Lobby(screen) if !screen.consent_checked));
}

#[test]
fn fundinghook_a_sponsored_player_cannot_submit_a_host_consent() {
    let mut model = lobby_model();
    model.update(Msg::Toggle(Field::FundingChoice, true));
    assert!(click(&mut model, Intent::Submit(Form::Action)).is_empty());
}

#[test]
fn playing_a_catalog_adventure_sends_its_id_with_the_operation() {
    let mut model = launcher_tab(Some("town-to-tomb"), "play-tomb");
    let effects = click(&mut model, Intent::PlayAdventure("town-to-tomb".to_owned()));
    assert_eq!(
        calls(&effects),
        vec![&ApiCall::PlayNow(PlayNowRequest {
            operation: "play-tomb".to_owned(),
            adventure_id: Some("town-to-tomb".to_owned()),
            quote: None,
            replace_session_id: None,
        })]
    );
}

#[test]
fn play_now_starts_with_one_request_and_reuses_its_operation_on_retry() {
    let mut model = launcher_tab(None, "play-once");
    let effects = click(&mut model, Intent::PlayNow);
    assert_eq!(
        calls(&effects),
        vec![&ApiCall::PlayNow(PlayNowRequest {
            operation: "play-once".to_owned(),
            adventure_id: None,
            quote: None,
            replace_session_id: None,
        })]
    );
    assert!(matches!(model.screen, Screen::LauncherNew(_)));
    assert!(click(&mut model, Intent::PlayNow).is_empty());
    deliver(
        &mut model,
        Reply::PlayNow(Err(ApiError::of(ErrorCode::UnknownOutcome))),
    );
    let retry = click(&mut model, Intent::PlayNow);
    assert_eq!(first_call(&retry), first_call(&effects));
}

#[test]
fn play_now_goes_to_the_table_page_unless_the_credit_needs_consent() {
    for (blocked, to_play) in [(false, true), (true, false)] {
        let mut model = launcher_tab(None, "play-once");
        click(&mut model, Intent::PlayNow);
        let mut lobby = lobby_view(5, false);
        if blocked {
            lobby.start_blockers = vec![crate::wire_campaign::StartBlocker::FundingNotReady];
        }
        let effects = deliver(
            &mut model,
            Reply::PlayNow(Ok(crate::wire_campaign::PlayNowView {
                campaign_id: "0c".to_owned(),
                lobby,
            })),
        );
        assert_eq!(model.play_operation, Remote::Loading);
        if to_play {
            assert!(matches!(model.screen, Screen::Play(_)));
            assert!(calls(&effects).contains(&&ApiCall::GameLaunch {
                session_id: "5e".to_owned()
            }));
        } else {
            assert!(matches!(model.screen, Screen::Lobby(_)));
        }
    }
}

fn blocked_lobby() -> LobbyView {
    let mut lobby = lobby_view(5, false);
    lobby.start_blockers = vec![crate::wire_campaign::StartBlocker::FundingNotReady];
    lobby
}

#[test]
fn consent_without_funding_blocker_goes_to_play() {
    let mut model = lobby_model();
    let mut blocked = blocked_lobby();
    blocked.funding_note = FundingNote::HostCredit(host_quote());
    deliver(&mut model, Reply::Lobby(Ok(blocked)));
    issue(&mut model, OperationSlot::Primary, "op-consent");
    model.update(Msg::Toggle(Field::FundingChoice, true));
    // The host confirms credit use; the answer shows no funding blocker.
    let sent = click(&mut model, Intent::Submit(Form::Action));
    assert!(matches!(
        first_call(&sent),
        Some(ApiCall::ConsentHostFunding { .. })
    ));
    assert!(
        matches!(model.screen, Screen::Lobby(_)),
        "not before the answer"
    );
    let mut consented = lobby_view(5, false);
    let mut quote = host_quote();
    quote.consented_at_ms = Some(1);
    quote.is_fundable = true;
    consented.funding_note = FundingNote::HostCredit(quote);
    let effects = deliver(&mut model, Reply::Lobby(Ok(consented)));
    assert!(matches!(model.screen, Screen::Play(_)));
    assert!(calls(&effects).contains(&&ApiCall::GameLaunch {
        session_id: "5e".to_owned()
    }));
}

#[test]
fn a_player_on_the_funding_lobby_goes_to_play_when_a_poll_shows_no_blocker() {
    let mut model = booted(
        Route::Lobby {
            session_id: "5e".to_owned(),
        },
        signed_in(true),
    );
    let mut waiting = blocked_lobby();
    waiting.can_manage = false;
    deliver(&mut model, Reply::Lobby(Ok(waiting.clone())));
    let again = model.update(Msg::TimerFired {
        generation: model.generation,
    });
    assert!(first_call(&again).is_some());
    deliver(&mut model, Reply::Lobby(Ok(waiting.clone())));
    assert!(matches!(model.screen, Screen::Lobby(_)), "still blocked");
    waiting.start_blockers.clear();
    deliver(&mut model, Reply::Lobby(Ok(waiting)));
    assert!(matches!(model.screen, Screen::Play(_)));
}

#[test]
fn a_lobby_without_a_blocker_stays_on_the_lobby() {
    let mut model = lobby_model();
    deliver(&mut model, Reply::Lobby(Ok(lobby_view(5, false))));
    assert!(matches!(model.screen, Screen::Lobby(_)));
}

#[test]
fn a_lobby_action_does_not_start_a_second_polling_chain() {
    let mut model = lobby_model();

    click(&mut model, Intent::CancelLobby);
    let effects = deliver(&mut model, Reply::Lobby(Ok(lobby_view(5, false))));

    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::After { .. }))
    );
}
