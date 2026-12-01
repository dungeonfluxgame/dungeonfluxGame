use super::*;
use crate::{
    api::ProviderSwitch,
    route::AdminRoute,
    wire::{
        ActionOutcome, AdminAccountDetail, AdminAccountRow, AdminActionView, AuditAction, AuditRow,
        DisputeRow, DisputeStatus, GoodwillCreditRequest, ProviderHealth, ProviderRow,
        ReasonRequest, RefundRequest, RefundableLot, Refusal, ReviewDecision,
        ReviewDecisionRequest, ReviewFlag, ReviewItem, ReviewKind, Standing,
    },
};

fn account_row() -> AdminAccountRow {
    AdminAccountRow {
        account_id: "00ff".to_owned(),
        email_masked: "a***@example.test".to_owned(),
        display_name: Some("Ana".to_owned()),
        is_verified: true,
        standing: Standing::Active,
        balance_micro_dollars: 20_000_000,
        last_activity_at_ms: Some(1),
        lifetime_topups_micro_dollars: 20_000_000,
        lifetime_spend_micro_dollars: 0,
        campaign_names: Vec::new(),
        billing_unavailable: false,
    }
}

fn account_model() -> Model {
    let mut model = booted(
        Route::Admin(AdminRoute::Account {
            account_id: "00ff".to_owned(),
        }),
        operator(true),
    );
    deliver(
        &mut model,
        Reply::AdminAccount(Ok(AdminAccountDetail {
            account: account_row(),
            ledger: Vec::new(),
            refundable_lots: vec![RefundableLot {
                lot_id: "lot1".to_owned(),
                purchased_at_ms: 1,
                refundable_cents: 1500,
                card_suffix: "4242".to_owned(),
            }],
            email: None,
            created_at_ms: 0,
            terms_version: None,
            terms_accepted_at_ms: None,
            adult_attested_at_ms: None,
            closure_state: crate::wire::ClosureState::Open,
            sign_in_methods: Vec::new(),
            sessions: Vec::new(),
            play_sessions: Vec::new(),
            assets: Vec::new(),
            balance: None,
            campaign_funding: Vec::new(),
            disputes: Vec::new(),
            audit: Vec::new(),
            statement_totals: crate::wire::StatementTotals::default(),
            monthly: Vec::new(),
            suspension: None,
            billing_unavailable: false,
            delete_after_ms: None,
            closure_blockers: Vec::new(),
            signup_flagged_at_ms: None,
        })),
    );
    issue(&mut model, OperationSlot::Primary, "op-refund");
    issue(&mut model, OperationSlot::Secondary, "op-credit");
    model
}

fn choose_lot(model: &mut Model) {
    click(
        model,
        Intent::ChooseLot {
            lot_id: "lot1".to_owned(),
        },
    );
}

#[test]
fn a_customer_who_opens_the_console_is_told_it_is_not_theirs_and_nothing_loads() {
    let mut model = Model::default();
    model.update(Msg::Started {
        route: Route::Admin(AdminRoute::Summary),
        offset_east_minutes: 0,
    });

    let effects = deliver(&mut model, Reply::Session(Ok(signed_in(true))));

    assert_eq!(model.screen, Screen::NotPermitted);
    assert!(calls(&effects).is_empty());
}

#[test]
fn an_operator_without_the_second_step_gets_no_data_and_is_asked_for_the_code() {
    let mut model = Model::default();
    model.update(Msg::Started {
        route: Route::Admin(AdminRoute::Summary),
        offset_east_minutes: 0,
    });

    let effects = deliver(&mut model, Reply::Session(Ok(operator(false))));

    assert!(matches!(
        &model.screen,
        Screen::SecondStep(form) if form.then == AdminRoute::Summary
    ));
    assert!(calls(&effects).is_empty());
}

