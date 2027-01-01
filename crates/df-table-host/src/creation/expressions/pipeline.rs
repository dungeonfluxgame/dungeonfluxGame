//! Bounded background expression strip pipeline for heroes and scheduled actors.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use sha2::{Digest, Sha256};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::Instant;

use df_imagery::expression_strip::ExpressionStripOptions;
use df_types::saturating_millis;

use super::cues::{TIER_1_KEYS, TIER_2_KEYS};
use super::manifest::{
    ExpressionManifest, ExpressionSetStatus, hero_actor_key, is_valid_actor_key,
    load_expression_manifest, load_or_init_manifest, mark_set_status, save_manifest_async,
};
use super::strip::{
    StripRenderContext, generate_and_slice_strip, hex_lower, resolve_media_references,
};
use crate::creation::model_3d::parse_env_toggle;
use crate::imagegen::ImageGenerator;
use crate::media_library::media_directory;
use crate::state::AppState;

/// Environment toggle enabling or disabling async hero expression strip generation
/// (`true`/`false`).
pub const HERO_EXPRESSIONS_VARIABLE: &str = "DF_HERO_EXPRESSIONS";

/// Default number of concurrent strip generation requests per actor.
pub const DEFAULT_EXPRESSION_CONCURRENCY: usize = 2;

const MAX_EXPRESSION_CONCURRENCY: usize = 4;
pub(in crate::creation::expressions) const MAXIMUM_TRACKED_JOBS: usize = 128;

/// Minimum shared session compute pool balance required before queuing background Tier-1
/// expression strips (`$0.75`), keeping headroom free for live TTS, narration, and scene plates
/// (`BL-02`).
pub(in crate::creation::expressions) const EXPRESSION_TIER1_HEADROOM_MICRO_USD: u64 = 750_000;
/// Minimum shared session compute pool balance required before queuing optional Tier-2 expression
/// strips (`$1.50`).
const EXPRESSION_TIER2_HEADROOM_MICRO_USD: u64 = 1_500_000;

