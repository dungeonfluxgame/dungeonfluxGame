//! Two-handed weapon grip solver, weapon-hand pull fallback, and guard-motion smoothing.

use df_rig::{Quat, SocketFrame, Vec3, WeaponMeta, solve_two_hand_chord};

use super::clearance::{GUARD_REACH_M, WielderBody, drawn_tip, settle_in_hand};

/// Slack (metres) beyond a weapon's grip spacing within which the clip's two palms hold it
/// two-handed; further apart, the clip is not gripping it with both hands.
pub const TWO_HAND_SLACK_M: f32 = 0.15;
/// Shaft directions about the right hand tried when neither the clip's grip nor the guard's is
/// one the off hand can take ([`two_hand_hold`]).
pub const GRIP_DIRECTIONS: usize = 256;
/// How far (metres) past [`GUARD_REACH_M`] a two-handed hold's tip may stand: the bisection's
/// own tolerance.
const REACH_SLACK_M: f32 = 0.005;
/// Steps from the weapon hand toward the guard point tried by [`weapon_hand_pull`].
pub const PULL_STEPS: usize = 8;
/// Halvings that refine a discrete pick (a [`GRIP_DIRECTIONS`] shaft direction, a
/// [`PULL_STEPS`] step) to the edge of what the off hand can take, so the hold moves smoothly
/// as the clip does instead of snapping from one pick to the next.
const PICK_HALVINGS: usize = 12;
/// How much further than the least pull that takes a grip [`weapon_hand_pull`] moves the weapon
/// hand (a share of the way to the guard point), so the arm IK's own small miss still leaves it
/// a grip the off hand can take.
const PULL_MARGIN: f32 = 0.25 / PULL_STEPS as f32;

/// Whether palms at `right` and `left` hold a weapon whose off-hand grip sits
/// `secondary_grip_m` (mesh metres, times `scale`) from its primary grip: they are no further
/// apart than that spacing plus [`TWO_HAND_SLACK_M`]. A clip swinging one hand free fails, and
/// the weapon then follows the right hand alone instead of a chord through the body.
#[must_use]
pub fn hands_share_grip(right: Vec3, left: Vec3, secondary_grip_m: f32, scale: f32) -> bool {
    (right - left).length() <= secondary_grip_m.abs() * scale + TWO_HAND_SLACK_M
}

/// The off-hand grip of a weapon drawn at `frame`: `secondary_grip_m` (mesh metres, times
/// `scale`) along its shaft (+Y) from its primary grip.
#[must_use]
pub fn offhand_grip(frame: SocketFrame, secondary_grip_m: f32, scale: f32) -> Vec3 {
    frame.origin + frame.rotation.rotate(Vec3::UP) * (secondary_grip_m * scale)
}

/// Whether `body` can hold `grip` and, while on guard, keeps `tip` within [`GUARD_REACH_M`].
fn takes_hold(body: &WielderBody, shaft: SocketFrame, grip: Vec3, tip: Vec3, scale: f32) -> bool {
    body.holds(grip)
        && body.on_guard_at.is_none_or(|centre| {
            let at = shaft.origin + shaft.rotation.rotate(tip) * scale - centre;
            at.x.hypot(at.z) <= GUARD_REACH_M + REACH_SLACK_M
        })
}

/// Refines a bracket `[refused, taken]` (in either direction) by `PICK_HALVINGS` bisection steps.
fn bisect_taken(mut refused: f32, mut taken: f32, takes: impl Fn(f32) -> bool) -> f32 {
    for _ in 0..PICK_HALVINGS {
        let middle = (refused + taken) * 0.5;
        if takes(middle) {
            taken = middle;
        } else {
            refused = middle;
        }
    }
    taken
}

