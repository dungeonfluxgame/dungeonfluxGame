//! The dice tray's rolls (`df_battlefield::dice_roll::RollView`): the newest rolls of the battle
//! feed (attack rolls, damage, saving throws, ability checks, death saves and the opening's
//! initiative), each explained in words from the rules' event payload and sent as a seeded throw
//! (`df_battle_dice::wire::DiceThrowView::seeded`): the page tumbles the dice with physics so they
//! come to rest on the faces the rules rolled. Throwing never changes a value: the seeded rules
//! dice decided them (planning/battle-lua.md), and the server runs no physics.
//!
//! A throw's seed comes from its event (its sequence number, name and faces), so a replay of the
//! same battle throws the same dice.
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde_json::Value;

use df_battle_dice::wire::DiceThrowView;
use df_battle_dice::{DieRoll, MAXIMUM_DICE, dice_for};
use df_battle_script::FeedEvent;
use df_battlefield::dice_moment::moment_ms;
use df_battlefield::dice_roll::{
    ChipTone, HealthChange, NaturalRoll, RollChip, RollKind, RollMode, RollNeed, RollOutcome,
    RollView, RolledDie,
};

use crate::feed::title_words;
use crate::limits::HOLD_PAGE_LAG_MS;

/// The newest feed events searched for rolls.
const ROLL_WINDOW_EVENTS: usize = 48;
/// Newest throws sent to the page. A shared area throw keeps all defender rows.
pub const MOST_ROLLS: usize = 8;

fn record(line: String) {
    df_observe::record_audit_line("BATTLE", line);
}

/// Sends the rolls' dice as seeded throws.
#[derive(Debug, Default)]
pub struct DiceThrows;

impl DiceThrows {
    pub fn new() -> Self {
        Self
    }

    /// Seeded throws for the newest feed entries, keeping shared casts intact.
    /// Show each combatant's name and maximum hit points beside the dice.
    pub fn rolls(
        &self,
        feed: &[FeedEvent],
        name_of: &dyn Fn(&str) -> String,
        maximum_of: &dyn Fn(&str) -> Option<i64>,
    ) -> Vec<RollView> {
        let window = &feed[feed.len().saturating_sub(ROLL_WINDOW_EVENTS)..];
        let mut rolls = explained_rolls(window, name_of, maximum_of);
        group_area_rolls(&mut rolls, window, name_of);
        // Count throws, not defenders. A large cast must never lose its first save.
        let mut first = (0..rolls.len())
            .rev()
            .filter(|&i| starts_throw(&rolls, i))
            .nth(MOST_ROLLS - 1)
            .unwrap_or(0);
        if let Some(cast) = rolls.get(first).and_then(|r| r.area_cast) {
            while first > 0 && rolls[first - 1].area_cast == Some(cast) {
                first -= 1;
            }
        }
        rolls.drain(..first);
        // Reserve the same linked attack and damage sequence that the page
        // shows, so the old two-card hold cannot stall the following turn.
        for i in 0..rolls.len() {
            if !starts_throw(&rolls, i) {
                continue;
            }
            throw(&mut rolls[i]);
            let pace = df_battlefield::dice_moment::pace_in(&rolls, i);
            rolls[i].moment_ms = df_battlefield::dice_moment::moment_times(pace, rolls[i].settle_ms)
                .end_ms
                .round() as u32;
        }
        rolls
    }
}

fn starts_throw(rolls: &[RollView], i: usize) -> bool {
    let Some(cast) = rolls[i].area_cast else {
        return true;
    };
    !rolls[..i]
        .iter()
        .rev()
        .take_while(|r| r.area_cast == Some(cast))
        .any(|r| r.kind == rolls[i].kind)
}

