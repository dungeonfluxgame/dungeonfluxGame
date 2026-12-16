//! Live per-frame camera pose rebalancing for parries, melee advances, landings, and falls.

use crate::animator::sole_contact::Advance;

use super::pose::{Figure, Pose};
use super::spring::{dot, wrapped};

impl Pose {
    /// Updates `self.target` to keep the eye pinned at `eye` after a pitch/yaw change.
    fn retarget_from_eye(&mut self, eye: [f32; 3]) {
        let back = self.back();
        self.target = std::array::from_fn(|i| eye[i] - self.distance_m * back[i]);
    }

    /// A bind is higher than a body hit. Keep the crossed edges over
    /// the gap between faces and centre the pair in the clear TV area.
    /// Translate the camera and subject together to preserve the orbit.
    pub fn balance_parry(&mut self, actor: Figure, target: Figure, view: (f32, f32)) {
        if view.1 < 1.2 {
            return;
        }
        let (right, up, forward) = self.basis();
        let eye = self.eye();
        let tan = (view.0 * 0.5).tan();
        let mut x = 0.;
        let mut top = f32::NEG_INFINITY;
        let mut bottom = f32::INFINITY;
        // The result card grows upward as the d20 comes to rest.
        // Leave space below the rear boot on either side of the axis.
        let foot_limit = 0.425;
        for fig in [actor, target] {
            let centre = std::array::from_fn(|i| fig.middle()[i] - eye[i]);
            x += (dot(centre, right) + 0.155 * view.1 * tan * dot(centre, forward)) * 0.5;
            let base = std::array::from_fn(|i| fig.feet[i] - eye[i]);
            let mut raised = base;
            raised[1] += fig.height_m * 1.27;
            top = top.max(dot(raised, up) - 0.78 * tan * dot(raised, forward));
            bottom = bottom.min(dot(base, up) + foot_limit * tan * dot(base, forward));
        }
        let retreat = ((top - bottom) / ((0.78 + foot_limit) * tan)).max(0.);
        self.distance_m += retreat;
        let y = 0_f32.clamp(
            top - 0.78 * tan * retreat,
            (bottom + foot_limit * tan * retreat).max(top - 0.78 * tan * retreat),
        );
        self.target = std::array::from_fn(|i| self.target[i] + right[i] * x + up[i] * y);
    }

