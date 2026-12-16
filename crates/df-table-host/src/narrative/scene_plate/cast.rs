//! Seated hero visual collection, cast-sheet reference planning, contact sheet building, and
//! beat-inset reference selection.

use std::collections::BTreeMap;
use std::path::Path;

use df_imagery::cast_sheet::{
    CastEntry, CastRole, CastSheetOptions, DEFAULT_GUTTER_PX, MAXIMUM_CAST_ENTRIES,
    STUDIO_MATTE_RGB, build_cast_sheet_with_options, cast_sheet_cache_key_with_options,
};
use df_imagery::prompt_budget::truncate_at_word_boundary;
use df_imagery::sheet_view::SheetView;

use super::cache::is_existing_media_picture;
use super::policy::{CameraShot, SceneVisualStrategy};
use super::prompts::npc_look_with_profile;
use crate::look::LookStudio;
use crate::media_library::media_directory;
use crate::narrative::turn_loop::SceneNpc;
use crate::speech::Speech;
use crate::state::AppState;

/// Maximum focal character/NPC reference pictures attached to one beat inset render.
pub(super) const MAXIMUM_BEAT_INSET_REFS: usize = 2;

/// Visual-only summary of one seated hero included in a scene-plate prompt and reference list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::narrative) struct SeatedHeroVisual {
    pub(in crate::narrative) seat: Option<u64>,
    pub(in crate::narrative) persona_id: String,
    pub(in crate::narrative) display_name: String,
    pub(in crate::narrative) species: String,
    pub(in crate::narrative) class: String,
    pub(in crate::narrative) description: String,
    pub(in crate::narrative) reference_picture: Option<String>,
    pub(in crate::narrative) visual_condition: Option<String>,
}

/// Attaches active per-seat hero physical conditions (`ALPHA-141`) onto `heroes` before building a
/// scene-plate prompt.
pub(in crate::narrative) fn attach_hero_visual_conditions(
    heroes: &mut [SeatedHeroVisual],
    conditions: &BTreeMap<u64, String>,
) {
    for hero in heroes {
        hero.visual_condition = hero
            .seat
            .and_then(|seat| conditions.get(&seat))
            .map(|cond| cond.trim())
            .filter(|cond| !cond.is_empty())
            .map(str::to_owned);
    }
}

/// Collects visual summaries and reference pictures (`ref-*.png` preferred, `portrait-*.png`
/// fallback) for all currently seated heroes using `studio.json` (`LookStudio::locked_look`).
pub(in crate::narrative) async fn collect_seated_hero_visuals(
    app: &AppState,
) -> Vec<SeatedHeroVisual> {
    let records = {
        let Ok(mut open) = app.seats().open().await else {
            return Vec::new();
        };
        let books = open.books();
        let mut seated = books.records().to_vec();
        seated.sort_by_key(|record| record.seat);
        let mut heroes = Vec::new();
        for record in seated {
            let Some(hero_id) = record.hero else {
                continue;
            };
            let Some(hero) = books.hero(hero_id).cloned() else {
                continue;
            };
            let persona = record
                .persona
                .clone()
                .unwrap_or_else(|| crate::creation::rules::sheet_id(hero_id));
            heroes.push((record.seat, persona, hero));
        }
        heroes
    };

    let media_dir = media_directory(app.playground().files());
    let mut visuals = Vec::with_capacity(records.len());
    for (seat, persona_id, hero) in records {
        let locked_look = LookStudio::locked_look(app, &hero)
            .await
            .ok()
            .flatten()
            .filter(|look| !look.trim().is_empty());
        let description = locked_look.unwrap_or_else(|| {
            let details: Vec<String> = hero
                .look
                .as_ref()
                .map(|look| {
                    look.details
                        .iter()
                        .take(4)
                        .map(|detail| detail.what.clone())
                        .collect()
                })
                .unwrap_or_default();
            if details.is_empty() {
                format!("a {} {} adventurer", hero.species.trim(), hero.class.trim())
            } else {
                format!(
                    "a {} {} adventurer ({})",
                    hero.species.trim(),
                    hero.class.trim(),
                    details.join(", ")
                )
            }
        });

        let sheet_ref = LookStudio::reference_of(app, &persona_id)
            .await
            .ok()
            .flatten();
        let candidates = [
            sheet_ref.as_deref(),
            hero.pack.sheet.picture(),
            hero.portrait.as_deref(),
            hero.pack.portrait.picture(),
            hero.pack.headshot.picture(),
        ];
        let reference_picture = candidates
            .into_iter()
            .flatten()
            .find(|picture| is_existing_media_picture(&media_dir, picture))
            .map(str::to_owned);

        visuals.push(SeatedHeroVisual {
            seat: Some(seat),
            persona_id,
            display_name: hero.name,
            species: hero.species,
            class: hero.class,
            description,
            reference_picture,
            visual_condition: None,
        });
    }
    visuals
}

