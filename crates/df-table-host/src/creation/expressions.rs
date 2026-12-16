//! Async two-tier character expression & talking strip pipeline (Phase 3B).
//!
//! Generates up to 14 three-panel full-body strips (42 normalized RGBA pose frames) per character
//! without blocking Look Studio lock-in or gameplay:
//! - **Tier 1 (`6` strips = `18` poses):** `"talking"`, `"joy"`, `"irritation"`, `"fear"`,
//!   `"sadness"`, `"surprise"` — generated immediately after lock-in with high priority, persisting
//!   the manifest atomically after each strip so poses appear live as soon as they finish.
//! - **Tier 2 (`8` strips = `24` poses):** `"trust"`, `"pride"`, `"amusement"`, `"attraction"`,
//!   `"disgust"`, `"embarrassment"`, `"affection"`, `"jealousy"` — generated in the background
//!   while playing unless `tier1_only` is requested.
//!
//! Together, Tier 1 and Tier 2 cover all 13 closed emotions in
//! [`df_content::persona::emotion::DEFAULT_EMOTIONS`] plus `"talking"`. Every image generation
//! call flows through the shared metered [`ImageGenerator`] (`SessionSpendLedger` + dev safety).

use std::collections::{BTreeMap, VecDeque};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::Instant;

use df_imagery::expression_strip::{
    ExpressionStripOptions, STRIP_VARIATIONS, build_expression_strip_prompt, slice_expression_strip,
};
use df_types::saturating_millis;

use crate::atomic_file::write_atomically;
use crate::creation::model_3d::parse_env_toggle;
use crate::imagegen::{
    Aspect, ImageGenerator, ImageRequest, JobState, MAXIMUM_NAME_CHARS, Purpose, SheetPick,
};
use crate::media_library::media_directory;
use crate::state::AppState;

/// Environment toggle enabling or disabling async hero expression strip generation
/// (`true`/`false`).
pub const HERO_EXPRESSIONS_VARIABLE: &str = "DF_HERO_EXPRESSIONS";

/// Subdirectory under `<players_dir>` where character expression manifests and RGBA PNG frames
/// live.
pub const EXPRESSIONS_DIRECTORY: &str = "expressions";

/// Canonical file name of an actor's expression manifest JSON.
pub const EXPRESSION_MANIFEST_FILE: &str = "manifest.json";

/// Schema version stamped onto persisted [`ExpressionManifest`] files.
pub const EXPRESSION_MANIFEST_SCHEMA_VERSION: u8 = 1;

/// Default number of concurrent strip generation requests per actor.
pub const DEFAULT_EXPRESSION_CONCURRENCY: usize = 2;

const MAX_EXPRESSION_CONCURRENCY: usize = 4;
const MAXIMUM_TRACKED_JOBS: usize = 128;
const MAX_ACTOR_KEY_LEN: usize = 64;

/// Dedicated speaking-variation strip key (3 talking poses).
pub const EXPRESSION_TALKING_KEY: &str = "talking";

/// On-demand light-damage strip key (3 bruised/scuffed full-body poses, generated lazily).
pub const EXPRESSION_DAMAGE_LIGHT_KEY: &str = "damage_light";

/// On-demand heavy-damage strip key (3 heavily battered full-body poses, generated lazily).
pub const EXPRESSION_DAMAGE_HEAVY_KEY: &str = "damage_heavy";

/// Tier 1 expression keys generated immediately post-lock (high priority).
pub const TIER_1_KEYS: [&str; 6] = [
    EXPRESSION_TALKING_KEY,
    "joy",
    "irritation",
    "fear",
    "sadness",
    "surprise",
];

/// Tier 2 expression keys generated in the background while playing (lower priority).
pub const TIER_2_KEYS: [&str; 8] = [
    "trust",
    "pride",
    "amusement",
    "attraction",
    "disgust",
    "embarrassment",
    "affection",
    "jealousy",
];

/// Returns 3 distinct, vivid, full-body expression and posture cues for each of the 14 closed
/// schedule keys (safe, original fantasy staging with zero third-party Product Identity).
#[must_use]
pub fn variation_cues_for(key: &str) -> [&'static str; STRIP_VARIATIONS] {
    match key.trim().to_ascii_lowercase().as_str() {
        "talking" => [
            concat!(
                "calm open-mouth mid-sentence speaking pose, relaxed upright stance, ",
                "one hand raised slightly at waist height in an inviting conversational gesture"
            ),
            concat!(
                "emphatic speaking pose with lifted eyebrows and animated expression, ",
                "leaning slightly forward, open-palm hand gesture emphasizing a point"
            ),
            concat!(
                "intense accented speaking beat with focused gaze and determined mouth shape, ",
                "weight shifted onto front foot, decisive pointing or clenched-fist gesture"
            ),
        ],
        "joy" => [
            concat!(
                "warm bright smile with crinkling eyes, open relaxed shoulders, ",
                "hands resting lightly at sides in cheerful ease"
            ),
            concat!(
                "beaming celebratory grin with raised chin, ",
                "one hand lifted in an enthusiastic wave or triumphant gesture, buoyant stance"
            ),
            concat!(
                "radiant full-hearted laugh with head tilted slightly back, ",
                "open arms and lively forward step full of energy"
            ),
        ],
        "irritation" => [
            concat!(
                "tight-lipped frown with furrowed brow, arms crossed firmly over the chest, ",
                "weight shifted onto one hip in impatient annoyance"
            ),
            concat!(
                "sharp scowl with narrowed eyes, ",
                "one hand raised to rub the bridge of the nose or temple, tense squared shoulders"
            ),
            concat!(
                "exasperated glare with clenched jaw, hands planted firmly on hips, ",
                "rigid forward-leaning posture"
            ),
        ],
        "fear" => [
            concat!(
                "wide uneasy eyes and parted lips, shoulders drawn inward, ",
                "hands raised defensively near the torso, weight shifted back"
            ),
            concat!(
                "startled tense recoil with raised brows, leaning away on the back foot, ",
                "arms guarded across the chest in high alert"
            ),
            concat!(
                "anxious huddled stance with darting glance to the side, ",
                "knees slightly bent ready to bolt, clenched fingers held close"
            ),
        ],
        "sadness" => [
            concat!(
                "downcast misty eyes and gentle sighing mouth, slightly slumped shoulders, ",
                "hands clasped low in front"
            ),
            concat!(
                "melancholic distant gaze with tilted head, ",
                "one hand resting thoughtfully over the heart or opposite arm, quiet heavy posture"
            ),
            concat!(
                "deep sorrowful expression with lowered brow, arms hanging loosely at sides, ",
                "subdued inward-turned stance"
            ),
        ],
        "surprise" => [
            concat!(
                "wide-eyed look of sudden realization with raised eyebrows and parted mouth, ",
                "slight backward step, hands lifted halfway"
            ),
            concat!(
                "astonished gasp with open palms raised near shoulder height, ",
                "upright alert torso, heels braced"
            ),
            concat!(
                "startled double-take with head turned slightly and brows arched high, ",
                "one hand pressed lightly to the chest"
            ),
        ],
        "trust" => [
            concat!(
                "steady warm eye contact and reassuring soft smile, ",
                "open unguarded posture with palms visible at sides"
            ),
            concat!(
                "calm dependable nod with relaxed brow, ",
                "one hand resting sincerely over the chest, grounded balanced stance"
            ),
            concat!(
                "welcoming open-armed gesture with gentle confident expression, ",
                "leaning slightly forward in attentive solidarity"
            ),
        ],
        "pride" => [
            concat!(
                "composed triumphant smirk with chin lifted high, chest out, ",
                "hands resting confidently on hips"
            ),
            concat!(
                "regal self-assured gaze with raised brow, ",
                "arms folded with effortless authority, tall grounded stance"
            ),
            concat!(
                "boastful victorious grin, one thumb hooked into the belt or hand gesturing ",
                "proudly toward self, broad heroic posture"
            ),
        ],
        "amusement" => [
            concat!(
                "playful lopsided smirk with sparkling eyes, head tilted slightly, ",
                "one hand resting casually at the waist"
            ),
            concat!(
                "suppressed chuckle with hand half-raised near the mouth, ",
                "relaxed leaning stance, shoulders lifted in mirth"
            ),
            concat!(
                "delighted carefree grin with eyebrows playfully arched, ",
                "open gesturing hands enjoying a good joke"
            ),
        ],
        "attraction" => [
            concat!(
                "soft charmed smile with warm attentive gaze, head inclined gently to one side, ",
                "relaxed graceful posture"
            ),
            concat!(
                "flirtatious coy glance with subtle blush and slight smirk, ",
                "one hand touching collar or hair lightly, poised stance"
            ),
            concat!(
                "captivated admiring expression with bright eyes, ",
                "leaning slightly forward with open inviting body language"
            ),
        ],
        "disgust" => [
            concat!(
                "wrinkled nose and curled upper lip, head pulled back slightly, ",
                "one hand raised palm-out in distaste"
            ),
            concat!(
                "skeptical grimace with squinted eyes, torso angled away, ",
                "arms folded tightly to keep distance"
            ),
            concat!(
                "visceral recoil with grimacing mouth and furrowed brow, ",
                "stepping half a pace back with both hands held clear"
            ),
        ],
        "embarrassment" => [
            concat!(
                "flustered sheepish smile with averted eyes, ",
                "one hand rubbing the back of the neck awkwardly, hunched shoulders"
            ),
            concat!(
                "blushing chagrined expression with tight lips, ",
                "arms hugged close and feet turned slightly inward"
            ),
            concat!(
                "awkward flustered grimace with wide uneasy eyes, ",
                "both hands raised defensively in a hurried apologetic gesture"
            ),
        ],
        "affection" => [
            concat!(
                "tender gentle smile with soft fond eyes, head tilted warmly, ",
                "hands clasped comfortably near the heart"
            ),
            concat!(
                "caring reassuring expression with relaxed brows, ",
                "one hand extended softly in a comforting gesture, warm leaning stance"
            ),
            concat!(
                "deeply devoted glowing smile, open welcoming shoulders, ",
                "relaxed affectionate posture full of warmth"
            ),
        ],
        "jealousy" => [
            concat!(
                "guarded side-long glare with narrowed eyes and tight mouth, ",
                "arms crossed defensively, stiff angled posture"
            ),
            concat!(
                "envious brooding scowl with furrowed brow, chin tucked slightly, ",
                "one hand clenched at the side"
            ),
            concat!(
                "begrudging tense expression with watchful sidelong stare, ",
                "weight shifted back on one heel, rigid shoulders"
            ),
        ],
        "damage_light" => [
            concat!(
                "visibly bruised cheek and split lip, scuffed ruffled clothing, ",
                "nursing jaw with one hand in a wary wincing stance, ",
                "keeping the exact same locked face and outfit from the reference sheet"
            ),
            concat!(
                "fresh facial bruise and disheveled collar, scuffed dusty sleeves, ",
                "one hand clutching sore ribs while leaning slightly back in guarded discomfort, ",
                "keeping the exact same locked face and outfit from the reference sheet"
            ),
            concat!(
                "wincing grimace with bruised cheekbone and grazed brow, rumpled scuffed attire, ",
                "braced wary posture with shoulders hunched defensively, ",
                "keeping the exact same locked face and outfit from the reference sheet"
            ),
        ],
        "damage_heavy" => [
            concat!(
                "heavily battered with bruised swollen face, torn and blood-smudged clothing, ",
                "staggering off-balance stance clutching a painful side wound with one arm, ",
                "keeping the exact same locked face and outfit from the reference sheet"
            ),
            concat!(
                "severely roughed-up with darkened eye, split lip, ripped scuffed garments, ",
                "hunched defensive stance shielding battered ribs with one hand raised weakly, ",
                "keeping the exact same locked face and outfit from the reference sheet"
            ),
            concat!(
                "exhausted badly bruised expression with disheveled hair and torn blood-smudged attire, ",
                "knees bent in a staggering wounded crouch bracing against pain, ",
                "keeping the exact same locked face and outfit from the reference sheet"
            ),
        ],
        _ => [
            "calm neutral standing pose with relaxed expression and balanced posture",
            "attentive upright standing pose with subtle brow lift and open hands",
            "engaged poised standing pose with focused gaze and ready stance",
        ],
    }
}

