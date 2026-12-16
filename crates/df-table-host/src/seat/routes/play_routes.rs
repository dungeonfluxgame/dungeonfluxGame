//! Active play routes: voice transcription (`PLAY_SEAT_TRANSCRIBE`), idempotent seat action
//! execution (`PLAY_SEAT_ACTION`, `once`, `act`), speech/travel lines, TV player-action banner,
//! shop purchases, and spellcasting.

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::State;
use axum::extract::rejection::BytesRejection;
use axum::http::header::RETRY_AFTER;
use axum::http::{HeaderMap, HeaderValue};
use axum::response::Response;

use df_playground::pages::wire::{BuyDone, PagesErrorKind};
use df_playground::scene::SceneChange;
use df_playground::seat::wire::{CastDone, SayKind, SeatAction, SeatIntentReply, SeatOutcome};

use super::clues_routes::{close_clue, show_clue};
use super::helpers::{
    allow_seat_action, allow_seat_transcribe, answer_phone, check_seat_custody,
    rate_limited_response, still_holds,
};
use super::host_routes::host_choice;
use super::lobby_routes::{choose_hero, lobby_step};
use super::view_builder::{seat_hero_name, set_voice};
use crate::blocking::run_tracked;
use crate::dev_http::{read_body, reply};
use crate::seat::key::{KeyHash, SeatCaller};
use crate::seat::request::{SeatActionError, SeatError};
use crate::seat::table;
use crate::seat::talk::{Begun, CastNote, Line};
use crate::state::AppState;
use crate::world::InventoryError;
use crate::world::book::WorldCommitError;
use crate::world::document::OperationKey;

/// How long a phone is told to wait before it sends again an action the table could not save.
const STORE_RETRY_AFTER_S: u32 = 2;

/// `POST PLAY_SEAT_TRANSCRIBE`: a recording of the seat's player written down through the speech
/// service, with its limits and refusals, while the seat's own switch is on and the playground's
/// STT switch is on too (`Speech::transcribe`, the one gate of a paid transcription: nothing is
/// spent while the dev bar's switch is off). Each one is a `SEAT transcribed
/// seat= ms= chars=` line, so what talking by voice costs shows.
pub(super) async fn seat_transcribe(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    use crate::speech::{SpeechError, SpeechFeature};
    let seat = match SeatCaller::of(&state, &headers).await {
        Ok(caller) => caller.seat(),
        Err(error) => return answer_phone::<()>(&state, Err(error)),
    };
    if let Err(error) = check_seat_custody(&state, seat).await {
        return answer_phone::<()>(&state, Err(error));
    }
    if let Err(retry_after_s) = allow_seat_transcribe(Arc::as_ptr(&state) as usize, seat) {
        state.record_line(format!(
            "SEAT transcribe_refused seat={seat} error=rate_limited retry_after_s={retry_after_s}"
        ));
        return rate_limited_response(retry_after_s);
    }
    let speech = state.speech().cloned();
    let result = async {
        if !state.seats().talk().stt_on(seat) {
            return Err(SpeechError::Disabled {
                feature: SpeechFeature::Stt,
            });
        }
        let speech = speech.ok_or(SpeechError::Stopped)?;
        crate::speech::check_content_type(&headers)?;
        let pcm = Vec::from(body);
        run_tracked(
            state.owned_work(),
            async move { speech.transcribe(pcm, Vec::new()).await },
            SpeechError::Stopped,
        )
        .await
    }
    .await;
    match &result {
        Ok(heard) => state.record_line(format!(
            "SEAT transcribed seat={seat} ms={} chars={}",
            heard.audio_ms,
            heard.text.chars().count()
        )),
        Err(error) => state.record_line(format!(
            "SEAT transcribe_refused seat={seat} error={}",
            error.key()
        )),
    }
    reply(result)
}

/// The player's line, as written, for the seat's character (`SeatAction::Answer`, `Talk`): it
/// answers what the table asks the seat, or is talk of its own, and waits in the seat's inbox for
/// the runner. Anyone the Talk page lists may be spoken to: the people of the scene and the keepers
/// of the place, who stay there while the picture cuts to a close-up.
async fn say_line(
    state: &Arc<AppState>,
    caller: &SeatCaller,
    line: Line,
) -> Result<Option<u64>, SeatError> {
    say_line_with_travel_place(state, caller, line, None).await
}

