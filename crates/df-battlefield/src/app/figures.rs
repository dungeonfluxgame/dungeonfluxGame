//! Combatant figure kinematics (`Mover`/`Face`), per-frame figure staging (`place_figures`),
//! and pose/model resolution helpers.

use std::collections::{BTreeMap, HashMap};

use crate::animator::{Pace, TURN_RADIANS_PER_S, turn_toward};
use crate::bases::FigureBase;
use crate::director::Focus;
use crate::figures::{Figure, Pose, add_figure, height_m, label_over_top, modelled_label};
use crate::follow;
use crate::model_stage::{ModelInput, ModelStage};
use crate::models::{AnimProfile, AnimState};
use crate::motion::{Lunge, Walk, heading_between, space_centre};
use crate::status;
use crate::vfx_play::BLOW_AT_MS;
use crate::vfx_stage::{FigureState, LogClock, VfxStage};
use crate::wire::{CombatantView, GridView, VfxLogEntry, VfxPhase};

use super::{App, BATTLE_STANCES};

pub(super) struct Mover {
    // The rules square remains centred even when the last foot plant is offset.
    pub(super) square: [f32; 3],
    pub(super) walk: Walk,
    pub(super) lunge: Option<Lunge>,
    /// Radians about the vertical; 0 faces +Z.
    pub(super) heading: f32,
    /// A modelled figure's walk pace (`model_stage`); `None` for a sprite's.
    pub(super) pace: Option<Pace>,
    /// The heading it holds while it acts (toward its target), and from when until when.
    pub(super) face: Option<Face>,
    /// The foe it faces between its actions, once one is picked (`motion::nearest_foe`).
    pub(super) foe: Option<String>,
    pub(super) aim: crate::motion::Aim,
    /// The point a resting defender watches while an enemy closes.
    pub(super) watch_target: Option<[f32; 3]>,
    /// When it last turned, for its turning pace.
    pub(super) turned_ms: Option<f64>,
}

/// A heading an acting figure holds toward its target.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Face {
    pub(super) heading: f32,
    pub(super) from_ms: f64,
    pub(super) until_ms: f64,
}

impl Mover {
    pub(super) fn standing(at: [f32; 3], facing: [f32; 3]) -> Self {
        Self {
            square: at,
            walk: Walk::still(at),
            lunge: None,
            heading: heading_between(at, facing).unwrap_or(0.0),
            pace: None,
            face: None,
            foe: None,
            aim: Default::default(),
            watch_target: None,
            turned_ms: None,
        }
    }

    /// Where the figure stands at `now_ms`, lunge included.
    pub(super) fn at(&self, now_ms: f64) -> [f32; 3] {
        let position = self.walk.at(now_ms);
        let lunge = self.lunge.map_or([0.0; 3], |lunge| lunge.offset(now_ms));
        std::array::from_fn(|axis| position[axis] + lunge[axis])
    }

    pub(super) fn animating(&self, now_ms: f64) -> bool {
        self.walk.moving(now_ms) || self.lunge.is_some_and(|lunge| lunge.active(now_ms))
    }

    /// Turns the figure at `now_ms`: toward its lunge, along its walk, toward the target it acts
    /// on, else (when it `stands`) smoothly toward `foe_heading`, its nearest foe.
    pub(super) fn turn(
        &mut self,
        now_ms: f64,
        foe_heading: Option<f32>,
        stands: bool,
        in_duel: bool,
    ) {
        let elapsed_s = (now_ms - self.turned_ms.unwrap_or(now_ms)).max(0.0) as f32 / 1000.0;
        self.turned_ms = Some(now_ms);
        if let Some(lunge) = self.lunge.filter(|lunge| lunge.active(now_ms)) {
            self.heading = lunge.heading;
        } else if self.walk.moving(now_ms)
            && let Some(heading) = self.walk.heading(now_ms)
        {
            self.heading = heading;
        } else if (in_duel || self.aim.locked())
            && stands
            && let Some(wanted) = foe_heading
        {
            self.heading = turn_toward(self.heading, wanted, TURN_RADIANS_PER_S * elapsed_s);
        } else if let Some(face) = self
            .face
            .filter(|face| (face.from_ms..face.until_ms).contains(&now_ms))
        {
            self.heading = face.heading;
        } else if let Some(wanted) = foe_heading.filter(|_| stands) {
            // Let the gaze lead the shoulders and the feet. Slow the planted
            // pivot near its target to keep a close pass from snapping the hips.
            let rate = if self.watch_target.is_some() {
                (7. * follow::wrapped(wanted - self.heading).abs()).clamp(0.35, 3.8)
            } else {
                TURN_RADIANS_PER_S
            };
            self.heading = turn_toward(self.heading, wanted, rate * elapsed_s);
        }
    }
}

/// Whether `point` (on the floor) lies in `combatant`'s space on `grid`.
pub(super) fn covers(grid: &GridView, combatant: &CombatantView, point: [f32; 3]) -> bool {
    let reach = f32::from(combatant.size.squares()) * grid.square_m * 0.5;
    let centre = space_centre(grid, combatant.col, combatant.row, combatant.size);
    (point[0] - centre[0]).abs() < reach && (point[2] - centre[2]).abs() < reach
}

