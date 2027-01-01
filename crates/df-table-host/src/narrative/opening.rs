//! Opening-scene beat composition, stinger/TTS lead-in scheduling, seated persona binding,
//! story-to-atlas conversion, and phrase formatting helpers.

use std::sync::Arc;

use df_playground::limits::{MAXIMUM_LABEL_WORDS, MAXIMUM_SUGGESTED_CHOICES};
use df_playground::seat::wire::{AskKind, SuggestedLine};

use super::engine_v2;
use crate::persona::story::{Story, StoryScene};
use crate::seat::book::Book;
use crate::seat::talk::Asking;
use crate::state::AppState;
use crate::world::atlas::{
    EdgeKind, EdgeState, MAXIMUM_ATLAS_ID_LEN, PlaceKind, PlaceScale, SeedLink, SeedPlace,
    WorldAtlas, is_valid_atlas_id,
};

/// The picture every story opens on before its first plate is up, by its media library name. It
/// shows nobody, and stands in for a place whose plate cannot be made
/// (`persona::story_present`).
pub(crate) const OPENING_BACKDROP: &str = "tv-lobby-hall.png";
/// Story stinger clip played on `/tv` when transitioning from the lobby into the story.
pub const STORY_STINGER_MEDIA: &str = "sting-reveal.mp3";
/// Default volume percent for the opening story stinger.
pub(super) const STORY_STINGER_VOLUME: u8 = 85;
/// Breathing room between the opening reveal stinger and the Storyteller's first spoken line
/// (`ALPHA-131`).
pub(crate) const OPENING_STINGER_LEAD_DELAY: std::time::Duration =
    std::time::Duration::from_millis(1_800);

/// Plays the opening Storyteller TTS clip after [`OPENING_STINGER_LEAD_DELAY`] when the reveal
/// stinger played, so the stinger blooms cleanly before narration starts (`ALPHA-131`). When no
/// stinger played, the clip was already emitted inline and narration clearing is scheduled at once.
pub(super) fn queue_opening_voice_after_stinger(
    app: &Arc<AppState>,
    clip_name: Option<String>,
    clip_bytes: Option<u64>,
    narration: &str,
    stinger_played: bool,
) {
    let rest = crate::persona::routes::rest_of_narration(narration);
    if !stinger_played {
        app.schedule_dm_narration_clear_with_bytes(clip_name, clip_bytes, rest);
        return;
    }
    let Some(clip) = clip_name else {
        app.schedule_dm_narration_clear_with_bytes(None, None, rest);
        return;
    };
    let delayed_app = Arc::clone(app);
    tokio::spawn(async move {
        tokio::time::sleep(OPENING_STINGER_LEAD_DELAY).await;
        let _ = crate::playground::apply_scene_changes(
            &delayed_app,
            vec![crate::speech::sound_change(&clip)],
        )
        .await;
        delayed_app.schedule_dm_narration_clear_with_bytes(Some(clip), clip_bytes, rest);
    });
}

pub(super) struct OpeningBeat {
    pub(super) title: String,
    pub(super) place: String,
    pub(super) total_scenes: u16,
    pub(super) narration: String,
    pub(super) plate_atmosphere: String,
    pub(super) asking: Asking,
}

pub(crate) fn sanitize_atlas_id(raw: &str, fallback: &str) -> String {
    let mut out = String::new();
    let mut prev_sep = false;
    for ch in raw.trim().chars() {
        if out.len() >= MAXIMUM_ATLAS_ID_LEN {
            break;
        }
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_lowercase() || lower.is_ascii_digit() || lower == '-' {
            out.push(lower);
            prev_sep = false;
        } else if !prev_sep && !out.is_empty() {
            out.push('_');
            prev_sep = true;
        }
    }
    let trimmed = out.trim_matches('_').to_owned();
    if is_valid_atlas_id(&trimmed) {
        trimmed
    } else {
        fallback.to_owned()
    }
}

