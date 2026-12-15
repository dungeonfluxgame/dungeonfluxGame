//! The camera's feel, kept free of the page so it is tested natively: how the battle's blows,
//! spells and deaths move the camera and the stage's clock. Every kick comes from a beat the
//! host's battle showed (`beats`); the feel decides nothing about the fight.
//!
//! - Impact shake on the trauma model: each kick adds trauma (0 to 1), trauma decays, and the
//!   shake is trauma squared, so small hits barely stir the camera and heavy ones jolt it. The
//!   shake is smooth noise (no random jitter): a shift across the view and a small roll. Thunder
//!   and force hits add a slower, longer rumble on a channel of its own.
//! - Hit-stop: a heavy hit or a critical one nearly stops the stage's clock (figures and effects)
//!   for a moment; the camera keeps shaking.
//! - Punch-in: a critical hit dollies the camera in, then eases it back; a big area spell's
//!   release kicks the view wider; a heal breathes it in softly, with no shake.
//! - Death beat: the stage's clock slows, the picture loses some colour and the camera settles
//!   on the fallen (the page's director holds it there).
//! - Two-shot: a blow or spell by or against a modelled figure eases the camera in, low, on the
//!   two of them, holds through the blow and eases back; a modelled figure's critical blow slows
//!   the stage's clock to a brief slow-motion beat.
//!
//! The stage's clock falls behind the page's clock while it is slowed; afterwards it runs a little
//! fast until it has caught up, so the effects of later reads never wait on old slow-downs.

/// The feel's settings: the settings panel's "Camera feel" section and the address's `cf`,
/// `cfi` and `cfh` (`look`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FeelSettings {
    pub enabled: bool,
    /// Scales the shake, punch-ins, kicks and breathing, 0 to 2.
    pub intensity: f32,
    /// The longest hit-stop, in milliseconds (a critical hit's); 0 turns hit-stop off.
    pub hit_stop_ms: f32,
}

impl Default for FeelSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            intensity: 1.0,
            hit_stop_ms: 76.0,
        }
    }
}

/// How trauma becomes motion and how kicks become trauma: one table, so the feel is tuned in
/// one place.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FeelTuning {
    /// Trauma lost per second.
    pub decay_per_s: f32,
    /// The rumble's trauma lost per second (it lingers).
    pub rumble_decay_per_s: f32,
    /// The shake's widest shift across the view, as a share of the camera's distance.
    pub shift_share: f32,
    /// The shake's widest roll, in radians.
    pub roll_rad: f32,
    /// The shake's and the rumble's noise speeds, in cycles a second.
    pub shake_hz: f32,
    pub rumble_hz: f32,
    /// A hit's trauma: a floor, plus this much for a hit taking all its target's hit points.
    pub hit_trauma: f32,
    pub hit_trauma_per_share: f32,
    /// A critical hit's trauma is multiplied by this.
    pub critical_gain: f32,
    pub miss_trauma: f32,
    /// An area spell's release: a floor plus this per creature caught, at most `release_most`.
    pub release_trauma: f32,
    pub release_per_target: f32,
    pub release_most: f32,
    pub shove_trauma: f32,
    pub death_trauma: f32,
    /// A hit taking at least this share of its target's hit points stops the clock.
    pub heavy_share: f32,
    /// A heavy hit's hit-stop is this share of the settings' longest.
    pub heavy_stop_share: f32,
    /// The clock's rate while stopped and at the death beat's slowest.
    pub stop_rate: f64,
    pub death_rate: f64,
    /// The death beat's slow-down: easing in, holding and easing out, in milliseconds.
    pub death_in_ms: f64,
    pub death_hold_ms: f64,
    pub death_out_ms: f64,
    /// How much colour the death beat takes out at its height, and over how long.
    pub death_desaturate: f32,
    pub death_grey_ms: f64,
    /// The fastest the clock runs while it catches up.
    pub catch_up_rate: f64,
    /// A critical punch-in: how far in (share of the distance) and its envelope.
    pub punch_share: f32,
    pub punch_in_ms: f64,
    pub punch_hold_ms: f64,
    pub punch_out_ms: f64,
    /// A release's kick out (share of the field of view) and its envelope.
    pub kick_share: f32,
    pub kick_in_ms: f64,
    pub kick_out_ms: f64,
    /// A heal's breath in (share of the distance) and how long it takes.
    pub breath_share: f32,
    pub breath_ms: f64,
    /// A shove's nudge (share of the distance) and its envelope.
    pub nudge_share: f32,
    pub nudge_ms: f64,
    /// A two-shot: how long it eases in and back (never quicker than a person follows), how far
    /// it lowers the camera (radians) and the room round the two (metres).
    pub two_shot_in_ms: f64,
    pub two_shot_out_ms: f64,
    pub two_shot_lower_rad: f32,
    pub two_shot_margin_m: f32,
    /// A slow-motion beat: the clock's rate at its slowest and its envelope.
    pub slow_motion_rate: f64,
    pub slow_motion_in_ms: f64,
    pub slow_motion_hold_ms: f64,
    pub slow_motion_out_ms: f64,
}

