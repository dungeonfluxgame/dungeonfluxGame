//! Character Creator & NeDO WebGPU Cloth Simulation Demo (`/creator`).
//!
//! Reuses the exact battle engine renderer (`Gpu`, `SplatLevel`, `ModelStage`, `PostPass`,
//! `OrbitCamera`, `PbrEnvironment`) with zero gameplay: just the Gaussian-splat level background,
//! HDRI skybox, rigged PBR character + weapon prop, and GPU-resident NeDO cloth simulation
//! (Cape, Scarf, Shoulder Mantle, Battle Tabard, Waist Sash).

use std::cell::RefCell;
use std::rc::{Rc, Weak};

pub(crate) mod background;
mod capacity;
mod effects;
pub(crate) mod shadows;
mod shots;
pub(crate) mod swing;
mod timing;

use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::spawn_local;
use web_sys::{
    AddEventListenerOptions, Document, Element, EventTarget, HtmlCanvasElement, HtmlElement,
    HtmlInputElement, HtmlOptionElement, HtmlSelectElement, PointerEvent, UrlSearchParams,
    WheelEvent, Window,
};

use countersplat_render::camera::Mat4;

use crate::app::{Gpu, canvas_size};
use crate::atmosphere::gpu::AtmosphereStage;
use crate::atmosphere::{AtmosphereSettings, FowGridMapping, demo_los_visibility};
use crate::camera::OrbitCamera;
use crate::cloth_mesh::{
    BodyRigFrame, FabricPreset, GarmentKind, NedoWeights, hex_to_linear,
    wardrobe::{Cut, Wardrobe},
};
use crate::cloth_stage::ClothStage;
use crate::fetch;
use crate::follow::Pose as CameraPose;
use crate::model_stage::ModelStage;
use crate::motion_blur::MotionBlur;
use crate::patina::{self, Parallax, PatinaFrame};
use crate::pbr::PbrLightSettings;
use crate::post::{Finish, PostPass, SCENE_FORMAT, Source};
use crate::splat::{Cutaway, SplatLevel};
use crate::vfx_stage::DrawTargets;
use crate::view_cut::{CutHole, FLOOR_KEPT_M, MAX_HOLES, ViewCut};
use crate::wire::{
    CLOTH_WEIGHTS_FILE, CreatorStageEntry, CreatorStageList, GradeSettings, PatinaSettings,
    TiltShiftSettings, cloth_file_address, path,
};

// The order matches the garment surface vector passed to cloth_render.wgsl.
const SURFACE_INPUTS: [&str; 4] = ["cc-scale", "cc-relief", "cc-sheen", "cc-trim"];
const OUTERWEAR: [(&str, usize, &[Cut]); 2] =
    [("cc-coat", 3, &Cut::COATS), ("cc-cloak", 0, &Cut::CLOAKS)];

const CANVAS_ID: &str = "creator-stage";
const NO_WEBGPU: &str =
    "The Character Creator requires WebGPU (Chrome/Edge desktop with hardware acceleration).";

/// Palette swatches for quick cloth colour selection.
const SWATCHES: &[(&str, &str)] = &[
    ("Crimson", "#85171f"),
    ("Royal Navy", "#1e3766"),
    ("Forest Emerald", "#184c35"),
    ("Burnished Gold", "#b88222"),
    ("Obsidian", "#1d202b"),
    ("Ivory", "#dcd3bf"),
    ("Amethyst", "#4d236b"),
    ("Burnt Copper", "#8f3c1b"),
    ("Teal Silk", "#165c66"),
    ("Dusty Rose", "#8e3a4b"),
];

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

/// Entry point invoked from `app::start` when `creator.html` (`#creator-stage`) is active.
pub async fn run(document: &Document) -> Result<(), String> {
    let window = web_sys::window().ok_or("no browser window")?;
    let gpu_present = js_sys::Reflect::get(&window.navigator(), &JsValue::from_str("gpu"))
        .map(|gpu| !gpu.is_undefined() && !gpu.is_null())
        .unwrap_or(false);
    if !gpu_present {
        show_error(document, NO_WEBGPU);
        return Err(NO_WEBGPU.to_owned());
    }

    let stage_list: CreatorStageList = fetch::json(path::CREATOR_STAGE)
        .await
        .map_err(|e| format!("failed to load splat stages: {e}"))?;
    if stage_list.stages.is_empty() {
        return Err("battle host serves no Gaussian-splat levels".to_owned());
    }

    let query = window
        .location()
        .search()
        .ok()
        .and_then(|s| UrlSearchParams::new_with_str(&s).ok());
    let wanted_level = query.as_ref().and_then(|q| q.get("level"));
    let active_stage_idx = wanted_level
        .as_ref()
        .and_then(|id| stage_list.stages.iter().position(|s| &s.level.id == id))
        .unwrap_or(0);
    let initial_stage = &stage_list.stages[active_stage_idx];

    let canvas: HtmlCanvasElement = document
        .get_element_by_id(CANVAS_ID)
        .and_then(|e| e.dyn_into().ok())
        .ok_or("missing #creator-stage canvas")?;
    let (width, height, _) = canvas_size(&window, &canvas);
    canvas.set_width(width);
    canvas.set_height(height);

    let gpu = Gpu::new(&canvas, width, height)
        .await
        .map_err(|e| format!("{NO_WEBGPU} ({e})"))?;

    set_status(
        document,
        &format!(
            "Loading splat level \"{}\" & NeDO weights…",
            initial_stage.level.name
        ),
        false,
    );

    let splats = SplatLevel::load(&gpu.device, &gpu.queue, SCENE_FORMAT, &initial_stage.level)
        .await
        .map_err(|e| format!("{}: {e}", initial_stage.level.name))?;

    let mut models = ModelStage::with_previews(&gpu.device, &gpu.queue, true);
    models.set_prefer_high_poly_weapons(true);
    let default_hero = "maren".to_owned();
    models.want(&default_hero);
    let mut pbr_settings = PbrLightSettings {
        sweat_intensity: 0.72,
        sweat_beads: 0.88,
        sweat_flow: 0.80,
        sweat_skin_focus: 0.85,
        ..PbrLightSettings::default()
    };
    shadows::stage_sun(document, &initial_stage.level.id, &mut pbr_settings);
    models.set_pbr_settings(&gpu.queue, pbr_settings);
    let shadows = shadows::Shadows::new(&gpu.device, models.figure_layout());

    let cloth = ClothStage::new(&gpu.device, models.pbr_environment());
    let weights_inbox: Rc<RefCell<Option<Result<NedoWeights, String>>>> =
        Rc::new(RefCell::new(None));
    let inbox_clone = Rc::clone(&weights_inbox);
    spawn_local(async move {
        let addr = cloth_file_address(CLOTH_WEIGHTS_FILE);
        let res = fetch::bytes(&addr)
            .await
            .map_err(|e| e.to_string())
            .and_then(|b| NedoWeights::from_bytes(&b));
        *inbox_clone.borrow_mut() = Some(res);
    });

    let atmosphere = AtmosphereStage::new(&gpu.device, &gpu.queue);
    let post = PostPass::new(&gpu.device, gpu.view_format);
    let motion_blur = MotionBlur::new(&gpu.device);
    let mut camera = OrbitCamera::new(
        [
            initial_stage.stage_point[0],
            initial_stage.stage_point[1] + 0.92,
            initial_stage.stage_point[2],
        ],
        2.95,
        240.0,
    );
    camera.set_distance_range(0.55, 16.0);
    camera.set_lowest_eye(initial_stage.stage_point[1] + 0.25);
    camera.set_pose(CameraPose {
        target: [
            initial_stage.stage_point[0],
            initial_stage.stage_point[1] + 0.92,
            initial_stage.stage_point[2],
        ],
        distance_m: 2.95,
        yaw: 0.48,
        pitch: 0.22,
    });

    let grade = initial_stage.grade;
    let patina = PatinaSettings {
        enabled: true,
        dust: 0.0, // The portrait draws depth-tested world dust instead.
        dust_px: 4.5,
        rays: 0.25,
        grain: 0.015,
        vignette: 0.16,
        ..initial_stage.patina
    };

    let app = Rc::new(RefCell::new(CreatorApp {
        window: window.clone(),
        document: document.clone(),
        canvas: canvas.clone(),
        gpu,
        stages: stage_list.stages,
        active_stage_idx,
        splats,
        background: background::Background::default(),
        shadows,
        bench: capacity::Benchmark::default(),
        effects: effects::Effects::showcase(query.as_ref()),
        swing: swing::Swing::default(),
        swing_strength: 1.0,
        splat_loading: Rc::new(RefCell::new(None)),
        models,
        cloth,
        weights_inbox,
        pbr_env_gen: 0,
        pbr_settings,
        atmosphere,
        los_demo: false,
        post,
        motion_blur,
        grade,
        patina,
        parallax: Parallax::default(),
        camera,
        camera_height_m: 1.75,
        previous_vp: None,
        hero_id: default_hero,
        clip_id: query
            .as_ref()
            .and_then(|q| q.get("clip"))
            .filter(|id| swing::supports(id))
            .unwrap_or_else(|| "combat_idle".to_owned()),
        weapon_id: "longsword".to_owned(),
        anim_playing: true,
        anim_speed: 1.0,
        clip_time_s: 0.0,
        turntable: false,
        facing_deg: 0.0,
        wardrobe: Wardrobe::default(),
        unsaved: std::collections::BTreeMap::new(),
        selected_garment: 0,
        cloth_dirty: true,
        last_rig: None,
        drag: None,
        timing: timing::Timing::new(false),
        listeners: Vec::new(),
    }));

    app.borrow_mut().load_wardrobe();
    populate_ui(&app)?;
    wire_events(&app)?;
    capacity::bind(&app)?;
    shots::bind(&app, query.as_ref())?;
    start_frame_loop(app, &window)?;
    Ok(())
}

