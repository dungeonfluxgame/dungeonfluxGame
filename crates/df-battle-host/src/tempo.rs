//! Battle music that follows the fight's tension: the server's tempo engine
//! (`df_tempo::run::TempoRun` over `df_tempo::presentation`) hears the battle's feed events and
//! state, and its director (`df_tempo::cue`) picks the cue from the battle music table
//! (`assets/battle/audio/music.json`, [`table`]). The page only plays the
//! [`MusicView`](df_battlefield::wire::MusicView) it is sent (planning/tempo-engine.md, "Battle
//! music").
//!
//! The run hears battle events as [`BattleImpulse`]s (a hit relative to the target's maximum hit
//! points, a hero bloodied, down or dead, a foe or a boss down, crits and fumbles, big spells, a
//! boss's turn, a heal, the outcome) and settles toward a tension the state sets (the heroes' hit
//! points lost, how even the two sides are, heroes down). The engine's inertia, decay, fatigue and
//! phase hysteresis, and the director's hold margin and minimum dwell, keep the music from
//! flipping on every hit. Every phase change, cue change, hold and stinger is logged as a
//! `BATTLE tempo` line with its time in milliseconds of the run.
//!
//! New variants of a cue are composed in the background under the hard budget of [`compose`].
use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::Value;

use df_battle_script::{BattleSnapshot, FeedEvent};
use df_battlefield::wire::{
    CombatantView, MusicCueView, MusicView, Side, StingerView, music_address,
};
use df_model::checkpoint::ContentReference;
use df_tempo::cue::{CueChoice, CueCondition, CueReason, Playing, decide};
use df_tempo::presentation::TempoPhase;
use df_tempo::run::TempoRun;
use df_types::RevisionLabel;

use crate::routes::{BattleHost, CachePolicy, send_file_cached};
use crate::view::combatant_view;

pub mod compose;
pub mod limits;
pub mod table;

use compose::{ComposedTrack, unix_ms};
use limits::{MAXIMUM_PERMILLE, MAXIMUM_VISIBLE_STINGERS, MUSIC_TABLE_FILE, STINGER_VISIBLE_MS};
use table::{BattleImpulse, MusicTable, MusicTableError, TableCause, music_phase, plain_name};

pub(crate) fn record(line: String) {
    df_observe::record_audit_line("BATTLE", line);
}

/// `battle.state.phase` while the fight runs, and once it is over.
const RUNNING_PHASE: &str = "running";
const ENDED_PHASE: &str = "ended";

/// The weakest a hit's or heal's push gets, in permille of its rule: a scratch still registers.
const MINIMUM_HIT_STRENGTH_PERMILLE: i64 = 250;

/// The music of one level's battle.
pub struct BattleMusic {
    level: String,
    scene: String,
    table: MusicTable,
    conditions: Vec<CueCondition>,
    composed: Vec<ComposedTrack>,
    epoch: u64,
    run: TempoRun,
    /// The newest feed event heard.
    seen_seq: u64,
    /// The feed event a stinger or cue chosen now marks: the event being heard, else the newest.
    marking_seq: u64,
    ended: bool,
    playing: Option<CueState>,
    cue_seq: u64,
    /// The cue last logged as held back by the dwell, so a hold is logged once.
    held: Option<usize>,
    /// The cue the director has wanted in place of the playing one, and since when: a change
    /// waits for the director's `confirm_ms` so a cue that would only last a moment (a peak on
    /// the blow that ends the fight) never starts.
    pending: Option<(usize, u64)>,
    /// The next variant of each pool, by profile id or stinger kind.
    rotation: BTreeMap<String, usize>,
    stingers: VecDeque<Fired>,
    stinger_seq: u64,
    last_stinger_ms: BTreeMap<BattleImpulse, u64>,
}

/// The cue that plays.
#[derive(Debug, Clone)]
struct CueState {
    index: usize,
    since_ms: u64,
    track: String,
    offset_ms: u32,
    loop_ms: u32,
    seq: u64,
    /// The feed event it marks (`marking_seq`).
    at_seq: u64,
}

