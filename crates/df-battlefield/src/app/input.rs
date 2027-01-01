//! Keyboard, pointer, wheel, and blur input listeners plus third-person rear WASD control mode.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use web_sys::{
    AddEventListenerOptions, EventTarget, HtmlCanvasElement, KeyboardEvent, PointerEvent,
    WheelEvent, Window,
};

use crate::director::Focus;
use crate::follow;
use crate::look::tilt_query;
use crate::pacing::FrameLock;
use crate::pause::DemoStart;
use crate::wire::{Side, path};

use super::controls::{remember, toggle_open};
use super::{App, DRAG_START_PX, INSPECT_HINT};

/// What a press is doing to the camera.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Drag {
    Orbit,
    Pan,
}

/// Third-person WASD movement + rear-camera follow mode (toggled with `B`).
#[derive(Default)]
pub(super) struct RearControl {
    pub(super) active: bool,
    pub(super) actor: Option<String>,
    pub(super) position: [f32; 3],
    pub(super) vel: [f32; 2],
    pub(super) heading: f32,
    pub(super) distance_m: f32,
    pub(super) started_ms: f64,
    pub(super) stopped_ms: Option<f64>,
    pub(super) speed_m_s: f32,
    pub(super) sprinting: bool,
    pub(super) crouching: bool,
    /// Held keys: `[W, S, A, D, Shift, Ctrl]`.
    pub(super) keys: [bool; 6],
    pub(super) last_ms: f64,
}

const REAR_CONTROL_HINT: &str = "Rear Control (B exit · WASD move · Shift sprint · Ctrl crouch · LMB attack · RMB shield · Drag orbit · Tab switch)";

