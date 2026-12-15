//! TV review trace. Use the existing authorised audit sink, separately from the
//! stage queue that *drives* sound. Recording must never cause another cue.
use crate::wire::{BattleView, FeedLine, MotionCueView, VfxLogEntry, VfxPhase};

#[cfg(target_arch = "wasm32")]
pub(crate) struct RigContact<'a> {
    pub feet: &'a crate::animator::Footing,
    pub floor: &'a crate::battle_fall::Floor<'a>,
    pub arc: Option<[f32; 2]>,
    pub support: Option<df_rig::OffHandOutcome>,
}

#[derive(Default)]
pub(crate) struct Review {
    pub enabled: bool,
    pub session: u64,
    epoch: u32,
    index: u64,
    page: f64,
    play: f64,
    last_frame: Option<f64>,
    frame: u64,
    shot: String,
    take: String,
    sound: &'static str,
    bars: Option<bool>,
    #[cfg(target_arch = "wasm32")]
    sent: f64,
    pending: Vec<VfxLogEntry>,
    #[cfg(target_arch = "wasm32")]
    busy: std::rc::Rc<std::cell::Cell<bool>>,
}

fn id(value: Option<&str>) -> &str {
    value.unwrap_or("-")
}

impl Review {
    pub fn new(session: u64, enabled: bool) -> Self {
        Self {
            session,
            enabled,
            ..Self::default()
        }
    }
    pub fn clock(&mut self, page: f64, play: f64) {
        self.page = page;
        self.play = play;
    }

    // The host caps tokens at 96 characters. Preserve long paths and unusual
    // generated identifiers in numbered continuations. Never include feed prose.
    pub fn note(&mut self, seq: u64, kind: &str, detail: String) {
        if !self.enabled {
            return;
        }
        let detail = detail.replace(
            |c: char| !c.is_ascii_alphanumeric() && !"_:/.-".contains(c),
            "_",
        );
        for (i, chunk) in detail.as_bytes().chunks(94).enumerate() {
            self.index += 1;
            if self.pending.len() >= 16384 {
                continue;
            } // detectable hole in record numbers
            self.pending.push(VfxLogEntry {
                seq,
                recipe: format!(
                    "review:{}:{}:{}:{kind}:{i}",
                    self.session, self.epoch, self.index
                ),
                part: String::from_utf8_lossy(chunk).into_owned(),
                phase: VfxPhase::Start,
                at_ms: self.page,
                duration_ms: 0.,
                hit: None,
                play_ms: Some(self.play),
            });
        }
    }

