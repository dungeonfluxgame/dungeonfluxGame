//! How fast a walking figure can go over the ground ahead, and how it gets there: a grade costs
//! the legs work against gravity on top of what level walking costs, so a figure climbing
//! stairs or a ramp slows to the speed its legs can keep up (and brakes a little going down);
//! the body's inertia lets speed change only as fast as its legs can push or brake. The slower
//! pace is shared between a slower cadence and a shorter stride, which foot placement warps
//! (see [`crate::FootPlacementFrame::stride_scale`]). The feet carry the body: where its
//! footholds fall behind the stride (a stair is taken one tread a step), the pacer slows by
//! the lag (see [`crate::FootPlacementReport::foothold_lag_m`]).
use df_rig::Vec3;

use crate::terrain::TerrainSurface;

/// How far ahead and behind a point the ground's grade is read for pacing, as a share of
/// standing hip height (about a stride), and over how many points each way.
pub(crate) const GRADE_REACH_SHARE: f32 = 0.5;
const GRADE_SAMPLES: usize = 4;

/// The pacer's tuning.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GaitPacerConfig {
    /// What level walking costs the legs, as a share of the power that would lift the body
    /// straight up at the walking speed (the mechanical cost of transport). A climb of grade
    /// `g` adds `g` of that power, so the sustainable speed share is `1 / (1 + g / cost)`.
    pub level_cost_of_transport: f32,
    /// How much a descent costs (braking with the muscles lengthening), as a share of what the
    /// same climb would.
    pub descent_cost_share: f32,
    /// How fast the body can speed up and slow down, in metres a second squared.
    pub acceleration_m_s2: f32,
    pub deceleration_m_s2: f32,
    /// How much of a slowdown goes to cadence; the rest shortens the stride (`speed share =
    /// cadence share x stride share`, cadence share = speed share ^ this).
    pub cadence_share_of_slowdown: f32,
    /// How fast the body closes on its footholds: speed changes by the foothold lag past the
    /// slack times this (1/s). The slack (metres) is the drift a gait's own stance has against
    /// a steady speed, which needs no correction.
    pub foothold_follow_per_s: f32,
    pub foothold_slack_m: f32,
    /// The least share of the grade's sustainable pace footholds may slow the body to.
    pub least_foothold_pace_share: f32,
}

impl Default for GaitPacerConfig {
    fn default() -> Self {
        Self {
            level_cost_of_transport: 0.35,
            descent_cost_share: 0.5,
            acceleration_m_s2: 1.2,
            deceleration_m_s2: 4.0,
            cadence_share_of_slowdown: 0.4,
            foothold_follow_per_s: 3.0,
            foothold_slack_m: 0.06,
            least_foothold_pace_share: 0.3,
        }
    }
}

/// One step of the pacer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GaitPace {
    /// The figure's speed over the ground, in metres a second.
    pub speed_m_s: f32,
    /// How fast the gait clip plays, as a share of its authored rate.
    pub playback_rate: f32,
    /// How long its strides are, as a share of the clip's.
    pub stride_scale: f32,
}

/// A walking figure's pace (see the module).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GaitPacer {
    config: GaitPacerConfig,
    level_speed_m_s: f32,
    speed_m_s: f32,
}

impl GaitPacer {
    /// A pacer for a gait that covers `level_speed_m_s` on level ground, already at that speed.
    pub fn new(level_speed_m_s: f32, config: GaitPacerConfig) -> Self {
        let level_speed_m_s = if level_speed_m_s.is_finite() {
            level_speed_m_s.max(0.0)
        } else {
            0.0
        };
        Self {
            config,
            level_speed_m_s,
            speed_m_s: level_speed_m_s,
        }
    }

    /// The share of level speed the legs can keep up on `grade` (a tangent, uphill positive).
    pub fn sustainable_share(&self, grade: f32) -> f32 {
        let cost = self.config.level_cost_of_transport.max(0.01);
        let extra = if grade >= 0.0 {
            grade
        } else {
            -grade * self.config.descent_cost_share
        };
        if extra.is_finite() {
            1.0 / (1.0 + extra / cost)
        } else {
            1.0
        }
    }

