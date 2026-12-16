//! Live session checkpoint wire types, state snapshotting, atomic `<players_dir>/live-state.json`
//! load/save/clear, and stored SAM3 layout lookup (`ALPHA-058`).

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use df_playground::scene::{StoryboardInset, VisualDisplayMode};
use df_playground::seat::wire::SuggestedLine;
use df_scene_layout::SceneLayout;

use super::clues::{clear_clues_state, load_clues_state_from_dir};
use crate::locate::{check_picture_name, current_layout, read_layout};
use crate::state::AppState;

/// Checkpoint filename inside `<players_dir>/`.
pub(crate) const LIVE_STATE_FILE: &str = "live-state.json";

fn default_voice_age() -> String {
    "adult".to_owned()
}

/// Persisted NPC summary from the active scene, kept across container restarts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct PersistedSceneNpc {
    pub(crate) name: String,
    pub(crate) look: String,
    pub(crate) voice_gender: String,
    #[serde(default = "default_voice_age")]
    pub(crate) voice_age: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) portrait_media: Option<String>,
}

impl Default for PersistedSceneNpc {
    fn default() -> Self {
        Self {
            name: String::new(),
            look: String::new(),
            voice_gender: String::new(),
            voice_age: default_voice_age(),
            portrait_media: None,
        }
    }
}

/// Persisted line of the table's heard Story transcript.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct PersistedHeardLine {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) speaker: Option<String>,
    pub(crate) text: String,
}

/// Observable public speech or action recorded at a specific place id so NPC dialogue generation
/// stays strictly isolated to beats witnessed in the current room (`ALPHA-069`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct WitnessedBeat {
    pub(crate) place_id: String,
    pub(crate) turn: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) speaker: Option<String>,
    pub(crate) text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) present_npcs: Vec<String>,
}

/// Per-seat active `Act` prompt and suggested action cards persisted across restarts (`ALPHA-111`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct PersistedSeatAsk {
    pub(crate) prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) note: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) cards: Vec<SuggestedLine>,
}

fn deserialize_u64_string_map<'de, D>(deserializer: D) -> Result<BTreeMap<u64, String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = BTreeMap::<String, String>::deserialize(deserializer)?;
    let mut out = BTreeMap::new();
    for (key, value) in raw {
        let parsed = key.parse::<u64>().map_err(serde::de::Error::custom)?;
        out.insert(parsed, value);
    }
    Ok(out)
}

/// Atomic JSON checkpoint of a live standalone play session (`<players_dir>/live-state.json`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct LiveSessionCheckpoint {
    pub(crate) in_play: bool,
    pub(crate) adventure_title: String,
    pub(crate) adventure_mode: String,
    pub(crate) current_location: String,
    pub(crate) turn_number: u64,
    pub(crate) turns_since_last_plate: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) active_plate_media: Option<String>,
    pub(crate) scene_npcs: Vec<PersistedSceneNpc>,
    pub(crate) recent_rolls: Vec<String>,
    pub(crate) heard: Vec<PersistedHeardLine>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) active_ask_prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) active_ask_note: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) active_cards: Vec<SuggestedLine>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) world_atlas: Option<crate::world::atlas::WorldAtlas>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) witnessed_beats: Vec<WitnessedBeat>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) story_leads: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) last_camera_shot: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "deserialize_u64_string_map"
    )]
    pub(crate) hero_visual_conditions: BTreeMap<u64, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) npc_voice_aliases: BTreeMap<String, String>,
}

/// Wire envelope serialized to `<players_dir>/live-state.json`, combining the canonical
/// [`LiveSessionCheckpoint`] fields with optional per-seat active `Act` asks (`ALPHA-111`)
/// and optional living storyboard visual mode + room beat insets while remaining 100%
/// backward-compatible with legacy `live-state.json` files and existing `LiveSessionCheckpoint`
/// struct initializers.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct LiveSessionCheckpointWire {
    #[serde(flatten)]
    pub(crate) checkpoint: LiveSessionCheckpoint,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) active_seat_asks: BTreeMap<u64, PersistedSeatAsk>,
    #[serde(default)]
    pub(crate) visual_mode: VisualDisplayMode,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) storyboard_insets: Vec<StoryboardInset>,
}

