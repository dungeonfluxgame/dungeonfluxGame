//! Builds the motion database (`df_anim::MotionDatabase`) from a motion model's takes:
//! `cargo run -p df-anim --example build_motion_database -- <mocap manifest.json> <bvh folder>
//! <motion-skeletons.json> <convention> <models folder>`.
//!
//! To refresh only the procedural equip and stow takes in an existing database, pass
//! `--equipment <models folder>`. The full build includes them too.
//!
//! The manifest is the generation run's own table (`moves`: by move id, whether the move is
//! `usable` and its `takes`, the usable clips of the move, best first, each with its `id`;
//! `clips`: by clip id, its `weapon_class`, `move`, `unusable`, `model`, `prompt`, `seed`,
//! `licence`, `file`, `release_hint_s` and `measured.{release_s, trunk_pitch_deg_mean}`). A
//! move with no `takes` has its one `chosen` clip. Every take whose move the database knows
//! is read from `<bvh folder>` through the named convention, sampled 30 times a second, and:
//!
//! * a walk or run is cut to one gait cycle in place, its loop closed
//!   (`StandardClip::cut_gait_cycle`); a cycle is taken only if its seam shows as no hitch:
//!   about the seam the hips' height and the stride (how far one ankle is ahead of the
//!   other) change speed in a frame no more than half again what they do in the cycle's
//!   worst frame elsewhere;
//! * a clip that stays on its feet and whose trunk the manifest measured leaning back is
//!   tipped upright, by no more than 8 degrees (`StandardClip::trunk_pitched`); a forward
//!   lean is the motion's own (a sprint, a crouch, a bow) and is left;
//! * a dance has the stretch that loops found (`df_anim::loop_cut`);
//! * a spell the manifest hints a release time for has when it leaves read from its hands
//!   (`df_anim::spell_release_s`), and every spell has what casting it looks like measured
//!   (`df_anim::spell_shape`; a weapon class's own cast never needs a free hand).
//!
//! A take must also pass as the database will play it: the build loads what it has built
//! (`MotionDatabase::load`) and leaves out, and builds again without, any take a fitted form
//! of which (whole body, overlay, loop) turns a bone over 40 degrees in a frame.
//!
//! The takes of a move that pass are numbered in the manifest's order: the first is the
//! move's best (`variant` 0, id `<move id>`), each later one `<move id>-v<n>`. A walk's or
//! run's takes are numbered cleanest loop first instead (the least gap where the cycle
//! closes), since a figure travels by the first. It writes
//! `<models folder>/motions/<id>.clip.json` for each and the index
//! `<models folder>/motions.json`, entries in id order, and removes clip files in `motions/`
//! the index no longer lists. Running it again on the same inputs writes the same bytes, and
//! running it on a manifest that has gained takes adds them. Its report says, move by move,
//! how many takes it kept of how many were listed, each spell's shape, and what it left out
//! and why (a BVH the manifest does not list, a move the database has no key for, a take
//! that turns a bone over 40 degrees in a frame, a walk with no cycle or with a seam that
//! shows), and how each cycle kept reads at its seam.
#[path = "build_motion_database/equipment.rs"]
mod equipment;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use df_anim::{
    ActionBody, BodyProportions, BodyRest, MotionCycleCut, MotionDatabase, MotionFit,
    MotionImportFit, MotionIndex, MotionKind, MotionMove, MotionRecord, MotionSource, WeaponMove,
    loop_cut, spell_release_s, spell_shape,
};
use df_rig::{
    Convention, Conventions, GaitCycleCut, RigClip, RigProfile, StandardBone, StandardClip,
    WeaponClass,
};
use serde_json::Value;

const USAGE: &str = "usage: build_motion_database <mocap manifest.json> <bvh folder> \
                     <motion-skeletons.json> <convention> <models folder>";
