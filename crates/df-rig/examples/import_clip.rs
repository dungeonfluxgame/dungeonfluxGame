//! Turns a rig's clip GLB, or a motion model's BVH, into a standard clip file
//! (planning/battle-models.md, "Standard clips"): `cargo run -p df-rig --example import_clip --
//! <skeletons.json> <convention> <clip.glb or clip.bvh> <clip id> <out.clip.json>`. The clip is
//! read through the profile of its own node tree under the named convention and sampled 30
//! times a second. A file named `.bvh` is read as a BVH, whose convention also gives its unit
//! and rest pose (the motion models' table is `assets/battle/models/motion-skeletons.json`).
use std::path::Path;
use std::process::ExitCode;

use df_rig::{Conventions, RigClip, RigProfile, StandardClip};

const USAGE: &str = "usage: import_clip <skeletons.json> <convention> <clip.glb or clip.bvh> \
                     <clip id> <out.clip.json>";
const FRAME_S: f32 = 1.0 / 30.0;

fn run(arguments: &[String]) -> Result<String, String> {
    let [skeletons, convention, clip, id, out] = arguments else {
        return Err(USAGE.to_owned());
    };
    let read = |path: &str| std::fs::read(path).map_err(|error| format!("{path}: {error}"));
    let conventions =
        Conventions::from_json(&read(skeletons)?).map_err(|error| error.to_string())?;
    let convention = conventions
        .get(convention)
        .map_err(|error| error.to_string())?;
    let is_bvh = Path::new(clip)
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("bvh"));
    let clip_file = if is_bvh {
        let text = std::fs::read_to_string(clip).map_err(|error| format!("{clip}: {error}"))?;
        RigClip::from_bvh(&text, convention)
    } else {
        RigClip::from_glb(&read(clip)?)
    }
    .map_err(|error| format!("{clip}: {error}"))?;
    let profile =
        RigProfile::new(clip_file.rig(), convention).map_err(|error| format!("{clip}: {error}"))?;
    let standard = StandardClip::import(id, &clip_file, &profile, FRAME_S);
    std::fs::write(out, standard.to_json()).map_err(|error| format!("{out}: {error}"))?;
    Ok(format!(
        "clip {id}: {:.2} s, {} of 22 bones, planted speed {:?} hip heights/s -> {out}",
        standard.duration_s(),
        profile.matched_bones(),
        standard.planted_speed_hip_heights_per_s()
    ))
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match run(&arguments) {
        Ok(report) => {
            println!("{report}");
            ExitCode::SUCCESS
        }
        Err(problem) => {
            eprintln!("{problem}");
            ExitCode::FAILURE
        }
    }
}
