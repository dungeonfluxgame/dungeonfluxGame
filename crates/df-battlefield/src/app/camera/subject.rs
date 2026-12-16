//! Camera subject selection, local eye-height floor clearance, UI-panel room computation,
//! and combatant focus cycling.

use wasm_bindgen::JsCast;
use web_sys::HtmlElement;

use crate::animator::SPELL_EVENT;
use crate::director::Focus;
use crate::follow::{self, Subject, framing};
use crate::motion::space_centre;
use crate::wire::CreatureSize;

use super::super::state::spell_subject;
use super::super::{
    App, EYE_CLEARANCE_M, LOCAL_FLOOR_M, RESULT_CORNER, SURVIVORS_KEY, TARGET_KEY, WALK_LEAD_MS,
};

impl App {
    /// the room never tips the camera into a plunge; with no subject (Home, a free camera) over
    /// the highest floor anywhere. The follow keeps its eye out of solid squares itself
    /// (`follow::Scenery::covers`). The roof cutaway (a development option) does not raise it:
    /// the view cut clears the eye's way.
    pub(in crate::app) fn lowest_eye_m(&self, subject: Option<&Subject>) -> f32 {
        let Some(battle) = self.battle.as_ref() else {
            return f32::NEG_INFINITY;
        };
        let grid = &battle.grid;
        let Some(subject) = subject else {
            let floors = grid.heights.iter().flatten();
            return floors.fold(grid.origin_m[1], |high, floor| high.max(*floor)) + EYE_CLEARANCE_M;
        };
        let mut filmed: Vec<[f32; 3]> =
            subject.figures().iter().map(|figure| figure.feet).collect();
        match *subject {
            Subject::Move { ahead, .. } => filmed.push(ahead),
            Subject::Area { centre, .. } => filmed.push(centre),
            Subject::Idle(_) | Subject::TwoShot { .. } => {}
        }
        let near = |col: u16, row: u16| {
            let x = grid.origin_m[0] + (f32::from(col) + 0.5) * grid.square_m;
            let z = grid.origin_m[2] + (f32::from(row) + 0.5) * grid.square_m;
            filmed
                .iter()
                .any(|feet| (feet[0] - x).hypot(feet[2] - z) <= LOCAL_FLOOR_M)
        };
        let local = (0..grid.rows)
            .flat_map(|row| (0..grid.cols).map(move |col| (col, row)))
            .filter(|&(col, row)| near(col, row))
            .filter_map(|(col, row)| grid.height_m(col, row))
            .fold(f32::NEG_INFINITY, f32::max);
        filmed.iter().fold(local, |high, feet| high.max(feet[1])) + EYE_CLEARANCE_M
    }

    /// Where the follow films at this moment: the screen clear of the turn order and the panels
    /// shown (`follow::Frame::around`), the roll result ribbon avoided, the grid's scenery and the
    /// lowest the eye may be for `subject` (`lowest_eye_m`).
    pub(super) fn camera_room(&self, css: (f32, f32), subject: Option<&Subject>) -> follow::Room {
        let (width, height) = (css.0.max(1.0), css.1.max(1.0));
        let mut panels = Vec::new();
        if let Some(document) = self.window.document() {
            for selector in [".ladder", ".hud", ".feed", ".controls", ".perf", ".banner"] {
                let Some(found) = document
                    .query_selector(selector)
                    .ok()
                    .flatten()
                    .and_then(|found| found.dyn_into::<HtmlElement>().ok())
                else {
                    continue;
                };
                if found.has_attribute("data-off") || found.class_list().contains("hidden") {
                    continue;
                }
                // A fixed panel's offsets are the page's; a hidden one has no size.
                let (left, top) = (found.offset_left() as f32, found.offset_top() as f32);
                let (wide, high) = (found.offset_width() as f32, found.offset_height() as f32);
                if wide < 1.0 || high < 1.0 {
                    continue;
                }
                panels.push(follow::Panel {
                    edges: [
                        left / width,
                        top / height,
                        (left + wide) / width,
                        (top + high) / height,
                    ],
                    rail: selector == ".ladder",
                });
            }
        }
        follow::Room {
            frame: follow::Frame::around(&panels, RESULT_CORNER),
            scenery: self
                .battle
                .as_ref()
                .map(|battle| follow::Scenery::of(&battle.grid))
                .unwrap_or_default(),
            view_cut: self.view_cut.enabled(),
            lowest_eye_m: self.lowest_eye_m(subject),
        }
    }

