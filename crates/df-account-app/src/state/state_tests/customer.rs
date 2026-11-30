use super::*;
use crate::state::{
    RangeError,
    customer_flow::{civil_days, statement_ranges_in, statements_csv},
};
use crate::wire::InstantRange;

/// The exact instants of the local days `from..=to`, for a zone given as its offset at an instant.
fn day_ranges(from: &str, to: &str, offset_east_at: impl Fn(u64) -> i32) -> Vec<InstantRange> {
    statement_ranges_in(civil_days(from), civil_days(to), &offset_east_at)
}

/// The first (or last) instant of one local day.
fn parse_date_ms_in(
    text: &str,
    end_of_day: bool,
    offset_east_at: impl Fn(u64) -> i32,
) -> Option<u64> {
    let ranges = day_ranges(text, text, offset_east_at);
    if end_of_day {
        ranges.last().map(|range| range.to_ms)
    } else {
        ranges.first().map(|range| range.from_ms)
    }
}

fn parse_date_ms(text: &str, end_of_day: bool, offset_east_minutes: i32) -> Option<u64> {
    parse_date_ms_in(text, end_of_day, |_| offset_east_minutes)
}
use crate::{
    money::MICRO_DOLLARS_PER_CENT,
    wire::{
        AllocateRequest, CampaignFunding, CheckoutCreated, CheckoutStatus, CheckoutView,
        CloseAccountRequest, ClosedView, CreateCheckoutRequest, CreditOffers, Direction,
        FundingView, FundsState, LineStatus, PacePreset, PresetOffer, Quantity, Refusal,
        SessionFunding, SetPaceRequest, SettingsView, StatementCategory, StatementLine,
        StatementsView,
    },
    wire_campaign::{
        CampaignCard, CampaignRole, DashboardView, FundingNote, HostCreditView, LobbyView,
    },
};

fn method(id: &str, label: &str) -> crate::wire::PaymentMethod {
    crate::wire::PaymentMethod {
        id: id.to_owned(),
        label: label.to_owned(),
    }
}

fn offers() -> CreditOffers {
    CreditOffers {
        is_test_mode: true,
        methods: vec![method("stripe", "Card")],
        preset_amounts_cents: vec![1000, 2000, 5000],
        custom_minimum_cents: 500,
        custom_maximum_cents: 50_000,
    }
}

fn credit_form() -> Model {
    let mut model = booted(Route::AddCredit, signed_in(true));
    deliver(&mut model, Reply::CreditOffers(Ok(offers())));
    issue(&mut model, OperationSlot::Primary, "op-credit");
    model
}

fn funding(can_choose_pace: bool, with_session: bool) -> FundingView {
    FundingView {
        presets: vec![
            PresetOffer {
                preset: PacePreset::Story,
                ceiling_cents_per_hour: Some(300),
            },
            PresetOffer {
                preset: PacePreset::Custom,
                ceiling_cents_per_hour: None,
            },
        ],
        is_proposed_pricing: true,
        custom_minimum_cents_per_hour: 100,
        custom_maximum_cents_per_hour: 10_000,
        campaigns: vec![CampaignFunding {
            campaign_id: "0c".to_owned(),
            name: "The Drowned Lantern".to_owned(),
            can_choose_pace,
            preset: PacePreset::Immersive,
            ceiling_cents_per_hour: 800,
            session: with_session.then(|| SessionFunding {
                session_id: "5e".to_owned(),
                pot_available_micro_dollars: 24_800_000,
                open_holds_micro_dollars: 700_000,
                spent_micro_dollars: 1_000_000,
                own_allocation_micro_dollars: 10_000_000,
                own_remaining_micro_dollars: 9_000_000,
                runway_at_ceiling_minutes: Some(180),
                runway_at_recent_rate_minutes: None,
                funds: FundsState::Funded,
                contributions_visible: true,
            }),
        }],
    }
}

fn funding_model(can_choose_pace: bool, with_session: bool) -> Model {
    let mut model = booted(Route::Funding, signed_in(true));
    deliver(
        &mut model,
        Reply::Funding(Ok(funding(can_choose_pace, with_session))),
    );
    model
}

#[test]
fn the_dashboard_asks_for_balance_campaigns_and_a_remembered_invitation_together() {
    let model_effects = {
        let mut model = Model::default();
        model.update(Msg::Started {
            route: Route::Dashboard,
            offset_east_minutes: 0,
        });
        deliver(&mut model, Reply::Session(Ok(signed_in(true))))
    };

    let wanted = [ApiCall::Overview, ApiCall::Dashboard, ApiCall::JoinPending];
    for call in &wanted {
        assert!(calls(&model_effects).contains(&call), "{call:?}");
    }
}

#[test]
fn the_dashboard_loads_the_quote_for_its_live_game_before_play_now() {
    let mut model = booted(Route::Dashboard, signed_in(true));
    let effects = deliver(
        &mut model,
        Reply::Dashboard(Ok(DashboardView {
            adventures: Vec::new(),
            campaigns: vec![CampaignCard {
                campaign_id: "0c".to_owned(),
                name: "The Drowned Lantern".to_owned(),
                role: CampaignRole::Host,
                host_name: "Ana".to_owned(),
                party_size: 4,
                last_played_at_ms: None,
                last_saved_at_ms: None,
                live_session_id: Some("5e".to_owned()),
                is_archived: false,
            }],
            can_create: true,
        })),
    );
    assert_eq!(
        first_call(&effects),
        Some(&ApiCall::Lobby {
            session_id: "5e".to_owned()
        })
    );

    deliver(
        &mut model,
        Reply::Lobby(Ok(LobbyView {
            session_id: "5e".to_owned(),
            campaign_id: "0c".to_owned(),
            campaign_name: "The Drowned Lantern".to_owned(),
            can_manage: true,
            start_blockers: Vec::new(),
            members: Vec::new(),
            funding_note: FundingNote::HostCredit(HostCreditView {
                price_version: [1; 16],
                hourly_micro_dollars: 8_000_000,
                available_micro_dollars: 50_000_000,
                cap_micro_dollars: 25_000_000,
                terms_version: 1,
                consented_at_ms: None,
                is_fundable: true,
            }),
            has_started: false,
            poll_seconds: 3,
        })),
    );
    let Screen::Dashboard(screen) = model.screen else {
        panic!("dashboard remains open while its game quote loads");
    };
    assert!(matches!(screen.resume_lobby, Remote::Ready(_)));
}

#[test]
fn play_now_carries_the_quote_the_dashboard_displayed_and_replacing_a_table_carries_none() {
    let mut model = booted(Route::Dashboard, signed_in(true));
    let quote = HostCreditView {
        price_version: [1; 16],
        hourly_micro_dollars: 8_000_000,
        available_micro_dollars: 50_000_000,
        cap_micro_dollars: 25_000_000,
        terms_version: 1,
        consented_at_ms: None,
        is_fundable: true,
    };
    if let Screen::Dashboard(screen) = &mut model.screen {
        screen.resume_lobby = Remote::Ready(LobbyView {
            session_id: "5e".to_owned(),
            campaign_id: "0c".to_owned(),
            campaign_name: "The Drowned Lantern".to_owned(),
            can_manage: true,
            start_blockers: Vec::new(),
            members: Vec::new(),
            funding_note: FundingNote::HostCredit(quote),
            has_started: false,
            poll_seconds: 3,
        });
    }
    model.play_operation = Remote::Ready("play-1".to_owned());
    let effects = click(&mut model, Intent::PlayNow);
    let Some(ApiCall::PlayNow(request)) = first_call(&effects) else {
        panic!("Play now sends a request");
    };
    assert_eq!(
        request.quote,
        Some(crate::wire_campaign::SeenQuote {
            session_id: "5e".to_owned(),
            price_version: [1; 16],
            hourly_micro_dollars: 8_000_000,
            cap_micro_dollars: 25_000_000,
            terms_version: 1,
        })
    );
    model.play_now = Submit::Idle;
    let effects = click(&mut model, Intent::ReplaceTableWith("explore".to_owned()));
    let Some(ApiCall::PlayNow(request)) = first_call(&effects) else {
        panic!("replacing sends a request");
    };
    assert_eq!(request.replace_session_id.as_deref(), Some("5e"));
    assert!(request.quote.is_none());
    assert_eq!(request.adventure_id.as_deref(), Some("explore"));
    let operation = request.operation.clone();
    // The reply never arrives: the same replacement can be confirmed again under the same key,
    // naming the same lobby even though the screen no longer shows it.
    deliver(
        &mut model,
        Reply::PlayNow(Err(ApiError::of(ErrorCode::UnknownOutcome))),
    );
    if let Screen::Dashboard(screen) = &mut model.screen {
        screen.resume_lobby = Remote::Failed(ApiError::of(ErrorCode::NotFound));
    }
    let effects = click(&mut model, Intent::ReplaceTableWith("explore".to_owned()));
    let Some(ApiCall::PlayNow(repeated)) = first_call(&effects) else {
        panic!("the replacement can be repeated");
    };
    assert_eq!(repeated.replace_session_id.as_deref(), Some("5e"));
    assert_eq!(repeated.operation, operation);
    // A definite answer ends it: the next replacement starts from what the screen shows.
    deliver(
        &mut model,
        Reply::PlayNow(Err(ApiError::refused(
            crate::wire::Refusal::TableAlreadyOpen,
        ))),
    );
    assert!(model.play_replace.is_none());
}

