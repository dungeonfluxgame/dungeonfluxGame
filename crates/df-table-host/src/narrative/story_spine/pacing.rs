//! Anti-micro-stalling [`PacingGuard`] state machine persisted inside `story-spine.json`.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::text_util::normalize_obstacle_key;

/// Maximum consecutive checks on a single micro-obstacle before forcing decisive resolution.
const OBSTACLE_MAX_CHECKS: u8 = 2;
/// Maximum consecutive turns on a single micro-obstacle before forcing decisive resolution.
const OBSTACLE_MAX_TURNS: u8 = 3;
/// Minimum turns spent in one place without milestone progress before injecting a world move.
const ROOM_STALL_TURN_THRESHOLD: u16 = 4;
/// Minimum turns between injected world moves.
const WORLD_MOVE_COOLDOWN_TURNS: u64 = 3;

/// Anti-micro-stalling state machine persisted inside `story-spine.json`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct PacingGuard {
    pub(crate) turns_in_current_place: u16,
    pub(crate) turns_since_milestone_advance: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) active_obstacle_key: Option<String>,
    pub(crate) checks_on_current_obstacle: u8,
    pub(crate) turns_on_current_obstacle: u8,
    pub(crate) last_world_move_turn: u64,
    #[serde(default)]
    pub(crate) last_advanced_turn: u64,
}

/// Deterministic pacing directive evaluated from [`PacingGuard`] before each Storyteller turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PacingDirective {
    Normal,
    ResolveObstacleNow,
    InjectWorldMove,
}

impl PacingDirective {
    #[must_use]
    pub(crate) const fn key(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::ResolveObstacleNow => "resolve_obstacle_now",
            Self::InjectWorldMove => "inject_world_move",
        }
    }

    /// Crisp Storyteller guidance string attached to the `pacing` JSON object when non-normal.
    #[must_use]
    pub(crate) const fn guidance(self) -> &'static str {
        match self {
            Self::Normal => "normal pacing",
            Self::ResolveObstacleNow => concat!(
                "Resolve the current obstacle cleanly on this beat and advance the scene: ",
                "set roll_request to null, set active_obstacle_key to null, and deliver ",
                "immediate progress or a costly forward complication — never spawn another ",
                "sub-obstacle on the same lock, latch, or micro-step."
            ),
            Self::InjectWorldMove => concat!(
                "The scene has lingered without major movement: inject an unmistakable external ",
                "world move now (an NPC arrives, a rival agent acts, a bell tolls, or a clear ",
                "trail opens to the next location) and set spine_delta.world_move_injected to true."
            ),
        }
    }
}

/// Inputs to [`PacingGuard::advance`] after a turn resolves.
pub(crate) struct PacingAdvance<'a> {
    pub(crate) current_turn: u64,
    pub(crate) location_changed: bool,
    pub(crate) milestone_advanced: bool,
    pub(crate) world_move_injected: bool,
    pub(crate) obstacle_key: Option<&'a str>,
    pub(crate) rolled_check: bool,
}

impl PacingGuard {
    /// Pure evaluation of the pacing directive for `current_turn`.
    #[must_use]
    pub(crate) fn directive(&self, current_turn: u64) -> PacingDirective {
        if self.active_obstacle_key.is_some()
            && (self.checks_on_current_obstacle >= OBSTACLE_MAX_CHECKS
                || self.turns_on_current_obstacle >= OBSTACLE_MAX_TURNS)
        {
            return PacingDirective::ResolveObstacleNow;
        }
        if self.turns_in_current_place >= ROOM_STALL_TURN_THRESHOLD
            && self.turns_since_milestone_advance >= ROOM_STALL_TURN_THRESHOLD
            && current_turn
                >= self
                    .last_world_move_turn
                    .saturating_add(WORLD_MOVE_COOLDOWN_TURNS)
        {
            return PacingDirective::InjectWorldMove;
        }
        PacingDirective::Normal
    }

    /// Advances structured stall counters deterministically from closed turn outputs.
    pub(crate) fn advance(&mut self, input: PacingAdvance<'_>) {
        let same_turn_continuation =
            input.current_turn > 0 && self.last_advanced_turn == input.current_turn;
        if input.location_changed {
            self.turns_in_current_place = 0;
        } else if !same_turn_continuation {
            self.turns_in_current_place = self.turns_in_current_place.saturating_add(1);
        }

        if input.milestone_advanced {
            self.turns_since_milestone_advance = 0;
        } else if !same_turn_continuation {
            self.turns_since_milestone_advance =
                self.turns_since_milestone_advance.saturating_add(1);
        }

        if input.current_turn > 0 {
            self.last_advanced_turn = input.current_turn;
        }

        if input.world_move_injected {
            self.last_world_move_turn = input.current_turn;
        }

        let normalized_obstacle = input
            .obstacle_key
            .and_then(normalize_obstacle_key)
            .filter(|key| !key.is_empty());
        match normalized_obstacle {
            Some(key) => {
                let same = self
                    .active_obstacle_key
                    .as_deref()
                    .is_some_and(|existing| existing == key);
                if same {
                    if !same_turn_continuation {
                        self.turns_on_current_obstacle =
                            self.turns_on_current_obstacle.saturating_add(1);
                    }
                    if input.rolled_check {
                        self.checks_on_current_obstacle =
                            self.checks_on_current_obstacle.saturating_add(1);
                    }
                } else {
                    self.active_obstacle_key = Some(key);
                    self.turns_on_current_obstacle = 1;
                    self.checks_on_current_obstacle = u8::from(input.rolled_check);
                }
            }
            None => {
                self.active_obstacle_key = None;
                self.turns_on_current_obstacle = 0;
                self.checks_on_current_obstacle = 0;
            }
        }
    }

    /// Builds the `pacing` JSON block injected into Pass-1 `build_turn_facts`.
    #[must_use]
    pub(crate) fn to_turn_json(&self, current_turn: u64) -> Value {
        let directive = self.directive(current_turn);
        json!({
            "turns_in_current_place": self.turns_in_current_place,
            "turns_since_milestone_advance": self.turns_since_milestone_advance,
            "active_obstacle_key": self.active_obstacle_key,
            "checks_on_current_obstacle": self.checks_on_current_obstacle,
            "turns_on_current_obstacle": self.turns_on_current_obstacle,
            "directive": directive.key(),
            "guidance": directive.guidance(),
        })
    }
}
