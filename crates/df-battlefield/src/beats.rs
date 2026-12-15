//! The battle's beats between two reads, kept free of the page so they are tested natively: what
//! the camera feels (`feel::Kick`) and which numbers float up, and when. The amounts come from the
//! host's numbers (each combatant's hit points before and after the read), the times from when the
//! effects that caused them land (`vfx_play::Landing`), so a number and a shake arrive with the
//! blow that made them. Nothing here decides anything about the fight.
use crate::dice_roll::{RollKind, RollView};
use crate::feel::Kick;
use crate::vfx_play::{Landing, LandingKind};
use crate::wire::{CombatantView, FeedLine};

/// The rules' event names of a forced move (protocol ids, as the feed names its events).
const FORCED_MOVE_EVENTS: [&str; 2] = ["pushed", "pulled"];
/// The rules' condition id of a dead combatant.
const DEAD: &str = "dead";
/// A fall is felt this long after the blow that caused it, in milliseconds.
const FALL_AFTER_MS: f64 = 80.0;
/// Leave time to read the shared results before looking at a lone casualty.
pub(crate) const AREA_FALL_MS: f64 = 270.;
/// A number with nothing landing to time it shows this long after the read, in milliseconds.
const UNTIMED_AFTER_MS: f64 = 150.0;

/// What a floating number says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumberKind {
    Damage(i64),
    Down,
    Defeated,
    Graze(i64),
    Heal(i64),
    Miss,
}

impl NumberKind {
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn is_damage(self) -> bool {
        matches!(
            self,
            Self::Damage(_) | Self::Graze(_) | Self::Down | Self::Defeated
        )
    }
}

/// A number floating up from a combatant.
#[derive(Debug, Clone, PartialEq)]
pub struct Number {
    /// Stable combatant identity for tracking the animated reaction.
    pub target_id: Option<String>,
    /// Name a defender on a crowded group impact.
    pub recipient: Option<String>,
    pub kind: NumberKind,
    pub critical: bool,
    /// The family of the blow, for its colour; `None` for a heal or an untimed change.
    pub family: Option<u32>,
    /// Where it starts, in the world.
    pub point: [f32; 3],
}

/// Choose a clear rectangle near the projected target. Reserve it before
/// placing the next number from the same blast, including the pop scale.
#[cfg(test)]
pub(crate) fn number_slot(
    point: [f32; 2],
    size: [f32; 2],
    screen: (f32, f32),
    crowded: bool,
    used: &[[f32; 4]],
) -> Option<[f32; 4]> {
    follow_number(point, size, screen, crowded, used, None)
}

/// Keep the last clear offset as the number rises. A newly vacated slot
/// should not pull a number across the two faces during a camera move.
#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) fn follow_number(
    [x, y]: [f32; 2],
    [w, h]: [f32; 2],
    screen: (f32, f32),
    crowded: bool,
    used: &[[f32; 4]],
    previous: Option<(f32, f32)>,
) -> Option<[f32; 4]> {
    let side = if x > screen.0 * 0.5 { 1. } else { -1. };
    let span = (w * 0.5 + 12.) * side;
    let dy = h + 3.;
    let start = if crowded { -dy } else { 0. };
    let shift = if crowded { 0. } else { span };
    let offsets = [
        (shift, start),
        (-shift, start),
        (0., -dy),
        (span, 0.),
        (-span, 0.),
        (0., -2. * dy),
        (span, -dy),
        (-span, -dy),
        (0., dy),
        (span, dy),
        (-span, dy),
        (0., -3. * dy),
        (span, -2. * dy),
        (-span, -2. * dy),
        (0., 2. * dy),
        (span * 1.7, 0.),
        (-span * 1.7, 0.),
        (span * 1.7, -dy),
        (-span * 1.7, -dy),
        (span * 1.7, dy),
        (-span * 1.7, dy),
        (0., -4. * dy),
        (0., 3. * dy),
    ];
    // A name is still unambiguous further out on the edge of a burst.
    // Search the two shoulders in rows only if the compact choices failed.
    let outskirts = [-1., 1.].into_iter().flat_map(|side| {
        [0., -1., 1., -2., 2., -3., 3.]
            .into_iter()
            .flat_map(move |row| {
                [2.3, 3.2]
                    .into_iter()
                    .map(move |col| (span * side * col, dy * row))
            })
    });
    // A tight reverse can put the whole torso between the compact slots.
    // Keep the number level with the contact alongside either shoulder.
    let shoulders = [1., -1.].into_iter().flat_map(|side| {
        [2.2, 2.9, 3.6, 4.3]
            .into_iter()
            .map(move |col| (span * side * col, start))
    });
    previous
        .into_iter()
        .chain(offsets)
        .chain(shoulders.take(if crowded { 0 } else { 8 }))
        .chain(outskirts.take(if crowded { 28 } else { 0 }))
        .map(|(dx, dy)| [x + dx - w * 0.5, y + dy - h * 0.5, w, h])
        .find(|&[l, t, _, _]| {
            l >= 0.
                && t >= 0.
                && l + w <= screen.0
                && t + h <= screen.1
                && used
                    .iter()
                    .all(|&[a, b, c, d]| l + w <= a || l >= a + c || t + h <= b || t >= b + d)
        })
}

