//! HUD synchronization, pause overlay, narration captions, grid glow logging, effect gallery,
//! and square inspection helpers.

use web_sys::Document;

use crate::camera::CameraFrame;
use crate::dice_moment::{last_reveal, told_by};
use crate::effects::EYE_SHARE;
use crate::feel::FeelEvent;
use crate::follow;
use crate::gallery::{self, Gallery};
use crate::grid_glow::{GlowEvent, Hold};
use crate::hud::element;
use crate::patina;
use crate::pause::{DemoStart, FADE_MS, PauseChange, summary as pause_summary};
use crate::pick::square_under;
use crate::turn_order::glyph_log;
use crate::vfx_play::Place;
use crate::vfx_stage::LogClock;
use crate::wire::{
    BattleView, CombatantView, CoverView, InspectView, NarrationView, PatinaSettings, Side,
    VfxLogEntry, VfxPhase,
};

use super::{
    App, DEV_PANELS_CLASS, INSPECT_HINT, NARRATION_AFTER_DICE_MS, feel_entry, performance_now_ms,
};

/// The DM's line read at `read_ms`, to show at `show_ms` (stage times), once its dice landed.
pub(super) struct NarrationDue {
    line: NarrationView,
    show_ms: f64,
    read_ms: f64,
}

/// A `feel:caption` log line of the DM's line `number`: its caption shows or goes.
fn caption_entry(number: u64, phase: VfxPhase, at_ms: f64, duration_ms: f64) -> VfxLogEntry {
    feel_entry(
        "feel:caption",
        format!("line:{number}"),
        phase,
        at_ms,
        duration_ms,
    )
}

impl App {
    /// Brings the panels (the turn order, the plates, the feed) up to what the landed rolls tell
    /// at `now_ms` (`dice_moment::told_by`); once the last has landed they show the battle as read.
    pub(super) fn tell(&mut self, now_ms: f64) {
        let Some(battle) = &self.battle else {
            return;
        };
        let told = told_by(battle, &self.told, &self.told_reveals, now_ms);
        self.told_active = told.active.clone();
        // A row's status glyphs changing is logged as `feel:status_glyphs`.
        if self.review.enabled {
            for c in &told.combatants {
                let Some(prev) = self.told.iter().find(|p| p.id == c.id) else {
                    continue;
                };
                if prev.hit_points != c.hit_points
                    || prev.temporary != c.temporary
                    || prev.conditions != c.conditions
                    || prev.death_saves != c.death_saves
                {
                    let subject = battle.dice_rolls.iter().rev().find(|r| {
                        r.target.as_ref() == Some(&c.id)
                            && r.health.as_ref().is_some_and(|h| {
                                h.after == c.hit_points && h.before == prev.hit_points
                            })
                    });
                    let seq = subject
                        .filter(|_| prev.hit_points != c.hit_points)
                        .map_or(self.acted_seq, |r| r.seq);
                    self.review.note(
                        seq,
                        "shown",
                        format!(
                            "id:{}/from:{}/hp:{}/temp:{}/conditions:{}/saves:{:?}/play:{now_ms:.1}",
                            c.id,
                            prev.hit_points,
                            c.hit_points,
                            c.temporary,
                            c.conditions.join("."),
                            c.death_saves
                        ),
                    );
                }
            }
        }
        let glyphs = self.ladder.show(&told, true);
        self.stage
            .record(glyph_log(&glyphs, now_ms), LogClock::Page);
        self.hud.set_battle(
            &told,
            self.reinforcement_notice
                .as_ref()
                .map_or(&[], |(ids, _)| ids.as_slice()),
        );
        self.pause_told = Some(pause_summary(&told, &self.level.name));
        self.told_at_ms = now_ms;
        // Keep the same intermediate HP steps as the plates in a volley.
        // The result of a later roll must not leak into a stance early.
        self.told = told.combatants;
        if last_reveal(&self.told_reveals).is_none_or(|last_ms| last_ms <= now_ms) {
            self.told_reveals.clear();
        }
    }

    /// Shows the pause screen as much as it shows at page time `now_ms`, and logs its show and
    /// hide.
    pub(super) fn show_pause(&mut self, now_ms: f64) {
        if let Some(change) = self.pause.overlay_change(now_ms) {
            self.log_pause(change);
        }
        if let (Some(page), Some(told)) = (&mut self.pause_page, &self.pause_told) {
            let level = if self.demo_start == DemoStart::Off && !self.cast_review {
                self.pause.shown(now_ms)
            } else {
                0.
            };
            page.show(told, level);
        }
    }

