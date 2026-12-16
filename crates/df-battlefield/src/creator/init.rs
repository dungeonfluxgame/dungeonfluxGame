//! Initialization and startup entry point for the Character Creator (`/creator`).

use std::cell::RefCell;
use std::rc::Rc;

use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::JsValue;
use wasm_bindgen_futures::spawn_local;
use web_sys::{Document, HtmlCanvasElement, UrlSearchParams};

use crate::app::{Gpu, canvas_size};
use crate::atmosphere::gpu::AtmosphereStage;
use crate::camera::OrbitCamera;
use crate::cloth_mesh::{NedoWeights, wardrobe::Wardrobe};
use crate::cloth_stage::ClothStage;
use crate::fetch;
use crate::follow::Pose as CameraPose;
use crate::model_stage::ModelStage;
use crate::motion_blur::MotionBlur;
use crate::patina::Parallax;
use crate::pbr::PbrLightSettings;
use crate::post::{PostPass, SCENE_FORMAT};
use crate::splat::SplatLevel;
use crate::wire::{
    CLOTH_WEIGHTS_FILE, CreatorStageList, PatinaSettings, cloth_file_address, path,
};

use super::dom::{set_status, show_error};
use super::frame::start_frame_loop;
use super::ui::{populate_ui, wire_events};
use super::{
    CANVAS_ID, CreatorApp, NO_WEBGPU, background, capacity, effects, shadows, shots, swing, timing,
};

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
