//! The dice tray's rolls (`df_battlefield::dice_roll::RollView`): the newest rolls of the battle
//! feed (attack rolls, damage, saving throws, ability checks, death saves and the opening's
//! initiative), each explained in words from the rules' event payload and thrown with physics
//! through a `df_battle_dice::DiceTumble` so the dice come to rest on the faces the rules rolled.
//! Throwing never changes a value: the seeded rules dice decided them (planning/battle-lua.md).
//!
//! A throw's seed comes from its event (its sequence number, name and faces), so a replay of the
//! same battle throws the same dice. Throws are remembered by seed: the page reads the view
//! again every tick.
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use df_battle_dice::wire::DiceThrowView;
use df_battle_dice::{DiceTumble, DieRoll, MAXIMUM_DICE, dice_for, throw_dice};
use df_battle_script::FeedEvent;
use df_battlefield::dice_moment::moment_ms;
use df_battlefield::dice_roll::{
    ChipTone, HealthChange, NaturalRoll, RollChip, RollKind, RollMode, RollNeed, RollOutcome,
    RollView, RolledDie,
};
use serde_json::Value;

use crate::feed::title_words;

/// The newest feed events searched for rolls.
const ROLL_WINDOW_EVENTS: usize = 48;
/// Rolls the page is sent: the newest, more than one tick of a busy turn makes.
pub const MOST_ROLLS: usize = 8;
/// Throws remembered; all are forgotten when this many are held.
const MOST_REMEMBERED_THROWS: usize = 96;

fn record(line: String) {
    df_observe::record_audit_line("BATTLE", line);
}

/// Throws the rolls' dice and remembers the throws.
pub struct DiceThrows {
    tumbler: Arc<dyn DiceTumble>,
    /// Each throw by its seed; `None` for a roll whose dice could not be thrown.
    thrown: Mutex<HashMap<u64, Option<DiceThrowView>>>,
}

impl DiceThrows {
    pub fn new(tumbler: Arc<dyn DiceTumble>) -> Self {
        Self {
            tumbler,
            thrown: Mutex::new(HashMap::new()),
        }
    }

    /// The newest rolls of `feed` (at most [`MOST_ROLLS`]), explained with `name_of` (combatant
    /// id to its shown name) and `health_of` (a combatant's Hit Point maximum), with their dice
    /// thrown. Blocks for the physics of rolls not thrown before.
    pub fn rolls(
        &self,
        feed: &[FeedEvent],
        name_of: &dyn Fn(&str) -> String,
        maximum_of: &dyn Fn(&str) -> Option<i64>,
    ) -> Vec<RollView> {
        let window = &feed[feed.len().saturating_sub(ROLL_WINDOW_EVENTS)..];
        let mut rolls = explained_rolls(window, name_of, maximum_of);
        let first = rolls.len().saturating_sub(MOST_ROLLS);
        rolls.drain(..first);
        for roll in &mut rolls {
            self.throw(roll);
        }
        rolls
    }

    fn throw(&self, roll: &mut RollView) {
        let mut physical: Vec<DieRoll> = Vec::new();
        for die in &mut roll.dice {
            let Some(dice) = dice_for(die.sides, die.value) else {
                continue;
            };
            if physical.len() + dice.len() > MAXIMUM_DICE {
                continue;
            }
            die.tracks = (physical.len()..physical.len() + dice.len()).collect();
            physical.extend(dice);
        }
        if physical.is_empty() {
            roll.moment_ms = moment_ms(roll.kind, 0);
            return;
        }
        let seed = seed_of(roll, &physical);
        let remembered = self
            .thrown
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&seed)
            .cloned();
        let thrown = remembered.unwrap_or_else(|| {
            let started = Instant::now();
            let thrown = match throw_dice(self.tumbler.as_ref(), seed, &physical) {
                Ok(thrown) => {
                    record(format!(
                        "BATTLE dice thrown seq={} kind={} dice={} settle_ms={} took_us={}",
                        roll.seq,
                        roll.kind.key(),
                        physical.len(),
                        thrown.settle_ms,
                        started.elapsed().as_micros(),
                    ));
                    Some(thrown)
                }
                Err(error) => {
                    record(format!(
                        "BATTLE dice throw_failed seq={} kind={} error={:?}",
                        roll.seq,
                        roll.kind.key(),
                        error.to_string(),
                    ));
                    None
                }
            };
            let mut remembered = self
                .thrown
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if remembered.len() >= MOST_REMEMBERED_THROWS {
                remembered.clear();
            }
            remembered.insert(seed, thrown.clone());
            thrown
        });
        if thrown.is_none() {
            for die in &mut roll.dice {
                die.tracks.clear();
            }
        }
        roll.settle_ms = thrown.as_ref().map_or(0, |thrown| thrown.settle_ms);
        roll.moment_ms = moment_ms(roll.kind, roll.settle_ms);
        roll.throw = thrown;
    }
}