    /// The grade to pace for, for a figure with standing hip height `hip_height_m` at `at`
    /// heading `front`: the steepest of the ground's grade (over about a stride, see
    /// [`ground_grade`]) here and as far ahead as the figure needs to brake to that grade's
    /// pace, so it slows before a climb rather than on it.
    pub fn grade_ahead(
        &self,
        terrain: &dyn TerrainSurface,
        at: Vec3,
        front: Vec3,
        hip_height_m: f32,
    ) -> f32 {
        let reach_m = GRADE_REACH_SHARE * hip_height_m;
        let braking_m =
            self.speed_m_s * self.speed_m_s / (2.0 * self.config.deceleration_m_s2.max(0.1));
        let looks = (braking_m / reach_m.max(0.05)).ceil().clamp(0.0, 8.0) as usize;
        (0..=looks)
            .map(|look| {
                let ahead = (look as f32 * reach_m).min(braking_m);
                ground_grade(terrain, at + front * ahead, front, reach_m)
            })
            .fold(0.0_f32, |steepest, grade| {
                if grade.abs() > steepest.abs() {
                    grade
                } else {
                    steepest
                }
            })
    }

    /// Moves `dt_s` on: toward the sustainable speed on `grade`, less what closing a
    /// `foothold_lag_m` on the feet needs (the last frame's
    /// [`crate::FootPlacementReport::foothold_lag_m`]), as fast as the body's inertia allows,
    /// with the clip's playback rate and stride scale for that speed.
    pub fn advance(&mut self, grade: f32, foothold_lag_m: f32, dt_s: f32) -> GaitPace {
        let dt_s = if dt_s.is_finite() { dt_s.max(0.0) } else { 0.0 };
        // Past the slack, footholds behind the stride slow the body and footholds ahead of it
        // let it go on, between the least share of the grade's pace and level speed.
        let slack_m = self.config.foothold_slack_m.max(0.0);
        let lag_m = if foothold_lag_m.is_finite() {
            foothold_lag_m.signum() * (foothold_lag_m.abs() - slack_m).max(0.0)
        } else {
            0.0
        };
        let sustainable = self.level_speed_m_s * self.sustainable_share(grade);
        let goal = (sustainable + lag_m * self.config.foothold_follow_per_s).clamp(
            sustainable * self.config.least_foothold_pace_share.clamp(0.0, 1.0),
            self.level_speed_m_s,
        );
        let change = goal - self.speed_m_s;
        self.speed_m_s += change.clamp(
            -self.config.deceleration_m_s2 * dt_s,
            self.config.acceleration_m_s2 * dt_s,
        );
        let share = if self.level_speed_m_s > 0.0 {
            (self.speed_m_s / self.level_speed_m_s).clamp(0.05, 1.0)
        } else {
            1.0
        };
        let playback_rate = share.powf(self.config.cadence_share_of_slowdown.clamp(0.0, 1.0));
        GaitPace {
            speed_m_s: self.speed_m_s,
            playback_rate,
            stride_scale: share / playback_rate,
        }
    }
}

/// The ground's grade along `front` around `at`: its mean rise over its run from `reach_m`
/// behind to `reach_m` ahead (a stair's pitch, a ramp's slope), as a tangent.
pub fn ground_grade(terrain: &dyn TerrainSurface, at: Vec3, front: Vec3, reach_m: f32) -> f32 {
    let height = |offset: f32| {
        let point = at + front * offset;
        terrain.sample(point.x, point.z).height_y_m
    };
    let mean = |sign: f32| {
        (1..=GRADE_SAMPLES)
            .map(|sample| height(sign * reach_m * sample as f32 / GRADE_SAMPLES as f32))
            .sum::<f32>()
            / GRADE_SAMPLES as f32
    };
    // Each side's mean lies (n + 1) / 2n of the reach from the middle.
    let spread_m = reach_m * (GRADE_SAMPLES + 1) as f32 / GRADE_SAMPLES as f32;
    (mean(1.0) - mean(-1.0)) / spread_m.max(1e-3)
}