impl App {
    fn key(&mut self, event: &KeyboardEvent) {
        if event.ctrl_key() || event.meta_key() || event.repeat() {
            return;
        }
        let code = event.code();
        if event.alt_key() {
            match code.as_str() {
                "Digit1" | "Numpad1" => self.set_lock(FrameLock::Fps24),
                "Digit3" | "Numpad3" => self.set_lock(FrameLock::Fps30),
                "Digit6" | "Numpad6" => self.set_lock(FrameLock::Fps60),
                "Digit0" | "Numpad0" => self.set_lock(FrameLock::Unlocked),
                _ => return,
            }
            event.prevent_default();
            return;
        }
        let now_ms = self.now_ms();
        let digit = code
            .strip_prefix("Digit")
            .or_else(|| code.strip_prefix("Numpad"))
            .and_then(|digit| digit.parse::<usize>().ok())
            .filter(|digit| (1..=9).contains(digit));
        if let Some(digit) = digit {
            let id = self
                .battle
                .as_ref()
                .and_then(|battle| battle.initiative.get(digit - 1).cloned());
            if let Some(id) = id {
                self.director
                    .hold(Focus::Combatant(id), "key", self.camera_ms);
            }
            return;
        }
        if matches!(code.as_str(), "Space" | "Escape") && self.intro.is_playing() {
            self.intro
                .skip(now_ms, &mut self.director, &self.ladder, &mut self.dice);
            event.prevent_default();
            return;
        }
        match code.as_str() {
            "Backquote" | "F2" => {
                self.set_dev_panels(!self.dev_panels, now_ms);
                event.prevent_default();
            }
            "KeyE" if self.dev_panels => self.set_gallery(self.gallery.is_none(), now_ms),
            // Logged as `feel:view_cut` `off` (or its subject) on the next frame.
            "KeyX" if self.dev_panels => self.view_cut.set_enabled(!self.view_cut.enabled()),
            "ArrowRight" | "ArrowLeft" if self.gallery.is_some() => {
                if let Some((gallery, _)) = &mut self.gallery {
                    gallery.step(if code == "ArrowRight" { 1 } else { -1 });
                }
                event.prevent_default();
            }
            "ArrowUp" | "ArrowDown" if self.gallery.is_some() => {
                if let Some((gallery, _)) = &mut self.gallery {
                    gallery.next_family();
                }
                event.prevent_default();
            }
            "KeyT" => {
                let optical = !self.dev_panels
                    && !self.tilt_override
                    && self.planned_shot.as_ref().is_some_and(|p| p.take.is_some());
                self.tilt.enabled = optical || !self.tilt.enabled;
                self.tilt_override = true;
                if let Some(controls) = &self.tilt_controls {
                    controls.enabled.set(self.tilt.enabled);
                }
                remember(&self.window, &tilt_query(&self.tilt));
            }
            "KeyK" => {
                if let Some(controls) = &self.grade_controls {
                    toggle_open(&controls.section);
                }
            }
            "KeyM" => {
                self.muted = !self.muted;
                if let Some(audio) = &mut self.audio {
                    audio.set_muted(self.muted);
                }
                event.prevent_default();
            }
            "KeyB" => {
                self.toggle_rear_control(now_ms);
                event.prevent_default();
            }
            "KeyW" | "KeyS" | "KeyA" | "KeyD" | "ShiftLeft" | "ShiftRight" | "ControlLeft"
            | "ControlRight"
                if self.rear.active =>
            {
                self.set_rear_key(code.as_str(), true);
                event.prevent_default();
            }
            "ArrowUp" | "ArrowDown" | "ArrowLeft" | "ArrowRight"
                if self.rear.active && self.gallery.is_none() =>
            {
                self.set_rear_key(code.as_str(), true);
                event.prevent_default();
            }
            "KeyV" => {
                let mut settings = self.director.settings();
                settings.enabled = !settings.enabled;
                self.director.set_settings(settings, self.camera_ms);
                if let Some(controls) = &self.camera_controls {
                    controls.show(settings);
                }
            }
            "Home" => {
                self.director.hold(Focus::Battle, "key", self.camera_ms);
                event.prevent_default();
            }
            "Tab" => {
                if self.rear.active {
                    if let Some(id) = self.next_combatant(event.shift_key()) {
                        self.bind_rear_actor(id, now_ms);
                    }
                } else if let Some(id) = self.next_combatant(event.shift_key()) {
                    if self.cast_review {
                        self.director.hold_portrait(id, self.camera_ms);
                    } else {
                        self.director
                            .hold(Focus::Combatant(id), "key", self.camera_ms);
                    }
                }
                event.prevent_default();
            }
            "KeyC" if self.cutaway.is_some() && self.dev_panels => {
                self.cutaway_on = !self.cutaway_on;
                self.hud.set_cutaway(self.cutaway_on);
            }
            "KeyO" => {
                let locked = !self.director.is_battlefield_view();
                self.director.set_battlefield_view(locked, self.camera_ms);
                event.prevent_default();
            }
            "KeyF" => self.perf.toggle(),
            "KeyI" => {
                self.inspecting = !self.inspecting;
                if !self.inspecting {
                    self.effects.set_inspected(None);
                }
                self.hud
                    .set_inspect(self.inspecting.then_some(INSPECT_HINT));
            }
            "KeyG" => {
                let shown = !self.overlay.marks_shown();
                self.overlay.show_marks(shown);
            }
            "KeyL" => {
                let full = !self.overlay.full_lines();
                self.overlay.set_full_lines(full);
            }
            "KeyP" | "KeyN" | "KeyR" => {
                self.demo_start = DemoStart::Off;
                let _ = self.canvas.remove_attribute("data-preparing");
                self.dev_action(match code.as_str() {
                    "KeyP" => path::PAUSE,
                    "KeyN" => path::STEP,
                    _ => path::RESET,
                });
            }
            _ => {}
        }
    }

    fn key_up(&mut self, event: &KeyboardEvent) {
        self.set_rear_key(event.code().as_str(), false);
    }

    fn set_rear_key(&mut self, code: &str, down: bool) {
        match code {
            "KeyW" | "ArrowUp" => self.rear.keys[0] = down,
            "KeyS" | "ArrowDown" => self.rear.keys[1] = down,
            "KeyA" | "ArrowLeft" => self.rear.keys[2] = down,
            "KeyD" | "ArrowRight" => self.rear.keys[3] = down,
            "ShiftLeft" | "ShiftRight" => self.rear.keys[4] = down,
            "ControlLeft" | "ControlRight" => self.rear.keys[5] = down,
            _ => {}
        }
    }

