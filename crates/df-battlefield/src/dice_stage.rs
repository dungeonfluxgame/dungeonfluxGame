//! Authoritative throws run on the battle clock. Battle dice share the scene camera, depth,
//! motion vectors and grade. The creator's standalone preview keeps the tabletop backdrop.

use std::collections::BTreeMap;

use wasm_bindgen_futures::spawn_local;
use web_sys::Document;

use countersplat_render::camera::Mat4;

use crate::animator::TURN_EVENT;
use crate::app::Gpu;
use crate::camera::CameraFrame;
use crate::dice_floor::{Landing, Point};
use crate::dice_moment::{DiceCue, DicePace, DiceQueue, DiceSettled, Playing};
use crate::dice_roll::RollKind;
use crate::dice_surround::DiceSurround;
use crate::fetch;
use crate::focus::FigureBox;
use crate::vfx_stage::DrawTargets;
use crate::wire::{BattleView, GridView, Side, VfxLogEntry, VfxLogReport, vfx_log_address};

mod camera;
mod pack;
mod pipeline;

use pack::MOST_DICE;
use pipeline::DicePipeline;

const LOG_EVERY_MS: f64 = 1000.0;

/// A moment: its roll's sequence number and its start's bits.
type MomentKey = (u64, u64);

/// The finished picture the tray is drawn over: its view, its size in pixels and in CSS pixels.
#[derive(Clone, Copy)]
pub struct TrayTarget<'a> {
    pub view: &'a wgpu::TextureView,
    pub size: [u32; 2],
    pub css: [f32; 2],
}

pub struct BattleThrow<'a> {
    pub targets: &'a DrawTargets<'a>,
    pub camera: &'a CameraFrame,
    pub grid: Option<&'a GridView>,
    pub feet: &'a dyn Fn() -> Vec<crate::follow::Figure>,
    pub take: Option<crate::follow::Take>,
    pub fall_insert: bool,
    pub contact_view: &'a dyn Fn(RollKind) -> Option<CameraFrame>,
    pub css: [f32; 2],
    pub sun: Point,
}

struct RollFrame {
    key: MomentKey,
    landing: Landing,
    at_ms: f64,
    previous: [Mat4; MOST_DICE],
    contact_frame: usize,
    last_contact_ms: f64,
}

pub struct DiceStage {
    field: Option<RollFrame>,
    focus: Option<FigureBox>,
    preview: bool,
    queue: DiceQueue,
    surround: Option<DiceSurround>,
    gpu: DicePipeline,
    /// Each combatant's name and side, by id, from the newest battle.
    names: BTreeMap<String, String>,
    /// Whether a view was offered yet: the first one's older rolls are passed over.
    offered_any: bool,
    sides: BTreeMap<String, Side>,
    level: String,
    log: VfxLogReport,
    log_sent_ms: f64,
    points_scratch: Vec<Option<[f32; 2]>>,
}

