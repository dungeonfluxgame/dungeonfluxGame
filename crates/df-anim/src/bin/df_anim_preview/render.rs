use df_anim::{
    AnimKind, AnimLayer, AnimMixer, BodyProportions, BoneMask, ClipPlayback, FootPhases,
    FootPlacementConfig, FootPlacementEngine, FootPlacementFrame, GaitCycle, GaitPace, GaitPacer,
    GaitPacerConfig, LayerBlendMode, LayerEnvelope, LayerSource, PaceCue, PacePlan, Posture,
    ProceduralGait, ProceduralGaitSpec, RetimeSpec, SynthRequest, TerrainSurface, TimeWarp,
    foot_phases_of_poses, synth_pose, synthesize,
};
use df_rig::{Rig, RigProfile, StandardClip, StandardPose, Vec3, WeaponClass};
use serde_json::{Value, json};

use crate::export::{PreviewMeta, PreviewTracks, build_preview_output, export_frames};
use crate::machine::render_machine;
use crate::ragdoll::{ActiveRagdoll, placed_at, start_ragdoll};
use crate::spec::{
    BackendSpec, FrameSpec, LayerSpec, ModeSpec, MotionSpec, PaceSpec, PreviewRequest,
    ResolvedWalk, is_positive, parse_clip_value, resolve_walk,
};

/// One layer made ready for the mixer.
struct BuiltLayer {
    layer: Option<AnimLayer>,
    start_s: f32,
}

/// What foot placement needs from the walking layer.
struct SynthOut {
    /// One cycle's foot phases and poses, `phase_step_s` of the clip apart (the last is
    /// the first again).
    foot_phases: Vec<FootPhases>,
    cycle_poses: Vec<StandardPose>,
    phase_step_s: f32,
    planted_speed: Option<f32>,
}

fn build_layer(spec: &LayerSpec, fps: f32) -> Result<(BuiltLayer, Option<SynthOut>), String> {
    let mut request = SynthRequest::new(spec.motion.kind());
    request.fps = fps;
    if let Some(key) = &spec.weapon {
        request.weapon = WeaponClass::from_key(key)
            .ok_or_else(|| format!("layer {}: unknown weapon {key}", spec.name))?;
    }
    if let Some(tempo) = spec.tempo {
        request.tempo = tempo;
    }
    let synth = synthesize(&request).map_err(|error| error.to_string())?;
    let mut playback = if synth.looping {
        ClipPlayback::looping(synth.clip.clone())
    } else {
        ClipPlayback::once(synth.clip.clone())
    };
    if let Some(retime) = spec.retime {
        let source_s = synth.clip.duration_s();
        let spec = match (synth.impact_s, retime.target_impact_s) {
            (Some(source_impact), Some(target_impact)) => RetimeSpec::lock_impact(
                source_s,
                source_impact,
                retime.target_duration_s,
                target_impact,
                retime.weight_class.into(),
            ),
            _ => RetimeSpec::new(source_s, retime.target_duration_s, TimeWarp::identity()),
        }
        .map_err(|error| error.to_string())?;
        playback.retime = Some(spec);
    }
    let mode = match spec.mode {
        ModeSpec::Override => LayerBlendMode::Override,
        ModeSpec::Additive => LayerBlendMode::Additive,
        ModeSpec::Inertialized { blend_s } => LayerBlendMode::Inertialized { blend_s },
    };
    let mut layer = AnimLayer::new(&spec.name, LayerSource::Clip(playback))
        .with_mode(mode)
        .with_mask(spec.mask.mask())
        .with_weight(spec.weight);
    if spec.mode == ModeSpec::Additive {
        layer = layer.with_reference(synth_pose(
            &SynthRequest::new(AnimKind::PostureBias(Posture::Standing)),
            0.0,
        ));
    }
    if let Some(group) = spec.sync_group {
        layer = layer.with_sync_group(group);
    }
    let walks = matches!(spec.motion, MotionSpec::Locomotion { .. });
    Ok((
        BuiltLayer {
            layer: Some(layer),
            start_s: spec.start_s.max(0.0),
        },
        walks.then(|| SynthOut {
            cycle_poses: (0..synth.foot_phases.len())
                .map(|frame| synth.clip.sample(frame as f32 * synth.clip.frame_s(), true))
                .collect(),
            foot_phases: synth.foot_phases,
            phase_step_s: synth.clip.frame_s(),
            planted_speed: synth.clip.planted_speed_hip_heights_per_s(),
        }),
    ))
}