/// Deterministic Tier-2 -> Tier-1 mood fallback used while Tier 2 strips are still generating
/// (or when an unrecognized mood key is requested).
#[must_use]
pub fn fallback_mood_key(emotion: &str) -> &'static str {
    match emotion.trim().to_ascii_lowercase().as_str() {
        "amusement" | "affection" | "trust" | "pride" | "attraction" => "joy",
        "disgust" | "jealousy" => "irritation",
        "embarrassment" => "fear",
        _ => "joy",
    }
}

/// Lifecycle state of one mood/talking 3-frame expression set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExpressionSetStatus {
    Pending,
    Generating,
    Ready,
    Failed,
}

/// One mood or talking strip entry in an [`ExpressionManifest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExpressionSetEntry {
    pub key: String,
    pub tier: u8,
    pub status: ExpressionSetStatus,
    pub frames: Vec<String>,
}

/// Persisted expression manifest for one actor (`hero-<id>` or `npc-<id>`), stored atomically at
/// `<players_dir>/expressions/<actor_key>/manifest.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExpressionManifest {
    pub schema_version: u8,
    pub actor_key: String,
    pub portrait_revision: String,
    pub tier1_complete: bool,
    pub tier2_complete: bool,
    pub sets: BTreeMap<String, ExpressionSetEntry>,
}

impl ExpressionManifest {
    /// Creates a fresh pending manifest pre-populated with all 14 Tier 1 + Tier 2 expression sets.
    #[must_use]
    pub fn pending(actor_key: impl Into<String>, portrait_revision: impl Into<String>) -> Self {
        let mut sets = BTreeMap::new();
        for key in TIER_1_KEYS {
            sets.insert(
                key.to_owned(),
                ExpressionSetEntry {
                    key: key.to_owned(),
                    tier: 1,
                    status: ExpressionSetStatus::Pending,
                    frames: Vec::new(),
                },
            );
        }
        for key in TIER_2_KEYS {
            sets.insert(
                key.to_owned(),
                ExpressionSetEntry {
                    key: key.to_owned(),
                    tier: 2,
                    status: ExpressionSetStatus::Pending,
                    frames: Vec::new(),
                },
            );
        }
        Self {
            schema_version: EXPRESSION_MANIFEST_SCHEMA_VERSION,
            actor_key: actor_key.into(),
            portrait_revision: portrait_revision.into(),
            tier1_complete: false,
            tier2_complete: false,
            sets,
        }
    }

    /// Recomputes `tier1_complete` and `tier2_complete` from the current set statuses and frames.
    pub fn recompute_completion(&mut self) {
        self.tier1_complete = TIER_1_KEYS.iter().all(|key| self.is_set_ready(key));
        self.tier2_complete = TIER_2_KEYS.iter().all(|key| self.is_set_ready(key));
    }

    /// Resolves the best ready frame path for `(emotion, speaking, beat_index)`:
    /// 1. If `speaking` and `"talking"` is `Ready`, returns `frames[beat_index % frames.len()]`.
    /// 2. Otherwise checks `emotion` directly.
    /// 3. If not `Ready`, falls back to [`fallback_mood_key(emotion)`].
    /// 4. If still not `Ready`, returns `None` so callers fall back to `ready-<id>.png` /
    ///    `portrait-<id>.png`.
    #[must_use]
    pub fn resolve_pose(&self, emotion: &str, speaking: bool, beat_index: usize) -> Option<&str> {
        if speaking && let Some(frame) = self.ready_frame(EXPRESSION_TALKING_KEY, beat_index) {
            return Some(frame);
        }
        let normalized = emotion.trim().to_ascii_lowercase();
        if !normalized.is_empty()
            && let Some(frame) = self.ready_frame(&normalized, beat_index)
        {
            return Some(frame);
        }
        let fallback = fallback_mood_key(&normalized);
        self.ready_frame(fallback, beat_index)
    }

    fn is_set_ready(&self, key: &str) -> bool {
        self.sets.get(key).is_some_and(|entry| {
            entry.status == ExpressionSetStatus::Ready && !entry.frames.is_empty()
        })
    }

    fn ready_frame(&self, key: &str, beat_index: usize) -> Option<&str> {
        let entry = self.sets.get(key)?;
        if entry.status != ExpressionSetStatus::Ready || entry.frames.is_empty() {
            return None;
        }
        Some(entry.frames[beat_index % entry.frames.len()].as_str())
    }
}

/// Canonical actor key for a player hero (`hero-<id>`).
#[must_use]
pub fn hero_actor_key(hero_id: u64) -> String {
    format!("hero-{hero_id}")
}

