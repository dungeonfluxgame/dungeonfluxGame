//! What the camera looks at, kept free of the page so it is tested natively. Following, it
//! frames the active combatant with its target or destination; Home frames the whole battle, and
//! Tab or a digit one combatant. A manual camera move (or a manual focus) holds for the resume
//! delay, then the follow takes over again. The camera glides on critically damped springs and
//! keeps the user's zoom unless the framing needs it further out.
use crate::follow::{Framing, Spring};
use crate::wire::FollowSettings;

/// The longest step the springs take at once, in seconds (a stalled tab does not jump).
const LONGEST_STEP_S: f32 = 0.1;

/// What the camera is looking at.
#[derive(Clone, Debug, Eq, PartialEq)]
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

/// The camera's goal and how it gets there.
pub struct Director {
    settings: FollowSettings,
    focus: Focus,
    /// When a manual move or focus gives way to the follow again.
    resume_at_ms: Option<f64>,
    /// Target x, y, z and distance, while the director drives the camera.
    springs: Option<[Spring; 4]>,
    /// The user's zoom, kept unless a framing needs more.
    preferred_distance_m: f32,
    last_ms: Option<f64>,
}

impl Director {
    pub fn new(settings: FollowSettings, preferred_distance_m: f32) -> Self {
        Self {
            focus: if settings.enabled {
                Focus::Follow
            } else {
                Focus::Free
            },
            settings,
            resume_at_ms: None,
            springs: None,
            preferred_distance_m,
            last_ms: None,
        }
    }

    pub fn settings(&self) -> FollowSettings {
        self.settings
    }

    /// Takes new settings; turning the follow on or off takes effect at once.
    pub fn set_settings(&mut self, settings: FollowSettings) {
        let switched = settings.enabled != self.settings.enabled;
        self.settings = settings;
        if switched {
            self.resume_at_ms = None;
            self.focus = if settings.enabled {
                Focus::Follow
            } else {
                Focus::Free
            };
        }
    }

    pub fn focus(&self) -> &Focus {
        &self.focus
    }

    /// The user moved the camera at `now_ms`: it stays where they left it for the resume delay.
    pub fn manual(&mut self, now_ms: f64) {
        self.hold(Focus::Free, now_ms);
    }

    /// The user zoomed to `distance_m` at `now_ms`: a manual move whose zoom the follow keeps.
    pub fn zoomed(&mut self, distance_m: f32, now_ms: f64) {
        self.preferred_distance_m = distance_m;
        self.manual(now_ms);
    }

    /// Looks at `focus` from `now_ms`; with the follow on, it gives way to it after the resume
    /// delay.
    pub fn hold(&mut self, focus: Focus, now_ms: f64) {
        if focus == Focus::Free {
            self.springs = None;
        }
        self.focus = focus;
        self.resume_at_ms = self
            .settings
            .enabled
            .then(|| now_ms + f64::from(self.settings.resume_s) * 1000.0);
    }

    /// A beat on combatant `id` from `now_ms` for `hold_s` (a death beat): only while the camera
    /// follows the fight, so a manual camera or a held focus stays as the user left it.
    pub fn beat(&mut self, id: &str, now_ms: f64, hold_s: f32) {
        if !self.settings.enabled || self.current(now_ms) != &Focus::Follow {
            return;
        }
        self.focus = Focus::Combatant(id.to_owned());
        self.resume_at_ms = Some(now_ms + f64::from(hold_s) * 1000.0);
    }

    /// The focus at `now_ms`, after a held one gave way to the follow.
    pub fn current(&mut self, now_ms: f64) -> &Focus {
        if self.resume_at_ms.is_some_and(|resume| now_ms >= resume) {
            self.resume_at_ms = None;
            self.focus = Focus::Follow;
        }
        &self.focus
    }

    /// Glides toward `goal` (none: leave the camera alone) from the camera's `target` and
    /// `distance_m` at `now_ms`; `fit` is the distance that shows a framing's radius. Returns the
    /// camera's new target and distance while the director drives it.
    pub fn step(
        &mut self,
        goal: Option<Framing>,
        target: [f32; 3],
        distance_m: f32,
        fit: impl Fn(f32) -> f32,
        now_ms: f64,
    ) -> Option<([f32; 3], f32)> {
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
                Spring::at(target[0]),
                Spring::at(target[1]),
                Spring::at(target[2]),
                Spring::at(distance_m),
            ]
        });
        let needed = fit(goal.radius_m);
        let wanted = match self.focus {
            Focus::Battle => needed,
            _ => self.preferred_distance_m.max(needed),
        };
        let glide_s = self.settings.glide_s;
        let target =
            std::array::from_fn(|axis| springs[axis].step(goal.centre[axis], glide_s, elapsed_s));
        let distance = springs[3].step(wanted, glide_s, elapsed_s);
        Some((target, distance))
    }
}
