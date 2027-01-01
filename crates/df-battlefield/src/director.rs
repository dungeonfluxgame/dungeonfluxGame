//! What the camera looks at, kept free of the page so it is tested natively. Following, it
//! frames the active combatant with its target or destination; Home frames the whole battle, and
//! Tab or a digit one combatant. A manual camera move (or a manual focus) holds for the resume
//! delay, or until the next turn starts, then the follow takes over again; every hand-over is
//! noted with its reason (`take_changes`) for the `feel:camera` log. Every time it is given is on
//! the stage's clock, the one the camera runs on. The camera glides on critically damped springs,
//! its look-at point, distance, turn and tilt together, to the pose the follow composes
//! (`follow::compose`).
use crate::follow::{Pose, Spring, wrapped};
use crate::wire::FollowSettings;

/// The longest step the springs take at once, in seconds (a stalled tab does not jump).
const LONGEST_STEP_S: f32 = 0.1;

/// What the camera is looking at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Focus {
    /// The active combatant with its target or destination.
    Follow,
    /// The whole battle (Home).
    Battle,
    /// One combatant, by id (Tab, a digit).
    Combatant(String),
    /// Where the user left it.
    Free,
}

/// A hand-over between the follow and another focus: the focus taken, why, and when.
#[derive(Debug, Clone, PartialEq)]
pub struct FocusChange {
    pub focus: Focus,
    /// `manual`, `key`, `death_beat`, `delay`, `turn_start` or `settings`.
    pub reason: &'static str,
    pub at_ms: f64,
}

impl Focus {
    /// `follow`, `battle`, `combatant` or `free`, for the log.
    pub fn key(&self) -> &'static str {
        match self {
            Self::Follow => "follow",
            Self::Battle => "battle",
            Self::Combatant(_) => "combatant",
            Self::Free => "free",
        }
    }
}

/// The camera's goal and how it gets there.
pub struct Director {
    settings: FollowSettings,
    focus: Focus,
    /// When true, stays locked on the zoomed-out whole-battlefield overview (`Focus::Battle`)
    /// across turns instead of switching back to cinematic close-up follow (`Focus::Follow`).
    battle_locked: bool,
    death_beat: bool,
    introducing: bool,
    /// When a manual move or focus gives way to the follow again.
    resume_at_ms: Option<f64>,
    /// Target x, y, z, distance, yaw and pitch, while the director drives the camera.
    springs: Option<[Spring; 6]>,
    last_ms: Option<f64>,
    /// The hand-overs since the last `take_changes`.
    changes: Vec<FocusChange>,
}

impl Director {
    pub fn new(settings: FollowSettings) -> Self {
        Self {
            focus: if settings.enabled {
                Focus::Follow
            } else {
                Focus::Free
            },
            settings,
            battle_locked: false,
            death_beat: false,
            introducing: false,
            resume_at_ms: None,
            springs: None,
            last_ms: None,
            changes: Vec::new(),
        }
    }

    pub fn settings(&self) -> FollowSettings {
        self.settings
    }

    /// Takes new settings at `now_ms`; turning the follow on or off takes effect at once.
    pub fn set_settings(&mut self, settings: FollowSettings, now_ms: f64) {
        let switched = settings.enabled != self.settings.enabled;
        self.settings = settings;
        if switched {
            self.resume_at_ms = None;
            let focus = if settings.enabled {
                Focus::Follow
            } else {
                Focus::Free
            };
            self.take(focus, "settings", now_ms);
        }
    }

    /// The hand-overs since the last call, oldest first.
    pub fn take_changes(&mut self) -> Vec<FocusChange> {
        std::mem::take(&mut self.changes)
    }

    fn take(&mut self, focus: Focus, reason: &'static str, now_ms: f64) {
        if focus != self.focus {
            self.changes.push(FocusChange {
                focus: focus.clone(),
                reason,
                at_ms: now_ms,
            });
        }
        self.death_beat = reason == "death_beat";
        self.introducing = reason == "intro";
        self.focus = focus;
    }

    /// A manual inspection of the same figure must restore the turn banner.
    pub fn filming_fall(&self) -> bool {
        self.death_beat
    }

    pub fn introducing(&self) -> bool {
        self.introducing
    }

    pub fn focus(&self) -> &Focus {
        &self.focus
    }

    /// Whether the camera is locked in wide tactical battlefield view (`Focus::Battle`) rather
    /// than cinematic per-turn switching (`Focus::Follow`).
    pub fn is_battlefield_view(&self) -> bool {
        self.battle_locked
    }

    /// Switches between persistent zoomed-out battlefield view (`locked = true`) and cinematic
    /// per-turn switching view (`locked = false`).
    pub fn set_battlefield_view(&mut self, locked: bool, now_ms: f64) {
        self.battle_locked = locked;
        self.resume_at_ms = None;
        if locked {
            self.take(Focus::Battle, "battlefield_view", now_ms);
        } else {
            let focus = if self.settings.enabled {
                Focus::Follow
            } else {
                Focus::Free
            };
            self.take(focus, "cinematic_view", now_ms);
        }
    }

