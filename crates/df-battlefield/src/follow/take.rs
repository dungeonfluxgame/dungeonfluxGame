//! Lens, blocking and dolly on the stage clock. Check the arc against the same scenery
//! and HUD as the settled frame before committing to a direction.
use crate::view_cut::ViewCut;

use super::*;

#[derive(Debug, Clone, Copy)]
pub struct Take {
    pub name: &'static str,
    pub fov: f32,
    pub aperture: f32,
    pub pitch: f32,
    pub turn: f32,
    arc: f32,
    approach: f32,
    duration_ms: f32,
}

impl Take {
    pub fn for_subject(subject: &Subject, seed: u64) -> Self {
        let index = (seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 62) as usize;
        let (name, mm, aperture, pitch, turn, arc, approach, duration_ms) = match subject {
            Subject::TwoShot { actor, target } => {
                let reach = (actor.feet[0] - target.feet[0]).hypot(actor.feet[2] - target.feet[2]);
                if reach > 4.6 {
                    if index.is_multiple_of(2) {
                        ("flight", 56., 2.2, 0.25, 1.04, 0.27, 0.09, 1770.)
                    } else {
                        ("reverse", 62., 2.4, 0.26, -0.98, -0.24, 0.09, 1850.)
                    }
                } else {
                    [
                        ("duel", 62., 1.9, 0.21, 0.26, 0.28, 0.16, 1700.),
                        ("counter", 44., 2.1, 0.26, -0.60, -0.26, 0.14, 1760.),
                        ("shoulder", 74., 1.8, 0.17, 0.70, 0.18, 0.11, 1660.),
                        ("profile", 70., 1.9, 0.17, -0.18, -0.22, 0.11, 1730.),
                    ][index]
                }
            }
            Subject::Area { .. } => ("crane", 32., 6.3, 0.56, 0., 0.12, 0.07, 2250.),
            Subject::Move { .. } => ("track", 44., 2.8, 0.30, 0., -0.13, 0.05, 1400.),
            Subject::Idle(_) if index == 0 => ("establish", 32., 7.1, 0.42, 0., 0.16, 0.12, 3400.),
            Subject::Idle(_) => ("portrait", 65., 2.0, 0.24, 0., -0.18, 0.09, 3000.),
        };
        // 36 mm wide gate cropped to 16:9. Keep the vertical gate on narrow viewports.
        Self {
            name,
            fov: 2. * (10.125_f32 / mm).atan(),
            aperture,
            pitch,
            turn,
            arc,
            approach,
            duration_ms,
        }
    }

    /// Start high enough to reconnect a tight reaction to the board. The
    /// move ends on a medium lens and hands its axis to the next stride.
    pub fn return_to_play() -> Self {
        Self {
            name: "return",
            fov: 2. * (10.125_f32 / 38.).atan(),
            aperture: 3.7,
            pitch: 0.42,
            turn: 0.,
            arc: 0.31,
            approach: 0.56,
            duration_ms: 1620.,
        }
    }

    /// Use a lower guest angle on a short attack against a taller opponent.
    /// Keep the incoming and outgoing silhouettes on their established sides.
    pub fn melee(self, critical: bool, previous: Option<Self>) -> Self {
        let repeated = previous.is_some_and(|p| {
            (p.turn - self.turn).abs() < 0.37 || (p.pitch - self.pitch).abs() < 0.085
        });
        if critical {
            let (name, mm, aperture, pitch, turn, arc) = match previous.map(|p| p.name) {
                Some("low") => ("cross_crit", 58., 1.9, 0.20, -0.58, -0.14),
                Some("cross_crit") => ("ots_crit", 76., 1.8, 0.18, 0.74, 0.12),
                Some("ots_crit") => ("profile_crit", 68., 1.9, 0.22, -0.24, -0.12),
                _ => ("low", 36., 1.8, 0.17, 0.20, 0.11),
            };
            Self {
                name,
                fov: 2. * (10.125_f32 / mm).atan(),
                aperture,
                pitch,
                turn,
                arc,
                approach: 0.11,
                duration_ms: 1340.,
            }
        } else if repeated {
            let low = previous.is_some_and(|prev| prev.pitch > 0.33);
            Self {
                name: "cross",
                fov: 2. * (10.125_f32 / if low { 52. } else { 39. }).atan(),
                pitch: if low { 0.20 } else { 0.48 },
                turn: if previous.is_some_and(|p| p.turn > 0.) {
                    -0.48
                } else {
                    0.64
                },
                ..self
            }
        } else {
            self
        }
    }

    pub fn unequal_pair(self) -> bool {
        matches!(self.name, "reach" | "reverse_reach" | "rejoin" | "recoil")
    }

    /// Exchanges where changing the angle too far obscures the prop contact.
    pub fn contact_angle(self) -> bool {
        self.unequal_pair() || matches!(self.name, "engage" | "answer" | "parry" | "second_cut")
    }

    /// A human and a much taller adversary. Alternate a longer,
    /// lower lens with the angle from beside the taller figure.
    pub fn unequal(previous: Option<Self>) -> Self {
        let (name, mm, pitch, turn, arc) = match previous.map(|p| p.name) {
            Some("reach") => ("reverse_reach", 47., 0.435, -0.32, -0.23),
            // Re-establish the large opponent after a cutaway, then
            // compress the next reaction from a low side-on angle.
            Some("parry") => ("rejoin", 36., 0.615, -0.22, 0.24),
            Some("rejoin") => ("recoil", 61., 0.155, -0.08, -0.29),
            _ => ("reach", 48., 0.185, 0.12, 0.19),
        };
        Self {
            name,
            fov: 2. * (10.125_f32 / mm).atan(),
            aperture: 2.4,
            pitch,
            turn,
            arc,
            approach: 0.11,
            duration_ms: 1600.,
        }
    }

