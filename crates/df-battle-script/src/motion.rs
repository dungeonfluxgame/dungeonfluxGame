//! `host.motion` (`planning/battle-lua.md`, "Motion cues"): the battle scripts ask the motion
//! database (`df_anim::MotionDatabase`) what a combatant can show and cue a move for the page to
//! play. Every key is checked here against the database's closed sets: a key that names nothing
//! is a Lua error listing the keys that do; a move the combatant's weapon class has no clip for
//! is `nil, reason` ([`MotionRefusalReason`]), so a script falls back.
//!
//! A cue belongs to a feed event (the newest, or the one the script names) and travels in that
//! event's payload under [`MOTION_CUES_FIELD`], so it is checkpointed, replayed and undone with
//! the feed. A cue's take is chosen here, from the battle's seed, the cue's number and the
//! actor, never from the rules' dice: every screen shows the same take and the dice stream is as
//! it would be without a single cue. Motion shows what the rules decided and decides nothing.
use std::{
    collections::BTreeMap,
    fmt,
    path::{Component, Path, PathBuf},
    rc::Rc,
    sync::{Arc, atomic::AtomicBool},
};

use mlua::{IntoLuaMulti, Lua, MultiValue, Table, Value as LuaValue};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use countersplat_ecs::World;
use df_anim::{
    ActionBody, AnimError, CombatMove, DanceMove, GaitMove, MotionAnswer, MotionDatabase,
    MotionDirection, MotionFamily, MotionFit, MotionKind, MotionMove, SpellDirection, SpellEffort,
    SpellHands, SpellMove, SpellQuery, TauntMove, WeaponMove,
};
use df_rig::WeaponClass;

use crate::{
    host_api::{HostState, charge_host_budget, record_host_line},
    limits::{FEED_EVENTS, MAXIMUM_CUE_DELAY_MS, MAXIMUM_CUES_PER_EVENT},
    snapshot::FEED_RESOURCE,
};

/// The field of a feed event's payload that lists its motion cues ([`MotionCue`]).
pub const MOTION_CUES_FIELD: &str = "motions";

/// The ECS components a combatant's id and stat block are read from.
const COMBATANT_COMPONENT: &str = "Combatant";
const STATS_COMPONENT: &str = "Stats";

/// The host's weapons data, as `host.motion` asks it: which weapon class a combatant fights
/// with. The battle host answers from the SRD weapon table and the loadout the page draws;
/// [`TableWeapons`] answers from a plain table.
pub trait WeaponClasses: Send + Sync {
    /// The class of the weapon a combatant with this `Stats` component holds; `None` unarmed.
    fn equipped(&self, stats: &Value) -> Option<WeaponClass>;
    /// The class of weapon `weapon_id` (a rules weapon id, as an attack event names it); `None`
    /// for an id the weapons data lacks (a bite, a spell).
    fn of_weapon(&self, weapon_id: &str) -> Option<WeaponClass>;
}

/// [`WeaponClasses`] from a table of weapon ids: a combatant holds the first weapon its
/// `Stats.attacks` names that the table has.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TableWeapons {
    classes: BTreeMap<String, WeaponClass>,
}

impl TableWeapons {
    /// The table of `classes`, each a weapon id and its class.
    #[must_use]
    pub fn new(classes: impl IntoIterator<Item = (String, WeaponClass)>) -> Self {
        Self {
            classes: classes.into_iter().collect(),
        }
    }
}

impl WeaponClasses for TableWeapons {
    fn equipped(&self, stats: &Value) -> Option<WeaponClass> {
        stats
            .get("attacks")?
            .as_array()?
            .iter()
            .filter_map(|attack| attack.get("weapon")?.as_str())
            .find_map(|weapon_id| self.of_weapon(weapon_id))
    }

    fn of_weapon(&self, weapon_id: &str) -> Option<WeaponClass> {
        self.classes.get(weapon_id).copied()
    }
}