    /// Logs a pause change as `feel:pause`: the battle's pause (part `pause`) and the screen's
    /// show and hide (part `overlay`), each end with how long it lasted.
    pub(super) fn log_pause(&mut self, change: PauseChange) {
        let (part, phase, at_ms, duration_ms) = match change {
            PauseChange::Paused { at_ms } => ("pause", VfxPhase::Start, at_ms, 0.0),
            PauseChange::Resumed { at_ms, paused_ms } => ("pause", VfxPhase::End, at_ms, paused_ms),
            PauseChange::Shown { at_ms } => ("overlay", VfxPhase::Start, at_ms, FADE_MS),
            PauseChange::Hidden { at_ms, shown_ms } => ("overlay", VfxPhase::End, at_ms, shown_ms),
        };
        self.stage.record(
            vec![VfxLogEntry {
                seq: 0,
                recipe: "feel:pause".to_owned(),
                part: part.to_owned(),
                phase,
                at_ms,
                duration_ms,
                hit: None,
                play_ms: None,
            }],
            LogClock::Page,
        );
    }

    /// Tells the panels more as each waiting roll lands.
    pub(super) fn tell_landed(&mut self, now_ms: f64) {
        let landed = self
            .told_reveals
            .iter()
            .any(|&(_, at_ms)| at_ms > self.told_at_ms && at_ms <= now_ms);
        let expired = self
            .reinforcement_notice
            .as_ref()
            .is_some_and(|(_, until)| now_ms >= *until || self.exchange.contact().is_some());
        if expired {
            self.reinforcement_notice = None;
        }
        if landed || expired {
            self.tell(now_ms);
        }
    }

    /// Takes the DM's line `line` read at `now_ms`, to show once `landed_ms` (the last roll
    /// queued) has landed and a beat passed: its outcome is never told before its die shows it.
    pub(super) fn hold_narration(
        &mut self,
        line: Option<&NarrationView>,
        landed_ms: Option<f64>,
        now_ms: f64,
    ) {
        let Some(line) = line.filter(|line| line.number != self.narration_taken) else {
            return;
        };
        self.narration_taken = line.number;
        let show_ms = landed_ms.map_or(now_ms, |landed_ms| {
            now_ms.max(landed_ms + NARRATION_AFTER_DICE_MS)
        });
        self.narration_due = Some(NarrationDue {
            line: line.clone(),
            show_ms,
            read_ms: now_ms,
        });
    }

    /// Shows the DM's waiting line once its time comes, caption and clip together, the caption
    /// for the whole clip and a beat from then; logs `feel:caption` as it shows and as it goes.
    pub(super) fn show_narration(&mut self, now_ms: f64) {
        if let Some((number, shown_ms, until_ms)) = self.caption_shown
            && now_ms >= until_ms
        {
            let entry = caption_entry(number, VfxPhase::End, now_ms, now_ms - shown_ms);
            self.stage.record(vec![entry], LogClock::Play);
            self.caption_shown = None;
        }
        let Some(due) = self.narration_due.take_if(|due| now_ms >= due.show_ms) else {
            return;
        };
        let mut line = due.line;
        // A line held for its dice starts its caption and clip now; one shown at once has aged
        // since the host voiced it.
        line.age_ms = if due.show_ms > due.read_ms {
            (now_ms - due.show_ms).max(0.0) as u64
        } else {
            line.age_ms + (now_ms - due.read_ms).max(0.0) as u64
        };
        let left_ms = f64::from(line.caption_ms) - line.age_ms as f64;
        if left_ms <= 0.0 {
            return;
        }
        self.hud.set_narration(Some(&line));
        if let Some(audio) = &mut self.audio {
            audio.narrate(&line, now_ms);
        }
        let entry = caption_entry(line.number, VfxPhase::Start, now_ms, left_ms);
        self.stage.record(vec![entry], LogClock::Play);
        self.caption_shown = Some((line.number, now_ms, now_ms + left_ms));
    }

    /// or a finisher.
    pub(super) fn grid_hold(&self) -> Hold {
        if self
            .battle
            .as_ref()
            .is_some_and(|battle| battle.phase == "ended" || battle.winner.is_some())
        {
            return Hold::Ended;
        }
        let document = self.window.document();
        let dice = document
            .as_ref()
            .and_then(Document::body)
            .is_some_and(|body| body.class_list().contains("dice-moment"));
        let finisher = document
            .as_ref()
            .and_then(|document| document.query_selector(".finisher-on").ok().flatten())
            .is_some();
        let opening = self.intro.is_playing()
            || self
                .battle
                .as_ref()
                .is_some_and(|battle| battle.opening.is_some());
        // The lines wait for the scan: until its first splats are in, the table is not shown.
        let loading = self.splats.resident_splats() == 0;
        if finisher || opening || loading {
            Hold::Moment
        } else if dice {
            Hold::Dice
        } else {
            Hold::Clear
        }
    }

