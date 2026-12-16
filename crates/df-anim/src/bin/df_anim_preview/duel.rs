use df_anim::{
    AnimError, AttackLine, BodyProportions, CombatMove, DefenceKind, MotionAnswer, MotionDatabase,
    MotionDefence, MotionFit, MotionKind, MotionMachineConfig, MotionMove,
};
use df_rig::{Rig, RigProfile, StandardBone, StandardClip, StandardPose, Vec3, WeaponClass};
use serde_json::{Value, json};

use crate::cli::load_database;
use crate::machine::{DatabaseFigure, MachineRun, MachineStep, run_machine, step_taken};
use crate::spec::{
    DuelFigureSpec, DuelSpec, MachineSpec, PreviewRequest, TerrainSpec, WalkSpec, handedness_of,
    is_positive,
};

/// How long a duel's figures stand on guard before the first exchange and between two, in
/// seconds.
const DUEL_BEAT_S: f32 = 0.8;
/// The nearest a duel plans any joint of one figure to any joint of the other, in metres
/// (the attacker's hands on its weapon aside): the 0.35 m its bodies must keep and a
/// little for what blending and placing the feet move them. A defence that would bring
/// them nearer is passed over.
const DUEL_CLEARANCE_M: f32 = 0.42;
/// The nearest a defender's hips may come to the attacker's mark, as a share of the
/// distance between the marks: a defender does not close on the blow.
const DUEL_GROUND_HELD_SHARE: f32 = 0.8;
/// How near the weapon's line at release must pass where the defender's chest was for
/// a duel to plan the blow as threatening, in metres: the 0.3 m it must pass within,
/// less what blending and placing the feet move the bodies.
const DUEL_THREAT_M: f32 = 0.2;
/// How long after the attacker first moves the defender does, in seconds.
const DUEL_REACTION_S: f32 = 0.15;
/// The fastest a defence is played to be clear as the blow lands, and the most a bone
/// may then turn in a frame, in degrees: the 40 a bone may turn, less what placing the
/// feet of a small figure adds.
const DUEL_MOST_RATE: f32 = 1.6;
const DUEL_MOST_TURN_DEG: f32 = 27.0;
/// How long a figure that has stepped in or out stands before the next move, in seconds:
/// its feet come to rest.
const DUEL_STEP_SETTLE_S: f32 = 0.2;
/// The distances a duel with none given chooses from, in metres: the nearest, the step
/// and how many steps.
const DUEL_NEAREST_M: f32 = 0.6;
const DUEL_DISTANCE_STEP_M: f32 = 0.05;
const DUEL_DISTANCE_STEPS: usize = 80;

fn on_frame(time_s: f32, fps: f32) -> f32 {
    (time_s * fps).round() / fps
}

/// A figure's joints through one move, frame by frame at the duel's rate, in metres in the
/// figure's own frame (its mark the origin, +Z toward its opponent), as a body of standard
/// proportions at its hip height takes them; and what a duel times the move by.
struct DuelMotion {
    joints: Vec<[Vec3; StandardBone::ALL.len()]>,
    /// How far the joint furthest from the hips is from them, frame by frame.
    reach_m: Vec<f32>,
    /// When the body first moves: a joint is a twentieth of the hip height from where the
    /// move starts it, in seconds.
    onset_s: f32,
    /// The most a bone turns between two of these frames, in degrees.
    most_turn_deg: f32,
}

impl DuelMotion {
    fn of(clip: &StandardClip, figure: &DuelFigureSpec, fps: f32) -> Self {
        let body = BodyProportions::standard(figure.hip_height_m);
        // A left-handed figure plays the clip mirrored.
        let side = if figure.left_handed { -1.0 } else { 1.0 };
        let frames = (clip.duration_s() * fps).ceil() as usize;
        let poses: Vec<StandardPose> = (0..=frames)
            .map(|frame| clip.sample(frame as f32 / fps, false))
            .collect();
        let joints: Vec<_> = poses
            .iter()
            .map(|pose| {
                body.joint_positions(pose)
                    .map(|joint| Vec3::new(side * joint.x, joint.y, joint.z))
            })
            .collect();
        let reach_m = joints
            .iter()
            .map(|joints| {
                let hips = joints[StandardBone::Hips.index()];
                joints
                    .iter()
                    .map(|joint| (*joint - hips).length())
                    .fold(0.0, f32::max)
            })
            .collect();
        let moved = |frame: &[Vec3; StandardBone::ALL.len()]| {
            frame
                .iter()
                .zip(&joints[0])
                .any(|(now, first)| (*now - *first).length() > 0.05 * figure.hip_height_m)
        };
        let onset = joints.iter().position(moved).unwrap_or(0);
        let most_turn_deg = poses
            .windows(2)
            .flat_map(|pair| {
                StandardBone::ALL
                    .map(|bone| pair[1].rotation(bone).angle_to(pair[0].rotation(bone)))
            })
            .fold(0.0, f32::max)
            .to_degrees();
        Self {
            joints,
            reach_m,
            onset_s: onset as f32 / fps,
            most_turn_deg,
        }
    }