pub(super) fn atlas_from_story(story: &Story) -> WorldAtlas {
    if story.scenes.is_empty() {
        return WorldAtlas::seed_free_roam();
    }
    let region_title = if story.title.trim().is_empty() {
        "Adventure".to_owned()
    } else {
        story.title.trim().to_owned()
    };
    let region_id = sanitize_atlas_id(&region_title, "story_region");

    let mut scene_ids = Vec::with_capacity(story.scenes.len());
    let mut scene_names = Vec::with_capacity(story.scenes.len());
    for (index, scene) in story.scenes.iter().enumerate() {
        let fallback_id = format!("scene_{}", index + 1);
        let base_id = sanitize_atlas_id(&scene.id, &fallback_id);
        let id = if scene_ids.contains(&base_id) {
            format!("{}_{}", &base_id[..base_id.len().min(54)], index + 1)
        } else {
            base_id
        };
        let name = {
            let cleaned = clean_phrase(&scene.place);
            if cleaned.is_empty() {
                format!("Scene {}", index + 1)
            } else {
                cleaned
            }
        };
        scene_ids.push(id);
        scene_names.push(name);
    }

    let id_for_raw = |raw: &str| -> Option<(String, String)> {
        story
            .scenes
            .iter()
            .enumerate()
            .find(|(_, scene)| scene.id == raw)
            .map(|(idx, _)| (scene_ids[idx].clone(), scene_names[idx].clone()))
    };

    let mut places = Vec::with_capacity(story.scenes.len());
    for (index, scene) in story.scenes.iter().enumerate() {
        let mut links = Vec::new();
        let mut stage_summaries: Vec<String> = Vec::new();
        for way in &story.ways {
            if way.from == scene.id
                && let Some((to_id, to_name)) = id_for_raw(&way.to)
                && to_id != scene_ids[index]
            {
                let travel_minutes = u32::try_from(way.stages.len().saturating_mul(10))
                    .unwrap_or(15)
                    .max(10);
                for stage in &way.stages {
                    if !stage.sight.trim().is_empty() {
                        stage_summaries.push(stage.sight.trim().to_owned());
                    }
                    if let Some(worth) = stage
                        .worth_a_look
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        stage_summaries.push(format!("Along the way: {worth}"));
                    }
                }
                links.push(SeedLink {
                    to: to_id,
                    label: format!("Route to {to_name}"),
                    kind: EdgeKind::Road,
                    compass: None,
                    bidirectional: true,
                    state: EdgeState::Open,
                    lock_reason: None,
                    travel_minutes,
                });
            }
        }
        if links.is_empty() && index + 1 < story.scenes.len() {
            links.push(SeedLink {
                to: scene_ids[index + 1].clone(),
                label: format!("Route to {}", scene_names[index + 1]),
                kind: EdgeKind::Road,
                compass: None,
                bidirectional: true,
                state: EdgeState::Open,
                lock_reason: None,
                travel_minutes: 15,
            });
        }
        let (kind, scale) = match index {
            0 => (PlaceKind::Street, PlaceScale::Settlement),
            idx if idx + 1 == story.scenes.len() => (PlaceKind::Landmark, PlaceScale::Site),
            _ => (PlaceKind::Room, PlaceScale::Site),
        };
        let mut summary = scene.dressing.join(", ");
        if let Some(first_stage) = stage_summaries.first() {
            if !summary.is_empty() {
                summary.push_str(". ");
            }
            summary.push_str(first_stage);
        }
        places.push(SeedPlace {
            id: scene_ids[index].clone(),
            name: scene_names[index].clone(),
            kind,
            scale,
            summary,
            parent_id: None,
            visibility: None,
            links,
            battle_level: None,
        });
    }

    let mut atlas = WorldAtlas::seed_from_named_places(
        region_id,
        region_title,
        scene_ids[0].clone(),
        scene_names[0].clone(),
        &places,
    )
    .unwrap_or_else(|_| WorldAtlas::seed_free_roam());

    if let Some(region) = atlas.active_region_mut() {
        let look = if !story.hook.trim().is_empty() {
            story.hook.trim().to_owned()
        } else {
            story
                .scenes
                .first()
                .map(|s| s.dressing.join(", "))
                .unwrap_or_default()
        };
        region.look = look;

        // Populate way stage hooks onto their source places.
        for way in &story.ways {
            let from_id = engine_v2::story_scene_atlas_id(story, &way.from);
            if let Some(node) = region.nodes.get_mut(&from_id) {
                for stage in &way.stages {
                    if let Some(worth) = stage
                        .worth_a_look
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        && !node.open_hooks.iter().any(|h| h == worth)
                    {
                        node.open_hooks.push(worth.to_owned());
                    }
                }
            }
        }

        // Place each non-player StoryCharacter in their TRUE inferred scene place_id.
        for character in story.characters.iter().filter(|c| !c.is_player()) {
            let raw_scene = engine_v2::infer_character_scene_id(story, &character.id);
            let target_id = engine_v2::story_scene_atlas_id(story, &raw_scene);
            if let Some(node) = region.nodes.get_mut(&target_id)
                && !node
                    .npcs
                    .iter()
                    .any(|existing| existing.name.eq_ignore_ascii_case(&character.name))
            {
                node.npcs.push(crate::world::atlas::AtlasNpc {
                    name: character.name.trim().to_owned(),
                    look: character.look.trim().to_owned(),
                    voice_gender: None,
                    voice_age: None,
                    portrait_media: None,
                    visual_condition: None,
                });
            }
        }
    }

    atlas
}

