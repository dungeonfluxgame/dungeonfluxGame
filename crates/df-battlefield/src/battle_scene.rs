//! Real battle presentation. GPU pipelines and immutable weights are shared,
//! while fit, simulation, and shutter history belong to the combatant id.
use crate::{
    app::Gpu,
    camera::CameraFrame,
    cloth_mesh::{
        BodyRigFrame, NedoWeights,
        wardrobe::{Cut, Wardrobe},
    },
    cloth_stage::{ClothSimSettings, ClothStage},
    creator::{background::Background, shadows::Shadows, swing::Swing},
    fetch,
    figures::Pose,
    model_stage::{ModelInput, ModelStage},
    overlay::Overlay,
    weapons::WeaponAnchors,
    wire::{CLOTH_WEIGHTS_FILE, cloth_file_address},
};
use std::{cell::RefCell, collections::BTreeMap, rc::Rc};
use wasm_bindgen_futures::spawn_local;

struct Dressed {
    character: String,
    featured: bool,
    elapsed: f32,
    cloth: ClothStage,
    rig: Option<Box<BodyRigFrame>>,
    wardrobe: Wardrobe,
    still_s: f32,
    cloth_dt: f32,
    dist2: f32,
    last_pos: [f32; 3],
    last_pose: crate::figures::Pose,
    moved_since_step: bool,
    settle_frames_left: u8,
    skipped_ticks: u32,
    visible: bool,
    present: bool,
}

#[derive(Default)]
struct Arc {
    swing: Swing,
    present: bool,
}

pub(crate) struct BattleScene {
    shadows: Shadows,
    background: Background,
    cloth: ClothStage,
    weights: Rc<RefCell<Option<Result<NedoWeights, String>>>>,
    actors: BTreeMap<String, Dressed>,
    arcs: BTreeMap<String, Arc>,
    now_ms: f64,
    dt: f32,
    tick: usize,
    crowd: bool,
    vp: [f32; 16],
    eye: [f32; 3],
    size: [u32; 2],
    /// Hysteresis-damped shadow atlas span (metres) so lunge/sway motion near a quantum boundary
    /// never rescales the orthographic shadow map frame-to-frame.
    shadow_span: f32,
    stepped_cloth: usize,
}