impl DiceStage {
    /// The tray for level `level`, drawn into targets of `format`; its numbers are drawn on
    /// `document`'s canvas once.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        document: &Document,
        format: wgpu::TextureFormat,
        level: &str,
    ) -> Self {
        Self::create(device, queue, document, format, level, false)
    }

    pub fn preview(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        document: &Document,
        format: wgpu::TextureFormat,
    ) -> Self {
        Self::create(device, queue, document, format, "", true)
    }

    fn create(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        document: &Document,
        format: wgpu::TextureFormat,
        level: &str,
        preview: bool,
    ) -> Self {
        let gpu = DicePipeline::new(device, queue, document, format, preview);
        Self {
            preview,
            queue: DiceQueue::default(),
            surround: if preview {
                None
            } else {
                DiceSurround::new(document)
            },
            gpu,
            field: None,
            focus: None,
            names: BTreeMap::new(),
            offered_any: false,
            sides: BTreeMap::new(),
            level: level.to_owned(),
            log: VfxLogReport::default(),
            log_sent_ms: 0.0,
            points_scratch: Vec::new(),
        }
    }

    /// Keeps moments of `kind` waiting: the opening holds the initiative throw for its beat.
    pub fn hold_kind(&mut self, kind: RollKind) {
        self.queue.hold_kind(kind);
    }

    /// Lets moments of `kind` play again from `now_ms`.
    pub fn release_kind(&mut self, kind: RollKind, now_ms: f64) {
        self.queue.release_kind(kind, now_ms);
    }

    /// Lets go of `kind` and drops its moments (`DiceQueue::drop_kind`).
    pub fn drop_kind(&mut self, kind: RollKind, now_ms: f64) {
        self.queue.drop_kind(kind, now_ms);
    }

    /// When each roll waiting or playing shows its result (`DiceQueue::reveals`).
    pub fn reveals(&self, now_ms: f64) -> Vec<(u64, f64)> {
        self.queue.reveals(now_ms)
    }

    /// The dice that came to rest since the last call, with their page points (at most the
    /// newest 64 wait).
    pub fn take_settled(&mut self) -> Vec<DiceSettled> {
        self.queue.take_settled()
    }

    /// The moments' sound cues since the last call (`DiceQueue::take_cues`), for the page's sound.
    pub fn take_cues(&mut self) -> Vec<(u64, DiceCue)> {
        self.queue.take_cues()
    }

    /// One spatial tap for the strongest new floor contact. Scan the crossed
    /// simulation samples even if the display is running at 24 or 30 Hz.
    pub fn bounce(&mut self, now_ms: f64, width: f32) -> Option<(u64, f32, f32)> {
        let state = self.field.as_mut()?;
        let playing = self.queue.playing()?;
        let tracks = &playing.roll.throw.as_ref()?.dice;
        let ms = playing.times.track_ms(playing.elapsed_ms(now_ms));
        let frame = (ms / df_battle_dice::wire::TRACK_FRAME_MS) as usize;
        let first = (state.contact_frame + 1).max(frame.saturating_sub(5));
        state.contact_frame = frame;
        if frame < first
            || state.last_contact_ms.is_finite()
            || playing.elapsed_ms(now_ms) < playing.times.throw_ms + 165.
        {
            return None;
        }
        let mut strongest = 0.;
        let mut pan = 0.;
        for (index, die) in playing.roll.dice.iter().enumerate() {
            for &track in &die.tracks {
                let Some(poses) = tracks.get(track).map(|t| &t.frames) else {
                    continue;
                };
                for at in first..=frame.min(poses.len().saturating_sub(2)) {
                    if let Some(hit) = crate::audio_cues::die_contact([
                        poses[at - 1][1],
                        poses[at][1],
                        poses[at + 1][1],
                    ]) && hit > strongest
                    {
                        strongest = hit;
                        pan = self
                            .points_scratch
                            .get(index)
                            .copied()
                            .flatten()
                            .map_or(0., |p| (2. * p[0] / width.max(1.) - 1.).clamp(-1., 1.));
                    }
                }
            }
        }
        if strongest < 0.25 {
            return None;
        }
        state.last_contact_ms = now_ms;
        Some((playing.roll.seq, pan, strongest))
    }

    pub fn record_contacts(
        &mut self,
        strikes: &[crate::vfx_play::Landing],
        now_ms: f64,
        melee: Option<u64>,
    ) {
        use crate::vfx_play::LandingKind;
        for (index, strike) in strikes.iter().enumerate() {
            if strike.kind == LandingKind::Strike
                && strike.hit.is_none()
                && let Some(target) = strike.target.as_deref()
                && !strikes[..index].iter().any(|s| s.seq == strike.seq)
            {
                self.queue.land_volley(
                    strike.seq,
                    target,
                    strikes[index..]
                        .iter()
                        .take_while(|s| s.seq == strike.seq)
                        .map(|s| s.at_ms),
                );
            }
            let area = matches!(strike.kind, LandingKind::Release { .. });
            if area || strike.kind == LandingKind::Strike {
                self.queue.land_damage(strike.seq, area, strike.at_ms);
                if !area && melee == Some(strike.seq) {
                    self.queue.align_melee(strike.seq, strike.at_ms);
                }
            }
        }
        if let Some(surround) = &mut self.surround {
            surround.record_contacts(strikes, now_ms);
        }
    }

    /// Queues the rolls of `battle` not taken yet and learns its combatants' names and sides, and
    /// whose turn it is (a passed turn's settled roll leaves the tray).
    pub fn offer(&mut self, battle: &BattleView, now_ms: f64) {
        if let Some(surround) = &mut self.surround {
            surround.set_turn(battle.active.as_deref());
            surround.track_melee(battle);
        }
        self.names = battle
            .combatants
            .iter()
            .map(|combatant| (combatant.id.clone(), combatant.name.clone()))
            .collect();
        self.sides = battle
            .combatants
            .iter()
            .map(|combatant| (combatant.id.clone(), combatant.side))
            .collect();
        let behind = self.offered_any && self.queue.is_behind(&battle.dice_rolls);
        if behind {
            // The battle began again or a replay moved back: nothing queued plays, and no
            // earlier roll plays again.
            self.field = None;
            if let Some(surround) = &mut self.surround {
                surround.reset_contacts();
            }
            self.queue.restart(now_ms);
        }
        if let Some(turn_seq) = battle
            .feed
            .iter()
            .rev()
            .find(|line| line.kind == TURN_EVENT)
            .map(|line| line.seq)
        {
            self.queue
                .skip_stale_initiative(turn_seq, battle.opening.is_some(), now_ms);
        }
        if self.offered_any && !behind {
            self.queue.offer(&battle.dice_rolls, now_ms);
        } else {
            // A page opened mid-fight, a restarted battle or a replay moved back starts with the
            // next roll; only an opening that is still to play keeps its initiative throw.
            let opening = battle.opening.is_some();
            self.queue.offer_first(
                &battle.dice_rolls,
                &|roll| opening && roll.kind == RollKind::Initiative,
                now_ms,
            );
            self.offered_any = true;
        }
    }

    /// A local shader preview has no battle, server result or feed.
    pub fn preview_roll(&mut self, roll: crate::dice_roll::RollView, now_ms: f64) {
        if self.preview && self.queue.playing().is_none() && self.queue.waiting() == 0 {
            self.queue.enqueue(roll, DicePace::Full, now_ms);
        }
    }

    /// The attack whose card owns the screen, including its windup.
    pub fn attack_sequence(&self) -> Option<u64> {
        let playing = self.queue.playing()?;
        (playing.roll.kind == RollKind::Attack).then_some(playing.roll.seq)
    }

    /// The combatant whose active single-target saving throw or death save currently owns the
    /// screen, so end-of-turn saves stay unified across camera, banner, and turn-order rail even
    /// after the server advances turns.
    pub fn active_save_roller(&self) -> Option<&str> {
        let roll = &self.queue.playing()?.roll;
        if roll.area_cast.is_some() {
            return None;
        }
        matches!(roll.kind, RollKind::SavingThrow | RollKind::DeathSave)
            .then(|| roll.roller.as_deref())
            .flatten()
    }

    /// The damage card can take over a frame before the camera's
    /// independent clock reaches the planned attack reveal.
    pub fn damage_source(&self) -> Option<u64> {
        match self.queue.playing()?.pace {
            DicePace::DamageAfterHit { seq, .. } => Some(seq),
            _ => None,
        }
    }

    pub fn focus(&self) -> Option<FigureBox> {
        self.focus
    }

    /// Log the actual throw samples even if the camera has left the dice
    /// behind. Projection alone cannot establish depth-buffer visibility.
    pub fn review_projection(
        &self,
        review: &mut crate::review::Review,
        css: [f32; 2],
        play_ms: f64,
    ) {
        let Some(p) = self.queue.playing() else {
            return;
        };
        let elapsed = p.elapsed_ms(play_ms);
        let phase = if elapsed < p.times.throw_ms {
            "queued"
        } else if elapsed < p.times.reveal_ms {
            "rolling"
        } else if elapsed < p.times.leave_ms {
            "result"
        } else {
            "leaving"
        };
        let mut inside = 0;
        let mut samples = String::new();
        use std::fmt::Write;
        for point in &self.points_scratch {
            if let Some([x, y]) = point {
                let x = x / css[0].max(1.);
                let y = y / css[1].max(1.);
                if (0.0..=1.).contains(&x) && (0.0..=1.).contains(&y) {
                    inside += 1;
                }
                let _ = write!(samples, "/{x:.3}_{y:.3}");
            } else {
                samples.push_str("/behind");
            }
        }
        review.note(
            p.roll.seq,
            "dice_screen",
            format!(
                "phase:{phase}/inside:{inside}/count:{}{samples}",
                p.roll.dice.len()
            ),
        );
    }

    pub fn draw_battle(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        shot: BattleThrow<'_>,
        now_ms: f64,
        page_ms: f64,
    ) {
        let target = TrayTarget {
            view: shot.targets.colour,
            size: [shot.camera.width, shot.camera.height],
            css: shot.css,
        };
        self.render(
            &gpu.device,
            &gpu.queue,
            encoder,
            &target,
            Some(&shot),
            (now_ms, page_ms),
        );
    }

    /// Standalone tabletop for the creator.
    pub fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &TrayTarget<'_>,
        now_ms: f64,
        page_ms: f64,
    ) {
        self.render(device, queue, encoder, target, None, (now_ms, page_ms));
    }

    fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &TrayTarget<'_>,
        shot: Option<&BattleThrow<'_>>,
        (now_ms, page_ms): (f64, f64),
    ) {
        self.focus = None;
        let before_key = self.queue.playing().map(moment_key);
        let mut cam = self.queue.playing().map(|playing| {
            camera::place(
                playing,
                target,
                shot,
                now_ms,
                &mut self.field,
                &mut self.points_scratch,
            )
        });
        self.queue.advance(now_ms, &|index| {
            self.points_scratch.get(index).copied().flatten()
        });
        if self.queue.playing().map(moment_key) != before_key {
            cam = self.queue.playing().map(|playing| {
                camera::place(
                    playing,
                    target,
                    shot,
                    now_ms,
                    &mut self.field,
                    &mut self.points_scratch,
                )
            });
        }
        // Finish a resolved lethal roll in the caption. The next lens
        // must not inherit translucent dice or their projected labels.
        let resolved_fall = shot.is_some_and(|s| s.fall_insert)
            && self.queue.playing().is_some_and(|playing| {
                playing.elapsed_ms(now_ms) >= playing.times.reveal_ms
                    && playing.roll.health.as_ref().is_some_and(|h| h.after == 0)
            });
        if let Some(surround) = &mut self.surround {
            surround.update(
                self.queue.playing(),
                now_ms,
                if resolved_fall {
                    &[]
                } else {
                    &self.points_scratch
                },
                &self.names,
            );
        }
        // The tray runs on the play clock; the log keeps the page's.
        let mut logged = self.queue.take_log();
        if self.preview {
            self.queue.take_cues();
            self.queue.take_settled();
        } else {
            VfxLogEntry::onto_page_clock(&mut logged, page_ms, now_ms);
            self.log.entries.extend(logged);
            self.flush_log(now_ms);
        }
        if resolved_fall {
            return;
        }
        let (Some(playing), Some(cam)) = (self.queue.playing(), cam) else {
            self.field = None;
            self.gpu.clear_mesh();
            return;
        };
        let key = moment_key(playing);
        self.gpu
            .ensure_dice_mesh(device, key, playing, shot.is_some());
        if shot.is_some() && self.field.is_none() {
            return;
        }
        if shot.is_some() {
            let css = target.css;
            let points: Vec<_> = self
                .points_scratch
                .iter()
                .flatten()
                .map(|p| [p[0] / css[0].max(1.), p[1] / css[1].max(1.)])
                .collect();
            let aspect = css[0] / css[1].max(1.);
            self.focus = FigureBox::around(&points, aspect).map(|mut rect| {
                for (i, pad) in [0.075 / aspect.max(0.1), 0.075].into_iter().enumerate() {
                    rect.min[i] -= pad;
                    rect.max[i] += pad;
                }
                rect
            });
        }
        let globals = pack::globals_bytes(&cam, playing, now_ms, shot);
        let dice = pack::dice_bytes(
            playing,
            &self.sides,
            now_ms,
            &cam,
            self.field.as_mut(),
            shot.and_then(|s| s.grid),
        );
        self.gpu.write_uniforms(queue, &globals, &dice);
        self.gpu
            .draw_pass(device, encoder, target, shot, self.preview);
    }

    /// Sends the tray's log lines at most every `LOG_EVERY_MS`; a report the host does not take
    /// is dropped, not retried.
    fn flush_log(&mut self, now_ms: f64) {
        if self.log.entries.is_empty() || now_ms - self.log_sent_ms < LOG_EVERY_MS {
            return;
        }
        self.log_sent_ms = now_ms;
        let report = std::mem::take(&mut self.log);
        let Ok(body) = serde_json::to_string(&report) else {
            return;
        };
        let address = vfx_log_address(&self.level);
        spawn_local(async move {
            // The fight goes on without its tray log; the host records what reaches it.
            let _ = fetch::post_text(&address, &body).await;
        });
    }
}

fn moment_key(playing: &Playing) -> MomentKey {
    (playing.roll.seq, playing.started_ms.to_bits())
}
