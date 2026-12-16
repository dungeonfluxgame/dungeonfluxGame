//! Scene-plate visual strategy, camera vocabulary, render-trigger policy, and continuity decisions.

use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use df_playground::scene::VisualDisplayMode;

use super::cache::is_existing_media_picture;
use super::slot::PlateSlot;
use crate::imagegen::Aspect;
use crate::imagegen::model::PictureSize;
use crate::media_library::media_directory;
use crate::narrative::{MusicMood, clean_phrase};
use crate::state::AppState;
use crate::world::atlas::{CachedPlate, RoomState};

/// TV banner shown while the opening scene plate is rendering.
pub(in crate::narrative) const PAINTING_SCENE_TITLE: &str = "Painting the scene...";
/// TV banner shown while a subsequent turn's scene plate is rendering.
pub(in crate::narrative) const UPDATING_SCENE_TITLE: &str = "Updating the scene...";
/// Native OpenAI/Codex landscape dimensions (`1536x1024` = `3:2`) so delivered plates match
/// requested framing without reshaping or distortion.
const NATIVE_LANDSCAPE_WIDTH_PX: u32 = 1_536;
const NATIVE_LANDSCAPE_HEIGHT_PX: u32 = 1_024;
/// Default cooldown turns when staying in the same location (`DF_SCENE_PLATE_COOLDOWN_TURNS`).
const DEFAULT_SCENE_PLATE_COOLDOWN_TURNS: u64 = 1;
/// Default periodic refresh cadence in turns (`DF_SCENE_PLATE_CADENCE_TURNS`; `0` disables forced
/// periodic refreshes while still rendering on location changes and explicit model requests).
const DEFAULT_SCENE_PLATE_CADENCE_TURNS: u64 = 3;
/// Default minimum elapsed seconds before an automatic same-location plate refresh triggers
/// (`DF_SCENE_PLATE_INTERVAL_SECS`; `0` disables time-based periodic refreshes; `ALPHA-059`).
const DEFAULT_SCENE_PLATE_INTERVAL_SECS: u64 = 60;
/// Default idle-table cutoff in seconds after which wall-clock scene-plate refreshes pause so
/// abandoned tables never burn image credits (`DF_SCENE_PLATE_IDLE_CUTOFF_SECS`; `0` disables;
/// `ALPHA-067`).
const DEFAULT_SCENE_PLATE_IDLE_CUTOFF_SECS: u64 = 300;
/// Environment variable overriding same-location scene-plate cooldown turns (default `1`).
const SCENE_PLATE_COOLDOWN_TURNS_ENV: &str = "DF_SCENE_PLATE_COOLDOWN_TURNS";
/// Environment variable overriding periodic scene-plate refresh cadence turns (default `3`).
const SCENE_PLATE_CADENCE_TURNS_ENV: &str = "DF_SCENE_PLATE_CADENCE_TURNS";
/// Environment variable overriding time-based scene-plate refresh interval in seconds
/// (default `60`, `0` disables).
const SCENE_PLATE_INTERVAL_SECS_ENV: &str = "DF_SCENE_PLATE_INTERVAL_SECS";
/// Environment variable overriding the idle-table cutoff for wall-clock plate refreshes in
/// seconds (default `300`, `0` disables; `ALPHA-067`).
const SCENE_PLATE_IDLE_CUTOFF_SECS_ENV: &str = "DF_SCENE_PLATE_IDLE_CUTOFF_SECS";
/// Environment variable toggling background SAM3 plate scanning (default `true`).
const SCENE_SAM3_ENABLED_ENV: &str = "DF_SCENE_SAM3_ENABLED";
/// Environment variable selecting the TV scene visual pipeline strategy (default `composition`).
pub const SCENE_VISUAL_STRATEGY_VARIABLE: &str = "DF_SCENE_VISUAL_STRATEGY";

/// High-level TV scene visual rendering strategy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SceneVisualStrategy {
    /// A-Tier storybook strategy: environment-only background plates with zero characters baked
    /// in, paired with foreground character cutouts.
    #[default]
    Composition,
    /// B-Tier strategy: full-screen reference-conditioned multi-character scene plates with SAM3
    /// speaker scanning.
    FullScreenReference,
}

impl SceneVisualStrategy {
    /// Canonical snake_case identifier for logs and telemetry.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Composition => "composition",
            Self::FullScreenReference => "full_screen_reference",
        }
    }

    /// Returns `true` when the A-Tier environment-only composition strategy is active.
    #[must_use]
    pub const fn is_composition(self) -> bool {
        matches!(self, Self::Composition)
    }
}