pub(super) async fn bind_seated_personas(app: &AppState) -> (Vec<u64>, Vec<String>) {
    let mut seat_ids = Vec::new();
    let mut hero_names = Vec::new();
    if let Ok(mut open) = app.seats().open().await {
        let mut records = open.books().records().to_vec();
        records.sort_by_key(|record| record.seat);
        let bindings: Vec<(u64, String, String)> = records
            .iter()
            .map(|record| {
                let persona = record.persona.clone().unwrap_or_else(|| {
                    record.hero.map_or_else(
                        || format!("seat-{}", record.seat),
                        |hero_id| format!("hero-{hero_id}"),
                    )
                });
                let display_name = record
                    .hero
                    .and_then(|hero_id| open.books().hero(hero_id))
                    .map(|hero| hero.name.clone())
                    .unwrap_or_else(|| record.name.clone());
                (record.seat, persona, display_name)
            })
            .collect();
        for (seat, persona, name) in bindings {
            let _ = open.books().bind_persona(seat, Some(&persona));
            seat_ids.push(seat);
            if !name.trim().is_empty() {
                hero_names.push(name);
            }
        }
        let _ = open.save(Book::Seats).await;
    }
    (seat_ids, hero_names)
}

pub(super) fn forged_world_opening(
    forged: &engine_v2::ForgedWorldOutput,
    opening_place_name: &str,
) -> OpeningBeat {
    let title = if forged.blueprint.charter.region_name.trim().is_empty() {
        "Free Roam".to_owned()
    } else {
        forged.blueprint.charter.region_name.trim().to_owned()
    };
    let place = clean_phrase(opening_place_name);
    let narration = if forged.opening_narration.trim().is_empty() {
        format!(
            "You arrive at {place} in {title}. {}",
            forged.blueprint.charter.unmistakable_wonder.trim()
        )
    } else {
        forged.opening_narration.trim().to_owned()
    };
    let plate_atmosphere = if forged.region_look.trim().is_empty() {
        forged.blueprint.charter.unmistakable_wonder.clone()
    } else {
        forged.region_look.clone()
    };
    let opening_place = forged
        .places
        .iter()
        .find(|place_spec| place_spec.id == forged.opening_place_id)
        .or_else(|| forged.places.first());
    let mut cards = Vec::with_capacity(MAXIMUM_SUGGESTED_CHOICES);
    if let Some(first_npc) = forged
        .blueprint
        .cast
        .iter()
        .find(|c| {
            c.kind == df_knowledge::memory::EntityKind::Npc
                && c.location_id.as_deref() == Some(forged.opening_place_id.as_str())
        })
        .or_else(|| {
            forged
                .blueprint
                .cast
                .iter()
                .find(|c| c.kind == df_knowledge::memory::EntityKind::Npc)
        })
    {
        let first_word = first_npc
            .display_name
            .split_whitespace()
            .next()
            .unwrap_or(&first_npc.display_name);
        cards.push(SuggestedLine {
            label: clamp_label_words(&format!("Corner {first_word}")),
            line: format!(
                "I step straight up to {} and press them on who is pulling strings here—and what they are keeping quiet.",
                first_npc.display_name
            ),
            thing: None,
        });
    }
    if let Some(hook) = opening_place
        .and_then(|place_spec| place_spec.hooks.first())
        .map(|raw| clean_phrase(raw))
        .filter(|h| !h.is_empty())
    {
        cards.push(SuggestedLine {
            label: "Chase the lead".to_owned(),
            line: format!(
                "I move straight on the sharpest hook in {place}—{}—and test it before anyone interferes.",
                lowercase_leading_article(&hook)
            ),
            thing: None,
        });
    }
    cards.push(SuggestedLine {
        label: "Eavesdrop for leverage".to_owned(),
        line: format!(
            "I slip along the edge of {place} out of plain sight, listening for hushed bargains, faction tells, and who holds power here."
        ),
        thing: None,
    });
    if cards.len() < MAXIMUM_SUGGESTED_CHOICES
        && let Some(first_exit) = opening_place.and_then(|place_spec| place_spec.exits.first())
    {
        let exit_short = strip_leading_article(&first_exit.label);
        let exit_label = if exit_short.is_empty() {
            "Scout the route".to_owned()
        } else {
            clamp_label_words(&format!("Scout {exit_short}"))
        };
        cards.push(SuggestedLine {
            label: exit_label,
            line: format!(
                "I strike out along {} to catch whoever is moving there before they spot us.",
                lowercase_leading_article(&first_exit.label)
            ),
            thing: None,
        });
    }
    while cards.len() < 3 {
        let fallback = match cards.len() {
            0 => SuggestedLine {
                label: "Trade for secrets".to_owned(),
                line: format!(
                    "I flash a coin at the sharpest-eyed local in {place} and trade for what nobody dares say aloud."
                ),
                thing: None,
            },
            1 => SuggestedLine {
                label: "Claim a vantage".to_owned(),
                line: format!(
                    "I angle into cover overlooking {place}, clocking the exits, armed figures, and hidden tells."
                ),
                thing: None,
            },
            _ => SuggestedLine {
                label: "Force a reaction".to_owned(),
                line: format!(
                    "I step into the open in {place} and loudly name the tension here to see who flinches first."
                ),
                thing: None,
            },
        };
        cards.push(fallback);
    }
    let asking = Asking {
        kind: AskKind::Line,
        prompt: format!("{place} stirs around you. Where do you begin?"),
        cards,
        note: (!forged.blueprint.charter.active_tension.trim().is_empty())
            .then(|| forged.blueprint.charter.active_tension.clone()),
    };
    OpeningBeat {
        title,
        place,
        total_scenes: u16::try_from(forged.places.len().max(1)).unwrap_or(1),
        narration,
        plate_atmosphere,
        asking,
    }
}