#[test]
fn each_console_area_asks_for_its_own_data() {
    for (route, call) in [
        (AdminRoute::Summary, ApiCall::AdminSummary),
        (AdminRoute::Disputes, ApiCall::Disputes),
        (AdminRoute::Reconciliation, ApiCall::Reconciliation),
        (AdminRoute::Providers, ApiCall::Providers),
        (AdminRoute::Review, ApiCall::ReviewQueue),
        (AdminRoute::Audit, ApiCall::Audit),
    ] {
        let mut model = Model::default();
        model.update(Msg::Started {
            route: Route::Admin(route),
            offset_east_minutes: 0,
        });

        let effects = deliver(&mut model, Reply::Session(Ok(operator(true))));

        assert_eq!(first_call(&effects), Some(&call));
    }
}

#[test]
fn searching_accounts_needs_a_query_and_sends_it_trimmed() {
    let mut model = booted(Route::Admin(AdminRoute::Accounts), operator(true));

    let empty = submit(&mut model, Form::Search);
    type_into(&mut model, Field::SearchQuery, "  ana@example.test ");
    let sent = submit(&mut model, Form::Search);
    let again = submit(&mut model, Form::Search);

    assert!(calls(&empty).is_empty());
    assert_eq!(
        first_call(&sent),
        Some(&ApiCall::AdminAccounts {
            query: "ana@example.test".to_owned(),
            standing: None,
            verified: None,
            has_balance: None,
            sort: Some("last_activity".to_owned()),
        })
    );
    assert!(calls(&again).is_empty());
}

#[test]
fn a_refund_needs_a_lot_an_amount_within_it_and_a_reason() {
    let mut model = account_model();
    type_into(&mut model, Field::RefundAmount, "15.01");
    type_into(&mut model, Field::RefundReason, "Customer asked");

    let no_lot = submit(&mut model, Form::Refund);
    choose_lot(&mut model);
    let too_much = submit(&mut model, Form::Refund);
    type_into(&mut model, Field::RefundAmount, "15.00");
    type_into(&mut model, Field::RefundReason, "   ");
    let no_reason = submit(&mut model, Form::Refund);
    type_into(&mut model, Field::RefundReason, " Customer asked ");
    let sent = submit(&mut model, Form::Refund);

    assert!(calls(&no_lot).is_empty());
    assert!(calls(&too_much).is_empty());
    assert!(calls(&no_reason).is_empty());
    assert_eq!(
        first_call(&sent),
        Some(&ApiCall::Refund(RefundRequest {
            account_id: "00ff".to_owned(),
            lot_id: "lot1".to_owned(),
            amount_cents: 1500,
            reason: "Customer asked".to_owned(),
            operation: "op-refund".to_owned(),
        }))
    );
}

#[test]
fn a_reason_over_five_hundred_characters_is_refused() {
    let mut model = account_model();
    choose_lot(&mut model);
    type_into(&mut model, Field::RefundAmount, "1.00");
    type_into(&mut model, Field::RefundReason, &"x".repeat(501));

    submit(&mut model, Form::Refund);

    assert_eq!(
        crate::copy::refused_form_error(&model),
        Some(ApiError::refused(Refusal::ReasonTooLong))
    );
}

#[test]
fn a_goodwill_credit_needs_an_amount_a_support_case_and_a_reason() {
    let mut model = account_model();
    type_into(&mut model, Field::CreditAmount, "5");
    type_into(&mut model, Field::CreditReason, "Outage");

    let no_case = submit(&mut model, Form::Goodwill);
    type_into(&mut model, Field::SupportCase, "CASE-12");
    let sent = submit(&mut model, Form::Goodwill);

    assert!(calls(&no_case).is_empty());
    assert_eq!(
        first_call(&sent),
        Some(&ApiCall::GoodwillCredit(GoodwillCreditRequest {
            account_id: "00ff".to_owned(),
            amount_cents: 500,
            reason: "Outage".to_owned(),
            support_case: "CASE-12".to_owned(),
            operation: "op-credit".to_owned(),
        }))
    );
}

