//! Phone control of heroes, the host's side (planning/battle-lua.md, "Handheld control"). The
//! scripts own the rule: `scripts/hand.lua` keeps the ECS resource `battle.hand`, makes a claimed
//! hero wait with its legal list, and checks a queued choice against it. The host writes claims,
//! releases and choices into that resource through the replay timeline, so each is recorded with
//! the tick it fed and a replay plays it again; then it reads the resource back for the phone.
//!
//! It never decides what is legal and never chooses for a hero: a refused choice leaves the hero
//! waiting, and nothing times out.
//!
//! A phone also rolls its hero's dice: when the rules draw for a phone-played hero, the battle
//! undoes that tick and publishes `draw_waiting` (`df_battle_script`); the phone's roll writes
//! `rolled[hero]` and the tick plays again with the same seeded faces. One roll lets every draw of
//! that hero in the tick through (an attack's roll and its damage together).
use std::time::Instant;

use df_battle_hand::wire::{HandError, OptionId};
use df_battle_script::{BattleError, BattleRuntime};
use serde_json::{Map, Value};

use crate::replay::{ReplayError, ResourceWrite, Timeline};

pub mod options;
pub mod routes;
pub mod seats;
pub mod view;

/// The ECS resource the scripts and the host share (`scripts/hand.lua`).
pub const HAND_RESOURCE: &str = "battle.hand";
/// The resources the host reads to know who is to act.
const TURN_RESOURCE: &str = "battle.turn";
const STATE_RESOURCE: &str = "battle.state";

fn record(line: String) {
    df_observe::record_audit_line("BATTLE", line);
}

/// `battle.hand` as it stands (an empty object before anyone claimed a hero).
#[derive(Clone, Debug, Default)]
pub struct HandState(Map<String, Value>);

/// The combatant waiting for its phone and what it was offered.
#[derive(Clone, Debug)]
pub struct Waiting<'a> {
    pub id: &'a str,
    pub stamp: u64,
    /// The rules' legal list as offered, in order (option index 1 is the first).
    pub offered: &'a [Value],
}

/// A draw waiting for its hero's phone (`battle.hand.draw_waiting`), not yet rolled.
#[derive(Clone, Debug)]
pub struct DrawWaiting<'a> {
    pub id: &'a str,
    /// The draw's kind as the rules name it (`attack`, `damage`, `save`).
    pub kind: &'a str,
    pub count: u64,
    pub sides: u64,
    pub stamp: u64,
}

/// The last choice the scripts refused.
#[derive(Clone, Debug)]
pub struct Refusal<'a> {
    pub id: &'a str,
    pub stamp: Option<u64>,
    /// `stale`, `unknown_option` or `changed` from the check, else the rules' own reason.
    pub reason: &'a str,
}

impl HandState {
    /// Reads `battle.hand`; a missing or malformed one is empty.
    pub fn of(value: Option<Value>) -> Self {
        match value {
            Some(Value::Object(map)) => Self(map),
            _ => Self::default(),
        }
    }

    /// Reads `runtime`'s `battle.hand`.
    pub fn read(runtime: &BattleRuntime) -> Result<Self, BattleError> {
        runtime.resource(HAND_RESOURCE).map(Self::of)
    }

    pub fn controls(&self, hero: &str) -> bool {
        self.0
            .get("controlled")
            .and_then(|controlled| controlled.get(hero))
            .and_then(Value::as_bool)
            == Some(true)
    }