/// The rules emit save, damage, save, damage for a simultaneous spell. Keep each
/// defender's event for reactions and HP, but throw all saves and the shared damage once.
fn group_area_rolls(
    rolls: &mut [RollView],
    events: &[FeedEvent],
    name_of: &dyn Fn(&str) -> String,
) {
    for (i, cast) in events.iter().enumerate() {
        if cast.name != "spell_cast" || !cast.payload["area"].is_object() {
            continue;
        }
        let (Some(source), Some(spell)) = (
            cast.payload["caster"].as_str(),
            cast.payload["spell"].as_str(),
        ) else {
            continue;
        };
        let start = rolls.partition_point(|r| r.seq <= cast.seq);
        let mut count = 0;
        let mut saved = Vec::new();
        for event in &events[i + 1..] {
            if matches!(
                event.name.as_str(),
                "spell_cast" | "turn_start" | "attack_roll"
            ) {
                break;
            }
            let Some(row) = rolls.get(start + count) else {
                break;
            };
            if row.seq != event.seq {
                continue;
            }
            let payload = &event.payload;
            if payload["source"] != source {
                break;
            }
            match row.kind {
                RollKind::SavingThrow
                    if payload["reason"] == spell || payload["spell"] == spell =>
                {
                    let Some(who) = row.roller.as_deref() else {
                        break;
                    };
                    if saved.contains(&who) {
                        break;
                    }
                    saved.push(who);
                }
                RollKind::Damage
                    if payload["cause"] == "spell"
                        && row.target.as_deref().is_some_and(|id| saved.contains(&id)) => {}
                _ => break,
            }
            count += 1;
        }
        if saved.len() < 2 {
            continue;
        }
        let group = &mut rolls[start..start + count];
        let mut saves = Vec::new();
        let mut damage = Vec::new();
        let mut results = Vec::new();
        let mut hp = Vec::new();
        for row in group.iter_mut() {
            row.area_cast = Some(cast.seq);
            if row.kind == RollKind::SavingThrow {
                let id = row.roller.as_deref().unwrap_or_default();
                for mut die in row.dice.iter().cloned() {
                    die.roller = row.roller.clone();
                    die.total = Some(row.total);
                    saves.push(die);
                }
                let verdict = row.outcome.map_or("", RollOutcome::words);
                // The shared save has no single roll mode. Attribute the
                // selected face to the defender whose roll it was.
                let choice = match row.mode {
                    RollMode::Advantage => Some("Adv"),
                    RollMode::Disadvantage => Some("Dis"),
                    RollMode::Normal => None,
                }
                .and_then(|mode| {
                    let kept = row.dice.iter().find(|die| die.kept && die.sides == 20)?;
                    Some(format!(" ({mode} {})", kept.value))
                })
                .unwrap_or_default();
                results.push(format!("{}{choice} {} {verdict}", name_of(id), row.total));
            } else {
                // A spell rolls damage once for everyone, before individual defenses.
                if !damage.contains(&row.dice) {
                    damage.push(row.dice.clone());
                }
                if let Some(health) = &row.health {
                    hp.push(note(format!(
                        "{} {} → {} HP",
                        health.name, health.before, health.after
                    )));
                } else if let Some(id) = &row.target {
                    hp.push(note(format!("{} takes {}", name_of(id), row.total)));
                }
            }
        }
        if !damage.is_empty() {
            // A save can prevent damage entirely. Preserve the absence of a
            // damage roll and account for that defender on the shared card.
            for defender in group.iter().filter(|r| r.kind == RollKind::SavingThrow) {
                if let Some(id) = defender.roller.as_deref()
                    && !group
                        .iter()
                        .any(|r| r.kind == RollKind::Damage && r.target.as_deref() == Some(id))
                {
                    hp.push(note(format!("{} · No damage", name_of(id))));
                }
            }
        }
        let name = cast.payload["name"].as_str().unwrap_or(spell);
        let (save, rest) = group.split_first_mut().expect("two or more saves");
        save.headline = format!("{name} · {} saves", results.len());
        save.detail = save
            .need
            .as_ref()
            .map(|n| format!("DC {} to save", n.number));
        save.dice = saves;
        save.chips.clear();
        if let Some(hit) = rest.iter_mut().find(|r| r.kind == RollKind::Damage) {
            hit.headline = format!("{name} · Damage");
            hit.detail = Some(results.join(" · "));
            hit.dice = damage.into_iter().flatten().collect();
            hit.chips = hp;
        } else {
            save.chips = results.into_iter().map(note).collect();
        }
    }
}

