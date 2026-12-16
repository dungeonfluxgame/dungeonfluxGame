use df_anim::{
    ActOutcome, ActionBody, AnimError, BodyProportions, BodyRest, CombatCatalog, CombatGroup,
    CombatMove, FootPlacementConfig, FootPlacementEngine, FootPlacementFrame, GaitMove, Handedness,
    MotionAction, MotionDatabase, MotionFit, MotionMachine, MotionMachineConfig, MotionMove,
    RagdollRecovery, RagdollSolver, TravelState, WeaponMove,
};
use df_rig::{
    Mat4, Quat, Rig, RigProfile, StandardBone, StandardClip, StandardPose, Transform, Vec3,
    WeaponClass,
};
use serde_json::{Value, json};

use crate::cli::load_database;
use crate::export::{PreviewMeta, PreviewTracks, build_preview_output, export_frames};
use crate::ragdoll::start_machine_ragdoll;
use crate::spec::{
    BodySpec, MachineSpec, PreviewRequest, PushSpec, ShowcaseSpec, TravelSpec, handedness_of,
    parse_clip_value, resolve_walk,
};

/// How long a showcase waits in the guard between two moves, in seconds.
const SHOWCASE_PAUSE_S: f32 = 0.6;
/// How long a showcase holds a looping state, and lets a ragdoll lie, in seconds.
const SHOWCASE_STATE_S: f32 = 2.5;
const SHOWCASE_RAGDOLL_S: f32 = 5.0;
/// How high a body's joints (its feet aside) are kept over the floor when no rig places
/// it, as a share of its hip height: half a body's thickness.
const BODY_HALF_THICKNESS_SHARE: f32 = 0.08;

/// One thing asked of the machine at a time, with what the track says of it.
#[derive(Default)]
pub(crate) struct MachineStep {
    pub t_s: f32,
    pub travel: Option<TravelSpec>,
    pub run_share: Option<f32>,
    pub act: Option<MotionAction>,
    /// A database move, played in the form the machine's travel asks for (or looped),
    /// which take of it, and how fast (0: as it was made).
    pub motion: Option<MotionMove>,
    pub variant: u64,
    pub looped: bool,
    pub rate: f32,
    pub group: Option<CombatGroup>,
    pub release_hold: bool,
    pub ragdoll: Option<PushSpec>,
    pub recover: bool,
    /// Walk this many metres ahead (back, when negative) and stand: a duel's step in
    /// and out.
    pub step_m: Option<f32>,
}

/// A figure that plays from a motion database: what `MotionDatabase::machine` is asked.
#[derive(Clone, Copy)]
pub(crate) struct DatabaseFigure<'a> {
    pub database: &'a MotionDatabase,
    pub weapon: Option<WeaponClass>,
    pub handedness: Handedness,
}

/// What a machine render is given beside its request's spec.
#[derive(Default)]
pub(crate) struct MachineRun<'a> {
    /// The database figure the machine is built for and plays from.
    pub played: Option<DatabaseFigure<'a>>,
    /// Steps to play before the spec's script.
    pub planned: Vec<MachineStep>,
    /// A duel's figure: posed in the world even with no rig to place its feet (its
    /// lowest joint then kept on the floor), and ending on the pose and place it starts
    /// from, so the track loops.
    pub duel: bool,
}

/// Where the figure stands and faces: walking moves it, a ragdoll's recovery moves and
/// turns it.
#[derive(Clone, Copy)]
struct FigureFrame {
    /// Its origin on the ground, in metres.
    origin: Vec3,
    heading_rad: f32,
}

impl FigureFrame {
    fn turn(&self) -> Quat {
        Quat::from_axis_angle(Vec3::UP, self.heading_rad)
    }

    /// `pose` (in the figure's frame) as seen from the world's: the output's frame.
    fn world_pose(&self, pose: &StandardPose, hip_height_m: f32) -> StandardPose {
        let turn = self.turn();
        let mut out = pose.clone();
        out.set_rotation(
            StandardBone::Hips,
            (turn * pose.rotation(StandardBone::Hips)).normalized(),
        );
        out.set_hips_travel(
            turn.rotate(Vec3::UP + pose.hips_travel()) + self.origin * (1.0 / hip_height_m)
                - Vec3::UP,
        );
        out
    }

