use df_anim::{CombatMove, clip_from_poses};
use df_rig::StandardPose;
use serde_json::{Value, json};

use crate::spec::PreviewRequest;

/// Shared metadata emitted in every rendered preview JSON object.
pub(crate) struct PreviewMeta<'a> {
    pub request: &'a PreviewRequest,
    pub backend: &'a str,
    pub world_grounded: bool,
    pub feet_planted: bool,
    pub frame_count: usize,
    pub frame_s: f32,
}

/// Mode-specific tracks attached to a preview JSON object.
pub(crate) enum PreviewTracks {
    Standard {
        reflex_track: Vec<Value>,
        footsteps: Vec<Value>,
        pace_track: Vec<Value>,
    },
    Machine {
        machine_track: Vec<Value>,
        include_combat_moves: bool,
    },
}

/// Validates `poses` through df-rig's clip format and extracts the serialized `frames` field.
pub(crate) fn export_frames(
    label: &str,
    frame_s: f32,
    poses: &[StandardPose],
    planted_speed: Option<f32>,
    loop_ease: bool,
) -> Result<Value, String> {
    let clip =
        clip_from_poses(label, frame_s, poses, planted_speed).map_err(|error| error.to_string())?;
    // A duel's track loops: its last frames are eased onto its first pose and place.
    let clip = if loop_ease {
        clip.eased_to(None, clip.poses().first())
    } else {
        clip
    };
    let record: Value = serde_json::from_str(&clip.to_json()).map_err(|error| error.to_string())?;
    Ok(record.get("frames").cloned().unwrap_or(Value::Null))
}

/// Builds the viewer JSON object for a standard or motion-machine render.
pub(crate) fn build_preview_output(
    meta: PreviewMeta<'_>,
    frames: Value,
    tracks: PreviewTracks,
) -> Value {
    let duration_s = (meta.frame_count - 1) as f32 * meta.frame_s;
    let terrain = meta.request.terrain.label();
    match tracks {
        PreviewTracks::Standard {
            reflex_track,
            footsteps,
            pace_track,
        } => json!({
            "label": meta.request.label,
            "summary": meta.request.summary,
            "backend": meta.backend,
            "terrain": terrain,
            "world_grounded": meta.world_grounded,
            // Legs solved onto planted feet after the joint guard, as the game does: final.
            "feet_planted": meta.feet_planted,
            "hold": meta.request.hold,
            "fps": meta.request.fps,
            "duration_s": duration_s,
            "reflex_track": reflex_track,
            "footsteps": footsteps,
            "pace_track": pace_track,
            "frames": frames,
        }),
        PreviewTracks::Machine {
            machine_track,
            include_combat_moves,
        } => json!({
            "label": meta.request.label,
            "summary": meta.request.summary,
            "backend": meta.backend,
            "terrain": terrain,
            "world_grounded": meta.world_grounded,
            "feet_planted": meta.feet_planted,
            "hold": meta.request.hold,
            "fps": meta.request.fps,
            "duration_s": duration_s,
            "reflex_track": [],
            "footsteps": [],
            "machine_track": machine_track,
            "combat_moves": include_combat_moves.then(|| {
                CombatMove::ALL
                    .map(|combat_move| json!({
                        "id": combat_move.id(),
                        "group": combat_move.group().id(),
                    }))
                    .to_vec()
            }),
            "frames": frames,
        }),
    }
}