async fn say_line_with_travel_place(
    state: &Arc<AppState>,
    caller: &SeatCaller,
    mut line: Line,
    travel_place_id: Option<String>,
) -> Result<Option<u64>, SeatError> {
    caller.character()?;
    if let Some(listener) = line.to.as_deref() {
        let Some(resolved) = crate::seat_pages::resolve_listener(state, listener).await else {
            return Err(SeatError::UnknownListener {
                to: listener.to_owned(),
            });
        };
        line.to = Some(resolved);
    }
    let (kind, carded, chars) = (
        line.kind,
        line.thing.is_some(),
        line.text.trim().chars().count(),
    );
    let ask = match travel_place_id {
        Some(place_id) => state.seats().say_travel(caller.seat(), line, place_id)?,
        None => state.seats().say(caller.seat(), line)?,
    };
    let hero_name = {
        state
            .seats()
            .open()
            .await
            .ok()
            .map(|mut open| seat_hero_name(open.books(), caller.seat()))
    };
    let acting_label = hero_name.map_or_else(
        || "Player is acting...".to_owned(),
        |name| format!("{name} is acting..."),
    );
    show_player_action_indicator(
        state,
        Some((acting_label, df_playground::overlay::Glyph::Spinner)),
    )
    .await;
    state.record_line(format!(
        "SEAT said seat={} kind={} ask={} card_thing={carded} chars={chars}",
        caller.seat(),
        match kind {
            SayKind::Answer => "answer",
            SayKind::Talk => "talk",
        },
        ask.map_or_else(|| "-".to_owned(), |ask| ask.to_string()),
    ));
    Ok(ask)
}

/// Resolves the `RoleplayEdit` for `show_player_action_indicator`: a live player turn/action
/// indicator always takes precedence, while clearing restores any in-flight scene-plate banner
/// (`"Painting the scene..."` / `"Updating the scene..."`, `ALPHA-066`) instead of wiping it.
pub(crate) fn roleplay_indicator_edit(
    indicator: Option<(String, df_playground::overlay::Glyph)>,
    active_plate: Option<&'static str>,
) -> df_playground::lobby::change::RoleplayEdit {
    match indicator {
        Some((title, glyph)) => df_playground::lobby::change::RoleplayEdit {
            title: Some(title),
            icon: Some(glyph),
            ..df_playground::lobby::change::RoleplayEdit::default()
        },
        None => match active_plate {
            Some(plate_banner) => df_playground::lobby::change::RoleplayEdit {
                title: Some(plate_banner.to_owned()),
                icon: Some(df_playground::overlay::Glyph::Spinner),
                ..df_playground::lobby::change::RoleplayEdit::default()
            },
            None => df_playground::lobby::change::RoleplayEdit {
                title_remove: true,
                ..df_playground::lobby::change::RoleplayEdit::default()
            },
        },
    }
}

/// Shows or clears the on-screen player action indicator on `/tv` (reusing the existing gold
/// `Roleplay` header banner). Showing a player turn or action cue always takes precedence so a
/// background `"Painting/Updating the scene..."` frame spinner never swallows whose turn it is;
/// clearing restores the active plate-render banner when a scene plate is still rendering
/// (`ALPHA-066`) and clears `roleplay.title` only when no plate render is in flight.
pub(crate) async fn show_player_action_indicator(
    state: &AppState,
    indicator: Option<(String, df_playground::overlay::Glyph)>,
) {
    let active_plate = indicator
        .is_none()
        .then(|| state.narrative().active_plate_indicator())
        .flatten();
    let roleplay = roleplay_indicator_edit(indicator, active_plate);
    let change = SceneChange::Screen {
        edit: df_playground::lobby::change::ScreenEdit::RoleplaySet { roleplay },
    };
    let _ = crate::playground::apply_scene_changes(state, vec![change]).await;
}