/// A stinger that fired.
#[derive(Debug, Clone)]
struct Fired {
    seq: u64,
    /// The feed event it marks (`marking_seq`).
    at_seq: u64,
    kind: BattleImpulse,
    track: String,
    gain: f32,
    duck_ms: u32,
    at_ms: u64,
}

/// The battle's state as the tension reads it.
struct Sides<'a> {
    combatants: &'a [CombatantView],
    /// The heroes' mean maximum hit points, 0 without heroes.
    hero_mean_maximum: i64,
}

impl BattleMusic {
    /// The music of `level`'s battle in `scene`, at rest at `now_ms` of its clock.
    pub fn new(
        level: &str,
        scene: &str,
        table: MusicTable,
        now_ms: u64,
    ) -> Result<Self, MusicTableError> {
        let run = new_run(&table, now_ms)?;
        let conditions = table.conditions();
        let mut music = Self {
            level: level.to_owned(),
            scene: scene.to_owned(),
            table,
            conditions,
            composed: Vec::new(),
            epoch: 0,
            run,
            seen_seq: 0,
            marking_seq: 0,
            ended: false,
            playing: None,
            cue_seq: 0,
            held: None,
            pending: None,
            rotation: BTreeMap::new(),
            stingers: VecDeque::new(),
            stinger_seq: 0,
            last_stinger_ms: BTreeMap::new(),
        };
        music.begin_epoch("start", now_ms)?;
        Ok(music)
    }

    /// A new run of the tempo: the battle started, restarted or was sought back.
    fn begin_epoch(&mut self, reason: &str, now_ms: u64) -> Result<(), MusicTableError> {
        self.run = new_run(&self.table, now_ms)?;
        self.epoch = unix_ms().max(self.epoch.saturating_add(1));
        self.seen_seq = 0;
        self.marking_seq = 0;
        self.ended = false;
        self.playing = None;
        self.cue_seq = 0;
        self.held = None;
        self.pending = None;
        self.stingers.clear();
        self.stinger_seq = 0;
        self.last_stinger_ms.clear();
        record(format!(
            "BATTLE tempo epoch level={} epoch={} reason={reason} scene={} at_ms={now_ms}",
            self.level, self.epoch, self.scene
        ));
        Ok(())
    }

    /// A cue the budget could compose a new variant of: the composable profile with the
    /// smallest pool here (the first in the table on a tie), with its prompt and length.
    pub fn compose_wish(&self) -> Option<(String, String, u32)> {
        self.table
            .profiles
            .iter()
            .enumerate()
            .filter_map(|(index, profile)| {
                let compose = profile.compose.as_ref()?;
                Some((self.pool(index).len(), index, profile, compose))
            })
            .min_by_key(|(size, index, _, _)| (*size, *index))
            .map(|(_, _, profile, compose)| {
                (
                    profile.id.clone(),
                    compose.prompt.clone(),
                    compose.length_ms,
                )
            })
    }

    /// Hears `snapshot`'s new events and state at `now_ms` with `composed` in the pools, and
    /// decides the cue. Hearing the same snapshot again changes nothing but the time.
    pub fn observe(&mut self, snapshot: &BattleSnapshot, now_ms: u64, composed: &[ComposedTrack]) {
        if self.composed.len() != composed.len() {
            self.composed = composed.to_vec();
        }
        let newest = snapshot.feed.last().map_or(0, |event| event.seq);
        if newest < self.seen_seq && self.begin_epoch("rewind", now_ms).is_err() {
            return;
        }
        let combatants: Vec<CombatantView> = snapshot
            .combatants
            .iter()
            .filter_map(|combatant| combatant_view(combatant).ok())
            .collect();
        let sides = Sides::of(&combatants);
        let boss_share = self.table.tension.boss_hit_points_permille;
        let fresh: Vec<&FeedEvent> = snapshot
            .feed
            .iter()
            .filter(|event| event.seq > self.seen_seq)
            .collect();
        let target = self.target(snapshot, &sides);
        for event in fresh {
            self.marking_seq = event.seq;
            for (kind, strength) in impulses_of(event, &sides, boss_share) {
                self.impulse(kind, strength, target, now_ms);
            }
        }
        self.seen_seq = self.seen_seq.max(newest);
        self.marking_seq = self.seen_seq;
        if !self.ended
            && let Some(state) = snapshot.state.as_ref()
            && state.get("phase").and_then(Value::as_str) == Some(ENDED_PHASE)
        {
            self.ended = true;
            let outcome = match state.get("winner").and_then(Value::as_str) {
                Some("heroes") => Some(BattleImpulse::Victory),
                Some("enemies") => Some(BattleImpulse::Defeat),
                _ => None,
            };
            if let Some(kind) = outcome {
                self.impulse(kind, MAXIMUM_PERMILLE, target, now_ms);
            }
        }
        let before = self.run.phase();
        if self.run.advance(now_ms, target).is_ok() {
            self.note_phase(before, now_ms);
        }
        self.direct(now_ms);
    }