/// Pure resolver mapping `DF_SCENE_VISUAL_STRATEGY` values to [`SceneVisualStrategy`].
/// Defaults to [`SceneVisualStrategy::Composition`] when unset, blank, or unrecognized.
#[must_use]
pub fn scene_visual_strategy_from_str(raw: Option<&str>) -> SceneVisualStrategy {
    match raw.map(|text| text.trim().to_ascii_lowercase()).as_deref() {
        Some("composition" | "storybook" | "a") => SceneVisualStrategy::Composition,
        Some("full_screen_reference" | "full_screen" | "fullscreen" | "reference" | "b") => {
            SceneVisualStrategy::FullScreenReference
        }
        _ => SceneVisualStrategy::Composition,
    }
}

const STRATEGY_OVERRIDE_ENV: u8 = 0;
const STRATEGY_OVERRIDE_COMPOSITION: u8 = 1;
const STRATEGY_OVERRIDE_FULL_SCREEN: u8 = 2;

static RUNTIME_VISUAL_STRATEGY_OVERRIDE: AtomicU8 = AtomicU8::new(STRATEGY_OVERRIDE_ENV);

/// Updates the live runtime override for `visuals.composition_stage` so all scene-plate strategy
/// checks reflect toggle mutations immediately without restarting the host.
pub(crate) fn set_runtime_composition_stage(enabled: bool) {
    RUNTIME_VISUAL_STRATEGY_OVERRIDE.store(
        if enabled {
            STRATEGY_OVERRIDE_COMPOSITION
        } else {
            STRATEGY_OVERRIDE_FULL_SCREEN
        },
        Ordering::Relaxed,
    );
}

/// Resolves the active [`SceneVisualStrategy`] from any live runtime toggle override first,
/// falling back to [`SCENE_VISUAL_STRATEGY_VARIABLE`] in the environment (defaulting to
/// [`SceneVisualStrategy::Composition`]).
#[must_use]
pub fn scene_visual_strategy_from_env() -> SceneVisualStrategy {
    match RUNTIME_VISUAL_STRATEGY_OVERRIDE.load(Ordering::Relaxed) {
        STRATEGY_OVERRIDE_COMPOSITION => SceneVisualStrategy::Composition,
        STRATEGY_OVERRIDE_FULL_SCREEN => SceneVisualStrategy::FullScreenReference,
        _ => scene_visual_strategy_from_str(
            crate::environment::text(SCENE_VISUAL_STRATEGY_VARIABLE).as_deref(),
        ),
    }
}

/// Resolves the active [`SceneVisualStrategy`] for `app`, honoring the live
/// `visuals.composition_stage` toggle over the startup environment default.
#[must_use]
pub(crate) fn scene_visual_strategy_for_state(app: &AppState) -> SceneVisualStrategy {
    let env_default = scene_visual_strategy_from_str(
        crate::environment::text(SCENE_VISUAL_STRATEGY_VARIABLE).as_deref(),
    );
    if app
        .toggles()
        .is_enabled("visuals.composition_stage", env_default.is_composition())
    {
        SceneVisualStrategy::Composition
    } else {
        SceneVisualStrategy::FullScreenReference
    }
}

/// Builds the descriptive TV status pill shown while transitioning to a new location (`ALPHA-155`).
/// Falls back to `"Moving to new location"` when `location` is empty.
pub(in crate::narrative) fn moving_to_scene_title(location: &str) -> String {
    let clean = clean_phrase(location);
    if clean.is_empty() {
        "Moving to new location".to_owned()
    } else {
        format!("Moving to {clean}")
    }
}

/// Native OpenAI/Codex landscape aspect (`1536x1024` -> `3:2`) so delivered plates never distort.
pub(in crate::narrative) fn native_plate_aspect() -> Aspect {
    PictureSize::new(NATIVE_LANDSCAPE_WIDTH_PX, NATIVE_LANDSCAPE_HEIGHT_PX)
        .ok()
        .and_then(Aspect::of_size)
        .unwrap_or(Aspect::WIDE)
}

/// Square `1:1` framing used for fast living-storyboard beat inset panels.
pub(super) fn square_inset_aspect() -> Aspect {
    Aspect::new(1, 1).unwrap_or(Aspect::PORTRAIT)
}