    pub fn state(&mut self, old: Option<&BattleView>, b: &BattleView, cursor: u64) {
        if !self.enabled {
            return;
        }
        let end = b.feed.last().map_or(0, |e| e.seq);
        let music_epoch = |v: &BattleView| v.music.as_ref().map(|m| m.epoch);
        let first = old.is_none()
            || end < cursor
            || old
                .and_then(music_epoch)
                .zip(music_epoch(b))
                .is_some_and(|(a, b)| a != b);
        if first {
            self.epoch += 1;
            self.last_frame = None;
            self.shot.clear();
            self.bars = None;
            self.sound = "";
            self.note(
                end,
                "baseline",
                format!(
                    "cursor:{cursor}/level:{}/roster:{}",
                    b.level,
                    b.combatants.len()
                ),
            );
        }
        if first
            || end != cursor
            || old.is_some_and(|a| {
                a.round != b.round
                    || a.active != b.active
                    || a.paused != b.paused
                    || a.phase != b.phase
                    || a.script_error != b.script_error
            })
        {
            self.note(
                end,
                "state",
                format!(
                    "round:{}/active:{}/phase:{}/paused:{}/tick:{}/error:{}/winner:{}",
                    b.round,
                    id(b.active.as_deref()),
                    b.phase,
                    b.paused,
                    b.tick_ms,
                    b.script_error.is_some(),
                    id(b.winner.as_deref())
                ),
            );
        }
        if let Some(m) = &b.music
            && (first
                || old.and_then(|v| v.music.as_ref()).is_none_or(|p| {
                    p.phase != m.phase
                        || p.intensity != m.intensity
                        || p.cue.as_ref().map(|c| c.seq) != m.cue.as_ref().map(|c| c.seq)
                }))
        {
            self.note(
                end,
                "score",
                format!(
                    "epoch:{}/phase:{:?}/intensity:{:.3}/track:{}",
                    m.epoch,
                    m.phase,
                    m.intensity,
                    m.cue.as_ref().map_or("-", |c| c.track.as_str())
                ),
            );
        }
        if !first {
            let mut expected = cursor + 1;
            for line in b.feed.iter().filter(|e| e.seq > cursor) {
                if expected != line.seq {
                    self.note(
                        line.seq,
                        "gap",
                        format!("expected:{expected}/received:{}", line.seq),
                    );
                }
                expected = line.seq + 1;
                self.event(line);
            }
            for r in b.dice_rolls.iter().filter(|r| r.seq > cursor) {
                let faces = r
                    .dice
                    .iter()
                    .map(|d| format!("{}d{}-{}", d.value, d.sides, u8::from(d.kept)))
                    .collect::<Vec<_>>()
                    .join(".");
                self.note(
                    r.seq,
                    "roll",
                    format!(
                        "kind:{:?}/mode:{:?}/roller:{}/target:{}/cast:{}/total:{}/\
                         margin:{:?}/settle:{}/moment:{}/faces:{}",
                        r.kind,
                        r.mode,
                        id(r.roller.as_deref()),
                        id(r.target.as_deref()),
                        r.area_cast.unwrap_or_default(),
                        r.total,
                        r.margin,
                        r.settle_ms,
                        r.moment_ms,
                        faces
                    ),
                );
                if !r.chips.is_empty() || r.need.is_some() {
                    // Keep rule values, never arbitrary label text.
                    let terms = r
                        .chips
                        .iter()
                        .map(|chip| {
                            let n = chip
                                .amount
                                .map_or_else(|| "note".to_owned(), |v| v.to_string());
                            format!("{:?}_{n}", chip.tone)
                        })
                        .collect::<Vec<_>>()
                        .join(".");
                    let need = r
                        .need
                        .as_ref()
                        .map_or_else(|| "-".to_owned(), |v| v.number.to_string());
                    self.note(r.seq, "modifiers", format!("need:{need}/terms:{terms}"));
                }
                if let Some(h) = &r.health {
                    self.note(
                        r.seq,
                        "health",
                        format!(
                            "target:{}/from:{}/to:{}/max:{}",
                            id(r.target.as_deref()),
                            h.before,
                            h.after,
                            h.maximum
                        ),
                    );
                }
            }
        }
        for c in &b.combatants {
            let prior = old
                .filter(|_| !first)
                .and_then(|o| o.combatants.iter().find(|p| p.id == c.id));
            if prior == Some(c) {
                continue;
            }
            self.note(
                end,
                "actor",
                format!(
                    "id:{}/class:{}/size:{:?}/hp:{}/temp:{}/grid:{}.{}/saves:{:?}/conditions:{}",
                    c.id,
                    c.kind,
                    c.size,
                    c.hit_points,
                    c.temporary,
                    c.col,
                    c.row,
                    c.death_saves,
                    c.conditions.join(".")
                ),
            );
            if prior.is_none_or(|p| p.visual != c.visual)
                && let Some(l) = c.visual.as_ref().and_then(|v| v.loadout.as_ref())
            {
                self.note(
                    end,
                    "gear",
                    format!(
                        "id:{}/main:{}/off:{}/ranged:{}/focus:{}/two:{}",
                        c.id,
                        id(l.main_hand.as_deref()),
                        id(l.off_hand.as_deref()),
                        id(l.ranged.as_deref()),
                        id(l.focus.as_deref()),
                        l.versatile_two_handed
                    ),
                );
            }
        }
        if let Some(a) = old.filter(|_| !first) {
            for c in &a.combatants {
                if !b.combatants.iter().any(|p| p.id == c.id) {
                    self.note(end, "removed", format!("id:{}", c.id));
                }
            }
        }
    }

