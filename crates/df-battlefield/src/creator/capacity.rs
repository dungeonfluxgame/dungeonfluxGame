//! Optional creator benchmark. One independent pose, cloth state and velocity history per tile.
use super::*;
use std::collections::VecDeque;

const COUNTS: &[usize] = &[1, 2, 3, 4, 6, 8, 12, 16, 20, 25];
const WARMUP: f64 = 1000.0;
const PERIOD: f64 = 3000.0;

#[derive(Clone, Copy, Default, PartialEq)]
enum Tier {
    #[default]
    Full,
    Gameplay,
    Medium,
    Stagger,
    Cape,
    Bare,
}

impl Tier {
    fn profile(self) -> (&'static str, u32, u32, usize) {
        match self {
            Self::Full => ("Full", 2, 5, 1),
            Self::Gameplay => ("Gameplay", 1, 2, 1),
            Self::Medium => ("Medium", 2, 3, 1),
            Self::Stagger => ("Balanced", 2, 3, 2),
            Self::Cape => ("Cape", 2, 2, 2),
            Self::Bare => ("Bare", 0, 0, 1),
        }
    }
    fn wardrobe(self) -> Wardrobe {
        let mut outfit = Wardrobe::default();
        outfit.equip(0, Some(Cut::Ranger));
        outfit.equip(3, Some(Cut::Scout));
        if matches!(self, Self::Cape | Self::Bare) {
            for (index, spec) in outfit.worn.iter_mut().enumerate() {
                spec.enabled = index == 0 && self == Self::Cape;
            }
        }
        outfit
    }
}

pub(super) struct Actor {
    id: String,
    offset: [f32; 2],
    pub rig: Option<Box<BodyRigFrame>>,
    pub cloth: ClothStage,
}

#[derive(Default)]
pub(super) struct Benchmark {
    pub actors: Vec<Actor>,
    shot: Option<shots::Demo>,
    pub(super) slow: bool,
    pub(super) repeat: bool,
    previous: Option<CameraPose>,
    clock: Option<web_sys::Performance>,
    cases: VecDeque<(Tier, usize)>,
    tier: Tier,
    count: usize,
    outfit: Wardrobe,
    elapsed: f64,
    recording: bool,
    reuse_walk: bool,
    baking: bool,
    frames: Vec<f64>,
    pose_sum: f64,
    frame: usize,
    time: f32,
    results: String,
}

impl Benchmark {
    pub fn active(&self) -> bool {
        self.previous.is_some()
    }
    pub fn now(&self) -> f64 {
        self.clock.as_ref().map_or(0., web_sys::Performance::now)
    }
    pub fn gameplay_frame(&self) -> Option<usize> {
        (self.tier == Tier::Gameplay && self.count > 1).then_some(self.frame.saturating_sub(1))
    }
    pub fn label(&self) -> String {
        let (name, s, i, _) = self.tier.profile();
        if self.tier == Tier::Gameplay {
            return "Gameplay".to_owned();
        }
        if self.tier == Tier::Bare {
            return "Off".to_owned();
        }
        format!("{name} {s}×{i}")
    }
    pub fn stats(&self) -> (u32, u32) {
        self.actors
            .iter()
            .map(|a| a.cloth.stats())
            .fold((0, 0), |(a, b), (c, d)| (a + c, b + d))
    }
    pub fn restart_timing(&mut self, doc: &Document) {
        if self.recording {
            self.clear_samples();
            set_text(
                doc,
                "cc-bench-status",
                &format!(
                    "{} \u{d7} {} \u{b7} restarting warmup",
                    self.count,
                    self.label()
                ),
            );
        }
    }
    fn clear_samples(&mut self) {
        self.frames.clear();
        self.elapsed = 0.;
        self.pose_sum = 0.;
    }
}

fn stop_available(doc: &Document, enabled: bool) {
    if let Some(btn) = doc.get_element_by_id("cc-bench-stop") {
        if enabled {
            let _ = btn.remove_attribute("disabled");
        } else {
            let _ = btn.set_attribute("disabled", "");
        }
    }
}