    fn bind_rear_actor(&mut self, id: String, now_ms: f64) {
        if let Some(prev) = self.rear.actor.as_deref() {
            self.models.set_crouching(prev, false);
        }
        let Some(mover) = self.movers.get(&id) else {
            return;
        };
        let pos = mover.at(now_ms);
        let heading = mover.heading;
        self.rear.actor = Some(id);
        self.rear.position = pos;
        self.rear.vel = [0.0, 0.0];
        self.rear.heading = heading;
        self.rear.distance_m = 0.0;
        self.rear.started_ms = now_ms;
        self.rear.stopped_ms = None;
        self.rear.speed_m_s = 0.0;
        self.rear.last_ms = now_ms;
        let mut pose = self.camera.pose();
        pose.target = [pos[0], pos[1] + 1.35, pos[2]];
        pose.yaw = heading + std::f32::consts::PI;
        pose.pitch = 0.26;
        pose.distance_m = 3.8;
        self.camera.set_pose(pose);
    }

    pub(super) fn toggle_rear_control(&mut self, now_ms: f64) {
        if self.rear.active {
            if let Some(prev) = self.rear.actor.as_deref() {
                self.models.set_crouching(prev, false);
            }
            self.rear.active = false;
            self.rear.crouching = false;
            self.rear.keys = [false; 6];
            self.rear.speed_m_s = 0.0;
            if let Some(controls) = &self.camera_controls {
                controls.rear.set(false);
            }
            self.hud
                .set_inspect(self.inspecting.then_some(INSPECT_HINT));
            return;
        }
        let chosen = match self.director.focus() {
            Focus::Combatant(id) if self.movers.contains_key(id) => Some(id.clone()),
            _ => self.battle.as_ref().and_then(|battle| {
                battle
                    .combatants
                    .iter()
                    .find(|c| {
                        c.side == Side::Heroes
                            && c.hit_points > 0
                            && self.movers.contains_key(&c.id)
                    })
                    .or_else(|| {
                        battle
                            .combatants
                            .iter()
                            .find(|c| c.hit_points > 0 && self.movers.contains_key(&c.id))
                    })
                    .map(|c| c.id.clone())
            }),
        };
        let Some(id) = chosen else {
            return;
        };
        self.rear.active = true;
        self.rear.crouching = false;
        self.rear.keys = [false; 6];
        self.bind_rear_actor(id, now_ms);
        self.director.manual(self.camera_ms);
        if let Some(controls) = &self.camera_controls {
            controls.rear.set(true);
        }
        self.hud.set_inspect(Some(REAR_CONTROL_HINT));
    }

    pub(super) fn step_rear_control(&mut self, now_ms: f64) {
        if !self.rear.active {
            return;
        }
        let dt = ((now_ms - self.rear.last_ms) * 0.001).clamp(0.0, 0.1) as f32;
        self.rear.last_ms = now_ms;
        if dt <= 0.0 {
            return;
        }
        let acting = self
            .rear
            .actor
            .as_deref()
            .is_some_and(|id| self.models.is_acting(id, now_ms));
        let fwd_input = f32::from(self.rear.keys[0]) - f32::from(self.rear.keys[1]);
        let right_input = f32::from(self.rear.keys[3]) - f32::from(self.rear.keys[2]);
        self.rear.crouching = self.rear.keys[5];
        self.rear.sprinting = self.rear.keys[4] && !self.rear.crouching;
        if let Some(id) = self.rear.actor.as_deref() {
            self.models.set_crouching(id, self.rear.crouching);
        }
        let mag = fwd_input.hypot(right_input);
        let base_speed = if self.rear.crouching {
            1.45
        } else if self.rear.sprinting {
            4.8
        } else {
            2.4
        };
        // Keep natural combat footing speed while swinging/blocking so the upper-body layer
        // plays cleanly over the grounded lower-body stride.
        let max_speed = if acting {
            base_speed * 0.72
        } else {
            base_speed
        };
        let (target_vx, target_vz) = if mag > 0.01 {
            let yaw = self.camera.pose().yaw;
            let (sin_y, cos_y) = yaw.sin_cos();
            let forward = [-sin_y, -cos_y];
            let right = [cos_y, -sin_y];
            let dir_x = (forward[0] * fwd_input + right[0] * right_input) / mag;
            let dir_z = (forward[1] * fwd_input + right[1] * right_input) / mag;
            (dir_x * max_speed, dir_z * max_speed)
        } else {
            (0.0, 0.0)
        };
        // Exponential velocity smoothing: crisp acceleration, natural deceleration into stop.
        let rate = if mag > 0.01 { 12.0 } else { 7.5 };
        let vel_alpha = 1.0 - (-rate * dt).exp();
        self.rear.vel[0] += (target_vx - self.rear.vel[0]) * vel_alpha;
        self.rear.vel[1] += (target_vz - self.rear.vel[1]) * vel_alpha;
        let linear_speed = self.rear.vel[0].hypot(self.rear.vel[1]);

        let mut ang_vel = 0.0_f32;
        if linear_speed > 0.08 {
            let target_heading = self.rear.vel[0].atan2(self.rear.vel[1]);
            let diff = follow::wrapped(target_heading - self.rear.heading);
            let turn_alpha = 1.0 - (-8.5 * dt).exp();
            let step_rad = diff * turn_alpha;
            self.rear.heading = follow::wrapped(self.rear.heading + step_rad);
            ang_vel = (step_rad / dt).abs();
        }

        let nx = self.rear.position[0] + self.rear.vel[0] * dt;
        let nz = self.rear.position[2] + self.rear.vel[1] * dt;
        let ny = self
            .battle
            .as_ref()
            .and_then(|battle| crate::dice_floor::surface(&battle.grid, nx, nz))
            .unwrap_or(self.rear.position[1]);
        self.rear.position = [nx, ny, nz];

        // Couple angular turn rate into effective stride distance so sharp turns step the boots
        // through the foot-placement gait rather than sliding them in place.
        let effective_speed = linear_speed.max(ang_vel * 0.65);
        if effective_speed > 0.12 {
            if self.rear.speed_m_s <= 0.12 {
                self.rear.started_ms = now_ms;
            }
            self.rear.stopped_ms = None;
            self.rear.speed_m_s = effective_speed;
            self.rear.distance_m += effective_speed * dt;
        } else {
            if self.rear.speed_m_s > 0.12 {
                self.rear.stopped_ms = Some(now_ms);
            }
            self.rear.vel = [0.0, 0.0];
            self.rear.speed_m_s = 0.0;
        }
    }