/// Returns `true` when `camera_shot` is an intimate, detail, two-shot, or heroic action beat
/// suited for a fast `1:1` storyboard inset panel rather than replacing the whole room anchor.
pub(in crate::narrative) const fn is_beat_inset_shot(camera_shot: CameraShot) -> bool {
    matches!(
        camera_shot,
        CameraShot::TightDramatic
            | CameraShot::DetailInsert
            | CameraShot::TwoShot
            | CameraShot::LowAngleHeroic
    )
}

/// Pure decision helper: whether a turn should render a fast `1:1` living-storyboard Beat Inset
/// panel instead of re-rendering the entire `3:2` room anchor plate.
///
/// Always returns `false` in [`VisualDisplayMode::FullFrame`] (preserving full-frame display
/// plates with zero behavior change) and whenever the party enters a new room or has no anchor
/// plate yet.
pub(in crate::narrative) const fn should_render_beat_inset(
    mode: VisualDisplayMode,
    location_changed: bool,
    has_room_anchor: bool,
    camera_shot: CameraShot,
    model_requested: bool,
) -> bool {
    mode.is_collage()
        && !location_changed
        && has_room_anchor
        && (is_beat_inset_shot(camera_shot) || model_requested)
}

/// Pure decision helper wrapping [`should_render_clock_plate`] with visual display mode awareness:
/// skips 60s background clock room re-renders whenever a collage mode is active so the room anchor
/// stays rock-solid and background image spend drops sharply.
pub(in crate::narrative) fn should_render_clock_plate_for_mode(
    mode: VisualDisplayMode,
    policy: ScenePlatePolicy,
    elapsed_since_last_plate: Option<Duration>,
    idle_since_last_activity: Duration,
    render_in_flight: bool,
    has_seated_players: bool,
) -> bool {
    if mode.is_collage() {
        return false;
    }
    should_render_clock_plate(
        policy,
        elapsed_since_last_plate,
        idle_since_last_activity,
        render_in_flight,
        has_seated_players,
    )
}

/// Runtime scene-plate policy loaded from environment variables on each turn so restarting a
/// container with updated env vars immediately changes cadence, cooldown, interval, or SAM3
/// behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::narrative) struct ScenePlatePolicy {
    pub(in crate::narrative) cooldown_turns: u64,
    pub(in crate::narrative) cadence_turns: u64,
    pub(in crate::narrative) interval_secs: u64,
    pub(in crate::narrative) idle_cutoff_secs: u64,
    pub(in crate::narrative) sam3_enabled: bool,
}

impl Default for ScenePlatePolicy {
    fn default() -> Self {
        Self {
            cooldown_turns: DEFAULT_SCENE_PLATE_COOLDOWN_TURNS,
            cadence_turns: DEFAULT_SCENE_PLATE_CADENCE_TURNS,
            interval_secs: DEFAULT_SCENE_PLATE_INTERVAL_SECS,
            idle_cutoff_secs: DEFAULT_SCENE_PLATE_IDLE_CUTOFF_SECS,
            sam3_enabled: true,
        }
    }
}

impl ScenePlatePolicy {
    pub(in crate::narrative) fn from_environment() -> Self {
        let cooldown_turns = crate::environment::text(SCENE_PLATE_COOLDOWN_TURNS_ENV)
            .and_then(|raw| raw.parse::<u64>().ok())
            .unwrap_or(DEFAULT_SCENE_PLATE_COOLDOWN_TURNS);
        let cadence_turns = crate::environment::text(SCENE_PLATE_CADENCE_TURNS_ENV)
            .and_then(|raw| raw.parse::<u64>().ok())
            .unwrap_or(DEFAULT_SCENE_PLATE_CADENCE_TURNS);
        let interval_secs = crate::environment::text(SCENE_PLATE_INTERVAL_SECS_ENV)
            .and_then(|raw| raw.parse::<u64>().ok())
            .unwrap_or(DEFAULT_SCENE_PLATE_INTERVAL_SECS);
        let idle_cutoff_secs = crate::environment::text(SCENE_PLATE_IDLE_CUTOFF_SECS_ENV)
            .and_then(|raw| raw.parse::<u64>().ok())
            .unwrap_or(DEFAULT_SCENE_PLATE_IDLE_CUTOFF_SECS);
        let sam3_enabled = parse_bool_env(
            crate::environment::text(SCENE_SAM3_ENABLED_ENV).as_deref(),
            true,
        );
        Self {
            cooldown_turns,
            cadence_turns,
            interval_secs,
            idle_cutoff_secs,
            sam3_enabled,
        }
    }
}