#[test]
fn a_finished_refund_clears_the_form_reloads_the_account_and_asks_for_a_new_id() {
    let mut model = account_model();
    choose_lot(&mut model);
    type_into(&mut model, Field::RefundAmount, "1.00");
    type_into(&mut model, Field::RefundReason, "Customer asked");
    submit(&mut model, Form::Refund);

    let effects = deliver(
        &mut model,
        Reply::AdminAction(Ok(AdminActionView {
            audit_id: "au1".to_owned(),
            outcome: ActionOutcome::Pending,
        })),
    );

    assert!(effects.iter().any(|effect| matches!(
        effect,
        Effect::IssueOperation {
            slot: OperationSlot::Primary,
            ..
        }
    )));
    assert_eq!(
        calls(&effects),
        vec![&ApiCall::AdminAccount {
            account_id: "00ff".to_owned()
        }]
    );
    let Screen::Admin(AdminScreen::Account(screen)) = &model.screen else {
        panic!("account");
    };
    assert_eq!(screen.refund.reason, "");
    assert_eq!(
        screen.last.as_ref().map(|view| view.outcome),
        Some(ActionOutcome::Pending)
    );
}

fn dispute() -> DisputeRow {
    DisputeRow {
        dispute_id: "d1".to_owned(),
        account_id: "00ff".to_owned(),
        amount_cents: 2000,
        status: DisputeStatus::NeedsResponse,
        opened_at_ms: 1,
        evidence_due_at_ms: 2,
    }
}

fn open_evidence_form() -> Model {
    let mut model = booted(Route::Admin(AdminRoute::Disputes), operator(true));
    deliver(&mut model, Reply::Disputes(Ok(vec![dispute()])));
    click(
        &mut model,
        Intent::OpenAction(ActionTarget::DisputeEvidence {
            dispute_id: "d1".to_owned(),
        }),
    );
    issue(&mut model, OperationSlot::Primary, "op-evidence");
    model
}

#[test]
fn dispute_evidence_needs_a_reason_and_is_sent_for_that_dispute() {
    let mut model = open_evidence_form();

    let empty = submit(&mut model, Form::Action);
    type_into(
        &mut model,
        Field::ActionReason,
        "Receipt and usage log attached",
    );
    let sent = submit(&mut model, Form::Action);

    assert!(calls(&empty).is_empty());
    assert_eq!(
        first_call(&sent),
        Some(&ApiCall::DisputeEvidence {
            dispute_id: "d1".to_owned(),
            request: ReasonRequest {
                reason: "Receipt and usage log attached".to_owned(),
                operation: "op-evidence".to_owned(),
            },
        })
    );
}

#[test]
fn pausing_a_provider_sends_the_switch_and_reloads_the_list_afterwards() {
    let mut model = booted(Route::Admin(AdminRoute::Providers), operator(true));
    deliver(
        &mut model,
        Reply::Providers(Ok(vec![ProviderRow {
            provider_id: "p1".to_owned(),
            name: "Image provider".to_owned(),
            health: ProviderHealth::Degraded,
            error_rate_permille: 80,
            open_exposure_micro_dollars: 1_000,
        }])),
    );
    click(
        &mut model,
        Intent::OpenAction(ActionTarget::Provider {
            provider_id: "p1".to_owned(),
            switch: ProviderSwitch::Pause,
        }),
    );
    issue(&mut model, OperationSlot::Primary, "op-pause");
    type_into(&mut model, Field::ActionReason, "Error rate");

    let sent = submit(&mut model, Form::Action);
    let done = deliver(
        &mut model,
        Reply::AdminAction(Ok(AdminActionView {
            audit_id: "au2".to_owned(),
            outcome: ActionOutcome::Done,
        })),
    );

    assert!(matches!(
        first_call(&sent),
        Some(ApiCall::SwitchProvider {
            switch: ProviderSwitch::Pause,
            ..
        })
    ));
    assert_eq!(first_call(&done), Some(&ApiCall::Providers));
}