/// `POST PLAY_SEAT_ACTION`: everything a seated phone does at the table, one typed action
/// (`SeatAction`) answered with what it came to (`SeatOutcome`) or one refusal of the
/// `SeatActionError` family. Every action carries the phone's id for it (`said`) and is done once
/// (`once`): a repeat is answered as before, a copy sent while it is being done is `in_flight`, the
/// same id with another body is `said_changed`. One `SEAT action seat= action= repeat=` line; a
/// refusal is one `SEAT refused` line.
pub(super) async fn seat_action(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    bytes: Result<Bytes, BytesRejection>,
) -> Response {
    let caller = match SeatCaller::of(&state, &headers).await {
        // A key that left the table with a Leave is still told that Leave.
        Err(SeatError::UnknownKey) => {
            let result = left_again(&state, &headers, bytes).await;
            if let Err(error) = &result {
                state.record_line(format!("SEAT refused reason={}", error.key()));
            }
            return reply(result);
        }
        Err(error) => {
            let err = SeatActionError::from(error);
            state.record_line(format!("SEAT refused reason={}", err.key()));
            return reply::<SeatOutcome, SeatActionError>(Err(err));
        }
        Ok(caller) => caller,
    };
    let seat = caller.seat();
    if let Err(retry_after_s) = allow_seat_action(Arc::as_ptr(&state) as usize, seat) {
        state.record_line(format!(
            "SEAT action_refused seat={seat} error=rate_limited retry_after_s={retry_after_s}"
        ));
        return rate_limited_response(retry_after_s);
    }
    let result = async {
        let action: SeatAction = read_body(bytes).map_err(SeatError::from)?;
        let holder = caller.record.key.clone();
        let (doer, done) = (Arc::clone(&state), action.clone());
        let answer = once(&state, &holder, seat, action, async move {
            act(&doer, &caller, done).await
        })
        .await;
        // A withheld answer says nothing, and a Leave is its own key's to be told whoever holds
        // the seat now; any other answer goes only to the key that still holds the seat, after
        // every await that made it.
        let own = match &answer {
            Ok(SeatOutcome::Lobby {
                lobby: SeatIntentReply::Left,
            }) => true,
            Err(SeatActionError::Seat(error)) => error.is_withheld(),
            _ => false,
        };
        if !own {
            still_holds(&state, &holder, seat).await?;
        }
        answer
    }
    .await;
    if let Err(error) = &result {
        state.record_line(format!("SEAT refused reason={}", error.key()));
    }
    let unavailable = matches!(
        &result,
        Err(SeatActionError::Buy(refusal)) if refusal.error == PagesErrorKind::StoreUnavailable
    );
    let mut response = reply(result);
    if unavailable {
        // The change was not made; the phone may send the same action again after this long.
        response
            .headers_mut()
            .insert(RETRY_AFTER, HeaderValue::from(STORE_RETRY_AFTER_S));
    }
    response
}

/// The answer to a seat action from a key the book no longer seats: the repeat of the lobby Leave
/// it left the table with (`SeatTalk::left_receipt`), delivered as any answer to that seat is
/// (`delivered`), so a phone whose first answer was withheld or lost is still told its Leave was
/// done; anything else is `unknown_key`.
async fn left_again(
    state: &AppState,
    headers: &HeaderMap,
    bytes: Result<Bytes, BytesRejection>,
) -> Result<SeatOutcome, SeatActionError> {
    let key = KeyHash::from_headers(headers)?;
    let Ok(action) = read_body::<SeatAction>(bytes) else {
        return Err(SeatError::UnknownKey.into());
    };
    let Some((seat, before)) = state.seats().talk().left_receipt(&key, &action) else {
        return Err(SeatError::UnknownKey.into());
    };
    let outcome = delivered(state, seat, before.map_err(SeatActionError::from)).await?;
    state.record_line(format!(
        "SEAT action seat={seat} action={} repeat=yes",
        action.key()
    ));
    Ok(outcome)
}

/// A seat action being done: its id is free again when it ends, however it ends (done, refused,
/// or its task stopped).
struct Doing {
    state: Arc<AppState>,
    seat: u64,
    said: u64,
}

impl Drop for Doing {
    fn drop(&mut self) {
        self.state.seats().talk().finish(self.seat, self.said);
    }
}

