//! Optional creator passes use the battlefield pipelines and the same render
//! order. Only the small effect manifest is fetched, never the standee atlas.
use super::*;
use crate::bases::FigureBase;
use crate::camera::CameraFrame;
use crate::dice_roll::{RollKind, RollMode, RollView, RolledDie};
use crate::dice_stage::{DiceStage, TrayTarget};
use crate::figures::Pose;
use crate::grid_glow::GridGlow;
use crate::overlay::Overlay;
use crate::vfx::VfxManifest;
use crate::vfx_shapes::{SpellAura, SpellCast};
use crate::vfx_stage::VfxStage;
use crate::wire::{CreatureSize, GridSource, GridView, Side, VFX_MANIFEST_FILE, vfx_file_address};
use df_battle_dice::DieRoll;
use df_battle_dice::wire::{DiceThrowView, DieKind};

#[derive(Default, PartialEq)]
enum Look {
    #[default]
    Desert65,
    HighFantasy,
    Desert,
    Stage,
    Raw,
}

const CASTS: [&str; 12] = [
    "fire",
    "frost",
    "lightning",
    "healing",
    "arcane",
    "necrotic",
    "radiant",
    "poison",
    "thunder",
    "force",
    "psychic",
    "acid",
];

fn spell_id(query: Option<&UrlSearchParams>, key: &str) -> String {
    let id = query
        .and_then(|q| q.get(key))
        .unwrap_or_default()
        .to_ascii_lowercase();
    match id.as_str() {
        "dark" => "shadow".into(),
        "ice" => "frost".into(),
        "heal" => "healing".into(),
        _ => id,
    }
}

#[derive(Default)]
pub(super) struct Effects {
    pub shutter_ms: f32,
    pub vectors: bool,
    pub tilt: f32,
    look: Look,
    strength: Option<f32>,
    pub exposure: f32,
    scale_percent: Option<u32>,
    grid: bool,
    pub benchmarking: bool,
    pub shot: Option<crate::vfx_play::ShotPreview>,
    base: bool,
    overlay: Option<Overlay>,
    grid_origin: Option<[f32; 3]>,
    glow: GridGlow,
    palette: Option<VfxManifest>,
    family: String,
    intensity: f32,
    cast: String,
    started: Option<(f64, SpellCast)>,
    repeat: bool,
    vfx: Option<VfxStage>,
    tray: Option<DiceStage>,
}

impl Effects {
    pub fn showcase(query: Option<&UrlSearchParams>) -> Self {
        let grid = query.and_then(|q| q.get("grid")).as_deref() == Some("1");
        let cast = spell_id(query, "cast");
        Self {
            grid,
            base: grid,
            family: spell_id(query, "spell"),
            repeat: !cast.is_empty(),
            cast,
            intensity: 1.0,
            shutter_ms: 25.0,
            ..Default::default()
        }
    }

    pub fn palette_ready(&self) -> bool {
        self.palette.is_some()
    }

    pub fn clear_spells(&mut self, doc: &Document) {
        self.cast.clear();
        self.family.clear();
        self.started = None;
        self.repeat = false;
        if let Some(select) = get_select(doc, "cc-family") {
            select.set_value("");
        }
        if let Some(input) = get_input(doc, "cc-repeat") {
            input.set_checked(false);
        }
    }

    pub fn raw(&self) -> bool {
        self.look == Look::Raw
    }

    pub fn high_fantasy(&self) -> bool {
        self.look == Look::HighFantasy
    }

    pub fn film_strength(&self) -> f32 {
        if (self.look == Look::Desert65 || self.high_fantasy()) && !self.vectors {
            self.strength.unwrap_or(1.0)
        } else {
            0.0
        }
    }