/// Duration of a damage number, including its fade.
pub const NUMBER_MS: f64 = 1500.;
/// The director's close-up on a fallen combatant.
pub const FALL_INSERT_MS: f64 = 1080.;

/// Damage can outlive the attacking turn. Track the same two clocks as
/// the floating numbers, including hit-stop, slow motion and pauses.
#[derive(Default)]
pub struct ReactionMatte {
    pending: Vec<(f64, f64, f64)>,
    until: Option<f64>,
}

impl ReactionMatte {
    pub fn schedule(&mut self, contact: f64, reveal: f64, duration: f64) {
        self.pending.push((contact, reveal, duration));
    }

    pub fn active(&mut self, stage: f64, play: f64) -> bool {
        self.pending.retain(|&(contact, reveal, duration)| {
            if stage < contact || play < reveal {
                return true;
            }
            let end = stage + duration;
            self.until = Some(self.until.map_or(end, |old| old.max(end)));
            false
        });
        self.until.is_some_and(|end| stage < end)
    }
}

/// One beat: a kick for the camera, a number, or both, at a time on the stage's clock.
#[derive(Debug, Clone, PartialEq)]
pub struct Beat {
    pub at_ms: f64,
    pub kick: Option<Kick>,
    pub number: Option<Number>,
    /// Authoritative roll sequence governing when this beat's number may reveal.
    pub roll_seq: Option<u64>,
}

/// What the beats need of the page.
pub struct BeatContext<'a> {
    /// When the read arrived, on the stage's clock's scale.
    pub now_ms: f64,
    /// Whether a family's hits rumble (thunder, force).
    pub rumbles: &'a dyn Fn(u32) -> bool,
    /// Where a combatant's number starts when nothing landing says (its chest), by id.
    pub chest_of: &'a dyn Fn(&str) -> Option<[f32; 3]>,
    /// The level unit direction a combatant moved between two of its squares, by id.
    pub moved: &'a dyn Fn(&CombatantView, &CombatantView) -> Option<[f32; 2]>,
    /// Authoritative damage rolls from the snapshot, used to emit per-strike floating numbers
    /// when multiple blows land on the same target in one read.
    pub rolls: &'a [RollView],
}

/// Hit points and temporary hit points together: what a blow takes.
fn health(combatant: &CombatantView) -> i64 {
    combatant.hit_points + combatant.temporary.max(0)
}

fn fallen(combatant: &CombatantView) -> bool {
    combatant.hit_points <= 0
        || combatant
            .conditions
            .iter()
            .any(|condition| condition == DEAD)
}

/// Check membership, since a reaction can share the same read.
pub(crate) fn group_target(fresh: &[&FeedLine], id: &str) -> bool {
    fresh.iter().any(|event| {
        event.area.is_some()
            && event.shots.len() > 1
            && event.shots.iter().any(|shot| shot.target == id)
    })
}