    pub fn waiting(&self) -> Option<Waiting<'_>> {
        let waiting = self.0.get("waiting")?;
        Some(Waiting {
            id: waiting.get("id")?.as_str()?,
            stamp: waiting.get("stamp")?.as_u64()?,
            offered: waiting
                .get("offered")
                .and_then(Value::as_array)
                .map_or(&[], Vec::as_slice),
        })
    }

    pub fn draw_waiting(&self) -> Option<DrawWaiting<'_>> {
        let draw = self.0.get("draw_waiting")?;
        let id = draw.get("id")?.as_str()?;
        let rolled = self
            .0
            .get("rolled")
            .and_then(|rolled| rolled.get(id))
            .is_some_and(|stamp| !stamp.is_null());
        if rolled {
            return None;
        }
        Some(DrawWaiting {
            id,
            kind: draw.get("kind").and_then(Value::as_str).unwrap_or_default(),
            count: draw.get("count").and_then(Value::as_u64).unwrap_or(1),
            sides: draw.get("sides").and_then(Value::as_u64).unwrap_or(20),
            stamp: draw.get("stamp")?.as_u64()?,
        })
    }

    pub fn refusal(&self) -> Option<Refusal<'_>> {
        let refused = self.0.get("refused")?;
        Some(Refusal {
            id: refused.get("id")?.as_str()?,
            stamp: refused.get("stamp").and_then(Value::as_u64),
            reason: refused.get("reason")?.as_str()?,
        })
    }

    /// The write that keeps the heroes phones play in a battle started again, when there are any.
    pub fn claims(&self) -> Option<ResourceWrite> {
        let controlled = self.0.get("controlled")?.as_object()?;
        if controlled.is_empty() {
            return None;
        }
        let mut state = Map::new();
        state.insert("controlled".to_owned(), Value::Object(controlled.clone()));
        Some(resource_write(state))
    }

    /// The write that makes a phone play `hero` (`true`) or gives it back (`false`).
    fn with_control(&self, hero: &str, controlled: bool) -> ResourceWrite {
        let mut state = self.0.clone();
        edit_object(&mut state, "controlled", |entries| {
            if controlled {
                entries.insert(hero.to_owned(), Value::Bool(true));
            } else {
                entries.remove(hero);
            }
        });
        if !controlled {
            edit_object(&mut state, "queued", |entries| {
                entries.remove(hero);
            });
            // The table rolls for a hero given back: its draw no longer waits.
            if self.draw_waiting().is_some_and(|draw| draw.id == hero) {
                state.remove("draw_waiting");
            }
        }
        resource_write(state)
    }

    /// The write that rolls `hero`'s waiting draw `stamp`.
    fn with_rolled(&self, hero: &str, stamp: u64) -> ResourceWrite {
        let mut state = self.0.clone();
        edit_object(&mut state, "rolled", |entries| {
            entries.insert(hero.to_owned(), Value::from(stamp));
        });
        resource_write(state)
    }

    /// The write that queues `option` for `hero`.
    fn with_queued(&self, hero: &str, option: OptionId) -> ResourceWrite {
        let mut state = self.0.clone();
        let mut queued = Map::new();
        queued.insert("option".to_owned(), Value::from(option.index));
        queued.insert("stamp".to_owned(), Value::from(option.stamp));
        edit_object(&mut state, "queued", |entries| {
            entries.insert(hero.to_owned(), Value::Object(queued));
        });
        resource_write(state)
    }
}

/// Edits `map[key]` as an object; one that is missing or is not an object (a script's empty table
/// may be stored as an empty list) starts empty.
fn edit_object(
    map: &mut Map<String, Value>,
    key: &str,
    edit: impl FnOnce(&mut Map<String, Value>),
) {
    let mut entries = match map.remove(key) {
        Some(Value::Object(entries)) => entries,
        _ => Map::new(),
    };
    edit(&mut entries);
    map.insert(key.to_owned(), Value::Object(entries));
}

fn resource_write(state: Map<String, Value>) -> ResourceWrite {
    ResourceWrite {
        resource: HAND_RESOURCE.to_owned(),
        value: Value::Object(state),
    }
}

/// Whether the battle holds for a phone: a combatant waits for its player's choice or a draw for
/// its roll. Paced ticks and turn steps do not run then, so the recording gets no empty steps; only
/// the phone's choice or roll moves on.
pub fn holds(runtime: &BattleRuntime) -> Result<bool, BattleError> {
    let state = HandState::read(runtime)?;
    Ok(state.waiting().is_some() || state.draw_waiting().is_some())
}

/// The combatant to act now: the first reactor of a paused move, else the active one
/// (`scripts/turns.lua` picks it the same way).
pub fn actor(turn: Option<&Value>) -> Option<&str> {
    let turn = turn?;
    turn.get("pending")
        .and_then(|pending| pending.get("offers"))
        .and_then(Value::as_array)
        .and_then(|offers| offers.first())
        .and_then(|offer| offer.get("reactor"))
        .and_then(Value::as_str)
        .or_else(|| turn.get("active").and_then(Value::as_str))
}

fn has_ended(state: Option<&Value>) -> bool {
    state
        .and_then(|state| state.get("phase"))
        .and_then(Value::as_str)
        == Some("ended")
}

/// What a phone asks of the battle.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HandInput {
    Claim,
    Release,
    Act(OptionId),
    /// Rolls the waiting draw with this stamp.
    Roll(u64),
}

impl HandInput {
    pub fn key(self) -> &'static str {
        match self {
            Self::Claim => "claim",
            Self::Release => "release",
            Self::Act(_) => "act",
            Self::Roll(_) => "roll",
        }
    }
}