impl CreatorApp {
    fn stage_point(&self) -> [f32; 3] {
        self.stages
            .get(self.active_stage_idx)
            .map_or([0.0, 0.0, 0.0], |s| s.stage_point)
    }

    fn apply_cam_preset(&mut self, preset: CamPreset) {
        self.previous_vp = None;
        let base = self.stage_point();
        let facing_rad = self.facing_deg.to_radians();
        let mut pose = match preset {
            CamPreset::Full => CameraPose {
                target: [base[0], base[1] + 0.92, base[2]],
                distance_m: 2.95,
                yaw: facing_rad + 0.45,
                pitch: 0.22,
            },
            CamPreset::Face => CameraPose {
                target: [base[0], base[1] + 1.54, base[2]],
                distance_m: 0.78,
                yaw: facing_rad + 0.26,
                pitch: 0.10,
            },
            CamPreset::Bust => CameraPose {
                target: [base[0], base[1] + 1.38, base[2]],
                distance_m: 1.35,
                yaw: facing_rad + 0.35,
                pitch: 0.18,
            },
            CamPreset::Back => CameraPose {
                target: [base[0], base[1] + 1.0, base[2]],
                distance_m: 2.55,
                yaw: facing_rad + std::f32::consts::PI - 0.32,
                pitch: 0.22,
            },
            CamPreset::Hero => CameraPose {
                target: [base[0], base[1] + 1.05, base[2]],
                distance_m: 2.4,
                yaw: facing_rad - 0.55,
                pitch: 0.16,
            },
        };
        let scale = self.camera_height_m / 1.75;
        pose.target[1] = base[1] + (pose.target[1] - base[1]) * scale;
        pose.distance_m *= scale;
        self.camera.set_pose(pose);
    }

    fn switch_level(&mut self, idx: usize) {
        let Some(entry) = self.stages.get(idx).cloned() else {
            return;
        };
        self.active_stage_idx = idx;
        self.grade = entry.grade;
        if !self.shadows.sun_edited {
            shadows::stage_sun(&self.document, &entry.level.id, &mut self.pbr_settings);
            self.models
                .set_pbr_settings(&self.gpu.queue, self.pbr_settings);
        }
        self.pbr_env_gen = 0;
        self.camera.set_lowest_eye(entry.stage_point[1] + 0.25);
        self.apply_cam_preset(CamPreset::Full);
        self.cloth_dirty = true;
        set_status(
            &self.document,
            &format!("Loading splat level \"{}\"…", entry.level.name),
            false,
        );
        let device = self.gpu.device.clone();
        let queue = self.gpu.queue.clone();
        let slot = Rc::clone(&self.splat_loading);
        spawn_local(async move {
            let res = SplatLevel::load(&device, &queue, SCENE_FORMAT, &entry.level)
                .await
                .map_err(|e| e.to_string());
            *slot.borrow_mut() = Some((idx, res));
        });
    }

    fn outfit_key(&self) -> String {
        format!("dungeonflux.creator.wardrobe.v1.{}", self.hero_id)
    }

    fn load_wardrobe(&mut self) {
        let storage = self.window.local_storage().ok().flatten();
        let transient = self.unsaved.get(&self.hero_id);
        self.wardrobe = transient
            .cloned()
            .or_else(|| {
                let json = storage.as_ref()?.get_item(&self.outfit_key()).ok()??;
                Wardrobe::restore(&json)
            })
            .unwrap_or_default();
        self.outfit_note(storage.is_some() && transient.is_none());
        self.selected_garment = self
            .wardrobe
            .worn
            .iter()
            .position(|s| s.enabled && s.kind == GarmentKind::Tabard)
            .or_else(|| self.wardrobe.worn.iter().position(|s| s.enabled))
            .unwrap_or(0);
    }

    fn outfit_note(&self, persistent: bool) {
        let text = if persistent {
            "Outfits save per character on this device."
        } else {
            "Outfits last until you close or reload this tab."
        };
        set_text(&self.document, "cc-outfit-note", text);
    }

    fn save_wardrobe(&mut self) {
        let saved = self
            .window
            .local_storage()
            .ok()
            .flatten()
            .and_then(|store| {
                let json = serde_json::to_string(&self.wardrobe).ok()?;
                store.set_item(&self.outfit_key(), &json).ok()
            })
            .is_some();
        if saved {
            self.unsaved.remove(&self.hero_id);
        } else {
            self.unsaved
                .insert(self.hero_id.clone(), self.wardrobe.clone());
        }
        self.outfit_note(saved);
    }

    fn sync_outfit(&self) {
        for (id, slot, _) in OUTERWEAR {
            let spec = self.wardrobe.worn[slot];
            if let Some(sel) = get_select(&self.document, id) {
                sel.set_value(if spec.enabled {
                    spec.cut.label(spec.kind)
                } else {
                    ""
                });
            }
        }
        for piece in &self.wardrobe.worn {
            let id = piece.kind.id();
            let name = piece.cut.label(piece.kind);
            if let Some(cb) = get_input(&self.document, &format!("cc-g-cb-{id}")) {
                cb.set_checked(piece.enabled);
                let _ = cb.set_attribute("aria-label", name);
            }
            set_text(&self.document, &format!("cc-g-name-{id}"), name);
            set_text(
                &self.document,
                &format!("cc-g-tag-{id}"),
                piece.fabric.label(),
            );
        }
        self.sync_garment_editor_ui();
    }

    fn sync_garment_editor_ui(&self) {
        let spec = self.wardrobe.worn[self.selected_garment];
        if let Some(sel) = get_select(&self.document, "cc-fabric") {
            sel.set_value(spec.fabric.id());
        }
        if let Some(inp) = get_input(&self.document, "cc-length") {
            inp.set_value(&format!("{:.2}", spec.length_scale));
        }
        set_text(
            &self.document,
            "cc-length-v",
            &format!("{:.2}", spec.length_scale),
        );
        if let Some(inp) = get_input(&self.document, "cc-width") {
            inp.set_value(&format!("{:.2}", spec.width_scale));
        }
        set_text(
            &self.document,
            "cc-width-v",
            &format!("{:.2}", spec.width_scale),
        );
        if let Some(inp) = get_input(&self.document, "cc-colour") {
            inp.set_value(&linear_to_hex(spec.colour));
        }
        for (id, value) in SURFACE_INPUTS.into_iter().zip(spec.surface) {
            if let Some(inp) = get_input(&self.document, id) {
                inp.set_value(&value.to_string());
            }
            set_text(&self.document, &format!("{id}-v"), &format!("{value:.2}×"));
        }
        // Highlight selected garment card
        for (i, g) in GarmentKind::ALL.iter().enumerate() {
            if let Some(el) = self
                .document
                .get_element_by_id(&format!("cc-g-row-{}", g.id()))
            {
                let _ = if i == self.selected_garment {
                    el.class_list().add_1("selected")
                } else {
                    el.class_list().remove_1("selected")
                };
            }
        }
    }

    fn reset_timing(&mut self, capped: bool) {
        self.timing = timing::Timing::new(capped);
        self.previous_vp = None;
        self.bench.restart_timing(&self.document);
        for (id, text) in [("cc-fps", "-- FPS"), ("cc-ms", "--"), ("cc-peak", "--")] {
            set_text(&self.document, id, text);
        }
        if let Some(button) = self.document.get_element_by_id("cc-cap") {
            let _ = button.set_attribute("aria-pressed", if capped { "true" } else { "false" });
        }
    }

