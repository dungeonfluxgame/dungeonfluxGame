//! When the battle's sounds play, kept free of the page so it is tested natively. Every sound
//! comes from something the page shows: a blow's swing and a missile's launch on the frame their
//! effect part starts (`VfxLogEntry`), a strike, a burst or a glow at the planned moment it lands
//! (`vfx_play::Landing`), so an impact is heard on its visual impact frame, not when the host's
//! read arrives; a walk's footsteps on its squares; and the feed's own beats (a turn, a round, a
//! death save, a fall). Cries are limited to one per creature at a time, variants rotate without
//! an immediate repeat, each bus holds a bounded number of voices, and a scene's ambience
//! one-shots fall at random times and places. Nothing here decides anything about the fight.
use std::collections::BTreeMap;

use crate::animator::TURN_EVENT;
use crate::audio::{AmbienceSet, AudioManifest, Bus, Category, VoiceSet};
use crate::dice_moment::{DiceCue, outcome_at};
use crate::vfx::VfxManifest;
use crate::vfx_play::{Landing, LandingKind};
use crate::wire::{CombatantView, CueKind, FeedLine, Side, VfxLogEntry, VfxPhase};

/// The most feed lines remembered for their landings; the oldest are forgotten first.
pub const MOST_LINES: usize = 256;
/// The most sounds waiting for their moment; a new one past this is dropped.
pub const MOST_PENDING: usize = 256;
/// The most footsteps one walk sounds.
pub const MOST_STEPS: usize = 12;
/// How long one creature's cry holds its voice, in milliseconds: no second cry starts before.
pub const CRY_HOLD_MS: f64 = 700.0;
/// A vocal cry or condition cue sounds this long after the blow that caused it, in milliseconds.
pub const AFTER_BLOW_MS: f64 = 90.0;
/// A heavy body-fall thud lands at the collapse clip's ground-contact moment, in milliseconds.
pub const BODY_FALL_CONTACT_MS: f64 = 450.0;
/// A cry of pain follows its blow by this much, in milliseconds.
const PAIN_AFTER_MS: f64 = 60.0;
/// A sound with no blow to wait for plays this long after the read, in milliseconds.
const UNTIMED_AFTER_MS: f64 = 150.0;
/// A creature's call on its turn follows the turn's chime by this much, in milliseconds.
const CALL_AFTER_MS: f64 = 400.0;
/// How often an attacker grunts with a blow, a hit creature cries out, and a creature calls on
/// its turn, as shares.
const EFFORT_SHARE: f32 = 0.45;
const PAIN_SHARE: f32 = 0.84;
const CALL_SHARE: f32 = 0.5;
/// Keep extended calls well apart, on the clock that stops with gameplay.
const BANTER_GAP_MS: f64 = 12_000.0;
const REPLY_DELAY_MS: f64 = 340.0;
/// A miss of a spell's impact plays this much quieter, in decibels.
const MISSED_SPELL_DB: f32 = -6.0;
/// Footsteps wander this much in gain, in decibels.
const STEP_GAIN_SPREAD_DB: f32 = 3.0;
/// The rules' feed event names this module listens to (protocol ids, as the feed names them; the
/// turn's is `animator::TURN_EVENT`).
const ROUND_EVENT: &str = "round_start";
const DEATH_SAVE_EVENT: &str = "death_save";
const DIED_EVENT: &str = "died";
const CONDITION_EVENT: &str = "condition_added";
/// The rules' condition id of a creature dropped to 0 hit points.
const UNCONSCIOUS: &str = "unconscious";
/// The log cause of a critical hit's sound over its strike.
const CRITICAL_CAUSE: &str = "critical";
/// Minimum gap between critical hit stingers so chained paralysis auto-crits do not spam stingers.
const CRITICAL_STINGER_COOLDOWN_MS: f64 = 6_000.0;

/// Where a sound comes from, for its stereo place.
#[derive(Debug, Clone, PartialEq)]
pub enum Anchor {
    /// Where a combatant's figure stands.
    Combatant(String),
    /// A point of the level, in metres.
    Point([f32; 3]),
    /// A fixed stereo place, -1 (left) to 1 (right).
    Pan(f32),
}

/// One sound to play.
#[derive(Debug, Clone, PartialEq)]
pub struct Play {
    pub sound: String,
    /// When it should reach the speakers, on the stage's clock.
    pub at_ms: f64,
    pub anchor: Anchor,
    /// Added to the sound's own gain, in decibels.
    pub gain_db: f32,
    pub seq: Option<u64>,
    /// What it sounds, for its log line: a vfx part, a landing or a feed event.
    pub cause: &'static str,
    /// Whether `at_ms` is the start of a visual (an effect part or a landing).
    pub visual: bool,
}

/// A small deterministic random source (xorshift), so a seeded test replays exactly.
#[derive(Debug, Clone, PartialEq)]
pub struct Shuffle(u64);

impl Shuffle {
    pub fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }

    fn next(&mut self) -> u64 {
        let mut value = self.0;
        value ^= value << 13;
        value ^= value >> 7;
        value ^= value << 17;
        self.0 = value;
        value
    }

    /// A share in 0..1.
    pub fn share(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }

    /// A value between `low` and `high`.
    pub fn between(&mut self, low: f32, high: f32) -> f32 {
        low + (high - low) * self.share()
    }

    /// An index below `count` (0 when `count` is 0).
    pub fn below(&mut self, count: usize) -> usize {
        if count == 0 {
            return 0;
        }
        (self.next() % count as u64) as usize
    }
}