    /// The frame `frames` into the move: its first before it starts, its last after.
    fn frame(&self, frames: f32) -> usize {
        (frames.round().max(0.0) as usize).min(self.joints.len() - 1)
    }
}

/// One defence a duel may answer an attack with, timed to it.
struct DuelAnswer<'a> {
    defence: MotionDefence<'a>,
    motion: DuelMotion,
    /// How fast it is played (1: as it was made).
    rate: f32,
    /// How long after the attack it starts (before it, when negative), when its evasion
    /// peaks and how long it lasts as played, in seconds.
    lead_s: f32,
    peak_s: f32,
    length_s: f32,
    /// How long after the attacker first moves the defender first does, in seconds.
    reacts_s: f32,
}

/// One exchange of a duel as planned: the attack and the defences that may answer it.
struct DuelExchange<'a> {
    attacker: usize,
    kind: DefenceKind,
    attack: MotionAnswer<'a>,
    release_s: f32,
    blow: DuelMotion,
    /// In the order the defender takes them.
    answers: Vec<DuelAnswer<'a>>,
    /// The attacker's hands on its weapon.
    weapon_hands: Vec<StandardBone>,
    /// The weapon's line at the attack's release, in the attacker's frame, in metres:
    /// from the weapon hand to the class's usual weapon length ahead of it, toward the
    /// opponent.
    weapon_line: (Vec3, Vec3),
}

impl DuelExchange<'_> {
    /// A point of the defender's frame in the attacker's, the two `distance_m` apart and
    /// facing each other.
    fn faced(point: Vec3, distance_m: f32) -> Vec3 {
        Vec3::new(-point.x, point.y, distance_m - point.z)
    }

    /// How clear of each other the two bodies stay through the exchange when `answer`
    /// answers it at `distance_m`, in metres: the nearest any joint of one comes to any
    /// joint of the other (the attacker's hands on its weapon aside). 0 when the
    /// defender's hips come nearer the attacker's mark than [`DUEL_GROUND_HELD_SHARE`] of
    /// the distance: a defender does not close on the blow.
    fn clearance_m(&self, answer: &DuelAnswer<'_>, distance_m: f32, fps: f32) -> f32 {
        let (attack_s, defence_s) = ((-answer.lead_s).max(0.0), answer.lead_s.max(0.0));
        let ends_s = (attack_s + self.attack.length_s).max(defence_s + answer.length_s);
        let hips = StandardBone::Hips.index();
        let mut gap_m = f32::INFINITY;
        for frame in 0..=(ends_s * fps).ceil() as usize {
            let time_s = frame as f32 / fps;
            let blow = self.blow.frame((time_s - attack_s) * fps);
            let evasion = answer
                .motion
                .frame((time_s - defence_s) * answer.rate * fps);
            let (ours, theirs) = (&self.blow.joints[blow], &answer.motion.joints[evasion]);
            let their_hips = Self::faced(theirs[hips], distance_m);
            if their_hips.x.hypot(their_hips.z) < DUEL_GROUND_HELD_SHARE * distance_m {
                return 0.0;
            }
            // Bodies too far apart to bring the gap down are not measured joint by joint.
            let reaches_m = self.blow.reach_m[blow] + answer.motion.reach_m[evasion];
            if (their_hips - ours[hips]).length() - reaches_m >= gap_m {
                continue;
            }
            for bone in StandardBone::ALL {
                if self.weapon_hands.contains(&bone) {
                    continue;
                }
                for their in theirs {
                    let apart_m = (Self::faced(*their, distance_m) - ours[bone.index()]).length();
                    gap_m = gap_m.min(apart_m);
                }
            }
        }
        gap_m
    }

    /// How far the weapon's line at release passes from where the defender's chest is as
    /// the exchange starts, the two `distance_m` apart, seen from above, in metres (how
    /// high a weapon is carried past the hand the motion does not say). `None` for a
    /// missile, which threatens from any distance.
    fn threat_m(&self, distance_m: f32) -> Option<f32> {
        if self.attack.motion.attack_line() == Some(AttackLine::Missile) {
            return None;
        }
        let guard = &self.answers.first()?.motion.joints[0];
        let chest = Self::faced(guard[StandardBone::UpperChest.index()], distance_m);
        let level = |point: Vec3| Vec3::new(point.x, 0.0, point.z);
        let (chest, hand, tip) = (
            level(chest),
            level(self.weapon_line.0),
            level(self.weapon_line.1),
        );
        let line = tip - hand;
        let share = ((chest - hand).dot(line) / line.dot(line).max(1e-6)).clamp(0.0, 1.0);
        Some((chest - (hand + line * share)).length())
    }

    /// The answer this exchange takes at `distance_m`: the first that keeps the bodies
    /// clear and first moves a reaction after the attacker does, else the first that
    /// keeps them clear, else the one that keeps them furthest apart; and whether it is clear.
    fn answered_at(&self, distance_m: f32, fps: f32) -> (usize, bool) {
        let gaps: Vec<f32> = self
            .answers
            .iter()
            .map(|answer| self.clearance_m(answer, distance_m, fps))
            .collect();
        let in_time = |answer: &DuelAnswer<'_>| answer.reacts_s >= DUEL_REACTION_S - 0.5 / fps;
        let clear = gaps
            .iter()
            .zip(&self.answers)
            .position(|(gap_m, answer)| *gap_m >= DUEL_CLEARANCE_M && in_time(answer))
            .or_else(|| gaps.iter().position(|gap_m| *gap_m >= DUEL_CLEARANCE_M));
        let choice = clear.unwrap_or_else(|| {
            let furthest = gaps.iter().copied().fold(f32::MIN, f32::max);
            gaps.iter()
                .position(|gap_m| *gap_m == furthest)
                .unwrap_or(0)
        });
        (choice, clear.is_some())
    }
}

