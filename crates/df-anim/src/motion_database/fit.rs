use std::sync::Arc;

use df_rig::{
    ArmSide, Quat, RigError, StandardBone, StandardClip, StandardPose, Vec3, WeaponClass,
};

use super::index::{MotionLoopCut, MotionRecord};
use super::measure::{heading_rad, turning};
use super::moves::{DefenceKind, Evasion, MotionKind, MotionMove, WeaponMove};
use super::stance;
use super::types::{ClassForms, MotionEntry};
use crate::body::BodyProportions;
use crate::combat::{BodyRest, CombatMove};
use crate::error::MotionDatabaseCause;
use crate::rotation::smoothstep;
use crate::state_machine::ActionBody;
use crate::synth::{GaitCycle, mirror};

/// How far a spell's hips must turn from the way they first face, counted through whole
/// turns, for the turn to be the point of it (a spin, a warding turn), in radians (150
/// degrees): its turning is then left as it is.
const SPIN_TURN_RAD: f32 = 150.0 * std::f32::consts::PI / 180.0;
/// The most an overlay form twists the trunk for the hips' turning, in radians (70 degrees).
const OVERLAY_MOST_TWIST_RAD: f32 = 70.0 * std::f32::consts::PI / 180.0;
/// The most a move on its feet turns the hips from straight ahead, in radians (25 degrees):
/// a blow is delivered at what the figure faces, whichever way its source turned.
const FACING_MOST_TURN_RAD: f32 = 25.0 * std::f32::consts::PI / 180.0;
/// The most an attack is turned as a whole to land its blow straight ahead, in radians (45
/// degrees), the furthest from straight ahead that may leave its hips at the release (25
/// degrees), and the least its weapon hand must reach from where the figure starts for it to
/// be aimed at all, in hip heights.
const AIM_MOST_TURN_RAD: f32 = 45.0 * std::f32::consts::PI / 180.0;
const AIM_MOST_FACING_RAD: f32 = 25.0 * std::f32::consts::PI / 180.0;
const LEAST_AIM_REACH: f32 = 0.1;
/// The share of a defence's greatest evasion ([`Evasion::measure`]) at which it has peaked:
/// the body (or the parrying hand) is then where the blow is not.
const EVASION_PEAK_SHARE: f32 = 0.9;
/// The least a defence must evade, in hip heights, to have an evasion peak at all.
const LEAST_EVASION: f32 = 0.02;
/// The least a defence that takes the body away ([`Evasion::Away`], a roll) must carry it, in
/// hip heights: a body that stays where it stood has not left the blow's way, and when such
/// a clip is furthest off is no moment to time a blow by.
const LEAST_EVASION_AWAY: f32 = 0.5;

/// The first of `records` that answers `motion` for `weapon` with its best take: the weapon
/// class's own clip of the move, then its own clip of the weapon move standing for a catalog
/// move, then the same two for any weapon. The one place fallbacks are decided.
pub(super) fn place<'a>(
    records: impl Iterator<Item = &'a MotionRecord> + Clone,
    weapon: Option<WeaponClass>,
    motion: MotionMove,
) -> Option<usize> {
    let stand_in = match motion {
        MotionMove::Combat(combat_move) => {
            WeaponMove::standing_for(combat_move).map(MotionMove::Weapon)
        }
        _ => None,
    };
    let held = |class: Option<WeaponClass>| {
        [Some(motion), stand_in]
            .into_iter()
            .flatten()
            .find_map(|motion| {
                records.clone().position(|record| {
                    record.weapon_class == class && record.motion == motion && record.variant == 0
                })
            })
    };
    weapon
        .and_then(|class| held(Some(class)))
        .or_else(|| held(None))
}

/// The move whose first pose is how a body rests in `rest`.
pub(super) fn rest_motion(rest: BodyRest) -> MotionMove {
    match rest {
        BodyRest::Guard => MotionMove::Weapon(WeaponMove::Guard),
        BodyRest::FaceDown => MotionMove::Combat(CombatMove::ProneHold),
        BodyRest::FaceUp => MotionMove::Combat(CombatMove::SupineHold),
    }
}

