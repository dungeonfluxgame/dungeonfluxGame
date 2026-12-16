//! Stage selection, camera presets, outfit persistence, and garment editor sync for the
//! Character Creator.

use std::rc::Rc;

use wasm_bindgen_futures::spawn_local;

use crate::cloth_mesh::{
    GarmentKind,
    wardrobe::{Cut, Wardrobe},
};
use crate::follow::Pose as CameraPose;
use crate::post::SCENE_FORMAT;
use crate::splat::SplatLevel;

use super::dom::{get_input, get_select, linear_to_hex, set_status, set_text};
use super::{CamPreset, CreatorApp, shadows, timing};

// The order matches the garment surface vector passed to cloth_render.wgsl.
pub(super) const SURFACE_INPUTS: [&str; 4] = ["cc-scale", "cc-relief", "cc-sheen", "cc-trim"];
pub(super) const OUTERWEAR: [(&str, usize, &[Cut]); 2] =
    [("cc-coat", 3, &Cut::COATS), ("cc-cloak", 0, &Cut::CLOAKS)];

/// Palette swatches for quick cloth colour selection.
pub(super) const SWATCHES: &[(&str, &str)] = &[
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

impl CreatorApp {
    pub(super) fn stage_point(&self) -> [f32; 3] {
        self.stages
            .get(self.active_stage_idx)
            .map_or([0.0, 0.0, 0.0], |s| s.stage_point)
    }

    pub(super) fn apply_cam_preset(&mut self, preset: CamPreset) {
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

    pub(super) fn switch_level(&mut self, idx: usize) {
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

    pub(super) fn load_wardrobe(&mut self) {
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

    pub(super) fn save_wardrobe(&mut self) {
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

    pub(super) fn sync_outfit(&self) {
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

    pub(super) fn sync_garment_editor_ui(&self) {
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

    pub(super) fn reset_timing(&mut self, capped: bool) {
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
}
