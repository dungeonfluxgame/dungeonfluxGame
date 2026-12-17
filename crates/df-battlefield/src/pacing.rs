//! Frame pacing for the battlefield page: a frame-rate lock (24 or 30 frames a second, or none)
//! applied to animation-frame ticks. A tick renders only when its timestamp reaches the next
//! deadline; each deadline is the previous one plus exactly the lock's interval, so the cadence
//! stays even, and the deadline is set again from the tick when the page falls more than one
//! interval behind (a paced skip). Plain logic on timestamps, so it builds and is tested natively.

/// How early a tick may come and still count as reaching its deadline, in milliseconds: animation
/// frame timestamps jitter by a fraction of a vsync, and half a 120 Hz vsync is about 4 ms.
pub const EARLY_TOLERANCE_MS: f64 = 4.0;

/// The frame-rate lock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FrameLock {
    /// 24 frames a second. On a 60 Hz display it cannot be even: frames alternate two and three
    /// vsyncs (3:2 cadence).
    Fps24,
    /// 30 frames a second: every second vsync on a 60 Hz display.
    #[default]
    Fps30,
    /// 60 frames a second: every vsync on a 60 Hz display, or every second vsync on a 120 Hz display.
    Fps60,
    /// Every animation frame (limiter off).
    Unlocked,
}

impl FrameLock {
    pub const ALL: [Self; 4] = [Self::Fps24, Self::Fps30, Self::Fps60, Self::Unlocked];

    /// The lock's key in the page address (`?fps=`) and the panel's control.
    pub fn key(self) -> &'static str {
        match self {
            Self::Fps24 => "24",
            Self::Fps30 => "30",
            Self::Fps60 => "60",
            Self::Unlocked => "0",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key.trim().to_ascii_lowercase().as_str() {
            "24" => Some(Self::Fps24),
            "30" => Some(Self::Fps30),
            "60" => Some(Self::Fps60),
            "0" | "off" | "unlocked" => Some(Self::Unlocked),
            _ => None,
        }
    }

    /// The text of the lock in the panel's control.
    pub fn label(self) -> &'static str {
        match self {
            Self::Fps24 => "24 fps lock",
            Self::Fps30 => "30 fps lock",
            Self::Fps60 => "60 fps lock",
            Self::Unlocked => "off (unlocked)",
        }
    }

    /// Milliseconds between rendered frames, or none when unlocked.
    pub fn interval_ms(self) -> Option<f64> {
        match self {
            Self::Fps24 => Some(1000.0 / 24.0),
            Self::Fps30 => Some(1000.0 / 30.0),
            Self::Fps60 => Some(1000.0 / 60.0),
            Self::Unlocked => None,
        }
    }
}

/// A tick that renders.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Due {
    /// How long after its deadline the tick came, in milliseconds (zero when unlocked or early).
    pub late_ms: f64,
    /// Whether the tick came more than half an interval late: a missed deadline.
    pub missed: bool,
    /// Whether the deadline was set again from this tick (a paced skip).
    pub resynced: bool,
}

/// The lock and the next deadline.
#[derive(Debug, Clone, PartialEq)]
pub struct Pacer {
    lock: FrameLock,
    deadline_ms: Option<f64>,
    skips: u32,
}

impl Pacer {
    pub fn new(lock: FrameLock) -> Self {
        Self {
            lock,
            deadline_ms: None,
            skips: 0,
        }
    }

    pub fn lock(&self) -> FrameLock {
        self.lock
    }

    /// Switches the lock; the next tick renders and starts the new cadence.
    pub fn set_lock(&mut self, lock: FrameLock) {
        self.lock = lock;
        self.deadline_ms = None;
    }

    /// Paced skips since the page started.
    pub fn skips(&self) -> u32 {
        self.skips
    }

    /// Whether the tick at `now_ms` renders, and how it met its deadline.
    pub fn due(&mut self, now_ms: f64) -> Option<Due> {
        let Some(interval) = self.lock.interval_ms() else {
            return Some(Due {
                late_ms: 0.0,
                missed: false,
                resynced: false,
            });
        };
        let deadline = *self.deadline_ms.get_or_insert(now_ms);
        if now_ms < deadline - EARLY_TOLERANCE_MS {
            return None;
        }
        let late_ms = (now_ms - deadline).max(0.0);
        let resynced = late_ms > interval;
        self.deadline_ms = Some(if resynced {
            self.skips += 1;
            now_ms + interval
        } else {
            deadline + interval
        });
        Some(Due {
            late_ms,
            missed: late_ms > interval * 0.5,
            resynced,
        })
    }
}