#[test]
fn a_custom_amount_outside_the_offered_range_is_refused_before_any_request() {
    let mut model = credit_form();
    click(&mut model, Intent::ChooseCustomAmount);
    type_into(&mut model, Field::CustomAmount, "4.99");

    let effects = submit(&mut model, Form::Credit);

    assert!(calls(&effects).is_empty());
    assert_eq!(
        crate::copy::refused_form_error(&model),
        Some(ApiError::refused(Refusal::AmountOutOfRange))
    );
}

#[test]
fn choosing_a_preset_then_continuing_creates_one_checkout_with_its_operation_id() {
    let mut model = credit_form();
    click(&mut model, Intent::ChooseAmount(2000));

    let effects = submit(&mut model, Form::Credit);
    let again = submit(&mut model, Form::Credit);

    assert_eq!(
        first_call(&effects),
        Some(&ApiCall::CreateCheckout(CreateCheckoutRequest {
            amount_cents: 2000,
            operation: "op-credit".to_owned(),
            method: Some("stripe".to_owned()),
        }))
    );
    assert!(calls(&again).is_empty());
}

#[test]
fn nothing_chosen_is_refused_without_a_request() {
    let mut model = credit_form();

    assert!(calls(&submit(&mut model, Form::Credit)).is_empty());
}

#[test]
fn the_browser_leaves_only_for_our_own_pages_or_the_processors_checkout() {
    for (url, leaves) in [
        ("https://checkout.stripe.com/c/pay/cs_test_1", true),
        ("https://www.sandbox.paypal.com/checkoutnow?token=O1", true),
        ("https://www.paypal.com/checkoutnow?token=O1", false),
        ("/app/credit/return?checkout=0a", true),
        ("//evil.example/app", false),
        ("https://evil.example/", false),
        ("https://checkout.stripe.com.evil.example/", false),
        ("javascript:alert(1)", false),
    ] {
        let mut model = credit_form();
        click(&mut model, Intent::ChooseAmount(1000));
        submit(&mut model, Form::Credit);

        let effects = deliver(
            &mut model,
            Reply::CheckoutCreated(Ok(CheckoutCreated {
                checkout_id: "0a".to_owned(),
                redirect_url: url.to_owned(),
            })),
        );

        assert_eq!(
            has_effect(&effects, &Effect::Leave(url.to_owned())),
            leaves,
            "{url}"
        );
    }
}

#[test]
fn a_checkout_whose_answer_never_came_says_to_look_before_paying_again() {
    let mut model = credit_form();
    click(&mut model, Intent::ChooseAmount(1000));
    submit(&mut model, Form::Credit);

    deliver(
        &mut model,
        Reply::CheckoutCreated(Err(ApiError::of(ErrorCode::UnknownOutcome))),
    );

    let error = crate::copy::refused_form_error(&model);
    assert_eq!(error, Some(ApiError::of(ErrorCode::UnknownOutcome)));
    assert!(
        crate::copy::problem(ApiError::of(ErrorCode::UnknownOutcome))
            .fix
            .contains("so nothing happens twice")
    );
}

#[test]
fn the_payment_return_waits_with_growing_delays_and_then_stops_asking() {
    let mut model = booted(
        Route::CreditReturn {
            checkout: Some("0a".to_owned()),
        },
        signed_in(true),
    );
    let pending = || {
        Reply::Checkout(Ok(CheckoutView {
            checkout_id: "0a".to_owned(),
            amount_cents: 2000,
            status: CheckoutStatus::Pending,
            taken_back_cents: 0,
        }))
    };
    let mut delays = Vec::new();
    for _ in 0..CHECKOUT_POLL_DELAYS_MS.len() {
        for effect in deliver(&mut model, pending()) {
            if let Effect::After { delay_ms, .. } = effect {
                delays.push(delay_ms);
            }
        }
    }

    assert_eq!(delays, CHECKOUT_POLL_DELAYS_MS.to_vec());
    // Out of waiting, the kept attempt is looked at once so the same operation can be replayed.
    assert_eq!(
        deliver(&mut model, pending()),
        vec![Effect::Recall {
            checkout: Some("0a".to_owned())
        }]
    );
    let Screen::CreditReturn(screen) = &model.screen else {
        panic!("payment return");
    };
    assert!(screen.has_stopped_waiting());
}

#[test]
fn a_paid_checkout_stops_the_polling_and_the_timer_asks_again_only_while_waiting() {
    let mut model = booted(
        Route::CreditReturn {
            checkout: Some("0a".to_owned()),
        },
        signed_in(true),
    );

    let effects = deliver(
        &mut model,
        Reply::Checkout(Ok(CheckoutView {
            checkout_id: "0a".to_owned(),
            amount_cents: 2000,
            status: CheckoutStatus::Paid,
            taken_back_cents: 0,
        })),
    );
    let timer = model.update(Msg::TimerFired {
        generation: model.generation,
    });

    assert_eq!(
        effects,
        vec![Effect::Forget {
            checkout: Some("0a".to_owned())
        }],
        "a definite status ends the attempt kept for this checkout"
    );
    assert_eq!(
        first_call(&timer),
        Some(&ApiCall::Checkout {
            checkout_id: "0a".to_owned()
        })
    );
}

#[test]
fn only_the_host_can_open_the_pace_form() {
    let mut member = funding_model(false, false);
    let mut host = funding_model(true, false);

    click(
        &mut member,
        Intent::EditPace {
            campaign_id: "0c".to_owned(),
        },
    );
    click(
        &mut host,
        Intent::EditPace {
            campaign_id: "0c".to_owned(),
        },
    );

    let (Screen::Funding(member_screen), Screen::Funding(host_screen)) =
        (&member.screen, &host.screen)
    else {
        panic!("funding screens");
    };
    assert!(member_screen.edit.is_none());
    assert!(host_screen.edit.is_some());
}

#[test]
fn a_custom_pace_needs_a_ceiling_inside_the_offered_range() {
    let mut model = funding_model(true, false);
    click(
        &mut model,
        Intent::EditPace {
            campaign_id: "0c".to_owned(),
        },
    );
    issue(&mut model, OperationSlot::Primary, "op-pace");
    type_into(&mut model, Field::PacePreset, "custom");
    type_into(&mut model, Field::CustomCeiling, "250");

    let too_high = submit(&mut model, Form::Pace);
    type_into(&mut model, Field::CustomCeiling, "12.50");
    let fine = submit(&mut model, Form::Pace);

    assert!(calls(&too_high).is_empty());
    assert_eq!(
        first_call(&fine),
        Some(&ApiCall::SetPace(SetPaceRequest {
            campaign_id: "0c".to_owned(),
            preset: PacePreset::Custom,
            custom_ceiling_cents_per_hour: Some(1250),
            operation: "op-pace".to_owned(),
        }))
    );
}

#[test]
fn a_preset_pace_sends_no_custom_ceiling_and_the_saved_table_is_remembered() {
    let mut model = funding_model(true, false);
    click(
        &mut model,
        Intent::EditPace {
            campaign_id: "0c".to_owned(),
        },
    );
    issue(&mut model, OperationSlot::Primary, "op-pace");
    type_into(&mut model, Field::PacePreset, "story");

    let effects = submit(&mut model, Form::Pace);
    deliver(&mut model, Reply::PaceSaved(Ok(funding(true, false))));

    let Some(ApiCall::SetPace(request)) = first_call(&effects) else {
        panic!("a pace request");
    };
    assert_eq!(request.custom_ceiling_cents_per_hour, None);
    let Screen::Funding(screen) = &model.screen else {
        panic!("funding");
    };
    assert_eq!(screen.saved_campaign.as_deref(), Some("0c"));
    assert!(screen.edit.is_none());
}

#[test]
fn adding_credit_to_a_table_needs_an_amount_and_the_consent_box() {
    let mut model = funding_model(false, true);
    let effects = click(
        &mut model,
        Intent::EditAllocation {
            session_id: "5e".to_owned(),
        },
    );
    assert!(effects.iter().any(|effect| matches!(
        effect,
        Effect::IssueOperation {
            slot: OperationSlot::Secondary,
            ..
        }
    )));
    issue(&mut model, OperationSlot::Secondary, "op-allocate");

    type_into(&mut model, Field::AllocateAmount, "10");
    let without_consent = submit(&mut model, Form::Allocate);
    tick(&mut model, Field::AllocateConsent, true);
    let with_consent = submit(&mut model, Form::Allocate);

    assert!(calls(&without_consent).is_empty());
    assert_eq!(
        first_call(&with_consent),
        Some(&ApiCall::Allocate(AllocateRequest {
            session_id: "5e".to_owned(),
            amount_cents: 1000,
            consents_to_host_spending: true,
            operation: "op-allocate".to_owned(),
        }))
    );
}

#[test]
fn an_allocation_for_a_session_the_person_does_not_have_opens_nothing() {
    let mut model = funding_model(false, true);

    let effects = click(
        &mut model,
        Intent::EditAllocation {
            session_id: "ffff".to_owned(),
        },
    );

    assert!(effects.is_empty());
}

fn line(index: u64) -> StatementLine {
    StatementLine {
        line_id: format!("{index:x}"),
        at_ms: index,
        category: StatementCategory::TableTime,
        campaign_name: None,
        quantity: Quantity::None,
        direction: Direction::Charge,
        amount_micro_dollars: MICRO_DOLLARS_PER_CENT,
        status: LineStatus::Settled,
    }
}

