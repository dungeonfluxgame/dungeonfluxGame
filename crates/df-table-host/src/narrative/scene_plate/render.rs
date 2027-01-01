//! Bounded background rendering tasks for scene plates, living-storyboard beat insets, and
//! deduplicated NPC portraits, plus shared TV status banner management.

use std::sync::Arc;
use std::time::Duration;

use df_imagery::cast_sheet::CAST_SHEET_REFERENCE_DIRECTION;
use df_imagery::prompt_budget::truncate_at_word_boundary;
use df_playground::fixture::PlateKind;
use df_playground::lobby::change::{RoleplayEdit, ScreenEdit};
use df_playground::overlay::{Edit, Glyph};
use df_playground::scene::{ImageSlot, SceneChange, StoryboardInset};

use super::cache::{
    is_existing_media_picture, next_inset_media_name, next_plate_media_name,
    npc_portrait_media_name,
};
use super::cast::{
    MAXIMUM_BEAT_INSET_REFS, PlateReferencePlan, SeatedHeroVisual, cast_sheet_options_for_shot,
    ensure_cast_contact_sheet, resolve_plate_reference_plan,
};
use super::policy::{
    CameraShot, PAINTING_SCENE_TITLE, SceneVisualStrategy, UPDATING_SCENE_TITLE,
    camera_shot_from_prompt, native_plate_aspect, square_inset_aspect,
};
use super::prompts::{
    CAST_SHEET_CLOSING_GUARD, MAXIMUM_SCENE_PROMPT_CHARS, build_npc_portrait_prompt,
    house_avoid_terms, house_avoid_terms_for_strategy, resolve_lua_scene_plate_avoid_terms,
};
use super::sam_regions::{quiet_anchored_bubbles_changes_with_policy, spawn_sam3_background_scan};
use super::slot::PlateSlot;
use crate::imagegen::model::SheetPick;
use crate::imagegen::{Aspect, ImageRequest, JobState, JobView, Purpose};
use crate::media_library::media_directory;
use crate::narrative::clean_phrase;
use crate::narrative::turn_loop::SceneNpc;
use crate::speech::Speech;
use crate::state::AppState;

/// Maximum time waited for one live scene-plate render before releasing the waiter task.
pub(in crate::narrative) const SCENE_PLATE_TIMEOUT: Duration = Duration::from_secs(180);
/// Maximum time waited for one fast 1:1 living-storyboard beat inset render.
const BEAT_INSET_TIMEOUT: Duration = Duration::from_secs(120);
/// Maximum time waited for one background NPC portrait render (`ALPHA-113`).
const NPC_PORTRAIT_TIMEOUT: Duration = Duration::from_secs(120);
/// Maximum new background NPC portrait jobs spawned on a single turn (`ALPHA-113`).
pub(in crate::narrative) const MAXIMUM_NPC_PORTRAITS_PER_TURN: usize = 2;

/// Optional metadata carried on a [`SceneVisualStrategy::Composition`] background plate request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::narrative) struct BackgroundPlateOptions {
    pub(in crate::narrative) pov_id: Option<String>,
    pub(in crate::narrative) style_anchor: Option<String>,
    pub(in crate::narrative) cache_key: String,
}

/// Parameters for spawning one live scene-plate render job.
pub(in crate::narrative) struct PlateRenderSpec {
    pub(in crate::narrative) kind: &'static str,
    pub(in crate::narrative) title_indicator: &'static str,
    pub(in crate::narrative) place_id: String,
    pub(in crate::narrative) turn_number: u64,
    pub(in crate::narrative) location: String,
    pub(in crate::narrative) prompt: String,
    pub(in crate::narrative) heroes: Vec<SeatedHeroVisual>,
    pub(in crate::narrative) scene_npcs: Vec<SceneNpc>,
    pub(in crate::narrative) continuity_base: Option<String>,
}

