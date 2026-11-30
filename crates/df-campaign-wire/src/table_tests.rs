use crate::table::*;

/// Every fieldless enum: the serde name is the key, and `from_key` is the inverse.
macro_rules! assert_keys {
    ($($name:ident),+) => {
        $(
            for value in $name::ALL {
                let json = serde_json::to_string(value).expect("a key enum serializes");
                assert_eq!(json, format!("\"{}\"", value.key()), stringify!($name));
                assert_eq!($name::from_key(value.key()), Some(*value), stringify!($name));
            }
            assert_eq!($name::from_key("no_such_key"), None, stringify!($name));
        )+
    };
}

#[test]
fn every_fieldless_enum_has_a_key_equal_to_its_serde_name() {
    assert_keys!(
        StartStage,
        StopReason,
        PlacementFailureKey,
        StartReasonKey,
        PlacementAction,
        QueueEnd,
        PlacementCause,
        FundingState,
        PolicyDenial,
        PlacementKind,
        StartKind,
        InputKind
    );
    assert_eq!(PlacementCause::ALL.len(), 21);
}

#[test]
fn a_payload_enum_carries_its_kind_key_as_the_state_tag() {
    let views = [
        PlacementView::NotOpened,
        PlacementView::Queued { position: 2 },
        PlacementView::Starting {
            stage: StartStage::Booting,
            since_ms: 5,
        },
        PlacementView::Ready,
        PlacementView::Unresponsive { since_ms: 5 },
        PlacementView::Failed {
            cause: PlacementFailureKey::Capacity,
            can_retry: true,
        },
        PlacementView::Asleep { since_ms: 5 },
        PlacementView::Stopped {
            reason: StopReason::Ended,
        },
    ];
    assert_eq!(views.len(), PlacementKind::ALL.len());
    for view in views {
        let json = serde_json::to_value(&view).expect("a view serializes");
        assert_eq!(json["state"], view.kind().key());
        assert_eq!(serde_json::from_value::<PlacementView>(json).unwrap(), view);
    }
    let starts = [
        StartView::NotRequested,
        StartView::Preparing,
        StartView::Refused {
            reasons: vec![StartReasonKey::HeroNotReady],
        },
        StartView::Granted,
        StartView::Starting,
        StartView::Active,
    ];
    assert_eq!(starts.len(), StartKind::ALL.len());
    for start in starts {
        let json = serde_json::to_value(&start).expect("a start serializes");
        assert_eq!(json["state"], start.kind().key());
        assert_eq!(serde_json::from_value::<StartView>(json).unwrap(), start);
    }
}

fn cause(cause: PlacementCause, waited_ms: u64) -> PlacementView {
    project(&PlacementInput::Cause {
        cause,
        since_ms: 7,
        waited_ms,
        wait_limit_ms: 100,
    })
}

fn failed(cause: PlacementFailureKey, can_retry: bool) -> PlacementView {
    PlacementView::Failed { cause, can_retry }
}

#[test]
fn project_maps_every_input_variant() {
    let inputs = [
        PlacementInput::Idle,
        PlacementInput::Queued { position: 3 },
        PlacementInput::Queue {
            end: QueueEnd::Capacity,
        },
        PlacementInput::Stage {
            stage: StartStage::Placing,
            since_ms: 1,
        },
        PlacementInput::Cause {
            cause: PlacementCause::Unknown,
            since_ms: 1,
            waited_ms: 0,
            wait_limit_ms: 1,
        },
        PlacementInput::Ready,
        PlacementInput::Unresponsive { since_ms: 1 },
        PlacementInput::Asleep { since_ms: 1 },
        PlacementInput::Stopped {
            reason: StopReason::Crashed,
        },
    ];
    assert_eq!(inputs.len(), InputKind::ALL.len());
    let views: Vec<PlacementView> = inputs.iter().map(project).collect();
    assert_eq!(
        views,
        vec![
            PlacementView::NotOpened,
            PlacementView::Queued { position: 3 },
            failed(PlacementFailureKey::Capacity, true),
            PlacementView::Starting {
                stage: StartStage::Placing,
                since_ms: 1
            },
            PlacementView::Starting {
                stage: StartStage::Booting,
                since_ms: 1
            },
            PlacementView::Ready,
            PlacementView::Unresponsive { since_ms: 1 },
            PlacementView::Asleep { since_ms: 1 },
            PlacementView::Stopped {
                reason: StopReason::Crashed
            },
        ]
    );
    assert_eq!(
        project(&PlacementInput::Queue {
            end: QueueEnd::NotFunded
        }),
        failed(PlacementFailureKey::NotFunded, true)
    );
    assert_eq!(
        project(&PlacementInput::Queue {
            end: QueueEnd::Cancelled
        }),
        PlacementView::NotOpened
    );
}

