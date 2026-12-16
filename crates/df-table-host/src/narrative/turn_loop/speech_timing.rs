//! TV speech queue timing, voice alias normalization, camera grounding, and player/NPC speech
//! presentation for the Storyteller turn loop.

use crate::narrative::scene_plate::{PlateSlot, quiet_anchored_bubbles_changes};
use crate::speech::Speech;
use crate::state::AppState;
use df_playground::lobby::change::ScreenEdit;
use df_playground::overlay::{Edit, Glyph};
use df_playground::scene::SceneChange;
use df_scene_layout::{CharacterCue, CueKind};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;

use super::DmLoopState;
use super::schema::NpcSpeech;

/// Minimum dwell time a player's TV speech bubble stays readable before the next speaker or
/// incoming chat replaces it (`ALPHA-136`).
pub(in crate::narrative) const MINIMUM_PLAYER_BUBBLE_DWELL_MS: u64 = 2_400;
/// Maximum duration the FIFO TV speech queue waits for an active voice clip or bubble before
/// Maximum wait while an active TV speech clip plays before advancing (`ALPHA-136`).
pub(in crate::narrative) const MAXIMUM_SPEECH_QUEUE_WAIT_MS: u64 = 45_000;
/// Maximum per-seat hero physical wear conditions tracked on live loop state (`ALPHA-141`).
pub(super) const MAXIMUM_TRACKED_HERO_CONDITIONS: usize = 16;
/// Maximum renamed NPC voice-slug aliases tracked per session (`ALPHA-144`).
const MAXIMUM_NPC_VOICE_ALIASES: usize = 64;
/// Maximum character length of one persisted hero or NPC visual condition note (`ALPHA-141`).
const MAXIMUM_VISUAL_CONDITION_CHARS: usize = 160;

/// Maximum delay before cueing a sequenced 1st-person NPC clip after Storyteller narration.
pub(super) const MAXIMUM_NPC_SEQUENCING_DELAY: Duration = Duration::from_secs(12);

/// Wait for Rapier 3D dice to tumble and settle (`RESULT_LEAD_MS`) before running the automatic
/// post-roll consequence & NPC reaction beat (`ALPHA-115`).
pub(in crate::narrative) const POST_ROLL_SETTLE_DELAY: Duration = Duration::from_millis(4_500);
#[cfg(not(test))]
const MUTED_POST_ROLL_SETTLE_DELAY: Duration = Duration::from_millis(1_200);

pub(super) fn truncate_condition(text: &str) -> String {
    if text.chars().count() <= MAXIMUM_VISUAL_CONDITION_CHARS {
        return text.to_owned();
    }
    text.chars().take(MAXIMUM_VISUAL_CONDITION_CHARS).collect()
}

/// Computes the expected TV speech-window duration in milliseconds for an audio clip (`ALPHA-136`):
/// uses `AppState::estimated_audio_duration(bytes)` capped at [`MAXIMUM_SPEECH_QUEUE_WAIT_MS`]
/// when `clip_bytes` is non-zero, or [`MINIMUM_PLAYER_BUBBLE_DWELL_MS`] (`2_400 ms`) for
/// voiceless bubbles.
pub(in crate::narrative) fn voice_clip_duration_ms(clip_bytes: Option<u64>) -> u64 {
    match clip_bytes {
        Some(bytes) if bytes > 0 => {
            let millis = AppState::estimated_audio_duration(bytes).as_millis();
            u64::try_from(millis)
                .unwrap_or(MAXIMUM_SPEECH_QUEUE_WAIT_MS)
                .min(MAXIMUM_SPEECH_QUEUE_WAIT_MS)
        }
        _ => MINIMUM_PLAYER_BUBBLE_DWELL_MS,
    }
}

pub(super) fn effective_player_bubble_dwell() -> Duration {
    #[cfg(test)]
    {
        Duration::from_millis(20)
    }
    #[cfg(not(test))]
    {
        Duration::from_millis(MINIMUM_PLAYER_BUBBLE_DWELL_MS)
    }
}

