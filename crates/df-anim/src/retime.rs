//! Nonlinear retiming: a monotonic [`TimeWarp`] from normalized playback time to normalized
//! clip time, built from animation beats (anticipation, strike, impact hold, follow-through,
//! settle), and [`RetimeSpec::lock_impact`], which lands any clip's impact frame exactly on a
//! required time while shaping its wind-up and recovery by the action's [`WeightClass`].
//!
//! Each beat is one cubic Hermite segment. Slopes are shared (C1) where two moving beats meet;
//! an impact hold is flat, so the strike snaps into it and the follow-through leaves it, the
//! deliberate velocity break of a hit-stop. Slopes stay within Fritsch-Carlson's bound, so the
//! warp never runs backwards.
use df_rig::StandardClip;

use crate::clip_io::clip_from_poses;
use crate::error::AnimError;

/// An expressive beat of an action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BeatKind {
    /// A deliberate, easing-in wind-up.
    Anticipation,
    /// The fast acceleration into the peak.
    StrikeSnap,
    /// A freeze at the impact frame (covers no clip time).
    ImpactHold,
    /// Weighted deceleration after the hit.
    FollowThrough,
    /// The smooth return to rest.
    Settle,
}

/// One beat: how much of the playback it spans and how much of the clip it plays (both
/// relative; [`TimeWarp::from_beats`] normalizes them).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Beat {
    pub kind: BeatKind,
    pub playback_share: f32,
    pub clip_share: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Segment {
    u0: f32,
    u1: f32,
    t0: f32,
    t1: f32,
    slope0: f32,
    slope1: f32,
}

/// A monotonic map from normalized playback time to normalized clip time (see the module).
#[derive(Debug, Clone, PartialEq)]
pub struct TimeWarp {
    segments: Vec<Segment>,
}

impl TimeWarp {
    /// The warp that plays the clip evenly.
    pub fn identity() -> Self {
        Self {
            segments: vec![Segment {
                u0: 0.0,
                u1: 1.0,
                t0: 0.0,
                t1: 1.0,
                slope0: 1.0,
                slope1: 1.0,
            }],
        }
    }

    /// The warp through `beats` in order. Beats spanning no playback are dropped; an error when
    /// the shares are not finite and non-negative or cover no playback.
    pub fn from_beats(beats: &[Beat]) -> Result<Self, AnimError> {
        let valid = |share: f32| share.is_finite() && share >= 0.0;
        if beats
            .iter()
            .any(|beat| !valid(beat.playback_share) || !valid(beat.clip_share))
        {
            return Err(AnimError::InvalidTimeWarp);
        }
        let beats: Vec<Beat> = beats
            .iter()
            .copied()
            .filter(|beat| beat.playback_share > 0.0)
            .collect();
        let playback: f32 = beats.iter().map(|beat| beat.playback_share).sum();
        let clip: f32 = beats.iter().map(|beat| beat.clip_share).sum();
        if playback <= 0.0 {
            return Err(AnimError::InvalidTimeWarp);
        }
        let clip = if clip > 0.0 { clip } else { 1.0 };
        let mut segments = Vec::with_capacity(beats.len());
        let (mut u, mut t) = (0.0_f32, 0.0_f32);
        for beat in &beats {
            let (u1, t1) = (
                u + beat.playback_share / playback,
                t + beat.clip_share / clip,
            );
            segments.push(Segment {
                u0: u,
                u1,
                t0: t,
                t1,
                slope0: 0.0,
                slope1: 0.0,
            });
            (u, t) = (u1, t1);
        }
        if let Some(last) = segments.last_mut() {
            last.u1 = 1.0;
            last.t1 = if clip > 0.0 { last.t1.min(1.0) } else { 0.0 };
        }
        assign_slopes(&mut segments, &beats);
        Ok(Self { segments })
    }