    fn event(&mut self, e: &FeedLine) {
        let s = e.seq;
        self.note(
            s,
            "event",
            format!(
                "kind:{}/actor:{}/target:{}",
                e.kind,
                id(e.actor.as_deref()),
                id(e.target.as_deref())
            ),
        );
        if let Some(c) = &e.cue {
            self.note(
                s,
                "effect",
                format!(
                    "kind:{:?}/spell:{}/attack:{}/condition:{}/thrown:{}",
                    c.kind,
                    id(c.spell.as_deref()),
                    id(c.attack.as_deref()),
                    id(c.condition.as_deref()),
                    c.thrown
                ),
            );
        }
        if !e.path.is_empty() {
            self.note(
                s,
                "path",
                e.path
                    .iter()
                    .map(|p| format!("{}.{}", p[0], p[1]))
                    .collect::<Vec<_>>()
                    .join("/"),
            );
        }
        if let Some(a) = &e.area {
            self.note(
                s,
                "area",
                format!(
                    "shape:{}/origin:{}.{}/ft:{}/cells:{}",
                    a.shape,
                    a.origin[0],
                    a.origin[1],
                    a.size_ft,
                    a.squares.len()
                ),
            );
        }
        for shot in &e.shots {
            self.note(
                s,
                "target",
                format!(
                    "id:{}/cover:{:?}/hit:{}/critical:{}",
                    shot.target,
                    shot.cover,
                    shot.hit.map_or("-", |h| if h { "yes" } else { "no" }),
                    shot.critical
                ),
            );
        }
    }

    pub fn motion(&mut self, seq: u64, c: &MotionCueView, at: f64) {
        if !self.enabled {
            return;
        }
        self.note(
            seq,
            "motion",
            format!(
                "cue:{}/actor:{}/clip:{}/take:{}/anchor:{at:.1}/delay:{}/marker:{}/duration:{}",
                c.id,
                c.actor,
                id(c.clip.as_deref()),
                c.variation,
                c.delay_ms,
                c.release_ms.map_or(-1, i64::from),
                c.duration_ms
            ),
        );
    }

    /// Angles are measured on the retargeted rig. Negative signed flexion
    /// means the forearm folded behind the corrected upper arm. Track
    /// the same weighted boot vertex by index when measuring ground slip.
    #[cfg(target_arch = "wasm32")]
    pub fn rig_pose(
        &mut self,
        seq: u64,
        actor: &str,
        stage: f64,
        pose: &df_rig::IkPose<'_>,
        contact: RigContact<'_>,
    ) {
        use df_rig::StandardBone::*;
        let point = |bone| {
            pose.profile
                .node(bone)
                .map(|n| pose.placed.transform_point(pose.worlds[n].translation()))
        };
        let (Some(l), Some(r), Some(pelvis)) =
            (point(LeftUpperArm), point(RightUpperArm), point(Hips))
        else {
            return;
        };
        let chest = (l + r) * 0.5;
        let trunk = pelvis - chest;
        let span = (l - r).length().max(1e-4);
        let ribs = |p: df_rig::Vec3| {
            let d = p - chest;
            (d - trunk * (d.dot(trunk) / trunk.dot(trunk).max(1e-6)).clamp(0., 1.)).length() / span
        };
        for (side, a, b, c, leg) in [
            (
                "left",
                LeftUpperArm,
                LeftLowerArm,
                LeftHand,
                df_rig::LegSide::Left,
            ),
            (
                "right",
                RightUpperArm,
                RightLowerArm,
                RightHand,
                df_rig::LegSide::Right,
            ),
        ] {
            let (Some(s), Some(e), Some(w)) = (point(a), point(b), point(c)) else {
                continue;
            };
            let (Some(u), Some(v), Some(front)) = (
                (e - s).normalized(),
                (w - e).normalized(),
                pose.profile.bone_front(a, pose.worlds),
            ) else {
                continue;
            };
            let fold = pose.placed.transform_vector(front).dot(v - u * u.dot(v));
            let bend = u.dot(v).clamp(-1., 1.).acos().to_degrees().copysign(fold);
            let mut detail = format!(
                "actor:{actor}/stage:{stage:.1}/side:{side}/bend:{bend:.1}/elbow:{:.3}/\
                 forearm:{:.3}",
                ribs(e),
                ribs(e.lerp(w, 0.45))
            );
            use std::fmt::Write;
            if let Some(s) = contact.support {
                let _ = write!(
                    detail,
                    "/support:{:.3}/close:{:.3}",
                    s.weight, s.closed_share
                );
            }
            if let Some(arc) = contact.arc {
                let _ = write!(
                    detail,
                    "/arc:{:.4}",
                    arc[usize::from(leg == df_rig::LegSide::Right)]
                );
            }
            if let Some((i, p)) = contact
                .feet
                .support
                .iter()
                .enumerate()
                .take_while(|(_, p)| p.leg.is_some())
                .filter(|(_, p)| p.leg == Some(leg))
                .map(|(i, p)| (i, pose.placed.transform_point(p.position(pose.worlds))))
                .min_by(|(_, a), (_, b)| a.y.total_cmp(&b.y))
            {
                let gap = p.y - contact.floor.height(p.x, p.z);
                let _ = write!(
                    detail,
                    "/probe:{i}/sole:{:.4}_{:.4}_{:.4}/gap:{gap:.4}",
                    p.x, p.y, p.z
                );
            }
            self.note(seq, "rig_pose", detail);
        }
    }