    fn tick(&mut self, now_ms: f64) -> Result<(), String> {
        if self.document.hidden() {
            return Ok(());
        }
        let Some(elapsed_ms) = self.timing.begin(now_ms) else {
            return Ok(());
        };
        // Keep the existing safety ceiling for discontinuities.
        let dt_ms = elapsed_ms.min(100.0);
        let dt_s = (dt_ms / 1000.0) as f32;

        // 1. Poll async NeDO weights load
        if let Some(result) = self.weights_inbox.borrow_mut().take() {
            match result {
                Ok(weights) => {
                    self.cloth.set_weights(&self.gpu.device, &weights);
                    self.cloth_dirty = true;
                    set_status(
                        &self.document,
                        "NeDO WebGPU weights ready (width=96, fp16 coalesced)",
                        false,
                    );
                }
                Err(err) => {
                    set_status(&self.document, &format!("NeDO weights failed: {err}"), true);
                }
            }
        }

        // 2. Poll async level switch
        if let Some((idx, result)) = self.splat_loading.borrow_mut().take() {
            match result {
                Ok(loaded) => {
                    self.splats = loaded;
                    self.background.invalidate();
                    self.previous_vp = None;
                    self.active_stage_idx = idx;
                    self.pbr_env_gen = 0;
                    if let Some(st) = self.stages.get(idx) {
                        set_status(
                            &self.document,
                            &format!("Stage: {} · HDRI IBL active", st.level.name),
                            false,
                        );
                    }
                }
                Err(err) => set_status(&self.document, &format!("Level load failed: {err}"), true),
            }
        }

        // 3. Resize canvas if viewport changed
        let (width, height, css) = canvas_size(&self.window, &self.canvas);
        let (width, height) = self.effects.size(
            width,
            height,
            self.gpu.device.limits().max_texture_dimension_2d,
        );
        if width != self.canvas.width() || height != self.canvas.height() {
            self.previous_vp = None;
            self.canvas.set_width(width);
            self.canvas.set_height(height);
        }
        self.gpu.resize(width, height);

        // 4. Advance animation & turntable
        if !self.bench.active() && self.anim_playing {
            self.clip_time_s += dt_s * self.anim_speed;
        }
        if !self.bench.active() && self.turntable {
            self.facing_deg = (self.facing_deg + dt_s * 34.0 + 180.0).rem_euclid(360.0) - 180.0;
            if let Some(inp) = get_input(&self.document, "cc-yaw") {
                inp.set_value(&format!("{:.0}", self.facing_deg));
            }
            set_text(
                &self.document,
                "cc-yaw-v",
                &format!("{:.0}°", self.facing_deg),
            );
        }

        // 5. Update splats, HDRI PBR cubemap, character rig, and cloth
        self.pbr_env_gen = self.splats.sync_pbr_environment(
            self.pbr_env_gen,
            |cubemap, exposure, rotation_deg| {
                self.models
                    .set_pbr_cubemap(&self.gpu.queue, cubemap, exposure, rotation_deg);
                self.pbr_settings.env_rotation_deg = rotation_deg;
                self.models
                    .set_pbr_settings(&self.gpu.queue, self.pbr_settings);
            },
        );

        self.models
            .receive(&self.gpu.device, &self.gpu.queue, now_ms);
        let stage_pt = self.stage_point();
        let mut swing_sample = None;
        let pose_ms = if self.bench.active() {
            let before = self.bench.now();
            self.update_crowd(stage_pt, dt_s);
            self.bench.now() - before
        } else {
            let heading = self.facing_deg.to_radians();
            let weapon = (!self.weapon_id.is_empty()).then_some(self.weapon_id.as_str());
            let capture = self.swing_strength > 0.0
                && !self.effects.vectors
                && self.anim_playing
                && self.anim_speed > 0.0
                && weapon.is_some()
                && swing::supports(&self.clip_id);
            let mut record = |phase, anchors| swing_sample = Some((phase, anchors));
            let skel = self.models.update_showcase(
                &self.gpu.device,
                &self.gpu.queue,
                &self.hero_id,
                &self.clip_id,
                self.clip_time_s,
                stage_pt,
                heading,
                weapon,
                self.wardrobe.worn.iter().any(|s| s.enabled),
                "showcase",
                false,
                if capture { Some(&mut record) } else { None },
            );

            if let Some(mut rig) = skel {
                if !self.cloth_dirty
                    && let Some(previous) = self.last_rig.as_ref()
                {
                    rig.release_contacts(previous, dt_s);
                }
                if self.cloth_dirty && self.cloth.has_weights() {
                    self.previous_vp = None;
                    self.cloth.rebuild_wardrobe(
                        &self.gpu.device,
                        &self.gpu.queue,
                        &self.wardrobe.worn,
                        &rig,
                    );
                    self.cloth_dirty = false;
                }
                self.last_rig = Some(rig);
            }

            0.0
        };
        // Preserve the artist's orbit, zoom and pan in body-relative units
        // when the next character arrives, including after a slow GLB load.
        if !self.bench.active()
            && let Some(rig) = &self.last_rig
            && rig.height_m.is_finite()
            && rig.height_m > 0.
            && (rig.height_m - self.camera_height_m).abs() > 0.001
        {
            let scale = rig.height_m / self.camera_height_m;
            let mut pose = self.camera.pose();
            for (coord, base) in pose.target.iter_mut().zip(stage_pt) {
                *coord = base + (*coord - base) * scale;
            }
            pose.distance_m *= scale;
            self.camera.set_pose(pose);
            self.camera_height_m = rig.height_m;
            self.previous_vp = None;
        }
        let camera = self.camera.frame(width, height);
        // Record cloth, splat, character and post passes in a single encoder.
        let frame = match self.gpu.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(tex)
            | wgpu::CurrentSurfaceTexture::Suboptimal(tex) => tex,
            wgpu::CurrentSurfaceTexture::Timeout
            | wgpu::CurrentSurfaceTexture::Occluded
            | wgpu::CurrentSurfaceTexture::Outdated => return Ok(()),
            wgpu::CurrentSurfaceTexture::Lost | wgpu::CurrentSurfaceTexture::Validation => {
                self.gpu
                    .surface
                    .configure(&self.gpu.device, &self.gpu.config);
                return Ok(());
            }
        };
        let color = frame.texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(self.gpu.view_format),
            ..Default::default()
        });
        let mut encoder = self
            .gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("creator frame"),
            });

        // 6a. GPU NeDO Cloth Compute Pass
        let capped = self.timing.capped();
        let mut step = |cloth: &mut ClothStage, rig: &BodyRigFrame, corrections| {
            // The normal solver clamps its substeps to 1/60 s. Use its
            // existing long-frame subdivision only when it would drop time.
            let mut settings = cloth.settings();
            let adaptive = capped && !settings.gameplay && dt_s > settings.substeps as f32 / 60.0;
            if adaptive {
                settings.gameplay = true;
                cloth.set_settings(settings);
            }
            cloth.step(&self.gpu.queue, &mut encoder, rig, dt_s, corrections);
            if adaptive {
                // Preserve the updated gust decay and the selected quality.
                let mut settings = cloth.settings();
                settings.gameplay = false;
                cloth.set_settings(settings);
            }
        };
        if self.bench.active() {
            let frame = self.bench.gameplay_frame();
            for (index, actor) in self.bench.actors.iter_mut().enumerate() {
                if let Some(rig) = &actor.rig {
                    let corrections = self.timing.party_corrections(frame, index);
                    step(&mut actor.cloth, rig, corrections);
                }
            }
        } else if let Some(rig) = &self.last_rig {
            step(&mut self.cloth, rig, None);
        }

        // 6b. Gaussian Splat Level + HDRI Skybox (with view-cut peephole + high roof cutaway so
        // no foreground wall or low ceiling ever blocks the hero or the HDR sky composition)
        let mut holes = [CutHole::default(); MAX_HOLES];
        holes[0] = CutHole {
            centre: [stage_pt[0], stage_pt[1] + 0.95, stage_pt[2]],
            radius_m: if self.bench.active() { 5.4 } else { 1.55 },
            floor_y_m: stage_pt[1] + FLOOR_KEPT_M,
            strength: 1.0,
        };
        self.splats.set_view_cut(Some(ViewCut {
            holes,
            count: 1,
            focus_m: None,
        }));
        let roof_cut = Cutaway {
            centre_m: stage_pt,
            radius_m: 6.5,
            ceiling_y_m: stage_pt[1] + 2.8,
            depth_m: 6.5,
        };
        let pictures = self
            .post
            .pictures(&self.gpu.device, width, height, &self.gpu.depth);
        let velocity = self.motion_blur.velocity_target(
            &self.gpu.device,
            (width, height),
            &self.gpu.depth,
            &pictures.scene,
        );
        self.background.draw(
            &self.gpu,
            &mut encoder,
            &pictures.scene,
            &mut self.splats,
            &camera,
            &roof_cut,
            self.bench.active(),
            self.shadows.active(),
            self.pbr_env_gen,
            (now_ms / 1000.0) as f32,
        );

        if self.shadows.active()
            && let Some(saved) = &self.background.targets
        {
            self.shadows.draw(
                &self.gpu,
                &mut encoder,
                &pictures.scene,
                saved,
                &camera,
                stage_pt,
                &self.pbr_settings,
                &self.models,
                &self.cloth,
                &self.bench,
            );
        }

        // 6c. Rigged PBR Character + Weapon
        let vp = camera.view_projection();
        let previous = self.previous_vp.replace(vp);
        let prev_vp = previous.unwrap_or(vp);
        // Motion vectors span one frame. Expose for a fixed time, even on a
        // fast display, and skip discontinuities after cuts or a suspended tab.
        let blurring = previous.is_some()
            && dt_ms < 80.0
            && (self.effects.shutter_ms > 0.0 || self.effects.vectors)
            && self.motion_blur.write_scene_velocity(
                &self.gpu.queue,
                &mut encoder,
                self.bench.active() && self.background.reused && vp == prev_vp,
                &crate::motion_blur::Exposure {
                    frame: &camera,
                    previous: &prev_vp,
                    samples: 11,
                    share: self.effects.shutter_ms / (dt_ms as f32).max(4.0),
                    show_velocity: self.effects.vectors,
                },
            );
        // The benchmark uses a level tabletop on top of the scan. Keep the
        // backdrop colour and its camera motion, but discard uneven scan depth
        // so stones cannot hide models or grid squares. Actors write fresh
        // depth here, preserving all model, cloth and grid occlusion.
        if self.bench.active() {
            let _tabletop = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("creator benchmark tabletop depth"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.gpu.depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        }
        let targets = DrawTargets {
            colour: &pictures.scene,
            velocity: &velocity,
            depth: &self.gpu.depth,
        };
        self.models
            .set_camera(&self.gpu.queue, &camera, &prev_vp, now_ms);
        self.models.draw(&mut encoder, &targets);

        // 6d. GPU NeDO PBR Cloth Garments (drawn directly from compute vertex buffer!)
        self.cloth
            .set_camera(&self.gpu.queue, &camera, &prev_vp, now_ms);
        if self.bench.active() {
            self.cloth.draw_group(
                &mut encoder,
                &targets,
                self.bench.actors.iter().map(|a| &a.cloth),
            );
        } else {
            self.cloth.draw(&mut encoder, &targets);
        }
        let height_m = self.last_rig.as_ref().map_or(1.75, |rig| rig.height_m);
        let lights = if self.bench.active() || self.last_rig.is_some() {
            self.effects.draw_vfx(
                &self.gpu,
                &mut encoder,
                &targets,
                &camera,
                &prev_vp,
                stage_pt,
                height_m,
                now_ms,
                if blurring && !self.effects.vectors {
                    self.effects.shutter_ms / (dt_ms as f32).max(4.0)
                } else {
                    0.0
                },
            )
        } else {
            Default::default()
        };

        // 6d+. Volumetric Height Fog, Swirling Ground Mist, 3D World Dust & Optional LoS Preview
        let cs = self.cloth.settings();
        let wind_rad = cs.wind_azimuth_deg.to_radians();
        let mut atmo_settings: AtmosphereSettings = self.atmosphere.settings();
        atmo_settings.wind_xz = [wind_rad.sin(), wind_rad.cos()];
        // Use the battlefield volume at the aerial camera. The portrait depth
        // proxy assumes one central figure and would fog the other actors.
        let mut air = if self.bench.active() {
            AtmosphereSettings {
                portrait: false,
                fog_density: atmo_settings.fog_density.min(0.010),
                fog_mist_amount: atmo_settings.fog_mist_amount.min(0.13),
                dust_amount: atmo_settings.dust_amount.min(0.28),
                dust_size: 0.85,
                ..atmo_settings
            }
        } else {
            atmo_settings
        };
        // Keep near-field contrast in the print without thinning the distant
        // dust or changing the user's preset. The aerial view already caps fog.
        let film = self.effects.film_strength();
        air.fog_start_m += 1.15 * film;
        air.fog_mist_amount *= 1.0 - 0.48 * film;
        self.atmosphere.set_settings(air);
        self.atmosphere.draw(
            &self.gpu.device,
            &self.gpu.queue,
            &mut encoder,
            &pictures.scene,
            &self.gpu.depth,
            &camera,
            [stage_pt[0], stage_pt[1] + 1.0, stage_pt[2]],
            stage_pt[1],
            (now_ms / 1000.0) as f32,
            dt_s,
            &self.pbr_settings,
            lights,
            self.bench.active(),
        );

        self.atmosphere.set_settings(atmo_settings);

        // 6e. Battle Engine Post Pass (ACES Filmic Grade + Patina)
        let pose = self.camera.pose();
        let patina_frame = PatinaFrame {
            time_s: (now_ms / 1000.0) as f32,
            pose,
            parallax: self.parallax.step(pose),
            paused: 0.0,
        };
        let (source, marked) = if blurring {
            self.motion_blur.draw(&mut encoder, &pictures.moved);
            (Source::Moved, &pictures.moved)
        } else {
            (Source::Scene, &pictures.scene)
        };
        // Use the same HDR target in either shutter mode, after camera blur
        // so the arc never picks up the background motion vectors.
        if let Some((phase, anchors)) = swing_sample {
            if previous.is_none() {
                self.swing.clear();
            }
            let heading = self.facing_deg.to_radians();
            self.swing.sample(phase, anchors, now_ms, stage_pt, heading);
            self.swing.draw(
                &self.gpu,
                &mut encoder,
                marked,
                &vp,
                stage_pt,
                heading,
                self.swing_strength,
            );
        } else {
            self.swing.clear();
        }
        self.effects.draw_marks(
            &self.gpu,
            &mut encoder,
            marked,
            &camera,
            &prev_vp,
            stage_pt,
            now_ms,
        );
        let tilt = TiltShiftSettings {
            enabled: self.effects.tilt > 0.0 && !self.effects.vectors,
            blur_px: self.effects.tilt,
            height: 0.42,
            feather: 0.24,
            ..Default::default()
        };
        let grade = self.effects.grade(self.grade);
        self.post.set_film(film, self.effects.high_fantasy());
        let finish = Finish {
            tilt: &tilt,
            lens: [[0.; 4]; 2],
            centre: 0.5,
            figures: &[],
            grade: &grade,
            raw: self.effects.raw() || (blurring && self.effects.vectors),
            patina: patina::uniform(&self.patina, &patina_frame),
        };
        self.post
            .draw(&self.gpu.queue, &mut encoder, &color, source, &finish);
        self.effects
            .draw_dice(&self.gpu, &mut encoder, &color, [css.0, css.1], now_ms);

        self.gpu.queue.submit(std::iter::once(encoder.finish()));
        self.gpu.queue.present(frame);
        // Measure timestamp intervals between successful presents. A skipped
        // display tick or unavailable surface cannot count as another frame.
        let Some((interval, reading)) = self.timing.presented(now_ms) else {
            return Ok(());
        };
        if self.bench.active() {
            self.measure_crowd(interval, pose_ms);
        }
        if let Some(reading) = reading {
            let fps = reading.fps.round() as u32;
            if let Some(el) = self.document.get_element_by_id("cc-fps") {
                el.set_text_content(Some(&format!("{fps} FPS")));
                let cls = if fps >= 30 {
                    "cc-fps"
                } else if fps >= 20 {
                    "cc-fps warn"
                } else {
                    "cc-fps low"
                };
                el.set_class_name(cls);
            }
            set_text(&self.document, "cc-ms", &format!("{:.1}", reading.mean_ms));
            set_text(
                &self.document,
                "cc-peak",
                &format!("{:.1}", reading.peak_ms),
            );
            let (verts, tris) = if self.bench.active() {
                self.bench.stats()
            } else {
                self.cloth.stats()
            };
            set_text(
                &self.document,
                "cc-cloth-stats",
                &format!("{verts}v / {tris}t"),
            );
            let cs = self.cloth.settings();
            let nedo_txt = if self.bench.active() {
                if capped && self.bench.gameplay_frame().is_some() {
                    "Gameplay 1/3".to_owned()
                } else {
                    self.bench.label()
                }
            } else if cs.paused {
                "Paused".to_owned()
            } else {
                format!("{}×{} iters", cs.substeps, cs.iterations)
            };
            set_text(&self.document, "cc-nedo-stats", &nedo_txt);
            let splats_k = self.splats.resident_splats() / 1000;
            let rendering = if self.background.reused {
                "Cached"
            } else {
                "Live"
            };
            set_text(
                &self.document,
                "cc-rendering",
                &format!("{width} × {height} · {rendering} backdrop"),
            );
            set_text(&self.document, "cc-splats", &format!("{splats_k}k"));
        }

        Ok(())
    }
}