/// Parameters for spawning one fast `1:1` living-storyboard beat inset render job.
pub(in crate::narrative) struct BeatInsetRenderSpec {
    pub(in crate::narrative) place_id: String,
    pub(in crate::narrative) location: String,
    pub(in crate::narrative) camera_shot: CameraShot,
    pub(in crate::narrative) prompt: String,
    pub(in crate::narrative) caption: Option<String>,
    pub(in crate::narrative) speaker: Option<String>,
    pub(in crate::narrative) attached_refs: Vec<String>,
}

/// Spawns a bounded, session-owned task that renders `spec` at native `1536x1024` (3:2) landscape
/// aspect with seated hero references (and optional previous-plate base for same-location
/// continuity). Any earlier in-flight plate task in `plate_slot` is aborted immediately, and any
/// late-finishing superseded plate is discarded with `NARRATIVE plate_discarded`.
pub(in crate::narrative) fn spawn_scene_plate_render(
    app: Arc<AppState>,
    plate_slot: Arc<PlateSlot>,
    spec: PlateRenderSpec,
) {
    spawn_scene_plate_render_with_title(app, plate_slot, spec, None);
}

/// Variant of [`spawn_scene_plate_render`] accepting an explicit dynamic TV banner title such as
/// `"Moving to <Location>"` for room transitions (`ALPHA-155`). Preserves the B-Tier
/// [`SceneVisualStrategy::FullScreenReference`] pipeline for existing callers and tests.
pub(in crate::narrative) fn spawn_scene_plate_render_with_title(
    app: Arc<AppState>,
    plate_slot: Arc<PlateSlot>,
    spec: PlateRenderSpec,
    custom_title: Option<String>,
) {
    spawn_scene_plate_render_for_strategy(
        app,
        plate_slot,
        spec,
        custom_title,
        SceneVisualStrategy::FullScreenReference,
        None,
    );
}