    /// Read both hands and the crossing against the gap between the
    /// figures. Keep the lateral drift shallow through the parry.
    pub fn parry() -> Self {
        Self {
            name: "parry",
            fov: 2. * (10.125_f32 / 49.).atan(),
            aperture: 2.2,
            pitch: 0.24,
            turn: 0.06,
            arc: 0.22,
            approach: 0.12,
            duration_ms: 1550.,
        }
    }

    /// See the attacker in three-quarter view, then come down to a tighter profile.
    /// Alternate the height and lens, keeping the same action axis.
    pub fn close_exchange(previous: Option<Self>) -> Self {
        let second = previous.is_some_and(|t| t.name == "engage");
        let (name, mm, pitch, turn, arc) = if second {
            ("answer", 78., 0.22, 0.015, 0.14)
        } else {
            ("engage", 48., 0.42, -0.285, -0.22)
        };
        Self {
            name,
            fov: 2. * (10.125_f32 / mm).atan(),
            aperture: if second { 1.8 } else { 2.1 },
            pitch,
            turn,
            arc,
            approach: 0.12,
            duration_ms: 1560.,
        }
    }

    /// Vary card lenses and screen direction without turning a manual
    /// inspection into an automated shot.
    pub fn introduction(index: usize) -> Self {
        let (mm, pitch, turn) = [
            (43., 0.28, -0.42),
            (51., 0.17, 0.55),
            (38., 0.38, -0.67),
            (46., 0.22, 0.28),
        ][index % 4];
        Self {
            name: "entrance",
            fov: 2. * (10.125_f32 / mm).atan(),
            aperture: 2.8,
            pitch,
            turn,
            arc: 0.10,
            approach: 0.07,
            duration_ms: 1900.,
        }
    }

    /// Full-length review on the TV. A longer lens reduces the apparent
    /// difference in size between the face and the forward foot.
    pub fn cast_portrait(index: usize) -> Self {
        let mm = [53., 60., 51., 56.][index % 4];
        Self {
            name: "cast_portrait",
            fov: 2. * (10.125_f32 / mm).atan(),
            aperture: 3.5,
            pitch: [0.22, 0.18, 0.25, 0.20][index % 4],
            turn: [-0.32, 0.42, -0.45, 0.28][index % 4],
            ..Self::introduction(index)
        }
    }

    /// The first actor is now armed. Film from the support side to
    /// separate the forearms from the torso, below the announcement.
    pub fn first_actor(index: usize) -> Self {
        Self {
            turn: 0.34,
            pitch: 0.22,
            duration_ms: 1320.,
            ..Self::introduction(index)
        }
    }

    /// A wide, deep-focus lens for a short group entrance.
    pub fn reinforcements() -> Self {
        Self {
            name: "reinforcements",
            fov: 2. * (10.125_f32 / 30.).atan(),
            aperture: 7.1,
            pitch: 0.56,
            duration_ms: 2510.,
            ..Self::insert(false)
        }
    }

    /// A longer lens sees the recovery beyond the falling opponent.
    pub fn paired_landing() -> Self {
        Self {
            fov: 2. * (10.125_f32 / 56.).atan(),
            aperture: 2.15,
            ..Self::insert(false)
        }
    }

    /// Separate the defender's guard from the attacking face in profile.
    /// Open the next swing from behind the opposite shoulder, keeping the
    /// same direction of travel on screen.
    pub fn heavy_exchange(self, reply: bool) -> Self {
        let (mm, pitch, turn, arc) = if reply {
            // The raised head of a heavy prop sweeps across the face
            // at a steep pitch. Stay below that line through the windup.
            (64., 0.23, 0.52, 0.12)
        } else {
            // See between the raised wrists before the edge comes
            // around. A stronger turn stacks one hand over the other.
            (72., 0.175, -0.105, 0.18)
        };
        Self {
            name: if reply { "second_cut" } else { "shoulder" },
            fov: 2. * (10.125_f32 / mm).atan(),
            aperture: if reply { 2.0 } else { 1.8 },
            pitch,
            turn,
            arc,
            ..self
        }
    }

    /// Single-subject inserts stay on the known clear line selected by
    /// the overview or fall planner. A short push replaces the orbit.
    pub fn insert(victory: bool) -> Self {
        let (name, mm, aperture, pitch, duration_ms) = if victory {
            ("victory", 47., 2.8, VICTORY_PITCH - 0.28, 4700.)
        } else {
            ("landing", 58., 2.0, 0.30, 765.)
        };
        Self {
            name,
            fov: 2. * (10.125_f32 / mm).atan(),
            aperture,
            pitch,
            turn: 0.,
            arc: 0.,
            approach: 0.,
            duration_ms,
        }
    }

    /// Hold enough depth for the setup, opening the iris as the lens closes in.
    pub fn iris(self, phase: f32) -> f32 {
        // A fall cuts from a shallow two-shot. Avoid a one-frame
        // change to a deep-focus floor while the reaction is unfolding.
        let range = if self.name == "landing" { 0.14 } else { 0.25 };
        self.aperture * (1. + range * (1. - phase).powi(2))
    }

    /// Move focus from the acting face to the opposing upper body across
    /// contact. Static and manual views use their existing focal plane.
    pub fn focus_point(subject: &Subject, offset_ms: f64) -> Option<[f32; 3]> {
        let chest = |figure: Figure| {
            let mut p = figure.feet;
            p[1] += figure.height_m * 0.72;
            p
        };
        match *subject {
            Subject::TwoShot { actor, target } => {
                let t = ((offset_ms + 610.) / 720.).clamp(0., 1.) as f32;
                let pull = 0.1 + 0.80 * t * t * (3. - 2. * t);
                let (from, to) = (chest(actor), chest(target));
                Some(std::array::from_fn(|i| from[i] + (to[i] - from[i]) * pull))
            }
            Subject::Area { .. } => None,
            _ => Some(chest(subject.actor())),
        }
    }

