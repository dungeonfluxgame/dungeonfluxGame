//! The battle's beats between two reads, kept free of the page so they are tested natively: what
//! the camera feels (`feel::Kick`) and which numbers float up, and when. The amounts come from the
//! host's numbers (each combatant's hit points before and after the read), the times from when the
//! effects that caused them land (`vfx_play::Landing`), so a number and a shake arrive with the
//! blow that made them. Nothing here decides anything about the fight.
use crate::feel::Kick;
use crate::vfx_play::{Landing, LandingKind};
use crate::wire::{CombatantView, FeedLine};

/// The rules' event names of a forced move (protocol ids, as the feed names its events).
const FORCED_MOVE_EVENTS: [&str; 2] = ["pushed", "pulled"];
/// The rules' condition id of a dead combatant.
const DEAD: &str = "dead";
/// A fall is felt this long after the blow that caused it, in milliseconds.
const FALL_AFTER_MS: f64 = 80.0;
/// A number with nothing landing to time it shows this long after the read, in milliseconds.
const UNTIMED_AFTER_MS: f64 = 150.0;

/// What a floating number says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumberKind {
    Damage(i64),
    Heal(i64),
    Miss,
}

/// A number floating up from a combatant.
#[derive(Debug, Clone, PartialEq)]
pub struct Number {
    pub kind: NumberKind,
    pub critical: bool,
    /// The family of the blow, for its colour; `None` for a heal or an untimed change.
    pub family: Option<u32>,
    /// Where it starts, in the world.
    pub point: [f32; 3],
}

/// One beat: a kick for the camera, a number, or both, at a time on the stage's clock.
#[derive(Debug, Clone, PartialEq)]
pub struct Beat {
    pub at_ms: f64,
    pub kick: Option<Kick>,
    pub number: Option<Number>,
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
    for landing in landings {
        match landing.kind {
            LandingKind::Release { targets } if targets > 0 => out.push(Beat {
                at_ms: landing.at_ms,
                kick: Some(Kick::Release { targets }),
                number: None,
            }),
            LandingKind::Strike if landing.hit == Some(false) => out.push(Beat {
                at_ms: landing.at_ms,
                kick: Some(Kick::Miss),
                number: Some(Number {
                    kind: NumberKind::Miss,
                    critical: false,
                    family: Some(landing.family),
                    point: landing.point,
                }),
            }),
            _ => {}
        }
    }
    for now in after {
        let Some(then) = before.iter().find(|combatant| combatant.id == now.id) else {
            continue;
        };
        let reached: Vec<&Landing> = landings
            .iter()
            .filter(|landing| {
                landing.target.as_deref() == Some(now.id.as_str())
                    && landing.hit != Some(false)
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
                        kind: NumberKind::Damage(taken),
                        critical: false,
                        family: None,
                        point,
                    }),
                });
                last_blow_ms = Some(untimed);
            } else {
                let each = share / strikes.len() as f32;
                let last = strikes
                    .iter()
                    .max_by(|a, b| a.at_ms.total_cmp(&b.at_ms))
                    .map(|landing| landing.at_ms);
                for landing in &strikes {
                    let is_last = Some(landing.at_ms) == last;
                    out.push(Beat {
                        at_ms: landing.at_ms,
                        kick: Some(Kick::Hit {
                            share: each,
                            critical: landing.critical,
                            rumble: (context.rumbles)(landing.family),
                        }),
                        number: is_last.then_some(Number {
                            kind: NumberKind::Damage(taken),
                            critical,
                            family: Some(landing.family),
                            point: landing.point,
                        }),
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
                        kind: NumberKind::Heal(change),
                        critical: false,
                        family: None,
                        point,
                    }),
            });
        }
        if fallen(now) && !fallen(then) {
            out.push(Beat {
                at_ms: last_blow_ms.unwrap_or(untimed) + FALL_AFTER_MS,
                kick: Some(Kick::Death { id: now.id.clone() }),
                number: None,
            });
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
            });
        }
    }
    out
}