/// What `host.motion` answers from: the loaded motion database and the host's weapons data.
#[derive(Clone)]
pub struct BattleMotions {
    database: Arc<MotionDatabase>,
    weapons: Arc<dyn WeaponClasses>,
}

/// Why a motion database could not be loaded from its files.
#[derive(Debug)]
pub enum MotionLoadError {
    /// The index file could not be read.
    Index {
        path: PathBuf,
        source: std::io::Error,
    },
    /// The index or the clip files it names are not a valid database.
    Database(Box<dyn std::error::Error + Send + Sync>),
}

impl fmt::Display for MotionLoadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Index { path, source } => {
                write!(formatter, "the motion index {}: {source}", path.display())
            }
            Self::Database(error) => write!(formatter, "the motion database: {error}"),
        }
    }
}

impl std::error::Error for MotionLoadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Index { source, .. } => Some(source),
            Self::Database(error) => Some(error.as_ref()),
        }
    }
}

/// The motion database of index file `index` (the file the models manifest names), each clip
/// read from beside it by the index's own `file`. A clip file outside the index's folder, or
/// one that cannot be read, counts as missing.
fn load_motion_database(index: &Path) -> Result<MotionDatabase, MotionLoadError> {
    let bytes = std::fs::read(index).map_err(|source| MotionLoadError::Index {
        path: index.to_path_buf(),
        source,
    })?;
    let folder = index.parent().unwrap_or(Path::new(""));
    MotionDatabase::load(&bytes, |file| {
        let inside = Path::new(file)
            .components()
            .all(|part| matches!(part, Component::Normal(_)));
        inside
            .then(|| std::fs::read(folder.join(file)).ok())
            .flatten()
    })
    .map_err(|error| MotionLoadError::Database(Box::new(error)))
}

impl BattleMotions {
    /// The motion database of index file `index` (the file the models manifest names), each
    /// clip read from beside it by the index's own `file`, with weapons data `weapons`. A clip
    /// file outside the index's folder, or one that cannot be read, counts as missing. Loading
    /// reads every clip: load once and clone (a clone shares the database).
    pub fn load(index: &Path, weapons: Arc<dyn WeaponClasses>) -> Result<Self, MotionLoadError> {
        Ok(Self {
            database: Arc::new(load_motion_database(index)?),
            weapons,
        })
    }

    /// The same database with other weapons data.
    #[must_use]
    pub fn with_weapons(&self, weapons: Arc<dyn WeaponClasses>) -> Self {
        Self {
            database: Arc::clone(&self.database),
            weapons,
        }
    }

    /// The file of each clip of the database, as its index names it (beside the index).
    pub fn clip_files(&self) -> impl Iterator<Item = &str> {
        self.database
            .entries()
            .iter()
            .map(|entry| entry.record().file.as_str())
    }
}

/// Why `host.motion` gave no motion (the second value of a `nil, reason` answer).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MotionRefusalReason {
    /// The battle runs without a motion database.
    NoDatabase,
    /// The database has no clip of the move for the weapon class, nor one for any weapon.
    NoMotion,
    /// The move is a stance or a gait: a figure stands and travels by it.
    NotAnAction,
    /// The move is not an attack a defence can answer.
    NotAnAttack,
    /// The feed holds no event to carry the cue (none yet, or the one named was dropped).
    NoEvent,
    /// The event already carries the most cues one event may.
    CueLimit,
}

impl MotionRefusalReason {
    /// Its key, as Lua is given it.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::NoDatabase => "no_database",
            Self::NoMotion => "no_motion",
            Self::NotAnAction => "not_an_action",
            Self::NotAnAttack => "not_an_attack",
            Self::NoEvent => "no_event",
            Self::CueLimit => "cue_limit",
        }
    }
}