pub fn bind(app: &Rc<RefCell<CreatorApp>>) -> Result<(), String> {
    let doc = app.borrow().document.clone();
    for action in ["cc-bench-test", "cc-bench-sweep", "cc-bench-all"] {
        on_id(app, &doc, action, "click", move |st, _| {
            st.start_test(action)
        })?;
    }
    on_id(app, &doc, "cc-bench-stop", "click", |st, _| {
        if !st.bench.recording {
            return;
        }
        st.bench.recording = false;
        st.bench.cases.clear();
        st.bench.clear_samples();
        stop_available(&st.document, false);
        set_text(
            &st.document,
            "cc-bench-status",
            &format!(
                "Stopped · previewing {} × {} · incomplete sample discarded",
                st.bench.count,
                st.bench.label()
            ),
        );
    })?;
    on_id(app, &doc, "cc-bench-exit", "click", |st, _| {
        st.leave_group()
    })?;
    Ok(())
}

impl CreatorApp {
    pub(super) fn leave_shot(&mut self) {
        if self.bench.shot.is_some() {
            self.leave_group();
        }
    }

    fn leave_group(&mut self) {
        if let Some(pose) = self.bench.previous.take() {
            self.camera.set_distance_range(0.55, 16.0);
            self.camera.set_pose(pose);
            self.previous_vp = None;
            self.models.reset_crowd();
            self.models.release_walk();
            self.effects.benchmarking = false;
            self.effects.shot = None;
            self.bench.shot = None;
            shots::select(&self.document, None);
            self.background.invalidate();
            self.bench.actors.clear();
            self.bench.cases.clear();
            self.bench.recording = false;
            self.cloth_dirty = true;
            self.last_rig = None;
            if let Some(body) = self.document.body() {
                let _ = body.class_list().remove_2("testing-grid", "testing-shot");
            }
            set_text(
                &self.document,
                "cc-bench-status",
                "Solo preview \u{b7} results retained",
            );
        }
    }

    pub(super) fn start_shot(&mut self, name: &'static str) {
        let first = self.bench.shot.is_none();
        if first {
            self.leave_group();
            self.bench.previous = Some(self.camera.pose());
            self.models.want("maren");
            self.models.want("bram");
            self.models.reset_crowd();
            self.previous_vp = None;
            self.background.invalidate();
            if let Some(body) = self.document.body() {
                let _ = body.class_list().add_2("testing-grid", "testing-shot");
            }
            let bench = &mut self.bench;
            bench.frame = 0;
            bench.time = 0.0;
            bench.count = 2;
            bench.tier = Tier::Full;
            bench.outfit = Tier::Full.wardrobe();
            bench.reuse_walk = false;
            bench.repeat = get_input(&self.document, "cc-shot-loop").is_some_and(|el| el.checked());
            bench.slow = get_input(&self.document, "cc-shot-slow").is_some_and(|el| el.checked());
            stop_available(&self.document, false);
        }
        self.effects.clear_spells(&self.document);
        self.effects.shot = None;
        self.bench.shot = Some(shots::Demo::new(name));
        shots::select(&self.document, Some(name));
        let [x, y, z] = self.stage_point();
        let width = self.canvas.client_width().max(1) as f32;
        let height = self.canvas.client_height().max(1) as f32;
        let panel = if width > 680.0 { 350.0 } else { 0.0 };
        let distance = (5.35 * height / ((width - panel) * 0.798)).clamp(3.35, 25.0);
        self.camera.set_distance_range(0.55, 26.0);
        self.camera.set_pose(CameraPose {
            target: [x + distance * 0.399 * panel / height, y + 1.01, z],
            yaw: 0.0,
            pitch: 0.15,
            distance_m: distance,
        });
    }