    /// Adds a grid transition to the effect log, as a `feel:grid:...` recipe.
    pub(super) fn record_glow(&mut self, event: GlowEvent, clock: LogClock) {
        self.stage.record_feel(
            vec![FeelEvent {
                kick: event.recipe,
                part: "grid",
                start: true,
                at_ms: event.at_ms,
                duration_ms: event.duration_ms,
                trauma: 0.0,
            }],
            clock,
        );
    }

    pub(super) fn now_ms(&self) -> f64 {
        performance_now_ms(&self.window)
    }

    /// Puts the tool panels (level and keys, feed, look settings, performance) on the TV or takes
    /// them off at `now_ms` (the page's clock), and logs it as `feel:dev_panels`. Their keys work
    /// either way.
    pub(super) fn set_dev_panels(&mut self, on: bool, now_ms: f64) {
        self.dev_panels = on;
        if !on {
            self.set_gallery(false, now_ms);
        }
        if let Some(body) = self.window.document().as_ref().and_then(Document::body) {
            let _ = body.class_list().toggle_with_force(DEV_PANELS_CLASS, on);
        }
        let entry = feel_entry(
            "feel:dev_panels",
            if on { "on" } else { "off" }.to_owned(),
            VfxPhase::Start,
            now_ms,
            0.0,
        );
        self.stage.record(vec![entry], LogClock::Page);
    }

    /// Sets the picture's patina at `now_ms` (the page's clock), logged as `feel:patina` (part
    /// `patina::log_part`).
    pub(super) fn set_patina(&mut self, patina: PatinaSettings, now_ms: f64) {
        self.patina = patina;
        let entry = feel_entry(
            "feel:patina",
            patina::log_part(&patina),
            VfxPhase::Start,
            now_ms,
            0.0,
        );
        self.stage.record(vec![entry], LogClock::Page);
    }

    /// Opens or closes the effect gallery (only with the tool panels shown, and the effect library
    /// loaded), logged as `feel:gallery` `on` or `off`.
    pub(super) fn set_gallery(&mut self, on: bool, now_ms: f64) {
        if on {
            self.demo_start = DemoStart::Off;
            let _ = self.canvas.remove_attribute("data-preparing");
        }
        if on == self.gallery.is_some() {
            return;
        }
        if on {
            let document = self.window.document();
            let (Some(manifest), Some(document)) = (self.stage.library(), document.as_ref()) else {
                return;
            };
            let Some(caption) = element(document, "div", "gallery-caption") else {
                return;
            };
            if document
                .body()
                .and_then(|body| body.append_child(&caption).ok())
                .is_none()
            {
                return;
            }
            self.gallery = Some((Gallery::new(gallery::entries(manifest)), caption));
            // The battle waits on the host while the gallery plays.
            if self.battle.as_ref().is_some_and(|battle| !battle.paused) {
                self.gallery_held = true;
                self.hold_battle(true);
            }
        } else if let Some((_, caption)) = self.gallery.take() {
            caption.remove();
            if self.gallery_held {
                self.hold_battle(false);
            }
        }
        let entry = feel_entry(
            "feel:gallery",
            if on { "on" } else { "off" }.to_owned(),
            VfxPhase::Start,
            now_ms,
            0.0,
        );
        self.stage.record(vec![entry], LogClock::Page);
    }

    /// The gallery's two figures at `now_ms`: the first standing hero and the first standing foe.
    pub(super) fn gallery_pair(
        &self,
        now_ms: f64,
    ) -> Option<[(&CombatantView, follow::Figure); 2]> {
        self.gallery.as_ref()?;
        let battle = self.battle.as_ref()?;
        let first = |side: Side| {
            battle.combatants.iter().find_map(|combatant| {
                (combatant.side == side)
                    .then(|| self.camera_figure(combatant, now_ms))
                    .flatten()
                    .map(|figure| (combatant, figure))
            })
        };
        Some([first(Side::Heroes)?, first(Side::Enemies)?])
    }