    pub(super) fn update_rear_camera(&mut self, now_ms: f64, lowest_eye_m: f32) {
        let mut pose = self.camera.pose();
        let eye_h = if self.rear.crouching { 1.02 } else { 1.35 };
        let goal = [
            self.rear.position[0],
            self.rear.position[1] + eye_h,
            self.rear.position[2],
        ];
        let blend = 0.22_f32;
        for i in 0..3 {
            pose.target[i] += (goal[i] - pose.target[i]) * blend;
        }
        if self.drag.is_none()
            && self.rear.speed_m_s > 0.05
            && self.rear.keys[0]
            && !self.rear.keys[1]
        {
            let behind = self.rear.heading + std::f32::consts::PI;
            let diff = follow::wrapped(behind - pose.yaw);
            pose.yaw += diff * 0.06;
        }
        let _ = now_ms;
        self.camera.set_pose(pose);
        self.camera.set_lowest_eye(lowest_eye_m);
    }

    fn press(&mut self, event: &PointerEvent) {
        let drag = match event.button() {
            0 => Drag::Orbit,
            1 | 2 => Drag::Pan,
            _ => return,
        };
        // Capture keeps the drag when the pointer leaves the canvas; without it the drag still
        // works.
        let _ = self.canvas.set_pointer_capture(event.pointer_id());
        self.drag = Some((
            drag,
            event.client_x() as f32,
            event.client_y() as f32,
            false,
        ));
    }

    fn release_pointer(&mut self, event: &PointerEvent) {
        let was_drag = self.drag.take();
        if self.rear.active
            && let Some(actor) = self.rear.actor.clone()
            && was_drag.is_none_or(|(_, _, _, moved)| !moved)
        {
            let play_ms = self.pause.play_ms(self.now_ms());
            let action = match event.button() {
                0 => Some(crate::models::AnimState::Melee),
                2 => Some(crate::models::AnimState::Parry),
                _ => None,
            };
            if let Some(state) = action {
                self.models.trigger_act(&actor, state, play_ms);
            }
        }
    }

