//! The scene manifests of the battle assets (`<assets>/scenes/*.json`, agent D's): the one whose
//! `resources.battle.level_id` is a level gives its scene id, its look (roof cutaway,
//! tilt-shift and colour grade) and its camera follow (`camera.follow`), which the page applies.
//! Read on each state request, so a saved edit shows at the next poll.
use std::path::Path;

use df_battlefield::wire::{
    CutawaySettings, FollowSettings, GradeSettings, SceneView, TiltShiftSettings,
};
use serde_json::Value;

/// The scene manifests' folder in the battle assets.
const SCENES_FOLDER: &str = "scenes";

/// The scene of `level`, if a manifest names it; a manifest that cannot be read is reported as
/// `file: why` and skipped.
pub fn scene_for(assets: &Path, level: &str) -> (Option<SceneView>, Vec<String>) {
    let mut problems = Vec::new();
    let Ok(entries) = std::fs::read_dir(assets.join(SCENES_FOLDER)) else {
        return (None, problems);
    };
    let mut files: Vec<_> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .collect();
    files.sort();
    for file in files {
        let name = file
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        let manifest = std::fs::read(&file)
            .map_err(|error| error.to_string())
            .and_then(|bytes| {
                serde_json::from_slice::<Value>(&bytes).map_err(|error| error.to_string())
            });
        let battle = match manifest {
            Ok(manifest) => manifest.pointer("/resources/battle").cloned(),
            Err(error) => {
                problems.push(format!("scene {name}: {error}"));
                continue;
            }
        };
        let Some(battle) = battle else {
            continue;
        };
        if battle.get("level_id").and_then(Value::as_str) != Some(level) {
            continue;
        }
        match scene_view(&battle) {
            Ok(scene) => return (Some(scene), problems),
            Err(error) => problems.push(format!("scene {name}: {error}")),
        }
    }
    (None, problems)
}

fn scene_view(battle: &Value) -> Result<SceneView, String> {
    let scene_id = battle
        .get("scene_id")
        .and_then(Value::as_str)
        .ok_or("no scene_id")?
        .to_owned();
    let read = |pointer: &str| -> Result<Option<Value>, String> {
        Ok(battle
            .pointer(pointer)
            .filter(|value| !value.is_null())
            .cloned())
    };
    let cutaway = read("/cutaway")?
        .map(serde_json::from_value::<CutawaySettings>)
        .transpose()
        .map_err(|error| format!("cutaway: {error}"))?;
    let tilt_shift = read("/post/tilt_shift")?
        .map(serde_json::from_value::<TiltShiftSettings>)
        .transpose()
        .map_err(|error| format!("post.tilt_shift: {error}"))?;
    let grade = read("/post/grade")?
        .map(serde_json::from_value::<GradeSettings>)
        .transpose()
        .map_err(|error| format!("post.grade: {error}"))?;
    let follow = read("/camera/follow")?
        .map(serde_json::from_value::<FollowSettings>)
        .transpose()
        .map_err(|error| format!("camera.follow: {error}"))?;
    Ok(SceneView {
        scene_id,
        cutaway,
        tilt_shift,
        grade,
        follow,
    })
}