/// Resolved reference-attachment and post-render scan plan for a scene-plate request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PlateReferencePlan {
    pub(super) cast_sources: Vec<CastRefSource>,
    pub(super) use_cast_sheet: bool,
    pub(super) fallback_attached_refs: Vec<String>,
    pub(super) fallback_dropped_refs: Vec<String>,
    pub(super) run_sam3_scan: bool,
}

/// Computes which character references (if any) and whether SAM3 scanning apply for `strategy`.
/// In [`SceneVisualStrategy::Composition`] mode, skips all character reference images and SAM3
/// scanning so diffusion models never hallucinate people into the empty room plate.
pub(super) fn resolve_plate_reference_plan(
    strategy: SceneVisualStrategy,
    media_dir: &Path,
    atlas: Option<&crate::world::atlas::WorldAtlas>,
    heroes: &[SeatedHeroVisual],
    scene_npcs: &[SceneNpc],
    ref_room: usize,
) -> PlateReferencePlan {
    if strategy.is_composition() {
        return PlateReferencePlan {
            cast_sources: Vec::new(),
            use_cast_sheet: false,
            fallback_attached_refs: Vec::new(),
            fallback_dropped_refs: Vec::new(),
            run_sam3_scan: false,
        };
    }
    let cast_sources = collect_cast_reference_sources(media_dir, atlas, heroes, scene_npcs);
    let use_cast_sheet = should_use_cast_sheet(cast_sources.len(), ref_room);
    let mut fallback_attached_refs = Vec::new();
    let mut fallback_dropped_refs = Vec::new();
    for source in &cast_sources {
        if fallback_attached_refs.len() < ref_room {
            fallback_attached_refs.push(source.media_file.clone());
        } else {
            fallback_dropped_refs.push(source.media_file.clone());
        }
    }
    PlateReferencePlan {
        cast_sources,
        use_cast_sheet,
        fallback_attached_refs,
        fallback_dropped_refs,
        run_sam3_scan: true,
    }
}

/// One visual cast member eligible for a composite Cast Reference Contact Sheet (`ALPHA-134`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::narrative) struct CastRefSource {
    pub(in crate::narrative) key: String,
    pub(in crate::narrative) role: CastRole,
    pub(in crate::narrative) label: String,
    pub(in crate::narrative) media_file: String,
}

/// Result of [`ensure_cast_contact_sheet`], referencing a cached `cast-<16hex>.png` file in
/// `media_dir`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::narrative) struct PreparedCastSheet {
    pub(in crate::narrative) filename: String,
    pub(in crate::narrative) count: usize,
    pub(in crate::narrative) cached: bool,
    pub(in crate::narrative) skipped_count: usize,
}

/// Returns `true` when `cast_count` visual cast members exceed the available individual reference
/// slots `ref_room` and should be stitched into a single composite Cast Reference Contact Sheet
/// (preserving full-resolution individual hero references whenever all cast members fit).
#[must_use]
pub(in crate::narrative) fn should_use_cast_sheet(cast_count: usize, ref_room: usize) -> bool {
    ref_room >= 1 && cast_count >= 2 && cast_count > ref_room
}