/// Pure decision helper for the real wall-clock scene-plate refresh timer (`ALPHA-067`):
/// triggers when `interval_secs > 0`, no plate render is currently in flight, at least one player
/// is seated, table activity is within `idle_cutoff_secs` (unless `idle_cutoff_secs == 0`), and
/// `elapsed_since_last_plate >= interval_secs`.
pub(in crate::narrative) fn should_render_clock_plate(
    policy: ScenePlatePolicy,
    elapsed_since_last_plate: Option<Duration>,
    idle_since_last_activity: Duration,
    render_in_flight: bool,
    has_seated_players: bool,
) -> bool {
    if policy.interval_secs == 0 || render_in_flight || !has_seated_players {
        return false;
    }
    if policy.idle_cutoff_secs > 0
        && idle_since_last_activity >= Duration::from_secs(policy.idle_cutoff_secs)
    {
        return false;
    }
    elapsed_since_last_plate
        .is_some_and(|elapsed| elapsed >= Duration::from_secs(policy.interval_secs))
}

pub(in crate::narrative) fn parse_bool_env(raw: Option<&str>, default: bool) -> bool {
    match raw.map(|text| text.trim().to_ascii_lowercase()).as_deref() {
        Some("1" | "true" | "yes" | "on") => true,
        Some("0" | "false" | "no" | "off") => false,
        _ => default,
    }
}

/// Pure decision helper determining whether a gameplay turn should trigger a new scene plate
/// (`ALPHA-043`, `ALPHA-045`, `ALPHA-059`):
/// - Always renders when `location_changed` is true (superseding any in-flight render).
/// - Never overlaps an in-flight render for a same-location periodic or interval refresh.
/// - Triggers a time-based refresh when `interval_secs > 0`, `!render_in_flight`, and
///   `elapsed_since_last_plate >= Duration::from_secs(interval_secs)`.
/// - Otherwise enforces `cooldown_turns` when staying in the same location, then renders on
///   `model_requested` or `cadence_turns > 0 && turns_since_last_plate >= cadence_turns`.
pub(in crate::narrative) fn should_render_plate_with_elapsed(
    policy: ScenePlatePolicy,
    location_changed: bool,
    model_requested: bool,
    turns_since_last_plate: u64,
    elapsed_since_last_plate: Option<Duration>,
    render_in_flight: bool,
) -> bool {
    if location_changed {
        return true;
    }
    if render_in_flight {
        return false;
    }
    let interval_due = policy.interval_secs > 0
        && elapsed_since_last_plate
            .is_some_and(|elapsed| elapsed >= Duration::from_secs(policy.interval_secs));
    if interval_due {
        return true;
    }
    if turns_since_last_plate <= policy.cooldown_turns {
        return false;
    }
    model_requested || (policy.cadence_turns > 0 && turns_since_last_plate >= policy.cadence_turns)
}

/// Evaluates [`should_render_plate_with_elapsed`] with no elapsed-interval trigger and no
/// in-flight render.
#[cfg(test)]
pub(in crate::narrative) fn should_render_turn_plate_with(
    policy: ScenePlatePolicy,
    location_changed: bool,
    model_requested: bool,
    turns_since_last_plate: u64,
) -> bool {
    should_render_plate_with_elapsed(
        policy,
        location_changed,
        model_requested,
        turns_since_last_plate,
        None,
        false,
    )
}

/// Evaluates [`should_render_turn_plate_with`] against the current environment's policy.
#[cfg(test)]
pub(in crate::narrative) fn should_render_turn_plate(
    location_changed: bool,
    model_requested: bool,
    turns_since_last_plate: u64,
) -> bool {
    should_render_turn_plate_with(
        ScenePlatePolicy::from_environment(),
        location_changed,
        model_requested,
        turns_since_last_plate,
    )
}

/// Evaluates [`should_render_plate_with_elapsed`] against the current environment's policy and
/// live [`PlateSlot`] timing/in-flight state (`ALPHA-059`).
pub(in crate::narrative) fn should_render_turn_plate_for_slot(
    plate_slot: &PlateSlot,
    location_changed: bool,
    model_requested: bool,
    turns_since_last_plate: u64,
) -> bool {
    should_render_plate_with_elapsed(
        ScenePlatePolicy::from_environment(),
        location_changed,
        model_requested,
        turns_since_last_plate,
        plate_slot.elapsed_since_last_plate(),
        plate_slot.is_render_in_flight(),
    )
}

