use std::collections::BTreeMap;

use wasm_bindgen_futures::spawn_local;

use super::VfxStage;
use crate::feel::FeelEvent;
use crate::fetch;
use crate::vfx_play::{Aim, Landing, Place, ShotPreview, Staged, StagedArea};
use crate::vfx_shapes::{SpellAura, SpellCast};
use crate::weapons::{BladeSwingSample, BowstringDraw, WeaponSlotKind};
use crate::wire::{CueKind, FeedLine, GridView, VfxLogEntry, VfxPhase, vfx_log_address};

/// The effects' log is sent at most this often, in milliseconds.
const LOG_EVERY_MS: f64 = 1000.0;

/// The clock an entry for the effect log was timed on: the log keeps the page's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogClock {
    /// The page's (wall time, running on through a pause).
    Page,
    /// The play clock (`pause::PauseClock::play_ms`): the page's less every pause.
    Play,
    /// The stage's, which figures and effects run on: the play clock slowed by a hit-stop.
    Stage,
}

impl VfxStage {
    /// Takes the play clock's reading `play_ms` while the page's reads `page_ms`, for entries
    /// timed on it.
    pub fn set_play_clock(&mut self, page_ms: f64, play_ms: f64) {
        self.play_clock = (page_ms, play_ms);
    }

    /// Takes the stage clock's reading `stage_ms` while the page's reads `page_ms`, for entries
    /// timed on it.
    pub fn set_stage_clock(&mut self, page_ms: f64, stage_ms: f64) {
        self.stage_clock = (page_ms, stage_ms);
    }

    /// `entries` timed on `clock`, put on the page's clock.
    pub(super) fn on_page_clock(
        &self,
        mut entries: Vec<VfxLogEntry>,
        clock: LogClock,
    ) -> Vec<VfxLogEntry> {
        let (page_ms, clock_ms) = match clock {
            LogClock::Page => return entries,
            LogClock::Play => self.play_clock,
            LogClock::Stage => self.stage_clock,
        };
        VfxLogEntry::onto_page_clock(&mut entries, page_ms, clock_ms);
        entries
    }

    /// Fraction of one displayed frame over which the shutter is open.
    /// Only translucent moving spell heads need this local integration.
    pub fn set_exposure(&mut self, share: f32) {
        self.exposure_share = share;
    }

    pub fn showcase(
        &mut self,
        aura: Option<SpellAura>,
        cast: Option<SpellCast>,
        shot: Option<ShotPreview>,
    ) {
        self.shot = shot;
        self.preview = aura;
        self.cast = cast;
    }

    /// Plays `line`'s cue on `grid`, its creatures where `place_of` says they stood and when they
    /// were ready; a feature as the attack of kind `delivery` that delivers it shows it
    /// (`VfxManifest::delivered`). Nothing without a cue or before the library is loaded.
    pub fn stage(
        &mut self,
        line: &FeedLine,
        grid: &GridView,
        place_of: &dyn Fn(&str) -> Option<(Place, f64)>,
        delivery: Option<(u64, CueKind)>,
        now_ms: f64,
        touched: &[&str],
    ) {
        let (Some(manifest), Some(cue)) = (&self.library, &line.cue) else {
            return;
        };
        let look = manifest.look(cue, line.area.as_ref().map(|area| area.shape.as_str()));
        let accent = delivery.filter(|(_, kind)| {
            matches!(kind, CueKind::Melee | CueKind::Ranged)
                && cue.feature.is_some()
                && cue.kind == CueKind::Target
                && line.shots.is_empty()
                && line.target.is_some()
                && look.form.is_strike()
        });
        let look = match delivery {
            Some((_, by)) if cue.feature.is_some() => manifest.delivered(look, by),
            _ => look,
        };
        let family = self.families.get(&look.family).copied().unwrap_or(0);
        let rider = look
            .rider
            .as_ref()
            .and_then(|rider| self.families.get(rider).copied());
        let actor = line
            .actor
            .as_deref()
            .and_then(|id| Some((id.to_owned(), place_of(id)?)));
        let ready_ms = actor.as_ref().map_or(now_ms, |(_, (_, ready))| *ready);
        let mut aims: Vec<Aim> = line
            .shots
            .iter()
            .filter_map(|shot| {
                Some(Aim {
                    id: shot.target.clone(),
                    place: place_of(&shot.target)?.0,
                    hit: shot.hit,
                    critical: shot.critical,
                })
            })
            .collect();
        if aims.is_empty() {
            for &id in touched {
                if let Some((place, _)) = place_of(id) {
                    aims.push(Aim {
                        id: id.into(),
                        place,
                        hit: Some(true),
                        critical: false,
                    });
                }
            }
        }
        // A feature draws no line of fire: it is aimed at its line's target.
        if aims.is_empty()
            && cue.feature.is_some()
            && let Some(target) = &line.target
            && let Some((place, _)) = place_of(target)
        {
            aims.push(Aim {
                id: target.clone(),
                place,
                hit: None,
                critical: false,
            });
        }
        let floor =
            |square: Option<[u16; 2]>| square.map(|[col, row]| grid.square_centre_m(col, row));
        let area = matches!(cue.kind, CueKind::Area | CueKind::Zone)
            .then(|| line.area.as_ref().map(|area| StagedArea::on(grid, area)))
            .flatten();
        let staged = Staged {
            seq: line.seq,
            look,
            family,
            actor: actor.map(|(id, (place, _))| (id, place)),
            aims,
            area,
            from: floor(cue.from),
            to: floor(cue.to),
            ready_ms,
            rider,
        };
        if let Some((attack, _)) = accent {
            self.play.accent(attack, staged);
        } else {
            self.play.add(&staged);
        }
    }