#[test]
fn older_statement_pages_append_and_the_screen_holds_at_most_the_bound() {
    let mut model = booted(Route::Statements, signed_in(true));
    deliver(
        &mut model,
        Reply::Statements {
            is_continuation: false,
            result: Ok(StatementsView {
                lines: (0..300).map(line).collect(),
                next_cursor: Some("c1".to_owned()),
                totals: Default::default(),
                monthly: Vec::new(),
                per_campaign: Vec::new(),
            }),
        },
    );

    let effects = click(&mut model, Intent::LoadOlderStatements);
    assert_eq!(
        first_call(&effects),
        Some(&ApiCall::Statements {
            cursor: Some("c1".to_owned()),
            filter: crate::wire::StatementFilter::All,
            ranges: None,
        })
    );
    assert!(calls(&click(&mut model, Intent::LoadOlderStatements)).is_empty());
    deliver(
        &mut model,
        Reply::Statements {
            is_continuation: true,
            result: Ok(StatementsView {
                lines: (300..700).map(line).collect(),
                next_cursor: Some("c2".to_owned()),
                totals: Default::default(),
                monthly: Vec::new(),
                per_campaign: Vec::new(),
            }),
        },
    );

    let Screen::Statements(screen) = &model.screen else {
        panic!("statements");
    };
    assert_eq!(
        screen.lines.ready().map(Vec::len),
        Some(MAXIMUM_STATEMENT_LINES)
    );
    assert_eq!(screen.next_cursor, None, "no more pages once full");
}

#[test]
fn a_failed_older_page_keeps_the_lines_already_shown() {
    let mut model = booted(Route::Statements, signed_in(true));
    deliver(
        &mut model,
        Reply::Statements {
            is_continuation: false,
            result: Ok(StatementsView {
                lines: vec![line(1)],
                next_cursor: Some("c1".to_owned()),
                totals: Default::default(),
                monthly: Vec::new(),
                per_campaign: Vec::new(),
            }),
        },
    );
    click(&mut model, Intent::LoadOlderStatements);

    deliver(
        &mut model,
        Reply::Statements {
            is_continuation: true,
            result: Err(ApiError::of(ErrorCode::Unavailable)),
        },
    );

    let Screen::Statements(screen) = &model.screen else {
        panic!("statements");
    };
    assert_eq!(screen.lines.ready().map(Vec::len), Some(1));
    assert!(matches!(screen.more, Submit::Refused(_)));
}

fn settings_model() -> Model {
    let mut model = booted(Route::Settings, signed_in(true));
    deliver(
        &mut model,
        Reply::Settings(Ok(SettingsView {
            email: "ana@example.test".to_owned(),
            display_name: Some("Ana".to_owned()),
            sessions: Vec::new(),
            closure_blockers: Vec::new(),
            created_at_ms: 0,
            is_verified: true,
            terms_version: None,
            terms_accepted_at_ms: None,
            adult_attested_at_ms: None,
            closure_state: crate::wire::ClosureState::Open,
            sign_in_methods: Vec::new(),
            email_preferences: Default::default(),
            export_status: crate::wire::ExportStatus::NotRequested,
        })),
    );
    issue(&mut model, OperationSlot::Primary, "op-profile");
    issue(&mut model, OperationSlot::Secondary, "op-close");
    issue(&mut model, OperationSlot::Export, "op-export");
    model
}

#[test]
fn the_profile_form_starts_from_the_saved_name_and_refreshes_the_session_after_saving() {
    let mut model = settings_model();
    let Screen::Settings(screen) = &model.screen else {
        panic!("settings");
    };
    assert_eq!(screen.display_name, "Ana");
    type_into(&mut model, Field::DisplayName, "Ana B");

    let effects = submit(&mut model, Form::Profile);
    let saved = deliver(
        &mut model,
        Reply::ProfileSaved(Ok(crate::wire::Accepted { accepted: true })),
    );

    assert!(matches!(
        first_call(&effects),
        Some(ApiCall::SaveProfile(_))
    ));
    assert!(calls(&saved).contains(&&ApiCall::Session));
}

#[test]
fn closing_the_account_needs_the_confirmation_box_and_then_the_password() {
    let mut model = settings_model();
    type_into(&mut model, Field::ClosePassword, "secret");

    let unconfirmed = submit(&mut model, Form::Close);
    tick(&mut model, Field::CloseUnderstood, true);
    let confirmed = submit(&mut model, Form::Close);

    assert!(calls(&unconfirmed).is_empty());
    assert_eq!(
        first_call(&confirmed),
        Some(&ApiCall::CloseAccount(CloseAccountRequest {
            password: "secret".to_owned(),
            operation: "op-close".to_owned(),
        }))
    );
}

#[test]
fn a_closed_account_ends_signed_out_with_the_deletion_date_in_a_notice() {
    let mut model = settings_model();
    type_into(&mut model, Field::ClosePassword, "secret");
    tick(&mut model, Field::CloseUnderstood, true);
    submit(&mut model, Form::Close);

    let effects = deliver(
        &mut model,
        Reply::Closed(Ok(ClosedView {
            delete_after_ms: 1_900_000_000_000,
        })),
    );

    assert_eq!(
        model.notice,
        Some(Notice::AccountClosed {
            delete_after_ms: 1_900_000_000_000
        })
    );
    assert_eq!(effects.first(), Some(&Effect::CancelPending));
    assert_eq!(first_call(&effects), Some(&ApiCall::Session));
}

#[test]
fn a_refused_close_clears_the_password_so_it_is_not_kept_on_screen() {
    let mut model = settings_model();
    type_into(&mut model, Field::ClosePassword, "wrong");
    tick(&mut model, Field::CloseUnderstood, true);
    submit(&mut model, Form::Close);

    deliver(
        &mut model,
        Reply::Closed(Err(ApiError::refused(Refusal::WrongPassword))),
    );

    let Screen::Settings(screen) = &model.screen else {
        panic!("settings");
    };
    assert_eq!(screen.close_password, "");
}

#[test]
fn signing_out_the_other_devices_is_one_request_at_a_time() {
    let mut model = settings_model();

    let first = click(&mut model, Intent::RevokeOtherSessions);
    let second = click(&mut model, Intent::RevokeOtherSessions);

    assert_eq!(first_call(&first), Some(&ApiCall::RevokeOtherSessions));
    assert!(calls(&second).is_empty());
}

#[test]
fn the_dashboard_loads_only_what_it_shows() {
    let mut model = Model::default();
    model.update(Msg::Started {
        route: Route::Dashboard,
        offset_east_minutes: 0,
    });
    let effects = deliver(&mut model, Reply::Session(Ok(signed_in(true))));
    let sent = calls(&effects);
    assert!(sent.iter().any(|call| **call == ApiCall::Overview));
    assert!(sent.iter().all(|call| **call != ApiCall::AccountStats));
    assert!(
        sent.iter()
            .all(|call| !matches!(call, ApiCall::Assets { .. }))
    );
}

#[test]
fn play_sessions_and_assets_pages_load_and_page_older() {
    let mut model = booted(Route::PlaySessions, signed_in(true));
    deliver(
        &mut model,
        Reply::PlaySessions {
            is_continuation: false,
            result: Ok(crate::wire::PlaySessionsView {
                sessions: vec![crate::wire::PlaySessionRow {
                    session_id: "s1".to_owned(),
                    campaign_id: "c1".to_owned(),
                    campaign_name: "Keep".to_owned(),
                    started_at_ms: 1,
                    ended_at_ms: Some(2),
                    duration_seconds: 60,
                    players: 3,
                    spent_micro_dollars: 1,
                }],
                next_cursor: Some("c1".to_owned()),
            }),
        },
    );
    let effects = click(&mut model, Intent::LoadOlderPlaySessions);
    assert_eq!(
        first_call(&effects),
        Some(&ApiCall::PlaySessions {
            cursor: Some("c1".to_owned())
        })
    );

    let mut model = booted(Route::Assets, signed_in(true));
    let effects = click(
        &mut model,
        Intent::SetAssetKind(Some(crate::wire::AssetKind::Music)),
    );
    assert_eq!(
        first_call(&effects),
        Some(&ApiCall::Assets {
            kind: Some(crate::wire::AssetKind::Music),
            cursor: None,
        })
    );
}

#[test]
fn the_change_email_and_password_forms_validate_before_sending() {
    let mut model = settings_model();
    // Password mismatch is refused locally.
    type_into(&mut model, Field::CurrentPassword, "the current password");
    type_into(&mut model, Field::Password, "a new long passphrase");
    type_into(
        &mut model,
        Field::Confirmation,
        "a different long passphrase",
    );
    assert!(calls(&submit(&mut model, Form::ChangePassword)).is_empty());
    // Matching passwords send the change.
    type_into(&mut model, Field::Confirmation, "a new long passphrase");
    let sent = submit(&mut model, Form::ChangePassword);
    assert!(matches!(
        first_call(&sent),
        Some(ApiCall::ChangePassword(_))
    ));
    // An empty new email is refused locally.
    let mut model = settings_model();
    let sent = submit(&mut model, Form::ChangeEmail);
    assert!(calls(&sent).is_empty());
    type_into(&mut model, Field::NewEmail, "new@example.test");
    type_into(&mut model, Field::EmailPassword, "the current password");
    let sent = submit(&mut model, Form::ChangeEmail);
    assert!(matches!(first_call(&sent), Some(ApiCall::ChangeEmail(_))));
}

#[test]
fn statements_csv_and_date_parsing_are_plain_and_bounded() {
    assert_eq!(
        parse_date_ms("2026-01-31", false, 0),
        Some(1_769_817_600_000)
    );
    // The day starts and ends in the viewer's time zone (UTC+2 here).
    assert_eq!(
        parse_date_ms("2026-01-31", false, 120),
        Some(1_769_817_600_000 - 7_200_000)
    );
    assert_eq!(
        parse_date_ms("2026-01-31", true, 0),
        Some(1_769_817_600_000 + 86_399_999)
    );
    // Not on the calendar: refused, never rolled over or left unbounded.
    for bad in [
        "not a date",
        "2026-02-31",
        "2026-13-01",
        "2025-02-29",
        "99999-01-01",
        "1969-12-31",
        "",
    ] {
        assert_eq!(parse_date_ms(bad, false, 0), None, "{bad}");
    }
    assert!(parse_date_ms("2028-02-29", false, 0).is_some());
    let csv = statements_csv(&[line(1)], 0);
    assert!(csv.starts_with(
        "date,what,campaign,amount,status
"
    ));
    assert!(!csv.contains("micro"));
    assert!(csv.contains(",-"));
}