    fn default_active_focus(&self) -> Focus {
        if self.battle_locked {
            Focus::Battle
        } else {
            Focus::Follow
        }
    }

    /// The user moved the camera at `now_ms`: it stays where they left it for the resume delay.
    pub fn manual(&mut self, now_ms: f64) {
        self.hold(Focus::Free, "manual", now_ms);
    }

    /// Looks at `focus` from `now_ms`, for `reason`; with the follow on, it gives way to it after
    /// the resume delay or as the next turn starts.
    pub fn hold(&mut self, focus: Focus, reason: &'static str, now_ms: f64) {
        if focus == Focus::Free {
            self.springs = None;
        }
        self.take(focus, reason, now_ms);
        self.resume_at_ms = self
            .settings
            .enabled
            .then(|| now_ms + f64::from(self.settings.resume_s) * 1000.0);
    }

    /// Stay on a manually selected cast portrait until another camera command.
    pub fn hold_portrait(&mut self, id: String, now_ms: f64) {
        self.take(Focus::Combatant(id), "cast", now_ms);
        self.resume_at_ms = None;
        self.cut(now_ms);
    }

    /// A beat on combatant `id` from `now_ms` for `hold_s` (a death beat): only while the camera
    /// follows the fight, so a manual camera or a held focus stays as the user left it.
    pub fn beat(&mut self, id: &str, now_ms: f64, hold_s: f32) {
        if self.battle_locked || !self.settings.enabled || self.current(now_ms) != &Focus::Follow {
            return;
        }
        self.take(Focus::Combatant(id.to_owned()), "death_beat", now_ms);
        self.resume_at_ms = Some(now_ms + f64::from(hold_s) * 1000.0);
    }

    /// Release only an automatic insert when the result appears. An
    /// operator who took control during the fall keeps their chosen shot.
    pub fn finish_beat(&mut self, now_ms: f64) {
        if self.death_beat {
            self.resume_at_ms = None;
            let focus = self.default_active_focus();
            self.take(focus, "victory", now_ms);
        }
    }

    /// The next initiative entry can arrive before a slowing fall reaches
    /// the floor. Let the insert finish within the new turn's setup.
    pub fn turn_started(&mut self, now_ms: f64) {
        if self.death_beat && self.resume_at_ms.is_some_and(|end| end > now_ms) {
            self.resume_at_ms = self.resume_at_ms.map(|end| end.min(now_ms + 1050.));
            return;
        }
        let target = self.default_active_focus();
        if (self.settings.enabled || self.battle_locked) && self.focus != target {
            self.resume_at_ms = None;
            self.take(target, "turn_start", now_ms);
        }
    }

    /// The focus at `now_ms`, after a held one gave way to the follow.
    pub fn current(&mut self, now_ms: f64) -> &Focus {
        if self.resume_at_ms.is_some_and(|resume| now_ms >= resume) {
            self.resume_at_ms = None;
            let target = self.default_active_focus();
            self.take(target, "delay", now_ms);
        }
        &self.focus
    }

    /// Start a fresh shot without carrying the outgoing camera's velocity through the edit.
    pub fn cut(&mut self, now_ms: f64) {
        self.springs = None;
        self.last_ms = Some(now_ms);
    }

    /// Glides from the camera's pose `now` toward `goal` (none: leave the camera alone) at
    /// `now_ms`, turning the short way round. Returns the camera's new pose while the director
    /// drives it.
    pub fn step(
        &mut self,
        goal: Option<Pose>,
        now: Pose,
        now_ms: f64,
        arrival: f32,
    ) -> Option<Pose> {
        let elapsed_s = self
            .last_ms
            .replace(now_ms)
            .map_or(0.0, |last| ((now_ms - last) / 1000.0) as f32)
            .clamp(0.0, LONGEST_STEP_S);
        let Some(goal) = goal else {
            self.springs = None;
            return None;
        };
        let springs = self.springs.get_or_insert_with(|| {
            [
                Spring::at(now.target[0]),
                Spring::at(now.target[1]),
                Spring::at(now.target[2]),
                Spring::at(now.distance_m),
                Spring::at(now.yaw),
                Spring::at(now.pitch),
            ]
        });
        // The crane already has a timed ease. Let the positional spring
        // settle with the lens so the first lit tile is inside the frame.
        let normal = self.settings.glide_s;
        let glide_s = normal + (normal.min(0.105) - normal) * arrival.clamp(0., 1.);
        let target =
            std::array::from_fn(|axis| springs[axis].step(goal.target[axis], glide_s, elapsed_s));
        let distance_m = springs[3].step(goal.distance_m, glide_s, elapsed_s);
        let yaw_goal = springs[4].value + wrapped(goal.yaw - springs[4].value);
        let yaw = springs[4].step(yaw_goal, glide_s, elapsed_s);
        let pitch = springs[5].step(goal.pitch, glide_s, elapsed_s);
        Some(Pose {
            target,
            distance_m,
            yaw,
            pitch,
        })
    }
}