    pub fn frame(&mut self, f: Frame<'_>) {
        if !self.enabled {
            return;
        }
        let dt = self
            .last_frame
            .replace(self.page)
            .map_or(0., |prev| self.page - prev);
        self.frame += 1;
        let seq = f.seq;
        let changed = self.shot != f.key || self.take != f.take;
        if changed || self.bars != Some(f.bars) || self.sound != f.sound {
            self.shot = f.key.to_owned();
            self.take = f.take.to_owned();
            self.bars = Some(f.bars);
            self.sound = f.sound;
            self.note(
                seq,
                "view",
                format!(
                    "bars:{}/audio:{}/take:{}/key:{}",
                    f.bars, f.sound, f.take, f.key
                ),
            );
        }
        self.note(
            seq,
            "frame",
            format!(
                "n:{}/s:{:.1}/dt:{dt:.1}/cpu:{:.1}/late:{:.1}/skip:{}/fps:{}/take:{}/submit:{:.1}",
                self.frame, f.stage, f.cpu, f.late, f.skips, f.fps, f.take, f.submit
            ),
        );
        // A travelling take may last just eight frames. Keep one lens
        // sample per submitted frame, including the start of a focus pull.
        self.note(
            seq,
            "lens",
            format!(
                "eye:{:.2}_{:.2}_{:.2}/aim:{:.2}_{:.2}_{:.2}/mm:{:.1}/f:{:.1}/focus:{:.2}",
                f.eye[0],
                f.eye[1],
                f.eye[2],
                f.aim[0],
                f.aim[1],
                f.aim[2],
                f.mm,
                f.aperture,
                f.focus
            ),
        );
    }

    #[cfg(target_arch = "wasm32")]
    pub fn flush(&mut self, level: &str) {
        let interval = if self.pending.len() >= 80 { 40. } else { 250. };
        if self.pending.is_empty() || self.busy.get() || self.page - self.sent < interval {
            return;
        }
        self.sent = self.page;
        // Stay safely below both the log route's entry limit (512) and its 64 KiB body limit
        // even when 5-digit record indices and 6-digit timestamps expand per-entry JSON size.
        let entries = self.pending.drain(..self.pending.len().min(80)).collect();
        let Ok(body) = serde_json::to_string(&crate::wire::VfxLogReport { entries }) else {
            return;
        };
        let address = crate::wire::vfx_log_address(level);
        let busy = self.busy.clone();
        busy.set(true);
        wasm_bindgen_futures::spawn_local(async move {
            if crate::fetch::post_text(&address, &body).await.is_err() {
                web_sys::console::warn_1(&"BATTLE review batch lost".into());
            }
            busy.set(false);
        });
    }
}

#[cfg(test)]
#[path = "review_tests.rs"]
mod tests;

pub struct Frame<'a> {
    pub seq: u64,
    pub stage: f64,
    pub cpu: f64,
    pub submit: f64,
    pub late: f64,
    pub skips: u32,
    pub fps: &'a str,
    pub bars: bool,
    pub sound: &'static str,
    pub take: &'a str,
    pub key: &'a str,
    pub eye: [f32; 3],
    pub aim: [f32; 3],
    pub mm: f32,
    pub aperture: f32,
    pub focus: f32,
}
