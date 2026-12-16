//! DOM population and event wiring for the Character Creator (100% Rust/WASM, zero JS logic).

use std::cell::RefCell;
use std::rc::Rc;

use wasm_bindgen::JsCast;
use web_sys::{
    Element, HtmlInputElement, HtmlOptionElement, HtmlSelectElement, PointerEvent, WheelEvent,
};

use crate::cloth_mesh::{FabricPreset, GarmentKind, hex_to_linear};

use super::controls::{bind_atmosphere_controls, bind_cloth_controls, bind_sweat_controls};
use super::dom::{get_input, get_select, input_f32, on, on_el, on_id, set_text};
use super::wardrobe::{OUTERWEAR, SURFACE_INPUTS, SWATCHES};
use super::{CamPreset, CreatorApp, DragMode, effects, shadows};

pub(super) fn populate_ui(app: &Rc<RefCell<CreatorApp>>) -> Result<(), String> {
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

pub(super) fn wire_events(app: &Rc<RefCell<CreatorApp>>) -> Result<(), String> {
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
