//! Melee weapon-crossing targets, unarmed punch reach, and impact contact envelopes.

use df_rig::{ArmSide, Vec3};

use crate::motion::Aim;
use crate::weapons::WeaponAnchors;
use crate::wire::{CueKind, FeedLine};

use super::math::{ease, ease_window};

/// A parry for two long weapons. Both rigs solve to the same crossing,
/// off the centreline so the follow-through cannot sweep through a torso.
/// The contact is on the metal below the tip, leaving both points visible.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Crossing {
    pub point: Vec3,
    pub share: f32,
}

impl Crossing {
    pub fn applies(line: &FeedLine) -> bool {
        let Some(target) = Aim::action_target(line) else {
            return false;
        };
        line.cue
            .as_ref()
            .is_some_and(|cue| cue.kind == CueKind::Melee)
            && line
                .shots
                .iter()
                .any(|s| s.target == target && s.hit == Some(false))
            && line.motions.iter().any(|m| {
                !m.stop
                    && Some(&m.actor) == line.actor.as_ref()
                    && m.weapon_class.as_deref() == Some("polearm")
            })
            && line.motions.iter().any(|m| {
                !m.stop
                    && m.actor == target
                    && m.motion.as_deref() == Some("parry")
                    && m.weapon_class.as_deref() == Some("polearm")
            })
    }

    pub const EDGE_SHARE: f32 = 0.67;

    /// Use the rendered edges after elbow and grip correction. Reject a
    /// missing, stowed or late prop instead of flashing in empty space.
    pub fn contact(self, a: WeaponAnchors, b: WeaponAnchors) -> Option<[f32; 3]> {
        let edge = |w: WeaponAnchors| {
            Vec3::from_array(w.grip_world_pos)
                .lerp(Vec3::from_array(w.tip_world_pos), Self::EDGE_SHARE)
        };
        let (a, b) = (edge(a), edge(b));
        let mid = a.lerp(b, 0.5);
        ((a - b).length() < 0.16 && (mid - self.point).length() < 0.24).then(|| mid.to_array())
    }

    pub fn between(
        attacker: (Vec3, f32),
        defender: (Vec3, f32),
        offset_s: f32,
    ) -> Option<[Self; 2]> {
        let (a, ah) = attacker;
        let (b, bh) = defender;
        let u = ease_window(offset_s, -0.33, 0.315, 0.56, 0.46);
        if u <= 0. {
            return None;
        }
        let gap = Vec3::new(b.x - a.x, 0., b.z - a.z);
        let dir = gap.normalized()?;
        let side = Vec3::new(dir.z, 0., -dir.x);
        let span = ah.min(bh);
        let forward = (gap.length() * bh / (ah + bh)).min(bh * 0.65);
        // Cross high with the haft in front of each chest. Once the steel
        // meets, the attacking edge rebounds and the guard presses outward.
        let sweep = ease((offset_s + 0.18) / 0.32);
        // The authored solo clips pass through the other fighter's
        // waist after the bind. Keep the two edges on their own sides
        // until both performers have started returning to guard.
        let away = ease((offset_s - 0.055) / 0.28);
        let mut point = b - dir * forward - side * (span * (0.26 + 0.08 * sweep));
        point.y = (a.y + ah * 0.74).min(b.y + bh * 0.74) + span * (0.46 - 0.14 * sweep);
        let split = span * away;
        Some([
            Self {
                point: point + (Vec3::UP * 0.048 - dir * 0.235 + side * 0.60) * split,
                share: u,
            },
            Self {
                point: point + (dir * 0.26 + Vec3::UP * 0.15 - side * 0.07) * split,
                share: u,
            },
        ])
    }
}

/// A single smooth apex on the impact frame. No held plateau, even
/// when the film slows down for a critical roll.
pub(crate) fn contact_share(seconds: f32) -> f32 {
    let duration = if seconds < 0. { 0.285 } else { 0.31 };
    1. - ease(seconds.abs() / duration)
}

/// The hand used by each unarmed take, fitted to the near side of the
/// defender's torso. Keep the approach and return on the same impact clock
/// even when the imported clip ends during the first recoil.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Punch {
    pub at_ms: f64,
    pub side: ArmSide,
    radius: f32,
}

impl Punch {
    pub fn new(motion: &str, at_ms: f64, target_height: f32) -> Option<Self> {
        let side = match motion {
            "jab" | "hook" | "unarmed_strike" => ArmSide::Left,
            "uppercut" | "cross" => ArmSide::Right,
            _ => return None,
        };
        Some(Self {
            at_ms,
            side,
            radius: 0.115 * target_height,
        })
    }

    pub fn distance(self, gap: Vec3, height: f32) -> Vec3 {
        let stand_off = self.radius + height * 0.315;
        let reach = gap.length();
        gap * ((reach - stand_off).clamp(0., height * 1.4) / reach.max(0.01))
    }

    pub fn goal(self, chest: Vec3, target: Vec3, height: f32) -> Vec3 {
        let mut line = target - chest;
        line.y = 0.;
        let outward = line.normalized().unwrap_or_default();
        // Tall foes take a body blow. Do not pull the shorter actor's
        // shoulder up toward a chest that is above their head.
        let mut goal = target - outward * self.radius;
        goal.y = goal
            .y
            .clamp(chest.y - height * 0.16, chest.y + height * 0.078);
        goal
    }
}
