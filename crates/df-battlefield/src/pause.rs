//! The pause screen's state, kept free of the page so it is tested natively: the play clock that
//! stops while the battle is paused (dice, walks, effects and the DM's caption all run on it, so
//! play resumes exactly where it stopped), the overlay's fade, and what the screen tells. It tells
//! only what the turn order, the name plates and the feed already show (`dice_moment::told_by`),
//! never more. The page draws it in `pause_page`.
use crate::dice_moment::ENDED_PHASE;
use crate::wire::{BattleView, CombatantView, CreatureSize, Side};

/// The HTTP reply to a pause command can arrive after a newer stream
/// update. A real restart or replay seek advances the music epoch. With
/// no epoch we cannot distinguish a restart from an out-of-order update.
pub fn stale_snapshot(current: Option<u64>, incoming: Option<u64>, cursor: u64, end: u64) -> bool {
    current.is_some() && current == incoming && end < cursor
}

#[cfg(test)]
#[test]
fn autoplay_refresh_does_not_rewind_the_stream_or_block_a_seek() {
    assert!(stale_snapshot(Some(7), Some(7), 906, 904));
    assert!(!stale_snapshot(Some(7), Some(7), 906, 906));
    assert!(!stale_snapshot(Some(7), Some(7), 906, 908));
    assert!(!stale_snapshot(Some(7), Some(8), 906, 1));
    assert!(!stale_snapshot(None, None, 906, 1));
}

/// The overlay fades in and out over this long, in milliseconds.
pub const FADE_MS: f64 = 300.0;
/// The rules' condition id of a dead combatant.
const DEAD: &str = "dead";

/// Only an opted-in, paused demo may start itself. Keep the stage clock
/// stopped while the opening view streams, even though the GPU is rendering.
/// Bound both waits so a failed tile or request cannot hide manual controls.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DemoStart {
    Off,
    Waiting(Option<f64>),
    Requested(f64),
}

impl DemoStart {
    pub fn present(&mut self, now_ms: f64, paused_demo: bool, settled: bool) -> bool {
        self.present_stream(now_ms, paused_demo, settled, false)
    }

    pub fn present_stream(
        &mut self,
        now_ms: f64,
        paused_demo: bool,
        settled: bool,
        streaming: bool,
    ) -> bool {
        let limit = if streaming { 24000. } else { 12000. };
        match self {
            Self::Off => {}
            Self::Requested(at) => {
                if !paused_demo || now_ms - *at >= 3000. {
                    *self = Self::Off;
                }
            }
            Self::Waiting(first) => {
                if !paused_demo {
                    *self = Self::Off;
                } else if settled || now_ms - *first.get_or_insert(now_ms) >= limit {
                    *self = Self::Requested(now_ms);
                    return true;
                }
            }
        }
        false
    }
}

/// A change of the pause, for the logs (`feel:pause`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PauseChange {
    /// The battle paused at `at_ms` (the page's clock).
    Paused { at_ms: f64 },
    /// It resumed at `at_ms` after `paused_ms` paused.
    Resumed { at_ms: f64, paused_ms: f64 },
    /// The overlay began to show at `at_ms`.
    Shown { at_ms: f64 },
    /// The overlay finished hiding at `at_ms`, `shown_ms` after it began to show.
    Hidden { at_ms: f64, shown_ms: f64 },
}

/// The play clock and the overlay's fade.
#[derive(Debug, Clone, Default)]
pub struct PauseClock {
    /// When the battle paused, while it is (the page's clock).
    paused_since: Option<f64>,
    /// How long it stood paused before, all told.
    paused_ms: f64,
    /// When the overlay last turned, and how far it had faded in then (0 to 1).
    turned: Option<(f64, f32)>,
    /// When the overlay began to show, while any of it shows.
    shown_since: Option<f64>,
}

impl PauseClock {
    /// Takes whether the battle is `paused` at `now_ms` (the page's clock); returns the change.
    pub fn set(&mut self, paused: bool, now_ms: f64) -> Option<PauseChange> {
        if paused == self.paused() {
            return None;
        }
        let level = self.shown(now_ms);
        self.turned = Some((now_ms, level));
        if paused {
            self.paused_since = Some(now_ms);
            Some(PauseChange::Paused { at_ms: now_ms })
        } else {
            let since = self.paused_since.take().unwrap_or(now_ms);
            let paused_ms = (now_ms - since).max(0.0);
            self.paused_ms += paused_ms;
            Some(PauseChange::Resumed {
                at_ms: now_ms,
                paused_ms,
            })
        }
    }

    pub fn paused(&self) -> bool {
        self.paused_since.is_some()
    }

    /// The loading screen replaces the pause overlay on a demo start.
    /// Discard its unused fade without touching elapsed or paused time.
    pub fn finish_loading(&mut self) {
        if !self.paused() {
            self.turned = None;
        }
    }

    /// The play clock at page time `now_ms`: the page's clock less every pause, standing still
    /// while paused.
    pub fn play_ms(&self, now_ms: f64) -> f64 {
        let current = self
            .paused_since
            .map_or(0.0, |since| (now_ms - since).max(0.0));
        now_ms - self.paused_ms - current
    }

    /// How far the play clock has fallen behind the page's at `now_ms`: an idle figure's breath
    /// runs on by this much, so it keeps breathing while the battle stands still.
    pub fn breath_ms(&self, now_ms: f64) -> f64 {
        now_ms - self.play_ms(now_ms)
    }