/// The beats from the combatants `before` a read to those `after` it, whose new feed lines are
/// `fresh` and whose effects landed as `landings`, in no particular order.
pub fn beats(
    before: &[CombatantView],
    after: &[CombatantView],
    fresh: &[&FeedLine],
    landings: &[Landing],
    context: &BeatContext<'_>,
) -> Vec<Beat> {
    let mut out = Vec::new();
    // A miss can still deal mastery damage. Associate only the immediate
    // mastery and damage pair from the same actor to the same target.
    let grazed = |l: &Landing| {
        l.hit == Some(false)
            && l.target.is_some()
            && fresh.windows(3).any(|w| {
                let [attack, mastery, damage] = [w[0], w[1], w[2]];
                attack.seq == l.seq
                    && mastery.kind == "mastery"
                    && damage.kind == "damage"
                    && attack.actor.is_some()
                    && attack.actor == mastery.actor
                    && attack.actor == damage.actor
                    && mastery.target == l.target
                    && damage.target == l.target
            })
            && before.iter().any(|old| {
                Some(&old.id) == l.target.as_ref()
                    && after
                        .iter()
                        .any(|new| old.id == new.id && health(new) < health(old))
            })
    };
    for landing in landings {
        match landing.kind {
            LandingKind::Release { targets } if targets > 0 => out.push(Beat {
                at_ms: landing.at_ms,
                kick: Some(Kick::Release { targets }),
                number: None,
                roll_seq: None,
            }),
            LandingKind::Strike if landing.hit == Some(false) && !grazed(landing) => {
                out.push(Beat {
                    at_ms: landing.at_ms,
                    kick: Some(Kick::Miss),
                    number: Some(Number {
                        target_id: landing.target.clone(),
                        recipient: None,
                        kind: NumberKind::Miss,
                        critical: false,
                        family: Some(landing.family),
                        point: landing.point,
                    }),
                    roll_seq: Some(landing.seq),
                })
            }
            _ => {}
        }
    }
    // A single fall can punctuate the wide shot once its results have
    // registered. Keep multiple casualties wide and give any unrelated
    // reaction its own insert, independent of combatant order.
    let mut area_fall = None;
    let mut falls = 0;
    for now in after {
        let crowd = group_target(fresh, &now.id);
        let Some(then) = before.iter().find(|combatant| combatant.id == now.id) else {
            continue;
        };
        let reached: Vec<&Landing> = landings
            .iter()
            .filter(|landing| {
                landing.target.as_deref() == Some(now.id.as_str())
                    && (landing.hit != Some(false) || grazed(landing))
                    && !matches!(landing.kind, LandingKind::Release { .. })
            })
            .collect();
        let change = health(now) - health(then);
        let untimed = context.now_ms + UNTIMED_AFTER_MS;
        let chest = || (context.chest_of)(&now.id);
        let mut last_blow_ms = None;
        if change < 0 {
            let taken = -change;
            let share = taken as f32 / now.maximum.max(1) as f32;
            let strikes: Vec<&&Landing> = reached
                .iter()
                .filter(|landing| landing.kind == LandingKind::Strike)
                .collect();
            let critical = strikes.iter().any(|landing| landing.critical);
            if strikes.is_empty() {
                out.push(Beat {
                    at_ms: untimed,
                    kick: Some(Kick::Hit {
                        share,
                        critical: false,
                        rumble: false,
                    }),
                    number: chest().map(|point| Number {
                        target_id: Some(now.id.clone()),
                        recipient: crowd.then(|| now.name.clone()),
                        kind: NumberKind::Damage(taken),
                        critical: false,
                        family: None,
                        point,
                    }),
                    roll_seq: None,
                });
                last_blow_ms = Some(untimed);
            } else {
                let mut strikes = strikes;
                strikes.sort_by(|a, b| a.at_ms.total_cmp(&b.at_ms));
                let each = share / strikes.len() as f32;
                let last = strikes.last().map(|landing| landing.at_ms);
                let target_damage_rolls: Vec<&RollView> = if strikes.len() > 1 {
                    context
                        .rolls
                        .iter()
                        .filter(|roll| {
                            roll.kind == RollKind::Damage
                                && roll.target.as_deref() == Some(now.id.as_str())
                                && fresh.iter().any(|line| line.seq == roll.seq)
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                let split_per_strike =
                    strikes.len() > 1 && target_damage_rolls.len() == strikes.len();
                for (idx, landing) in strikes.iter().enumerate() {
                    let is_last = idx + 1 == strikes.len();
                    let number = if split_per_strike {
                        let roll = target_damage_rolls[idx];
                        let amount = roll
                            .health
                            .as_ref()
                            .map(|h| (h.before - h.after).max(0))
                            .filter(|&delta| delta > 0)
                            .unwrap_or_else(|| roll.total.max(0));
                        Some(Number {
                            target_id: Some(now.id.clone()),
                            recipient: crowd.then(|| now.name.clone()),
                            kind: if grazed(landing) {
                                NumberKind::Graze(amount)
                            } else if is_last && !crowd && !fallen(then) && fallen(now) {
                                if now.conditions.iter().any(|c| c == DEAD) {
                                    NumberKind::Defeated
                                } else {
                                    NumberKind::Down
                                }
                            } else {
                                NumberKind::Damage(amount)
                            },
                            critical: landing.critical,
                            family: Some(landing.family),
                            point: if crowd {
                                chest().unwrap_or(landing.point)
                            } else {
                                landing.point
                            },
                        })
                    } else {
                        is_last.then_some(Number {
                            target_id: Some(now.id.clone()),
                            recipient: crowd.then(|| now.name.clone()),
                            kind: if grazed(landing) {
                                NumberKind::Graze(taken)
                            } else if !crowd && !fallen(then) && fallen(now) {
                                // The ribbon already gives rolled damage, HP
                                // lost and excess. State the result above the
                                // figure without presenting a second damage total.
                                if now.conditions.iter().any(|c| c == DEAD) {
                                    NumberKind::Defeated
                                } else {
                                    NumberKind::Down
                                }
                            } else {
                                NumberKind::Damage(taken)
                            },
                            critical,
                            family: Some(landing.family),
                            point: if crowd {
                                chest().unwrap_or(landing.point)
                            } else {
                                landing.point
                            },
                        })
                    };
                    let roll_seq = if split_per_strike {
                        Some(target_damage_rolls[idx].seq)
                    } else {
                        Some(landing.seq)
                    };
                    out.push(Beat {
                        at_ms: landing.at_ms,
                        kick: Some(Kick::Hit {
                            share: each,
                            critical: landing.critical,
                            rumble: (context.rumbles)(landing.family),
                        }),
                        number,
                        roll_seq,
                    });
                }
                last_blow_ms = last;
            }
        } else if change > 0 {
            let first = reached
                .iter()
                .map(|landing| (landing.at_ms, landing.point))
                .min_by(|a, b| a.0.total_cmp(&b.0));
            let at_ms = first.map_or(untimed, |(at_ms, _)| at_ms);
            out.push(Beat {
                at_ms,
                kick: Some(Kick::Heal),
                number: first
                    .map(|(_, point)| point)
                    .or_else(chest)
                    .map(|point| Number {
                        target_id: Some(now.id.clone()),
                        recipient: crowd.then(|| now.name.clone()),
                        kind: NumberKind::Heal(change),
                        critical: false,
                        family: None,
                        point,
                    }),
                roll_seq: None,
            });
        }
        if fallen(now) && !fallen(then) {
            falls += 1;
            let beat = Beat {
                at_ms: last_blow_ms.unwrap_or(untimed)
                    + if crowd { AREA_FALL_MS } else { FALL_AFTER_MS },
                kick: Some(Kick::Death { id: now.id.clone() }),
                number: None,
                roll_seq: None,
            };
            if crowd {
                area_fall = Some(beat);
            } else {
                out.push(beat);
            }
        }
    }
    if falls == 1 {
        out.extend(area_fall);
    }
    // A simultaneous blast has one camera impulse. Eight defenders
    // must not add eight layers of hit-stop and full-frame shake.
    for i in 0..out.len() {
        let (previous, remaining) = out.split_at_mut(i);
        let current = &mut remaining[0];
        if !current
            .number
            .as_ref()
            .is_some_and(|n| n.recipient.is_some())
        {
            continue;
        }
        let Some(Kick::Hit {
            share,
            critical,
            rumble,
        }) = current.kick.as_ref()
        else {
            continue;
        };
        if let Some(Kick::Hit {
            share: largest,
            critical: crit,
            rumble: low,
        }) = previous
            .iter_mut()
            .find(|b| {
                b.number.as_ref().is_some_and(|n| n.recipient.is_some())
                    && (b.at_ms - current.at_ms).abs() < 1.
                    && matches!(b.kick, Some(Kick::Hit { .. }))
            })
            .and_then(|b| b.kick.as_mut())
        {
            *largest = (*largest).max(*share);
            *crit |= *critical;
            *low |= *rumble;
            current.kick = None;
        }
    }
    for line in fresh {
        if !FORCED_MOVE_EVENTS.contains(&line.kind.as_str()) {
            continue;
        }
        let Some(id) = line.target.as_deref().or(line.actor.as_deref()) else {
            continue;
        };
        let find = |combatants: &[CombatantView]| {
            combatants
                .iter()
                .find(|combatant| combatant.id == id)
                .cloned()
        };
        if let (Some(then), Some(now)) = (find(before), find(after))
            && let Some(direction) = (context.moved)(&then, &now)
        {
            out.push(Beat {
                at_ms: context.now_ms,
                kick: Some(Kick::Shove { direction }),
                number: None,
                roll_seq: None,
            });
        }
    }
    out
}