    fn placed(&self, scale: f32) -> Mat4 {
        Transform {
            translation: self.origin,
            rotation: self.turn(),
            scale: Vec3::splat(scale),
        }
        .matrix()
    }
}

/// The speed a figure stepping `left_m` further (back, when negative) asks of its
/// machine, which is at `speed_m_s` and takes `blend_s` to reach its walk's `walk_m_s`:
/// the walk's, until the stride that stops it there.
fn stepping_speed_m_s(
    left_m: f32,
    speed_m_s: f32,
    walk_m_s: f32,
    blend_s: f32,
    frame_s: f32,
) -> f32 {
    let stops_in_m = speed_m_s * speed_m_s * blend_s / (2.0 * walk_m_s.max(1e-3));
    if left_m.abs() <= stops_in_m + speed_m_s.abs() * frame_s {
        0.0
    } else {
        walk_m_s.copysign(left_m)
    }
}

/// How long a figure takes to step `step_m` and stand, in seconds, and how far it then
/// is: what [`stepping_speed_m_s`] makes of a machine that follows the speed asked as
/// df-anim's does (its walk's speed in `blend_s`).
pub(crate) fn step_taken(step_m: f32, walk_m_s: f32, blend_s: f32, frame_s: f32) -> (f32, f32) {
    let most = walk_m_s * frame_s / blend_s.max(1e-3);
    let (mut speed_m_s, mut gone_m, mut frames) = (0.0_f32, 0.0_f32, 0_usize);
    loop {
        let asked = stepping_speed_m_s(step_m - gone_m, speed_m_s, walk_m_s, blend_s, frame_s);
        speed_m_s += (asked - speed_m_s).clamp(-most, most);
        gone_m += speed_m_s * frame_s;
        frames += 1;
        if (asked == 0.0 && speed_m_s == 0.0) || frames >= 100_000 {
            return (frames as f32 * frame_s, gone_m);
        }
    }
}

/// The steps that play `showcase`'s moves and then `listed` in turn from `start_s`, and
/// when they end.
fn showcase_steps(
    catalog: &CombatCatalog,
    showcase: Option<ShowcaseSpec>,
    listed: &[CombatMove],
    start_s: f32,
) -> (Vec<MachineStep>, f32) {
    let group = match showcase {
        Some(ShowcaseSpec::Attack) => Some(CombatGroup::Attack),
        Some(ShowcaseSpec::Spell) => Some(CombatGroup::Spell),
        Some(ShowcaseSpec::Defense) => Some(CombatGroup::Defense),
        Some(ShowcaseSpec::Reaction) => Some(CombatGroup::Reaction),
        Some(ShowcaseSpec::Down) => Some(CombatGroup::Down),
        Some(ShowcaseSpec::Utility) => Some(CombatGroup::Utility),
        Some(ShowcaseSpec::Ragdoll | ShowcaseSpec::All) | None => None,
    };
    let shown = CombatMove::ALL
        .into_iter()
        .filter(|combat_move| match showcase {
            Some(ShowcaseSpec::All) => true,
            Some(ShowcaseSpec::Ragdoll) | None => false,
            Some(_) => Some(combat_move.group()) == group,
        })
        .chain(listed.iter().copied());
    let mut steps = Vec::new();
    let (mut t_s, mut rest) = (start_s, BodyRest::Guard);
    let ask = |steps: &mut Vec<MachineStep>, t_s: &mut f32, combat_move: CombatMove| {
        let action = catalog.action(combat_move).clone();
        let lasts_s = if combat_move.loops() {
            SHOWCASE_STATE_S
        } else {
            action.clip.duration_s() / action.rate
        };
        steps.push(MachineStep {
            t_s: *t_s,
            act: Some(action),
            group: Some(combat_move.group()),
            ..MachineStep::default()
        });
        *t_s += lasts_s;
    };
    // Brings the body to `wanted`: up from the ground, or down to it.
    let bring = |steps: &mut Vec<MachineStep>, t_s: &mut f32, rest: &mut BodyRest, wanted| {
        if *rest == wanted {
            return;
        }
        match *rest {
            BodyRest::Guard => {}
            BodyRest::FaceDown => ask(steps, t_s, CombatMove::GetUpFromFront),
            BodyRest::FaceUp => ask(steps, t_s, CombatMove::GetUpFromBack),
        }
        if *rest != BodyRest::Guard {
            *t_s += SHOWCASE_PAUSE_S;
        }
        match wanted {
            BodyRest::Guard => {}
            BodyRest::FaceDown => ask(steps, t_s, CombatMove::DeathCollapse),
            BodyRest::FaceUp => ask(steps, t_s, CombatMove::Knockdown),
        }
        if wanted != BodyRest::Guard {
            *t_s += SHOWCASE_PAUSE_S;
        }
        *rest = wanted;
    };
    for combat_move in shown {
        bring(&mut steps, &mut t_s, &mut rest, combat_move.starts());
        ask(&mut steps, &mut t_s, combat_move);
        rest = combat_move.ends();
        if combat_move.loops() && rest == BodyRest::Guard {
            steps.push(MachineStep {
                t_s,
                release_hold: true,
                ..MachineStep::default()
            });
        }
        t_s += SHOWCASE_PAUSE_S;
    }
    if matches!(showcase, Some(ShowcaseSpec::Ragdoll | ShowcaseSpec::All)) {
        // Struck mid-move from the front, from behind and from the side: the body falls
        // each way, lies, and gets up by the get-up that fits.
        for (combat_move, impulse_ns) in [
            (CombatMove::Slash, [0.0, 5.0, -90.0]),
            (CombatMove::Thrust, [0.0, 5.0, 90.0]),
            (CombatMove::SpellBolt, [70.0, 5.0, -50.0]),
        ] {
            bring(&mut steps, &mut t_s, &mut rest, BodyRest::Guard);
            let impact_s = catalog.action(combat_move).release_s.unwrap_or(0.5);
            let mut at_s = t_s;
            ask(&mut steps, &mut at_s, combat_move);
            t_s += impact_s;
            steps.push(MachineStep {
                t_s,
                ragdoll: Some(PushSpec {
                    body: BodySpec::Chest,
                    impulse_ns,
                }),
                ..MachineStep::default()
            });
            t_s += SHOWCASE_RAGDOLL_S;
            steps.push(MachineStep {
                t_s,
                recover: true,
                ..MachineStep::default()
            });
            // The longer get-up, and a pause.
            t_s += catalog.action(CombatMove::GetUpFromBack).clip.duration_s()
                + 2.0 * SHOWCASE_PAUSE_S;
        }
    }
    bring(&mut steps, &mut t_s, &mut rest, BodyRest::Guard);
    (steps, t_s + 2.0 * SHOWCASE_PAUSE_S)
}