/// The pose `combatant`'s figure shows at `now_ms`: the one `held` keeps until its rolls land,
/// else its own.
pub(super) fn pose_shown(
    held: &BTreeMap<String, (Pose, f64)>,
    combatant: &CombatantView,
    now_ms: f64,
) -> Pose {
    match held.get(&combatant.id) {
        Some(&(pose, until_ms)) if now_ms < until_ms => pose,
        _ => pose_of(combatant),
    }
}

/// When a modelled figure's effect of action `state` leaves its body after the action starts,
/// in milliseconds: a spell or missile at its release, a blow just before it lands (it lands
/// `BLOW_AT_MS` after); `None` for a sprite.
pub(super) fn leaves_ms(
    models: &ModelStage,
    target: (Option<&str>, Option<&str>),
    profile: &AnimProfile,
    state: AnimState,
    variant: u64,
) -> Option<f64> {
    let release_ms = models
        .release_ms_for(target.0, target.1, profile, state, variant)
        .filter(|release_ms| *release_ms > 0.0)?;
    Some(match state {
        AnimState::Cast | AnimState::Ranged | AnimState::Thrown => release_ms,
        _ => (release_ms - BLOW_AT_MS).max(0.0),
    })
}

/// Resolves `(built_in_art_for_model, custom_model_url, anim_profile)` for `combatant`.
/// A combatant carrying custom Look Studio visuals (`model_url`, `standee_url`, or `portrait_url`)
/// never falls back to a mismatched demo 3D character; it uses its own `model_url` when ready or
/// its custom cutout standee otherwise.
pub(super) fn combatant_model_target<'a>(
    stage: &'a VfxStage,
    combatant: &'a CombatantView,
) -> (Option<&'a str>, Option<&'a str>, AnimProfile) {
    let model_url = combatant
        .visual
        .as_ref()
        .and_then(|visual| visual.model_url.as_deref());
    let has_custom_2d = combatant
        .visual
        .as_ref()
        .is_some_and(|visual| visual.standee_url.is_some() || visual.portrait_url.is_some());
    let model_art = if model_url.is_some() || has_custom_2d {
        None
    } else {
        crate::battle_cast::art(
            &combatant.id,
            &combatant.kind,
            stage.art_id(&combatant.id, &combatant.kind, combatant.size),
        )
    };
    let mut profile = AnimProfile::from_combatant(&combatant.kind, combatant.visual.as_ref());
    // The default party sheet uses the fighter class for both leads. The
    // archer's role is carried by the seat id, unlike generated NPC archers.
    if (combatant.kind == "fighter_longbow" || combatant.id == "hero_archer")
        && profile.anim_style.is_none()
        && model_url.is_none()
    {
        profile.anim_style = Some("archer".into());
    }
    (model_art, model_url, profile)
}

pub(super) fn procedural_wolf(c: &CombatantView) -> bool {
    crate::battle_cast::wolf(&c.kind)
        && !c.visual.as_ref().is_some_and(|v| {
            v.standee_url.is_some() || v.portrait_url.is_some() || v.model_url.is_some()
        })
}

/// Whether two figures stand on the same spot: one is the other.
pub(super) fn same_spot(a: [f32; 3], b: [f32; 3]) -> bool {
    (a[0] - b[0]).hypot(a[2] - b[2]) < 0.05
}

/// A staff's cast travels across the torso. The camera and the spell
/// origin must agree on whether the figure carries one.
pub(super) fn staff_caster(actor: &CombatantView) -> bool {
    actor
        .visual
        .as_ref()
        .and_then(|v| v.loadout.as_ref())
        .is_some_and(|held| {
            [held.main_hand.as_deref(), held.focus.as_deref()]
                .into_iter()
                .flatten()
                .filter_map(crate::weapons::srd_weapon_spec)
                .any(|spec| spec.class == df_rig::WeaponClass::Staff)
        })
}

/// How `combatant` stands: dead, down (unconscious or dying), prone or standing.
pub(super) fn pose_of(combatant: &CombatantView) -> Pose {
    let has = |key: &str| {
        combatant
            .conditions
            .iter()
            .any(|condition| condition == key)
    };
    if has("dead") {
        Pose::Dead
    } else if combatant.hit_points <= 0 || has("unconscious") {
        Pose::Down
    } else if has("prone") {
        Pose::Prone
    } else {
        Pose::Standing
    }
}