/// Picks each sound's next variant at random, never the one it played last.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Variants {
    last: BTreeMap<String, usize>,
}

impl Variants {
    /// The variant of `sound` (one of `count`) to play next.
    pub fn pick(&mut self, sound: &str, count: usize, shuffle: &mut Shuffle) -> usize {
        let last = self.last.get(sound).copied();
        let picked = match (count, last) {
            (0 | 1, _) => 0,
            (_, Some(last)) => (last + 1 + shuffle.below(count - 1)) % count,
            (_, None) => shuffle.below(count),
        };
        self.last.insert(sound.to_owned(), picked);
        picked
    }
}

/// Why a sound was not played.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropReason {
    /// Its bus already plays its most voices.
    BusFull,
    /// The same sound started a moment ago: a second copy would only phase with it.
    TooSoon,
}

impl DropReason {
    pub fn key(self) -> &'static str {
        match self {
            Self::BusFull => "bus_full",
            Self::TooSoon => "too_soon",
        }
    }
}

/// The least time between two starts of one sound, in milliseconds.
pub const SAME_SOUND_GAP_MS: f64 = 45.0;

/// The most sounds a bus plays at once; ambience beds and music are not counted.
pub fn most_voices(bus: Bus) -> usize {
    match bus {
        Bus::Sfx => 14,
        Bus::Voice => 8,
        Bus::Ui => 3,
        Bus::Ambience => 3,
        Bus::Music => 4,
    }
}

/// The sounds playing on each bus, so none piles up.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct VoiceLimit {
    /// Each sound playing: its bus, id, start and end, in milliseconds on one clock.
    playing: Vec<(Bus, String, f64, f64)>,
}

impl VoiceLimit {
    /// Takes `sound` on `bus` from `start_ms` to `end_ms`, or says why not.
    pub fn admit(
        &mut self,
        bus: Bus,
        sound: &str,
        start_ms: f64,
        end_ms: f64,
    ) -> Result<(), DropReason> {
        self.playing.retain(|(_, _, _, end)| *end > start_ms);
        if self.playing.iter().any(|(_, id, start, _)| {
            id == sound && (sound == "felt_roll" || (start_ms - start).abs() < SAME_SOUND_GAP_MS)
        }) {
            return Err(DropReason::TooSoon);
        }
        let on_bus = self.playing.iter().filter(|(on, ..)| *on == bus).count();
        if on_bus >= most_voices(bus) {
            return Err(DropReason::BusFull);
        }
        self.playing.push((bus, sound.to_owned(), start_ms, end_ms));
        Ok(())
    }

    /// Priority admission for combat-critical beats (strikes, criticals, deaths): grants +2 voice
    /// headroom on `bus` so multi-kill death cries are not starved by background pain voices.
    pub fn admit_priority(
        &mut self,
        bus: Bus,
        sound: &str,
        start_ms: f64,
        end_ms: f64,
    ) -> Result<(), DropReason> {
        self.playing.retain(|(_, _, _, end)| *end > start_ms);
        if self.playing.iter().any(|(_, id, start, _)| {
            id == sound && (sound == "felt_roll" || (start_ms - start).abs() < SAME_SOUND_GAP_MS)
        }) {
            return Err(DropReason::TooSoon);
        }
        let on_bus = self.playing.iter().filter(|(on, ..)| *on == bus).count();
        if on_bus >= most_voices(bus) + 2 {
            return Err(DropReason::BusFull);
        }
        self.playing.push((bus, sound.to_owned(), start_ms, end_ms));
        Ok(())
    }

    pub fn clear(&mut self) {
        self.playing.clear();
    }
}

/// A scene's ambience one-shots: each pool waits a random time in its range, then plays at a
/// random gain and stereo place, never within [`AMBIENCE_GAP_MS`] of another.
#[derive(Debug, Clone, PartialEq)]
pub struct AmbienceClock {
    set: AmbienceSet,
    /// When each pool plays next, by its index; set on the first `due`.
    next_ms: Vec<Option<f64>>,
    /// When the last one-shot played.
    last_ms: Option<f64>,
}

/// The least time between two ambience one-shots, so the scene's life stays sparse, in
/// milliseconds.
pub const AMBIENCE_GAP_MS: f64 = 8_000.0;

/// The widest stereo place an ambience one-shot takes, either side of the middle.
const AMBIENCE_PAN_SPREAD: f32 = 0.9;

impl AmbienceClock {
    pub fn new(set: AmbienceSet) -> Self {
        let pools = set.one_shots.len();
        Self {
            set,
            next_ms: vec![None; pools],
            last_ms: None,
        }
    }

    pub fn set(&self) -> &AmbienceSet {
        &self.set
    }

