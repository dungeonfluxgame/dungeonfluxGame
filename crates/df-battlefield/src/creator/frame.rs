//! Per-frame render loop and `requestAnimationFrame` driver for the Character Creator.

use std::cell::RefCell;
use std::rc::Rc;

use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::Closure;
use web_sys::Window;

use crate::app::canvas_size;
use crate::atmosphere::AtmosphereSettings;
use crate::cloth_mesh::BodyRigFrame;
use crate::cloth_stage::ClothStage;
use crate::patina::{self, PatinaFrame};
use crate::post::{Finish, Source};
use crate::splat::Cutaway;
use crate::vfx_stage::DrawTargets;
use crate::view_cut::{CutHole, FLOOR_KEPT_M, MAX_HOLES, ViewCut};
use crate::wire::TiltShiftSettings;

use super::dom::{get_input, set_status, set_text, show_error};
use super::{CreatorApp, swing};

impl CreatorApp {
    fn tick(&mut self, now_ms: f64) -> Result<(), String> {
        if self.document.hidden() {
            return Ok(());
        }
        let Some(elapsed_ms) = self.timing.begin(now_ms) else {
            return Ok(());
        };
        // Keep the existing safety ceiling for discontinuities.
        let dt_ms = elapsed_ms.min(100.0);
        let dt_s = (dt_ms / 1000.0) as f32;

        // 1. Poll async NeDO weights load
        if let Some(result) = self.weights_inbox.borrow_mut().take() {
            match result {
                Ok(weights) => {
                    self.cloth.set_weights(&self.gpu.device, &weights);
                    self.cloth_dirty = true;
                    set_status(
                        &self.document,
                        "NeDO WebGPU weights ready (width=96, fp16 coalesced)",
                        false,
                    );
                }
                Err(err) => {
                    set_status(&self.document, &format!("NeDO weights failed: {err}"), true);
                }
            }
        }

        // 2. Poll async level switch
        if let Some((idx, result)) = self.splat_loading.borrow_mut().take() {
            match result {
                Ok(loaded) => {
                    self.splats = loaded;
                    self.background.invalidate();
                    self.previous_vp = None;
                    self.active_stage_idx = idx;
                    self.pbr_env_gen = 0;
                    if let Some(st) = self.stages.get(idx) {
                        set_status(
                            &self.document,
                            &format!("Stage: {} · HDRI IBL active", st.level.name),
                            false,
                        );
                    }
                }
                Err(err) => set_status(&self.document, &format!("Level load failed: {err}"), true),
            }
        }

        // 3. Resize canvas if viewport changed
        let (width, height, css) = canvas_size(&self.window, &self.canvas);
        let (width, height) = self.effects.size(
            width,
            height,
            self.gpu.device.limits().max_texture_dimension_2d,
        );
        if width != self.canvas.width() || height != self.canvas.height() {
            self.previous_vp = None;
            self.canvas.set_width(width);
            self.canvas.set_height(height);
        }
        self.gpu.resize(width, height);

        // 4. Advance animation & turntable
        if !self.bench.active() && self.anim_playing {
            self.clip_time_s += dt_s * self.anim_speed;
        }
        if !self.bench.active() && self.turntable {
            self.facing_deg = (self.facing_deg + dt_s * 34.0 + 180.0).rem_euclid(360.0) - 180.0;
            if let Some(inp) = get_input(&self.document, "cc-yaw") {
                inp.set_value(&format!("{:.0}", self.facing_deg));
            }
            set_text(
                &self.document,
                "cc-yaw-v",
                &format!("{:.0}°", self.facing_deg),
            );
        }

        // 5. Update splats, HDRI PBR cubemap, character rig, and cloth
        self.pbr_env_gen = self.splats.sync_pbr_environment(
            self.pbr_env_gen,
            |cubemap, exposure, rotation_deg| {
                self.models
                    .set_pbr_cubemap(&self.gpu.queue, cubemap, exposure, rotation_deg);
                self.pbr_settings.env_rotation_deg = rotation_deg;
                self.models
                    .set_pbr_settings(&self.gpu.queue, self.pbr_settings);
            },
        );

        self.models
            .receive(&self.gpu.device, &self.gpu.queue, now_ms);
        let stage_pt = self.stage_point();
        let mut swing_sample = None;
        let pose_ms = if self.bench.active() {
            let before = self.bench.now();
            self.update_crowd(stage_pt, dt_s);
            self.bench.now() - before
        } else {
            let heading = self.facing_deg.to_radians();
            let weapon = (!self.weapon_id.is_empty()).then_some(self.weapon_id.as_str());
            let capture = self.swing_strength > 0.0
                && !self.effects.vectors
                && self.anim_playing
                && self.anim_speed > 0.0
                && weapon.is_some()
                && swing::supports(&self.clip_id);
            let mut record = |phase, anchors| swing_sample = Some((phase, anchors));
            let skel = self.models.update_showcase(
                &self.gpu.device,
                &self.gpu.queue,
                &self.hero_id,
                &self.clip_id,
                self.clip_time_s,
                stage_pt,
                heading,
                weapon,
                self.wardrobe.worn.iter().any(|s| s.enabled),
                "showcase",
                false,
                if capture { Some(&mut record) } else { None },
            );

            if let Some(mut rig) = skel {
                if !self.cloth_dirty
                    && let Some(previous) = self.last_rig.as_ref()
                {
                    rig.release_contacts(previous, dt_s);
                }
                if self.cloth_dirty && self.cloth.has_weights() {
                    self.previous_vp = None;
                    self.cloth.rebuild_wardrobe(
                        &self.gpu.device,
                        &self.gpu.queue,
                        &self.wardrobe.worn,
                        &rig,
                    );
                    self.cloth_dirty = false;
                }
                self.last_rig = Some(rig);
            }

            0.0
        };
        // Preserve the artist's orbit, zoom and pan in body-relative units
        // when the next character arrives, including after a slow GLB load.
        if !self.bench.active()
            && let Some(rig) = &self.last_rig
            && rig.height_m.is_finite()
            && rig.height_m > 0.
            && (rig.height_m - self.camera_height_m).abs() > 0.001
        {
            let scale = rig.height_m / self.camera_height_m;
            let mut pose = self.camera.pose();
            for (coord, base) in pose.target.iter_mut().zip(stage_pt) {
                *coord = base + (*coord - base) * scale;
            }
            pose.distance_m *= scale;
            self.camera.set_pose(pose);
            self.camera_height_m = rig.height_m;
            self.previous_vp = None;
        }
        let camera = self.camera.frame(width, height);
        // Record cloth, splat, character and post passes in a single encoder.
        let frame = match self.gpu.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(tex)
            | wgpu::CurrentSurfaceTexture::Suboptimal(tex) => tex,
            wgpu::CurrentSurfaceTexture::Timeout
            | wgpu::CurrentSurfaceTexture::Occluded
            | wgpu::CurrentSurfaceTexture::Outdated => return Ok(()),
            wgpu::CurrentSurfaceTexture::Lost | wgpu::CurrentSurfaceTexture::Validation => {
                self.gpu
                    .surface
                    .configure(&self.gpu.device, &self.gpu.config);
                return Ok(());
            }
        };
        let color = frame.texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(self.gpu.view_format),
            ..Default::default()
        });
        let mut encoder = self
            .gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("creator frame"),
            });

        // 6a. GPU NeDO Cloth Compute Pass
        let capped = self.timing.capped();
        let mut step = |cloth: &mut ClothStage, rig: &BodyRigFrame, corrections| {
            // The normal solver clamps its substeps to 1/60 s. Use its
            // existing long-frame subdivision only when it would drop time.
            let mut settings = cloth.settings();
            let adaptive = capped && !settings.gameplay && dt_s > settings.substeps as f32 / 60.0;
            if adaptive {
                settings.gameplay = true;
                cloth.set_settings(settings);
            }
            cloth.step(&self.gpu.queue, &mut encoder, rig, dt_s, corrections);
            if adaptive {
                // Preserve the updated gust decay and the selected quality.
                let mut settings = cloth.settings();
                settings.gameplay = false;
                cloth.set_settings(settings);
            }
        };
        if self.bench.active() {
            let frame = self.bench.gameplay_frame();
            for (index, actor) in self.bench.actors.iter_mut().enumerate() {
                if let Some(rig) = &actor.rig {
                    let corrections = self.timing.party_corrections(frame, index);
                    step(&mut actor.cloth, rig, corrections);
                }
            }
        } else if let Some(rig) = &self.last_rig {
            step(&mut self.cloth, rig, None);
        }

        // 6b. Gaussian Splat Level + HDRI Skybox (with view-cut peephole + high roof cutaway so
        // no foreground wall or low ceiling ever blocks the hero or the HDR sky composition)
        let mut holes = [CutHole::default(); MAX_HOLES];
        holes[0] = CutHole {
            centre: [stage_pt[0], stage_pt[1] + 0.95, stage_pt[2]],
            radius_m: if self.bench.active() { 5.4 } else { 1.55 },
            floor_y_m: stage_pt[1] + FLOOR_KEPT_M,
            strength: 1.0,
        };
        self.splats.set_view_cut(Some(ViewCut {
            holes,
            count: 1,
            focus_m: None,
        }));
        let roof_cut = Cutaway {
            centre_m: stage_pt,
            radius_m: 6.5,
            ceiling_y_m: stage_pt[1] + 2.8,
            depth_m: 6.5,
        };
        let pictures = self
            .post
            .pictures(&self.gpu.device, width, height, &self.gpu.depth);
        let velocity = self.motion_blur.velocity_target(
            &self.gpu.device,
            (width, height),
            &self.gpu.depth,
            &pictures.scene,
        );
        self.background.draw(
            &self.gpu,
            &mut encoder,
            &pictures.scene,
            &mut self.splats,
            &camera,
            &roof_cut,
            self.bench.active(),
            self.shadows.active(),
            self.pbr_env_gen,
            (now_ms / 1000.0) as f32,
        );

        if self.shadows.active()
            && let Some(saved) = &self.background.targets
        {
            self.shadows.draw(
                &self.gpu,
                &mut encoder,
                &pictures.scene,
                saved,
                &camera,
                stage_pt,
                &self.pbr_settings,
                &self.models,
                &self.cloth,
                &self.bench,
            );
        }

        // 6c. Rigged PBR Character + Weapon
        let vp = camera.view_projection();
        let previous = self.previous_vp.replace(vp);
        let prev_vp = previous.unwrap_or(vp);
        // Motion vectors span one frame. Expose for a fixed time, even on a
        // fast display, and skip discontinuities after cuts or a suspended tab.
        let blurring = previous.is_some()
            && dt_ms < 80.0
            && (self.effects.shutter_ms > 0.0 || self.effects.vectors)
            && self.motion_blur.write_scene_velocity(
                &self.gpu.queue,
                &mut encoder,
                self.bench.active() && self.background.reused && vp == prev_vp,
                &crate::motion_blur::Exposure {
                    frame: &camera,
                    previous: &prev_vp,
                    samples: 11,
                    share: self.effects.shutter_ms / (dt_ms as f32).max(4.0),
                    show_velocity: self.effects.vectors,
                },
            );
        // The benchmark uses a level tabletop on top of the scan. Keep the
        // backdrop colour and its camera motion, but discard uneven scan depth
        // so stones cannot hide models or grid squares. Actors write fresh
        // depth here, preserving all model, cloth and grid occlusion.
        if self.bench.active() {
            let _tabletop = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("creator benchmark tabletop depth"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.gpu.depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        }
        let targets = DrawTargets {
            colour: &pictures.scene,
            velocity: &velocity,
            depth: &self.gpu.depth,
        };
        self.models
            .set_camera(&self.gpu.queue, &camera, &prev_vp, now_ms);
        self.models.draw(&mut encoder, &targets);

        // 6d. GPU NeDO PBR Cloth Garments (drawn directly from compute vertex buffer!)
        self.cloth
            .set_camera(&self.gpu.queue, &camera, &prev_vp, now_ms);
        if self.bench.active() {
            self.cloth.draw_group(
                &mut encoder,
                &targets,
                self.bench.actors.iter().map(|a| &a.cloth),
            );
        } else {
            self.cloth.draw(&mut encoder, &targets);
        }
        let height_m = self.last_rig.as_ref().map_or(1.75, |rig| rig.height_m);
        let lights = if self.bench.active() || self.last_rig.is_some() {
            self.effects.draw_vfx(
                &self.gpu,
                &mut encoder,
                &targets,
                &camera,
                &prev_vp,
                stage_pt,
                height_m,
                now_ms,
                if blurring && !self.effects.vectors {
                    self.effects.shutter_ms / (dt_ms as f32).max(4.0)
                } else {
                    0.0
                },
            )
        } else {
            Default::default()
        };

        // 6d+. Volumetric Height Fog, Swirling Ground Mist, 3D World Dust & Optional LoS Preview
        let cs = self.cloth.settings();
        let wind_rad = cs.wind_azimuth_deg.to_radians();
        let mut atmo_settings: AtmosphereSettings = self.atmosphere.settings();
        atmo_settings.wind_xz = [wind_rad.sin(), wind_rad.cos()];
        // Use the battlefield volume at the aerial camera. The portrait depth
        // proxy assumes one central figure and would fog the other actors.
        let mut air = if self.bench.active() {
            AtmosphereSettings {
                portrait: false,
                fog_density: atmo_settings.fog_density.min(0.010),
                fog_mist_amount: atmo_settings.fog_mist_amount.min(0.13),
                dust_amount: atmo_settings.dust_amount.min(0.28),
                dust_size: 0.85,
                ..atmo_settings
            }
        } else {
            atmo_settings
        };
        // Keep near-field contrast in the print without thinning the distant
        // dust or changing the user's preset. The aerial view already caps fog.
        let film = self.effects.film_strength();
        air.fog_start_m += 1.15 * film;
        air.fog_mist_amount *= 1.0 - 0.48 * film;
        self.atmosphere.set_settings(air);
        self.atmosphere.draw(
            &self.gpu.device,
            &self.gpu.queue,
            &mut encoder,
            &pictures.scene,
            &self.gpu.depth,
            &camera,
            [stage_pt[0], stage_pt[1] + 1.0, stage_pt[2]],
            stage_pt[1],
            (now_ms / 1000.0) as f32,
            dt_s,
            &self.pbr_settings,
            lights,
            self.bench.active(),
        );

        self.atmosphere.set_settings(atmo_settings);

        // 6e. Battle Engine Post Pass (ACES Filmic Grade + Patina)
        let pose = self.camera.pose();
        let patina_frame = PatinaFrame {
            time_s: (now_ms / 1000.0) as f32,
            pose,
            parallax: self.parallax.step(pose),
            paused: 0.0,
        };
        let (source, marked) = if blurring {
            self.motion_blur.draw(&mut encoder, &pictures.moved);
            (Source::Moved, &pictures.moved)
        } else {
            (Source::Scene, &pictures.scene)
        };
        // Use the same HDR target in either shutter mode, after camera blur
        // so the arc never picks up the background motion vectors.
        if let Some((phase, anchors)) = swing_sample {
            if previous.is_none() {
                self.swing.clear();
            }
            let heading = self.facing_deg.to_radians();
            self.swing.sample(phase, anchors, now_ms, stage_pt, heading);
            self.swing.draw(
                &self.gpu,
                &mut encoder,
                marked,
                &vp,
                stage_pt,
                heading,
                self.swing_strength,
            );
        } else {
            self.swing.clear();
        }
        self.effects.draw_marks(
            &self.gpu,
            &mut encoder,
            marked,
            &camera,
            &prev_vp,
            stage_pt,
            now_ms,
        );
        let tilt = TiltShiftSettings {
            enabled: self.effects.tilt > 0.0 && !self.effects.vectors,
            blur_px: self.effects.tilt,
            height: 0.42,
            feather: 0.24,
            ..Default::default()
        };
        let grade = self.effects.grade(self.grade);
        self.post.set_film(film, self.effects.high_fantasy());
        let finish = Finish {
            tilt: &tilt,
            lens: [[0.; 4]; 2],
            centre: 0.5,
            figures: &[],
            grade: &grade,
            raw: self.effects.raw() || (blurring && self.effects.vectors),
            patina: patina::uniform(&self.patina, &patina_frame),
        };
        self.post
            .draw(&self.gpu.queue, &mut encoder, &color, source, &finish);
        self.effects
            .draw_dice(&self.gpu, &mut encoder, &color, [css.0, css.1], now_ms);

        self.gpu.queue.submit(std::iter::once(encoder.finish()));
        self.gpu.queue.present(frame);
        // Measure timestamp intervals between successful presents. A skipped
        // display tick or unavailable surface cannot count as another frame.
        let Some((interval, reading)) = self.timing.presented(now_ms) else {
            return Ok(());
        };
        if self.bench.active() {
            self.measure_crowd(interval, pose_ms);
        }
        if let Some(reading) = reading {
            let fps = reading.fps.round() as u32;
            if let Some(el) = self.document.get_element_by_id("cc-fps") {
                el.set_text_content(Some(&format!("{fps} FPS")));
                let cls = if fps >= 30 {
                    "cc-fps"
                } else if fps >= 20 {
                    "cc-fps warn"
                } else {
                    "cc-fps low"
                };
                el.set_class_name(cls);
            }
            set_text(&self.document, "cc-ms", &format!("{:.1}", reading.mean_ms));
            set_text(
                &self.document,
                "cc-peak",
                &format!("{:.1}", reading.peak_ms),
            );
            let (verts, tris) = if self.bench.active() {
                self.bench.stats()
            } else {
                self.cloth.stats()
            };
            set_text(
                &self.document,
                "cc-cloth-stats",
                &format!("{verts}v / {tris}t"),
            );
            let cs = self.cloth.settings();
            let nedo_txt = if self.bench.active() {
                if capped && self.bench.gameplay_frame().is_some() {
                    "Gameplay 1/3".to_owned()
                } else {
                    self.bench.label()
                }
            } else if cs.paused {
                "Paused".to_owned()
            } else {
                format!("{}×{} iters", cs.substeps, cs.iterations)
            };
            set_text(&self.document, "cc-nedo-stats", &nedo_txt);
            let splats_k = self.splats.resident_splats() / 1000;
            let rendering = if self.background.reused {
                "Cached"
            } else {
                "Live"
            };
            set_text(
                &self.document,
                "cc-rendering",
                &format!("{width} × {height} · {rendering} backdrop"),
            );
            set_text(&self.document, "cc-splats", &format!("{splats_k}k"));
        }

        Ok(())
    }
}

pub(super) fn start_frame_loop(
    app: Rc<RefCell<CreatorApp>>,
    window: &Window,
) -> Result<(), String> {
    type FrameLoop = Rc<RefCell<Option<Closure<dyn FnMut(f64)>>>>;
    let next: FrameLoop = Rc::new(RefCell::new(None));
    let first = Rc::clone(&next);
    let win = window.clone();
    *first.borrow_mut() = Some(Closure::<dyn FnMut(f64)>::new(move |now_ms: f64| {
        let res = app.borrow_mut().tick(now_ms);
        if let Err(err) = res {
            if let Some(doc) = win.document() {
                show_error(&doc, &err);
            }
            next.borrow_mut().take();
            return;
        }
        if let Some(cb) = next.borrow().as_ref() {
            let _ = win.request_animation_frame(cb.as_ref().unchecked_ref());
        }
    }));
    let cb = first.borrow();
    let cb = cb.as_ref().ok_or("frame loop unavailable")?;
    window
        .request_animation_frame(cb.as_ref().unchecked_ref())
        .map_err(|_| "requestAnimationFrame failed".to_owned())?;
    Ok(())
}
