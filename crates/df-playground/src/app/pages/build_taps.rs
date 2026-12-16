//! Hero build tap handlers (`on_build_tap`) and lobby edit-reopen flow.

use super::build::{
    backstory_field, begin_build_request, clear_last_build, finish_build_request, read_field_opt,
    settle_build, snapshot_backstory_fields, with_build,
};
use crate::app::seat::seat_call;
use crate::net::{Call, CallError};
use crate::pages::build::{
    ACCOUNT_FIELD_ID, BACKSTORY_DETAILS_FIELD_ID, BACKSTORY_PROMPT_FIELD_ID,
    BACKSTORY_QUICK_FIELD_ID, BackstoryDraft, BuildBusyAction, BuildTap, BuildUi,
};
use crate::pages::creation::{BuildChoose, BuildPick, BuildStep, CreationErrorKind, CreationView};
use crate::path::{
    PLAY_CREATION, PLAY_CREATION_CHOOSE, PLAY_CREATION_SUBMIT, PLAY_CREATION_SURPRISE,
};

pub(super) async fn on_build_tap(tap: BuildTap) {
    match tap {
        BuildTap::Open(part) => {
            with_build(|build| {
                // Preserve unsaved backstory drafts across Back & reopen instead of discarding.
                snapshot_backstory_fields(build);
                if let Some(prev) = build.ui.part {
                    build.ui.mark_reviewed(prev);
                }
                if let Some(next) = part {
                    build.ui.mark_reviewed(next);
                }
                build.ui.part = part;
                build.ui.open_drawer = None;
                build.ui.swap_note = None;
                build.ui.problem = None;
                build.ui.notice = None;
            });
            clear_last_build();
            crate::app::seat::redraw();
        }
        BuildTap::SelectAbility(slot) => {
            with_build(|build| {
                build.ui.focused_ability = Some(slot);
                build.ui.swap_note = None;
            });
            clear_last_build();
            crate::app::seat::redraw();
        }
        BuildTap::BackstorySpark(index) => {
            with_build(|build| {
                snapshot_backstory_fields(build);
                if let Some(spark) = build
                    .view
                    .as_ref()
                    .and_then(|view| view.backstory_sparks.get(index))
                {
                    build.ui.backstory_draft.prompt = spark.prompt.clone();
                    build.ui.notice = Some(format!("Spark ready: {} — tap Generate.", spark.label));
                    build.ui.problem = None;
                }
            });
            clear_last_build();
            crate::app::seat::redraw();
        }
        BuildTap::BackstoryCue(cue) => {
            with_build(|build| {
                snapshot_backstory_fields(build);
                let current = build
                    .ui
                    .backstory_draft
                    .details
                    .clone()
                    .or_else(|| build.view.as_ref().map(|v| v.backstory.details.clone()))
                    .unwrap_or_default();
                let prefix = cue.heading_prefix();
                if !current.contains(prefix) {
                    let next = if current.trim().is_empty() {
                        prefix.to_owned()
                    } else {
                        format!("{}\n{prefix}", current.trim_end())
                    };
                    build.ui.backstory_draft.details = Some(next);
                }
            });
            clear_last_build();
            crate::app::seat::redraw();
        }
        BuildTap::ToggleDrawer(drawer) => {
            with_build(|build| {
                build.ui.open_drawer = if build.ui.open_drawer == Some(drawer) {
                    None
                } else {
                    Some(drawer)
                };
            });
            clear_last_build();
            crate::app::seat::redraw();
        }
        BuildTap::SwitchHero => {
            with_build(|build| {
                build.epoch = build.epoch.wrapping_add(1);
                build.in_flight = 0;
                build.asked_to_begin = false;
                build.stale = false;
                build.view = None;
                build.ui = BuildUi::default();
            });
            clear_last_build();
            crate::app::seat::switch_hero();
        }
        BuildTap::EditLook => {
            if !begin_build_request(BuildBusyAction::Other) {
                return;
            }
            let answer = seat_call::<
                crate::look::wire::LookStudioView,
                crate::look::wire::LookErrorKind,
            >(Call::post(
                crate::path::PLAY_LOOK_REOPEN,
                &crate::look::wire::LookReopenAsk {},
            ))
            .await;
            match answer {
                Ok(_) => {
                    with_build(|build| {
                        build.epoch = build.epoch.wrapping_add(1);
                        build.in_flight = 0;
                        build.asked_to_begin = false;
                        build.stale = false;
                        build.view = None;
                        build.ui = BuildUi::default();
                    });
                    clear_last_build();
                    crate::app::seat::reopen_look();
                }
                Err(CallError::Refused(rejection)) => {
                    with_build(|build| {
                        finish_build_request(build);
                        build.ui.problem = Some(if rejection.message.is_empty() {
                            "Could not reopen the look studio right now.".to_owned()
                        } else {
                            rejection.message
                        });
                    });
                    crate::app::seat::redraw();
                }
                Err(_) => {
                    with_build(|build| {
                        finish_build_request(build);
                        build.ui.problem = Some("The host could not be reached.".to_owned());
                    });
                    crate::app::seat::redraw();
                }
            }
        }
        BuildTap::GeneratePack => {
            if !begin_build_request(BuildBusyAction::Other) {
                return;
            }
            let _ =
                seat_call::<Vec<crate::look::wire::PackItem>, crate::look::wire::LookErrorKind>(
                    Call::post(
                        crate::path::PLAY_LOOK_PACK,
                        &crate::look::wire::LookPackAsk { item: None },
                    ),
                )
                .await;
            let refreshed =
                seat_call::<CreationView, CreationErrorKind>(Call::get(PLAY_CREATION)).await;
            with_build(|build| {
                if let Ok(view) = refreshed {
                    build.view = Some(view);
                }
                finish_build_request(build);
            });
            clear_last_build();
            crate::app::seat::redraw();
        }
        BuildTap::SaveBackstory => {
            let quick = backstory_field(BACKSTORY_QUICK_FIELD_ID);
            let details = backstory_field(BACKSTORY_DETAILS_FIELD_ID);
            if !begin_build_request(BuildBusyAction::SaveBackstory) {
                return;
            }
            let request = Call::post(
                crate::path::PLAY_CREATION_BACKSTORY,
                &crate::pages::creation::BackstorySave { quick, details },
            );
            let answered = seat_call(request).await;
            settle_build(answered, |build| {
                build.ui.backstory_draft.quick = None;
                build.ui.backstory_draft.details = None;
                build.ui.notice = Some("Backstory saved.".to_owned());
            });
        }
        BuildTap::GenerateBackstory => {
            let prompt_raw = backstory_field(BACKSTORY_PROMPT_FIELD_ID);
            let dom_details = read_field_opt(BACKSTORY_DETAILS_FIELD_ID);
            let had_unsaved_details = with_build(|build| {
                let server_details = build
                    .view
                    .as_ref()
                    .map(|view| view.backstory.details.as_str())
                    .unwrap_or("");
                dom_details
                    .as_deref()
                    .is_some_and(|typed| typed != server_details)
            });
            if !begin_build_request(BuildBusyAction::GenerateBackstory) {
                return;
            }
            let prompt = (!prompt_raw.trim().is_empty()).then_some(prompt_raw);
            let request = Call::post(
                crate::path::PLAY_CREATION_BACKSTORY_GENERATE,
                &crate::pages::creation::BackstoryGenerate { prompt },
            )
            .within(crate::limits::WORK_REQUEST_TIMEOUT_MS);
            let answered = seat_call(request).await;
            settle_build(answered, |build| {
                build.ui.backstory_draft.quick = None;
                if !had_unsaved_details {
                    build.ui.backstory_draft.details = None;
                }
                build.ui.notice = Some("Quick-hit backstory generated.".to_owned());
            });
        }
        BuildTap::ResetBackstory => {
            if !begin_build_request(BuildBusyAction::Other) {
                return;
            }
            let request = Call::post(crate::path::PLAY_CREATION_BACKSTORY_RESET, &BuildStep {});
            let answered = seat_call(request).await;
            settle_build(answered, |build| {
                build.ui.backstory_draft = BackstoryDraft::default();
                build.ui.notice = Some("Backstory reset to your saved base.".to_owned());
            });
        }
        BuildTap::PromoteBackstory => {
            if !begin_build_request(BuildBusyAction::Other) {
                return;
            }
            let request = Call::post(crate::path::PLAY_CREATION_BACKSTORY_PROMOTE, &BuildStep {});
            let answered = seat_call(request).await;
            settle_build(answered, |build| {
                build.ui.backstory_draft = BackstoryDraft::default();
                build.ui.notice =
                    Some("Saved as your base backstory for future campaigns.".to_owned());
            });
        }
        BuildTap::ResetHeroToBase => {
            if !begin_build_request(BuildBusyAction::Other) {
                return;
            }
            let request = Call::post(crate::path::PLAY_CREATION_HERO_RESET, &BuildStep {});
            let answered = seat_call(request).await;
            settle_build(answered, |build| {
                build.ui.backstory_draft = BackstoryDraft::default();
                build.ui.notice = Some("Hero reset to saved base snapshot.".to_owned());
            });
        }
        BuildTap::LinkAccount => {
            let account_id = backstory_field(ACCOUNT_FIELD_ID);
            if !begin_build_request(BuildBusyAction::Other) {
                return;
            }
            let request = Call::post(
                crate::path::PLAY_CREATION_ACCOUNT,
                &crate::pages::creation::AccountLinkAsk { account_id },
            );
            let answered = seat_call(request).await;
            settle_build(answered, |build| {
                build.ui.notice = Some("Account link updated.".to_owned());
            });
        }
        BuildTap::Pick { set, clear } => {
            if !begin_build_request(BuildBusyAction::Other) {
                return;
            }
            let swap_note = if set.len() == 2 {
                let first = set[0].0.as_str();
                let second = set[1].0.as_str();
                let ab_short = |slot: &str| match slot {
                    "strength" => Some("STR"),
                    "dexterity" => Some("DEX"),
                    "constitution" => Some("CON"),
                    "intelligence" => Some("INT"),
                    "wisdom" => Some("WIS"),
                    "charisma" => Some("CHA"),
                    _ => None,
                };
                match (ab_short(first), ab_short(second)) {
                    (Some(a), Some(b)) => Some(format!("Swapped {a} ↔ {b}")),
                    _ => None,
                }
            } else {
                None
            };
            let request = Call::post(
                PLAY_CREATION_CHOOSE,
                &BuildChoose {
                    picks: set
                        .into_iter()
                        .map(|(slot, option)| BuildPick { slot, option })
                        .collect(),
                    clear,
                },
            );
            let answered = seat_call(request).await;
            settle_build(answered, move |build| {
                if let Some(part) = build.ui.part {
                    build.ui.mark_reviewed(part);
                }
                build.ui.swap_note = swap_note;
            });
        }
        BuildTap::Surprise => {
            if !begin_build_request(BuildBusyAction::Other) {
                return;
            }
            let request = Call::post(PLAY_CREATION_SURPRISE, &BuildStep {});
            let answered = seat_call(request).await;
            settle_build(answered, |build| {
                build.ui.backstory_draft = BackstoryDraft::default();
                build.ui.reviewed_parts.clear();
            });
        }
        BuildTap::Submit => {
            if !begin_build_request(BuildBusyAction::Other) {
                return;
            }
            with_build(|build| build.ui.part = None);
            let request = Call::post(PLAY_CREATION_SUBMIT, &BuildStep {});
            let answered = seat_call(request).await;
            settle_build(answered, |_| {});
        }
    }
}

/// Reopens the character build overview from the waiting lobby so a ready player can inspect or
/// edit their hero without leaving the table.
pub(in crate::app) async fn reopen_build_for_edit() {
    if !begin_build_request(BuildBusyAction::Other) {
        return;
    }
    with_build(|build| {
        build.ui.part = None;
        build.ui.notice = None;
    });
    let request = Call::post(crate::path::PLAY_CREATION_REOPEN, &BuildStep {});
    let answered = seat_call(request).await;
    settle_build(answered, |_| {});
}