    /// The clip share played at playback share `u` (both 0 to 1).
    pub fn clip_share(&self, u: f32) -> f32 {
        let u = if u.is_finite() {
            u.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let segment = self
            .segments
            .iter()
            .rev()
            .find(|segment| u >= segment.u0)
            .unwrap_or(&self.segments[0]);
        let span = segment.u1 - segment.u0;
        if span <= 1e-9 {
            return segment.t0;
        }
        let s = ((u - segment.u0) / span).clamp(0.0, 1.0);
        let (s2, s3) = (s * s, s * s * s);
        let h00 = 2.0 * s3 - 3.0 * s2 + 1.0;
        let h10 = s3 - 2.0 * s2 + s;
        let h01 = -2.0 * s3 + 3.0 * s2;
        let h11 = s3 - s2;
        (h00 * segment.t0
            + h10 * span * segment.slope0
            + h01 * segment.t1
            + h11 * span * segment.slope1)
            .clamp(segment.t0.min(segment.t1), segment.t0.max(segment.t1))
    }
}

/// Each segment's end slopes: shared at a knot between two moving beats (harmonic mean of
/// their secants), flat on a hold, a snap into a hold, an ease from the start and to the end.
fn assign_slopes(segments: &mut [Segment], beats: &[Beat]) {
    let secant = |segment: &Segment| {
        let span = segment.u1 - segment.u0;
        if span > 1e-9 {
            (segment.t1 - segment.t0) / span
        } else {
            0.0
        }
    };
    let secants: Vec<f32> = segments.iter().map(secant).collect();
    let count = segments.len();
    for index in 0..count {
        let m = secants[index];
        let moving = m > 1e-9;
        let start = if !moving {
            0.0
        } else if index == 0 {
            match beats[index].kind {
                BeatKind::StrikeSnap => m,
                _ => 0.35 * m,
            }
        } else if secants[index - 1] <= 1e-9 {
            1.15 * m
        } else {
            harmonic(secants[index - 1], m)
        };
        let end = if !moving {
            0.0
        } else if index + 1 == count {
            match beats[index].kind {
                BeatKind::Settle | BeatKind::FollowThrough => 0.0,
                _ => m,
            }
        } else if secants[index + 1] <= 1e-9 {
            1.2 * m
        } else {
            harmonic(m, secants[index + 1])
        };
        let (start, end) = fritsch_carlson(m, start, end);
        segments[index].slope0 = start;
        segments[index].slope1 = end;
    }
}

fn harmonic(a: f32, b: f32) -> f32 {
    2.0 * a * b / (a + b)
}

/// Scales slopes `start` and `end` of a segment with secant `m` into the monotone region.
fn fritsch_carlson(m: f32, start: f32, end: f32) -> (f32, f32) {
    if m <= 1e-9 {
        return (0.0, 0.0);
    }
    let (alpha, beta) = (start / m, end / m);
    let length = (alpha * alpha + beta * beta).sqrt();
    if length > 3.0 {
        let scale = 3.0 / length;
        (start * scale, end * scale)
    } else {
        (start, end)
    }
}

/// How heavy an action is: heavier ones wind up longer, hold the hit longer and recover
/// slower.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WeightClass {
    Light,
    #[default]
    Medium,
    Heavy,
}

impl WeightClass {
    /// (anticipation's share of the run-up's playback, of its clip; the hit-stop in seconds;
    /// follow-through's share of the recovery's playback, of its clip).
    fn shape(self) -> (f32, f32, f32, f32, f32) {
        match self {
            Self::Light => (0.45, 0.30, 0.0, 0.55, 0.75),
            Self::Medium => (0.55, 0.32, 0.05, 0.50, 0.70),
            Self::Heavy => (0.6, 0.34, 0.09, 0.45, 0.65),
        }
    }
}

/// A clip's retime: its source and target durations and the warp between them.
#[derive(Debug, Clone, PartialEq)]
pub struct RetimeSpec {
    source_duration_s: f32,
    target_duration_s: f32,
    warp: TimeWarp,
}

impl RetimeSpec {
    /// Plays a `source_duration_s` clip over `target_duration_s` through `warp`.
    pub fn new(
        source_duration_s: f32,
        target_duration_s: f32,
        warp: TimeWarp,
    ) -> Result<Self, AnimError> {
        let valid = |seconds: f32| seconds.is_finite() && seconds > 0.0;
        if !valid(source_duration_s) || !valid(target_duration_s) {
            return Err(AnimError::InvalidRetime);
        }
        Ok(Self {
            source_duration_s,
            target_duration_s,
            warp,
        })
    }