    /// Crossing a room or a large change of axis belongs between shots.
    /// Never swing the camera through nearby scenery to get to a new setup.
    pub fn requires_cut(now: Pose, start: Pose) -> bool {
        let travel = (now.target[0] - start.target[0]).hypot(now.target[2] - start.target[2]);
        let swing = wrapped(start.yaw - now.yaw).hypot(start.pitch - now.pitch);
        swing > 0.42
            || (start.pitch - now.pitch).abs() > 0.24
            || travel > now.distance_m.min(start.distance_m) * 0.44
            || (start.distance_m / now.distance_m.max(0.01)).ln().abs() > 0.68
    }

    pub fn phase(self, elapsed_ms: f64) -> f32 {
        let t = (elapsed_ms as f32 / self.duration_ms).clamp(0., 1.);
        t * t * (3. - 2. * t)
    }

    /// Begin the push at the actual cut, even on a short crossing. Keep enough
    /// motion after contact to see recoil without a snap between angles.
    pub fn shot_phase(self, elapsed: f64, contact: Option<f64>) -> f32 {
        if self.name == "pass" {
            let crossing = contact.map_or(0., |offset| elapsed - offset);
            return self.phase(
                elapsed * f64::from(self.duration_ms) / (crossing + 550.).clamp(1350., 1950.),
            );
        }
        contact.map_or_else(|| self.phase(elapsed), |offset| self.contact_phase(offset))
    }

    /// Leave the establishing frame readable while dice enter. Finish the move
    /// just after impact, even if the roll's slow-motion section is unusually long.
    pub fn contact_phase(self, offset_ms: f64) -> f32 {
        // A slow lead-in followed by acceleration into the last half second.
        // Leave some travel for the reaction, without a snap at contact.
        let t = self.phase(offset_ms + f64::from(self.duration_ms) - 180.);
        t * (0.45 + 0.55 * t)
    }

    /// Scale the move as well as the lens pull. Leave the deepest push
    /// for criticals and stay on the flight axis for ranged shots.
    pub fn impact_strength(self) -> f32 {
        match self.name {
            "low" => 1.,
            "profile" | "duel" => 0.54,
            "parry" => 0.26,
            _ if self.unequal_pair() => 0.44,
            "engage" | "answer" => 0.48,
            "counter" | "cross" | "cross_crit" | "ots_crit" | "profile_crit" | "shoulder"
            | "second_cut" => 0.43,
            _ => 0.,
        }
    }

    /// A narrow push starting before contact and holding over the first recoil.
    pub fn impact_zoom(self, offset_ms: f64) -> f32 {
        // Give a returning overhead stroke headroom until the crest.
        // The lens catches up on the downswing and holds through recoil.
        let (lead, duration) = if self.name == "second_cut" {
            (245., 300.)
        } else {
            (420., 510.)
        };
        let rise = self.phase((offset_ms + lead) * f64::from(self.duration_ms) / duration);
        let release = self.phase((offset_ms - 280.) * f64::from(self.duration_ms) / 1000.);
        rise * (1. - release)
    }

    /// Keep the camera travelling through slow motion. The rising sightline
    /// separates a low guard from a die on the floor in the foreground.
    /// The protagonist stays on the same side of the other fighter.
    pub fn impact_pose(self, mut pose: Pose, offset_ms: f64) -> Pose {
        let sweep = self.phase((offset_ms + 310.) * f64::from(self.duration_ms) / 780.);
        let settle = self.phase((offset_ms - 470.) * f64::from(self.duration_ms) / 1350.);
        let strength = self.impact_strength();
        let orbit = match self.name {
            "rejoin" => -0.56,
            "recoil" => -0.54,
            // Move toward profile as the raised prop comes down. Crossing
            // farther behind the shoulder hides the hands during contact.
            "second_cut" => -0.19,
            _ => 0.255,
        };
        pose.yaw -= orbit * sweep * strength;
        let crane = match self.name {
            "rejoin" => -0.28,
            "recoil" => 0.025,
            "second_cut" => 0.055,
            _ => 0.105,
        };
        pose.pitch += (crane * sweep - 0.065 * settle) * strength;
        // A zoom would magnify the offset used for the right-hand rail.
        // Truck back towards the actors as the field of view narrows.
        let (right, up, _) = pose.basis();
        // Keep the overhead silhouette and its exposure under the top
        // matte. Lead the lift, then settle with the descending hands.
        if self.name == "second_cut" {
            let crest = self.phase((offset_ms + 1000.) * f64::from(self.duration_ms) / 610.)
                * (1. - self.phase((offset_ms + 220.) * f64::from(self.duration_ms) / 570.));
            // Back up through the apex to include the exposed trail as
            // well as the head. Tilting alone would crop planted feet.
            pose.distance_m *= 1. + 0.055 * crest;
            let reserve = self.fov.tan() * pose.distance_m * (0.072 * crest);
            pose.target = std::array::from_fn(|i| pose.target[i] + up[i] * reserve);
        }
        let shift = self.impact_zoom(offset_ms) * pose.distance_m * strength;
        // Reserve the space above both heads for the two raised tips.
        // The label above the exchange must not cut a blade in half.
        let rise = if self.name == "parry" {
            // Swing from the raised guard to the open side of the
            // crossed blades. Retain the direction of the action.
            let pass = self.phase((offset_ms + 630.) * f64::from(self.duration_ms) / 1470.);
            pose.yaw += 0.19 - 0.44 * pass;
            pose.pitch += 0.07 - 0.12 * pass;
            pose.distance_m += 0.29 * shift;
            0.065
        } else {
            0.032
        };
        pose.target =
            std::array::from_fn(|i| pose.target[i] + (rise * up[i] - 0.030 * right[i]) * shift);
        pose
    }

