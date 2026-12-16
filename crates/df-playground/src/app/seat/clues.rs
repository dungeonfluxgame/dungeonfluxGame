//! Interactive Phone `Clues` tab tap handling and host CRUD/illustration requests.

use serde::Serialize;
use serde::de::DeserializeOwned;
use wasm_bindgen_futures::spawn_local;

use super::poll::poll_once;
use super::render::sync_browser_history_guard;
use super::rpc::{act, battle_error_detail};
use super::state::{field_value_by_id, seat_key, with_seat};
use crate::app::frames::seat_link_back;
use crate::limits::WORK_REQUEST_TIMEOUT_MS;
use crate::net::{Call, CallError};
use crate::pages::screens::{CLUE_COMBINE_TITLE_ID, ClueTap};
use crate::seat::wire::{
    ClueCombineReply, ClueCombineRequest, ClueDeleteReply, ClueDeleteRequest, ClueIllustrateReply,
    ClueIllustrateRequest, ClueRestoreReply, ClueRestoreRequest, PLAY_SEAT_CLUES_COMBINE,
    PLAY_SEAT_CLUES_DELETE, PLAY_SEAT_CLUES_ILLUSTRATE, PLAY_SEAT_CLUES_RESTORE,
    SEAT_TROUBLE_WORDS, SeatAction,
};

pub(super) fn handle_clue_tap(tap: ClueTap) {
    match tap {
        ClueTap::Inspect {
            clue_id,
            image_index,
        } => {
            with_seat(|page| {
                page.clue_ui.inspecting = Some((clue_id, image_index));
                page.clue_ui.problem = None;
            });
            sync_browser_history_guard(true);
            crate::phone_kit::draw::nav::refresh();
        }
        ClueTap::CloseInspect => {
            with_seat(|page| {
                page.clue_ui.inspecting = None;
            });
            crate::phone_kit::draw::nav::refresh();
        }
        ClueTap::ShowOnTv(clue) => {
            spawn_local(send_show_clue(Some(clue)));
        }
        ClueTap::TakeOffTv => {
            spawn_local(send_show_clue(None));
        }
        ClueTap::ToggleSelect(clue_id) => {
            let typed_title = field_value_by_id(CLUE_COMBINE_TITLE_ID);
            with_seat(|page| {
                if let Some(title) = typed_title {
                    page.clue_ui.combine_title = title;
                }
                if let Some(pos) = page.clue_ui.selected.iter().position(|id| id == &clue_id) {
                    page.clue_ui.selected.remove(pos);
                } else {
                    page.clue_ui.selected.push(clue_id);
                }
                page.clue_ui.confirm_delete = None;
                page.clue_ui.problem = None;
                page.clue_ui.notice = None;
            });
            crate::phone_kit::draw::nav::refresh();
        }
        ClueTap::CancelCombine => {
            with_seat(|page| {
                page.clue_ui.selected.clear();
                page.clue_ui.combine_title.clear();
                page.clue_ui.problem = None;
            });
            crate::phone_kit::draw::nav::refresh();
        }
        ClueTap::CombineSelected => {
            let typed_title = field_value_by_id(CLUE_COMBINE_TITLE_ID);
            let req = with_seat(|page| {
                if page.clue_ui.busy || page.clue_ui.selected.len() < 2 {
                    return None;
                }
                if let Some(title) = typed_title {
                    page.clue_ui.combine_title = title;
                }
                page.clue_ui.busy = true;
                page.clue_ui.problem = None;
                page.clue_ui.notice = None;
                let trimmed = page.clue_ui.combine_title.trim();
                Some(ClueCombineRequest {
                    clue_ids: page.clue_ui.selected.clone(),
                    name: (!trimmed.is_empty()).then(|| trimmed.to_owned()),
                    detail: None,
                })
            })
            .flatten();
            if let Some(request) = req {
                crate::phone_kit::draw::nav::refresh();
                spawn_local(send_combine_clues(request));
            }
        }
        ClueTap::ConfirmDelete(clue_id) => {
            with_seat(|page| {
                page.clue_ui.confirm_delete = Some(clue_id);
                page.clue_ui.problem = None;
            });
            crate::phone_kit::draw::nav::refresh();
        }
        ClueTap::CancelDelete => {
            with_seat(|page| {
                page.clue_ui.confirm_delete = None;
            });
            crate::phone_kit::draw::nav::refresh();
        }
        ClueTap::Delete(clue_id) => {
            let title = crate::app::state::try_with_app(|app| match app.shown.as_deref() {
                Some(Ok(fixture)) => fixture
                    .tv
                    .clues
                    .as_ref()
                    .and_then(|board| board.note(&clue_id))
                    .map(|note| note.name.clone()),
                _ => None,
            })
            .flatten()
            .unwrap_or_else(|| clue_id.clone());
            with_seat(|page| {
                page.clue_ui.confirm_delete = None;
                page.clue_ui.problem = None;
                page.clue_ui.notice = None;
            });
            spawn_local(send_delete_clue(clue_id, title));
        }
        ClueTap::Restore(clue_id) => {
            with_seat(|page| {
                page.clue_ui.problem = None;
                page.clue_ui.notice = None;
            });
            spawn_local(send_restore_clue(clue_id));
        }
        ClueTap::DismissUndo => {
            with_seat(|page| {
                page.clue_ui.last_deleted = None;
            });
            crate::phone_kit::draw::nav::refresh();
        }
        ClueTap::Illustrate(clue_id) => {
            let started = with_seat(|page| {
                if page.clue_ui.illustrating.iter().any(|id| id == &clue_id) {
                    return false;
                }
                page.clue_ui.illustrating.push(clue_id.clone());
                page.clue_ui.problem = None;
                page.clue_ui.notice = None;
                true
            });
            if started == Some(true) {
                crate::phone_kit::draw::nav::refresh();
                spawn_local(send_illustrate_clue(clue_id));
            }
        }
    }
}