    /// The tension the tempo settles toward, in permille.
    fn target(&self, snapshot: &BattleSnapshot, sides: &Sides<'_>) -> u16 {
        let rest = self.table.policy.rest_permille;
        let phase = snapshot
            .state
            .as_ref()
            .and_then(|state| state.get("phase"))
            .and_then(Value::as_str);
        if self.ended || phase != Some(RUNNING_PHASE) {
            return rest;
        }
        let tension = self.table.tension;
        let share = |side: Side, value: fn(&CombatantView) -> i64| {
            let total: i64 = sides
                .of_side(side)
                .map(|combatant| combatant.maximum.max(0))
                .sum();
            let part: i64 = sides.of_side(side).map(value).sum();
            if total == 0 { 0 } else { part * 1000 / total }
        };
        let hero_left = share(Side::Heroes, |combatant| {
            combatant.hit_points.clamp(0, combatant.maximum.max(0))
        });
        let foe_left = share(Side::Enemies, |combatant| {
            combatant.hit_points.clamp(0, combatant.maximum.max(0))
        });
        let heroes = sides.of_side(Side::Heroes).count() as i64;
        let heroes_down = sides
            .of_side(Side::Heroes)
            .filter(|combatant| combatant.hit_points <= 0)
            .count() as i64;
        let down_share = if heroes == 0 {
            0
        } else {
            heroes_down * 1000 / heroes
        };
        let loss = 1000 - hero_left;
        // Even and both worn down is a nail-biter; even at full health is only the start.
        let closeness =
            (1000 - (hero_left - foe_left).abs()) * (1000 - hero_left.min(foe_left)) / 1000;
        let weighted = |weight: u16, value: i64| i64::from(weight) * value / 1000;
        let raised = i64::from(rest)
            + i64::from(tension.combat_permille)
            + weighted(tension.hero_loss_permille, loss)
            + weighted(tension.closeness_permille, closeness)
            + weighted(tension.heroes_down_permille, down_share);
        u16::try_from(raised.clamp(
            i64::from(rest),
            i64::from(tension.maximum_permille.max(rest)),
        ))
        .unwrap_or(rest)
    }

    /// Pushes the tempo by `kind`'s rule at `strength` permille and fires its stinger.
    fn impulse(&mut self, kind: BattleImpulse, strength: u16, target: u16, now_ms: u64) {
        if let Some(rule) = self.table.impulse(kind).copied() {
            let push = i64::from(rule.impulse_permille) * i64::from(strength.min(MAXIMUM_PERMILLE))
                / i64::from(MAXIMUM_PERMILLE);
            let push = i16::try_from(push).unwrap_or(0);
            let before = self.run.phase();
            if self
                .run
                .impulse(kind.key(), push, rule.release, target, now_ms)
                .is_ok()
            {
                record(format!(
                    "BATTLE tempo impulse level={} epoch={} kind={} push={push} intensity={} \
target={target} at_ms={now_ms}",
                    self.level,
                    self.epoch,
                    kind.key(),
                    self.run.intensity(),
                ));
                self.note_phase(before, now_ms);
            }
        }
        self.fire_stinger(kind, now_ms);
    }