/// Strategy-aware scene-plate spawner supporting both A-Tier [`SceneVisualStrategy::Composition`]
/// (environment-only background plates, zero character references, deterministic cache key, no
/// SAM3 character scan) and B-Tier [`SceneVisualStrategy::FullScreenReference`] (reference-
/// conditioned multi-character plates with Cast Sheet and background SAM3 scanning).
pub(in crate::narrative) fn spawn_scene_plate_render_for_strategy(
    app: Arc<AppState>,
    plate_slot: Arc<PlateSlot>,
    spec: PlateRenderSpec,
    custom_title: Option<String>,
    strategy: SceneVisualStrategy,
    background: Option<BackgroundPlateOptions>,
) {
    let generator = app.image_generator();
    if !generator.generates() {
        app.record_line(format!(
            "NARRATIVE scene_plate_skipped kind={} strategy={} reason=disabled",
            spec.kind,
            strategy.key()
        ));
        return;
    }

    let media_dir = media_directory(app.playground().files());
    let limits = generator.backend_limits();
    let base = spec
        .continuity_base
        .filter(|candidate| is_existing_media_picture(&media_dir, candidate));
    let ref_room = limits
        .maximum_pictures
        .saturating_sub(usize::from(base.is_some()));

    let atlas_snapshot = app.narrative().atlas_snapshot();
    let PlateReferencePlan {
        cast_sources,
        use_cast_sheet,
        fallback_attached_refs,
        fallback_dropped_refs,
        run_sam3_scan,
    } = resolve_plate_reference_plan(
        strategy,
        &media_dir,
        atlas_snapshot.as_ref(),
        &spec.heroes,
        &spec.scene_npcs,
        ref_room,
    );

    let background_cache_key = background.as_ref().map(|opts| opts.cache_key.clone());
    let pov_label = background
        .as_ref()
        .and_then(|opts| opts.pov_id.as_deref())
        .unwrap_or("-");
    let style_anchor_present = background
        .as_ref()
        .and_then(|opts| opts.style_anchor.as_deref())
        .is_some_and(|text| !text.trim().is_empty());

    let prior_banner = plate_slot.active_indicator_text();
    let my_generation = plate_slot.next_generation();
    let media_name = next_plate_media_name(&app, &spec.place_id, spec.kind);
    let kind = spec.kind;
    let title_indicator = spec.title_indicator;
    let banner_title = custom_title
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| title_indicator.to_owned());
    let place_id = spec.place_id;
    let turn_number = spec.turn_number;
    let location = spec.location;
    let prompt = spec.prompt;
    let heroes = spec.heroes;
    let scene_npcs = spec.scene_npcs;
    plate_slot.set_indicator(title_indicator, banner_title.clone());
    plate_slot.set_in_flight_location(location.clone());
    plate_slot.set_in_flight_background_key(background_cache_key.clone());

    let planned_count = if use_cast_sheet {
        1
    } else {
        fallback_attached_refs.len()
    };
    let planned_left_out = if use_cast_sheet {
        0
    } else {
        fallback_dropped_refs.len()
    };
    app.record_line(format!(
        "NARRATIVE scene_plate_request kind={kind} strategy={} media={media_name} base={} \
         count={} left_out={} cast_sheet={use_cast_sheet} cast_members={} pov={pov_label} \
         style_anchor={style_anchor_present} cache_key={} generation={my_generation}",
        strategy.key(),
        base.as_deref().unwrap_or("-"),
        planned_count,
        planned_left_out,
        cast_sources.len(),
        background_cache_key.as_deref().unwrap_or("-")
    ));

    let task_app = Arc::clone(&app);
    let task_slot = Arc::clone(&plate_slot);
    let handle = tokio::spawn(async move {
        set_plate_indicator_if_idle_or_replacing(&task_app, &banner_title, prior_banner.as_deref())
            .await;
        task_app.record_line_and_echo(format!(
            "NARRATIVE scene_painting kind={kind} location={location:?} banner={banner_title:?} \
             generation={my_generation}"
        ));

        let (attached_refs, dropped_refs, sheet_pick, used_cast_sheet, effective_prompt) =
            if use_cast_sheet {
                let sheet_dir = media_dir.clone();
                let sheet_sources = cast_sources.clone();
                let resolved_shot = camera_shot_from_prompt(&prompt);
                let sheet_options = cast_sheet_options_for_shot(resolved_shot);
                let built_sheet = tokio::task::spawn_blocking(move || {
                    ensure_cast_contact_sheet(&sheet_dir, &sheet_sources, sheet_options)
                })
                .await;
                match built_sheet {
                    Ok(Ok(prepared)) => {
                        task_app.record_line(format!(
                            "NARRATIVE cast_sheet_ready media={} count={} cached={} skipped={}",
                            prepared.filename,
                            prepared.count,
                            prepared.cached,
                            prepared.skipped_count
                        ));
                        let prompt_with_direction = if prompt.contains(CAST_SHEET_CLOSING_GUARD)
                            || prompt.contains(CAST_SHEET_REFERENCE_DIRECTION)
                        {
                            prompt
                        } else {
                            let room = MAXIMUM_SCENE_PROMPT_CHARS
                                .saturating_sub(CAST_SHEET_REFERENCE_DIRECTION.chars().count())
                                .saturating_sub(1);
                            format!(
                                "{} {CAST_SHEET_REFERENCE_DIRECTION}",
                                truncate_at_word_boundary(&prompt, room)
                            )
                        };
                        (
                            vec![prepared.filename],
                            Vec::new(),
                            Some(SheetPick::Whole),
                            true,
                            prompt_with_direction,
                        )
                    }
                    Ok(Err(reason)) => {
                        task_app
                            .record_line(format!("NARRATIVE cast_sheet_fallback reason={reason}"));
                        (
                            fallback_attached_refs,
                            fallback_dropped_refs,
                            None,
                            false,
                            prompt,
                        )
                    }
                    Err(_) => {
                        task_app.record_line(
                            "NARRATIVE cast_sheet_fallback reason=task_join".to_owned(),
                        );
                        (
                            fallback_attached_refs,
                            fallback_dropped_refs,
                            None,
                            false,
                            prompt,
                        )
                    }
                }
            } else {
                (
                    fallback_attached_refs,
                    fallback_dropped_refs,
                    None,
                    false,
                    prompt,
                )
            };

        let lua_avoid_terms = strategy
            .is_composition()
            .then(|| resolve_lua_scene_plate_avoid_terms(&task_app, &place_id, &location))
            .flatten();
        let avoid =
            house_avoid_terms_for_strategy(used_cast_sheet, strategy, lua_avoid_terms.as_deref());
        let built = ImageRequest::new(
            &effective_prompt,
            &media_name,
            Some(Purpose::Plate),
            Some(native_plate_aspect()),
        )
        .and_then(|request| match &base {
            Some(base_file) => request.editing(base_file),
            None => Ok(request),
        })
        .and_then(|request| request.following(&attached_refs))
        .map(|request| {
            request
                .showing_sheets(sheet_pick)
                .avoiding(&avoid)
                .leaving_out(&dropped_refs)
        });

        let request = match built {
            Ok(request) => request,
            Err(error) => {
                task_app.record_line_and_echo(format!(
                    "NARRATIVE scene_plate_failed kind={kind} reason={}",
                    error.key()
                ));
                task_slot.clear_indicator_if_generation(my_generation);
                clear_plate_indicator_if_matching(&task_app, &banner_title).await;
                return;
            }
        };

        let started = match generator.start(&task_app, request).await {
            Ok(started) => started,
            Err(error) => {
                task_app.record_line_and_echo(format!(
                    "NARRATIVE scene_plate_failed kind={kind} reason={}",
                    error.key()
                ));
                task_slot.clear_indicator_if_generation(my_generation);
                clear_plate_indicator_if_matching(&task_app, &banner_title).await;
                return;
            }
        };
        let job_id = started.view.job;
        if !task_slot.record_in_flight_job(my_generation, job_id, Arc::downgrade(&generator)) {
            task_slot.clear_indicator_if_generation(my_generation);
            clear_plate_indicator_if_matching(&task_app, &banner_title).await;
            return;
        }

        let outcome = tokio::time::timeout(SCENE_PLATE_TIMEOUT, started.finished).await;
        task_slot.clear_in_flight_job(my_generation);
        match outcome {
            Ok(Ok(Ok(JobView {
                state: JobState::Stored { provenance, .. },
                ..
            }))) => {
                if task_slot.current_generation() != my_generation {
                    task_app.record_line_and_echo(format!(
                        "NARRATIVE plate_discarded kind={kind} media={} generation={my_generation}",
                        provenance.media_file
                    ));
                    task_slot.clear_indicator_if_generation(my_generation);
                    clear_plate_indicator_if_matching(&task_app, &banner_title).await;
                    return;
                }
                let preserve_speaking = task_slot.has_active_speech();
                let mut changes = quiet_anchored_bubbles_changes_with_policy(
                    &task_app,
                    &[],
                    &[],
                    preserve_speaking,
                );
                changes.push(SceneChange::Image {
                    slot: ImageSlot::TvBackdrop,
                    media: provenance.media_file.clone(),
                    caption: None,
                    rotation_degrees: 0,
                    slide: None,
                    layout: None,
                    plate: PlateKind::Room,
                });
                match crate::playground::apply_scene_changes(&task_app, changes).await {
                    Ok(_) => {
                        if !task_slot.record_ready_with_key(
                            my_generation,
                            location.clone(),
                            provenance.media_file.clone(),
                            background_cache_key.clone(),
                        ) {
                            task_app.record_line_and_echo(format!(
                                "NARRATIVE plate_discarded kind={kind} media={} \
                                 generation={my_generation}",
                                provenance.media_file
                            ));
                        } else {
                            if !place_id.is_empty() {
                                let _ = task_app.narrative().with_atlas_mut(|atlas| {
                                    atlas.record_plate(
                                        &place_id,
                                        &provenance.media_file,
                                        false,
                                        turn_number,
                                    )
                                });
                            }
                            if let Some(mut checkpoint) =
                                crate::seat::live_state::load_checkpoint(&task_app)
                                && checkpoint.in_play
                            {
                                checkpoint.active_plate_media = Some(provenance.media_file.clone());
                                checkpoint.world_atlas = task_app.narrative().atlas_snapshot();
                                crate::seat::live_state::save_checkpoint(&task_app, &checkpoint);
                            }
                            task_app.record_line_and_echo(format!(
                                "NARRATIVE scene_plate_ready kind={kind} strategy={} media={} \
                                 count={} location={location:?} generation={my_generation}",
                                strategy.key(),
                                provenance.media_file,
                                attached_refs.len()
                            ));
                            if run_sam3_scan {
                                spawn_sam3_background_scan(
                                    Arc::clone(&task_app),
                                    Arc::clone(&task_slot),
                                    my_generation,
                                    place_id,
                                    provenance.media_file,
                                    heroes,
                                    scene_npcs,
                                );
                            }
                        }
                    }
                    Err(error) => {
                        task_app.record_line_and_echo(format!(
                            "NARRATIVE scene_plate_failed kind={kind} reason=apply_{}",
                            error.status.as_u16()
                        ));
                    }
                }
            }
            Ok(Ok(Ok(JobView {
                state: JobState::Failed { error, .. },
                ..
            }))) => {
                task_app.record_line_and_echo(format!(
                    "NARRATIVE scene_plate_failed kind={kind} reason={}",
                    error.key()
                ));
            }
            Ok(Ok(Err(error))) => {
                task_app.record_line_and_echo(format!(
                    "NARRATIVE scene_plate_failed kind={kind} reason={}",
                    error.key()
                ));
            }
            Ok(Ok(Ok(JobView {
                state: JobState::Running,
                ..
            })))
            | Ok(Err(_)) => {
                task_app.record_line_and_echo(format!(
                    "NARRATIVE scene_plate_failed kind={kind} reason=stopped"
                ));
            }
            Err(_) => {
                generator.cancel(job_id);
                task_app.record_line_and_echo(format!(
                    "NARRATIVE scene_plate_failed kind={kind} reason=timeout"
                ));
            }
        }
        task_slot.clear_indicator_if_generation(my_generation);
        clear_plate_indicator_if_matching(&task_app, &banner_title).await;
    });

    if plate_slot.replace_render_task(my_generation, handle) {
        app.record_line(format!(
            "NARRATIVE plate_cancelled kind={kind} superseded_by={my_generation}"
        ));
    }
}