/// A small RFC 4180 reader: rows of fields, quoted fields may hold commas, quotes and newlines.
fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let (mut rows, mut row, mut field) = (Vec::new(), Vec::new(), String::new());
    let (mut in_quotes, mut chars) = (false, text.chars().peekable());
    while let Some(character) = chars.next() {
        match (in_quotes, character) {
            (true, '"') if chars.peek() == Some(&'"') => {
                field.push('"');
                chars.next();
            }
            (true, '"') => in_quotes = false,
            (false, '"') => in_quotes = true,
            (false, ',') => row.push(std::mem::take(&mut field)),
            // A record ends at CRLF, LF or a bare CR when it is not inside quotes.
            (false, '\r') if chars.peek() == Some(&'\n') => {}
            (false, '\n' | '\r') => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            (_, other) => field.push(other),
        }
    }
    rows
}

#[test]
fn every_exported_row_has_the_header_s_columns_even_for_large_and_awkward_values() {
    let mut big_credit = line(1);
    big_credit.direction = Direction::Credit;
    big_credit.amount_micro_dollars = 1_234_560_000;
    let mut big_charge = line(2);
    big_charge.amount_micro_dollars = 12_345_670_001;
    big_charge.campaign_name = Some("The \"Keep\", north".to_owned());
    let rows = parse_csv(&statements_csv(&[big_credit, big_charge], 0));
    assert_eq!(rows.len(), 3);
    assert!(rows.iter().all(|row| row.len() == 5), "{rows:?}");
    assert_eq!(rows[1][3], "1234.56", "a credit of $1,234.56");
    assert_eq!(rows[2][3], "-12345.68", "a charge rounds up to the cent");
    assert_eq!(rows[2][2], "The \"Keep\", north");
    assert!(rows[1..].iter().all(|row| row[3].parse::<f64>().is_ok()));
}

#[test]
fn a_price_changed_refusal_reloads_the_dashboard_so_the_new_quote_can_be_accepted() {
    let mut model = booted(Route::Dashboard, signed_in(true));
    let effects = deliver(
        &mut model,
        Reply::PlayNow(Err(ApiError::refused(crate::wire::Refusal::PriceChanged))),
    );
    assert!(calls(&effects).contains(&&ApiCall::Dashboard));
    // The refusal stays shown; the same operation is kept, nothing was created.
    assert!(model.play_now.error().is_some());
}

#[test]
fn a_dashboard_waiting_for_the_free_play_credit_keeps_asking_with_a_bounded_backoff_until_it_is_final()
 {
    use crate::{
        state::customer_flow::TRIAL_POLL_DELAYS_MS,
        wire::{BalanceView, OverviewView, TrialView},
    };
    let mut model = booted(Route::Dashboard, signed_in(true));
    let overview = |trial| {
        Reply::Overview(Ok(OverviewView {
            balance: BalanceView {
                purchased_available_micro_dollars: 0,
                promotional_available_micro_dollars: 0,
                allocated_micro_dollars: 0,
                reserved_micro_dollars: 0,
                consumed_this_month_micro_dollars: 0,
            },
            trial,
        }))
    };
    let mut delays = Vec::new();
    for _ in 0..TRIAL_POLL_DELAYS_MS.len() {
        for effect in deliver(&mut model, overview(TrialView::Pending)) {
            if let Effect::After { delay_ms, .. } = effect {
                delays.push(delay_ms);
            }
        }
        assert!(
            calls(&model.update(Msg::TimerFired {
                generation: model.generation
            }))
            .contains(&&ApiCall::Overview),
            "the timer asks for the overview again"
        );
    }
    assert_eq!(delays, TRIAL_POLL_DELAYS_MS.to_vec());
    // After the fast reads the waits back off to a ceiling and go on for as long as the credit
    // may still change, however the server describes it (pending, then delayed, then added).
    let mut later = Vec::new();
    for _ in 0..8 {
        for effect in deliver(&mut model, overview(TrialView::Delayed)) {
            if let Effect::After { delay_ms, .. } = effect {
                later.push(delay_ms);
            }
        }
    }
    assert_eq!(
        later,
        [
            15_000, 30_000, 60_000, 60_000, 60_000, 60_000, 60_000, 60_000
        ]
    );
    // A failed read keeps what is shown and keeps asking.
    let kept = deliver(
        &mut model,
        Reply::Overview(Err(ApiError::of(ErrorCode::Unavailable))),
    );
    assert!(has_effect_after(&kept));
    assert!(matches!(
        &model.screen,
        Screen::Dashboard(screen) if matches!(screen.overview, Remote::Ready(_))
    ));
    assert!(
        deliver(&mut model, overview(TrialView::NotEligible)).is_empty(),
        "a refusal is final"
    );
    assert!(
        deliver(
            &mut model,
            overview(TrialView::Active {
                granted_micro_dollars: 1,
                remaining_micro_dollars: 1
            })
        )
        .is_empty()
    );
}

fn has_effect_after(effects: &[Effect]) -> bool {
    effects
        .iter()
        .any(|effect| matches!(effect, Effect::After { .. }))
}

#[test]
fn a_checkout_attempt_is_kept_until_its_outcome_is_known_and_resumes_after_a_reload() {
    let mut model = credit_form();
    click(&mut model, Intent::ChooseAmount(2000));
    let effects = submit(&mut model, Form::Credit);
    assert!(has_effect(
        &effects,
        &Effect::Remember {
            attempt: crate::state::PendingCheckout {
                operation: "op-credit".to_owned(),
                amount_cents: 2000,
                method: Some("stripe".to_owned()),
                account: Some("ana@example.test".to_owned()),
            },
        }
    ));
    // An unknown outcome keeps the attempt; nothing forgets it.
    let unknown = deliver(
        &mut model,
        Reply::CheckoutCreated(Err(ApiError::of(ErrorCode::UnknownOutcome))),
    );
    assert!(!has_effect(&unknown, &Effect::Forget { checkout: None }));

    // After a reload the page asks for the kept attempt, resumes it, and a freshly issued
    // operation id does not replace it.
    let mut reloaded = booted(Route::AddCredit, signed_in(true));
    deliver(&mut reloaded, Reply::CreditOffers(Ok(offers())));
    reloaded.update(Msg::Recalled(Some(pending_attempt("op-credit", 2000))));
    issue(&mut reloaded, OperationSlot::Primary, "op-fresh");
    let effects = submit(&mut reloaded, Form::Credit);
    assert!(has_effect(
        &effects,
        &Effect::Remember {
            attempt: crate::state::PendingCheckout {
                operation: "op-credit".to_owned(),
                amount_cents: 2000,
                method: Some("stripe".to_owned()),
                account: Some("ana@example.test".to_owned()),
            },
        }
    ));

    // A good answer leaves the page; the runtime forgets the attempt once the navigation started.
    let done = deliver(
        &mut reloaded,
        Reply::CheckoutCreated(Ok(CheckoutCreated {
            checkout_id: "0a".to_owned(),
            redirect_url: "/app/credit/return?checkout=0a".to_owned(),
        })),
    );
    assert!(has_effect(
        &done,
        &Effect::Leave("/app/credit/return?checkout=0a".to_owned())
    ));
    assert!(!has_effect(&done, &Effect::Forget { checkout: None }));
}

#[test]
fn a_withdrawn_play_now_asks_for_a_new_operation_and_a_table_conflict_reloads_the_dashboard() {
    let mut model = booted(Route::Dashboard, signed_in(true));
    model.play_operation = Remote::Ready("old".to_owned());
    let effects = deliver(
        &mut model,
        Reply::PlayNow(Err(ApiError::refused(crate::wire::Refusal::TableWithdrawn))),
    );
    assert!(effects.iter().any(|effect| matches!(
        effect,
        Effect::IssueOperation {
            slot: OperationSlot::Primary,
            ..
        }
    )));
    assert!(matches!(model.play_operation, Remote::Loading));
    // The dashboard's open table may be the one that ended: it is reloaded.
    assert!(calls(&effects).contains(&&ApiCall::Dashboard));
    for refusal in [
        crate::wire::Refusal::TableAlreadyOpen,
        crate::wire::Refusal::TableRunning,
    ] {
        model.play_operation = Remote::Ready("conflicting".to_owned());
        let effects = deliver(&mut model, Reply::PlayNow(Err(ApiError::refused(refusal))));
        assert!(calls(&effects).contains(&&ApiCall::Dashboard));
        // A definite refusal never leaves the browser on the key it conflicted under.
        assert!(matches!(model.play_operation, Remote::Loading));
        assert!(effects.iter().any(|effect| matches!(
            effect,
            Effect::IssueOperation {
                slot: OperationSlot::Primary,
                ..
            }
        )));
    }
    // Not enough credit reloads the dashboard (the balance shown) and keeps the key.
    model.play_operation = Remote::Ready("same".to_owned());
    let effects = deliver(
        &mut model,
        Reply::PlayNow(Err(ApiError::refused(
            crate::wire::Refusal::InsufficientCredit,
        ))),
    );
    assert!(calls(&effects).contains(&&ApiCall::Dashboard));
    assert_eq!(
        model.play_operation.ready().map(String::as_str),
        Some("same")
    );
}