/// How a weapon is held two-handed with palms at `right` and `left`: its frame as it is drawn
/// with `scale` and `girth` ([`settle_in_hand`]), its off-hand grip ([`offhand_grip`]) where
/// the off hand can take it ([`WielderBody::holds`]). The clip's own hold, along the chord
/// between the palms, when it holds it in both hands ([`hands_share_grip`]); otherwise the shaft
/// aimed from the right hand toward the guard point ([`WielderBody::guard`]), or else the one of
/// [`GRIP_DIRECTIONS`] shaft directions about the right hand whose grip is nearest it; on guard,
/// only a hold whose tip stays within [`GUARD_REACH_M`] of the wielder's square. A weapon whose
/// off hand only steadies it while the clip holds it (`meta.clamp_offhand_ik`, a crossbow) takes
/// only the clip's hold. `None` for a weapon with no off-hand grip, or none the off hand can take.
#[must_use]
pub fn two_hand_hold(
    right: SocketFrame,
    left: SocketFrame,
    meta: &WeaponMeta,
    scale: f32,
    girth: [f32; 2],
    body: &WielderBody,
) -> Option<SocketFrame> {
    let secondary = meta.secondary_grip_m?;
    // Settled, the shaft keeps the hands' edge: two holds settled to one shaft hold it alike,
    // whichever way each was swung there.
    let held_by = |shaft: SocketFrame| {
        let mut shaft = settle_in_hand(shaft, meta, scale, girth, body);
        if let Some(rotation) = hands_edge_rotation(shaft.rotation.rotate(Vec3::UP), right, left) {
            shaft.rotation = rotation;
        }
        (shaft, offhand_grip(shaft, secondary, scale))
    };
    // On guard its tip also stays within reach of the wielder's square ([`GUARD_REACH_M`]).
    let tip = drawn_tip(meta, girth);
    let takes = |(shaft, grip): (SocketFrame, Vec3)| takes_hold(body, shaft, grip, tip, scale);
    if hands_share_grip(right.origin, left.origin, secondary, scale) {
        let held = held_by(solve_two_hand_chord(right, left, secondary));
        if takes(held) || meta.clamp_offhand_ik {
            return Some(held.0);
        }
    } else if meta.clamp_offhand_ik {
        return None;
    }
    // The off-hand grip lies `secondary` along the shaft's +Y from the primary one.
    let aimed = |toward: Vec3| {
        held_by(SocketFrame {
            origin: right.origin,
            rotation: Quat::from_to(right.rotation.rotate(Vec3::UP), toward * secondary.signum())
                * right.rotation,
        })
    };
    let toward_guard = body.guard - right.origin;
    let guarded = aimed(toward_guard);
    if takes(guarded) {
        return Some(guarded.0);
    }
    // The grips the off hand reaches lie about the direction of its shoulder: the nearest to the
    // guard is on the way from the guard's direction toward the shoulder's, as little toward it
    // as takes.
    let toward = |from: Vec3, to: Vec3, share: f32| {
        from.lerp(to, share)
            .normalized()
            .or_else(|| to.normalized())
            .unwrap_or(Vec3::UP)
    };
    let (guard_way, shoulder_way) = (
        toward_guard.normalized().unwrap_or(Vec3::UP),
        (body.left_shoulder - right.origin)
            .normalized()
            .unwrap_or(Vec3::UP),
    );
    if takes(aimed(shoulder_way)) {
        let taken = bisect_taken(0.0, 1.0, |middle| {
            takes(aimed(toward(guard_way, shoulder_way, middle)))
        });
        return Some(aimed(toward(guard_way, shoulder_way, taken)).0);
    }
    // Spread evenly over the sphere (a Fibonacci lattice).
    let golden = std::f32::consts::PI * (3.0 - 5.0_f32.sqrt());
    let (searched, _) = (0..GRIP_DIRECTIONS)
        .map(|index| {
            let y = 1.0 - 2.0 * (index as f32 + 0.5) / GRIP_DIRECTIONS as f32;
            let around = golden * index as f32;
            let flat = (1.0 - y * y).max(0.0).sqrt();
            let toward = Vec3::new(flat * around.cos(), y, flat * around.sin());
            (toward, aimed(toward))
        })
        .filter(|&(_, held)| takes(held))
        .min_by(|(_, (_, a)), (_, (_, b))| {
            (*a - body.guard)
                .length()
                .total_cmp(&(*b - body.guard).length())
        })?;
    // Then on from that direction toward the guard's, as far as the off hand still takes it.
    let taken = bisect_taken(1.0, 0.0, |middle| {
        takes(aimed(toward(searched, guard_way, middle)))
    });
    Some(aimed(toward(searched, guard_way, taken)).0)
}

