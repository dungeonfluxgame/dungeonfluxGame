//! Per-seat phone ask resolution, anti-self-reference filtering, and party ask posting.

use crate::seat::talk::Asking;
use crate::state::AppState;
use df_playground::limits::MAXIMUM_SUGGESTED_CHOICES;
use df_playground::seat::wire::{AskKind, SuggestedLine};

use super::facts::PartyHeroSnapshot;
use super::schema::{StorytellerTurn, TurnRollKind};

pub(in crate::narrative) fn asking_from_turn(
    turn: &StorytellerTurn,
    resolved_roll_summary: Option<&str>,
) -> Asking {
    let contextual: Vec<SuggestedLine> = turn
        .suggested_actions
        .iter()
        .filter(|card| !card.label.trim().is_empty() && !card.line.trim().is_empty())
        .take(MAXIMUM_SUGGESTED_CHOICES)
        .cloned()
        .collect();
    let cards = if contextual.is_empty() {
        let place = turn.location.trim();
        let place_phrase = if place.is_empty() { "the room" } else { place };
        if let Some(npc) = turn.scene_npcs.first() {
            let npc_name = npc.name.trim();
            let first_word = npc_name.split_whitespace().next().unwrap_or("them");
            vec![
                SuggestedLine {
                    label: format!("Call {first_word}'s bluff"),
                    line: format!(
                        "I step in close and press {npc_name} on what they are leaving unsaid."
                    ),
                    thing: None,
                },
                SuggestedLine {
                    label: "Work the room".to_owned(),
                    line: format!(
                        "I shift to a sharper vantage in {place_phrase}, testing a prop, latch, or exit everyone else is ignoring."
                    ),
                    thing: None,
                },
                SuggestedLine {
                    label: "Strike a deal".to_owned(),
                    line: format!(
                        "I drop the pleasantries and put a concrete offer, coin, or ultimatum on the table for {npc_name}."
                    ),
                    thing: None,
                },
            ]
        } else {
            vec![
                SuggestedLine {
                    label: "Test the scene".to_owned(),
                    line: format!(
                        "I put hands on the sharpest oddity in {place_phrase} to see what gives or who reacts."
                    ),
                    thing: None,
                },
                SuggestedLine {
                    label: "Hunt fresh tracks".to_owned(),
                    line: format!(
                        "I sweep {place_phrase} for fresh prints, hidden catches, or a trail someone tried to mask."
                    ),
                    thing: None,
                },
                SuggestedLine {
                    label: "Seize a vantage".to_owned(),
                    line: format!(
                        "I slip into cover overlooking {place_phrase} and pick my moment before anyone else takes control."
                    ),
                    thing: None,
                },
            ]
        }
    } else {
        contextual
    };
    let note = resolved_roll_summary.map(str::to_owned).or_else(|| {
        turn.roll_request.as_ref().map(|roll| {
            let target = if roll.kind == TurnRollKind::AttackRoll {
                "AC"
            } else {
                "DC"
            };
            format!(
                "Resolved roll: {} ({} {})",
                roll.label, target, roll.dc_or_ac
            )
        })
    });
    Asking {
        kind: AskKind::Line,
        prompt: turn.prompt_for_party.clone(),
        cards,
        note,
    }
}

/// Resolved per-seat `Act` prompts and cards for one turn (`ALPHA-111`).
#[derive(Debug, Clone)]
pub(in crate::narrative) struct ResolvedSeatAsks {
    pub(in crate::narrative) shared: Asking,
    pub(in crate::narrative) per_seat: Vec<(u64, Asking, bool)>,
}

impl ResolvedSeatAsks {
    pub(in crate::narrative) fn fallback_cards(&self) -> Vec<SuggestedLine> {
        self.shared.cards.clone()
    }
}

/// Pure structural identity check preventing a seat's 1st-person suggested action card from
/// naming that seat's own hero in 3rd-person (`ALPHA-111`, e.g. `"while Adolferu holds steady"` on
/// Adolferu's own card).
fn card_references_own_hero(line: &str, hero_name: &str) -> bool {
    let trimmed = hero_name.trim();
    if trimmed.is_empty() {
        return false;
    }
    let hero_tokens: Vec<&str> = trimmed
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .filter(|part| part.len() >= 3)
        .collect();
    if hero_tokens.is_empty() {
        return false;
    }
    let line_tokens: Vec<&str> = line
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .collect();
    // Exact full-name token sequence match, or exact first-name match for names >= 3 chars.
    if line_tokens.len() >= hero_tokens.len()
        && line_tokens.windows(hero_tokens.len()).any(|window| {
            window
                .iter()
                .zip(hero_tokens.iter())
                .all(|(a, b)| a.eq_ignore_ascii_case(b))
        })
    {
        return true;
    }
    let first = hero_tokens[0];
    line_tokens
        .iter()
        .any(|token| token.eq_ignore_ascii_case(first))
}