    /// The one-shots due by `now_ms`. The first call places each pool's first play somewhere in
    /// its range, so the scene does not open with every sound at once.
    pub fn due(&mut self, now_ms: f64, shuffle: &mut Shuffle) -> Vec<Play> {
        let mut plays = Vec::new();
        for (pool, next) in self.set.one_shots.iter().zip(&mut self.next_ms) {
            let [shortest_s, longest_s] = pool.every_s;
            let wait_ms =
                |shuffle: &mut Shuffle| f64::from(shuffle.between(shortest_s, longest_s)) * 1000.0;
            let Some(at_ms) = *next else {
                // Let the first birds arrive during the opening panorama.
                let delay = if pool.sound == "bird_chirp" {
                    f64::from(shuffle.between(1.6, 3.8)) * 1000.
                } else {
                    wait_ms(shuffle) * f64::from(shuffle.between(0.3, 1.0))
                };
                *next = Some(now_ms + delay);
                continue;
            };
            if at_ms > now_ms {
                continue;
            }
            if let Some(last_ms) = self.last_ms
                && now_ms - last_ms < AMBIENCE_GAP_MS
            {
                *next = Some(last_ms + AMBIENCE_GAP_MS + wait_ms(shuffle) * 0.25);
                continue;
            }
            self.last_ms = Some(now_ms);
            let [quietest, loudest] = pool.gain_db;
            plays.push(Play {
                sound: pool.sound.clone(),
                at_ms: now_ms,
                anchor: Anchor::Pan(shuffle.between(-AMBIENCE_PAN_SPREAD, AMBIENCE_PAN_SPREAD)),
                gain_db: shuffle.between(quietest, loudest),
                seq: None,
                cause: "ambience",
                visual: false,
            });
            *next = Some(now_ms + wait_ms(shuffle));
        }
        plays
    }
}

/// What a remembered feed line made, for the sounds of its parts and landings.
#[derive(Debug, Clone, PartialEq)]
struct LineFacts {
    kind: CueKind,
    attack: Option<String>,
    damage_type: Option<String>,
    /// Whether a spell made it (its sounds are its family's, not a weapon's).
    spell: bool,
    /// Its sound family (`AudioManifest::sound_family`), always in the manifest's `families`.
    family: String,
    /// Whether its family is a weapon's (`FamilySounds::weapon`).
    weapon_family: bool,
    actor: Option<String>,
    /// Whether its casting sound played (an area's glow, or its bolt's launch).
    cast_played: bool,
    /// Split the impact power between the overlapping darts of a single volley.
    volley_db: f32,
    /// Whether its dice moment sounded the critical, so its strike does not sound it again.
    critical_sounded: bool,
    /// Sounds that wait for a strike on a creature: (creature, sound, cause, and the reveal of
    /// the roll deciding it, before which it never plays).
    after_strike: Vec<(String, String, &'static str, f64)>,
    /// Targets whose damage was absorbed down to 0 (e.g. Stone's Endurance): suppress pain cries.
    zero_damage_targets: Vec<String>,
}

impl LineFacts {
    fn is_weapon(&self) -> bool {
        !self.spell && matches!(self.kind, CueKind::Melee | CueKind::Ranged) && self.weapon_family
    }
}

/// The battle's sound cues: it reads the feed, the effect parts and the landings, and hands out
/// the sounds due.
#[derive(Debug, Clone)]
pub struct CueDirector {
    manifest: AudioManifest,
    effects: VfxManifest,
    lines: BTreeMap<u64, LineFacts>,
    pending: Vec<Play>,
    /// One floor material per measured route, indexed by actor and start time.
    boot_routes: BTreeMap<String, (f64, String, u32)>,
    /// When each creature's cry ends, by id.
    crying_until: BTreeMap<String, f64>,
    /// One speaker across the board for taunts and extended creature calls.
    next_banter_ms: f64,
    /// Keep a dying or unconscious creature from calling on its next turn.
    silent: std::collections::BTreeSet<String>,
    /// Each combatant's kind and side, from the last read.
    combatants: BTreeMap<String, (String, Side)>,
    ambience_id: Option<String>,
    ambience: Option<AmbienceClock>,
    shuffle: Shuffle,
    /// When each roll still to land reveals (`dice_moment::DiceQueue::reveals`): a fall's sounds
    /// wait for the roll that decides it.
    landed: Vec<(u64, f64)>,
    /// When the last critical hit stinger sounded per `(actor, target)` pair, to avoid
    /// stinger fatigue on chained paralysis auto-crits without muting other fighters' crits.
    last_critical_ms: Option<f64>,
    /// When true, ragdoll ground-contact events drive `body_fall` instead of a fixed delay.
    physical_falls: bool,
}

impl CueDirector {
    /// A director over the sound library `manifest`, picking effect families with `effects`.
    pub fn new(manifest: AudioManifest, effects: VfxManifest, seed: u64) -> Self {
        Self {
            manifest,
            effects,
            lines: BTreeMap::new(),
            pending: Vec::new(),
            boot_routes: BTreeMap::new(),
            crying_until: BTreeMap::new(),
            next_banter_ms: 0.,
            silent: Default::default(),
            combatants: BTreeMap::new(),
            ambience_id: None,
            ambience: None,
            shuffle: Shuffle::new(seed),
            landed: Vec::new(),
            last_critical_ms: None,
            physical_falls: false,
        }
    }

    /// Enables physical ragdoll ground-contact body-fall thuds in place of the fixed-delay cue.
    pub fn set_physical_falls(&mut self, enabled: bool) {
        self.physical_falls = enabled;
    }

    pub fn manifest(&self) -> &AudioManifest {
        &self.manifest
    }

