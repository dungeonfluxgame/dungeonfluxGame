//! `df_anim_preview`: renders a df-anim request to standard-skeleton frames for the Rig
//! Explorer. Native only.
//!
//! ```text
//! df_anim_preview --scenario <name> [--height <m>]
//!     [--rig <glb> --skeletons <json> [--convention <name>]]
//! df_anim_preview [--height <m>] [--rig ...] < request.json
//! df_anim_preview --list
//! ```
//!
//! A request (stdin JSON, or a built-in scenario, which is a preset request) names mixer layers
//! of synthesized motions (blend mode, bone mask, weight, start, sync group, optional
//! impact-locked retime), a terrain, an optional walk across it with foot placement (which
//! needs a rig: `--rig` and `--skeletons`) and an optional ragdoll take-over (backend, and
//! mode `collapse`, `knockback`, `blast` or `stagger`, and for collapse, knockback and blast on
//! Rapier the protective `reflex`: `off`, `defend`, `guard`, `brace` or `curl`, and for `defend`
//! what it does `once_down`: `cover_up`, `writhe` or `black_out`). A `machine` request may name
//! df-anim's motion database in place of inline clips (`machine.database`: the index file's
//! path and a weapon class), whose guard and gaits it then stands and travels by, and whose
//! clips its cues ask for by `motion` (a move key and, for a directed move, a direction; the
//! track's `fit` says which form was asked, `whole_body` or `overlay`). A `duel` request (see
//! the crate's README, "The duel request") renders two figures who attack each other in turn,
//! every attack answered by a defence timed to it. In place of layers a request may hold a
//! `start_pose` (a standard frame, plus the frame `previous_s` before it for velocity) so a
//! ragdoll takes over mid-animation from the viewer's frame. The answer is one JSON object:
//! `label`, `summary`, `backend`, `terrain`, `world_grounded`, `hold`, `fps`, `duration_s`,
//! `reflex_track` (each change of what the ragdoll's muscles do: `{"t_s", "action"}`),
//! `machine_track` (a machine request's log: each ask `{"t_s", "asked", "outcome"}` with the
//! combat move's `group`, each change of state `{"t_s", "travel", "action", "released",
//! "off_feet"}`, and each ragdoll hand-over `{"t_s", "ragdoll"}`; empty otherwise),
//! `combat_moves` (with a machine's `combat`: every move of df-anim's catalog, `{"id",
//! "group"}`; null otherwise),
//! `footsteps` (where a walk's planned soles stand: `{"left", "heel", "tip", "contact_s",
//! "lift_s"}`, empty when the walk is not footstep-planned), `pace_track` (a paced walk's
//! speed and pace at each frame: `{"t_s", "speed_m_s", "pace"}`, empty otherwise) and
//! `frames` (each `{"rotations": [[x, y, z, w]; 22], "hips_travel": [x, y, z]}`, validated
//! through df-rig's clip format). `--height` is the figure's standing height in metres; its
//! hip height is 0.53 of it.

#[cfg(not(target_arch = "wasm32"))]
fn main() -> std::process::ExitCode {
    preview::main()
}

#[cfg(target_arch = "wasm32")]
fn main() {}

#[cfg(not(target_arch = "wasm32"))]
mod preview {
    use std::io::Read;
    use std::process::ExitCode;

    use df_anim::{
        ActOutcome, ActionBody, AnimError, AnimKind, AnimLayer, AnimMixer, AttackLine, AttackStyle,
        BodyProportions, BodyRest, BoneMask, ClipPlayback, CombatCatalog, CombatGroup, CombatMove,
        DefenceKind, DefenseStyle, DownReaction, FlatSurface, FootPhases, FootPlacementConfig,
        FootPlacementEngine, FootPlacementFrame, GaitCycle, GaitMove, GaitPace, GaitPacer,
        GaitPacerConfig, Handedness, LayerBlendMode, LayerEnvelope, LayerSource, LocomotionStyle,
        MotionAction, MotionAnswer, MotionDatabase, MotionDefence, MotionDirection, MotionFamily,
        MotionFit, MotionKind, MotionMachine, MotionMachineConfig, MotionMove, PaceCue, PaceLevel,
        PacePlan, Posture, ProceduralGait, ProceduralGaitSpec, RagdollBackend, RagdollBody,
        RagdollMode, RagdollPose, RagdollRecovery, RagdollReflex, RagdollSetup, RagdollSolver,
        RampSurface, RetimeSpec, SpellStyle, StairSurface, SynthRequest, TerrainSurface, TimeWarp,
        TravelState, UnevenSurface, WeaponMove, WeightClass, clip_from_poses, create_ragdoll,
        foot_phases_of_poses, synth_pose, synthesize,
    };
    use df_rig::{
        Conventions, Mat4, Quat, Rig, RigProfile, RiggedModel, StandardBone, StandardClip,
        StandardPose, Transform, Vec3, WeaponClass,
    };
    use serde::{Deserialize, Serialize};
    use serde_json::{Value, json};

    /// A figure's hip height as a share of its standing height.
    const HIP_SHARE_OF_HEIGHT: f32 = 0.53;

    pub fn main() -> ExitCode {
        match run_cli(std::env::args().skip(1).collect()) {
            Ok(output) => {
                println!("{output}");
                ExitCode::SUCCESS
            }
            Err(message) => {
                eprintln!("df_anim_preview: {message}");
                ExitCode::FAILURE
            }
        }
    }

    /// Command-line options.
    #[derive(Default)]
    struct Options {
        scenario: Option<String>,
        height_m: Option<f32>,
        rig_glb: Option<String>,
        skeletons: Option<String>,
        convention: Option<String>,
        list: bool,
    }

    fn parse_options(args: Vec<String>) -> Result<Options, String> {
        let mut options = Options::default();
        let mut args = args.into_iter();
        while let Some(flag) = args.next() {
            let mut value = || args.next().ok_or_else(|| format!("{flag} needs a value"));
            match flag.as_str() {
                "--scenario" => options.scenario = Some(value()?),
                "--height" => {
                    let text = value()?;
                    let height = text
                        .parse::<f32>()
                        .ok()
                        .filter(|height| height.is_finite() && *height > 0.1)
                        .ok_or_else(|| format!("--height {text} is not a height in metres"))?;
                    options.height_m = Some(height);
                }
                "--rig" => options.rig_glb = Some(value()?),
                "--skeletons" => options.skeletons = Some(value()?),
                "--convention" => options.convention = Some(value()?),
                "--list" => options.list = true,
                other => return Err(format!("unknown argument {other}")),
            }
        }
        Ok(options)
    }

    fn run_cli(args: Vec<String>) -> Result<String, String> {
        let options = parse_options(args)?;
        if options.list {
            return Ok(Value::from(SCENARIOS.to_vec()).to_string());
        }
        let request = match &options.scenario {
            Some(name) => StdinRequest::Preview(Box::new(scenario(name).ok_or_else(|| {
                format!("unknown scenario {name}; one of {}", SCENARIOS.join(", "))
            })?)),
            None => {
                let mut text = String::new();
                std::io::stdin()
                    .read_to_string(&mut text)
                    .map_err(|error| format!("reading stdin: {error}"))?;
                parse_stdin(&text).map_err(|error| error.to_string())?
            }
        };
        let convention = options.convention.as_deref().unwrap_or("mixamo");
        let rig = match (&options.rig_glb, &options.skeletons) {
            (Some(glb), Some(skeletons)) => Some(load_rig(glb, skeletons, convention)?),
            (None, _) => None,
            (Some(_), None) => return Err("--rig and --skeletons go together".to_owned()),
        };
        match request {
            StdinRequest::Preview(mut request) => {
                if options.skeletons.is_some() && rig.is_none() {
                    return Err("--rig and --skeletons go together".to_owned());
                }
                if let Some(height_m) = options.height_m {
                    request.height_m = height_m;
                }
                render(&request, rig.as_ref()).map(|output| output.to_string())
            }
            StdinRequest::Duel(duel) => {
                // A figure's own rig is read by the command line's skeleton table.
                let own = |figure: &DuelFigureSpec| match (&figure.rig, &options.skeletons) {
                    (Some(glb), Some(skeletons)) => load_rig(glb, skeletons, convention).map(Some),
                    (Some(_), None) => Err("duel.figures: a rig needs --skeletons".to_owned()),
                    (None, _) => Ok(None),
                };
                let rigs = [own(&duel.figures[0])?.or(rig), own(&duel.figures[1])?];
                render_duel(&duel, [rigs[0].as_ref(), rigs[1].as_ref()])
                    .map(|output| output.to_string())
            }
        }
    }

    fn load_rig(glb: &str, skeletons: &str, convention: &str) -> Result<(Rig, RigProfile), String> {
        let bytes = std::fs::read(glb).map_err(|error| format!("reading {glb}: {error}"))?;
        let rig = RiggedModel::from_glb(&bytes)
            .map_err(|error| format!("{glb}: {error}"))?
            .rig;
        let table =
            std::fs::read(skeletons).map_err(|error| format!("reading {skeletons}: {error}"))?;
        let conventions =
            Conventions::from_json(&table).map_err(|error| format!("{skeletons}: {error}"))?;
        let convention = conventions
            .get(convention)
            .map_err(|error| format!("{skeletons}: {error}"))?;
        let profile =
            RigProfile::new(&rig, convention).map_err(|error| format!("{glb}: {error}"))?;
        Ok((rig, profile))
    }

    impl PreviewRequest {
        /// The figure's standing hip height, in metres.
        fn hip_height_m(&self) -> f32 {
            self.hip_height_m
                .filter(|height| height.is_finite() && *height > 0.0)
                .unwrap_or(self.height_m * HIP_SHARE_OF_HEIGHT)
        }
    }

    /// Parses a stdin request, reporting where malformed JSON breaks.
    pub(crate) fn parse_request(text: &str) -> Result<PreviewRequest, AnimError> {
        serde_json::from_str(text).map_err(|error| AnimError::InvalidPreviewRequest {
            line: error.line(),
            column: error.column(),
        })
    }

    /// What stdin asks for: an ordinary request, or a duel of two figures.
    #[derive(Debug, Clone, PartialEq)]
    pub(crate) enum StdinRequest {
        Preview(Box<PreviewRequest>),
        Duel(Box<DuelSpec>),
    }

    /// Parses stdin: a JSON object with a `duel` key is a duel request, any other an ordinary
    /// one. Malformed JSON is reported where it breaks.
    pub(crate) fn parse_stdin(text: &str) -> Result<StdinRequest, AnimError> {
        /// Only whether the object has a `duel` key.
        #[derive(Deserialize)]
        struct Peek {
            #[serde(default)]
            duel: Option<serde::de::IgnoredAny>,
        }
        let invalid = |error: serde_json::Error| AnimError::InvalidPreviewRequest {
            line: error.line(),
            column: error.column(),
        };
        if serde_json::from_str::<Peek>(text).is_ok_and(|peek| peek.duel.is_some()) {
            let request: DuelRequest = serde_json::from_str(text).map_err(invalid)?;
            return Ok(StdinRequest::Duel(Box::new(request.duel)));
        }
        parse_request(text).map(|request| StdinRequest::Preview(Box::new(request)))
    }

