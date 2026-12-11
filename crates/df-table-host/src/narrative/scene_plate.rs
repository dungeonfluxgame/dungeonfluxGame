//! Live 16:9 TV scene-plate rendering for opening scenes and Storyteller turns (`ALPHA-019`).
//!
//! Builds SRD 5.2.1-safe, text-free fantasy scene prompts from the current location, atmosphere,
//! and seated heroes, submits them through [`crate::imagegen::ImageGenerator`], and swaps
//! `ImageSlot::TvBackdrop` as soon as the rendered PNG lands in the session media library.
//! Never blocks player turns or clobbers an active `"<Hero> is acting..."` indicator.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::task::JoinHandle;

use df_playground::fixture::PlateKind;
use df_playground::lobby::change::{RoleplayEdit, ScreenEdit};
use df_playground::overlay::{Edit, Glyph};
use df_playground::scene::{ImageSlot, SceneChange};

use crate::imagegen::{Aspect, ImageRequest, JobState, JobView, Purpose};
use crate::state::AppState;

/// TV banner shown while the opening scene plate is rendering.
pub(super) const PAINTING_SCENE_TITLE: &str = "Painting the scene...";
/// TV banner shown while a subsequent turn's scene plate is rendering.
pub(super) const UPDATING_SCENE_TITLE: &str = "Updating the scene...";
/// Maximum time waited for one live scene-plate render before releasing the waiter task.
pub(super) const SCENE_PLATE_TIMEOUT: Duration = Duration::from_secs(180);
/// Safe prompt length cap well below backend text limits (4,000 chars) after direction suffix.
const MAXIMUM_SCENE_PROMPT_CHARS: usize = 1_600;

static NEXT_PLATE_ORDINAL: AtomicU64 = AtomicU64::new(1);

/// Visual-only summary of one seated hero included in a 16:9 scene-plate prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SeatedHeroVisual {
    pub(super) species: String,
    pub(super) class: String,
    pub(super) details: Vec<String>,
}

/// Collects visual summaries for all currently seated heroes from the session's seat books.
pub(super) async fn collect_seated_hero_visuals(app: &AppState) -> Vec<SeatedHeroVisual> {
    let Ok(mut open) = app.seats().open().await else {
        return Vec::new();
    };
    let books = open.books();
    let mut records = books.records().to_vec();
    records.sort_by_key(|record| record.seat);
    let mut visuals = Vec::new();
    for record in records {
        let Some(hero_id) = record.hero else {
            continue;
        };
        let Some(hero) = books.hero(hero_id) else {
            continue;
        };
        let details = hero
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
        visuals.push(SeatedHeroVisual {
            species: hero.species.clone(),
            class: hero.class.clone(),
            details,
        });
    }
    visuals
}

/// Builds a rich 16:9 opening scene-plate prompt for `location`, `atmosphere`, and `heroes`.
///
/// Omits hero proper names so the image model never paints names onto signboards, and enforces
/// original/SRD 5.2.1 fantasy direction with zero readable text and zero NSFW content.
pub(super) fn build_opening_plate_prompt(
    location: &str,
    atmosphere: &str,
    heroes: &[SeatedHeroVisual],
) -> String {
    let place = location.trim();
    let mood = atmosphere.trim();
    let mut prompt = format!(
        "Wide cinematic 16:9 painterly medieval fantasy establishing scene of {place}. \
         Rich warm directional lighting, atmospheric depth, fine architectural and environmental \
         detail. {mood}"
    );
    append_party_visuals(&mut prompt, heroes);
    append_plate_guardrails(&mut prompt);
    truncate_chars(&prompt, MAXIMUM_SCENE_PROMPT_CHARS)
}

/// Builds a 16:9 scene-plate prompt for an in-play Storyteller visual shift.
pub(super) fn build_turn_plate_prompt(
    location: &str,
    visual_prompt: &str,
    heroes: &[SeatedHeroVisual],
) -> String {
    let place = location.trim();
    let detail = visual_prompt.trim();
    let mut prompt =
        format!("Wide cinematic 16:9 painterly medieval fantasy scene at {place}. {detail}");
    append_party_visuals(&mut prompt, heroes);
    append_plate_guardrails(&mut prompt);
    truncate_chars(&prompt, MAXIMUM_SCENE_PROMPT_CHARS)
}

