use df_anim::{
    AnimError, AnimKind, AttackStyle, BoneMask, DefenceKind, DefenseStyle, DownReaction,
    FlatSurface, Handedness, LocomotionStyle, MotionDirection, MotionFamily, MotionMove, PaceLevel,
    Posture, RagdollBackend, RagdollBody, RagdollReflex, RampSurface, SpellStyle, StairSurface,
    TerrainSurface, UnevenSurface, WeightClass,
};
use df_rig::{Rig, RigProfile, StandardClip, StandardPose, Vec3};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// A figure's hip height as a share of its standing height.
pub(crate) const HIP_SHARE_OF_HEIGHT: f32 = 0.53;

/// Returns whether `value` is finite and strictly positive.
pub(crate) fn is_positive(value: f32) -> bool {
    value.is_finite() && value > 0.0
}

/// Maps a request's `left_handed` flag to df-anim's `Handedness`.
pub(crate) fn handedness_of(left_handed: bool) -> Handedness {
    if left_handed {
        Handedness::Left
    } else {
        Handedness::Right
    }
}

/// Parses a `StandardClip` embedded as a JSON value, tagging any error with `context`.
pub(crate) fn parse_clip_value(record: &Value, context: &str) -> Result<StandardClip, String> {
    StandardClip::from_json(record.to_string().as_bytes())
        .map_err(|error| format!("{context}: {error}"))
}

/// A validated walk spec paired with the rig required for foot placement.
#[derive(Clone, Copy)]
pub(crate) struct ResolvedWalk<'a> {
    pub spec: WalkSpec,
    pub rig: &'a Rig,
    pub profile: &'a RigProfile,
}

/// Validates that a walk request has a rig attached for foot placement.
pub(crate) fn resolve_walk<'a>(
    walk: Option<WalkSpec>,
    rig: Option<&'a (Rig, RigProfile)>,
) -> Result<Option<ResolvedWalk<'a>>, String> {
    match (walk, rig) {
        (Some(spec), Some((rig, profile))) => Ok(Some(ResolvedWalk { spec, rig, profile })),
        (Some(_), None) => Err("a walk with foot placement needs --rig and --skeletons".to_owned()),
        (None, _) => Ok(None),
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

impl PreviewRequest {
    /// The figure's standing hip height, in metres.
    pub(crate) fn hip_height_m(&self) -> f32 {
        self.hip_height_m
            .filter(|height| is_positive(*height))
            .unwrap_or(self.height_m * HIP_SHARE_OF_HEIGHT)
    }
}

pub(crate) fn default_fps() -> f32 {
    30.0
}

pub(crate) fn default_height() -> f32 {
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
    pub(crate) fn surface(&self) -> Box<dyn TerrainSurface> {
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

    pub(crate) fn label(&self) -> String {
        match self {
            Self::Flat => "flat".to_owned(),
            Self::Ramp { slope_deg } => format!("ramp{}", slope_deg.round()),
            Self::Stairs { .. } => "stairs".to_owned(),
            Self::Uneven { .. } => "uneven".to_owned(),
        }
    }

    /// The root's height over `(x, z)`: stairs are averaged over a tread so it climbs
    /// smoothly.
    pub(crate) fn root_height(&self, surface: &dyn TerrainSurface, x: f32, z: f32) -> f32 {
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
    pub(crate) fn kind(self) -> AnimKind {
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
json_enum!(BodySpec => RagdollBody {
    Hips, Spine, Chest, Head, LeftUpperArm, LeftLowerArm, LeftHand, RightUpperArm,
    RightLowerArm, RightHand, LeftUpperLeg, LeftLowerLeg, LeftFoot, RightUpperLeg,
    RightLowerLeg, RightFoot,
});
json_enum!(DefenceSpec => DefenceKind { Dodge, Parry });
json_enum!(DirectionSpec => MotionDirection {
    LeftToRight, RightToLeft, Down, Up, High, Front, Low, Back, Left, Right, Round,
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
    pub(crate) fn mask(self) -> BoneMask {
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
    pub(crate) fn motion(&self) -> Option<MotionMove> {
        match self.direction {
            Some(direction) => {
                MotionMove::directed(MotionFamily::from_key(&self.motion)?, direction.into())
            }
            None => MotionMove::from_key(&self.motion),
        }
    }
}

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
    pub(crate) fn level(self) -> PaceLevel {
        match self {
            Self::Walk1 => PaceLevel::Walk1,
            Self::Walk2 => PaceLevel::Walk2,
            Self::Walk3 => PaceLevel::Walk3,
            Self::Run1 => PaceLevel::Run1,
            Self::Run2 => PaceLevel::Run2,
            Self::Run3 => PaceLevel::Run3,
        }
    }

    pub(crate) fn of(level: PaceLevel) -> Self {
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
    pub(crate) fn pose(&self) -> Result<StandardPose, String> {
        let record = json!({
            "format": df_rig::CLIP_FORMAT,
            "id": "start_pose",
            "frame_s": 1.0 / default_fps(),
            "bones": df_rig::StandardBone::ALL.map(|bone| bone.key()),
            "frames": [self],
        });
        let clip = parse_clip_value(&record, "start_pose")?;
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

impl RagdollSpec {
    /// The reflexes the request asks for; `once_down` only shapes `defend`.
    pub(crate) fn reflex(&self) -> Result<RagdollReflex, String> {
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

pub(crate) fn stiffness() -> f32 {
    300.0
}