/// Captures per-seat active `Act` prompts and cards currently open in `state.seats().talk()`.
fn capture_seat_asks(state: &AppState) -> BTreeMap<u64, PersistedSeatAsk> {
    let talk = state.seats().talk();
    let mut seat_asks = BTreeMap::new();
    for seat in 1..=crate::engine::limits::DEV_SEAT_COUNT {
        if let Some(ask) = talk.ask_of(seat) {
            seat_asks.insert(
                seat,
                PersistedSeatAsk {
                    prompt: ask.prompt.clone(),
                    note: ask.note.clone(),
                    cards: ask.cards.clone(),
                },
            );
        }
    }
    seat_asks
}

/// Path to `<players_dir>/live-state.json` for `state`.
pub(crate) fn checkpoint_path(state: &AppState) -> PathBuf {
    state.seats().directory().join(LIVE_STATE_FILE)
}

/// Captures a baseline [`LiveSessionCheckpoint`] from the current live `AppState` (heard
/// transcript, open player ask, TV backdrop media, and story title/location).
pub(crate) fn snapshot_from_state(state: &AppState, adventure_mode: &str) -> LiveSessionCheckpoint {
    let snapshot = state.playground().snapshot();
    let (adventure_title, current_location) = match snapshot.scene.story {
        df_playground::overlay::Edit::Set(mark) => (
            mark.title,
            mark.progress
                .and_then(|progress| progress.title)
                .unwrap_or_default(),
        ),
        df_playground::overlay::Edit::Keep | df_playground::overlay::Edit::Clear => {
            (String::new(), String::new())
        }
    };
    let active_plate_media = match state.playground().scene_backdrop() {
        df_playground::overlay::Edit::Set(image) if !image.media.trim().is_empty() => {
            Some(image.media)
        }
        _ => None,
    };
    let (heard, active_ask_prompt, active_ask_note, active_cards) = {
        let talk = state.seats().talk();
        let heard = talk
            .snapshot_heard()
            .into_iter()
            .map(|line| PersistedHeardLine {
                speaker: line.speaker,
                text: line.text,
            })
            .collect();
        let mut first_ask = None;
        for seat in 1..=crate::engine::limits::DEV_SEAT_COUNT {
            if let Some(ask) = talk.ask_of(seat) {
                first_ask = Some(ask.clone());
                break;
            }
        }
        let prompt = first_ask.as_ref().map(|ask| ask.prompt.clone());
        let note = first_ask.as_ref().and_then(|ask| ask.note.clone());
        let cards = first_ask.map(|ask| ask.cards).unwrap_or_default();
        (heard, prompt, note, cards)
    };
    LiveSessionCheckpoint {
        in_play: true,
        adventure_title,
        adventure_mode: adventure_mode.to_owned(),
        current_location,
        turn_number: 0,
        turns_since_last_plate: 0,
        active_plate_media,
        scene_npcs: Vec::new(),
        recent_rolls: Vec::new(),
        heard,
        active_ask_prompt,
        active_ask_note,
        active_cards,
        world_atlas: state.narrative().atlas_snapshot(),
        witnessed_beats: Vec::new(),
        story_leads: Vec::new(),
        last_camera_shot: None,
        hero_visual_conditions: BTreeMap::new(),
        npc_voice_aliases: BTreeMap::new(),
    }
}