fn throw(roll: &mut RollView) {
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
    let thrown = match DiceThrowView::seeded(seed, &physical) {
        Ok(thrown) => Some(thrown),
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
    if thrown.is_none() {
        for die in &mut roll.dice {
            die.tracks.clear();
        }
    }
    roll.settle_ms = thrown.as_ref().map_or(0, |thrown| thrown.settle_ms);
    roll.moment_ms = moment_ms(roll.kind, roll.settle_ms);
    roll.throw = thrown;
}

/// What [`DiceHold::poll`] (or another [`HoldClock`]'s poll) found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DicePoll {
    /// Nothing held is playing; the paced ticks go on.
    Free,
    /// What the last ticks held for is still playing.
    Held,
    /// The hold ended with this poll.
    Resumed,
}

/// When a hold on the paced ticks ends: the dice moments' ([`DiceHold`]) and the modelled
/// figures' walks and actions (`crate::models::MoveHold`).
///
/// The host starts a hold when a tick plays; the page shows what it holds for a little later
/// (its next state read, and what it plays before). A pause in that gap stops the page before it
/// has spent any of the hold, so a pause gives the hold back the time it has run, up to
/// [`HOLD_PAGE_LAG_MS`]: after the resume the page always has the whole of what it had left.
#[derive(Debug, Default)]
pub struct HoldClock {
    until: Option<Instant>,
    /// When the battle was paused, while it is: the hold neither runs out nor ends until then.
    frozen_at: Option<Instant>,
    /// When the running hold began, until a pause has given back the time since.
    began: Option<Instant>,
}

impl HoldClock {
    /// Holds `ms` more from the end of the hold still running at `now`, or from `now`.
    pub fn extend(&mut self, ms: u32, now: Instant) {
        let from = self.running_until(now);
        self.until = Some(from + Duration::from_millis(u64::from(ms)));
    }

    /// Holds at least until `until`, set at `now`.
    pub fn hold_until(&mut self, until: Instant, now: Instant) {
        let held = self.running_until(now);
        self.until = Some(held.max(until));
    }

    /// The end of the hold running at `now`, or `now` when none runs: a hold begins then.
    fn running_until(&mut self, now: Instant) -> Instant {
        match self.until.filter(|until| *until > now) {
            Some(until) => until,
            None => {
                self.began = Some(now);
                now
            }
        }
    }

    /// When the hold ends, while one is set.
    pub fn until(&self) -> Option<Instant> {
        self.until
    }

    /// Stops the hold's clock at `now`, the battle paused: until [`Self::thaw`] it holds what is
    /// left of it and never ends, as the page's play clock stands still.
    ///
    /// The time the hold has run, up to [`HOLD_PAGE_LAG_MS`], is given back once: the page may
    /// not have shown it yet.
    pub fn freeze(&mut self, now: Instant) {
        if self.frozen_at.is_some() {
            return;
        }
        self.frozen_at = Some(now);
        let began = self.began.take();
        if let (Some(until), Some(began)) = (self.until.filter(|until| *until > now), began) {
            let lag = Duration::from_millis(HOLD_PAGE_LAG_MS);
            self.until = Some(until + now.saturating_duration_since(began).min(lag));
        }
    }

    /// Starts the hold's clock again at `now`, its end moved on by as long as it stood frozen, so
    /// it keeps the time it had left; returns how long that was.
    pub fn thaw(&mut self, now: Instant) -> Duration {
        let Some(frozen_at) = self.frozen_at.take() else {
            return Duration::ZERO;
        };
        let by = now.saturating_duration_since(frozen_at);
        self.until = self.until.map(|until| until + by);
        by
    }

    /// A clock with no hold, frozen as this one is (a hold cleared while the battle is paused).
    pub fn emptied(&self) -> Self {
        Self {
            until: None,
            frozen_at: self.frozen_at,
            began: None,
        }
    }

    /// Whether the hold still runs at `now`; the poll that finds it over says so once. A frozen
    /// hold still runs.
    pub fn poll(&mut self, now: Instant) -> DicePoll {
        if self.frozen_at.is_some() {
            return if self.until.is_some() {
                DicePoll::Held
            } else {
                DicePoll::Free
            };
        }
        match self.until {
            None => DicePoll::Free,
            Some(until) if until > now => DicePoll::Held,
            Some(_) => {
                self.until = None;
                DicePoll::Resumed
            }
        }
    }
}