/// One motion cue as a feed event's payload carries it: what a figure is to show, chosen and
/// checked on the server. Times are milliseconds of the page's play clock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MotionCue {
    /// The cue's number: it counts from 1 after each reset, so a reader plays each cue once.
    pub id: u64,
    /// The combatant that moves.
    pub actor: String,
    /// The move's key (`df_anim::MotionMove::key`); `None` on a stop.
    #[serde(rename = "move", default, skip_serializing_if = "Option::is_none")]
    pub motion: Option<String>,
    /// The weapon class the move was answered for; `None` unarmed, and on a stop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weapon_class: Option<WeaponClass>,
    /// The index id of the clip that answered (the take), for a reader that fetches clips.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip: Option<String>,
    /// Which take of the move plays, from 0.
    pub variation: u64,
    /// Whether the move plays round until a stop cue.
    #[serde(rename = "loop")]
    pub looped: bool,
    /// Whether the cue ends the actor's looping move instead of starting one.
    pub stop: bool,
    /// How long after its event is shown the move starts.
    pub delay_ms: u32,
    /// How long the move plays (one round of a looping one); 0 on a stop.
    pub duration_ms: u32,
    /// When the blow lands, the spell leaves or a defence's evasion peaks, from the move's
    /// start; `None` for a move with no such moment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_ms: Option<u32>,
    /// The combatant the move is aimed at, when the script named one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
}

/// The motion cues feed event payload `payload` carries, in the order the scripts gave them.
#[must_use]
pub fn motion_cues(payload: &Value) -> Vec<MotionCue> {
    payload
        .get(MOTION_CUES_FIELD)
        .and_then(Value::as_array)
        .map(|cues| {
            cues.iter()
                .filter_map(|cue| serde_json::from_value(cue.clone()).ok())
                .collect()
        })
        .unwrap_or_default()
}

/// Every key a move can have, in the database's order of kinds.
fn move_keys() -> Vec<String> {
    let combat = CombatMove::ALL.into_iter().map(MotionMove::Combat);
    let weapon = WeaponMove::ALL.into_iter().map(MotionMove::Weapon);
    let gaits = GaitMove::ALL.into_iter().map(MotionMove::Gait);
    let dances = DanceMove::ALL.into_iter().map(MotionMove::Dance);
    let taunts = TauntMove::ALL.into_iter().map(MotionMove::Taunt);
    let spells = SpellMove::ALL.into_iter().map(MotionMove::Spell);
    combat
        .chain(weapon)
        .chain(gaits)
        .chain(dances)
        .chain(taunts)
        .chain(spells)
        .chain([MotionMove::Idle, MotionMove::PainedIdle])
        .map(MotionMove::key)
        .collect()
}

fn unknown_key(what: &str, key: &str, valid: &[impl AsRef<str>]) -> mlua::Error {
    let valid: Vec<&str> = valid.iter().map(AsRef::as_ref).collect();
    mlua::Error::runtime(format!(
        "unknown {what} '{key}'; valid keys: {}",
        valid.join(", ")
    ))
}

/// A weapon class argument: nil is no class (unarmed).
fn weapon_class_of(key: Option<&str>) -> mlua::Result<Option<WeaponClass>> {
    let Some(key) = key else {
        return Ok(None);
    };
    WeaponClass::from_key(key)
        .map(Some)
        .ok_or_else(|| unknown_key("weapon class", key, &WeaponClass::ALL.map(WeaponClass::key)))
}

/// The move a script names: a move's own key, or with `direction` a family's key.
fn move_of(key: &str, direction: Option<&str>) -> mlua::Result<MotionMove> {
    let Some(direction_key) = direction else {
        return MotionMove::from_key(key).ok_or_else(|| unknown_key("move", key, &move_keys()));
    };
    let family = MotionFamily::from_key(key).ok_or_else(|| {
        unknown_key(
            "move family (a move with a direction)",
            key,
            &MotionFamily::ALL.map(MotionFamily::key),
        )
    })?;
    let directed = |direction| MotionMove::directed(family, direction);
    MotionDirection::from_key(direction_key)
        .and_then(directed)
        .ok_or_else(|| {
            let valid: Vec<&str> = MotionDirection::ALL
                .into_iter()
                .filter(|direction| directed(*direction).is_some())
                .map(MotionDirection::key)
                .collect();
            unknown_key(
                &format!("direction of {}", family.key()),
                direction_key,
                &valid,
            )
        })
}