fn outfit(name: &str, figure: &ModelInput<'_>) -> Wardrobe {
    if let Some(storage) =
        web_sys::window().and_then(|window| window.local_storage().ok().flatten())
        && let Ok(Some(json)) = storage.get_item(&format!("dungeonflux.creator.wardrobe.v1.{name}"))
        && let Some(wardrobe) = Wardrobe::restore(&json)
    {
        return wardrobe;
    }
    let mut wardrobe = Wardrobe::default();
    for g in &mut wardrobe.worn {
        g.enabled = false;
    }
    // Starter silhouettes follow the generated combatant's role. Personal
    // tailoring above still wins when more than one role uses the same rig.
    let side = figure.side;
    let role = figure
        .profile
        .class_id
        .as_deref()
        .or(figure.profile.anim_style.as_deref());
    let enemy = side == crate::wire::Side::Enemies;
    let starter = match role {
        Some("monk") => Some((3, Cut::Scout, [0.07, 0.32, 0.35])),
        Some("fighter") if !enemy => Some((3, Cut::Warden, [0.12, 0.22, 0.36])),
        // The shield already carries the crest. Keep the cleric's original
        // belt and split robe visible beneath a short blue shoulder mantle.
        Some("cleric") => Some((2, Cut::Classic, [0.12, 0.20, 0.36])),
        Some("sorcerer") => Some((0, Cut::Ranger, [0.13, 0.36, 0.41])),
        Some("warlock") => Some((0, Cut::Oracle, [0.19, 0.16, 0.36])),
        Some("berserker" | "barbarian") => Some((
            4,
            Cut::Classic,
            if enemy {
                [0.44, 0.13, 0.07]
            } else {
                [0.10, 0.27, 0.34]
            },
        )),
        Some("rogue_prowl" | "dual_wield") => Some((0, Cut::Ranger, [0.30, 0.09, 0.11])),
        Some("duelist") if enemy => Some((0, Cut::Ranger, [0.42, 0.18, 0.08])),
        Some("heavy_knight") if enemy => Some((0, Cut::Classic, [0.31, 0.065, 0.10])),
        Some("archer") if enemy => Some((0, Cut::Ranger, [0.25, 0.145, 0.18])),
        Some("bard") => Some((2, Cut::Classic, [0.38, 0.12, 0.20])),
        Some("druid") => Some((0, Cut::Ranger, [0.23, 0.22, 0.11])),
        Some("arcane_caster") => Some((0, Cut::Oracle, [0.25, 0.08, 0.15])),
        _ => None,
    };
    let (slot, cut, dye) = starter.unwrap_or_else(|| {
        let (slot, cut) = match name {
            "lyra" => (0, Cut::Ranger),
            "maren" => (0, Cut::Oracle),
            "vex" => (3, Cut::Scout),
            "wren" => (2, Cut::Classic),
            "bram" => (3, Cut::Duelist),
            _ => (0, Cut::Classic),
        };
        // Only starter pieces take team dyes. Personal tailoring wins above.
        let dye = match (side, name) {
            (crate::wire::Side::Enemies, "lyra") => [0.13, 0.09, 0.19],
            (crate::wire::Side::Enemies, "vex") => [0.39, 0.17, 0.09],
            (crate::wire::Side::Enemies, _) => [0.41, 0.09, 0.08],
            (_, "lyra") => [0.09, 0.34, 0.31],
            (_, "wren") => [0.12, 0.2, 0.36],
            (_, "maren") => [0.24, 0.15, 0.46],
            _ => [0.1, 0.23, 0.41],
        };
        (slot, cut, dye)
    });
    wardrobe.equip(slot, Some(cut));
    wardrobe.worn[slot].colour = crate::cloth_mesh::srgb_to_linear(dye);
    // Keep knees and hands clear. The ceremonial train needs less
    // fullness than the creator's straight standing mannequin.
    let garment = &mut wardrobe.worn[slot];
    match cut {
        Cut::Oracle => {
            garment.width_scale = 0.80;
            garment.length_scale = 0.91;
        }
        Cut::Warden => garment.length_scale = 0.55,
        Cut::Classic if slot == 4 => garment.length_scale = 0.62,
        Cut::Ranger => garment.width_scale = 0.86,
        Cut::Classic if slot == 0 => {
            garment.width_scale = 0.90;
            garment.length_scale = 0.91;
        }
        _ => {}
    }
    if cut == Cut::Warden || role == Some("cleric") {
        wardrobe.worn[slot].trim_colour = crate::cloth_mesh::srgb_to_linear([0.83, 0.64, 0.34]);
    }
    wardrobe
}

impl BattleScene {
    pub fn new(gpu: &Gpu, models: &ModelStage) -> Self {
        let weights = Rc::new(RefCell::new(None));
        let inbox = weights.clone();
        spawn_local(async move {
            let bytes = fetch::bytes(&cloth_file_address(CLOTH_WEIGHTS_FILE)).await;
            *inbox.borrow_mut() = Some(
                bytes
                    .map_err(|e| e.to_string())
                    .and_then(|data| NedoWeights::from_bytes(&data)),
            );
        });
        Self {
            shadows: Shadows::new(&gpu.device, models.figure_layout()),
            background: Background::default(),
            cloth: ClothStage::new(&gpu.device, models.pbr_environment()),
            weights,
            actors: BTreeMap::new(),
            arcs: BTreeMap::new(),
            now_ms: 0.,
            dt: 0.,
            tick: 0,
            crowd: false,
            vp: [0.; 16],
            eye: [0.; 3],
            size: [1; 2],
            shadow_span: 0.0,
            stepped_cloth: 0,
        }
    }

    pub fn begin(
        &mut self,
        device: &wgpu::Device,
        now_ms: f64,
        count: usize,
        camera: &CameraFrame,
    ) {
        self.vp = camera.view_projection();
        self.size = [camera.width, camera.height];
        self.eye = camera.eye;
        if let Some(weights) = self.weights.borrow_mut().take() {
            match weights {
                Ok(weights) => self.cloth.set_weights(device, &weights),
                Err(err) => {
                    web_sys::console::warn_1(&format!("Battle cloth unavailable: {err}").into())
                }
            }
        }
        self.tick = self.tick.wrapping_add(1);
        self.crowd = count > 6;
        self.dt = ((now_ms - self.now_ms) * 0.001).clamp(0., 0.1) as f32;
        self.now_ms = now_ms;
        for actor in self.actors.values_mut() {
            actor.present = false;
            actor.visible = false;
        }
        for arc in self.arcs.values_mut() {
            arc.present = false;
        }
    }

    pub fn active_cloth(&self) -> usize {
        self.stepped_cloth
    }

