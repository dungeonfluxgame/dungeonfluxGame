//! Animation-frame scheduler, per-frame GPU rendering pipeline, pause visual dimming,
//! spatialized battle audio, and FPS reporting.

use std::cell::RefCell;
use std::rc::Rc;

use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use web_sys::Window;

use crate::audio_cues::Anchor;
use crate::camera::{CameraFrame, FIELD_OF_VIEW};
use crate::dice_stage::BattleThrow;
use crate::director::Focus;
use crate::focus::MAX_FIGURES;
use crate::follow::{self, Subject};
use crate::grid_glow::Hold;
use crate::hud::show_message;
use crate::motion_blur::Exposure;
use crate::pacing::Due;
use crate::patina::{self, PatinaFrame};
use crate::pause::DemoStart;
use crate::post::{Finish, Source};
use crate::vfx_stage::{DrawTargets, LogClock};
use crate::view_cut;
use crate::wire::{GradeSettings, TiltShiftSettings};

use super::{App, IN_THE_WAY_FADE, TARGET_KEY, canvas_size};

/// How much a whole pause greys (share of saturation taken), darkens (in stops) and blurs (in
/// screen pixels) the battle under its screen.
const PAUSE_GREY: f32 = 0.75;
const PAUSE_DARKEN_EV: f32 = 1.1;
const PAUSE_BLUR_PX: f32 = 5.0;

/// `grade` greyed and darkened by `paused` (0 to 1) of a pause.
fn paused_grade(grade: &GradeSettings, paused: f32) -> GradeSettings {
    GradeSettings {
        saturation: grade.saturation * (1.0 - PAUSE_GREY * paused),
        vibrance: grade.vibrance * (1.0 - PAUSE_GREY * paused),
        exposure_ev: grade.exposure_ev - PAUSE_DARKEN_EV * paused,
        ..*grade
    }
}

/// `tilt` softened over the whole screen by `paused` (0 to 1) of a pause.
fn paused_tilt(tilt: &TiltShiftSettings, paused: f32) -> TiltShiftSettings {
    if paused <= 0.0 {
        return *tilt;
    }
    let band = if tilt.enabled { tilt.height } else { 0.0 };
    TiltShiftSettings {
        enabled: true,
        height: band * (1.0 - paused),
        feather: if tilt.enabled { tilt.feather } else { 0.0001 },
        blur_px: (if tilt.enabled { tilt.blur_px } else { 0.0 }).max(PAUSE_BLUR_PX * paused),
        ..*tilt
    }
}

impl App {
    /// An animation-frame tick: renders when the frame-rate lock's deadline is reached, and
    /// does no GPU work otherwise.
    fn tick(&mut self, now_ms: f64) -> Result<(), String> {
        let tick_start_ms = self.window.performance().map(|clock| clock.now());
        let play_ms = self.pause.play_ms(now_ms);
        self.stage.set_play_clock(now_ms, play_ms);
        // HUD changes can precede the pacing decision, including on skipped ticks.
        self.review.clock(now_ms, play_ms);
        self.show_narration(play_ms);
        self.tell_landed(play_ms);
        if let Some(lock) = self.perf.take_picked() {
            self.set_lock(lock);
        }
        self.read_panel_controls(now_ms);
        self.intro
            .frame(play_ms, &mut self.director, &self.ladder, &mut self.dice);
        let Some(due) = self.pacer.due(now_ms) else {
            return Ok(());
        };
        if due.resynced {
            web_sys::console::info_1(&JsValue::from_str(&format!(
                "BATTLE paced skip count={} late_ms={:.1}",
                self.pacer.skips(),
                due.late_ms
            )));
        }
        self.frame(now_ms, due, tick_start_ms)
    }