/// The paced ticks' wait for the TV's dice moments: the page plays a tick's rolls one after
/// another, each for its `moment_ms`, so the next paced tick waits for their sum, and the header,
/// rail and health never show an outcome before its die lands. The opening's initiative rolls are
/// not counted: the opening already holds them (`crate::intro`).
#[derive(Debug, Default)]
pub struct DiceHold {
    clock: HoldClock,
    /// The newest roll already counted.
    seen_seq: u64,
}

impl DiceHold {
    /// Holds for the dice moments of the rolls in `rolls` (oldest first) not counted before,
    /// from `now`; returns how many rolls and how many milliseconds it counted.
    pub fn note(&mut self, rolls: &[RollView], now: Instant) -> Option<(usize, u32)> {
        let newest = rolls.iter().map(|roll| roll.seq).max()?;
        // After a step or seek, the snapshot can end with a turn marker
        // newer than its last die. Only reset/seek may rewind this cursor.
        if newest <= self.seen_seq {
            return None;
        }
        let seen = self.seen_seq;
        self.seen_seq = newest;
        let (count, ms) = rolls
            .iter()
            .filter(|roll| {
                roll.seq > seen && roll.kind != RollKind::Initiative && roll.moment_ms != 0
            })
            .fold((0, 0u32), |(count, ms), roll| {
                (count + 1, ms.saturating_add(roll.moment_ms))
            });
        if ms == 0 {
            return None;
        }
        self.clock.extend(ms, now);
        Some((count, ms))
    }

    /// Whether the dice moments still play at `now`; the poll that finds them over says so once.
    pub fn poll(&mut self, now: Instant) -> DicePoll {
        self.clock.poll(now)
    }

    /// When the dice moments counted end, while they play.
    pub fn until(&self) -> Option<Instant> {
        self.clock.until()
    }

    /// Stops the hold while the battle is paused (`HoldClock::freeze`).
    pub fn freeze(&mut self, now: Instant) {
        self.clock.freeze(now);
    }

    /// Starts the hold again at `now` (`HoldClock::thaw`).
    pub fn thaw(&mut self, now: Instant) -> Duration {
        self.clock.thaw(now)
    }

    /// Forgets the hold and the rolls counted (the battle began again or was moved).
    pub fn clear(&mut self) {
        self.clear_to(0);
    }

    /// Forgets the hold and counts every event up to `seq` as seen: the battle was moved (a
    /// replay seek) to a point whose feed ends at `seq`, and only what plays from there holds.
    pub fn clear_to(&mut self, seq: u64) {
        *self = Self {
            clock: self.clock.emptied(),
            seen_seq: seq,
        };
    }
}

/// The paced ticks' wait for the DM's caption on the page: the page shows a line only once the
/// dice moments queued before it have landed (`df_battlefield` app), so its clip and caption may
/// end as late as the dice hold's end plus the line's time left; the ticks wait that long.
#[derive(Debug, Default)]
pub struct CaptionHold {
    clock: HoldClock,
    /// The newest line counted.
    heard: u64,
}

impl CaptionHold {
    /// Holds for line `number`, `left_ms` more of its caption, from the end of the dice hold
    /// `dice_until` or from `now`; once a line. Returns whether it counted the line.
    pub fn note(
        &mut self,
        number: u64,
        left_ms: u64,
        dice_until: Option<Instant>,
        now: Instant,
    ) -> bool {
        if number == self.heard {
            return false;
        }
        self.heard = number;
        let from = dice_until.filter(|until| *until > now).unwrap_or(now);
        self.clock
            .hold_until(from + Duration::from_millis(left_ms), now);
        true
    }

    /// Whether the caption may still show at `now`; the poll that finds it over says so once.
    pub fn poll(&mut self, now: Instant) -> DicePoll {
        self.clock.poll(now)
    }

    /// Stops the hold while the battle is paused (`HoldClock::freeze`).
    pub fn freeze(&mut self, now: Instant) {
        self.clock.freeze(now);
    }

    /// Starts the hold again at `now` (`HoldClock::thaw`).
    pub fn thaw(&mut self, now: Instant) -> Duration {
        self.clock.thaw(now)
    }

