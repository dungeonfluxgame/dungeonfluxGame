//! Weapon world transforms, body-capsule clearance, guard reach, and wielder geometry.

use df_rig::{
    Mat4, Quat, SOCKET_COUNT, SocketFrame, Transform, Vec3, WeaponClass, WeaponMeta, WeaponSocket,
};

use crate::animator::BodyAnchors;
use crate::models::AnimState;

#[cfg(any(target_arch = "wasm32", test))]
use super::catalog::grip_class;

/// How far (metres) behind the chest an off-hand target may lie before reaching it would
/// twist the arm behind the back.
const OFFHAND_BEHIND_CHEST_M: f32 = 0.05;
/// How far in front of the upper chest, and below it, the off hand holds a two-handed weapon the
/// clip lets go of (`WielderBody::guard`), metres for a figure `CAPSULE_HEIGHT_M` tall.
const GUARD_FORWARD_M: f32 = 0.30;
const GUARD_BELOW_CHEST_M: f32 = 0.20;
/// The share of the straight left arm the off hand reaches to take a grip (the arm IK's own
/// reach is 0.992 of it).
const OFFHAND_REACH_SHARE: f32 = 0.97;
/// How far across the floor from where it stands a figure on guard holds a weapon's tip: well
/// inside its own 1.524 m square, so a long blade never stands in a neighbour's.
pub const GUARD_REACH_M: f32 = 0.72;
/// Halvings of the swing toward vertical in [`within_reach`].
const REACH_HALVINGS: usize = 16;

/// The height the body capsules below are measured on; a figure's are scaled by its own.
const CAPSULE_HEIGHT_M: f32 = 1.75;
/// How far above the head joint (the base of the skull) the head's centre sits, metres.
const HEAD_CENTRE_ABOVE_M: f32 = 0.09;
const HEAD_RADIUS_M: f32 = 0.12;
pub(crate) const TORSO_RADIUS_M: f32 = 0.14;
const PELVIS_RADIUS_M: f32 = 0.16;
/// Half a weapon's thickness: a weapon clears a capsule when its axis passes this much wider.
pub const WEAPON_HALF_THICKNESS_M: f32 = 0.025;
/// Passes of [`clear_of_body`]: each one turns the weapon off the parts it still touches.
const CLEARANCE_PASSES: usize = 4;

/// The world matrix of a weapon drawn at `frame`: `scale` along its length and `scale` times
/// `girth` ([`super::WeaponMeshEntry::girth`]) across it (its long axis is mesh `+Z` for a crossbow,
/// `+Y` otherwise).
#[must_use]
pub fn weapon_matrix(frame: SocketFrame, scale: f32, girth: [f32; 2], class: WeaponClass) -> Mat4 {
    let [across_x, across_other] = girth.map(|share| share * scale);
    let scale = if class == WeaponClass::Crossbow {
        Vec3::new(across_x, across_other, scale)
    } else {
        Vec3::new(across_x, scale, across_other)
    };
    Transform {
        translation: frame.origin,
        rotation: frame.rotation,
        scale,
    }
    .matrix()
}

/// `meta`'s tip as drawn with `girth` across it ([`weapon_matrix`]), in mesh metres along it.
#[must_use]
pub fn drawn_tip(meta: &WeaponMeta, girth: [f32; 2]) -> Vec3 {
    let [x, y, z] = meta.tip_offset_m;
    if meta.class == WeaponClass::Crossbow {
        Vec3::new(x * girth[0], y * girth[1], z)
    } else {
        Vec3::new(x * girth[0], y, z * girth[1])
    }
}

/// The catalogue describes the envelope of a head. Its furthest two
/// coordinates can belong to different vertices, leaving a contact in air.
/// Cache the nearest real point on the leading edge of each loaded mesh.
/// Keep the envelope for lengths, stow, hand sizing and body clearance.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn haft_edge(meta: &WeaponMeta, positions: &[[f32; 3]]) -> Option<[f32; 3]> {
    if grip_class(meta.class, true) != WeaponClass::TwoHandedHafted {
        return None;
    }
    let tip = Vec3::from_array(meta.tip_offset_m);
    let across = Vec3::new(tip.x, 0., tip.z);
    let direction = across.normalized()?;
    let score = |p: Vec3| (p - tip).dot(p - tip);
    positions
        .iter()
        .copied()
        .map(Vec3::from_array)
        .filter(|p| p.y >= tip.y * 0.55 && p.dot(direction) >= across.length() * 0.65)
        .min_by(|a, b| score(*a).total_cmp(&score(*b)))
        .map(Vec3::to_array)
}