    /// How much of the overlay shows at `now_ms`, 0 to 1, fading over [`FADE_MS`].
    pub fn shown(&self, now_ms: f64) -> f32 {
        let Some((turned_ms, level)) = self.turned else {
            return 0.0;
        };
        let moved = ((now_ms - turned_ms).max(0.0) / FADE_MS) as f32;
        if self.paused() {
            (level + moved).min(1.0)
        } else {
            (level - moved).max(0.0)
        }
    }

    /// The overlay's show or hide at `now_ms`, once each.
    pub fn overlay_change(&mut self, now_ms: f64) -> Option<PauseChange> {
        let showing = self.shown(now_ms) > 0.0 || self.paused();
        match (showing, self.shown_since) {
            (true, None) => {
                self.shown_since = Some(now_ms);
                Some(PauseChange::Shown { at_ms: now_ms })
            }
            (false, Some(since)) => {
                self.shown_since = None;
                Some(PauseChange::Hidden {
                    at_ms: now_ms,
                    shown_ms: now_ms - since,
                })
            }
            _ => None,
        }
    }
}

/// How a combatant on the pause screen stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    Up,
    Down,
    Dead,
}

/// The one state a hero's chip on the pause screen tells: its most severe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StateChip {
    Dead,
    /// Down, with its death saves passed and failed when it is making them.
    Down(Option<(u8, u8)>),
    /// Its most severe condition, by id.
    Condition(String),
}

/// The rules' conditions, most severe first; any other comes after them.
const SEVERITY: [&str; 15] = [
    "petrified",
    "paralyzed",
    "unconscious",
    "stunned",
    "incapacitated",
    "restrained",
    "grappled",
    "poisoned",
    "frightened",
    "charmed",
    "blinded",
    "deafened",
    "prone",
    "exhaustion",
    "invisible",
];

impl PauseFigure {
    /// Its one state chip: dead, else down (which says unconscious), else its most severe
    /// condition; `None` standing with none.
    pub fn state_chip(&self) -> Option<StateChip> {
        match self.standing {
            Standing::Dead => Some(StateChip::Dead),
            Standing::Down => Some(StateChip::Down(self.death_saves)),
            Standing::Up => self
                .conditions
                .iter()
                .min_by_key(|key| {
                    SEVERITY
                        .iter()
                        .position(|severe| severe == key)
                        .unwrap_or(SEVERITY.len())
                })
                .map(|key| StateChip::Condition(key.clone())),
        }
    }
}

/// One combatant on the pause screen, as its name plate shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct PauseFigure {
    pub id: String,
    pub name: String,
    /// Its kind: a hero's class, a foe's creature.
    pub kind: String,
    pub size: CreatureSize,
    pub side: Side,
    pub hit_points: i64,
    pub maximum: i64,
    pub temporary: i64,
    /// Its conditions' ids, dead left out (its standing says it).
    pub conditions: Vec<String>,
    pub death_saves: Option<(u8, u8)>,
    pub standing: Standing,
    /// Optional custom portrait URL supplied by the tabletop host.
    pub portrait_url: Option<String>,
}

/// What the pause screen tells.
#[derive(Debug, Clone, PartialEq)]
pub struct PauseSummary {
    /// The level's name.
    pub place: String,
    pub round: u32,
    /// Whose turn it is, by name.
    pub turn: Option<String>,
    /// Whether the battle is over, and the side that won it.
    pub over: bool,
    pub winner: Option<Side>,
    /// Every hero, in turn order.
    pub heroes: Vec<PauseFigure>,
    /// The foes still standing, in turn order.
    pub foes: Vec<PauseFigure>,
}

fn figure(combatant: &CombatantView) -> PauseFigure {
    let dead = combatant.conditions.iter().any(|key| key == DEAD);
    PauseFigure {
        id: combatant.id.clone(),
        name: combatant.name.clone(),
        kind: combatant.kind.clone(),
        size: combatant.size,
        side: combatant.side,
        hit_points: combatant.hit_points,
        maximum: combatant.maximum,
        temporary: combatant.temporary,
        conditions: combatant
            .conditions
            .iter()
            .filter(|key| *key != DEAD)
            .cloned()
            .collect(),
        death_saves: combatant.death_saves,
        standing: if dead {
            Standing::Dead
        } else if combatant.hit_points <= 0 {
            Standing::Down
        } else {
            Standing::Up
        },
        portrait_url: combatant
            .visual
            .as_ref()
            .and_then(|visual| visual.portrait_url.clone()),
    }
}

/// What the pause screen tells of `told` (the battle as the panels show it now) on the level
/// named `place`.
pub fn summary(told: &BattleView, place: &str) -> PauseSummary {
    let in_order: Vec<&CombatantView> = told
        .initiative
        .iter()
        .filter_map(|id| told.combatants.iter().find(|combatant| &combatant.id == id))
        .chain(
            told.combatants
                .iter()
                .filter(|combatant| !told.initiative.contains(&combatant.id)),
        )
        .collect();
    let of_side = |side: Side| {
        in_order
            .iter()
            .filter(move |combatant| combatant.side == side)
            .map(|combatant| figure(combatant))
    };
    PauseSummary {
        place: place.to_owned(),
        round: told.round,
        turn: told.active.as_ref().and_then(|id| {
            told.combatants
                .iter()
                .find(|combatant| &combatant.id == id)
                .map(|combatant| combatant.name.clone())
        }),
        over: told.winner.is_some() || told.phase == ENDED_PHASE,
        winner: Side::ALL
            .into_iter()
            .find(|side| told.winner.as_deref() == Some(side.key())),
        heroes: of_side(Side::Heroes).collect(),
        foes: of_side(Side::Enemies)
            .filter(|foe| foe.standing == Standing::Up)
            .collect(),
    }
}