    /// Who the camera films at `now_ms` and how: a held combatant standing; following, the active
    /// combatant walking (framed ahead of itself), aiming at its newest target this turn (a
    /// two-shot), casting over an area, or standing. With the id of the acting figure and its
    /// target, for the log.
    pub(super) fn camera_subject(&mut self, now_ms: f64) -> Option<(String, Subject)> {
        let focus = self.director.current(now_ms).clone();
        let battle = self.battle.as_ref()?;
        let figure = |id: &str| {
            let mover = self.movers.get(id)?;
            let combatant = battle
                .combatants
                .iter()
                .find(|combatant| combatant.id == id)?;
            Some(follow::Figure {
                feet: mover.at(now_ms),
                height_m: self.figure_height_m(combatant),
            })
        };
        if let (Focus::Follow, Some([(actor, from), (target, to)])) =
            (&focus, self.gallery_pair(now_ms))
        {
            return Some((
                format!("gallery/{}/target:{}", actor.id, target.id),
                Subject::TwoShot {
                    actor: from,
                    target: to,
                },
            ));
        }
        // Once the last die has told the battle's end, the follow frames the winners standing.
        let won = self
            .pause_told
            .as_ref()
            .and_then(|told| told.winner)
            .or_else(|| {
                // The combatant insert can finish a few frames before the HUD
                // acknowledges victory. Never cut back to the resolved attack.
                let outgoing = self.planned_shot.as_ref()?.take?;
                if matches!(outgoing.name, "landing" | "victory") {
                    battle
                        .winner
                        .as_deref()
                        .and_then(crate::wire::Side::from_key)
                } else {
                    None
                }
            });
        if let (Focus::Follow, Some(side)) = (&focus, won) {
            let standing: Vec<follow::Figure> = battle
                .combatants
                .iter()
                .filter(|combatant| combatant.side == side && combatant.hit_points > 0)
                .filter_map(|combatant| figure(&combatant.id))
                .collect();
            let points: Vec<[f32; 3]> = standing
                .iter()
                .flat_map(|figure| {
                    let [x, y, z] = figure.feet;
                    [figure.feet, [x, y + figure.height_m, z]]
                })
                .collect();
            if let (Some(first), Some(spread)) = (standing.first(), framing(&points, 0.5)) {
                // The area lies on the floor: its centre at the lowest feet, not mid-height.
                let floor = standing
                    .iter()
                    .fold(f32::INFINITY, |low, figure| low.min(figure.feet[1]));
                let subject = Subject::Area {
                    actor: *first,
                    centre: [spread.centre[0], floor, spread.centre[2]],
                    radius_m: spread.radius_m,
                };
                return Some((format!("{SURVIVORS_KEY}{}", side.key()), subject));
            }
        }
        if let Some(group) = &self.reinforcement_shot
            && let Some(id) = group.ids.get(group.ids.len() / 2)
            && let Some(entry) = figure(id)
        {
            return Some((id.clone(), Subject::Idle(entry)));
        }
        let active = match focus {
            Focus::Combatant(id) => return Some((id.clone(), Subject::Idle(figure(&id)?))),
            Focus::Follow => {
                // Keep end-of-turn saving throws framed on their roller through reveal
                // even after the server advances `battle.active` to the next combatant,
                // unless the active caster is still performing their spell chant.
                let active_acting = self
                    .told_active
                    .as_deref()
                    .or(battle.active.as_deref())
                    .is_some_and(|id| self.models.is_acting(id, now_ms));
                if !active_acting
                    && let Some(roller) = self.dice.active_save_roller()
                    && battle.active.as_deref() != Some(roller)
                    && let Some(saving) = figure(roller)
                {
                    return Some((format!("save/{roller}"), Subject::Idle(saving)));
                }
                self.told_active.as_deref().or(battle.active.as_deref())?
            }
            Focus::Battle | Focus::Free => return None,
        };
        let actor = figure(active)?;
        let mover = self.movers.get(active)?;
        if mover.walk.moving(now_ms) {
            let ahead = mover.walk.at(now_ms + WALK_LEAD_MS);
            return Some((
                active.to_owned(),
                Subject::Move {
                    walker: actor,
                    ahead,
                },
            ));
        }
        // Initiative often advances on the same tick as the last step.
        // Keep the subject through the crest, yielding to the next action
        // before release. Manual focus, new movement and victory already won.
        if let Some(id) = self
            .camera_shot
            .as_ref()
            .and_then(|shot| shot.key.strip_prefix("move/actor:"))
            && let Some(previous) = self.movers.get(id)
            // A queued attack owns the camera before the dice launch.
            // Latching them in the outgoing track can put the landing
            // outside the incoming two-shot on a slow frame.
            && self.dice.attack_sequence().is_none()
            && (0.0..825.).contains(&(now_ms - previous.walk.finished_ms()))
            && self
                .exchange
                .release()
                .or(self.exchange.contact())
                .is_none_or(|(_, at)| at < previous.walk.finished_ms() || now_ms + 475. < at)
            && let Some(walker) = figure(id)
        {
            return Some((
                id.to_owned(),
                Subject::Move {
                    walker,
                    ahead: walker.feet,
                },
            ));
        }
        // Ignore later blows in the same packet until their setup starts.
        let beat = self.exchange.contact().map(|(seq, _)| seq);
        let acted = battle.feed.iter().rev().find(|line| {
            if beat.is_some_and(|seq| line.seq > seq) {
                return false;
            }
            line.seq > self.turn_started_seq
                && line.actor.as_deref() == Some(active)
                && (line.target.is_some() || line.area.is_some() || !line.shots.is_empty())
        });
        if let Some(line) = acted
            && line.kind == SPELL_EVENT
            && let Some(id) =
                spell_subject(line, battle).or_else(|| crate::motion::Aim::action_target(line))
            && id != active
            && let Some(target) = figure(id)
        {
            return Some((
                format!("{active}{TARGET_KEY}{id}"),
                Subject::TwoShot { actor, target },
            ));
        }
        if let Some(area) = acted.and_then(|line| line.area.as_ref())
            && !area.squares.is_empty()
        {
            let grid = &battle.grid;
            let squares: Vec<[f32; 3]> = area
                .squares
                .iter()
                .map(|&[col, row]| space_centre(grid, col, row, CreatureSize::Medium))
                .collect();
            if let Some(spread) = framing(&squares, grid.square_m * 0.5) {
                let subject = Subject::Area {
                    actor,
                    centre: spread.centre,
                    radius_m: spread.radius_m,
                };
                return Some((format!("{active}/area"), subject));
            }
        }
        if let Some(target_id) = acted.and_then(crate::motion::Aim::action_target)
            && target_id != active
            && let Some(target) = figure(target_id)
        {
            return Some((
                format!("{active}{TARGET_KEY}{target_id}"),
                Subject::TwoShot { actor, target },
            ));
        }
        Some((active.to_owned(), Subject::Idle(actor)))
    }

    /// The next combatant after the one in focus (or the active one), in the battle's order.
    pub(in crate::app) fn next_combatant(&self, previous: bool) -> Option<String> {
        let battle = self.battle.as_ref()?;
        let current = match self.director.focus() {
            Focus::Combatant(id) => Some(id.as_str()),
            _ => battle.active.as_deref(),
        };
        let ids: Vec<&str> = battle
            .combatants
            .iter()
            .map(|combatant| combatant.id.as_str())
            .collect();
        let index = current.and_then(|current| ids.iter().position(|id| *id == current));
        let next = if previous {
            (index.unwrap_or(0) + ids.len().max(1) - 1) % ids.len().max(1)
        } else {
            index.map_or(0, |index| (index + 1) % ids.len().max(1))
        };
        ids.get(next).map(|id| (*id).to_owned())
    }
}