/// Pure decision helper for [`SceneVisualStrategy::Composition`] background plate triggers:
/// renders only on location change, location mismatch, missing room anchor, physical room
/// disruption (`room_plate_dirty`), or a changed deterministic background cache key
/// (`location_key + pov_id + lighting_band`)—never on pure dialogue or speaker changes.
#[must_use]
pub(in crate::narrative) const fn should_render_composition_plate(
    location_changed: bool,
    plate_location_mismatch: bool,
    has_room_anchor: bool,
    room_plate_dirty: bool,
    active_or_in_flight_key_matches: bool,
) -> bool {
    if location_changed || plate_location_mismatch || !has_room_anchor || room_plate_dirty {
        return true;
    }
    !active_or_in_flight_key_matches
}

/// Closed cinematographic camera lens and shot-framing vocabulary (`ALPHA-071`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::narrative) enum CameraShot {
    #[default]
    EstablishingWide,
    MediumEnsemble,
    TwoShot,
    TightDramatic,
    LowAngleHeroic,
    DetailInsert,
}

impl CameraShot {
    pub(in crate::narrative) const ALL: [Self; 6] = [
        Self::EstablishingWide,
        Self::MediumEnsemble,
        Self::TwoShot,
        Self::TightDramatic,
        Self::LowAngleHeroic,
        Self::DetailInsert,
    ];

    pub(in crate::narrative) const fn key(self) -> &'static str {
        match self {
            Self::EstablishingWide => "establishing_wide",
            Self::MediumEnsemble => "medium_ensemble",
            Self::TwoShot => "two_shot",
            Self::TightDramatic => "tight_dramatic",
            Self::LowAngleHeroic => "low_angle_heroic",
            Self::DetailInsert => "detail_insert",
        }
    }

    pub(in crate::narrative) fn from_key(key: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|variant| variant.key() == key.trim())
    }

    pub(in crate::narrative) const fn lens_spec(self) -> &'static str {
        match self {
            Self::EstablishingWide => {
                "24mm wide-angle lens at f/5.6, deep focus establishing shot showing the full \
                 room architecture, exits, and every figure's spatial placement"
            }
            Self::MediumEnsemble => {
                "35mm lens at f/4, candid medium-wide ensemble frame capturing multiple \
                 characters reacting and moving naturally through the space"
            }
            Self::TwoShot => {
                "50mm lens at f/2.8, natural shallow depth-of-field over-the-shoulder two-shot \
                 framing an active exchange between characters in their current staged posture \
                 without inventing a table or seating standing characters"
            }
            Self::TightDramatic => {
                "85mm telephoto lens at f/2.0, tight dramatic medium close-up with creamy \
                 background falloff and sharp skin/eye detail for intense intra-character \
                 dialogue or confrontation"
            }
            Self::LowAngleHeroic => {
                "28mm lens at f/4, subtle low-angle cinematic still heightening tension, looming \
                 architecture, or sudden dramatic turns"
            }
            Self::DetailInsert => {
                "50mm lens at f/2.8, close mid-ground character-and-action framing centered on \
                 hands, props, and faces around a focal object while keeping speakers visible in \
                 their current staged posture without inventing a table or seating standing \
                 characters"
            }
        }
    }
}

/// Deterministically selects the next wall-clock refresh camera shot so every `kind="clock"`
/// plate refresh uses a distinct lens and angle from `last` (`ALPHA-071`).
pub(in crate::narrative) fn next_clock_camera_shot(
    last: Option<CameraShot>,
    has_npcs: bool,
) -> CameraShot {
    const WITH_NPCS: [CameraShot; 4] = [
        CameraShot::MediumEnsemble,
        CameraShot::TwoShot,
        CameraShot::EstablishingWide,
        CameraShot::LowAngleHeroic,
    ];
    const WITHOUT_NPCS: [CameraShot; 3] = [
        CameraShot::MediumEnsemble,
        CameraShot::EstablishingWide,
        CameraShot::LowAngleHeroic,
    ];
    let cycle: &[CameraShot] = if has_npcs { &WITH_NPCS } else { &WITHOUT_NPCS };
    match last.and_then(|prev| cycle.iter().position(|shot| *shot == prev)) {
        Some(index) => cycle[(index + 1) % cycle.len()],
        None => cycle[0],
    }
}