pub(super) fn free_roam_opening(hero_names: &[String]) -> OpeningBeat {
    let title = "Free Roam".to_owned();
    let place = "Lantern Crossroads".to_owned();
    let party_intro = match hero_names {
        [] => "You stand together".to_owned(),
        [solo] => format!("{solo} stands"),
        many => format!("{} gather", join_prose_list(many)),
    };
    let narration = format!(
        "Amber lanternlight cuts through the cool morning mist at Lantern Crossroads, where \
         merchants unlatch canvas stalls beside the warm stone doorway of the Wayfarer's Rest. \
         {party_intro} near the weathered timber charter board as town bells chime the hour and \
         the cobbled road winds onward toward the hills."
    );
    let plate_atmosphere = "Morning mist curling over wet cobblestones of a lively walled \
        medieval market crossroads at dawn, warm amber street lanterns glowing beside a stone \
        tavern doorway, timber notice board, canvas market stalls, distant hills beyond a stone \
        gate."
        .to_owned();
    let asking = Asking {
        kind: AskKind::Line,
        prompt: "Lantern Crossroads wakes around you. Where do you begin?".to_owned(),
        cards: vec![
            SuggestedLine {
                label: "Claim a bounty".to_owned(),
                line: "I tear down the highest-paying notice on the charter board and check who \
                       sealed it—and what they're hiding."
                    .to_owned(),
                thing: None,
            },
            SuggestedLine {
                label: "Work the taproom".to_owned(),
                line: "I shoulder open the Wayfarer's Rest door, toss copper on the bar, and ask \
                       who's desperate enough to hire blades before noon."
                    .to_owned(),
                thing: None,
            },
            SuggestedLine {
                label: "Haggle the stalls".to_owned(),
                line: "I catch a nervous merchant unlatching a canvas stall and offer a sharp \
                       bargain for rumors off the hills road."
                    .to_owned(),
                thing: None,
            },
            SuggestedLine {
                label: "Shadow the road".to_owned(),
                line: "I slip along the timber eaves overlooking the crossroads to spot who's \
                       watching arrivals from the hills."
                    .to_owned(),
                thing: None,
            },
        ],
        note: None,
    };
    OpeningBeat {
        title,
        place,
        total_scenes: 1,
        narration,
        plate_atmosphere,
        asking,
    }
}