/// What a weapon drawn on a wielder keeps clear of and holds to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WielderBody {
    /// Its head, torso and pelvis ([`body_capsules`]).
    pub capsules: [BodyCapsule; 3],
    /// Its upper chest and level unit forward.
    pub chest: Vec3,
    pub forward: Vec3,
    /// Where its off hand holds a two-handed weapon the clip lets go of: in front of the upper
    /// chest, `GUARD_FORWARD_M` out and `GUARD_BELOW_CHEST_M` down, scaled to its height.
    pub guard: Vec3,
    /// Its left shoulder, and how far from it the left palm reaches (a little short of the
    /// straight arm).
    pub left_shoulder: Vec3,
    pub left_reach_m: f32,
    /// The ground point it stands on while it stands on guard (not striking, shooting or
    /// throwing), when a weapon in hand keeps its tip within [`GUARD_REACH_M`] of it
    /// (level), out of the squares beside it; `None` while it strikes.
    pub on_guard_at: Option<Vec3>,
}

impl WielderBody {
    /// The body of a wielder `height_m` tall facing level unit `forward`, posed with `anchors`,
    /// its pelvis between the hip sockets and its left palm at the left hand socket of
    /// `sockets`, on guard at `on_guard_at`; `None` without those sockets.
    #[must_use]
    pub fn new(
        anchors: &BodyAnchors,
        sockets: &[Option<SocketFrame>; SOCKET_COUNT],
        height_m: f32,
        forward: Vec3,
        on_guard_at: Option<Vec3>,
    ) -> Option<Self> {
        let left = sockets[WeaponSocket::LeftHip.index()]?;
        let right = sockets[WeaponSocket::RightHip.index()]?;
        let palm = sockets[WeaponSocket::LeftHand.index()]?.origin;
        let scale = height_m / CAPSULE_HEIGHT_M;
        let [head, chest, shoulder, elbow] = [
            anchors.head,
            anchors.chest,
            anchors.left_shoulder,
            anchors.left_elbow,
        ]
        .map(Vec3::from_array);
        Some(Self {
            capsules: body_capsules(head, chest, (left.origin + right.origin) * 0.5, height_m),
            chest,
            forward,
            guard: chest + forward * (GUARD_FORWARD_M * scale)
                - Vec3::UP * (GUARD_BELOW_CHEST_M * scale),
            left_shoulder: shoulder,
            left_reach_m: ((elbow - shoulder).length() + (palm - elbow).length())
                * OFFHAND_REACH_SHARE,
            on_guard_at,
        })
    }

    /// Whether the off hand can take a grip at `target`: within its reach, and in front of
    /// the body ([`offhand_target_in_front`]).
    #[must_use]
    pub fn holds(&self, target: Vec3) -> bool {
        (target - self.left_shoulder).length() <= self.left_reach_m
            && offhand_target_in_front(target, self.chest, self.forward)
    }
}

/// Whether a figure in `state` stands on guard, its weapon held in close ([`WielderBody`]).
#[must_use]
pub fn stands_on_guard(state: AnimState) -> bool {
    matches!(
        state,
        AnimState::Idle
            | AnimState::Walk
            | AnimState::Run
            | AnimState::Cast
            | AnimState::Dodge
            | AnimState::Hurt
    )
}

/// `frame` of a weapon in hand swung about its grip toward the nearer of straight up or down,
/// the least it takes, so its tip (`tip`, as drawn: [`drawn_tip`]) stands within `most_m` of
/// `centre` across the floor (or as near as straight up or down brings it).
#[must_use]
pub fn within_reach(
    frame: SocketFrame,
    tip: Vec3,
    scale: f32,
    centre: Vec3,
    most_m: f32,
) -> SocketFrame {
    let reach = |frame: SocketFrame| {
        let at = frame.origin + frame.rotation.rotate(tip) * scale - centre;
        at.x.hypot(at.z)
    };
    if reach(frame) <= most_m {
        return frame;
    }
    let along = frame.rotation.rotate(tip).normalized().unwrap_or(Vec3::UP);
    let vertical = if along.y >= 0.0 { Vec3::UP } else { -Vec3::UP };
    let to_vertical = Quat::from_to(along, vertical);
    let turned = |share: f32| SocketFrame {
        origin: frame.origin,
        rotation: (Quat::IDENTITY.slerp(to_vertical, share) * frame.rotation).normalized(),
    };
    if reach(turned(1.0)) > most_m {
        return turned(1.0);
    }
    let (mut out, mut within) = (0.0, 1.0);
    for _ in 0..REACH_HALVINGS {
        let middle = (out + within) * 0.5;
        if reach(turned(middle)) > most_m {
            out = middle;
        } else {
            within = middle;
        }
    }
    turned(within)
}

