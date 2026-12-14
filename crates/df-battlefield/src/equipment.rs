//! Socket changes use the same clock as the actor. Keep feet, turns, targeting
//! and hits on their existing tracks. Only overlay the arm making the handoff.
#[cfg(test)]
#[path = "equipment_tests.rs"]
mod tests;

use crate::weapons::{WeaponPlacement, WeaponUseMode, srd_weapon_spec};
use df_anim::{MotionFit, MotionMove, WeaponMove};
use df_rig::{
    Quat, SocketFrame, StandardBone, StandardClip, StandardPose, WeaponClass, WeaponSocket,
};
use std::sync::Arc;

#[derive(Debug, Clone, Default)]
pub(crate) struct Changes {
    goal: Option<Vec<WeaponPlacement>>,
    tracks: Vec<Track>,
    last_ms: Option<f64>,
}

#[derive(Debug, Clone)]
struct Track {
    active: WeaponPlacement,
    stored: WeaponPlacement,
    clip: Arc<StandardClip>,
    contact: f32,
    start: f64,
    duration: f64,
    equip: bool,
    mirror: bool,
}

fn carried(item: &WeaponPlacement) -> bool {
    matches!(
        item.mode,
        WeaponUseMode::Stowed | WeaponUseMode::StowedCrossedBack
    )
}

fn same(a: &WeaponPlacement, b: &WeaponPlacement) -> bool {
    a.slot == b.slot && a.weapon_id == b.weapon_id
}

fn left(socket: WeaponSocket) -> bool {
    matches!(socket, WeaponSocket::LeftHand | WeaponSocket::LeftForearm)
}

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    t * t * (3. - 2. * t)
}

impl Track {
    fn new(old: &WeaponPlacement, new: &WeaponPlacement, now: f64) -> Option<Self> {
        let equip = carried(old);
        if equip == carried(new) {
            return None;
        }
        let (stored, active) = if equip { (old, new) } else { (new, old) };
        // Follow the inventory item's actual sling, even when a versatile
        // grip uses a different class for its two-handed combat performance.
        let class = srd_weapon_spec(&active.weapon_id)?.class;
        let back = matches!(
            stored.socket,
            WeaponSocket::BackCenter | WeaponSocket::BackDiagonal
        );
        let variation = u64::from(back && class == WeaponClass::Thrown);
        let movement = if equip {
            WeaponMove::Equip
        } else {
            WeaponMove::Stow
        };
        let take = crate::performance::library()
            .ok()??
            .answer(
                Some(class),
                MotionMove::Weapon(movement),
                MotionFit::WholeBody,
                variation,
            )
            .ok()?;
        let contact = take.record.release_s? / take.clip.duration_s();
        Some(Self {
            stored: stored.clone(),
            active: active.clone(),
            clip: take.clip.clone(),
            contact,
            start: now,
            duration: f64::from(take.clip.duration_s()) * 800.,
            equip,
            mirror: left(active.socket) != left(class.default_active_socket()),
        })
    }

    fn phase(&self, now: f64) -> f32 {
        ((now - self.start) / self.duration).clamp(0., 1.) as f32
    }

    fn apply(
        &self,
        item: &mut WeaponPlacement,
        now: f64,
        pose: &mut StandardPose,
    ) -> Option<Transfer> {
        let t = self.phase(now);
        let hand = if self.equip {
            t - self.contact
        } else {
            self.contact - t
        };
        let source = if hand >= 0. {
            &self.active
        } else {
            &self.stored
        };
        item.socket = source.socket;
        item.mode = source.mode;
        item.is_primary_active = source.is_primary_active;
        if t <= 0. || t >= 1. {
            return None;
        }
        use StandardBone::*;
        let right = [RightUpperArm, RightLowerArm, RightHand];
        let left_arm = [LeftUpperArm, LeftLowerArm, LeftHand];
        let dst = if left(self.active.socket) {
            left_arm
        } else {
            right
        };
        let src = if !self.mirror {
            dst
        } else if dst == right {
            left_arm
        } else {
            right
        };
        let sample = self.clip.sample(t * self.clip.duration_s(), false);
        let weight = smooth(t / 0.29) * smooth((1. - t) / 0.29);
        for (a, b) in dst.into_iter().zip(src) {
            let mut q = sample.rotation(b);
            if self.mirror {
                q = Quat::from_array([q.x, -q.y, -q.z, q.w]);
            }
            pose.set_rotation(a, pose.rotation(a).slerp(q, weight));
        }
        // Release the supporting palm before reaching behind the shoulder.
        if (0.0..0.33).contains(&hand) && item.mode == WeaponUseMode::TwoHanded {
            item.mode = WeaponUseMode::OneHanded;
        }
        (0.0..0.27).contains(&hand).then_some(Transfer {
            socket: self.stored.socket,
            mode: self.stored.mode,
            share: smooth(hand / 0.27),
        })
    }
}

/// While clearing the sling, use two live sockets on the same posed body.
/// This also keeps the path attached when walking or turning mid-transfer.
#[derive(Clone, Copy)]
pub(crate) struct Transfer {
    pub socket: WeaponSocket,
    pub mode: WeaponUseMode,
    share: f32,
}

impl Transfer {
    pub fn frame(&self, stored: SocketFrame, held: SocketFrame) -> SocketFrame {
        SocketFrame {
            origin: stored.origin.lerp(held.origin, self.share),
            rotation: stored.rotation.slerp(held.rotation, self.share),
        }
    }
}

impl Changes {
    pub fn update(
        &mut self,
        items: &mut [WeaponPlacement],
        now: f64,
        free: bool,
        pose: &mut StandardPose,
    ) -> [Option<Transfer>; 2] {
        let mut transfers = [None; 2];
        let reset = self.last_ms.replace(now).is_some_and(|last| now < last);
        if !free || reset {
            self.tracks.clear();
        }
        if self.goal.as_deref() != Some(items) {
            let old = self.goal.get_or_insert_with(Vec::new);
            // A second cue can reverse a swap before the first one completes.
            // Start with what was actually in the hand at that point.
            for track in &self.tracks {
                if let Some(item) = old.iter_mut().find(|item| same(item, &track.active)) {
                    let in_hand = (track.phase(now) >= track.contact) == track.equip;
                    item.clone_from(if in_hand {
                        &track.active
                    } else {
                        &track.stored
                    });
                }
            }
            self.tracks.clear();
            if free && !reset {
                for new in items.iter() {
                    if let Some(prev) = old.iter().find(|prev| same(prev, new))
                        && let Some(track) = Track::new(prev, new, now)
                    {
                        self.tracks.push(track);
                    }
                }
                // Both arms can put items away together. The next grip
                // waits until the previous ones have released.
                let delay = self
                    .tracks
                    .iter()
                    .filter(|t| !t.equip)
                    .map(|t| t.duration * 0.80)
                    .fold(0., f64::max);
                for track in &mut self.tracks {
                    if track.equip {
                        track.start += delay;
                    }
                }
            }
            old.clear();
            old.extend_from_slice(items);
        }
        self.tracks
            .retain(|track| now < track.start + track.duration);
        for track in &self.tracks {
            if let Some(item) = items.iter_mut().find(|item| same(item, &track.active))
                && let Some(transfer) = track.apply(item, now, pose)
            {
                transfers[usize::from(left(item.socket))] = Some(transfer);
            }
        }
        transfers
    }
}

pub(crate) fn transfer_for(
    transfers: &[Option<Transfer>; 2],
    item: &WeaponPlacement,
) -> Option<Transfer> {
    if carried(item) {
        return None;
    }
    transfers[usize::from(left(item.socket))]
}
