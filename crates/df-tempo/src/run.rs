//! One live tempo: a `TempoState` that [`crate::presentation::advance_presentation`] moves at the
//! times it is told, with the memory of recent impulses a cue's `recent` condition reads.
//!
//! The run keeps no clock. Every call carries `now_ms`, so a test drives it with a number and a
//! host with its monotonic clock. The battle host runs its music on it; the table host's journey
//! run (`df-table-host` `tempo/run.rs`) does the same and moves onto it
//! (planning/battle-integration.md, "Known duplicates").

use std::collections::VecDeque;

use df_model::checkpoint::{ContentReference, TempoState};

use crate::cue::{CueMoment, Momentum, RecentImpulse};
use crate::presentation::{
    PresentationError, PresentationInput, PresentationPolicy, TempoPhase,
    advance_presentation_in_place,
};

/// Most recent impulses a run remembers; the oldest goes first.
pub const MAXIMUM_RECENT_IMPULSES: usize = 64;

/// The largest permille: the whole range of an intensity.
const MAXIMUM_PERMILLE: u16 = 1_000;

/// One live tempo.
#[derive(Debug, Clone)]
pub struct TempoRun {
    policy: PresentationPolicy,
    deadband_permille: u16,
    state: TempoState,
    phase: TempoPhase,
    target: u16,
    recent: VecDeque<RecentImpulse>,
}

impl TempoRun {
    /// A tempo at rest (`rest_permille`, calm) at `now_ms`, under `policy` (named by
    /// `policy_reference` in its state). Inertia within `deadband_permille` of zero is a stable
    /// momentum.
    pub fn new(
        policy: PresentationPolicy,
        deadband_permille: u16,
        rest_permille: u16,
        policy_reference: ContentReference,
        now_ms: u64,
    ) -> Result<Self, PresentationError> {
        policy.validate()?;
        if rest_permille > MAXIMUM_PERMILLE || deadband_permille > MAXIMUM_PERMILLE {
            return Err(PresentationError::InvalidInput);
        }
        Ok(Self {
            policy,
            deadband_permille,
            state: TempoState {
                policy: policy_reference.clone(),
                presentation_ticks: now_ms,
                intensity: i64::from(rest_permille),
                inertia: 0,
                fatigue: vec![(policy_reference, 0)],
            },
            phase: TempoPhase::Calm,
            target: rest_permille,
            recent: VecDeque::new(),
        })
    }

    /// Moves the tempo to `now_ms` with no impulse, settling from then toward `target_permille`.
    pub fn advance(&mut self, now_ms: u64, target_permille: u16) -> Result<(), PresentationError> {
        self.step(
            now_ms,
            PresentationInput {
                target_permille,
                impulse_permille: 0,
                release: false,
            },
        )
    }

    /// Moves the tempo to `now_ms` and pushes it by `push_permille` (a release when `release`),
    /// settling from then toward `target_permille`; remembers `kind` at `now_ms`.
    pub fn impulse(
        &mut self,
        kind: &str,
        push_permille: i16,
        release: bool,
        target_permille: u16,
        now_ms: u64,
    ) -> Result<(), PresentationError> {
        self.step(
            now_ms,
            PresentationInput {
                target_permille,
                impulse_permille: push_permille,
                release,
            },
        )?;
        let entry = if self.recent.len() == MAXIMUM_RECENT_IMPULSES {
            self.recent.pop_front().map(|mut recycled| {
                recycled.kind.clear();
                recycled.kind.push_str(kind);
                recycled.at_ms = now_ms;
                recycled
            })
        } else {
            None
        };
        self.recent
            .push_back(entry.unwrap_or_else(|| RecentImpulse {
                kind: kind.to_owned(),
                at_ms: now_ms,
            }));
        Ok(())
    }

    fn step(&mut self, now_ms: u64, input: PresentationInput) -> Result<(), PresentationError> {
        let phase = advance_presentation_in_place(
            &mut self.state,
            self.phase,
            self.target,
            now_ms,
            input,
            self.policy,
        )?;
        self.phase = phase;
        self.target = input.target_permille;
        Ok(())
    }

    pub fn phase(&self) -> TempoPhase {
        self.phase
    }

    /// The intensity as last advanced, in permille.
    pub fn intensity(&self) -> u16 {
        u16::try_from(self.state.intensity.clamp(0, i64::from(MAXIMUM_PERMILLE))).unwrap_or(0)
    }

    /// The intensity the tempo settles toward, in permille.
    pub fn target(&self) -> u16 {
        self.target
    }

    /// The tempo as last advanced, for a director to read at `now_ms`.
    pub fn moment(&mut self, now_ms: u64) -> CueMoment<'_> {
        CueMoment {
            now_ms,
            phase: self.phase,
            intensity: self.intensity(),
            momentum: Momentum::of(self.state.inertia, self.deadband_permille),
            recent: self.recent.make_contiguous(),
        }
    }
}