    fn pointer_moved(&mut self, event: &PointerEvent) {
        self.pointer = Some([event.offset_x() as f32, event.offset_y() as f32]);
        let Some((drag, x, y, moving)) = self.drag else {
            return;
        };
        let (to_x, to_y) = (event.client_x() as f32, event.client_y() as f32);
        let (dx, dy) = (to_x - x, to_y - y);
        if !moving && dx.abs().max(dy.abs()) < DRAG_START_PX {
            return;
        }
        match drag {
            Drag::Orbit => self.camera.orbit(dx, dy),
            Drag::Pan => self.camera.pan(dx, dy, self.canvas.client_height() as f32),
        }
        // A Shift-drag only turns the camera; the follow keeps its framing.
        if !(drag == Drag::Orbit && event.shift_key()) {
            self.director.manual(self.camera_ms);
        }
        self.drag = Some((drag, to_x, to_y, true));
    }
}

/// Registers `handler` for `kind` on `target`, with the app reached weakly so the listeners do not
/// keep it alive on their own.
fn on(
    app: &Rc<RefCell<App>>,
    target: &EventTarget,
    kind: &str,
    passive: bool,
    handler: fn(&mut App, &web_sys::Event),
) -> Result<(), String> {
    let weak: Weak<RefCell<App>> = Rc::downgrade(app);
    let listener = Closure::<dyn FnMut(web_sys::Event)>::new(move |event: web_sys::Event| {
        if let Some(app) = weak.upgrade() {
            handler(&mut app.borrow_mut(), &event);
        }
    });
    let options = AddEventListenerOptions::new();
    options.set_passive(passive);
    target
        .add_event_listener_with_callback_and_add_event_listener_options(
            kind,
            listener.as_ref().unchecked_ref(),
            &options,
        )
        .map_err(|_| format!("the page refused the {kind} listener"))?;
    app.borrow_mut().listeners.push(listener);
    Ok(())
}

pub(super) fn listen(
    app: &Rc<RefCell<App>>,
    canvas: &HtmlCanvasElement,
    window: &Window,
) -> Result<(), String> {
    on(app, window, "keydown", false, |app, event| {
        crate::wake_lock::on_user_gesture();
        if let Some(event) = event.dyn_ref::<KeyboardEvent>() {
            app.key(event);
        }
    })?;
    on(app, window, "keyup", true, |app, event| {
        if let Some(event) = event.dyn_ref::<KeyboardEvent>() {
            app.key_up(event);
        }
    })?;
    on(app, window, "blur", true, |app, _| {
        app.rear.keys = [false; 6];
        app.rear.crouching = false;
        app.rear.speed_m_s = 0.0;
    })?;
    on(app, canvas, "pointerdown", true, |app, event| {
        crate::wake_lock::on_user_gesture();
        if let Some(event) = event.dyn_ref::<PointerEvent>() {
            app.press(event);
        }
    })?;
    on(app, canvas, "pointermove", true, |app, event| {
        if let Some(event) = event.dyn_ref::<PointerEvent>() {
            app.pointer_moved(event);
        }
    })?;
    for kind in ["pointerup", "pointercancel"] {
        on(app, canvas, kind, true, |app, event| {
            if let Some(event) = event.dyn_ref::<PointerEvent>() {
                app.release_pointer(event);
            } else {
                app.drag = None;
            }
        })?;
    }
    on(app, canvas, "wheel", false, |app, event| {
        if let Some(event) = event.dyn_ref::<WheelEvent>() {
            event.prevent_default();
            app.camera.zoom(event.delta_y() as f32);
            let now_ms = app.camera_ms;
            app.director.manual(now_ms);
        }
    })?;
    on(app, window, "message", true, |app, event| {
        let Some(msg) = event.dyn_ref::<web_sys::MessageEvent>() else {
            return;
        };
        let Ok(own_origin) = app.window.location().origin() else {
            return;
        };
        if msg.origin() != own_origin {
            return;
        }
        if let Some(text) = msg.data().as_string() {
            if let Some(raw_fps) = text.strip_prefix("df:fps:")
                && let Some(lock) = FrameLock::from_key(raw_fps)
            {
                app.set_lock(lock);
            } else if let Some(raw_res) = text.strip_prefix("df:res:") {
                app.set_render_resolution(crate::battle_cast::RenderResolution::from_key(raw_res));
            } else if let Some(raw_cam) = text.strip_prefix("df:cam:") {
                let locked = matches!(
                    raw_cam.trim().to_ascii_lowercase().as_str(),
                    "battlefield" | "overview" | "tactical" | "wide"
                );
                app.director.set_battlefield_view(locked, app.camera_ms);
            }
        }
    })?;
    on(app, canvas, "contextmenu", false, |_, event| {
        event.prevent_default()
    })
}