/// Whether `motion` is one a body rests in ([`rest_motion`]).
pub(super) fn is_rest(motion: MotionMove) -> bool {
    [BodyRest::Guard, BodyRest::FaceDown, BodyRest::FaceUp]
        .into_iter()
        .any(|rest| rest_motion(rest) == motion)
}

/// `clip` with its last frames eased onto its first pose: a loop.
fn closed(clip: &StandardClip) -> StandardClip {
    clip.eased_to(None, clip.poses().first())
}

/// `clip` with each pose changed by `change`: the same id, frame time and planted speed.
fn remade(
    clip: &StandardClip,
    change: impl FnMut(&StandardPose) -> StandardPose,
) -> Result<StandardClip, RigError> {
    StandardClip::from_poses(
        clip.id(),
        clip.frame_s(),
        clip.poses().iter().map(change).collect(),
        clip.planted_speed_hip_heights_per_s(),
    )
}

/// Whether `record`'s clip is played with a shield on the arm: a clip of the shield class, or
/// a shield move for any weapon.
fn carries_shield(record: &MotionRecord) -> bool {
    record.weapon_class == Some(WeaponClass::Shield)
        || matches!(
            record.motion.plays_as(),
            Some(CombatMove::ShieldBlock | CombatMove::ShieldBash)
        )
}

/// The arm `clip` blocks with: the one whose hand is, over the clip, carried higher over the
/// hips and further ahead of them (the way the hips face).
pub(crate) fn blocking_arm(clip: &StandardClip) -> ArmSide {
    // Hip heights: a body one unit tall at the hips.
    let body = BodyProportions::standard(1.0);
    let mut carried = [0.0_f32; 2];
    for pose in clip.poses() {
        let joints = body.joint_positions(pose);
        let hips = joints[StandardBone::Hips.index()];
        let front = pose
            .rotation(StandardBone::Hips)
            .rotate(Vec3::new(0.0, 0.0, 1.0));
        let ahead = Vec3::new(front.x, 0.0, front.z)
            .normalized()
            .unwrap_or(Vec3::new(0.0, 0.0, 1.0));
        for (side, hand) in [StandardBone::LeftHand, StandardBone::RightHand]
            .into_iter()
            .enumerate()
        {
            let reach = joints[hand.index()] - hips;
            carried[side] += reach.y + reach.dot(ahead);
        }
    }
    if carried[1] > carried[0] {
        ArmSide::Right
    } else {
        ArmSide::Left
    }
}

/// `clip` aimed: its weapon hand (the right: clips are right-handed) at `release_s` is put
/// straight ahead of where the figure started, so the blow lands on the line the figure
/// faced, whichever way its source drifted as it struck. The figure is turned about the
/// vertical through where it starts, by no more than [`AIM_MOST_TURN_RAD`] and in no frame
/// further than leaves its hips within [`AIM_MOST_FACING_RAD`] of straight ahead; what the
/// hand is then still aside, the hips are carried across the ground. Both are eased in up
/// to the release and out after it, so the clip starts and ends as it did.
fn aimed(clip: &StandardClip, release_s: f32) -> Result<StandardClip, RigError> {
    // Hip heights: a body one unit tall at the hips.
    let body = BodyProportions::standard(1.0);
    let start = clip
        .poses()
        .first()
        .map_or(Vec3::ZERO, StandardPose::hips_travel);
    let mark = Vec3::new(start.x, 0.0, start.z);
    let delivered = clip.sample(release_s, false);
    let hand = body.joint_positions(&delivered)[StandardBone::RightHand.index()];
    let reach = Vec3::new(hand.x - mark.x, 0.0, hand.z - mark.z);
    if reach.length() < LEAST_AIM_REACH {
        return Ok(clip.clone());
    }
    // A turn about +Y by an angle takes straight ahead (+Z) toward the figure's left (+X).
    // Whatever turn is wanted, a pose is turned no further than leaves its hips within the
    // limit, and one already past it is only ever turned back.
    let wanted_rad = (-reach.x.atan2(reach.z)).clamp(-AIM_MOST_TURN_RAD, AIM_MOST_TURN_RAD);
    let turned = |pose: &StandardPose, carried: f32| {
        let side = pose
            .rotation(StandardBone::Hips)
            .rotate(Vec3::new(1.0, 0.0, 0.0));
        let faces_rad = (-side.z).atan2(side.x);
        let turn_rad = (wanted_rad * carried).clamp(
            (-AIM_MOST_FACING_RAD - faces_rad).min(0.0),
            (AIM_MOST_FACING_RAD - faces_rad).max(0.0),
        );
        Quat::from_axis_angle(Vec3::UP, turn_rad)
    };
    let aside = turned(&delivered, 1.0).rotate(reach).x;
    let length_s = clip.duration_s();
    let frame_s = clip.frame_s();
    let mut frame = 0_usize;
    remade(clip, |pose| {
        let time_s = frame as f32 * frame_s;
        frame += 1;
        let carried = if time_s <= release_s {
            smoothstep(time_s / release_s.max(1e-3))
        } else {
            smoothstep((length_s - time_s) / (length_s - release_s).max(1e-3))
        };
        let turn = turned(pose, carried);
        let mut aimed = pose.clone();
        aimed.turn(StandardBone::Hips, turn);
        let at = pose.hips_travel();
        let moved = turn.rotate(Vec3::new(at.x - mark.x, 0.0, at.z - mark.z));
        aimed.set_hips_travel(Vec3::new(
            mark.x + moved.x - aside * carried,
            at.y,
            mark.z + moved.z,
        ));
        aimed
    })
}