/// Returns the live FIFO speech-window duration for a spoken clip or voiceless TV bubble
/// (`ALPHA-136`).
pub(in crate::narrative) fn effective_speech_window(clip_bytes: Option<u64>) -> Duration {
    match clip_bytes {
        Some(bytes) if bytes > 0 => Duration::from_millis(voice_clip_duration_ms(Some(bytes))),
        _ => effective_player_bubble_dwell(),
    }
}

/// Computes the remaining capped wait before the active TV speech window finishes (`ALPHA-136`).
pub(in crate::narrative) fn speech_queue_remaining(
    active_until: Option<tokio::time::Instant>,
    now: tokio::time::Instant,
) -> Duration {
    active_until
        .map(|deadline| deadline.saturating_duration_since(now))
        .unwrap_or(Duration::ZERO)
        .min(Duration::from_millis(MAXIMUM_SPEECH_QUEUE_WAIT_MS))
}

/// Awaits any remaining active TV speech/bubble window (capped at [`MAXIMUM_SPEECH_QUEUE_WAIT_MS`]
/// and immediately abortable on `cancel_rx`) so incoming player chats and NPC replies never
/// clobber an active speaker mid-clip (`ALPHA-136`). Returns `false` when cancelled.
pub(in crate::narrative) async fn wait_for_active_tv_speech(
    active_until: Option<tokio::time::Instant>,
    cancel_rx: &mut watch::Receiver<bool>,
) -> bool {
    if *cancel_rx.borrow() {
        return false;
    }
    let remaining = speech_queue_remaining(active_until, tokio::time::Instant::now());
    if remaining.is_zero() {
        return true;
    }
    tokio::select! {
        _ = cancel_rx.changed() => !*cancel_rx.borrow(),
        _ = tokio::time::sleep(remaining) => !*cancel_rx.borrow(),
    }
}

/// Records `new_name`'s canonical slug as reusing `old_name`'s original voice slug so renaming a
/// placeholder NPC never switches ElevenLabs voices (`ALPHA-144`).
pub(in crate::narrative) fn register_npc_voice_alias(
    aliases: &mut BTreeMap<String, String>,
    old_name: &str,
    new_name: &str,
) {
    let (Some(old_slug), Some(new_slug)) = (
        Speech::npc_voice_slug(old_name),
        Speech::npc_voice_slug(new_name),
    ) else {
        return;
    };
    if old_slug.eq_ignore_ascii_case(&new_slug) {
        return;
    }
    let root_voice_slug = aliases.get(&old_slug).cloned().unwrap_or(old_slug);
    aliases.insert(new_slug.clone(), root_voice_slug);
    while aliases.len() > MAXIMUM_NPC_VOICE_ALIASES {
        let Some(evict) = aliases
            .keys()
            .find(|key| key.as_str() != new_slug.as_str())
            .cloned()
        else {
            break;
        };
        aliases.remove(&evict);
    }
}

/// Resolves the canonical voice-lookup key passed to `Speech::speak_as` so renamed NPCs retain
/// their original ElevenLabs voice (`ALPHA-144`).
pub(in crate::narrative) fn voice_speaker_for<'a>(
    aliases: &'a BTreeMap<String, String>,
    speaker_name: &'a str,
) -> &'a str {
    Speech::npc_voice_slug(speaker_name)
        .and_then(|slug| aliases.get(&slug).map(String::as_str))
        .unwrap_or(speaker_name)
}

/// Maps a closed Look Studio `presentation` value (`"woman"`, `"man"`, `"androgynous"`) to a
/// canonical `(presentation, pronouns)` pair (`ALPHA-133`). Never defaults to `"he/him"`.
pub(in crate::narrative) fn presentation_and_pronouns_from_raw(
    raw: Option<&str>,
) -> (Option<&'static str>, &'static str) {
    match raw
        .map(|value| value.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("woman") => (Some("woman"), "she/her"),
        Some("man") => (Some("man"), "he/him"),
        Some("androgynous") => (Some("androgynous"), "they/them"),
        _ => (None, "they/them"),
    }
}