const FRAME_S: f32 = 1.0 / 30.0;
/// The most a bone may turn in one frame of a clip the database takes, in degrees
/// (crates/df-anim/README.md, "Smooth tweens").
const MOST_STEP_DEG: f32 = 40.0;
/// The share of a gait cycle before its seam that counts as about it in the cycle's audit:
/// the stretch `StandardClip::cut_gait_cycle` closes the loop over.
const SEAM_AUDIT_SHARE: f32 = 0.25;
/// The most the frames about a gait cycle's seam may jolt the hips' height or the stride, as a
/// share of the cycle's own worst frame elsewhere: past it the seam shows as a hitch.
const MOST_SEAM_HITCH_SHARE: f32 = 1.5;
/// The most a backward lean is corrected by, in degrees.
const MOST_PITCH_DEG: f32 = 8.0;
/// The manifest's name for the bare-handed moves' weapon class: no weapon class to the
/// database, whose bare-handed moves are for any weapon.
const UNARMED: &str = "unarmed";

/// One take of a move, as the manifest lists it.
struct Take {
    /// The manifest's clip id.
    clip_id: String,
    weapon_key: Option<String>,
    move_key: String,
    bvh: PathBuf,
    release_s: Option<f32>,
    /// When the motion was asked to release, where the run said.
    release_hint_s: Option<f32>,
    trunk_pitch_deg_mean: Option<f32>,
    source: MotionSource,
}

fn text(value: &Value, key: &str) -> Option<String> {
    value.get(key)?.as_str().map(str::to_owned)
}

fn number(value: &Value, key: &str) -> Option<f32> {
    value.get(key)?.as_f64().map(|number| number as f32)
}

/// What a manifest gives the build.
struct Manifest {
    /// Its usable moves in id order: each move's id and takes, best first.
    moves: Vec<(String, Vec<Take>)>,
    /// The ids of every clip it lists.
    listed: BTreeSet<String>,
    /// The takes it leaves out, and why.
    skipped: Vec<String>,
}

/// Take `clip_id` of the manifest's clips table.
fn take(clips: &serde_json::Map<String, Value>, clip_id: &str, bvh: &Path) -> Result<Take, String> {
    let entry = clips
        .get(clip_id)
        .ok_or(format!("the manifest lists no clip {clip_id}"))?;
    let field = |key: &str| text(entry, key).ok_or(format!("clip {clip_id} has no {key}"));
    let file = text(entry, "file").unwrap_or_else(|| format!("{clip_id}.bvh"));
    let name = Path::new(&file)
        .file_name()
        .ok_or(format!("clip {clip_id} names no file"))?;
    let measured = entry.get("measured").unwrap_or(&Value::Null);
    let seed = entry
        .get("seed")
        .and_then(Value::as_u64)
        .ok_or(format!("clip {clip_id} has no seed"))?;
    Ok(Take {
        clip_id: clip_id.to_owned(),
        weapon_key: text(entry, "weapon_class"),
        move_key: field("move")?,
        bvh: bvh.join(name),
        release_s: number(measured, "release_s"),
        release_hint_s: number(entry, "release_hint_s"),
        trunk_pitch_deg_mean: number(measured, "trunk_pitch_deg_mean"),
        source: MotionSource {
            model: field("model")?,
            prompt: field("prompt")?,
            seed,
            licence: field("licence")?,
        },
    })
}