/// `pose` raised so that no joint of a body of `proportions` is under the floor (y = 0):
/// its feet on it, the rest half a body's thickness over it.
fn kept_on_the_floor(pose: &StandardPose, proportions: &BodyProportions) -> StandardPose {
    let hip_height_m = proportions.hip_height_m();
    let joints = proportions.joint_positions(pose);
    let sunk_m = StandardBone::ALL
        .into_iter()
        .map(|bone| {
            let of_a_leg = matches!(
                bone,
                StandardBone::LeftLowerLeg
                    | StandardBone::RightLowerLeg
                    | StandardBone::LeftFoot
                    | StandardBone::RightFoot
                    | StandardBone::LeftToes
                    | StandardBone::RightToes
            );
            let over_m = if of_a_leg {
                0.0
            } else {
                BODY_HALF_THICKNESS_SHARE * hip_height_m
            };
            over_m - joints[bone.index()].y
        })
        .fold(0.0, f32::max);
    let mut raised = pose.clone();
    raised.set_hips_travel(pose.hips_travel() + Vec3::UP * (sunk_m / hip_height_m));
    raised
}

fn build_combat_catalog(spec: &MachineSpec) -> Result<Option<CombatCatalog>, String> {
    spec.combat
        .as_ref()
        .map(|combat| {
            let weapon = match &combat.weapon {
                Some(key) => WeaponClass::from_key(key)
                    .ok_or_else(|| format!("machine.combat: unknown weapon {key}"))?,
                None => WeaponClass::OneHandedBlade,
            };
            CombatCatalog::synthesized(
                weapon,
                handedness_of(combat.left_handed),
                combat.weight.into(),
            )
            .map_err(|error| format!("machine.combat: {error}"))
        })
        .transpose()
}