fn body_key(body: ActionBody) -> &'static str {
    match body {
        ActionBody::WholeBody => "whole_body",
        ActionBody::UpperBodyWhenMoving => "upper_body_when_moving",
        ActionBody::OffFeet => "off_feet",
    }
}

fn milliseconds(seconds: f32) -> u32 {
    // A clip is seconds long: the cast cannot overflow, and a negative time is not a time.
    (f64::from(seconds.max(0.0)) * 1000.0).round() as u32
}

/// When `answer`'s blow lands, its spell leaves or its evasion peaks.
fn release_ms(answer: &MotionAnswer<'_>) -> Option<u32> {
    answer.key_moment_s().map(milliseconds)
}

fn refusal(lua: &Lua, reason: MotionRefusalReason) -> mlua::Result<MultiValue> {
    (LuaValue::Nil, reason.key()).into_lua_multi(lua)
}

/// The refusal an answer's error is, or the error itself when it is not one a script handles.
fn refused(error: &AnimError) -> MotionRefusalReason {
    match error {
        AnimError::NotAnAction { .. } => MotionRefusalReason::NotAnAction,
        AnimError::NotAnAttack { .. } => MotionRefusalReason::NotAnAttack,
        _ => MotionRefusalReason::NoMotion,
    }
}

/// The `Stats` component of combatant `id` (null when it has none); `None` when no combatant
/// has the id.
fn combatant_stats(world: &World, id: &str) -> Option<Value> {
    world.entities().into_iter().find_map(|entity| {
        let combatant = world.get_dynamic(entity, COMBATANT_COMPONENT)?;
        (combatant.get("id").and_then(Value::as_str) == Some(id)).then(|| {
            world
                .get_dynamic(entity, STATS_COMPONENT)
                .cloned()
                .unwrap_or(Value::Null)
        })
    })
}

fn stats_of(state: &HostState, id: &str) -> mlua::Result<Value> {
    let world = state
        .world
        .try_borrow()
        .map_err(|_| mlua::Error::runtime("the battle world is in use"))?;
    combatant_stats(&world, id)
        .ok_or_else(|| mlua::Error::runtime(format!("unknown combatant '{id}'")))
}

/// SplitMix64's output step: a well-mixed number from `seed`.
fn mixed(seed: u64) -> u64 {
    let mut mixed = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
    mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    mixed ^ (mixed >> 31)
}

/// The take a cue plays when its script names none: from the battle's seed, the cue's number
/// and the actor, so the same battle shows the same takes and no die is drawn for it.
fn derived_variation(seed: u64, cue: u64, actor: &str) -> u64 {
    // FNV-1a over the actor's id: stable across runs, platforms and builds.
    let actor = actor.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    mixed(mixed(seed ^ actor).wrapping_add(cue))
}

/// What a script may put in a `host.motion.play` spec.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PlaySpec {
    #[serde(rename = "move")]
    motion: String,
    #[serde(default)]
    direction: Option<String>,
    #[serde(default)]
    variation: Option<u64>,
    #[serde(default, rename = "loop")]
    looped: bool,
    #[serde(default)]
    delay_ms: u32,
    #[serde(default)]
    target: Option<String>,
    /// The weapon the move is made with, when it is not the one the actor holds.
    #[serde(default)]
    weapon: Option<String>,
    /// The feed event the cue shows; the newest when left out.
    #[serde(default)]
    event: Option<u64>,
}

/// What a script may put in a `host.motion.spells` query.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct SpellSpec {
    #[serde(default)]
    hands: Option<String>,
    #[serde(default)]
    direction: Option<String>,
    #[serde(default)]
    effort: Option<String>,
    #[serde(default)]
    needs_free_hand: Option<bool>,
}