#[test]
fn only_play_nows_own_control_carries_the_price_it_displays() {
    let mut model = booted(Route::Dashboard, signed_in(true));
    let quote = HostCreditView {
        price_version: [1; 16],
        hourly_micro_dollars: 8_000_000,
        available_micro_dollars: 50_000_000,
        cap_micro_dollars: 25_000_000,
        terms_version: 1,
        consented_at_ms: None,
        is_fundable: true,
    };
    if let Screen::Dashboard(screen) = &mut model.screen {
        screen.resume_lobby = Remote::Ready(LobbyView {
            session_id: "5e".to_owned(),
            campaign_id: "0c".to_owned(),
            campaign_name: "Free Roam".to_owned(),
            can_manage: true,
            start_blockers: Vec::new(),
            members: Vec::new(),
            funding_note: FundingNote::HostCredit(quote),
            has_started: false,
            poll_seconds: 3,
        });
    }
    model.play_operation = Remote::Ready("op-card".to_owned());
    let effects = click(&mut model, Intent::PlayAdventure("explore".to_owned()));
    let Some(ApiCall::PlayNow(card)) = first_call(&effects) else {
        panic!("a named adventure sends a request");
    };
    // A card press opens or resumes the table; it never asks the server to approve credit.
    assert!(card.quote.is_none());
    model.play_now = Submit::Idle;
    model.play_operation = Remote::Ready("op-now".to_owned());
    let effects = click(&mut model, Intent::PlayNow);
    let Some(ApiCall::PlayNow(own)) = first_call(&effects) else {
        panic!("Play now sends a request");
    };
    assert!(own.quote.is_some());
}

fn credit_form_after_submit() -> Model {
    let mut model = credit_form();
    click(&mut model, Intent::ChooseAmount(2000));
    submit(&mut model, Form::Credit);
    model
}

#[test]
fn a_busy_or_unknown_checkout_reply_keeps_the_reference_and_locks_the_amount() {
    for code in [
        ErrorCode::Busy,
        ErrorCode::UnknownOutcome,
        ErrorCode::Unavailable,
    ] {
        let mut model = credit_form_after_submit();
        let effects = deliver(&mut model, Reply::CheckoutCreated(Err(ApiError::of(code))));
        assert!(
            !has_effect(&effects, &Effect::Forget { checkout: None }),
            "{code:?}"
        );
        let Screen::AddCredit(form) = &model.screen else {
            panic!("add credit");
        };
        assert_eq!(form.locked_cents, Some(2000), "{code:?}");

        // The locked amount cannot be edited, and a second send replays the same operation.
        click(&mut model, Intent::ChooseAmount(5000));
        model.update(Msg::Edit(Field::CustomAmount, "9".to_owned()));
        let effects = submit(&mut model, Form::Credit);
        assert!(has_effect(
            &effects,
            &Effect::Remember {
                attempt: crate::state::PendingCheckout {
                    operation: "op-credit".to_owned(),
                    amount_cents: 2000,
                    method: Some("stripe".to_owned()),
                    account: Some("ana@example.test".to_owned()),
                },
            }
        ));
    }
}

#[test]
fn a_definite_refusal_forgets_the_reference_and_unlocks_the_amount() {
    let mut model = credit_form_after_submit();
    let effects = deliver(
        &mut model,
        Reply::CheckoutCreated(Err(ApiError::of(ErrorCode::Forbidden))),
    );
    assert!(has_effect(&effects, &Effect::Forget { checkout: None }));
    // The attempt is over for good: the next one starts from a fresh operation.
    assert!(effects.iter().any(|effect| matches!(
        effect,
        Effect::IssueOperation {
            slot: OperationSlot::Primary,
            ..
        }
    )));
    let Screen::AddCredit(form) = &model.screen else {
        panic!("add credit");
    };
    assert_eq!(form.locked_cents, None);
}

#[test]
fn a_resumed_attempt_is_locked_to_its_original_amount() {
    let mut model = credit_form();
    model.update(Msg::Recalled(Some(pending_attempt("op-credit", 2000))));
    click(&mut model, Intent::ChooseAmount(5000));
    let Screen::AddCredit(form) = &model.screen else {
        panic!("add credit");
    };
    assert_eq!(form.locked_cents, Some(2000));
    assert_eq!(form.choice, Some(AmountChoice::Custom));
    assert_eq!(form.custom, "20.00");
}

#[test]
fn a_browser_that_would_not_keep_the_reference_says_so() {
    let mut model = credit_form_after_submit();
    model.update(Msg::ReferenceNotKept);
    let Screen::AddCredit(form) = &model.screen else {
        panic!("add credit");
    };
    assert!(form.reference_not_kept);
}

#[test]
fn a_recalled_attempt_on_the_return_screen_replays_the_same_operation() {
    let mut model = booted(
        Route::CreditReturn {
            checkout: Some("0a".to_owned()),
        },
        signed_in(true),
    );
    let effects = model.update(Msg::Recalled(Some(pending_attempt("op-credit", 2000))));
    assert_eq!(
        first_call(&effects),
        Some(&ApiCall::CreateCheckout(CreateCheckoutRequest {
            amount_cents: 2000,
            operation: "op-credit".to_owned(),
            method: None,
        }))
    );
}

#[test]
fn a_good_checkout_is_bound_to_its_attempt_and_a_refused_navigation_can_be_retried() {
    let mut model = credit_form_after_submit();
    let effects = deliver(
        &mut model,
        Reply::CheckoutCreated(Ok(CheckoutCreated {
            checkout_id: "0b".to_owned(),
            redirect_url: "https://checkout.stripe.com/c/pay/x".to_owned(),
        })),
    );
    assert!(has_effect(
        &effects,
        &Effect::Bind {
            checkout: "0b".to_owned()
        }
    ));
    assert!(!has_effect(&effects, &Effect::Forget { checkout: None }));
    // The browser would not start the navigation: the form says so and can submit again.
    let effects = model.update(Msg::LeaveRefused);
    assert!(has_effect(
        &effects,
        &Effect::Focus(FocusTarget::ErrorSummary)
    ));
    let Screen::AddCredit(form) = &model.screen else {
        panic!("add credit");
    };
    assert_eq!(
        form.submit,
        Submit::Refused(ApiError::of(ErrorCode::Unavailable))
    );
}

#[test]
fn a_dashboard_whose_first_overview_failed_for_a_passing_reason_asks_again() {
    let mut model = booted(Route::Dashboard, signed_in(true));
    let failed = deliver(
        &mut model,
        Reply::Overview(Err(ApiError::of(ErrorCode::Unavailable))),
    );
    assert!(has_effect_after(&failed), "a timeout is not the end of it");
    assert!(
        calls(&model.update(Msg::TimerFired {
            generation: model.generation
        }))
        .contains(&&ApiCall::Overview)
    );
    let refused = deliver(
        &mut model,
        Reply::Overview(Err(ApiError::of(ErrorCode::Forbidden))),
    );
    assert!(!has_effect_after(&refused), "a refusal is not retried");
}

#[test]
fn with_two_ways_to_pay_the_customer_must_choose_and_the_choice_is_sent() {
    let mut model = booted(Route::AddCredit, signed_in(true));
    let mut two = offers();
    two.methods = vec![method("stripe", "Card"), method("paypal", "PayPal")];
    deliver(&mut model, Reply::CreditOffers(Ok(two)));
    issue(&mut model, OperationSlot::Primary, "op-credit");
    click(&mut model, Intent::ChooseAmount(2000));
    // Nothing is guessed: submitting without a choice sends nothing and says so.
    let effects = submit(&mut model, Form::Credit);
    assert!(calls(&effects).is_empty());
    assert_eq!(
        crate::copy::refused_form_error(&model),
        Some(ApiError::refused(Refusal::MethodNotChosen))
    );
    click(&mut model, Intent::ChooseMethod("paypal".to_owned()));
    // A method that is not offered is ignored.
    click(&mut model, Intent::ChooseMethod("bank".to_owned()));
    let effects = submit(&mut model, Form::Credit);
    assert_eq!(
        first_call(&effects),
        Some(&ApiCall::CreateCheckout(CreateCheckoutRequest {
            amount_cents: 2000,
            operation: "op-credit".to_owned(),
            method: Some("paypal".to_owned()),
        }))
    );
}

#[test]
fn with_no_way_to_pay_checkout_is_refused_before_anything_is_sent() {
    let mut model = booted(Route::AddCredit, signed_in(true));
    let mut none = offers();
    none.methods.clear();
    deliver(&mut model, Reply::CreditOffers(Ok(none)));
    issue(&mut model, OperationSlot::Primary, "op-credit");
    click(&mut model, Intent::ChooseAmount(2000));
    assert!(calls(&submit(&mut model, Form::Credit)).is_empty());
}

#[test]
fn starting_over_drops_the_locked_attempt_and_asks_for_a_fresh_operation() {
    let mut model = credit_form_after_submit();
    deliver(
        &mut model,
        Reply::CheckoutCreated(Err(ApiError::of(ErrorCode::UnknownOutcome))),
    );
    let effects = click(&mut model, Intent::StartOver);
    assert!(has_effect(&effects, &Effect::Forget { checkout: None }));
    assert!(effects.iter().any(|effect| matches!(
        effect,
        Effect::IssueOperation {
            slot: OperationSlot::Primary,
            ..
        }
    )));
    let Screen::AddCredit(form) = &model.screen else {
        panic!("add credit");
    };
    assert_eq!(form.locked_cents, None);
    assert!(form.operation.ready().is_none());
}

