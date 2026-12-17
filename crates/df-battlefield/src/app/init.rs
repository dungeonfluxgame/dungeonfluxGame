//! Battlefield page bootstrap: WebGPU probe, level & initial battle fetch, subsystem wiring,
//! listener registration, and background stream startup.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::{Rc, Weak};

use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::spawn_local;
use web_sys::{Document, HtmlCanvasElement, UrlSearchParams};

use crate::atmosphere::gpu::AtmosphereStage;
use crate::audio_mixer::BattleAudio;
use crate::camera::OrbitCamera;
use crate::cinema::Cinema;
use crate::controls::ControlPanel;
use crate::dice_stage::DiceStage;
use crate::director::Director;
use crate::effects::Effects;
use crate::feel::FeelSettings;
use crate::fetch;
use crate::follow;
use crate::gallery::GALLERY_PARAMETER;
use crate::grid_glow::GridGlow;
use crate::hud::Hud;
use crate::intro_page::IntroPlayer;
use crate::look::{feel_from_query, grade_from_query, shutter_from_query, tilt_from_query};
use crate::model_stage::ModelStage;
use crate::motion_blur::MotionBlur;
use crate::overlay::Overlay;
use crate::pacing::{FrameLock, Pacer};
use crate::patina::Parallax;
use crate::pause::{DemoStart, PauseClock};
use crate::pause_page::PausePage;
use crate::perf::PerfPanel;
use crate::post::{PatinaControls, PostPass, SCENE_FORMAT};
use crate::shutter::ShutterSettings;
use crate::splat::{Cutaway, SplatLevel};
use crate::turn_order_page::TurnOrderPanel;
use crate::vfx_stage::{VfxStage, load_library};
use crate::view_cut::ViewCutFollow;
use crate::wire::{BattleView, CutawaySettings, FollowSettings, LevelList, path, state_address};

use super::controls::{CameraControls, GradeControls, ShutterControls, TiltControls};
use super::input::{RearControl, listen};
use super::network::{install_reconnect_listeners, refresh_battle, watch_battle};
use super::render_loop::start_frames;
use super::{
    App, CANVAS_ID, DEV_PARAMETER, FARTHEST_EXTRA_M, FARTHEST_SPANS, GALLERY_FIRST_SEQ, Gpu,
    INTRO_PARAMETER, LOCK_PARAMETER, NEAREST_M, NO_WEBGPU, RESOLUTION_PARAMETER, canvas_size,
    performance_now_ms,
};