#[test]
fn a_review_decision_carries_the_decision_and_the_reason() {
    let mut model = booted(Route::Admin(AdminRoute::Review), operator(true));
    deliver(
        &mut model,
        Reply::ReviewQueue(Ok(vec![ReviewItem {
            item_id: "i1".to_owned(),
            kind: ReviewKind::UploadedPortrait,
            campaign_name: "The Drowned Lantern".to_owned(),
            submitted_at_ms: 1,
            review_deadline_ms: 72_000_000,
            flag: ReviewFlag::PossibleRealPerson,
        }])),
    );
    click(
        &mut model,
        Intent::OpenAction(ActionTarget::Review {
            item_id: "i1".to_owned(),
            decision: ReviewDecision::Reject,
        }),
    );
    issue(&mut model, OperationSlot::Primary, "op-review");
    type_into(&mut model, Field::ActionReason, "Looks like a real person");

    let sent = submit(&mut model, Form::Action);

    assert_eq!(
        first_call(&sent),
        Some(&ApiCall::DecideReview {
            item_id: "i1".to_owned(),
            request: ReviewDecisionRequest {
                decision: ReviewDecision::Reject,
                reason: "Looks like a real person".to_owned(),
                operation: "op-review".to_owned(),
            },
        })
    );
}

#[test]
fn a_refused_console_action_keeps_the_form_open_with_the_server_answer() {
    let mut model = open_evidence_form();
    type_into(&mut model, Field::ActionReason, "Evidence");
    submit(&mut model, Form::Action);

    deliver(
        &mut model,
        Reply::AdminAction(Err(ApiError::of(ErrorCode::Forbidden))),
    );

    assert_eq!(
        crate::copy::refused_form_error(&model),
        Some(ApiError::of(ErrorCode::Forbidden))
    );
}

#[test]
fn a_staff_action_needs_a_reason_and_a_six_digit_code_and_closes_when_done() {
    let mut model = account_model();
    let effects = click(
        &mut model,
        Intent::OpenStaffAction(StaffActionKind::Suspend),
    );
    assert!(effects.contains(&Effect::Focus(FocusTarget::Dialog)));
    issue(&mut model, OperationSlot::StaffAction, "op-suspend");
    // No reason, then a code that is not six digits: refused here, nothing sent.
    assert!(calls(&submit(&mut model, Form::StaffAction)).is_empty());
    type_into(&mut model, Field::StaffActionReason, " Chargeback fraud ");
    type_into(&mut model, Field::StaffCode, "12a456");
    assert!(calls(&submit(&mut model, Form::StaffAction)).is_empty());
    type_into(&mut model, Field::StaffCode, "123456");
    let sent = submit(&mut model, Form::StaffAction);
    assert_eq!(
        first_call(&sent),
        Some(&ApiCall::AdminSuspend {
            account_id: "00ff".to_owned(),
            request: crate::wire::AdminActionRequest {
                operation: "op-suspend".to_owned(),
                reason: "Chargeback fraud".to_owned(),
                code: "123456".to_owned(),
                send_reset: false,
            },
        })
    );
    let done = deliver(
        &mut model,
        Reply::AdminAction(Ok(AdminActionView {
            audit_id: "8".to_owned(),
            outcome: ActionOutcome::Done,
        })),
    );
    let Screen::Admin(AdminScreen::Account(screen)) = &model.screen else {
        panic!("account screen");
    };
    assert!(screen.staff_action.is_none());
    assert_eq!(
        screen.last.as_ref().map(|last| last.audit_id.as_str()),
        Some("8")
    );
    assert!(calls(&done).contains(&&ApiCall::AdminAccount {
        account_id: "00ff".to_owned()
    }));
}

#[test]
fn a_refused_staff_action_keeps_the_step_open_and_clears_the_used_code() {
    let mut model = account_model();
    click(
        &mut model,
        Intent::OpenStaffAction(StaffActionKind::SignOutEverywhere),
    );
    issue(&mut model, OperationSlot::StaffAction, "op-out");
    type_into(&mut model, Field::StaffActionReason, "Takeover report");
    type_into(&mut model, Field::StaffCode, "654321");
    let sent = submit(&mut model, Form::StaffAction);
    // Sign out everywhere offers the reset link, on by default.
    assert!(matches!(
        first_call(&sent),
        Some(ApiCall::AdminSignOutEverywhere { request, .. }) if request.send_reset
    ));
    deliver(
        &mut model,
        Reply::AdminAction(Err(ApiError::refused(Refusal::StaffCodeRefused))),
    );
    let Screen::Admin(AdminScreen::Account(screen)) = &model.screen else {
        panic!("account screen");
    };
    let form = screen.staff_action.as_ref().expect("still open");
    assert!(form.code.is_empty());
    assert_eq!(form.reason, "Takeover report");
    // Re-send links needs no code.
    click(
        &mut model,
        Intent::OpenStaffAction(StaffActionKind::ResendReset),
    );
    issue(&mut model, OperationSlot::StaffAction, "op-link");
    type_into(&mut model, Field::StaffActionReason, "Customer asked");
    assert!(matches!(
        first_call(&submit(&mut model, Form::StaffAction)),
        Some(ApiCall::AdminResendLink { .. })
    ));
}