impl SpellSpec {
    fn query(&self) -> mlua::Result<SpellQuery> {
        let hands = self
            .hands
            .as_deref()
            .map(|key| {
                SpellHands::from_key(key).ok_or_else(|| {
                    unknown_key("spell hands", key, &SpellHands::ALL.map(SpellHands::key))
                })
            })
            .transpose()?;
        let direction = self
            .direction
            .as_deref()
            .map(|key| {
                SpellDirection::from_key(key).ok_or_else(|| {
                    unknown_key(
                        "spell direction",
                        key,
                        &SpellDirection::ALL.map(SpellDirection::key),
                    )
                })
            })
            .transpose()?;
        let effort = self
            .effort
            .as_deref()
            .map(|key| {
                SpellEffort::from_key(key).ok_or_else(|| {
                    unknown_key("spell effort", key, &SpellEffort::ALL.map(SpellEffort::key))
                })
            })
            .transpose()?;
        Ok(SpellQuery {
            hands,
            direction,
            effort,
            needs_free_hand: self.needs_free_hand,
        })
    }
}

/// A spec table as its typed form; a field it does not have is a Lua error naming it.
fn spec_of<T: serde::de::DeserializeOwned>(lua: &Lua, what: &str, spec: Table) -> mlua::Result<T> {
    use mlua::LuaSerdeExt as _;
    lua.from_value(LuaValue::Table(spec))
        .map_err(|error| mlua::Error::runtime(format!("{what}: {error}")))
}

/// Adds `cue` to feed event `event` (the newest when `None`), numbering it, and mirrors the feed
/// into its resource; the cue's number, or why the feed did not take it.
fn attach(
    state: &HostState,
    event: Option<u64>,
    mut cue: MotionCue,
) -> mlua::Result<Result<(MotionCue, u64), MotionRefusalReason>> {
    let mut feed = state.feed.borrow_mut();
    let attached = feed.attach_cue(event, MAXIMUM_CUES_PER_EVENT, |id| {
        cue.id = id;
        serde_json::to_value(&cue).unwrap_or(Value::Null)
    });
    let seq = match attached {
        Ok(seq) => seq,
        Err(reason) => return Ok(Err(reason)),
    };
    let mut world = state
        .world
        .try_borrow_mut()
        .map_err(|_| mlua::Error::runtime("the battle world is in use"))?;
    world
        .try_set_dynamic_resource(FEED_RESOURCE, feed.as_resource())
        .map_err(mlua::Error::runtime)?;
    Ok(Ok((cue, seq)))
}

// The only recorded roll is a stationary crouch. Keep it available to the
// rig preview for diagnosis, but never advertise or play it in a battle.
fn playable(motion: MotionMove) -> bool {
    motion != MotionMove::Combat(CombatMove::RollDodge)
}