/// Does `seat`'s `action`, sent by `holder`, once by its `said` id, by `work`: marked as being
/// done in the same step as the look for a repeat of the same key (`SeatTalk::begin`), then done
/// on a task the host tracks (`run_tracked`), so a request the player listener cut off at its
/// deadline still finishes, writes its lines and keeps its outcome for the phone's retry. One
/// `SEAT action seat= action= repeat=` line when done.
pub(super) async fn once<Work>(
    state: &Arc<AppState>,
    holder: &KeyHash,
    seat: u64,
    action: SeatAction,
    work: Work,
) -> Result<SeatOutcome, SeatActionError>
where
    Work: Future<Output = Result<SeatOutcome, SeatActionError>> + Send + 'static,
{
    let begun = state.seats().talk().begin(seat, holder, &action);
    if let Begun::Before(before) = begun {
        // A stored answer is a delivery like a new one: a seat held or revoked is not given it,
        // whether it is a success or a refusal.
        let outcome = delivered(state, seat, before.map_err(SeatActionError::from)).await?;
        state.record_line(format!(
            "SEAT action seat={seat} action={} repeat=yes",
            action.key()
        ));
        return Ok(outcome);
    }
    let doing = Doing {
        state: Arc::clone(state),
        seat,
        said: action.said(),
    };
    let (gating, holder) = (Arc::clone(state), holder.clone());
    run_tracked(
        state.owned_work(),
        async move {
            let done = work.await;
            if let Ok(outcome) = &done {
                doing.state.record_line(format!(
                    "SEAT action seat={seat} action={} repeat=no",
                    action.key()
                ));
                doing
                    .state
                    .seats()
                    .talk()
                    .remember(seat, &holder, action, outcome.clone());
            }
            drop(doing);
            // Kept first: the phone's retry after the hold is answered from what was done.
            delivered(&gating, seat, done).await
        },
        SeatActionError::Seat(SeatError::NotApplied),
    )
    .await
}

/// `result` as the seat is given it: a seat held or revoked is told the withheld answer in place
/// of a success (`delivery_gate`) and in place of a refusal, which can say what the table holds.
async fn delivered(
    state: &AppState,
    seat: u64,
    result: Result<SeatOutcome, SeatActionError>,
) -> Result<SeatOutcome, SeatActionError> {
    match &result {
        Ok(outcome) => delivery_gate(state, seat, outcome).await?,
        Err(_) => {
            if let Ok(engine) = state.engine() {
                table::withheld_gate(engine, seat, false).await?;
            }
        }
    }
    result
}

/// The delivery check every answer to a seat action passes, new or repeated: an answer for a seat
/// that is held or revoked is withheld (`AppliedWithheld` when the action did something, `Withheld`
/// for a decline). A host with no engine has no fence to check.
async fn delivery_gate(
    state: &AppState,
    seat: u64,
    outcome: &SeatOutcome,
) -> Result<(), SeatActionError> {
    let Ok(engine) = state.engine() else {
        return Ok(());
    };
    let applied = !matches!(
        outcome,
        SeatOutcome::Lobby {
            lobby: SeatIntentReply::Declined { .. }
        }
    );
    Ok(table::withheld_gate(engine, seat, applied).await?)
}