    /// Forgets every effect (a restarted battle).
    pub fn clear(&mut self) {
        self.play.clear();
        self.footsteps.clear();
    }

    pub fn charge_release(&self, actor: &str, now_ms: f64) -> Option<f64> {
        self.play.charge_release(actor, now_ms)
    }

    pub fn pose_casts(&mut self, now_ms: f64, anchors: impl Fn(&str) -> Option<[[f32; 3]; 2]>) {
        self.play.pose_casts(now_ms, anchors);
    }

    pub fn pose_blow(&mut self, seq: u64, now_ms: f64, point: Option<[f32; 3]>) {
        self.play.pose_blow(seq, now_ms, point);
    }

    pub fn place_melee_contact(
        &mut self,
        seq: u64,
        now_ms: f64,
        tip: [f32; 3],
        chest: Option<[f32; 3]>,
    ) {
        self.play.place_melee_contact(seq, now_ms, tip, chest);
    }

    pub fn follow_contact(
        &mut self,
        now_ms: f64,
        chest: impl Fn(&str) -> Option<([f32; 3], df_rig::Quat)>,
    ) {
        self.play.follow_contact(now_ms, chest);
    }

    pub fn clear_ally(&mut self, seq: u64) {
        self.play.clear_ally(seq);
    }

    /// What landed in the cues staged since the last call (`vfx_play::Landing`).
    pub fn take_landings(&mut self) -> Vec<Landing> {
        self.play.take_landings()
    }

    /// What `take_landings` would take, left in place (the sound cues read it first).
    pub fn landings(&self) -> &[Landing] {
        self.play.landings()
    }

    pub fn missile_at(&self, seq: u64, now_ms: f64) -> Option<[f32; 3]> {
        self.play.missile_at(seq, now_ms)
    }

    pub fn launch_ms(&self, seq: u64) -> Option<f64> {
        self.play.launch_ms(seq)
    }

    /// The effect parts started and ended since the log was last sent, oldest first (the sound
    /// cues read the ones a frame adds).
    pub fn logged(&self) -> &[VfxLogEntry] {
        &self.log.entries
    }

    /// Adds `entries` timed on `clock` (the figures' animation, `anim:` recipes, the captions,
    /// the pause and the frame timings) to the effect log, on the page's clock.
    pub fn record(&mut self, entries: Vec<VfxLogEntry>, clock: LogClock) {
        let entries = self.on_page_clock(entries, clock);
        self.log.entries.extend(entries);
    }

    /// Adds the camera feel's timings, timed on `clock`, to the effect log as `feel:<kick>`
    /// recipes.
    pub fn record_feel(&mut self, events: Vec<FeelEvent>, clock: LogClock) {
        let entries = events
            .into_iter()
            .map(|event| VfxLogEntry {
                seq: 0,
                recipe: format!("feel:{}", event.kick),
                part: event.part.to_owned(),
                phase: if event.start {
                    VfxPhase::Start
                } else {
                    VfxPhase::End
                },
                at_ms: event.at_ms,
                duration_ms: event.duration_ms,
                hit: None,
                play_ms: None,
            })
            .collect();
        self.record(entries, clock);
    }

    /// Records live swinging blade samples (all held blades — one-handed, two-handed, daggers,
    /// main-hand and off-hand) so `VfxPlay` emits `Mask::Swing` (`swing_mask`) crescent trails.
    pub fn set_blade_swings(
        &mut self,
        swings: &BTreeMap<(String, WeaponSlotKind), BladeSwingSample>,
    ) {
        let steel = self.family("steel");
        for ((id, _), sample) in swings {
            self.play.record_blade_swing(id, *sample, steel);
        }
    }

    /// Blade exposure is handled by BattleScene once, after camera blur.
    pub fn set_bowstrings(
        &mut self,
        bowstrings: &BTreeMap<String, BowstringDraw>,
        slings: &[crate::figures::Vertex],
    ) {
        self.slings.clear();
        self.slings.extend_from_slice(slings);
        self.bowstrings.clear();
        self.bowstrings.extend(bowstrings.values().copied());
        for string in self.bowstrings.iter().filter(|s| s.is_drawing) {
            self.play.align_arrow(string.seq, string.arrow_origin());
        }
    }

    /// Sends the effects started and ended since the last report to the host, at most every
    /// `LOG_EVERY_MS`; a report the host does not take is dropped, not retried.
    pub fn flush_log(&mut self, now_ms: f64) {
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
            // The fight goes on without its effect log; the host records what reaches it.
            let _ = fetch::post_text(&address, &body).await;
        });
    }
}