pub(super) async fn run(document: &Document) -> Result<(), String> {
    let window = web_sys::window().ok_or("no window")?;
    let gpu_present = js_sys::Reflect::get(&window.navigator(), &JsValue::from_str("gpu"))
        .map(|gpu| !gpu.is_undefined() && !gpu.is_null())
        .unwrap_or(false);
    if !gpu_present {
        return Err(NO_WEBGPU.to_owned());
    }
    let list: LevelList = fetch::json(path::LEVELS)
        .await
        .map_err(|error| error.to_string())?;
    let query = window
        .location()
        .search()
        .ok()
        .and_then(|search| UrlSearchParams::new_with_str(&search).ok());
    let wanted = query.as_ref().and_then(|query| query.get("level"));
    let asked = |key: &str| {
        query
            .as_ref()
            .and_then(|query| query.get(key))
            .is_some_and(|value| value == "1")
    };
    let gallery_asked = asked(GALLERY_PARAMETER);
    let dev_panels = asked(DEV_PARAMETER) || gallery_asked;
    let lock = query
        .as_ref()
        .and_then(|query| query.get(LOCK_PARAMETER))
        .and_then(|key| FrameLock::from_key(&key))
        .unwrap_or_default();
    let level = list
        .levels
        .iter()
        .find(|level| Some(&level.id) == wanted.as_ref())
        .or_else(|| list.levels.first())
        .cloned()
        .ok_or("The battle host serves no levels: check its levels directory.")?;
    let battle: Result<BattleView, _> = fetch::json(&state_address(&level.id)).await;
    let canvas: HtmlCanvasElement = document
        .get_element_by_id(CANVAS_ID)
        .and_then(|element| element.dyn_into().ok())
        .ok_or("the page has no battlefield canvas")?;
    // A shared package can serve a live demo and paused review checkpoints.
    // An explicit URL option takes precedence over the demo port.
    let autoplay_pending = !dev_panels
        && query.as_ref().and_then(|q| q.get("autoplay")).map_or_else(
            || {
                canvas
                    .get_attribute("data-autoplay-port")
                    .is_some_and(|port| {
                        !port.is_empty() && window.location().port().ok().as_ref() == Some(&port)
                    })
            },
            |v| v == "1",
        );
    let demo_start = if autoplay_pending {
        DemoStart::Waiting(None)
    } else {
        DemoStart::Off
    };
    let native_resolution = asked("native");
    let render_resolution = query
        .as_ref()
        .and_then(|query| query.get(RESOLUTION_PARAMETER))
        .and_then(|key| crate::battle_cast::RenderResolution::from_key(&key));
    let (width, height, _) = canvas_size(&window, &canvas);
    let (width, height) = crate::battle_cast::render_size_for_target(
        width,
        height,
        render_resolution,
        battle.as_ref().map_or(0, |b| b.combatants.len()),
        lock,
        native_resolution,
        false,
    );
    canvas.set_width(width);
    canvas.set_height(height);
    let _ = canvas.set_attribute("data-fps-lock", lock.key());
    let _ = canvas.set_attribute(
        "data-render-res",
        render_resolution.map_or("auto", |res| res.key()),
    );
    let gpu = Gpu::new(&canvas, width, height)
        .await
        .map_err(|problem| format!("{NO_WEBGPU} ({problem})"))?;
    let outdoors = battle
        .as_ref()
        .ok()
        .and_then(|b| b.scene.as_ref())
        .is_some_and(|s| s.outdoors);
    let splats = SplatLevel::load_scene(&gpu.device, &gpu.queue, SCENE_FORMAT, &level, outdoors)
        .await
        .map_err(|error| format!("{}: {error}", level.name))?;
    let mut overlay = Overlay::new(&gpu.device, SCENE_FORMAT);
    let hud = Hud::new(document, &list.levels, &level).ok_or("the page refused the panel")?;
    let perf =
        PerfPanel::new(document, lock, gpu.timestamps).ok_or("the page refused the panel")?;
    // The roof cutaway is a development option, off unless the scene turns it on.
    let cutaway_settings: CutawaySettings = battle
        .as_ref()
        .ok()
        .and_then(|battle| battle.scene.as_ref())
        .and_then(|scene| scene.cutaway)
        .unwrap_or_default();
    let cutaway = battle.as_ref().ok().map(|battle| {
        Cutaway::over_grid(
            &battle.grid,
            cutaway_settings.clip_height_m,
            cutaway_settings.margin_m,
        )
    });
    let follow: FollowSettings = battle
        .as_ref()
        .ok()
        .and_then(|battle| battle.scene.as_ref())
        .and_then(|scene| scene.follow)
        .unwrap_or_default();
    hud.set_cutaway(cutaway.is_some() && cutaway_settings.on);
    let camera = match &battle {
        Ok(battle) => {
            overlay.set_grid(&gpu.device, &battle.grid);
            let grid = &battle.grid;
            let span_m = f32::from(grid.cols.max(grid.rows)) * grid.square_m;
            let centre = [
                grid.origin_m[0] + f32::from(grid.cols) * grid.square_m * 0.5,
                grid.origin_m[1],
                grid.origin_m[2] + f32::from(grid.rows) * grid.square_m * 0.5,
            ];
            let mut camera = OrbitCamera::new(centre, span_m * 1.1 + 4.0, span_m * 20.0 + 300.0);
            camera.set_distance_range(NEAREST_M, span_m * FARTHEST_SPANS + FARTHEST_EXTRA_M);
            camera
        }
        Err(error) => {
            hud.set_problem(&format!("{}: no fight ({error})", level.name));
            OrbitCamera::new([0.0, 0.0, 0.0], 20.0, 1000.0)
        }
    };
    let director = Director::new(follow);
    let mut controls = ControlPanel::new(document).ok_or("the page refused the panel")?;
    let camera_controls = CameraControls::new(&mut controls, follow);
    let scene = battle
        .as_ref()
        .ok()
        .and_then(|battle| battle.scene.as_ref());
    let address = |key: &str| query.as_ref().and_then(|query| query.get(key));
    let tilt_override = crate::look::TILT_PARAMETERS
        .into_iter()
        .any(|key| address(key).is_some());
    let tilt = tilt_from_query(
        scene.and_then(|scene| scene.tilt_shift).unwrap_or_default(),
        address,
    );
    let grade = grade_from_query(
        scene.and_then(|scene| scene.grade).unwrap_or_default(),
        address,
    );
    let shutter = shutter_from_query(ShutterSettings::default(), address);
    let tilt_controls = TiltControls::new(&mut controls, &tilt);
    let print = crate::look::FilmPrint::read(address);
    let grade_controls = GradeControls::new(&mut controls, &grade, print);
    let shutter_controls = ShutterControls::new(&mut controls, &shutter);
    let patina = scene.and_then(|scene| scene.patina).unwrap_or_default();
    let patina_controls = PatinaControls::new(&mut controls, &patina);
    let cinema = Cinema::new(
        document,
        &mut controls,
        feel_from_query(FeelSettings::default(), address),
    );
    // Silent review must also work in browsers that allow autoplay and
    // stay silent after a click. Do not create a mixer or unlock listeners.
    let hard_muted = asked("mute");
    let mut audio = if hard_muted {
        None
    } else {
        BattleAudio::new(document, &mut controls, &level.id)
    };
    let muted = true;
    if let Some(audio) = &mut audio {
        audio.set_muted(muted);
    }
    let mut post = PostPass::new(&gpu.device, gpu.view_format);
    let edges = address("edges")
        .and_then(|value| value.parse::<f32>().ok())
        .filter(|v| v.is_finite())
        .unwrap_or(0.8);
    post.scene_edges(&mut controls, edges);
    post.set_film(print.strength, print.fantasy);
    let motion_blur = MotionBlur::new(&gpu.device);
    let mut stage = VfxStage::new(&gpu.device, &level.id);
    stage.set_footsteps(
        scene
            .and_then(|scene| scene.footsteps)
            .unwrap_or_default()
            .strength,
    );
    if let Ok(battle) = &battle {
        stage.set_floor(&battle.grid);
    }
    let mut models = ModelStage::new(&gpu.device, &gpu.queue);
    let mut lighting = crate::pbr::PbrLightSettings {
        sweat_intensity: 0.72,
        sweat_beads: 0.88,
        sweat_flow: 0.8,
        sweat_skin_focus: 0.85,
        ..Default::default()
    };
    crate::creator::shadows::stage_sun(document, &level.id, &mut lighting);
    models.set_pbr_settings(&gpu.queue, lighting);
    models.set_prefer_high_poly_weapons(true);
    models.add_controls(&mut controls);
    let scene_fx = crate::battle_scene::BattleScene::new(&gpu, &models);
    let atmosphere = AtmosphereStage::new(&gpu.device, &gpu.queue);
    let dice = DiceStage::new(&gpu.device, &gpu.queue, document, SCENE_FORMAT, &level.id);
    let intro_on = address(INTRO_PARAMETER).as_deref() != Some("0");
    let intro_toggle = controls
        .section("Opening")
        .and_then(|section| controls.toggle(&section, "Play the opening", intro_on));
    let mut intro = IntroPlayer::new(document, &level.id, &level.name, intro_on)
        .ok_or("the page refused the panel")?;
    let mut ladder = TurnOrderPanel::new(document).ok_or("the page refused the panel")?;
    // Without its screen a pause still stops the battle; only the overlay is missing.
    let mut pause_page = PausePage::new(document);
    match load_library().await {
        Ok(library) => {
            if let Some(page) = &mut pause_page {
                page.set_art(library.manifest.sprites.clone());
            }
            intro.set_art(library.manifest.sprites.clone());
            ladder.set_art(library.manifest.sprites.clone());
            stage.set_library(&gpu.device, &gpu.queue, library);
        }
        Err(error) => hud.set_problem(&format!("No effects or figure art: {error}")),
    }
    let finisher_wake = Rc::new(Cell::new(false));
    let app = Rc::new(RefCell::new(App {
        window: window.clone(),
        canvas: canvas.clone(),
        camera_telemetry: Vec::new(),
        gpu,
        level,
        splats,
        overlay,
        glow: GridGlow::default(),
        hud,
        perf,
        pacer: Pacer::new(lock),
        native_resolution,
        render_resolution,
        cutaway,
        cutaway_on: cutaway_settings.on,
        view_cut: ViewCutFollow::default(),
        view_cut_ms: 0.0,
        camera,
        director,
        rear: RearControl::default(),
        camera_ms: 0.0,
        dev_panels,
        cast_review: asked("cast"),
        camera_shot: None,
        planned_shot: None,
        exchange: follow::Exchange::default(),
        letterboxed: false,
        in_the_way: BTreeMap::new(),
        in_the_way_ms: 0.0,
        gallery: None,
        gallery_seq: GALLERY_FIRST_SEQ,
        gallery_held: false,
        demo_start,
        controls,
        camera_controls,
        post,
        motion_blur,
        tilt,
        tilt_controls,
        tilt_override,
        tilt_figures: true,
        focus_band: None,
        focus_logged: None,
        grade,
        grade_controls,
        print,
        shutter,
        shutter_controls,
        patina,
        patina_controls,
        parallax: Parallax::default(),
        previous_view: None,
        wildlife: Default::default(),
        figures_at_ms: 0.0,
        wolf_falls: BTreeMap::new(),
        figures_drawn: BTreeMap::new(),
        turn_started_seq: 0,
        battle: None,
        movers: BTreeMap::new(),
        acted_seq: 0,
        reinforcement_notice: None,
        reinforcement_shot: None,
        cued_id: 0,
        held_poses: BTreeMap::new(),
        narration_taken: 0,
        narration_due: None,
        caption_shown: None,
        told: Vec::new(),
        told_reveals: Vec::new(),
        told_at_ms: 0.0,
        told_active: None,
        pause: PauseClock::default(),
        pause_page,
        pause_told: None,
        figures_stale: false,
        effects: Effects::default(),
        effects_drawn: false,
        stage,
        review: crate::review::Review::new(
            js_sys::Date::now() as u64,
            matches!(
                window.location().hostname().as_deref(),
                Ok("127.0.0.1" | "localhost" | "[::1]")
            ) && query.as_ref().and_then(|q| q.get("review")).as_deref() != Some("0"),
        ),
        models,
        scene_fx,
        pbr_env_gen: 0,
        atmosphere,
        atmo_last_ms: 0.0,
        dice,
        cinema,
        audio,
        muted,
        inspecting: false,
        pointer: None,
        this: Weak::new(),
        drag: None,
        frames: 0,
        frames_since_ms: 0.0,
        frames_per_second: 0.0,
        listeners: Vec::new(),
        intro,
        intro_toggle,
        ladder,
        finisher_wake: Rc::clone(&finisher_wake),
    }));
    {
        let mut state = app.borrow_mut();
        state.this = Rc::downgrade(&app);
        let now_ms = state.now_ms();
        state.set_dev_panels(dev_panels, now_ms);
        state.set_gallery(gallery_asked, now_ms);
        let patina = state.patina;
        state.set_patina(patina, now_ms);
        if let Ok(battle) = battle {
            let now_ms = performance_now_ms(&window);
            state.show_battle(battle, now_ms);
        }
    }
    listen(&app, &canvas, &window)?;
    let level_id = app.borrow().level.id.clone();
    if dev_panels {
        let (moved_app, moved_window) = (Rc::downgrade(&app), window.clone());
        let refresh: Rc<dyn Fn()> = Rc::new(move || {
            let (app, window) = (moved_app.clone(), moved_window.clone());
            spawn_local(async move { refresh_battle(&app, &window).await });
        });
        crate::timeline::start_bar(document, &window, &level_id, refresh)?;
    }
    crate::finisher_play::start(document, &window, &level_id, finisher_wake)?;
    let reconnect_wake = install_reconnect_listeners(&app, &window, document);
    spawn_local(watch_battle(
        Rc::downgrade(&app),
        window.clone(),
        reconnect_wake,
    ));
    start_frames(app, &window)
}