/// What foot placement needs from a looping `clip` without phases of its own (an imported
/// one): its phases read from its poses, one cycle at `fps`.
fn clip_walker(clip: &StandardClip, proportions: &BodyProportions, fps: f32) -> SynthOut {
    let planted_speed = clip.planted_speed_hip_heights_per_s();
    let cycle_frames = (clip.duration_s() * fps).round().max(1.0) as usize;
    let frame_s = clip.duration_s() / cycle_frames as f32;
    let poses: Vec<StandardPose> = (0..=cycle_frames)
        .map(|frame| clip.sample(frame as f32 * frame_s, true))
        .collect();
    SynthOut {
        foot_phases: foot_phases_of_poses(
            &poses,
            proportions,
            frame_s,
            planted_speed.map(|speed| speed * proportions.hip_height_m()),
            true,
        ),
        phase_step_s: frame_s,
        planted_speed,
        cycle_poses: poses,
    }
}

/// Validated held start pose (current, optional previous, and `previous_s`).
struct HeldPose {
    current: StandardPose,
    previous: Option<StandardPose>,
    previous_s: f32,
}

fn resolve_held_pose(request: &PreviewRequest) -> Result<Option<HeldPose>, String> {
    match &request.start_pose {
        Some(_) if !request.layers.is_empty() || request.clip.is_some() => {
            Err("start_pose replaces layers and clip: send one of them".to_owned())
        }
        Some(_) if request.walk.is_some() => {
            Err("start_pose holds the figure in place: it cannot walk".to_owned())
        }
        Some(start) => {
            if !is_positive(start.previous_s) {
                return Err("start_pose.previous_s must be positive".to_owned());
            }
            let previous = start.previous.as_ref().map(FrameSpec::pose).transpose()?;
            Ok(Some(HeldPose {
                current: start.current.pose()?,
                previous,
                previous_s: start.previous_s,
            }))
        }
        None if request.layers.is_empty() && request.clip.is_none() => {
            Err("a request needs layers, a clip or a start_pose".to_owned())
        }
        None if !request.layers.is_empty() && request.clip.is_some() => {
            Err("a clip replaces layers: send one or the other".to_owned())
        }
        None => Ok(None),
    }
}