/// Collects up to [`MAXIMUM_CAST_ENTRIES`] deduplicated visual cast reference sources (seated
/// heroes with `reference_picture` first, followed by active `scene_npcs` with cached portraits
/// in `atlas` existing on disk).
pub(in crate::narrative) fn collect_cast_reference_sources(
    media_dir: &Path,
    atlas: Option<&crate::world::atlas::WorldAtlas>,
    heroes: &[SeatedHeroVisual],
    scene_npcs: &[SceneNpc],
) -> Vec<CastRefSource> {
    let mut sources = Vec::new();
    let mut seen_files: Vec<String> = Vec::new();

    for hero in heroes {
        if sources.len() >= MAXIMUM_CAST_ENTRIES {
            break;
        }
        let Some(picture) = hero
            .reference_picture
            .as_deref()
            .filter(|file| is_existing_media_picture(media_dir, file))
        else {
            continue;
        };
        if seen_files.iter().any(|existing| existing == picture) {
            continue;
        }
        seen_files.push(picture.to_owned());
        sources.push(CastRefSource {
            key: hero.persona_id.clone(),
            role: CastRole::Hero,
            label: truncate_at_word_boundary(hero.description.trim(), 72),
            media_file: picture.to_owned(),
        });
    }

    if let Some(world) = atlas {
        for npc in scene_npcs {
            if sources.len() >= MAXIMUM_CAST_ENTRIES {
                break;
            }
            let Some(slug) = Speech::npc_voice_slug(&npc.name) else {
                continue;
            };
            let Some(portrait) = world
                .npc_portrait(&npc.name)
                .filter(|file| is_existing_media_picture(media_dir, file))
            else {
                continue;
            };
            if seen_files.iter().any(|existing| existing == portrait) {
                continue;
            }
            seen_files.push(portrait.to_owned());
            let look = npc_look_with_profile(
                &npc.look,
                Some(npc.voice_gender.key()),
                Some(npc.voice_age.key()),
            );
            sources.push(CastRefSource {
                key: slug,
                role: CastRole::Npc,
                label: truncate_at_word_boundary(&look, 72),
                media_file: portrait.to_owned(),
            });
        }
    }
    sources
}

/// Deterministic row-major `[sheet <position>]` tags matching `df_imagery::cast_sheet`'s exact
/// adaptive grid layout for `1..=10` entries.
#[must_use]
pub(in crate::narrative) fn cast_sheet_position_tags(count: usize) -> Vec<String> {
    let (columns, rows): (u32, u32) = match count {
        0 => return Vec::new(),
        1 => (1, 1),
        2 => (2, 1),
        3 => (3, 1),
        4 => (4, 1),
        5 | 6 => (3, 2),
        7 | 8 => (4, 2),
        _ => (5, 2),
    };
    (0..count.min(MAXIMUM_CAST_ENTRIES))
        .map(|index| {
            let idx = u32::try_from(index).unwrap_or(0);
            let column = idx % columns;
            let row = idx / columns;
            let position = if rows == 1 {
                match (columns, column) {
                    (1, _) => "center".to_owned(),
                    (2, 0) => "left".to_owned(),
                    (2, _) => "right".to_owned(),
                    (3, 0) => "left".to_owned(),
                    (3, 1) => "center".to_owned(),
                    (3, _) => "right".to_owned(),
                    (4, 0) => "far-left".to_owned(),
                    (4, 1) => "center-left".to_owned(),
                    (4, 2) => "center-right".to_owned(),
                    (4, _) => "far-right".to_owned(),
                    _ => format!("slot-{}", column + 1),
                }
            } else {
                let prefix = if row == 0 { "top" } else { "bottom" };
                match (columns, column) {
                    (3, 0) => format!("{prefix}-left"),
                    (3, 1) => format!("{prefix}-center"),
                    (3, _) => format!("{prefix}-right"),
                    _ => format!("{prefix}-{}", column + 1),
                }
            };
            format!("[sheet {position}]")
        })
        .collect()
}

/// Computes positional `[sheet <pos>]` tags keyed by `hero.persona_id` / `npc_slug` whenever the
/// current render will use a composite Cast Reference Contact Sheet.
pub(in crate::narrative) fn resolve_cast_sheet_tags(
    app: &AppState,
    heroes: &[SeatedHeroVisual],
    scene_npcs: &[SceneNpc],
    has_base: bool,
) -> BTreeMap<String, String> {
    let media_dir = media_directory(app.playground().files());
    let ref_room = app
        .image_generator()
        .backend_limits()
        .maximum_pictures
        .saturating_sub(usize::from(has_base));
    let atlas = app.narrative().atlas_snapshot();
    let sources = collect_cast_reference_sources(&media_dir, atlas.as_ref(), heroes, scene_npcs);
    if !should_use_cast_sheet(sources.len(), ref_room) {
        return BTreeMap::new();
    }
    let tags = cast_sheet_position_tags(sources.len());
    sources
        .into_iter()
        .zip(tags)
        .map(|(source, tag)| (source.key, tag))
        .collect()
}

/// Default [`CastSheetOptions`] matching Look Studio's neutral `#D8D8D8` matte and shot-aware
/// single-view extraction (`Front` for close-ups, `ThreeQuarter` for ensemble/wide shots).
#[must_use]
pub(super) fn cast_sheet_options_for_shot(camera_shot: CameraShot) -> CastSheetOptions {
    let tile_view = match camera_shot {
        CameraShot::TwoShot | CameraShot::TightDramatic => SheetView::Front,
        _ => SheetView::ThreeQuarter,
    };
    CastSheetOptions {
        tile_view,
        background_rgb: STUDIO_MATTE_RGB,
        gutter_px: DEFAULT_GUTTER_PX,
        skip_corrupt: true,
    }
}

