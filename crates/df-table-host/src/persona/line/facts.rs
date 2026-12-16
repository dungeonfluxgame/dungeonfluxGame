//! Stable context, per-line live facts, speaker lists, and trade/change fact builders.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use df_content::persona::{BriefScope, EmotionalTrigger, Persona, PersonaBrief, PersonaState};

use crate::persona::generate::{PUBLIC_NOTE, ShownScene};
use crate::persona::handles::Handles;
use crate::persona::line_judges::Trade;
use crate::state::AppState;
use crate::world::InventoryItem;
use crate::world::inventory::{settle_change_cp, settle_refusal, terms_facts};

use super::prompts::Occasion;

/// The voice of a line as layers, weakest first: the packs the character belongs to, their own
/// voice, then the stance of the behavior they start in.
fn voice_layers(own: &Persona, packs: Vec<Value>) -> Vec<Value> {
    let mut layers: Vec<Value> = packs
        .into_iter()
        .map(|pack| json!({ "layer": "pack", "pack": pack }))
        .collect();
    layers.push(json!({
        "layer": "persona",
        "speech_style": own.speech_style(),
        "voice": own.voice(),
    }));
    let stance = own.private_default_behavior().and_then(|id| {
        own.private_behaviors()
            .iter()
            .find(|behavior| behavior.id == id && !behavior.speech_style.trim().is_empty())
    });
    if let Some(stance) = stance {
        layers.push(json!({
            "layer": "stance",
            "behavior": stance.id,
            "speech_style": stance.speech_style,
        }));
    }
    layers
}

/// The characters present besides `speaker`: the cast, and the asker when it is not in the cast.
pub(super) fn present_speakers(
    scene: &ShownScene,
    speaker: &str,
    asked_by: Option<&str>,
) -> Vec<String> {
    let mut present = scene.names();
    present.retain(|name| name != speaker);
    if let Some(asker) = asked_by.filter(|asker| *asker != speaker)
        && !present.iter().any(|name| name == asker)
    {
        present.push(asker.to_owned());
    }
    present
}

/// The state as a prompt carries it: the emotions above zero, the mood, the attention and the
/// standings.
pub(in crate::persona) fn state_facts(state: &PersonaState) -> Value {
    let felt: Vec<_> = state
        .emotions
        .iter()
        .filter(|level| level.level > 0)
        .collect();
    json!({
        "emotions": felt,
        "mood": state.mood,
        "attention": state.attention,
        "relationships": state.relationships,
    })
}

/// The part of a line's facts that does not change from line to line, for a prefix cache. The
/// shown scene's fixture words are never given: they are an author note that may name people
/// ("Mara Vell at her fruit stall", run 59; a title like "Garrick's Goods"); where the character is
/// comes from the world facts, with every keeper shown as the character knows them.
pub(super) fn stable_facts(
    own: &Persona,
    (appraisal_guide, conduct): (&[String], &[String]),
    world: crate::world::WorldContext,
    listeners: Vec<PersonaBrief>,
    handles: &Handles,
) -> Value {
    json!({
        "character": own.brief(BriefScope::Own),
        "voice_layers": voice_layers(own, world.voice_packs),
        "world": handles.world_facts(world.facts),
        "public_note": PUBLIC_NOTE,
        "appraisal_guide": appraisal_guide,
        "conduct": conduct,
        "others": listeners,
    })
}