// --- DOM Population & Event Binding (100% Rust/WASM, zero JS logic) ---

fn populate_ui(app: &Rc<RefCell<CreatorApp>>) -> Result<(), String> {
    let st = app.borrow();
    let doc = &st.document;

    if let Some(select) = get_select(doc, "cc-clip") {
        select.set_value(&st.clip_id);
    }
    // 1. Splat Level dropdown
    if let Some(select) = get_select(doc, "cc-level") {
        select.set_inner_html("");
        for (i, entry) in st.stages.iter().enumerate() {
            let opt: HtmlOptionElement = doc
                .create_element("option")
                .map_err(|_| "option")?
                .dyn_into()
                .map_err(|_| "option")?;
            opt.set_value(&i.to_string());
            opt.set_text_content(Some(&entry.level.name));
            if i == st.active_stage_idx {
                opt.set_selected(true);
            }
            let _ = select.append_child(&opt);
        }
    }

    // 2. Garment toggle checklist
    for (id, slot, cuts) in OUTERWEAR {
        if let Some(sel) = get_select(doc, id) {
            for cut in cuts {
                let option = doc.create_element("option").map_err(|_| "option")?;
                option.set_text_content(Some(cut.label(GarmentKind::ALL[slot])));
                let _ = sel.append_child(&option);
            }
        }
    }
    if let Some(container) = doc.get_element_by_id("cc-garments") {
        container.set_inner_html("");
        for (idx, spec) in st.wardrobe.worn.iter().enumerate() {
            let row = doc.create_element("div").map_err(|_| "div")?;
            row.set_id(&format!("cc-g-row-{}", spec.kind.id()));
            row.set_class_name(if idx == st.selected_garment {
                "cc-garment-item selected"
            } else {
                "cc-garment-item"
            });

            let cb: HtmlInputElement = doc
                .create_element("input")
                .map_err(|_| "input")?
                .dyn_into()
                .map_err(|_| "input")?;
            cb.set_type("checkbox");
            cb.set_id(&format!("cc-g-cb-{}", spec.kind.id()));
            cb.set_checked(spec.enabled);

            let name = doc.create_element("span").map_err(|_| "span")?;
            name.set_id(&format!("cc-g-name-{}", spec.kind.id()));
            name.set_class_name("cc-garment-name");
            name.set_text_content(Some(spec.kind.label()));

            let tag = doc.create_element("span").map_err(|_| "span")?;
            tag.set_id(&format!("cc-g-tag-{}", spec.kind.id()));
            tag.set_class_name("cc-garment-tag");
            tag.set_text_content(Some(spec.fabric.label()));

            let _ = row.append_child(&cb);
            let _ = row.append_child(&name);
            let _ = row.append_child(&tag);
            let _ = container.append_child(&row);
        }
    }

    // 3. Colour swatches
    if let Some(sw_box) = doc.get_element_by_id("cc-swatches") {
        sw_box.set_inner_html("");
        for (idx, (label, hex)) in SWATCHES.iter().enumerate() {
            let btn = doc.create_element("button").map_err(|_| "button")?;
            btn.set_id(&format!("cc-sw-{idx}"));
            btn.set_class_name("cc-swatch");
            let _ = btn.set_attribute("type", "button");
            let _ = btn.set_attribute("title", label);
            let _ = btn.set_attribute("data-hex", hex);
            let _ = btn.set_attribute("style", &format!("background:{hex}"));
            let _ = sw_box.append_child(&btn);
        }
    }

    st.sync_outfit();
    Ok(())
}