/// One resolved exchange: attacker index, attack move, answer kind, and optional pinned defence.
struct ResolvedExchange {
    attacker: usize,
    motion: MotionMove,
    kind: DefenceKind,
    pinned: Option<MotionMove>,
}

fn resolve_exchanges(
    spec: &DuelSpec,
    database: &MotionDatabase,
    weapons: [WeaponClass; 2],
) -> Result<Vec<ResolvedExchange>, String> {
    match &spec.exchanges {
        Some(exchanges) => exchanges
            .iter()
            .map(|exchange| {
                if exchange.attacker > 1 {
                    return Err("duel.exchanges: attacker is 0 or 1".to_owned());
                }
                let read = |key: &String| {
                    MotionMove::from_key(key)
                        .ok_or_else(|| format!("duel.exchanges: unknown move {key}"))
                };
                let pinned = exchange.defence.as_ref().map(read).transpose()?;
                Ok(ResolvedExchange {
                    attacker: exchange.attacker,
                    motion: read(&exchange.motion)?,
                    kind: exchange.answer.into(),
                    pinned,
                })
            })
            .collect(),
        None => {
            // Every attack a class has a clip of its own for that a dodge answers.
            let attacks = |figure: usize| -> Vec<MotionMove> {
                let weapon = Some(weapons[figure]);
                database
                    .moves(weapon)
                    .into_iter()
                    .filter(|motion| motion.kind() == MotionKind::Attack)
                    .filter(|motion| {
                        database
                            .answer(weapon, *motion, MotionFit::WholeBody, spec.variation)
                            .is_ok_and(|attack| {
                                attack.record.weapon_class == weapon
                                    && database
                                        .answers_to(
                                            &attack,
                                            Some(weapons[1 - figure]),
                                            spec.variation,
                                        )
                                        .is_ok_and(|defences| {
                                            defences
                                                .iter()
                                                .any(|defence| defence.kind == DefenceKind::Dodge)
                                        })
                            })
                    })
                    .collect()
            };
            let attacks = [attacks(0), attacks(1)];
            Ok((0..attacks[0].len().max(attacks[1].len()))
                .flat_map(|turn| [(0, turn), (1, turn)])
                .filter_map(|(figure, turn)| {
                    let motion = *attacks[figure].get(turn)?;
                    Some(ResolvedExchange {
                        attacker: figure,
                        motion,
                        kind: DefenceKind::Dodge,
                        pinned: None,
                    })
                })
                .collect())
        }
    }
}

