//! SAM3 speaker-region lookup, anchored bubble quieting, background SAM3 scanning, and character
//! identification candidate building.

use std::path::Path;
use std::sync::Arc;

use df_campaign::table_link::descriptor::ProviderCapability;
use df_playground::fixture::PlateKind;
use df_playground::lobby::change::ScreenEdit;
use df_playground::lobby::model::BubbleTone;
use df_playground::overlay::Edit;
use df_playground::scene::{ImageSlot, SceneChange};
use df_scene_layout::{CharacterCue, CueKind, SceneLayout};

use super::cache::is_existing_media_picture;
use super::cast::SeatedHeroVisual;
use super::policy::ScenePlatePolicy;
use super::prompts::npc_look_with_profile;
use super::slot::PlateSlot;
use crate::locate::{
    CharacterRequest, IdentifyRequest, LAYOUT_DIRECTORY, LocateRequest, SCAN_BACKEND_VARIABLE,
    ask_identity, identity_submission, prepare_identity, scan_picture_metered,
    store_identification,
};
use crate::media_library::media_directory;
use crate::narrative::turn_loop::SceneNpc;
use crate::speech::Speech;
use crate::state::AppState;

/// Returns every region label in `layout` other than `matched`.
pub(super) fn other_layout_labels(layout: &SceneLayout, matched: &str) -> Vec<String> {
    layout
        .names()
        .into_iter()
        .filter(|name| *name != matched)
        .map(str::to_owned)
        .collect()
}

/// Looks up `speaker_name` in the live TV backdrop's active [`SceneLayout`] (such as the synthetic
/// `"storybook-sam"` layout built from staged cutout figures when using composition plates).
pub(in crate::narrative) fn find_speaker_in_backdrop(
    app: &AppState,
    speaker_name: &str,
) -> Option<(String, Vec<String>, String)> {
    let backdrop = app.playground().scene_backdrop();
    let image = backdrop.set_value()?;
    let layout = image.layout.as_ref()?;
    let matched = match_speaker_in_layout(layout, speaker_name)?;
    let others = other_layout_labels(layout, &matched);
    Some((matched, others, image.media.clone()))
}

/// Looks up `speaker_name` in `layout` by normalized id slug, exact display name, or unambiguous
/// first-name match (`ALPHA-057`, `ALPHA-094`).
pub(super) fn match_speaker_in_layout(layout: &SceneLayout, speaker_name: &str) -> Option<String> {
    let trimmed = speaker_name.trim();
    if trimmed.is_empty() {
        return None;
    }
    let slug = Speech::npc_voice_slug(trimmed);
    layout
        .regions()
        .iter()
        .find_map(|region| {
            let label = region.label()?;
            let exact_label = label.eq_ignore_ascii_case(trimmed)
                || slug
                    .as_deref()
                    .is_some_and(|candidate| label.eq_ignore_ascii_case(candidate));
            let exact_display = region.display_name().is_some_and(|display| {
                let clean_display = display.trim();
                clean_display.eq_ignore_ascii_case(trimmed)
                    || slug.as_deref().is_some_and(|candidate| {
                        Speech::npc_voice_slug(clean_display)
                            .as_deref()
                            .is_some_and(|disp_slug| disp_slug.eq_ignore_ascii_case(candidate))
                    })
            });
            (exact_label || exact_display).then(|| label.to_owned())
        })
        .or_else(|| {
            let wanted_first = first_name_token(trimmed)?;
            let mut first_matches = layout.regions().iter().filter_map(|region| {
                let label = region.label()?;
                let label_first = first_name_token(label);
                let display_first = region.display_name().and_then(first_name_token);
                let matches = label_first
                    .is_some_and(|token| token.eq_ignore_ascii_case(wanted_first))
                    || display_first.is_some_and(|token| token.eq_ignore_ascii_case(wanted_first));
                matches.then(|| label.to_owned())
            });
            let first = first_matches.next()?;
            first_matches.next().is_none().then_some(first)
        })
}