/// Does `action` for the seat of `caller`, by its kind. The caller was let in before awaits of
/// its own (presence): its key must still hold the seat now (`still_holds`), or a phone that left
/// would act on the seat's next holder.
pub(super) async fn act(
    state: &Arc<AppState>,
    caller: &SeatCaller,
    action: SeatAction,
) -> Result<SeatOutcome, SeatActionError> {
    let seat = caller.seat();
    still_holds(state, &caller.record.key, seat).await?;
    Ok(match action {
        SeatAction::Answer {
            ask,
            text,
            to,
            thing,
            ..
        } => {
            let line = Line {
                text,
                to,
                kind: SayKind::Answer,
                thing,
                ask,
            };
            SeatOutcome::Said {
                ask: say_line(state, caller, line).await?,
            }
        }
        SeatAction::Talk { text, to, .. } => {
            let line = Line {
                text,
                to,
                kind: SayKind::Talk,
                thing: None,
                ask: None,
            };
            SeatOutcome::Said {
                ask: say_line(state, caller, line).await?,
            }
        }
        SeatAction::Lobby { said, step } => SeatOutcome::Lobby {
            lobby: lobby_step(state, &caller.record.key, seat, said, step).await?,
        },
        SeatAction::Hero { hero, .. } => SeatOutcome::Hero {
            seat: choose_hero(state, &caller.record.key, hero).await?,
        },
        SeatAction::Voice { on, .. } => SeatOutcome::Voice {
            stt: set_voice(state, seat, on),
        },
        SeatAction::Host { choice, text, .. } => SeatOutcome::Hosted {
            choice: host_choice(state, seat, choice, text).await?,
        },
        SeatAction::Note { note, .. } => SeatOutcome::Noted {
            note: crate::seat_pages::keep_note(state, caller, note).await?,
        },
        SeatAction::Bag { said, bag } => SeatOutcome::Bag {
            bag: crate::seat_pages::bag_act(state, caller, said, bag).await?,
        },
        SeatAction::Roll { call, .. } => {
            crate::persona::check::answer_pending_roll(state, seat, &call)?;
            state.seats().talk().roll_called(seat, &call);
            SeatOutcome::Rolled { call }
        }
        SeatAction::ShowClue { clue, .. } => SeatOutcome::ClueShown {
            clue: show_clue(state, seat, clue).await?,
        },
        SeatAction::CloseClue { .. } => SeatOutcome::ClueClosed {
            clue: close_clue(state, seat).await?,
        },
        SeatAction::Buy {
            said,
            shop,
            item,
            qty,
        } => SeatOutcome::Bought {
            buy: buy(state, caller, said, &shop, &item, qty).await?,
        },
        SeatAction::Cast {
            spell,
            level,
            as_ritual,
            source,
            ..
        } => SeatOutcome::Cast {
            cast: cast(state, caller, (&spell, level, as_ritual), source.as_deref()).await?,
        },
        SeatAction::Travel { place_id, .. } => SeatOutcome::Traveled {
            place_id: travel_to_place(state, caller, &place_id).await?,
        },
    })
}

/// `SeatAction::Travel`: validates `place_id` against the server-side fog-of-war view of the
/// active [`crate::world::atlas::WorldAtlas`] and submits a structured travel line through
/// `say_line` so the Storyteller narrates the arrival and executes canonical `move_to_known`.
async fn travel_to_place(
    state: &Arc<AppState>,
    caller: &SeatCaller,
    place_id: &str,
) -> Result<String, SeatError> {
    caller.character()?;
    let atlas = state
        .narrative()
        .atlas_snapshot()
        .ok_or_else(|| SeatError::NotReady {
            action: "travel".to_owned(),
        })?;
    let view = atlas.project_for_player();
    let place = view
        .places
        .iter()
        .find(|place| place.id == place_id)
        .ok_or_else(|| SeatError::UnknownThing {
            thing: place_id.to_owned(),
        })?;
    if place.here || !place.reachable {
        return Err(SeatError::NotApplied);
    }
    let open_ask = state.seats().talk().ask_of(caller.seat()).map(|ask| ask.id);
    let via = crate::seat_pages::multi_hop_via_names(&view, &place.id);
    let travel_text = if via.is_empty() {
        format!("Travel to {}", place.name)
    } else {
        format!("Travel to {} (via {})", place.name, via.join(" → "))
    };
    let line = Line {
        text: travel_text,
        to: None,
        kind: if open_ask.is_some() {
            SayKind::Answer
        } else {
            SayKind::Talk
        },
        thing: None,
        ask: open_ask,
    };
    say_line_with_travel_place(state, caller, line, Some(place.id.clone())).await?;
    state.record_line(format!(
        "SEAT travel seat={} place_id={}",
        caller.seat(),
        place.id
    ));
    Ok(place.id.clone())
}