fn wire_events(app: &Rc<RefCell<CreatorApp>>) -> Result<(), String> {
    effects::bind(app)?;
    let (doc, canvas) = {
        let st = app.borrow();
        (st.document.clone(), st.canvas.clone())
    };

    on_id(app, &doc, "cc-cap", "click", |st, _| {
        st.reset_timing(!st.timing.capped());
    })?;
    on(app, doc.as_ref(), "visibilitychange", true, |st, _| {
        st.reset_timing(st.timing.capped());
    })?;

    // Canvas pointer orbit / pan / zoom
    on(app, &canvas, "pointerdown", true, |st, ev| {
        if let Some(pe) = ev.dyn_ref::<PointerEvent>() {
            let mode = if pe.button() == 2 || pe.shift_key() {
                DragMode::Pan
            } else {
                DragMode::Orbit
            };
            st.drag = Some((mode, pe.client_x() as f32, pe.client_y() as f32));
            let _ = st.canvas.set_pointer_capture(pe.pointer_id());
        }
    })?;
    on(app, &canvas, "pointermove", true, |st, ev| {
        if let (Some((mode, lx, ly)), Some(pe)) = (st.drag, ev.dyn_ref::<PointerEvent>()) {
            let (nx, ny) = (pe.client_x() as f32, pe.client_y() as f32);
            let (dx, dy) = (nx - lx, ny - ly);
            match mode {
                DragMode::Orbit => st.camera.orbit(dx, dy),
                DragMode::Pan => st
                    .camera
                    .pan(dx, dy, st.canvas.client_height().max(1) as f32),
            }
            st.drag = Some((mode, nx, ny));
        }
    })?;
    for kind in ["pointerup", "pointercancel"] {
        on(app, &canvas, kind, true, |st, _| st.drag = None)?;
    }
    on(app, &canvas, "wheel", false, |st, ev| {
        if let Some(we) = ev.dyn_ref::<WheelEvent>() {
            we.prevent_default();
            st.camera.zoom(we.delta_y() as f32);
        }
    })?;
    on(app, &canvas, "contextmenu", false, |_, ev| {
        ev.prevent_default()
    })?;

    // Drawer toggle
    on_id(app, &doc, "cc-drawer-toggle", "click", |st, _| {
        if let Some(drawer) = st.document.get_element_by_id("cc-drawer") {
            let _ = drawer.class_list().toggle("collapsed");
        }
    })?;

    // Camera presets
    if let Ok(buttons) = doc.query_selector_all("[data-cam]") {
        for i in 0..buttons.length() {
            if let Some(node) = buttons.item(i)
                && let Ok(el) = node.dyn_into::<Element>()
            {
                let key = el.get_attribute("data-cam").unwrap_or_default();
                let preset = match key.as_str() {
                    "face" => CamPreset::Face,
                    "bust" => CamPreset::Bust,
                    "back" => CamPreset::Back,
                    "hero" => CamPreset::Hero,
                    _ => CamPreset::Full,
                };
                on_el(app, &el, "click", move |st, _| {
                    st.apply_cam_preset(preset);
                    if let Ok(all) = st.document.query_selector_all("[data-cam]") {
                        for j in 0..all.length() {
                            if let Some(n) = all.item(j)
                                && let Ok(b) = n.dyn_into::<Element>()
                            {
                                let active =
                                    b.get_attribute("data-cam").as_deref() == Some(key.as_str());
                                let _ = if active {
                                    b.class_list().add_1("active")
                                } else {
                                    b.class_list().remove_1("active")
                                };
                            }
                        }
                    }
                })?;
            }
        }
    }

    // Character, clip, weapon, anim speed, facing, play, turntable
    on_id(app, &doc, "cc-hero", "change", |st, ev| {
        if let Some(sel) = ev
            .target()
            .and_then(|t| t.dyn_into::<HtmlSelectElement>().ok())
        {
            let id = sel.value();
            st.hero_id = id.clone();
            st.previous_vp = None;
            st.load_wardrobe();
            st.sync_outfit();
            st.last_rig = None;
            st.models.want(&id);
            st.cloth_dirty = true;
        }
    })?;
    on_id(app, &doc, "cc-clip", "change", |st, ev| {
        if let Some(sel) = ev
            .target()
            .and_then(|t| t.dyn_into::<HtmlSelectElement>().ok())
        {
            st.clip_id = sel.value();
            st.clip_time_s = 0.0;
            st.previous_vp = None;
        }
    })?;
    on_id(app, &doc, "cc-weapon", "change", |st, ev| {
        if let Some(sel) = ev
            .target()
            .and_then(|t| t.dyn_into::<HtmlSelectElement>().ok())
        {
            st.weapon_id = sel.value();
            st.previous_vp = None;
        }
    })?;
    on_id(app, &doc, "cc-weapon-lod", "change", |st, ev| {
        if let Some(sel) = ev
            .target()
            .and_then(|t| t.dyn_into::<HtmlSelectElement>().ok())
        {
            st.models.set_prefer_high_poly_weapons(sel.value() != "low");
            st.previous_vp = None;
        }
    })?;
    on_id(app, &doc, "cc-anim-speed", "input", |st, ev| {
        if let Some(v) = input_f32(ev) {
            st.anim_speed = v;
            set_text(&st.document, "cc-anim-speed-v", &format!("{v:.2}x"));
        }
    })?;
    on_id(app, &doc, "cc-tip-blur", "input", |st, ev| {
        if let Some(v) = input_f32(ev) {
            st.swing_strength = v;
            if v == 0.0 {
                st.swing.clear();
                set_text(&st.document, "cc-tip-blur-v", "Off");
            } else {
                set_text(&st.document, "cc-tip-blur-v", &format!("{v:.2}\u{d7}"));
            }
        }
    })?;
    on_id(app, &doc, "cc-yaw", "input", |st, ev| {
        st.swing.clear();
        if let Some(v) = input_f32(ev) {
            if (st.facing_deg - v).abs() > 25.0 {
                st.previous_vp = None;
            }
            st.facing_deg = v;
            set_text(&st.document, "cc-yaw-v", &format!("{v:.0}°"));
        }
    })?;
    on_id(app, &doc, "cc-play-anim", "click", |st, _| {
        st.swing.clear();
        st.anim_playing = !st.anim_playing;
        if let Some(btn) = st.document.get_element_by_id("cc-play-anim") {
            btn.set_text_content(Some(if st.anim_playing {
                "Pause Pose"
            } else {
                "Play Pose"
            }));
            let _ = btn.class_list().toggle("active");
        }
    })?;
    on_id(app, &doc, "cc-turntable", "click", |st, _| {
        st.turntable = !st.turntable;
        if let Some(btn) = st.document.get_element_by_id("cc-turntable") {
            let _ = btn.class_list().toggle("active");
        }
    })?;

    // Garment toggles & selection
    for (id, slot, cuts) in OUTERWEAR {
        on_id(app, &doc, id, "change", move |st, _| {
            if let Some(sel) = get_select(&st.document, id) {
                let value = sel.value();
                let selected = cuts
                    .iter()
                    .copied()
                    .find(|cut| cut.label(GarmentKind::ALL[slot]) == value);
                st.wardrobe.equip(slot, selected);
                st.selected_garment = slot;
                st.cloth_dirty = true;
                st.sync_outfit();
                st.save_wardrobe();
            }
        })?;
    }
    // Commit on release, while live slider input keeps using the fast material path.
    for id in SURFACE_INPUTS
        .into_iter()
        .chain(["cc-colour", "cc-length", "cc-width"])
    {
        on_id(app, &doc, id, "change", |st, _| st.save_wardrobe())?;
    }
    for (idx, kind) in GarmentKind::ALL.iter().enumerate() {
        let row_id = format!("cc-g-row-{}", kind.id());
        let cb_id = format!("cc-g-cb-{}", kind.id());
        on_id(app, &doc, &row_id, "click", move |st, _| {
            st.selected_garment = idx;
            st.sync_garment_editor_ui();
        })?;
        on_id(app, &doc, &cb_id, "change", move |st, ev| {
            if let Some(cb) = ev
                .target()
                .and_then(|t| t.dyn_into::<HtmlInputElement>().ok())
            {
                st.wardrobe.worn[idx].enabled = cb.checked();
                st.selected_garment = idx;
                st.cloth_dirty = true;
                st.sync_outfit();
                st.save_wardrobe();
            }
        })?;
    }

    // Material edits stream directly to the draw uniform. The solver keeps
    // its existing mesh and velocity history while a slider is dragged.
    for (channel, id) in SURFACE_INPUTS.into_iter().enumerate() {
        on_id(app, &doc, id, "input", move |st, ev| {
            if let Some(value) = input_f32(ev) {
                st.wardrobe.worn[st.selected_garment].surface[channel] = value;
                st.cloth.update_materials(&st.gpu.queue, &st.wardrobe.worn);
                set_text(&st.document, &format!("{id}-v"), &format!("{value:.2}×"));
            }
        })?;
    }

    // Fabric preset, colour picker, swatches, length, fullness
    on_id(app, &doc, "cc-fabric", "change", |st, ev| {
        if let Some(sel) = ev
            .target()
            .and_then(|t| t.dyn_into::<HtmlSelectElement>().ok())
        {
            let val = sel.value();
            if let Some(preset) = FabricPreset::ALL.into_iter().find(|f| f.id() == val) {
                let idx = st.selected_garment;
                st.wardrobe.worn[idx].fabric = preset;
                st.save_wardrobe();
                st.cloth_dirty = true;
                set_text(
                    &st.document,
                    &format!("cc-g-tag-{}", st.wardrobe.worn[idx].kind.id()),
                    preset.label(),
                );
            }
        }
    })?;
    on_id(app, &doc, "cc-colour", "input", |st, ev| {
        if let Some(inp) = ev
            .target()
            .and_then(|t| t.dyn_into::<HtmlInputElement>().ok())
            && let Some(lin) = hex_to_linear(&inp.value())
        {
            let idx = st.selected_garment;
            st.wardrobe.worn[idx].colour = lin;
            st.cloth.update_materials(&st.gpu.queue, &st.wardrobe.worn);
        }
    })?;
    for (sw_idx, (_, hex)) in SWATCHES.iter().enumerate() {
        let hex_str = (*hex).to_owned();
        on_id(
            app,
            &doc,
            &format!("cc-sw-{sw_idx}"),
            "click",
            move |st, _| {
                if let Some(lin) = hex_to_linear(&hex_str) {
                    let idx = st.selected_garment;
                    st.wardrobe.worn[idx].colour = lin;
                    st.cloth.update_materials(&st.gpu.queue, &st.wardrobe.worn);
                    st.save_wardrobe();
                    if let Some(inp) = get_input(&st.document, "cc-colour") {
                        inp.set_value(&hex_str);
                    }
                }
            },
        )?;
    }
    on_id(app, &doc, "cc-length", "input", |st, ev| {
        if let Some(v) = input_f32(ev) {
            let idx = st.selected_garment;
            st.wardrobe.worn[idx].length_scale = v;
            st.cloth_dirty = true;
            set_text(&st.document, "cc-length-v", &format!("{v:.2}"));
        }
    })?;
    on_id(app, &doc, "cc-width", "input", |st, ev| {
        if let Some(v) = input_f32(ev) {
            let idx = st.selected_garment;
            st.wardrobe.worn[idx].width_scale = v;
            st.cloth_dirty = true;
            set_text(&st.document, "cc-width-v", &format!("{v:.2}"));
        }
    })?;

    bind_cloth_controls(app, &doc)?;
    bind_sweat_controls(app, &doc)?;
    bind_atmosphere_controls(app, &doc)?;

    // Wind & NeDO solver controls
    on_id(app, &doc, "cc-wind", "input", |st, ev| {
        if let Some(v) = input_f32(ev) {
            let mut cs = st.cloth.settings();
            cs.wind_strength = v;
            st.cloth.set_settings(cs);
            set_text(&st.document, "cc-wind-v", &format!("{v:.1}"));
        }
    })?;
    on_id(app, &doc, "cc-wind-dir", "input", |st, ev| {
        if let Some(v) = input_f32(ev) {
            let mut cs = st.cloth.settings();
            cs.wind_azimuth_deg = v;
            st.cloth.set_settings(cs);
            set_text(&st.document, "cc-wind-dir-v", &format!("{v:.0}°"));
        }
    })?;
    on_id(app, &doc, "cc-turb", "input", |st, ev| {
        if let Some(v) = input_f32(ev) {
            let mut cs = st.cloth.settings();
            cs.wind_turbulence = v;
            st.cloth.set_settings(cs);
            set_text(&st.document, "cc-turb-v", &format!("{v:.2}"));
        }
    })?;
    on_id(app, &doc, "cc-iters", "input", |st, ev| {
        if let Some(v) = input_f32(ev) {
            let mut cs = st.cloth.settings();
            cs.iterations = v.round().clamp(1.0, 16.0) as u32;
            st.cloth.set_settings(cs);
            set_text(&st.document, "cc-iters-v", &format!("{}", cs.iterations));
        }
    })?;
    on_id(app, &doc, "cc-substeps", "input", |st, ev| {
        if let Some(v) = input_f32(ev) {
            let mut cs = st.cloth.settings();
            cs.substeps = v.round().clamp(1.0, 3.0) as u32;
            st.cloth.set_settings(cs);
            set_text(&st.document, "cc-substeps-v", &format!("{}", cs.substeps));
        }
    })?;
    on_id(app, &doc, "cc-gust", "click", |st, _| {
        st.cloth.trigger_gust();
    })?;
    on_id(app, &doc, "cc-reset-cloth", "click", |st, _| {
        st.cloth_dirty = true;
    })?;
    on_id(app, &doc, "cc-pause-sim", "click", |st, _| {
        let mut cs = st.cloth.settings();
        cs.paused = !cs.paused;
        st.cloth.set_settings(cs);
        if let Some(btn) = st.document.get_element_by_id("cc-pause-sim") {
            btn.set_text_content(Some(if cs.paused { "Resume Sim" } else { "Pause Sim" }));
            let _ = btn.class_list().toggle("active");
        }
    })?;

    shadows::bind(app, &doc)?;
    // PBR lighting & splat level controls
    on_id(app, &doc, "cc-level", "change", |st, ev| {
        if let Some(sel) = ev
            .target()
            .and_then(|t| t.dyn_into::<HtmlSelectElement>().ok())
            && let Ok(idx) = sel.value().parse::<usize>()
        {
            st.switch_level(idx);
        }
    })?;
    on_id(app, &doc, "cc-sun-az", "input", |st, ev| {
        if let Some(v) = input_f32(ev) {
            st.shadows.sun_edited = true;
            st.pbr_settings.sun_azimuth_deg = v;
            st.models.set_pbr_settings(&st.gpu.queue, st.pbr_settings);
            set_text(&st.document, "cc-sun-az-v", &format!("{v:.0}°"));
        }
    })?;
    on_id(app, &doc, "cc-sun-el", "input", |st, ev| {
        if let Some(v) = input_f32(ev) {
            st.shadows.sun_edited = true;
            st.pbr_settings.sun_elevation_deg = v;
            st.models.set_pbr_settings(&st.gpu.queue, st.pbr_settings);
            set_text(&st.document, "cc-sun-el-v", &format!("{v:.0}°"));
        }
    })?;
    on_id(app, &doc, "cc-key", "input", |st, ev| {
        if let Some(v) = input_f32(ev) {
            st.pbr_settings.key_intensity = v;
            st.models.set_pbr_settings(&st.gpu.queue, st.pbr_settings);
            set_text(&st.document, "cc-key-v", &format!("{v:.1}"));
        }
    })?;
    on_id(app, &doc, "cc-ibl", "input", |st, ev| {
        if let Some(v) = input_f32(ev) {
            st.pbr_settings.ibl_intensity = v;
            st.models.set_pbr_settings(&st.gpu.queue, st.pbr_settings);
            set_text(&st.document, "cc-ibl-v", &format!("{v:.2}"));
        }
    })?;
    on_id(app, &doc, "cc-rough", "input", |st, ev| {
        if let Some(v) = input_f32(ev) {
            st.pbr_settings.roughness_scale = v;
            st.models.set_pbr_settings(&st.gpu.queue, st.pbr_settings);
            set_text(&st.document, "cc-rough-v", &format!("{v:.2}"));
        }
    })?;
    on_id(app, &doc, "cc-metal", "input", |st, ev| {
        if let Some(v) = input_f32(ev) {
            st.pbr_settings.metallic_bias = v;
            st.models.set_pbr_settings(&st.gpu.queue, st.pbr_settings);
            set_text(&st.document, "cc-metal-v", &format!("{v:+.2}"));
        }
    })?;
    on_id(app, &doc, "cc-exp", "input", |st, ev| {
        if let Some(v) = input_f32(ev) {
            st.effects.exposure = v;
            set_text(&st.document, "cc-exp-v", &format!("{v:+.2}"));
        }
    })?;
    on_id(app, &doc, "cc-aniso", "input", |st, ev| {
        if let Some(v) = input_f32(ev) {
            st.pbr_settings.anisotropy = v;
            st.models.set_pbr_settings(&st.gpu.queue, st.pbr_settings);
            set_text(&st.document, "cc-aniso-v", &format!("{v:.2}"));
        }
    })?;
    on_id(app, &doc, "cc-glints", "input", |st, ev| {
        if let Some(v) = input_f32(ev) {
            st.pbr_settings.glints = v;
            st.models.set_pbr_settings(&st.gpu.queue, st.pbr_settings);
            set_text(&st.document, "cc-glints-v", &format!("{v:.2}"));
        }
    })?;
    on_id(app, &doc, "cc-clearcoat", "input", |st, ev| {
        if let Some(v) = input_f32(ev) {
            st.pbr_settings.clearcoat = v;
            st.models.set_pbr_settings(&st.gpu.queue, st.pbr_settings);
            set_text(&st.document, "cc-clearcoat-v", &format!("{v:.2}"));
        }
    })?;
    on_id(app, &doc, "cc-bloom", "input", |st, ev| {
        if let Some(v) = input_f32(ev) {
            st.post.set_bloom(v);
            set_text(&st.document, "cc-bloom-v", &format!("{v:.2}"));
        }
    })?;

    Ok(())
}