fn first_name_token(raw: &str) -> Option<&str> {
    let token = raw
        .trim()
        .split(|ch: char| ch.is_whitespace() || ch == '_' || ch == '-')
        .find(|part| !part.is_empty())?
        .trim_matches(|ch: char| !ch.is_ascii_alphanumeric());
    (token.len() >= 2).then_some(token)
}

/// Returns `true` when every non-empty NPC name in `present_npcs` is already anchored in `layout`
/// (`ALPHA-094`). Returns `true` when `present_npcs` is empty; returns `false` when any present
/// NPC is missing or `layout` is absent while NPCs are present.
pub(super) fn layout_covers_npcs(layout: Option<&SceneLayout>, present_npcs: &[String]) -> bool {
    let required: Vec<&str> = present_npcs
        .iter()
        .map(String::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .collect();
    if required.is_empty() {
        return true;
    }
    let Some(layout) = layout else {
        return false;
    };
    required
        .iter()
        .all(|name| match_speaker_in_layout(layout, name).is_some())
}

/// Returns `CueKind::Quiet` changes for every currently active anchored bubble in the playground's
/// roleplay overlay plus any `extra_regions`, excluding every label in `keep_regions`
/// (`ALPHA-127`).
pub(in crate::narrative) fn quiet_anchored_bubbles_changes(
    app: &AppState,
    extra_regions: &[String],
    keep_regions: &[&str],
) -> Vec<SceneChange> {
    quiet_anchored_bubbles_changes_with_policy(app, extra_regions, keep_regions, false)
}

/// Variant of [`quiet_anchored_bubbles_changes`] that preserves actively speaking anchored bubbles
/// (`tone != BubbleTone::Thought` with non-empty `speaker` and `line`) when
/// `preserve_active_speaking` is `true`, while still clearing `Thinking` and orphaned non-speaking
/// bubbles (`ALPHA-166`).
pub(super) fn quiet_anchored_bubbles_changes_with_policy(
    app: &AppState,
    extra_regions: &[String],
    keep_regions: &[&str],
    preserve_active_speaking: bool,
) -> Vec<SceneChange> {
    let mut seen: Vec<String> = Vec::new();
    let mut changes = Vec::new();
    let mut push_if_needed = |region: &str| {
        if !df_scene_layout::is_character_name(region)
            || keep_regions.contains(&region)
            || seen.iter().any(|existing| existing == region)
        {
            return;
        }
        seen.push(region.to_owned());
        changes.push(SceneChange::Screen {
            edit: ScreenEdit::Cue {
                cue: CharacterCue {
                    character: region.to_owned(),
                    display_name: None,
                    kind: CueKind::Quiet,
                },
            },
        });
    };
    if let Edit::Set(ref card) = app.playground().snapshot().scene.roleplay {
        for bubble in &card.bubbles {
            if let Some(anchor) = bubble.anchor.as_ref() {
                let is_active_speaking = preserve_active_speaking
                    && bubble.tone != BubbleTone::Thought
                    && !bubble.speaker.trim().is_empty()
                    && !bubble.line.trim().is_empty();
                if is_active_speaking {
                    continue;
                }
                push_if_needed(&anchor.region);
            }
        }
    }
    for region in extra_regions {
        push_if_needed(region);
    }
    changes
}

/// Checks whether background SAM3 scanning is enabled (`DF_SCENE_SAM3_ENABLED`, default `true`)
/// and a SAM3 scan backend (`fal`, `forge`, or dev `fixture`) is configured in the environment.
fn is_sam_scan_configured() -> bool {
    if !ScenePlatePolicy::from_environment().sam3_enabled {
        return false;
    }
    match crate::environment::text(SCAN_BACKEND_VARIABLE).as_deref() {
        None | Some("fal") => crate::credentials::key(ProviderCapability::Image).is_some(),
        Some("forge") => crate::forge::client_from_environment().is_ok(),
        #[cfg(feature = "dev-surfaces")]
        Some(backend)
            if backend == crate::fixture_host::BACKEND_NAME
                && crate::fixture_host::installed().is_some() =>
        {
            true
        }
        Some(_) => false,
    }
}

/// Spawns a non-blocking SAM3 scan of `media_file` (plus optional character identification when
/// `app.text()` and candidate cast exist) and attaches the resulting `SceneLayout` to the TV
/// backdrop so speaking NPCs receive TV highlight callouts (`ALPHA-040`, `ALPHA-057`).
pub(super) fn spawn_sam3_background_scan(
    app: Arc<AppState>,
    plate_slot: Arc<PlateSlot>,
    generation: u64,
    place_id: String,
    media_file: String,
    heroes: Vec<SeatedHeroVisual>,
    scene_npcs: Vec<SceneNpc>,
) {
    if !is_sam_scan_configured() {
        app.record_line(format!(
            "NARRATIVE sam_scan_skipped media={media_file} reason=not_configured"
        ));
        return;
    }

    let task_app = Arc::clone(&app);
    let task_slot = Arc::clone(&plate_slot);
    let handle = tokio::spawn(async move {
        let files = task_app.playground().files();
        let media_dir = media_directory(files);
        let layouts_dir = files.assets().join(LAYOUT_DIRECTORY);
        let request = LocateRequest {
            picture: media_file.clone(),
            prompt: None,
            masks: None,
        };
        let scanned =
            match scan_picture_metered(&task_app, &media_dir, &layouts_dir, &request).await {
                Ok(scanned) => scanned,
                Err(error) => {
                    task_app.record_line(format!(
                        "NARRATIVE sam_scan_failed media={media_file} error={}",
                        error.key()
                    ));
                    return;
                }
            };
        if task_slot.current_generation() != generation {
            task_app.record_line(format!(
                "NARRATIVE sam_scan_discarded media={media_file} generation={generation}"
            ));
            return;
        }

        let mut layout = scanned.layout;
        if !layout.regions().is_empty()
            && let Some(text) = task_app.text()
        {
            let characters = build_identify_candidates(&task_app, &heroes, &scene_npcs);
            if !characters.is_empty()
                && let Some(identified) = identify_plate_characters(
                    &media_dir,
                    &layouts_dir,
                    &media_file,
                    &text,
                    characters,
                )
                .await
            {
                layout = identified;
            }
        }

        if !task_slot.set_layout(generation, layout.clone()) {
            task_app.record_line(format!(
                "NARRATIVE sam_scan_discarded media={media_file} generation={generation}"
            ));
            return;
        }
        if !place_id.is_empty() {
            let _ = task_app
                .narrative()
                .with_atlas_mut(|atlas| atlas.set_plate_has_layout(&place_id, true));
            if let Some(mut checkpoint) = crate::seat::live_state::load_checkpoint(&task_app)
                && checkpoint.in_play
            {
                checkpoint.world_atlas = task_app.narrative().atlas_snapshot();
                crate::seat::live_state::save_checkpoint(&task_app, &checkpoint);
            }
        }

        let named_ids = layout.names().join(",");
        let named_count = layout.names().len();
        let region_count = layout.regions().len();
        let attach = SceneChange::Image {
            slot: ImageSlot::TvBackdrop,
            media: media_file.clone(),
            caption: None,
            rotation_degrees: 0,
            slide: None,
            layout: Some(layout),
            plate: PlateKind::Room,
        };
        let _ = crate::playground::apply_scene_changes(&task_app, vec![attach]).await;
        task_app.record_line(format!(
            "NARRATIVE sam_scan_ready media={media_file} regions={region_count} \
             named={named_count} named_ids=[{named_ids}]"
        ));
    });
    plate_slot.replace_scan_task(handle);
}

fn is_story_mode_active(app: &AppState) -> bool {
    if let Some(checkpoint) = crate::seat::live_state::load_checkpoint(app)
        && !checkpoint.adventure_mode.trim().is_empty()
    {
        return checkpoint.adventure_mode.eq_ignore_ascii_case("story");
    }
    matches!(
        crate::seat::adventure::mode(app),
        crate::seat::adventure::AdventureMode::Story
            | crate::seat::adventure::AdventureMode::Resume(_)
    )
}

pub(in crate::narrative) fn build_identify_candidates(
    app: &AppState,
    heroes: &[SeatedHeroVisual],
    scene_npcs: &[SceneNpc],
) -> Vec<CharacterRequest> {
    let mut candidates = Vec::new();
    for hero in heroes {
        candidates.push(CharacterRequest {
            name: hero.persona_id.clone(),
            display_name: Some(hero.display_name.clone()),
            description: Some(hero.description.clone()),
            portrait: hero.reference_picture.clone(),
        });
    }
    let media_dir = media_directory(app.playground().files());
    let atlas = app.narrative().atlas_snapshot();
    for npc in scene_npcs {
        let trimmed_name = npc.name.trim();
        let Some(slug) = Speech::npc_voice_slug(trimmed_name) else {
            continue;
        };
        if candidates
            .iter()
            .any(|existing| existing.name.eq_ignore_ascii_case(&slug))
        {
            continue;
        }
        let description = Some(npc_look_with_profile(
            &npc.look,
            Some(npc.voice_gender.key()),
            Some(npc.voice_age.key()),
        ));
        let portrait = atlas
            .as_ref()
            .and_then(|a| a.npc_portrait(trimmed_name))
            .filter(|file| is_existing_media_picture(&media_dir, file))
            .map(str::to_owned);
        candidates.push(CharacterRequest {
            name: slug,
            display_name: Some(trimmed_name.to_owned()),
            description,
            portrait,
        });
    }
    if is_story_mode_active(app)
        && let Some(story) = app.narrative().load_story(app)
    {
        for character in story.characters {
            if character.is_player() {
                continue;
            }
            if candidates
                .iter()
                .any(|existing| existing.name.eq_ignore_ascii_case(&character.id))
            {
                continue;
            }
            let desc = if character.look.trim().is_empty() {
                character.role.clone()
            } else {
                character.look
            };
            candidates.push(CharacterRequest {
                name: character.id,
                display_name: Some(character.name),
                description: Some(desc),
                portrait: None,
            });
        }
    }
    candidates
}

async fn identify_plate_characters(
    media_dir: &Path,
    layouts_dir: &Path,
    picture: &str,
    text: &crate::text::TextRuntime,
    characters: Vec<CharacterRequest>,
) -> Option<SceneLayout> {
    let req = IdentifyRequest {
        picture: picture.to_owned(),
        characters: characters.clone(),
        min_confidence_permille: None,
    };
    let media_prep = media_dir.to_owned();
    let layouts_prep = layouts_dir.to_owned();
    let prepared =
        tokio::task::spawn_blocking(move || prepare_identity(&media_prep, &layouts_prep, &req))
            .await
            .ok()?
            .ok()?;
    let submission = identity_submission(text, &prepared).ok()?;
    let answer = ask_identity(text, &prepared, &submission).await.ok()?;
    let media_store = media_dir.to_owned();
    let layouts_store = layouts_dir.to_owned();
    let picture_owned = picture.to_owned();
    let asked_layout = prepared.layout;
    let min_conf = prepared.min_confidence;
    tokio::task::spawn_blocking(move || {
        store_identification(
            &media_store,
            &layouts_store,
            &picture_owned,
            &asked_layout,
            &answer.found,
            &characters,
            min_conf,
        )
    })
    .await
    .ok()?
    .ok()
    .map(|(layout, _)| layout)
}