fn pending_attempt(operation: &str, amount_cents: u32) -> crate::state::PendingCheckout {
    crate::state::PendingCheckout {
        operation: operation.to_owned(),
        amount_cents,
        method: None,
        account: None,
    }
}

#[test]
fn a_resumed_attempt_keeps_its_chosen_method_and_belongs_to_one_person() {
    let mut model = booted(Route::AddCredit, signed_in(true));
    let mut two = offers();
    two.methods = vec![method("stripe", "Card"), method("paypal", "PayPal")];
    deliver(&mut model, Reply::CreditOffers(Ok(two)));
    // Another person's attempt in this tab is not resumed.
    let mut other = pending_attempt("op-credit", 2000);
    other.account = Some("someone-else@example.test".to_owned());
    model.update(Msg::Recalled(Some(other)));
    let Screen::AddCredit(form) = &model.screen else {
        panic!("add credit");
    };
    assert_eq!(form.locked_cents, None);
    // This person's attempt comes back with the way to pay it was started with.
    let mut mine = pending_attempt("op-credit", 2000);
    mine.method = Some("paypal".to_owned());
    model.update(Msg::Recalled(Some(mine)));
    let Screen::AddCredit(form) = &model.screen else {
        panic!("add credit");
    };
    assert_eq!(form.locked_cents, Some(2000));
    assert_eq!(form.method.as_deref(), Some("paypal"));
}

#[test]
fn a_cancelled_payment_keeps_the_attempt_so_the_same_checkout_can_be_resumed() {
    let mut model = booted(
        Route::CreditReturn {
            checkout: Some("0a".to_owned()),
        },
        signed_in(true),
    );
    let effects = deliver(
        &mut model,
        Reply::Checkout(Ok(CheckoutView {
            checkout_id: "0a".to_owned(),
            amount_cents: 2000,
            status: CheckoutStatus::Cancelled,
            taken_back_cents: 0,
        })),
    );
    // The order may still be payable: the kept attempt is what continuing resumes.
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::Forget { .. }))
    );
}

#[test]
fn a_resumed_attempt_saved_before_methods_were_kept_can_still_be_continued() {
    let mut model = booted(Route::AddCredit, signed_in(true));
    let mut two = offers();
    two.methods = vec![method("stripe", "Card"), method("paypal", "PayPal")];
    deliver(&mut model, Reply::CreditOffers(Ok(two)));
    model.update(Msg::Recalled(Some(pending_attempt("op-credit", 2000))));
    let effects = submit(&mut model, Form::Credit);
    // The attempt was issued: it replays without a choice rather than refusing for want of one.
    assert_eq!(
        first_call(&effects),
        Some(&ApiCall::CreateCheckout(CreateCheckoutRequest {
            amount_cents: 2000,
            operation: "op-credit".to_owned(),
            method: None,
        }))
    );
}

fn statements_page(first: u64, next_cursor: Option<&str>) -> Reply {
    Reply::Statements {
        is_continuation: false,
        result: Ok(StatementsView {
            lines: vec![line(first)],
            next_cursor: next_cursor.map(str::to_owned),
            totals: Default::default(),
            monthly: Vec::new(),
            per_campaign: Vec::new(),
        }),
    }
}

#[test]
fn a_date_that_is_not_on_the_calendar_is_refused_inline_and_asks_for_nothing() {
    let mut model = booted(Route::Statements, signed_in(true));
    deliver(&mut model, statements_page(1, None));
    type_into(&mut model, Field::StatementFrom, "2026-02-31");
    let effects = click(
        &mut model,
        Intent::SetStatementFilter(crate::wire::StatementFilter::All),
    );
    assert!(calls(&effects).is_empty(), "no unbounded query is sent");
    let Screen::Statements(screen) = &model.screen else {
        panic!("statements");
    };
    assert_eq!(screen.range_error, Some(RangeError::FromNotADate));
    assert!(screen.lines.ready().is_some(), "the lines on screen stay");

    type_into(&mut model, Field::StatementFrom, "2026-03-05");
    type_into(&mut model, Field::StatementTo, "2026-03-01");
    let effects = click(
        &mut model,
        Intent::SetStatementFilter(crate::wire::StatementFilter::All),
    );
    assert!(calls(&effects).is_empty());
    let Screen::Statements(screen) = &model.screen else {
        panic!("statements");
    };
    assert_eq!(screen.range_error, Some(RangeError::Reversed));
}

#[test]
fn an_older_answer_cannot_replace_or_extend_a_newer_filter() {
    let mut model = booted(Route::Statements, signed_in(true));
    deliver(&mut model, statements_page(1, Some("c1")));
    // A page after the lines on screen is asked for, then the filter changes before it answers.
    click(&mut model, Intent::LoadOlderStatements);
    let stale_generation = model.generation;
    type_into(&mut model, Field::StatementFrom, "2026-03-01");
    let effects = click(
        &mut model,
        Intent::SetStatementFilter(crate::wire::StatementFilter::Spend),
    );
    assert!(has_effect(&effects, &Effect::CancelPending));
    assert!(matches!(
        first_call(&effects),
        Some(ApiCall::Statements {
            cursor: None,
            filter: crate::wire::StatementFilter::Spend,
            ranges,
        }) if ranges.as_ref().is_some_and(|ranges| ranges.len() == 1)
    ));
    // The late answer to the old request is dropped, whatever it holds.
    model.update(Msg::Replied {
        generation: stale_generation,
        reply: Reply::Statements {
            is_continuation: true,
            result: Ok(StatementsView {
                lines: vec![line(99)],
                next_cursor: None,
                totals: Default::default(),
                monthly: Vec::new(),
                per_campaign: Vec::new(),
            }),
        },
    });
    let Screen::Statements(screen) = &model.screen else {
        panic!("statements");
    };
    assert!(matches!(screen.lines, Remote::Loading));
    deliver(&mut model, statements_page(2, Some("c9")));
    // The next page is asked for under the applied filter, not under what is typed now.
    type_into(&mut model, Field::StatementFrom, "2020-01-01");
    let effects = click(&mut model, Intent::LoadOlderStatements);
    let Some(ApiCall::Statements { filter, ranges, .. }) = first_call(&effects) else {
        panic!("a statements call");
    };
    assert_eq!(*filter, crate::wire::StatementFilter::Spend);
    assert_eq!(
        ranges
            .as_ref()
            .and_then(|ranges| ranges.first())
            .map(|range| range.from_ms),
        parse_date_ms("2026-03-01", false, 0)
    );
}

#[test]
fn clearing_the_filters_asks_for_everything_again() {
    let mut model = booted(Route::Statements, signed_in(true));
    deliver(&mut model, statements_page(1, None));
    type_into(&mut model, Field::StatementTo, "2026-03-01");
    click(
        &mut model,
        Intent::SetStatementFilter(crate::wire::StatementFilter::TopUps),
    );
    let effects = click(&mut model, Intent::ClearStatementFilters);
    assert_eq!(
        first_call(&effects),
        Some(&ApiCall::Statements {
            cursor: None,
            filter: crate::wire::StatementFilter::All,
            ranges: None,
        })
    );
    let Screen::Statements(screen) = &model.screen else {
        panic!("statements");
    };
    assert!(!screen.is_filtered());
    assert!(screen.to_text.is_empty());
}

#[test]
fn a_quick_filter_asks_again_for_a_balance_whose_answer_it_dropped() {
    use crate::wire::{BalanceView, OverviewView, TrialView};
    let mut model = booted(Route::Statements, signed_in(true));
    let stale_generation = model.generation;
    // A filter is applied before the first balance answer arrives: that answer is dropped.
    let effects = click(
        &mut model,
        Intent::SetStatementFilter(crate::wire::StatementFilter::Spend),
    );
    assert!(has_effect(&effects, &Effect::CancelPending));
    assert!(calls(&effects).contains(&&ApiCall::Overview));
    let overview = Reply::Overview(Ok(OverviewView {
        balance: BalanceView {
            purchased_available_micro_dollars: 500,
            promotional_available_micro_dollars: 0,
            allocated_micro_dollars: 0,
            reserved_micro_dollars: 0,
            consumed_this_month_micro_dollars: 0,
        },
        trial: TrialView::NotEligible,
    }));
    model.update(Msg::Replied {
        generation: stale_generation,
        reply: overview.clone(),
    });
    let Screen::Statements(screen) = &model.screen else {
        panic!("statements");
    };
    assert!(matches!(screen.overview, Remote::Loading));
    deliver(&mut model, overview);
    let Screen::Statements(screen) = &model.screen else {
        panic!("statements");
    };
    assert!(screen.overview.ready().is_some(), "the balance is shown");
    // Once shown, the balance is not asked for again on the next filter.
    let effects = click(
        &mut model,
        Intent::SetStatementFilter(crate::wire::StatementFilter::All),
    );
    assert!(!calls(&effects).contains(&&ApiCall::Overview));
}

fn settings_reply(status: crate::wire::ExportStatus) -> Reply {
    Reply::Settings(Ok(SettingsView {
        email: "ana@example.test".to_owned(),
        display_name: Some("Ana".to_owned()),
        sessions: Vec::new(),
        closure_blockers: Vec::new(),
        created_at_ms: 0,
        is_verified: true,
        terms_version: None,
        terms_accepted_at_ms: None,
        adult_attested_at_ms: None,
        closure_state: crate::wire::ClosureState::Open,
        sign_in_methods: Vec::new(),
        email_preferences: Default::default(),
        export_status: status,
    }))
}

fn fire_timer(model: &mut Model) -> Vec<Effect> {
    let generation = model.generation;
    model.update(Msg::TimerFired { generation })
}