fn append_party_visuals(prompt: &mut String, heroes: &[SeatedHeroVisual]) {
    if heroes.is_empty() {
        return;
    }
    let figures: Vec<String> = heroes
        .iter()
        .take(6)
        .map(|hero| {
            let species = hero.species.trim();
            let class = hero.class.trim();
            if hero.details.is_empty() {
                format!("a {species} {class} adventurer")
            } else {
                format!(
                    "a {species} {class} adventurer ({})",
                    hero.details.join(", ")
                )
            }
        })
        .collect();
    prompt.push_str(" Adventurers present in the scene: ");
    prompt.push_str(&figures.join("; "));
    prompt.push('.');
}

fn append_plate_guardrails(prompt: &mut String) {
    prompt.push_str(
        " Original high-fantasy illustration style, no readable text, no letters, no UI frames, \
         no watermarks, strictly family-safe fantasy adventure with no explicit content.",
    );
}

fn truncate_chars(text: &str, maximum_chars: usize) -> String {
    if text.chars().count() <= maximum_chars {
        return text.to_owned();
    }
    text.chars().take(maximum_chars).collect()
}

fn next_plate_media_name(app: &AppState, kind: &str) -> String {
    let ordinal = NEXT_PLATE_ORDINAL.fetch_add(1, Ordering::Relaxed);
    let prefix = app
        .session_tag()
        .filter(|tag| {
            tag.chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '-')
        })
        .map(|tag| format!("{tag}-"))
        .unwrap_or_default();
    let clean_kind: String = kind
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '-')
        .take(12)
        .collect();
    format!("plate-{prefix}{clean_kind}-{ordinal}")
}

/// Spawns a bounded, session-owned task that renders `prompt` as a 16:9 TV scene plate and swaps
/// `ImageSlot::TvBackdrop` once stored. Any earlier in-flight plate task in `plate_slot` is
/// aborted so rapid scene shifts never pile up stale updates.
pub(super) fn spawn_scene_plate_render(
    app: Arc<AppState>,
    plate_slot: Arc<Mutex<Option<JoinHandle<()>>>>,
    kind: &'static str,
    title_indicator: &'static str,
    prompt: String,
) {
    let generator = app.image_generator();
    if !generator.generates() {
        app.record_line(format!(
            "NARRATIVE scene_plate_skipped kind={kind} reason=disabled"
        ));
        return;
    }
    let media_name = next_plate_media_name(&app, kind);
    let task_app = Arc::clone(&app);
    let handle = tokio::spawn(async move {
        set_plate_indicator_if_idle(&task_app, title_indicator).await;
        let avoid = vec![
            "readable text".to_owned(),
            "letters".to_owned(),
            "watermarks".to_owned(),
            "explicit content".to_owned(),
        ];
        let request = match ImageRequest::new(
            &prompt,
            &media_name,
            Some(Purpose::Plate),
            Some(Aspect::WIDE),
        ) {
            Ok(request) => request.avoiding(&avoid),
            Err(error) => {
                task_app.record_line_and_echo(format!(
                    "NARRATIVE scene_plate_failed kind={kind} reason={}",
                    error.key()
                ));
                clear_plate_indicator_if_matching(&task_app, title_indicator).await;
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
                clear_plate_indicator_if_matching(&task_app, title_indicator).await;
                return;
            }
        };
        match tokio::time::timeout(SCENE_PLATE_TIMEOUT, started.finished).await {
            Ok(Ok(Ok(JobView {
                state: JobState::Stored { provenance, .. },
                ..
            }))) => {
                let change = SceneChange::Image {
                    slot: ImageSlot::TvBackdrop,
                    media: provenance.media_file.clone(),
                    caption: None,
                    rotation_degrees: 0,
                    slide: None,
                    layout: None,
                    plate: PlateKind::default(),
                };
                match crate::playground::apply_scene_changes(&task_app, vec![change]).await {
                    Ok(_) => {
                        task_app.record_line_and_echo(format!(
                            "NARRATIVE scene_plate_ready kind={kind} media={}",
                            provenance.media_file
                        ));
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
                task_app.record_line_and_echo(format!(
                    "NARRATIVE scene_plate_failed kind={kind} reason=timeout"
                ));
            }
        }
        clear_plate_indicator_if_matching(&task_app, title_indicator).await;
    });
    let earlier = plate_slot
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .replace(handle);
    if let Some(earlier) = earlier {
        earlier.abort();
    }
}

async fn set_plate_indicator_if_idle(app: &AppState, indicator: &str) {
    let occupied = matches!(
        app.playground().snapshot().scene.roleplay,
        Edit::Set(ref card) if card.title.is_some()
    );
    if occupied {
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

async fn clear_plate_indicator_if_matching(app: &AppState, indicator: &str) {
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