    /// Score the narrowest view in addition to the establishing frame.
    /// The rail and result card can push a fighter out during the punch-in.
    pub(super) fn impact_crops(
        self,
        pose: Pose,
        actors: &[Figure],
        aspect: f32,
        frame: &Frame,
    ) -> usize {
        if self.impact_strength() == 0. || aspect < 1.2 {
            return 0;
        }
        [1150., 2650.]
            .into_iter()
            .map(|elapsed| {
                let close = self.impact_pose(self.drift(pose, elapsed), 260.);
                actors
                    .iter()
                    .filter(|f| {
                        [f.head(), f.feet].iter().any(|&p| {
                            close
                                .project(p, self.fov * (1. - 0.16 * self.impact_strength()), aspect)
                                .is_none_or(|[x, y]| {
                                    let (u, v) = (0.5 + x * 0.5, 0.5 - y * 0.5);
                                    u < frame.left + 0.04
                                        || u > frame.right - 0.04
                                        || v < 0.10
                                        || v > 0.94
                                })
                        })
                    })
                    .count()
            })
            .sum()
    }

    pub fn opening_fov(self, phase: f32) -> f32 {
        if self.name == "pass" {
            // A slight zoom out against the dolly keeps the backdrop moving.
            return self.fov * (0.95 + 0.05 * phase);
        }
        if matches!(self.name, "tableau" | "reinforcements" | "establish") {
            return self.fov;
        }
        if self.name == "second_cut" {
            // Reserve the upper matte through the crest instead of
            // cropping the tip as the lens approaches the second hit.
            return self.fov * (1. + 0.13 * (1. - phase));
        }
        // A long low profile can include the horizon without widening as
        // aggressively as the high overview.
        if matches!(
            self.name,
            "draw" | "receive" | "entrance" | "cast_portrait" | "victory" | "landing" | "return"
        ) {
            return self.fov * (1. + 0.065 * (1. - phase));
        }
        let room = ((self.pitch - 0.10).max(0.) * 2.).max(self.fov * 1.08);
        let open = (self.fov * 1.20).min(room).max(self.fov);
        open + (self.fov - open) * phase
    }

    pub fn entrance(
        self,
        end: Pose,
        subject: &Subject,
        others: &[Figure],
        aspect: f32,
        room: &Room,
    ) -> Pose {
        let filmed = subject.figures();
        let view = (self.fov, aspect);
        let cut = room.view_cut.then(|| ViewCut::filming(subject));
        let visible = |pose: &Pose| {
            let eye = pose.eye();
            let forward = pose.basis().2;
            let cleared = |at| {
                cut.as_ref()
                    .is_some_and(|c| c.share(eye, forward, at) >= CLEARED_SHARE)
            };
            eye[1] >= room.lowest_eye_m
                && !room.scenery.covers(eye)
                && hidden_points(&filmed, &room.scenery, eye, &cleared) == 0
                && others.iter().all(|o| nearest_m(o, eye) >= NEAREST_FIGURE_M)
                && filmed.iter().all(|f| {
                    screen_box(f, pose, view)
                        .is_some_and(|b| room.frame.holds(&b) && !room.frame.crowds(&b))
                        && hidden_share(f, others, pose, view) <= MOST_HIDDEN_SHARE
                })
        };
        let actor = subject.actor().middle();
        let bias = if matches!(subject, Subject::TwoShot { .. }) {
            0.11
        } else {
            0.
        };
        let rise = if self.name == "return" {
            0.14
        } else if self.impact_strength() > 0. {
            0.05
        } else {
            0.095
        };
        let max_start_pitch = if self.name == "return" { 0.52 } else { 0.95 };
        for (arc, amount) in [
            (self.arc, 1.),
            (-self.arc, 1.),
            (self.arc * 0.45, 0.60),
            (-self.arc * 0.37, 0.55),
            (0., 0.4),
        ] {
            let start = Pose {
                distance_m: end.distance_m * (1. + self.approach * amount),
                pitch: (end.pitch + rise * amount)
                    .min(max_start_pitch)
                    .max(end.pitch.min(max_start_pitch)),
                yaw: end.yaw + arc,
                target: std::array::from_fn(|i| {
                    end.target[i] + (actor[i] - end.target[i]) * bias * amount
                }),
            };
            if (0..=6).all(|i| visible(&Self::travel(start, end, i as f32 / 6.))) {
                return start;
            }
        }
        end
    }

    /// Secondary movement runs on elapsed shot time, including the roll
    /// hold after the action curve reaches its last frame. Keep the fitted
    /// pose as the closest point and pull away when the angle changes.
    pub fn drift(self, mut pose: Pose, elapsed_ms: f64) -> Pose {
        let ease = |start: f32, duration: f32| {
            let x = ((elapsed_ms as f32 - start) / duration).clamp(0., 1.);
            x * x * (3. - 2. * x)
        };
        let (pan, tilt, scale) = match self.name {
            "low" => {
                let u = ease(0., 3100.);
                // Settle from the windup at shoulder level, then track
                // across the two faces while the damage roll resolves.
                (0.28 * (0.80 - u), 0.045 * (1. - u), 1.13 - 0.12 * u)
            }
            "draw" => {
                let u = 1. - ease(0., 1570.);
                (0.12 * u, 0.045 * u, 1. + 0.14 * u)
            }
            "pass" => {
                let u = ease(950., 4600.);
                (0.27 * u, 0.06 * u, 1. + 0.11 * u)
            }
            "receive" => {
                let u = ease(0., 3600.);
                (-0.21 * u, 0.05 * u, 1. + 0.115 * u)
            }
            "landing" => {
                // Preserve the contact frame on entry. Tilt with the drop
                // and hold just before the director resumes the next turn.
                let u = ease(0., 1080.);
                (0.055 * u, 0.025 * u, 1. - 0.14 * u)
            }
            "victory" => {
                let approach = 1. - ease(0., 2600.);
                let lift = ease(2150., 4130.);
                (
                    -0.16 * approach + 0.31 * lift,
                    0.06 * approach + 0.27 * lift,
                    1. + 0.145 * approach + 0.29 * lift,
                )
            }
            _ => return pose,
        };
        pose.distance_m *= scale;
        pose.yaw += pan;
        pose.pitch += tilt;
        pose
    }

