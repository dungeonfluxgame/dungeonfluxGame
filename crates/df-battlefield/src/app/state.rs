//! Authoritative `BattleView` snapshot ingestion: reconciling combatants, walks, lunges,
//! motion cues, VFX staging, dice throws, narration, pause state, and reinforcements.

use std::collections::BTreeMap;

use crate::animator::{ATTACK_EVENT, DAMAGE_EVENT, Role, SPELL_EVENT, feed_acts};
use crate::atmosphere::FowGridMapping;
use crate::cinema::Landed;
use crate::dice_moment::{decided_by, delivering_attack, last_reveal, outcome_at, told_by};
use crate::director::Focus;
use crate::effects::EYE_SHARE;
use crate::models::{AnimProfile, AnimState};
use crate::motion::{
    LUNGE_MS, Lunge, STEP_MS, Walk, around_occupied, attacks_before_moving, heading_between,
    moves_after, nearest_foe, space_centre,
};
use crate::motion_driver::CueMoment;
use crate::pause::DemoStart;
use crate::vfx_play::{BLOW_AT_MS, Place};
use crate::vfx_stage::LogClock;
use crate::wire::{BattleView, CombatantView, FeedLine, MotionCueView, Side};

use super::figures::{
    Face, Mover, combatant_model_target, covers, leaves_ms, pose_of, pose_shown, procedural_wolf,
};
use super::{ACT_FACE_MS, AROUND_SHARE, App, TWO_SHOT_CHEST_DROP, TWO_SHOT_FLIGHT_MS};

pub(super) struct ReinforcementShot {
    pub(super) ids: Vec<String>,
    pub(super) until_ms: f64,
}