    /// Retimes a clip whose impact (strike, loose, release) falls `source_impact_s` into its
    /// `source_duration_s` so it lasts `target_duration_s` and its impact lands exactly at
    /// `target_impact_s`, its wind-up, hit-stop and recovery shaped by `weight`.
    pub fn lock_impact(
        source_duration_s: f32,
        source_impact_s: f32,
        target_duration_s: f32,
        target_impact_s: f32,
        weight: WeightClass,
    ) -> Result<Self, AnimError> {
        let ordered = |impact: f32, duration: f32| {
            impact.is_finite() && duration.is_finite() && (0.0..=duration).contains(&impact)
        };
        if !ordered(source_impact_s, source_duration_s)
            || !ordered(target_impact_s, target_duration_s)
            || source_duration_s <= 0.0
            || target_duration_s <= 0.0
        {
            return Err(AnimError::InvalidRetime);
        }
        let (source_pre, target_pre) = (source_impact_s, target_impact_s);
        let (source_post, target_post) = (
            source_duration_s - source_impact_s,
            target_duration_s - target_impact_s,
        );
        if (target_pre <= 0.0 && source_pre > 0.0) || (target_post <= 0.0 && source_post > 0.0) {
            return Err(AnimError::InvalidRetime);
        }
        let (anticipation, anticipation_clip, hold_s, follow, follow_clip) = weight.shape();
        let hold_s = hold_s.min(0.4 * target_post);
        let recovery = target_post - hold_s;
        let beat = |kind, playback_share, clip_share| Beat {
            kind,
            playback_share,
            clip_share,
        };
        let beats = [
            beat(
                BeatKind::Anticipation,
                anticipation * target_pre,
                anticipation_clip * source_pre,
            ),
            beat(
                BeatKind::StrikeSnap,
                (1.0 - anticipation) * target_pre,
                (1.0 - anticipation_clip) * source_pre,
            ),
            beat(BeatKind::ImpactHold, hold_s, 0.0),
            beat(
                BeatKind::FollowThrough,
                follow * recovery,
                follow_clip * source_post,
            ),
            beat(
                BeatKind::Settle,
                (1.0 - follow) * recovery,
                (1.0 - follow_clip) * source_post,
            ),
        ];
        let mut warp = TimeWarp::from_beats(&beats)?;
        // Pin the impact knot exactly, whatever rounding the shares' sums carried.
        let impact_u = target_pre / target_duration_s;
        let impact_t = source_pre / source_duration_s;
        for segment in &mut warp.segments {
            if (segment.u0 - impact_u).abs() < 1e-4 {
                segment.u0 = impact_u;
                segment.t0 = impact_t;
            }
            if (segment.u1 - impact_u).abs() < 1e-4 {
                segment.u1 = impact_u;
                segment.t1 = impact_t;
            }
        }
        Self::new(source_duration_s, target_duration_s, warp)
    }

    pub fn source_duration_s(&self) -> f32 {
        self.source_duration_s
    }

    pub fn target_duration_s(&self) -> f32 {
        self.target_duration_s
    }

    pub fn warp(&self) -> &TimeWarp {
        &self.warp
    }

    /// The source clip time played `playback_s` into the retimed playback.
    pub fn source_time_s(&self, playback_s: f32) -> f32 {
        self.warp.clip_share(playback_s / self.target_duration_s) * self.source_duration_s
    }

    /// `clip` resampled through this retime every `frame_s` seconds.
    pub fn apply(&self, clip: &StandardClip, frame_s: f32) -> Result<StandardClip, AnimError> {
        let frame_s = if frame_s.is_finite() && frame_s > 1e-3 {
            frame_s
        } else {
            clip.frame_s()
        };
        let count = (self.target_duration_s / frame_s).round().max(1.0) as usize + 1;
        let poses: Vec<_> = (0..count)
            .map(|frame| {
                let playback_s = (frame as f32 * frame_s).min(self.target_duration_s);
                clip.sample(self.source_time_s(playback_s), false)
            })
            .collect();
        clip_from_poses(
            &format!("{}.retimed", clip.id()),
            frame_s,
            &poses,
            clip.planted_speed_hip_heights_per_s(),
        )
    }
}
