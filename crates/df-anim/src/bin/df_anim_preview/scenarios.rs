use crate::spec::{
    AttackSpec, BackendSpec, BlastSpec, BodySpec, DefenseSpec, DownSpec, LayerSpec, LocomotionSpec,
    MaskSpec, ModeSpec, MotionSpec, PostureSpec, PreviewRequest, RagdollModeSpec, RagdollSpec,
    ReflexSpec, SpellSpec, TerrainSpec, WalkSpec, default_fps, default_height, stiffness,
};

/// The built-in scenarios, as the Rig Explorer lists them.
pub(crate) const SCENARIOS: [&str; 10] = [
    "crouch_walk_slash",
    "walk_ramp",
    "climb_stairs",
    "ragdoll_knockback",
    "ragdoll_defend",
    "ragdoll_collapse",
    "ragdoll_blast",
    "ragdoll_stagger",
    "synth_parry_riposte",
    "synth_spell_walk",
];

pub(crate) fn layer(name: &str, motion: MotionSpec) -> LayerSpec {
    LayerSpec {
        name: name.to_owned(),
        motion,
        mode: ModeSpec::Override,
        mask: MaskSpec::FullBody,
        weight: 1.0,
        start_s: 0.0,
        sync_group: None,
        weapon: None,
        tempo: None,
        retime: None,
    }
}

fn walk_layer() -> LayerSpec {
    layer(
        "walk",
        MotionSpec::Locomotion {
            style: LocomotionSpec::Walk,
        },
    )
}

fn ragdoll_request(
    label: &str,
    summary: &str,
    duration_s: f32,
    ragdoll: RagdollSpec,
    hold: bool,
) -> PreviewRequest {
    PreviewRequest {
        label: label.to_owned(),
        summary: summary.to_owned(),
        fps: default_fps(),
        duration_s,
        height_m: default_height(),
        hip_height_m: None,
        terrain: TerrainSpec::Flat,
        layers: vec![layer("guard", MotionSpec::IdleGuard)],
        clip: None,
        start_pose: None,
        walk: None,
        machine: None,
        paces: None,
        ragdoll: Some(ragdoll),
        hold,
    }
}

pub(crate) fn ragdoll_spec(mode: RagdollModeSpec) -> RagdollSpec {
    RagdollSpec {
        backend: BackendSpec::Rapier,
        mode,
        start_s: 0.4,
        body: BodySpec::Chest,
        impulse_ns: [0.0; 3],
        blast: None,
        motor_stiffness: stiffness(),
        reflex: ReflexSpec::Off,
        once_down: DownSpec::CoverUp,
    }
}