/// Resolves per-seat contextual `Act` prompts & up to 3 suggested action cards from
/// `turn.seat_asks`, enforcing self-reference hygiene and graceful fallback to role-neutral
/// `prompt_for_party` / `suggested_actions` for any omitted seat or dropped card (`ALPHA-111`).
pub(in crate::narrative) fn resolve_seat_asks(
    seat_ids: &[u64],
    party: &[PartyHeroSnapshot],
    turn: &StorytellerTurn,
    resolved_roll_summary: Option<&str>,
) -> ResolvedSeatAsks {
    let shared = asking_from_turn(turn, resolved_roll_summary);
    let mut per_seat = Vec::with_capacity(seat_ids.len());
    for &seat in seat_ids {
        let hero_name = party
            .iter()
            .find(|hero| hero.seat == seat)
            .map(|hero| hero.name.as_str())
            .unwrap_or("");
        let draft = turn.seat_asks.iter().find(|entry| entry.seat == seat);
        let Some(draft) = draft else {
            let clean_shared_cards: Vec<SuggestedLine> = shared
                .cards
                .iter()
                .filter(|card| !card_references_own_hero(&card.line, hero_name))
                .cloned()
                .collect();
            let mut fallback = shared.clone();
            if card_references_own_hero(fallback.prompt.trim(), hero_name) {
                fallback.prompt = "What do you do next?".to_owned();
            }
            if !clean_shared_cards.is_empty() {
                fallback.cards = clean_shared_cards;
            }
            per_seat.push((seat, fallback, false));
            continue;
        };

        let prompt = {
            let trimmed = draft.prompt.trim();
            if !trimmed.is_empty() && !card_references_own_hero(trimmed, hero_name) {
                trimmed.to_owned()
            } else if !shared.prompt.trim().is_empty()
                && !card_references_own_hero(shared.prompt.trim(), hero_name)
            {
                shared.prompt.clone()
            } else {
                "What do you do next?".to_owned()
            }
        };
        let mut cards: Vec<SuggestedLine> = draft
            .suggested_actions
            .iter()
            .filter(|card| {
                !card.label.trim().is_empty()
                    && !card.line.trim().is_empty()
                    && !card_references_own_hero(&card.line, hero_name)
            })
            .take(MAXIMUM_SUGGESTED_CHOICES)
            .cloned()
            .collect();
        let has_tailored = !draft.prompt.trim().is_empty() || !cards.is_empty();
        for fallback_card in &shared.cards {
            if cards.len() >= MAXIMUM_SUGGESTED_CHOICES {
                break;
            }
            if card_references_own_hero(&fallback_card.line, hero_name) {
                continue;
            }
            if cards
                .iter()
                .any(|existing| existing.label.eq_ignore_ascii_case(&fallback_card.label))
            {
                continue;
            }
            cards.push(fallback_card.clone());
        }
        if cards.is_empty() {
            cards = shared.cards.clone();
        }
        per_seat.push((
            seat,
            Asking {
                kind: AskKind::Line,
                prompt,
                cards,
                note: shared.note.clone(),
            },
            has_tailored,
        ));
    }
    ResolvedSeatAsks { shared, per_seat }
}

/// Posts resolved asks onto `SeatTalk`: uses individual `talk.ask(&[seat], ...)` calls when
/// tailored per-seat asks exist (`ALPHA-111`), or shared `talk.ask(seat_ids, ...)` otherwise.
/// Returns `(primary_ask_id, seat_ask_pairs)`.
pub(in crate::narrative) fn post_seat_asks(
    app: &AppState,
    seat_ids: &[u64],
    resolved: ResolvedSeatAsks,
) -> (u64, Vec<(u64, u64)>) {
    let tailored_count = resolved.per_seat.iter().filter(|(_, _, t)| *t).count();
    if tailored_count == 0 {
        let ask_id = app.seats().talk().ask(seat_ids, resolved.shared);
        let pairs = seat_ids.iter().map(|&seat| (seat, ask_id)).collect();
        return (ask_id, pairs);
    }

    let fallback_count = resolved.per_seat.len().saturating_sub(tailored_count);
    let per_seat_asks: Vec<(u64, Asking)> = resolved
        .per_seat
        .into_iter()
        .map(|(seat, asking, _)| (seat, asking))
        .collect();
    let seats_len = per_seat_asks.len();
    let pairs_seats: Vec<u64> = per_seat_asks.iter().map(|(seat, _)| *seat).collect();
    let ask_id = app.seats().talk().ask_party_per_seat(per_seat_asks);
    let pairs: Vec<(u64, u64)> = pairs_seats.into_iter().map(|seat| (seat, ask_id)).collect();
    app.record_line(format!(
        "NARRATIVE seat_asks_posted ask={ask_id} seats={seats_len} tailored={tailored_count} \
         fallback={fallback_count}"
    ));
    (ask_id, pairs)
}