    fn frame(&mut self, now_ms: f64, due: Due, tick_start_ms: Option<f64>) -> Result<(), String> {
        let started_ms = self.window.performance().map(|clock| clock.now());
        let (width, height, css) = canvas_size(&self.window, &self.canvas);
        let wide_shot = self
            .planned_shot
            .as_ref()
            .and_then(|p| p.take)
            .is_some_and(|t| matches!(t.name, "pass" | "establish" | "track" | "crane"));
        let (width, height) = crate::battle_cast::render_size_for_target(
            width,
            height,
            self.render_resolution,
            self.movers.len(),
            self.pacer.lock(),
            self.native_resolution,
            wide_shot,
        );
        if (self.canvas.width(), self.canvas.height()) != (width, height) {
            self.canvas.set_width(width);
            self.canvas.set_height(height);
        }
        self.gpu.resize(width, height);
        let (width, height) = (self.gpu.config.width, self.gpu.config.height);
        // Figures, effects and the follow run on the stage's clock, which a hit-stop or a death
        // beat slows (`cinema`) and a pause stops (`pause`); the frame pacing and the motion blur
        // keep the page's, and idle figures breathe on through a pause.
        let play_ms = self.pause.play_ms(now_ms);
        self.stage.set_play_clock(now_ms, play_ms);
        let breath_ms = self.pause.breath_ms(now_ms);
        self.models.set_breath(breath_ms, self.pause.paused());
        self.stage.set_breath(breath_ms);
        let stage_ms = self
            .cinema
            .advance(play_ms, &mut self.director, &mut self.stage);
        self.stage.set_stage_clock(now_ms, stage_ms);
        self.camera_ms = stage_ms;
        let attack = self.dice.attack_sequence();
        self.exchange.advance(stage_ms, attack);
        let reacting = self.cinema.reacting();
        // Preserve an existing matte across the roll handoff. Keep
        // target selection tied to the actual attack card above.
        let continuing = self.letterboxed
            && self
                .exchange
                .continues_roll(stage_ms, attack.or_else(|| self.dice.damage_source()));
        self.drive_camera(stage_ms, width as f32 / height.max(1) as f32, css);
        let dramatic_take = self
            .planned_shot
            .as_ref()
            .and_then(|p| p.take)
            .is_some_and(|t| {
                matches!(
                    t.name,
                    "low"
                        | "cross"
                        | "cross_crit"
                        | "ots_crit"
                        | "profile_crit"
                        | "duel"
                        | "counter"
                        | "shoulder"
                        | "second_cut"
                        | "profile"
                        | "parry"
                        | "engage"
                        | "answer"
                        | "pass"
                        | "receive"
                        | "landing"
                        | "crane"
                )
            });
        let letterbox = (reacting || continuing || self.exchange.letterbox(stage_ms))
            && dramatic_take
            && self.gallery.is_none()
            && !self.intro.is_playing()
            && self
                .battle
                .as_ref()
                .is_some_and(|b| !b.paused && (b.phase == "running" || reacting));
        if self.letterboxed != letterbox
            && let Some(body) = self.window.document().and_then(|doc| doc.body())
        {
            let _ = body
                .class_list()
                .toggle_with_force("hero-impact", letterbox);
            self.letterboxed = letterbox;
        }
        self.follow_view_cut(stage_ms);
        self.play_gallery(stage_ms);
        // A dice moment keeps the two-shot: the throw shares the battlefield camera.
        let clear = matches!(self.grid_hold(), Hold::Clear | Hold::Dice);
        let directed = self
            .planned_shot
            .as_ref()
            .is_some_and(|plan| plan.take.is_some());
        let camera = self
            .cinema
            .film(self.camera.frame(width, height), clear, directed);
        self.measure_camera(&camera, css, stage_ms);
        self.publish_camera(&camera, stage_ms);
        self.splats.update(&camera, (now_ms / 1000.0) as f32);
        let texture = match self.gpu.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(texture)
            | wgpu::CurrentSurfaceTexture::Suboptimal(texture) => texture,
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Outdated => {
                self.gpu
                    .surface
                    .configure(&self.gpu.device, &self.gpu.config);
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Lost => {
                return Err("The WebGPU canvas was lost; reload the page.".to_owned());
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                return Err("The WebGPU canvas failed validation; reload the page.".to_owned());
            }
        };
        let color = texture.texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(self.gpu.view_format),
            ..Default::default()
        });
        self.models
            .receive(&self.gpu.device, &self.gpu.queue, stage_ms);
        self.scene_fx
            .begin(&self.gpu.device, stage_ms, self.movers.len(), &camera);
        if self.wildlife.ready(self.intro.before_call())
            && let Some(battle) = &self.battle
            && self.gallery.is_none()
        {
            let feet: Vec<_> = battle
                .combatants
                .iter()
                .filter_map(|actor| {
                    let at = self.movers.get(&actor.id)?.at(stage_ms);
                    let radius = f32::from(actor.size.squares()) * battle.grid.square_m * 0.38;
                    Some((df_rig::Vec3::from_array(at), radius))
                })
                .collect();
            // The lens can still be tight on the last portrait at the call.
            // Choose routes in the overview that will reveal them.
            let (view, fov) = self
                .planned_shot
                .as_ref()
                .filter(|_| matches!(self.director.current(stage_ms), Focus::Battle))
                .map_or((self.camera.pose(), self.camera.fov), |shot| {
                    (shot.pose, FIELD_OF_VIEW)
                });
            let calls = self.wildlife.scatter(
                stage_ms,
                &battle.grid,
                &feet,
                view,
                [fov, css.0 / css.1.max(1.)],
            );
            if let Some(audio) = &mut self.audio {
                audio.scatter(calls);
            }
        }
        let pose_start = self.review.enabled.then(|| self.now_ms());
        let anchors = self.place_figures(stage_ms);
        let pose_cost = pose_start.map_or(0., |start| self.now_ms() - start);
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        self.perf.begin_gpu(&self.gpu.device, &mut encoder, now_ms);
        let cutaway = self.cutaway.as_ref().filter(|_| self.cutaway_on);
        let focus_m = (!matches!(self.director.focus(), Focus::Free))
            .then_some(self.camera.pose().distance_m);
        self.splats.set_view_cut(
            self.view_cut
                .shown()
                .map(|cut| view_cut::ViewCut { focus_m, ..*cut }),
        );
        let pictures = self
            .post
            .pictures(&self.gpu.device, width, height, &self.gpu.depth);
        let velocity = self.motion_blur.velocity_target(
            &self.gpu.device,
            (width, height),
            &self.gpu.depth,
            &pictures.scene,
        );
        self.splats.draw(
            &self.gpu.queue,
            &mut encoder,
            &pictures.scene,
            &self.gpu.depth,
            &camera,
            cutaway,
        );
        self.perf.mark_gpu(&mut encoder, "splats");
        self.scene_fx.prepare(
            &self.gpu,
            &mut encoder,
            &pictures.scene,
            &camera,
            &self.models,
            &self.overlay,
            self.movers.values().map(|m| m.at(stage_ms)),
        );
        self.perf.mark_gpu(&mut encoder, "cloth and shadows");
        let view_projection = camera.view_projection();
        let (previous, elapsed_ms) = self
            .previous_view
            .map_or((view_projection, 0.0), |(matrix, at_ms)| {
                (matrix, now_ms - at_ms)
            });
        self.previous_view = Some((view_projection, now_ms));
        // A long capture or frame hitch must not turn an entire camera move
        // into one exposure. Bound a directed shot to a 30 fps shutter interval.
        let interval = self.pacer.lock().interval_ms();
        let exposure_interval = if focus_m.is_some() {
            Some(interval.unwrap_or(1000. / 30.).min(1000. / 30.))
        } else {
            interval
        };
        // Let the viewer see the contact silhouette, then ease back to the
        // normal shutter during recovery. The rest of the swing keeps its trail.
        let clarity = self.exchange.contact().map_or(1., |(_, impact)| {
            let offset = (stage_ms - impact) as f32;
            let long_step = self
                .planned_shot
                .as_ref()
                .and_then(|shot| shot.take)
                .is_some_and(|take| take.unequal_pair());
            let t = if offset > 0. && long_step {
                // A long return can traverse several metres. Retain
                // the contact shutter while the first boot changes support.
                (offset - 320.) / 740.
            } else if offset > 0. {
                (offset - 125.) / 385.
            } else {
                // Resolve the turning shaft through the overhead wind-up.
                // The separate tip ribbon still records the travel.
                (-offset - 65.) / 320.
            }
            .clamp(0., 1.);
            let open = if offset < 0. && offset > -780. && self.exchange.release().is_none() {
                0.48 + 0.52 * ((-offset - 550.) / 230.).clamp(0., 1.)
            } else {
                1.
            };
            0.14 + (open - 0.14) * t * t * (3. - 2. * t)
        });
        // Keep the standing silhouette legible behind the falling
        // subject while the strike animation returns to its guard.
        let clarity = if self
            .planned_shot
            .as_ref()
            .is_some_and(|s| s.fall_partner.is_some())
        {
            clarity.min(0.32)
        } else {
            clarity
        };
        // Capture the fast cross-body wind-up clearly in a tight draw.
        // The bolt integrates its own exposure independently of actor blur.
        let clarity = self.exchange.release().map_or(clarity, |(_, release)| {
            let phase = ((stage_ms - release + 165.).abs() as f32 - 184.) / 163.;
            let t = phase.clamp(0., 1.);
            clarity.min(0.18 + 0.82 * t * t * (3. - 2. * t))
        });
        let exposure = Exposure {
            frame: &camera,
            previous: &previous,
            share: self.shutter.exposure_share(exposure_interval, elapsed_ms)
                * clarity
                * if focus_m.is_some() {
                    camera.pan_exposure(&previous) * 0.65
                } else {
                    1.
                },
            samples: self.shutter.samples,
            show_velocity: self.shutter.show_velocity,
        };
        let blurring = self.shutter.active()
            && self
                .motion_blur
                .write_velocity(&self.gpu.queue, &mut encoder, &exposure);
        self.overlay.set_camera(&self.gpu.queue, &camera, &previous);
        self.overlay.draw_figures(
            &mut encoder,
            &pictures.scene,
            &velocity,
            &self.gpu.depth,
            !blurring,
            self.battle
                .as_ref()
                .and_then(|b| b.scene.as_ref())
                .is_some_and(|s| s.outdoors),
        );
        self.perf.mark_gpu(&mut encoder, "figures");
        let targets = DrawTargets {
            colour: &pictures.scene,
            velocity: &velocity,
            depth: &self.gpu.depth,
        };
        self.pbr_env_gen = self.splats.sync_pbr_environment(
            self.pbr_env_gen,
            |cubemap, exposure, rotation_deg| {
                self.models
                    .set_pbr_cubemap(&self.gpu.queue, cubemap, exposure, rotation_deg);
            },
        );
        self.models
            .set_camera(&self.gpu.queue, &camera, &previous, stage_ms);
        self.models.draw(&mut encoder, &targets);
        self.scene_fx
            .draw(&self.gpu, &mut encoder, &targets, &camera, &previous);
        self.perf.mark_gpu(&mut encoder, "models");
        let models = &self.models;
        let stage = &self.stage;
        self.dice.draw_battle(
            &self.gpu,
            &mut encoder,
            BattleThrow {
                fall_insert: self
                    .planned_shot
                    .as_ref()
                    .and_then(|p| p.take)
                    .is_some_and(|t| t.name == "landing"),
                targets: &targets,
                camera: &camera,
                css: [css.0, css.1],
                grid: self.battle.as_ref().map(|battle| &battle.grid),
                // Compute the contact view only when a new throw latches.
                // The landing stays fixed in world space across the dolly.
                contact_view: &|kind| {
                    let plan = self.planned_shot.as_ref()?;
                    let take = plan.take?;
                    let at = plan.contact_ms?;
                    let attack = kind == crate::dice_roll::RollKind::Attack;
                    let Subject::TwoShot { actor, target } = self.camera_shot.as_ref()?.subject
                    else {
                        return None;
                    };
                    if let Some(framing) = plan.receive {
                        let mut lens = self.camera;
                        lens.set_pose(framing);
                        lens.fov = follow::Coverage::Receive.take().opening_fov(0.);
                        return Some(lens.frame(camera.width, camera.height));
                    }
                    let weapon = match take.name {
                        "engage" | "answer" | "cross" | "counter" | "shoulder" | "second_cut"
                        | "low" | "profile" | "duel" => {
                            let (seq, _) = self.exchange.contact()?;
                            let line = self.battle.as_ref()?.feed.iter().find(|l| l.seq == seq)?;
                            crate::weapons::srd_weapon_spec(line.cue.as_ref()?.attack.as_deref()?)?
                                .class
                        }
                        _ if take.unequal_pair() || take.name == "parry" => {
                            df_rig::WeaponClass::Polearm
                        }
                        _ => return None,
                    };
                    let horizon = if matches!(
                        take.name,
                        "answer" | "engage" | "parry" | "second_cut" | "shoulder"
                    ) {
                        2200.
                    } else {
                        600.
                    };
                    if !(0.0..horizon).contains(&(at - stage_ms)) {
                        return None;
                    }
                    // The attack dice leave the screen when damage starts.
                    // Project them through the earlier lens, before the push
                    // to contact would put them behind the defender.
                    let sample = if attack && matches!(take.name, "second_cut" | "shoulder") {
                        (at - crate::dice_moment::DAMAGE_THROW_MS as f64).max(stage_ms)
                    } else {
                        at
                    };
                    let delta = ((sample - at) * 0.001) as f32;
                    let mut lens = self.camera;
                    let mut pose = plan.sample(
                        &mut lens,
                        actor.feet,
                        sample,
                        self.director.settings().glide_s,
                    );
                    if take.name == "parry" {
                        pose.balance_parry(actor, target, (lens.fov, plan.aspect));
                    } else {
                        pose.balance_melee(
                            actor,
                            target,
                            (lens.fov, plan.aspect),
                            delta,
                            Some(weapon),
                            take.name == "answer",
                        );
                        if css.0 > 820. && css.1 > 500. {
                            pose.centre_hit(
                                actor,
                                target,
                                (lens.fov, plan.aspect),
                                delta,
                                Some(weapon),
                                self.exchange.hit_pan(sample),
                            );
                        }
                    }
                    lens.set_pose(pose);
                    Some(lens.frame(camera.width, camera.height))
                },
                take: self.planned_shot.as_ref().and_then(|p| p.take),
                // The grid reservations persist through a lunge. Include the
                // posed torso's footprint as well when placing a new throw.
                feet: &|| {
                    let mut feet: Vec<_> = self
                        .battle
                        .iter()
                        .flat_map(|b| &b.combatants)
                        // An isolated close-up has already removed the
                        // surrounding ranks. Their invisible silhouettes
                        // must not crowd dice back under the visible pair.
                        .filter(|c| {
                            self.in_the_way
                                .get(&c.id)
                                .is_none_or(|&a| a > IN_THE_WAY_FADE)
                        })
                        .filter_map(|c| {
                            Some(follow::Figure {
                                feet: self.movers.get(&c.id)?.at(stage_ms),
                                height_m: Self::drawn_height(models, stage, c),
                            })
                        })
                        .collect();
                    if let Some((actor, target)) = self
                        .camera_shot
                        .as_ref()
                        .and_then(|s| s.key.strip_prefix("two_shot/actor:"))
                        .and_then(|s| s.split_once(TARGET_KEY))
                    {
                        for id in [actor, target] {
                            if let (Some(body), Some(mover)) =
                                (self.models.anchors(id), self.movers.get(id))
                            {
                                let [x, y, z] = mover.at(stage_ms);
                                if (x - body.chest[0]).hypot(z - body.chest[2]) > 0.18
                                    && let Some(c) = self
                                        .battle
                                        .as_ref()
                                        .and_then(|b| b.combatants.iter().find(|c| c.id == id))
                                {
                                    feet.push(follow::Figure {
                                        feet: [body.chest[0], y, body.chest[2]],
                                        height_m: Self::drawn_height(models, stage, c),
                                    });
                                }
                            }
                        }
                    }
                    feet
                },
                sun: self.models.pbr_environment().settings().key_direction(),
            },
            play_ms,
            now_ms,
        );
        if self.review.enabled {
            self.dice
                .review_projection(&mut self.review, [css.0, css.1], play_ms);
        }
        self.stage
            .set_camera(&self.gpu.queue, &camera, &previous, stage_ms);
        self.stage
            .set_exposure(if blurring && !self.shutter.show_velocity {
                exposure.share
            } else {
                0.0
            });
        let logged_before = self.stage.logged().len();
        let lights = self.stage.draw(
            &self.gpu.device,
            &self.gpu.queue,
            &mut encoder,
            &targets,
            stage_ms,
        );
        self.perf.mark_gpu(&mut encoder, "vfx");
        let atmo_dt_s = if self.atmo_last_ms > 0.0 {
            ((now_ms - self.atmo_last_ms) / 1000.0).clamp(0.001, 0.1) as f32
        } else {
            0.016
        };
        self.atmo_last_ms = now_ms;
        let floor_y_m = self
            .battle
            .as_ref()
            .map_or(camera.target[1] - 0.9, |b| b.grid.origin_m[1]);
        let pbr_settings = self.models.pbr_environment().settings();
        self.atmosphere.draw(
            &self.gpu.device,
            &self.gpu.queue,
            &mut encoder,
            &pictures.scene,
            &self.gpu.depth,
            &camera,
            camera.target,
            floor_y_m,
            (now_ms / 1000.0) as f32,
            atmo_dt_s,
            &pbr_settings,
            lights,
            false,
        );
        self.play_sound(&camera, css, logged_before, stage_ms, now_ms);
        self.stage.flush_log(now_ms);
        let (source, marked) = if blurring {
            self.motion_blur.draw(&mut encoder, &pictures.moved);
            self.perf.mark_gpu(&mut encoder, "motion blur");
            (Source::Moved, &pictures.moved)
        } else {
            (Source::Scene, &pictures.scene)
        };
        if !self.shutter.show_velocity {
            self.scene_fx
                .expose(&self.gpu, &mut encoder, marked, &view_projection);
        }
        self.update_effects(&camera, css, stage_ms);
        // The grid's light gathers round the acting figure.
        let focus = self
            .battle
            .as_ref()
            .and_then(|battle| battle.active.as_ref())
            .and_then(|id| self.movers.get(id))
            .map(|mover| {
                let at = mover.at(stage_ms);
                [at[0], at[2]]
            });
        self.glow.set_focus(focus, now_ms);
        let hold = self.grid_hold();
        if let Some(event) = self.glow.set_hold(hold, now_ms) {
            self.record_glow(event, LogClock::Page);
        }
        let mut glow = self.glow.uniform(now_ms);
        // Close lenses magnify the survey grid into floating crosses across
        // faces. Leave the explicit grid and inspection controls authoritative.
        if !self.inspecting
            && !self.overlay.full_lines()
            && !matches!(self.director.focus(), Focus::Free)
        {
            let portrait = self
                .planned_shot
                .as_ref()
                .is_some_and(|shot| shot.take.is_some());
            if portrait
                || self
                    .battle
                    .as_ref()
                    .is_some_and(|b| b.winner.is_some() || b.phase == "ended")
            {
                glow[2] = 0.;
            }
        }
        // A move lights only its own edges even when the cinematic lens
        // suppresses the resting survey grid. No flashes through finishers.
        let arrival =
            matches!(hold, Hold::Clear | Hold::Dice).then(|| self.glow.arrivals.sample(stage_ms));
        self.overlay
            .set_glow(&self.gpu.queue, glow, arrival.as_ref());
        self.overlay
            .draw_marks(&mut encoder, marked, &self.gpu.depth);
        self.perf.mark_gpu(&mut encoder, "marks");
        // A pause greys, darkens and softens the stilled battle under its screen, figures too.
        // Cast review keeps the simulation paused while the lens, lighting and
        // depth of field stay exactly as they would be during the fight.
        let paused = if self.cast_review {
            0.0
        } else {
            self.pause.shown(now_ms)
        };
        let (focused, centre, figures) = self.focus_tilt(&camera, css, stage_ms, now_ms);
        let mut figures = if paused > 0.0 { Vec::new() } else { figures };
        if paused <= 0.0
            && let Some(bounds) = self.dice.focus()
        {
            figures.insert(0, bounds);
            figures.truncate(MAX_FIGURES);
        }
        let grade = paused_grade(&self.cinema.grade(&self.grade), paused);
        let tilt = paused_tilt(&focused, paused);
        let pose = self.camera.pose();
        let patina_frame = PatinaFrame {
            time_s: (now_ms / 1000.0) as f32,
            pose,
            parallax: self.parallax.step(pose),
            paused,
        };
        let lens = if self.planned_shot.as_ref().is_some_and(|p| p.take.is_some())
            && self
                .tilt_controls
                .as_ref()
                .is_none_or(|panel| panel.lens.on())
            && paused <= 0.
            && !(blurring && self.shutter.show_velocity)
        {
            let mut lens = camera.depth_of_field(
                self.camera.aperture,
                self.battle.as_ref().map(|battle| &battle.grid),
                self.focal_plane(&camera, stage_ms),
            );
            if self.dice.focus().is_some() {
                lens[1][3] = 1.;
            }
            lens
        } else {
            [[0.; 4]; 2]
        };
        // The board's graphic focus band can cut a horizontal stripe
        // through the ground behind a close-up. Use optical depth alone
        // on directed shots. Keep explicit inspector settings available.
        let tilt = if lens[0][3] > 0. && !self.tilt_override && !self.dev_panels {
            TiltShiftSettings {
                enabled: false,
                ..tilt
            }
        } else {
            tilt
        };
        let finish = Finish {
            lens,
            tilt: &tilt,
            centre,
            figures: &figures,
            grade: &grade,
            raw: blurring && self.shutter.show_velocity,
            patina: patina::uniform(&self.patina, &patina_frame),
        };
        self.post
            .draw(&self.gpu.queue, &mut encoder, &color, source, &finish);
        self.perf.end_gpu(&mut encoder, "post");
        let dice_cues = self.dice.take_cues();
        if let Some(audio) = &mut self.audio {
            audio.dice(&dice_cues, now_ms, self.dice.bounce(play_ms, css.0));
        }
        self.gpu.queue.submit(Some(encoder.finish()));
        self.perf.gpu_submitted(&self.gpu.queue);
        self.gpu.queue.present(texture);
        // A clear or partially streamed frame is not the opening shot.
        if self.demo_start != DemoStart::Off
            && let Some(battle) = &self.battle
        {
            let eligible = self.gallery.is_none()
                && battle.paused
                && battle.phase == "running"
                && battle.script_error.is_none()
                && battle.winner.is_none();
            let ready = eligible && self.splats.playable();
            // A slow first decode is still making progress. Give the scan
            // the remainder of the bounded warm-up before starting the fight.
            let streaming = eligible && !ready && self.splats.streaming();
            if self
                .demo_start
                .present_stream(now_ms, eligible, ready, streaming)
            {
                self.hold_battle(false);
            }
            let preparing = self.demo_start != DemoStart::Off;
            if preparing != self.canvas.has_attribute("data-preparing") {
                if preparing {
                    let _ = self.canvas.set_attribute("data-preparing", "");
                } else {
                    let _ = self.canvas.remove_attribute("data-preparing");
                }
            }
        }
        let cpu_ms = match (started_ms, self.window.performance()) {
            (Some(started), Some(clock)) => clock.now() - started,
            _ => 0.0,
        };
        self.perf
            .presented(now_ms, due, cpu_ms, self.pacer.lock(), self.pacer.skips());
        if self.review.enabled {
            let key = self.camera_shot.as_ref().map_or("free", |s| s.key.as_str());
            let take = self
                .planned_shot
                .as_ref()
                .and_then(|p| p.take)
                .map_or("wide", |t| t.name);
            if let Some((seq, _)) = self.exchange.release()
                && let Some(at) = self.stage.missile_at(seq, stage_ms)
            {
                let [x, y] = camera.project(at, css.0, css.1).unwrap_or([-1., -1.]);
                self.review.note(
                    seq,
                    "flight",
                    format!(
                        "stage:{stage_ms:.1}/x:{:.3}/y:{:.3}/depth:{:.2}/focus:{:.2}/take:{take}",
                        x / css.0.max(1.),
                        y / css.1.max(1.),
                        camera.focus_depth(Some(at)),
                        lens[0][2]
                    ),
                );
            }
            if take == "landing"
                && let Focus::Combatant(id) = self.director.focus()
                && let Some(body) = self.models.anchors(id)
            {
                let [x, y] = camera
                    .project(body.head, css.0, css.1)
                    .unwrap_or([-1., -1.]);
                let depth = camera.focus_depth(Some(body.head));
                let coc = lens[0][3] * (1. - lens[0][2] / depth).abs();
                self.review.note(self.acted_seq, "fall_focus", format!(
                    "actor:{id}/stage:{stage_ms:.1}/x:{:.3}/y:{:.3}/depth:{depth:.4}/focus:{:.4}/\
                     coc_px:{coc:.3}",
                    x/css.0.max(1.),y/css.1.max(1.),lens[0][2]
                ));
            }
            self.review.note(
                self.acted_seq,
                "workload",
                format!(
                    "stage:{stage_ms:.1}/models:{}/visible:{}/cloth:{}/pose_ms:{pose_cost:.2}",
                    self.models.drawn_count(),
                    self.models.visible_count(),
                    self.scene_fx.active_cloth()
                ),
            );
            let arrive_gap_ms = tick_start_ms.map_or(0.0, |s| (s - now_ms).max(0.0));
            let pre_pacer_ms = match (tick_start_ms, started_ms) {
                (Some(t0), Some(t1)) => (t1 - t0).max(0.0),
                _ => 0.0,
            };
            if due.late_ms >= 80.0 || arrive_gap_ms >= 40.0 {
                let late_ms = due.late_ms;
                self.review.note(
                    self.acted_seq,
                    "stall",
                    format!(
                        "stage:{stage_ms:.1}/arrive_gap:{arrive_gap_ms:.1}/\
                         pre:{pre_pacer_ms:.1}/cpu:{cpu_ms:.1}/\
                         pose:{pose_cost:.2}/late:{late_ms:.1}/take:{take}"
                    ),
                );
            }
            self.review.frame(crate::review::Frame {
                seq: if key.starts_with("two_shot/") {
                    self.exchange.contact().map_or(self.acted_seq, |c| c.0)
                } else {
                    self.acted_seq
                },
                stage: stage_ms,
                cpu: cpu_ms,
                submit: self.now_ms(),
                late: due.late_ms,
                skips: self.pacer.skips(),
                fps: self.pacer.lock().key(),
                bars: self.letterboxed,
                sound: if self.muted {
                    "muted"
                } else {
                    self.audio.as_ref().map_or("off", |a| a.review_state())
                },
                take,
                key,
                eye: camera.eye,
                aim: camera.target,
                mm: 10.125 * camera.projection[5],
                aperture: self.camera.aperture,
                focus: lens[0][2],
            });
            self.review.flush(&self.level.id);
        }
        let frame_log = self
            .perf
            .log_entries(now_ms, cpu_ms, self.models.drawn_count());
        if !frame_log.is_empty() {
            self.stage.record(frame_log, LogClock::Page);
        }
        // The two-shot's target (its key's `/target:<id>`), whose plate always shows.
        let target = self
            .camera_shot
            .as_ref()
            .and_then(|shot| shot.key.split_once(TARGET_KEY))
            .map(|(_, id)| id);
        self.hud.frame_fall(self.director.filming_fall());
        self.hud.set_target(target);
        let route = self
            .camera_shot
            .as_ref()
            .and_then(|shot| shot.key.strip_prefix("move/actor:"))
            .and_then(|id| self.movers.get(id))
            .filter(|m| (m.walk.finished_ms() - stage_ms).abs() < 870.)
            .map_or(&[][..], |m| m.walk.route());
        let mut occupied = self
            .hud
            .place_labels(&camera, css.0, css.1, &anchors, route);
        // Keep numbers alongside the reacting face, even as the lens moves
        // and the label slides out of its way.
        let receiving = self
            .planned_shot
            .as_ref()
            .and_then(|shot| shot.take)
            .is_some_and(|take| {
                matches!(take.name, "receive" | "pass" | "landing")
                    || (take.impact_strength() > 0. && self.exchange.contact().is_some())
            });
        if self.letterboxed && css.0 > 820. && css.1 > 500. && css.0 / css.1 >= 4. / 3. {
            occupied.push([0., 0., css.0, css.1 * 0.09]);
            occupied.push([0., css.1 * 0.91, css.0, css.1 * 0.09]);
        } else if receiving {
            occupied.push([css.0 * 0.77, 0., css.0 * 0.23, css.1]);
            occupied.push([css.0 * 0.39, 0., css.0 * 0.22, css.1 * 0.11]);
        }
        let acting = self.battle.as_ref().and_then(|b| b.active.as_deref());
        let casualty_id = match self.director.focus() {
            Focus::Combatant(id) if self.director.filming_fall() => Some(id.as_str()),
            _ => None,
        };
        // A lethal hit removes the defender's nameplate immediately.
        // Keep protecting the moving face until the reaction shot ends.
        for id in anchors
            .keys()
            .map(String::as_str)
            .chain(casualty_id)
            .chain(target.filter(|id| receiving && !anchors.contains_key(*id)))
            .chain(acting.filter(|id| receiving && !anchors.contains_key(*id)))
        {
            if let Some(body) = self.models.anchors(id)
                && let Some([x, y]) = camera.project(body.head, css.0, css.1)
            {
                let r = camera
                    .project(body.chest, css.0, css.1)
                    .map_or(22., |[cx, cy]| (cx - x).hypot(cy - y) * 0.74)
                    .clamp(16., css.1.max(200.) * 0.105);
                // A strapped prop can extend above the crown in a
                // profile close-up. Protect that silhouette during recoil.
                let crown = if receiving && r > css.1 * 0.065 {
                    2.05
                } else {
                    1.45
                };
                occupied.push([x - r, y - r * crown, 2. * r, (crown + 1.) * r]);
                if receiving && let Some([cx, cy]) = camera.project(body.chest, css.0, css.1) {
                    let half_width = (1.7 * r).max(css.1 * 0.12);
                    let depth = (cy - y).abs().max(r).max(css.1 * 0.115);
                    // The impact is often below the chest on a tall model.
                    // Reserve the full shoulder-to-belt span, not only the face.
                    occupied.push([cx - half_width, cy - depth, 2. * half_width, 2.65 * depth]);
                }
            }
        }
        let landing = self
            .planned_shot
            .as_ref()
            .and_then(|p| p.take)
            .is_some_and(|t| t.name == "landing");
        self.cinema.place(&camera, css, stage_ms, &occupied, |id| {
            let fell = landing && casualty_id == Some(id);
            if !fell && !receiving {
                return None;
            }
            self.models.anchors(id).map(|body| (body.head, fell))
        });
        self.show_pause(now_ms);
        self.count_frame(now_ms);
        Ok(())
    }

    /// Plays the sounds of the effect parts this frame started (the stage's log past
    /// `logged_before`) and the sounds now due, each placed in stereo where `camera` shows it.
    fn play_sound(
        &mut self,
        camera: &CameraFrame,
        css: (f32, f32),
        logged_before: usize,
        stage_ms: f64,
        now_ms: f64,
    ) {
        let impacts = std::mem::take(&mut self.models.gear_impacts);
        let body_impacts = std::mem::take(&mut self.models.body_impacts);
        let Some(audio) = &mut self.audio else {
            return;
        };
        if !impacts.is_empty() {
            audio.scatter(impacts.into_iter().map(|hit| hit.play(stage_ms)).collect());
        }
        if !body_impacts.is_empty() {
            audio.scatter(
                body_impacts
                    .into_iter()
                    .map(|(cause, pt)| crate::audio_cues::Play {
                        sound: "body_fall".to_owned(),
                        at_ms: stage_ms,
                        anchor: Anchor::Point(pt),
                        gain_db: 0.0,
                        seq: None,
                        cause,
                        visual: true,
                    })
                    .collect(),
            );
        }
        // The music's battle-start stinger waits for the opening's call for initiative.
        audio.hold_battle_start(self.intro.before_call());
        let parts = self.stage.logged().get(logged_before..).unwrap_or_default();
        let (width, height) = css;
        let figures = &self.figures_drawn;
        let pan_of = |anchor: &Anchor| {
            let point = match anchor {
                Anchor::Pan(pan) => return Some(*pan),
                Anchor::Point(point) => *point,
                Anchor::Combatant(id) => figures.get(id)?.0,
            };
            let seen = camera.project(point, width, height)?;
            Some((seen[0] / width.max(1.0) * 2.0 - 1.0).clamp(-1.0, 1.0))
        };
        audio.frame(stage_ms, now_ms, parts, &pan_of);
    }

    fn count_frame(&mut self, now_ms: f64) {
        self.frames += 1;
        let elapsed_ms = now_ms - self.frames_since_ms;
        if elapsed_ms >= 500.0 {
            self.frames_per_second = (f64::from(self.frames) * 1000.0 / elapsed_ms) as f32;
            self.frames = 0;
            self.frames_since_ms = now_ms;
            self.hud.set_stats(
                self.splats.resident_splats(),
                self.level.splats,
                self.frames_per_second,
            );
        }
    }
}