/// A refused answer keeps the confirm step open, with its code cleared and the refusal shown.
fn assert_refusal_keeps_step_open(model: &mut Model) {
    deliver(
        model,
        Reply::AdminAction(Err(ApiError::refused(Refusal::StaffCodeRefused))),
    );
    let Screen::Admin(AdminScreen::Account(screen)) = &model.screen else {
        panic!("account screen");
    };
    let form = screen.staff_action.as_ref().expect("still open");
    assert!(form.code.is_empty());
    assert!(matches!(form.submit, Submit::Refused(_)));
}

#[test]
fn a_profile_reset_needs_one_part_and_sends_the_parts_chosen() {
    let mut model = account_model();
    click(
        &mut model,
        Intent::OpenStaffAction(StaffActionKind::ResetProfile),
    );
    issue(&mut model, OperationSlot::StaffAction, "op-reset");
    let Screen::Admin(AdminScreen::Account(screen)) = &model.screen else {
        panic!("account screen");
    };
    let form = screen.staff_action.as_ref().expect("open");
    assert!(form.clear_display_name && form.reset_email_preferences && form.hold_portraits);
    type_into(&mut model, Field::StaffActionReason, "Offensive name");
    type_into(&mut model, Field::StaffCode, "123456");
    tick(&mut model, Field::StaffActionClearDisplayName, false);
    tick(&mut model, Field::StaffActionResetEmailPreferences, false);
    tick(&mut model, Field::StaffActionHoldPortraits, false);
    assert!(calls(&submit(&mut model, Form::StaffAction)).is_empty());
    tick(&mut model, Field::StaffActionClearDisplayName, true);
    let sent = submit(&mut model, Form::StaffAction);
    assert_eq!(
        first_call(&sent),
        Some(&ApiCall::AdminResetProfile {
            account_id: "00ff".to_owned(),
            request: crate::wire::AdminProfileResetRequest {
                operation: "op-reset".to_owned(),
                reason: "Offensive name".to_owned(),
                code: "123456".to_owned(),
                clear_display_name: true,
                reset_email_preferences: false,
                hold_portraits: false,
            },
        })
    );
    assert_refusal_keeps_step_open(&mut model);
}

#[test]
fn deleting_an_account_needs_the_holders_request_date_and_sends_the_check() {
    let mut model = account_model();
    click(
        &mut model,
        Intent::OpenStaffAction(StaffActionKind::DeleteAccount),
    );
    issue(&mut model, OperationSlot::StaffAction, "op-delete");
    type_into(
        &mut model,
        Field::StaffActionReason,
        "Holder asked by email",
    );
    type_into(&mut model, Field::StaffCode, "123456");
    // No date yet: refused here, nothing sent.
    assert!(calls(&submit(&mut model, Form::StaffAction)).is_empty());
    type_into(&mut model, Field::StaffActionRequestedOn, " 2026-11-20 ");
    let sent = submit(&mut model, Form::StaffAction);
    assert_eq!(
        first_call(&sent),
        Some(&ApiCall::AdminDelete {
            account_id: "00ff".to_owned(),
            request: crate::wire::AdminHolderRequest {
                operation: "op-delete".to_owned(),
                reason: "Holder asked by email".to_owned(),
                code: "123456".to_owned(),
                requested_on: "2026-11-20".to_owned(),
                checked_by: crate::wire::HolderCheck::ReplyFromEmailOfRecord,
            },
        })
    );
    assert_refusal_keeps_step_open(&mut model);
}