/// `frame` of a weapon in hand as it is drawn on `body` (`scale` along it, `girth` across:
/// [`weapon_matrix`]): held within reach on guard ([`within_reach`]), then swung clear of the
/// body ([`clear_of_body`]).
#[must_use]
pub fn settle_in_hand(
    frame: SocketFrame,
    meta: &WeaponMeta,
    scale: f32,
    girth: [f32; 2],
    body: &WielderBody,
) -> SocketFrame {
    let frame = match body.on_guard_at {
        Some(centre) => within_reach(frame, drawn_tip(meta, girth), scale, centre, GUARD_REACH_M),
        None => frame,
    };
    clear_of_body(frame, meta, scale, &body.capsules)
}

/// Whether reaching the off hand to `target` keeps it in front of the body: no more than
/// `OFFHAND_BEHIND_CHEST_M` behind `chest` along the figure's `forward`.
#[must_use]
pub fn offhand_target_in_front(target: Vec3, chest: Vec3, forward: Vec3) -> bool {
    (target - chest).dot(forward) >= -OFFHAND_BEHIND_CHEST_M
}

/// `frame` swung about its grip, the least it takes, so the weapon from its grip out to
/// `reach_local` (mesh metres, times `scale`) passes no nearer than `radius` to `centre` (a
/// head or chest); unchanged when it already clears, or when its grip is inside the sphere.
#[must_use]
pub fn swing_clear(
    frame: SocketFrame,
    reach_local: Vec3,
    scale: f32,
    centre: Vec3,
    radius: f32,
) -> SocketFrame {
    let reach = frame.rotation.rotate(reach_local) * scale;
    let length = reach.length();
    let to_centre = centre - frame.origin;
    let distance = to_centre.length();
    let (Some(along), Some(toward)) = (reach.normalized(), to_centre.normalized()) else {
        return frame;
    };
    if distance <= radius || length < 1e-4 {
        return frame;
    }
    let cosine = along.dot(toward).clamp(-1.0, 1.0);
    // The weapon's nearest point to the centre: past its end, only its end can touch.
    let nearest = if cosine * distance >= length {
        (frame.origin + reach - centre).length()
    } else if cosine <= 0.0 {
        return frame;
    } else {
        distance * (1.0 - cosine * cosine).sqrt()
    };
    if nearest >= radius {
        return frame;
    }
    // The least angle off the centre that clears it: the tangent's, or, when the tangent point
    // lies past the weapon's end, the angle at which the end itself stands `radius` off (so the
    // swing grows from nothing as the end first touches, never a jump to the tangent).
    let tangent = (radius / distance).asin();
    let needed = if distance * tangent.cos() > length {
        ((length * length + distance * distance - radius * radius) / (2.0 * length * distance))
            .clamp(-1.0, 1.0)
            .acos()
    } else {
        tangent
    };
    let turn = needed - cosine.acos();
    let axis = toward
        .cross(along)
        .normalized()
        .or_else(|| toward.cross(Vec3::UP).normalized())
        .unwrap_or(Vec3::new(1.0, 0.0, 0.0));
    SocketFrame {
        origin: frame.origin,
        rotation: (Quat::from_axis_angle(axis, turn.max(0.0)) * frame.rotation).normalized(),
    }
}

/// A part of the body a weapon keeps clear of: the segment `from`-`to` (a sphere when they
/// meet) grown by `radius` metres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BodyCapsule {
    pub from: Vec3,
    pub to: Vec3,
    pub radius: f32,
}