/// Spawns a bounded, session-owned task that renders a fast `1:1` beat inset panel metered 100%
/// through `ImageGenerator::start(...)`, appends it to the room's 3-panel FIFO storyboard strip,
/// persists it to `live-state.json`, and emits `SceneChange::Storyboard` to the TV.
///
/// Uses `PlateSlot::beat` independently from `PlateSlot::render` so a beat inset never
/// aborts an in-flight Room Anchor render and never disrupts SAM3 speaker bubbles on the anchor.
pub(in crate::narrative) fn spawn_beat_inset_render(
    app: Arc<AppState>,
    plate_slot: Arc<PlateSlot>,
    spec: BeatInsetRenderSpec,
) {
    let generator = app.image_generator();
    if !generator.generates() {
        app.record_line("NARRATIVE beat_inset_skipped reason=disabled".to_owned());
        return;
    }

    let media_dir = media_directory(app.playground().files());
    let attached_refs: Vec<String> = spec
        .attached_refs
        .into_iter()
        .filter(|file| is_existing_media_picture(&media_dir, file))
        .take(MAXIMUM_BEAT_INSET_REFS)
        .collect();
    let my_generation = plate_slot.next_beat_generation();
    let media_name = next_inset_media_name(&app, &spec.place_id);
    let shot_key = spec.camera_shot.key();
    let location = spec.location;
    let prompt = spec.prompt;
    let caption = spec.caption;
    let speaker = spec.speaker;

    app.record_line(format!(
        "NARRATIVE beat_inset_request media={media_name} shot={shot_key} refs={} \
         generation={my_generation}",
        attached_refs.len()
    ));

    let task_app = Arc::clone(&app);
    let task_slot = Arc::clone(&plate_slot);
    let handle = tokio::spawn(async move {
        let avoid = house_avoid_terms(false);
        let sheet_pick = (!attached_refs.is_empty()).then_some(SheetPick::Front);
        let built = ImageRequest::new(
            &prompt,
            &media_name,
            Some(Purpose::Plate),
            Some(square_inset_aspect()),
        )
        .and_then(|request| request.following(&attached_refs))
        .map(|request| request.showing_sheets(sheet_pick).avoiding(&avoid));

        let request = match built {
            Ok(request) => request,
            Err(error) => {
                task_app.record_line_and_echo(format!(
                    "NARRATIVE beat_inset_failed shot={shot_key} reason={}",
                    error.key()
                ));
                return;
            }
        };

        let started = match generator.start(&task_app, request).await {
            Ok(started) => started,
            Err(error) => {
                task_app.record_line_and_echo(format!(
                    "NARRATIVE beat_inset_failed shot={shot_key} reason={}",
                    error.key()
                ));
                return;
            }
        };
        let job_id = started.view.job;
        if !task_slot.record_beat_in_flight_job(my_generation, job_id, Arc::downgrade(&generator)) {
            return;
        }

        let outcome = tokio::time::timeout(BEAT_INSET_TIMEOUT, started.finished).await;
        task_slot.clear_beat_in_flight_job(my_generation);
        match outcome {
            Ok(Ok(Ok(JobView {
                state: JobState::Stored { provenance, .. },
                ..
            }))) => {
                let stale_room = task_slot.active_location().is_some_and(|shown| {
                    !clean_phrase(&shown).eq_ignore_ascii_case(&clean_phrase(&location))
                });
                if task_slot.current_beat_generation() != my_generation || stale_room {
                    task_app.record_line_and_echo(format!(
                        "NARRATIVE inset_discarded media={} shot={shot_key} \
                         generation={my_generation} stale_room={stale_room}",
                        provenance.media_file
                    ));
                    return;
                }
                let inset = StoryboardInset {
                    id: task_app.narrative().next_storyboard_inset_id(),
                    media: provenance.media_file.clone(),
                    caption,
                    speaker,
                    shot: Some(shot_key.to_owned()),
                };
                let board = task_app.narrative().push_storyboard_inset(inset);
                let _ = crate::narrative::sync_storyboard_to_tv(&task_app).await;
                if let Some(checkpoint) = crate::seat::live_state::load_checkpoint(&task_app)
                    && checkpoint.in_play
                {
                    crate::seat::live_state::save_checkpoint(&task_app, &checkpoint);
                }
                task_app.record_line_and_echo(format!(
                    "NARRATIVE beat_inset_ready media={} shot={shot_key} refs={} insets={}",
                    provenance.media_file,
                    attached_refs.len(),
                    board.insets.len()
                ));
            }
            Ok(Ok(Ok(JobView {
                state: JobState::Failed { error, .. },
                ..
            }))) => {
                task_app.record_line_and_echo(format!(
                    "NARRATIVE beat_inset_failed shot={shot_key} reason={}",
                    error.key()
                ));
            }
            Ok(Ok(Err(error))) => {
                task_app.record_line_and_echo(format!(
                    "NARRATIVE beat_inset_failed shot={shot_key} reason={}",
                    error.key()
                ));
            }
            Ok(Ok(Ok(JobView {
                state: JobState::Running,
                ..
            })))
            | Ok(Err(_)) => {
                task_app.record_line_and_echo(format!(
                    "NARRATIVE beat_inset_failed shot={shot_key} reason=stopped"
                ));
            }
            Err(_) => {
                generator.cancel(job_id);
                task_app.record_line_and_echo(format!(
                    "NARRATIVE beat_inset_failed shot={shot_key} reason=timeout"
                ));
            }
        }
    });

    if plate_slot.replace_beat_task(my_generation, handle) {
        app.record_line(format!(
            "NARRATIVE beat_inset_cancelled shot={shot_key} superseded_by={my_generation}"
        ));
    }
}