#[test]
fn project_maps_every_placement_cause() {
    use PlacementCause as C;
    use PlacementFailureKey as K;
    for placement_cause in PlacementCause::ALL {
        let view = cause(*placement_cause, 0);
        let waiting = matches!(placement_cause, C::QueryFailed | C::Unknown);
        let expected = match placement_cause {
            C::CapacityFull => failed(K::Capacity, true),
            C::Cancelled => PlacementView::NotOpened,
            C::ProviderKeyMissing => failed(K::ProviderKeyMissing, true),
            C::NoAdventure | C::PackInvalid => failed(K::ReleaseProblem, false),
            C::StoreFault | C::FenceLost => failed(K::StoreFault, false),
            C::StoreLocked | C::StoreUnavailable => failed(K::StoreUnavailable, true),
            C::QueryFailed | C::Unknown => PlacementView::Starting {
                stage: StartStage::Booting,
                since_ms: 7,
            },
            _ => failed(K::Unavailable, true),
        };
        assert_eq!(view, expected, "{placement_cause:?}");
        if waiting {
            assert_eq!(
                cause(*placement_cause, 99),
                expected,
                "{placement_cause:?} before the limit"
            );
            assert_eq!(
                cause(*placement_cause, 100),
                failed(K::Unavailable, true),
                "{placement_cause:?} at the limit"
            );
        }
    }
}

fn views() -> Vec<PlacementView> {
    vec![
        PlacementView::NotOpened,
        PlacementView::Queued { position: 1 },
        PlacementView::Starting {
            stage: StartStage::Booting,
            since_ms: 0,
        },
        PlacementView::Ready,
        PlacementView::Unresponsive { since_ms: 0 },
        failed(PlacementFailureKey::Capacity, true),
        failed(PlacementFailureKey::NotFunded, true),
        failed(PlacementFailureKey::StoreFault, false),
        failed(PlacementFailureKey::ReleaseProblem, false),
        PlacementView::Asleep { since_ms: 0 },
        PlacementView::Stopped {
            reason: StopReason::Ended,
        },
        PlacementView::Stopped {
            reason: StopReason::Crashed,
        },
        PlacementView::Stopped {
            reason: StopReason::Superseded,
        },
    ]
}

fn decide(
    table: &PlacementView,
    can_manage: bool,
    funding: FundingState,
    change_in_progress: bool,
    phase_needs_funding: bool,
) -> Offer {
    offer(&OfferInput {
        table,
        can_manage,
        funding,
        change_in_progress,
        phase_needs_funding,
        placement_available: true,
    })
}

#[test]
fn offer_over_every_state_authority_funding_phase_and_intent() {
    use PlacementAction::{OpenTable, RestartTable};
    for table in views() {
        let wanted = match &table {
            PlacementView::NotOpened | PlacementView::Asleep { .. } => Some(OpenTable),
            PlacementView::Unresponsive { .. }
            | PlacementView::Stopped {
                reason: StopReason::Crashed,
            }
            | PlacementView::Failed {
                cause: PlacementFailureKey::StoreFault,
                ..
            } => Some(RestartTable),
            PlacementView::Failed {
                can_retry: true, ..
            } => Some(OpenTable),
            _ => None,
        };
        for can_manage in [false, true] {
            for funding in FundingState::ALL {
                for change in [false, true] {
                    for phase_needs_funding in [false, true] {
                        let got = decide(&table, can_manage, *funding, change, phase_needs_funding);
                        let gated = wanted == Some(OpenTable)
                            && phase_needs_funding
                            && *funding != FundingState::Ready;
                        let denial = if !can_manage {
                            Some(PolicyDenial::NotManager)
                        } else if change {
                            Some(PolicyDenial::IntentOpen)
                        } else if gated {
                            Some(PolicyDenial::Funding)
                        } else if wanted.is_none() {
                            Some(PolicyDenial::NotOpenable)
                        } else {
                            None
                        };
                        let context = format!(
                            "{table:?} manage={can_manage} {funding:?} change={change} \
                             phase={phase_needs_funding}"
                        );
                        assert_eq!(got.denial, denial, "{context}");
                        assert_eq!(
                            got.action,
                            if denial.is_none() { wanted } else { None },
                            "{context}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn an_active_sessions_wake_and_every_restart_are_not_funding_gated() {
    let asleep = PlacementView::Asleep { since_ms: 0 };
    assert_eq!(
        decide(&asleep, true, FundingState::Insufficient, false, false).action,
        Some(PlacementAction::OpenTable)
    );
    assert_eq!(
        decide(&asleep, true, FundingState::Insufficient, false, true).denial,
        Some(PolicyDenial::Funding)
    );
    let crashed = PlacementView::Stopped {
        reason: StopReason::Crashed,
    };
    assert_eq!(
        decide(&crashed, true, FundingState::Insufficient, false, true).action,
        Some(PlacementAction::RestartTable)
    );
}

#[test]
fn a_deployment_that_cannot_place_a_table_offers_nothing_and_says_not_openable() {
    let result = offer(&OfferInput {
        table: &PlacementView::NotOpened,
        can_manage: true,
        funding: FundingState::Ready,
        change_in_progress: false,
        phase_needs_funding: true,
        placement_available: false,
    });
    assert_eq!(result.action, None);
    assert_eq!(result.denial, Some(PolicyDenial::NotOpenable));
}

#[test]
fn only_a_stop_that_cannot_change_is_terminal_and_only_ready_states_have_links() {
    for view in views() {
        let terminal = matches!(
            view,
            PlacementView::Stopped {
                reason: StopReason::Ended | StopReason::Superseded | StopReason::Abandoned
            }
        );
        assert_eq!(view.is_terminal(), terminal, "{view:?}");
        assert_eq!(
            view.has_links(),
            matches!(
                view,
                PlacementView::Ready | PlacementView::Unresponsive { .. }
            )
        );
    }
}