    /// Takes the scene's ambience set `id` when it changed; `None` or an unknown id leaves the
    /// scene silent.
    pub fn set_ambience(&mut self, id: Option<&str>) {
        if self.ambience_id.as_deref() == id {
            return;
        }
        self.ambience_id = id.map(str::to_owned);
        self.ambience = id
            .and_then(|id| self.manifest.ambience.get(id))
            .cloned()
            .map(AmbienceClock::new);
    }

    pub fn ambience(&self) -> Option<&AmbienceSet> {
        self.ambience.as_ref().map(AmbienceClock::set)
    }

    /// Takes when each roll still to land reveals, before a read (`read`).
    pub fn set_landed(&mut self, reveals: Vec<(u64, f64)>) {
        self.landed = reveals;
    }

    /// Forgets every line and waiting sound (a restarted battle).
    pub fn clear(&mut self) {
        self.lines.clear();
        self.pending.clear();
        self.boot_routes.clear();
        self.crying_until.clear();
        self.next_banter_ms = 0.;
        self.silent.clear();
        self.landed.clear();
        self.last_critical_ms = None;
    }

    /// Reads `fresh`, the feed lines new since the last read, with the battle's `combatants`, at
    /// `now_ms`: remembers each cue's facts for its parts and landings and queues the feed's own
    /// beats.
    pub fn read(&mut self, fresh: &[&FeedLine], combatants: &[CombatantView], now_ms: f64) {
        self.silent = combatants
            .iter()
            .filter(|actor| {
                actor.hit_points <= 0
                    || actor
                        .conditions
                        .iter()
                        .any(|c| matches!(c.as_str(), "unconscious" | "dead"))
            })
            .map(|actor| actor.id.clone())
            .collect();
        self.combatants = combatants
            .iter()
            .map(|combatant| {
                (
                    combatant.id.clone(),
                    (combatant.kind.clone(), combatant.side),
                )
            })
            .collect();
        for (index, line) in fresh.iter().enumerate() {
            if let Some(cue) = &line.cue {
                let look = self
                    .effects
                    .look(cue, line.area.as_ref().map(|area| area.shape.as_str()));
                let family = self
                    .manifest
                    .sound_family(&look.family, cue.damage_type.as_deref())
                    .to_owned();
                let weapon_family = self
                    .manifest
                    .families
                    .get(&family)
                    .is_some_and(|sounds| sounds.weapon);
                self.remember(
                    line.seq,
                    LineFacts {
                        kind: cue.kind,
                        attack: cue.attack.clone(),
                        damage_type: cue.damage_type.clone(),
                        spell: cue.spell.is_some(),
                        family,
                        weapon_family,
                        actor: line.actor.clone(),
                        cast_played: false,
                        volley_db: -10. * (line.shots.len().clamp(1, 6) as f32).log10(),
                        critical_sounded: false,
                        after_strike: Vec::new(),
                        zero_damage_targets: Vec::new(),
                    },
                );
            }
            self.read_beat(fresh, index, line, now_ms);
        }
    }

    fn remember(&mut self, seq: u64, facts: LineFacts) {
        self.lines.insert(seq, facts);
        while self.lines.len() > MOST_LINES {
            self.lines.pop_first();
        }
    }

    fn read_beat(&mut self, fresh: &[&FeedLine], index: usize, line: &FeedLine, now_ms: f64) {
        let events = self.manifest.events.clone();
        let actor = line.actor.clone();
        match line.kind.as_str() {
            TURN_EVENT => {
                self.queue(
                    &events.turn_start,
                    now_ms,
                    Anchor::Pan(0.0),
                    line,
                    TURN_EVENT,
                );
                let call = actor.as_ref().and_then(|id| {
                    let (kind, _) = self.combatants.get(id)?;
                    Some((id.clone(), self.manifest.calls.get(kind)?.clone()))
                });
                if let Some((id, call)) = call
                    && self.shuffle.share() < CALL_SHARE
                {
                    self.banter(&id, &call, now_ms + CALL_AFTER_MS, line.seq, "call");
                }
            }
            ROUND_EVENT => {
                self.queue(
                    &events.round_start,
                    now_ms,
                    Anchor::Pan(0.0),
                    line,
                    ROUND_EVENT,
                );
            }
            "stone_endurance" => {
                if let Some(id) = &actor
                    && let Some((_, facts)) = self.lines.iter_mut().next_back()
                    && !facts.zero_damage_targets.contains(id)
                {
                    facts.zero_damage_targets.push(id.clone());
                }
            }
            "healed" => {
                if let Some(id) = line.target.as_ref().or(actor.as_ref()) {
                    let at = outcome_at(&self.landed, line.seq)
                        .unwrap_or(now_ms)
                        .max(now_ms);
                    self.cry(id, "heal_breath", at + 230., Some(line.seq), "relief");
                }
            }
            DEATH_SAVE_EVENT => {
                let anchor = actor.map_or(Anchor::Pan(0.0), Anchor::Combatant);
                self.queue(&events.death_save, now_ms, anchor, line, DEATH_SAVE_EVENT);
            }
            DIED_EVENT => {
                if let Some(id) = actor {
                    self.fall(fresh, index, &id, &events.fall, now_ms, DIED_EVENT);
                }
            }
            CONDITION_EVENT => {
                let condition = line.cue.as_ref().and_then(|cue| cue.condition.clone());
                let (Some(id), Some(condition)) = (actor, condition) else {
                    return;
                };
                if condition == "prone"
                    && fresh.iter().any(|other| {
                        other.actor.as_deref() == Some(id.as_str())
                            && (other.kind == DIED_EVENT
                                || (other.kind == CONDITION_EVENT
                                    && other
                                        .cue
                                        .as_ref()
                                        .and_then(|c| c.condition.as_deref())
                                        == Some(UNCONSCIOUS)))
                    })
                {
                    return;
                }
                let Some(sound) = self.manifest.conditions.get(&condition).cloned() else {
                    return;
                };
                if condition == UNCONSCIOUS {
                    self.fall(fresh, index, &id, &sound, now_ms, CONDITION_EVENT);
                } else {
                    self.after_blow(fresh, index, &id, &sound, now_ms, CONDITION_EVENT);
                }
            }
            _ => {}
        }
    }