pub(super) fn story_mode_opening(story: Option<Story>) -> OpeningBeat {
    match story {
        Some(plotted) => {
            let title = if plotted.title.trim().is_empty() {
                "New Adventure".to_owned()
            } else {
                plotted.title.clone()
            };
            let total_scenes = u16::try_from(plotted.scenes.len().max(1)).unwrap_or(1);
            let first_scene = plotted.scenes.first();
            let place = first_scene
                .map(|scene| scene.place.clone())
                .unwrap_or_else(|| "Opening Scene".to_owned());
            let narration = compose_opening_narration(&plotted, first_scene);
            let plate_atmosphere = first_scene
                .map(|scene| {
                    if scene.dressing.is_empty() {
                        plotted.hook.clone()
                    } else {
                        format!(
                            "Key details visible in the scene: {}.",
                            scene.dressing.join(", ")
                        )
                    }
                })
                .unwrap_or_else(|| plotted.hook.clone());
            let asking = opening_ask_for_story(&plotted, first_scene);
            OpeningBeat {
                title,
                place,
                total_scenes,
                narration,
                plate_atmosphere,
                asking,
            }
        }
        None => {
            let title = "New Adventure".to_owned();
            let place = "Opening Scene".to_owned();
            let narration = "Morning mist clings to the cobblestones beyond the walled town \
                gate as your party steps into the square and the first bells ring."
                .to_owned();
            let plate_atmosphere = "Atmospheric walled fantasy town square at dawn, lantern \
                glow, cobblestones, stone archways and market roofs."
                .to_owned();
            let asking = fallback_opening_ask(&title);
            OpeningBeat {
                title,
                place,
                total_scenes: 1,
                narration,
                plate_atmosphere,
                asking,
            }
        }
    }
}

pub(crate) fn clean_phrase(raw: &str) -> String {
    raw.trim()
        .trim_end_matches(['.', '!', '?', ',', ';', ':'])
        .trim()
        .to_owned()
}

fn lowercase_leading_article(raw: &str) -> String {
    let cleaned = clean_phrase(raw);
    for (prefix, replacement) in [("The ", "the "), ("An ", "an "), ("A ", "a ")] {
        if let Some(rest) = cleaned.strip_prefix(prefix) {
            return format!("{replacement}{rest}");
        }
    }
    cleaned
}

fn with_definite_article(raw: &str) -> String {
    let cleaned = clean_phrase(raw);
    let lower = cleaned.to_ascii_lowercase();
    if lower.starts_with("the ") || lower.starts_with("a ") || lower.starts_with("an ") {
        lowercase_leading_article(&cleaned)
    } else if lower.starts_with("your ") || lower.starts_with("our ") || lower.starts_with("my ") {
        cleaned
    } else {
        format!("the {cleaned}")
    }
}

fn clamp_label_words(raw: &str) -> String {
    clean_phrase(raw)
        .split_whitespace()
        .take(MAXIMUM_LABEL_WORDS)
        .collect::<Vec<_>>()
        .join(" ")
}

fn strip_leading_article(raw: &str) -> String {
    let cleaned = clean_phrase(raw);
    for prefix in ["The ", "the ", "An ", "an ", "A ", "a "] {
        if let Some(rest) = cleaned.strip_prefix(prefix) {
            return rest.trim_start().to_owned();
        }
    }
    cleaned
}