/// What changes with every line: how the character feels, the talk so far and what is asked, with
/// everyone whose name the character does not know under their handle (`handles`).
pub(super) fn live_facts(
    occasion: &Occasion<'_>,
    (state, handles, inventory): (&PersonaState, &Handles, &[InventoryItem]),
    state_triggered: &[&EmotionalTrigger],
    (present, revealable): (&[String], &[String]),
    retry_reason: Option<&str>,
) -> Value {
    // The caller chooses how much of the talk to send; it is given whole.
    let recent: Vec<String> = occasion
        .recent
        .iter()
        .map(|line| handles.recent_line(line))
        .collect();
    let triggered: Vec<Value> = state_triggered
        .iter()
        .map(|trigger| json!({ "id": trigger.id, "behavior": trigger.behavior }))
        .collect();
    json!({
        "state": state_facts(&handles.state(state)),
        "state_triggered": triggered,
        "inventory": inventory,
        "present": present,
        "recent": recent,
        "asked_by": occasion.asked_by.map(|asker| handles.shown(asker)),
        "intent": occasion.intent,
        "strike": occasion.strike,
        "revealable": revealable,
        "situation": occasion.situation,
        "question": occasion.question,
        "guidance": occasion.guidance,
        "not_established": occasion.not_established,
        "retry_reason": retry_reason,
    })
}

/// What a line of `character` (who holds `inventory`) may trade, as the character sees it: the
/// holdings of each other present who holds anything, by the name the character knows them by,
/// the terms open and just settled with each, and the character's own prices in their coin. A line
/// said to someone present (`asked_by`) deals with them, fixed here: only their holdings are shown
/// and the judge never chooses another counterpart. None when nobody present holds anything.
pub(super) fn trade_of(
    app: &AppState,
    (character, inventory): (&str, &[InventoryItem]),
    present_ids: &[String],
    asked_by: Option<&str>,
    handles: &Handles,
) -> Option<Trade> {
    let addressee = asked_by.filter(|id| present_ids.iter().any(|present| present == id));
    let others: BTreeMap<String, Vec<InventoryItem>> = present_ids
        .iter()
        .filter(|id| addressee.is_none_or(|addressee| addressee == id.as_str()))
        .filter_map(|id| {
            let held = crate::world::inventory_of(app, id);
            (!held.is_empty()).then(|| (handles.shown(id), held))
        })
        .collect();
    if others.is_empty() {
        return None;
    }
    let other_side = |proposer: &str, other: &str| -> String {
        if proposer == character {
            other
        } else {
            proposer
        }
        .to_owned()
    };
    // The terms just settled with each other present: a closing pleasantry makes no new deal.
    let settled_deals = app
        .deals()
        .settled_of(character)
        .into_iter()
        .filter_map(|settled| {
            let with = other_side(&settled.proposer, &settled.other);
            present_ids.contains(&with).then(|| {
                let (gives, gets) = settled.terms_of(character);
                json!({
                    "with": handles.shown(&with),
                    "gave": terms_facts(app, character, gives),
                    "got": terms_facts(app, &with, gets),
                })
            })
        })
        .collect();
    let open_deals = app
        .deals()
        .of(character)
        .into_iter()
        .filter_map(|open| {
            let with = other_side(&open.proposer, &open.other);
            present_ids.contains(&with).then(|| {
                let (gives, gets) = open.terms_of(character);
                let refused = settle_refusal(app, &open);
                json!({
                    "with": handles.shown(&with),
                    "put_by": if open.proposer == character { "you" } else { "them" },
                    "gives": terms_facts(app, character, gives),
                    "gets": terms_facts(app, &with, gets),
                    "settles": refused.is_none(),
                    "refused": refused,
                    "change_cp": settle_change_cp(app, &open),
                })
            })
        })
        .collect();
    Some(Trade {
        others,
        addressee: addressee.map(str::to_owned),
        open_deals,
        settled_deals,
        prices: crate::world::prices_in_coin(inventory),
    })
}

/// The change, in copper, the one open deal of `character` with someone present would give back if
/// it settled now (`settle_change_cp`); none when no deal or several are open, or no change is due.
pub(super) fn due_change(app: &AppState, character: &str, present_ids: &[String]) -> Option<u64> {
    let mut open = app.deals().of(character).into_iter().filter(|open| {
        let other = if open.proposer == character {
            &open.other
        } else {
            &open.proposer
        };
        present_ids.contains(other)
    });
    let deal = open.next()?;
    if open.next().is_some() {
        return None;
    }
    settle_change_cp(app, &deal).filter(|cp| *cp > 0)
}