    fn fire_stinger(&mut self, kind: BattleImpulse, now_ms: u64) {
        let Some(stinger) = self.table.stinger(kind) else {
            return;
        };
        let always = matches!(kind, BattleImpulse::Victory | BattleImpulse::Defeat);
        let gap_open = self
            .last_stinger_ms
            .get(&kind)
            .is_none_or(|last| now_ms.saturating_sub(*last) >= self.table.director.stinger_gap_ms);
        if !always && !gap_open {
            return;
        }
        let tracks = stinger.tracks.clone();
        let (gain, duck_ms) = (f32::from(stinger.volume_percent) / 100.0, stinger.duck_ms);
        let Some(track) = self.next_variant(kind.key(), &tracks) else {
            return;
        };
        self.stinger_seq += 1;
        self.last_stinger_ms.insert(kind, now_ms);
        record(format!(
            "BATTLE tempo stinger level={} epoch={} seq={} kind={} track={track} duck_ms={duck_ms} \
at_ms={now_ms}",
            self.level,
            self.epoch,
            self.stinger_seq,
            kind.key(),
        ));
        if self.stingers.len() == MAXIMUM_VISIBLE_STINGERS {
            self.stingers.pop_front();
        }
        self.stingers.push_back(Fired {
            seq: self.stinger_seq,
            at_seq: self.marking_seq,
            kind,
            track,
            gain,
            duck_ms,
            at_ms: now_ms,
        });
    }

    fn note_phase(&self, before: TempoPhase, now_ms: u64) {
        let after = self.run.phase();
        if after != before {
            record(format!(
                "BATTLE tempo phase level={} epoch={} from={} to={} intensity={} target={} \
at_ms={now_ms}",
                self.level,
                self.epoch,
                music_phase(before).key(),
                music_phase(after).key(),
                self.run.intensity(),
                self.run.target(),
            ));
        }
    }

    /// The director's decision at `now_ms`, carried out.
    fn direct(&mut self, now_ms: u64) {
        let ready: Vec<bool> = (0..self.table.profiles.len())
            .map(|index| !self.pool(index).is_empty())
            .collect();
        let interrupts: Vec<bool> = self
            .table
            .profiles
            .iter()
            .map(|profile| profile.interrupts)
            .collect();
        let playing = self.playing.as_ref().map(|cue| Playing {
            index: cue.index,
            since_ms: cue.since_ms,
        });
        let (base, rules) = (self.table.base_index(), self.table.cue_rules());
        let moment = self.run.moment(now_ms);
        let decision = decide(
            &self.conditions,
            base,
            rules,
            &moment,
            playing,
            &ready,
            &interrupts,
        );
        match decision.choice {
            CueChoice::Switch(reason) => {
                self.held = None;
                let since = match self.pending {
                    Some((index, since)) if index == decision.wanted => since,
                    _ => now_ms,
                };
                self.pending = Some((decision.wanted, since));
                let confirmed = reason == CueReason::Start
                    || interrupts[decision.wanted]
                    || now_ms.saturating_sub(since) >= self.table.director.confirm_ms;
                if confirmed {
                    self.pending = None;
                    self.start_cue(decision.wanted, reason, now_ms);
                }
            }
            CueChoice::Hold { until_ms } => {
                if self.held != Some(decision.wanted) {
                    self.held = Some(decision.wanted);
                    record(format!(
                        "BATTLE tempo hold level={} epoch={} wanted={} playing={} \
until_ms={until_ms} at_ms={now_ms}",
                        self.level,
                        self.epoch,
                        self.table.profiles[decision.wanted].id,
                        self.playing
                            .as_ref()
                            .map_or("none", |cue| self.table.profiles[cue.index].id.as_str()),
                    ));
                }
            }
            CueChoice::Keep(_) | CueChoice::Skip => {
                self.held = None;
                self.pending = None;
            }
        }
    }