/// What [`DiceHold::poll`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DicePoll {
    /// No dice moment is playing; the paced ticks go on.
    Free,
    /// The dice moments of the last tick's rolls are still playing.
    Held,
    /// The hold ended with this poll.
    Resumed,
}

/// The paced ticks' wait for the TV's dice moments: the page plays a tick's rolls one after
/// another, each for its `moment_ms`, so the next paced tick waits for their sum, and the header,
/// rail and health never show an outcome before its die lands. The opening's initiative rolls are
/// not counted: the opening already holds them (`crate::intro`).
#[derive(Debug, Default)]
pub struct DiceHold {
    until: Option<Instant>,
    /// The newest roll already counted.
    seen_seq: u64,
}

impl DiceHold {
    /// Holds for the dice moments of the rolls in `rolls` (oldest first) not counted before,
    /// from `now`; returns how many rolls and how many milliseconds it counted.
    pub fn note(&mut self, rolls: &[RollView], now: Instant) -> Option<(usize, u32)> {
        let newest = rolls.iter().map(|roll| roll.seq).max()?;
        if newest < self.seen_seq {
            // The battle began again: its sequence numbers start over.
            self.seen_seq = 0;
        }
        let seen = self.seen_seq;
        self.seen_seq = newest;
        let (count, ms) = rolls
            .iter()
            .filter(|roll| roll.seq > seen && roll.kind != RollKind::Initiative)
            .fold((0, 0u32), |(count, ms), roll| {
                (count + 1, ms.saturating_add(roll.moment_ms))
            });
        if ms == 0 {
            return None;
        }
        let from = self.until.filter(|until| *until > now).unwrap_or(now);
        self.until = Some(from + Duration::from_millis(u64::from(ms)));
        Some((count, ms))
    }

    /// Whether the dice moments still play at `now`; the poll that finds them over says so once.
    pub fn poll(&mut self, now: Instant) -> DicePoll {
        match self.until {
            None => DicePoll::Free,
            Some(until) if until > now => DicePoll::Held,
            Some(_) => {
                self.until = None;
                DicePoll::Resumed
            }
        }
    }