fn build_motion_machine(
    spec: &MachineSpec,
    catalog: Option<&CombatCatalog>,
    played: Option<DatabaseFigure<'_>>,
    proportions: &BodyProportions,
    config: MotionMachineConfig,
) -> Result<MotionMachine, String> {
    let hip_height_m = proportions.hip_height_m();
    let inline = !spec.stand.is_null() || !spec.gaits.is_empty() || catalog.is_some();
    match played {
        // The database builds the whole machine: its guard, its gaits, its paces.
        Some(played) if !inline => {
            played
                .database
                .machine(proportions, played.weapon, played.handedness, config)
        }
        // A stance or gaits given inline stand in for the database's (or the catalog's).
        _ => {
            let held = |motion: MotionMove| {
                let played = played?;
                let answer = played
                    .database
                    .answer(played.weapon, motion, MotionFit::WholeBody, 0);
                Some(StandardClip::clone(answer.ok()?.clip))
            };
            let stand = match (&spec.stand, catalog) {
                (Value::Null, Some(catalog)) => catalog.stand().clone(),
                (Value::Null, None) => {
                    held(MotionMove::Weapon(WeaponMove::Guard)).ok_or("machine.stand is missing")?
                }
                (record, _) => parse_clip_value(record, "machine.stand")?,
            };
            let gaits = if spec.gaits.is_empty() {
                GaitMove::ALL
                    .into_iter()
                    .filter_map(|gait| held(MotionMove::Gait(gait)))
                    .collect()
            } else {
                spec.gaits
                    .iter()
                    .map(|record| parse_clip_value(record, "machine.gaits"))
                    .collect::<Result<Vec<_>, _>>()?
            };
            MotionMachine::new(stand, gaits, hip_height_m, config).map(|machine| match played {
                Some(played) => machine
                    .with_weapon(played.weapon)
                    .with_handedness(played.handedness),
                None => machine,
            })
        }
    }
    .map_err(|error| format!("machine: {error}"))
}

fn build_inline_actions(spec: &MachineSpec) -> Result<Vec<MotionAction>, String> {
    spec.actions
        .iter()
        .map(|action| {
            let mut built = MotionAction::new(
                &action.id,
                parse_clip_value(&action.clip, "machine.actions")?,
            )
            .with_rate(action.rate)
            .with_priority(action.priority);
            if action.whole_body {
                built = built.with_body(ActionBody::WholeBody);
            }
            if let Some(release_s) = action.release_s {
                built = built.with_release_s(release_s);
            }
            Ok(if action.hold { built.held() } else { built })
        })
        .collect()
}

fn compile_machine_steps(
    spec: &MachineSpec,
    catalog: Option<&CombatCatalog>,
    actions: &[MotionAction],
    played: Option<DatabaseFigure<'_>>,
    planned: Vec<MachineStep>,
) -> Result<(Vec<MachineStep>, bool, f32), String> {
    let showcase = spec.combat.as_ref().and_then(|combat| combat.showcase);
    let listed = spec
        .combat
        .iter()
        .flat_map(|combat| &combat.moves)
        .map(|id| {
            CombatMove::from_id(id)
                .ok_or_else(|| format!("machine.combat.moves: unknown combat move {id}"))
        })
        .collect::<Result<Vec<_>, String>>()?;
    let showcased = showcase.is_some() || !listed.is_empty();
    let (mut steps, showcase_end_s) = match catalog {
        Some(catalog) if showcased => showcase_steps(catalog, showcase, &listed, 1.0),
        _ => (planned, 0.0),
    };
    for cue in &spec.script {
        let mut step = MachineStep {
            t_s: cue.t_s,
            travel: cue.travel,
            run_share: cue.run_share,
            release_hold: cue.release_hold,
            ragdoll: cue.ragdoll,
            recover: cue.recover,
            ..MachineStep::default()
        };
        if let Some(id) = &cue.act {
            let action = actions
                .iter()
                .find(|action| &action.id == id)
                .ok_or_else(|| format!("machine.script asks for unknown action {id}"))?;
            step.act = Some(action.clone());
        }
        if let Some(id) = &cue.combat_move {
            let catalog =
                catalog.ok_or("machine.script names a combat_move without machine.combat")?;
            let combat_move = CombatMove::from_id(id)
                .ok_or_else(|| format!("machine.script asks for unknown combat move {id}"))?;
            if step.act.is_some() {
                return Err("a cue asks for one of act and combat_move".to_owned());
            }
            step.act = Some(catalog.action(combat_move).clone());
            step.group = Some(combat_move.group());
        }
        if let Some(cue) = &cue.motion {
            if played.is_none() {
                return Err("machine.script names a motion without machine.database".to_owned());
            }
            let motion = cue
                .motion()
                .ok_or_else(|| format!("machine.script asks for unknown motion {cue:?}"))?;
            if step.act.is_some() {
                return Err("a cue asks for one of act, combat_move and motion".to_owned());
            }
            step.motion = Some(motion);
            step.variant = cue.variant;
            step.looped = cue.looped;
            step.group = motion.plays_as().map(CombatMove::group);
        }
        if cue.recover && catalog.is_none() {
            return Err("machine.script recovers without machine.combat".to_owned());
        }
        steps.push(step);
    }
    // Every database move asked for must be one the database can play.
    if let Some(played) = played {
        for (step, motion) in steps.iter().filter_map(|step| Some((step, step.motion?))) {
            let form = if step.looped {
                MotionFit::Loop
            } else {
                MotionFit::WholeBody
            };
            played
                .database
                .answer(played.weapon, motion, form, step.variant)
                .and_then(|answer| {
                    if answer.fit != form {
                        return Err(AnimError::NotAnAction { motion });
                    }
                    answer.action().ok_or(AnimError::NotAnAction { motion })
                })
                .map_err(|error| format!("machine.script: {error}"))?;
        }
    }
    steps.sort_by(|a, b| a.t_s.total_cmp(&b.t_s));
    Ok((steps, showcased, showcase_end_s))
}