/// `host.motion.play(actor, spec)`.
fn play(lua: &Lua, state: &HostState, actor: &str, spec: Table) -> mlua::Result<MultiValue> {
    let spec: PlaySpec = spec_of(lua, "host.motion.play", spec)?;
    let motion = move_of(&spec.motion, spec.direction.as_deref())?;
    if spec.delay_ms > MAXIMUM_CUE_DELAY_MS {
        return Err(mlua::Error::runtime(format!(
            "delay_ms must be 0 to {MAXIMUM_CUE_DELAY_MS}, got {}",
            spec.delay_ms
        )));
    }
    let stats = stats_of(state, actor)?;
    if let Some(target) = &spec.target {
        stats_of(state, target)?;
    }
    let Some(motions) = state.motions.borrow().clone() else {
        return refusal(lua, MotionRefusalReason::NoDatabase);
    };
    if !playable(motion)
        || stats["body"]
            .as_str()
            .is_some_and(|body| body != "humanoid")
    {
        return refusal(lua, MotionRefusalReason::NoMotion);
    }
    let weapon = match &spec.weapon {
        Some(weapon_id) => motions.weapons.of_weapon(weapon_id),
        None => motions.weapons.equipped(&stats),
    };
    let fit = if spec.looped {
        MotionFit::Loop
    } else {
        MotionFit::WholeBody
    };
    let variation = spec.variation.unwrap_or_else(|| {
        derived_variation(state.motion_seed, state.feed.borrow().next_cue(), actor)
    });
    let answer = match motions.database.answer(weapon, motion, fit, variation) {
        Ok(answer) => answer,
        Err(error) => return refusal(lua, refused(&error)),
    };
    if answer.action().is_none() {
        return refusal(lua, MotionRefusalReason::NotAnAction);
    }
    let cue = MotionCue {
        id: 0,
        actor: actor.to_owned(),
        motion: Some(motion.key()),
        weapon_class: weapon,
        clip: Some(answer.record.id.clone()),
        variation: answer.variant as u64,
        looped: spec.looped,
        stop: false,
        delay_ms: spec.delay_ms,
        duration_ms: milliseconds(answer.length_s),
        release_ms: release_ms(&answer),
        target: spec.target,
    };
    let (cue, seq) = match attach(state, spec.event, cue)? {
        Ok(attached) => attached,
        Err(reason) => return refusal(lua, reason),
    };
    record_host_line(
        lua,
        state,
        "motion cue",
        &cue_fields(&cue, seq, answer.takes),
    );
    let facts = lua.create_table()?;
    facts.set("id", cue.id)?;
    facts.set("event", seq)?;
    facts.set("move", motion.key())?;
    facts.set("weapon_class", weapon.map(WeaponClass::key))?;
    facts.set("clip", answer.record.id.as_str())?;
    facts.set("variation", cue.variation)?;
    facts.set("takes", answer.takes)?;
    facts.set("duration_ms", cue.duration_ms)?;
    facts.set("release_ms", cue.release_ms)?;
    facts.set("loops", cue.looped)?;
    facts.set("delay_ms", cue.delay_ms)?;
    facts.into_lua_multi(lua)
}

/// `host.motion.stop(actor)`.
fn stop(lua: &Lua, state: &HostState, actor: &str) -> mlua::Result<MultiValue> {
    stats_of(state, actor)?;
    if state.motions.borrow().is_none() {
        return refusal(lua, MotionRefusalReason::NoDatabase);
    }
    let cue = MotionCue {
        id: 0,
        actor: actor.to_owned(),
        motion: None,
        weapon_class: None,
        clip: None,
        variation: 0,
        looped: false,
        stop: true,
        delay_ms: 0,
        duration_ms: 0,
        release_ms: None,
        target: None,
    };
    match attach(state, None, cue)? {
        Ok((cue, seq)) => {
            record_host_line(lua, state, "motion cue", &cue_fields(&cue, seq, 0));
            true.into_lua_multi(lua)
        }
        Err(reason) => refusal(lua, reason),
    }
}

/// The fields of a cue's `BATTLE motion cue` line.
fn cue_fields(cue: &MotionCue, event: u64, takes: usize) -> Value {
    json!({
        "id": cue.id,
        "event": event,
        "actor": cue.actor,
        "move": cue.motion.as_deref().unwrap_or("-"),
        "class": cue.weapon_class.map_or("-", WeaponClass::key),
        "clip": cue.clip.as_deref().unwrap_or("-"),
        "take": cue.variation,
        "takes": takes,
        "loop": cue.looped,
        "stop": cue.stop,
        "delay_ms": cue.delay_ms,
        "length_ms": cue.duration_ms,
        "release_ms": cue.release_ms.map_or(json!("-"), Value::from),
        "target": cue.target.as_deref().unwrap_or("-"),
    })
}

