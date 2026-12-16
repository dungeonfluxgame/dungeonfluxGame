//! A playground for gameplay display: the shared screen and a phone, drawn in the browser from
//! fixture files, so the table experience can be designed and judged without the engine.
//!
//! The model (`fixture`, `copy`, `choices`, `layout`, `figure`, `home`, `lobby`, `overlay`) is
//! plain Rust that native tests cover. The drawing (`dom`, `net`, `app` and `view`) is
//! browser-only and thin: it turns the model into elements, and it reloads styles and fixtures
//! when their files change, so a visual change needs no rebuild. Browser crates do not depend on
//! the engine, so this crate holds its own view data. Every size, count and time bound is in
//! `limits`.

mod audit_fields;
pub mod backoff;
pub mod bubble_place;
pub mod camera;
pub mod checks;
pub mod choices;
pub mod closeup;
pub mod clues;
pub mod composer;
pub mod continuity;
pub mod contrast;
pub mod controls;
pub mod copy;
pub mod decisions;
pub mod dev_reply;
pub mod draw_plan;
pub mod figure;
pub mod fixture;
pub mod fixture_checks;
pub mod frame;
#[cfg(debug_assertions)]
pub mod gallery;
pub mod home;
pub mod image_layout;
pub mod inventory;
pub mod kit;
pub mod layout;
pub mod limits;
pub mod lobby;
pub mod look;
pub mod lua_ui_wire;
pub mod media;
pub mod motion_style;
pub mod overlay;
pub mod pages;
pub mod path;
pub mod phone_kit;
pub mod plate_fade;
pub mod plate_fit;
pub mod qr_scan;
pub mod role;
pub mod roll;
pub mod scene;
mod scene_apply;
pub mod seat;
pub mod sound_plan;
pub mod speaker_card;
pub mod style;
pub mod timeline;
pub mod voice_capture;
pub mod voice_pcm;
pub mod voice_wire;

#[cfg(target_arch = "wasm32")]
mod app;
#[cfg(target_arch = "wasm32")]
mod audio;
#[cfg(target_arch = "wasm32")]
mod dom;
#[cfg(target_arch = "wasm32")]
mod net;
#[cfg(target_arch = "wasm32")]
mod page_log;
#[cfg(target_arch = "wasm32")]
mod view;
#[cfg(target_arch = "wasm32")]
mod wake_lock;

#[cfg(test)]
mod fixtures;

#[cfg(test)]
mod backoff_tests;
#[cfg(test)]
mod bubble_place_tests;
#[cfg(test)]
mod camera_tests;
#[cfg(test)]
mod choices_tests;
#[cfg(test)]
mod closeup_tests;
#[cfg(test)]
mod clues_tests;
#[cfg(test)]
mod composer_tests;
#[cfg(test)]
mod continuity_tests;
#[cfg(test)]
mod contrast_tests;
#[cfg(test)]
mod controls_tests;
#[cfg(test)]
mod copy_tests;
#[cfg(test)]
mod decisions_tests;
#[cfg(test)]
mod dev_reply_tests;
#[cfg(test)]
mod draw_plan_tests;
#[cfg(test)]
mod figure_tests;
#[cfg(test)]
mod fixture_checks_tests;
#[cfg(test)]
mod fixture_tests;
#[cfg(test)]
mod frame_tests;
#[cfg(test)]
mod home_tests;
#[cfg(test)]
mod image_layout_tests;
#[cfg(test)]
mod inventory_tests;
#[cfg(test)]
mod layout_tests;
#[cfg(test)]
mod limits_tests;
#[cfg(test)]
mod media_tests;
#[cfg(test)]
mod motion_style_tests;
#[cfg(test)]
mod overlay_tests;
#[cfg(test)]
mod path_tests;
#[cfg(test)]
mod plate_fade_tests;
#[cfg(test)]
mod plate_fit_tests;
#[cfg(test)]
mod qr_scan_tests;
#[cfg(test)]
mod role_tests;
#[cfg(test)]
mod roll_tests;
#[cfg(test)]
mod scene_tests;
#[cfg(test)]
mod seat_tests;
#[cfg(test)]
mod sound_plan_tests;
#[cfg(test)]
mod speaker_card_tests;
#[cfg(test)]
mod style_tests;
#[cfg(test)]
mod timeline_tests;
#[cfg(test)]
mod voice_capture_tests;
#[cfg(test)]
mod voice_pcm_tests;
#[cfg(test)]
mod voice_wire_tests;

/// Starts the playground when the page loads.
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen(start)]
pub fn start() -> Result<(), wasm_bindgen::JsValue> {
    app::start()
}