    pub fn grade(&self, mut grade: GradeSettings) -> GradeSettings {
        if self.look == Look::Desert {
            // Preserve stage exposure differences. Split tone keeps shadows cool
            // and puts the warmth in sunlit surfaces rather than the black point.
            let t = self.strength.unwrap_or(1.0);
            let mix = |a: f32, b: f32| a + t * (b - a);
            let tint = |a: [f32; 3], b: [f32; 3]| std::array::from_fn(|i| mix(a[i], b[i]));
            grade.exposure_ev -= 0.14 * t;
            grade.temperature = mix(grade.temperature, 8.0);
            grade.tint = mix(grade.tint, -1.0);
            grade.contrast = mix(grade.contrast, 1.11);
            grade.saturation = mix(grade.saturation, 0.82);
            grade.vibrance = mix(grade.vibrance, 0.06);
            grade.lift = tint(grade.lift, [0.002, 0.003, 0.004]);
            grade.gamma = tint(grade.gamma, [1.03, 1.01, 0.98]);
            grade.gain = tint(grade.gain, [0.97, 0.97, 0.96]);
            grade.split_shadows = tint(grade.split_shadows, [0.82, 0.98, 1.12]);
            grade.split_highlights = tint(grade.split_highlights, [1.055, 0.98, 0.83]);
            grade.split_balance = mix(grade.split_balance, 0.035);
            grade.vignette = mix(grade.vignette, 0.19);
            if t > 0.0 {
                grade.tonemap = crate::wire::Tonemap::Aces;
            }
        }
        grade.exposure_ev += self.exposure;
        grade
    }

    pub fn size(&self, width: u32, height: u32, limit: u32) -> (u32, u32) {
        let scale = (self.scale_percent.unwrap_or(100) as f64 * 0.01)
            .min(f64::from(limit) / f64::from(width.max(height)));
        let size = |n: u32| ((f64::from(n) * scale).round() as u32).clamp(1, limit);
        (size(width), size(height))
    }

    #[allow(clippy::too_many_arguments, reason = "shares camera and targets")]
    pub fn draw_vfx(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        targets: &DrawTargets<'_>,
        camera: &CameraFrame,
        previous: &Mat4,
        point: [f32; 3],
        height: f32,
        now: f64,
        exposure_share: f32,
    ) -> crate::atmosphere::spill::Lights {
        if self.shot.is_none()
            && ((self.family.is_empty() && self.cast.is_empty()) || self.intensity <= 0.0)
        {
            return Default::default();
        }
        let Some(palette) = &self.palette else {
            return Default::default();
        };
        let stage = self.vfx.get_or_insert_with(|| {
            let mut vfx = VfxStage::new(&gpu.device, "creator");
            vfx.set_palette(palette);
            vfx
        });
        let spell = |name: &str| {
            Some(SpellAura {
                family: stage.family(name),
                shader: palette.families.get(name)?.shader,
                base: point,
                height,
                intensity: self.intensity,
            })
        };
        let aura = spell(&self.family);
        if let Some(mut spell) = spell(&self.cast) {
            let expired = self
                .started
                .is_some_and(|(start, _)| now - start >= 1000.0 * f64::from(SpellCast::DURATION));
            if expired && !self.repeat {
                self.started = None;
                self.cast.clear();
            } else if self.started.is_none() || expired {
                // Place the impact to camera left, clear of the right drawer.
                // Tight portrait lenses get a smaller effect at their focal plane.
                let dx = camera.eye[0] - camera.target[0];
                let dz = camera.eye[2] - camera.target[2];
                let horizontal = dx.hypot(dz).max(0.0001);
                let distance = horizontal.hypot(camera.eye[1] - camera.target[1]);
                if distance < 2.2 {
                    spell.height = 0.61 * distance;
                    spell.base = camera.target;
                    spell.base[1] -= 0.42 * spell.height;
                }
                self.started = Some((
                    now,
                    SpellCast {
                        spell,
                        toward_eye: [dx / horizontal, dz / horizontal],
                        elapsed: 0.0,
                    },
                ));
            }
        }
        let cast = self.started.map(|(start, mut cast)| {
            cast.elapsed = ((now - start) / 1000.0) as f32;
            cast.spell.intensity = self.intensity;
            cast
        });
        if aura.is_none() && cast.is_none() && self.shot.is_none() {
            return Default::default();
        }
        stage.showcase(aura, cast, self.shot);
        stage.set_exposure(exposure_share);
        stage.set_camera(&gpu.queue, camera, previous, now);
        stage.draw(&gpu.device, &gpu.queue, encoder, targets, now)
    }