/// Atomically saves `checkpoint` (together with any per-seat active `Act` asks currently open on
/// `state.seats().talk()` and the active storyboard visual mode + room insets) to
/// `<players_dir>/live-state.json` (best-effort; never panics), pruning any `story_leads` that
/// match dismissed or absorbed clues in `clues-state.json`.
pub(crate) fn save_checkpoint(state: &AppState, checkpoint: &LiveSessionCheckpoint) {
    let dir = state.seats().directory();
    let clues = load_clues_state_from_dir(dir);
    let active_seat_asks = capture_seat_asks(state);
    let visual_mode = state.narrative().visual_mode();
    let storyboard_insets = state.narrative().storyboard_insets_snapshot();
    if !clues.dismissed_clues.is_empty() || !clues.absorbed_ids.is_empty() {
        let mut pruned = checkpoint.clone();
        pruned
            .story_leads
            .retain(|lead| !clues.is_lead_dismissed(lead));
        if let Err(reason) = save_checkpoint_wire_to_dir(
            dir,
            &pruned,
            active_seat_asks,
            visual_mode,
            storyboard_insets,
        ) {
            state.record_line(format!("SEAT live_state_save_failed reason={reason}"));
        }
        return;
    }
    if let Err(reason) = save_checkpoint_wire_to_dir(
        dir,
        checkpoint,
        active_seat_asks,
        visual_mode,
        storyboard_insets,
    ) {
        state.record_line(format!("SEAT live_state_save_failed reason={reason}"));
    }
}

fn save_checkpoint_wire_to_dir(
    directory: &Path,
    checkpoint: &LiveSessionCheckpoint,
    active_seat_asks: BTreeMap<u64, PersistedSeatAsk>,
    visual_mode: VisualDisplayMode,
    storyboard_insets: Vec<StoryboardInset>,
) -> Result<(), &'static str> {
    let wire = LiveSessionCheckpointWire {
        checkpoint: checkpoint.clone(),
        active_seat_asks,
        visual_mode,
        storyboard_insets,
    };
    let bytes = serde_json::to_vec_pretty(&wire).map_err(|_| "serialize")?;
    crate::atomic_file::write_atomically(directory, LIVE_STATE_FILE, &bytes).map_err(|_| "io")
}

/// Loads persisted `(visual_mode, storyboard_insets)` from `<players_dir>/live-state.json`.
pub(crate) fn load_storyboard_from_dir(
    directory: &Path,
) -> (VisualDisplayMode, Vec<StoryboardInset>) {
    load_checkpoint_wire_from_dir(directory)
        .map(|wire| (wire.visual_mode, wire.storyboard_insets))
        .unwrap_or_default()
}

/// Loads `<players_dir>/live-state.json` when present and valid; returns `None` if absent or
/// unreadable.
pub(crate) fn load_checkpoint(state: &AppState) -> Option<LiveSessionCheckpoint> {
    load_checkpoint_from_dir(state.seats().directory())
}

pub(crate) fn load_checkpoint_wire_from_dir(directory: &Path) -> Option<LiveSessionCheckpointWire> {
    let path = directory.join(LIVE_STATE_FILE);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return None,
        Err(_) => return None,
    };
    serde_json::from_slice(&bytes).ok()
}

fn load_checkpoint_from_dir(directory: &Path) -> Option<LiveSessionCheckpoint> {
    load_checkpoint_wire_from_dir(directory).map(|wire| wire.checkpoint)
}

pub(crate) fn load_seat_asks_from_dir(directory: &Path) -> BTreeMap<u64, PersistedSeatAsk> {
    load_checkpoint_wire_from_dir(directory)
        .map(|wire| wire.active_seat_asks)
        .unwrap_or_default()
}

/// Deletes `<players_dir>/live-state.json`, `<players_dir>/clues-state.json`, and
/// `<players_dir>/story-spine.json` (called on `PauseSave` back to lobby or `EndSession`).
pub(crate) fn clear_checkpoint(state: &AppState) {
    let path = checkpoint_path(state);
    if let Err(error) = std::fs::remove_file(&path)
        && error.kind() != ErrorKind::NotFound
    {
        state.record_line(format!(
            "SEAT live_state_clear_failed cause={}",
            error.kind()
        ));
    }
    clear_clues_state(state);
    crate::narrative::clear_story_spine(state);
}

/// Loads an existing SAM3 `<media>.layout.json` from `assets/layouts/` (digest-verified) or
/// `assets/media/` when available. Blocking.
pub(crate) fn load_plate_layout(
    media_dir: &Path,
    layouts_dir: &Path,
    media: &str,
) -> Option<SceneLayout> {
    if check_picture_name(media).is_err() {
        return None;
    }
    if let Ok(Some(layout)) = current_layout(media_dir, layouts_dir, media) {
        return Some(layout);
    }
    read_layout(media_dir, media).ok().flatten()
}