#[test]
fn restoring_an_account_needs_the_holders_request_date_and_sends_the_check() {
    let mut model = account_model();
    click(
        &mut model,
        Intent::OpenStaffAction(StaffActionKind::RestoreAccount),
    );
    issue(&mut model, OperationSlot::StaffAction, "op-restore");
    type_into(
        &mut model,
        Field::StaffActionReason,
        "Holder asked by email",
    );
    type_into(&mut model, Field::StaffCode, "123456");
    assert!(calls(&submit(&mut model, Form::StaffAction)).is_empty());
    type_into(&mut model, Field::StaffActionRequestedOn, "2026-11-21");
    let sent = submit(&mut model, Form::StaffAction);
    assert_eq!(
        first_call(&sent),
        Some(&ApiCall::AdminRestore {
            account_id: "00ff".to_owned(),
            request: crate::wire::AdminHolderRequest {
                operation: "op-restore".to_owned(),
                reason: "Holder asked by email".to_owned(),
                code: "123456".to_owned(),
                requested_on: "2026-11-21".to_owned(),
                checked_by: crate::wire::HolderCheck::ReplyFromEmailOfRecord,
            },
        })
    );
    assert_refusal_keeps_step_open(&mut model);
}

#[test]
fn deleting_a_child_account_needs_the_second_confirmation() {
    let mut model = account_model();
    click(
        &mut model,
        Intent::OpenStaffAction(StaffActionKind::DeleteChild),
    );
    issue(&mut model, OperationSlot::StaffAction, "op-child");
    type_into(&mut model, Field::StaffActionReason, "Child under 13");
    type_into(&mut model, Field::StaffCode, "123456");
    assert!(calls(&submit(&mut model, Form::StaffAction)).is_empty());
    tick(&mut model, Field::StaffActionConfirmChild, true);
    let sent = submit(&mut model, Form::StaffAction);
    assert_eq!(
        first_call(&sent),
        Some(&ApiCall::AdminDeleteChild {
            account_id: "00ff".to_owned(),
            request: crate::wire::AdminChildDeletionRequest {
                operation: "op-child".to_owned(),
                reason: "Child under 13".to_owned(),
                code: "123456".to_owned(),
                confirm_child: true,
            },
        })
    );
    assert_refusal_keeps_step_open(&mut model);
}

#[test]
fn marking_a_sign_up_reviewed_sends_the_reason_and_the_code() {
    let mut model = account_model();
    click(
        &mut model,
        Intent::OpenStaffAction(StaffActionKind::ClearSignupFlag),
    );
    issue(&mut model, OperationSlot::StaffAction, "op-flag");
    type_into(
        &mut model,
        Field::StaffActionReason,
        "Reviewed, a different person",
    );
    type_into(&mut model, Field::StaffCode, "123456");
    let sent = submit(&mut model, Form::StaffAction);
    assert_eq!(
        first_call(&sent),
        Some(&ApiCall::AdminClearSignupFlag {
            account_id: "00ff".to_owned(),
            request: crate::wire::AdminActionRequest {
                operation: "op-flag".to_owned(),
                reason: "Reviewed, a different person".to_owned(),
                code: "123456".to_owned(),
                send_reset: false,
            },
        })
    );
    assert_refusal_keeps_step_open(&mut model);
}