    fn start_test(&mut self, action: &str) {
        self.leave_shot();
        let tier = match get_select(&self.document, "cc-bench-tier")
            .map(|v| v.value())
            .as_deref()
        {
            Some("gameplay") => Tier::Gameplay,
            Some("medium") => Tier::Medium,
            Some("balanced") => Tier::Stagger,
            Some("cape") => Tier::Cape,
            Some("bare") => Tier::Bare,
            _ => Tier::Full,
        };
        let count = get_input(&self.document, "cc-bench-count")
            .and_then(|v| v.value().parse::<usize>().ok())
            .unwrap_or(4)
            .clamp(1, 25);
        if let Some(input) = get_input(&self.document, "cc-bench-count") {
            input.set_value(&count.to_string());
        }
        if !self.bench.active() {
            self.bench.previous = Some(self.camera.pose());
            self.bench.clock = self.window.performance();
            self.effects.benchmarking = true;
            self.models.want("maren");
            self.background.invalidate();
            if let Some(body) = self.document.body() {
                let _ = body.class_list().add_1("testing-grid");
            }
        }
        let [x, y, z] = self.stage_point();
        let width = self.canvas.client_width().max(1) as f32;
        let height = self.canvas.client_height().max(1) as f32;
        let panel = if width > 740.0 { 344.0 } else { 0.0 };
        let aspect = (width - panel) / height;
        let distance = (3.0 + 9.25 / (0.798 * aspect)).clamp(12.4, 25.0);
        self.camera.set_distance_range(0.55, 26.);
        self.camera.set_pose(CameraPose {
            target: [x + distance * 0.399 * panel / height, y + 0.75, z],
            yaw: 0.0,
            pitch: 0.84,
            distance_m: distance,
        });
        let bench = &mut self.bench;
        bench.reuse_walk =
            get_input(&self.document, "cc-bench-reuse").is_some_and(|input| input.checked());
        bench.cases.clear();
        if action == "cc-bench-test" {
            bench.cases.push_back((tier, count));
        } else {
            let tiers = if action == "cc-bench-all" {
                vec![Tier::Full, Tier::Stagger, Tier::Gameplay, Tier::Cape]
            } else {
                vec![tier]
            };
            for t in tiers {
                bench.cases.extend(COUNTS.iter().map(|&n| (t, n)));
            }
            bench.results.clear();
            set_text(&self.document, "cc-bench-log", "");
            set_text(&self.document, "cc-bench-last", "");
        }
        self.next_test();
    }

    fn next_test(&mut self) {
        let bench = &mut self.bench;
        if let Some((tier, count)) = bench.cases.pop_front() {
            bench.actors.clear();
            self.models.reset_crowd();
            self.previous_vp = None;
            bench.frame = 0;
            bench.time = 0.;
            bench.count = count;
            bench.tier = tier;
            bench.outfit = tier.wardrobe();
            bench.recording = true;
            stop_available(&self.document, true);
            bench.clear_samples();
            set_text(
                &self.document,
                "cc-bench-status",
                &format!("{count} × {} · warming up", bench.label()),
            );
        } else {
            bench.recording = false;
            stop_available(&self.document, false);
            set_text(
                &self.document,
                "cc-bench-status",
                &format!("Done · {} × {}", bench.count, bench.label()),
            );
        }
    }

    pub(super) fn update_crowd(&mut self, point: [f32; 3], dt: f32) {
        if !self.cloth.has_weights() {
            return;
        }
        let b = &mut self.bench;
        let reuse = b.reuse_walk && b.tier != Tier::Bare;
        if reuse && !self.models.prepare_walk() {
            if !b.baking && b.recording {
                set_text(&self.document, "cc-bench-status", "Preparing walk fits…");
            }
            b.baking = true;
            return;
        }
        if b.baking && b.recording {
            set_text(
                &self.document,
                "cc-bench-status",
                &format!("{} × {} · warming up", b.count, b.label()),
            );
        }
        b.baking = false;
        let (_, substeps, iterations, cadence) = b.tier.profile();
        if b.actors.is_empty() {
            let mut offsets: Vec<_> = (-2i32..=2)
                .flat_map(|z| (-2i32..=2).map(move |x| (x, z)))
                .collect();
            offsets.sort_by_key(|(x, z)| (x * x + z * z, z.abs(), x.abs()));
            for (index, (x, z)) in offsets.into_iter().take(b.count).enumerate() {
                let mut cloth = self.cloth.crowd_member(&self.gpu.device);
                // Occupancy is sorted by distance from the center tile.
                let gameplay = b.tier == Tier::Gameplay;
                let featured = gameplay && index == 0;
                cloth.set_settings(crate::cloth_stage::ClothSimSettings {
                    substeps: if featured { 2 } else { substeps },
                    iterations: if featured { 5 } else { iterations },
                    gameplay,
                    ..Default::default()
                });
                b.actors.push(Actor {
                    id: format!("bench-{index}"),
                    offset: if b.shot.is_some() {
                        [if index == 0 { -1.81 } else { 1.81 }, 0.0]
                    } else {
                        [x as f32 * 1.524, z as f32 * 1.524]
                    },
                    rig: None,
                    cloth,
                });
            }
        }
        if let Some(shot) = &mut b.shot
            && b.actors.iter().all(|actor| actor.rig.is_some())
            && self.effects.palette_ready()
        {
            shot.advance(dt, b.slow, b.repeat);
        }
        b.time += dt;
        for (i, actor) in b.actors.iter_mut().enumerate() {
            let base = [
                point[0] + actor.offset[0],
                point[1],
                point[2] + actor.offset[1],
            ];
            let fit = b.tier != Tier::Bare
                && (actor.rig.is_none() || (i + b.frame).is_multiple_of(cadence));
            let (hero, clip, phase, heading, prop) = b.shot.as_ref().map_or(
                (
                    "maren",
                    "walk",
                    b.time + i as f32 * 0.27183,
                    0.,
                    Some("longsword"),
                ),
                |shot| shot.pose(i == 0),
            );
            if let Some(mut rig) = self.models.update_showcase(
                &self.gpu.device,
                &self.gpu.queue,
                hero,
                clip,
                phase,
                base,
                heading,
                prop,
                fit,
                &actor.id,
                reuse,
                None,
            ) {
                if let Some(previous) = actor.rig.as_mut() {
                    if b.tier != Tier::Bare {
                        if fit {
                            rig.release_contacts(previous, dt * cadence as f32)
                        } else {
                            rig.reuse_surface(previous)
                        }
                    }
                    **previous = rig;
                } else {
                    if b.tier != Tier::Bare {
                        actor.cloth.rebuild_wardrobe(
                            &self.gpu.device,
                            &self.gpu.queue,
                            &b.outfit.worn,
                            &rig,
                        );
                    }
                    actor.rig = Some(Box::new(rig));
                }
            }
        }
        if let Some(shot) = &mut b.shot
            && let (Some(shooter), Some(target)) = (&b.actors[0].rig, &b.actors[1].rig)
        {
            self.effects.shot = shot.sample(shooter, target);
        }
        b.frame += 1;
    }