    /// A creature `id` dropping: its fall and its last cry, after the blow that felled it.
    fn fall(
        &mut self,
        fresh: &[&FeedLine],
        index: usize,
        id: &str,
        sound: &str,
        now_ms: f64,
        cause: &'static str,
    ) {
        if !self.physical_falls {
            self.after_blow(fresh, index, id, sound, now_ms, cause);
        }
        if let Some(down) = self.voice_of(id).map(|set| set.down.clone()) {
            self.after_blow(fresh, index, id, &down, now_ms, cause);
        }
    }

    /// `sound` on creature `id`, after the newest blow at it among the lines before `index`, or
    /// shortly after `now_ms` when none struck it.
    fn after_blow(
        &mut self,
        fresh: &[&FeedLine],
        index: usize,
        id: &str,
        sound: &str,
        now_ms: f64,
        cause: &'static str,
    ) {
        // Never before the roll deciding it lands (a death waits for its damage die).
        let decided_ms = outcome_at(&self.landed, fresh[index].seq).unwrap_or(f64::MIN);
        let blow = fresh[..index]
            .iter()
            .rev()
            .find(|line| line.shots.iter().any(|shot| shot.target == id))
            .and_then(|line| self.lines.get_mut(&line.seq));
        match blow {
            Some(facts) => {
                facts
                    .after_strike
                    .push((id.to_owned(), sound.to_owned(), cause, decided_ms));
            }
            None => self.push(Play {
                sound: sound.to_owned(),
                at_ms: (now_ms + UNTIMED_AFTER_MS).max(decided_ms + AFTER_BLOW_MS),
                anchor: Anchor::Combatant(id.to_owned()),
                gain_db: 0.0,
                seq: None,
                cause,
                visual: false,
            }),
        }
    }

    /// The sounds of effect parts that started (`VfxStage` log entries): swings, launches, casts.
    pub fn parts(&mut self, entries: &[VfxLogEntry]) {
        for entry in entries {
            if entry.phase != VfxPhase::Start {
                continue;
            }
            let Some(facts) = self.lines.get(&entry.seq).cloned() else {
                continue;
            };
            let sound = match entry.part.as_str() {
                // The swing, hit or miss: a miss's own sound is its strike's (`strike`).
                "blow" => {
                    let Some(melee) = self
                        .manifest
                        .melee_sounds(facts.attack.as_deref(), facts.damage_type.as_deref())
                    else {
                        continue;
                    };
                    melee.swing.clone()
                }
                "missile" | "projectile" | "beam" if facts.is_weapon() => {
                    let Some(ranged) = self.manifest.ranged_sounds(facts.attack.as_deref()) else {
                        continue;
                    };
                    ranged.launch.clone()
                }
                "missile" | "projectile" | "beam" | "glow" if !facts.cast_played => {
                    if entry.part == "glow" && facts.kind != CueKind::Area {
                        continue;
                    }
                    let Some(family) = self.manifest.families.get(&facts.family) else {
                        continue;
                    };
                    // A cast sounding like what lands (a radiant bolt's chime) would be heard
                    // twice for one spell: the landing alone sounds it.
                    let lands = if entry.part == "glow" {
                        &family.area
                    } else {
                        &family.impact
                    };
                    if family.cast == *lands {
                        continue;
                    }
                    let cast = family.cast.clone();
                    if let Some(remembered) = self.lines.get_mut(&entry.seq) {
                        remembered.cast_played = true;
                    }
                    cast
                }
                "rise" if !facts.cast_played => {
                    let Some(family) = self.manifest.families.get(&facts.family) else {
                        continue;
                    };
                    let cast = family.cast.clone();
                    if let Some(remembered) = self.lines.get_mut(&entry.seq) {
                        remembered.cast_played = true;
                    }
                    cast
                }
                "teleport" => self.manifest.teleport.clone(),
                "summon" => self.manifest.summon.clone(),
                _ => continue,
            };
            let anchor = facts
                .actor
                .clone()
                .map_or(Anchor::Pan(0.0), Anchor::Combatant);
            self.push(Play {
                sound,
                at_ms: entry.timed_ms(),
                anchor,
                gain_db: 0.0,
                seq: Some(entry.seq),
                cause: part_cause(&entry.part),
                visual: true,
            });
            // The brief flyby follows the string, before the target's impact.
            if facts.is_weapon()
                && facts
                    .attack
                    .as_ref()
                    .and_then(|id| self.manifest.ranged.get(id))
                    .is_some_and(|kind| matches!(kind.as_str(), "bow" | "crossbow"))
                && matches!(entry.part.as_str(), "missile" | "projectile")
            {
                self.push(Play {
                    sound: "arrow_flight".into(),
                    at_ms: entry.timed_ms() + (entry.duration_ms * 0.35).clamp(40., 160.),
                    anchor: facts
                        .actor
                        .clone()
                        .map_or(Anchor::Pan(0.), Anchor::Combatant),
                    gain_db: 0.,
                    seq: Some(entry.seq),
                    cause: "flight",
                    visual: true,
                });
            }
            let swings = matches!(entry.part.as_str(), "blow" | "missile" | "projectile");
            if swings && facts.is_weapon() && self.shuffle.share() < EFFORT_SHARE {
                let effort = facts
                    .actor
                    .as_deref()
                    .and_then(|id| Some((id.to_owned(), self.voice_of(id)?.effort.clone())));
                if let Some((id, effort)) = effort {
                    self.cry(&id, &effort, entry.timed_ms(), Some(entry.seq), "effort");
                }
            }
        }
    }