impl Default for FeelTuning {
    fn default() -> Self {
        Self {
            decay_per_s: 1.5,
            rumble_decay_per_s: 0.8,
            shift_share: 0.016,
            roll_rad: 0.024,
            shake_hz: 11.0,
            rumble_hz: 3.2,
            hit_trauma: 0.32,
            hit_trauma_per_share: 0.8,
            critical_gain: 1.5,
            miss_trauma: 0.12,
            release_trauma: 0.5,
            release_per_target: 0.06,
            release_most: 0.8,
            shove_trauma: 0.22,
            death_trauma: 0.3,
            heavy_share: 0.3,
            heavy_stop_share: 0.7,
            stop_rate: 0.04,
            death_rate: 0.3,
            death_in_ms: 140.0,
            death_hold_ms: 420.0,
            death_out_ms: 500.0,
            death_desaturate: 0.6,
            death_grey_ms: 1500.0,
            catch_up_rate: 1.25,
            punch_share: 0.11,
            punch_in_ms: 90.0,
            punch_hold_ms: 140.0,
            punch_out_ms: 520.0,
            kick_share: 0.07,
            kick_in_ms: 70.0,
            kick_out_ms: 480.0,
            breath_share: 0.04,
            breath_ms: 1500.0,
            nudge_share: 0.02,
            nudge_ms: 420.0,
            two_shot_in_ms: 550.0,
            two_shot_out_ms: 1000.0,
            two_shot_lower_rad: 0.32,
            two_shot_margin_m: 0.9,
            slow_motion_rate: 0.44,
            slow_motion_in_ms: 90.0,
            slow_motion_hold_ms: 245.0,
            slow_motion_out_ms: 160.0,
        }
    }
}

/// Something in the battle the camera feels.
#[derive(Debug, Clone, PartialEq)]
pub enum Kick {
    /// A hit taking `share` of its target's hit points (0 to 1); a `rumble` one is thunder or
    /// force.
    Hit {
        share: f32,
        critical: bool,
        rumble: bool,
    },
    Miss,
    /// A big area spell going off over `targets` creatures.
    Release {
        targets: u32,
    },
    Heal,
    /// A creature pushed or pulled along the level `direction` (a unit vector, x then z).
    Shove {
        direction: [f32; 2],
    },
    /// Combatant `id` fell (dead, or down at 0 hit points).
    Death {
        id: String,
    },
    /// A blow or spell from chest point `from` to chest point `to`: the camera eases in low on
    /// the two and holds `hold_ms` before easing back.
    TwoShot {
        from: [f32; 3],
        to: [f32; 3],
        hold_ms: f64,
    },
    /// A brief slow-motion beat (a modelled figure's critical blow).
    SlowMotion,
}

impl Kick {
    /// Its name in the log (`hit`, `critical`, `miss`, ...).
    pub fn name(&self) -> &'static str {
        match self {
            Self::Hit { critical: true, .. } => "critical",
            Self::Hit { .. } => "hit",
            Self::Miss => "miss",
            Self::Release { .. } => "release",
            Self::Heal => "heal",
            Self::Shove { .. } => "shove",
            Self::Death { .. } => "death",
            Self::TwoShot { .. } => "two_shot",
            Self::SlowMotion => "slow_motion",
        }
    }
}