/// Renders a motion machine driven by its script: the figure stands, walks, runs and acts
/// as asked, travelling at the machine's speed when the request walks. The output's
/// `machine_track` says what the machine was doing from when.
pub(crate) fn render_machine(
    request: &PreviewRequest,
    spec: &MachineSpec,
    rig: Option<&(Rig, RigProfile)>,
) -> Result<Value, String> {
    let database = spec
        .database
        .as_ref()
        .map(|spec| load_database(spec, "machine.database"))
        .transpose()?;
    let figure = database.as_ref().map(|(database, weapon)| DatabaseFigure {
        database,
        weapon: *weapon,
        handedness: Handedness::Right,
    });
    let run = MachineRun {
        played: figure,
        ..MachineRun::default()
    };
    run_machine(request, spec, rig, run)
}

/// Renders a machine: `spec`'s, built from `run.played`'s database when there is one,
/// driven by `run.planned` steps and then the spec's script.
pub(crate) fn run_machine(
    request: &PreviewRequest,
    spec: &MachineSpec,
    rig: Option<&(Rig, RigProfile)>,
    run: MachineRun<'_>,
) -> Result<Value, String> {
    let MachineRun {
        played,
        planned,
        duel,
    } = run;
    if !request.layers.is_empty()
        || request.clip.is_some()
        || request.start_pose.is_some()
        || request.ragdoll.is_some()
    {
        return Err("a machine replaces layers, clip, start_pose and ragdoll".to_owned());
    }
    let walk = resolve_walk(request.walk, rig)?;
    let frame_s = 1.0 / request.fps;
    let hip_height_m = request.hip_height_m();
    let surface = request.terrain.surface();
    let catalog = build_combat_catalog(spec)?;
    let proportions = BodyProportions::standard(hip_height_m);
    let config = MotionMachineConfig::default();
    let mut machine = build_motion_machine(spec, catalog.as_ref(), played, &proportions, config)?;
    let speeds = machine.gait_speeds_m_s();
    let actions = build_inline_actions(spec)?;
    let (steps, showcased, showcase_end_s) =
        compile_machine_steps(spec, catalog.as_ref(), &actions, played, planned)?;
    let duration_s = if showcased {
        showcase_end_s.max(steps.last().map_or(0.0, |step| step.t_s + 1.0))
    } else {
        request.duration_s
    };
    let frame_count = (duration_s * request.fps).round() as usize + 1;

    let mut next_step = 0;
    // The ground under a point, when the figure is placed on the terrain.
    let grounded = |at: Vec3| {
        let height = if walk.is_some() {
            request.terrain.root_height(surface.as_ref(), at.x, at.z)
        } else {
            0.0
        };
        Vec3::new(at.x, height, at.z)
    };
    let start_xz = walk.map_or([0.0; 2], |walk| walk.spec.start_xz);
    let mut figure = FigureFrame {
        origin: grounded(Vec3::new(start_xz[0], 0.0, start_xz[1])),
        heading_rad: 0.0,
    };
    let mut engine = FootPlacementEngine::new(FootPlacementConfig::default());
    let (mut locals, mut worlds) = (Vec::new(), Vec::new());
    let mut poses = Vec::with_capacity(frame_count);
    let mut track: Vec<Value> = Vec::new();
    let mut shown = None;
    let mut ragdoll: Option<Box<dyn RagdollSolver>> = None;
    // The last two frames' poses and where the figure stood, for a ragdoll's starting speed.
    let mut last_poses: [Option<(StandardPose, FigureFrame)>; 2] = [None, None];
    // How far a planned step still has to go, in metres, and the speed the machine was last at.
    let mut stepping: Option<f32> = None;
    let mut speed_m_s = 0.0;

    for frame in 0..frame_count {
        let time_s = frame as f32 * frame_s;
        while let Some(step) = steps
            .get(next_step)
            .filter(|step| step.t_s <= time_s + 1e-4)
        {
            next_step += 1;
            match step.travel {
                Some(TravelSpec::Stand) => machine.set_speed(0.0),
                Some(TravelSpec::Walk) => machine.set_speed(speeds[0]),
                Some(TravelSpec::Run) => machine.set_speed(speeds[speeds.len() - 1]),
                None => {}
            }
            if let Some(share) = step.run_share {
                machine.set_speed(share.max(0.0) * speeds[speeds.len() - 1]);
            }
            // An inline or catalog action as given; a database move through the machine,
            // which asks the database for the form its travel needs.
            let asked = match (&step.act, step.motion, played) {
                (Some(action), ..) => {
                    Some((action.id.clone(), None, None, machine.act(action.clone())))
                }
                (None, Some(motion), Some(played)) => {
                    let (form, fit) = if step.looped {
                        (MotionFit::Loop, "loop")
                    } else if machine.asked_to_travel() {
                        (MotionFit::Overlay, "overlay")
                    } else {
                        (MotionFit::WholeBody, "whole_body")
                    };
                    let refused = |error: AnimError| format!("machine.script: {error}");
                    let paced = step.rate > 0.0 && step.rate != 1.0;
                    let answer = played
                        .database
                        .answer(played.weapon, motion, form, step.variant)
                        .map_err(refused)?;
                    let take = (answer.variant, answer.takes);
                    let outcome = if paced || step.looped {
                        let action = answer
                            .action()
                            .ok_or_else(|| refused(AnimError::NotAnAction { motion }))?;
                        machine.act(if paced {
                            action.with_rate(step.rate)
                        } else {
                            action
                        })
                    } else {
                        machine
                            .play(played.database, motion, step.variant)
                            .map_err(refused)?
                    };
                    Some((motion.key(), Some(fit), Some(take), outcome))
                }
                _ => None,
            };
            if let Some((id, fit, take, outcome)) = asked {
                let outcome = match outcome {
                    ActOutcome::Started => "started",
                    ActOutcome::Queued => "queued",
                    ActOutcome::Refused => "refused",
                };
                track.push(json!({
                    "t_s": time_s,
                    "asked": id,
                    "outcome": outcome,
                    "group": step.group.map(CombatGroup::id),
                    "fit": fit,
                    "variant": take.map(|(variant, _)| variant),
                    "takes": take.map(|(_, takes)| takes),
                }));
            }
            if step.release_hold {
                machine.release_hold();
            }
            if step.step_m.is_some() {
                stepping = step.step_m;
            }
            if let (Some(push), [Some((now, _)), before], None) =
                (step.ragdoll, &last_poses, &ragdoll)
            {
                let solver = start_machine_ragdoll(
                    push,
                    now,
                    &figure.placed(1.0),
                    before
                        .as_ref()
                        .map(|(before, stood)| (before, stood.placed(1.0))),
                    &proportions,
                    frame_s,
                    surface.as_ref(),
                )?;
                machine.set_speed(0.0);
                ragdoll = Some(solver);
                track.push(json!({ "t_s": time_s, "ragdoll": "takes_over" }));
            }
            if let (true, Some(solver), Some(catalog)) = (step.recover, &ragdoll, &catalog) {
                let recovery = RagdollRecovery::plan(&solver.to_standard_pose(), catalog);
                track.push(json!({
                    "t_s": time_s,
                    "ragdoll": "recovers",
                    "settled": solver.is_settled(),
                    "get_up": recovery.get_up.id(),
                }));
                // The figure moves under the body and turns along it; the body stays as
                // high as it lies.
                let lay = figure.origin;
                figure = FigureFrame {
                    origin: grounded(lay + figure.turn().rotate(recovery.origin) * hip_height_m),
                    heading_rad: figure.heading_rad + recovery.heading_rad,
                };
                let mut pose = recovery.pose;
                pose.set_hips_travel(
                    pose.hips_travel() + Vec3::UP * ((lay.y - figure.origin.y) / hip_height_m),
                );
                machine.act_from_pose(catalog.action(recovery.get_up).clone(), &pose);
                ragdoll = None;
            }
        }
        if let Some(solver) = &mut ragdoll {
            solver.step(frame_s);
            let state = ("stand", Some(("ragdoll".to_owned(), true)), true);
            if shown.as_ref() != Some(&state) {
                track.push(json!({
                    "t_s": time_s,
                    "travel": "stand",
                    "action": "ragdoll",
                    "released": true,
                    "off_feet": true,
                }));
                shown = Some(state);
            }
            // The read-back is in the figure's frame as it stood at the hand-over.
            let pose = solver.to_standard_pose();
            poses.push(figure.world_pose(&pose, hip_height_m));
            continue;
        }
        if let Some(left_m) = stepping {
            let asked =
                stepping_speed_m_s(left_m, speed_m_s, speeds[0], config.travel_blend_s, frame_s);
            machine.set_speed(asked);
            if asked == 0.0 {
                stepping = None;
            }
        }
        let out = machine.advance(if frame == 0 { 0.0 } else { frame_s });
        speed_m_s = out.speed_m_s;
        if let (Some(left_m), true) = (&mut stepping, frame > 0) {
            *left_m -= out.speed_m_s * frame_s;
        }
        let travel = match out.travel {
            TravelState::Stand => "stand",
            TravelState::Walk => "walk",
            TravelState::Run => "run",
        };
        let action = out
            .action
            .as_ref()
            .map(|action| (action.id.clone(), action.released));
        let state = (travel, action, out.off_feet);
        if shown.as_ref() != Some(&state) {
            track.push(json!({
                "t_s": time_s,
                "travel": travel,
                "action": state.1.as_ref().map(|(id, _)| id),
                "released": state.1.as_ref().map(|(_, released)| released),
                "off_feet": out.off_feet,
            }));
            shown = Some(state);
        }
        if frame > 0 {
            let ahead = figure
                .turn()
                .rotate(Vec3::new(0.0, 0.0, out.speed_m_s * frame_s));
            figure.origin = grounded(figure.origin + ahead);
        }
        // A body off its feet is let go of by the engine, and taken up again, smoothly.
        let pose = match walk {
            Some(walk) => {
                engine.solve(
                    FootPlacementFrame {
                        rig: walk.rig,
                        profile: walk.profile,
                        pose: &out.pose,
                        figure_placed: figure.placed(hip_height_m / walk.profile.hip_height_m()),
                        terrain: surface.as_ref(),
                        phases: out.phases,
                        dt_s: frame_s,
                        stride_scale: 1.0,
                        off_feet: out.off_feet,
                    },
                    &mut locals,
                    &mut worlds,
                );
                walk.profile.standard_pose(walk.rig, &locals)
            }
            None => out.pose,
        };
        poses.push(if walk.is_some() || catalog.is_some() {
            figure.world_pose(&pose, hip_height_m)
        } else if duel {
            figure.world_pose(&kept_on_the_floor(&pose, &proportions), hip_height_m)
        } else {
            pose.clone()
        });
        last_poses = [Some((pose, figure)), last_poses[0].take()];
    }

    let world_grounded = walk.is_some() || catalog.is_some() || duel;
    let frames = export_frames(&request.label, frame_s, &poses, None, duel)?;
    Ok(build_preview_output(
        PreviewMeta {
            request,
            backend: "df-anim",
            world_grounded,
            feet_planted: walk.is_some(),
            frame_count,
            frame_s,
        },
        frames,
        PreviewTracks::Machine {
            machine_track: track,
            include_combat_moves: catalog.is_some(),
        },
    ))
}