    /// A duel request: `{"duel": {...}}` and nothing else.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct DuelRequest {
        duel: DuelSpec,
    }

    /// Two figures on guard who attack each other in turn, each attack answered by a defence
    /// whose evasion peaks as the blow lands (df-anim's `MotionDatabase::answers_to`).
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub(crate) struct DuelSpec {
        /// The motion database both play from; each figure names its own weapon class.
        pub database: DatabaseSpec,
        pub figures: [DuelFigureSpec; 2],
        /// How far apart the figures stand, in metres, for the viewer to place the second;
        /// left out, the shorter of their reaches, so a blow would land if not answered.
        #[serde(default)]
        pub distance_m: Option<f32>,
        /// Which take of each attack and defence to play (df-anim's
        /// `MotionDatabase::answer`): 0, the best, when left out.
        #[serde(default)]
        pub variation: u64,
        /// The attacks in turn; left out, each figure attacks with every attack its weapon
        /// class has clips of its own for, turn about, each one dodged.
        #[serde(default)]
        pub exchanges: Option<Vec<ExchangeSpec>>,
        #[serde(default = "default_fps")]
        pub fps: f32,
    }

    /// One of a duel's figures. Its body is `rig`'s (a GLB path), else for the first figure
    /// the command line's `--rig`, else standard proportions at its hip height.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub(crate) struct DuelFigureSpec {
        pub height_m: f32,
        pub hip_height_m: f32,
        /// df-rig weapon class key.
        pub weapon_class: String,
        #[serde(default)]
        pub rig: Option<String>,
        #[serde(default)]
        pub left_handed: bool,
    }

    /// One attack of a duel and how the other figure answers it.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub(crate) struct ExchangeSpec {
        /// Which figure attacks: 0 or 1.
        pub attacker: usize,
        /// The attack's key (df-anim's `MotionMove::key`).
        #[serde(rename = "move")]
        pub motion: String,
        pub answer: DefenceSpec,
        /// The answering defence's key, to pick one; left out, the defender takes the answers
        /// of the kind asked in turn.
        #[serde(default)]
        pub defence: Option<String>,
    }

    /// What to render.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub(crate) struct PreviewRequest {
        pub label: String,
        #[serde(default)]
        pub summary: String,
        #[serde(default = "default_fps")]
        pub fps: f32,
        pub duration_s: f32,
        #[serde(default = "default_height")]
        pub height_m: f32,
        /// The figure's standing hip height, in metres, when the caller has measured it (the
        /// viewer's model); otherwise a usual share of `height_m`.
        #[serde(default)]
        pub hip_height_m: Option<f32>,
        #[serde(default)]
        pub terrain: TerrainSpec,
        /// The mixer's layers; empty when `start_pose` or `clip` gives the motion instead.
        #[serde(default)]
        pub layers: Vec<LayerSpec>,
        /// A standard clip record (df-rig's clip format, such as an imported walk) played
        /// looping in place of the layers. Walking it reads its foot phases from the clip.
        #[serde(default)]
        pub clip: Option<Value>,
        /// Hold this pose (the viewer's frame on screen) in place of the layers, so a ragdoll
        /// takes over mid-animation from exactly what is shown.
        #[serde(default)]
        pub start_pose: Option<StartPoseSpec>,
        /// Walk across the terrain with foot placement (needs a rig).
        #[serde(default)]
        pub walk: Option<WalkSpec>,
        /// Drive df-anim's motion machine (stand, walk, run and actions over them) by a script,
        /// in place of the layers; with `walk` the figure travels at the machine's speed.
        #[serde(default)]
        pub machine: Option<MachineSpec>,
        /// Walk `walk.distance_m` from a stand to a stand through paces (levels of `clip`, the
        /// walk, and of this spec's run), on planned footsteps. Needs `clip` and `walk`.
        #[serde(default)]
        pub paces: Option<PacesSpec>,
        #[serde(default)]
        pub ragdoll: Option<RagdollSpec>,
        /// Whether the viewer should hold the last frame.
        #[serde(default)]
        pub hold: bool,
    }

    fn default_fps() -> f32 {
        30.0
    }

    fn default_height() -> f32 {
        1.8
    }

    fn one() -> f32 {
        1.0
    }

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
    #[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
    pub(crate) enum TerrainSpec {
        #[default]
        Flat,
        Ramp {
            slope_deg: f32,
        },
        Stairs {
            rise_m: f32,
            tread_m: f32,
            step_count: u32,
        },
        Uneven {
            amplitude_m: f32,
            wavelength_m: f32,
            seed: u64,
        },
    }

    impl TerrainSpec {
        fn surface(&self) -> Box<dyn TerrainSurface> {
            match *self {
                Self::Flat => Box::new(FlatSurface { height_y_m: 0.0 }),
                Self::Ramp { slope_deg } => Box::new(RampSurface {
                    slope_rad: slope_deg.to_radians(),
                    yaw_rad: 0.0,
                }),
                Self::Stairs {
                    rise_m,
                    tread_m,
                    step_count,
                } => Box::new(StairSurface {
                    step_height_m: rise_m,
                    tread_depth_m: tread_m,
                    yaw_rad: 0.0,
                    step_count,
                }),
                Self::Uneven {
                    amplitude_m,
                    wavelength_m,
                    seed,
                } => Box::new(UnevenSurface {
                    amplitude_m,
                    wavelength_m,
                    seed,
                }),
            }
        }

        fn label(&self) -> String {
            match self {
                Self::Flat => "flat".to_owned(),
                Self::Ramp { slope_deg } => format!("ramp{}", slope_deg.round()),
                Self::Stairs { .. } => "stairs".to_owned(),
                Self::Uneven { .. } => "uneven".to_owned(),
            }
        }

        /// The root's height over `(x, z)`: stairs are averaged over a tread so it climbs
        /// smoothly.
        fn root_height(&self, surface: &dyn TerrainSurface, x: f32, z: f32) -> f32 {
            match *self {
                Self::Stairs { tread_m, .. } => {
                    (-3..=3)
                        .map(|step| {
                            surface
                                .sample(x, z + step as f32 * tread_m / 6.0)
                                .height_y_m
                        })
                        .sum::<f32>()
                        / 7.0
                }
                _ => surface.sample(x, z).height_y_m,
            }
        }
    }

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub(crate) struct LayerSpec {
        pub name: String,
        pub motion: MotionSpec,
        #[serde(default)]
        pub mode: ModeSpec,
        #[serde(default)]
        pub mask: MaskSpec,
        #[serde(default = "one")]
        pub weight: f32,
        #[serde(default)]
        pub start_s: f32,
        #[serde(default)]
        pub sync_group: Option<u32>,
        /// df-rig weapon class key (such as `one_handed_blade`).
        #[serde(default)]
        pub weapon: Option<String>,
        #[serde(default)]
        pub tempo: Option<f32>,
        #[serde(default)]
        pub retime: Option<RetimeJson>,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
    #[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
    pub(crate) enum MotionSpec {
        IdleGuard,
        Locomotion {
            style: LocomotionSpec,
        },
        Posture {
            posture: PostureSpec,
        },
        Attack {
            style: AttackSpec,
        },
        Spell {
            style: SpellSpec,
        },
        Defense {
            style: DefenseSpec,
            #[serde(default)]
            flinch_dir: Option<[f32; 2]>,
        },
        LookAt {
            target_dir: [f32; 3],
        },
    }

    impl MotionSpec {
        fn kind(self) -> AnimKind {
            match self {
                Self::IdleGuard => AnimKind::IdleGuard,
                Self::Locomotion { style } => AnimKind::Locomotion(style.into()),
                Self::Posture { posture } => AnimKind::PostureBias(posture.into()),
                Self::Attack { style } => AnimKind::Attack(style.into()),
                Self::Spell { style } => AnimKind::SpellCast(style.into()),
                Self::Defense { style, flinch_dir } => {
                    AnimKind::DefenseAndReaction(style.with_flinch(flinch_dir))
                }
                Self::LookAt { target_dir } => AnimKind::LookAt {
                    target_dir_local: Vec3::from_array(target_dir),
                },
            }
        }
    }

    /// Mirrors of the synthesizer's styles with JSON names.
    macro_rules! json_enum {
        ($name:ident => $target:ty { $($variant:ident),+ $(,)? }) => {
            #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
            #[serde(rename_all = "snake_case")]
            pub(crate) enum $name {
                $($variant),+
            }

            impl From<$name> for $target {
                fn from(value: $name) -> Self {
                    match value {
                        $($name::$variant => <$target>::$variant),+
                    }
                }
            }
        };
    }

    json_enum!(LocomotionSpec => LocomotionStyle {
        Walk, Jog, Sprint, Sneak, HeavyStride, WoundedLimp, CrouchWalk,
    });
    json_enum!(PostureSpec => Posture { Standing, Crouched, Sneaking, Prone });
    json_enum!(AttackSpec => AttackStyle {
        HorizontalSlash, OverheadCleave, LungingThrust, DualFlurry, ShieldBash, BowDrawLoose,
        CrossbowAimFire, ThrowWeapon,
    });
    json_enum!(SpellSpec => SpellStyle {
        ArcaneBolt, DivineSmite, ChannelAura, HealHands, BardInspire,
    });
    json_enum!(WeightSpec => WeightClass { Light, Medium, Heavy });
    json_enum!(BackendSpec => RagdollBackend { Rapier, Xpbd });
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub(crate) enum ReflexSpec {
        Off,
        Defend,
        Guard,
        Brace,
        Curl,
    }
    json_enum!(DownSpec => DownReaction { CoverUp, Writhe, BlackOut });

    impl RagdollSpec {
        /// The reflexes the request asks for; `once_down` only shapes `defend`.
        fn reflex(&self) -> Result<RagdollReflex, String> {
            Ok(match self.reflex {
                ReflexSpec::Defend => RagdollReflex::Defend {
                    once_down: self.once_down.into(),
                },
                _ if self.once_down != DownSpec::CoverUp => {
                    return Err("once_down only applies to the defend reflex".to_owned());
                }
                ReflexSpec::Off => RagdollReflex::Off,
                ReflexSpec::Guard => RagdollReflex::Guard,
                ReflexSpec::Brace => RagdollReflex::Brace,
                ReflexSpec::Curl => RagdollReflex::Curl,
            })
        }
    }
    json_enum!(BodySpec => RagdollBody {
        Hips, Spine, Chest, Head, LeftUpperArm, LeftLowerArm, LeftHand, RightUpperArm,
        RightLowerArm, RightHand, LeftUpperLeg, LeftLowerLeg, LeftFoot, RightUpperLeg,
        RightLowerLeg, RightFoot,
    });

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub(crate) enum DefenseSpec {
        Parry,
        ShieldBlock,
        SidestepDodge,
        DirectionalFlinch,
        Collapse,
        GetUpFromProne,
        VictoryCelebrate,
    }

    impl DefenseSpec {
        fn with_flinch(self, flinch_dir: Option<[f32; 2]>) -> DefenseStyle {
            match self {
                Self::Parry => DefenseStyle::Parry,
                Self::ShieldBlock => DefenseStyle::ShieldBlock,
                Self::SidestepDodge => DefenseStyle::SidestepDodge,
                Self::DirectionalFlinch => DefenseStyle::DirectionalFlinch {
                    dir_xz: flinch_dir.unwrap_or([0.0, -1.0]),
                },
                Self::Collapse => DefenseStyle::Collapse,
                Self::GetUpFromProne => DefenseStyle::GetUpFromProne,
                Self::VictoryCelebrate => DefenseStyle::VictoryCelebrate,
            }
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
    #[serde(rename_all = "snake_case")]
    pub(crate) enum ModeSpec {
        #[default]
        Override,
        Additive,
        Inertialized {
            blend_s: f32,
        },
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
    #[serde(rename_all = "snake_case")]
    pub(crate) enum MaskSpec {
        #[default]
        FullBody,
        LowerBody,
        UpperBody,
        FeatheredUpper,
        LeftArm,
        RightArm,
        SpineAndHead,
        HeadOnly,
        LegsOnly,
    }

    impl MaskSpec {
        fn mask(self) -> BoneMask {
            match self {
                Self::FullBody => BoneMask::FULL_BODY,
                Self::LowerBody => BoneMask::LOWER_BODY,
                Self::UpperBody => BoneMask::UPPER_BODY,
                Self::FeatheredUpper => BoneMask::FEATHERED_UPPER,
                Self::LeftArm => BoneMask::LEFT_ARM,
                Self::RightArm => BoneMask::RIGHT_ARM,
                Self::SpineAndHead => BoneMask::SPINE_AND_HEAD,
                Self::HeadOnly => BoneMask::HEAD_ONLY,
                Self::LegsOnly => BoneMask::LEGS_ONLY,
            }
        }
    }

    /// Retimes an action to `target_duration_s`, its impact landing at `target_impact_s`.
    #[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub(crate) struct RetimeJson {
        pub target_duration_s: f32,
        #[serde(default)]
        pub target_impact_s: Option<f32>,
        #[serde(default = "medium")]
        pub weight_class: WeightSpec,
    }

    fn medium() -> WeightSpec {
        WeightSpec::Medium
    }

    /// Walks the figure across the terrain from `start_xz` along +z at its gait's speed.
    #[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub(crate) struct WalkSpec {
        #[serde(default)]
        pub start_xz: [f32; 2],
        /// How far to walk, in metres: a planned gait then runs as long as that takes (at most
        /// `duration_s`). Without it the figure walks for `duration_s`.
        #[serde(default)]
        pub distance_m: Option<f32>,
    }

    /// A motion machine and what is asked of it when. Clips are standard clip records.
    #[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub(crate) struct MachineSpec {
        /// The looping stance; left out with `combat`, whose guard is then the stance, or
        /// with `database`, which builds the whole machine for its weapon class.
        #[serde(default)]
        pub stand: Value,
        /// The looping walks and runs (the slowest is the walk); left out with `database`.
        #[serde(default)]
        pub gaits: Vec<Value>,
        #[serde(default)]
        pub actions: Vec<MachineActionSpec>,
        /// df-anim's combat catalog, for cues that name a `combat_move` or `recover`.
        #[serde(default)]
        pub combat: Option<CombatSpec>,
        /// df-anim's motion database, for cues that name a `motion`.
        #[serde(default)]
        pub database: Option<DatabaseSpec>,
        #[serde(default)]
        pub script: Vec<MachineCueSpec>,
    }

    /// The motion database a machine plays from (df-anim's `MotionDatabase`).
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub(crate) struct DatabaseSpec {
        /// The index file (`motions.json`); its clip files are read from beside it.
        pub index: String,
        /// df-rig weapon class key; left out, only the clips for any weapon play.
        #[serde(default)]
        pub weapon_class: Option<String>,
    }

    /// A move of the motion database: its key (df-anim's `MotionMove::key`: a combat, weapon,
    /// dance, taunt or spell move's), or its family's key (df-anim's `MotionFamily::key`:
    /// `strike`, `block`, `flinch`, `stagger`, `kick`) with a `direction`.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub(crate) struct MotionCueSpec {
        #[serde(rename = "move")]
        pub motion: String,
        #[serde(default)]
        pub direction: Option<DirectionSpec>,
        /// Which take of the move to play (df-anim's `MotionDatabase::answer`): 0, the best,
        /// when left out; a number past the last take wraps.
        #[serde(default)]
        pub variant: u64,
        /// Play the move's looping form (a dance has one) until a later cue's `release_hold`.
        #[serde(default, rename = "loop")]
        pub looped: bool,
    }

    impl MotionCueSpec {
        fn motion(&self) -> Option<MotionMove> {
            match self.direction {
                Some(direction) => {
                    MotionMove::directed(MotionFamily::from_key(&self.motion)?, direction.into())
                }
                None => MotionMove::from_key(&self.motion),
            }
        }
    }

    json_enum!(DefenceSpec => DefenceKind { Dodge, Parry });

    json_enum!(DirectionSpec => MotionDirection {
        LeftToRight, RightToLeft, Down, Up, High, Front, Low, Back, Left, Right, Round,
    });

    /// The figure a combat catalog is synthesized for (df-anim's `CombatCatalog`).
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub(crate) struct CombatSpec {
        /// df-rig weapon class key (such as `two_handed_blade`); a one-handed blade when left
        /// out.
        #[serde(default)]
        pub weapon: Option<String>,
        #[serde(default)]
        pub left_handed: bool,
        #[serde(default = "medium")]
        pub weight: WeightSpec,
        /// Play every move of a group in turn, each from where the last left the body (through
        /// the fall or get-up between them), before the script's own cues; the request then
        /// lasts as long as that takes.
        #[serde(default)]
        pub showcase: Option<ShowcaseSpec>,
        /// Combat move ids to play in turn the same way (after a showcase's own).
        #[serde(default)]
        pub moves: Vec<String>,
    }

    /// Which moves a showcase plays: one of df-anim's combat groups, the ragdoll hand-overs
    /// and recoveries, or every move.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub(crate) enum ShowcaseSpec {
        Attack,
        Spell,
        Defense,
        Reaction,
        Down,
        Utility,
        Ragdoll,
        All,
    }

    /// A push that hands the figure to a ragdoll (Rapier, knocked back) from the machine's
    /// last two frames.
    #[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub(crate) struct PushSpec {
        #[serde(default = "chest")]
        pub body: BodySpec,
        #[serde(default)]
        pub impulse_ns: [f32; 3],
    }

    /// An action the script may ask for by `id` (df-anim's `MotionAction`).
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub(crate) struct MachineActionSpec {
        pub id: String,
        pub clip: Value,
        #[serde(default = "one")]
        pub rate: f32,
        #[serde(default = "first_priority")]
        pub priority: u8,
        /// Takes the legs even while the figure moves (a fall).
        #[serde(default)]
        pub whole_body: bool,
        #[serde(default)]
        pub release_s: Option<f32>,
        #[serde(default)]
        pub hold: bool,
    }

    fn first_priority() -> u8 {
        1
    }

    /// What is asked of the machine `t_s` seconds in.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub(crate) struct MachineCueSpec {
        pub t_s: f32,
        /// Travel at the stance's, the walk's or the fastest run's speed from now.
        #[serde(default)]
        pub travel: Option<TravelSpec>,
        /// Travel at this share of the fastest run's speed from now (a faster or slower run).
        #[serde(default)]
        pub run_share: Option<f32>,
        /// Ask for the action of this id.
        #[serde(default)]
        pub act: Option<String>,
        /// Ask for the combat move of this id (df-anim's `CombatMove::id`); needs `combat`.
        #[serde(default)]
        pub combat_move: Option<String>,
        /// Ask for this move of the motion database: whole-body at a stand, its overlay form
        /// while the figure is asked to travel. Needs `database`.
        #[serde(default)]
        pub motion: Option<MotionCueSpec>,
        #[serde(default)]
        pub release_hold: bool,
        /// Hand the figure to a ragdoll, pushed so.
        #[serde(default)]
        pub ragdoll: Option<PushSpec>,
        /// Take the figure back from the ragdoll: it gets up from where the body came to
        /// rest, by the catalog's matching get-up. Needs `combat`.
        #[serde(default)]
        pub recover: bool,
    }

    /// The paces of a walk from a stand to a stand (df-anim's `PacePlan`): the run and the
    /// stance are standard clip records (the stance's first frame is the standing pose).
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub(crate) struct PacesSpec {
        pub run: Value,
        pub stand: Value,
        pub cues: Vec<PaceCueSpec>,
        /// Metres a second squared; df-anim's usual ones when left out.
        #[serde(default)]
        pub acceleration_m_s2: Option<f32>,
        #[serde(default)]
        pub deceleration_m_s2: Option<f32>,
    }

    /// From `at_m` along the way on, the figure goes at `pace`.
    #[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub(crate) struct PaceCueSpec {
        pub at_m: f32,
        pub pace: PaceSpec,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub(crate) enum PaceSpec {
        Walk1,
        Walk2,
        Walk3,
        Run1,
        Run2,
        Run3,
    }

    impl PaceSpec {
        fn level(self) -> PaceLevel {
            match self {
                Self::Walk1 => PaceLevel::Walk1,
                Self::Walk2 => PaceLevel::Walk2,
                Self::Walk3 => PaceLevel::Walk3,
                Self::Run1 => PaceLevel::Run1,
                Self::Run2 => PaceLevel::Run2,
                Self::Run3 => PaceLevel::Run3,
            }
        }

        fn of(level: PaceLevel) -> Self {
            match level {
                PaceLevel::Walk1 => Self::Walk1,
                PaceLevel::Walk2 => Self::Walk2,
                PaceLevel::Walk3 => Self::Walk3,
                PaceLevel::Run1 => Self::Run1,
                PaceLevel::Run2 => Self::Run2,
                PaceLevel::Run3 => Self::Run3,
            }
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub(crate) enum TravelSpec {
        Stand,
        Walk,
        Run,
    }

    /// One standard-skeleton frame in df-rig's clip layout.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub(crate) struct FrameSpec {
        /// One `[x, y, z, w]` turn per standard bone, in `StandardBone::ALL` order.
        pub rotations: Vec<[f32; 4]>,
        #[serde(default)]
        pub hips_travel: [f32; 3],
    }

    impl FrameSpec {
        /// The frame as a standard pose, validated through df-rig's clip format.
        fn pose(&self) -> Result<StandardPose, String> {
            let record = json!({
                "format": df_rig::CLIP_FORMAT,
                "id": "start_pose",
                "frame_s": 1.0 / default_fps(),
                "bones": df_rig::StandardBone::ALL.map(|bone| bone.key()),
                "frames": [self],
            });
            let clip = df_rig::StandardClip::from_json(record.to_string().as_bytes())
                .map_err(|error| format!("start_pose: {error}"))?;
            Ok(clip.sample(0.0, false))
        }
    }

    /// The pose a ragdoll takes over from, and the pose `previous_s` before it (for the
    /// bodies' starting velocities; without it they start at rest).
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub(crate) struct StartPoseSpec {
        pub current: FrameSpec,
        #[serde(default)]
        pub previous: Option<FrameSpec>,
        #[serde(default = "default_frame_s")]
        pub previous_s: f32,
    }

    fn default_frame_s() -> f32 {
        1.0 / default_fps()
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub(crate) enum RagdollModeSpec {
        Collapse,
        Knockback,
        Blast,
        Stagger,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub(crate) struct BlastSpec {
        pub origin: [f32; 3],
        pub strength_ns: f32,
        pub radius_m: f32,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub(crate) struct RagdollSpec {
        #[serde(default = "rapier")]
        pub backend: BackendSpec,
        #[serde(rename = "ragdoll_mode")]
        pub mode: RagdollModeSpec,
        pub start_s: f32,
        #[serde(default = "chest")]
        pub body: BodySpec,
        #[serde(default)]
        pub impulse_ns: [f32; 3],
        #[serde(default)]
        pub blast: Option<BlastSpec>,
        #[serde(default = "stiffness")]
        pub motor_stiffness: f32,
        #[serde(default = "reflex_off")]
        pub reflex: ReflexSpec,
        #[serde(default = "cover_up")]
        pub once_down: DownSpec,
    }

    fn cover_up() -> DownSpec {
        DownSpec::CoverUp
    }

    fn reflex_off() -> ReflexSpec {
        ReflexSpec::Off
    }

    fn rapier() -> BackendSpec {
        BackendSpec::Rapier
    }

    fn chest() -> BodySpec {
        BodySpec::Chest
    }

    fn stiffness() -> f32 {
        300.0
    }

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

    fn layer(name: &str, motion: MotionSpec) -> LayerSpec {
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

    fn ragdoll_spec(mode: RagdollModeSpec) -> RagdollSpec {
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

    /// One layer made ready for the mixer.
    struct BuiltLayer {
        layer: Option<AnimLayer>,
        start_s: f32,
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
    fn clip_walker(
        clip: &df_rig::StandardClip,
        proportions: &BodyProportions,
        fps: f32,
    ) -> SynthOut {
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

    /// What foot placement needs from the walking layer.
    struct SynthOut {
        /// One cycle's foot phases and poses, `phase_step_s` of the clip apart (the last is
        /// the first again).
        foot_phases: Vec<FootPhases>,
        cycle_poses: Vec<StandardPose>,
        phase_step_s: f32,
        planted_speed: Option<f32>,
    }

    fn placed_at(at: Vec3, scale: f32) -> Mat4 {
        Transform {
            translation: at,
            scale: Vec3::splat(scale),
            ..Transform::IDENTITY
        }
        .matrix()
    }

    /// A running ragdoll and how it is laid over the animation.
    struct ActiveRagdoll {
        solver: Box<dyn RagdollSolver>,
        stagger: bool,
    }

    /// Renders `request` (with `rig` for foot placement) to the viewer's JSON object.
    pub(crate) fn render(
        request: &PreviewRequest,
        rig: Option<&(Rig, RigProfile)>,
    ) -> Result<Value, String> {
        let valid = |value: f32| value.is_finite() && value > 0.0;
        if !valid(request.fps) || !valid(request.duration_s) || !valid(request.height_m) {
            return Err("fps, duration_s and height_m must be positive".to_owned());
        }
        if let Some(machine) = &request.machine {
            return render_machine(request, machine, rig);
        }
        let held = match &request.start_pose {
            Some(_) if !request.layers.is_empty() || request.clip.is_some() => {
                return Err("start_pose replaces layers and clip: send one of them".to_owned());
            }
            Some(_) if request.walk.is_some() => {
                return Err("start_pose holds the figure in place: it cannot walk".to_owned());
            }
            Some(start) => {
                if !valid(start.previous_s) {
                    return Err("start_pose.previous_s must be positive".to_owned());
                }
                let previous = start.previous.as_ref().map(FrameSpec::pose).transpose()?;
                Some((start.current.pose()?, previous, start.previous_s))
            }
            None if request.layers.is_empty() && request.clip.is_none() => {
                return Err("a request needs layers, a clip or a start_pose".to_owned());
            }
            None if !request.layers.is_empty() && request.clip.is_some() => {
                return Err("a clip replaces layers: send one or the other".to_owned());
            }
            None => None,
        };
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
            let clip = df_rig::StandardClip::from_json(record.to_string().as_bytes())
                .map_err(|error| format!("clip: {error}"))?;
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
        let walk = match (request.walk, rig) {
            (Some(walk), Some(rig)) => Some((walk, rig)),
            (Some(_), None) => {
                return Err("a walk with foot placement needs --rig and --skeletons".to_owned());
            }
            (None, _) => None,
        };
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
        let mut walk_z = walk.map_or(0.0, |(spec, _)| spec.start_xz[1]);
        // A figure whose whole motion is one walk or run follows planned footsteps: df-anim's
        // procedural gait warps the cycle onto them over any ground.
        let procedural = match (walk, walker.as_ref()) {
            (Some((spec, (rig, profile))), Some(walker))
                if built.len() == 1 && walker.foot_phases.len() > 1 && speed_m_s > 0.0 =>
            {
                let gait_spec = ProceduralGaitSpec {
                    start_xz: spec.start_xz,
                    heading_rad: 0.0,
                    distance_m: spec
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
                        let read = |record: &Value, what: &str| {
                            df_rig::StandardClip::from_json(record.to_string().as_bytes())
                                .map_err(|error| format!("paces.{what}: {error}"))
                        };
                        let run = GaitCycle::of_clip(&read(&paces.run, "run")?, hip_height_m)
                            .ok_or("paces.run: the clip does not step")?;
                        let stand = read(&paces.stand, "stand")?.sample(0.0, true);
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
                        ProceduralGait::plan_paced(
                            rig,
                            profile,
                            gait_spec,
                            &cycle,
                            &run,
                            &stand,
                            &plan,
                            surface.as_ref(),
                        )
                    }
                    None => ProceduralGait::plan(rig, profile, gait_spec, &cycle, surface.as_ref()),
                }
            }
            _ => None,
        };
        // A planned walk of a given distance runs until it has gone that far.
        let frame_count = match (&procedural, walk.and_then(|(spec, _)| spec.distance_m)) {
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
            held.as_ref().and_then(|(_, previous, _)| previous.clone());
        // A held start pose's previous frame lies `previous_s` back, not one output frame.
        let take_over_s = held
            .as_ref()
            .map_or(frame_s, |(_, _, previous_s)| *previous_s);
        for frame in 0..frame_count {
            let time_s = frame as f32 * frame_s;
            for layer in &mut built {
                if time_s + 1e-4 >= layer.start_s
                    && let Some(ready) = layer.layer.take()
                {
                    mixer.push(ready);
                }
            }
            if let (Some((spec, _)), true) = (walk, frame > 0) {
                let ahead = Vec3::new(spec.start_xz[0], 0.0, walk_z);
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
                Some((current, _, _)) => current.clone(),
                None => mixer.advance(step_s),
            };
            let root = match walk {
                Some((spec, _)) => {
                    let x = spec.start_xz[0];
                    Vec3::new(
                        x,
                        request.terrain.root_height(surface.as_ref(), x, walk_z),
                        walk_z,
                    )
                }
                None => Vec3::new(0.0, surface.sample(0.0, 0.0).height_y_m, 0.0),
            };
            let (root, mut pose) = match (walk, &procedural) {
                (Some((_, (rig, profile))), Some(gait)) => {
                    let frame = gait.pose_at(rig, profile, time_s, &mut locals, &mut worlds);
                    (frame.root, profile.standard_pose(rig, &locals))
                }
                (Some((_, (rig, profile))), None) => {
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
                                rig,
                                profile,
                                pose: &animated,
                                figure_placed: placed_at(
                                    root,
                                    hip_height_m / profile.hip_height_m(),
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
                    (root, profile.standard_pose(rig, &locals))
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

        // Where the gait planned each sole, for the viewer to paint on the floor.
        let footsteps: Vec<Value> = procedural
            .iter()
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
            .collect();
        // How fast a paced walk goes at each frame, and the pace nearest that.
        let pace_track: Vec<Value> = procedural
            .iter()
            .filter(|_| request.paces.is_some())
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
            .collect();
        let world_grounded = walk.is_some() || request.ragdoll.is_some();
        let planted = if world_grounded {
            None
        } else {
            walker.as_ref().and_then(|walker| walker.planted_speed)
        };
        let clip = clip_from_poses(&request.label, frame_s, &poses, planted)
            .map_err(|error| error.to_string())?;
        let record: Value =
            serde_json::from_str(&clip.to_json()).map_err(|error| error.to_string())?;
        let backend = match request.ragdoll.map(|spec| spec.backend) {
            Some(BackendSpec::Rapier) => "Rapier3D",
            Some(BackendSpec::Xpbd) => "XPBD",
            None => "df-anim",
        };
        Ok(json!({
            "label": request.label,
            "summary": request.summary,
            "backend": backend,
            "terrain": request.terrain.label(),
            "world_grounded": world_grounded,
            // Legs solved onto planted feet after the joint guard, as the game does: final.
            "feet_planted": walk.is_some() && procedural.is_none(),
            "hold": request.hold,
            "fps": request.fps,
            "duration_s": (frame_count - 1) as f32 * frame_s,
            "reflex_track": reflex_track,
            "footsteps": footsteps,
            "pace_track": pace_track,
            "frames": record.get("frames").cloned().unwrap_or(Value::Null),
        }))
    }

    /// Renders a motion machine driven by its script: the figure stands, walks, runs and acts
    /// as asked, travelling at the machine's speed when the request walks. The output's
    /// `machine_track` says what the machine was doing from when.
    /// One thing asked of the machine at a time, with what the track says of it.
    #[derive(Default)]
    struct MachineStep {
        t_s: f32,
        travel: Option<TravelSpec>,
        run_share: Option<f32>,
        act: Option<MotionAction>,
        /// A database move, played in the form the machine's travel asks for (or looped),
        /// which take of it, and how fast (0: as it was made).
        motion: Option<MotionMove>,
        variant: u64,
        looped: bool,
        rate: f32,
        group: Option<CombatGroup>,
        release_hold: bool,
        ragdoll: Option<PushSpec>,
        recover: bool,
        /// Walk this many metres ahead (back, when negative) and stand: a duel's step in
        /// and out.
        step_m: Option<f32>,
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
    fn step_taken(step_m: f32, walk_m_s: f32, blend_s: f32, frame_s: f32) -> (f32, f32) {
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

    /// How long a showcase waits in the guard between two moves, in seconds.
    const SHOWCASE_PAUSE_S: f32 = 0.6;
    /// How long a showcase holds a looping state, and lets a ragdoll lie, in seconds.
    const SHOWCASE_STATE_S: f32 = 2.5;
    const SHOWCASE_RAGDOLL_S: f32 = 5.0;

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

    /// The motion database `spec` names, its clip files read from beside its index, and the
    /// weapon class to play it with. `owner` is the request field naming it, for errors.
    fn load_database(
        spec: &DatabaseSpec,
        owner: &str,
    ) -> Result<(MotionDatabase, Option<WeaponClass>), String> {
        let weapon = spec
            .weapon_class
            .as_deref()
            .map(|key| {
                WeaponClass::from_key(key)
                    .ok_or_else(|| format!("{owner}: unknown weapon class {key}"))
            })
            .transpose()?;
        let index = std::fs::read(&spec.index)
            .map_err(|error| format!("{owner}: {}: {error}", spec.index))?;
        let folder = std::path::Path::new(&spec.index)
            .parent()
            .unwrap_or(std::path::Path::new("."));
        let database = MotionDatabase::load(&index, |file| std::fs::read(folder.join(file)).ok())
            .map_err(|error| format!("{owner}: {error}"))?;
        Ok((database, weapon))
    }

    /// A figure that plays from a motion database: what `MotionDatabase::machine` is asked.
    #[derive(Clone, Copy)]
    struct DatabaseFigure<'a> {
        database: &'a MotionDatabase,
        weapon: Option<WeaponClass>,
        handedness: Handedness,
    }

    fn render_machine(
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

    /// What a machine render is given beside its request's spec.
    #[derive(Default)]
    struct MachineRun<'a> {
        /// The database figure the machine is built for and plays from.
        played: Option<DatabaseFigure<'a>>,
        /// Steps to play before the spec's script.
        planned: Vec<MachineStep>,
        /// A duel's figure: posed in the world even with no rig to place its feet (its
        /// lowest joint then kept on the floor), and ending on the pose and place it starts
        /// from, so the track loops.
        duel: bool,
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
    /// How high a body's joints (its feet aside) are kept over the floor when no rig places
    /// it, as a share of its hip height: half a body's thickness.
    const BODY_HALF_THICKNESS_SHARE: f32 = 0.08;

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
                        let apart_m =
                            (Self::faced(*their, distance_m) - ours[bone.index()]).length();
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
    }

    /// Renders a duel: both figures' machines, built and played only through the motion
    /// database's front door, each rendered as an ordinary machine request's output.
    pub(crate) fn render_duel(
        spec: &DuelSpec,
        rigs: [Option<&(Rig, RigProfile)>; 2],
    ) -> Result<Value, String> {
        let valid = |value: f32| value.is_finite() && value > 0.0;
        if !valid(spec.fps) {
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
            if !valid(figure.height_m) || !valid(figure.hip_height_m) {
                return Err("duel.figures: height_m and hip_height_m must be positive".to_owned());
            }
            *weapon = WeaponClass::from_key(&figure.weapon_class).ok_or_else(|| {
                format!("duel.figures: unknown weapon class {}", figure.weapon_class)
            })?;
        }
        if spec.distance_m.is_some_and(|distance_m| !valid(distance_m)) {
            return Err("duel.distance_m must be positive".to_owned());
        }

        // Each exchange: who attacks, with what, how it is answered and by which defence.
        let exchanges: Vec<(usize, MotionMove, DefenceKind, Option<MotionMove>)> =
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
                        let defence = exchange.defence.as_ref().map(read).transpose()?;
                        Ok((
                            exchange.attacker,
                            read(&exchange.motion)?,
                            exchange.answer.into(),
                            defence,
                        ))
                    })
                    .collect::<Result<_, String>>()?,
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
                                                    defences.iter().any(|defence| {
                                                        defence.kind == DefenceKind::Dodge
                                                    })
                                                })
                                    })
                            })
                            .collect()
                    };
                    let attacks = [attacks(0), attacks(1)];
                    (0..attacks[0].len().max(attacks[1].len()))
                        .flat_map(|turn| [(0, turn), (1, turn)])
                        .filter_map(|(figure, turn)| {
                            let attack = attacks[figure].get(turn)?;
                            Some((figure, *attack, DefenceKind::Dodge, None))
                        })
                        .collect()
                }
            };

        // The schedule, on whole frames. Each exchange's attack and the defences that may
        // answer it are measured once; the distance and each answer are chosen from them.
        let on_frame = |time_s: f32| (time_s * spec.fps).round() / spec.fps;
        let mut answered = [0_usize; 2];
        let mut planned = Vec::with_capacity(exchanges.len());
        for &(attacker, motion, kind, pinned) in &exchanges {
            let defender = 1 - attacker;
            let refused = |error: AnimError| format!("duel.exchanges: {error}");
            let attack = database
                .answer(
                    Some(weapons[attacker]),
                    motion,
                    MotionFit::WholeBody,
                    spec.variation,
                )
                .map_err(refused)?;
            let mut defences: Vec<MotionDefence<'_>> = database
                .answers_to(&attack, Some(weapons[defender]), spec.variation)
                .map_err(refused)?
                .into_iter()
                .filter(|defence| {
                    defence.kind == kind
                        && pinned.is_none_or(|pinned| pinned == defence.answer.motion)
                })
                .collect();
            if defences.is_empty() {
                return Err(format!(
                    "duel.exchanges: no {} of the defender's answers {}",
                    kind.key(),
                    motion.key()
                ));
            }
            // The defender takes its answers in turn.
            let turn = answered[defender] % defences.len();
            defences.rotate_left(turn);
            answered[defender] += 1;
            let Some(release_s) = attack.release_s else {
                return Err(format!("duel.exchanges: {} cannot be timed", motion.key()));
            };
            let blow = DuelMotion::of(attack.clip, &spec.figures[attacker], spec.fps);
            let answers: Vec<DuelAnswer<'_>> = defences
                .into_iter()
                .filter_map(|defence| {
                    let peak_s = defence.answer.evasion_peak_s?;
                    let motion =
                        DuelMotion::of(defence.answer.clip, &spec.figures[defender], spec.fps);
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
                    let lead_s = on_frame(release_s - peak_s / rate);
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
                return Err(format!("duel.exchanges: {} cannot be timed", motion.key()));
            }
            // The hands on the weapon may pass near the defender: they carry the blow.
            let mut weapon_hands = vec![StandardBone::RightHand];
            if weapons[attacker].default_secondary_grip_m().is_some() {
                weapon_hands.push(StandardBone::LeftHand);
            }
            let grip =
                blow.joints[blow.frame(release_s * spec.fps)][StandardBone::RightHand.index()];
            let ahead = Vec3::new(0.0, 0.0, weapons[attacker].default_length_m());
            let weapon_line = (grip, grip + ahead);
            planned.push(DuelExchange {
                attacker,
                kind,
                weapon_line,
                attack,
                release_s,
                blow,
                answers,
                weapon_hands,
            });
        }
        // The answer each exchange takes at a distance: the first that keeps the bodies
        // clear and first moves a reaction after the attacker does, else the first that
        // keeps them clear, else the one that keeps them furthest apart; and whether every
        // one is clear.
        let answered_at = |exchange: &DuelExchange<'_>, distance_m: f32| -> (usize, bool) {
            let gaps: Vec<f32> = exchange
                .answers
                .iter()
                .map(|answer| exchange.clearance_m(answer, distance_m, spec.fps))
                .collect();
            let in_time =
                |answer: &DuelAnswer<'_>| answer.reacts_s >= DUEL_REACTION_S - 0.5 / spec.fps;
            let clear = gaps
                .iter()
                .zip(&exchange.answers)
                .position(|(gap_m, answer)| *gap_m >= DUEL_CLEARANCE_M && in_time(answer))
                .or_else(|| gaps.iter().position(|gap_m| *gap_m >= DUEL_CLEARANCE_M));
            let choice = clear.unwrap_or_else(|| {
                let furthest = gaps.iter().copied().fold(f32::MIN, f32::max);
                gaps.iter()
                    .position(|gap_m| *gap_m == furthest)
                    .unwrap_or(0)
            });
            (choice, clear.is_some())
        };
        let chosen = |distance_m: f32| -> (Vec<usize>, bool) {
            let mut all_clear = true;
            let choices = planned
                .iter()
                .map(|exchange| {
                    let (choice, clear) = answered_at(exchange, distance_m);
                    all_clear &= clear;
                    choice
                })
                .collect();
            (choices, all_clear)
        };
        // The distance asked for; else the one at which the most blows threaten (the weapon's
        // line at release passes where the defender's chest was), the greatest such, moved
        // out as far as the exchanges need to keep the two bodies clear of each other.
        let distance_m = match spec.distance_m {
            Some(distance_m) => distance_m,
            None => {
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
                    .find(|distance_m| chosen(*distance_m).1)
                    .unwrap_or(step(DUEL_DISTANCE_STEPS))
            }
        };
        // A blow that would fall short from its mark (the other figure's reach set the
        // distance) is stepped into: its attacker walks in before it, the least that makes
        // the blow threaten with the bodies still clear of each other (else the step that
        // brings the blow nearest), and walks back to its mark after. With each exchange's
        // step in, the answer taken at the distance the blow is then struck from.
        let stepped: Vec<(f32, usize)> = planned
            .iter()
            .map(|exchange| {
                let from_mark = answered_at(exchange, distance_m).0;
                let threat_m = |step_m: f32| exchange.threat_m(distance_m - step_m);
                if threat_m(0.0).is_none_or(|miss_m| miss_m <= DUEL_THREAT_M) {
                    return (0.0, from_mark);
                }
                let most = ((distance_m - DUEL_NEAREST_M) / DUEL_DISTANCE_STEP_M).floor();
                let mut best = (0.0, from_mark, threat_m(0.0).unwrap_or(0.0));
                for steps in 1..=most.max(0.0) as usize {
                    let step_m = steps as f32 * DUEL_DISTANCE_STEP_M;
                    let (choice, clear) = answered_at(exchange, distance_m - step_m);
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
            .collect();
        // How fast each figure walks: its own machine's walk.
        let config = MotionMachineConfig::default();
        let mut walks_m_s = [0.0_f32; 2];
        for (walk_m_s, (figure, weapon)) in
            walks_m_s.iter_mut().zip(spec.figures.iter().zip(weapons))
        {
            let handedness = if figure.left_handed {
                Handedness::Left
            } else {
                Handedness::Right
            };
            let body = BodyProportions::standard(figure.hip_height_m);
            let machine = database
                .machine(&body, Some(weapon), handedness, config)
                .map_err(|error| format!("duel.figures: {error}"))?;
            *walk_m_s = machine.gait_speeds_m_s()[0];
        }
        let mut steps = [Vec::new(), Vec::new()];
        let mut events = Vec::new();
        let mut time_s = DUEL_BEAT_S;
        for (exchange, (step_m, choice)) in planned.iter().zip(stepped) {
            let (attacker, answer) = (exchange.attacker, &exchange.answers[choice]);
            // The attacker's step in, and a moment to stand, come before the exchange.
            let stepping_s = if step_m > 0.0 {
                let (taken_s, _) = step_taken(
                    step_m,
                    walks_m_s[attacker],
                    config.travel_blend_s,
                    1.0 / spec.fps,
                );
                steps[attacker].push(MachineStep {
                    t_s: on_frame(time_s),
                    step_m: Some(step_m),
                    ..MachineStep::default()
                });
                taken_s + DUEL_STEP_SETTLE_S
            } else {
                0.0
            };
            let start_s = on_frame(time_s + stepping_s);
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
                    t_s: on_frame(attack_ends_s),
                    step_m: Some(-step_m),
                    ..MachineStep::default()
                });
                attack_ends_s + stepping_s
            } else {
                attack_ends_s
            };
            time_s = back_s.max(defence_s + answer.length_s) + DUEL_BEAT_S;
        }
        let duration_s = on_frame(time_s);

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
                handedness: if figure.left_handed {
                    Handedness::Left
                } else {
                    Handedness::Right
                },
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

    /// Renders a machine: `spec`'s, built from `run.played`'s database when there is one,
    /// driven by `run.planned` steps and then the spec's script.
    fn run_machine(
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
        let walk = match (request.walk, rig) {
            (Some(walk), Some(rig)) => Some((walk, rig)),
            (Some(_), None) => {
                return Err("a walk with foot placement needs --rig and --skeletons".to_owned());
            }
            (None, _) => None,
        };
        let read = |record: &Value, what: &str| {
            df_rig::StandardClip::from_json(record.to_string().as_bytes())
                .map_err(|error| format!("machine.{what}: {error}"))
        };
        let frame_s = 1.0 / request.fps;
        let hip_height_m = request.hip_height_m();
        let surface = request.terrain.surface();
        let catalog = spec
            .combat
            .as_ref()
            .map(|combat| {
                let weapon = match &combat.weapon {
                    Some(key) => WeaponClass::from_key(key)
                        .ok_or_else(|| format!("machine.combat: unknown weapon {key}"))?,
                    None => WeaponClass::OneHandedBlade,
                };
                let handedness = if combat.left_handed {
                    Handedness::Left
                } else {
                    Handedness::Right
                };
                CombatCatalog::synthesized(weapon, handedness, combat.weight.into())
                    .map_err(|error| format!("machine.combat: {error}"))
            })
            .transpose()?;
        let proportions = BodyProportions::standard(hip_height_m);
        let config = MotionMachineConfig::default();
        let inline = !spec.stand.is_null() || !spec.gaits.is_empty() || catalog.is_some();
        let mut machine = match played {
            // The database builds the whole machine: its guard, its gaits, its paces.
            Some(played) if !inline => {
                played
                    .database
                    .machine(&proportions, played.weapon, played.handedness, config)
            }
            // A stance or gaits given inline stand in for the database's (or the catalog's).
            _ => {
                let held = |motion: MotionMove| {
                    let played = played?;
                    let answer =
                        played
                            .database
                            .answer(played.weapon, motion, MotionFit::WholeBody, 0);
                    Some(StandardClip::clone(answer.ok()?.clip))
                };
                let stand = match (&spec.stand, &catalog) {
                    (Value::Null, Some(catalog)) => catalog.stand().clone(),
                    (Value::Null, None) => held(MotionMove::Weapon(WeaponMove::Guard))
                        .ok_or("machine.stand is missing")?,
                    (record, _) => read(record, "stand")?,
                };
                let gaits = if spec.gaits.is_empty() {
                    GaitMove::ALL
                        .into_iter()
                        .filter_map(|gait| held(MotionMove::Gait(gait)))
                        .collect()
                } else {
                    spec.gaits
                        .iter()
                        .map(|record| read(record, "gaits"))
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
        .map_err(|error| format!("machine: {error}"))?;
        let speeds = machine.gait_speeds_m_s();
        let actions = spec
            .actions
            .iter()
            .map(|action| {
                let mut built = MotionAction::new(&action.id, read(&action.clip, "actions")?)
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
            .collect::<Result<Vec<_>, String>>()?;

        // The showcase's steps, then the script's.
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
        let (mut steps, showcase_end_s) = match &catalog {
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
                let catalog = catalog
                    .as_ref()
                    .ok_or("machine.script names a combat_move without machine.combat")?;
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
        let start_xz = walk.map_or([0.0; 2], |(spec, _)| spec.start_xz);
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
        // The last two frames' poses and where the figure stood, for a ragdoll's starting
        // speed.
        let mut last_poses: [Option<(StandardPose, FigureFrame)>; 2] = [None, None];
        // How far a planned step still has to go, in metres, and the speed the machine was
        // last at.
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
                    let now =
                        RagdollPose::from_standard_pose(now, &proportions, &figure.placed(1.0));
                    let before = before.as_ref().map(|(before, stood)| {
                        RagdollPose::from_standard_pose(before, &proportions, &stood.placed(1.0))
                    });
                    let mut solver = create_ragdoll(
                        RagdollBackend::Rapier,
                        &RagdollSetup {
                            pose: &now,
                            previous: before.as_ref(),
                            frame_s,
                            mode: RagdollMode::Knockback,
                            terrain: surface.as_ref(),
                            reflex: RagdollReflex::Off,
                        },
                    )
                    .map_err(|error| error.to_string())?;
                    solver.apply_impulse(push.body.into(), Vec3::from_array(push.impulse_ns));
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
                        origin: grounded(
                            lay + figure.turn().rotate(recovery.origin) * hip_height_m,
                        ),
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
                let asked = stepping_speed_m_s(
                    left_m,
                    speed_m_s,
                    speeds[0],
                    config.travel_blend_s,
                    frame_s,
                );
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
                Some((_, (rig, profile))) => {
                    engine.solve(
                        FootPlacementFrame {
                            rig,
                            profile,
                            pose: &out.pose,
                            figure_placed: figure.placed(hip_height_m / profile.hip_height_m()),
                            terrain: surface.as_ref(),
                            phases: out.phases,
                            dt_s: frame_s,
                            stride_scale: 1.0,
                            off_feet: out.off_feet,
                        },
                        &mut locals,
                        &mut worlds,
                    );
                    profile.standard_pose(rig, &locals)
                }
                _ => out.pose,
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
        let clip = clip_from_poses(&request.label, frame_s, &poses, None)
            .map_err(|error| error.to_string())?;
        // A duel's track loops: its last frames are eased onto its first pose and place.
        let clip = if duel {
            clip.eased_to(None, clip.poses().first())
        } else {
            clip
        };
        let record: Value =
            serde_json::from_str(&clip.to_json()).map_err(|error| error.to_string())?;
        Ok(json!({
            "label": request.label,
            "summary": request.summary,
            "backend": "df-anim",
            "terrain": request.terrain.label(),
            "world_grounded": world_grounded,
            "feet_planted": walk.is_some(),
            "hold": request.hold,
            "fps": request.fps,
            "duration_s": (frame_count - 1) as f32 * frame_s,
            "reflex_track": [],
            "footsteps": [],
            "machine_track": track,
            "combat_moves": catalog.as_ref().map(|_| {
                CombatMove::ALL
                    .map(|combat_move| json!({
                        "id": combat_move.id(),
                        "group": combat_move.group().id(),
                    }))
                    .to_vec()
            }),
            "frames": record.get("frames").cloned().unwrap_or(Value::Null),
        }))
    }

    fn start_ragdoll(
        spec: &RagdollSpec,
        pose: &StandardPose,
        previous: Option<&StandardPose>,
        proportions: &BodyProportions,
        root: Vec3,
        frame_s: f32,
        surface: &dyn TerrainSurface,
    ) -> Result<ActiveRagdoll, String> {
        let placed = placed_at(root, 1.0);
        let now = RagdollPose::from_standard_pose(pose, proportions, &placed);
        let before = previous
            .map(|previous| RagdollPose::from_standard_pose(previous, proportions, &placed));
        let mode = match spec.mode {
            RagdollModeSpec::Collapse => RagdollMode::Collapse,
            RagdollModeSpec::Knockback | RagdollModeSpec::Blast => RagdollMode::Knockback,
            RagdollModeSpec::Stagger => RagdollMode::ActiveStagger {
                motor_stiffness: spec.motor_stiffness,
            },
        };
        let mut solver = create_ragdoll(
            spec.backend.into(),
            &RagdollSetup {
                pose: &now,
                previous: before.as_ref(),
                frame_s,
                mode,
                terrain: surface,
                reflex: spec.reflex()?,
            },
        )
        .map_err(|error| error.to_string())?;
        let impulse = Vec3::from_array(spec.impulse_ns);
        if impulse.length() > 0.0 {
            solver.apply_impulse(spec.body.into(), impulse);
        }
        if let Some(blast) = spec.blast {
            solver.apply_radial_blast(
                root + Vec3::from_array(blast.origin),
                blast.strength_ns,
                blast.radius_m,
            );
        }
        Ok(ActiveRagdoll {
            solver,
            stagger: spec.mode == RagdollModeSpec::Stagger,
        })
    }

    #[cfg(test)]
    mod tests {
        use df_rig::StandardClip;

        use super::*;

        fn models() -> std::path::PathBuf {
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/battle/models")
        }

        fn maren() -> (Rig, RigProfile) {
            let glb = models().join("maren/maren-rigged.glb");
            let skeletons = models().join("skeletons.json");
            load_rig(glb.to_str().unwrap(), skeletons.to_str().unwrap(), "mixamo").unwrap()
        }

        /// The output's frames read back as a df-rig standard clip.
        fn frames_as_clip(output: &Value) -> StandardClip {
            let record = json!({
                "format": df_rig::CLIP_FORMAT,
                "id": "check",
                "frame_s": 1.0 / output["fps"].as_f64().unwrap(),
                "bones": df_rig::StandardBone::ALL.map(|bone| bone.key()),
                "frames": output["frames"],
            });
            StandardClip::from_json(record.to_string().as_bytes()).expect("valid frames")
        }

        #[test]
        fn every_scenario_round_trips_through_json_and_renders_valid_frames() {
            let rig = maren();
            for name in SCENARIOS {
                let request = scenario(name).unwrap();
                let text = serde_json::to_string(&request).unwrap();
                let parsed = parse_request(&text).unwrap();
                assert_eq!(parsed, request, "{name} survives JSON");
                let output = render(&parsed, Some(&rig)).unwrap();
                let frames = output["frames"].as_array().unwrap();
                let expected = (request.duration_s * request.fps).round() as usize + 1;
                assert_eq!(frames.len(), expected, "{name}");
                for frame in frames {
                    assert_eq!(frame["rotations"].as_array().unwrap().len(), 22, "{name}");
                    assert_eq!(frame["hips_travel"].as_array().unwrap().len(), 3, "{name}");
                }
                let clip = frames_as_clip(&output);
                assert!(clip.duration_s() > 0.0, "{name}");
                let grounded = output["world_grounded"].as_bool().unwrap();
                assert_eq!(
                    grounded,
                    request.walk.is_some() || request.ragdoll.is_some()
                );
                assert_eq!(output["hold"].as_bool().unwrap(), request.hold);
            }
        }

        #[test]
        fn ragdoll_modes_and_terrain_reach_the_output() {
            let collapse = render(&scenario("ragdoll_collapse").unwrap(), None).unwrap();
            assert_eq!(collapse["backend"], "Rapier3D");
            let frames = collapse["frames"].as_array().unwrap();
            let height = |frame: &Value| frame["hips_travel"][1].as_f64().unwrap();
            assert!(height(frames.last().unwrap()) < height(&frames[0]) - 0.4);

            let stairs = render(&scenario("climb_stairs").unwrap(), Some(&maren())).unwrap();
            assert_eq!(stairs["terrain"], "stairs");
            let frames = stairs["frames"].as_array().unwrap();
            assert!(
                height(frames.last().unwrap()) > height(&frames[0]) + 0.5,
                "climbs"
            );

            let request = r#"{
                "label": "custom",
                "duration_s": 1.0,
                "terrain": {"kind": "ramp", "slope_deg": 25.0},
                "layers": [{"name": "guard", "motion": {"kind": "idle_guard"}}],
                "ragdoll": {"backend": "xpbd", "ragdoll_mode": "knockback", "start_s": 0.2,
                            "impulse_ns": [0.0, 0.0, -90.0]}
            }"#;
            let output = render(&parse_request(request).unwrap(), None).unwrap();
            assert_eq!(output["backend"], "XPBD");
            assert_eq!(output["terrain"], "ramp25");
        }

        #[test]
        fn a_start_pose_ragdoll_begins_on_that_pose_and_flies_with_the_impulse() {
            let frame = |travel_z: f32| FrameSpec {
                rotations: df_rig::StandardBone::ALL
                    .map(|_| [0.0, 0.0, 0.0, 1.0])
                    .to_vec(),
                hips_travel: [0.0, 0.0, travel_z],
            };
            let request = PreviewRequest {
                label: "hit from north".to_owned(),
                summary: String::new(),
                fps: default_fps(),
                duration_s: 1.0,
                height_m: default_height(),
                hip_height_m: None,
                terrain: TerrainSpec::Flat,
                layers: Vec::new(),
                clip: None,
                start_pose: Some(StartPoseSpec {
                    current: frame(0.0),
                    previous: Some(frame(0.0)),
                    previous_s: 0.1,
                }),
                walk: None,
                machine: None,
                paces: None,
                ragdoll: Some(RagdollSpec {
                    start_s: 0.0,
                    impulse_ns: [0.0, 15.0, -140.0],
                    ..ragdoll_spec(RagdollModeSpec::Knockback)
                }),
                hold: true,
            };
            let output = render(&request, None).unwrap();
            let frames = output["frames"].as_array().unwrap();
            let hips_z = |frame: &Value| frame["hips_travel"][2].as_f64().unwrap();
            assert!(hips_z(&frames[0]).abs() < 0.05, "starts on the given pose");
            assert!(
                hips_z(frames.last().unwrap()) < hips_z(&frames[0]) - 0.3,
                "thrown along the impulse"
            );

            let both = PreviewRequest {
                layers: vec![layer("guard", MotionSpec::IdleGuard)],
                ..request.clone()
            };
            assert!(render(&both, None).is_err(), "start_pose replaces layers");
            let mut wrong = request;
            wrong.start_pose.as_mut().unwrap().current.rotations.pop();
            assert!(render(&wrong, None).is_err(), "22 rotations");
        }

        /// A machine request over the combat catalog, with the synthesizer's walk and sprint.
        fn combat_request(combat: Value, script: Value) -> PreviewRequest {
            let gait = |style| {
                let clip = synthesize(&SynthRequest::new(AnimKind::Locomotion(style)))
                    .expect("the gait synthesizes")
                    .clip;
                serde_json::from_str::<Value>(&clip.to_json()).expect("a clip record")
            };
            let request = json!({
                "label": "combat",
                "duration_s": 12.0,
                "fps": 30.0,
                "machine": {
                    "gaits": [gait(LocomotionStyle::Walk), gait(LocomotionStyle::Sprint)],
                    "combat": combat,
                    "script": script,
                },
            });
            parse_request(&request.to_string()).expect("a valid request")
        }

        #[test]
        fn a_database_machine_stands_travels_and_plays_by_the_built_database() {
            let index = concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../assets/battle/models/motions.json"
            );
            let request = |weapon_class: Value, script: Value| {
                let request = json!({
                    "label": "database",
                    "duration_s": 9.0,
                    "fps": 30.0,
                    "machine": {
                        "database": { "index": index, "weapon_class": weapon_class },
                        "script": script,
                    },
                });
                parse_request(&request.to_string()).expect("a valid request")
            };
            let strike = json!({ "move": "strike", "direction": "right_to_left" });
            let played = request(
                json!("two_handed_blade"),
                json!([
                    { "t_s": 0.5, "motion": strike },
                    { "t_s": 4.0, "travel": "run" },
                    { "t_s": 5.5, "motion": strike },
                    { "t_s": 8.5, "travel": "stand" },
                ]),
            );
            let output = render(&played, None).unwrap();
            let track = output["machine_track"].as_array().unwrap();
            let asked: Vec<&Value> = track
                .iter()
                .filter(|step| step["asked"] == "strike_right_to_left")
                .collect();
            assert_eq!(asked.len(), 2, "{track:?}");
            for step in &asked {
                assert_eq!(step["outcome"], "started");
                assert_eq!(step["group"], "attack");
            }
            // A strike at a stand takes the whole body; over the run it is the overlay form,
            // and the legs keep running under it.
            assert_eq!(
                (&asked[0]["fit"], &asked[1]["fit"]),
                (&json!("whole_body"), &json!("overlay"))
            );
            let shown = |travel: &str| {
                track.iter().any(|step| {
                    step["action"] == "strike_right_to_left" && step["travel"] == travel
                })
            };
            assert!(shown("stand") && shown("run"), "{track:?}");

            // A stance or gaits given beside the database stand in for the database's own,
            // and its moves still play by key (the viewer's `db:<class>` requests).
            let record = |clip: &StandardClip| {
                serde_json::from_str::<Value>(&clip.to_json()).expect("a clip record")
            };
            let still =
                StandardClip::from_poses("still", 1.0 / 30.0, vec![StandardPose::REST; 4], None)
                    .expect("a still clip");
            let walk = synthesize(&SynthRequest::new(AnimKind::Locomotion(
                LocomotionStyle::Walk,
            )))
            .expect("the gait synthesizes")
            .clip;
            let script = json!([
                { "t_s": 0.5, "motion": strike },
                { "t_s": 4.0, "travel": "walk" },
            ]);
            for (stand, gaits) in [
                (record(&still), json!([])),
                (Value::Null, json!([record(&walk)])),
                (record(&still), json!([record(&walk)])),
            ] {
                let own_stand = !stand.is_null();
                let given = json!({
                    "label": "database with its own stance and gaits",
                    "duration_s": 6.0,
                    "fps": 30.0,
                    "machine": {
                        "stand": stand,
                        "gaits": gaits,
                        "database": { "index": index, "weapon_class": "two_handed_blade" },
                        "script": script,
                    },
                });
                let given = parse_request(&given.to_string()).expect("a valid request");
                let output = render(&given, None).unwrap();
                let track = output["machine_track"].as_array().unwrap();
                let started = |step: &&Value| {
                    step["asked"] == "strike_right_to_left" && step["outcome"] == "started"
                };
                assert!(track.iter().any(|step| started(&step)), "{track:?}");
                assert!(
                    track.iter().any(|step| step["travel"] == "walk"),
                    "{track:?}"
                );
                let rendered = frames_as_clip(&output);
                let rests = rendered.poses()[0] == StandardPose::REST;
                assert_eq!(rests, own_stand, "the stance given is stood in");
            }

            let refused = |weapon_class: Value, script: Value| {
                render(&request(weapon_class, script), None).expect_err("the request is refused")
            };
            let unknown = refused(json!("bow"), json!([{ "t_s": 0.5, "motion": strike }]));
            assert!(unknown.contains("no strike_right_to_left"), "{unknown}");
            let cue = json!([{ "t_s": 0.5, "motion": { "move": "pirouette" } }]);
            assert!(refused(Value::Null, cue).contains("unknown motion"));
            assert!(refused(json!("spoon"), json!([])).contains("unknown weapon class"));
            let without = json!({
                "label": "no database",
                "duration_s": 1.0,
                "fps": 30.0,
                "machine": { "script": [{ "t_s": 0.5, "motion": strike }] },
            });
            let without = parse_request(&without.to_string()).expect("a valid request");
            assert!(render(&without, None).is_err(), "a motion needs a database");
        }

        /// A cue plays a dance, a taunt or a spell by its key, in the take it asks for; a
        /// dance asked to loop goes round until a later cue lets it go; and the figure is
        /// back in its guard after each, no bone turning over 40 degrees in a frame.
        #[test]
        fn a_database_machine_dances_taunts_and_casts_in_the_take_asked() {
            let index = concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../assets/battle/models/motions.json"
            );
            let request = |script: Value| {
                let request = json!({
                    "label": "emotes",
                    "duration_s": 30.0,
                    "fps": 30.0,
                    "machine": {
                        "database": { "index": index, "weapon_class": "wand" },
                        "script": script,
                    },
                });
                parse_request(&request.to_string()).expect("a valid request")
            };
            let played = request(json!([
                { "t_s": 0.5, "motion": { "move": "dance_stomping_jig", "loop": true } },
                { "t_s": 9.0, "release_hold": true },
                { "t_s": 11.0, "motion": { "move": "taunt_chest_thump" } },
                { "t_s": 18.0, "motion": { "move": "spell_push_one_hand", "variant": 7 } },
                { "t_s": 23.0, "motion": { "move": "dance_arm_wave_sway" } },
            ]));
            let output = render(&played, None).unwrap();
            let track = output["machine_track"].as_array().unwrap();
            let asked: Vec<&Value> = track
                .iter()
                .filter(|step| !step["asked"].is_null())
                .collect();
            let keys: Vec<&Value> = asked.iter().map(|step| &step["asked"]).collect();
            assert_eq!(
                keys,
                [
                    "dance_stomping_jig",
                    "taunt_chest_thump",
                    "spell_push_one_hand",
                    "dance_arm_wave_sway"
                ]
            );
            for step in &asked {
                assert_eq!(step["outcome"], "started", "{step:?}");
                // A take past the last wraps round: the track says which was played.
                let (variant, takes) = (step["variant"].as_u64(), step["takes"].as_u64());
                let (variant, takes) = (variant.unwrap(), takes.unwrap());
                let wanted = if step["asked"] == "spell_push_one_hand" {
                    7
                } else {
                    0
                };
                assert_eq!(variant, wanted % takes, "{step:?}");
            }
            assert_eq!(asked[0]["fit"], "loop");
            assert_eq!(asked[1]["fit"], "whole_body");
            // The dance is still going round eight seconds on, and over a second after it
            // is let go; the figure stands free before the taunt and at the end.
            let action_at = |time_s: f64| {
                track
                    .iter()
                    .rfind(|step| {
                        step["t_s"].as_f64().unwrap() <= time_s && step["asked"].is_null()
                    })
                    .map(|step| step["action"].clone())
                    .unwrap()
            };
            assert_eq!(action_at(8.9), "dance_stomping_jig");
            assert_eq!(action_at(10.9), Value::Null);
            assert_eq!(action_at(29.9), Value::Null);
            let clip = frames_as_clip(&output);
            for (frame, pair) in clip.poses().windows(2).enumerate() {
                for bone in df_rig::StandardBone::ALL {
                    let step = pair[0].rotation(bone).angle_to(pair[1].rotation(bone));
                    assert!(
                        step.to_degrees() <= 40.0,
                        "{bone:?} turns {} degrees at frame {frame}",
                        step.to_degrees()
                    );
                }
            }

            // A move with no looping form cannot be asked to loop; a gait is no action; a
            // key that names nothing is refused.
            let looped = request(json!([
                { "t_s": 0.5, "motion": { "move": "taunt_chest_thump", "loop": true } },
            ]));
            assert!(render(&looped, None).is_err());
            let gait = request(json!([{ "t_s": 0.5, "motion": { "move": "walk" } }]));
            assert!(render(&gait, None).is_err());
            let unknown = json!({
                "label": "emotes",
                "duration_s": 2.0,
                "fps": 30.0,
                "machine": {
                    "database": { "index": index },
                    "script": [{ "t_s": 0.5, "motion": { "move": "dance_pirouette" } }],
                },
            });
            let refused = parse_request(&unknown.to_string())
                .ok()
                .map(|request| render(&request, None));
            assert!(!matches!(refused, Some(Ok(_))));
        }

        /// A duel request's spec.
        fn duel(duel: Value) -> DuelSpec {
            match parse_stdin(&json!({ "duel": duel }).to_string()).expect("a duel request") {
                StdinRequest::Duel(duel) => *duel,
                StdinRequest::Preview(_) => panic!("a duel key makes a duel request"),
            }
        }

        #[test]
        fn a_duel_times_every_dodge_to_its_attack_and_renders_both_figures_alike() {
            let index = concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../assets/battle/models/motions.json"
            );
            let figure = |weapon_class: &str, left_handed: bool| {
                json!({
                    "height_m": 1.75,
                    "hip_height_m": 0.93,
                    "weapon_class": weapon_class,
                    "left_handed": left_handed,
                })
            };
            let figures = json!([
                figure("two_handed_blade", false),
                figure("one_handed_blade", true)
            ]);
            // With no exchanges given, each figure attacks with every attack of its class,
            // turn about, and every attack is dodged.
            let rig = maren();
            let spec = duel(json!({ "database": { "index": index }, "figures": figures }));
            let output = render_duel(&spec, [Some(&rig), Some(&rig)]).unwrap();
            assert_eq!(output["ok"], true);
            // The distance is one the blows threaten from and the bodies keep clear at.
            let distance_m = output["distance_m"].as_f64().unwrap();
            assert!(
                (1.0..3.0).contains(&distance_m),
                "the distance: {distance_m}"
            );
            let tracks = output["figures"].as_array().unwrap();
            assert_eq!(tracks.len(), 2);

            // Each figure's track is an ordinary machine request's output, and both are as
            // long at the same rate.
            let fields = [
                "label",
                "summary",
                "backend",
                "terrain",
                "world_grounded",
                "feet_planted",
                "hold",
                "fps",
                "duration_s",
                "reflex_track",
                "footsteps",
                "machine_track",
                "combat_moves",
                "frames",
            ];
            for track in tracks {
                let object = track.as_object().unwrap();
                assert_eq!(object.len(), fields.len());
                assert!(fields.iter().all(|field| object.contains_key(*field)));
                assert_eq!(track["world_grounded"], true);
            }
            let frames = |track: &Value| track["frames"].as_array().unwrap().len();
            assert_eq!(frames(&tracks[0]), frames(&tracks[1]));
            assert_eq!(tracks[0]["fps"], tracks[1]["fps"]);
            assert_eq!(tracks[0]["duration_s"], tracks[1]["duration_s"]);
            let fps = tracks[0]["fps"].as_f64().unwrap();
            let clips = [frames_as_clip(&tracks[0]), frames_as_clip(&tracks[1])];
            let hip_height_m = 0.93;
            // The way a pose's hips face about the vertical, in degrees from the figure's own
            // +Z: the line from its mark to its opponent's.
            let facing_deg = |pose: &StandardPose| {
                let side = pose
                    .rotation(StandardBone::Hips)
                    .rotate(Vec3::new(1.0, 0.0, 0.0));
                (-side.z).atan2(side.x).to_degrees()
            };

            // Each track ends on the pose and place it starts from: it loops.
            for clip in &clips {
                assert_eq!(clip.poses().first(), clip.poses().last());
            }

            // No bone turns over 40 degrees in a frame.
            for (figure, clip) in clips.iter().enumerate() {
                for (frame, pair) in clip.poses().windows(2).enumerate() {
                    for bone in StandardBone::ALL {
                        let turned = pair[0].rotation(bone).angle_to(pair[1].rotation(bone));
                        assert!(
                            turned.to_degrees() <= 40.0,
                            "figure {figure} turns its {bone:?} {} degrees at frame {frame}",
                            turned.to_degrees()
                        );
                    }
                }
            }

            // Every exchange is an attack's release and the other figure's dodge peak, at most
            // two frames apart: by the schedule, and in the tracks themselves.
            let events = output["events"].as_array().unwrap();
            assert!(
                events.len() >= 16 && events.len().is_multiple_of(2),
                "{}",
                events.len()
            );
            let time_s = |event: &Value| event["t_s"].as_f64().unwrap();
            let frame_of = |time_s: f64| (time_s * fps).round() as usize;
            let mut attackers = [0, 0];
            for pair in events.chunks(2) {
                let (release, peak) = (&pair[0], &pair[1]);
                assert_eq!(release["kind"], "attack_release");
                assert_eq!(peak["kind"], "dodge_peak");
                let attacker = release["figure"].as_u64().unwrap() as usize;
                let defender = peak["figure"].as_u64().unwrap() as usize;
                assert_eq!(attacker + defender, 1);
                attackers[attacker] += 1;
                let apart = (time_s(release) - time_s(peak)).abs() * fps;
                assert!(
                    apart <= 2.0,
                    "{release} and {peak} are {apart} frames apart"
                );

                // The blow is delivered at the opponent: the attacker's hips face within 30
                // degrees of the line to it.
                let faced = facing_deg(&clips[attacker].poses()[frame_of(time_s(release))]);
                assert!(
                    faced.abs() <= 30.0,
                    "{release}: the attacker faces {faced} degrees off"
                );

                // The attacker's track releases the move then.
                let steps = |figure: usize| tracks[figure]["machine_track"].as_array().unwrap();
                let released = steps(attacker)
                    .iter()
                    .filter(|step| step["action"] == release["move"] && step["released"] == true)
                    .map(|step| frame_of(time_s(step)))
                    .min_by_key(|frame| frame.abs_diff(frame_of(time_s(release))))
                    .expect("the attack releases");
                assert!(released.abs_diff(frame_of(time_s(release))) <= 1);

                // The defender has first evaded within a tenth of the most it does, by the
                // dodge's own measure from where it stood as the dodge was asked for, within
                // two frames of it.
                let asked = steps(defender)
                    .iter()
                    .filter(|step| step["asked"] == peak["move"])
                    .map(|step| {
                        assert_eq!(step["outcome"], "started");
                        frame_of(time_s(step))
                    })
                    .rfind(|frame| *frame <= frame_of(time_s(peak)))
                    .expect("the dodge is asked for");
                let ended = steps(defender)
                    .iter()
                    .filter(|step| step.get("travel").is_some() && step["action"].is_null())
                    .map(|step| frame_of(time_s(step)))
                    .find(|frame| *frame > asked)
                    .expect("the dodge ends");
                let poses = &clips[defender].poses()[asked..ended];
                let evasion = MotionMove::from_key(peak["move"].as_str().unwrap())
                    .and_then(MotionMove::evasion)
                    .expect("a dodge evades");
                let body = BodyProportions::standard(0.93);
                let moved: Vec<f32> = poses
                    .iter()
                    .map(|pose| evasion.measure(&body, &poses[0], pose))
                    .collect();
                let most = moved.iter().copied().fold(0.0, f32::max);
                let dodged = asked + moved.iter().position(|moved| *moved >= 0.9 * most).unwrap();
                assert!(
                    dodged.abs_diff(released) <= 2,
                    "{peak}: the dodge peaks at frame {dodged}, the blow lands at {released}"
                );
            }
            assert!(attackers[0] >= 4 && attackers[1] >= 4, "{attackers:?}");

            // Whenever a figure is back on guard (half a beat after its move ends, the blend
            // onto its own guard done) it faces within 15 degrees of the way it started.
            for (figure, clip) in clips.iter().enumerate() {
                let started = facing_deg(&clip.poses()[0]);
                let steps = tracks[figure]["machine_track"].as_array().unwrap();
                let on_guard = steps
                    .iter()
                    .filter(|step| step.get("travel").is_some() && step["action"].is_null());
                for step in on_guard {
                    let frame = frame_of(time_s(step) + 0.4).min(clip.poses().len() - 1);
                    let faced = facing_deg(&clip.poses()[frame]) - started;
                    assert!(
                        faced.abs() <= 15.0,
                        "figure {figure} is back on guard {faced} degrees off at frame {frame}"
                    );
                }
            }

            // Exchanges given are played as given: the distance is echoed, a parry answers
            // where asked, a defence is the one named, and a figure with no rig is posed in
            // place.
            let given = duel(json!({
                "database": { "index": index },
                "figures": figures,
                "distance_m": 1.25,
                "exchanges": [
                    { "attacker": 1, "move": "thrust", "answer": "parry" },
                    { "attacker": 0, "move": "strike_down", "answer": "dodge",
                      "defence": "backstep" },
                ],
            }));
            let output = render_duel(&given, [None, None]).unwrap();
            assert_eq!(output["distance_m"], 1.25);
            let events = output["events"].as_array().unwrap();
            let named: Vec<(&Value, &Value)> = events
                .iter()
                .map(|event| (&event["kind"], &event["figure"]))
                .collect();
            assert_eq!(named[0], (&json!("attack_release"), &json!(1)));
            assert_eq!(named[1], (&json!("parry_peak"), &json!(0)));
            assert_eq!(named[2], (&json!("attack_release"), &json!(0)));
            assert_eq!(named[3], (&json!("dodge_peak"), &json!(1)));
            assert_eq!(events[3]["move"], "backstep");
            // A figure with no rig is posed in the world all the same, by its hip height: it
            // goes where its moves carry it, and no joint of it sinks under the floor.
            let body = BodyProportions::standard(hip_height_m);
            for track in output["figures"].as_array().unwrap() {
                assert_eq!(track["world_grounded"], true);
                assert_eq!(track["feet_planted"], false);
                let clip = frames_as_clip(track);
                let lowest_m = clip
                    .poses()
                    .iter()
                    .flat_map(|pose| body.joint_positions(pose))
                    .map(|joint| joint.y)
                    .fold(f32::INFINITY, f32::min);
                assert!(lowest_m >= -1e-3, "a joint is {lowest_m} m under the floor");
                let furthest = clip
                    .poses()
                    .iter()
                    .map(|pose| pose.hips_travel().length())
                    .fold(0.0, f32::max);
                assert!(furthest > 0.3, "the figures move: {furthest} hip heights");
            }

            // What cannot be played is refused by name.
            let refused = |change: &dyn Fn(&mut Value)| {
                let mut request = json!({
                    "database": { "index": index },
                    "figures": figures,
                    "exchanges": [{ "attacker": 0, "move": "thrust", "answer": "dodge" }],
                });
                change(&mut request);
                render_duel(&duel(request), [None, None]).expect_err("the duel is refused")
            };
            let unknown = refused(&|duel| duel["figures"][1]["weapon_class"] = json!("spoon"));
            assert!(unknown.contains("unknown weapon class spoon"), "{unknown}");
            let third = refused(&|duel| duel["exchanges"][0]["attacker"] = json!(2));
            assert!(third.contains("attacker is 0 or 1"), "{third}");
            let dance = refused(&|duel| duel["exchanges"][0]["move"] = json!("pirouette"));
            assert!(dance.contains("unknown move pirouette"), "{dance}");
            let guard = refused(&|duel| duel["exchanges"][0]["move"] = json!("guard"));
            assert!(guard.contains("guard is not an attack"), "{guard}");
            let classed = refused(&|duel| duel["database"]["weapon_class"] = json!("bow"));
            assert!(classed.contains("each figure names its own"), "{classed}");
            // A request with a `duel` key is a duel, and takes nothing beside it.
            let beside = json!({ "duel": { "database": { "index": index } }, "label": "x" });
            assert!(parse_stdin(&beside.to_string()).is_err());
            let ordinary = serde_json::to_string(&scenario("walk_ramp").unwrap()).unwrap();
            assert!(matches!(
                parse_stdin(&ordinary),
                Ok(StdinRequest::Preview(_))
            ));
        }

        /// Two bodies fight without passing through each other and their blows still
        /// threaten, for four pairs (a 1.1 m figure against a 1.95 m one among them): on
        /// every frame no joint of one figure is within 0.35 m of any joint of the other (an
        /// attacker's hands on its weapon aside), a defender's hips never come nearer the
        /// attacker's mark than 0.8 of the distance, and at each release the weapon's line
        /// (from the weapon hand a weapon's length ahead) passes within 0.3 m, seen from
        /// above, of where the defender's chest was as the attack began. A figure whose
        /// reach is the shorter (`out_ranged`: figure 0 of the last pair) walks in before
        /// its blow and is back on its mark to defend; no bone of either turns over 40
        /// degrees in a frame.
        fn assert_duels(pairs: &[[(f32, f32, &str, bool); 2]], out_ranged: bool) {
            let index = concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../assets/battle/models/motions.json"
            );
            let rig = maren();
            // The figure whose blows would fall short from its mark.
            let out_ranged = out_ranged.then_some((pairs.len() - 1, 0));
            for (pair_index, pair) in pairs.iter().copied().enumerate() {
                let figures: Vec<Value> = pair
                    .iter()
                    .map(|(height_m, hip_height_m, weapon_class, left_handed)| {
                        json!({
                            "height_m": height_m,
                            "hip_height_m": hip_height_m,
                            "weapon_class": weapon_class,
                            "left_handed": left_handed,
                        })
                    })
                    .collect();
                let spec = duel(json!({ "database": { "index": index }, "figures": figures }));
                let output = render_duel(&spec, [Some(&rig), Some(&rig)]).unwrap();
                let named = format!("{} against {}", pair[0].2, pair[1].2);
                let distance_m = output["distance_m"].as_f64().unwrap() as f32;
                let fps = output["figures"][0]["fps"].as_f64().unwrap();
                let frame_of =
                    |event: &Value| (event["t_s"].as_f64().unwrap() * fps).round() as usize;
                let events = output["events"].as_array().unwrap();
                let releases: Vec<&Value> = events
                    .iter()
                    .filter(|event| event["kind"] == "attack_release")
                    .collect();
                assert!(releases.len() >= 8, "{named}: {} exchanges", releases.len());

                // Each figure's joints in its own frame, the frames it attacks through, and
                // the hands on its weapon.
                let bodies =
                    pair.map(|(_, hip_height_m, ..)| BodyProportions::standard(hip_height_m));
                let joints: Vec<Vec<[Vec3; StandardBone::ALL.len()]>> = (0..2)
                    .map(|figure| {
                        frames_as_clip(&output["figures"][figure])
                            .poses()
                            .iter()
                            .map(|pose| bodies[figure].joint_positions(pose))
                            .collect()
                    })
                    .collect();
                let frames = joints[0].len();
                let steps = |figure: usize| {
                    output["figures"][figure]["machine_track"]
                        .as_array()
                        .unwrap()
                };
                for figure in 0..2 {
                    let clip = frames_as_clip(&output["figures"][figure]);
                    for (frame, poses) in clip.poses().windows(2).enumerate() {
                        for bone in StandardBone::ALL {
                            let step = poses[0].rotation(bone).angle_to(poses[1].rotation(bone));
                            assert!(
                                step.to_degrees() <= 40.0,
                                "{named}: figure {figure}'s {bone:?} turns {} degrees at \
                                 frame {frame}",
                                step.to_degrees()
                            );
                        }
                    }
                    // Where its hips are from where they stood on its mark, seen from above,
                    // as it is asked for each move: ahead of the mark for a blow stepped
                    // into, on it to defend.
                    let walked = steps(figure).iter().any(|step| step["travel"] == "walk");
                    assert_eq!(walked, Some((pair_index, figure)) == out_ranged, "{named}");
                    let stood = joints[figure][0][StandardBone::Hips.index()];
                    for step in steps(figure).iter().filter(|step| !step["asked"].is_null()) {
                        let at = joints[figure][frame_of(step)][StandardBone::Hips.index()];
                        let attacks = releases.iter().any(|release| {
                            release["figure"] == figure && release["move"] == step["asked"]
                        });
                        let (ahead_m, off_m) =
                            (at.z - stood.z, (at.x - stood.x).hypot(at.z - stood.z));
                        if walked && attacks {
                            assert!(ahead_m > 0.1, "{named}: {step} from {ahead_m} m ahead");
                        } else {
                            assert!(off_m < 0.08, "{named}: {step} from {off_m} m off its mark");
                        }
                    }
                }
                let attacks: Vec<Vec<bool>> = (0..2)
                    .map(|figure| {
                        let mut attacking = vec![false; frames];
                        let mut now = false;
                        let mut next = 0;
                        for (frame, attacks) in attacking.iter_mut().enumerate() {
                            while let Some(step) = steps(figure)
                                .get(next)
                                .filter(|step| frame_of(step) <= frame)
                            {
                                next += 1;
                                if step.get("travel").is_some() {
                                    now = releases.iter().any(|release| {
                                        release["figure"] == figure
                                            && release["move"] == step["action"]
                                    });
                                }
                            }
                            *attacks = now;
                        }
                        attacking
                    })
                    .collect();
                let weapons = pair.map(|(.., key, _)| WeaponClass::from_key(key).unwrap());
                let main_hand = |figure: usize| {
                    if pair[figure].3 {
                        StandardBone::LeftHand
                    } else {
                        StandardBone::RightHand
                    }
                };
                let on_weapon = |figure: usize, bone: StandardBone| {
                    let two_handed = weapons[figure].default_secondary_grip_m().is_some();
                    bone == main_hand(figure)
                        || two_handed
                            && matches!(bone, StandardBone::LeftHand | StandardBone::RightHand)
                };
                // The second figure stands `distance_m` from the first, facing it.
                let faced = |point: Vec3| Vec3::new(-point.x, point.y, distance_m - point.z);
                let hips = StandardBone::Hips.index();

                for frame in 0..frames {
                    for ours in StandardBone::ALL {
                        if attacks[0][frame] && on_weapon(0, ours) {
                            continue;
                        }
                        for theirs in StandardBone::ALL {
                            if attacks[1][frame] && on_weapon(1, theirs) {
                                continue;
                            }
                            let apart_m = (faced(joints[1][frame][theirs.index()])
                                - joints[0][frame][ours.index()])
                            .length();
                            assert!(
                                apart_m >= 0.35,
                                "{named}: {ours:?} and {theirs:?} are {apart_m} m apart at \
                                 frame {frame}"
                            );
                        }
                    }
                    for defender in 0..2 {
                        if attacks[1 - defender][frame] {
                            let at = joints[defender][frame][hips];
                            let from_mark_m = at.x.hypot(distance_m - at.z);
                            assert!(
                                from_mark_m >= 0.8 * distance_m - 0.01,
                                "{named}: the defender closes to {from_mark_m} m at frame {frame}"
                            );
                        }
                    }
                }

                for release in releases {
                    let attacker = release["figure"].as_u64().unwrap() as usize;
                    let began = steps(attacker)
                        .iter()
                        .filter(|step| step["asked"] == release["move"])
                        .map(frame_of)
                        .filter(|frame| *frame <= frame_of(release))
                        .max()
                        .expect("the attack was asked for");
                    let chest = joints[1 - attacker][began][StandardBone::UpperChest.index()];
                    let hand = joints[attacker][frame_of(release)][main_hand(attacker).index()];
                    // From above, in the attacker's frame: the chest against the line from
                    // the hand to a weapon's length ahead of it.
                    let (across_m, ahead_m) = (-chest.x - hand.x, distance_m - chest.z - hand.z);
                    let past_m =
                        (ahead_m - ahead_m.clamp(0.0, weapons[attacker].default_length_m())).abs();
                    let miss_m = across_m.hypot(past_m);
                    assert!(
                        miss_m <= 0.3,
                        "{named}: {release} passes {miss_m} m from the chest"
                    );
                }
            }
        }

        // Each figure's height, hip height, weapon class and whether it is left-handed.
        const DUEL_EVEN: [(f32, f32, &str, bool); 2] = [
            (1.75, 0.93, "two_handed_blade", false),
            (1.95, 1.03, "staff", false),
        ];
        const DUEL_LEFT_HANDED: [(f32, f32, &str, bool); 2] = [
            (1.75, 0.93, "one_handed_blade", true),
            (1.4, 0.74, "two_handed_hafted", false),
        ];
        const DUEL_SMALL: [(f32, f32, &str, bool); 2] = [
            (1.1, 0.58, "polearm", false),
            (1.95, 1.03, "one_handed_blade", false),
        ];
        const DUEL_OUT_RANGED: [(f32, f32, &str, bool); 2] = [
            (1.1, 0.58, "one_handed_blade", false),
            (1.95, 1.03, "two_handed_hafted", false),
        ];

        #[test]
        fn duelling_bodies_keep_clear_of_each_other_and_every_blow_threatens() {
            assert_duels(&[DUEL_EVEN, DUEL_LEFT_HANDED], false);
        }

        #[test]
        fn a_small_figure_duels_a_tall_one() {
            assert_duels(&[DUEL_SMALL], false);
        }

        #[test]
        fn an_out_ranged_figure_walks_in_for_its_blows_and_back_to_defend() {
            assert_duels(&[DUEL_OUT_RANGED], true);
        }

        #[test]
        fn a_combat_machine_plays_moves_falls_to_the_ragdoll_and_gets_up() {
            let request = combat_request(
                json!({ "weapon": "two_handed_blade" }),
                json!([
                    { "t_s": 0.5, "combat_move": "slash" },
                    { "t_s": 0.9, "ragdoll": { "impulse_ns": [0.0, 5.0, -90.0] } },
                    { "t_s": 6.0, "recover": true },
                ]),
            );
            let output = render(&request, None).unwrap();
            let track = output["machine_track"].as_array().unwrap();
            let has = |wanted: Value| {
                track.iter().any(|step| {
                    wanted
                        .as_object()
                        .unwrap()
                        .iter()
                        .all(|(key, value)| step.get(key) == Some(value))
                })
            };
            assert!(has(
                json!({ "asked": "slash", "outcome": "started", "group": "attack" })
            ));
            assert!(has(json!({ "ragdoll": "takes_over" })));
            assert!(has(json!({ "ragdoll": "recovers", "settled": true })));
            let get_up = track
                .iter()
                .find_map(|step| step.get("get_up"))
                .and_then(Value::as_str)
                .unwrap();
            assert!(has(json!({ "action": get_up, "off_feet": true })));
            // The body lies low, then stands again where it fell.
            let clip = frames_as_clip(&output);
            let hips_y = |time_s: f32| clip.sample(time_s, false).hips_travel().y;
            assert!(hips_y(5.5) < -0.6, "lying at {}", hips_y(5.5));
            assert!(hips_y(11.9).abs() < 0.12, "standing at {}", hips_y(11.9));
            // No frame jumps: not at the hand-over, and not at the recovery.
            let frames = output["frames"].as_array().unwrap();
            let hips = |frame: &Value| {
                let at = frame["hips_travel"].as_array().unwrap();
                Vec3::new(
                    at[0].as_f64().unwrap() as f32,
                    at[1].as_f64().unwrap() as f32,
                    at[2].as_f64().unwrap() as f32,
                )
            };
            for pair in frames.windows(2) {
                let step = (hips(&pair[1]) - hips(&pair[0])).length();
                assert!(step < 0.25, "the hips jump {step} hip heights in a frame");
            }

            let unknown = combat_request(json!({}), json!([{ "t_s": 0.5, "combat_move": "nope" }]));
            assert!(
                render(&unknown, None).is_err(),
                "an unknown move is refused"
            );
            let mut bare = combat_request(json!({}), json!([{ "t_s": 0.5, "recover": true }]));
            bare.machine.as_mut().unwrap().combat = None;
            assert!(render(&bare, None).is_err(), "a recovery needs the catalog");
        }

        #[test]
        fn a_showcase_plays_every_move_of_its_group_in_turn() {
            let request = combat_request(json!({ "showcase": "defense" }), json!([]));
            let output = render(&request, None).unwrap();
            let track = output["machine_track"].as_array().unwrap();
            for combat_move in CombatMove::ALL {
                let asked = track.iter().any(|step| {
                    step["asked"] == combat_move.id().as_str() && step["outcome"] == "started"
                });
                assert_eq!(
                    asked,
                    combat_move.group() == CombatGroup::Defense,
                    "{combat_move:?}"
                );
            }
            assert!(
                output["duration_s"].as_f64().unwrap() > 12.0,
                "it lasts as long as its moves"
            );
            assert_eq!(
                output["combat_moves"].as_array().unwrap().len(),
                CombatMove::ALL.len()
            );

            // A listed move that starts lying is brought there first, and the body is stood
            // up again after.
            let one = combat_request(json!({ "moves": ["prone_crawl"] }), json!([]));
            let output = render(&one, None).unwrap();
            let asked: Vec<&str> = output["machine_track"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|step| step["asked"].as_str())
                .collect();
            assert_eq!(
                asked,
                ["death_collapse", "prone_crawl", "get_up_from_front"]
            );
            let unknown = combat_request(json!({ "moves": ["nope"] }), json!([]));
            assert!(render(&unknown, None).is_err());
        }

        #[test]
        fn malformed_requests_and_flags_are_refused() {
            assert_eq!(
                parse_request("{\n  \"label\": 3"),
                Err(AnimError::InvalidPreviewRequest {
                    line: 2,
                    column: 12
                })
            );
            assert!(
                parse_request(r#"{"label": "x", "duration_s": 1, "layers": [], "extra": 1}"#)
                    .is_err()
            );
            assert!(run_cli(vec!["--scenario".into(), "nope".into()]).is_err());
            assert!(run_cli(vec!["--height".into(), "tall".into()]).is_err());
            let empty = PreviewRequest {
                layers: Vec::new(),
                ..scenario("synth_spell_walk").unwrap()
            };
            assert!(render(&empty, None).is_err());
            let walk = scenario("walk_ramp").unwrap();
            assert!(render(&walk, None).is_err(), "foot placement needs a rig");
        }
    }
}
