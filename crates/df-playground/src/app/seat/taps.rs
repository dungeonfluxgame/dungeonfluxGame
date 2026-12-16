//! Execution of typed `SeatTap` actions (join/lobby/host/hero/chronicle/pool/roll/say).

use super::events::{enter_code, join};
use super::poll::poll_once;
use super::queries::in_game;
use super::render::draw;
use super::rpc::{
    act, apply, battle_error_detail, get, outcome, player_words, post, refusal_words, say,
    seat_error, settle,
};
use super::state::{
    WS_LAST_PAGES_SYNC, code_now, saved_adventure_id, seat_key, seat_view, set_field_value_by_id,
    typed_name, with_seat,
};
use crate::app::frames::{seat_link_back, wake};
use crate::app::state::log_error;
use crate::limits::WORK_REQUEST_TIMEOUT_MS;
use crate::net::{Call, CallError};
use crate::path::{
    PLAY_HERO_ACCOUNT, PLAY_HERO_CHRONICLE, PLAY_HERO_DELETE, PLAY_HERO_EXPORT, PLAY_HERO_IMPORT,
    PLAY_HERO_RENAME, PLAY_HEROES, PLAY_SEAT_HOST_BATTLE, PLAY_SEAT_HOST_BATTLE_FINISH,
    PLAY_SEAT_HOST_KICK, PLAY_SEAT_HOST_SKIP, PLAY_SEAT_POOL_CONTRIBUTE, PLAY_SEAT_PRIVACY,
    PLAY_SEAT_VIEW,
};
use crate::seat::screen::SeatTap;
use crate::seat::wire::{
    HeroesReply, HostChoice, JoinRequest, PLAY_SEAT_VISUAL_MODE, RoomPrivacyReply,
    RoomPrivacyRequest, SayKind, SeatAction, SeatErrorKind, SeatOutcome, SeatView, VisualModeReply,
    VisualModeRequest,
};
use crate::seat::{SeatEvent, SeatMachine, SeatPoll, SeatState};
use crate::timeline::ErrorSource;
use crate::view::seat::NAME_FIELD_ID;

async fn send_host_save_choice(index: usize, choice: HostChoice) {
    let Some(id) = saved_adventure_id(index) else {
        return;
    };
    let answer = act(
        SeatAction::Host {
            said: 0,
            choice,
            text: Some(id),
        },
        None,
    )
    .await;
    let done = outcome(answer, |done| match done {
        SeatOutcome::Hosted { choice } => Some(choice),
        _ => None,
    });
    if let Err(CallError::Refused(rejection)) = done.map_err(seat_error) {
        apply(SeatEvent::Refused {
            kind: rejection.kind,
            message: refusal_words(rejection.kind),
        });
    }
    poll_once().await;
}

async fn send_host_seat_action(route: &str, verb: &str, seat: u64) {
    #[derive(serde::Serialize)]
    struct Body {
        seat: u64,
    }
    let answer = post::<_, serde_json::Value>(route, &Body { seat }).await;
    if let Err(error) = answer {
        log_error(
            ErrorSource::Net,
            &format!("could not {verb} seat {seat}: {}", player_words(&error)),
        );
    }
    poll_once().await;
}

fn report_hero_error(verb: &str, error: &CallError<SeatErrorKind>) {
    let message = format!("Could not {verb}: {}", player_words(error));
    log_error(ErrorSource::Net, &message);
    apply(SeatEvent::Refused {
        kind: None,
        message,
    });
}

async fn reload_heroes_and_clear_name() {
    with_seat(|page| page.name = None);
    if let Ok(reply) = get::<HeroesReply>(PLAY_HEROES).await {
        apply(SeatEvent::HeroesLoaded(reply.heroes));
    }
}