impl App {
    /// Shows `battle`, read at `now_ms`: the grid when it changed, the figures' walks along the
    /// moves and their lunges at the attacks the feed shows since the last read, the labels,
    /// turn, errors and feed.
    pub(super) fn show_battle(&mut self, mut battle: BattleView, page_ms: f64) {
        let newest_seq = battle.feed.last().map_or(0, |line| line.seq);
        if crate::pause::stale_snapshot(
            self.battle
                .as_ref()
                .and_then(|b| b.music.as_ref())
                .map(|m| m.epoch),
            battle.music.as_ref().map(|m| m.epoch),
            self.acted_seq,
            newest_seq,
        ) {
            if self.review.enabled {
                self.review.clock(page_ms, self.pause.play_ms(page_ms));
                self.review.note(
                    self.acted_seq,
                    "stale_snapshot",
                    format!("ignored:{newest_seq}/cursor:{}", self.acted_seq),
                );
            }
            return;
        }
        // Everything the battle shows runs on the play clock, which stands still while paused;
        // the gallery holds the battle on the host but plays on.
        if self.gallery_held && self.gallery.is_none() && !battle.paused {
            self.gallery_held = false;
        }
        // A gallery opened with the page (`?gallery=1`) holds the battle at its first read.
        if self.gallery.is_some() && self.battle.is_none() && !battle.paused {
            self.gallery_held = true;
            self.hold_battle(true);
        }
        let paused = battle.paused && !self.gallery_held && self.gallery.is_none();
        if let Some(change) = self.pause.set(paused, page_ms) {
            if !paused && self.demo_start != DemoStart::Off {
                self.pause.finish_loading();
            }
            if let Some(audio) = &mut self.audio {
                audio.set_paused(paused);
            }
            self.log_pause(change);
        }
        let now_ms = self.pause.play_ms(page_ms);
        self.stage.set_play_clock(page_ms, now_ms);
        // The state leaves the grid's drape out; the level list carries it.
        battle.grid.drape_cm.clone_from(&self.level.drape_cm);
        let grid_changed = self.battle.as_ref().map(|shown| &shown.grid) != Some(&battle.grid);
        if grid_changed {
            self.overlay.set_grid(&self.gpu.device, &battle.grid);
            self.stage.set_floor(&battle.grid);
            let event = self.glow.reveal(&battle.grid, now_ms);
            self.record_glow(event, LogClock::Play);
        }
        self.review.clock(page_ms, now_ms);
        self.review
            .state(self.battle.as_ref(), &battle, self.acted_seq);
        // The first read and a restarted battle's first play no cue of a line already shown.
        let cues_catch_up = self.battle.is_none() || newest_seq < self.acted_seq;
        // A restarted battle counts its events from 1 again: nothing of it is acted out twice.
        let fresh: Vec<_> = if newest_seq < self.acted_seq {
            self.cued_id = 0;
            self.effects.clear_marks();
            self.stage.clear();
            self.glow.arrivals.clear();
            self.movers.clear();
            self.models.reset_aim();
            if let Some(audio) = &mut self.audio {
                audio.clear();
            }
            Vec::new()
        } else {
            battle
                .feed
                .iter()
                .filter(|line| line.seq > self.acted_seq)
                .collect()
        };
        let active_changed =
            self.battle.as_ref().map(|shown| &shown.active) != Some(&battle.active);
        if active_changed || newest_seq < self.acted_seq {
            self.exchange.clear();
            self.turn_started_seq = if newest_seq < self.acted_seq {
                0
            } else {
                self.acted_seq
            };
        }
        let wave = crate::motion::reinforcement_wave(
            &fresh,
            cues_catch_up || self.acted_seq == 0 || battle.paused || battle.phase != "running",
        );
        if cues_catch_up || battle.phase != "running" {
            self.reinforcement_notice = None;
            self.reinforcement_shot = None;
        }
        if !wave.is_empty() {
            let ids: Vec<_> = wave.iter().filter_map(|line| line.actor.clone()).collect();
            // Hold through the grouped initiative roll. A new attack takes
            // priority if the server advances before the dice leave the field.
            let hold_ms = battle
                .dice_rolls
                .iter()
                .find(|roll| {
                    roll.kind == crate::dice_roll::RollKind::Initiative && roll.seq > wave[0].seq
                })
                .map_or(1800., |roll| f64::from(roll.moment_ms).clamp(1800., 2850.));
            self.reinforcement_notice = Some((ids.clone(), now_ms + hold_ms));
            // Automatic inserts respect a held shot and a manually operated camera.
            if !self.intro.is_playing() && self.director.focus() == &Focus::Follow {
                self.reinforcement_shot = Some(ReinforcementShot {
                    ids,
                    until_ms: self.camera_ms + hold_ms,
                });
            }
        } else if active_changed
            && !self.intro.is_playing()
            && self
                .exchange
                .contact()
                .is_none_or(|(_, at)| self.camera_ms >= at + 350.0)
        {
            self.director.turn_started(self.camera_ms);
        }
        let heard_seq = if newest_seq < self.acted_seq {
            0
        } else {
            self.acted_seq
        };
        self.acted_seq = newest_seq;
        // The dice moments are queued first: nothing a roll decides shows before its die lands
        // (the blow, the hurt, a fall, a death and the turns after it, the numbers, the DM's line).
        // The opening announces the first turn itself; later turns sweep in.
        let quiet =
            self.intro.is_playing() || battle.opening.is_some() || self.director.filming_fall();
        if heard_seq == 0 {
            self.told.clone_from(&battle.combatants);
        }
        // Until the new rolls are queued, nothing they decide is told.
        let mut unqueued = self.dice.reveals(now_ms);
        unqueued.extend(
            battle
                .dice_rolls
                .iter()
                .filter(|roll| roll.seq > heard_seq)
                .map(|roll| (roll.seq, f64::INFINITY)),
        );
        self.ladder
            .show(&told_by(&battle, &self.told, &unqueued, now_ms), quiet);
        let play_ms = self.pause.play_ms(now_ms);
        self.intro.offer(
            &battle,
            play_ms,
            &mut self.director,
            &self.ladder,
            &mut self.dice,
        );
        self.dice.offer(&battle, now_ms);
        let new_opening = battle.opening.as_ref().is_some_and(|opening| {
            self.battle
                .as_ref()
                .and_then(|b| b.opening.as_ref())
                .is_none_or(|old| old.number != opening.number)
        });
        if new_opening || heard_seq == 0 {
            let opening = battle.opening.as_ref().is_some_and(|opening| {
                let beats = crate::intro::plan(&opening.cards, 0);
                beats.iter().any(|beat| {
                    beat.beat == crate::intro::Beat::Throw
                        && opening.played_ms.unwrap_or(0) <= beat.start_ms
                })
            });
            let first_roll = battle.opening.is_none()
                && battle.round == 1
                && battle.feed.iter().any(|line| line.kind == "initiative")
                && battle.feed.iter().all(|line| {
                    matches!(
                        line.kind.as_str(),
                        "battle_start"
                            | "initiative"
                            | "initiative_order"
                            | "round_start"
                            | "turn_start"
                    )
                });
            self.wildlife
                .begin_encounter(opening || first_roll, battle.scene.as_ref());
        }
        // Every roll still to land, earlier reads' among them: an outcome in this read may wait
        // for a roll queued before it.
        let mut reveals = self.dice.reveals(now_ms);
        if heard_seq == 0 {
            // The page's first read, a restarted battle or a replay moved: nothing waits.
            self.held_poses.clear();
            self.wolf_falls.clear();
            self.narration_due = None;
            self.narration_taken = 0;
        }
        let grid = &battle.grid;
        let place = |combatant: &CombatantView| {
            space_centre(grid, combatant.col, combatant.row, combatant.size)
        };
        let middle_of = |side: Side| {
            let points: Vec<[f32; 3]> = battle
                .combatants
                .iter()
                .filter(|combatant| combatant.side == side)
                .map(place)
                .collect();
            let count = points.len().max(1) as f32;
            std::array::from_fn::<f32, 3, _>(|axis| {
                points.iter().map(|point| point[axis]).sum::<f32>() / count
            })
        };
        let battle_ended = battle.phase == "ended" || battle.winner.is_some();
        let any_down = battle
            .combatants
            .iter()
            .any(|combatant| combatant.hit_points <= 0);
        if battle_ended || any_down {
            self.finisher_wake.set(true);
        }
        let mut movers = BTreeMap::new();
        let mut arrivals = Vec::new();
        for combatant in &battle.combatants {
            let to = place(combatant);
            let (model_art, model_url, profile) = combatant_model_target(&self.stage, combatant);
            if let Some(url) = model_url {
                self.models
                    .want_custom_model(url, profile.species_id.as_deref(), combatant.size);
            } else if let Some(art) = model_art {
                self.models.want(art);
            }
            // Seed a newly seen actor at the approach square so its single
            // stride shares the regular foot timing, route and landing pulse.
            let mut stagger_ms = 0.;
            let previous = self.movers.remove(&combatant.id).or_else(|| {
                let (start, delay) = crate::motion::reinforcement_entry(&wave, combatant, grid)?;
                stagger_ms = delay;
                Some(Mover::standing(start, to))
            });
            let landing = |from| {
                if combatant.hit_points > 0
                    && let Some(body) = battle
                        .combatants
                        .iter()
                        .find(|other| other.hit_points <= 0 && covers(grid, other, to))
                {
                    let chest = self.models.anchors(&body.id).map(|a| a.chest);
                    crate::motion::beside_fallen(to, from, chest, grid.square_m)
                } else {
                    to
                }
            };
            let mover = match previous {
                Some(mover) if mover.square == to => mover,
                Some(mover) => {
                    // The newest move it made since the last read, square by square.
                    let squares: Vec<[f32; 3]> = fresh
                        .iter()
                        .rev()
                        .find(|line| {
                            line.actor.as_ref() == Some(&combatant.id) && !line.path.is_empty()
                        })
                        .map(|line| {
                            line.path
                                .iter()
                                .skip(usize::from(line.kind == "reinforcement"))
                                .map(|&[col, row]| space_centre(grid, col, row, combatant.size))
                                .collect()
                        })
                        .unwrap_or_default();
                    let walked = squares.len();
                    let mut points = squares;
                    if points.last() != Some(&to) {
                        points.push(to);
                    }
                    // It passes beside anyone standing on its path, never through them.
                    let occupied: Vec<bool> = points
                        .iter()
                        .map(|point| {
                            battle.combatants.iter().any(|other| {
                                other.id != combatant.id && covers(grid, other, *point)
                            })
                        })
                        .collect();
                    let start = mover.at(now_ms);
                    // Preserve the rules path before collision avoidance moves
                    // the visual waypoints sideways around other characters.
                    let route = (walked > 0).then(|| {
                        std::iter::once(mover.square)
                            .chain(points.iter().copied())
                            .map(|point| [point[0], point[2]])
                            .collect()
                    });
                    let last_step = points.iter().rev().nth(1).copied().unwrap_or(start);
                    around_occupied(start, &mut points, &occupied, grid.square_m * AROUND_SHARE);
                    if let Some(end) = points.last_mut() {
                        *end = landing(last_step);
                    }
                    // An attack made before the move is acted out first: the walk waits for its
                    // lunge.
                    let walk_ms = if attacks_before_moving(&fresh, &combatant.id, ATTACK_EVENT) {
                        now_ms + LUNGE_MS
                    } else {
                        now_ms + stagger_ms
                    };
                    // A modelled figure walks at its clip's pace, so its feet keep to the ground.
                    let pace = self.models.pace_for(
                        model_art,
                        model_url,
                        &profile,
                        points.len(),
                        battle.grid.square_m,
                    );
                    let step_ms = pace.map_or(STEP_MS, |pace| pace.step_ms);
                    if let Some(audio) =
                        self.audio.as_mut().filter(|_| walked > 0 && pace.is_none())
                    {
                        audio.walk(&combatant.id, walk_ms, walked, step_ms);
                    }
                    let mut walk = Walk::along(start, &points, walk_ms);
                    if pace.is_some() {
                        walk = walk.travel_on_grid(step_ms, grid.square_m);
                    }
                    if self.review.enabled
                        && let Some(line) = fresh.iter().rev().find(|line| {
                            line.actor.as_ref() == Some(&combatant.id) && !line.path.is_empty()
                        })
                    {
                        self.review.note(
                            line.seq,
                            "travel",
                            format!(
                                "id:{}/start:{walk_ms:.1}/end:{:.1}/step:{step_ms:.1}/\
                                 squares:{walked}",
                                combatant.id,
                                walk.finished_ms()
                            ),
                        );
                    }
                    if let Some(route) = route
                        && let Some(event) = self.glow.arrivals.schedule(
                            route,
                            grid.square_m,
                            combatant.size.squares(),
                            walk_ms,
                            walk.finished_ms(),
                        )
                    {
                        arrivals.push(event);
                    }
                    Mover {
                        square: to,
                        walk,
                        lunge: None,
                        heading: mover.heading,
                        pace,
                        face: None,
                        foe: mover.foe,
                        aim: mover.aim,
                        watch_target: None,
                        turned_ms: mover.turned_ms,
                    }
                }
                None => {
                    let foes = match combatant.side {
                        Side::Heroes => Side::Enemies,
                        Side::Enemies => Side::Heroes,
                    };
                    // It first faces its nearest foe, or the middle of the foes when none stands.
                    let facing = nearest_foe(combatant, &battle.combatants)
                        .map_or_else(|| middle_of(foes), place);
                    Mover {
                        square: to,
                        ..Mover::standing(landing(to), facing)
                    }
                }
            };
            movers.insert(combatant.id.clone(), mover);
        }
        for event in arrivals {
            self.record_glow(event, LogClock::Stage);
        }
        let combatants: BTreeMap<&str, &CombatantView> = battle
            .combatants
            .iter()
            .map(|combatant| (combatant.id.as_str(), combatant))
            .collect();
        let model_targets: BTreeMap<&str, (Option<String>, Option<String>, AnimProfile)> =
            combatants
                .iter()
                .map(|(&id, combatant)| {
                    let (art, url, profile) = combatant_model_target(&self.stage, combatant);
                    (
                        id,
                        (
                            art.map(ToOwned::to_owned),
                            url.map(ToOwned::to_owned),
                            profile,
                        ),
                    )
                })
                .collect();
        let target_of = |id: &str| {
            model_targets
                .get(id)
                .map(|(art, url, profile)| ((art.as_deref(), url.as_deref()), profile))
        };
        // Each attack since the last read: the attacker lunges at its target from where both stood
        // then. One that moves later in the read lunges at once, before its walk; otherwise it
        // lunges once it has walked.
        for (index, line) in fresh.iter().enumerate() {
            if line.kind != ATTACK_EVENT {
                continue;
            }
            let (Some(attacker), Some(target)) = (&line.actor, &line.target) else {
                continue;
            };
            let stood = |id: &str| {
                let walk = &movers.get(id)?.walk;
                Some(if moves_after(&fresh, index, id) {
                    (walk.at(now_ms), now_ms)
                } else {
                    (walk.destination(), walk.finished_ms().max(now_ms))
                })
            };
            let (Some((from, started_ms)), Some((aim, _))) = (stood(attacker), stood(target))
            else {
                continue;
            };
            // It reaches its target as the attack roll lands: a modelled one's blow, a sprite's
            // lunge at its farthest.
            if line
                .shots
                .iter()
                .any(|shot| shot.target == *target && shot.hit == Some(false))
                && combatants
                    .get(target.as_str())
                    .is_some_and(|c| procedural_wolf(c))
            {
                self.wolf_falls
                    .entry(target.clone())
                    .or_default()
                    .evade(outcome_at(&reveals, line.seq).unwrap_or(started_ms + 180.));
            }
            let lead_ms = feed_acts(line)
                .iter()
                .find(|act| act.role == Role::Actor)
                .and_then(|act| {
                    let (target, profile) = target_of(attacker)?;
                    leaves_ms(&self.models, target, profile, act.state, line.seq)
                })
                .unwrap_or(LUNGE_MS / 2.0);
            let started_ms = outcome_at(&reveals, line.seq)
                .map_or(started_ms, |landed_ms| started_ms.max(landed_ms - lead_ms));
            if let (Some(mover), Some(heading)) =
                (movers.get_mut(attacker), heading_between(from, aim))
            {
                // The fitted animation already transfers weight. Translating it a
                // second time makes a ranged actor hop and pushes a melee actor through
                // a nearby target. Keep the miniature lunge for sprite stand-ins.
                let animated = target_of(attacker)
                    .is_some_and(|(target, _)| self.models.is_ready_for(target.0, target.1));
                mover.lunge = (!animated).then_some(Lunge {
                    heading,
                    started_ms,
                });
                // It keeps facing its target for its whole swing or shot.
                mover.face = Some(Face {
                    heading,
                    from_ms: started_ms,
                    until_ms: started_ms + ACT_FACE_MS,
                });
            }
        }
        // Each line of fire and area since the last read, from where its creatures stood then: a
        // creature that moves later in the read is still where its walk starts, and the mark shows
        // at once; otherwise it shows once its actor has walked.
        // The first read only places the figures: its events happened before the page opened.
        let marked = if self.battle.is_some() {
            &fresh[..]
        } else {
            &[]
        };
        // A caster turns to its target as it casts.
        let mut faces = Vec::new();
        let mut aims = Vec::new();
        // When each modelled caster's spell leaves its hands: its effects in the read wait for it.
        let mut released: BTreeMap<String, f64> = BTreeMap::new();
        // Use rendered heights for both ends of a shot. The wolf's withers
        // are well below the generic eye line of a Medium biped.
        let heights: BTreeMap<_, _> = combatants
            .iter()
            .map(|(&id, c)| (id, self.figure_height_m(c)))
            .collect();
        for (index, line) in marked.iter().enumerate() {
            let walked = |id: &str| {
                let mover = movers.get(id)?;
                let height = *heights.get(id)?;
                let (mut eye, ready_ms) = if moves_after(marked, index, id) {
                    (mover.walk.at(now_ms), now_ms)
                } else {
                    (
                        mover.walk.destination(),
                        mover.walk.finished_ms().max(now_ms),
                    )
                };
                eye[1] += height * EYE_SHARE;
                Some((eye, height, ready_ms))
            };
            // The actor starts acting once it has walked; a modelled one's spell or missile shows
            // at its release, its blow as the strike lands.
            let acts = feed_acts(line);
            let acting = acts.iter().find(|act| act.role == Role::Actor);
            // What the line shows waits for the roll that decides it: a modelled actor's effect
            // leaves its body as the die lands, a sprite's starts then; a hurt waits for the roll
            // that hit (the one before its damage roll).
            let landed_ms = if line.kind == DAMAGE_EVENT {
                outcome_at(&reveals, line.seq)
                    .filter(|_| {
                        battle.dice_rolls.iter().any(|r| {
                            r.seq == line.seq
                                && (r.area_cast.is_some()
                                    || self.stage.landings().iter().any(|l| {
                                        l.target == r.target
                                            && l.seq < line.seq
                                            && l.kind == crate::vfx_play::LandingKind::Strike
                                    }))
                        })
                    })
                    .or_else(|| outcome_at(&reveals, line.seq.saturating_sub(1)))
                    .or_else(|| outcome_at(&reveals, line.seq))
            } else if line.kind == SPELL_EVENT {
                // A spell's attack or save roll follows it, before the next action: its release
                // lands as that die does.
                let next_action = marked[index + 1..]
                    .iter()
                    .find(|later| {
                        later.kind == SPELL_EVENT
                            || !later.path.is_empty()
                            || (later.kind == ATTACK_EVENT && later.actor != line.actor)
                    })
                    .map(|later| later.seq);
                decided_by(&reveals, line.seq, next_action)
                    .or_else(|| outcome_at(&reveals, line.seq))
            } else {
                // A feature an attack delivers (a Sneak Attack) waits for that attack's die,
                // whichever side of it the feed tells it.
                let decider = delivering_attack(marked, index)
                    .map_or(line.seq, |attack| marked[attack].seq.max(line.seq));
                let contact = if line.kind == ATTACK_EVENT
                    && line
                        .cue
                        .as_ref()
                        .is_some_and(|c| c.kind == crate::wire::CueKind::Melee)
                {
                    crate::dice_moment::melee_reveal(&battle.dice_rolls, &reveals, line.seq)
                } else {
                    None
                };
                contact.or_else(|| outcome_at(&reveals, decider))
            };
            let leaves = acting.and_then(|act| {
                let (target, profile) = target_of(&act.id)?;
                leaves_ms(&self.models, target, profile, act.state, line.seq)
            });
            // A model's melee release is contact. Start the short trail before the
            // roll resolves so the die, defence, sound and first impact share a beat.
            let windup = if leaves.is_some()
                && line
                    .cue
                    .as_ref()
                    .is_some_and(|cue| cue.kind == crate::wire::CueKind::Melee)
            {
                BLOW_AT_MS
            } else {
                0.
            };
            let earliest_effect = landed_ms.map(|at| at - windup);
            let acts_ms = line.actor.as_deref().and_then(walked).map(|(_, _, ms)| {
                let start = earliest_effect.map_or(ms, |at| ms.max(at - leaves.unwrap_or(0.0)));
                let Some(lead) = leaves else { return start };
                let contact_lead = lead + windup;
                acts.iter()
                    .filter(|act| matches!(act.state, AnimState::Dodge | AnimState::Parry))
                    .filter_map(|act| {
                        let cue = line.motions.iter().find(|cue| {
                            cue.actor == act.id && !cue.stop && cue.id > self.cued_id
                        })?;
                        let (_, _, ready) = walked(&act.id)?;
                        Some(crate::motion_driver::after_defence_ms(
                            start,
                            contact_lead,
                            ready,
                            cue,
                        ))
                    })
                    .fold(start, f64::max)
            });
            if let (Some(act), Some(acts_ms), Some(leaves)) = (acting, acts_ms, leaves) {
                released.insert(act.id.clone(), acts_ms + leaves);
            }
            let not_before_ms = earliest_effect.unwrap_or(f64::MIN);
            let stood = |id: &str| {
                let (eye, height, ready_ms) = walked(id)?;
                let released_ms = released.get(id).copied().unwrap_or(ready_ms);
                Some((eye, height, ready_ms.max(released_ms).max(not_before_ms)))
            };
            let actor = line.actor.as_deref().and_then(stood);
            // The line of fire and the area's tinted squares are the rules' view (cover, the
            // squares hit): a developer's marks, drawn only with the tool panels. The TV shows the
            // attack's own effect.
            for shot in line.shots.iter().filter(|_| self.dev_panels) {
                if let (Some((from, _, started_ms)), Some((to, height, _))) =
                    (actor, stood(&shot.target))
                {
                    self.effects
                        .add_shot(from, to, height, shot.cover, started_ms);
                }
            }
            if let Some(area) = &line.area
                && (self.dev_panels || self.overlay.full_lines() || self.inspecting)
            {
                let started_ms = actor.map_or(now_ms, |(_, _, started_ms)| started_ms);
                if self.dev_panels {
                    self.effects.add_area(area.clone(), started_ms);
                }
                let squares: Vec<[f32; 2]> = area
                    .squares
                    .iter()
                    .map(|&[col, row]| {
                        let centre = grid.square_centre_m(col, row);
                        [centre[0], centre[2]]
                    })
                    .collect();
                let event =
                    self.glow
                        .highlight(&squares, grid.square_m, page_ms + (started_ms - now_ms));
                self.record_glow(event, LogClock::Page);
            }
            // Where a modelled actor's effect leaves its body, facing what it aims at.
            let aim =
                crate::motion::Aim::action_target(line).or_else(|| spell_subject(line, &battle));
            if let (Some(actor_id), Some(cue)) = (line.actor.as_deref(), line.cue.as_ref()) {
                let impact_ms = actor.map_or(now_ms, |(_, _, start)| start);
                self.models.note_cue(
                    actor_id,
                    cue,
                    aim,
                    impact_ms,
                    matches!(line.kind.as_str(), ATTACK_EVENT | SPELL_EVENT),
                    line.shots.iter().any(|shot| shot.hit == Some(false)),
                );
            }
            // A spell's attack leaves the caster's hands, which cast it in its own line.
            let by_spell = line.kind == ATTACK_EVENT
                && line.cue.as_ref().is_some_and(|cue| cue.spell.is_some());
            let gesture = acting.map(|act| (act.id.as_str(), act.state)).or_else(|| {
                line.actor
                    .as_deref()
                    .filter(|_| by_spell)
                    .map(|id| (id, AnimState::Cast))
            });
            let hand = match (gesture, actor, aim.and_then(stood)) {
                (Some((id, state)), Some((from, height, _)), Some((to, _, _))) => {
                    let base = [from[0], from[1] - height * EYE_SHARE, from[2]];
                    let heading = heading_between(from, to).unwrap_or(0.0);
                    let class = line
                        .cue
                        .as_ref()
                        .and_then(|cue| cue.attack.as_deref())
                        .and_then(crate::weapons::srd_weapon_spec)
                        .or_else(|| {
                            let held = combatants.get(id)?.visual.as_ref()?.loadout.as_ref()?;
                            let slot = match state {
                                AnimState::Ranged | AnimState::Thrown => held.ranged.as_deref(),
                                AnimState::Cast => held.focus.as_deref(),
                                _ => held.main_hand.as_deref(),
                            };
                            crate::weapons::srd_weapon_spec(slot?)
                        })
                        .map(|spec| spec.class);
                    target_of(id)
                        .and_then(|(target, profile)| {
                            self.models.release_point_for(
                                target,
                                profile,
                                (state, line.seq, class),
                                base,
                                heading,
                            )
                        })
                        .or_else(|| {
                            self.models
                                .weapon_anchors(id)
                                .map(|anchors| anchors.tip_world_pos)
                        })
                }
                _ => None,
            };
            let models = &self.models;
            let place_of = |id: &str| {
                let (eye, height_m, ready_ms) = stood(id)?;
                let base = [eye[0], eye[1] - height_m * EYE_SHARE, eye[2]];
                Some((
                    Place {
                        base,
                        eye,
                        height_m,
                        hand: hand.filter(|_| line.actor.as_deref() == Some(id)),
                        chest: models.anchors(id).map(|anchors| anchors.chest).or_else(|| {
                            procedural_wolf(combatants.get(id)?).then_some([
                                base[0],
                                base[1] + height_m * 0.55,
                                base[2],
                            ])
                        }),
                    },
                    ready_ms,
                ))
            };
            let delivery = delivering_attack(marked, index)
                .and_then(|attack| Some((marked[attack].seq, marked[attack].cue.as_ref()?.kind)));
            // Rules emit area saves/damage as following lines, with no shot list.
            // Place the hit effects only on defenders with an actual damage packet.
            let touched: Vec<_> = line
                .area
                .as_ref()
                .map(|area| {
                    battle
                        .combatants
                        .iter()
                        .filter(|c| {
                            battle.dice_rolls.iter().any(|roll| {
                                (roll.area_cast == Some(line.seq)
                                    || (roll.area_cast.is_none()
                                        && roll.seq > line.seq
                                        && area.intersects(c)
                                        && !marked[index + 1..]
                                            .iter()
                                            .take_while(|next| next.seq < roll.seq)
                                            .any(|next| {
                                                matches!(
                                                    next.kind.as_str(),
                                                    ATTACK_EVENT | SPELL_EVENT
                                                )
                                            })))
                                    && roll.kind == crate::dice_roll::RollKind::Damage
                                    && roll.roller == line.actor
                                    && roll.target.as_deref() == Some(c.id.as_str())
                                    && roll.total > 0
                            })
                        })
                        .map(|c| c.id.as_str())
                        .collect()
                })
                .unwrap_or_default();
            // A prone marker is redundant on a body that has just fallen
            // at zero HP. Keep the cue and feed, and mark living prone targets.
            let fallen_marker = line.cue.as_ref().is_some_and(|cue| {
                cue.kind == crate::wire::CueKind::Condition
                    && cue.condition.as_deref() == Some("prone")
            }) && line
                .target
                .as_deref()
                .or(line.actor.as_deref())
                .and_then(|id| combatants.get(id))
                .is_some_and(|c| c.hit_points <= 0);
            if !fallen_marker {
                self.stage
                    .stage(line, grid, &place_of, delivery, now_ms, &touched);
            }
            if self.review.enabled {
                for hit in self.stage.landings().iter().filter(|h| h.seq == line.seq) {
                    self.review.note(
                        line.seq,
                        "landing",
                        format!(
                            "kind:{:?}/target:{}/stage:{:.1}",
                            hit.kind,
                            hit.target.as_deref().unwrap_or("-"),
                            hit.at_ms
                        ),
                    );
                }
            }
            if let Some(area) = &line.area {
                let origin = grid.square_centre_m(area.origin[0], area.origin[1]);
                for hit in self.stage.landings().iter().filter(|hit| {
                    hit.seq == line.seq && hit.kind == crate::vfx_play::LandingKind::Strike
                }) {
                    if let Some(id) = hit.target.as_deref().filter(|id| touched.contains(id)) {
                        self.models.blast_contact(
                            id,
                            origin,
                            actor.map(|(eye, _, _)| eye),
                            hit.at_ms,
                        );
                    }
                }
            }
            if line.kind == ATTACK_EVENT || line.kind == SPELL_EVENT {
                // Reforecast the rest of this read as soon as flight or melee
                // timing is known, before scheduling a second attack or a fall.
                let melee = line
                    .cue
                    .as_ref()
                    .filter(|c| c.kind == crate::wire::CueKind::Melee)
                    .map(|_| line.seq);
                self.dice
                    .record_contacts(self.stage.landings(), now_ms, melee);
                reveals = self.dice.reveals(now_ms);
            }
            // Each modelled figure's part in the line: the actor once it has walked, a target as
            // the blow lands (a hurt waits for its hit flash).
            let ready_ms = actor
                .map_or(now_ms, |(_, _, ready_ms)| ready_ms)
                .max(not_before_ms);
            if matches!(line.kind.as_str(), ATTACK_EVENT | SPELL_EVENT)
                && let (Some(actor_id), Some(aimed)) = (line.actor.as_deref(), aim)
                && let (Some(source), Some(target)) =
                    (combatants.get(actor_id), combatants.get(aimed))
                && source.side != target.side
            {
                let hit = line
                    .shots
                    .iter()
                    .any(|s| s.target == aimed && s.hit == Some(true));
                let through = (acts_ms.unwrap_or(now_ms) + ACT_FACE_MS).max(ready_ms + 1000.);
                let threat = line
                    .cue
                    .as_ref()
                    .filter(|cue| cue.kind == crate::wire::CueKind::Melee)
                    .map(|_| {
                        self.stage
                            .landings()
                            .iter()
                            .find(|strike| {
                                strike.seq == line.seq && strike.target.as_deref() == Some(aimed)
                            })
                            .map_or(ready_ms + BLOW_AT_MS, |strike| strike.at_ms)
                    });
                aims.push((actor_id, aimed, hit, through, threat));
            }
            // A figure the battle scripts cued a motion for plays it in its act's place, at the
            // act's moment; the line's other cues (a cheer, a stop) play once it is shown.
            // TODO(DEV-12): page test that a line's cue replaces its act once, a late cue plays
            // once, and the first read and a restart play none.
            let cued = |cue: &&MotionCueView| cue.id > self.cued_id;
            let mut cues_played = Vec::new();
            for act in &acts {
                let figure = target_of(&act.id);
                let at_ms = match act.role {
                    Role::Actor => acts_ms.unwrap_or(now_ms.max(not_before_ms)),
                    Role::Target => self
                        .stage
                        .landings()
                        .iter()
                        .find(|l| {
                            l.seq == line.seq
                                && l.target.as_deref() == Some(&act.id)
                                && l.kind == crate::vfx_play::LandingKind::Strike
                        })
                        .map_or_else(
                            || {
                                if line.kind == DAMAGE_EVENT && landed_ms.is_some() {
                                    ready_ms
                                } else {
                                    ready_ms + BLOW_AT_MS
                                }
                            },
                            |l| l.at_ms,
                        ),
                };
                let cue = line
                    .motions
                    .iter()
                    .filter(cued)
                    .find(|cue| cue.actor == act.id && !cue.stop);
                let Some(cue) = cue else {
                    let immobilized = act.role == crate::animator::Role::Target
                        && battle.combatants.iter().any(|c| {
                            c.id == act.id
                                && c.conditions
                                    .iter()
                                    .any(|k| matches!(k.as_str(), "paralyzed" | "petrified"))
                        });
                    if immobilized {
                        continue;
                    }
                    if let Some((target, profile)) = figure {
                        let ready = walked(&act.id).map_or(now_ms, |(_, _, at)| at);
                        if self.review.enabled {
                            self.review.note(
                                line.seq,
                                "fallback",
                                format!("actor:{}/anchor:{at_ms:.1}/ready:{ready:.1}", act.id),
                            );
                        }
                        self.models.act_for(
                            &act.id,
                            target,
                            profile,
                            (act.state, line.seq),
                            at_ms,
                            ready,
                        );
                    }
                    continue;
                };
                cues_played.push(cue.id);
                let moment = CueMoment {
                    at_ms,
                    now_ms,
                    role: Some(act.role),
                    fallback: Some((act.state, line.seq)),
                    act_release_ms: None,
                };
                self.review.motion(line.seq, cue, at_ms);
                self.models.cue_for(&act.id, figure, cue, moment);
            }
            for cue in line.motions.iter().filter(cued) {
                if cues_played.contains(&cue.id) {
                    continue;
                }
                let moment = CueMoment {
                    at_ms: ready_ms,
                    now_ms,
                    role: None,
                    fallback: None,
                    act_release_ms: None,
                };
                self.review.motion(line.seq, cue, ready_ms);
                self.models
                    .cue_for(&cue.actor, target_of(&cue.actor), cue, moment);
            }
            // A blow or spell by or against a modelled figure is filmed as a low two-shot, held
            // through the blow; a critical one slows as it lands.
            let modelled = |id: &str| {
                target_of(id)
                    .is_some_and(|(target, _)| self.models.is_ready_for(target.0, target.1))
            };
            if matches!(line.kind.as_str(), ATTACK_EVENT | SPELL_EVENT)
                && let (Some(actor_id), Some(aimed)) = (line.actor.as_deref(), aim)
                && (modelled(actor_id) || modelled(aimed))
                && let (Some((from, from_size, _)), Some((to, to_size, _))) = (actor, stood(aimed))
            {
                let chest = |eye: [f32; 3], height: f32| {
                    [eye[0], eye[1] - height * TWO_SHOT_CHEST_DROP, eye[2]]
                };
                let lands_ms = if line
                    .cue
                    .as_ref()
                    .is_some_and(|c| c.kind == crate::wire::CueKind::Melee)
                {
                    BLOW_AT_MS
                } else {
                    TWO_SHOT_FLIGHT_MS
                };
                if battle.active.as_deref() == Some(actor_id) {
                    let contact = self
                        .stage
                        .landings()
                        .iter()
                        .filter(|l| {
                            l.seq == line.seq
                                && matches!(
                                    l.kind,
                                    crate::vfx_play::LandingKind::Strike
                                        | crate::vfx_play::LandingKind::Release { .. }
                                        | crate::vfx_play::LandingKind::On
                                )
                        })
                        .map(|l| l.at_ms)
                        .reduce(f64::min)
                        .unwrap_or(ready_ms + lands_ms);
                    let release = line
                        .cue
                        .as_ref()
                        .filter(|cue| {
                            cue.kind == crate::wire::CueKind::Ranged || cue.spell.is_some()
                        })
                        .and_then(|cue| {
                            self.stage
                                .launch_ms(line.seq)
                                .or_else(|| cue.spell.as_ref().map(|_| contact))
                        })
                        .map(|at| at.min(contact));
                    if self.review.enabled {
                        self.review.note(
                            line.seq,
                            "exchange",
                            format!(
                                "release:{:.1}/contact:{contact:.1}/verdict:{:.1}",
                                release.unwrap_or(-1.),
                                outcome_at(&reveals, line.seq).unwrap_or(-1.)
                            ),
                        );
                    }
                    self.exchange.push(line.seq, contact, release);
                    if line.shots.iter().any(|s| s.hit == Some(true)) {
                        self.exchange
                            .mark_hit(outcome_at(&reveals, line.seq).unwrap_or(contact));
                    }
                }
                let critical = line.shots.iter().any(|shot| shot.critical);
                // Following, the camera already films the pair (`camera_subject`).
                let framed = self.director.focus() == &Focus::Follow;
                self.cinema.two_shot(
                    (chest(from, from_size), chest(to, to_size)),
                    (acts_ms.unwrap_or(now_ms), ready_ms + lands_ms),
                    critical,
                    framed,
                );
            }
            if line.kind == SPELL_EVENT
                && let (Some(caster), Some((from, _, _)), Some((to, _, _))) =
                    (line.actor.as_deref(), actor, aim.and_then(stood))
                && let Some(heading) = heading_between(from, to)
            {
                faces.push((caster.to_owned(), heading, acts_ms.unwrap_or(now_ms)));
            }
        }
        for (actor, target, hit, through, threat) in aims {
            if let Some(contact_ms) = threat
                && let Some(defender) = movers.get_mut(target)
            {
                defender.aim.defend(actor, contact_ms);
            }
            if let Some(mover) = movers.get_mut(actor) {
                mover.aim.attack(target, hit, through);
            }
        }
        // A cue given to a line already shown (the winners' cheer on the battle's last line)
        // plays now.
        let late = battle
            .feed
            .iter()
            .filter(|line| !fresh.iter().any(|shown| shown.seq == line.seq))
            .flat_map(|line| line.motions.iter().map(move |cue| (line.seq, cue)))
            .filter(|(_, cue)| cue.id > self.cued_id && !cues_catch_up);
        for (seq, cue) in late {
            self.review.motion(seq, cue, now_ms);
            let moment = CueMoment {
                at_ms: now_ms,
                now_ms,
                role: None,
                fallback: None,
                act_release_ms: None,
            };
            self.models
                .cue_for(&cue.actor, target_of(&cue.actor), cue, moment);
        }
        self.cued_id = battle
            .feed
            .iter()
            .flat_map(|line| &line.motions)
            .map(|cue| cue.id)
            .fold(self.cued_id, u64::max);
        for (caster, heading, from_ms) in faces {
            if let Some(mover) = movers.get_mut(&caster) {
                mover.face = Some(Face {
                    heading,
                    from_ms,
                    until_ms: from_ms + ACT_FACE_MS,
                });
            }
        }
        self.movers = movers;
        if active_changed && let Some(square) = self.effects.inspected() {
            self.ask_inspect(square);
        }
        // A figure that falls, dies or stands up in the read keeps the pose shown until the last
        // of its rolls lands.
        if let (Some(shown), Some(until_ms)) = (&self.battle, last_reveal(&reveals)) {
            for combatant in &battle.combatants {
                let Some(before) = shown
                    .combatants
                    .iter()
                    .find(|before| before.id == combatant.id)
                else {
                    continue;
                };
                let was = pose_shown(&self.held_poses, before, now_ms);
                if was != pose_of(combatant) {
                    self.held_poses
                        .insert(combatant.id.clone(), (was, until_ms));
                }
            }
        }
        // The wolf flinches on the same clock as the hit verdict.
        for strike in self.stage.landings() {
            if strike.kind == crate::vfx_play::LandingKind::Strike
                && strike.hit == Some(true)
                && let Some(id) = strike.target.as_deref()
                && combatants.get(id).is_some_and(|c| procedural_wolf(c))
            {
                self.wolf_falls
                    .entry(id.to_owned())
                    .or_default()
                    .recoil(strike.at_ms);
            }
        }
        // The sound reads the landings before the camera's feel takes them.
        if let Some(audio) = &mut self.audio {
            let heard: &[&FeedLine] = if self.battle.is_some() { &fresh } else { &[] };
            audio.read(heard, &battle, self.stage.landings(), &reveals, now_ms);
        }
        let landed = Landed {
            first_ms: reveals
                .iter()
                .map(|(_, at_ms)| *at_ms)
                .reduce(f64::min)
                .unwrap_or(f64::MIN),
            last_ms: last_reveal(&reveals).unwrap_or(f64::MIN),
            reveals: &reveals,
        };
        self.cinema.observe(
            self.battle.as_ref(),
            &battle,
            &fresh,
            &mut self.stage,
            now_ms,
            landed,
        );
        // The DM's line waits for every roll queued, its own moment's among them.
        if self.review.enabled {
            for line in &fresh {
                if let Some(at) = outcome_at(&reveals, line.seq) {
                    self.review
                        .note(line.seq, "verdict", format!("play:{at:.1}"));
                }
            }
        }
        let all_landed_ms = last_reveal(&self.dice.reveals(now_ms));
        self.hold_narration(battle.narration.as_ref(), all_landed_ms, now_ms);
        let fow_mapping = FowGridMapping::from_grid(&battle.grid, battle.visibility.is_some());
        self.atmosphere.set_visibility(
            &self.gpu.device,
            &self.gpu.queue,
            battle.visibility.as_ref(),
            fow_mapping,
        );
        self.battle = Some(battle);
        self.told_reveals = reveals;
        self.tell(now_ms);
        self.figures_stale = true;
    }
}

/// A line or sphere has squares but no attack target. Frame the actual defender
/// closest to the epicentre (the far defender on a line).
pub(super) fn spell_subject<'a>(line: &FeedLine, battle: &'a BattleView) -> Option<&'a str> {
    let area = line.area.as_ref()?;
    let caster = battle
        .combatants
        .iter()
        .find(|c| Some(c.id.as_str()) == line.actor.as_deref())?;
    battle
        .combatants
        .iter()
        .filter(|c| c.side != caster.side && area.intersects(c))
        .min_by_key(|c| {
            let d = (i64::from(c.col) - i64::from(area.origin[0])).pow(2)
                + (i64::from(c.row) - i64::from(area.origin[1])).pow(2);
            if area.shape == "line" { -d } else { d }
        })
        .map(|c| c.id.as_str())
}