fn wait_of(effects: &[Effect]) -> Option<u32> {
    effects.iter().find_map(|effect| match effect {
        Effect::After { delay_ms, .. } => Some(*delay_ms),
        _ => None,
    })
}

#[test]
fn an_export_goes_from_asked_to_ready_to_a_download_the_browser_was_asked_for_without_a_reload() {
    use crate::wire::ExportStatus;
    let mut model = settings_model();
    // Nothing is ready, so a download is refused at the gate: nothing is sent.
    type_into(
        &mut model,
        Field::ExportPassword,
        "a long enough passphrase",
    );
    assert!(calls(&submit(&mut model, Form::ExportDownload)).is_empty());

    // Asking sends the request; the answer is "being prepared" and the page starts to check.
    let effects = submit(&mut model, Form::Export);
    assert!(matches!(
        first_call(&effects),
        Some(ApiCall::RequestExport(_))
    ));
    type_into(&mut model, Field::DisplayName, "Ana typed this meanwhile");
    let effects = deliver(
        &mut model,
        Reply::ExportRequested(Ok(crate::wire::ExportView {
            status: ExportStatus::Requested,
            requested_at_ms: Some(5),
        })),
    );
    assert_eq!(wait_of(&effects), Some(2_000));

    // Each check reads the settings again; still being prepared means another, longer wait, and
    // what the person typed in the meantime is kept.
    let effects = fire_timer(&mut model);
    assert_eq!(first_call(&effects), Some(&ApiCall::Settings));
    let effects = deliver(&mut model, settings_reply(ExportStatus::Requested));
    assert_eq!(wait_of(&effects), Some(3_000));
    fire_timer(&mut model);
    let effects = deliver(&mut model, settings_reply(ExportStatus::Ready));
    assert!(wait_of(&effects).is_none(), "ready: no more checks");
    let Screen::Settings(screen) = &model.screen else {
        panic!("settings");
    };
    assert_eq!(screen.display_name, "Ana typed this meanwhile");
    assert_eq!(
        screen.export_view.as_ref().map(|view| view.status),
        Some(ExportStatus::Ready)
    );

    // Ready opens the gate: the password is checked again and the file is handed to the browser.
    type_into(
        &mut model,
        Field::ExportPassword,
        "a long enough passphrase",
    );
    let effects = submit(&mut model, Form::ExportDownload);
    assert!(matches!(
        first_call(&effects),
        Some(ApiCall::DownloadExport(_))
    ));
    let file = crate::wire::ExportDocumentView {
        filename: "dungeonflux-account-data.json".to_owned(),
        document: "{}".to_owned(),
    };
    let effects = deliver(&mut model, Reply::ExportDownloaded(Ok(file.clone())));
    assert!(has_effect(
        &effects,
        &Effect::DownloadFile {
            filename: file.filename.clone(),
            content: file.document.clone(),
        }
    ));
    let Screen::Settings(screen) = &model.screen else {
        panic!("settings");
    };
    assert_eq!(
        screen.export_download,
        crate::state::ExportDownload::Waiting
    );
    assert!(
        screen.export_password.is_empty(),
        "the password is not kept"
    );
    // Until the browser reports the link was clicked, the copy's operation id is kept: a lost or
    // refused handoff is asked for again under it and spends no further slot.
    assert!(screen.export_operation.ready().is_some());
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::IssueOperation { .. }))
    );
    // The browser was asked and did not refuse: the page says it should start, not that it did,
    // and only now is the operation id used up and a new one asked for.
    let effects = model.update(Msg::FileSaveAttempted { is_started: true });
    assert!(effects.iter().any(|effect| matches!(
        effect,
        Effect::IssueOperation {
            slot: OperationSlot::Export,
            ..
        }
    )));
    let Screen::Settings(screen) = &model.screen else {
        panic!("settings");
    };
    assert!(screen.export_operation.ready().is_none());
    assert_eq!(
        screen.export_download,
        crate::state::ExportDownload::Triggered
    );
    issue(&mut model, OperationSlot::Export, "op-export-2");
    // A browser that refuses is reported, and a new attempt clears the old result.
    type_into(
        &mut model,
        Field::ExportPassword,
        "a long enough passphrase",
    );
    submit(&mut model, Form::ExportDownload);
    deliver(&mut model, Reply::ExportDownloaded(Ok(file)));
    let effects = model.update(Msg::FileSaveAttempted { is_started: false });
    assert!(
        effects.is_empty(),
        "a refused handoff keeps its operation id"
    );
    let Screen::Settings(screen) = &model.screen else {
        panic!("settings");
    };
    assert_eq!(
        screen.export_operation.ready().map(String::as_str),
        Some("op-export-2")
    );
    assert_eq!(
        screen.export_download,
        crate::state::ExportDownload::Refused
    );
}

#[test]
fn checking_for_a_prepared_export_stops_after_a_bounded_number_of_waits_and_check_again_resumes() {
    use crate::wire::ExportStatus;
    let mut model = settings_model();
    deliver(
        &mut model,
        Reply::ExportRequested(Ok(crate::wire::ExportView {
            status: ExportStatus::Requested,
            requested_at_ms: None,
        })),
    );
    let mut waits = 1;
    loop {
        fire_timer(&mut model);
        let effects = deliver(&mut model, settings_reply(ExportStatus::Requested));
        if wait_of(&effects).is_none() {
            break;
        }
        waits += 1;
        assert!(
            waits <= crate::state::EXPORT_POLL_DELAYS_MS.len(),
            "bounded"
        );
    }
    assert_eq!(waits, crate::state::EXPORT_POLL_DELAYS_MS.len());
    // "Check again" reads now and starts the waits over.
    let effects = click(&mut model, Intent::Retry);
    assert_eq!(first_call(&effects), Some(&ApiCall::Settings));
    let effects = deliver(&mut model, settings_reply(ExportStatus::Requested));
    assert_eq!(wait_of(&effects), Some(2_000));
}

#[test]
fn a_calendar_boundary_uses_the_offset_in_force_at_that_instant() {
    // New York: UTC-5 in winter, UTC-4 from 2026-03-08 07:00 to 2026-11-01 06:00 (UTC).
    let new_york = |at_ms: u64| {
        if (1_772_953_200_000..1_793_599_200_000).contains(&at_ms) {
            -240
        } else {
            -300
        }
    };
    // 2026-07-01 00:00 local is 04:00 UTC; 2026-01-31 00:00 local is 05:00 UTC.
    assert_eq!(
        parse_date_ms_in("2026-07-01", false, new_york),
        Some(1_782_864_000_000 + 4 * 3_600_000)
    );
    assert_eq!(
        parse_date_ms_in("2026-01-31", false, new_york),
        Some(1_769_817_600_000 + 5 * 3_600_000)
    );
    // The last millisecond of a day is just before the next local midnight.
    assert_eq!(
        parse_date_ms_in("2026-07-01", true, new_york),
        Some(1_782_864_000_000 + 4 * 3_600_000 + 86_400_000 - 1)
    );
    // A 23-hour day (spring forward, 2026-03-08): it ends at 04:00 UTC the next day.
    let start = parse_date_ms_in("2026-03-08", false, new_york).unwrap();
    let end = parse_date_ms_in("2026-03-08", true, new_york).unwrap();
    assert_eq!(end - start + 1, 23 * 3_600_000);
}

#[test]
fn a_late_answer_for_the_asset_kind_just_left_is_dropped_and_pagination_starts_over() {
    use crate::wire::{AssetKind, AssetsView};
    let mut model = booted(Route::Assets, signed_in(true));
    let page = |next: Option<&str>| AssetsView {
        assets: Vec::new(),
        next_cursor: next.map(str::to_owned),
        total: 0,
    };
    deliver(
        &mut model,
        Reply::Assets {
            is_continuation: false,
            result: Ok(page(Some("old-cursor"))),
        },
    );
    let stale_generation = model.generation;
    let effects = click(&mut model, Intent::SetAssetKind(Some(AssetKind::Music)));
    assert!(has_effect(&effects, &Effect::CancelPending));
    assert_eq!(
        first_call(&effects),
        Some(&ApiCall::Assets {
            kind: Some(AssetKind::Music),
            cursor: None,
        })
    );
    // The answer to the old kind, even a continuation, changes nothing.
    model.update(Msg::Replied {
        generation: stale_generation,
        reply: Reply::Assets {
            is_continuation: true,
            result: Ok(page(Some("stale"))),
        },
    });
    let Screen::Assets(screen) = &model.screen else {
        panic!("assets");
    };
    assert!(matches!(screen.assets, Remote::Loading));
    assert_eq!(screen.next_cursor, None, "the old cursor is gone");
}

#[test]
fn try_again_after_a_failed_filtered_request_keeps_the_filter_and_dates() {
    let mut model = booted(Route::Statements, signed_in(true));
    type_into(&mut model, Field::StatementFrom, "2026-03-01");
    click(
        &mut model,
        Intent::SetStatementFilter(crate::wire::StatementFilter::Spend),
    );
    deliver(
        &mut model,
        Reply::Statements {
            is_continuation: false,
            result: Err(ApiError::of(ErrorCode::Unavailable)),
        },
    );
    let effects = click(&mut model, Intent::Retry);
    assert!(matches!(
        first_call(&effects),
        Some(ApiCall::Statements {
            filter: crate::wire::StatementFilter::Spend,
            ranges,
            cursor: None,
        }) if ranges.as_ref().is_some_and(|ranges| ranges.len() == 1)
    ));
    let Screen::Statements(screen) = &model.screen else {
        panic!("statements");
    };
    assert_eq!(screen.from_text, "2026-03-01");
}

