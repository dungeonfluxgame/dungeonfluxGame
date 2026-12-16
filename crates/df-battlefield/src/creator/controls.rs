//! Cloth physics, sweat PBR, and volumetric atmosphere control bindings for the Character Creator.

use std::cell::RefCell;
use std::rc::Rc;

use wasm_bindgen::JsCast;
use web_sys::{Document, Element};

use crate::atmosphere::{AtmosphereSettings, FowGridMapping, demo_los_visibility};

use super::CreatorApp;
use super::dom::{get_input, input_f32, on_el, on_id, set_text};

const AIR_PRESETS: [&str; 3] = ["cc-air-clear", "cc-air-dust", "cc-air-mist"];

pub(super) fn bind_cloth_controls(
    app: &Rc<RefCell<CreatorApp>>,
    doc: &Document,
) -> Result<(), String> {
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

pub(super) fn bind_sweat_controls(
    app: &Rc<RefCell<CreatorApp>>,
    doc: &Document,
) -> Result<(), String> {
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

pub(super) fn bind_atmosphere_controls(
    app: &Rc<RefCell<CreatorApp>>,
    doc: &Document,
) -> Result<(), String> {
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