/// The head, torso and pelvis capsules of a figure `height_m` tall whose head joint, upper
/// chest and pelvis stand at `head`, `chest` and `pelvis` (world metres, the figure upright).
#[must_use]
pub fn body_capsules(head: Vec3, chest: Vec3, pelvis: Vec3, height_m: f32) -> [BodyCapsule; 3] {
    let scale = height_m / CAPSULE_HEIGHT_M;
    let head = head + Vec3::UP * (HEAD_CENTRE_ABOVE_M * scale);
    [
        BodyCapsule {
            from: head,
            to: head,
            radius: HEAD_RADIUS_M * scale,
        },
        BodyCapsule {
            from: pelvis,
            to: chest,
            radius: TORSO_RADIUS_M * scale,
        },
        BodyCapsule {
            from: pelvis,
            to: pelvis,
            radius: PELVIS_RADIUS_M * scale,
        },
    ]
}

/// The weapon's two ends from its grip, in mesh metres: its tip (or a bow's upper nock) and
/// its butt (a bow's lower nock), along its long axis.
#[must_use]
pub fn weapon_ends(meta: &WeaponMeta) -> [Vec3; 2] {
    if let (WeaponClass::Bow, Some(top), Some(bottom)) =
        (meta.class, meta.bowstring_top_m, meta.bowstring_bottom_m)
    {
        return [Vec3::from_array(top), Vec3::from_array(bottom)];
    }
    let tip = Vec3::from_array(meta.tip_offset_m);
    let butt = if meta.class == WeaponClass::Crossbow {
        Vec3::new(0.0, 0.0, meta.tip_offset_m[2] - meta.length_m)
    } else {
        Vec3::new(0.0, meta.tip_offset_m[1] - meta.length_m, 0.0)
    };
    [tip, butt]
}

/// The nearest points of segments `a0`-`a1` and `b0`-`b1`.
fn nearest_points(a0: Vec3, a1: Vec3, b0: Vec3, b1: Vec3) -> (Vec3, Vec3) {
    let (u, v, w) = (a1 - a0, b1 - b0, a0 - b0);
    let (a, b, c, d, e) = (u.dot(u), u.dot(v), v.dot(v), u.dot(w), v.dot(w));
    let denominator = a * c - b * b;
    let mut s = if denominator > 1e-9 {
        ((b * e - c * d) / denominator).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let t = if c > 1e-9 {
        ((b * s + e) / c).clamp(0.0, 1.0)
    } else {
        0.0
    };
    if a > 1e-9 {
        s = ((b * t - d) / a).clamp(0.0, 1.0);
    }
    (a0 + u * s, b0 + v * t)
}

/// How far (metres) the weapon drawn at `frame`, `scale` times its mesh, passes outside
/// `capsule`: the least distance from its axis (grip to either end) to the capsule's segment,
/// less the capsule's radius and [`WEAPON_HALF_THICKNESS_M`]; negative when they intersect.
#[must_use]
pub fn weapon_body_gap(
    frame: SocketFrame,
    meta: &WeaponMeta,
    scale: f32,
    capsule: &BodyCapsule,
) -> f32 {
    weapon_ends(meta)
        .into_iter()
        .map(|end| {
            let end = frame.origin + frame.rotation.rotate(end) * scale;
            let (on_weapon, on_body) = nearest_points(frame.origin, end, capsule.from, capsule.to);
            (on_weapon - on_body).length()
        })
        .fold(f32::MAX, f32::min)
        - capsule.radius
        - WEAPON_HALF_THICKNESS_M
}

/// `frame` swung about its grip, the least it takes, until the weapon (both ends) clears every
/// one of `capsules` ([`swing_clear`]); a grip inside a capsule (a hand on the hip) leaves that
/// capsule to the clip.
#[must_use]
pub fn clear_of_body(
    mut frame: SocketFrame,
    meta: &WeaponMeta,
    scale: f32,
    capsules: &[BodyCapsule],
) -> SocketFrame {
    for _ in 0..CLEARANCE_PASSES {
        for end in weapon_ends(meta) {
            for capsule in capsules {
                let far = frame.origin + frame.rotation.rotate(end) * scale;
                let (_, centre) = nearest_points(frame.origin, far, capsule.from, capsule.to);
                frame = swing_clear(
                    frame,
                    end,
                    scale,
                    centre,
                    capsule.radius + WEAPON_HALF_THICKNESS_M,
                );
            }
        }
    }
    frame
}
