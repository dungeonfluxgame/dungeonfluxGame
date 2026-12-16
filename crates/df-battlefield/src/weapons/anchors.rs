//! Live world-space VFX anchors, bowstring draw state, and blade-swing trail ring buffer.

use super::loadout::WeaponSlotKind;

/// Maximum samples kept in a combatant's live weapon-swing VFX trail ring buffer (~160 ms @ 60fps).
pub const MAX_TRAIL_SAMPLES: usize = 10;

/// Live world-space VFX anchors for a combatant's active primary weapon (metres).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WeaponAnchors {
    pub grip_world_pos: [f32; 3],
    pub blade_base_world_pos: [f32; 3],
    pub tip_world_pos: [f32; 3],
}

/// One live swinging blade's world-space hilt-to-tip positions for this frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BladeSwingSample {
    pub slot: WeaponSlotKind,
    pub blade_base_world_pos: [f32; 3],
    pub tip_world_pos: [f32; 3],
    pub at_ms: f64,
}

/// Live world-space bowstring endpoints for an active bow (`top -> nock -> bottom`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BowstringDraw {
    pub seq: u64,
    pub arrow_direction: [f32; 3],
    pub top: [f32; 3],
    pub nock: [f32; 3],
    pub bottom: [f32; 3],
    pub is_drawing: bool,
}

impl BowstringDraw {
    /// World origin of the same arrow mesh that will be drawn in flight.
    pub fn arrow_origin(&self) -> [f32; 3] {
        let tail = crate::projectiles::tail_offset(crate::vfx::Model::Arrow).unwrap_or_default();
        std::array::from_fn(|i| self.nock[i] - tail * self.arrow_direction[i])
    }
}

/// One timestamped blade edge sample for live swept swing ribbons.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WeaponTrailSample {
    pub blade_base: [f32; 3],
    pub tip: [f32; 3],
    pub at_ms: f64,
}

/// Fixed-capacity ring buffer of recent blade positions for one combatant (`MAX_TRAIL_SAMPLES`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct WeaponTrail {
    samples: Vec<WeaponTrailSample>,
}

impl WeaponTrail {
    /// Records one `(blade_base, tip)` sample at `at_ms`, evicting the oldest beyond
    /// [`MAX_TRAIL_SAMPLES`].
    pub fn push(&mut self, blade_base: [f32; 3], tip: [f32; 3], at_ms: f64) {
        if self.samples.len() >= MAX_TRAIL_SAMPLES {
            self.samples.remove(0);
        }
        self.samples.push(WeaponTrailSample {
            blade_base,
            tip,
            at_ms,
        });
    }

    /// Drops samples older than `max_age_ms` relative to `now_ms`.
    pub fn prune(&mut self, now_ms: f64, max_age_ms: f64) {
        self.samples
            .retain(|sample| now_ms - sample.at_ms <= max_age_ms && now_ms >= sample.at_ms);
    }

    /// Recorded samples, oldest first.
    #[must_use]
    pub fn samples(&self) -> &[WeaponTrailSample] {
        &self.samples
    }

    pub fn clear(&mut self) {
        self.samples.clear();
    }
}