/// `clip` ending where and facing as it starts, free between: what its hips end away from
/// where they start, and what they end turned over a whole number of turns, is taken out
/// evenly along the clip (a dance stays within its own footprint, a spin stays a spin).
fn settled(clip: &StandardClip) -> Result<StandardClip, RigError> {
    let poses = clip.poses();
    let (Some(first), Some(last)) = (poses.first(), poses.last()) else {
        return Ok(clip.clone());
    };
    let drift = last.hips_travel() - first.hips_travel();
    let over = (turning(clip).1 + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU)
        - std::f32::consts::PI;
    let last_frame = poses.len().saturating_sub(1).max(1) as f32;
    let mut frame = 0_usize;
    remade(clip, |pose| {
        let share = smoothstep(frame as f32 / last_frame);
        frame += 1;
        let mut settled = pose.clone();
        settled.turn(
            StandardBone::Hips,
            Quat::from_axis_angle(Vec3::UP, -over * share),
        );
        let at = pose.hips_travel();
        settled.set_hips_travel(Vec3::new(
            at.x - drift.x * share,
            at.y,
            at.z - drift.z * share,
        ));
        settled
    })
}

/// The stretch `cut` of `clip` as a loop where the figure stands: begun where the clip
/// starts, what the hips travel and turn from its first frame to its last taken out at a
/// steady rate, and its last frames eased onto its first pose.
fn looped(clip: &StandardClip, cut: MotionLoopCut) -> Result<StandardClip, RigError> {
    let stretch = &clip.poses()[cut.first_frame..=cut.last_frame];
    let stands = clip.poses()[0].hips_travel();
    let (first, last) = (&stretch[0], &stretch[stretch.len() - 1]);
    let (from, drift) = (
        first.hips_travel(),
        last.hips_travel() - first.hips_travel(),
    );
    let over = (heading_rad(last) - heading_rad(first) + std::f32::consts::PI)
        .rem_euclid(std::f32::consts::TAU)
        - std::f32::consts::PI;
    let last_frame = (stretch.len() - 1).max(1) as f32;
    let poses = stretch
        .iter()
        .enumerate()
        .map(|(frame, pose)| {
            let share = frame as f32 / last_frame;
            let mut kept = pose.clone();
            kept.turn(
                StandardBone::Hips,
                Quat::from_axis_angle(Vec3::UP, -over * share),
            );
            let at = pose.hips_travel();
            kept.set_hips_travel(Vec3::new(
                stands.x + at.x - from.x - drift.x * share,
                at.y,
                stands.z + at.z - from.z - drift.z * share,
            ));
            kept
        })
        .collect();
    StandardClip::from_poses(clip.id(), clip.frame_s(), poses, None).map(|clip| closed(&clip))
}

/// `clip` with what its hips travel forward of where they start taken out: a dodge that gives
/// no ground toward the attacker it faces.
fn held_back(clip: &StandardClip) -> Result<StandardClip, RigError> {
    let start_z = clip
        .poses()
        .first()
        .map_or(0.0, |pose| pose.hips_travel().z);
    remade(clip, |pose| {
        let at = pose.hips_travel();
        let mut held = pose.clone();
        held.set_hips_travel(Vec3::new(at.x, at.y, at.z.min(start_z)));
        held
    })
}