/// Spawns bounded, non-blocking, 100% metered background portrait jobs for named NPCs in `npcs`
/// that do not yet have a cached portrait in [`crate::world::atlas::WorldAtlas`] (`ALPHA-113`).
///
/// Caps new jobs at [`MAXIMUM_NPC_PORTRAITS_PER_TURN`] per turn and deduplicates by canonical NPC
/// slug in `plate_slot` so an NPC is never generated twice in one session. Returns the number of
/// background portrait tasks spawned.
pub(in crate::narrative) fn spawn_missing_npc_portraits(
    app: Arc<AppState>,
    plate_slot: Arc<PlateSlot>,
    npcs: &[SceneNpc],
) -> usize {
    let generator = app.image_generator();
    if !generator.generates() {
        return 0;
    }
    if app.spend().enforced() && app.spend().pool_balance_micro_usd() == 0 {
        return 0;
    }
    let atlas = app.narrative().atlas_snapshot();
    let mut spawned = 0_usize;

    for npc in npcs {
        if spawned >= MAXIMUM_NPC_PORTRAITS_PER_TURN {
            break;
        }
        let npc_name = npc.name.trim();
        if npc_name.is_empty() {
            continue;
        }
        let Some(slug) = Speech::npc_voice_slug(npc_name) else {
            continue;
        };
        if atlas
            .as_ref()
            .and_then(|world| world.npc_portrait(npc_name))
            .is_some()
        {
            continue;
        }
        if !plate_slot.claim_npc_portrait(&slug) {
            continue;
        }

        let media_name = npc_portrait_media_name(&app, &slug);
        let prompt = build_npc_portrait_prompt(npc);
        let task_app = Arc::clone(&app);
        let owned_name = npc_name.to_owned();
        let owned_slug = slug.clone();

        app.record_line(format!(
            "NARRATIVE npc_portrait_request npc={owned_slug} media={media_name} gender={} age={}",
            npc.voice_gender.key(),
            npc.voice_age.key()
        ));

        let handle = tokio::spawn(async move {
            let avoid = house_avoid_terms(false);
            let request = match ImageRequest::new(
                &prompt,
                &media_name,
                Some(Purpose::Portrait),
                Some(Aspect::PORTRAIT),
            ) {
                Ok(req) => req.avoiding(&avoid),
                Err(error) => {
                    task_app.record_line(format!(
                        "NARRATIVE npc_portrait_skipped npc={owned_slug} reason={}",
                        error.key()
                    ));
                    return;
                }
            };

            let started = match task_app.image_generator().start(&task_app, request).await {
                Ok(started) => started,
                Err(error) => {
                    task_app.record_line(format!(
                        "NARRATIVE npc_portrait_skipped npc={owned_slug} reason={}",
                        error.key()
                    ));
                    return;
                }
            };

            match tokio::time::timeout(NPC_PORTRAIT_TIMEOUT, started.finished).await {
                Ok(Ok(Ok(JobView {
                    state: JobState::Stored { provenance, .. },
                    ..
                }))) => {
                    let media_file = provenance.media_file;
                    let _ = task_app.narrative().with_atlas_mut(|world| {
                        world.set_npc_portrait(&owned_name, media_file.clone())
                    });
                    if let Some(mut checkpoint) =
                        crate::seat::live_state::load_checkpoint(&task_app)
                        && checkpoint.in_play
                    {
                        for entry in &mut checkpoint.scene_npcs {
                            let same = entry.name.eq_ignore_ascii_case(&owned_name)
                                || Speech::npc_voice_slug(&entry.name).as_deref()
                                    == Some(owned_slug.as_str());
                            if same {
                                entry.portrait_media = Some(media_file.clone());
                            }
                        }
                        checkpoint.world_atlas = task_app.narrative().atlas_snapshot();
                        crate::seat::live_state::save_checkpoint(&task_app, &checkpoint);
                    }
                    task_app.announce_change();
                    task_app.record_line_and_echo(format!(
                        "NARRATIVE npc_portrait_ready npc={owned_slug} media={media_file}"
                    ));
                }
                Ok(Ok(Ok(JobView {
                    state: JobState::Failed { error, .. },
                    ..
                }))) => {
                    task_app.record_line(format!(
                        "NARRATIVE npc_portrait_skipped npc={owned_slug} reason={}",
                        error.key()
                    ));
                }
                Ok(Ok(Err(error))) => {
                    task_app.record_line(format!(
                        "NARRATIVE npc_portrait_skipped npc={owned_slug} reason={}",
                        error.key()
                    ));
                }
                Ok(Ok(Ok(JobView {
                    state: JobState::Running,
                    ..
                })))
                | Ok(Err(_)) => {
                    task_app.record_line(format!(
                        "NARRATIVE npc_portrait_skipped npc={owned_slug} reason=stopped"
                    ));
                }
                Err(_) => {
                    task_app.record_line(format!(
                        "NARRATIVE npc_portrait_skipped npc={owned_slug} reason=timeout"
                    ));
                }
            }
        });
        plate_slot.track_portrait_task(handle);
        spawned += 1;
    }

    spawned
}