    pub(super) fn measure_crowd(&mut self, interval: f64, pose_ms: f64) {
        let b = &mut self.bench;
        if !b.recording {
            return;
        }
        if !self.background.reused
            || self.models.drawn_count() != b.count
            || b.actors.len() != b.count
            || b.actors
                .iter()
                .any(|a| a.rig.is_none() || (b.tier != Tier::Bare && a.cloth.stats().0 == 0))
            || interval > 1000.0
            || interval <= 0.0
        {
            if b.elapsed > 0. {
                set_text(
                    &self.document,
                    "cc-bench-status",
                    &format!("{} × {} · warming up", b.count, b.label()),
                );
            }
            b.clear_samples();
            return;
        }
        if b.elapsed < WARMUP {
            b.elapsed += interval;
            if b.elapsed >= WARMUP {
                b.elapsed = WARMUP;
                set_text(
                    &self.document,
                    "cc-bench-status",
                    &format!("{} × {} · sampling", b.count, b.label()),
                );
            }
            return;
        }
        b.elapsed += interval;
        b.frames.push(interval);
        b.pose_sum += pose_ms;
        if b.elapsed < WARMUP + PERIOD {
            return;
        }
        let n = b.frames.len();
        b.frames.sort_by(f64::total_cmp);
        let fps = n as f64 * 1000. / (b.elapsed - WARMUP);
        let median = (b.frames[n / 2] + b.frames[(n - 1) / 2]) * 0.5;
        let p95 = b.frames[(95 * n).div_ceil(100) - 1];
        let pose = b.pose_sum / n as f64;
        let name = if self.timing.capped() && b.gameplay_frame().is_some() {
            "Game 1/3"
        } else {
            b.tier.profile().0
        };
        let cache = if b.reuse_walk && b.tier != Tier::Bare {
            "+"
        } else {
            " "
        };
        let width = self.canvas.width();
        let height = self.canvas.height();
        let vertices = b.stats().0;
        let cap = if self.timing.capped() { "30" } else { " -" };
        let line = format!(
            "{name:<8}{cache}{:>2} {cap} {fps:>5.1} {median:>5.1} {p95:>5.1} {pose:>5.1}\n",
            b.count
        );
        b.results.insert_str(0, &line);
        if b.results.lines().count() > 90 {
            b.results = b.results.lines().take(90).collect::<Vec<_>>().join("\n") + "\n";
        }
        set_text(&self.document, "cc-bench-log", &b.results);
        set_text(
            &self.document,
            "cc-bench-last",
            &format!(
                "{width} \u{d7} {height} \u{b7} {vertices} vertices \u{b7} {n} frames \u{b7} \
                 {:.1}\u{2013}{:.1} ms range",
                b.frames[0],
                b.frames[n - 1]
            ),
        );
        if fps < 25.0 {
            while b.cases.front().is_some_and(|next| next.0 == b.tier) {
                b.cases.pop_front();
            }
        }
        self.next_test();
    }
}
