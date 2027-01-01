//! Live-scene NPC conjuration, lazy damage-pose strips, TV status badge, and canvas hot-swapping.

use std::path::Path;
use std::sync::{Arc, PoisonError};

use tokio::time::Instant;

use df_types::saturating_millis;

use super::cues::{
    EXPRESSION_DAMAGE_HEAVY_KEY, EXPRESSION_DAMAGE_LIGHT_KEY, TIER_1_KEYS, canonical_mood_key,
};
use super::manifest::{
    ExpressionSetStatus, is_valid_actor_key, load_existing_or_npc_manifest,
    load_expression_manifest, load_or_init_manifest, mark_set_status, save_manifest_async,
};
use super::pipeline::{
    ExpressionTriggerOutcome, HeroExpressionPipeline, InFlightExpressionJob, MAXIMUM_TRACKED_JOBS,
};
use super::strip::{
    StripRenderContext, cutout_style_avoid_terms, generate_and_slice_strip, run_image_request,
};
use crate::imagegen::{ImageRequest, Purpose};
use crate::media_library::media_directory;
use crate::state::AppState;

fn npc_character_summary(display_name: &str, brief: &str) -> String {
    if brief.trim().is_empty() {
        format!("{display_name}, grounded live-action dark-fantasy townsfolk character")
    } else {
        format!("{display_name}: {}", brief.trim())
    }
}

impl HeroExpressionPipeline {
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
        let character_summary = npc_character_summary(&display_name, &visual_brief);

        let mut manifest =
            load_or_init_manifest(players_dir.clone(), actor_key.clone(), portrait_revision).await;
        save_manifest_async(players_dir.clone(), manifest.clone()).await;

        app.record_line_and_echo(format!(
            "NPC_CONJURE started actor={actor_key} mood={priority_mood} name={display_name:?}"
        ));
        set_npc_building_badge(app, true, Some(&display_name));

        let mut paused_for_pool = !super::pipeline::has_expression_pool_headroom(
            app,
            super::pipeline::EXPRESSION_TIER1_HEADROOM_MICRO_USD,
        );
        if paused_for_pool {
            app.record_line_and_echo(format!(
                "NPC_CONJURE paused_low_pool actor={actor_key} balance_micro_usd={}",
                app.spend().pool_balance_micro_usd()
            ));
            set_npc_building_badge(app, false, None);
            return;
        }

        // Step 1: Ensure full-body NPC reference sheet exists.
        let ref_base = format!("ref-{actor_key}");
        let ref_file = format!("{ref_base}.png");
        let ref_path = media_dir.join(&ref_file);
        let ref_names = if ref_path.is_file() {
            vec![ref_file]
        } else {
            let ref_prompt = format!(
                "Photorealistic live-action dark-fantasy cinema full-body studio costume \
                 photograph of {character_summary}, shot on a 35mm cinema lens with natural film \
                 grain, realistic skin pores and facial texture, practical weathered leather, \
                 coarse wool, rough linen, and worn metalwork, naturalistic moody yet even studio \
                 key lighting. Standing upright head-to-toe with both boots fully visible, neutral \
                 poised expression, authentic real-human anatomical proportions (never chibi, \
                 cartoon, or bobblehead head exaggeration, even for gnomes, halflings, or small \
                 folk), isolated on a pure flat solid bright chroma-key green screen (#00FF00) \
                 background with zero green bounce or color spill, no scenery, no props, no text. \
                 Strictly NOT an oil painting, brushstroke illustration, heavy ink outlines, \
                 digital painting, digital-painting gloss, comic, anime, cartoon, or 3D CGI \
                 render. Strictly PG-13 with no explicit content."
            );
            let avoid = cutout_style_avoid_terms();
            match ImageRequest::new(&ref_prompt, &ref_base, Some(Purpose::Figure), None) {
                Ok(request) => {
                    match run_image_request(&self.generator, app, request.avoiding(&avoid)).await {
                        Ok(media_file) => vec![media_file],
                        Err(reason) if reason == "insufficient_pool" => {
                            paused_for_pool = true;
                            Vec::new()
                        }
                        Err(_) => Vec::new(),
                    }
                }
                Err(_) => Vec::new(),
            }
        };

        if paused_for_pool {
            set_npc_building_badge(app, false, None);
            return;
        }

        let ctx = StripRenderContext {
            app,
            players_dir: &players_dir,
            media_dir: &media_dir,
            actor_key: &actor_key,
            character_summary: &character_summary,
            ref_names: &ref_names,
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
            match generate_and_slice_strip(&self.generator, &ctx, priority_mood, self.strip_options)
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
                Err(reason) if reason == "insufficient_pool" => {
                    paused_for_pool = true;
                    app.record_line_and_echo(format!(
                        "NPC_CONJURE paused_insufficient_pool actor={actor_key} mood={priority_mood}"
                    ));
                    mark_set_status(
                        &mut manifest,
                        priority_mood,
                        1,
                        ExpressionSetStatus::Pending,
                        Vec::new(),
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

        // Step 3: Finish remaining Tier-1 moods in the background if session compute headroom allows.
        if !paused_for_pool {
            let _ = self.run_tier(&ctx, 1, &TIER_1_KEYS, &mut manifest).await;
        }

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
        let character_summary = npc_character_summary(&display_name, &look);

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

        let mut manifest =
            load_existing_or_npc_manifest(players_dir.clone(), actor_key.clone()).await;
        mark_set_status(
            &mut manifest,
            pose_key,
            DAMAGE_POSE_TIER,
            ExpressionSetStatus::Generating,
            Vec::new(),
        );
        save_manifest_async(players_dir.clone(), manifest).await;

        let ctx = StripRenderContext {
            app,
            players_dir: &players_dir,
            media_dir: &media_dir,
            actor_key: &actor_key,
            character_summary: &character_summary,
            ref_names: &ref_names,
        };

        match generate_and_slice_strip(&self.generator, &ctx, pose_key, self.strip_options).await {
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
}

/// On-demand helper that lazily conjures an actor's `"damage_light"` or `"damage_heavy"`
/// expression strip from their existing `ref-<actor_key>.png` reference sheet, updates their
/// persisted [`super::ExpressionManifest`], and hot-swaps the live stage figure when ready.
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