/// Where the hips are when furthest from where `clip` starts, in hip heights.
pub(super) fn travel(clip: &StandardClip) -> Vec3 {
    let Some(start) = clip.poses().first().map(StandardPose::hips_travel) else {
        return Vec3::ZERO;
    };
    clip.poses()
        .iter()
        .map(|pose| pose.hips_travel() - start)
        .max_by(|a, b| a.length().total_cmp(&b.length()))
        .unwrap_or(Vec3::ZERO)
}

/// When a defence that evades by `evasion` has peaked in `clip`: the first frame at which it
/// has evaded ([`Evasion::measure`]) within a tenth of the most it ever does. `None` for a clip
/// that hardly evades so.
fn evasion_peak_s(clip: &StandardClip, evasion: Evasion) -> Option<f32> {
    // Hip heights: a body one unit tall at the hips.
    let body = BodyProportions::standard(1.0);
    let start = clip.poses().first()?;
    let evaded: Vec<f32> = clip
        .poses()
        .iter()
        .map(|pose| evasion.measure(&body, start, pose))
        .collect();
    let most = evaded.iter().copied().fold(0.0, f32::max);
    let least = match evasion {
        Evasion::Away => LEAST_EVASION_AWAY,
        Evasion::Under | Evasion::Aside | Evasion::Back | Evasion::Block => LEAST_EVASION,
    };
    if most < least {
        return None;
    }
    let peak = evaded
        .iter()
        .position(|evaded| *evaded >= EVASION_PEAK_SHARE * most)?;
    Some(peak as f32 * clip.frame_s())
}

/// `record`'s clip file `bytes` read and made ready to fit: no hinge folded the wrong way,
/// a shield on the left arm, a guard's arms posed by rule, a gait's cycle sampled. Every
/// cause it is refused for.
pub(super) fn read(
    record: &MotionRecord,
    bytes: &[u8],
) -> Result<(StandardClip, Option<Arc<GaitCycle>>), Vec<MotionDatabaseCause>> {
    let id = || record.id.clone();
    let invalid = |source| vec![MotionDatabaseCause::InvalidClip { id: id(), source }];
    // A generated motion may fold a knee or an elbow the wrong way: no clip the database
    // hands out does.
    let clip = StandardClip::from_json(bytes)
        .map_err(invalid)?
        .within_hinges();
    // A shield is carried on the left arm, whichever arm the source blocked with.
    let clip = if carries_shield(record) && blocking_arm(&clip) == ArmSide::Right {
        remade(&clip, mirror).map_err(invalid)?
    } else {
        clip
    };
    // A guard's arms are posed by the rule of its weapon class, whatever the source did
    // with them.
    let clip = if record.motion == rest_motion(BodyRest::Guard) {
        stance::stance_clip(&clip, record.weapon_class).map_err(invalid)?
    } else {
        clip
    };
    let mut causes = Vec::new();
    let mut cycle = None;
    if record.kind() == MotionKind::Locomotion {
        // Phases, shares and speeds in hip heights are the same for a body of any size, so
        // one cycle serves every figure.
        match GaitCycle::of_clip(&clip, 1.0) {
            None => causes.push(MotionDatabaseCause::NoPlantedSpeed { id: id() }),
            Some(sampled) if sampled.left_landing_share().is_none() => {
                causes.push(MotionDatabaseCause::NoStep { id: id() });
            }
            Some(sampled) => cycle = Some(Arc::new(sampled)),
        }
    }
    let inside =
        |release_s: f32| release_s.is_finite() && (0.0..=clip.duration_s()).contains(&release_s);
    if record.release_s.is_some_and(|release_s| !inside(release_s)) {
        causes.push(MotionDatabaseCause::InvalidRelease { id: id() });
    }
    let loops = |cut: MotionLoopCut| {
        cut.first_frame < cut.last_frame && cut.last_frame < clip.poses().len()
    };
    if record.fit.loop_cut.is_some_and(|cut| !loops(cut)) {
        causes.push(MotionDatabaseCause::InvalidLoop { id: id() });
    }
    if causes.is_empty() {
        Ok((clip, cycle))
    } else {
        Err(causes)
    }
}