#[test]
fn a_suspension_record_is_looked_up_by_address_and_erased_only_when_found() {
    let mut model = booted(Route::Admin(AdminRoute::SuspensionRecords), operator(true));
    issue(&mut model, OperationSlot::Records, "op-erase");
    // An empty address is refused here, nothing sent.
    assert!(calls(&submit(&mut model, Form::SuspensionLookup)).is_empty());
    type_into(&mut model, Field::SuspensionEmail, " Robin@Example.test ");
    let sent = submit(&mut model, Form::SuspensionLookup);
    assert_eq!(
        first_call(&sent),
        Some(&ApiCall::SuspensionRecord {
            email: "Robin@Example.test".to_owned(),
        })
    );
    deliver(
        &mut model,
        Reply::SuspensionRecord(Ok(crate::wire::SuspensionRecordView {
            found: false,
            suspended_at_ms: None,
            deleted_at_ms: None,
        })),
    );
    // Nothing to erase when no record is kept.
    type_into(&mut model, Field::SuspensionEraseReason, "Erasure request");
    assert!(calls(&submit(&mut model, Form::SuspensionErase)).is_empty());

    submit(&mut model, Form::SuspensionLookup);
    deliver(
        &mut model,
        Reply::SuspensionRecord(Ok(crate::wire::SuspensionRecordView {
            found: true,
            suspended_at_ms: Some(1_700_000_000_000),
            deleted_at_ms: Some(1_700_000_100_000),
        })),
    );
    let sent = submit(&mut model, Form::SuspensionErase);
    assert_eq!(
        first_call(&sent),
        Some(&ApiCall::EraseSuspensionRecord(
            crate::wire::AdminRecordEraseRequest {
                email: "Robin@Example.test".to_owned(),
                reason: "Erasure request".to_owned(),
                operation: "op-erase".to_owned(),
            }
        ))
    );
    deliver(
        &mut model,
        Reply::AdminAction(Err(ApiError::refused(Refusal::StaffCodeRefused))),
    );
    let Screen::Admin(AdminScreen::Records(screen)) = &model.screen else {
        panic!("records screen");
    };
    assert!(screen.answer.as_ref().is_some_and(|answer| answer.found));
    assert!(matches!(screen.erase_submit, Submit::Refused(_)));
}

fn audit_model() -> Model {
    let mut model = booted(Route::Admin(AdminRoute::Audit), operator(true));
    deliver(
        &mut model,
        Reply::Audit(Ok(vec![AuditRow {
            audit_id: "12".to_owned(),
            at_ms: 1,
            operator: "operator-7".to_owned(),
            action: AuditAction::Suspended,
            target: "00ff".to_owned(),
            reason: "Chargeback fraud".to_owned(),
            reversible: true,
            reverses: None,
        }])),
    );
    model
}

#[test]
fn a_reverse_needs_a_reason_and_a_six_digit_code_and_a_refusal_keeps_the_step_open() {
    let mut model = audit_model();
    let effects = click(&mut model, Intent::OpenReverse("12".to_owned()));
    assert!(effects.contains(&Effect::Focus(FocusTarget::Dialog)));
    issue(&mut model, OperationSlot::Primary, "op-reverse");
    type_into(&mut model, Field::ReverseReason, " Ended in error ");
    type_into(&mut model, Field::StaffCode, "12a456");
    assert!(calls(&submit(&mut model, Form::Reverse)).is_empty());
    type_into(&mut model, Field::StaffCode, "123456");
    let sent = submit(&mut model, Form::Reverse);
    assert_eq!(
        first_call(&sent),
        Some(&ApiCall::ReverseAction {
            audit_id: "12".to_owned(),
            request: crate::wire::AdminActionRequest {
                operation: "op-reverse".to_owned(),
                reason: "Ended in error".to_owned(),
                code: "123456".to_owned(),
                send_reset: false,
            },
        })
    );
    deliver(
        &mut model,
        Reply::AdminAction(Err(ApiError::refused(Refusal::StaffCodeRefused))),
    );
    let Screen::Admin(AdminScreen::Audit(screen)) = &model.screen else {
        panic!("audit screen");
    };
    let form = screen.reverse.as_ref().expect("the step stays open");
    assert!(form.code.is_empty());
    assert!(matches!(form.submit, Submit::Refused(_)));

    type_into(&mut model, Field::StaffCode, "654321");
    submit(&mut model, Form::Reverse);
    let done = deliver(
        &mut model,
        Reply::AdminAction(Ok(AdminActionView {
            audit_id: "13".to_owned(),
            outcome: ActionOutcome::Done,
        })),
    );
    let Screen::Admin(AdminScreen::Audit(screen)) = &model.screen else {
        panic!("audit screen");
    };
    assert!(screen.reverse.is_none());
    assert_eq!(
        screen.last.as_ref().map(|last| last.audit_id.as_str()),
        Some("13")
    );
    assert!(calls(&done).contains(&&ApiCall::Audit));
}