/// `host.motion.info(weapon_class, move, variation)`.
fn info(
    lua: &Lua,
    motions: &BattleMotions,
    weapon: Option<WeaponClass>,
    motion: MotionMove,
    variation: u64,
) -> mlua::Result<MultiValue> {
    if !playable(motion) {
        return refusal(lua, MotionRefusalReason::NoMotion);
    }
    let answer = match motions
        .database
        .answer(weapon, motion, MotionFit::WholeBody, variation)
    {
        Ok(answer) => answer,
        Err(error) => return refusal(lua, refused(&error)),
    };
    let facts = lua.create_table()?;
    facts.set("move", motion.key())?;
    facts.set("kind", motion.kind().key())?;
    facts.set(
        "weapon_class",
        answer.record.weapon_class.map(WeaponClass::key),
    )?;
    facts.set("clip", answer.record.id.as_str())?;
    facts.set("variation", answer.variant)?;
    facts.set("takes", answer.takes)?;
    facts.set("duration_ms", milliseconds(answer.length_s))?;
    facts.set("release_ms", release_ms(&answer))?;
    facts.set("loops", answer.loops)?;
    facts.set("holds", answer.holds)?;
    facts.set("action", answer.action().is_some())?;
    facts.set("body", body_key(answer.body))?;
    facts.set(
        "defence",
        motion.defence_kind().map(df_anim::DefenceKind::key),
    )?;
    if let Some(shape) = answer.spell {
        let spell = lua.create_table()?;
        spell.set("hands", shape.hands.key())?;
        spell.set("direction", shape.direction.key())?;
        spell.set("effort", shape.effort.key())?;
        spell.set("needs_free_hand", shape.needs_free_hand)?;
        facts.set("spell", spell)?;
    }
    facts.into_lua_multi(lua)
}

/// `host.motion.answers(defender_class, attacker_class, attack_move, variation)`.
fn answers(
    lua: &Lua,
    motions: &BattleMotions,
    classes: (Option<WeaponClass>, Option<WeaponClass>),
    attack: MotionMove,
    variation: u64,
) -> mlua::Result<MultiValue> {
    let (defender, attacker) = classes;
    let database = &motions.database;
    let defences = database
        .answer(attacker, attack, MotionFit::WholeBody, variation)
        .and_then(|attack| database.answers_to(&attack, defender, variation));
    let defences = match defences {
        Ok(defences) => defences,
        Err(error) => return refusal(lua, refused(&error)),
    };
    let listed = lua.create_table()?;
    for defence in defences.into_iter().filter(|d| playable(d.answer.motion)) {
        let entry = lua.create_table()?;
        entry.set("move", defence.answer.motion.key())?;
        entry.set("kind", defence.kind.key())?;
        // Negative when the defence must start before the attack does.
        entry.set(
            "lead_ms",
            (f64::from(defence.lead_s) * 1000.0).round() as i64,
        )?;
        entry.set("duration_ms", milliseconds(defence.answer.length_s))?;
        entry.set("release_ms", release_ms(&defence.answer))?;
        entry.set("takes", defence.answer.takes)?;
        listed.push(entry)?;
    }
    listed.into_lua_multi(lua)
}