/// Recovers the [`CameraShot`] encoded into a scene-plate prompt by [`CameraShot::lens_spec`],
/// falling back to [`CameraShot::MediumEnsemble`] when a caller supplies a custom prompt.
#[must_use]
pub(super) fn camera_shot_from_prompt(prompt: &str) -> CameraShot {
    CameraShot::ALL
        .into_iter()
        .find(|shot| prompt.contains(shot.lens_spec()))
        .unwrap_or(CameraShot::MediumEnsemble)
}

/// Continuity policy for selecting an edit base plate (`ALPHA-068`, `ALPHA-091`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::narrative) enum ContinuityMode {
    /// Prefer the room's clean first `anchor_media` to prevent painterly compounding.
    PreferAnchor,
    /// Edit from the latest plate (e.g. a physical state change without full action break).
    PreferLatest,
    /// Render fresh (`None` base) from the locked `RoomBlueprint` and hero reference sheets so
    /// characters physically move into combat or dramatic action (`ALPHA-091`).
    FreshAction,
}

/// Selects the continuity policy for a 60s wall-clock plate refresh (`ALPHA-147`): when the
/// current room has accumulated persistent `state_changes`, active `occupants`, visible scene
/// NPCs, or active physical wear conditions, evolve forward from the latest plate
/// (`ContinuityMode::PreferLatest`) instead of rewinding to an earlier `anchor_media`.
pub(in crate::narrative) fn clock_refresh_continuity_mode(
    room_state: Option<&RoomState>,
    has_scene_npcs: bool,
    has_visual_conditions: bool,
) -> ContinuityMode {
    let room_evolved =
        room_state.is_some_and(|rs| !rs.state_changes.is_empty() || !rs.occupants.is_empty());
    if room_evolved || has_scene_npcs || has_visual_conditions {
        ContinuityMode::PreferLatest
    } else {
        ContinuityMode::PreferAnchor
    }
}

/// Returns `true` when combat erupts (`MusicMood::CombatStart`) or dramatic physical action
/// changes the room during danger/tension with a wide or heroic camera shift (`ALPHA-091`),
/// allowing a fresh plate render (`None` base) while preserving the locked `RoomBlueprint` and
/// hero reference sheets.
pub(in crate::narrative) fn should_break_continuity_for_action(
    mood: MusicMood,
    camera_shot: CameraShot,
    dramatic_state_change: bool,
) -> bool {
    if mood == MusicMood::CombatStart {
        return true;
    }
    dramatic_state_change
        && matches!(mood, MusicMood::Danger | MusicMood::Tension)
        && matches!(
            camera_shot,
            CameraShot::LowAngleHeroic | CameraShot::EstablishingWide
        )
}

/// Resolves the continuity base image for a same-location or dirty-revisit refresh:
/// - Returns `None` under [`ContinuityMode::FreshAction`] so dynamic fight plates are never
///   locked onto a static doorway standing base (`ALPHA-091`).
/// - Prefers the room's first clean non-edited `anchor_media` under
///   [`ContinuityMode::PreferAnchor`] so chained edits never compound into painterly smoothing
///   (`ALPHA-068`).
pub(in crate::narrative) fn choose_continuity_base(
    app: &AppState,
    plate_slot: &PlateSlot,
    place_id: &str,
    location: &str,
    cached_plate: Option<&CachedPlate>,
    location_changed: bool,
    mode: ContinuityMode,
) -> Option<String> {
    if mode == ContinuityMode::FreshAction {
        return None;
    }
    let media_dir = media_directory(app.playground().files());
    let safe_for_place = |candidate: &str| {
        if !is_existing_media_picture(&media_dir, candidate) {
            return false;
        }
        if crate::world::atlas::plate_media_matches_place(candidate, place_id) {
            true
        } else {
            app.record_line(format!(
                "NARRATIVE plate_base_rejected place_id={place_id} media={candidate}"
            ));
            false
        }
    };
    if mode == ContinuityMode::PreferAnchor
        && let Some(anchor) = cached_plate
            .and_then(|plate| plate.anchor_media.as_deref())
            .filter(|candidate| safe_for_place(candidate))
    {
        return Some(anchor.to_owned());
    }
    if !location_changed
        && let Some(slot_media) = plate_slot
            .continuity_base_for(location)
            .filter(|candidate| safe_for_place(candidate))
    {
        return Some(slot_media);
    }
    cached_plate
        .map(|plate| plate.media.as_str())
        .filter(|candidate| safe_for_place(candidate))
        .map(str::to_owned)
}