fn listed_takes(manifest: &Value, bvh_folder: &Path) -> Result<Manifest, String> {
    let table = |key: &str| {
        manifest
            .get(key)
            .and_then(Value::as_object)
            .ok_or(format!("the manifest has no {key} table"))
    };
    let (clips, moves) = (table("clips")?, table("moves")?);
    let listed: BTreeSet<String> = clips.keys().cloned().collect();
    let mut usable_moves = BTreeMap::new();
    let mut skipped = Vec::new();
    for (move_id, entry) in moves {
        if entry.get("usable").and_then(Value::as_bool) == Some(false) {
            skipped.push(format!("{move_id}: the move is unusable"));
            continue;
        }
        // The takes listed, best first; a move with no list has its one chosen clip.
        let ids: Vec<String> = match entry.get("takes").and_then(Value::as_array) {
            Some(takes) => takes.iter().filter_map(|take| text(take, "id")).collect(),
            None => text(entry, "chosen").into_iter().collect(),
        };
        let mut takes = Vec::new();
        for clip_id in ids {
            let reasons: Vec<&str> = clips
                .get(&clip_id)
                .and_then(|clip| clip.get("unusable"))
                .and_then(Value::as_array)
                .map(|reasons| reasons.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            if reasons.is_empty() {
                takes.push(take(clips, &clip_id, bvh_folder)?);
            } else {
                skipped.push(format!("{clip_id}: unusable ({})", reasons.join("; ")));
            }
        }
        usable_moves.insert(move_id.clone(), takes);
    }
    Ok(Manifest {
        moves: usable_moves.into_iter().collect(),
        listed,
        skipped,
    })
}

/// The database's weapon class and move for the manifest's keys; `None` for a key the
/// database does not have.
fn filed_as(weapon_key: Option<&str>, move_key: &str) -> Option<(Option<WeaponClass>, MotionMove)> {
    let any_weapon = |weapon_move| Some((None, MotionMove::Weapon(weapon_move)));
    match (weapon_key, move_key) {
        (Some(UNARMED), "guard") => any_weapon(WeaponMove::UnarmedGuard),
        (Some(UNARMED), "parry") => any_weapon(WeaponMove::UnarmedParry),
        (Some(UNARMED), "heavy") => any_weapon(WeaponMove::UnarmedHeavy),
        // Legacy stance aliases. New stances such as pained_idle use the move key directly.
        (None, "idle_guard") => any_weapon(WeaponMove::Guard),
        (None, "idle_neutral") => Some((None, MotionMove::Idle)),
        (Some(UNARMED) | None, key) => Some((None, MotionMove::from_key(key)?)),
        (Some(weapon), key) => Some((
            Some(WeaponClass::from_key(weapon)?),
            MotionMove::from_key(key)?,
        )),
    }
}

/// Whether a clip of `motion` stays on its feet from guard to guard: a posture correction
/// suits it.
fn stays_upright(motion: MotionMove) -> bool {
    motion.plays_as().is_none_or(|rules| {
        rules.starts() == BodyRest::Guard
            && rules.ends() == BodyRest::Guard
            && rules.body() != ActionBody::OffFeet
    })
}

/// The most any bone turns from one frame of `clip` to the next, in degrees.
fn most_step_deg(clip: &StandardClip) -> f32 {
    clip.poses()
        .windows(2)
        .flat_map(|pair| {
            StandardBone::ALL
                .into_iter()
                .map(move |bone| pair[0].rotation(bone).angle_to(pair[1].rotation(bone)))
        })
        .fold(0.0, f32::max)
        .to_degrees()
}

/// How a gait cycle reads where its loop closes, measured on the looped clip.
struct SeamAudit {
    /// The most a bone turns in a frame anywhere round the loop, in degrees, and the frame.
    step_deg: f32,
    step_frame: usize,
    /// The hips' greatest change of vertical speed in a frame, in hip heights a frame
    /// squared: in the frames about the seam, and in the rest of the cycle.
    hips_seam: f32,
    hips_rest: f32,
    /// The stride's greatest change of speed in a frame, likewise; the stride is how far the
    /// left ankle is ahead of the right.
    stride_seam: f32,
    stride_rest: f32,
}

impl SeamAudit {
    /// Why the cycle is not fit to loop; `None` for one that is: no bone turns over
    /// [`MOST_STEP_DEG`] in a frame, and its seam shows as no hitch in the hips' height or in
    /// the stride ([`MOST_SEAM_HITCH_SHARE`]).
    fn unfit(&self) -> Option<String> {
        if self.step_deg > MOST_STEP_DEG {
            return Some(format!(
                "its cycle turns a bone {:.1} degrees in one frame",
                self.step_deg
            ));
        }
        let hitches = [
            ("the hips' height", self.hips_seam, self.hips_rest),
            ("the stride", self.stride_seam, self.stride_rest),
        ];
        hitches.into_iter().find_map(|(named, seam, rest)| {
            (seam > MOST_SEAM_HITCH_SHARE * rest).then(|| {
                format!("its cycle's seam jolts {named} {seam:.4} a frame, {rest:.4} elsewhere")
            })
        })
    }
}

/// The audit of `cycle`, a gait cycle in place whose last pose is its first again; its last
/// frames ([`SEAM_AUDIT_SHARE`]) and its first two count as about the seam.
fn seam_audit(cycle: &StandardClip) -> SeamAudit {
    let poses = cycle.poses();
    let length = poses.len() - 1;
    let seam_frames = (length as f32 * SEAM_AUDIT_SHARE).round() as usize;
    let at = |frame: isize| frame.rem_euclid(length as isize) as usize;
    let about_seam = |frame: usize| frame <= 2 || frame + seam_frames >= length;
    let body = BodyProportions::standard(1.0);
    let strides: Vec<f32> = poses
        .iter()
        .map(|pose| {
            let joints = body.joint_positions(pose);
            joints[StandardBone::LeftFoot.index()].z - joints[StandardBone::RightFoot.index()].z
        })
        .collect();
    let mut audit = SeamAudit {
        step_deg: 0.0,
        step_frame: 0,
        hips_seam: 0.0,
        hips_rest: 0.0,
        stride_seam: 0.0,
        stride_rest: 0.0,
    };
    for frame in 0..length {
        let (before, after) = (at(frame as isize - 1), at(frame as isize + 1));
        let step = StandardBone::ALL
            .into_iter()
            .map(|bone| {
                poses[frame]
                    .rotation(bone)
                    .angle_to(poses[after].rotation(bone))
            })
            .fold(0.0, f32::max)
            .to_degrees();
        if step > audit.step_deg {
            (audit.step_deg, audit.step_frame) = (step, frame);
        }
        let height = |frame: usize| poses[frame].hips_travel().y;
        let hips = (height(after) - 2.0 * height(frame) + height(before)).abs();
        let stride = (strides[after] - 2.0 * strides[frame] + strides[before]).abs();
        let (most_hips, most_stride) = if about_seam(frame) {
            (&mut audit.hips_seam, &mut audit.stride_seam)
        } else {
            (&mut audit.hips_rest, &mut audit.stride_rest)
        };
        *most_hips = most_hips.max(hips);
        *most_stride = most_stride.max(stride);
    }
    audit
}

/// The clip and index entry of `take` filed as `id`, take `variant` of its move, or why the
/// database leaves it out.
fn build(
    take: &Take,
    id: &str,
    variant: usize,
    convention: &Convention,
) -> Result<(MotionRecord, StandardClip), String> {
    let (weapon_class, motion) =
        filed_as(take.weapon_key.as_deref(), &take.move_key).ok_or_else(|| {
            let weapon = take.weapon_key.as_deref().unwrap_or("any weapon");
            format!("no database key for {weapon} / {}", take.move_key)
        })?;
    let text = std::fs::read_to_string(&take.bvh)
        .map_err(|error| format!("{}: {error}", take.bvh.display()))?;
    let source = RigClip::from_bvh(&text, convention).map_err(|error| error.to_string())?;
    let profile = RigProfile::new(source.rig(), convention).map_err(|error| error.to_string())?;
    let mut clip = StandardClip::import(id, &source, &profile, FRAME_S);
    let step_deg = most_step_deg(&clip);
    if step_deg > MOST_STEP_DEG {
        return Err(format!("turns a bone {step_deg:.1} degrees in one frame"));
    }
    let mut fit = MotionImportFit {
        trunk_pitch_deg: 0.0,
        cycle: None,
        loop_cut: None,
    };
    if motion.kind() == MotionKind::Locomotion {
        let cut = clip
            .cut_gait_cycle(id, &GaitCycleCut::default())
            .map_err(|error| error.to_string())?;
        if let Some(reason) = seam_audit(&cut.clip).unfit() {
            return Err(reason);
        }
        fit.cycle = Some(MotionCycleCut {
            first_frame: cut.first_frame,
            last_frame: cut.last_frame,
            heading_deg: cut.heading_rad.to_degrees(),
            turn_deg: cut.turn_rad.to_degrees(),
            pose_gap: cut.pose_gap,
        });
        clip = cut.clip;
    }
    let lean_back_deg = take
        .trunk_pitch_deg_mean
        .filter(|mean| stays_upright(motion) && *mean < 0.0)
        .map_or(0.0, |mean| (-mean).min(MOST_PITCH_DEG));
    if lean_back_deg > 0.0 {
        clip = clip.trunk_pitched(lean_back_deg.to_radians());
        fit.trunk_pitch_deg = lean_back_deg;
    }
    if motion.kind() == MotionKind::Dance {
        fit.loop_cut = loop_cut(&clip);
    }
    let spell = motion.kind() == MotionKind::Spell;
    // A spell the run asked to release at a set time leaves when a hand is thrown out
    // fastest; any other clip keeps the release the run measured.
    let release_s = match take.release_hint_s.filter(|_| spell) {
        Some(hint_s) => Some(spell_release_s(&clip, Some(hint_s))),
        None => take.release_s,
    };
    // A weapon class's own cast is made with that weapon, the focus, in hand.
    let shape = spell.then(|| {
        let mut shape = spell_shape(&clip, release_s);
        shape.needs_free_hand &= weapon_class.is_none();
        shape
    });
    let record = MotionRecord {
        id: id.to_owned(),
        file: format!("motions/{id}.clip.json"),
        weapon_class,
        motion,
        variant,
        release_s,
        fit,
        spell: shape,
        source: take.source.clone(),
    };
    Ok((record, clip))
}

/// A take as built: its index entry, its clip and the manifest's clip id.
type Built = (MotionRecord, StandardClip, String);

/// How far apart `take`'s gait cycle is where its loop closes (`MotionCycleCut::pose_gap`);
/// `None` for a take that is no gait or does not build.
fn cycle_gap(take: &Take, convention: &Convention) -> Option<f32> {
    let (record, _) = build(take, &take.clip_id, 0, convention).ok()?;
    Some(record.fit.cycle?.pose_gap)
}

/// Every take of `moves` but those `unfit`, built: the takes of a move that pass are numbered
/// in the order listed, the first its best; a walk's or run's are numbered cleanest loop
/// first (the least gap where the cycle closes), whatever order they are listed in. With
/// them, a line a move saying how many takes were kept of those listed, and the takes left
/// out and why.
fn build_all(
    moves: &[(String, Vec<Take>)],
    unfit: &BTreeSet<String>,
    convention: &Convention,
) -> (Vec<Built>, Vec<String>, Vec<String>) {
    let (mut built, mut kept, mut skipped) = (Vec::new(), Vec::new(), Vec::new());
    for (move_id, takes) in moves {
        let mut variant = 0;
        let mut listed: Vec<(&Take, Option<f32>)> = takes
            .iter()
            .filter(|take| !unfit.contains(&take.clip_id))
            .map(|take| (take, cycle_gap(take, convention)))
            .collect();
        // Stable: takes with no cycle keep the order listed.
        listed.sort_by(|(_, first), (_, second)| {
            first
                .unwrap_or(f32::INFINITY)
                .total_cmp(&second.unwrap_or(f32::INFINITY))
        });
        for (take, _) in listed {
            let id = match variant {
                0 => move_id.clone(),
                later => format!("{move_id}-v{later}"),
            };
            match build(take, &id, variant, convention) {
                Ok((record, clip)) => {
                    built.push((record, clip, take.clip_id.clone()));
                    variant += 1;
                }
                Err(reason) => skipped.push(format!("{}: {reason}", take.clip_id)),
            }
        }
        kept.push(format!("{move_id} {variant}/{}", takes.len()));
    }
    built.sort_by(|(first, ..), (second, ..)| first.id.cmp(&second.id));
    (built, kept, skipped)
}

/// The takes of `built` that turn a bone over [`MOST_STEP_DEG`] in a frame in a form the
/// database fits them to (or round the seam of a loop), each with why.
fn unfit_takes(built: &[Built]) -> Result<Vec<(String, String)>, String> {
    let index = MotionIndex {
        clips: built.iter().map(|(record, ..)| record.clone()).collect(),
    };
    let database = MotionDatabase::load(index.to_json().as_bytes(), |file| {
        let (_, clip, _) = built.iter().find(|(record, ..)| record.file == file)?;
        Some(clip.to_json().into_bytes())
    })
    .map_err(|error| error.to_string())?;
    let forms = [
        (MotionFit::WholeBody, "whole body"),
        (MotionFit::Overlay, "overlay"),
        (MotionFit::Loop, "loop"),
    ];
    let mut failing = Vec::new();
    for (entry, (.., clip_id)) in database.entries().iter().zip(built) {
        for (fit, named) in forms {
            let clip = entry.clip(fit);
            // A take with no such form answers with its whole body: checked already.
            if fit != MotionFit::WholeBody
                && std::sync::Arc::ptr_eq(clip, entry.clip(MotionFit::WholeBody))
            {
                continue;
            }
            let mut step_deg = most_step_deg(clip);
            if let (MotionFit::Loop, [first, .., last]) = (fit, clip.poses()) {
                let seam = StandardBone::ALL
                    .into_iter()
                    .map(|bone| last.rotation(bone).angle_to(first.rotation(bone)))
                    .fold(0.0, f32::max);
                step_deg = step_deg.max(seam.to_degrees());
            }
            if step_deg > MOST_STEP_DEG {
                failing.push((
                    clip_id.clone(),
                    format!(
                        "as fitted, its {named} form turns a bone {step_deg:.1} degrees in one \
                         frame"
                    ),
                ));
                break;
            }
        }
    }
    Ok(failing)
}

/// Writes `bytes` to `path` unless the file already holds them.
fn write_if_changed(path: &Path, bytes: &[u8]) -> Result<bool, String> {
    if std::fs::read(path).is_ok_and(|held| held == bytes) {
        return Ok(false);
    }
    std::fs::write(path, bytes).map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(true)
}

fn run(arguments: &[String]) -> Result<String, String> {
    let [manifest, bvh_folder, skeletons, convention, models] = arguments else {
        return Err(USAGE.to_owned());
    };
    let read = |path: &str| std::fs::read(path).map_err(|error| format!("{path}: {error}"));
    let manifest: Value =
        serde_json::from_slice(&read(manifest)?).map_err(|error| format!("{manifest}: {error}"))?;
    let conventions =
        Conventions::from_json(&read(skeletons)?).map_err(|error| error.to_string())?;
    let convention = conventions
        .get(convention)
        .map_err(|error| error.to_string())?;
    let bvh_folder = Path::new(bvh_folder);
    let Manifest {
        moves,
        listed,
        mut skipped,
    } = listed_takes(&manifest, bvh_folder)?;

    // A BVH the manifest does not list has no metadata to file it by.
    let mut unlisted: Vec<String> = std::fs::read_dir(bvh_folder)
        .map_err(|error| format!("{}: {error}", bvh_folder.display()))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "bvh"))
        .filter_map(|path| Some(path.file_stem()?.to_str()?.to_owned()))
        .filter(|stem| !listed.contains(stem))
        .collect();
    unlisted.sort();

    // A take that passes on its own may still fail as the database fits it (kept facing
    // ahead, eased onto its guard, looped): the build is run again without it until every
    // take left passes as it will be played.
    let mut unfit = BTreeSet::new();
    let (built, kept) = loop {
        let (built, kept, left_out) = build_all(&moves, &unfit, convention);
        let failing = unfit_takes(&built)?;
        if failing.is_empty() {
            skipped.extend(left_out);
            break (built, kept);
        }
        for (clip_id, reason) in failing {
            skipped.push(format!("{clip_id}: {reason}"));
            unfit.insert(clip_id);
        }
    };
    let mut built: Vec<(MotionRecord, StandardClip)> = built
        .into_iter()
        .map(|(record, clip, _)| (record, clip))
        .collect();

    equipment::add(&mut built)?;
    let models = Path::new(models);
    let folder = models.join("motions");
    std::fs::create_dir_all(&folder).map_err(|error| format!("{}: {error}", folder.display()))?;
    let mut written = 0;
    for (record, clip) in &built {
        written += usize::from(write_if_changed(
            &models.join(&record.file),
            clip.to_json().as_bytes(),
        )?);
    }
    let index = MotionIndex {
        clips: built.iter().map(|(record, _)| record.clone()).collect(),
    };
    let index_path = models.join("motions.json");
    written += usize::from(write_if_changed(&index_path, index.to_json().as_bytes())?);

    // A clip file the index no longer lists is this tool's own stale output.
    let indexed: BTreeSet<PathBuf> = built
        .iter()
        .map(|(record, _)| models.join(&record.file))
        .collect();
    let mut removed = Vec::new();
    for entry in std::fs::read_dir(&folder)
        .map_err(|error| format!("{}: {error}", folder.display()))?
        .filter_map(Result::ok)
    {
        let path = entry.path();
        let is_clip = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.ends_with(".clip.json"));
        if is_clip && !indexed.contains(&path) {
            std::fs::remove_file(&path).map_err(|error| format!("{}: {error}", path.display()))?;
            removed.push(path.display().to_string());
        }
    }
    removed.sort();

    let mut counts: BTreeMap<(String, String), usize> = BTreeMap::new();
    for (record, _) in &built {
        let weapon = record.weapon_class.map_or("any weapon", WeaponClass::key);
        let key = (weapon.to_owned(), record.kind().key().to_owned());
        *counts.entry(key).or_default() += 1;
    }
    let mut report = format!(
        "{} clips in {} ({written} files written, {} removed)\n",
        built.len(),
        index_path.display(),
        removed.len()
    );
    for ((weapon, kind), count) in &counts {
        report.push_str(&format!("  {weapon} / {kind}: {count}\n"));
    }
    for (record, clip) in &built {
        if let Some(cycle) = record.fit.cycle {
            let audit = seam_audit(clip);
            report.push_str(&format!(
                "  cycle {}: frames {}..{}, {:.3} s, {:.3} hip heights/s, gap {:.3}; most \
                 step {:.1} deg at frame {}; hips jolt {:.4} about the seam, {:.4} elsewhere; \
                 stride jolt {:.4} about the seam, {:.4} elsewhere\n",
                record.id,
                cycle.first_frame,
                cycle.last_frame,
                clip.duration_s(),
                clip.planted_speed_hip_heights_per_s().unwrap_or(0.0),
                cycle.pose_gap,
                audit.step_deg,
                audit.step_frame,
                audit.hips_seam,
                audit.hips_rest,
                audit.stride_seam,
                audit.stride_rest,
            ));
        }
    }
    report.push_str(&format!(
        "takes kept of those listed, by move ({} moves):\n",
        kept.len()
    ));
    for line in &kept {
        report.push_str(&format!("  {line}\n"));
    }
    for (record, _) in &built {
        if let Some(shape) = record.spell {
            report.push_str(&format!(
                "  spell {}: {} hands, {}, {}, release {}, {}\n",
                record.id,
                shape.hands.key(),
                shape.direction.key(),
                shape.effort.key(),
                record
                    .release_s
                    .map_or("none".to_owned(), |release_s| format!("{release_s:.3} s")),
                if shape.needs_free_hand {
                    "needs a free hand"
                } else {
                    "works with a wand or staff in hand"
                }
            ));
        }
        if let Some(cut) = record.fit.loop_cut {
            report.push_str(&format!(
                "  loop {}: frames {}..{}, gap {:.3}\n",
                record.id, cut.first_frame, cut.last_frame, cut.pose_gap
            ));
        }
    }
    report.push_str(&format!("skipped {}:\n", skipped.len()));
    for line in &skipped {
        report.push_str(&format!("  {line}\n"));
    }
    report.push_str(&format!(
        "not in the manifest {}: {}\n",
        unlisted.len(),
        unlisted.join(", ")
    ));
    for path in &removed {
        report.push_str(&format!("removed {path}\n"));
    }
    Ok(report)
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let result = match arguments.as_slice() {
        [flag, models] if flag == "--equipment" => equipment::refresh(Path::new(models)),
        _ => run(&arguments),
    };
    match result {
        Ok(report) => {
            print!("{report}");
            ExitCode::SUCCESS
        }
        Err(problem) => {
            eprintln!("{problem}");
            ExitCode::FAILURE
        }
    }
}