/// A weapon's rotation with its shaft (+Y) along `shaft` and its edge (+Z) the hands' edge
/// (`right`'s +Z, with `left`'s added as far as the two agree) square to it, much as
/// [`solve_two_hand_chord`] sets it; `None` for no shaft.
fn hands_edge_rotation(shaft: Vec3, right: SocketFrame, left: SocketFrame) -> Option<Quat> {
    let y = shaft.normalized()?;
    let square = |edge: Vec3| (edge - y * edge.dot(y)).normalized();
    let edge_r = right.rotation.rotate(Vec3::new(0.0, 0.0, 1.0));
    let edge_l = left.rotation.rotate(Vec3::new(0.0, 0.0, 1.0));
    // The off hand's edge counts as far as it agrees with the weapon hand's, so hands turned
    // opposite ways never flip the weapon over.
    let z = square(edge_r + edge_l * edge_r.dot(edge_l).max(0.0)).or_else(|| square(edge_r))?;
    Some(Quat::from_basis(y.cross(z).normalized()?, y, z))
}

/// Continuity between feasible guard choices, before the second palm is solved.
/// The dominant hand always stays on the live socket. Transport the previous
/// direction with the actor so a turn never leaves the prop trailing behind.
#[derive(Default)]
pub struct GuardMotion {
    last: Option<(Quat, Vec3, f64)>,
}

impl GuardMotion {
    pub fn smooth(
        &mut self,
        hold: SocketFrame,
        meta: &WeaponMeta,
        scale: f32,
        girth: [f32; 2],
        body: &WielderBody,
        now_ms: f64,
    ) -> SocketFrame {
        let mut result = hold;
        if let Some((rotation, forward, then)) = self.last
            && let Some(offset) = meta.secondary_grip_m
            && (0.0..180.).contains(&(now_ms - then))
        {
            let prior = Quat::from_to(forward, body.forward) * rotation;
            let dt = ((now_ms - then) * 0.001) as f32;
            let angle = prior.angle_to(hold.rotation).max(0.0001);
            let weight = (1. - (-13. * dt).exp()).min(1.35 * dt / angle);
            let candidate = settle_in_hand(
                SocketFrame {
                    origin: hold.origin,
                    rotation: prior.slerp(hold.rotation, weight),
                },
                meta,
                scale,
                girth,
                body,
            );
            let grip = offhand_grip(candidate, offset, scale);
            if takes_hold(body, candidate, grip, drawn_tip(meta, girth), scale) {
                result = candidate;
            }
        }
        self.last = Some((result.rotation, body.forward, now_ms));
        result
    }
}

/// Where the weapon hand moves so the off hand can take a two-handed weapon it cannot take
/// from where the clip holds it ([`two_hand_hold`] finds none): the first of
/// [`PULL_STEPS`] even steps from the right palm `right` toward the guard point
/// ([`WielderBody::guard`]) from which it finds one. `None` for a weapon with no off-hand
/// grip, one whose off hand only steadies it while the clip holds it (`meta.clamp_offhand_ik`),
/// or when no step finds a grip.
#[must_use]
pub fn weapon_hand_pull(
    right: SocketFrame,
    left: SocketFrame,
    meta: &WeaponMeta,
    scale: f32,
    girth: [f32; 2],
    body: &WielderBody,
) -> Option<Vec3> {
    if meta.secondary_grip_m.is_none() || meta.clamp_offhand_ik {
        return None;
    }
    let pulled = |share: f32| right.origin.lerp(body.guard, share);
    let takes = |share: f32| {
        two_hand_hold(
            SocketFrame {
                origin: pulled(share),
                ..right
            },
            left,
            meta,
            scale,
            girth,
            body,
        )
        .is_some()
    };
    let step = (1..=PULL_STEPS).find(|&step| takes(step as f32 / PULL_STEPS as f32))?;
    // Then back from that step toward the one before, to the least pull that still takes it.
    let taken = bisect_taken(
        (step - 1) as f32 / PULL_STEPS as f32,
        step as f32 / PULL_STEPS as f32,
        takes,
    );
    // The margin eases in from nothing, so a hold that starts needing a pull starts it gently.
    let margin = PULL_MARGIN * (taken / PULL_MARGIN).min(1.0);
    // Keep a real buffer inside the feasible region. The coarse step can sit
    // exactly at the threshold and a retargeted palm can miss it by millimetres.
    let inset = (taken + margin * 2.).min(1.);
    Some(pulled(if takes(inset) {
        inset
    } else {
        step as f32 / PULL_STEPS as f32
    }))
}