    pub fn keep_present(&mut self, id: &str, visible: bool) {
        if let Some(actor) = self.actors.get_mut(id) {
            actor.present = true;
            // Preserve visibility only for on-screen cached actors so culled corpses keep their
            // settled buffers without competing for the 4 active cloth simulation slots.
            if visible {
                actor.visible = true;
            }
            if actor.last_pose != crate::figures::Pose::Standing {
                actor.still_s += self.dt;
            }
        }
    }

    // Custom rigs keep their authored wardrobe. Never leave cloth suspended
    // on an invisible or removed combatant. The caller excludes fallback clips.
    pub fn dress(
        &mut self,
        device: &wgpu::Device,
        figure: &ModelInput<'_>,
        name: &str,
        height: f32,
        acting: bool,
    ) -> bool {
        let centre = [
            figure.base[0],
            figure.base[1] + height * 0.5,
            figure.base[2],
        ];
        // Leave a full garment of guard band outside the viewport.
        let reach = (centre, height.max(1.45));
        if crate::aa::screen_rect(&self.vp, [reach], self.size).is_none() {
            // Preserve settled corpse cloth buffers across off-screen camera cuts so re-entry
            // never re-spawns an un-simulated upright cape, including off-screen death transitions.
            if let Some(actor) = self.actors.get_mut(figure.id)
                && (figure.pose != crate::figures::Pose::Standing
                    || actor.last_pose != crate::figures::Pose::Standing)
            {
                if figure.pose != actor.last_pose
                    && figure.pose != crate::figures::Pose::Standing
                {
                    actor.settle_frames_left = 15;
                    actor.moved_since_step = true;
                }
                actor.last_pose = figure.pose;
                actor.present = true;
                actor.still_s += self.dt;
            }
            return false;
        }
        let dist2: f32 = centre
            .iter()
            .zip(self.eye)
            .map(|(&x, y)| (x - y) * (x - y))
            .sum();
        let featured = acting || dist2 < 16.;
        if !self.cloth.has_weights() || figure.model_url.is_some() || figure.look.fade < 0.7 {
            return false;
        }
        if self
            .actors
            .get(figure.id)
            .is_none_or(|a| a.character != name)
        {
            self.actors.insert(
                figure.id.to_owned(),
                Dressed {
                    character: name.to_owned(),
                    cloth: self.cloth.battle_member(device),
                    rig: None,
                    wardrobe: outfit(name, figure),
                    still_s: 0.,
                    cloth_dt: 0.,
                    dist2,
                    last_pos: figure.base,
                    last_pose: figure.pose,
                    moved_since_step: true,
                    settle_frames_left: if figure.pose != crate::figures::Pose::Standing {
                        15
                    } else {
                        0
                    },
                    skipped_ticks: 0,
                    visible: true,
                    featured,
                    elapsed: 0.,
                    present: true,
                },
            );
        }
        let Some(actor) = self.actors.get_mut(figure.id) else {
            return false;
        };
        actor.dist2 = dist2;
        let move_d2: f32 = figure
            .base
            .iter()
            .zip(actor.last_pos)
            .map(|(a, b)| (a - b) * (a - b))
            .sum();
        if move_d2 > 0.01 || figure.pose != actor.last_pose {
            actor.moved_since_step = true;
            if figure.pose != actor.last_pose
                && figure.pose != crate::figures::Pose::Standing
            {
                actor.settle_frames_left = 15;
            }
        }
        actor.last_pos = figure.base;
        actor.last_pose = figure.pose;
        actor.present = true;
        actor.visible = true;
        actor.featured = featured;
        if figure.pose == Pose::Standing {
            actor.still_s = 0.;
        }
        actor.wardrobe.worn.iter().any(|g| g.enabled)
    }

    pub fn covers_back(&self, id: &str) -> bool {
        self.actors
            .get(id)
            .is_some_and(|a| a.present && a.wardrobe.covers_back())
    }