    /// Keep an unequal pair together in the TV space left of initiative.
    /// The projected actor moves in on the same two-foot advance as the rig.
    pub fn balance_melee(
        &mut self,
        mut actor: Figure,
        target: Figure,
        view: (f32, f32),
        delta: f32,
        class: Option<df_rig::WeaponClass>,
        close_reply: bool,
    ) {
        if view.1 < 1.2 {
            return;
        }
        let d = [
            target.feet[0] - actor.feet[0],
            0.,
            target.feet[2] - actor.feet[2],
        ];
        let gap = d[0].hypot(d[2]);
        let short = class == Some(df_rig::WeaponClass::Dagger)
            || (class == Some(df_rig::WeaponClass::OneHandedHafted)
                && gap < 2.4
                && target.height_m < 1.33 * actor.height_m);
        // Cardinal neighbours are 1.524 m apart and still take a full
        // contact step with a short grip.
        if (gap < 1.55 && !short) || gap < 0.01 || class.is_none() {
            return;
        }
        let distance = Advance::distance(df_rig::Vec3::from_array(d), actor.height_m, class);
        let root = Advance::attack(delta, distance, actor.height_m, class).root;
        // A short lunge returns nearly a body length in less than half
        // a second. Lead the retreat just enough for the camera spring.
        let lead = Advance::attack(delta + 0.18, distance, actor.height_m, class).root;
        let unequal =
            class == Some(df_rig::WeaponClass::Polearm) && target.height_m > 1.4 * actor.height_m;
        let step = if unequal && lead.length() < root.length() {
            root.lerp(lead, 0.48)
        } else if short && lead.length() < root.length() {
            root.lerp(lead, 0.76)
        } else {
            root
        };
        actor.feet[0] += step.x;
        actor.feet[2] += step.z;
        let (right, up, forward) = self.basis();
        let eye = self.eye();
        let tan = (view.0 * 0.5).tan();
        let half = tan * view.1;
        // The lead boot travels past the nominal base on a returning
        // lunge. Keep its projected toe above the lower-left roll card.
        // The establishing angle already showed the step. On the reply
        // frame both faces and the hands, with the waist above the result.
        let tight = short && close_reply;
        let floor_gate = if tight {
            0.61
        } else if unequal {
            0.405
        } else if short {
            0.48
        } else {
            0.61
        };
        let mut down = f32::NEG_INFINITY;
        let mut high = f32::INFINITY;
        let mut left = f32::INFINITY;
        let mut rightmost = f32::NEG_INFINITY;
        let mut lower = f32::NEG_INFINITY;
        let mut upper = f32::INFINITY;
        for figure in [actor, target] {
            let mut lower_edge = figure.feet;
            if tight {
                lower_edge[1] += 0.38 * figure.height_m;
            }
            for point in [figure.head(), figure.middle(), lower_edge] {
                let offset = std::array::from_fn(|i| point[i] - eye[i]);
                let depth = dot(offset, forward);
                if depth <= 0.1 {
                    return;
                }
                let x = dot(offset, right);
                let y = dot(offset, up);
                // Leave the banner, damage text and foreground dice clear.
                down = down.max(y - 0.71 * tan * depth);
                high = high.min(y + floor_gate * tan * depth);
                let radius = figure.height_m
                    * if short && !tight && figure == actor {
                        0.28
                    } else {
                        0.19
                    };
                left = left.min(x - radius);
                rightmost = rightmost.max(x + radius);
                lower = lower.max(x + radius - 0.51 * half * depth);
                upper = upper.min(x - radius + 0.88 * half * depth);
            }
        }
        // The rig closes the gap faster than the lens. Use the newly
        // available space for a dolly, holding through the first recoil.
        // A metre of travel shrinks each allowed translation interval
        // by the sum of the two limiting slopes in that plane.
        let ease = |s: f32| {
            let x = s.clamp(0., 1.);
            x * x * (3. - 2. * x)
        };
        let beat = if tight {
            ease((delta + 1.11) / 1.02) * (1. - ease((delta - 0.27) / 1.02))
        } else {
            ease((delta + 0.78) / 0.71) * (1. - ease((delta - 0.34) / 0.82))
        };
        // Negative room means the actors spread outside the available
        // frame. Pull back by the deficit instead of dropping the whole
        // tracking adjustment for a frame in the middle of recovery.
        let room =
            ((upper - lower) / (1.39 * half)).min((high - down) / ((0.71 + floor_gate) * tan));
        let push = if tight {
            0.37
        } else if short {
            0.115
        } else {
            0.26
        };
        let travel = if room < 0. {
            room - 0.0001
        } else {
            room.min(self.distance_m * push) * beat * 0.98
        };
        self.distance_m -= travel;
        let bottom = down + 0.71 * tan * travel;
        let top = high - floor_gate * tan * travel;
        let lift = ((bottom + top) * 0.5 * beat).clamp(bottom, top.max(bottom));
        let mut centre = (left + rightmost) * 0.5 + 0.18 * half * self.distance_m;
        if tight {
            // Let the attacker come into frame. Tracking half of the
            // lunge all the way back would sweep the grounded die behind
            // initiative. Keep the receiver on the same third through recoil.
            let chest = target.middle();
            let v = std::array::from_fn(|i| chest[i] - eye[i]);
            let mark = -0.212 + 0.30 * dot(d, right).signum();
            let anchor = dot(v, right) - mark * half * (dot(v, forward) - travel);
            let hold = ease((delta + 0.55) / 0.48) * (1. - ease((delta - 0.21) / 0.51));
            centre += (anchor - centre) * hold;
        }
        let min = lower + 0.51 * half * travel;
        let max = upper - 0.88 * half * travel;
        let amount = centre.clamp(min, max.max(min));
        self.target = std::array::from_fn(|i| self.target[i] + right[i] * amount + up[i] * lift);
    }

    /// As the TV rail fades, track horizontally from the fitted frame to
    /// the centre of the two moving silhouettes. The prediction for the
    /// floor dice uses the same placement as the real impact camera.
    pub fn centre_hit(
        &mut self,
        mut actor: Figure,
        target: Figure,
        view: (f32, f32),
        delta: f32,
        class: Option<df_rig::WeaponClass>,
        share: f32,
    ) {
        if share <= 0. || view.1 < 4. / 3. {
            return;
        }
        let gap = df_rig::Vec3::new(
            target.feet[0] - actor.feet[0],
            0.,
            target.feet[2] - actor.feet[2],
        );
        if gap.length() > 0.01 && class.is_some() {
            let step = Advance::distance(gap, actor.height_m, class);
            let root = Advance::attack(delta, step, actor.height_m, class).root;
            actor.feet[0] += root.x;
            actor.feet[2] += root.z;
        }
        let (right, _, forward) = self.basis();
        let half = (view.0 * 0.5).tan() * view.1;
        let eye = self.eye();
        let mut left = f32::INFINITY;
        let mut far = f32::NEG_INFINITY;
        let mut room = f32::INFINITY;
        for fig in [actor, target] {
            let radius = 0.19 * fig.height_m;
            let middle = std::array::from_fn(|i| fig.middle()[i] - eye[i]);
            let x = dot(middle, right);
            left = left.min(x - radius);
            far = far.max(x + radius);
            let head = std::array::from_fn(|i| fig.head()[i] - eye[i]);
            room = room.min(0.88 * half * dot(head, forward) - x - radius);
        }
        let travel = (-(left + far) * 0.5)
            .max(0.)
            .min(0.19 * half * self.distance_m)
            .min(room.max(0.));
        self.target = std::array::from_fn(|i| self.target[i] - share * travel * right[i]);
    }