    /// Forgets the hold and the lines counted (the battle began again or was moved).
    pub fn clear(&mut self) {
        *self = Self {
            clock: self.clock.emptied(),
            heard: 0,
        };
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
    let mut reaction = None;
    for event in events {
        let reader = Reader {
            payload: &event.payload,
            name_of,
        };
        let is_initiative = event.name == "initiative";
        let roll = match event.name.as_str() {
            "opportunity_attack" | "readied_attack" => {
                reaction = Some(event);
                None
            }
            "turn_start" | "turn_end" => {
                reaction = None;
                None
            }
            "attack_roll" => {
                let mut row = attack(event.seq, &reader);
                if let Some(marker) = reaction.take()
                    && marker.payload["reactor"].as_str().is_some()
                    && marker.payload["reactor"] == event.payload["attacker"]
                    && marker.payload["target"] == event.payload["target"]
                {
                    let label = if marker.name == "opportunity_attack" {
                        "Opportunity attack"
                    } else {
                        "Readied attack"
                    };
                    row.chips.insert(0, note(label.to_owned()));
                }
                Some(row)
            }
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
    /// The roll's `key` reasons in words, each once: a status with two marks on the target (two
    /// Guiding Bolts) is one reason.
    fn reasons(&self, key: &str) -> Vec<String> {
        let mut reasons: Vec<String> = Vec::new();
        for reason in self
            .payload
            .get(key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(title_words)
        {
            if !reasons.contains(&reason) {
                reasons.push(reason);
            }
        }
        reasons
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
        area_cast: None,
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
        // Only credit a named style when the roll reports it. Other bonuses
        // (including equal bonuses from other sources) keep their own total.
        let archery = reader.reasons("notes").iter().any(|s| s == "Archery");
        if archery {
            chips.push(signed_chip(2, "Archery"));
        }
        let remainder = features - if archery { 2 } else { 0 };
        if remainder != 0 {
            chips.push(signed_chip(remainder, "features"));
        }
    }
    chips.extend(reader.d20_extras());
    chips.extend(reader.mode_chips());
    // The rules give what cover and Shield added to the AC (`cover_bonus`, `shield_bonus`).
    if let Some(cover) = reader.number("cover_bonus").filter(|bonus| *bonus != 0) {
        let kind = title_words(&reader.text("cover").unwrap_or_default().replace('_', "-"));
        chips.push(note(format!("{kind} cover: +{cover} AC for {target}")));
    }
    if let Some(shield) = reader.number("shield_bonus").filter(|bonus| *bonus != 0) {
        chips.push(note(if reader.flag("shield") {
            format!("{target} casts Shield: +{shield} AC")
        } else {
            format!("{target}'s Shield: +{shield} AC")
        }));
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
    // The rules mark each part whose dice a Critical Hit doubled (`doubled`).
    if parts
        .iter()
        .any(|part| part.get("doubled").and_then(Value::as_bool) == Some(true))
    {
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
    // The rules give how many failures the roll added (`failures_added`, a 1 counts as two).
    if let Some(added) = reader.number("failures_added").filter(|added| *added > 1) {
        chips.push(note(format!("A 1 counts as {added} failures")));
    }
    let outcome = match reader.text("result").as_deref() {
        Some("revived") => RollOutcome::Revived,
        Some("stabilised") => RollOutcome::Stabilised,
        Some("died") => RollOutcome::Died,
        Some("success") => RollOutcome::Success,
        _ => RollOutcome::Failure,
    };
    let difficulty = reader.number("dc");
    RollView {
        roller: reader.text("who"),
        detail: Some("at 0 Hit Points".to_owned()),
        need: difficulty.map(|number| RollNeed {
            number,
            reaching: "to succeed".to_owned(),
            from: "a death save".to_owned(),
        }),
        mode: reader.mode("mode"),
        dice: reader.d20s(),
        chips,
        total: kept,
        natural: reader.natural(),
        outcome: Some(outcome),
        margin: difficulty.map(|difficulty| kept - difficulty),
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
        // The rules' words for how initiative is read (`detail`, `rules/words.lua`).
        detail: reader.text("detail"),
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