    // Keep current skeleton and props on every frame. On larger boards
    // stagger only the expensive surface sampling of idle bodies.
    pub fn needs_surface(
        &mut self,
        id: &str,
        active: bool,
        fallen: bool,
        rig: &mut BodyRigFrame,
    ) -> bool {
        // Resting corpses retain their last garment buffers. Resume after a
        // shift, revival or displacement rather than simulating a still pose.
        if fallen
            && let Some(actor) = self.actors.get_mut(id)
            && let Some(previous) = actor.rig.as_deref()
        {
            if rig.hips == previous.hips
                && rig.neck == previous.neck
                && rig.left_hand == previous.left_hand
                && rig.right_hand == previous.right_hand
            {
                actor.still_s += self.dt;
                rig.reuse_surface(previous);
                return false;
            }
            actor.still_s = 0.;
        }
        let stagger = id
            .bytes()
            .fold(self.tick, |t, b| t.wrapping_add(b as usize));
        let cadence = if self.crowd { 4 } else { 2 };
        if !active
            && stagger % cadence != 0
            && let Some(previous) = self
                .actors
                .get(id)
                .filter(|a| !a.featured)
                .and_then(|a| a.rig.as_deref())
        {
            rig.reuse_surface(previous);
            false
        } else {
            true
        }
    }

    pub fn pose(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        id: &str,
        mut rig: BodyRigFrame,
        fit: bool,
    ) {
        let Some(actor) = self.actors.get_mut(id) else {
            return;
        };
        if let Some(previous) = &mut actor.rig {
            actor.elapsed += self.dt;
            if fit {
                rig.release_contacts(previous, actor.elapsed);
                actor.elapsed = 0.;
            }
            **previous = rig;
        } else {
            actor
                .cloth
                .rebuild_wardrobe(device, queue, &actor.wardrobe.worn, &rig);
            actor.rig = Some(Box::new(rig));
        }
    }

    pub fn swing(&mut self, id: &str, phase: f32, anchors: WeaponAnchors) {
        let arc = self.arcs.entry(id.to_owned()).or_default();
        arc.present = true;
        arc.swing.sample_battle(phase, anchors, self.now_ms);
    }