/// Returns `true` when `actor_key` is a safe single path segment (`1..=64` ASCII `[A-Za-z0-9_-]`).
#[must_use]
pub fn is_valid_actor_key(actor_key: &str) -> bool {
    !actor_key.is_empty()
        && actor_key.len() <= MAX_ACTOR_KEY_LEN
        && actor_key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

/// Canonical directory holding an actor's expression manifest and normalized RGBA PNG frames
/// (`<players_dir>/expressions/<actor_key>`).
#[must_use]
pub fn actor_expressions_dir(players_dir: &Path, actor_key: &str) -> PathBuf {
    players_dir.join(EXPRESSIONS_DIRECTORY).join(actor_key)
}

/// Canonical on-disk path of an actor's expression manifest JSON
/// (`<players_dir>/expressions/<actor_key>/manifest.json`).
#[must_use]
pub fn actor_expressions_manifest_path(players_dir: &Path, actor_key: &str) -> PathBuf {
    actor_expressions_dir(players_dir, actor_key).join(EXPRESSION_MANIFEST_FILE)
}

/// File name of one sliced RGBA PNG frame (`<mood>-<1..3>.png`).
#[must_use]
pub fn expression_frame_file_name(mood_key: &str, frame_number: usize) -> String {
    format!("{mood_key}-{frame_number}.png")
}

/// Relative media path stored in [`ExpressionSetEntry::frames`]
/// (`expressions/<actor_key>/<mood>-<1..3>.png`).
#[must_use]
pub fn expression_frame_relative_path(
    actor_key: &str,
    mood_key: &str,
    frame_number: usize,
) -> String {
    format!(
        "{EXPRESSIONS_DIRECTORY}/{actor_key}/{}",
        expression_frame_file_name(mood_key, frame_number)
    )
}

/// Reads the persisted [`ExpressionManifest`] for `actor_key`, returning `None` if invalid key,
/// absent, or unreadable.
#[must_use]
pub fn load_expression_manifest(players_dir: &Path, actor_key: &str) -> Option<ExpressionManifest> {
    if !is_valid_actor_key(actor_key) {
        return None;
    }
    let bytes = std::fs::read(actor_expressions_manifest_path(players_dir, actor_key)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Atomically writes `manifest` to `<players_dir>/expressions/<actor_key>/manifest.json`.
pub fn save_expression_manifest(
    players_dir: &Path,
    manifest: &ExpressionManifest,
) -> std::io::Result<()> {
    if !is_valid_actor_key(&manifest.actor_key) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "invalid expression actor key",
        ));
    }
    let bytes = serde_json::to_vec_pretty(manifest)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    write_atomically(
        &actor_expressions_dir(players_dir, &manifest.actor_key),
        EXPRESSION_MANIFEST_FILE,
        &bytes,
    )
}

/// Outcome of requesting background expression strip generation for an actor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExpressionTriggerOutcome {
    Disabled,
    InvalidActorKey,
    MissingAnchor,
    AlreadyReady,
    AlreadyInFlight,
    Spawned,
}

impl ExpressionTriggerOutcome {
    /// Stable lowercase key for audit lines and JSON replies.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::InvalidActorKey => "invalid_actor_key",
            Self::MissingAnchor => "missing_anchor",
            Self::AlreadyReady => "already_ready",
            Self::AlreadyInFlight => "already_in_flight",
            Self::Spawned => "spawned",
        }
    }
}

struct InFlightExpressionJob {
    portrait_revision: String,
    tier1_only: bool,
    task: JoinHandle<()>,
}

/// Drop guard that cancels an in-flight `ImageGenerator` job if the owning expression pipeline
/// task is aborted (for example when a hero is unlocked or abandoned).
struct CancelImageJobOnDrop {
    generator: Arc<ImageGenerator>,
    job_id: Option<u64>,
}

impl Drop for CancelImageJobOnDrop {
    fn drop(&mut self) {
        if let Some(job_id) = self.job_id.take() {
            self.generator.cancel(job_id);
        }
    }
}

/// Owner of bounded background expression strip generation jobs for heroes and scheduled NPCs.
pub struct HeroExpressionPipeline {
    generator: Arc<ImageGenerator>,
    enabled: bool,
    concurrency: usize,
    strip_options: ExpressionStripOptions,
    in_flight: Mutex<BTreeMap<String, InFlightExpressionJob>>,
}

impl HeroExpressionPipeline {
    /// Creates an enabled pipeline using `generator` with default concurrency (`2`).
    #[must_use]
    pub fn new(generator: Arc<ImageGenerator>) -> Self {
        Self {
            generator,
            enabled: true,
            concurrency: DEFAULT_EXPRESSION_CONCURRENCY,
            strip_options: ExpressionStripOptions::default(),
            in_flight: Mutex::new(BTreeMap::new()),
        }
    }

    /// Creates a disabled pipeline that never spawns background jobs (default for unit tests).
    #[must_use]
    pub fn disabled(generator: Arc<ImageGenerator>) -> Self {
        Self {
            generator,
            enabled: false,
            concurrency: DEFAULT_EXPRESSION_CONCURRENCY,
            strip_options: ExpressionStripOptions::default(),
            in_flight: Mutex::new(BTreeMap::new()),
        }
    }

    /// Creates a pipeline configured from `DF_HERO_EXPRESSIONS` (default enabled when image
    /// generation is available).
    #[must_use]
    pub fn from_environment(generator: Arc<ImageGenerator>) -> Self {
        let toggle = crate::environment::text(HERO_EXPRESSIONS_VARIABLE);
        let enabled = parse_env_toggle(toggle.as_deref(), true);
        Self {
            generator,
            enabled,
            concurrency: DEFAULT_EXPRESSION_CONCURRENCY,
            strip_options: ExpressionStripOptions::default(),
            in_flight: Mutex::new(BTreeMap::new()),
        }
    }

    /// Overrides the maximum number of concurrent strip calls per actor (clamped `1..=4`).
    #[must_use]
    pub fn with_concurrency(mut self, concurrency: usize) -> Self {
        self.concurrency = concurrency.clamp(1, MAX_EXPRESSION_CONCURRENCY);
        self
    }

    /// Overrides the [`ExpressionStripOptions`] used when slicing and normalizing strips.
    #[must_use]
    pub fn with_strip_options(mut self, options: ExpressionStripOptions) -> Self {
        self.strip_options = options;
        self
    }

    /// Whether expression generation is enabled and the underlying image generator can produce
    /// artwork.
    #[must_use]
    pub fn is_enabled(&self) -> bool {
        self.enabled && self.generator.generates()
    }

    /// Whether a background expression pipeline task is currently running for `actor_key`.
    #[must_use]
    pub fn is_running(&self, actor_key: &str) -> bool {
        let guard = self
            .in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        guard
            .get(actor_key)
            .is_some_and(|job| !job.task.is_finished())
    }

    /// Aborts any in-flight background expression generation task for `actor_key`.
    pub fn cancel_actor(&self, actor_key: &str) {
        let removed = {
            let mut guard = self
                .in_flight
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            guard.remove(actor_key)
        };
        if let Some(job) = removed
            && !job.task.is_finished()
        {
            job.task.abort();
        }
    }

    /// Aborts any in-flight background expression generation task for `hero_id`.
    pub fn cancel_hero(&self, hero_id: u64) {
        self.cancel_actor(&hero_actor_key(hero_id));
    }

    /// Non-blocking trigger for any hero or scheduled NPC (`actor_key`), deduplicated by
    /// `portrait_revision`. Runs all Tier 1 keys first (persisting after each strip) and then
    /// Tier 2 keys in the background unless `tier1_only` is true.
    pub async fn trigger_for_actor(
        self: &Arc<Self>,
        app: &Arc<AppState>,
        actor_key: String,
        character_summary: String,
        reference_paths: Vec<PathBuf>,
        portrait_revision: String,
        tier1_only: bool,
    ) -> ExpressionTriggerOutcome {
        if !is_valid_actor_key(&actor_key) {
            return ExpressionTriggerOutcome::InvalidActorKey;
        }
        if !self.is_enabled() {
            return ExpressionTriggerOutcome::Disabled;
        }

        let players_dir = app.players_dir().to_path_buf();
        let key_for_check = actor_key.clone();
        let rev_for_check = portrait_revision.clone();
        let already_ready = tokio::task::spawn_blocking(move || {
            let Some(existing) = load_expression_manifest(&players_dir, &key_for_check) else {
                return false;
            };
            existing.portrait_revision == rev_for_check
                && existing.tier1_complete
                && (tier1_only || existing.tier2_complete)
        })
        .await
        .unwrap_or(false);
        if already_ready {
            return ExpressionTriggerOutcome::AlreadyReady;
        }

        let mut guard = self
            .in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        guard.retain(|_, job| !job.task.is_finished());
        if let Some(active) = guard.get(&actor_key)
            && !active.task.is_finished()
        {
            if active.portrait_revision == portrait_revision && (!active.tier1_only || tier1_only) {
                return ExpressionTriggerOutcome::AlreadyInFlight;
            }
            active.task.abort();
        }
        if guard.len() >= MAXIMUM_TRACKED_JOBS {
            return ExpressionTriggerOutcome::Disabled;
        }

        let pipeline = Arc::clone(self);
        let owner = Arc::clone(app);
        let task_actor_key = actor_key.clone();
        let task_revision = portrait_revision.clone();
        let task = tokio::spawn(async move {
            let _manifest = pipeline
                .execute_actor(
                    &owner,
                    task_actor_key,
                    character_summary,
                    reference_paths,
                    task_revision,
                    tier1_only,
                )
                .await;
        });
        guard.insert(
            actor_key,
            InFlightExpressionJob {
                portrait_revision,
                tier1_only,
                task,
            },
        );
        ExpressionTriggerOutcome::Spawned
    }