    /// Plays the gallery's next look at `now_ms` (the stage's clock) when one is due, between its
    /// two figures, and names it in the caption; logged as `gallery:<section>:<id>`.
    pub(super) fn play_gallery(&mut self, now_ms: f64) {
        let Some([(actor, from), (target, to)]) = self.gallery_pair(now_ms) else {
            return;
        };
        let (actor, target) = (actor.clone(), target.clone());
        let Some(battle) = self.battle.as_ref() else {
            return;
        };
        let grid = battle.grid.clone();
        let Some((gallery, caption)) = &mut self.gallery else {
            return;
        };
        let Some((entry, at, count)) = gallery.due(now_ms) else {
            return;
        };
        let kept = gallery.family().map_or_else(
            || "every family".to_owned(),
            |family| format!("{family} only"),
        );
        caption.set_text_content(Some(&format!(
            "{} ({at} of {count}, {kept}; arrows step and filter, E closes)",
            entry.caption()
        )));
        let line = entry.line(
            self.gallery_seq,
            (&actor.id, [actor.col, actor.row]),
            (&target.id, [target.col, target.row]),
            (grid.cols, grid.rows),
        );
        self.gallery_seq += 1;
        let models = &self.models;
        let place_of = |id: &str| {
            let figure = if id == actor.id {
                from
            } else if id == target.id {
                to
            } else {
                return None;
            };
            let eye = [
                figure.feet[0],
                figure.feet[1] + figure.height_m * EYE_SHARE,
                figure.feet[2],
            ];
            Some((
                Place {
                    base: figure.feet,
                    eye,
                    height_m: figure.height_m,
                    hand: None,
                    chest: models.anchors(id).map(|anchors| anchors.chest),
                },
                now_ms,
            ))
        };
        self.stage.stage(&line, &grid, &place_of, None, now_ms, &[]);
        let entry_log = VfxLogEntry {
            seq: line.seq,
            recipe: format!("gallery:{}:{}", entry.section.key(), entry.id),
            part: format!(
                "kind:{}/form:{}/family:{}",
                entry.kind.key(),
                entry.form.key(),
                entry.family
            ),
            phase: VfxPhase::Start,
            at_ms: now_ms,
            duration_ms: gallery::STEP_MS,
            hit: None,
            play_ms: None,
        };
        self.stage.record(vec![entry_log], LogClock::Stage);
    }

    /// Points the inspect mode at the square under the pointer seen through `camera` on a page
    /// `css` wide and high, and gives the overlay the effects shown at `now_ms`.
    pub(super) fn update_effects(&mut self, camera: &CameraFrame, css: (f32, f32), now_ms: f64) {
        let Some(battle) = &self.battle else {
            return;
        };
        if self.inspecting {
            let square = self.pointer.and_then(|pointer| {
                square_under(&battle.grid, pointer, camera.eye, |point| {
                    camera.project(point, css.0, css.1)
                })
            });
            if self.effects.set_inspected(square) {
                match square {
                    Some(square) => self.ask_inspect(square),
                    None => self.hud.set_inspect(Some(INSPECT_HINT)),
                }
            }
        }
        if self.effects.any() || self.effects_drawn {
            let Some(battle) = &self.battle else {
                return;
            };
            let triangles = self.effects.build(&battle.grid, now_ms);
            self.overlay
                .set_effects(&self.gpu.device, &self.gpu.queue, &triangles);
            self.effects_drawn = !triangles.is_empty();
        }
    }
}

/// The inspect mode's line for `seen`, naming its combatant from `battle`.
pub(super) fn inspect_text(seen: &InspectView, battle: Option<&BattleView>) -> String {
    let place = format!("Square ({}, {})", seen.col, seen.row);
    let Some(height_m) = seen.height_m.filter(|_| seen.open) else {
        return format!("{place}: no floor");
    };
    let from = seen.from.as_ref().map(|id| {
        battle
            .and_then(|battle| {
                battle
                    .combatants
                    .iter()
                    .find(|combatant| &combatant.id == id)
            })
            .map_or(id.as_str(), |combatant| combatant.name.as_str())
    });
    let cover = match seen.cover {
        Some(CoverView::None) | None => "no cover",
        Some(CoverView::Half) => "half cover",
        Some(CoverView::ThreeQuarters) => "three-quarters cover",
        Some(CoverView::Total) => "total cover",
    };
    match (from, seen.distance_ft) {
        (Some(from), Some(distance_ft)) => {
            format!("{place}: floor {height_m:.2} m - from {from}: {cover}, {distance_ft} ft")
        }
        _ => format!("{place}: floor {height_m:.2} m"),
    }
}