/// Reads structured Look Studio `presentation` from `hero.look` and returns canonical
/// `(presentation, pronouns)` without keyword-matching free text (`ALPHA-133`).
pub(in crate::narrative) fn hero_presentation_and_pronouns(
    look: Option<&df_playground::look::wire::LookDraft>,
) -> (Option<&'static str>, &'static str) {
    let raw = look.and_then(|draft| match draft.values.get("presentation") {
        Some(df_playground::look::wire::ControlValue::Choice(choice)) => Some(choice.as_str()),
        _ => None,
    });
    presentation_and_pronouns_from_raw(raw)
}

/// Builds a single character cue scene change (`CueKind::Thinking`, `Speaking`, or `Quiet`).
pub(super) fn cue_change(character: &str, kind: CueKind) -> SceneChange {
    cue_change_with_name(character, None, kind)
}

/// Builds a single character cue scene change carrying an optional human-readable `display_name`
/// so bubbles and off-screen speaker cards never leak raw internal region slugs (`ALPHA-127`).
pub(super) fn cue_change_with_name(
    character: &str,
    display_name: Option<&str>,
    kind: CueKind,
) -> SceneChange {
    SceneChange::Screen {
        edit: ScreenEdit::Cue {
            cue: CharacterCue {
                character: character.to_owned(),
                display_name: display_name
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .map(str::to_owned),
                kind,
            },
        },
    }
}

/// Grounded maximum camera push zoom for live dialogue/action framing so characters' feet and
/// lower legs are never clipped at the bottom edge of the TV viewport (`#6`).
const GROUNDED_SPEAKER_ZOOM_PERCENT: u16 = 105;
/// Gentle camera push toward scene focal center when a player inspects scenery or props without
/// targeting an NPC speaker (`#17`).
const SCENERY_INSPECT_ZOOM_PERCENT: u16 = 104;
/// Duration in milliseconds for gentle scenery-inspection camera framing (`#17`).
const SCENERY_INSPECT_CAMERA_MS: u64 = 2_000;

/// Keeps speaker camera push-ins grounded (`zoom <= 105%`, `:full` vertical framing instead of
/// `:speaker` upper-torso crop) so characters' feet and lower legs are never clipped (`#6`).
fn ground_speaker_camera_change(change: SceneChange) -> SceneChange {
    match change {
        SceneChange::Camera {
            target,
            zoom_percent,
            duration_ms,
        } => {
            let grounded_target = target.map(|t| {
                if let Some(prefix) = t.strip_suffix(":speaker") {
                    format!("{prefix}:full")
                } else {
                    t
                }
            });
            SceneChange::Camera {
                target: grounded_target,
                zoom_percent: zoom_percent.min(GROUNDED_SPEAKER_ZOOM_PERCENT),
                duration_ms,
            }
        }
        other => other,
    }
}