    /// Convenience trigger for a locked player hero, resolving its character summary, reference
    /// media paths, and portrait revision hash from the hero library.
    pub async fn trigger_for_hero(
        self: &Arc<Self>,
        app: &Arc<AppState>,
        hero_id: u64,
    ) -> ExpressionTriggerOutcome {
        if !self.is_enabled() {
            return ExpressionTriggerOutcome::Disabled;
        }
        let Some(plan) = load_hero_expression_plan(app, hero_id).await else {
            return ExpressionTriggerOutcome::MissingAnchor;
        };
        self.trigger_for_actor(
            app,
            hero_actor_key(hero_id),
            plan.character_summary,
            plan.reference_paths,
            plan.portrait_revision,
            false,
        )
        .await
    }

    /// Non-blocking conjuration pipeline for an NPC newly spawned into a live roleplay scene.
    ///
    /// Timing contract:
    /// 1. Only runs while `world_clock_phase().is_running()` (never on Start screen or Lobby).
    /// 2. Deduplicated per `actor_key` so rapid turn updates never double-spawn image jobs.
    /// 3. Generates a full-body reference sheet (`ref-<actor_key>.png`) first if missing.
    /// 4. Immediately generates the **scene-matched `priority_mood`** strip first, slices it with
    ///    `#00FF00` chroma-key despill, and hot-swaps `sb_<actor_key>` on the live canvas so the
    ///    bouncing fire-spirit wisp transforms directly into the NPC's scene-appropriate pose.
    /// 5. Continues generating the remaining Tier-1 core moods in the background.
    pub async fn trigger_for_npc_in_scene(
        self: &Arc<Self>,
        app: &Arc<AppState>,
        actor_key: String,
        display_name: String,
        visual_brief: String,
        priority_mood: String,
    ) -> ExpressionTriggerOutcome {
        if !is_valid_actor_key(&actor_key) {
            return ExpressionTriggerOutcome::InvalidActorKey;
        }
        if !self.is_enabled() || !app.narrative().world_clock_phase().is_running() {
            return ExpressionTriggerOutcome::Disabled;
        }

        let revision = format!("npc-v1:{}", actor_key);
        let players_dir = app.players_dir().to_path_buf();
        let mood_static = canonical_mood_key(&priority_mood);
        let check_key = actor_key.clone();
        let already_ready = tokio::task::spawn_blocking(move || {
            load_expression_manifest(&players_dir, &check_key)
                .is_some_and(|m| m.is_set_ready(mood_static) && m.tier1_complete)
        })
        .await
        .unwrap_or(false);
        if already_ready {
            return ExpressionTriggerOutcome::AlreadyReady;
        }

        let mut guard = self
            .in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(existing) = guard.get(&actor_key)
            && !existing.task.is_finished()
        {
            return ExpressionTriggerOutcome::AlreadyInFlight;
        }

        let pipeline = Arc::clone(self);
        let task_app = Arc::clone(app);
        let task_key = actor_key.clone();
        let task_rev = revision.clone();
        let task = tokio::spawn(async move {
            pipeline
                .execute_npc_in_scene(
                    &task_app,
                    task_key,
                    display_name,
                    visual_brief,
                    mood_static,
                    task_rev,
                )
                .await;
        });
        guard.insert(
            actor_key,
            InFlightExpressionJob {
                portrait_revision: revision,
                tier1_only: true,
                task,
            },
        );
        ExpressionTriggerOutcome::Spawned
    }

    async fn execute_npc_in_scene(
        &self,
        app: &Arc<AppState>,
        actor_key: String,
        display_name: String,
        visual_brief: String,
        priority_mood: &'static str,
        portrait_revision: String,
    ) {
        let started = Instant::now();
        let players_dir = app.players_dir().to_path_buf();
        let media_dir = media_directory(app.playground().files());
        let character_summary = if visual_brief.trim().is_empty() {
            format!("{display_name}, grounded tabletop fantasy townsfolk character")
        } else {
            format!("{display_name}: {}", visual_brief.trim())
        };

        let mut manifest = load_or_init_manifest(
            players_dir.clone(),
            actor_key.clone(),
            portrait_revision,
        )
        .await;
        save_manifest_async(players_dir.clone(), manifest.clone()).await;

        app.record_line_and_echo(format!(
            "NPC_CONJURE started actor={actor_key} mood={priority_mood} name={display_name:?}"
        ));
        set_npc_building_badge(app, true, Some(&display_name));

        // Step 1: Ensure full-body NPC reference sheet exists.
        let ref_base = format!("ref-{actor_key}");
        let ref_file = format!("{ref_base}.png");
        let ref_path = media_dir.join(&ref_file);
        let ref_names = if ref_path.is_file() {
            vec![ref_file]
        } else {
            let ref_prompt = format!(
                "Full-body front-facing tabletop fantasy character reference portrait of \
                 {character_summary}. Standing upright head-to-toe with both boots fully visible, \
                 neutral poised expression, cohesive painterly dark-fantasy realism illustration \
                 style with natural realistic anatomical proportions (never chibi, cartoon, or \
                 bobblehead head exaggeration, even for gnomes, halflings, or small folk), \
                 isolated on a pure flat solid bright chroma-key green screen (#00FF00) background, \
                 no scenery, no props, no text."
            );
            let ref_req = ImageRequest::new(
                &ref_prompt,
                &ref_base,
                Some(Purpose::Figure),
                None,
            );
            match ref_req {
                Ok(request) => match self.generator.start(app, request).await {
                    Ok(started_job) => {
                        let mut guard = CancelImageJobOnDrop {
                            generator: Arc::clone(&self.generator),
                            job_id: Some(started_job.view.job),
                        };
                        let finished = started_job.finished.await;
                        guard.job_id = None;
                        match finished {
                            Ok(Ok(view)) => match view.state {
                                JobState::Stored { provenance, .. } => vec![provenance.media_file],
                                _ => Vec::new(),
                            },
                            _ => Vec::new(),
                        }
                    }
                    Err(_) => Vec::new(),
                },
                Err(_) => Vec::new(),
            }
        };

        // Step 2: Generate the scene-matched priority mood FIRST and hot-swap onto the live canvas.
        if !manifest.is_set_ready(priority_mood) {
            mark_set_status(
                &mut manifest,
                priority_mood,
                1,
                ExpressionSetStatus::Generating,
                Vec::new(),
            );
            save_manifest_async(players_dir.clone(), manifest.clone()).await;
            match generate_and_slice_strip(
                &self.generator,
                app,
                &players_dir,
                &media_dir,
                &actor_key,
                &character_summary,
                &ref_names,
                priority_mood,
                self.strip_options,
            )
            .await
            {
                Ok(frames) => {
                    if let Some(first_frame) = frames.first() {
                        hot_swap_canvas_npc_portrait(app, &actor_key, first_frame);
                    }
                    mark_set_status(
                        &mut manifest,
                        priority_mood,
                        1,
                        ExpressionSetStatus::Ready,
                        frames,
                    );
                    save_manifest_async(players_dir.clone(), manifest.clone()).await;
                }
                Err(reason) => {
                    app.record_line_and_echo(format!(
                        "NPC_CONJURE priority_failed actor={actor_key} mood={priority_mood} \
                         reason={reason}"
                    ));
                    mark_set_status(
                        &mut manifest,
                        priority_mood,
                        1,
                        ExpressionSetStatus::Failed,
                        Vec::new(),
                    );
                    save_manifest_async(players_dir.clone(), manifest.clone()).await;
                }
            }
        } else if let Some(first_frame) = manifest
            .sets
            .get(priority_mood)
            .and_then(|s| s.frames.first())
        {
            hot_swap_canvas_npc_portrait(app, &actor_key, first_frame);
        }

        // Clear the TV "Building character" banner as soon as the character's pose is live on stage.
        set_npc_building_badge(app, false, None);

        // Step 3: Finish remaining Tier-1 moods in the background so dialogue swaps are instant.
        self.run_tier(
            app,
            &players_dir,
            &media_dir,
            &actor_key,
            &character_summary,
            &ref_names,
            1,
            &TIER_1_KEYS,
            &mut manifest,
        )
        .await;

        manifest.recompute_completion();
        save_manifest_async(players_dir, manifest.clone()).await;
        let ms = saturating_millis(started.elapsed());
        app.record_line_and_echo(format!(
            "NPC_CONJURE finished actor={actor_key} mood={priority_mood} tier1_complete={} ms={ms}",
            manifest.tier1_complete
        ));
    }