    #[allow(clippy::too_many_arguments, reason = "borrows scene pass inputs")]
    pub fn prepare(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        scene: &wgpu::TextureView,
        camera: &CameraFrame,
        models: &ModelStage,
        overlay: &Overlay,
        bases: impl Iterator<Item = [f32; 3]> + Clone,
    ) {
        self.actors.retain(|_, a| a.present);
        self.arcs.retain(|_, a| a.present);
        // In large crowd battles, enforce a strict 4-slot cloth step budget per frame:
        // 1) newly fallen corpses settling over 15 frames x 6 substeps = 1.5 s of zero-wind
        //    gravity drape (allowed even off-screen so corpses are fully settled before cuts),
        // 2) visible featured actors, 3) overdue starved actors, 4) nearest visible actors.
        // Already-settled off-screen corpses keep their buffers (`present = true`) without slots.
        const MAX_CROWD_CLOTH_STEPS: usize = 4;
        let allowed_cloth: Option<Vec<String>> = if self.crowd {
            let mut candidates: Vec<(bool, bool, bool, f32, String)> = self
                .actors
                .iter()
                .filter_map(|(id, actor)| {
                    let needs_fall_burst = actor.settle_frames_left > 0 && actor.still_s >= 0.05;
                    if !actor.visible && !needs_fall_burst {
                        return None;
                    }
                    let max_still = if actor.featured { 0.8 } else { 0.45 };
                    let starved = actor.moved_since_step && actor.skipped_ticks >= 4;
                    let eligible = actor.still_s < max_still || needs_fall_burst || starved;
                    (eligible && actor.rig.is_some()).then(|| {
                        (
                            !needs_fall_burst,
                            !actor.featured,
                            !starved,
                            actor.dist2,
                            id.clone(),
                        )
                    })
                })
                .collect();
            candidates.sort_by(|a, b| {
                a.0.cmp(&b.0)
                    .then_with(|| a.1.cmp(&b.1))
                    .then_with(|| a.2.cmp(&b.2))
                    .then_with(|| a.3.total_cmp(&b.3))
            });
            Some(
                candidates
                    .into_iter()
                    .take(MAX_CROWD_CLOTH_STEPS)
                    .map(|(_, _, _, _, id)| id)
                    .collect(),
            )
        } else {
            None
        };
        let mut stepped: usize = 0;
        let mut fall_burst_used = false;
        for (id, actor) in &mut self.actors {
            actor.cloth_dt += self.dt;
            let in_top = allowed_cloth
                .as_ref()
                .is_none_or(|allowed| allowed.iter().any(|k| k == id));
            if !in_top || (self.crowd && stepped >= MAX_CROWD_CLOTH_STEPS) {
                if actor.moved_since_step {
                    actor.skipped_ticks = actor.skipped_ticks.saturating_add(1);
                }
                actor.cloth_dt = 0.;
                continue;
            }
            let needs_fall_burst = actor.settle_frames_left > 0 && actor.still_s >= 0.05;
            let max_still = if self.crowd && !actor.featured {
                0.45
            } else {
                0.8
            };
            if (actor.still_s < max_still || needs_fall_burst || actor.moved_since_step)
                && let Some(rig) = actor.rig.as_deref()
            {
                if needs_fall_burst && !fall_burst_used {
                    fall_burst_used = true;
                    // Zero wind + softer stiffness + stronger gravity so fallen cloaks conform
                    // naturally to the body and ground instead of hovering like a rigid lid.
                    actor.cloth.set_settings(ClothSimSettings {
                        gameplay: true,
                        iterations: 3,
                        substeps: 1,
                        wind_strength: 0.0,
                        wind_turbulence: 0.0,
                        gravity: 16.0,
                        stiffness: 0.18,
                        damping_rate: 3.5,
                        paused: false,
                        ..Default::default()
                    });
                    for _ in 0..6 {
                        actor.cloth.step(&gpu.queue, encoder, rig, 1.0 / 60.0, None);
                    }
                    actor.settle_frames_left = actor.settle_frames_left.saturating_sub(1);
                    if actor.settle_frames_left == 0 {
                        actor.moved_since_step = false;
                    }
                    actor.skipped_ticks = 0;
                    actor.cloth_dt = 0.;
                    stepped += 1;
                    continue;
                }
                let step_dt = std::mem::take(&mut actor.cloth_dt).clamp(0.016, 0.067);
                actor.cloth.set_settings(ClothSimSettings {
                    gameplay: true,
                    iterations: if actor.featured {
                        4
                    } else if self.crowd {
                        1
                    } else {
                        3
                    },
                    substeps: if actor.featured && !self.crowd { 2 } else { 1 },
                    paused: false,
                    ..Default::default()
                });
                actor.cloth.step(&gpu.queue, encoder, rig, step_dt, None);
                actor.skipped_ticks = 0;
                if actor.still_s >= max_still && actor.settle_frames_left == 0 {
                    actor.moved_since_step = false;
                }
                stepped += 1;
            } else {
                actor.cloth_dt = 0.;
            }
        }
        self.stepped_cloth = stepped;
        let mut lo = [f32::INFINITY; 3];
        let mut hi = [f32::NEG_INFINITY; 3];
        for base in bases.clone() {
            for i in 0..3 {
                lo[i] = lo[i].min(base[i]);
                hi[i] = hi[i].max(base[i]);
            }
        }
        if !lo[0].is_finite() {
            return;
        }
        let centre = std::array::from_fn(|i| (lo[i] + hi[i]) * 0.5);
        // Quantize the shadow atlas span in 2 m increments with 3.5 m shrink hysteresis so minor
        // footstep/lunge motion never toggles the orthographic shadow map scale frame-to-frame.
        let raw_span = (hi[0] - lo[0]).max(hi[2] - lo[2]) + 4. + (hi[1] - lo[1]) * 2.;
        if self.shadow_span <= 0.0
            || raw_span > self.shadow_span
            || raw_span < self.shadow_span - 3.5
        {
            self.shadow_span = (raw_span * 0.5).ceil().max(1.0) * 2.0;
        }
        let span = self.shadow_span;
        self.background.capture(gpu, encoder, scene);
        if let Some(saved) = &self.background.targets {
            self.shadows.draw_group(
                gpu,
                encoder,
                scene,
                saved,
                camera,
                centre,
                &models.pbr_environment().settings(),
                models,
                span,
                hi[1] - lo[1],
                bases,
                self.actors
                    .values()
                    .filter(|a| !self.crowd || a.featured)
                    .map(|a| &a.cloth),
                Some(overlay),
            );
        }
    }

    pub fn draw(
        &self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        targets: &crate::vfx_stage::DrawTargets<'_>,
        camera: &CameraFrame,
        previous: &[f32; 16],
    ) {
        self.cloth
            .set_camera(&gpu.queue, camera, previous, self.now_ms);
        self.cloth
            .draw_group(encoder, targets, self.actors.values().map(|a| &a.cloth));
    }

    pub fn expose(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        scene: &wgpu::TextureView,
        vp: &[f32; 16],
    ) {
        for arc in self.arcs.values_mut() {
            arc.swing.draw(gpu, encoder, scene, vp, [0.; 3], 0., 1.);
        }
    }
}