/// `SeatAction::Buy`: the seat's character buys `qty` of `item` from the shop `shop` (its keeper's
/// id) through the inventory's one purchase (`world::inventory::buy`, which moves coins and goods
/// together or nothing, and writes its `INVENTORY buy` line). The keeper must be one of the people
/// here the Shop page draws its shops from (`seat_pages::listener_ids`), else `not_here`; one who
/// keeps no shop is the inventory's `not_a_shop`. A repeat of the action (the same `said`) is
/// answered from the seat's memory and never buys twice.
async fn buy(
    state: &Arc<AppState>,
    caller: &SeatCaller,
    said: u64,
    shop: &str,
    item: &str,
    qty: u32,
) -> Result<BuyDone, SeatActionError> {
    let buyer = caller.character()?;
    // The seat's `said` names this purchase to the world: a repeat of it (the phone sends it again
    // after an answer was lost or a restart) is answered from the first purchase and moves
    // nothing twice.
    let seat = caller.seat();
    let operation = OperationKey::new(
        &format!("seat-{seat}-said-{said}"),
        "buy",
        &caller.record.key,
        &(shop, item, qty),
    )
    .map_err(|_| InventoryError::InvalidOperation)?
    .ordered_by_said(said);
    // What the world answered the first time is answered again, whoever is here now.
    if let Some(bought) = crate::world::recorded_buy(state, &operation)? {
        return Ok(buy_done(bought));
    }
    if !crate::seat_pages::listener_ids(state)
        .await
        .iter()
        .any(|here| here == shop)
    {
        return Err(SeatError::NotHere {
            shop: shop.to_owned(),
        }
        .into());
    }
    // The seat's claim is made now, before the awaits of the purchase, and checked again where
    // the purchase is committed: a hold, a revocation or a pause that lands in between refuses
    // it there, with nothing moved.
    let claim = match state.engine() {
        Ok(engine) => Some(engine.seat_claim(seat).await.map_err(SeatError::from)?),
        Err(_) => None,
    };
    let bought =
        match crate::world::inventory::buy(state, (claim, Some(operation)), buyer, shop, item, qty)
            .await
        {
            Ok(bought) => bought,
            Err(InventoryError::NotSaved {
                cause: WorldCommitError::Withheld,
            }) => {
                if let Ok(engine) = state.engine() {
                    table::withheld_gate(engine, seat, false).await?;
                }
                return Err(SeatError::NotApplied.into());
            }
            Err(error) => return Err(error.into()),
        };
    Ok(buy_done(bought))
}

/// What the phone is told of a purchase.
fn buy_done(bought: crate::world::inventory::Bought) -> BuyDone {
    BuyDone {
        item: bought.item,
        qty: bought.qty,
        price: crate::seat_pages::price_words(bought.price.copper()),
        weight: bought.weight.to_string(),
        capacity: bought.capacity.to_string(),
    }
}

/// `SeatAction::Cast`: the seat's hero casts `spell` at `level` from the grant of `source`
/// through the rules (`creation::cast_spell_from`, which spends the slot and writes its `RULES
/// cast` line), and the cast waits in the seat's inbox, with its casting time, ability and
/// restriction, for the runner, who hands it to the dungeon master. Refused with nothing spent
/// when no consumer applies a cast (`creation::require_cast_consumer`). One `SEAT cast seat= hero=
/// spell= level= ritual=` line.
async fn cast(
    state: &AppState,
    caller: &SeatCaller,
    (spell, level, as_ritual): (&str, u8, bool),
    source: Option<&str>,
) -> Result<CastDone, SeatActionError> {
    let seat = caller.seat();
    let hero = caller.record.hero.ok_or(SeatError::NoHeroToPlay)?;
    // Nothing is spent unless a consumer will apply the cast (`creation::require_cast_consumer`).
    crate::creation::require_cast_consumer(state.seats().cast_consumer_ready(seat))?;
    let outcome =
        crate::creation::cast_spell_from(state, hero, spell, level, as_ritual, source).await?;
    state.seats().cast(
        seat,
        CastNote {
            spell: outcome.spell.to_owned(),
            name: outcome.name.to_owned(),
            level: outcome.level,
            ritual: outcome.ritual,
            summary: outcome.summary.to_owned(),
            casting_time: outcome.casting_time.clone(),
            ability: outcome.ability.to_owned(),
            restriction: outcome.restriction.map(str::to_owned),
        },
    );
    state.record_line(format!(
        "SEAT cast seat={seat} hero={hero} spell={} level={} ritual={}",
        outcome.spell, outcome.level, outcome.ritual
    ));
    Ok(CastDone {
        spell: outcome.spell.to_owned(),
        name: outcome.name.to_owned(),
        level: outcome.level,
        ritual: outcome.ritual,
        slot_spent: outcome.slot_spent,
        slots_left: outcome.slots_left,
        summary: outcome.summary.to_owned(),
    })
}