impl App {
    /// Builds the figures at their places at `now_ms` when they move, and returns each
    /// combatant's label point above its head.
    pub(super) fn place_figures(&mut self, now_ms: f64) -> BTreeMap<String, [f32; 3]> {
        let previous_ms = std::mem::replace(&mut self.figures_at_ms, now_ms);
        let animating = self.wildlife.active()
            || self.movers.values().any(|mover| mover.animating(now_ms))
            || self.battle.as_ref().is_some_and(|battle| {
                battle
                    .combatants
                    .iter()
                    .any(|c| crate::battle_cast::wolf(&c.kind))
            });
        let mut anchors = BTreeMap::new();
        let Some(battle) = &self.battle else {
            return anchors;
        };
        let mut combatants_by_id: HashMap<&str, usize> =
            HashMap::with_capacity(battle.combatants.len());
        for (index, combatant) in battle.combatants.iter().enumerate() {
            combatants_by_id
                .entry(combatant.id.as_str())
                .or_insert(index);
        }
        let mut told_by_id: HashMap<&str, usize> = HashMap::with_capacity(self.told.len());
        for (index, combatant) in self.told.iter().enumerate() {
            told_by_id.entry(combatant.id.as_str()).or_insert(index);
        }
        // The torso, feet, face and held prop all follow the same live target.
        // A roll in progress retains the standing actor until its result is shown.
        let mut faced = Vec::new();
        // While a fall or a death waits for its roll, nobody turns away from the one falling.
        let holding = self
            .held_poses
            .values()
            .any(|&(_, until_ms)| now_ms < until_ms);
        let peaceful = !holding && (battle.phase == "ended" || battle.winner.is_some());
        let duel = self.exchange.contact().and_then(|(seq, at)| {
            let line = battle.feed.iter().find(|line| line.seq == seq)?;
            let recover = if crate::animator::Crossing::applies(line) {
                1020.
            } else {
                585.
            };
            if peaceful || now_ms > at + recover {
                return None;
            }
            (line.cue.as_ref()?.kind == crate::wire::CueKind::Melee).then_some((
                line.actor.as_deref()?,
                crate::motion::Aim::action_target(line)?,
            ))
        });
        let approaches: Vec<_> = battle
            .combatants
            .iter()
            .filter_map(|c| {
                let walk = &self.movers.get(&c.id)?.walk;
                crate::motion::Approach::sample(c, walk, now_ms)
            })
            .collect();
        for combatant in &battle.combatants {
            let Some(current) = self.movers.get_mut(&combatant.id) else {
                continue;
            };
            let was_locked = current.aim.locked();
            current.aim.hold_guard(battle.active.as_deref(), now_ms);
            let awaiting = |id: &str| {
                self.held_poses
                    .get(id)
                    .is_some_and(|(pose, until)| *pose == Pose::Standing && now_ms < *until)
            };
            let foe = current
                .aim
                .select(combatant, &battle.combatants, now_ms, peaceful, awaiting);
            let partner = crate::motion::Aim::duel(combatant, &battle.combatants, duel, awaiting);
            if peaceful || (was_locked && !current.aim.locked()) {
                current.face = None;
                current.lunge = None;
            }
            let stands = pose_shown(&self.held_poses, combatant, now_ms) == Pose::Standing;
            let incoming = if stands
                && partner.is_none()
                && !peaceful
                && !current.aim.locked()
                && !current.animating(now_ms)
                && self.models.watching(&combatant.id)
                && !self.intro.before_call()
            {
                crate::motion::Approach::closest(
                    &approaches,
                    combatant,
                    current.at(now_ms),
                    battle.grid.square_m,
                    current.foe.as_deref(),
                )
            } else {
                None
            };
            let foe = partner.or(incoming).or(foe);
            if foe.is_none() || !stands {
                current.foe = None;
            }
            let foe_at = foe
                .and_then(|foe| self.movers.get(&foe.id))
                .map(|foe| foe.at(now_ms));
            let watch_target = incoming.zip(foe_at).map(|(other, mut at)| {
                at[1] +=
                    self.figure_height_m(other) * if procedural_wolf(other) { 0.72 } else { 0.90 };
                at
            });
            let Some(mover) = self.movers.get_mut(&combatant.id) else {
                continue;
            };
            mover.watch_target = watch_target;
            let foe_heading = foe_at.and_then(|at| heading_between(mover.at(now_ms), at));
            mover.turn(now_ms, foe_heading, stands, partner.is_some());
            if stands
                && let Some(foe) = foe
                && mover.foe.as_deref() != Some(foe.id.as_str())
            {
                faced.push(VfxLogEntry {
                    seq: 0,
                    recipe: format!("anim:{}:face", combatant.id),
                    part: format!("foe:{}", foe.id),
                    phase: VfxPhase::Start,
                    at_ms: now_ms,
                    duration_ms: 0.0,
                    hit: None,
                    play_ms: None,
                });
                mover.foe = Some(foe.id.clone());
            }
        }
        if !faced.is_empty() {
            self.stage.record(faced, LogClock::Stage);
        }
        let mut triangles = Vec::new();
        let mut previous: Vec<[f32; 3]> = Vec::new();
        self.stage
            .ensure_standees(&self.gpu.queue, &battle.combatants);
        let mut before = Vec::new();
        let mut moved = false;
        // A status rune and its turn-order glyph tell the same roll result.
        let visible_conditions = |id: &str| {
            told_by_id
                .get(id)
                .map(|&index| &self.told[index].conditions)
        };
        let ended = peaceful;
        let at_rest: BTreeMap<&str, Vec<String>> = battle
            .combatants
            .iter()
            .filter(|_| ended)
            .map(|combatant| {
                let kept = combatant
                    .conditions
                    .iter()
                    .filter(|condition| !BATTLE_STANCES.contains(&condition.as_str()))
                    .cloned()
                    .collect();
                (combatant.id.as_str(), kept)
            })
            .collect();
        let mut pictured = Vec::with_capacity(battle.combatants.len());
        let mut bases = Vec::with_capacity(battle.combatants.len());
        for combatant in &battle.combatants {
            let Some(mover) = self.movers.get(&combatant.id) else {
                continue;
            };
            let base = mover.at(now_ms);
            let pose = pose_shown(&self.held_poses, combatant, now_ms);
            let standee_url = combatant
                .visual
                .as_ref()
                .and_then(|visual| visual.standee_url.as_deref());
            let has_custom_visual = combatant.visual.as_ref().is_some_and(|visual| {
                visual.standee_url.is_some() || visual.portrait_url.is_some()
            });
            let (model_art, model_url, _) = combatant_model_target(&self.stage, combatant);
            let wolf = procedural_wolf(combatant);
            let is_modelled = wolf || self.models.is_ready_for(model_art, model_url);
            bases.push(FigureBase {
                id: &combatant.id,
                centre: base,
                size: combatant.size,
                side: combatant.side,
                acting: battle.active.as_ref() == Some(&combatant.id),
                pose,
                shown: self.in_the_way.get(&combatant.id).copied().unwrap_or(1.0),
            });
            // A plate pinned to the former standing
            // position points at empty air as soon as the physical body rolls away.
            let obscured = self
                .in_the_way
                .get(&combatant.id)
                .is_some_and(|share| *share <= 0.);
            // The turn banner and the roll card identify both sides on
            // close shots. Leave their silhouettes free of duplicate labels.
            let close_action = self
                .planned_shot
                .as_ref()
                .and_then(|shot| shot.take)
                .is_some_and(|take| {
                    matches!(take.name, "draw" | "receive" | "landing")
                        || take.impact_strength() > 0.
                        || (matches!(take.name, "return" | "track")
                            && battle.active.as_ref() != Some(&combatant.id))
                });
            if pose != Pose::Dead && !peaceful && !obscured && !close_action {
                anchors.insert(
                    combatant.id.clone(),
                    if wolf && pose == Pose::Standing {
                        [
                            base[0] + mover.heading.sin() * height_m(combatant.size) * 0.30,
                            base[1] + height_m(combatant.size) * 0.63,
                            base[2] + mover.heading.cos() * height_m(combatant.size) * 0.30,
                        ]
                    } else {
                        label_over_top(base, combatant.size, pose)
                    },
                );
            }
            pictured.push(FigureState {
                id: &combatant.id,
                kind: &combatant.kind,
                base,
                heading: mover.heading,
                size: combatant.size,
                side: combatant.side,
                pose,
                // Keep body effects through inserts. Only screen-facing
                // markers and floor icons are redundant with the portrait.
                close: close_action
                    || self.planned_shot.as_ref().is_some_and(|shot| {
                        shot.take.is_some_and(|t| {
                            matches!(t.name, "entrance" | "cast_portrait" | "landing" | "pass")
                        })
                    }),
                conditions: if obscured {
                    &[]
                } else {
                    at_rest
                        .get(combatant.id.as_str())
                        .or_else(|| visible_conditions(&combatant.id))
                        .unwrap_or(&combatant.conditions)
                },
                modelled: is_modelled,
                travel: mover.walk.travel_frame(previous_ms, now_ms),
                standee_url,
                has_custom_visual,
            });
            if self.figures_stale || animating {
                let figure = Figure {
                    base,
                    heading: mover.heading,
                    size: combatant.size,
                    side: combatant.side,
                    pose,
                    body: !is_modelled
                        && !self.stage.has_art_for(
                            &combatant.id,
                            &combatant.kind,
                            combatant.size,
                            standee_url,
                            has_custom_visual,
                        ),
                };
                let first = triangles.len();
                let wolf_poses = if wolf {
                    let (s, c) = mover.heading.sin_cos();
                    let scale = crate::figures::height_m(combatant.size) / 1.75;
                    let sign = if combatant.id.bytes().last().unwrap_or(0) % 2 == 0 {
                        1.
                    } else {
                        -1.
                    };
                    self.wolf_falls
                        .entry(combatant.id.clone())
                        .or_default()
                        .pair(now_ms, pose != Pose::Standing, sign, |p| {
                            let x = base[0] + scale * (c * p.x + s * p.z);
                            let z = base[2] + scale * (c * p.z - s * p.x);
                            (crate::dice_floor::surface(&battle.grid, x, z).unwrap_or(base[1])
                                - base[1])
                                .clamp(-0.10, 0.10)
                                / scale
                        })
                } else {
                    (None, None)
                };
                if wolf
                    && pose == Pose::Standing
                    && let Some(anchor) = anchors.get_mut(&combatant.id)
                    && let Some(fall) = self.wolf_falls.get(&combatant.id)
                {
                    let local = fall.crown() * (height_m(combatant.size) / 1.75);
                    let (s, c) = mover.heading.sin_cos();
                    *anchor = [
                        base[0] + c * local.x + s * local.z,
                        base[1] + local.y,
                        base[2] + c * local.z - s * local.x,
                    ];
                }
                let draw = |out: &mut Vec<_>, fig: &Figure, ms| {
                    if obscured {
                        return;
                    }
                    if wolf {
                        let offset = mover.lunge.map_or([0.; 3], |lunge| lunge.offset(ms));
                        crate::battle_cast::draw_wolf(
                            out,
                            fig,
                            ms,
                            mover.walk.moving(ms),
                            offset[0].hypot(offset[2]),
                            &combatant.kind,
                            self.models.pbr_environment().settings().key_direction(),
                            if ms == now_ms {
                                wolf_poses.0
                            } else {
                                wolf_poses.1
                            },
                        );
                    } else {
                        add_figure(out, fig);
                    }
                };
                draw(&mut triangles, &figure, now_ms);
                // The same figure where it stood on the last frame, for its motion.
                let now = (base, mover.heading);
                let then = if let Some(slot) = self.figures_drawn.get_mut(&combatant.id) {
                    Some(std::mem::replace(slot, now))
                } else {
                    self.figures_drawn.insert(combatant.id.clone(), now);
                    None
                };
                moved |= then.is_some_and(|then| then != now);
                let (base, heading) = then.unwrap_or(now);
                before.clear();
                draw(
                    &mut before,
                    &Figure {
                        base,
                        heading,
                        ..figure
                    },
                    if then.is_some() { previous_ms } else { now_ms },
                );
                let before = if before.len() == triangles.len() - first {
                    &before[..]
                } else {
                    &triangles[first..]
                };
                previous.extend(
                    before
                        .iter()
                        .map(|vertex| [vertex[0], vertex[1], vertex[2]]),
                );
            }
        }
        if self.figures_stale || animating {
            self.wildlife.draw(
                &battle.grid,
                now_ms,
                previous_ms,
                self.models.pbr_environment().settings().key_direction(),
                &mut triangles,
                &mut previous,
            );
            self.overlay
                .set_figures(&self.gpu.device, &self.gpu.queue, &triangles, &previous);
        }
        // Rings mark the tactical square. A close lens on a planted step
        // should show the actual feet and contact shadows instead.
        let close_action = !self.inspecting
            && !self.overlay.full_lines()
            && !matches!(self.director.focus(), Focus::Free | Focus::Battle)
            && self
                .planned_shot
                .as_ref()
                .is_some_and(|shot| shot.take.is_some());
        self.overlay.set_bases(
            &self.gpu.device,
            &self.gpu.queue,
            if peaceful || close_action {
                &[]
            } else {
                &bases
            },
            battle.grid.square_m,
            now_ms,
        );
        self.stage.set_figures(&pictured, now_ms);
        let insert = match self.director.current(now_ms) {
            Focus::Combatant(id) => combatants_by_id
                .get(id.as_str())
                .map(|&index| battle.combatants[index].id.as_str()),
            _ => None,
        };
        let flight = self.exchange.contact().and_then(|(seq, at)| {
            let left = at - now_ms;
            if !(-720.0..1000.0).contains(&left) {
                return None;
            }
            let line = battle.feed.iter().find(|l| l.seq == seq)?;
            if line.cue.as_ref()?.kind != crate::wire::CueKind::Ranged {
                return None;
            }
            let actor = line.actor.as_deref()?;
            let source = self.movers.get(actor)?.at(now_ms);
            let target = self
                .movers
                .get(crate::motion::Aim::action_target(line)?)?
                .at(now_ms);
            let side = battle.combatants[*combatants_by_id.get(actor)?].side;
            Some((source, target, side, left))
        });
        // The host may deliver a whole action surge in one tick. Bind to
        // the filmed roll and roles, never the last cue in the batch.
        let exchange = self.exchange.contact().and_then(|(seq, at)| {
            let line = battle.feed.iter().find(|l| l.seq == seq)?;
            let actor = line.actor.as_deref()?;
            let target = crate::motion::Aim::action_target(line)?;
            let hit = line.shots.iter().find(|s| s.target == target)?.hit?;
            let crossing = if crate::animator::Crossing::applies(line) {
                let mark = |id: &str| {
                    let c = &battle.combatants[*combatants_by_id.get(id)?];
                    Some((
                        df_rig::Vec3::from_array(self.movers.get(id)?.at(now_ms)),
                        self.figure_height_m(c),
                    ))
                };
                crate::animator::Crossing::between(
                    mark(actor)?,
                    mark(target)?,
                    ((now_ms - at) * 0.001) as f32,
                )
            } else {
                None
            };
            Some((actor, target, hit, crossing))
        });
        let receiving = exchange.and_then(|(actor, target, hit, crossing)| {
            if !hit || crossing.is_some() || actor == target {
                return None;
            }
            let (seq, at) = self.exchange.contact()?;
            let cue = battle.feed.iter().find(|l| l.seq == seq)?.cue.as_ref()?;
            if cue.kind != crate::wire::CueKind::Melee {
                return None;
            }
            Some((
                target,
                self.movers.get(actor)?.at(now_ms),
                ((now_ms - at) * 0.001) as f32,
            ))
        });
        let mut modelled = Vec::with_capacity(battle.combatants.len());
        for combatant in &battle.combatants {
            let (model_art, model_url, profile) = combatant_model_target(&self.stage, combatant);
            if !self.models.is_ready_for(model_art, model_url) {
                continue;
            }
            let Some(mover) = self.movers.get(&combatant.id) else {
                continue;
            };
            let Some(mut look) = self.stage.model_look(&combatant.id) else {
                continue;
            };
            if model_art == Some("vex") && combatant.kind.starts_with("goblin") {
                for (channel, tint) in look.tint.iter_mut().zip([0.58, 1.06, 0.41]) {
                    *channel *= tint;
                }
            }
            if model_art == Some("lyra") && combatant.kind == "assassin" {
                for (channel, tint) in look.tint.iter_mut().zip([0.45, 0.47, 0.65]) {
                    *channel *= tint;
                }
            }
            if model_art == Some("maren") && combatant.kind == "barbed_devil" {
                for (channel, tint) in look.tint.iter_mut().zip([1.27, 0.44, 0.32]) {
                    *channel *= tint;
                }
            }
            // Keep the subject readable against deep baked shadows during the fall insert.
            if insert == Some(combatant.id.as_str()) && combatant.hit_points <= 0 {
                look.tint = look.tint.map(|c| c * 1.85);
            }
            look.fade *= self.in_the_way.get(&combatant.id).copied().unwrap_or(1.0);
            let aim_target = mover.foe.as_deref().and_then(|id| {
                self.models
                    .anchors(id)
                    .map(|anchors| anchors.chest)
                    .or_else(|| {
                        // A procedural wolf and sprite stand-ins have no rigged chest.
                        let target = &battle.combatants[*combatants_by_id.get(id)?];
                        let mut at = self.movers.get(id)?.at(now_ms);
                        at[1] += self.figure_height_m(target) * 0.62;
                        Some(at)
                    })
            });
            // Exchange a glance after the celebration. Keep this out of combat
            // targeting so the props stay stowed and the feet keep their mark.
            let companion = (peaceful && combatant.hit_points > 0)
                .then(|| {
                    let from = mover.at(now_ms);
                    let (s, c) = mover.heading.sin_cos();
                    battle
                        .combatants
                        .iter()
                        .filter(|other| {
                            other.side == combatant.side
                                && other.id != combatant.id
                                && other.hit_points > 0
                        })
                        .filter_map(|other| {
                            let mut at = self.movers.get(&other.id)?.at(now_ms);
                            let (x, z) = (at[0] - from[0], at[2] - from[2]);
                            let d = x.hypot(z);
                            at[1] += self.figure_height_m(other) * 0.88;
                            (x * s + z * c > -0.2 * d).then_some((d, at))
                        })
                        .min_by(|a, b| a.0.total_cmp(&b.0))
                        .map(|(_, at)| at)
                })
                .flatten();
            let shown = told_by_id
                .get(combatant.id.as_str())
                .map_or(combatant, |&index| &self.told[index]);
            let controlled =
                self.rear.active && self.rear.actor.as_deref() == Some(combatant.id.as_str());
            let (base, heading, moving, travel) = if controlled {
                let active_move = self.rear.speed_m_s > 0.12;
                let settling =
                    !active_move && self.rear.stopped_ms.is_some_and(|at| now_ms - at < 280.0);
                let moving = active_move.then(|| Pace {
                    state: if self.rear.speed_m_s > 3.1 {
                        crate::models::AnimState::Run
                    } else {
                        crate::models::AnimState::Walk
                    },
                    step_ms: if self.rear.speed_m_s > 3.1 {
                        320.0
                    } else {
                        520.0
                    },
                    rate: 1.0,
                });
                let travel = (active_move || settling).then(|| crate::motion::Travel {
                    distance_m: self.rear.distance_m,
                    speed_m_s: self.rear.speed_m_s,
                    started_ms: self.rear.started_ms,
                    ended: !active_move,
                });
                (self.rear.position, self.rear.heading, moving, travel)
            } else {
                (
                    mover.at(now_ms),
                    mover.heading,
                    mover.pace.filter(|_| mover.walk.moving(now_ms)),
                    mover.walk.travel_frame(previous_ms, now_ms),
                )
            };
            modelled.push(ModelInput {
                vitals: (shown.hit_points, shown.maximum),
                introducing: self.intro.before_call(),
                portrait_visible: !self.intro.before_call()
                    || matches!(self.director.focus(), Focus::Combatant(id) if id == &combatant.id),
                contact: self.exchange.contact(),
                crossing: exchange
                    .filter(|(a, b, _, _)| *a == combatant.id || *b == combatant.id)
                    .and_then(|(_, target, _, pair)| {
                        Some(pair?[usize::from(target == combatant.id)])
                    }),
                incoming_blow: receiving
                    .filter(|(id, _, _)| *id == combatant.id)
                    .map(|(_, from, age)| (from, age)),
                attack_hit: exchange
                    .filter(|(a, _, _, _)| *a == combatant.id)
                    .map(|e| e.2),
                cast_release_ms: self.stage.charge_release(&combatant.id, now_ms),
                companion,
                id: &combatant.id,
                side: combatant.side,
                art: model_art,
                model_url,
                profile,
                base,
                heading,
                pose: pose_shown(&self.held_poses, combatant, now_ms),
                moving,
                travel,
                look,
                loadout: combatant
                    .visual
                    .as_ref()
                    .and_then(|visual| visual.loadout.as_ref()),
                aim_target,
                target_height: mover.foe.as_deref().and_then(|id| {
                    combatants_by_id
                        .get(id)
                        .map(|&index| self.figure_height_m(&battle.combatants[index]))
                }),
                watch_target: mover.watch_target,
                duck: flight
                    .filter(|(_, _, side, _)| *side == combatant.side)
                    .map_or(0., |(a, b, _, left)| {
                        crate::motion::duck_share(a, b, mover.at(now_ms), left)
                    }),
                // During the introduction the first close-up can arrive
                // before the fitted combat guard has loaded. Meet the party
                // in a relaxed stance, then ready gear on the initiative cut.
                peaceful: (peaceful || self.intro.before_call()) && !controlled,
            });
        }
        self.models.update(
            &self.gpu.device,
            &self.gpu.queue,
            &modelled,
            &battle.grid,
            now_ms,
            &mut self.scene_fx,
            (&mut self.review, self.acted_seq),
        );
        if let Some((seq, _)) = self.exchange.contact()
            && modelled
                .iter()
                .any(|f| f.duck > 0. && f.pose == Pose::Standing)
        {
            self.stage.clear_ally(seq);
        }
        self.stage.follow_poses(&self.models);
        for figure in &pictured {
            let Some(travel) = figure.travel else {
                continue;
            };
            let plant = self
                .models
                .planted(figure.id)
                .filter(|_| figure.pose == Pose::Standing);
            if let Some(plant) = plant {
                if self.review.enabled {
                    self.review.note(
                        self.acted_seq,
                        "plant",
                        format!(
                            "actor:{}/stage:{now_ms:.1}/right:{}/running:{}/at:{:.2}_{:.2}_{:.2}",
                            figure.id,
                            plant.right,
                            plant.running,
                            plant.at[0],
                            plant.at[1],
                            plant.at[2]
                        ),
                    );
                }
                self.stage.plant(figure, plant, now_ms);
            }
            if let Some(audio) = &mut self.audio {
                if let Some(plant) = plant {
                    audio.plant(figure.id, travel.started_ms, now_ms, plant);
                }
                if travel.ended || figure.pose != Pose::Standing {
                    audio.finish_steps(
                        figure.id,
                        travel.started_ms,
                        now_ms,
                        figure.pose == Pose::Standing,
                    );
                }
            }
        }
        if let Some((seq, at)) = self.exchange.contact()
            && (-380.0..310.).contains(&(now_ms - at))
            && let Some(line) = battle.feed.iter().find(|line| line.seq == seq)
            && line.shots.len() == 1
            && line
                .cue
                .as_ref()
                .is_some_and(|cue| cue.kind == crate::wire::CueKind::Melee && cue.attack.is_some())
            && let Some(actor) = line.actor.as_deref()
            && let Some(anchors) = self.models.weapon_anchors(actor)
        {
            let point = exchange.and_then(|(_, target, _, crossing)| {
                crossing?[0].contact(anchors, self.models.weapon_anchors(target)?)
            });
            if self.review.enabled {
                let mark = |[x, y, z]: [f32; 3]| format!("{x:.3}_{y:.3}_{z:.3}");
                let target = &line.shots[0].target;
                let body = self.models.anchors(target);
                let chest = body.map(|a| mark(a.chest));
                let head = body.map(|a| mark(a.head));
                let guard = self.models.weapon_anchors(target);
                let defence = guard.map(|a| mark(a.tip_world_pos));
                let guard_base = guard.map(|a| mark(a.blade_base_world_pos));
                let attacker = self.models.anchors(actor);
                let actor_chest = attacker.map(|a| mark(a.chest));
                let actor_head = attacker.map(|a| mark(a.head));
                let left = attacker.map(|a| mark(a.left_hand));
                let right = attacker.map(|a| mark(a.right_hand));
                self.review.note(seq, "melee_pose", format!(
                    "stage:{now_ms:.1}/delta:{:.1}/actor:{actor}/target:{target}/grip:{}/base:{}/\
                     tip:{}/chest:{}/parry:{}/head:{}/defence:{}/actor_chest:{}/guard_base:{}/\
                     actor_head:{}/left:{}/right:{}",
                    now_ms-at, mark(anchors.grip_world_pos), mark(anchors.blade_base_world_pos),
                    mark(anchors.tip_world_pos), chest.as_deref().unwrap_or("-"), point.is_some(),
                    head.as_deref().unwrap_or("-"), defence.as_deref().unwrap_or("-"),
                    actor_chest.as_deref().unwrap_or("-"), guard_base.as_deref().unwrap_or("-"),
                    actor_head.as_deref().unwrap_or("-"), left.as_deref().unwrap_or("-"),
                    right.as_deref().unwrap_or("-")
                ));
            }
            self.stage.pose_blow(seq, now_ms, point);
            self.stage.place_melee_contact(
                seq,
                now_ms,
                anchors.tip_world_pos,
                self.models
                    .anchors(&line.shots[0].target)
                    .map(|body| body.chest),
            );
        }
        self.stage.follow_contact(now_ms, |id| {
            if self.in_the_way.get(id).is_some_and(|fade| *fade <= 0.) {
                return None;
            }
            self.models
                .anchors(id)
                .map(|body| (body.chest, body.chest_rotation))
                .or_else(|| {
                    let (local, rotation) = self.wolf_falls.get(id)?.chest();
                    let mover = self.movers.get(id)?;
                    let (s, c) = mover.heading.sin_cos();
                    let scale = height_m(battle.combatants[*combatants_by_id.get(id)?].size) / 1.75;
                    let p = mover.at(now_ms);
                    Some((
                        [
                            p[0] + scale * (c * local.x + s * local.z),
                            p[1] + scale * local.y,
                            p[2] + scale * (c * local.z - s * local.x),
                        ],
                        df_rig::Quat::from_axis_angle(df_rig::Vec3::UP, mover.heading) * rotation,
                    ))
                })
        });
        self.stage.pose_casts(now_ms, |id| {
            let body = self.models.anchors(id)?;
            let staff = combatants_by_id
                .get(id)
                .is_some_and(|&index| staff_caster(&battle.combatants[index]));
            let focus = self
                .models
                .weapon_anchors(id)
                .map_or(body.right_hand, |anchor| {
                    if staff {
                        return anchor.tip_world_pos;
                    }
                    // The hand bone is the wrist, not the grasp centre. Ignore
                    // stale or stowed sockets and props held by the other hand.
                    let gap = (0..3)
                        .map(|k| (anchor.grip_world_pos[k] - body.right_hand[k]).powi(2))
                        .sum::<f32>();
                    if gap < 0.18 * 0.18 {
                        anchor.grip_world_pos
                    } else {
                        body.right_hand
                    }
                });
            Some([focus, body.left_hand])
        });
        let strings = self.models.bowstrings();
        if self.review.enabled {
            for (id, s) in strings.iter().filter(|(_, s)| s.is_drawing) {
                if let Some(body) = self.models.anchors(id) {
                    let dist = |a: [f32; 3], b: [f32; 3]| {
                        (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f32>().sqrt()
                    };
                    let middle = std::array::from_fn(|k| (s.top[k] + s.bottom[k]) * 0.5);
                    let hand = dist(s.nock, body.left_hand).max(dist(s.nock, body.right_hand));
                    self.review.note(
                        s.seq,
                        "draw_pose",
                        format!(
                            "actor:{id}/stage:{now_ms:.1}/span:{hand:.3}/pull:{:.3}/\
                             head:{:.3}/width:{:.3}",
                            dist(s.nock, middle),
                            dist(s.nock, body.head),
                            dist(s.top, s.bottom)
                        ),
                    );
                }
            }
        }
        let blade_swings = self.models.blade_swings();
        if self.in_the_way.is_empty() {
            self.stage.set_bowstrings(strings, self.models.slings());
            self.stage.set_blade_swings(blade_swings);
        } else {
            let visible = strings
                .iter()
                .filter(|(id, _)| !self.in_the_way.contains_key(*id))
                .map(|(id, s)| (id.clone(), *s))
                .collect();
            self.stage.set_bowstrings(&visible, self.models.slings());
            let visible_blades = blade_swings
                .iter()
                .filter(|((id, _), _)| !self.in_the_way.contains_key(id.as_str()))
                .map(|(k, v)| (k.clone(), *v))
                .collect();
            self.stage.set_blade_swings(&visible_blades);
        }
        let log = self.models.take_log();
        if !log.is_empty() {
            self.stage.record(log, LogClock::Stage);
        }
        // A modelled figure's label stands over its own posed head, so it never reads as its
        // neighbour's nor sits on its head, and never far over its size's top: a model whose
        // crown reads too high would leave its plate and leader floating well over its head.
        for (id, anchor) in &mut anchors {
            if let Some(plate) = self.models.plate(id) {
                *anchor = modelled_label(plate, *anchor);
            }
            // A look over the head (stunned stars, a hunter's mark) sits between the head and the
            // plate, never over its text.
            if let Some(combatant) = told_by_id.get(id.as_str()).map(|&index| &self.told[index])
                && !procedural_wolf(combatant)
            {
                anchor[1] +=
                    status::reach_over_head_m(&combatant.conditions, height_m(combatant.size));
            }
        }
        // A frame that moved figures is followed by one more, which lays them at rest with no
        // motion left in the velocity buffer.
        self.figures_stale = animating || moved;
        anchors
    }
}