/// `record`'s `clip` (as [`read`] gives it) in its whole-body form and, where the move has
/// one, its overlay form (see the module), its ends eased onto the poses `rest_pose` gives
/// for where it starts and ends.
pub(super) fn stance_forms<'a>(
    record: &MotionRecord,
    clip: &StandardClip,
    rest_pose: impl Fn(BodyRest) -> Option<&'a StandardPose>,
) -> Result<(StandardClip, Option<StandardClip>), RigError> {
    Ok(match record.motion.plays_as() {
        None if record.kind() == MotionKind::Locomotion => (clip.clone(), None),
        None => (closed(clip), None),
        Some(rules) => {
            let eased = |clip: &StandardClip| {
                if rules.loops() {
                    return closed(clip);
                }
                clip.eased_to(rest_pose(rules.starts()), rest_pose(rules.ends()))
            };
            let overlay = (rules.body() == ActionBody::UpperBodyWhenMoving)
                .then(|| eased(&clip.overlay_fitted(OVERLAY_MOST_TWIST_RAD)));
            let on_feet = !rules.loops()
                && rules.starts() == BodyRest::Guard
                && rules.ends() == BodyRest::Guard;
            let dodges = record.motion.defence_kind() == Some(DefenceKind::Dodge)
                && rules.body() != ActionBody::OffFeet;
            // An emote's turning is its own, and so is a spun spell's: they end as they
            // began and are free between.
            let emote = matches!(record.kind(), MotionKind::Dance | MotionKind::Taunt);
            let spins = record.kind() == MotionKind::Spell && turning(clip).0 >= SPIN_TURN_RAD;
            let whole_body = if on_feet && (emote || spins) {
                eased(&settled(clip)?)
            } else if on_feet {
                let faced = clip.facing_held(FACING_MOST_TURN_RAD, 0.0);
                let blow_s = record
                    .release_s
                    .filter(|_| record.kind() == MotionKind::Attack);
                if dodges {
                    eased(&held_back(&faced)?)
                } else if let Some(release_s) = blow_s {
                    aimed(&eased(&faced), release_s)?
                } else {
                    eased(&faced)
                }
            } else {
                eased(clip)
            };
            (whole_body, overlay)
        }
    })
}

/// Whether `record` is a move for any weapon that each weapon class plays from and back to
/// its own guard: a one-shot move that starts or ends on its feet.
pub(super) fn eases_by_class(record: &MotionRecord) -> bool {
    record.weapon_class.is_none()
        && record.motion.plays_as().is_some_and(|rules| {
            !rules.loops() && (rules.starts() == BodyRest::Guard || rules.ends() == BodyRest::Guard)
        })
}

/// `record`'s entry: `clip` (as [`read`] gives it) in each of its fitted forms (see the
/// module), its ends eased onto the poses `rest_pose` gives for where it starts and ends.
pub(super) fn fitted<'a>(
    record: &MotionRecord,
    clip: &StandardClip,
    cycle: Option<Arc<GaitCycle>>,
    rest_pose: impl Fn(BodyRest) -> Option<&'a StandardPose>,
) -> Result<MotionEntry, MotionDatabaseCause> {
    let unfit = |source| MotionDatabaseCause::InvalidClip {
        id: record.id.clone(),
        source,
    };
    let (whole_body, overlay) = stance_forms(record, clip, rest_pose).map_err(unfit)?;
    let looped = record
        .fit
        .loop_cut
        .map(|cut| looped(clip, cut))
        .transpose()
        .map_err(unfit)?;
    let evasion_peak_s = record.motion.evasion().and_then(|evasion| {
        record
            .release_s
            .or_else(|| evasion_peak_s(&whole_body, evasion))
    });
    Ok(MotionEntry {
        record: record.clone(),
        travel: travel(&whole_body),
        evasion_peak_s,
        shield_arm: carries_shield(record).then_some(ArmSide::Left),
        whole_body: Arc::new(whole_body),
        overlay: overlay.map(Arc::new),
        by_class: eases_by_class(record).then(|| ClassForms {
            source: Arc::new(clip.clone()),
            fitted: Default::default(),
        }),
        looped: looped.map(Arc::new),
        cycle,
    })
}