async fn set_plate_indicator_if_idle_or_replacing(
    app: &AppState,
    indicator: &str,
    prior_plate_banner: Option<&str>,
) {
    let occupied_by_other = matches!(
        app.playground().snapshot().scene.roleplay,
        Edit::Set(ref card)
            if card.title.as_ref().is_some_and(|title| {
                title.text != PAINTING_SCENE_TITLE
                    && title.text != UPDATING_SCENE_TITLE
                    && prior_plate_banner.is_none_or(|prev| title.text != prev)
            })
    );
    if occupied_by_other {
        return;
    }
    let change = SceneChange::Screen {
        edit: ScreenEdit::RoleplaySet {
            roleplay: RoleplayEdit {
                title: Some(indicator.to_owned()),
                icon: Some(Glyph::Spinner),
                ..RoleplayEdit::default()
            },
        },
    };
    // Best-effort status banner; failure does not block the plate render.
    let _ = crate::playground::apply_scene_changes(app, vec![change]).await;
}

pub(super) async fn clear_plate_indicator_if_matching(app: &AppState, indicator: &str) {
    let matches_banner = matches!(
        app.playground().snapshot().scene.roleplay,
        Edit::Set(ref card)
            if card
                .title
                .as_ref()
                .is_some_and(|title| title.text == indicator)
    );
    if !matches_banner {
        return;
    }
    let change = SceneChange::Screen {
        edit: ScreenEdit::RoleplaySet {
            roleplay: RoleplayEdit {
                title_remove: true,
                ..RoleplayEdit::default()
            },
        },
    };
    // Best-effort banner clear; failure is non-fatal.
    let _ = crate::playground::apply_scene_changes(app, vec![change]).await;
}
