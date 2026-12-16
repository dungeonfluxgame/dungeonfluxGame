use df_rig::{
    ArmSide, HandMeasure, Mat4, OffHandHold, OffHandOutcome, Rig, RigProfile, ShieldStrap,
    SocketFrame, Transform, Vec3, WeaponClass, WeaponHold, WeaponMeta, WeaponSocket,
};

use super::{FigureHands, forearm_bone, hand_bone, other};
use crate::weapons::WeaponSlotKind;

/// A motion's time step that makes a hold take its aim and its off hand at once: the first
/// frame of a figure's holds.
const HOLD_AT_ONCE_S: f32 = 1.0;
/// Allow the post-action blend to settle before filtering an idle.
const REST_BLEND_MS: f64 = 180.;

/// One weapon a figure has in hand this frame, as the loadout places it.
#[derive(Debug, Clone, Copy)]
pub struct HoldRequest<'a> {
    /// The loadout slot it is drawn for.
    pub slot: WeaponSlotKind,
    pub weapon_id: &'a str,
    pub meta: &'a WeaponMeta,
    /// The scale it is drawn at along its length.
    pub scale: f32,
    /// Where the loadout puts it: a hand, or the forearm for a shield. Any other socket is
    /// not held.
    pub socket: WeaponSocket,
    /// Whether the other hand takes its second grip (or a crossbow's stock).
    pub both_hands: bool,
}

/// How one weapon is held: in a hand, or strapped to a forearm.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Held {
    InHand {
        hold: WeaponHold,
        off: Option<OffHandHold>,
    },
    Strapped(ShieldStrap),
}

/// One held weapon, kept across frames.
#[derive(Debug, Clone, PartialEq)]
struct HeldItem {
    slot: WeaponSlotKind,
    weapon_id: String,
    socket: WeaponSocket,
    scale: f32,
    both_hands: bool,
    held: Held,
    wrists: df_rig::GripWrists,
    primary_shift_m: f32,
}

impl HeldItem {
    /// Takes `request`'s weapon into the hand, or onto the forearm, its socket names. `None`
    /// when that hand was not measured, the hold cannot be fitted, or the thing has no handle
    /// to hold it by (a shield-class item carried in a hand, such as a book).
    fn take(hands: &FigureHands, request: &HoldRequest<'_>, height_m: f32) -> Option<Self> {
        let mut primary_shift_m = 0.;
        let held = match request.socket {
            WeaponSocket::RightHand | WeaponSocket::LeftHand
                if request.meta.class != WeaponClass::Shield =>
            {
                let side = if request.socket == WeaponSocket::RightHand {
                    ArmSide::Right
                } else {
                    ArmSide::Left
                };
                let main = hands.of(side)?;
                let support = hands.of(other(side)).filter(|_| request.both_hands);
                let class = crate::weapons::grip_class(request.meta.class, request.both_hands);
                // A versatile mesh is baked for one palm. Reserve half a hand
                // at the end and prefer the rear grip used by two-hand takes.
                // Only spend the measured handle run, never reach onto a blade.
                let mut fitted;
                let meta = if class != request.meta.class
                    && let Some(hand) = support
                {
                    fitted = request.meta.clone();
                    fitted.class = class;
                    if fitted.secondary_grip_m.is_none()
                        && let Some([rear, front]) = fitted.handle_run_m
                        && let Some(wanted) = class.default_secondary_grip_m()
                    {
                        // A short grip can be held with the little fingers
                        // tucked in. Keep both palm centres on the measured run.
                        let half = |hand: &HandMeasure| {
                            0.18 * hand.length_m().clamp(0.09 * height_m, 0.13 * height_m)
                                / request.scale
                        };
                        let margin = half(hand);
                        let apart = half(main) + margin;
                        // Keep the same palm order as the take. When
                        // the rear is too short, slide the lead palm
                        // forward instead of crossing the two wrists.
                        let back = rear - margin;
                        let slide = (apart - back).max(0.);
                        if slide <= (front - half(main)).max(0.) {
                            primary_shift_m = slide * request.scale;
                            fitted.secondary_grip_m =
                                Some(-(back + slide).min(wanted.abs().max(apart)));
                        }
                    }
                    &fitted
                } else {
                    request.meta
                };
                // A heavy head with a long rear shaft can drive the end
                // through the torso. Move the pair back together, keeping
                // the support hand inside the measured handle run.
                if class == WeaponClass::TwoHandedHafted
                    && support.is_some()
                    && let (Some([back, _]), Some(secondary)) =
                        (meta.handle_run_m, meta.secondary_grip_m)
                    && secondary < 0.
                    && primary_shift_m == 0.
                {
                    let margin = height_m * 0.033 / request.scale;
                    let excess = meta.length_m * 0.55 - meta.tip_offset_m[1];
                    primary_shift_m =
                        -excess.max(0.).min((back + secondary - margin).max(0.)) * request.scale;
                }
                let hold = WeaponHold::new(main, meta, request.scale, height_m).ok()?;
                let off = support.and_then(|hand| OffHandHold::new(&hold, hand, meta, None));
                Held::InHand { hold, off }
            }
            WeaponSocket::LeftForearm if request.meta.class == WeaponClass::Shield => {
                Held::Strapped(ShieldStrap::new(hands.of(ArmSide::Left)?, request.scale).ok()?)
            }
            _ => return None,
        };
        Some(Self {
            slot: request.slot,
            weapon_id: request.weapon_id.to_owned(),
            socket: request.socket,
            scale: request.scale,
            both_hands: request.both_hands,
            held,
            wrists: df_rig::GripWrists::default(),
            primary_shift_m,
        })
    }

