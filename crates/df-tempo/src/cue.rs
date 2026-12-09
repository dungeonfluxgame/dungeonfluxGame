//! Which cue a tempo wants and whether the playing one changes to it: pure, over numbers, so a
//! test drives it with a scripted moment and a host drives it with its clock.
//!
//! The tempo wants the first cue whose [`CueCondition`] holds (the base when none does). What
//! plays changes to it only when all of these hold:
//!
//! - the playing cue no longer applies: it does not match even with the hold margin widening its
//!   intensity bounds, or a cue before it in the list now matches strictly (an earlier cue
//!   outranks a later one);
//! - the playing cue has played its minimum dwell, unless the wanted cue interrupts (an outcome
//!   cue such as a victory, which must not wait behind the fight's music);
//! - the wanted cue is ready. A cue that is not is skipped, never awaited.
//!
//! The engine's phase hysteresis keeps the phase from flickering at a threshold; the margin and
//! the dwell keep the music from following every wobble of the intensity. This is the battle
//! host's director today; the table host's journey director (`df-table-host` `tempo/cue.rs`) has
//! the same rules and moves onto this module (planning/battle-integration.md, "Known duplicates").

use crate::presentation::TempoPhase;

/// Which way the intensity is heading, from the engine's inertia.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Momentum {
    Rising,
    Falling,
    Stable,
}

impl Momentum {
    /// The momentum of `inertia`: within `deadband_permille` of zero is stable.
    pub fn of(inertia: i64, deadband_permille: u16) -> Self {
        let deadband = i64::from(deadband_permille);
        if inertia > deadband {
            Self::Rising
        } else if inertia < -deadband {
            Self::Falling
        } else {
            Self::Stable
        }
    }
}

/// An impulse of one of `kinds` within the last `within_ms`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentCondition {
    pub kinds: Vec<String>,
    pub within_ms: u64,
}

/// When a cue applies: every field that is present must hold.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CueCondition {
    /// The engine's phase is one of these.
    pub phases: Option<Vec<TempoPhase>>,
    pub intensity_min: Option<u16>,
    pub intensity_max: Option<u16>,
    pub momentum: Option<Momentum>,
    /// One of these kinds of impulse happened within the window.
    pub recent: Option<RecentCondition>,
}

/// An impulse the run remembers, for a `recent` condition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentImpulse {
    pub kind: String,
    pub at_ms: u64,
}

/// The tempo at one time, as the director reads it.
#[derive(Debug, Clone, Copy)]
pub struct CueMoment<'run> {
    pub now_ms: u64,
    pub phase: TempoPhase,
    /// Permille, 0 to 1000.
    pub intensity: u16,
    pub momentum: Momentum,
    /// Oldest first.
    pub recent: &'run [RecentImpulse],
}

/// How the director changes cues.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CueRules {
    /// How long a cue plays before another may replace it.
    pub min_dwell_ms: u64,
    /// How far outside its intensity bounds the playing cue may drift before it counts as no
    /// longer applying, unless a cue before it applies.
    pub hold_margin_permille: u16,
}

/// What plays, as the director decided it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Playing {
    /// The cue's place in the list.
    pub index: usize,
    /// The time the cue began at.
    pub since_ms: u64,
}

/// Why the playing cue stays or a new one starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CueReason {
    /// The tempo wants the cue that already plays.
    Wanted,
    /// The playing cue still holds within its margin and no cue before it applies.
    Margin,
    /// Nothing played yet.
    Start,
    /// The tempo wants another cue and it may change now.
    Changed,
}

/// What to do at a boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CueChoice {
    Keep(CueReason),
    Switch(CueReason),
    /// A change is wanted and may happen from this time.
    Hold {
        until_ms: u64,
    },
    /// The wanted cue is not ready; what plays stays.
    Skip,
}

/// The director's decision: the cue the tempo wants and what to do about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CueDecision {
    pub wanted: usize,
    pub choice: CueChoice,
}

/// The cue the tempo wants at `moment`: the first of `conditions` that holds, else `base`.
pub fn wanted(conditions: &[CueCondition], base: usize, moment: &CueMoment<'_>) -> usize {
    conditions
        .iter()
        .position(|condition| applies(condition, moment, 0))
        .unwrap_or(base)
}

/// Decides at a boundary. `ready[i]` is whether cue `i` can play now; `interrupts[i]` whether it
/// may replace the playing cue before that one's dwell ends (missing: it may not).
pub fn decide(
    conditions: &[CueCondition],
    base: usize,
    rules: CueRules,
    moment: &CueMoment<'_>,
    playing: Option<Playing>,
    ready: &[bool],
    interrupts: &[bool],
) -> CueDecision {
    let wanted = wanted(conditions, base, moment);
    let is_ready = ready.get(wanted).copied().unwrap_or(false);
    let interrupts = interrupts.get(wanted).copied().unwrap_or(false);
    let Some(playing) = playing else {
        let choice = if is_ready {
            CueChoice::Switch(CueReason::Start)
        } else {
            CueChoice::Skip
        };
        return CueDecision { wanted, choice };
    };
    let dwell_end = playing.since_ms.saturating_add(rules.min_dwell_ms);
    let choice = if playing.index == wanted {
        CueChoice::Keep(CueReason::Wanted)
    } else if playing.index < wanted
        && conditions
            .get(playing.index)
            .is_some_and(|condition| applies(condition, moment, rules.hold_margin_permille))
    {
        CueChoice::Keep(CueReason::Margin)
    } else if moment.now_ms < dwell_end && !interrupts {
        CueChoice::Hold {
            until_ms: dwell_end,
        }
    } else if is_ready {
        CueChoice::Switch(CueReason::Changed)
    } else {
        CueChoice::Skip
    };
    CueDecision { wanted, choice }
}

/// Whether `condition` holds at `moment`, its intensity bounds widened by `margin` permille.
fn applies(condition: &CueCondition, moment: &CueMoment<'_>, margin: u16) -> bool {
    let intensity = moment.intensity;
    condition
        .phases
        .as_ref()
        .is_none_or(|phases| phases.contains(&moment.phase))
        && condition
            .intensity_min
            .is_none_or(|low| intensity.saturating_add(margin) >= low)
        && condition
            .intensity_max
            .is_none_or(|high| intensity <= high.saturating_add(margin))
        && condition
            .momentum
            .is_none_or(|momentum| momentum == moment.momentum)
        && condition.recent.as_ref().is_none_or(|recent| {
            moment.recent.iter().rev().any(|impulse| {
                moment.now_ms.saturating_sub(impulse.at_ms) <= recent.within_ms
                    && recent.kinds.contains(&impulse.kind)
            })
        })
}