/// The preset request of built-in scenario `name`.
pub(crate) fn scenario(name: &str) -> Option<PreviewRequest> {
    let plain =
        |label: &str, summary: &str, duration_s: f32, layers: Vec<LayerSpec>| PreviewRequest {
            label: label.to_owned(),
            summary: summary.to_owned(),
            fps: default_fps(),
            duration_s,
            height_m: default_height(),
            hip_height_m: None,
            terrain: TerrainSpec::Flat,
            layers,
            clip: None,
            start_pose: None,
            walk: None,
            machine: None,
            paces: None,
            ragdoll: None,
            hold: false,
        };
    Some(match name {
        "crouch_walk_slash" => plain(
            "Crouch walk + slash",
            "Walk gait, an additive crouch over it and a horizontal slash on the feathered \
             upper body",
            2.4,
            vec![
                walk_layer(),
                LayerSpec {
                    mode: ModeSpec::Additive,
                    ..layer(
                        "crouch",
                        MotionSpec::Posture {
                            posture: PostureSpec::Crouched,
                        },
                    )
                },
                LayerSpec {
                    mask: MaskSpec::FeatheredUpper,
                    start_s: 0.5,
                    ..layer(
                        "slash",
                        MotionSpec::Attack {
                            style: AttackSpec::HorizontalSlash,
                        },
                    )
                },
            ],
        ),
        "walk_ramp" => PreviewRequest {
            terrain: TerrainSpec::Ramp { slope_deg: 15.0 },
            walk: Some(WalkSpec {
                start_xz: [0.0, -0.6],
                distance_m: None,
            }),
            ..plain(
                "Walk up a 15 degree ramp",
                "Walk gait with foot placement: planted feet lock, ankles tilt to the slope \
                 and the pelvis drops to the lower foot",
                2.6,
                vec![walk_layer()],
            )
        },
        "climb_stairs" => PreviewRequest {
            terrain: TerrainSpec::Stairs {
                rise_m: 0.2,
                tread_m: 0.32,
                step_count: 6,
            },
            walk: Some(WalkSpec {
                start_xz: [0.0, -0.6],
                distance_m: None,
            }),
            ..plain(
                "Climb 0.20 m stairs",
                "Walk gait with foot placement on 0.20 m rises and 0.32 m treads: swing \
                 feet clear the risers, knees stay forward",
                4.0,
                vec![walk_layer()],
            )
        },
        "ragdoll_knockback" => ragdoll_request(
            "Ragdoll knockback",
            "A blow to the chest throws the body backwards (Rapier capsules and limited \
             joints)",
            3.0,
            RagdollSpec {
                impulse_ns: [0.0, 15.0, -140.0],
                ..ragdoll_spec(RagdollModeSpec::Knockback)
            },
            true,
        ),
        "ragdoll_defend" => ragdoll_request(
            "Ragdoll defend",
            "A blow to the chest: stunned, the figure covers its head, throws its arms back \
             to break the fall, then curls up on the ground (Rapier muscles)",
            4.0,
            RagdollSpec {
                impulse_ns: [0.0, 15.0, -140.0],
                reflex: ReflexSpec::Defend,
                ..ragdoll_spec(RagdollModeSpec::Knockback)
            },
            true,
        ),
        "ragdoll_collapse" => ragdoll_request(
            "Ragdoll collapse",
            "Passing out: the joints go slack and the body crumples at the knees",
            3.4,
            ragdoll_spec(RagdollModeSpec::Collapse),
            true,
        ),
        "ragdoll_blast" => ragdoll_request(
            "Ragdoll blast",
            "A radial blast in front of the figure throws it back and up",
            3.0,
            RagdollSpec {
                blast: Some(BlastSpec {
                    origin: [0.0, 0.6, 1.0],
                    strength_ns: 14.0,
                    radius_m: 3.0,
                }),
                ..ragdoll_spec(RagdollModeSpec::Blast)
            },
            true,
        ),
        "ragdoll_stagger" => ragdoll_request(
            "Ragdoll stagger",
            "Active stagger: the legs hold while motors pull the struck upper body back \
             to its guard",
            2.4,
            RagdollSpec {
                impulse_ns: [0.0, 0.0, -30.0],
                ..ragdoll_spec(RagdollModeSpec::Stagger)
            },
            false,
        ),
        "synth_parry_riposte" => plain(
            "Parry into riposte",
            "A synthesized parry, then an inertialized switch into a lunging thrust",
            2.4,
            vec![
                layer(
                    "parry",
                    MotionSpec::Defense {
                        style: DefenseSpec::Parry,
                        flinch_dir: None,
                    },
                ),
                LayerSpec {
                    mode: ModeSpec::Inertialized { blend_s: 0.2 },
                    start_s: 0.7,
                    ..layer(
                        "riposte",
                        MotionSpec::Attack {
                            style: AttackSpec::LungingThrust,
                        },
                    )
                },
            ],
        ),
        "synth_spell_walk" => plain(
            "Walk + spell",
            "Walk gait with an arcane bolt cast on the feathered upper body",
            2.4,
            vec![
                walk_layer(),
                LayerSpec {
                    mask: MaskSpec::FeatheredUpper,
                    start_s: 0.3,
                    ..layer(
                        "cast",
                        MotionSpec::Spell {
                            style: SpellSpec::ArcaneBolt,
                        },
                    )
                },
            ],
        ),
        _ => return None,
    })
}