/// The camera's change this frame, over its framing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Feel {
    /// Shift across the view (right, up), as a share of the camera's distance.
    pub shift: [f32; 2],
    /// Roll about the view axis, in radians.
    pub roll: f32,
    /// A level shift in the world (x, z), as a share of the camera's distance.
    pub nudge: [f32; 2],
    /// The camera's distance is multiplied by this (below 1 dollies in).
    pub distance_scale: f32,
    /// The field of view is multiplied by this (above 1 widens).
    pub view_scale: f32,
    /// How much colour the picture loses, 0 to 1.
    pub desaturate: f32,
    /// A two-shot the camera leans into, while one plays.
    pub shot: Option<Shot>,
}

impl Feel {
    /// The event can be queued during a casualty insert but fire after the
    /// next shot cuts in. Decide ownership on the sampling frame. Recoil and
    /// other lens effects stay active under either camera.
    pub fn for_camera(mut self, directed: bool, gate: f32) -> Self {
        if directed {
            self.shot = None;
        } else if let Some(shot) = &mut self.shot {
            shot.weight *= gate;
        }
        self
    }

    pub const STILL: Self = Self {
        shift: [0.0; 2],
        roll: 0.0,
        nudge: [0.0; 2],
        distance_scale: 1.0,
        view_scale: 1.0,
        desaturate: 0.0,
        shot: None,
    };
}

/// A two-shot's framing this frame: the camera turns its target to `centre`, comes close enough
/// to frame `radius_m` (never further out) and lowers its eye by `lower_rad`, all by `weight`
/// (0 to 1, eased).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shot {
    pub centre: [f32; 3],
    pub radius_m: f32,
    pub lower_rad: f32,
    pub weight: f32,
}

/// One timing the feel played, for the page's effect log: what, on the page's clock.
#[derive(Debug, Clone, PartialEq)]
pub struct FeelEvent {
    /// The kick's name (`hit`, `critical`, ...).
    pub kick: &'static str,
    /// `shake`, `hit_stop`, `punch_in`, `kick_out`, `breath`, `nudge` or `death_beat`.
    pub part: &'static str,
    pub start: bool,
    pub at_ms: f64,
    /// Planned length at the start, played length at the end, in milliseconds.
    pub duration_ms: f64,
    /// The shake's trauma when it starts.
    pub trauma: f32,
}

/// An envelope on the page's clock: rises over `in_ms`, holds, falls over `out_ms`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Envelope {
    started_ms: f64,
    in_ms: f64,
    hold_ms: f64,
    out_ms: f64,
    amount: f32,
}

impl Envelope {
    fn end_ms(&self) -> f64 {
        self.started_ms + self.in_ms + self.hold_ms + self.out_ms
    }

    /// Its level at `now_ms`, eased: 0 before and after, `amount` while it holds.
    fn at(&self, now_ms: f64) -> f32 {
        let age = now_ms - self.started_ms;
        let level = if age < 0.0 || now_ms >= self.end_ms() {
            0.0
        } else if age < self.in_ms {
            smooth(age / self.in_ms.max(1.0))
        } else if age < self.in_ms + self.hold_ms {
            1.0
        } else {
            1.0 - smooth((age - self.in_ms - self.hold_ms) / self.out_ms.max(1.0))
        };
        level as f32 * self.amount
    }
}