    pub fn travel(start: Pose, end: Pose, t: f32) -> Pose {
        let mix = |a, b| a + (b - a) * t;
        Pose {
            yaw: start.yaw + wrapped(end.yaw - start.yaw) * t,
            pitch: mix(start.pitch, end.pitch),
            distance_m: mix(start.distance_m, end.distance_m),
            target: std::array::from_fn(|i| mix(start.target[i], end.target[i])),
        }
    }
}

/// One cut on a travelling shot. The actors keep their projected direction of
/// motion across the edit, even if the usual 3/4 position is behind a wall.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Coverage {
    Draw,
    /// Profile framing for a string drawn across a face.
    Bow,
    /// A second release in the same turn, from closer to the front shoulder.
    BowReturn,
    Pass,
    Receive,
}

/// Stage a continuous spell crossing. The camera starts outside the
/// caster's shoulder, then advances into the light on the defender.
/// Score the path on the actual lens curve, including its near plane.
fn spell_pass(
    group: &[Figure],
    bystanders: &[Figure],
    staff_focus: Option<[f32; 3]>,
    actor: Figure,
    target: Figure,
    from_yaw: f32,
    aspect: f32,
    room: &Room,
) -> (Pose, Pose) {
    let take = Coverage::Pass.take();
    let dx = target.feet[0] - actor.feet[0];
    let dz = target.feet[2] - actor.feet[2];
    let heading = dx.atan2(dz);
    let side = if dx * from_yaw.cos() - dz * from_yaw.sin() < 0. {
        -1.
    } else {
        1.
    };
    let point = |f: Figure, t: f32| [f.feet[0], f.feet[1] + t * f.height_m, f.feet[2]];
    let a = point(actor, 0.65);
    let mut b = point(target, 0.59);
    let mut bounds = vec![point(target, 0.12), target.head()];
    if !group.is_empty() {
        bounds.clear();
        for f in group {
            bounds.push(f.feet);
            bounds.push(f.head());
        }
        if let Some(f) = framing(&bounds, 0.) {
            b = f.centre;
        }
    }
    let mut establishing = bounds.clone();
    establishing.extend([point(actor, 0.36), actor.head()]);
    let between = |t: f32| std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t);
    if let Some(tip) = staff_focus {
        establishing.push(tip);
    }
    let mut safe = room.frame.clone();
    safe.left = safe.left.max(0.075);
    safe.right = safe.right.min(0.89);
    safe.top = safe.top.max(0.175);
    safe.bottom = safe.bottom.min(0.82);
    let mut best = None;
    let wide = group.len() >= 4;
    let leans = if wide {
        // Look past the launching shoulder into the formation. A reverse
        // angle backs the lens into the wall behind the defenders.
        [0.89, 0.74, 1.04, 1.18, 0.61]
    } else if staff_focus.is_some() {
        [-0.48, -0.66, -0.22, 0.06, 0.29]
    } else {
        [0.83, 0.62, 1.02, 0.40, 0.20]
    };
    // Elevated three-quarter mid-wide for dense area casts so defenders and
    // the detonation ring stay readable instead of shrinking into a drone view.
    let pitches = if wide {
        [0.34, 0.40, 0.46, 0.50]
    } else {
        [take.pitch, 0.26, 0.34, 0.44]
    };
    let mut projected = Vec::with_capacity(group.len());
    for lean in leans {
        for pitch in pitches {
            let yaw = heading - side * (std::f32::consts::FRAC_PI_2 + lean);
            let view = (take.opening_fov(0.), aspect);
            let mut opening = Pose {
                // Move the caster towards the leading third on a wide
                // crossing. Holding dead space behind the caster often
                // brings the near side of a building into the foreground.
                target: between(if wide { 0.69 } else { 0.39 }),
                distance_m: 1.,
                yaw,
                pitch,
            };
            let actor_share = if staff_focus.is_some() { 0.56 } else { 0.83 };
            opening.distance_m = fit_points(&establishing, &opening, view, &safe)
                .max(sized(&actor, opening, view, actor_share).distance_m);
            let start = placed(opening, view, &safe);
            for push in if wide {
                [1., 0.84, 0.65]
            } else {
                [1., 0.64, 0.30]
            } {
                let view = (take.fov, aspect);
                let mut end = Pose {
                    target: between(0.96),
                    yaw: yaw - side * if wide { 0.38 } else { take.arc },
                    pitch: if wide {
                        (pitch - 0.085).max(0.30)
                    } else {
                        (pitch - 0.077).max(0.11)
                    },
                    distance_m: 1.,
                };
                end.distance_m = fit_points(&bounds, &end, view, &safe)
                    .max(sized(&target, end, view, if wide { 0.77 } else { 0.675 }).distance_m)
                    .max(2.18);
                let end = Take::travel(start, placed(end, view, &safe), push);
                let mut collision = 0;
                let mut obstructed = 0;
                let mut cropped = 0;
                let mut clutter = 0;
                let mut background = 0;
                for step in 0..=8 {
                    let t = step as f32 / 8.;
                    let p = Take::travel(start, end, t);
                    let eye = p.eye();
                    let view = (take.opening_fov(t), aspect);
                    collision += usize::from(
                        eye[1] < room.lowest_eye_m
                            || room.scenery.covers(eye)
                            || nearest_m(&actor, eye) < 1.1
                            || nearest_m(&target, eye) < 1.1
                            || bystanders.iter().any(|other| nearest_m(other, eye) < 1.1)
                            || staff_focus.is_some_and(|tip| {
                                let d = [eye[0] - tip[0], eye[1] - tip[1], eye[2] - tip[2]];
                                d[0] * d[0] + d[1] * d[1] + d[2] * d[2] < 1.21
                            }),
                    );
                    obstructed += usize::from(
                        room.scenery.blocks(eye, b, &|_| false)
                            || room.scenery.blocks(eye, target.head(), &|_| false)
                            || (step == 0 && room.scenery.blocks(eye, a, &|_| false))
                            || (!bystanders.is_empty()
                                && (hidden_share(&target, bystanders, &p, view) > 0.08
                                    || (step == 0
                                        && hidden_share(&actor, bystanders, &p, view) > 0.08))),
                    );
                    let outside = |point| {
                        p.project(point, view.0, aspect).is_none_or(|[x, y]| {
                            let (u, v) = (0.5 + 0.5 * x, 0.5 - 0.5 * y);
                            u < safe.left
                                || u > safe.right
                                || v < 0.125
                                || v > 0.91
                                || safe
                                    .avoid
                                    .iter()
                                    .any(|r| u >= r[0] && u <= r[2] && v >= r[1] && v <= r[3])
                        })
                    };
                    cropped += usize::from(
                        outside(b)
                            || bounds.iter().any(|&v| outside(v))
                            || outside(target.head())
                            || (step == 0 && (outside(a) || outside(actor.head())))
                            || hidden_share(&target, &[actor], &p, view) > 0.12,
                    );
                    if group.len() > 1 {
                        // Project each figure once per sample rather than once
                        // per pair as the formation crowds the lens.
                        projected.clear();
                        projected.extend(group.iter().filter_map(|f| screen_box(f, &p, view)));
                        cropped += projected
                            .iter()
                            .filter(|under| {
                                projected.iter().any(|over| under.covered_by(over) > 0.24)
                            })
                            .count();
                        if step % 4 == 0 {
                            background += room.scenery.off_grid(p, view);
                        }
                    }
                    clutter += room.scenery.edges(p, view);
                }
                let spread = |p: Pose| {
                    let x = |v| p.project(v, take.fov, aspect).map_or(0., |q| q[0]);
                    (x(a) - x(b)).abs()
                };
                // A reverse view along the staff merges it with the head.
                // Favour enough projected lead that the fire reads beyond the
                // leading shoulder, and preserve the previous screen direction.
                let tip_penalty = staff_focus.map_or(0, |tip| {
                    let x = |v| {
                        start
                            .project(v, take.opening_fov(0.), aspect)
                            .map_or(0., |q| q[0])
                    };
                    let lead = (x(tip) - x(actor.head())) * side;
                    ((0.091 - lead).max(0.) * 1000.) as usize
                });
                let cost = (
                    collision,
                    cropped,
                    obstructed,
                    tip_penalty
                        + background / 4
                        + if wide {
                            // Prefer a clear flight across the width of the TV.
                            // The previous lens determines left-to-right motion.
                            ((0.86 - spread(start)).max(0.) * 112.) as usize
                        } else {
                            0
                        },
                    (100. * (0.74 - spread(start)).max(0.)
                        + 30. * (lean - leans[0]).abs()
                        + 45. * (1. - push)
                        + 55. * (pitch - take.pitch).abs()) as usize
                        + clutter * 2,
                );
                if best.is_none_or(|(k, _, _)| cost < k) {
                    best = Some((cost, start, end));
                }
            }
        }
    }
    let (_, start, end) = best.expect("fixed set of spell cameras");
    (start, end)
}