    /// The sounds of what landed (`VfxStage::take_landings`): strikes, bursts and glows, each at
    /// its planned moment, and the falls and conditions that wait for a strike.
    pub fn landings(&mut self, landings: &[Landing]) {
        for landing in landings {
            let Some(facts) = self.lines.get(&landing.seq).cloned() else {
                continue;
            };
            let at = Anchor::Point(landing.point);
            match landing.kind {
                LandingKind::Strike => self.strike(&facts, landing),
                LandingKind::Release { .. } => {
                    if let Some(family) = self.manifest.families.get(&facts.family) {
                        let area = family.area.clone();
                        // Align area-spell detonation boom with the expanding burst ring
                        // (~30 ms after release launch) so sound lands within 1-2 frames of flash.
                        let mut detonation = landing.clone();
                        detonation.at_ms += 30.0;
                        self.landed(&area, &detonation, at, 0.0, "release");
                    }
                }
                LandingKind::On => {
                    if facts.kind == CueKind::Condition {
                        continue;
                    }
                    if let Some(family) = self.manifest.families.get(&facts.family) {
                        let on = family.on.clone();
                        self.landed(&on, landing, at, 0.0, "on");
                    }
                }
            }
        }
    }

    fn strike(&mut self, facts: &LineFacts, landing: &Landing) {
        let missed = landing.hit == Some(false);
        // Landings are scheduled before the first animation frame, so a draw
        // can precede the release even while a previous roll is resolving.
        if facts.is_weapon()
            && facts.kind == CueKind::Ranged
            && facts
                .attack
                .as_ref()
                .and_then(|a| self.manifest.ranged.get(a))
                .is_some_and(|c| c == "bow")
            && let Some(actor) = &facts.actor
        {
            self.push(Play {
                sound: "bow_draw".into(),
                at_ms: landing.at_ms - 1_030.,
                anchor: Anchor::Combatant(actor.clone()),
                gain_db: 0.,
                seq: Some(landing.seq),
                cause: "draw",
                visual: true,
            });
        }
        let anchor = Anchor::Point(landing.point);
        let (sound, gain_db) = if facts.is_weapon() && facts.kind == CueKind::Melee {
            let Some(melee) = self
                .manifest
                .melee_sounds(facts.attack.as_deref(), facts.damage_type.as_deref())
            else {
                return;
            };
            (
                if missed {
                    melee.miss.clone()
                } else {
                    melee.hit.clone()
                },
                0.0,
            )
        } else if facts.is_weapon() {
            let Some(ranged) = self.manifest.ranged_sounds(facts.attack.as_deref()) else {
                return;
            };
            (
                if missed {
                    ranged.miss.clone()
                } else {
                    ranged.hit.clone()
                },
                0.0,
            )
        } else {
            let Some(family) = self.manifest.families.get(&facts.family) else {
                return;
            };
            let gain_db = if missed { MISSED_SPELL_DB } else { 0.0 };
            (family.impact.clone(), gain_db + facts.volley_db)
        };
        // An area's burst sounded at its release; its touch on each creature adds no second one.
        if facts.kind != CueKind::Area {
            self.landed(&sound, landing, anchor.clone(), gain_db, "strike");
        }
        if landing.critical && !missed && !facts.critical_sounded {
            let recent = self
                .last_critical_ms
                .is_some_and(|prev| (landing.at_ms - prev).abs() < CRITICAL_STINGER_COOLDOWN_MS);
            if !recent {
                let critical = self.manifest.events.critical.clone();
                self.last_critical_ms = Some(landing.at_ms);
                self.landed(&critical, landing, anchor, 0.0, CRITICAL_CAUSE);
            }
        }
        let Some(target) = &landing.target else {
            return;
        };
        let waiting: Vec<_> = facts
            .after_strike
            .iter()
            .filter(|(id, ..)| id == target)
            .cloned()
            .collect();
        let falls = !waiting.is_empty();
        for (id, sound, cause, decided_ms) in waiting {
            let delay_ms = if sound == self.manifest.events.fall {
                BODY_FALL_CONTACT_MS
            } else {
                AFTER_BLOW_MS
            };
            self.push(Play {
                sound,
                at_ms: landing.at_ms.max(decided_ms) + delay_ms,
                anchor: Anchor::Combatant(id),
                gain_db: 0.0,
                seq: Some(landing.seq),
                cause,
                visual: true,
            });
        }
        if let Some(remembered) = self.lines.get_mut(&landing.seq) {
            remembered.after_strike.retain(|(id, ..)| id != target);
        }
        if missed && facts.is_weapon() && !falls {
            self.reply_to_miss(target, landing);
        }
        if !missed
            && !falls
            && !facts.zero_damage_targets.contains(target)
            && self.shuffle.share() < PAIN_SHARE
            && let Some(pain) = self.voice_of(target).map(|set| set.pain.clone())
        {
            let at_ms = landing.at_ms + PAIN_AFTER_MS;
            self.cry(&target.clone(), &pain, at_ms, Some(landing.seq), "pain");
        }
    }