async fn send_show_clue(clue: Option<String>) {
    let action = match clue {
        Some(clue) => SeatAction::ShowClue { said: 0, clue },
        None => SeatAction::CloseClue { said: 0 },
    };
    let problem = match act(action, None).await {
        Ok(_) => None,
        Err(CallError::Refused(rejection)) => Some(if rejection.message.is_empty() {
            SEAT_TROUBLE_WORDS.to_owned()
        } else {
            rejection.message
        }),
        Err(_) => Some("The table could not be reached. Try again.".to_owned()),
    };
    with_seat(|page| page.clue_ui.problem = problem);
    crate::app::frames::wake();
    crate::phone_kit::draw::nav::refresh();
}

async fn post_clue_json<B: Serialize, R: DeserializeOwned>(
    path: &str,
    body: &B,
) -> Result<R, String> {
    let Some(key) = seat_key() else {
        return Err(SEAT_TROUBLE_WORDS.to_owned());
    };
    let request = Call::post(path, body)
        .with_seat_key(&key)
        .within(WORK_REQUEST_TIMEOUT_MS);
    match crate::net::text(request).await {
        Ok(raw) => {
            seat_link_back();
            serde_json::from_str::<R>(&raw)
                .map_err(|_| "Unexpected response from table.".to_owned())
        }
        Err(error) => Err(battle_error_detail(&error)),
    }
}

async fn send_delete_clue(clue_id: String, title: String) {
    let answer = post_clue_json::<_, ClueDeleteReply>(
        PLAY_SEAT_CLUES_DELETE,
        &ClueDeleteRequest {
            clue_id: clue_id.clone(),
        },
    )
    .await;
    match answer {
        Ok(_) => {
            with_seat(|page| {
                page.clue_ui.selected.retain(|id| id != &clue_id);
                page.clue_ui.illustrating.retain(|id| id != &clue_id);
                if page
                    .clue_ui
                    .inspecting
                    .as_ref()
                    .is_some_and(|(id, _)| id == &clue_id)
                {
                    page.clue_ui.inspecting = None;
                }
                page.clue_ui.last_deleted = Some((clue_id, title));
                page.clue_ui.problem = None;
            });
            crate::app::frames::wake();
            poll_once().await;
        }
        Err(message) => {
            with_seat(|page| page.clue_ui.problem = Some(message));
        }
    }
    crate::phone_kit::draw::nav::refresh();
}

async fn send_restore_clue(clue_id: String) {
    let answer = post_clue_json::<_, ClueRestoreReply>(
        PLAY_SEAT_CLUES_RESTORE,
        &ClueRestoreRequest { clue_id },
    )
    .await;
    match answer {
        Ok(reply) => {
            with_seat(|page| {
                page.clue_ui.last_deleted = None;
                page.clue_ui.problem = None;
                page.clue_ui.notice = Some(format!("Restored \"{}\".", reply.clue.name));
            });
            crate::app::frames::wake();
            poll_once().await;
        }
        Err(message) => {
            with_seat(|page| page.clue_ui.problem = Some(message));
        }
    }
    crate::phone_kit::draw::nav::refresh();
}

async fn send_combine_clues(request: ClueCombineRequest) {
    let answer = post_clue_json::<_, ClueCombineReply>(PLAY_SEAT_CLUES_COMBINE, &request).await;
    match answer {
        Ok(reply) => {
            with_seat(|page| {
                page.clue_ui.busy = false;
                page.clue_ui.selected.clear();
                page.clue_ui.combine_title.clear();
                page.clue_ui.confirm_delete = None;
                page.clue_ui.problem = None;
                page.clue_ui.notice = Some(format!(
                    "Combined {} clues into \"{}\".",
                    reply.merged_count, reply.clue.name
                ));
            });
            crate::app::frames::wake();
            poll_once().await;
        }
        Err(message) => {
            with_seat(|page| {
                page.clue_ui.busy = false;
                page.clue_ui.problem = Some(message);
            });
        }
    }
    crate::phone_kit::draw::nav::refresh();
}

async fn send_illustrate_clue(clue_id: String) {
    let answer = post_clue_json::<_, ClueIllustrateReply>(
        PLAY_SEAT_CLUES_ILLUSTRATE,
        &ClueIllustrateRequest {
            clue_id: clue_id.clone(),
        },
    )
    .await;
    match answer {
        Ok(_) => {
            with_seat(|page| {
                page.clue_ui.problem = None;
                page.clue_ui.notice =
                    Some("Developing visual evidence photograph — it will appear shortly.".into());
            });
            crate::app::frames::wake();
        }
        Err(message) => {
            with_seat(|page| {
                page.clue_ui.illustrating.retain(|id| id != &clue_id);
                page.clue_ui.problem = Some(message);
            });
        }
    }
    crate::phone_kit::draw::nav::refresh();
}