/// Body and actual facing at the instant the close shot is chosen.
#[derive(Default, Clone, Copy)]
pub struct Receiver {
    pub quadruped: bool,
    pub heading: Option<f32>,
}

impl Coverage {
    pub fn burst(
        pair: [Figure; 2],
        group: &[Figure],
        from_yaw: f32,
        aspect: f32,
        room: &Room,
        staff_focus: Option<[f32; 3]>,
    ) -> (Pose, Pose) {
        spell_pass(
            group,
            &[],
            staff_focus,
            pair[0],
            pair[1],
            from_yaw,
            aspect,
            room,
        )
    }
    /// Wait long enough after release to see the launched prop clear the
    /// hand. The second camera catches the last part of the flight and holds.
    pub fn at(release_ms: f64, arrival_ms: f64, now_ms: f64) -> Self {
        let cut = release_ms + (arrival_ms - release_ms).clamp(0., 520.) * 0.485;
        if now_ms < cut {
            Self::Draw
        } else {
            Self::Receive
        }
    }

    /// At TV distance a physical projectile becomes subpixel in a full-field shot.
    /// Travel beside it, holding the side of the original axis, then cut on impact.
    pub fn chase(pair: [Figure; 2], yaw_from: f32, at: [f32; 3], phase: f32) -> Pose {
        let [a, b] = pair;
        let dx = b.feet[0] - a.feet[0];
        let dz = b.feet[2] - a.feet[2];
        let heading = dx.atan2(dz);
        let side = if dx * yaw_from.cos() - dz * yaw_from.sin() < 0. {
            -1.
        } else {
            1.
        };
        let t = phase.clamp(0., 1.);
        let u = t * t * (3. - 2. * t);
        // Start near broadside to show the silhouette. Swing towards the
        // shoulder as the point overtakes the centre of the frame.
        // On a right-to-left flight the vanes are on the HUD side.
        let lead = if side < 0. {
            -0.24 - 0.42 * u
        } else {
            0.14 - 0.59 * u
        };
        Pose {
            target: [
                at[0] + heading.sin() * lead,
                at[1],
                at[2] + heading.cos() * lead,
            ],
            yaw: heading - side * (1.72 + 0.57 * u),
            // Keep the ground streaming behind the arrow, even at the
            // edge of a scan. The rising angle leads into the high reverse.
            pitch: 0.49 + 0.18 * u,
            distance_m: 3.28 + 0.68 * u,
        }
    }

    /// Leave enough frames on the incoming side to see contact and the
    /// actual damage throw. Keep the first half of even a short shot in profile.
    pub fn reverse_lead(release: f64, impact: f64) -> f64 {
        ((impact - release) * 0.46).clamp(0., 305.)
    }