    #[allow(clippy::too_many_arguments, reason = "shares camera and mark target")]
    pub fn draw_marks(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        colour: &wgpu::TextureView,
        camera: &CameraFrame,
        previous: &Mat4,
        point: [f32; 3],
        now: f64,
    ) {
        let show_grid = self.grid || self.benchmarking;
        if !show_grid && !self.base {
            return;
        }
        let overlay = self
            .overlay
            .get_or_insert_with(|| Overlay::new(&gpu.device, SCENE_FORMAT));
        let [x, y, z] = point;
        const SQUARE: f32 = 1.524;
        let floor = y + 0.035;
        let origin = show_grid.then_some(point);
        if self.grid_origin != origin {
            let side = if show_grid { 7 } else { 0 };
            let offset = f32::from(side) * SQUARE * 0.5;
            let grid = GridView {
                cols: side,
                rows: side,
                square_m: SQUARE,
                origin_m: [x - offset, floor, z - offset],
                heights: vec![Some(floor); usize::from(side * side)],
                walls: Vec::new(),
                source: GridSource::Flat,
                drape_cm: Vec::new(),
            };
            overlay.set_grid(&gpu.device, &grid);
            overlay.set_full_lines(true);
            if show_grid {
                self.glow.reveal(&grid, now);
                self.glow.set_focus(Some([x, z]), now);
            }
            self.grid_origin = origin;
        }
        let base = FigureBase {
            id: "creator",
            centre: [x, floor, z],
            size: CreatureSize::Medium,
            side: Side::Heroes,
            acting: true,
            pose: Pose::Standing,
            shown: 1.0,
        };
        overlay.set_bases(
            &gpu.device,
            &gpu.queue,
            if self.base && !self.benchmarking {
                std::slice::from_ref(&base)
            } else {
                &[]
            },
            SQUARE,
            now,
        );
        overlay.set_camera(&gpu.queue, camera, previous);
        overlay.set_glow(&gpu.queue, self.glow.uniform(now), None);
        overlay.draw_marks(encoder, colour, &gpu.depth);
    }

    pub fn draw_dice(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        css: [f32; 2],
        now: f64,
    ) {
        let Some(tray) = &mut self.tray else { return };
        let size = [gpu.config.width, gpu.config.height];
        tray.draw(
            &gpu.device,
            &gpu.queue,
            encoder,
            &TrayTarget { view, size, css },
            now,
            now,
        );
    }
}

fn preview_die(now: f64) -> Option<RollView> {
    let seq = now.to_bits();
    let value = 1 + ((seq ^ (seq >> 23)) % 20) as u8;
    let throw = DiceThrowView::seeded(
        seq,
        &[DieRoll {
            kind: DieKind::D20,
            value,
        }],
    )
    .ok()?;
    let kind = RollKind::AbilityCheck;
    Some(RollView {
        seq,
        kind,
        roller: None,
        target: None,
        headline: "D20 preview".into(),
        detail: None,
        need: None,
        mode: RollMode::Normal,
        dice: vec![RolledDie {
            sides: 20,
            value: u32::from(value),
            kept: true,
            roller: None,
            bonus: None,
            total: None,
            tracks: vec![0],
        }],
        chips: Vec::new(),
        total: i64::from(value),
        natural: None,
        outcome: None,
        margin: None,
        area_cast: None,
        health: None,
        settle_ms: throw.settle_ms,
        moment_ms: crate::dice_moment::moment_ms(kind, throw.settle_ms),
        throw: Some(throw),
    })
}