    /// Whether this is still the hold `request` asks for: if not, what is in the hand
    /// changed and the hold is made again.
    fn is(&self, request: &HoldRequest<'_>) -> bool {
        self.slot == request.slot
            && self.weapon_id == request.weapon_id
            && self.socket == request.socket
            && self.scale == request.scale
            && self.both_hands == request.both_hands
    }
}

/// A weapon as one frame's hold places it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeldPose {
    /// The loadout slot of the weapon.
    pub slot: WeaponSlotKind,
    /// The weapon's rigid frame in the world: its grip and its turn.
    pub frame: SocketFrame,
    /// How much thinner than its file the weapon is drawn across its handle so the handle
    /// fits the hand; `None` for a weapon that keeps its mesh's own girth (a bow, whose limbs
    /// and string ends are shaped at that girth, and a shield).
    pub girth: Option<f32>,
    /// The hand that holds it (a shield's is its arm's).
    pub side: ArmSide,
    /// The radius the hand's fingers close on, in metres.
    pub closing_radius_m: f32,
    /// How far the hold turned the weapon from the motion's wrist, in radians.
    pub aimed_rad: f32,
    /// What the off hand did, for a weapon of two hands.
    pub off_hand: Option<OffHandOutcome>,
    /// The radius the off hand's fingers close on, when it closes on a second grip.
    pub off_closing_radius_m: Option<f32>,
    /// Centres of the curls in right and left hand bone space.
    pub(crate) haft_pivots: Option<[Vec3; 2]>,
}

/// A rig as posed this frame: the buffers a hold reads and rewrites.
pub struct PosedRig<'a> {
    pub rig: &'a Rig,
    pub profile: &'a RigProfile,
    /// The posed local transforms, in rig space.
    pub locals: &'a mut [Transform],
    /// The posed world matrices of `locals` (`Rig::world_matrices`), in rig space.
    pub worlds: &'a mut Vec<Mat4>,
    /// Rig space to the world, in metres.
    pub placed: &'a Mat4,
}

/// One figure's holds of what it has in hand, kept across frames: a hold remembers where its
/// weapon pointed and how much of the off hand's grip is applied, so it is made when the
/// weapon is taken and made again only when what is in that hand changes.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FigureHolds {
    items: Vec<HeldItem>,
    /// When the holds last posed the figure, on the play clock.
    posed_ms: Option<f64>,
    pub(crate) carry: (f32, f32),
    pub(crate) guard: f32,
    pub(crate) resting: bool,
    rest_since_ms: Option<f64>,
}