fn bind_cloth_controls(app: &Rc<RefCell<CreatorApp>>, doc: &Document) -> Result<(), String> {
    for (name, unit) in [
        ("clearance", "mm"),
        ("prop-gap", "mm"),
        ("gap", "mm"),
        ("weight", "×"),
        ("stiffness", "×"),
        ("damping", "/s"),
        ("sway", "×"),
        ("gravity", "m/s²"),
    ] {
        on_id(app, doc, &format!("cc-{name}"), "input", move |st, ev| {
            if let Some(v) = input_f32(ev) {
                let mut cs = st.cloth.settings();
                match name {
                    "clearance" => cs.clearance = v * 0.001,
                    "prop-gap" => cs.prop_gap = v * 0.001,
                    "gap" => cs.layer_gap = v * 0.001,
                    "weight" => cs.weight = v,
                    "stiffness" => cs.stiffness = v,
                    "damping" => cs.damping_rate = v,
                    "sway" => cs.sway = v,
                    "gravity" => cs.gravity = v,
                    _ => return,
                }
                st.cloth.set_settings(cs);
                set_text(&st.document, &format!("cc-{name}-v"), &format!("{v}{unit}"));
            }
        })?;
    }
    Ok(())
}

fn bind_sweat_controls(app: &Rc<RefCell<CreatorApp>>, doc: &Document) -> Result<(), String> {
    let sync_ui = |st: &CreatorApp, active_preset: Option<&str>| {
        let p = st.pbr_settings;
        for (id, val, label) in [
            (
                "cc-sweat",
                p.sweat_intensity,
                format!("{:.2}", p.sweat_intensity),
            ),
            (
                "cc-sweat-beads",
                p.sweat_beads,
                format!("{:.2}", p.sweat_beads),
            ),
            (
                "cc-sweat-flow",
                p.sweat_flow,
                format!("{:.2}×", p.sweat_flow),
            ),
            (
                "cc-sweat-focus",
                p.sweat_skin_focus,
                format!("{:.2}", p.sweat_skin_focus),
            ),
        ] {
            if let Some(inp) = get_input(&st.document, id) {
                inp.set_value(&format!("{val:.2}"));
            }
            set_text(&st.document, &format!("{id}-v"), &label);
        }
        if let Ok(buttons) = st.document.query_selector_all("[data-sweat]") {
            for j in 0..buttons.length() {
                if let Some(node) = buttons.item(j)
                    && let Ok(btn) = node.dyn_into::<Element>()
                {
                    let is_active = active_preset.is_some()
                        && btn.get_attribute("data-sweat").as_deref() == active_preset;
                    let _ = if is_active {
                        btn.class_list().add_1("active")
                    } else {
                        btn.class_list().remove_1("active")
                    };
                }
            }
        }
    };

    if let Ok(buttons) = doc.query_selector_all("[data-sweat]") {
        for i in 0..buttons.length() {
            if let Some(node) = buttons.item(i)
                && let Ok(el) = node.dyn_into::<Element>()
            {
                let key = el.get_attribute("data-sweat").unwrap_or_default();
                let (intensity, beads, flow, focus) = match key.as_str() {
                    "dry" => (0.00_f32, 0.80_f32, 0.65_f32, 0.85_f32),
                    "glow" => (0.35, 0.55, 0.35, 0.92),
                    "drenched" => (1.00, 1.00, 1.25, 0.55),
                    _ => (0.72, 0.88, 0.80, 0.85),
                };
                on_el(app, &el, "click", move |st, _| {
                    st.pbr_settings.sweat_intensity = intensity;
                    st.pbr_settings.sweat_beads = beads;
                    st.pbr_settings.sweat_flow = flow;
                    st.pbr_settings.sweat_skin_focus = focus;
                    st.models.set_pbr_settings(&st.gpu.queue, st.pbr_settings);
                    sync_ui(st, Some(key.as_str()));
                })?;
            }
        }
    }

    for id in [
        "cc-sweat",
        "cc-sweat-beads",
        "cc-sweat-flow",
        "cc-sweat-focus",
    ] {
        on_id(app, doc, id, "input", move |st, ev| {
            if let Some(v) = input_f32(ev) {
                match id {
                    "cc-sweat" => st.pbr_settings.sweat_intensity = v,
                    "cc-sweat-beads" => st.pbr_settings.sweat_beads = v,
                    "cc-sweat-flow" => st.pbr_settings.sweat_flow = v,
                    "cc-sweat-focus" => st.pbr_settings.sweat_skin_focus = v,
                    _ => return,
                }
                st.models.set_pbr_settings(&st.gpu.queue, st.pbr_settings);
                sync_ui(st, None);
            }
        })?;
    }
    Ok(())
}