    /// On-demand lazy trigger for a character's `"damage_light"` or `"damage_heavy"` strip.
    ///
    /// Never runs automatically on spawn; invoked only when gameplay transitions an actor into a
    /// damaged state. Deduplicated per `(actor_key, pose_key)` and anchored to the actor's
    /// existing `ref-<actor_key>.png` reference sheet.
    pub async fn trigger_damage_pose(
        self: &Arc<Self>,
        app: &Arc<AppState>,
        actor_key: String,
        display_name: String,
        look: String,
        damage_state: &str,
    ) -> ExpressionTriggerOutcome {
        let pose_key = match damage_state.trim().to_ascii_lowercase().as_str() {
            "light" | EXPRESSION_DAMAGE_LIGHT_KEY => EXPRESSION_DAMAGE_LIGHT_KEY,
            "heavy" | EXPRESSION_DAMAGE_HEAVY_KEY => EXPRESSION_DAMAGE_HEAVY_KEY,
            _ => return ExpressionTriggerOutcome::Disabled,
        };
        if !is_valid_actor_key(&actor_key) {
            return ExpressionTriggerOutcome::InvalidActorKey;
        }
        if !self.is_enabled() || !app.narrative().world_clock_phase().is_running() {
            return ExpressionTriggerOutcome::Disabled;
        }

        let players_dir = app.players_dir().to_path_buf();
        let check_key = actor_key.clone();
        let already_ready = tokio::task::spawn_blocking(move || {
            load_expression_manifest(&players_dir, &check_key)
                .is_some_and(|manifest| manifest.is_set_ready(pose_key))
        })
        .await
        .unwrap_or(false);
        if already_ready {
            return ExpressionTriggerOutcome::AlreadyReady;
        }

        let job_key = format!("{actor_key}:{pose_key}");
        let mut guard = self
            .in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        guard.retain(|_, job| !job.task.is_finished());
        if let Some(existing) = guard.get(&job_key)
            && !existing.task.is_finished()
        {
            return ExpressionTriggerOutcome::AlreadyInFlight;
        }
        if guard.len() >= MAXIMUM_TRACKED_JOBS {
            return ExpressionTriggerOutcome::Disabled;
        }

        let pipeline = Arc::clone(self);
        let task_app = Arc::clone(app);
        let task_actor_key = actor_key.clone();
        let task = tokio::spawn(async move {
            pipeline
                .execute_damage_pose(&task_app, task_actor_key, display_name, look, pose_key)
                .await;
        });
        guard.insert(
            job_key,
            InFlightExpressionJob {
                portrait_revision: format!("damage:{pose_key}"),
                tier1_only: true,
                task,
            },
        );
        ExpressionTriggerOutcome::Spawned
    }

    async fn execute_damage_pose(
        &self,
        app: &Arc<AppState>,
        actor_key: String,
        display_name: String,
        look: String,
        pose_key: &'static str,
    ) {
        const DAMAGE_POSE_TIER: u8 = 3;

        let started = Instant::now();
        let players_dir = app.players_dir().to_path_buf();
        let media_dir = media_directory(app.playground().files());
        let character_summary = if look.trim().is_empty() {
            format!("{display_name}, grounded tabletop fantasy townsfolk character")
        } else {
            format!("{display_name}: {}", look.trim())
        };

        let ref_file = format!("ref-{actor_key}.png");
        let ref_names = if media_dir.join(&ref_file).is_file() {
            vec![ref_file]
        } else {
            let players_dir_ref = players_dir.clone();
            let actor_key_ref = actor_key.clone();
            let media_dir_ref = media_dir.clone();
            tokio::task::spawn_blocking(move || {
                load_expression_manifest(&players_dir_ref, &actor_key_ref)
                    .and_then(|manifest| {
                        manifest
                            .sets
                            .values()
                            .find_map(|entry| entry.frames.first().cloned())
                    })
                    .filter(|file| media_dir_ref.join(file).is_file())
                    .into_iter()
                    .collect()
            })
            .await
            .unwrap_or_default()
        };

        app.record_line_and_echo(format!(
            "NPC_DAMAGE_POSE started actor={actor_key} pose={pose_key} refs={}",
            ref_names.len()
        ));

        let mut manifest = load_existing_or_npc_manifest(players_dir.clone(), actor_key.clone()).await;
        mark_set_status(
            &mut manifest,
            pose_key,
            DAMAGE_POSE_TIER,
            ExpressionSetStatus::Generating,
            Vec::new(),
        );
        save_manifest_async(players_dir.clone(), manifest).await;

        match generate_and_slice_strip(
            &self.generator,
            app,
            &players_dir,
            &media_dir,
            &actor_key,
            &character_summary,
            &ref_names,
            pose_key,
            self.strip_options,
        )
        .await
        {
            Ok(frames) => {
                let first_frame = frames.first().cloned();
                let mut latest =
                    load_existing_or_npc_manifest(players_dir.clone(), actor_key.clone()).await;
                mark_set_status(
                    &mut latest,
                    pose_key,
                    DAMAGE_POSE_TIER,
                    ExpressionSetStatus::Ready,
                    frames,
                );
                save_manifest_async(players_dir, latest).await;
                if let Some(frame) = first_frame.as_deref() {
                    hot_swap_canvas_npc_portrait(app, &actor_key, frame);
                }
                let ms = saturating_millis(started.elapsed());
                app.record_line_and_echo(format!(
                    "NPC_DAMAGE_POSE ready actor={actor_key} pose={pose_key} ms={ms}"
                ));
            }
            Err(reason) => {
                let mut latest =
                    load_existing_or_npc_manifest(players_dir.clone(), actor_key.clone()).await;
                mark_set_status(
                    &mut latest,
                    pose_key,
                    DAMAGE_POSE_TIER,
                    ExpressionSetStatus::Failed,
                    Vec::new(),
                );
                save_manifest_async(players_dir, latest).await;
                app.record_line_and_echo(format!(
                    "NPC_DAMAGE_POSE failed actor={actor_key} pose={pose_key} reason={reason}"
                ));
            }
        }
    }

    /// Runs the expression pipeline inline for `actor_key` and returns the final persisted
    /// [`ExpressionManifest`]. Intended for deterministic tests and operator tools.
    pub async fn run_actor_now(
        self: &Arc<Self>,
        app: &Arc<AppState>,
        actor_key: String,
        character_summary: String,
        reference_paths: Vec<PathBuf>,
        portrait_revision: String,
        tier1_only: bool,
    ) -> ExpressionManifest {
        if !is_valid_actor_key(&actor_key) || !self.is_enabled() {
            return ExpressionManifest::pending(actor_key, portrait_revision);
        }
        self.execute_actor(
            app,
            actor_key,
            character_summary,
            reference_paths,
            portrait_revision,
            tier1_only,
        )
        .await
    }

    async fn execute_actor(
        &self,
        app: &Arc<AppState>,
        actor_key: String,
        character_summary: String,
        reference_paths: Vec<PathBuf>,
        portrait_revision: String,
        tier1_only: bool,
    ) -> ExpressionManifest {
        let started = Instant::now();
        let players_dir = app.players_dir().to_path_buf();
        let media_dir = media_directory(app.playground().files());

        let mut manifest = load_or_init_manifest(
            players_dir.clone(),
            actor_key.clone(),
            portrait_revision.clone(),
        )
        .await;
        save_manifest_async(players_dir.clone(), manifest.clone()).await;

        let short_rev = &portrait_revision[..portrait_revision.len().min(12)];
        app.record_line_and_echo(format!(
            "HERO_EXPRESSIONS started actor={actor_key} tier1_only={tier1_only} \
             revision={short_rev}"
        ));

        let ref_names = resolve_media_references(&media_dir, &reference_paths, &self.generator);

        // Tier 1 always completes before Tier 2 begins.
        self.run_tier(
            app,
            &players_dir,
            &media_dir,
            &actor_key,
            &character_summary,
            &ref_names,
            1,
            &TIER_1_KEYS,
            &mut manifest,
        )
        .await;

        if !tier1_only {
            self.run_tier(
                app,
                &players_dir,
                &media_dir,
                &actor_key,
                &character_summary,
                &ref_names,
                2,
                &TIER_2_KEYS,
                &mut manifest,
            )
            .await;
        }

        manifest.recompute_completion();
        save_manifest_async(players_dir, manifest.clone()).await;

        let ms = saturating_millis(started.elapsed());
        app.record_line_and_echo(format!(
            "HERO_EXPRESSIONS finished actor={actor_key} tier1_complete={} \
             tier2_complete={} ms={ms}",
            manifest.tier1_complete, manifest.tier2_complete
        ));
        manifest
    }