    /// Forgets the hold and the rolls counted (the battle began again or was moved).
    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

/// The throw's seed: FNV-1a over its event's sequence number, kind and dice.
fn seed_of(roll: &RollView, dice: &[DieRoll]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut add = |bytes: &[u8]| {
        for byte in bytes {
            hash = (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    add(&roll.seq.to_le_bytes());
    add(roll.kind.key().as_bytes());
    for die in dice {
        add(die.kind.key().as_bytes());
        add(&[die.value]);
    }
    hash
}

/// The rolls of `events`, oldest first, explained but not thrown. Consecutive initiative events
/// are one throw (of at most [`MAXIMUM_DICE`] dice).
pub fn explained_rolls(
    events: &[FeedEvent],
    name_of: &dyn Fn(&str) -> String,
    maximum_of: &dyn Fn(&str) -> Option<i64>,
) -> Vec<RollView> {
    let mut rolls: Vec<RollView> = Vec::new();
    let mut previous_initiative = false;
    for event in events {
        let reader = Reader {
            payload: &event.payload,
            name_of,
        };
        let is_initiative = event.name == "initiative";
        let roll = match event.name.as_str() {
            "attack_roll" => Some(attack(event.seq, &reader)),
            "damage" => damage(event.seq, &reader, maximum_of),
            "saving_throw" => Some(saving_throw(event.seq, &reader)),
            "ability_check" => Some(ability_check(event.seq, &reader)),
            "death_save" => Some(death_save(event.seq, &reader)),
            "initiative" => {
                let joins = previous_initiative
                    && rolls.last().is_some_and(|last| {
                        last.kind == RollKind::Initiative && last.dice.len() < MAXIMUM_DICE
                    });
                if joins && let Some(last) = rolls.last_mut() {
                    last.dice.extend(initiative_dice(&reader));
                    None
                } else {
                    Some(initiative(event.seq, &reader))
                }
            }
            _ => None,
        };
        previous_initiative = is_initiative;
        rolls.extend(roll);
    }
    rolls
}

/// Reads one event's payload.
struct Reader<'a> {
    payload: &'a Value,
    name_of: &'a dyn Fn(&str) -> String,
}

impl Reader<'_> {
    fn text(&self, key: &str) -> Option<String> {
        self.payload
            .get(key)
            .and_then(Value::as_str)
            .map(str::to_owned)
    }

    fn number(&self, key: &str) -> Option<i64> {
        self.payload.get(key).and_then(Value::as_i64)
    }

    fn flag(&self, key: &str) -> bool {
        self.payload
            .get(key)
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    /// The shown name of the combatant field `key` names.
    fn who(&self, key: &str) -> Option<String> {
        self.text(key).map(|id| (self.name_of)(&id))
    }

    fn faces(&self, key: &str) -> Vec<u32> {
        self.payload
            .get(key)
            .and_then(Value::as_array)
            .map(|faces| {
                faces
                    .iter()
                    .filter_map(Value::as_u64)
                    .filter_map(|face| u32::try_from(face).ok())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The reasons listed in `key` (rules ids such as `unseen_target`), as words.
    fn reasons(&self, key: &str) -> Vec<String> {
        self.payload
            .get(key)
            .and_then(Value::as_array)
            .map(|reasons| {
                reasons
                    .iter()
                    .filter_map(Value::as_str)
                    .map(title_words)
                    .collect()
            })
            .unwrap_or_default()
    }

    fn mode(&self, key: &str) -> RollMode {
        match self.text(key).as_deref() {
            Some("advantage") => RollMode::Advantage,
            Some("disadvantage") => RollMode::Disadvantage,
            _ => RollMode::Normal,
        }
    }

    /// The d20s of a d20 test: each face, the kept one marked (the first that equals `kept`).
    fn d20s(&self) -> Vec<RolledDie> {
        let kept = self
            .number("kept")
            .and_then(|kept| u32::try_from(kept).ok());
        let mut kept_marked = false;
        self.faces("faces")
            .into_iter()
            .map(|face| {
                let is_kept = !kept_marked && Some(face) == kept;
                kept_marked |= is_kept;
                die(20, face, is_kept)
            })
            .collect()
    }

    fn natural(&self) -> Option<NaturalRoll> {
        match self.number("kept") {
            Some(20) => Some(NaturalRoll::Twenty),
            Some(1) => Some(NaturalRoll::One),
            _ => None,
        }
    }

    /// The Advantage and Disadvantage reasons as notes.
    fn mode_chips(&self) -> Vec<RollChip> {
        let mut chips: Vec<RollChip> = self
            .reasons("advantage")
            .into_iter()
            .map(|reason| note(format!("Advantage: {reason}")))
            .collect();
        chips.extend(
            self.reasons("disadvantage")
                .into_iter()
                .map(|reason| note(format!("Disadvantage: {reason}"))),
        );
        chips
    }

    /// The dice added to or taken from a d20 test: Bless, Bane, a d20 penalty, exhaustion.
    fn d20_extras(&self) -> Vec<RollChip> {
        let mut chips = Vec::new();
        if let Some(bless) = self.number("bless").filter(|bless| *bless > 0) {
            chips.push(bonus(format!("Bless +{bless}"), bless));
        }
        for (key, words) in [
            ("bane", "Bane"),
            ("d20_penalty", "Penalty die"),
            ("exhaustion_penalty", "Exhaustion"),
        ] {
            if let Some(penalty) = self.number(key).filter(|penalty| *penalty > 0) {
                chips.push(RollChip {
                    text: format!("{words} -{penalty}"),
                    tone: ChipTone::Penalty,
                    amount: Some(-penalty),
                });
            }
        }
        chips
    }
}

fn die(sides: u32, value: u32, kept: bool) -> RolledDie {
    RolledDie {
        sides,
        value,
        kept,
        roller: None,
        bonus: None,
        total: None,
        tracks: Vec::new(),
    }
}

fn note(text: String) -> RollChip {
    RollChip {
        text,
        tone: ChipTone::Note,
        amount: None,
    }
}

fn bonus(text: String, amount: i64) -> RollChip {
    RollChip {
        text,
        tone: if amount < 0 {
            ChipTone::Penalty
        } else {
            ChipTone::Bonus
        },
        amount: Some(amount),
    }
}

/// `amount` with its sign, then `words`: "+5 Shortbow", "-1 Strength".
fn signed_chip(amount: i64, words: &str) -> RollChip {
    bonus(format!("{amount:+} {words}"), amount)
}

/// An ability's name from the rules' key (`dex`).
fn ability_name(key: &str) -> String {
    match key {
        "str" => "Strength".to_owned(),
        "dex" => "Dexterity".to_owned(),
        "con" => "Constitution".to_owned(),
        "int" => "Intelligence".to_owned(),
        "wis" => "Wisdom".to_owned(),
        "cha" => "Charisma".to_owned(),
        other => title_words(other),
    }
}

fn roll(seq: u64, kind: RollKind, headline: String) -> RollView {
    RollView {
        seq,
        kind,
        roller: None,
        target: None,
        headline,
        detail: None,
        need: None,
        mode: RollMode::Normal,
        dice: Vec::new(),
        chips: Vec::new(),
        total: 0,
        natural: None,
        outcome: None,
        margin: None,
        health: None,
        throw: None,
        settle_ms: 0,
        moment_ms: 0,
    }
}

fn attack(seq: u64, reader: &Reader<'_>) -> RollView {
    let attacker = reader.who("attacker").unwrap_or_default();
    let target = reader.who("target").unwrap_or_default();
    let weapon = reader.text("name");
    let armour_class = reader.number("ac").unwrap_or(0);
    let total = reader.number("total").unwrap_or(0);
    let mut chips = Vec::new();
    if let Some(to_hit) = reader.number("bonus") {
        chips.push(signed_chip(to_hit, weapon.as_deref().unwrap_or("to hit")));
    }
    if let Some(features) = reader.number("bonus_features").filter(|bonus| *bonus != 0) {
        chips.push(signed_chip(features, "features"));
    }
    chips.extend(reader.d20_extras());
    chips.extend(reader.mode_chips());
    match reader.text("cover").as_deref() {
        Some("half") => chips.push(note(format!("Half cover: +2 AC for {target}"))),
        Some("three_quarters") => {
            chips.push(note(format!("Three-quarters cover: +5 AC for {target}")));
        }
        _ => {}
    }
    if reader.flag("shield") {
        chips.push(note(format!("{target} casts Shield: +5 AC")));
    }
    let hit = reader.flag("hit");
    RollView {
        roller: reader.text("attacker"),
        target: reader.text("target"),
        detail: weapon.map(|weapon| format!("with {weapon}")),
        need: Some(RollNeed {
            number: armour_class,
            reaching: "to hit".to_owned(),
            from: format!("{target}'s AC"),
        }),
        mode: reader.mode("roll_mode"),
        dice: reader.d20s(),
        chips,
        total,
        natural: reader.natural(),
        outcome: Some(match (hit, reader.flag("critical")) {
            (true, true) => RollOutcome::CriticalHit,
            (true, false) => RollOutcome::Hit,
            _ => RollOutcome::Miss,
        }),
        margin: Some(total - armour_class),
        ..roll(
            seq,
            RollKind::Attack,
            format!("{attacker} attacks {target}"),
        )
    }
}

fn damage(
    seq: u64,
    reader: &Reader<'_>,
    maximum_of: &dyn Fn(&str) -> Option<i64>,
) -> Option<RollView> {
    let parts = reader.payload.get("parts").and_then(Value::as_array)?;
    let mut dice = Vec::new();
    let mut chips = Vec::new();
    let mut types = Vec::new();
    for part in parts {
        let sides = part
            .get("dice")
            .and_then(Value::as_str)
            .and_then(|dice| dice.split_once('d'))
            .and_then(|(_, sides)| sides.parse::<u32>().ok());
        let faces = part.get("faces").and_then(Value::as_array);
        if let (Some(sides), Some(faces)) = (sides, faces) {
            dice.extend(
                faces
                    .iter()
                    .filter_map(Value::as_u64)
                    .filter_map(|face| u32::try_from(face).ok())
                    .map(|face| die(sides, face, true)),
            );
        }
        let kind = part.get("type").and_then(Value::as_str).unwrap_or("");
        if !kind.is_empty() && !types.contains(&kind) {
            types.push(kind);
        }
        if let Some(added) = part
            .get("bonus")
            .and_then(Value::as_i64)
            .filter(|added| *added != 0)
        {
            chips.push(signed_chip(added, kind));
        }
        if let Some(defense) = part.get("defense").and_then(Value::as_str) {
            let taken = part.get("taken").and_then(Value::as_i64).unwrap_or(0);
            chips.push(note(format!(
                "{} {kind}: takes {taken}",
                title_words(defense)
            )));
        }
    }
    if dice.is_empty() {
        return None;
    }
    if reader.flag("critical") {
        chips.insert(0, note("Critical hit: damage dice doubled".to_owned()));
    }
    let target_id = reader.text("target");
    let target = reader.who("target").unwrap_or_default();
    let headline = match reader.who("source") {
        Some(source) => format!("{source} deals damage to {target}"),
        None => format!("{target} takes damage"),
    };
    let health = match (reader.number("hp_before"), reader.number("hp_after")) {
        (Some(before), Some(after)) => Some(HealthChange {
            name: target.clone(),
            before,
            after,
            maximum: reader
                .number("max")
                .or_else(|| target_id.as_deref().and_then(maximum_of))
                .unwrap_or(before.max(1)),
        }),
        _ => None,
    };
    Some(RollView {
        roller: reader.text("source"),
        target: target_id,
        detail: (!types.is_empty())
            .then(|| format!("{} damage", title_words(&types.join("_and_")))),
        dice,
        chips,
        total: reader.number("total").unwrap_or(0),
        health,
        ..roll(seq, RollKind::Damage, headline)
    })
}

fn saving_throw(seq: u64, reader: &Reader<'_>) -> RollView {
    let who = reader.who("who").unwrap_or_default();
    let ability = ability_name(&reader.text("ability").unwrap_or_default());
    let difficulty = reader.number("dc").unwrap_or(0);
    let total = reader.number("total").unwrap_or(0);
    let against = reader
        .text("spell")
        .or_else(|| reader.text("reason"))
        .map(|against| title_words(&against));
    let source = reader.who("source");
    let from = match (&source, &against) {
        (Some(source), Some(against)) => format!("{source}'s {against} DC"),
        (None, Some(against)) => format!("{against} DC"),
        (Some(source), None) => format!("{source}'s DC"),
        (None, None) => "the DC".to_owned(),
    };
    let mut chips = Vec::new();
    if let Some(save) = reader.number("bonus") {
        chips.push(signed_chip(save, &format!("{ability} save")));
    }
    if let Some(cover) = reader.number("cover_bonus").filter(|cover| *cover != 0) {
        chips.push(signed_chip(cover, "cover"));
    }
    chips.extend(reader.d20_extras());
    chips.extend(reader.mode_chips());
    if reader.flag("auto_fail") {
        chips.push(note("Fails automatically".to_owned()));
    }
    if let Some(changed) = reader.text("changed_by") {
        chips.push(note(format!("Changed by {}", title_words(&changed))));
    }
    RollView {
        roller: reader.text("who"),
        target: None,
        detail: against.map(|against| format!("{ability} save against {against}")),
        need: Some(RollNeed {
            number: difficulty,
            reaching: "to save".to_owned(),
            from,
        }),
        mode: reader.mode("mode"),
        dice: reader.d20s(),
        chips,
        total,
        natural: reader.natural(),
        outcome: Some(if reader.flag("success") {
            RollOutcome::Saved
        } else {
            RollOutcome::Failed
        }),
        margin: Some(total - difficulty),
        ..roll(
            seq,
            RollKind::SavingThrow,
            format!("{who} makes a {ability} saving throw"),
        )
    }
}

fn ability_check(seq: u64, reader: &Reader<'_>) -> RollView {
    let who = reader.who("who").unwrap_or_default();
    let ability = ability_name(&reader.text("ability").unwrap_or_default());
    let skill = reader.text("skill").map(|skill| title_words(&skill));
    let checked = skill.clone().unwrap_or_else(|| ability.clone());
    let difficulty = reader.number("dc");
    let total = reader.number("total").unwrap_or(0);
    let mut chips = Vec::new();
    if let Some(check) = reader.number("bonus") {
        chips.push(signed_chip(check, &checked));
    }
    if let Some(guidance) = reader.number("guidance").filter(|guidance| *guidance > 0) {
        chips.push(bonus(format!("Guidance +{guidance}"), guidance));
    }
    chips.extend(reader.d20_extras());
    chips.extend(reader.mode_chips());
    let success = reader.payload.get("success").and_then(Value::as_bool);
    RollView {
        roller: reader.text("who"),
        detail: reader.text("reason").map(|reason| title_words(&reason)),
        need: difficulty.map(|difficulty| RollNeed {
            number: difficulty,
            reaching: "to succeed".to_owned(),
            from: format!("{checked} DC"),
        }),
        mode: reader.mode("mode"),
        dice: reader.d20s(),
        chips,
        total,
        natural: reader.natural(),
        outcome: success.map(|success| {
            if success {
                RollOutcome::Success
            } else {
                RollOutcome::Failure
            }
        }),
        margin: difficulty.map(|difficulty| total - difficulty),
        ..roll(
            seq,
            RollKind::AbilityCheck,
            format!("{who} makes a {checked} check"),
        )
    }
}

fn death_save(seq: u64, reader: &Reader<'_>) -> RollView {
    let who = reader.who("who").unwrap_or_default();
    let kept = reader.number("kept").unwrap_or(0);
    let mut chips = reader.mode_chips();
    chips.push(note(format!(
        "{} of 3 successes, {} of 3 failures",
        reader.number("successes").unwrap_or(0),
        reader.number("failures").unwrap_or(0),
    )));
    if reader.text("result").as_deref() == Some("critical_failure") {
        chips.push(note("A 1 counts as two failures".to_owned()));
    }
    let outcome = match reader.text("result").as_deref() {
        Some("revived") => RollOutcome::Revived,
        Some("stabilised") => RollOutcome::Stabilised,
        Some("died") => RollOutcome::Died,
        Some("success") => RollOutcome::Success,
        _ => RollOutcome::Failure,
    };
    let difficulty = reader.number("dc").unwrap_or(10);
    RollView {
        roller: reader.text("who"),
        detail: Some("at 0 Hit Points".to_owned()),
        need: Some(RollNeed {
            number: difficulty,
            reaching: "to succeed".to_owned(),
            from: "a death save".to_owned(),
        }),
        mode: reader.mode("mode"),
        dice: reader.d20s(),
        chips,
        total: kept,
        natural: reader.natural(),
        outcome: Some(outcome),
        margin: Some(kept - difficulty),
        ..roll(
            seq,
            RollKind::DeathSave,
            format!("{who} makes a death saving throw"),
        )
    }
}

fn initiative(seq: u64, reader: &Reader<'_>) -> RollView {
    RollView {
        dice: initiative_dice(reader),
        detail: Some("d20 + initiative bonus: highest acts first".to_owned()),
        ..roll(seq, RollKind::Initiative, "Roll for initiative".to_owned())
    }
}

/// One roller's initiative d20s, each carrying its roller, bonus and total.
fn initiative_dice(reader: &Reader<'_>) -> Vec<RolledDie> {
    let mut dice = reader.d20s();
    for die in &mut dice {
        die.roller = reader.text("who");
        die.bonus = reader.number("bonus");
        die.total = reader.number("total");
    }
    dice
}

/// Each combatant's Hit Point maximum by id, for damage events that do not carry it.
pub fn maxima(combatants: &[df_battlefield::wire::CombatantView]) -> BTreeMap<String, i64> {
    combatants
        .iter()
        .map(|combatant| (combatant.id.clone(), combatant.maximum))
        .collect()
}