    fn start_cue(&mut self, index: usize, reason: CueReason, now_ms: u64) {
        let pool = self.pool(index);
        let id = self.table.profiles[index].id.clone();
        let Some(track) = self.next_variant(&id, &pool) else {
            return;
        };
        let loop_ms = self.loop_ms(&track);
        let previous = self.playing.take();
        // Beat-aligned layers of one loop length keep the bar's place across a change.
        let offset_ms = previous
            .as_ref()
            .filter(|cue| loop_ms > 0 && cue.loop_ms == loop_ms)
            .map_or(0, |cue| {
                let played = now_ms.saturating_sub(cue.since_ms);
                u32::try_from((u64::from(cue.offset_ms) + played) % u64::from(loop_ms)).unwrap_or(0)
            });
        self.cue_seq += 1;
        let profile = &self.table.profiles[index];
        record(format!(
            "BATTLE tempo cue level={} epoch={} seq={} profile={} track={track} reason={} \
offset_ms={offset_ms} crossfade_ms={} previous={} played_ms={} phase={} intensity={} \
at_ms={now_ms}",
            self.level,
            self.epoch,
            self.cue_seq,
            profile.id,
            reason_key(reason),
            profile.crossfade_ms,
            previous
                .as_ref()
                .map_or("none", |cue| self.table.profiles[cue.index].id.as_str()),
            previous
                .as_ref()
                .map_or(0, |cue| now_ms.saturating_sub(cue.since_ms)),
            music_phase(self.run.phase()).key(),
            self.run.intensity(),
        ));
        self.playing = Some(CueState {
            index,
            since_ms: now_ms,
            track,
            offset_ms,
            loop_ms,
            seq: self.cue_seq,
            at_seq: self.marking_seq,
        });
    }

    /// The tracks of profile `index` here: its scene pool and its composed variants.
    fn pool(&self, index: usize) -> Vec<String> {
        let Some(profile) = self.table.profiles.get(index) else {
            return Vec::new();
        };
        profile
            .pool(&self.scene)
            .iter()
            .cloned()
            .chain(
                self.composed
                    .iter()
                    .filter(|track| track.profile == profile.id)
                    .map(|track| track.id.clone()),
            )
            .collect()
    }

    /// The next of `tracks` for the pool named `key`, in turn.
    fn next_variant(&mut self, key: &str, tracks: &[String]) -> Option<String> {
        if tracks.is_empty() {
            return None;
        }
        let turn = self.rotation.entry(key.to_owned()).or_default();
        let track = tracks[*turn % tracks.len()].clone();
        *turn = turn.wrapping_add(1);
        Some(track)
    }

    fn loop_ms(&self, track: &str) -> u32 {
        self.table.track(track).map_or(0, |track| track.loop_ms)
    }

    /// The music as the page plays it at `now_ms`.
    pub fn view(&self, now_ms: u64) -> MusicView {
        let cue = self.playing.as_ref().map(|cue| {
            let profile = &self.table.profiles[cue.index];
            MusicCueView {
                seq: cue.seq,
                profile: profile.id.clone(),
                track: cue.track.clone(),
                address: music_address(&cue.track),
                offset_ms: cue.offset_ms,
                elapsed_ms: now_ms.saturating_sub(cue.since_ms),
                loop_ms: cue.loop_ms,
                looping: profile.looping,
                crossfade_ms: profile.crossfade_ms,
                gain: f32::from(profile.volume_percent) / 100.0,
                at_seq: cue.at_seq,
            }
        });
        let stingers = self
            .stingers
            .iter()
            .filter(|fired| now_ms.saturating_sub(fired.at_ms) <= STINGER_VISIBLE_MS)
            .map(|fired| StingerView {
                seq: fired.seq,
                kind: fired.kind.key().to_owned(),
                track: fired.track.clone(),
                address: music_address(&fired.track),
                gain: fired.gain,
                age_ms: now_ms.saturating_sub(fired.at_ms),
                duck_ms: fired.duck_ms,
                at_seq: fired.at_seq,
            })
            .collect();
        MusicView {
            epoch: self.epoch,
            phase: music_phase(self.run.phase()),
            intensity: f32::from(self.run.intensity()) / 1000.0,
            cue,
            stingers,
        }
    }
}