fn plan_exchanges<'a>(
    spec: &DuelSpec,
    database: &'a MotionDatabase,
    weapons: [WeaponClass; 2],
    exchanges: &[ResolvedExchange],
) -> Result<Vec<DuelExchange<'a>>, String> {
    let mut answered = [0_usize; 2];
    let mut planned = Vec::with_capacity(exchanges.len());
    for exchange in exchanges {
        let attacker = exchange.attacker;
        let defender = 1 - attacker;
        let refused = |error: AnimError| format!("duel.exchanges: {error}");
        let attack = database
            .answer(
                Some(weapons[attacker]),
                exchange.motion,
                MotionFit::WholeBody,
                spec.variation,
            )
            .map_err(refused)?;
        let mut defences: Vec<MotionDefence<'_>> = database
            .answers_to(&attack, Some(weapons[defender]), spec.variation)
            .map_err(refused)?
            .into_iter()
            .filter(|defence| {
                defence.kind == exchange.kind
                    && exchange
                        .pinned
                        .is_none_or(|pinned| pinned == defence.answer.motion)
            })
            .collect();
        if defences.is_empty() {
            return Err(format!(
                "duel.exchanges: no {} of the defender's answers {}",
                exchange.kind.key(),
                exchange.motion.key()
            ));
        }
        // The defender takes its answers in turn.
        let turn = answered[defender] % defences.len();
        defences.rotate_left(turn);
        answered[defender] += 1;
        let Some(release_s) = attack.release_s else {
            return Err(format!(
                "duel.exchanges: {} cannot be timed",
                exchange.motion.key()
            ));
        };
        let blow = DuelMotion::of(attack.clip, &spec.figures[attacker], spec.fps);
        let answers: Vec<DuelAnswer<'_>> = defences
            .into_iter()
            .filter_map(|defence| {
                let peak_s = defence.answer.evasion_peak_s?;
                let motion = DuelMotion::of(defence.answer.clip, &spec.figures[defender], spec.fps);
                // The defender first moves a reaction after the attacker does and is
                // clear as the blow lands: the defence is played faster where it must
                // be, no faster than keeps its bones under the turn limit.
                let window_s = release_s - blow.onset_s - DUEL_REACTION_S;
                let needs_s = peak_s - motion.onset_s;
                let most_rate = (DUEL_MOST_TURN_DEG / motion.most_turn_deg.max(1e-3))
                    .clamp(1.0, DUEL_MOST_RATE);
                let rate = if window_s > 0.0 {
                    (needs_s / window_s).clamp(1.0, most_rate)
                } else {
                    most_rate
                };
                let lead_s = on_frame(release_s - peak_s / rate, spec.fps);
                Some(DuelAnswer {
                    reacts_s: lead_s + motion.onset_s / rate - blow.onset_s,
                    lead_s,
                    peak_s: peak_s / rate,
                    length_s: defence.answer.length_s / rate,
                    rate,
                    motion,
                    defence,
                })
            })
            .collect();
        if answers.is_empty() {
            return Err(format!(
                "duel.exchanges: {} cannot be timed",
                exchange.motion.key()
            ));
        }
        // The hands on the weapon may pass near the defender: they carry the blow.
        let mut weapon_hands = vec![StandardBone::RightHand];
        if weapons[attacker].default_secondary_grip_m().is_some() {
            weapon_hands.push(StandardBone::LeftHand);
        }
        let grip = blow.joints[blow.frame(release_s * spec.fps)][StandardBone::RightHand.index()];
        let ahead = Vec3::new(0.0, 0.0, weapons[attacker].default_length_m());
        let weapon_line = (grip, grip + ahead);
        planned.push(DuelExchange {
            attacker,
            kind: exchange.kind,
            weapon_line,
            attack,
            release_s,
            blow,
            answers,
            weapon_hands,
        });
    }
    Ok(planned)
}