pub fn bind(app: &Rc<RefCell<CreatorApp>>) -> Result<(), String> {
    let doc = app.borrow().document.clone();
    for id in ["cc-grid", "cc-base"] {
        if let Some(input) = get_input(&doc, id) {
            input.set_checked(app.borrow().effects.grid);
        }
    }
    let weak = Rc::downgrade(app);
    spawn_local(async move {
        let manifest = fetch::json::<VfxManifest>(&vfx_file_address(VFX_MANIFEST_FILE)).await;
        let Some(app) = weak.upgrade() else { return };
        let mut app = app.borrow_mut();
        let Some(select) = get_select(&app.document, "cc-family") else {
            return;
        };
        let Ok(manifest) = manifest else {
            select.set_disabled(true);
            set_text(&app.document, "cc-family-none", "Unavailable");
            return;
        };
        if manifest.validate().is_err() {
            select.set_disabled(true);
            set_text(&app.document, "cc-family-none", "Invalid palette");
            return;
        }
        for id in manifest.family_order() {
            let Ok(opt) = HtmlOptionElement::new() else {
                continue;
            };
            opt.set_value(id);
            let mut label = id.to_owned();
            if let Some(first) = label.get_mut(..1) {
                first.make_ascii_uppercase();
            }
            opt.set_text(&label);
            let _ = select.append_child(&opt);
        }
        select.set_value(&app.effects.family);
        app.effects.family = select.value();
        select.set_disabled(false);
        if !manifest.families.contains_key(&app.effects.cast) {
            app.effects.cast.clear();
            app.effects.repeat = false;
        }
        if let Some(input) = get_input(&app.document, "cc-repeat") {
            input.set_checked(app.effects.repeat);
        }
        for name in CASTS {
            if manifest.families.contains_key(name)
                && let Some(button) = app.document.get_element_by_id(&format!("cc-cast-{name}"))
            {
                let _ = button.remove_attribute("disabled");
            }
        }
        app.effects.palette = Some(manifest);
    });
    for name in CASTS {
        on_id(
            app,
            &doc,
            &format!("cc-cast-{name}"),
            "click",
            move |st, _| {
                st.leave_shot();
                st.effects.cast = name.into();
                st.effects.started = None;
            },
        )?;
    }
    on_id(app, &doc, "cc-repeat", "change", |st, _| {
        if let Some(input) = get_input(&st.document, "cc-repeat") {
            st.effects.repeat = input.checked();
        }
    })?;
    on_id(app, &doc, "cc-clear-spells", "click", |st, _| {
        st.leave_shot();
        st.effects.clear_spells(&st.document);
    })?;
    on_id(app, &doc, "cc-family", "change", |st, _| {
        if let Some(select) = get_select(&st.document, "cc-family") {
            st.leave_shot();
            st.effects.family = select.value();
        }
    })?;
    on_id(app, &doc, "cc-resolution", "change", |st, _| {
        if let Some(select) = get_select(&st.document, "cc-resolution") {
            st.effects.scale_percent = select.value().parse::<u32>().ok().map(|v| v.clamp(50, 100));
        }
    })?;
    on_id(app, &doc, "cc-look", "change", |st, _| {
        if let Some(select) = get_select(&st.document, "cc-look") {
            st.effects.look = match select.value().as_str() {
                "raw" => Look::Raw,
                "stage" => Look::Stage,
                "desert" => Look::Desert,
                "fantasy" => Look::HighFantasy,
                _ => Look::Desert65,
            };
            for id in ["cc-look-mix", "cc-patina", "cc-exp", "cc-bloom"] {
                if let Some(input) = get_input(&st.document, id) {
                    input.set_disabled(
                        st.effects.raw() || (id == "cc-look-mix" && st.effects.look == Look::Stage),
                    );
                }
            }
        }
    })?;
    for id in ["cc-aa", "cc-base", "cc-grid", "cc-patina", "cc-vectors"] {
        on_id(app, &doc, id, "change", move |st, _| {
            let Some(input) = get_input(&st.document, id) else {
                return;
            };
            let on = input.checked();
            match id {
                "cc-aa" => st.models.set_showcase_aa(on),
                "cc-base" => st.effects.base = on,
                "cc-grid" => st.effects.grid = on,
                "cc-patina" => st.patina.enabled = on,
                "cc-vectors" => st.effects.vectors = on,
                _ => {}
            }
        })?;
    }
    for id in ["cc-shutter", "cc-tilt", "cc-look-mix", "cc-intensity"] {
        on_id(app, &doc, id, "input", move |st, ev| {
            let Some(v) = input_f32(ev) else {
                return;
            };
            match id {
                "cc-shutter" => {
                    st.effects.shutter_ms = v;
                    let label = if v == 0.0 {
                        "Off".into()
                    } else {
                        format!("On · {v:.0} ms")
                    };
                    set_text(&st.document, "cc-shutter-v", &label);
                    return;
                }
                "cc-intensity" => st.effects.intensity = v,
                "cc-tilt" => st.effects.tilt = v,
                "cc-look-mix" => st.effects.strength = Some(v),
                _ => return,
            }
            set_text(&st.document, &format!("{id}-v"), &format!("{v:.2}"));
        })?;
    }
    on_id(app, &doc, "cc-d20", "click", |st, _| {
        let now = st.window.performance().map_or(0.0, |clock| clock.now());
        if let Some(roll) = preview_die(now) {
            let tray = st.effects.tray.get_or_insert_with(|| {
                DiceStage::preview(
                    &st.gpu.device,
                    &st.gpu.queue,
                    &st.document,
                    st.gpu.view_format,
                )
            });
            tray.preview_roll(roll, now);
        }
    })
}
