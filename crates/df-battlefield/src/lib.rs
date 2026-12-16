//! The development battlefield page: a DungeonFlux fight drawn over a Gaussian-splat level with the
//! vendored CounterSplat renderer (`vendor/countersplat`), served by `df-battle` (crate
//! `df-battle-host`) on its own port. The host owns the fight; the page only draws what the host
//! sends (planning/tactical-combat.md, "Development battlefield").
//!
//! The wire types in [`wire`] build on every target, so the host shares them, and so do the frame
//! pacing in [`pacing`], the camera follow in [`director`] and its arithmetic in [`follow`], the
//! look's address parameters (tilt-shift, colour grade, motion blur) in [`look`], the colour
//! grade's presets in [`grade`], the motion blur's settings in [`shutter`], the figures' movement
//! in [`motion`] and their shapes in [`figures`], the line-of-fire, area and inspect marks in
//! [`effects`] and the inspect mode's square picking in [`pick`], the effect library in [`vfx`],
//! its timing in [`vfx_play`] and pieces in [`vfx_shapes`], the missiles in [`projectiles`] and
//! the figures' art in [`sprites`], the sound library in [`audio`], its cues in [`audio_cues`],
//! the music it follows in [`audio_music`] and its meters in [`audio_levels`], the camera's feel
//! in [`feel`], the beats that drive it in [`beats`], the figures' condition looks in
//! [`status`], the rigged figures' manifest in [`models`], their animation in [`animator`],
//! their anti-aliasing's arithmetic in [`aa`] and the camera-side cut through the scan in
//! [`view_cut`], so they are tested natively; the page itself is WebAssembly only.

pub mod aa;
pub mod animator;
pub mod atmosphere;
pub mod audio;
pub mod audio_cues;
pub mod audio_levels;
#[cfg(any(target_arch = "wasm32", test))]
mod audio_loader;
pub mod audio_music;
pub mod bases;
#[cfg(any(target_arch = "wasm32", test))]
mod battle_cast;
#[cfg(any(target_arch = "wasm32", test))]
mod battle_fall;
#[cfg(any(target_arch = "wasm32", test))]
mod battle_stride;
pub mod beats;
pub mod cloth_mesh;
#[cfg(any(target_arch = "wasm32", test))]
mod dice_floor;
pub mod dice_mesh;
pub mod dice_moment;
pub mod dice_roll;
#[cfg(any(target_arch = "wasm32", test))]
mod dice_sound;
pub mod director;
#[cfg(any(target_arch = "wasm32", test))]
mod dropped_gear;
pub mod effects;
#[cfg(any(target_arch = "wasm32", test))]
mod equipment;
pub mod feel;
pub mod figures;
pub mod finisher;
pub mod focus;
pub mod follow;
pub mod footsteps;
pub mod gallery;
pub mod grade;
pub mod grid_glow;
#[cfg(any(target_arch = "wasm32", test))]
mod highlands;
#[cfg(any(target_arch = "wasm32", test))]
mod hud_format;
pub mod intro;
pub mod look;
pub mod models;
pub mod motion;
pub mod motion_driver;
pub mod pacing;
pub mod patina;
pub mod pause;
pub mod pbr;
mod performance;
pub mod pick;
pub mod projectiles;
pub mod shutter;
pub mod sprites;
pub mod status;
pub mod timeline;
pub mod turn_order;
pub mod vfx;
pub mod vfx_play;
pub mod vfx_shapes;
pub mod view_cut;
pub mod weapon_hold;
pub mod weapons;
#[cfg(any(target_arch = "wasm32", test))]
mod wildlife;
pub mod wire;

#[cfg(test)]
mod aa_tests;
#[cfg(test)]
mod animator_tests;
#[cfg(test)]
mod audio_cues_tests;
#[cfg(test)]
mod audio_levels_tests;
#[cfg(test)]
mod audio_music_tests;
#[cfg(test)]
mod bases_tests;
#[cfg(test)]
mod beats_tests;
#[cfg(test)]
mod dice_mesh_tests;
#[cfg(test)]
mod dice_moment_tests;
#[cfg(test)]
mod director_tests;
#[cfg(test)]
mod effects_tests;
#[cfg(test)]
mod feel_tests;
#[cfg(test)]
mod figures_tests;
#[cfg(test)]
mod finisher_tests;
#[cfg(test)]
mod focus_tests;
#[cfg(test)]
mod follow_tests;
#[cfg(test)]
mod footsteps_tests;
#[cfg(test)]
mod gallery_tests;
#[cfg(test)]
mod grid_glow_tests;
#[cfg(test)]
mod hud_format_tests;
#[cfg(test)]
mod intro_tests;
#[cfg(test)]
mod look_tests;
#[cfg(test)]
mod models_tests;
#[cfg(test)]
mod motion_driver_tests;
#[cfg(test)]
mod motion_tests;
#[cfg(test)]
mod pacing_tests;
#[cfg(test)]
mod patina_tests;
#[cfg(test)]
mod pause_tests;
#[cfg(test)]
mod pick_tests;
#[cfg(test)]
mod projectiles_tests;
#[cfg(test)]
mod shader_tests;
#[cfg(test)]
mod shutter_tests;
#[cfg(test)]
mod sprites_tests;
#[cfg(test)]
mod status_tests;
#[cfg(test)]
mod style_tests;
#[cfg(test)]
mod turn_order_tests;
#[cfg(test)]
mod vfx_play_tests;
#[cfg(test)]
mod view_cut_tests;
#[cfg(test)]
mod weapon_hold_tests;
#[cfg(test)]
mod weapons_tests;

#[cfg(target_arch = "wasm32")]
mod app;
#[cfg(target_arch = "wasm32")]
mod audio_meter;
#[cfg(target_arch = "wasm32")]
mod audio_mixer;
#[cfg(target_arch = "wasm32")]
mod battle_scene;
#[cfg(target_arch = "wasm32")]
mod camera;
#[cfg(target_arch = "wasm32")]
mod cinema;
#[cfg(target_arch = "wasm32")]
mod cloth_stage;
#[cfg(target_arch = "wasm32")]
mod controls;
#[cfg(target_arch = "wasm32")]
mod creator;
#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "creator/swing.rs"]
mod creator_swing;
#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "creator/timing.rs"]
mod creator_timing;
#[cfg(target_arch = "wasm32")]
mod dice_stage;
#[cfg(target_arch = "wasm32")]
mod dice_surround;
#[cfg(any(target_arch = "wasm32", test))]
mod fetch;
#[cfg(target_arch = "wasm32")]
mod finisher_play;
#[cfg(target_arch = "wasm32")]
mod floaters;
#[cfg(target_arch = "wasm32")]
mod hud;
#[cfg(target_arch = "wasm32")]
mod intro_page;
#[cfg(target_arch = "wasm32")]
mod model_stage;
#[cfg(target_arch = "wasm32")]
mod motion_blur;
#[cfg(target_arch = "wasm32")]
mod overlay;
#[cfg(target_arch = "wasm32")]
mod pause_page;
#[cfg(target_arch = "wasm32")]
mod perf;
#[cfg(target_arch = "wasm32")]
mod post;
#[cfg(any(target_arch = "wasm32", test))]
mod review;
#[cfg(target_arch = "wasm32")]
mod splat;
#[cfg(target_arch = "wasm32")]
mod turn_order_page;
#[cfg(target_arch = "wasm32")]
mod vfx_stage;
#[cfg(target_arch = "wasm32")]
mod wake_lock;