    #[allow(clippy::too_many_arguments, reason = "internal worker")]
    async fn run_tier(
        &self,
        app: &Arc<AppState>,
        players_dir: &Path,
        media_dir: &Path,
        actor_key: &str,
        character_summary: &str,
        ref_names: &[String],
        tier: u8,
        keys: &[&'static str],
        manifest: &mut ExpressionManifest,
    ) {
        let pending_keys: Vec<&'static str> = keys
            .iter()
            .copied()
            .filter(|key| !manifest.is_set_ready(key))
            .collect();
        if pending_keys.is_empty() {
            return;
        }

        let limit = self.concurrency.clamp(1, MAX_EXPRESSION_CONCURRENCY);
        let mut queue = pending_keys.into_iter();
        let mut running: JoinSet<(&'static str, Result<Vec<String>, String>)> = JoinSet::new();

        for mood_key in queue.by_ref().take(limit) {
            mark_set_status(
                manifest,
                mood_key,
                tier,
                ExpressionSetStatus::Generating,
                Vec::new(),
            );
            save_manifest_async(players_dir.to_path_buf(), manifest.clone()).await;
            self.spawn_strip_task(
                &mut running,
                app,
                players_dir,
                media_dir,
                actor_key,
                character_summary,
                ref_names,
                mood_key,
            );
        }

        while let Some(joined) = running.join_next().await {
            if let Ok((mood_key, outcome)) = joined {
                match outcome {
                    Ok(frames) => {
                        mark_set_status(
                            manifest,
                            mood_key,
                            tier,
                            ExpressionSetStatus::Ready,
                            frames,
                        );
                    }
                    Err(reason) => {
                        app.record_line_and_echo(format!(
                            "HERO_EXPRESSIONS strip_failed actor={actor_key} mood={mood_key} \
                             tier={tier} reason={reason}"
                        ));
                        mark_set_status(
                            manifest,
                            mood_key,
                            tier,
                            ExpressionSetStatus::Failed,
                            Vec::new(),
                        );
                    }
                }
                manifest.recompute_completion();
                save_manifest_async(players_dir.to_path_buf(), manifest.clone()).await;
            }

            if let Some(next_key) = queue.next() {
                mark_set_status(
                    manifest,
                    next_key,
                    tier,
                    ExpressionSetStatus::Generating,
                    Vec::new(),
                );
                save_manifest_async(players_dir.to_path_buf(), manifest.clone()).await;
                self.spawn_strip_task(
                    &mut running,
                    app,
                    players_dir,
                    media_dir,
                    actor_key,
                    character_summary,
                    ref_names,
                    next_key,
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments, reason = "internal spawner")]
    fn spawn_strip_task(
        &self,
        running: &mut JoinSet<(&'static str, Result<Vec<String>, String>)>,
        app: &Arc<AppState>,
        players_dir: &Path,
        media_dir: &Path,
        actor_key: &str,
        character_summary: &str,
        ref_names: &[String],
        mood_key: &'static str,
    ) {
        let generator = Arc::clone(&self.generator);
        let owner = Arc::clone(app);
        let players_dir = players_dir.to_path_buf();
        let media_dir = media_dir.to_path_buf();
        let actor_key = actor_key.to_owned();
        let summary = character_summary.to_owned();
        let refs = ref_names.to_vec();
        let strip_options = self.strip_options;

        running.spawn(async move {
            let outcome = generate_and_slice_strip(
                &generator,
                &owner,
                &players_dir,
                &media_dir,
                &actor_key,
                &summary,
                &refs,
                mood_key,
                strip_options,
            )
            .await;
            (mood_key, outcome)
        });
    }
}

fn resolve_variation_cues(app: &AppState, mood_key: &str) -> [String; STRIP_VARIATIONS] {
    let normalized = mood_key.trim().to_ascii_lowercase();
    if let Some(plan) = app.narrative().lua_runtime().plan_expressions(Some(app))
        && let Some(slot) = plan
            .slots
            .into_iter()
            .find(|slot| slot.key.trim().eq_ignore_ascii_case(&normalized))
        && slot.cues.iter().all(|cue| !cue.trim().is_empty())
    {
        return slot.cues;
    }
    variation_cues_for(mood_key).map(str::to_owned)
}

#[allow(clippy::too_many_arguments, reason = "internal helper")]
async fn generate_and_slice_strip(
    generator: &Arc<ImageGenerator>,
    app: &Arc<AppState>,
    players_dir: &Path,
    media_dir: &Path,
    actor_key: &str,
    character_summary: &str,
    ref_names: &[String],
    mood_key: &str,
    strip_options: ExpressionStripOptions,
) -> Result<Vec<String>, String> {
    let cues = resolve_variation_cues(app.as_ref(), mood_key);
    let cue_refs = [cues[0].as_str(), cues[1].as_str(), cues[2].as_str()];
    let mut prompt = build_expression_strip_prompt(character_summary, mood_key, cue_refs);
    prompt.push_str(
        " Art direction: cohesive painterly dark-fantasy realism matching a unified tabletop \
         storybook palette; natural, grounded anatomical proportions with realistic head-to-body \
         ratios (never chibi, caricature, or bobblehead head exaggeration, even for gnomes, \
         halflings, or small folk); keep all limbs and hands strictly inside each panel's own \
         1/3 vertical column with generous green-screen margin between panels so neighboring \
         poses never bleed across boundaries.",
    );
    let strip_name = strip_media_name(actor_key, mood_key);

    let mut request = ImageRequest::new(
        &prompt,
        &strip_name,
        Some(Purpose::Figure),
        Some(Aspect::WIDE),
    )
    .map_err(|error| error.key().to_owned())?;

    if !ref_names.is_empty() {
        request = request
            .following(ref_names)
            .map_err(|error| error.key().to_owned())?
            .showing_sheets(Some(SheetPick::Whole));
    }

    let started = generator
        .start(app, request)
        .await
        .map_err(|error| error.key().to_owned())?;
    let mut cancel_guard = CancelImageJobOnDrop {
        generator: Arc::clone(generator),
        job_id: Some(started.view.job),
    };
    let finished = started.finished.await;
    cancel_guard.job_id = None;

    let media_file = match finished {
        Ok(Ok(view)) => match view.state {
            JobState::Stored { provenance, .. } => provenance.media_file,
            JobState::Failed { error, .. } => return Err(error.key().to_owned()),
            JobState::Running => return Err("stopped".to_owned()),
        },
        Ok(Err(error)) => return Err(error.key().to_owned()),
        Err(_) => return Err("stopped".to_owned()),
    };

    let strip_path = media_dir.join(&media_file);
    let media_dir = media_dir.to_path_buf();
    let players_dir = players_dir.to_path_buf();
    let actor_key = actor_key.to_owned();
    let mood = mood_key.to_owned();

    tokio::task::spawn_blocking(move || {
        let strip_bytes = std::fs::read(&strip_path).map_err(|_| "strip_unreadable".to_owned())?;
        let sliced = slice_expression_strip(&strip_bytes, &strip_options)
            .map_err(|_| "strip_slice_failed".to_owned())?;
        let out_dir = actor_expressions_dir(&players_dir, &actor_key);
        let mut frame_paths = Vec::with_capacity(STRIP_VARIATIONS);
        for (idx, frame) in sliced.into_iter().enumerate() {
            let number = idx + 1;
            let cleaned_png =
                filter_detached_edge_islands_png(&frame.png_bytes).unwrap_or(frame.png_bytes);
            let file_name = expression_frame_file_name(&mood, number);
            write_atomically(&out_dir, &file_name, &cleaned_png)
                .map_err(|_| "frame_write_failed".to_owned())?;
            let flat_media_name = format!("expr-{actor_key}-{mood}-{number}.png");
            write_atomically(&media_dir, &flat_media_name, &cleaned_png)
                .map_err(|_| "media_frame_write_failed".to_owned())?;
            frame_paths.push(flat_media_name);
        }
        Ok(frame_paths)
    })
    .await
    .map_err(|_| "slice_task_stopped".to_owned())?
}

fn mark_set_status(
    manifest: &mut ExpressionManifest,
    mood_key: &str,
    tier: u8,
    status: ExpressionSetStatus,
    frames: Vec<String>,
) {
    manifest.sets.insert(
        mood_key.to_owned(),
        ExpressionSetEntry {
            key: mood_key.to_owned(),
            tier,
            status,
            frames,
        },
    );
}

fn strip_media_name(actor_key: &str, mood_key: &str) -> String {
    let raw = format!("expr-{actor_key}-{mood_key}");
    if raw.len() <= MAXIMUM_NAME_CHARS {
        return raw;
    }
    let digest = Sha256::digest(raw.as_bytes());
    let short_hash = hex_lower(&digest[..6]);
    let suffix = format!("-{short_hash}");
    let prefix_len = MAXIMUM_NAME_CHARS.saturating_sub(suffix.len());
    format!("{}{suffix}", &raw[..prefix_len])
}

fn resolve_media_references(
    media_dir: &Path,
    reference_paths: &[PathBuf],
    generator: &ImageGenerator,
) -> Vec<String> {
    let max_refs = generator.backend_limits().maximum_pictures.min(3);
    if max_refs == 0 {
        return Vec::new();
    }
    let mut names = Vec::with_capacity(max_refs);
    for path in reference_paths {
        if names.len() >= max_refs {
            break;
        }
        let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if crate::locate::check_picture_name(file_name).is_err() {
            continue;
        }
        if !media_dir.join(file_name).is_file() {
            continue;
        }
        if !names.iter().any(|existing| existing == file_name) {
            names.push(file_name.to_owned());
        }
    }
    names
}

struct HeroExpressionPlan {
    character_summary: String,
    reference_paths: Vec<PathBuf>,
    portrait_revision: String,
}

async fn load_hero_expression_plan(app: &AppState, hero_id: u64) -> Option<HeroExpressionPlan> {
    let record = {
        let mut open = app.seats().open().await.ok()?;
        open.books().hero(hero_id)?.clone()
    };
    let sheet = record.pack.sheet.picture().map(str::to_owned);
    let headshot = record.pack.headshot.picture().map(str::to_owned);
    let ready = record.pack.ready.picture().map(str::to_owned);
    let portrait = record.portrait.clone();
    let media_dir = media_directory(app.playground().files());
    let species = record.species.clone();
    let class = record.class.clone();

    tokio::task::spawn_blocking(move || {
        let mut reference_paths = Vec::new();
        for candidate in [sheet, headshot, ready, portrait].into_iter().flatten() {
            let full = media_dir.join(&candidate);
            if full.is_file() && !reference_paths.contains(&full) {
                reference_paths.push(full);
            }
        }
        if reference_paths.is_empty() {
            return None;
        }

        let mut hasher = Sha256::new();
        for path in &reference_paths {
            if let Some(name) = path.file_name().and_then(|name| name.to_str()) {
                hasher.update(name.as_bytes());
                hasher.update([0u8]);
            }
            if let Ok(bytes) = std::fs::read(path) {
                hasher.update(&bytes);
                hasher.update([1u8]);
            }
        }
        let portrait_revision = hex_lower(&hasher.finalize());
        let character_summary = format!("{} {} adventurer", species.trim(), class.trim());

        Some(HeroExpressionPlan {
            character_summary,
            reference_paths,
            portrait_revision,
        })
    })
    .await
    .ok()
    .flatten()
}

/// On-demand helper that lazily conjures an actor's `"damage_light"` or `"damage_heavy"`
/// expression strip from their existing `ref-<actor_key>.png` reference sheet, updates their
/// persisted [`ExpressionManifest`], and hot-swaps the live stage figure when ready.
pub async fn ensure_actor_damage_pose(
    app: &Arc<AppState>,
    actor_key: String,
    display_name: String,
    look: String,
    damage_state: &str,
) -> ExpressionTriggerOutcome {
    let Some(look_service) = app.look() else {
        return ExpressionTriggerOutcome::Disabled;
    };
    look_service
        .expressions_pipeline()
        .trigger_damage_pose(app, actor_key, display_name, look, damage_state)
        .await
}

async fn load_existing_or_npc_manifest(
    players_dir: PathBuf,
    actor_key: String,
) -> ExpressionManifest {
    let fallback_key = actor_key.clone();
    tokio::task::spawn_blocking(move || {
        load_expression_manifest(&players_dir, &actor_key).unwrap_or_else(|| {
            let revision = format!("npc-v1:{actor_key}");
            ExpressionManifest::pending(actor_key, revision)
        })
    })
    .await
    .unwrap_or_else(|_| {
        let revision = format!("npc-v1:{fallback_key}");
        ExpressionManifest::pending(fallback_key, revision)
    })
}

async fn load_or_init_manifest(
    players_dir: PathBuf,
    actor_key: String,
    portrait_revision: String,
) -> ExpressionManifest {
    let fallback_key = actor_key.clone();
    let fallback_rev = portrait_revision.clone();
    tokio::task::spawn_blocking(move || {
        if let Some(mut existing) = load_expression_manifest(&players_dir, &actor_key)
            && existing.portrait_revision == portrait_revision
        {
            // Ensure all 14 canonical keys exist even if loaded from an older partial manifest.
            for key in TIER_1_KEYS {
                existing
                    .sets
                    .entry(key.to_owned())
                    .or_insert_with(|| ExpressionSetEntry {
                        key: key.to_owned(),
                        tier: 1,
                        status: ExpressionSetStatus::Pending,
                        frames: Vec::new(),
                    });
            }
            for key in TIER_2_KEYS {
                existing
                    .sets
                    .entry(key.to_owned())
                    .or_insert_with(|| ExpressionSetEntry {
                        key: key.to_owned(),
                        tier: 2,
                        status: ExpressionSetStatus::Pending,
                        frames: Vec::new(),
                    });
            }
            existing.recompute_completion();
            return existing;
        }
        ExpressionManifest::pending(actor_key, portrait_revision)
    })
    .await
    .unwrap_or_else(|_| ExpressionManifest::pending(fallback_key, fallback_rev))
}

async fn save_manifest_async(players_dir: PathBuf, manifest: ExpressionManifest) {
    let _ = tokio::task::spawn_blocking(move || {
        let _ = save_expression_manifest(&players_dir, &manifest);
    })
    .await;
}

fn hex_lower(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(DIGITS[usize::from(byte >> 4)] as char);
        out.push(DIGITS[usize::from(byte & 0x0f)] as char);
    }
    out
}

fn canonical_mood_key(raw: &str) -> &'static str {
    let lower = raw.trim().to_ascii_lowercase();
    for key in TIER_1_KEYS.iter().chain(TIER_2_KEYS.iter()) {
        if *key == lower {
            return key;
        }
    }
    match lower.as_str() {
        "curious" | "alert" | "startled" => "surprise",
        "pensive" | "solemn" | "worried" => "sadness",
        "angry" | "annoyed" | "hostile" => "irritation",
        "nervous" | "afraid" | "wary" => "fear",
        _ => "trust",
    }
}

/// Toggles a live TV status badge right under the DungeonFlux logo while an NPC character's
/// reference sheet & scene-matched emotional pose are being built.
fn set_npc_building_badge(app: &AppState, active: bool, character_name: Option<&str>) {
    use crate::narrative::lua_runtime::UiCrudRequest;
    use df_roleplay_script::{UiBlockKind, UiCustomBlock, UiMountSlot, UiSurface};
    if active {
        let label = match character_name {
            Some(name) if !name.trim().is_empty() => format!("Building character — {name}…"),
            _ => "Building character…".to_owned(),
        };
        let _ = app
            .narrative()
            .lua_runtime()
            .apply_ui_crud(UiCrudRequest::CreateBlock(UiCustomBlock {
                id: "npc_building_badge".to_owned(),
                surface: UiSurface::Tv,
                slot: UiMountSlot::TvHeading,
                kind: UiBlockKind::Badge,
                label: Some(label.clone()),
                tone: Some("gold".to_owned()),
                order: 6,
                visible: true,
                ..UiCustomBlock::default()
            }));
        app.record_line(format!(
            "NARRATIVE badge_state id=npc_building_badge visible=true label={label:?}"
        ));
    } else {
        let _ = app
            .narrative()
            .lua_runtime()
            .apply_ui_crud(UiCrudRequest::DeleteBlock {
                id: "npc_building_badge".to_owned(),
            });
        app.record_line(
            "NARRATIVE badge_state id=npc_building_badge visible=false label=\"\"".to_owned(),
        );
    }
}

/// Immediately swaps a staged NPC's `portrait` field on the live Canvas so its bouncing
/// fire-spirit placeholder transforms directly into its scene-matched full-body cutout.
fn hot_swap_canvas_npc_portrait(app: &AppState, actor_key: &str, frame_relative_path: &str) {
    let Ok(element_id) = df_table::element::ElementId::new(&format!("sb_{actor_key}")) else {
        return;
    };
    let Ok(portrait_field) = df_table::element::FieldName::new("portrait") else {
        return;
    };
    let file_name = Path::new(frame_relative_path)
        .file_name()
        .and_then(std::ffi::OsStr::to_str)
        .unwrap_or(frame_relative_path)
        .to_owned();
    let changed = {
        let mut canvas = app.canvas();
        canvas
            .apply(
                df_table::canvas::CanvasEffect::Set {
                    id: element_id,
                    field: portrait_field,
                    value: df_table::element::FieldValue::Text(file_name.clone()),
                },
                app.sink(),
            )
            .is_ok()
    };
    if changed {
        app.announce_change();
        app.record_line_and_echo(format!(
            "NPC_CONJURE swapped actor={actor_key} portrait={file_name}"
        ));
    }
}

/// Minimum alpha value treated as an opaque foreground pixel for connected-component island
/// filtering.
const ISLAND_ALPHA_THRESHOLD: u8 = 16;

/// Maximum decoded PNG buffer size admitted by [`filter_detached_edge_islands_png`] (64 MiB).
const MAX_ISLAND_FILTER_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy)]
struct IslandComponent {
    pixel_count: usize,
    min_x: usize,
    max_x: usize,
    min_y: usize,
    max_y: usize,
}

/// Removes small detached floating islands (such as an outstretched hand from a neighboring panel
/// bleeding across a 1/3 expression-strip slice boundary) from a post-chroma-key RGBA buffer.
///
/// Finds all 8-connected opaque regions (`alpha >= 16`), keeps the largest primary silhouette plus
/// any secondary component that is either large enough (`>= 1/6` of primary pixel count) or close
/// to the primary bounding box away from the left/right edges, and zeroes out (`[0, 0, 0, 0]`)
/// detached edge islands and distant specks. Returns the number of pixels cleared.
pub fn remove_detached_edge_islands_rgba(rgba: &mut [u8], width: usize, height: usize) -> usize {
    let total = match width.checked_mul(height) {
        Some(n) if n > 0 && rgba.len() >= n.saturating_mul(4) => n,
        _ => return 0,
    };

    let mut labels = vec![0u32; total];
    let mut components: Vec<IslandComponent> = Vec::new();
    let mut queue: VecDeque<(usize, usize)> = VecDeque::new();

    for start_y in 0..height {
        for start_x in 0..width {
            let start_idx = start_y * width + start_x;
            if labels[start_idx] != 0 || rgba[start_idx * 4 + 3] < ISLAND_ALPHA_THRESHOLD {
                continue;
            }
            let comp_id = (components.len() + 1) as u32;
            labels[start_idx] = comp_id;
            queue.push_back((start_x, start_y));

            let mut comp = IslandComponent {
                pixel_count: 0,
                min_x: start_x,
                max_x: start_x,
                min_y: start_y,
                max_y: start_y,
            };

            while let Some((x, y)) = queue.pop_front() {
                comp.pixel_count += 1;
                comp.min_x = comp.min_x.min(x);
                comp.max_x = comp.max_x.max(x);
                comp.min_y = comp.min_y.min(y);
                comp.max_y = comp.max_y.max(y);

                let y_lo = y.saturating_sub(1);
                let y_hi = (y + 1).min(height - 1);
                let x_lo = x.saturating_sub(1);
                let x_hi = (x + 1).min(width - 1);
                for ny in y_lo..=y_hi {
                    let row = ny * width;
                    for nx in x_lo..=x_hi {
                        if nx == x && ny == y {
                            continue;
                        }
                        let nidx = row + nx;
                        if labels[nidx] == 0 && rgba[nidx * 4 + 3] >= ISLAND_ALPHA_THRESHOLD {
                            labels[nidx] = comp_id;
                            queue.push_back((nx, ny));
                        }
                    }
                }
            }

            components.push(comp);
        }
    }

    if components.len() <= 1 {
        return 0;
    }

    let (primary_idx, primary) = components
        .iter()
        .enumerate()
        .max_by_key(|(_, comp)| comp.pixel_count)
        .map_or((0, components[0]), |(idx, comp)| (idx, *comp));
    let primary_id = (primary_idx + 1) as u32;

    let edge_margin = ((width as f32) * 0.14).ceil() as usize;
    let close_px = (width.max(height) / 25).max(8);

    let mut keep = vec![false; components.len() + 1];
    keep[primary_id as usize] = true;

    for (idx, comp) in components.iter().enumerate() {
        let comp_id = idx + 1;
        if comp_id == primary_id as usize {
            continue;
        }
        let large_enough = comp.pixel_count.saturating_mul(6) >= primary.pixel_count;
        if large_enough {
            keep[comp_id] = true;
            continue;
        }

        let near_left = comp.min_x <= edge_margin;
        let near_right = comp.max_x.saturating_add(edge_margin) >= width.saturating_sub(1);
        let gap_x = if comp.max_x < primary.min_x {
            primary.min_x - comp.max_x
        } else if comp.min_x > primary.max_x {
            comp.min_x - primary.max_x
        } else {
            0
        };
        let gap_y = if comp.max_y < primary.min_y {
            primary.min_y - comp.max_y
        } else if comp.min_y > primary.max_y {
            comp.min_y - primary.max_y
        } else {
            0
        };

        if !near_left && !near_right && gap_x <= close_px && gap_y <= close_px {
            keep[comp_id] = true;
        }
    }

    let mut cleared = 0usize;
    for (idx, &comp_id) in labels.iter().enumerate() {
        if comp_id != 0 && !keep[comp_id as usize] {
            let px = idx * 4;
            rgba[px] = 0;
            rgba[px + 1] = 0;
            rgba[px + 2] = 0;
            rgba[px + 3] = 0;
            cleared += 1;
        }
    }
    cleared
}

/// Decodes a sliced RGBA PNG frame, applies [`remove_detached_edge_islands_rgba`], and re-encodes
/// as RGBA PNG bytes when any detached island pixels were cleared (returning the original bytes
/// untouched if nothing needed removal).
pub fn filter_detached_edge_islands_png(png_bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut decoder = png::Decoder::new(Cursor::new(png_bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder
        .read_info()
        .map_err(|_| "island_filter_decode_info_failed".to_owned())?;
    let buf_size = reader
        .output_buffer_size()
        .ok_or_else(|| "island_filter_buffer_size_failed".to_owned())?;
    if buf_size == 0 || buf_size > MAX_ISLAND_FILTER_BYTES {
        return Err("island_filter_buffer_out_of_bounds".to_owned());
    }
    let mut raw = vec![0u8; buf_size];
    let info = reader
        .next_frame(&mut raw)
        .map_err(|_| "island_filter_decode_frame_failed".to_owned())?;
    if info.color_type != png::ColorType::Rgba {
        return Ok(png_bytes.to_vec());
    }
    let width = info.width as usize;
    let height = info.height as usize;
    let byte_len = width
        .checked_mul(height)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| "island_filter_dim_overflow".to_owned())?;
    let rgba = &mut raw[..byte_len];

    let cleared = remove_detached_edge_islands_rgba(rgba, width, height);
    if cleared == 0 {
        return Ok(png_bytes.to_vec());
    }

    let mut out = Vec::with_capacity(png_bytes.len());
    {
        let mut encoder = png::Encoder::new(&mut out, info.width, info.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|_| "island_filter_encode_header_failed".to_owned())?;
        writer
            .write_image_data(rgba)
            .map_err(|_| "island_filter_encode_data_failed".to_owned())?;
    }
    Ok(out)
}

#[cfg(test)]
mod island_filter_tests {
    use super::*;

    fn encode_rgba_png(rgba: &[u8], width: u32, height: u32) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("write PNG header");
        writer.write_image_data(rgba).expect("write PNG data");
        drop(writer);
        out
    }

    fn decode_rgba_png(bytes: &[u8]) -> (Vec<u8>, u32, u32) {
        let mut decoder = png::Decoder::new(Cursor::new(bytes));
        decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut reader = decoder.read_info().expect("read PNG info");
        let mut buf = vec![0u8; reader.output_buffer_size().expect("buf size")];
        let info = reader.next_frame(&mut buf).expect("decode PNG frame");
        buf.truncate((info.width * info.height * 4) as usize);
        (buf, info.width, info.height)
    }

    fn fill_rect(
        rgba: &mut [u8],
        width: usize,
        x0: usize,
        y0: usize,
        x1: usize,
        y1: usize,
        color: [u8; 4],
    ) {
        for y in y0..y1 {
            for x in x0..x1 {
                let idx = (y * width + x) * 4;
                rgba[idx..idx + 4].copy_from_slice(&color);
            }
        }
    }

    #[test]
    fn detached_edge_hand_island_is_removed_while_body_and_close_detail_remain() {
        let width = 120usize;
        let height = 180usize;
        let mut rgba = vec![0u8; width * height * 4];

        // Primary character body centered in frame (50x140 = 7000 px).
        fill_rect(&mut rgba, width, 35, 25, 85, 165, [180, 120, 90, 255]);
        // Detached floating hand bleeding across the left 1/3 boundary (14x22 = 308 px).
        fill_rect(&mut rgba, width, 0, 78, 14, 100, [210, 165, 130, 255]);
        // Detached floating fingertip island on the right 1/3 boundary (12x18 = 216 px).
        fill_rect(&mut rgba, width, 108, 82, 120, 100, [210, 165, 130, 255]);
        // Small non-edge floating accessory close to the character's head (6x6 = 36 px).
        fill_rect(&mut rgba, width, 57, 16, 63, 22, [240, 200, 90, 255]);

        let input_png = encode_rgba_png(&rgba, width as u32, height as u32);
        let output_png =
            filter_detached_edge_islands_png(&input_png).expect("island filter succeeds");
        let (cleaned, out_w, out_h) = decode_rgba_png(&output_png);
        assert_eq!((out_w as usize, out_h as usize), (width, height));

        // Left & right detached edge hand islands must be completely cleared.
        for y in 78..100 {
            for x in 0..14 {
                assert_eq!(
                    cleaned[(y * width + x) * 4 + 3],
                    0,
                    "left detached edge island pixel ({x},{y}) should be cleared"
                );
            }
        }
        for y in 82..100 {
            for x in 108..120 {
                assert_eq!(
                    cleaned[(y * width + x) * 4 + 3],
                    0,
                    "right detached edge island pixel ({x},{y}) should be cleared"
                );
            }
        }

        // Main body must remain completely intact.
        assert_eq!(cleaned[(90 * width + 60) * 4 + 3], 255);
        // Close non-edge accessory above the head must remain intact.
        assert_eq!(cleaned[(18 * width + 60) * 4 + 3], 255);
    }
}