/// Plans a footstep-locked procedural gait when the figure's whole motion is one walk or run.
fn plan_procedural_gait(
    request: &PreviewRequest,
    walk: Option<ResolvedWalk<'_>>,
    walker: Option<&SynthOut>,
    clip_cycle: Option<GaitCycle>,
    single_layer: bool,
    surface: &dyn TerrainSurface,
) -> Result<Option<ProceduralGait>, String> {
    let hip_height_m = request.hip_height_m();
    let speed_m_s = walker
        .and_then(|walker| walker.planted_speed)
        .unwrap_or(0.0)
        * hip_height_m;
    let (Some(walk), Some(walker)) = (walk, walker) else {
        return Ok(None);
    };
    if !single_layer || walker.foot_phases.len() <= 1 || speed_m_s <= 0.0 {
        return Ok(None);
    }
    let gait_spec = ProceduralGaitSpec {
        start_xz: walk.spec.start_xz,
        heading_rad: 0.0,
        distance_m: walk
            .spec
            .distance_m
            .unwrap_or(speed_m_s * request.duration_s + hip_height_m),
        hip_height_m,
    };
    let cycle = clip_cycle.unwrap_or_else(|| {
        GaitCycle::new(
            walker.cycle_poses.clone(),
            walker.foot_phases.clone(),
            walker.phase_step_s,
            walker.planted_speed.unwrap_or(0.0),
        )
    });
    match &request.paces {
        Some(paces) => {
            let run = GaitCycle::of_clip(&parse_clip_value(&paces.run, "paces.run")?, hip_height_m)
                .ok_or("paces.run: the clip does not step")?;
            let stand = parse_clip_value(&paces.stand, "paces.stand")?.sample(0.0, true);
            let mut plan = PacePlan::new(
                paces
                    .cues
                    .iter()
                    .map(|cue| PaceCue {
                        at_m: cue.at_m,
                        pace: cue.pace.level(),
                    })
                    .collect(),
            );
            if let Some(acceleration) = paces.acceleration_m_s2 {
                plan.acceleration_m_s2 = acceleration;
            }
            if let Some(deceleration) = paces.deceleration_m_s2 {
                plan.deceleration_m_s2 = deceleration;
            }
            Ok(ProceduralGait::plan_paced(
                walk.rig,
                walk.profile,
                gait_spec,
                &cycle,
                &run,
                &stand,
                &plan,
                surface,
            ))
        }
        None => Ok(ProceduralGait::plan(
            walk.rig,
            walk.profile,
            gait_spec,
            &cycle,
            surface,
        )),
    }
}

/// Where the gait planned each sole, for the viewer to paint on the floor.
fn serialize_footsteps(procedural: Option<&ProceduralGait>) -> Vec<Value> {
    procedural
        .into_iter()
        .flat_map(ProceduralGait::footsteps)
        .map(|step| {
            json!({
                "left": step.left,
                "heel": [step.heel.x, step.heel.y, step.heel.z],
                "tip": [step.tip.x, step.tip.y, step.tip.z],
                "contact_s": step.contact_s,
                "lift_s": step.lift_s,
            })
        })
        .collect()
}

/// How fast a paced walk goes at each frame, and the pace nearest that.
fn serialize_pace_track(
    procedural: Option<&ProceduralGait>,
    has_paces: bool,
    frame_count: usize,
    frame_s: f32,
) -> Vec<Value> {
    procedural
        .into_iter()
        .filter(|_| has_paces)
        .flat_map(|gait| {
            (0..frame_count).map(move |frame| {
                let time_s = frame as f32 * frame_s;
                json!({
                    "t_s": time_s,
                    "speed_m_s": gait.speed_at(time_s),
                    "pace": gait.pace_at(time_s).map(PaceSpec::of),
                })
            })
        })
        .collect()
}