/// Builds or reuses a content-addressed `$0` composite Cast Reference Contact Sheet PNG
/// (`cast-<16hex>.png`) under `media_dir`. Runs blocking image I/O — call via `spawn_blocking`.
pub(in crate::narrative) fn ensure_cast_contact_sheet(
    media_dir: &Path,
    sources: &[CastRefSource],
    options: CastSheetOptions,
) -> Result<PreparedCastSheet, &'static str> {
    let mut entries = Vec::with_capacity(sources.len());
    for source in sources.iter().take(MAXIMUM_CAST_ENTRIES) {
        let Ok(image_bytes) = std::fs::read(media_dir.join(&source.media_file)) else {
            continue;
        };
        entries.push(CastEntry {
            label: source.label.clone(),
            role: source.role,
            image_bytes,
        });
    }
    if entries.is_empty() {
        return Err("no_readable_sources");
    }
    let cache_key = cast_sheet_cache_key_with_options(&entries, &options);
    let filename = format!("{cache_key}.png");
    if is_existing_media_picture(media_dir, &filename) {
        return Ok(PreparedCastSheet {
            filename,
            count: entries.len(),
            cached: true,
            skipped_count: 0,
        });
    }
    let sheet = build_cast_sheet_with_options(&entries, &options).map_err(|_| "compose_failed")?;
    crate::atomic_file::write_atomically(media_dir, &filename, &sheet.png_bytes)
        .map_err(|_| "write_failed")?;
    Ok(PreparedCastSheet {
        filename,
        count: sheet.slots.len(),
        cached: false,
        skipped_count: sheet.skipped_count,
    })
}

fn push_unique_inset_ref(refs: &mut Vec<String>, media_dir: &Path, file: &str) {
    if refs.len() < MAXIMUM_BEAT_INSET_REFS
        && is_existing_media_picture(media_dir, file)
        && !refs.iter().any(|existing| existing == file)
    {
        refs.push(file.to_owned());
    }
}

/// Selects at most [`MAXIMUM_BEAT_INSET_REFS`] (`1–2`) focal character/NPC reference pictures for
/// a beat inset panel (0 refs for pure prop `DetailInsert` with no named speaker) so beat insets
/// stay fast, sharp, and never require a full party Cast Sheet.
pub(in crate::narrative) fn select_beat_inset_refs(
    media_dir: &Path,
    atlas: Option<&crate::world::atlas::WorldAtlas>,
    camera_shot: CameraShot,
    heroes: &[SeatedHeroVisual],
    scene_npcs: &[SceneNpc],
    actor_seat: Option<u64>,
    speaker_name: Option<&str>,
) -> Vec<String> {
    let mut refs = Vec::with_capacity(MAXIMUM_BEAT_INSET_REFS);

    if let Some(speaker) = speaker_name.map(str::trim).filter(|name| !name.is_empty()) {
        if let Some(portrait) = atlas.and_then(|world| world.npc_portrait(speaker)) {
            push_unique_inset_ref(&mut refs, media_dir, portrait);
        }
        if let Some(hero) = heroes
            .iter()
            .find(|hero| hero.display_name.eq_ignore_ascii_case(speaker))
            && let Some(picture) = hero.reference_picture.as_deref()
        {
            push_unique_inset_ref(&mut refs, media_dir, picture);
        }
    }

    if camera_shot == CameraShot::DetailInsert {
        return refs;
    }

    if let Some(seat) = actor_seat
        && let Some(actor) = heroes.iter().find(|hero| hero.seat == Some(seat))
        && let Some(picture) = actor.reference_picture.as_deref()
    {
        push_unique_inset_ref(&mut refs, media_dir, picture);
    }

    if refs.is_empty()
        && let Some(first_hero) = heroes
            .iter()
            .find_map(|hero| hero.reference_picture.as_deref())
    {
        push_unique_inset_ref(&mut refs, media_dir, first_hero);
    }

    if refs.len() < MAXIMUM_BEAT_INSET_REFS
        && matches!(camera_shot, CameraShot::TwoShot)
        && let Some(world) = atlas
    {
        for npc in scene_npcs {
            if let Some(portrait) = world.npc_portrait(&npc.name) {
                push_unique_inset_ref(&mut refs, media_dir, portrait);
            }
            if refs.len() >= MAXIMUM_BEAT_INSET_REFS {
                break;
            }
        }
    }

    refs
}