fn reason_key(reason: CueReason) -> &'static str {
    match reason {
        CueReason::Wanted => "wanted",
        CueReason::Margin => "margin",
        CueReason::Start => "start",
        CueReason::Changed => "changed",
    }
}

/// A tempo at rest under `table`'s policy.
fn new_run(table: &MusicTable, now_ms: u64) -> Result<TempoRun, MusicTableError> {
    let invalid = || MusicTableError::Invalid {
        cause: TableCause::InvalidPolicy,
    };
    let label = |text| RevisionLabel::new(Some(text)).map_err(|_| invalid());
    let reference = ContentReference {
        package: label("battle")?,
        entry: label("music")?,
    };
    TempoRun::new(
        table.policy.presentation(),
        table.policy.momentum_deadband_permille,
        table.policy.rest_permille,
        reference,
        now_ms,
    )
    .map_err(|_| invalid())
}

impl<'a> Sides<'a> {
    fn of(combatants: &'a [CombatantView]) -> Self {
        let heroes: Vec<i64> = combatants
            .iter()
            .filter(|combatant| combatant.side == Side::Heroes)
            .map(|combatant| combatant.maximum)
            .collect();
        let hero_mean_maximum = if heroes.is_empty() {
            0
        } else {
            heroes.iter().sum::<i64>() / heroes.len() as i64
        };
        Self {
            combatants,
            hero_mean_maximum,
        }
    }

    fn of_side(&self, side: Side) -> impl Iterator<Item = &'a CombatantView> + use<'a> {
        self.combatants
            .iter()
            .filter(move |combatant| combatant.side == side)
    }

    fn get(&self, id: &str) -> Option<&'a CombatantView> {
        self.combatants.iter().find(|combatant| combatant.id == id)
    }

    /// Whether `combatant` is a boss: a foe of at least `share` permille of the heroes' mean
    /// maximum hit points.
    fn is_boss(&self, combatant: &CombatantView, share: u16) -> bool {
        combatant.side == Side::Enemies
            && self.hero_mean_maximum > 0
            && combatant.maximum * 1000 >= self.hero_mean_maximum * i64::from(share)
    }
}