const AIR_PRESETS: [&str; 3] = ["cc-air-clear", "cc-air-dust", "cc-air-mist"];

fn mark_air(doc: &Document, selected: &str) {
    for id in AIR_PRESETS {
        if let Some(button) = doc.get_element_by_id(id) {
            let _ = button
                .class_list()
                .toggle_with_force("active", selected == id);
            let _ = button.set_attribute(
                "aria-pressed",
                if selected == id { "true" } else { "false" },
            );
        }
    }
}

fn set_air(st: &mut CreatorApp, id: &str) {
    let (density, mist, scatter, dust) = match id {
        "cc-air-clear" => (0.0, 0.0, 0.0, 0.0),
        "cc-air-mist" => (0.086, 1.35, 1.00, 1.40),
        _ => (0.038, 0.78, 0.80, 1.15),
    };
    st.atmosphere.set_settings(AtmosphereSettings {
        portrait: true,
        fog_density: density,
        fog_mist_amount: mist,
        fog_sun_scatter: scatter,
        fog_colour: [0.44, 0.39, 0.31],
        fog_start_m: 1.15,
        fog_height_falloff: 0.32,
        dust_amount: dust,
        dust_size: 1.35,
        dust_speed: 0.65,
        ..Default::default()
    });
    for (slider, v) in [
        ("cc-fog-density", density),
        ("cc-fog-mist", mist),
        ("cc-fog-scatter", scatter),
        ("cc-dust-3d", dust),
    ] {
        if let Some(input) = get_input(&st.document, slider) {
            input.set_value_as_number(f64::from(v));
            let digits = if slider == "cc-fog-density" { 3 } else { 2 };
            set_text(
                &st.document,
                &format!("{slider}-v"),
                &format!("{v:.digits$}"),
            );
        }
    }
    mark_air(&st.document, id);
}