/// Renders `request` (with `rig` for foot placement) to the viewer's JSON object.
pub(crate) fn render(
    request: &PreviewRequest,
    rig: Option<&(Rig, RigProfile)>,
) -> Result<Value, String> {
    if !is_positive(request.fps)
        || !is_positive(request.duration_s)
        || !is_positive(request.height_m)
    {
        return Err("fps, duration_s and height_m must be positive".to_owned());
    }
    if let Some(machine) = &request.machine {
        return render_machine(request, machine, rig);
    }
    let held = resolve_held_pose(request)?;
    let frame_s = 1.0 / request.fps;
    let frame_count = (request.duration_s * request.fps).round() as usize + 1;
    let hip_height_m = request.hip_height_m();
    let proportions = BodyProportions::standard(hip_height_m);
    let surface = request.terrain.surface();

    let mut built = Vec::with_capacity(request.layers.len());
    let mut walker = None;
    // A clip's own cycle, its loop closed.
    let mut clip_cycle = None;
    for spec in &request.layers {
        let (layer, synth) = build_layer(spec, request.fps)?;
        if walker.is_none() {
            walker = synth;
        }
        built.push(layer);
    }
    if let Some(record) = &request.clip {
        let clip = parse_clip_value(record, "clip")?;
        walker = Some(clip_walker(&clip, &proportions, request.fps));
        clip_cycle = GaitCycle::of_clip(&clip, hip_height_m);
        let name = clip.id().to_owned();
        built.push(BuiltLayer {
            // The clip is the figure's whole motion from its first frame: no fade from rest.
            layer: Some(
                AnimLayer::new(&name, LayerSource::Clip(ClipPlayback::looping(clip)))
                    .with_envelope(LayerEnvelope {
                        fade_in_s: 0.0,
                        fade_out_s: 0.0,
                    }),
            ),
            start_s: 0.0,
        });
    }
    let walk = resolve_walk(request.walk, rig)?;
    let speed_m_s = walker
        .as_ref()
        .and_then(|walker| walker.planted_speed)
        .unwrap_or(0.0)
        * hip_height_m;

    // A walk is paced by the ground ahead: slower up a grade (the legs' work), changing speed
    // only as fast as the body's inertia allows; the gait clip plays at the pace's cadence
    // and foot placement warps its stride.
    let mut pacer = GaitPacer::new(speed_m_s, GaitPacerConfig::default());
    let mut pace = GaitPace {
        speed_m_s,
        playback_rate: 1.0,
        stride_scale: 1.0,
    };
    let mut walk_z = walk.map_or(0.0, |walk| walk.spec.start_xz[1]);
    // A figure whose whole motion is one walk or run follows planned footsteps: df-anim's
    // procedural gait warps the cycle onto them over any ground.
    let procedural = plan_procedural_gait(
        request,
        walk,
        walker.as_ref(),
        clip_cycle,
        built.len() == 1,
        surface.as_ref(),
    )?;
    // A planned walk of a given distance runs until it has gone that far.
    let frame_count = match (&procedural, walk.and_then(|walk| walk.spec.distance_m)) {
        (Some(gait), Some(_)) => {
            frame_count.min((gait.duration_s() * request.fps).floor() as usize + 1)
        }
        _ => frame_count,
    };
    let mut gait_clock_s = 0.0_f32;
    let mut foothold_lag_m = 0.0_f32;
    let mut mixer = AnimMixer::new(StandardPose::REST);
    let mut engine = FootPlacementEngine::new(FootPlacementConfig::default());
    let (mut locals, mut worlds) = (Vec::new(), Vec::new());
    let mut ragdoll: Option<ActiveRagdoll> = None;
    let mut reflex_track: Vec<Value> = Vec::new();
    let mut poses = Vec::with_capacity(frame_count);
    let mut previous_animated: Option<StandardPose> =
        held.as_ref().and_then(|held| held.previous.clone());
    // A held start pose's previous frame lies `previous_s` back, not one output frame.
    let take_over_s = held.as_ref().map_or(frame_s, |held| held.previous_s);

    for frame in 0..frame_count {
        let time_s = frame as f32 * frame_s;
        for layer in &mut built {
            if time_s + 1e-4 >= layer.start_s
                && let Some(ready) = layer.layer.take()
            {
                mixer.push(ready);
            }
        }
        if let (Some(walk), true) = (walk, frame > 0) {
            let ahead = Vec3::new(walk.spec.start_xz[0], 0.0, walk_z);
            let grade = pacer.grade_ahead(
                surface.as_ref(),
                ahead,
                Vec3::new(0.0, 0.0, 1.0),
                hip_height_m,
            );
            pace = pacer.advance(grade, foothold_lag_m, frame_s);
            walk_z += pace.speed_m_s * frame_s;
        }
        let step_s = if frame == 0 {
            0.0
        } else {
            frame_s * pace.playback_rate
        };
        gait_clock_s += step_s;
        let animated = match &held {
            Some(held) => held.current.clone(),
            None => mixer.advance(step_s),
        };
        let root = match walk {
            Some(walk) => {
                let x = walk.spec.start_xz[0];
                Vec3::new(
                    x,
                    request.terrain.root_height(surface.as_ref(), x, walk_z),
                    walk_z,
                )
            }
            None => Vec3::new(0.0, surface.sample(0.0, 0.0).height_y_m, 0.0),
        };
        let (root, mut pose) = match (walk, &procedural) {
            (Some(walk), Some(gait)) => {
                let frame = gait.pose_at(walk.rig, walk.profile, time_s, &mut locals, &mut worlds);
                (frame.root, walk.profile.standard_pose(walk.rig, &locals))
            }
            (Some(walk), None) => {
                let phases = walker
                    .as_ref()
                    .filter(|walker| walker.foot_phases.len() > 1)
                    .map_or(FootPhases::STANDING, |walker| {
                        let step = (gait_clock_s / walker.phase_step_s.max(1e-3)).round();
                        walker.foot_phases[step as usize % (walker.foot_phases.len() - 1)]
                    });
                foothold_lag_m = engine
                    .solve(
                        FootPlacementFrame {
                            rig: walk.rig,
                            profile: walk.profile,
                            pose: &animated,
                            figure_placed: placed_at(
                                root,
                                hip_height_m / walk.profile.hip_height_m(),
                            ),
                            terrain: surface.as_ref(),
                            phases,
                            dt_s: frame_s,
                            stride_scale: pace.stride_scale,
                            off_feet: false,
                        },
                        &mut locals,
                        &mut worlds,
                    )
                    .foothold_lag_m;
                (root, walk.profile.standard_pose(walk.rig, &locals))
            }
            (None, _) => (root, animated.clone()),
        };
        let running = ragdoll.is_some();
        if let Some(spec) = &request.ragdoll
            && !running
            && time_s + 1e-4 >= spec.start_s
        {
            ragdoll = Some(start_ragdoll(
                spec,
                &pose,
                previous_animated.as_ref(),
                &proportions,
                root,
                if frame == 0 { take_over_s } else { frame_s },
                surface.as_ref(),
            )?);
        }
        match &mut ragdoll {
            Some(active) => {
                if running {
                    active.solver.step(frame_s);
                }
                let action = active.solver.reflex_action().label();
                if reflex_track.last().and_then(|last| last.get("action"))
                    != Some(&Value::from(action))
                {
                    reflex_track.push(json!({ "t_s": time_s, "action": action }));
                }
                // The read-back is relative to the take-over placement: ground it. A
                // stagger keeps the animation's hips (its legs hold).
                let mut physical = if active.stagger {
                    active
                        .solver
                        .partial_stagger_blend(&pose, &BoneMask::FEATHERED_UPPER, 1.0)
                } else {
                    active.solver.to_standard_pose()
                };
                physical.set_hips_travel(physical.hips_travel() + root * (1.0 / hip_height_m));
                poses.push(physical);
            }
            None => {
                previous_animated = Some(pose.clone());
                if walk.is_some() || request.ragdoll.is_some() {
                    pose.set_hips_travel(pose.hips_travel() + root * (1.0 / hip_height_m));
                }
                poses.push(pose);
            }
        }
    }

    let world_grounded = walk.is_some() || request.ragdoll.is_some();
    let planted = if world_grounded {
        None
    } else {
        walker.as_ref().and_then(|walker| walker.planted_speed)
    };
    let frames = export_frames(&request.label, frame_s, &poses, planted, false)?;
    let backend = match request.ragdoll.map(|spec| spec.backend) {
        Some(BackendSpec::Rapier) => "Rapier3D",
        Some(BackendSpec::Xpbd) => "XPBD",
        None => "df-anim",
    };
    Ok(build_preview_output(
        PreviewMeta {
            request,
            backend,
            world_grounded,
            feet_planted: walk.is_some() && procedural.is_none(),
            frame_count,
            frame_s,
        },
        frames,
        PreviewTracks::Standard {
            reflex_track,
            footsteps: serialize_footsteps(procedural.as_ref()),
            pace_track: serialize_pace_track(
                procedural.as_ref(),
                request.paces.is_some(),
                frame_count,
                frame_s,
            ),
        },
    ))
}