pub(in crate::creation::expressions) fn has_expression_pool_headroom(
    app: &AppState,
    headroom_micro_usd: u64,
) -> bool {
    !app.spend().enforced() || app.spend().pool_balance_micro_usd() >= headroom_micro_usd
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

pub(in crate::creation::expressions) struct InFlightExpressionJob {
    pub(in crate::creation::expressions) portrait_revision: String,
    pub(in crate::creation::expressions) tier1_only: bool,
    pub(in crate::creation::expressions) task: JoinHandle<()>,
}

/// Owner of bounded background expression strip generation jobs for heroes and scheduled NPCs.
pub struct HeroExpressionPipeline {
    pub(in crate::creation::expressions) generator: Arc<ImageGenerator>,
    enabled: bool,
    runtime_enabled: Arc<AtomicBool>,
    concurrency: usize,
    pub(in crate::creation::expressions) strip_options: ExpressionStripOptions,
    pub(in crate::creation::expressions) in_flight: Mutex<BTreeMap<String, InFlightExpressionJob>>,
}

impl HeroExpressionPipeline {
    fn with_enabled(generator: Arc<ImageGenerator>, enabled: bool) -> Self {
        Self {
            generator,
            enabled,
            runtime_enabled: Arc::new(AtomicBool::new(true)),
            concurrency: DEFAULT_EXPRESSION_CONCURRENCY,
            strip_options: ExpressionStripOptions::default(),
            in_flight: Mutex::new(BTreeMap::new()),
        }
    }

    /// Creates an enabled pipeline using `generator` with default concurrency (`2`).
    #[must_use]
    pub fn new(generator: Arc<ImageGenerator>) -> Self {
        Self::with_enabled(generator, true)
    }

    /// Creates a disabled pipeline that never spawns background jobs (default for unit tests).
    #[must_use]
    pub fn disabled(generator: Arc<ImageGenerator>) -> Self {
        Self::with_enabled(generator, false)
    }

    /// Creates a pipeline configured from `DF_HERO_EXPRESSIONS` (default enabled when image
    /// generation is available).
    #[must_use]
    pub fn from_environment(generator: Arc<ImageGenerator>) -> Self {
        let toggle = crate::environment::text(HERO_EXPRESSIONS_VARIABLE);
        let enabled = parse_env_toggle(toggle.as_deref(), true);
        Self::with_enabled(generator, enabled)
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

    /// Live-toggles background expression strip generation on or off at runtime.
    pub(crate) fn set_runtime_enabled(&self, enabled: bool) {
        self.runtime_enabled.store(enabled, Ordering::Relaxed);
    }

    /// Whether expression generation is enabled and the underlying image generator can produce
    /// artwork.
    #[must_use]
    pub fn is_enabled(&self) -> bool {
        self.enabled && self.runtime_enabled.load(Ordering::Relaxed) && self.generator.generates()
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
        if !self.is_enabled() || !app.toggles().is_enabled("visuals.hero_expressions", true) {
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
        if !self.is_enabled() || !app.toggles().is_enabled("visuals.hero_expressions", true) {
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
        if !is_valid_actor_key(&actor_key)
            || !self.is_enabled()
            || !app.toggles().is_enabled("visuals.hero_expressions", true)
        {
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
        let ctx = StripRenderContext {
            app,
            players_dir: &players_dir,
            media_dir: &media_dir,
            actor_key: &actor_key,
            character_summary: &character_summary,
            ref_names: &ref_names,
        };

        // Tier 1 always completes before Tier 2 begins; stop early if session compute headroom
        // runs low so live TTS/narration/plates are never starved (`BL-02`).
        let paused_for_pool = self.run_tier(&ctx, 1, &TIER_1_KEYS, &mut manifest).await;

        if !tier1_only && !paused_for_pool {
            let _ = self.run_tier(&ctx, 2, &TIER_2_KEYS, &mut manifest).await;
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

    /// Runs pending expression strips for `tier`. Returns `true` if generation paused early due to
    /// low or exhausted session compute pool headroom (`BL-02`).
    pub(in crate::creation::expressions) async fn run_tier(
        &self,
        ctx: &StripRenderContext<'_>,
        tier: u8,
        keys: &[&'static str],
        manifest: &mut ExpressionManifest,
    ) -> bool {
        let headroom = if tier <= 1 {
            EXPRESSION_TIER1_HEADROOM_MICRO_USD
        } else {
            EXPRESSION_TIER2_HEADROOM_MICRO_USD
        };
        if !has_expression_pool_headroom(ctx.app, headroom) {
            ctx.app.record_line_and_echo(format!(
                "HERO_EXPRESSIONS paused_low_pool actor={} tier={tier} \
                 balance_micro_usd={} required_headroom_micro_usd={headroom}",
                ctx.actor_key,
                ctx.app.spend().pool_balance_micro_usd()
            ));
            return true;
        }

        let pending_keys: Vec<&'static str> = keys
            .iter()
            .copied()
            .filter(|key| !manifest.is_set_ready(key))
            .collect();
        if pending_keys.is_empty() {
            return false;
        }

        let limit = self.concurrency.clamp(1, MAX_EXPRESSION_CONCURRENCY);
        let mut queue = pending_keys.into_iter();
        let mut running: JoinSet<(&'static str, Result<Vec<String>, String>)> = JoinSet::new();
        let mut paused_for_pool = false;

        for mood_key in queue.by_ref().take(limit) {
            if !has_expression_pool_headroom(ctx.app, headroom) {
                paused_for_pool = true;
                ctx.app.record_line_and_echo(format!(
                    "HERO_EXPRESSIONS paused_low_pool actor={} tier={tier} \
                     balance_micro_usd={} required_headroom_micro_usd={headroom}",
                    ctx.actor_key,
                    ctx.app.spend().pool_balance_micro_usd()
                ));
                break;
            }
            mark_set_status(
                manifest,
                mood_key,
                tier,
                ExpressionSetStatus::Generating,
                Vec::new(),
            );
            save_manifest_async(ctx.players_dir.to_path_buf(), manifest.clone()).await;
            self.spawn_strip_task(&mut running, ctx, mood_key);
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
                    Err(reason) if reason == "insufficient_pool" => {
                        paused_for_pool = true;
                        ctx.app.record_line_and_echo(format!(
                            "HERO_EXPRESSIONS paused_insufficient_pool actor={} mood={mood_key} \
                             tier={tier}",
                            ctx.actor_key
                        ));
                        mark_set_status(
                            manifest,
                            mood_key,
                            tier,
                            ExpressionSetStatus::Pending,
                            Vec::new(),
                        );
                    }
                    Err(reason) => {
                        ctx.app.record_line_and_echo(format!(
                            "HERO_EXPRESSIONS strip_failed actor={} mood={mood_key} \
                             tier={tier} reason={reason}",
                            ctx.actor_key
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
                save_manifest_async(ctx.players_dir.to_path_buf(), manifest.clone()).await;
            }

            if paused_for_pool {
                continue;
            }
            if !has_expression_pool_headroom(ctx.app, headroom) {
                paused_for_pool = true;
                ctx.app.record_line_and_echo(format!(
                    "HERO_EXPRESSIONS paused_low_pool actor={} tier={tier} \
                     balance_micro_usd={} required_headroom_micro_usd={headroom}",
                    ctx.actor_key,
                    ctx.app.spend().pool_balance_micro_usd()
                ));
                continue;
            }
            if let Some(next_key) = queue.next() {
                mark_set_status(
                    manifest,
                    next_key,
                    tier,
                    ExpressionSetStatus::Generating,
                    Vec::new(),
                );
                save_manifest_async(ctx.players_dir.to_path_buf(), manifest.clone()).await;
                self.spawn_strip_task(&mut running, ctx, next_key);
            }
        }
        paused_for_pool
    }

    fn spawn_strip_task(
        &self,
        running: &mut JoinSet<(&'static str, Result<Vec<String>, String>)>,
        ctx: &StripRenderContext<'_>,
        mood_key: &'static str,
    ) {
        let generator = Arc::clone(&self.generator);
        let owner = Arc::clone(ctx.app);
        let players_dir = ctx.players_dir.to_path_buf();
        let media_dir = ctx.media_dir.to_path_buf();
        let actor_key = ctx.actor_key.to_owned();
        let summary = ctx.character_summary.to_owned();
        let refs = ctx.ref_names.to_vec();
        let strip_options = self.strip_options;

        running.spawn(async move {
            let owned_ctx = StripRenderContext {
                app: &owner,
                players_dir: &players_dir,
                media_dir: &media_dir,
                actor_key: &actor_key,
                character_summary: &summary,
                ref_names: &refs,
            };
            let outcome =
                generate_and_slice_strip(&generator, &owned_ctx, mood_key, strip_options).await;
            (mood_key, outcome)
        });
    }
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