    fn reply_to_miss(&mut self, target: &str, landing: &Landing) {
        let Some(voice) = self.voice_of(target).cloned() else {
            return;
        };
        let reply = match voice.effort.as_str() {
            "voice_male_effort" => "taunt_male",
            "voice_female_effort" => "taunt_female",
            "voice_humanoid_effort" => "taunt_rough",
            "voice_small_effort" if self.shuffle.share() < 0.45 => "goblin_cackle",
            "voice_small_effort" => "taunt_small",
            "voice_beast_effort" => {
                self.cry(
                    target,
                    "voice_beast_effort",
                    landing.at_ms + REPLY_DELAY_MS,
                    Some(landing.seq),
                    "snarl",
                );
                return;
            }
            "voice_undead_effort" => "undead_moan",
            _ => return,
        };
        self.banter(
            target,
            reply,
            landing.at_ms + REPLY_DELAY_MS,
            landing.seq,
            "retort",
        );
    }

    fn banter(&mut self, id: &str, sound: &str, at_ms: f64, seq: u64, cause: &'static str) {
        if at_ms < self.next_banter_ms
            || self.silent.contains(id)
            || self
                .crying_until
                .get(id)
                .is_some_and(|until| *until > at_ms)
            || !self.manifest.sounds.contains_key(sound)
        {
            return;
        }
        self.cry(id, sound, at_ms, Some(seq), cause);
        self.crying_until.insert(id.to_owned(), at_ms + 1_750.);
        self.next_banter_ms = at_ms + BANTER_GAP_MS;
    }

    fn landed(
        &mut self,
        sound: &str,
        landing: &Landing,
        anchor: Anchor,
        gain_db: f32,
        cause: &'static str,
    ) {
        self.push(Play {
            sound: sound.to_owned(),
            at_ms: landing.at_ms,
            anchor,
            gain_db,
            seq: Some(landing.seq),
            cause,
            visual: true,
        });
    }

    /// A rendered contact. This arrives on the frame the boot actually
    /// lands, so never enqueue a second beat for the other foot here.
    pub fn plant(&mut self, id: &str, start: f64, now_ms: f64, right: bool, at: [f32; 3]) {
        if self
            .boot_routes
            .get(id)
            .is_none_or(|(time, _, _)| *time != start)
        {
            let Some(sound) = self.floor_sound() else {
                return;
            };
            self.boot_routes.insert(id.to_owned(), (start, sound, 0));
        }
        let Some((_, sound, count)) = self.boot_routes.get_mut(id) else {
            return;
        };
        *count += 1;
        let sound = sound.clone();
        let gain_db = self.shuffle.between(-STEP_GAIN_SPREAD_DB, 0.) - if right { 1.4 } else { 0. };
        self.push(Play {
            sound,
            at_ms: now_ms,
            anchor: Anchor::Point(at),
            gain_db,
            seq: None,
            cause: "step",
            visual: true,
        });
    }

    pub fn finish_steps(&mut self, id: &str, start: f64, now_ms: f64, standing: bool) {
        if let Some((time, _, count)) = self.boot_routes.remove(id)
            && time == start
            && standing
            && count >= 3
        {
            self.settle(id, now_ms);
        }
    }

    fn floor_sound(&mut self) -> Option<String> {
        let set = self.ambience.as_ref()?.set();
        let picked = self.shuffle.below(set.footsteps.len());
        self.manifest
            .footsteps
            .get(set.footsteps.get(picked)?)
            .cloned()
    }

    /// A walk by `id` starts at `started_ms` and takes `step_ms` per square. Use both feet on
    /// a long stride and keep one floor surface for the whole move.
    pub fn walk(&mut self, id: &str, started_ms: f64, squares: usize, step_ms: f64) {
        let Some(sound) = self.floor_sound() else {
            return;
        };
        let beast = self
            .voice_of(id)
            .is_some_and(|voice| voice.effort == "voice_beast_effort");
        let sound = if beast && self.manifest.sounds.contains_key("paw_step") {
            "paw_step".to_owned()
        } else {
            sound
        };
        let beats = if step_ms >= 600. { 2 } else { 1 };
        let interval = step_ms / f64::from(beats);
        let count = squares.saturating_mul(beats as usize).min(MOST_STEPS);
        for step in 0..count {
            let gain_db = self.shuffle.between(-STEP_GAIN_SPREAD_DB, 0.0)
                - if step % 2 == 1 { 1.4 } else { 0. };
            self.push(Play {
                sound: sound.clone(),
                at_ms: started_ms + step as f64 * interval,
                anchor: Anchor::Combatant(id.to_owned()),
                gain_db,
                seq: None,
                cause: "step",
                visual: true,
            });
        }
        // A loose buckle as a runner slows, kept well under the last boot.
        if !beast && count >= 3 {
            self.settle(id, started_ms + (count - 1) as f64 * interval);
        }
    }