pub(super) async fn on_tap(tap: SeatTap) {
    match tap {
        SeatTap::Continue => join(&JoinRequest::Returning).await,
        SeatTap::Guest => apply(SeatEvent::ChoseGuest),
        SeatTap::Friend => apply(SeatEvent::ChoseFriend),
        SeatTap::SignIn => {
            apply(SeatEvent::ChoseSignIn);
            let token = with_seat(|page| page.account_token.clone())
                .flatten()
                .or_else(|| {
                    typed_name()
                        .map(|text| text.trim().to_owned())
                        .filter(|text| !text.is_empty())
                });
            join(&JoinRequest::Account {
                code: code_now(),
                token,
            })
            .await;
        }
        SeatTap::Back => {
            apply(SeatEvent::Back);
            if with_seat(|page| page.machine.poll() == Some(SeatPoll::Heroes)) == Some(true) {
                poll_once().await;
            }
        }
        SeatTap::JoinGuest => {
            let name = typed_name().unwrap_or_default().trim().to_owned();
            join(&JoinRequest::Guest {
                name,
                code: code_now(),
            })
            .await;
        }
        SeatTap::PickFriend(profile) => {
            join(&JoinRequest::Friend {
                profile,
                code: code_now(),
            })
            .await;
        }
        SeatTap::EnterCode => enter_code().await,
        SeatTap::ScanQr => crate::app::qr_scan::start(),
        SeatTap::CancelScanQr => crate::app::qr_scan::stop(),
        SeatTap::RoomPrivacy(private) => {
            let answer =
                post::<_, RoomPrivacyReply>(PLAY_SEAT_PRIVACY, &RoomPrivacyRequest { private })
                    .await;
            if let Err(error) = answer {
                log_error(
                    ErrorSource::Net,
                    &format!("could not update room privacy: {}", player_words(&error)),
                );
            }
            poll_once().await;
        }
        SeatTap::VisualMode(mode) => {
            let answer =
                post::<_, VisualModeReply>(PLAY_SEAT_VISUAL_MODE, &VisualModeRequest { mode })
                    .await;
            if let Err(error) = answer {
                log_error(
                    ErrorSource::Net,
                    &format!("could not update TV display mode: {}", player_words(&error)),
                );
            }
            poll_once().await;
            crate::phone_kit::draw::nav::refresh();
        }
        SeatTap::Host(choice) => {
            // The host's own story is the words in the box.
            let text = if choice == HostChoice::Custom {
                typed_name()
            } else {
                None
            };
            let answer = act(
                SeatAction::Host {
                    said: 0,
                    choice,
                    text,
                },
                None,
            )
            .await;
            let done = outcome(answer, |done| match done {
                SeatOutcome::Hosted { choice } => Some(choice),
                _ => None,
            });
            match done.map_err(seat_error) {
                Ok(choice) => {
                    apply(SeatEvent::ShowSettings(choice == HostChoice::Settings));
                    if choice == HostChoice::Characters {
                        apply(SeatEvent::MakeHero);
                    }
                }
                Err(error) => {
                    if let CallError::Refused(rejection) = &error {
                        apply(SeatEvent::Refused {
                            kind: rejection.kind,
                            message: refusal_words(rejection.kind),
                        });
                    }
                }
            }
            poll_once().await;
        }
        SeatTap::ResumeSave(index) => send_host_save_choice(index, HostChoice::ResumeSave).await,
        SeatTap::DeleteSave(index) => send_host_save_choice(index, HostChoice::DeleteSave).await,
        SeatTap::HostSkip(seat) => send_host_seat_action(PLAY_SEAT_HOST_SKIP, "skip", seat).await,
        SeatTap::HostKick(seat) => send_host_seat_action(PLAY_SEAT_HOST_KICK, "kick", seat).await,
        SeatTap::HostBattleLaunch | SeatTap::HostBattleFinish => {
            let Some(key) = seat_key() else {
                return;
            };
            let (route, verb) = match tap {
                SeatTap::HostBattleLaunch => (PLAY_SEAT_HOST_BATTLE, "launch"),
                SeatTap::HostBattleFinish => (PLAY_SEAT_HOST_BATTLE_FINISH, "end"),
                _ => return,
            };
            #[derive(serde::Serialize)]
            struct EmptyBody {}
            match crate::net::text(Call::post(route, &EmptyBody {}).with_seat_key(&key)).await {
                Ok(_) => seat_link_back(),
                Err(error) => {
                    let detail = battle_error_detail(&error);
                    let message = format!("Could not {verb} 3D battle: {detail}");
                    log_error(ErrorSource::Net, &message);
                    if in_game() {
                        crate::app::pages::note_problem(Some(message.clone()));
                        crate::app::voice::show_refusal(&message);
                    }
                }
            }
            poll_once().await;
        }
        SeatTap::ChronicleKeepAll | SeatTap::ChronicleKeepStory | SeatTap::ChronicleDiscard => {
            let decision = crate::seat::wire::ChronicleDecision {
                keep_story: !matches!(tap, SeatTap::ChronicleDiscard),
                keep_items: matches!(tap, SeatTap::ChronicleKeepAll),
            };
            let answer =
                post::<_, crate::seat::wire::HeroCard>(PLAY_HERO_CHRONICLE, &decision).await;
            if let Err(error) = answer {
                log_error(
                    ErrorSource::Net,
                    &format!("could not save chronicle choice: {}", player_words(&error)),
                );
            }
            poll_once().await;
        }
        SeatTap::OpenHeroManage(hero) => {
            with_seat(|page| page.name = None);
            apply(SeatEvent::OpenHeroManage(hero));
        }
        SeatTap::OpenHeroImport => {
            with_seat(|page| page.name = None);
            apply(SeatEvent::OpenHeroImport);
        }
        SeatTap::CloseHeroPanel => {
            with_seat(|page| page.name = None);
            apply(SeatEvent::CloseHeroPanel);
        }
        SeatTap::InspectHero(hero) => apply(SeatEvent::InspectHero(hero)),
        SeatTap::CloseHeroInspect => apply(SeatEvent::CloseHeroInspect),
        SeatTap::ImportHero => {
            let code = typed_name().unwrap_or_default();
            if code.trim().is_empty() {
                let message = "Paste a DFHERO1:... passport code in the field first.";
                log_error(ErrorSource::Net, message);
                apply(SeatEvent::Refused {
                    kind: None,
                    message: message.to_owned(),
                });
                return;
            }
            let body = crate::seat::wire::HeroImportRequest { code };
            match post::<_, crate::seat::wire::HeroCard>(PLAY_HERO_IMPORT, &body).await {
                Ok(_) => {
                    reload_heroes_and_clear_name().await;
                    apply(SeatEvent::CloseHeroPanel);
                }
                Err(error) => report_hero_error("import hero", &error),
            }
        }
        SeatTap::ExportHero(hero) => {
            let body = crate::seat::wire::HeroExportRequest { hero };
            match post::<_, crate::seat::wire::HeroPassportReply>(PLAY_HERO_EXPORT, &body).await {
                Ok(reply) => {
                    with_seat(|page| page.name = Some(reply.code.clone()));
                    set_field_value_by_id(NAME_FIELD_ID, &reply.code);
                }
                Err(error) => report_hero_error("export hero", &error),
            }
        }
        SeatTap::RenameHero(hero) => {
            let name = typed_name().unwrap_or_default();
            if name.trim().is_empty() {
                let message = "Type the new hero name in the field first.";
                log_error(ErrorSource::Net, message);
                apply(SeatEvent::Refused {
                    kind: None,
                    message: message.to_owned(),
                });
                return;
            }
            let body = crate::seat::wire::HeroRenameRequest { hero, name };
            match post::<_, crate::seat::wire::HeroCard>(PLAY_HERO_RENAME, &body).await {
                Ok(_) => reload_heroes_and_clear_name().await,
                Err(error) => report_hero_error("rename hero", &error),
            }
        }
        SeatTap::DeleteHero(hero) => {
            let body = crate::seat::wire::HeroDeleteRequest { hero };
            match post::<_, HeroesReply>(PLAY_HERO_DELETE, &body).await {
                Ok(reply) => {
                    with_seat(|page| page.name = None);
                    apply(SeatEvent::HeroesLoaded(reply.heroes));
                }
                Err(error) => report_hero_error("delete hero", &error),
            }
        }
        SeatTap::LinkHeroAccount(hero) => {
            let account_id = typed_name().unwrap_or_default();
            let body = crate::seat::wire::HeroAccountLinkRequest { hero, account_id };
            match post::<_, crate::seat::wire::HeroCard>(PLAY_HERO_ACCOUNT, &body).await {
                Ok(_) => reload_heroes_and_clear_name().await,
                Err(error) => report_hero_error("link hero account", &error),
            }
        }
        SeatTap::AskLeave => apply(SeatEvent::AskConfirm(
            crate::phone_kit::nav::MoreConfirm::Leave,
        )),
        SeatTap::AskContributePool => apply(SeatEvent::AskConfirm(
            crate::phone_kit::nav::MoreConfirm::ComputeAuth,
        )),
        SeatTap::CancelConfirm => apply(SeatEvent::CancelConfirm),
        SeatTap::ContributePool(amount_cents) => {
            crate::phone_kit::draw::nav::close_more();
            apply(SeatEvent::CancelConfirm);
            let body = crate::seat::wire::PoolContributeRequest {
                amount_cents,
                operation_id: None,
            };
            match post::<_, crate::seat::wire::SessionPoolView>(PLAY_SEAT_POOL_CONTRIBUTE, &body)
                .await
            {
                Ok(_) => {
                    if let Ok(view) = get::<SeatView>(PLAY_SEAT_VIEW).await {
                        apply(SeatEvent::ViewLoaded(Box::new(view)));
                        crate::phone_kit::draw::nav::refresh();
                    }
                }
                Err(error) => {
                    let message = format!(
                        "Could not authorize session compute: {}",
                        player_words(&error)
                    );
                    log_error(ErrorSource::Net, &message);
                    if in_game() {
                        crate::app::pages::note_problem(Some(message.clone()));
                        crate::app::voice::show_refusal(&message);
                    }
                }
            }
        }
        SeatTap::PlayHero(hero) => {
            let answer = act(SeatAction::Hero { said: 0, hero }, None).await;
            let card = outcome(answer, |done| match done {
                SeatOutcome::Hero { seat } => Some(seat),
                _ => None,
            });
            if settle(card.map_err(seat_error), SeatEvent::HeroChosen) {
                WS_LAST_PAGES_SYNC.set(None);
                poll_once().await;
                wake();
            }
        }
        SeatTap::MakeHero => apply(SeatEvent::MakeHero),
        SeatTap::SwitchHero => {
            apply(SeatEvent::SwitchHero);
            poll_once().await;
        }
        SeatTap::EditHero => {
            crate::app::pages::reopen_build_for_edit().await;
            poll_once().await;
        }
        SeatTap::Act(action) => {
            // A tap again on the same step while it is on its way is the same press: the screen
            // it answers is not drawn yet, and the button there is about to become another one.
            let first = with_seat(|page| {
                if page.stepping == Some(action) {
                    return false;
                }
                page.stepping = Some(action);
                true
            });
            if first != Some(true) {
                return;
            }
            // Starting the game runs the table's scenario, so a lobby action may wait on work.
            let answer = act(
                SeatAction::Lobby {
                    said: 0,
                    step: action,
                },
                Some(WORK_REQUEST_TIMEOUT_MS),
            )
            .await;
            let reply = outcome(answer, |done| match done {
                SeatOutcome::Lobby { lobby } => Some(lobby),
                _ => None,
            });
            settle(reply.map_err(seat_error), SeatEvent::IntentAnswered);
            // The screen follows the step at once: the seat's view after it, not at the next poll.
            poll_once().await;
            with_seat(|page| page.stepping = None);
        }
        SeatTap::Retry => {
            with_seat(|page| {
                page.seat_load_error = None;
                if !matches!(page.machine.state(), SeatState::Seated { .. }) {
                    page.machine = SeatMachine::default();
                }
            });
            draw();
            // A failed ask is noted where it failed; the loop asks again.
            poll_once().await;
        }
        SeatTap::Roll => {
            // The tap answers the roll the phone shows; the host rolls the dice.
            let Some(call) = seat_view()
                .and_then(|view| view.pending_roll)
                .map(|roll| roll.roll_id)
            else {
                return;
            };
            let answer = act(SeatAction::Roll { said: 0, call }, None).await;
            if let Err(error) = answer {
                let message = player_words(&seat_error(error));
                log_error(
                    ErrorSource::Net,
                    &format!("the roll was not taken: {message}"),
                );
                crate::app::voice::show_refusal(&message);
            }
            poll_once().await;
        }
        SeatTap::Say(index) => {
            let line = with_seat(|page| match page.machine.state() {
                SeatState::Seated {
                    view: Some(view), ..
                } => view
                    .ask
                    .as_ref()
                    .and_then(|ask| ask.cards.get(index))
                    .map(|card| (card.line.clone(), card.thing.clone())),
                _ => None,
            })
            .flatten();
            let Some((line, thing)) = line else {
                return;
            };
            // A refused card stays where it is, and the player is told why wherever they tapped it:
            // under the Act page's composer and on the live page it came from.
            let said = say(&line, None, SayKind::Answer, thing).await;
            let problem = said.err().map(|error| player_words(&error));
            if let Some(message) = &problem {
                log_error(
                    ErrorSource::Net,
                    &format!("the line was not taken: {message}"),
                );
                crate::app::voice::show_refusal(message);
            }
            crate::app::pages::note_problem(problem);
        }
    }
}