/// The `host.motion` table.
pub(crate) fn motion_table(
    lua: &Lua,
    state: &Rc<HostState>,
    budget_exhausted: &Option<Arc<AtomicBool>>,
) -> mlua::Result<Table> {
    let motion = lua.create_table()?;
    let (play_state, play_exhausted) = (Rc::clone(state), budget_exhausted.clone());
    motion.set(
        "play",
        lua.create_function(move |lua, (actor, spec): (String, Table)| {
            charge_host_budget(lua, &play_exhausted, (FEED_EVENTS as u64).saturating_mul(8))?;
            play(lua, &play_state, &actor, spec)
        })?,
    )?;
    let (stop_state, stop_exhausted) = (Rc::clone(state), budget_exhausted.clone());
    motion.set(
        "stop",
        lua.create_function(move |lua, actor: String| {
            charge_host_budget(lua, &stop_exhausted, (FEED_EVENTS as u64).saturating_mul(8))?;
            stop(lua, &stop_state, &actor)
        })?,
    )?;
    let (class_state, class_exhausted) = (Rc::clone(state), budget_exhausted.clone());
    motion.set(
        "weapon_class",
        lua.create_function(move |lua, (actor, weapon): (String, Option<String>)| {
            charge_host_budget(lua, &class_exhausted, 8)?;
            let stats = stats_of(&class_state, &actor)?;
            let Some(motions) = class_state.motions.borrow().clone() else {
                return Ok(None);
            };
            let class = match weapon {
                Some(weapon_id) => motions.weapons.of_weapon(&weapon_id),
                None => motions.weapons.equipped(&stats),
            };
            Ok(class.map(WeaponClass::key))
        })?,
    )?;
    let (moves_state, moves_exhausted) = (Rc::clone(state), budget_exhausted.clone());
    motion.set(
        "moves",
        lua.create_function(
            move |lua, (class, kind): (Option<String>, Option<String>)| {
                charge_host_budget(lua, &moves_exhausted, 64)?;
                let weapon = weapon_class_of(class.as_deref())?;
                let kind = kind
                    .as_deref()
                    .map(|key| {
                        MotionKind::from_key(key).ok_or_else(|| {
                            unknown_key("motion kind", key, &MotionKind::ALL.map(MotionKind::key))
                        })
                    })
                    .transpose()?;
                let Some(motions) = moves_state.motions.borrow().clone() else {
                    return lua.create_table();
                };
                let moves = match kind {
                    Some(kind) => motions.database.moves_of(weapon, kind),
                    None => motions.database.moves(weapon),
                };
                lua.create_sequence_from(
                    moves
                        .into_iter()
                        .filter(|m| playable(*m))
                        .map(MotionMove::key),
                )
            },
        )?,
    )?;
    let (info_state, info_exhausted) = (Rc::clone(state), budget_exhausted.clone());
    motion.set(
        "info",
        lua.create_function(
            move |lua, (class, key, variation): (Option<String>, String, Option<u64>)| {
                charge_host_budget(lua, &info_exhausted, 16)?;
                let weapon = weapon_class_of(class.as_deref())?;
                let motion = move_of(&key, None)?;
                let Some(motions) = info_state.motions.borrow().clone() else {
                    return refusal(lua, MotionRefusalReason::NoDatabase);
                };
                info(lua, &motions, weapon, motion, variation.unwrap_or(0))
            },
        )?,
    )?;
    let (answers_state, answers_exhausted) = (Rc::clone(state), budget_exhausted.clone());
    motion.set(
        "answers",
        lua.create_function(
            move |lua,
                  (defender, attacker, attack, variation): (
                Option<String>,
                Option<String>,
                String,
                Option<u64>,
            )| {
                charge_host_budget(lua, &answers_exhausted, 64)?;
                let classes = (
                    weapon_class_of(defender.as_deref())?,
                    weapon_class_of(attacker.as_deref())?,
                );
                let attack = move_of(&attack, None)?;
                let Some(motions) = answers_state.motions.borrow().clone() else {
                    return refusal(lua, MotionRefusalReason::NoDatabase);
                };
                answers(lua, &motions, classes, attack, variation.unwrap_or(0))
            },
        )?,
    )?;
    let (spells_state, spells_exhausted) = (Rc::clone(state), budget_exhausted.clone());
    motion.set(
        "spells",
        lua.create_function(
            move |lua, (class, query): (Option<String>, Option<Table>)| {
                charge_host_budget(lua, &spells_exhausted, 64)?;
                let weapon = weapon_class_of(class.as_deref())?;
                let query = match query {
                    Some(query) => {
                        spec_of::<SpellSpec>(lua, "host.motion.spells", query)?.query()?
                    }
                    None => SpellQuery::default(),
                };
                let Some(motions) = spells_state.motions.borrow().clone() else {
                    return lua.create_table();
                };
                let spells = motions.database.spells(weapon, &query);
                lua.create_sequence_from(spells.into_iter().map(MotionMove::key))
            },
        )?,
    )?;
    Ok(motion)
}