    fn settle(&mut self, id: &str, at_ms: f64) {
        self.push(Play {
            sound: "gear_settle".into(),
            at_ms: at_ms + 83.,
            anchor: Anchor::Combatant(id.to_owned()),
            gain_db: 0.,
            seq: None,
            cause: "gear",
            visual: true,
        });
    }

    /// The sound of dice moment beat `cue` of roll `seq`, shown at `now_ms`, in the middle: for
    /// the page to play at once (the beat is already on screen). A natural 20's beat is the
    /// critical's one sound: its strike then sounds none of its own.
    pub fn dice(&mut self, seq: u64, cue: DiceCue, now_ms: f64) -> Play {
        let mut crit_suppressed = false;
        if cue == DiceCue::Critical {
            let recent = self
                .last_critical_ms
                .is_some_and(|prev| (now_ms - prev).abs() < CRITICAL_STINGER_COOLDOWN_MS);
            if recent {
                crit_suppressed = true;
            } else {
                self.last_critical_ms = Some(now_ms);
            }
            if let Some(facts) = self.lines.get_mut(&seq) {
                facts.critical_sounded = true;
            }
            self.pending
                .retain(|play| !(play.seq == Some(seq) && play.cause == CRITICAL_CAUSE));
        }
        let sounds = &self.manifest.dice;
        let sound = match cue {
            DiceCue::Throw => &sounds.throw,
            DiceCue::Breath => &sounds.breath,
            DiceCue::Reveal => &sounds.reveal,
            DiceCue::Critical if crit_suppressed => &sounds.reveal,
            DiceCue::Critical => &sounds.critical,
            DiceCue::Fumble => &sounds.fumble,
        };
        Play {
            sound: sound.clone(),
            at_ms: now_ms,
            anchor: Anchor::Pan(0.0),
            gain_db: 0.0,
            seq: Some(seq),
            cause: "dice",
            visual: true,
        }
    }

    /// Schedule the opening's positional calls alongside the rest of the scene.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn scatter(&mut self, calls: Vec<Play>) {
        self.pending.extend(calls);
    }

    /// The sounds due by `now_ms` plus `ahead_ms`, oldest first, with the ambience one-shots due.
    pub fn due(&mut self, now_ms: f64, ahead_ms: f64) -> Vec<Play> {
        let horizon = now_ms + ahead_ms;
        let (mut due, waiting): (Vec<Play>, Vec<Play>) = std::mem::take(&mut self.pending)
            .into_iter()
            .partition(|play| play.at_ms <= horizon);
        self.pending = waiting;
        if let Some(clock) = &mut self.ambience {
            due.extend(clock.due(now_ms, &mut self.shuffle));
        }
        due.sort_by(|left, right| left.at_ms.total_cmp(&right.at_ms));
        due
    }

    /// The category of sound `id`, when the library has it.
    pub fn category(&self, id: &str) -> Option<Category> {
        self.manifest.sounds.get(id).map(|sound| sound.category)
    }

    fn voice_of(&self, id: &str) -> Option<&VoiceSet> {
        let (kind, side) = self.combatants.get(id)?;
        self.manifest.voice_set(id, kind, *side)
    }

    /// A cry by creature `id`, unless it is still crying.
    fn cry(&mut self, id: &str, sound: &str, at_ms: f64, seq: Option<u64>, cause: &'static str) {
        if self
            .crying_until
            .get(id)
            .is_some_and(|until| *until > at_ms)
        {
            return;
        }
        self.crying_until.insert(id.to_owned(), at_ms + CRY_HOLD_MS);
        self.push(Play {
            sound: sound.to_owned(),
            at_ms,
            anchor: Anchor::Combatant(id.to_owned()),
            gain_db: 0.0,
            seq,
            cause,
            visual: matches!(cause, "pain" | "effort"),
        });
    }

    fn queue(
        &mut self,
        sound: &str,
        at_ms: f64,
        anchor: Anchor,
        line: &FeedLine,
        cause: &'static str,
    ) {
        self.push(Play {
            sound: sound.to_owned(),
            at_ms,
            anchor,
            gain_db: 0.0,
            seq: Some(line.seq),
            cause,
            visual: false,
        });
    }

    fn push(&mut self, play: Play) {
        if self.pending.len() < MOST_PENDING {
            self.pending.push(play);
        }
    }
}

/// The log cause of effect part `part`.
fn part_cause(part: &str) -> &'static str {
    match part {
        "blow" => "blow",
        "missile" => "missile",
        "projectile" => "projectile",
        "beam" => "beam",
        "glow" => "glow",
        "teleport" => "teleport",
        "summon" => "summon",
        _ => "part",
    }
}

/// A local minimum in a rigid-body die track near the floor. Tiny edge rolls
/// below 0.6 m/s are already in the continuous tumble recording.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn die_contact(y_mm: [i16; 3]) -> Option<f32> {
    let [before, here, after] = y_mm.map(f32::from);
    let drop = before - here;
    (drop >= 10. && here <= 360. && after >= here).then_some((drop / 70.).min(1.))
}