    /// Plan against the first point visible in the reverse. Fitting anew each
    /// frame would pin the tip to the edge, then whip the lens at contact.
    /// Continue the push through the recoil and close the zoom gradually.
    pub fn receive_move(
        pose: Pose,
        entry: [f32; 3],
        fov: f32,
        aspect: f32,
        elapsed: f64,
        lead: f64,
    ) -> (Pose, f32) {
        let t = (elapsed / (lead.max(0.) + 510.)).clamp(0., 1.) as f32;
        let u = t * t * (3. - 2. * t);
        let wide = 2. * ((fov * 0.5).tan() * 1.27).atan();
        let start = Self::admit(pose, entry, wide, aspect);
        (Take::travel(start, pose, u), wide + (fov - wide) * u)
    }

    /// Dolly out and pan just enough to admit the incoming point.
    /// Work in the lens plane so irregular elevations and both sides of the
    /// established axis obey the same margins.
    pub fn admit(mut pose: Pose, tip: [f32; 3], fov: f32, aspect: f32) -> Pose {
        let (right, up, forward) = pose.basis();
        let eye = pose.eye();
        let v = std::array::from_fn(|i| tip[i] - eye[i]);
        let d = dot(v, forward);
        let tan = (fov * 0.5).tan();
        let bound = [tan * aspect * 0.63, tan * 0.58];
        let shift = |offset: f32, limit: f32| {
            let excess = (offset.abs() - d.max(0.) * limit * 0.54).max(0.);
            offset.signum() * 0.55 * excess * excess / (excess + 0.22)
        };
        let x = dot(v, right);
        let y = dot(v, up);
        let pan = shift(x, bound[0]);
        let tilt = shift(y, bound[1]);
        let depth = ((x - pan).abs() / bound[0]).max((y - tilt).abs() / bound[1]);
        // Roll smoothly through the boundary of the settled composition.
        let extra = depth - d;
        if extra > -0.7 {
            pose.distance_m += if extra > 0.7 {
                extra
            } else {
                (extra + 0.7).powi(2) / 2.8
            };
        }
        pose.target = std::array::from_fn(|i| pose.target[i] + right[i] * pan + up[i] * tilt);
        pose
    }

    /// Travelling spells keep the crossing and reaction in one move.
    /// On a narrow screen the close reverse keeps faces legible.
    pub fn projectile(release: f64, impact: f64, now: f64, continuous: bool, aspect: f32) -> Self {
        if continuous && aspect >= 1.2 && impact > release {
            // Hold the launch for three frames on long flights. Short
            // throws need the wider angle earlier to catch the arrival.
            let departure = ((impact - release) * 0.20).clamp(0., 108.);
            if now < release + departure {
                Self::Draw
            } else {
                Self::Pass
            }
        } else {
            Self::at(release, impact, now)
        }
    }

    pub fn take(self) -> Take {
        let (name, mm, aperture, pitch, arc, duration_ms) = match self {
            Self::Pass => ("pass", 39., 4.0, 0.18, 0.20, 1750.),
            Self::Draw => ("draw", 72., 1.9, 0.175, 0.15, 1330.),
            Self::Bow => ("draw", 64., 2.2, 0.145, 0.11, 1420.),
            Self::BowReturn => ("draw", 82., 2.0, 0.22, -0.14, 1210.),
            Self::Receive => ("receive", 56., 2.2, 0.24, -0.13, 1300.),
        };
        Take {
            name,
            fov: 2. * (10.125_f32 / mm).atan(),
            aperture,
            pitch,
            turn: 0.,
            arc,
            approach: 0.085,
            duration_ms,
        }
    }

    pub fn figure(self, actor: Figure, target: Figure) -> Figure {
        match self {
            Self::Draw | Self::Bow | Self::BowReturn => actor,
            Self::Pass | Self::Receive => target,
        }
    }