impl FigureHolds {
    /// The creator's unarmed loops have no lead hand. For a long
    /// rear grip place the dominant palm at the rear, the support at the
    /// original centre. Both contacts stay on the measured handle run.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn preview_pose(
        &mut self,
        hands: &FigureHands,
        request: HoldRequest<'_>,
        height_m: f32,
        posed: &mut PosedRig<'_>,
        now_ms: f64,
    ) -> Vec<HeldPose> {
        if request.both_hands
            && request.meta.class == WeaponClass::Polearm
            && let Some(rear) = request.meta.secondary_grip_m.filter(|x| *x < 0.)
            && request.meta.handle_run_m.is_some_and(|run| run[0] >= -rear)
        {
            let mut meta = request.meta.clone();
            meta.secondary_grip_m = Some(-rear);
            meta.handle_run_m = meta.handle_run_m.map(|[a, b]| [a + rear, b - rear]);
            std::mem::swap(
                &mut meta.primary_handle_half_m,
                &mut meta.secondary_handle_half_m,
            );
            let mut result = self.pose(
                hands,
                &[HoldRequest {
                    meta: &meta,
                    ..request
                }],
                height_m,
                posed,
                now_ms,
            );
            for prop in &mut result {
                prop.frame.origin =
                    prop.frame.origin - prop.frame.basis().1 * (rear * request.scale);
            }
            return result;
        }
        self.pose(hands, &[request], height_m, posed, now_ms)
    }

    /// Holds `wanted` (the weapons a figure `height_m` tall has in hand this frame, the one in
    /// both hands first) on the pose just set, at `now_ms` on the play clock. Holds kept from
    /// the last frame go on; new ones are made, and those of weapons no longer in hand are
    /// dropped. Each weapon is pointed ([`WeaponHold::aim`]), then its off hand kept on it
    /// ([`df_rig::GripWrists::fit`]), and a shield faced out, rewriting the arms in `posed`.
    /// Returns the placement of each held item. Items without a measured hand
    /// retain their original placement.
    ///
    /// Call it after the feet are planted and before the joint matrices are made.
    pub fn pose(
        &mut self,
        hands: &FigureHands,
        wanted: &[HoldRequest<'_>],
        height_m: f32,
        posed: &mut PosedRig<'_>,
        now_ms: f64,
    ) -> Vec<HeldPose> {
        let mut kept = std::mem::take(&mut self.items);
        for request in wanted {
            let item = match kept.iter().position(|item| item.is(request)) {
                Some(index) => Some(kept.swap_remove(index)),
                None => HeldItem::take(hands, request, height_m),
            };
            self.items.extend(item);
        }
        let dt_s = self.posed_ms.map_or(HOLD_AT_ONCE_S, |posed_ms| {
            ((now_ms - posed_ms) / 1000.0) as f32
        });
        self.posed_ms = Some(now_ms);
        // Idle can begin while the outgoing action is still blending away.
        // Follow that performance before damping the quiet hold.
        if !self.resting || !(0. ..0.18).contains(&dt_s) || !kept.is_empty() {
            self.rest_since_ms = None;
        }
        let settled =
            self.resting && now_ms - *self.rest_since_ms.get_or_insert(now_ms) >= REST_BLEND_MS;
        let PosedRig {
            rig,
            profile,
            locals,
            worlds,
            placed,
        } = posed;
        let paired = wanted.iter().any(|p| p.meta.class == WeaponClass::Shield);
        let mut outcomes = Vec::with_capacity(self.items.len());
        for item in &mut self.items {
            outcomes.push(match &mut item.held {
                Held::InHand { hold, off } => {
                    let aimed_rad =
                        hold.aim(rig, profile, locals, worlds, placed, off.as_mut(), dt_s);
                    if self.carry.0 > 0.001
                        && hold.class == WeaponClass::Staff
                        && let Some(hand) = off.as_mut()
                    {
                        df_rig::GripWrists::staff_carry_grip(hand);
                    }
                    item.wrists.guard = self.guard;
                    item.wrists.resting = settled;
                    let outcome = item.wrists.fit(
                        rig,
                        profile,
                        locals,
                        worlds,
                        placed,
                        hold,
                        off.as_mut(),
                        dt_s,
                    );
                    if (matches!(hold.class, WeaponClass::Staff | WeaponClass::Polearm)
                        && off.is_some())
                        || (paired && hold.class == WeaponClass::OneHandedBlade)
                    {
                        item.wrists.carry(
                            &mut df_rig::IkPose {
                                rig,
                                profile,
                                locals,
                                worlds,
                                placed: **placed,
                            },
                            hold,
                            off.as_ref(),
                            self.carry.0,
                            self.carry.1,
                        );
                    }
                    (aimed_rad, outcome)
                }
                Held::Strapped(strap) => (strap.face_out(profile, worlds, placed, dt_s), None),
            });
        }
        // Read after every hold: a weapon hand is aimed and may have given way to its off hand.
        self.items
            .iter()
            .zip(outcomes)
            .filter_map(|(item, (aimed_rad, off_hand))| {
                let world_of = |bone| profile.node(bone).and_then(|node| worlds.get(node));
                Some(match &item.held {
                    Held::InHand { hold, off } => HeldPose {
                        slot: item.slot,
                        frame: {
                            let mut frame = hold.frame(world_of(hand_bone(hold.side))?, placed);
                            frame.origin = frame.origin - frame.basis().1 * item.primary_shift_m;
                            frame
                        },
                        girth: (hold.class != WeaponClass::Bow).then_some(hold.girth),
                        side: hold.side,
                        closing_radius_m: hold.handle_radius_m,
                        haft_pivots: if hold.class == WeaponClass::TwoHandedHafted {
                            off.as_ref().and_then(|support| {
                                let pivot = |side, radius| {
                                    let hand = hands.of(side)?;
                                    Some(hand.handle_middle_m(radius) * (1. / hand.bone_unit_m()))
                                };
                                let a = pivot(hold.side, hold.handle_radius_m)?;
                                let b = pivot(other(hold.side), support.closing_radius_m()?)?;
                                Some(if hold.side == ArmSide::Right {
                                    [a, b]
                                } else {
                                    [b, a]
                                })
                            })
                        } else {
                            None
                        },
                        aimed_rad,
                        off_hand,
                        off_closing_radius_m: off.as_ref().and_then(OffHandHold::closing_radius_m),
                    },
                    Held::Strapped(strap) => {
                        let forearm = world_of(forearm_bone(strap.side))?;
                        let turn = placed.rotation_quat() * forearm.rotation_quat();
                        HeldPose {
                            slot: item.slot,
                            frame: SocketFrame {
                                origin: placed.transform_point(
                                    forearm.transform_point(strap.on_forearm.translation),
                                ),
                                rotation: (turn * strap.on_forearm.rotation).normalized(),
                            },
                            girth: None,
                            side: strap.side,
                            closing_radius_m: strap.bar_radius_m,
                            haft_pivots: None,
                            aimed_rad,
                            off_hand,
                            off_closing_radius_m: None,
                        }
                    }
                })
            })
            .collect()
    }

    /// Whether the figure holds nothing by a hold.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}