/// The distance asked for; else the one at which the most blows threaten (the weapon's
/// line at release passes where the defender's chest was), the greatest such, moved
/// out as far as the exchanges need to keep the two bodies clear of each other.
fn choose_duel_distance(planned: &[DuelExchange<'_>], requested: Option<f32>, fps: f32) -> f32 {
    if let Some(distance_m) = requested {
        return distance_m;
    }
    let step = |steps: usize| DUEL_NEAREST_M + steps as f32 * DUEL_DISTANCE_STEP_M;
    let threatened = |distance_m: f32| {
        planned
            .iter()
            .filter(|exchange| {
                exchange
                    .threat_m(distance_m)
                    .is_some_and(|miss_m| miss_m <= DUEL_THREAT_M)
            })
            .count()
    };
    let nearest = (0..=DUEL_DISTANCE_STEPS)
        .max_by_key(|steps| threatened(step(*steps)))
        .unwrap_or(0);
    (nearest..=DUEL_DISTANCE_STEPS)
        .map(step)
        .find(|distance_m| {
            planned
                .iter()
                .all(|exchange| exchange.answered_at(*distance_m, fps).1)
        })
        .unwrap_or(step(DUEL_DISTANCE_STEPS))
}

/// A blow that would fall short from its mark (the other figure's reach set the
/// distance) is stepped into: its attacker walks in before it, the least that makes
/// the blow threaten with the bodies still clear of each other (else the step that
/// brings the blow nearest), and walks back to its mark after. With each exchange's
/// step in, the answer taken at the distance the blow is then struck from.
fn plan_step_ins(planned: &[DuelExchange<'_>], distance_m: f32, fps: f32) -> Vec<(f32, usize)> {
    planned
        .iter()
        .map(|exchange| {
            let from_mark = exchange.answered_at(distance_m, fps).0;
            let threat_m = |step_m: f32| exchange.threat_m(distance_m - step_m);
            if threat_m(0.0).is_none_or(|miss_m| miss_m <= DUEL_THREAT_M) {
                return (0.0, from_mark);
            }
            let most = ((distance_m - DUEL_NEAREST_M) / DUEL_DISTANCE_STEP_M).floor();
            let mut best = (0.0, from_mark, threat_m(0.0).unwrap_or(0.0));
            for steps in 1..=most.max(0.0) as usize {
                let step_m = steps as f32 * DUEL_DISTANCE_STEP_M;
                let (choice, clear) = exchange.answered_at(distance_m - step_m, fps);
                let Some(miss_m) = threat_m(step_m).filter(|_| clear) else {
                    continue;
                };
                if miss_m < best.2 {
                    best = (step_m, choice, miss_m);
                }
                if miss_m <= DUEL_THREAT_M {
                    break;
                }
            }
            (best.0, best.1)
        })
        .collect()
}

/// How fast each figure walks: its own machine's walk.
fn measure_walk_speeds(
    spec: &DuelSpec,
    database: &MotionDatabase,
    weapons: [WeaponClass; 2],
    config: MotionMachineConfig,
) -> Result<[f32; 2], String> {
    let mut walks_m_s = [0.0_f32; 2];
    for (walk_m_s, (figure, weapon)) in walks_m_s.iter_mut().zip(spec.figures.iter().zip(weapons)) {
        let body = BodyProportions::standard(figure.hip_height_m);
        let machine = database
            .machine(
                &body,
                Some(weapon),
                handedness_of(figure.left_handed),
                config,
            )
            .map_err(|error| format!("duel.figures: {error}"))?;
        *walk_m_s = machine.gait_speeds_m_s()[0];
    }
    Ok(walks_m_s)
}

fn schedule_duel_steps(
    spec: &DuelSpec,
    planned: &[DuelExchange<'_>],
    stepped: Vec<(f32, usize)>,
    walks_m_s: [f32; 2],
    travel_blend_s: f32,
) -> ([Vec<MachineStep>; 2], Vec<Value>, f32) {
    let mut steps = [Vec::new(), Vec::new()];
    let mut events = Vec::new();
    let mut time_s = DUEL_BEAT_S;
    for (exchange, (step_m, choice)) in planned.iter().zip(stepped) {
        let (attacker, answer) = (exchange.attacker, &exchange.answers[choice]);
        // The attacker's step in, and a moment to stand, come before the exchange.
        let stepping_s = if step_m > 0.0 {
            let (taken_s, _) =
                step_taken(step_m, walks_m_s[attacker], travel_blend_s, 1.0 / spec.fps);
            steps[attacker].push(MachineStep {
                t_s: on_frame(time_s, spec.fps),
                step_m: Some(step_m),
                ..MachineStep::default()
            });
            taken_s + DUEL_STEP_SETTLE_S
        } else {
            0.0
        };
        let start_s = on_frame(time_s + stepping_s, spec.fps);
        let attack_s = start_s + (-answer.lead_s).max(0.0);
        let defence_s = start_s + answer.lead_s.max(0.0);
        let step = |t_s: f32, motion: MotionMove, rate: f32| MachineStep {
            t_s,
            motion: Some(motion),
            variant: spec.variation,
            rate,
            group: motion.plays_as().map(CombatMove::group),
            ..MachineStep::default()
        };
        let (blow, evasion) = (exchange.attack.motion, answer.defence.answer.motion);
        steps[attacker].push(step(attack_s, blow, 1.0));
        steps[1 - attacker].push(step(defence_s, evasion, answer.rate));
        events.push(json!({
            "t_s": attack_s + exchange.release_s,
            "figure": attacker,
            "kind": "attack_release",
            "move": blow.key(),
        }));
        events.push(json!({
            "t_s": defence_s + answer.peak_s,
            "figure": 1 - attacker,
            "kind": format!("{}_peak", exchange.kind.key()),
            "move": evasion.key(),
        }));
        // Its blow struck, the attacker walks back to its mark.
        let attack_ends_s = attack_s + exchange.attack.length_s;
        let back_s = if step_m > 0.0 {
            steps[attacker].push(MachineStep {
                t_s: on_frame(attack_ends_s, spec.fps),
                step_m: Some(-step_m),
                ..MachineStep::default()
            });
            attack_ends_s + stepping_s
        } else {
            attack_ends_s
        };
        time_s = back_s.max(defence_s + answer.length_s) + DUEL_BEAT_S;
    }
    (steps, events, on_frame(time_s, spec.fps))
}

/// Renders a duel: both figures' machines, built and played only through the motion
/// database's front door, each rendered as an ordinary machine request's output.
pub(crate) fn render_duel(
    spec: &DuelSpec,
    rigs: [Option<&(Rig, RigProfile)>; 2],
) -> Result<Value, String> {
    if !is_positive(spec.fps) {
        return Err("duel.fps must be positive".to_owned());
    }
    if spec.database.weapon_class.is_some() {
        return Err(
            "duel.database.weapon_class: each figure names its own weapon_class".to_owned(),
        );
    }
    let (database, _) = load_database(&spec.database, "duel.database")?;
    let database = &database;
    let mut weapons = [WeaponClass::OneHandedBlade; 2];
    for (weapon, figure) in weapons.iter_mut().zip(&spec.figures) {
        if !is_positive(figure.height_m) || !is_positive(figure.hip_height_m) {
            return Err("duel.figures: height_m and hip_height_m must be positive".to_owned());
        }
        *weapon = WeaponClass::from_key(&figure.weapon_class)
            .ok_or_else(|| format!("duel.figures: unknown weapon class {}", figure.weapon_class))?;
    }
    if spec
        .distance_m
        .is_some_and(|distance_m| !is_positive(distance_m))
    {
        return Err("duel.distance_m must be positive".to_owned());
    }

    let exchanges = resolve_exchanges(spec, database, weapons)?;
    let planned = plan_exchanges(spec, database, weapons, &exchanges)?;
    let distance_m = choose_duel_distance(&planned, spec.distance_m, spec.fps);
    let stepped = plan_step_ins(&planned, distance_m, spec.fps);
    let config = MotionMachineConfig::default();
    let walks_m_s = measure_walk_speeds(spec, database, weapons, config)?;
    let (steps, events, duration_s) =
        schedule_duel_steps(spec, &planned, stepped, walks_m_s, config.travel_blend_s);

    let mut tracks = Vec::with_capacity(2);
    for (index, steps) in steps.into_iter().enumerate() {
        let figure = &spec.figures[index];
        let rig = rigs[index];
        let request = PreviewRequest {
            label: format!("duel figure {index}: {}", figure.weapon_class),
            summary: String::new(),
            fps: spec.fps,
            duration_s,
            height_m: figure.height_m,
            hip_height_m: Some(figure.hip_height_m),
            terrain: TerrainSpec::Flat,
            layers: Vec::new(),
            clip: None,
            start_pose: None,
            // A figure with a rig stands on the ground with its feet placed.
            walk: rig.map(|_| WalkSpec {
                start_xz: [0.0; 2],
                distance_m: None,
            }),
            machine: None,
            paces: None,
            ragdoll: None,
            hold: false,
        };
        let played = DatabaseFigure {
            database,
            weapon: Some(weapons[index]),
            handedness: handedness_of(figure.left_handed),
        };
        let run = MachineRun {
            played: Some(played),
            planned: steps,
            duel: true,
        };
        tracks.push(run_machine(&request, &MachineSpec::default(), rig, run)?);
    }
    Ok(json!({
        "ok": true,
        "figures": tracks,
        "distance_m": distance_m,
        "events": events,
    }))
}