fn join_prose_list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [only] => only.clone(),
        [first, second] => format!("{first} and {second}"),
        [head @ .., last] => format!("{}, and {last}", head.join(", ")),
    }
}

fn compose_opening_narration(story: &Story, first_scene: Option<&StoryScene>) -> String {
    let mut lines = Vec::new();
    if let Some(scene) = first_scene {
        let place = with_definite_article(&scene.place);
        if scene.dressing.is_empty() {
            lines.push(format!("You arrive at {place}."));
        } else {
            let props: Vec<String> = scene
                .dressing
                .iter()
                .take(3)
                .map(|prop| lowercase_leading_article(prop))
                .collect();
            let prop_list = join_prose_list(&props);
            lines.push(format!("At {place}, you take in {prop_list}."));
        }
    }
    if !story.hook.trim().is_empty() {
        lines.push(story.hook.trim().to_owned());
    }
    lines.join(" ")
}

fn opening_ask_for_story(story: &Story, first_scene: Option<&StoryScene>) -> Asking {
    let place = first_scene
        .map(|scene| with_definite_article(&scene.place))
        .unwrap_or_else(|| "the square".to_owned());
    let first_prop_noun = first_scene
        .and_then(|scene| scene.dressing.first())
        .map(|prop| strip_leading_article(prop));
    let lead_npc = story.characters.first();

    let mut cards = Vec::with_capacity(MAXIMUM_SUGGESTED_CHOICES);
    if let Some(npc) = lead_npc {
        let first_word = npc.name.split_whitespace().next().unwrap_or(&npc.name);
        cards.push(SuggestedLine {
            label: clamp_label_words(&format!("Corner {first_word}")),
            line: format!(
                "I step straight up to {} and press them on what they are really hiding about this.",
                npc.name
            ),
            thing: None,
        });
    }
    let (inspect_label, inspect_line) = match first_prop_noun {
        Some(noun) if !noun.is_empty() => (
            clamp_label_words(&format!("Test the {noun}")),
            format!(
                "I put hands on the {noun}, checking for tampering, hidden catches, or signs someone moved in a hurry."
            ),
        ),
        _ => (
            "Probe the scene".to_owned(),
            format!(
                "I put hands on the sharpest oddity in {place}, checking for tampering or hidden catches."
            ),
        ),
    };
    cards.push(SuggestedLine {
        label: inspect_label,
        line: inspect_line,
        thing: None,
    });
    cards.push(SuggestedLine {
        label: "Watch for tells".to_owned(),
        line: format!(
            "I hang back at the edge of {place} and clock who is nervous, armed, or eyeing the exits."
        ),
        thing: None,
    });
    if cards.len() < MAXIMUM_SUGGESTED_CHOICES {
        cards.push(SuggestedLine {
            label: "Force a reaction".to_owned(),
            line: format!(
                "I step into the middle of {place} and call out what feels wrong here to see who flinches first."
            ),
            thing: None,
        });
    }

    Asking {
        kind: AskKind::Line,
        prompt: format!("You stand in {place}. What do you do first?"),
        cards,
        note: first_scene.map(|scene| scene.danger.clone()),
    }
}

pub(super) fn fallback_opening_ask(title: &str) -> Asking {
    Asking {
        kind: AskKind::Line,
        prompt: format!("{title} begins. What do you do first?"),
        cards: vec![
            SuggestedLine {
                label: "Corner a local".to_owned(),
                line: "I catch the sharpest-eyed local nearby and press them for the truth behind \
                       the tension here."
                    .to_owned(),
                thing: None,
            },
            SuggestedLine {
                label: "Slip into cover".to_owned(),
                line: "I angle into a shadowed vantage to clock the exits, armed figures, and \
                       who's really in charge."
                    .to_owned(),
                thing: None,
            },
            SuggestedLine {
                label: "Offer a wager".to_owned(),
                line: "I flash a coin and challenge the nearest bystander to tell me what nobody \
                       else dares say aloud."
                    .to_owned(),
                thing: None,
            },
        ],
        note: None,
    }
}