/// What feed event `event` does to the music: impulses with their strength in permille. The
/// event names and fields are the Lua rules' protocol (`assets/battle/rules/`).
fn impulses_of(event: &FeedEvent, sides: &Sides<'_>, boss_share: u16) -> Vec<(BattleImpulse, u16)> {
    let payload = &event.payload;
    let number = |key: &str| payload.get(key).and_then(Value::as_i64);
    let flag = |key: &str| payload.get(key).and_then(Value::as_bool) == Some(true);
    let combatant = |key: &str| {
        payload
            .get(key)
            .and_then(Value::as_str)
            .and_then(|id| sides.get(id))
    };
    let full = MAXIMUM_PERMILLE;
    // A hit or a heal pushes as hard as its share of the combatant's maximum hit points.
    let share_of = |amount: i64, combatant: &CombatantView| {
        let share = (amount * 1000 / combatant.maximum.max(1))
            .clamp(MINIMUM_HIT_STRENGTH_PERMILLE, i64::from(full));
        u16::try_from(share).unwrap_or(full)
    };
    match event.name.as_str() {
        "battle_start" => vec![(BattleImpulse::BattleStart, full)],
        "round_start" => vec![(BattleImpulse::RoundStart, full)],
        "attack_roll" if flag("critical") => vec![(BattleImpulse::Critical, full)],
        "attack_roll" if !flag("hit") && number("kept") == Some(1) => {
            vec![(BattleImpulse::Fumble, full)]
        }
        "damage" => {
            let Some(target) = combatant("target") else {
                return Vec::new();
            };
            let maximum = target.maximum.max(1);
            let (before, after) = (
                number("hp_before").unwrap_or(target.hit_points),
                number("hp_after").unwrap_or(target.hit_points),
            );
            let strength = share_of(number("total").unwrap_or(0), target);
            let fell = before > 0 && after <= 0;
            let mut heard = Vec::new();
            if target.side == Side::Heroes {
                heard.push((BattleImpulse::HitOnHero, strength));
                if before * 2 > maximum && after * 2 <= maximum && after > 0 {
                    heard.push((BattleImpulse::HeroBloodied, full));
                }
                if fell {
                    heard.push((BattleImpulse::HeroDown, full));
                }
            } else {
                heard.push((BattleImpulse::HitOnFoe, strength));
                if fell {
                    heard.push((BattleImpulse::FoeDown, full));
                    if sides.is_boss(target, boss_share) {
                        heard.push((BattleImpulse::BossDown, full));
                    }
                }
            }
            heard
        }
        "died" if combatant("who").is_some_and(|who| who.side == Side::Heroes) => {
            vec![(BattleImpulse::HeroDead, full)]
        }
        "spell_cast" if number("level").is_some_and(|level| level >= 3) => {
            vec![(BattleImpulse::BigSpell, full)]
        }
        "turn_start" if combatant("who").is_some_and(|who| sides.is_boss(who, boss_share)) => {
            vec![(BattleImpulse::BossTurn, full)]
        }
        "healed" => match combatant("who") {
            Some(who) if who.side == Side::Heroes => vec![(
                BattleImpulse::Heal,
                share_of(number("amount").unwrap_or(0), who),
            )],
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

/// Reads the battle music table in `assets_directory`; logged either way. `None` when there is
/// none or it is refused: the battle then plays without music.
pub fn read_table(assets_directory: &std::path::Path) -> Option<MusicTable> {
    let path = assets_directory.join(MUSIC_TABLE_FILE);
    match MusicTable::read(&path) {
        Ok(table) => {
            record(format!(
                "BATTLE tempo table loaded profiles={} tracks={} stingers={} version={}",
                table.profiles.len(),
                table.tracks.len(),
                table.stingers.len(),
                table.version
            ));
            Some(table)
        }
        Err(error) => {
            record(format!(
                "BATTLE tempo table refused error={:?}",
                error.to_string()
            ));
            None
        }
    }
}

/// The containment root and file of music track `track`: the table's, else the composed pool's.
fn track_path(assets_directory: &std::path::Path, track: &str) -> Option<(PathBuf, PathBuf)> {
    let table_path = assets_directory.join(MUSIC_TABLE_FILE);
    let from_table = MusicTable::read(&table_path).ok().and_then(|table| {
        let directory = table_path.parent()?;
        let path = table.track_file(directory, track)?;
        let music_root = directory.join(&table.music_directory);
        let allowed_base = if table.music_directory == table::SHIPPED_MUSIC_DIRECTORY {
            assets_directory.parent().unwrap_or(assets_directory)
        } else {
            directory
        };
        let canonical_base = std::fs::canonicalize(allowed_base).ok()?;
        let canonical_root = std::fs::canonicalize(&music_root).ok()?;
        if !canonical_root.starts_with(&canonical_base) {
            return None;
        }
        Some((canonical_root, path))
    });
    from_table.or_else(|| {
        compose::installed().and_then(|composer| {
            let path = composer.track_file(track)?;
            Some((composer.directory().to_path_buf(), path))
        })
    })
}

/// `GET` a music track by id ([`df_battlefield::wire::path::MUSIC_FILE`]).
pub(crate) async fn music_file(
    State(host): State<Arc<BattleHost>>,
    Path(track): Path<String>,
    headers: axum::http::HeaderMap,
) -> Response {
    if !plain_name(&track) {
        record(format!(
            "BATTLE music file refused track={track:?} reason=invalid"
        ));
        return StatusCode::BAD_REQUEST.into_response();
    }
    let assets = host.assets_directory().to_path_buf();
    let wanted = track.clone();
    let found = tokio::task::spawn_blocking(move || track_path(&assets, &wanted)).await;
    match found {
        Ok(Some((root, path))) => {
            let file = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            send_file_cached(root, path, &file, CachePolicy::StaticAsset, &headers).await
        }
        Ok(None) => {
            record(format!(
                "BATTLE music file refused track={track} reason=unknown"
            ));
            StatusCode::NOT_FOUND.into_response()
        }
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}