#[test]
fn a_local_day_whose_midnight_was_skipped_starts_at_the_first_instant_that_exists() {
    // America/Santiago, 2026-09-06: at 04:00 UTC the clocks jump from 23:59 on the 5th to 01:00 on
    // the 6th (UTC-4 becomes UTC-3), so there is no 00:00 that day.
    let jump = 1_788_652_800_000 + 4 * 3_600_000;
    let santiago = |at_ms: u64| if at_ms < jump { -240 } else { -180 };
    assert_eq!(parse_date_ms_in("2026-09-06", false, santiago), Some(jump));
    // The day before ends one millisecond earlier, and the next day starts a normal 03:00 UTC on
    // the 7th (UTC-3).
    assert_eq!(
        parse_date_ms_in("2026-09-05", true, santiago),
        Some(jump - 1)
    );
    assert_eq!(
        parse_date_ms_in("2026-09-07", false, santiago),
        Some(1_788_652_800_000 + 86_400_000 + 3 * 3_600_000)
    );
    // A midnight that happens twice (at 04:30 UTC the clock falls back from 00:30 to 23:30) starts
    // the day at the first one, 04:00 UTC.
    let fall = 1_788_652_800_000 + 4 * 3_600_000 + 1_800_000;
    let havana = |at_ms: u64| if at_ms < fall { -240 } else { -300 };
    assert_eq!(
        parse_date_ms_in("2026-09-06", false, havana),
        Some(1_788_652_800_000 + 4 * 3_600_000)
    );
}

#[test]
fn a_campaign_name_with_a_bare_carriage_return_stays_one_field_in_one_row() {
    let mut line = line(1);
    // Only `\r`: no line feed in the cell that would force the quoting on its own.
    line.campaign_name = Some("North\rKeep".to_owned());
    let csv = statements_csv(&[line], 0);
    assert!(
        csv.contains("\"North\rKeep\""),
        "a bare CR is quoted: {csv:?}"
    );
    let rows = parse_csv(&csv);
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert!(rows.iter().all(|row| row.len() == 5), "{rows:?}");
    assert_eq!(rows[1][2], "North\rKeep");
}

#[test]
fn a_cell_a_spreadsheet_would_run_as_a_formula_is_made_plain_text() {
    for (name, expected) in [
        ("=HYPERLINK(\"http://x\")", "'=HYPERLINK(\"http://x\")"),
        ("+1+1", "'+1+1"),
        ("-2+3", "'-2+3"),
        ("@SUM(A1)", "'@SUM(A1)"),
        ("\tcmd", "'\tcmd"),
        ("\rcmd", "'\rcmd"),
        ("The Keep", "The Keep"),
    ] {
        let mut line = line(1);
        line.campaign_name = Some(name.to_owned());
        let rows = parse_csv(&statements_csv(&[line], 0));
        assert_eq!(rows[1][2], expected, "{name:?}");
    }
    // The amount stays a plain number, never apostrophe-prefixed.
    let mut charge = line(2);
    charge.amount_micro_dollars = 1_000_000;
    let rows = parse_csv(&statements_csv(&[charge], 0));
    assert_eq!(rows[1][3], "-1.00");
}

#[test]
fn a_day_after_the_clock_falls_back_across_midnight_is_exactly_the_instants_whose_local_date_it_is()
{
    // America/St_Johns, 2009-11-01: local midnight at 02:30 UTC (UTC-2:30); at 02:31 UTC the clock
    // falls back to 23:01 on October 31 (UTC-3:30); November 1 begins again at 03:30 UTC.
    let base = 1_257_033_600_000_u64; // 2009-11-01T00:00:00Z
    let minute = 60_000_u64;
    let at = |hours: u64, minutes: u64| base + hours * 60 * minute + minutes * minute;
    let change = at(2, 31);
    let st_johns = move |at_ms: u64| if at_ms < change { -150 } else { -210 };
    let in_any = |ranges: &[InstantRange], instant: u64| {
        ranges
            .iter()
            .any(|range| range.from_ms <= instant && instant <= range.to_ms)
    };
    let november_1 = day_ranges("2009-11-01", "2009-11-01", st_johns);
    let october_31 = day_ranges("2009-10-31", "2009-10-31", st_johns);

    // November 1 is two stretches: the minute after the first midnight, then from the second one.
    assert_eq!(
        november_1,
        vec![
            InstantRange {
                from_ms: at(2, 30),
                to_ms: at(2, 31) - 1
            },
            InstantRange {
                from_ms: at(3, 30),
                to_ms: at(24 + 3, 30) - 1
            },
        ]
    );
    // October 31 ends at the first midnight and takes the repeated hour back.
    assert_eq!(
        october_31,
        vec![
            InstantRange {
                from_ms: at(2, 30) - 86_400_000,
                to_ms: at(2, 30) - 1
            },
            InstantRange {
                from_ms: at(2, 31),
                to_ms: at(3, 30) - 1
            },
        ]
    );
    // Both sides of every boundary, by the instant's own local date.
    for (instant, day_is_november_1) in [
        (at(2, 29), false),
        (at(2, 30), true),
        (at(2, 31) - 1, true),
        (at(2, 31), false),
        (at(3, 29), false),
        (at(3, 30), true),
    ] {
        assert_eq!(in_any(&november_1, instant), day_is_november_1, "{instant}");
        assert_eq!(
            in_any(&october_31, instant),
            !day_is_november_1,
            "{instant}"
        );
    }
    // A range of both days is one stretch with no gap.
    assert_eq!(day_ranges("2009-10-31", "2009-11-01", st_johns).len(), 1);
    // An open end runs on, and an open start runs back.
    assert_eq!(
        day_ranges("2009-11-01", "", st_johns)
            .last()
            .map(|range| range.to_ms),
        Some(u64::MAX)
    );
    assert_eq!(
        statement_ranges_in(None, civil_days("2009-11-01"), &st_johns)
            .first()
            .map(|range| range.from_ms),
        Some(0)
    );
}

#[test]
fn a_failed_status_refresh_is_said_and_stops_the_automatic_checks() {
    use crate::wire::ExportStatus;
    let mut model = settings_model();
    deliver(
        &mut model,
        Reply::ExportRequested(Ok(crate::wire::ExportView {
            status: ExportStatus::Requested,
            requested_at_ms: None,
        })),
    );
    fire_timer(&mut model);
    // The refresh fails: no further wait is scheduled, and the page says it could not check.
    let effects = deliver(
        &mut model,
        Reply::Settings(Err(ApiError::of(ErrorCode::Unavailable))),
    );
    assert!(wait_of(&effects).is_none(), "no poll is burned unseen");
    let Screen::Settings(screen) = &model.screen else {
        panic!("settings");
    };
    assert!(screen.export_check_failed);
    assert!(screen.settings.ready().is_some(), "the page stays up");
    // "Check again" clears it and asks now.
    let effects = click(&mut model, Intent::Retry);
    assert_eq!(first_call(&effects), Some(&ApiCall::Settings));
    let Screen::Settings(screen) = &model.screen else {
        panic!("settings");
    };
    assert!(!screen.export_check_failed);
}

#[test]
fn a_day_that_never_happened_asks_for_the_empty_period_not_for_everything() {
    use crate::state::customer_flow::statement_range_in;
    // Pacific/Apia: at 2011-12-30T10:00Z the clocks jump from 23:59 on the 29th (UTC-10) to
    // 00:00 on the 31st (UTC+14), so 30 December has no instants at all.
    let jump = civil_days("2011-12-30").unwrap() as u64 * 86_400_000 + 10 * 3_600_000;
    let apia = move |at_ms: u64| if at_ms < jump { -600 } else { 840 };
    let bounds = statement_range_in("2011-12-30", "2011-12-30", apia).unwrap();
    assert!(bounds.ranges.is_empty(), "{bounds:?}");
    assert_eq!(bounds.from_day, civil_days("2011-12-30"));
    // The neighbours are real.
    assert_eq!(day_ranges("2011-12-29", "2011-12-29", apia).len(), 1);
    assert_eq!(day_ranges("2011-12-31", "2011-12-31", apia).len(), 1);
    // On the wire a chosen period is always sent, and an empty one is sent as empty: the server
    // answers nothing for `ranges=`, never every line.
    let call = |ranges| ApiCall::Statements {
        cursor: None,
        filter: crate::wire::StatementFilter::All,
        ranges,
    };
    assert_eq!(
        call(Some(Vec::new())).request().path,
        "/app/api/statements?filter=all&ranges="
    );
    assert_eq!(call(None).request().path, "/app/api/statements?filter=all");
}

#[test]
fn a_very_wide_range_costs_the_same_few_offset_reads_as_a_short_one() {
    use std::cell::Cell;
    let reads = Cell::new(0_u32);
    // A zone with a clock change every spring and autumn, so a scan that walked the span would
    // see millions of reads and the ends-only scan sees only a few hundred.
    let counting = |at_ms: u64| {
        reads.set(reads.get() + 1);
        let year_ms = 31_556_952_000_u64;
        if (at_ms % year_ms) < year_ms / 2 {
            -240
        } else {
            -300
        }
    };
    let ranges = statement_ranges_in(
        civil_days("1970-01-01"),
        civil_days("9999-12-31"),
        &counting,
    );
    assert_eq!(ranges.len(), 1, "{ranges:?}");
    assert!(reads.get() < 1_000, "{} offset reads", reads.get());
    // A short range is still scanned whole and gives the same answer as ends-only would.
    reads.set(0);
    let week = statement_ranges_in(
        civil_days("2026-03-01"),
        civil_days("2026-03-07"),
        &counting,
    );
    assert_eq!(week.len(), 1);
    assert!(reads.get() < 1_000);
}