fn bind_atmosphere_controls(app: &Rc<RefCell<CreatorApp>>, doc: &Document) -> Result<(), String> {
    set_air(&mut app.borrow_mut(), "cc-air-dust");
    for id in AIR_PRESETS {
        on_id(app, doc, id, "click", move |st, _| set_air(st, id))?;
    }
    for id in [
        "cc-fog-density",
        "cc-fog-mist",
        "cc-fog-scatter",
        "cc-dust-3d",
    ] {
        on_id(app, doc, id, "input", move |st, ev| {
            if let Some(v) = input_f32(ev) {
                let mut atmo = st.atmosphere.settings();
                let label = match id {
                    "cc-fog-density" => {
                        atmo.fog_density = v;
                        format!("{v:.3}")
                    }
                    "cc-fog-mist" => {
                        atmo.fog_mist_amount = v;
                        format!("{v:.2}")
                    }
                    "cc-fog-scatter" => {
                        atmo.fog_sun_scatter = v;
                        format!("{v:.2}")
                    }
                    "cc-dust-3d" => {
                        atmo.dust_amount = v;
                        format!("{v:.2}")
                    }
                    _ => return,
                };
                st.atmosphere.set_settings(atmo);
                mark_air(&st.document, "");
                set_text(&st.document, &format!("{id}-v"), &label);
            }
        })?;
    }
    on_id(app, doc, "cc-los-demo", "click", |st, _| {
        st.los_demo = !st.los_demo;
        let center = st.stage_point();
        if st.los_demo {
            let (vis, mapping) = demo_los_visibility(center, 4.2);
            st.atmosphere
                .set_visibility(&st.gpu.device, &st.gpu.queue, Some(&vis), mapping);
        } else {
            st.atmosphere.set_visibility(
                &st.gpu.device,
                &st.gpu.queue,
                None,
                FowGridMapping::default(),
            );
        }
        if let Some(btn) = st.document.get_element_by_id("cc-los-demo") {
            let _ = btn.class_list().toggle("active");
        }
    })?;
    Ok(())
}

// --- Helper utilities ---

fn on<F>(
    app: &Rc<RefCell<CreatorApp>>,
    target: &EventTarget,
    kind: &str,
    passive: bool,
    mut handler: F,
) -> Result<(), String>
where
    F: FnMut(&mut CreatorApp, &web_sys::Event) + 'static,
{
    let weak: Weak<RefCell<CreatorApp>> = Rc::downgrade(app);
    let listener = Closure::<dyn FnMut(web_sys::Event)>::new(move |ev: web_sys::Event| {
        if let Some(rc) = weak.upgrade() {
            handler(&mut rc.borrow_mut(), &ev);
        }
    });
    let opts = AddEventListenerOptions::new();
    opts.set_passive(passive);
    target
        .add_event_listener_with_callback_and_add_event_listener_options(
            kind,
            listener.as_ref().unchecked_ref(),
            &opts,
        )
        .map_err(|_| format!("failed to bind {kind}"))?;
    app.borrow_mut().listeners.push(listener);
    Ok(())
}

fn on_el<F>(
    app: &Rc<RefCell<CreatorApp>>,
    el: &Element,
    kind: &str,
    handler: F,
) -> Result<(), String>
where
    F: FnMut(&mut CreatorApp, &web_sys::Event) + 'static,
{
    on(app, el.as_ref(), kind, false, handler)
}

fn on_id<F>(
    app: &Rc<RefCell<CreatorApp>>,
    doc: &Document,
    id: &str,
    kind: &str,
    handler: F,
) -> Result<(), String>
where
    F: FnMut(&mut CreatorApp, &web_sys::Event) + 'static,
{
    if let Some(el) = doc.get_element_by_id(id) {
        on_el(app, &el, kind, handler)?;
    }
    Ok(())
}

fn input_f32(ev: &web_sys::Event) -> Option<f32> {
    ev.target()?
        .dyn_into::<HtmlInputElement>()
        .ok()?
        .value()
        .parse::<f32>()
        .ok()
        .filter(|v| v.is_finite())
}

fn get_select(doc: &Document, id: &str) -> Option<HtmlSelectElement> {
    doc.get_element_by_id(id)?.dyn_into().ok()
}

fn get_input(doc: &Document, id: &str) -> Option<HtmlInputElement> {
    doc.get_element_by_id(id)?.dyn_into().ok()
}

fn set_text(doc: &Document, id: &str, text: &str) {
    if let Some(el) = doc.get_element_by_id(id) {
        el.set_text_content(Some(text));
    }
}

fn set_status(doc: &Document, msg: &str, is_error: bool) {
    if let Some(el) = doc.get_element_by_id("cc-status") {
        el.set_text_content(Some(msg));
        el.set_class_name(if is_error {
            "cc-status error"
        } else {
            "cc-status"
        });
    }
}

fn show_error(doc: &Document, msg: &str) {
    set_text(doc, "cc-error-msg", msg);
    if let Some(box_el) = doc
        .get_element_by_id("cc-error")
        .and_then(|e| e.dyn_into::<HtmlElement>().ok())
    {
        box_el.set_hidden(false);
    }
}

fn linear_to_hex(lin: [f32; 3]) -> String {
    let to_u8 = |v: f32| -> u8 {
        let v = v.clamp(0.0, 1.0);
        let srgb = if v <= 0.0031308 {
            v * 12.92
        } else {
            1.055 * v.powf(1.0 / 2.4) - 0.055
        };
        (srgb * 255.0).round().clamp(0.0, 255.0) as u8
    };
    format!(
        "#{:02x}{:02x}{:02x}",
        to_u8(lin[0]),
        to_u8(lin[1]),
        to_u8(lin[2])
    )
}

fn start_frame_loop(app: Rc<RefCell<CreatorApp>>, window: &Window) -> Result<(), String> {
    type FrameLoop = Rc<RefCell<Option<Closure<dyn FnMut(f64)>>>>;
    let next: FrameLoop = Rc::new(RefCell::new(None));
    let first = Rc::clone(&next);
    let win = window.clone();
    *first.borrow_mut() = Some(Closure::<dyn FnMut(f64)>::new(move |now_ms: f64| {
        let res = app.borrow_mut().tick(now_ms);
        if let Err(err) = res {
            if let Some(doc) = win.document() {
                show_error(&doc, &err);
            }
            next.borrow_mut().take();
            return;
        }
        if let Some(cb) = next.borrow().as_ref() {
            let _ = win.request_animation_frame(cb.as_ref().unchecked_ref());
        }
    }));
    let cb = first.borrow();
    let cb = cb.as_ref().ok_or("frame loop unavailable")?;
    window
        .request_animation_frame(cb.as_ref().unchecked_ref())
        .map_err(|_| "requestAnimationFrame failed".to_owned())?;
    Ok(())
}