/// Highlights the speaking player hero on the shared TV plate and displays their anchored speaking
/// bubble (or an accessibility speaker caption if the plate has not finished SAM3 scanning yet)
/// so everyone at the table can see who spoke and what they said (`ALPHA-084`).
pub(in crate::narrative) async fn present_player_speech(
    app: &Arc<AppState>,
    plate_slot: &PlateSlot,
    seat: u64,
    actor_name: &str,
    line: &str,
    keep_thinking: Option<&str>,
) -> Option<String> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let seat_persona = match app.seats().open().await {
        Ok(mut open) => open
            .books()
            .records()
            .iter()
            .find(|record| record.seat == seat)
            .and_then(|record| {
                record
                    .persona
                    .clone()
                    .or_else(|| record.hero.map(|hero_id| format!("hero-{hero_id}")))
            }),
        Err(_) => None,
    };
    let region_match = seat_persona
        .as_deref()
        .and_then(|persona| {
            plate_slot
                .find_speaker_region(persona)
                .or_else(|| crate::narrative::scene_plate::find_speaker_in_backdrop(app, persona))
        })
        .or_else(|| {
            plate_slot.find_speaker_region(actor_name).or_else(|| {
                crate::narrative::scene_plate::find_speaker_in_backdrop(app, actor_name)
            })
        });

    let mut changes = Vec::new();
    let mut shot = None;
    let mut speaking_region = None;

    if let Some((region_label, others, media)) = region_match {
        // Never wipe an active Storyteller narration caption while its voice clip is still playing
        // (R6 P1-1); let `on_dm_clip_ended` clear it cleanly after audio finishes.
        if !plate_slot.has_active_speech() {
            app.narration_rest().cancel();
            changes.push(SceneChange::ClearNarration {});
        }
        let mut keep = vec![region_label.as_str()];
        if let Some(thinking) = keep_thinking {
            keep.push(thinking);
        }
        changes.extend(quiet_anchored_bubbles_changes(app, &others, &keep));
        if keep_thinking.is_some() {
            // Player is addressing an NPC: use grounded full-body framing (zoom <= 105%) so
            // feet and lower legs are never clipped (`#6`).
            let speaker_shot = crate::cast::routes::speaker_shot(app, &region_label, trimmed).await;
            changes.extend(speaker_shot.change().map(ground_speaker_camera_change));
            shot = Some(speaker_shot);
        } else {
            // Player is inspecting scenery/props without targeting an NPC: frame gently toward
            // the scene focal center rather than pushing tightly onto the hero's face/torso (`#17`).
            changes.push(SceneChange::Camera {
                target: None,
                zoom_percent: SCENERY_INSPECT_ZOOM_PERCENT,
                duration_ms: SCENERY_INSPECT_CAMERA_MS,
            });
        }
        changes.push(cue_change_with_name(
            &region_label,
            Some(actor_name),
            CueKind::Speaking {
                line: trimmed.to_owned(),
            },
        ));
        app.record_line(format!(
            "NARRATIVE player_highlight speaker={actor_name:?} region={region_label} \
             media={media} chars={}",
            trimmed.chars().count()
        ));
        speaking_region = Some(region_label);
    } else {
        app.narration_rest().cancel();
        let keep: Vec<&str> = keep_thinking.into_iter().collect();
        changes.extend(quiet_anchored_bubbles_changes(app, &[], &keep));
        changes.push(SceneChange::Narration {
            text: Some(trimmed.to_owned()),
            speaker: Edit::Set(actor_name.to_owned()),
            badge: Edit::Set(Glyph::Star),
            continue_label: Edit::Keep,
            voice: None,
            placement: None,
            progress: Edit::Keep,
        });
        app.record_line(format!(
            "NARRATIVE player_speech_caption speaker={actor_name:?} chars={}",
            trimmed.chars().count()
        ));
    }

    let applied = crate::playground::apply_scene_changes(app, changes).await;
    if let Some(speaker_shot) = shot
        && let Ok(reply) = applied
    {
        speaker_shot.applied(app, reply.revision);
        app.on_character_speaking();
    }
    speaking_region
}

pub(super) fn set_active_tv_speech_until(
    state: &mut DmLoopState,
    plate_slot: &PlateSlot,
    until: Option<tokio::time::Instant>,
) {
    state.active_tv_speech_until = until;
    plate_slot.set_active_speech_until(until);
}

pub(super) fn effective_post_roll_settle_delay(speech_playing: bool) -> Duration {
    #[cfg(test)]
    {
        let _ = speech_playing;
        Duration::from_millis(20)
    }
    #[cfg(not(test))]
    {
        if speech_playing {
            POST_ROLL_SETTLE_DELAY
        } else {
            MUTED_POST_ROLL_SETTLE_DELAY
        }
    }
}