fn smooth(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// A slow-down of the stage's clock on the page's clock: to `rate` and back by its envelope.
#[derive(Debug, Clone, Copy, PartialEq)]
struct SlowDown {
    envelope: Envelope,
    rate: f64,
}

impl SlowDown {
    fn rate_at(&self, now_ms: f64) -> f64 {
        let depth = f64::from(self.envelope.at(now_ms));
        1.0 - (1.0 - self.rate) * depth
    }

    /// The stage time it takes away between `from_ms` and `to_ms` on the page's clock, so a
    /// slow-down covers only its own time, not every whole frame it touches.
    fn lost_ms(&self, from_ms: f64, to_ms: f64) -> f64 {
        const STEPS: u32 = 8;
        let step_ms = (to_ms - from_ms) / f64::from(STEPS);
        (0..STEPS)
            .map(|step| 1.0 - self.rate_at(from_ms + step_ms * (f64::from(step) + 0.5)))
            .sum::<f64>()
            * step_ms
    }
}

/// A started effect, kept to log its end.
#[derive(Debug, Clone, PartialEq)]
struct Playing {
    kick: &'static str,
    part: &'static str,
    started_ms: f64,
    end_ms: f64,
}

/// The camera's feel: kicks waiting on the stage's clock, the trauma, the envelopes playing and
/// the stage's clock itself.
#[derive(Debug, Clone)]
pub struct CameraFeel {
    settings: FeelSettings,
    tuning: FeelTuning,
    /// Kicks to play when the stage's clock reaches their time.
    waiting: Vec<(f64, Kick)>,
    trauma: f32,
    rumble: f32,
    /// When the shake started, while it lasts (for its log line).
    shaking: Option<(f64, &'static str)>,
    slow_downs: Vec<SlowDown>,
    /// Dolly (distance), view kick, breath, desaturation and nudge envelopes.
    dollies: Vec<Envelope>,
    kicks: Vec<Envelope>,
    greys: Vec<Envelope>,
    nudges: Vec<(Envelope, [f32; 2])>,
    /// Two-shots, each with its framing's centre and radius.
    shots: Vec<(Envelope, [f32; 3], f32)>,
    playing: Vec<Playing>,
    /// The page's clock and the stage's on the last advance.
    page_ms: Option<f64>,
    stage_ms: f64,
    /// Combatants that fell, for the director's beat, since the last take.
    fallen: Vec<String>,
    log: Vec<FeelEvent>,
}

/// The least shake that counts as shaking, for the log.
const SHAKING_LEAST: f32 = 0.004;

impl CameraFeel {
    pub fn new(settings: FeelSettings) -> Self {
        Self {
            settings,
            tuning: FeelTuning::default(),
            waiting: Vec::new(),
            trauma: 0.0,
            rumble: 0.0,
            shaking: None,
            slow_downs: Vec::new(),
            dollies: Vec::new(),
            kicks: Vec::new(),
            greys: Vec::new(),
            nudges: Vec::new(),
            shots: Vec::new(),
            playing: Vec::new(),
            page_ms: None,
            stage_ms: 0.0,
            fallen: Vec::new(),
            log: Vec::new(),
        }
    }

    pub fn settings(&self) -> FeelSettings {
        self.settings
    }

    /// Takes new settings; turned off, the camera settles at once and the clock catches up.
    pub fn set_settings(&mut self, settings: FeelSettings) {
        self.settings = settings;
        if !settings.enabled {
            self.trauma = 0.0;
            self.rumble = 0.0;
            self.slow_downs.clear();
            self.dollies.clear();
            self.kicks.clear();
            self.greys.clear();
            self.nudges.clear();
            self.shots.clear();
        }
    }

    /// Plays `kick` when the stage's clock reaches `at_ms`.
    pub fn add(&mut self, at_ms: f64, kick: Kick) {
        if self.settings.enabled {
            self.waiting.push((at_ms, kick));
        }
    }

    /// Forgets every kick waiting (a restarted battle).
    pub fn clear(&mut self) {
        self.waiting.clear();
    }

    /// The stage's clock (figures and effects) for the page's clock `page_ms`; plays the kicks
    /// it reaches. Called once a frame, with a clock that never goes back.
    pub fn advance(&mut self, page_ms: f64) -> f64 {
        let Some(last_ms) = self.page_ms.replace(page_ms) else {
            self.stage_ms = page_ms;
            return page_ms;
        };
        // Clamp per-frame stage advance to <= 67 ms (2 frames at 30 FPS) and measure slowdown
        // loss over the exact clamped window `[page_ms - elapsed_ms, page_ms]` so overlapping
        // hit-stop / death-beat slow-downs never push `advanced_ms` negative or rewind `stage_ms`.
        let elapsed_ms = (page_ms - last_ms).clamp(0.0, 67.0);
        let window_start_ms = page_ms - elapsed_ms;
        let lost_ms = self
            .slow_downs
            .iter()
            .map(|slow| slow.lost_ms(window_start_ms, page_ms))
            .fold(0.0, f64::max)
            .min(elapsed_ms);
        let behind_ms = last_ms - self.stage_ms;
        let raw_advanced_ms = if lost_ms > 0.0 || behind_ms <= 0.0 {
            elapsed_ms - lost_ms
        } else {
            elapsed_ms * self.tuning.catch_up_rate
        };
        let advanced_ms = raw_advanced_ms.clamp(0.0, 67.0);
        self.stage_ms = (self.stage_ms + advanced_ms)
            .max(self.stage_ms)
            .min(page_ms);
        self.slow_downs
            .retain(|slow| page_ms < slow.envelope.end_ms());
        // The frame's time wears down what already played; a kick due now starts whole.
        self.decay(elapsed_ms as f32 / 1000.0, page_ms);
        let stage_ms = self.stage_ms;
        let (due, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut self.waiting)
            .into_iter()
            .partition(|(at_ms, _)| *at_ms <= stage_ms);
        self.waiting = waiting;
        for (_, kick) in due {
            self.play(&kick, page_ms);
        }
        self.stage_ms
    }

    /// The stage's clock on the last advance.
    pub fn stage_ms(&self) -> f64 {
        self.stage_ms
    }

    /// The combatants that fell since the last call, for the director's beat.
    pub fn take_fallen(&mut self) -> Vec<String> {
        std::mem::take(&mut self.fallen)
    }

    /// The timings played since the last call, oldest first.
    pub fn take_log(&mut self) -> Vec<FeelEvent> {
        std::mem::take(&mut self.log)
    }

    /// The trauma now, 0 to 1.
    pub fn trauma(&self) -> f32 {
        self.trauma.max(self.rumble)
    }

    fn play(&mut self, kick: &Kick, now_ms: f64) {
        let tuning = self.tuning;
        let intensity = self.settings.intensity.max(0.0);
        let name = kick.name();
        let mut trauma = 0.0;
        match kick {
            Kick::Hit {
                share,
                critical,
                rumble,
            } => {
                let share = share.clamp(0.0, 1.0);
                trauma = tuning.hit_trauma + tuning.hit_trauma_per_share * share;
                if *critical {
                    trauma *= tuning.critical_gain;
                }
                if *rumble {
                    self.rumble = (self.rumble + trauma * 0.8).min(1.0);
                }
                let stop_ms = f64::from(self.settings.hit_stop_ms.max(0.0));
                let stop_ms = if *critical {
                    stop_ms
                } else if share >= tuning.heavy_share {
                    stop_ms * f64::from(tuning.heavy_stop_share)
                } else {
                    0.0
                };
                if stop_ms > 0.0 {
                    self.slow(
                        name,
                        "hit_stop",
                        now_ms,
                        (0.0, stop_ms, 0.0),
                        tuning.stop_rate,
                    );
                }
                if *critical {
                    let punch = Envelope {
                        started_ms: now_ms,
                        in_ms: tuning.punch_in_ms,
                        hold_ms: tuning.punch_hold_ms,
                        out_ms: tuning.punch_out_ms,
                        amount: tuning.punch_share * intensity,
                    };
                    self.started(name, "punch_in", now_ms, punch.end_ms());
                    self.dollies.push(punch);
                }
            }
            Kick::Miss => trauma = tuning.miss_trauma,
            Kick::Release { targets } => {
                trauma = (tuning.release_trauma + tuning.release_per_target * *targets as f32)
                    .min(tuning.release_most);
                let kick = Envelope {
                    started_ms: now_ms,
                    in_ms: tuning.kick_in_ms,
                    hold_ms: 0.0,
                    out_ms: tuning.kick_out_ms,
                    amount: tuning.kick_share * intensity,
                };
                self.started(name, "kick_out", now_ms, kick.end_ms());
                self.kicks.push(kick);
            }
            Kick::Heal => {
                let half = tuning.breath_ms * 0.5;
                let breath = Envelope {
                    started_ms: now_ms,
                    in_ms: half,
                    hold_ms: 0.0,
                    out_ms: half,
                    amount: tuning.breath_share * intensity,
                };
                self.started(name, "breath", now_ms, breath.end_ms());
                self.dollies.push(breath);
            }
            Kick::Shove { direction } => {
                trauma = tuning.shove_trauma;
                let nudge = Envelope {
                    started_ms: now_ms,
                    in_ms: tuning.nudge_ms * 0.25,
                    hold_ms: 0.0,
                    out_ms: tuning.nudge_ms * 0.75,
                    amount: tuning.nudge_share * intensity,
                };
                self.started(name, "nudge", now_ms, nudge.end_ms());
                self.nudges.push((nudge, *direction));
            }
            Kick::Death { id } => {
                trauma = tuning.death_trauma;
                let timing = (
                    tuning.death_in_ms,
                    tuning.death_hold_ms,
                    tuning.death_out_ms,
                );
                self.slow(name, "death_beat", now_ms, timing, tuning.death_rate);
                let third = tuning.death_grey_ms / 3.0;
                self.greys.push(Envelope {
                    started_ms: now_ms,
                    in_ms: third * 0.5,
                    hold_ms: third * 0.5,
                    out_ms: third * 2.0,
                    amount: tuning.death_desaturate,
                });
                self.fallen.push(id.clone());
            }
            Kick::TwoShot { from, to, hold_ms } => {
                let centre = std::array::from_fn(|axis| (from[axis] + to[axis]) * 0.5);
                let half = distance(*from, *to) * 0.5;
                let shot = Envelope {
                    started_ms: now_ms,
                    in_ms: tuning.two_shot_in_ms,
                    hold_ms: hold_ms.max(0.0),
                    out_ms: tuning.two_shot_out_ms,
                    amount: 1.0,
                };
                self.started(name, "two_shot", now_ms, shot.end_ms());
                self.shots
                    .push((shot, centre, half + tuning.two_shot_margin_m));
            }
            Kick::SlowMotion => {
                let timing = (
                    tuning.slow_motion_in_ms,
                    tuning.slow_motion_hold_ms,
                    tuning.slow_motion_out_ms,
                );
                self.slow(name, "slow_motion", now_ms, timing, tuning.slow_motion_rate);
            }
        }
        if trauma > 0.0 {
            self.trauma = (self.trauma + trauma).min(1.0);
            if self.shaking.is_none() {
                self.shaking = Some((now_ms, name));
                self.log.push(FeelEvent {
                    kick: name,
                    part: "shake",
                    start: true,
                    at_ms: now_ms,
                    duration_ms: f64::from(self.trauma() / self.tuning.decay_per_s) * 1000.0,
                    trauma: self.trauma(),
                });
            }
        }
    }

    fn slow(
        &mut self,
        kick: &'static str,
        part: &'static str,
        now_ms: f64,
        (in_ms, hold_ms, out_ms): (f64, f64, f64),
        rate: f64,
    ) {
        let envelope = Envelope {
            started_ms: now_ms,
            in_ms,
            hold_ms,
            out_ms,
            amount: 1.0,
        };
        self.started(kick, part, now_ms, envelope.end_ms());
        self.slow_downs.push(SlowDown { envelope, rate });
    }

    fn started(&mut self, kick: &'static str, part: &'static str, now_ms: f64, end_ms: f64) {
        self.log.push(FeelEvent {
            kick,
            part,
            start: true,
            at_ms: now_ms,
            duration_ms: end_ms - now_ms,
            trauma: 0.0,
        });
        self.playing.push(Playing {
            kick,
            part,
            started_ms: now_ms,
            end_ms,
        });
    }

    /// Lets the trauma fall by `elapsed_s` and logs what ended by `now_ms`.
    fn decay(&mut self, elapsed_s: f32, now_ms: f64) {
        self.trauma = (self.trauma - self.tuning.decay_per_s * elapsed_s).max(0.0);
        self.rumble = (self.rumble - self.tuning.rumble_decay_per_s * elapsed_s).max(0.0);
        if let Some((started_ms, kick)) = self.shaking
            && self.trauma() * self.trauma() < SHAKING_LEAST
        {
            self.shaking = None;
            self.log.push(FeelEvent {
                kick,
                part: "shake",
                start: false,
                at_ms: now_ms,
                duration_ms: now_ms - started_ms,
                trauma: 0.0,
            });
        }
        let (ended, playing): (Vec<_>, Vec<_>) = std::mem::take(&mut self.playing)
            .into_iter()
            .partition(|playing| now_ms >= playing.end_ms);
        self.playing = playing;
        for done in ended {
            self.log.push(FeelEvent {
                kick: done.kick,
                part: done.part,
                start: false,
                at_ms: now_ms,
                duration_ms: now_ms - done.started_ms,
                trauma: 0.0,
            });
        }
        self.dollies.retain(|envelope| now_ms < envelope.end_ms());
        self.kicks.retain(|envelope| now_ms < envelope.end_ms());
        self.greys.retain(|envelope| now_ms < envelope.end_ms());
        self.nudges
            .retain(|(envelope, _)| now_ms < envelope.end_ms());
        self.shots
            .retain(|(envelope, _, _)| now_ms < envelope.end_ms());
    }

    /// The camera's change at the page's clock `now_ms` (the last advance's).
    pub fn feel(&self, now_ms: f64) -> Feel {
        if !self.settings.enabled {
            return Feel::STILL;
        }
        let intensity = self.settings.intensity.max(0.0);
        let seconds = (now_ms / 1000.0) as f32;
        let shake = self.trauma * self.trauma * intensity;
        let rumble = self.rumble * self.rumble * intensity;
        let wave = |channel: f32, hz: f32| smooth_noise(seconds * hz, channel);
        let tuning = &self.tuning;
        let shift = [
            (shake * wave(0.0, tuning.shake_hz) + rumble * wave(10.0, tuning.rumble_hz))
                * tuning.shift_share,
            (shake * wave(1.0, tuning.shake_hz) + rumble * wave(11.0, tuning.rumble_hz))
                * tuning.shift_share,
        ];
        let roll = (shake * wave(2.0, tuning.shake_hz * 0.8)
            + rumble * wave(12.0, tuning.rumble_hz))
            * tuning.roll_rad;
        let dolly: f32 = self
            .dollies
            .iter()
            .map(|envelope| envelope.at(now_ms))
            .sum();
        let kick: f32 = self.kicks.iter().map(|envelope| envelope.at(now_ms)).sum();
        let grey = self
            .greys
            .iter()
            .map(|envelope| envelope.at(now_ms))
            .fold(0.0, f32::max);
        let mut nudge = [0.0; 2];
        for (envelope, direction) in &self.nudges {
            let level = envelope.at(now_ms);
            nudge[0] += direction[0] * level;
            nudge[1] += direction[1] * level;
        }
        Feel {
            shift,
            roll,
            nudge,
            distance_scale: (1.0 - dolly).clamp(0.6, 1.0),
            view_scale: (1.0 + kick).clamp(1.0, 1.3),
            desaturate: grey.clamp(0.0, 1.0),
            shot: self.shot(now_ms),
        }
    }

    /// The two-shots playing at `now_ms` as one: their framings blended by their levels, so a
    /// second blow while one holds glides rather than cuts.
    fn shot(&self, now_ms: f64) -> Option<Shot> {
        let mut total = 0.0;
        let mut centre = [0.0; 3];
        let mut radius_m = 0.0;
        for (envelope, middle, radius) in &self.shots {
            let level = envelope.at(now_ms);
            total += level;
            for axis in 0..3 {
                centre[axis] += middle[axis] * level;
            }
            radius_m += radius * level;
        }
        (total > 1e-4).then(|| Shot {
            centre: centre.map(|value| value / total),
            radius_m: radius_m / total,
            lower_rad: self.tuning.two_shot_lower_rad,
            weight: total.min(1.0),
        })
    }
}

fn distance(from: [f32; 3], to: [f32; 3]) -> f32 {
    (0..3)
        .map(|axis| (to[axis] - from[axis]).powi(2))
        .sum::<f32>()
        .sqrt()
}

/// Smooth noise in -1 to 1 along `t` (cycles), one stream per `channel`: value noise with a
/// smoothstep between hashed knots, so the shake glides rather than jitters.
pub fn smooth_noise(t: f32, channel: f32) -> f32 {
    let knot = t.floor();
    let along = t - knot;
    let eased = along * along * (3.0 - 2.0 * along);
    let at = |k: f32| {
        let hashed = ((k * 127.1 + channel * 311.7).sin() * 43_758.547).fract();
        hashed.abs() * 2.0 - 1.0
    };
    at(knot) + (at(knot + 1.0) - at(knot)) * eased
}