    /// Frame the upper body, leaving space for hands and the incoming or
    /// departing projectile. Evaluate the full move, including bystander
    /// occlusion, rather than only testing its final framing.
    pub fn compose(
        self,
        pair: [Figure; 2],
        extras: &[Figure],
        from_yaw: f32,
        aspect: f32,
        room: &Room,
        receiver: Receiver,
    ) -> (Pose, Pose) {
        let [actor, target] = pair;
        if self == Self::Pass {
            return spell_pass(&[], extras, None, actor, target, from_yaw, aspect, room);
        }
        let primary = self.figure(actor, target);
        let secondary = self.figure(target, actor);
        let mut others = extras.to_vec();
        others.push(secondary);
        let take = self.take();
        let view = (take.fov, aspect);
        let dx = target.feet[0] - actor.feet[0];
        let dz = target.feet[2] - actor.feet[2];
        let heading = dx.atan2(dz);
        let side = if dx * from_yaw.cos() - dz * from_yaw.sin() < 0. {
            -1.
        } else {
            1.
        };
        // The draw is the establishing cut. If a defender faces almost
        // straight away from that side, establish on the other side now
        // so the reverse can see their face without flipping the arrow.
        let side = if matches!(self, Self::Bow | Self::BowReturn)
            && receiver.heading.is_some_and(|az| {
                (az - (heading - side * std::f32::consts::FRAC_PI_2)).cos() < -0.47
            }) {
            -side
        } else {
            side
        };
        let along = [heading.sin(), 0., heading.cos()];
        let bow = matches!(self, Self::Bow | Self::BowReturn);
        let draw = self == Self::Draw || bow;
        let animal = receiver.quadruped && !draw;
        let sign = if draw { 1. } else { -1. };
        let h = primary.height_m;
        let mut point = primary.feet;
        point[1] += h * if bow {
            0.813
        } else if draw {
            0.78
        } else if animal {
            0.51
        } else {
            0.56
        };
        for axis in [0, 2] {
            point[axis] += along[axis]
                * sign
                * h
                * if animal {
                    0.04
                } else if bow {
                    0.22
                } else {
                    0.14
                };
        }
        let mut safe = room.frame.clone();
        safe.top = safe.top.max(0.175);
        safe.bottom = safe.bottom.min(0.88);
        if animal {
            // Keep paws and the full muzzle above the lower-left result card.
            safe.left = safe.left.max(0.10);
            safe.bottom = safe.bottom.min(0.77);
        } else if draw {
            // Keep archers and ranged casters clear of the lower-left attack card and left edge.
            safe.left = safe.left.max(0.12);
            safe.bottom = safe.bottom.min(0.80);
        }
        let mut best = None;
        // The eye stays ahead of the draw hand. Show the face on long shots,
        // and read the full arm silhouette in profile at closer range.
        let angles = if self == Self::BowReturn {
            [-0.53, -0.47, -0.60, -0.40, -0.36, -0.32, -0.25]
        } else if bow {
            // A slight front three-quarter profile separates the draw
            // hand from the grip. Never foreshorten along the shaft.
            [-0.15, -0.09, -0.21, -0.04, -0.26, -0.30, -0.34]
        } else if draw && dx.hypot(dz) > 4.6 {
            [-0.49, -0.56, -0.68, -0.74, -0.46, -0.40, -0.34]
        } else if draw {
            [-0.31, -0.36, -0.22, -0.18, -0.13, -0.26, -0.39]
        } else if animal {
            // Look obliquely into the chest. Pure profile stacks the legs
            // on top of one another and hides the arrow behind the snout.
            [-0.53, -0.61, -0.45, -0.68, -0.39, -0.73, -0.34]
        } else {
            // Prefer a readable profile or front three-quarter view of
            // the reacting face to the back of the target's head.
            [-0.36, -0.60, 0.24, 0.55, -0.92, 0.92, -0.12]
        };
        for (rank, turn) in angles.into_iter().enumerate() {
            // Preserve the projectile's direction across the cut.
            let yaw = heading - side * (std::f32::consts::FRAC_PI_2 + sign * turn);
            for lift in if draw {
                [0., 0.09, 0.23]
            } else if animal {
                [-0.065, 0., 0.085]
            } else {
                [0., 0.08, 0.16]
            } {
                let base = Pose {
                    target: point,
                    yaw,
                    pitch: take.pitch + lift,
                    distance_m: 1.,
                };
                let mut pose = sized(
                    &primary,
                    base,
                    view,
                    if bow {
                        0.844
                    } else if draw {
                        1.03
                    } else {
                        0.68
                    },
                );
                let hand = std::array::from_fn(|i| point[i] + along[i] * sign * 0.30 * h);
                let mut hip = primary.feet;
                if draw {
                    hip[1] += 0.49 * h;
                }
                let mut fit = fit_points(&[hip, primary.head(), hand], &base, view, &safe);
                if bow {
                    let mut tip = point;
                    let mut elbow = point;
                    for axis in [0, 2] {
                        tip[axis] += along[axis] * (0.87 - 0.22 * h);
                        elbow[axis] -= along[axis] * h * 0.48;
                    }
                    fit = fit.max(fit_points(&[elbow, tip], &base, view, &safe));
                }
                if animal {
                    // Sample across the horizontal body, including near and far
                    // paws. Fitting just the vertical spine cuts off the tail.
                    let body = [
                        (-0.88, 0.35),
                        (-0.42, 0.),
                        (0.41, 0.),
                        (0.54, 1.),
                        (0.82, 0.69),
                    ];
                    let points = body.map(|(forward, up)| {
                        [
                            primary.feet[0] - along[0] * forward * h,
                            primary.feet[1] + up * h,
                            primary.feet[2] - along[2] * forward * h,
                        ]
                    });
                    fit = fit.max(fit_points(&points, &base, view, &safe));
                }
                pose.distance_m = pose.distance_m.max(fit).max(2.12);
                let end = placed(pose, view, &safe);
                for amount in [1., -0.75, 0.] {
                    let start = Pose {
                        yaw: end.yaw + take.arc * amount * side,
                        pitch: end.pitch + 0.047 * amount.abs(),
                        distance_m: end.distance_m * (1. + take.approach * amount.abs()),
                        ..end
                    };
                    let mut collision = false;
                    let mut hidden = false;
                    let mut blocked = false;
                    let mut masked = 0.;
                    let mut intrusion = 0;
                    for t in [0., 0.5, 1.] {
                        let p = Take::travel(start, end, t);
                        let eye = p.eye();
                        collision |= room.scenery.covers(eye)
                            || eye[1] < room.lowest_eye_m
                            || others.iter().any(|f| nearest_m(f, eye) < 1.1);
                        blocked |= room.scenery.blocks(eye, point, &|_| false)
                            || room.scenery.blocks(eye, primary.head(), &|_| false);
                        let centre = p.project(primary.head(), view.0, view.1);
                        hidden |= centre.is_none_or(|[x, y]| {
                            let (u, v) = (x * 0.5 + 0.5, 0.5 - y * 0.5);
                            u < safe.left || u > safe.right || v < 0.12 || v > 0.6
                        });
                        masked = f32::max(masked, hidden_share(&primary, &others, &p, view));
                        intrusion += room.scenery.edges(p, view);
                    }
                    // On a reverse the defender can still be watching someone
                    // else. Choose a visible cheek without crossing the action axis.
                    let facing = receiver
                        .heading
                        .filter(|_| !draw && !animal)
                        .map_or(1., |az| (az - start.yaw).cos().min((az - end.yaw).cos()));
                    let key = (
                        collision,
                        hidden,
                        masked > 0.10,
                        blocked,
                        room.scenery.off_grid(end, view) / 6
                            + ((0.50 - facing).max(0.) * 65.) as usize
                            + intrusion * 5
                            + room.scenery.backdrop(end) * 5
                            + (masked * 80.) as usize
                            + rank * 2
                            + ((lift + if animal { 0.065 } else { 0. }) * 90.) as usize
                            + usize::from(amount == 0.0) * 3,
                    );
                    if best.is_none_or(|(old, _, _)| key < old) {
                        best = Some((key, start, end));
                    }
                }
            }
        }
        let (_, start, end) = best.expect("coverage evaluates both ends");
        (start, end)
    }
}