/// Waits for `duration` while honoring immediate session cancellation. Returns `true` when the
/// wait completed normally, or `false` when cancelled.
pub(super) async fn wait_for_roll_settle(
    cancel_rx: &mut watch::Receiver<bool>,
    duration: Duration,
) -> bool {
    if *cancel_rx.borrow() {
        return false;
    }
    if duration.is_zero() {
        return true;
    }
    tokio::select! {
        _ = cancel_rx.changed() => !*cancel_rx.borrow(),
        _ = tokio::time::sleep(duration) => !*cancel_rx.borrow(),
    }
}

/// Builds an observer-safe TV summary for private spells (`Message`) or whispered NPC lines meant
/// strictly for the acting hero (`V-PRIV01`), keeping the verbatim secret off the shared screen.
pub(in crate::narrative) fn observer_safe_private_speech(
    npc: &NpcSpeech,
    acting_hero: &str,
) -> NpcSpeech {
    let hero = acting_hero.trim();
    let hero_label = if hero.is_empty() { "one of you" } else { hero };
    let mut safe = npc.clone();
    safe.line = format!(
        "{} answers quietly—only {hero_label} catches the words.",
        npc.speaker
    );
    safe.spoken_performance = None;
    safe
}

pub(in crate::narrative) async fn present_npc_speech(
    app: &Arc<AppState>,
    npc: &NpcSpeech,
    clip_name: Option<String>,
    clip_bytes: Option<u64>,
    region_match: Option<(String, Vec<String>, String)>,
) {
    let mut changes = Vec::new();
    let mut shot = None;
    let effective_region = region_match.or_else(|| {
        let sb_id = crate::narrative::storybook_stage::storybook_element_id(
            &crate::narrative::storybook_stage::npc_actor_key(&npc.speaker),
        )?;
        Some((
            sb_id.as_str().to_owned(),
            Vec::new(),
            "storybook".to_owned(),
        ))
    });
    if let Some((region_label, others, media)) = effective_region {
        let speaker_shot = crate::cast::routes::speaker_shot(app, &region_label, &npc.line).await;
        // Clear the Storyteller narration box before showing the anchored SAM3 NPC bubble so the
        // DM box never lingers underneath the NPC's speech bubble (ALPHA-057).
        app.narration_rest().cancel();
        changes.push(SceneChange::ClearNarration {});
        changes.extend(quiet_anchored_bubbles_changes(
            app,
            &others,
            &[region_label.as_str()],
        ));
        changes.extend(speaker_shot.change().map(ground_speaker_camera_change));
        changes.push(cue_change_with_name(
            &region_label,
            Some(&npc.speaker),
            CueKind::Speaking {
                line: npc.line.clone(),
            },
        ));
        shot = Some(speaker_shot);
        app.record_line(format!(
            "NARRATIVE npc_highlight speaker={:?} region={region_label} media={media} gender={} \
             age={}",
            npc.speaker,
            npc.voice_gender.key(),
            npc.voice_age.key()
        ));
    } else {
        changes.extend(quiet_anchored_bubbles_changes(app, &[], &[]));
        changes.push(SceneChange::Narration {
            text: Some(npc.line.clone()),
            speaker: Edit::Set(npc.speaker.clone()),
            badge: Edit::Set(Glyph::Star),
            continue_label: Edit::Keep,
            voice: None,
            placement: None,
            progress: Edit::Keep,
        });
        app.record_line(format!(
            "NARRATIVE npc_dialogue_fallback speaker={:?} gender={} age={}",
            npc.speaker,
            npc.voice_gender.key(),
            npc.voice_age.key()
        ));
    }
    if let Some(clip) = &clip_name {
        changes.push(crate::speech::sound_change(clip));
    }
    let applied = crate::playground::apply_scene_changes(app, changes).await;
    if let Some(speaker_shot) = shot {
        if let Ok(reply) = applied {
            speaker_shot.applied(app, reply.revision);
            app.on_character_speaking();
        }
    } else {
        app.schedule_dm_narration_clear_with_bytes(
            clip_name,
            clip_bytes,
            crate::persona::routes::rest_of_narration(&npc.line),
        );
    }
}