    /// Preserve the attacker's screen side across a cut to a different
    /// opponent. At a head-on angle there is no established left or right.
    pub fn next_exchange_yaw(&self, actor: Figure, fallen: Figure, next: Figure) -> f32 {
        let side = |f: Figure| {
            let x = f.feet[0] - actor.feet[0];
            let z = f.feet[2] - actor.feet[2];
            (x * self.yaw.cos() - z * self.yaw.sin()) / x.hypot(z).max(0.01)
        };
        let previous = side(fallen);
        if previous.abs() < 0.18 || previous * side(next) >= 0. {
            return self.yaw;
        }
        // Seed the normal visibility search from the other side of the
        // new line. Occlusion and the TV safe area still take priority.
        wrapped(self.yaw + std::f32::consts::PI)
    }

    /// The planned landing uses a standing envelope. On a deep follow-through
    /// neither actor fills it. Tilt into the actual action and take up spare
    /// lens room without moving the checked eye through the scanned scenery.
    pub fn frame_landing(
        &mut self,
        heads: [[f32; 3]; 2],
        feet: [[f32; 3]; 2],
        reach: Option<[f32; 3]>,
        fov: f32,
        aspect: f32,
    ) -> f32 {
        let eye = self.eye();
        let tan = (0.5 * fov).tan();
        let mut low = 1_f32;
        let mut high = -1_f32;
        let mut points = [[0.; 3]; 8];
        for i in 0..2 {
            let head = heads[i];
            let foot = feet[i];
            let lift = (head[1] - foot[1]).max(0.);
            let spread = (head[0] - foot[0]).hypot(head[2] - foot[2]);
            let margin = lift.hypot(spread).clamp(0.6, 3.5) * 0.16;
            points[i * 4] = [head[0], head[1] + margin, head[2]];
            points[i * 4 + 1] = [foot[0], foot[1] - 0.35 * margin, foot[2]];
            points[i * 4 + 2] = [head[0], foot[1] - 0.25 * margin, head[2]];
            points[i * 4 + 3] = [2. * foot[0] - head[0], foot[1], 2. * foot[2] - head[2]];
        }
        for point in points {
            let Some([_, y]) = self.project(point, fov, aspect) else {
                return fov;
            };
            high = high.max(y);
            low = low.min(y);
        }
        let tilt = -0.5 * ((high * tan).atan() + (low * tan).atan());
        let mut composed = *self;
        composed.pitch += tilt.clamp(0., 0.074);
        composed.retarget_from_eye(eye);
        // The head travels away from the rules square as the torso falls.
        // Pan the optical axis into the unused side of the shot before
        // changing focal length. Keep the checked eye and the action line.
        let mut left = f32::INFINITY;
        let mut right = f32::NEG_INFINITY;
        for point in points {
            let Some([x, _]) = composed.project(point, fov, aspect) else {
                return fov;
            };
            let bearing = (x * tan * aspect).atan();
            left = left.min(bearing);
            right = right.max(bearing);
        }
        let pan = (0.5 * (left + right) / composed.pitch.cos().max(0.5)).clamp(-0.052, 0.052);
        composed.yaw -= pan * 0.82;
        composed.retarget_from_eye(eye);
        let mut room = 0.86_f32;
        for point in points {
            let Some([x, y]) = composed.project(point, fov, aspect) else {
                return fov;
            };
            room = room.max(x.abs() / 0.78).max(y.abs() / 0.74);
        }
        // Reserve horizontal room for the prop on the return stroke.
        // Do not steer the pan with the swinging hand.
        if let Some([x, _]) = reach.and_then(|p| composed.project(p, fov, aspect)) {
            room = room.max(x.abs() / 0.77);
        }
        // Keep following through the wide end of the lens. A hard
        // return to the planned axis here would undo the safety margin.
        *self = composed;
        2. * (tan * room).atan()
    }

    /// Keep the fall in the live picture when the initiative rail fades.
    /// Pan laterally before tilting down from the same eye height as the
    /// chest settles. Keep the initial recoil and the start of the cut intact.
    pub fn centre_fall(&mut self, chest: [f32; 3], share: f32) {
        let (right, _, _) = self.basis();
        let offset = dot(std::array::from_fn(|i| chest[i] - self.target[i]), right);
        let limit = self.distance_m * 0.19;
        let pan = 0.88 * share * offset.clamp(-limit, limit);
        self.target = std::array::from_fn(|i| self.target[i] + pan * right[i]);
        let low = ((self.target[1] - chest[1]) / self.distance_m).clamp(0., 0.065);
        if low > 0. {
            let eye = self.eye();
            self.pitch += low * 0.78 * share * share;
            self.retarget_from_eye(eye);
        }
    }
}
