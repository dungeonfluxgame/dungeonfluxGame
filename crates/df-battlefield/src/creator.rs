//! Character Creator & NeDO WebGPU Cloth Simulation Demo (`/creator`).
//!
//! Reuses the exact battle engine renderer (`Gpu`, `SplatLevel`, `ModelStage`, `PostPass`,
//! `OrbitCamera`, `PbrEnvironment`) with zero gameplay: just the Gaussian-splat level background,
//! HDRI skybox, rigged PBR character + weapon prop, and GPU-resident NeDO cloth simulation
//! (Cape, Scarf, Shoulder Mantle, Battle Tabard, Waist Sash).

use std::cell::RefCell;
use std::rc::Rc;

pub(crate) mod background;
mod capacity;
mod controls;
mod dom;
mod effects;
mod frame;
mod init;
pub(crate) mod shadows;
mod shots;
pub(crate) mod swing;
mod timing;
mod ui;
mod wardrobe;

use wasm_bindgen::prelude::Closure;
use wasm_bindgen_futures::spawn_local;
use web_sys::{Document, HtmlCanvasElement, HtmlOptionElement, UrlSearchParams, Window};

use countersplat_render::camera::Mat4;

use crate::app::Gpu;
use crate::atmosphere::gpu::AtmosphereStage;
use crate::camera::OrbitCamera;
use crate::cloth_mesh::{
    BodyRigFrame, NedoWeights,
    wardrobe::{Cut, Wardrobe},
};
use crate::cloth_stage::ClothStage;
use crate::fetch;
use crate::follow::Pose as CameraPose;
use crate::model_stage::ModelStage;
use crate::motion_blur::MotionBlur;
use crate::patina::Parallax;
use crate::pbr::PbrLightSettings;
use crate::post::{PostPass, SCENE_FORMAT};
use crate::splat::{Cutaway, SplatLevel};
use crate::vfx_stage::DrawTargets;
use crate::wire::{CreatorStageEntry, GradeSettings, PatinaSettings};

use self::dom::{get_input, get_select, input_f32, on_id, set_text};

pub use self::init::run;

const CANVAS_ID: &str = "creator-stage";
const NO_WEBGPU: &str =
    "The Character Creator requires WebGPU (Chrome/Edge desktop with hardware acceleration).";

#[derive(Clone, Copy, PartialEq)]
enum DragMode {
    Orbit,
    Pan,
}

#[derive(Clone, Copy)]
enum CamPreset {
    Full,
    Face,
    Bust,
    Back,
    Hero,
}

type StageLoad = (usize, Result<SplatLevel, String>);

struct CreatorApp {
    window: Window,
    document: Document,
    canvas: HtmlCanvasElement,
    gpu: Gpu,
    stages: Vec<CreatorStageEntry>,
    active_stage_idx: usize,
    splats: SplatLevel,
    background: background::Background,
    shadows: shadows::Shadows,
    swing: swing::Swing,
    swing_strength: f32,
    bench: capacity::Benchmark,
    effects: effects::Effects,
    splat_loading: Rc<RefCell<Option<StageLoad>>>,
    models: ModelStage,
    cloth: ClothStage,
    weights_inbox: Rc<RefCell<Option<Result<NedoWeights, String>>>>,
    pbr_env_gen: u64,
    pbr_settings: PbrLightSettings,
    atmosphere: AtmosphereStage,
    los_demo: bool,
    post: PostPass,
    motion_blur: MotionBlur,
    grade: GradeSettings,
    patina: PatinaSettings,
    parallax: Parallax,
    camera: OrbitCamera,
    camera_height_m: f32,
    previous_vp: Option<Mat4>,

    // Character & pose state
    hero_id: String,
    clip_id: String,
    weapon_id: String,
    anim_playing: bool,
    anim_speed: f32,
    clip_time_s: f32,
    turntable: bool,
    facing_deg: f32,

    // Wardrobe & cloth state
    wardrobe: Wardrobe,
    unsaved: std::collections::BTreeMap<String, Wardrobe>,
    selected_garment: usize,
    cloth_dirty: bool,
    last_rig: Option<BodyRigFrame>,

    // Interaction & timing
    drag: Option<(DragMode, f32, f32)>,
    timing: timing::Timing,
    listeners: Vec<Closure<dyn FnMut(web_sys::Event)>>,
}