/// Plays `input` for `hero` on the live battle: the write and the tick it feeds are one recorded
/// step. Then, when the combatant to act is played by a phone and has not been offered its choices
/// yet, one more tick offers them, so the phone does not wait for the pace. On an ended battle a
/// claim or release is only kept for the next battle. `Ok(Err(_))` is a request turned down;
/// `Err(_)` a battle that could not answer.
pub fn play(
    runtime: &BattleRuntime,
    timeline: &mut Timeline,
    hero: &str,
    input: HandInput,
) -> Result<Result<(), HandError>, ReplayError> {
    if !timeline.is_live() {
        return Ok(Err(HandError::Reviewing));
    }
    let snapshot = runtime.snapshot()?;
    let over = has_ended(snapshot.state.as_ref());
    if over && matches!(input, HandInput::Act(_) | HandInput::Roll(_)) {
        return Ok(Err(HandError::BattleOver));
    }
    if !view::is_hero(&snapshot, hero) {
        return Ok(Err(HandError::UnknownHero));
    }
    let state = HandState::read(runtime)?;
    let write = match input {
        HandInput::Claim if state.controls(hero) => return Ok(Ok(())),
        HandInput::Release if !state.controls(hero) => return Ok(Ok(())),
        HandInput::Claim => state.with_control(hero, true),
        HandInput::Release => state.with_control(hero, false),
        HandInput::Act(_) | HandInput::Roll(_) if !state.controls(hero) => {
            return Ok(Err(HandError::NotClaimed));
        }
        HandInput::Act(_) if state.draw_waiting().is_some_and(|draw| draw.id == hero) => {
            return Ok(Err(HandError::RollFirst));
        }
        HandInput::Act(option) => {
            if state.waiting().is_none_or(|waiting| waiting.id != hero) {
                return Ok(Err(HandError::NotWaiting));
            }
            state.with_queued(hero, option)
        }
        HandInput::Roll(stamp) => match state.draw_waiting() {
            Some(draw) if draw.id == hero && draw.stamp == stamp => state.with_rolled(hero, stamp),
            Some(draw) if draw.id == hero => return Ok(Err(HandError::Stale)),
            _ => return Ok(Err(HandError::NothingToRoll)),
        },
    };
    if over {
        // An ended battle plays no more ticks, so nothing recorded reads the claim: it is kept for
        // the next battle, which a restart starts with the same claims.
        runtime.set_resource(&write.resource, write.value)?;
        return Ok(Ok(()));
    }
    timeline.play_input(runtime, vec![write])?;
    let after = HandState::read(runtime)?;
    let refused = match input {
        HandInput::Act(option) => after
            .refusal()
            .filter(|refusal| refusal.id == hero && refusal.stamp == Some(option.stamp))
            .map(|refusal| HandError::from_key(refusal.reason).unwrap_or(HandError::RulesRefused)),
        HandInput::Claim | HandInput::Release | HandInput::Roll(_) => None,
    };
    let turn = runtime.resource(TURN_RESOURCE)?;
    let ended = has_ended(runtime.resource(STATE_RESOURCE)?.as_ref());
    let unoffered = actor(turn.as_ref()).is_some_and(|actor| after.controls(actor))
        && after.waiting().is_none();
    if unoffered && !ended {
        timeline.play_input(runtime, Vec::new())?;
    }
    Ok(refused.map_or(Ok(()), Err))
}

/// When each offer was first seen, so the wait from offer to choice is logged.
#[derive(Debug, Default)]
pub struct OfferClock {
    seen: std::sync::Mutex<Option<(String, u64, Instant)>>,
}

impl OfferClock {
    /// Logs `state`'s offer once, when it is new: `BATTLE hand offer`.
    pub fn note(&self, level: &str, state: &HandState) {
        let Some(waiting) = state.waiting() else {
            return;
        };
        let mut seen = self
            .seen
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if seen
            .as_ref()
            .is_some_and(|(id, stamp, _)| id == waiting.id && *stamp == waiting.stamp)
        {
            return;
        }
        record(format!(
            "BATTLE hand offer level={level} hero={} stamp={} options={}",
            waiting.id,
            waiting.stamp,
            waiting.offered.len()
        ));
        *seen = Some((waiting.id.to_owned(), waiting.stamp, Instant::now()));
    }

    /// Milliseconds since `hero`'s offer `stamp` was first seen, when it was.
    pub fn waited_ms(&self, hero: &str, stamp: u64) -> Option<u128> {
        let seen = self
            .seen
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        seen.as_ref()
            .filter(|(id, seen_stamp, _)| id == hero && *seen_stamp == stamp)
            .map(|(_, _, at)| at.elapsed().as_millis())
    }
}