/// Runs `App::tick` on every animation frame. The frame callback holds itself, so the loop lives
/// as long as the page; a frame error stops it and shows the error.
pub(super) fn start_frames(app: Rc<RefCell<App>>, window: &Window) -> Result<(), String> {
    type FrameLoop = Rc<RefCell<Option<Closure<dyn FnMut(f64)>>>>;
    let next: FrameLoop = Rc::new(RefCell::new(None));
    let first = Rc::clone(&next);
    let frame_window = window.clone();
    *first.borrow_mut() = Some(Closure::<dyn FnMut(f64)>::new(move |now_ms: f64| {
        let result = app.borrow_mut().tick(now_ms);
        if let Err(problem) = result {
            if let Some(document) = frame_window.document() {
                show_message(&document, &problem);
            }
            next.borrow_mut().take();
            return;
        }
        if let Some(callback) = next.borrow().as_ref() {
            // A refused request ends the loop; the last frame stays on screen.
            let _ = frame_window.request_animation_frame(callback.as_ref().unchecked_ref());
        }
    }));
    let callback = first.borrow();
    let callback = callback.as_ref().ok_or("the frame loop was not made")?;
    window
        .request_animation_frame(callback.as_ref().unchecked_ref())
        .map_err(|_| "the page refused animation frames".to_owned())?;
    Ok(())
}
