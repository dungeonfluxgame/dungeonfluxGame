//! Synthesized defensive moves, evasions, hit reactions, falls, and get-up keyframes.
use super::stance::{
    Keys, L, LYING_HIPS_HEIGHT, R, add_both_legs, arm, both_arms, collapse_keys, couple_off_hand,
    lift_foot, set_both_legs, shift_over, supine, unit_dir_xz,
};
use crate::synth::DefenseStyle;
use crate::synth::params::{
    Arm, FOOT_FLATTEN, HEAD_PITCH, HEAD_ROLL, HIPS_FORWARD, HIPS_PITCH, HIPS_SIDE, HIPS_YAW, Leg,
    Params, SIDES, SPINE_PITCH, SPINE_ROLL, SPINE_YAW,
};

pub(super) fn defense_id(style: DefenseStyle) -> &'static str {
    match style {
        DefenseStyle::Parry => "synth.parry",
        DefenseStyle::ShieldBlock => "synth.shield_block",
        DefenseStyle::SidestepDodge => "synth.sidestep_dodge",
        DefenseStyle::DirectionalFlinch { .. } => "synth.directional_flinch",
        DefenseStyle::Collapse => "synth.collapse",
        DefenseStyle::GetUpFromProne => "synth.get_up_from_prone",
        DefenseStyle::VictoryCelebrate => "synth.victory_celebrate",
        DefenseStyle::TwoHandParry => "synth.two_hand_parry",
        DefenseStyle::Duck => "synth.duck",
        DefenseStyle::Backstep => "synth.backstep",
        DefenseStyle::RollDodge => "synth.roll_dodge",
        DefenseStyle::Brace => "synth.brace",
        DefenseStyle::HeavyStagger { .. } => "synth.heavy_stagger",
        DefenseStyle::Knockdown => "synth.knockdown",
        DefenseStyle::GetUpFromBack => "synth.get_up_from_back",
    }
}

/// A defense's or reaction's keys, key-moment share and duration in seconds at medium weight.
pub(super) fn defense(style: DefenseStyle, guard: &Params) -> Keys {
    match style {
        DefenseStyle::Parry => {
            let mut parry = *guard;
            parry.set(SPINE_YAW, 14.0);
            arm(&mut parry, R, 82.0, 72.0, 32.0, 70.0);
            let mut beat = parry;
            beat.add_arm(R, Arm::Across, 8.0);
            let keys = vec![(0.0, *guard), (0.35, parry), (0.55, beat), (1.0, *guard)];
            (keys, 0.35, 0.8)
        }
        DefenseStyle::ShieldBlock => {
            let mut block = *guard;
            block.set(SPINE_PITCH, 8.0);
            arm(&mut block, L, 72.0, 78.0, 30.0, 100.0);
            add_both_legs(&mut block, 10.0, 18.0);
            let mut braced = block;
            braced.add(SPINE_PITCH, 3.0);
            let keys = vec![(0.0, *guard), (0.3, block), (0.7, braced), (1.0, *guard)];
            (keys, 0.3, 1.0)
        }
        DefenseStyle::SidestepDodge => {
            // The lead foot steps out to the side and the body goes over it; the rear foot
            // stays planted, and the lead foot steps back in.
            let mut dodge = *guard;
            shift_over(&mut dodge, R, 0.25, 0.0);
            dodge.set(SPINE_ROLL, -10.0);
            dodge.add_leg(L, Leg::Abduct, 4.0);
            dodge.add_leg(L, Leg::Knee, 25.0);
            dodge.add_leg(L, Leg::Thigh, 12.0);
            let stepping = |share: f32| {
                let mut params = guard.lerp(&dodge, share);
                lift_foot(&mut params, L);
                params
            };
            let keys = vec![
                (0.0, *guard),
                (0.16, stepping(0.4)),
                (0.35, dodge),
                (0.6, dodge),
                (0.8, stepping(0.45)),
                (1.0, *guard),
            ];
            (keys, 0.35, 0.9)
        }
        DefenseStyle::DirectionalFlinch { dir_xz } => {
            let (x, z) = unit_dir_xz(dir_xz);
            let mut flinch = *guard;
            flinch.add(SPINE_PITCH, 18.0 * z);
            flinch.add(SPINE_ROLL, -18.0 * x);
            flinch.add(HEAD_PITCH, 14.0 * z);
            flinch.add(HEAD_ROLL, -14.0 * x);
            flinch.add(HIPS_SIDE, 0.05 * x);
            flinch.add(HIPS_FORWARD, 0.05 * z);
            for side in SIDES {
                flinch.add_arm(side, Arm::Elbow, 20.0);
                flinch.add_arm(side, Arm::Down, -8.0);
            }
            let mut recoil = *guard;
            recoil.add(SPINE_PITCH, 6.0 * z);
            recoil.add(SPINE_ROLL, -6.0 * x);
            let keys = vec![(0.0, *guard), (0.18, flinch), (0.5, recoil), (1.0, *guard)];
            (keys, 0.18, 0.7)
        }
        DefenseStyle::Collapse => {
            let (kneel, fall, prone) = collapse_keys(guard);
            let keys = vec![(0.0, *guard), (0.3, kneel), (0.62, fall), (1.0, prone)];
            (keys, 0.9, 1.6)
        }
        DefenseStyle::GetUpFromProne => {
            let (kneel, _, prone) = collapse_keys(guard);
            let mut push = prone;
            push.set(HIPS_PITCH, 55.0);
            push.set(SPINE_PITCH, 18.0);
            push.set(HEAD_PITCH, -10.0);
            push.set(FOOT_FLATTEN, 0.5);
            set_both_legs(&mut push, 70.0, 100.0);
            both_arms(&mut push, 85.0, 80.0, 0.0, 10.0);
            for side in SIDES {
                push.set_leg(side, Leg::Foot, 0.0);
            }
            let mut rise = kneel;
            rise.set_leg(L, Leg::Thigh, 75.0);
            rise.set_leg(L, Leg::Knee, 90.0);
            let keys = vec![(0.0, prone), (0.3, push), (0.62, rise), (1.0, *guard)];
            (keys, 0.62, 2.0)
        }
        DefenseStyle::VictoryCelebrate => {
            let mut raise = *guard;
            raise.set(SPINE_PITCH, -8.0);
            raise.set(HEAD_PITCH, -15.0);
            raise.set(HIPS_YAW, 0.0);
            raise.set(SPINE_YAW, 0.0);
            arm(&mut raise, R, 88.0, 160.0, -10.0, 20.0);
            arm(&mut raise, L, 60.0, 50.0, 10.0, 110.0);
            let mut pump = raise;
            pump.add_arm(R, Arm::Elbow, 30.0);
            pump.add_arm(R, Arm::Forward, -12.0);
            pump.add(SPINE_PITCH, 4.0);
            let keys = vec![
                (0.0, *guard),
                (0.25, raise),
                (0.45, pump),
                (0.65, raise),
                (1.0, *guard),
            ];
            (keys, 0.25, 2.0)
        }
        DefenseStyle::TwoHandParry => {
            let mut parry = *guard;
            parry.set(SPINE_PITCH, -4.0);
            parry.set(SPINE_YAW, 8.0);
            arm(&mut parry, R, 80.0, 108.0, 18.0, 88.0);
            couple_off_hand(&mut parry);
            add_both_legs(&mut parry, 8.0, 14.0);
            let mut beat = parry;
            beat.add(SPINE_PITCH, 5.0);
            beat.add_arm(R, Arm::Forward, -8.0);
            beat.add_arm(L, Arm::Forward, -8.0);
            let keys = vec![(0.0, *guard), (0.32, parry), (0.54, beat), (1.0, *guard)];
            (keys, 0.32, 0.85)
        }
        DefenseStyle::Duck => {
            let mut duck = *guard;
            duck.set(SPINE_PITCH, 30.0);
            duck.set(HEAD_PITCH, 18.0);
            add_both_legs(&mut duck, 55.0, 95.0);
            both_arms(&mut duck, 52.0, 78.0, 28.0, 128.0);
            let mut low = duck;
            low.add(SPINE_PITCH, 4.0);
            let keys = vec![(0.0, *guard), (0.3, duck), (0.55, low), (1.0, *guard)];
            (keys, 0.3, 0.9)
        }
        DefenseStyle::Backstep => {
            // The rear foot steps back and the body goes back over it; the lead foot stays
            // planted, and the rear foot steps in again.
            let mut back = *guard;
            shift_over(&mut back, L, 0.0, -0.2);
            back.set(SPINE_PITCH, -6.0);
            back.set_leg(R, Leg::Thigh, -24.0);
            back.set_leg(R, Leg::Knee, 10.0);
            arm(&mut back, R, 64.0, 48.0, 16.0, 98.0);
            if !guard.holds_grip() {
                arm(&mut back, L, 64.0, 50.0, 18.0, 102.0);
            }
            let mut set = back;
            set.set(SPINE_PITCH, 2.0);
            set.set_leg(R, Leg::Knee, 26.0);
            let stepping = |share: f32| {
                let mut params = guard.lerp(&back, share);
                lift_foot(&mut params, R);
                params
            };
            let keys = vec![
                (0.0, *guard),
                (0.15, stepping(0.45)),
                (0.3, back),
                (0.55, set),
                (0.8, stepping(0.5)),
                (1.0, *guard),
            ];
            (keys, 0.3, 0.95)
        }
        DefenseStyle::RollDodge => {
            // A tight roll forward over the shoulders, landing low and springing back to the
            // guard. The hips turn once all the way round. It is played nearly in place: the
            // caller carries the figure over the ground it covers.
            let mut dive = *guard;
            dive.set(HIPS_YAW, 0.0);
            dive.set(SPINE_YAW, 0.0);
            dive.set(HIPS_PITCH, 50.0);
            dive.set(HIPS_FORWARD, 0.1);
            dive.set(SPINE_PITCH, 30.0);
            dive.set(HEAD_PITCH, 30.0);
            dive.set(FOOT_FLATTEN, 0.5);
            set_both_legs(&mut dive, 100.0, 120.0);
            both_arms(&mut dive, 80.0, 110.0, 10.0, 40.0);
            // Hands down and head tucked as the hips come over.
            let mut tuck = dive;
            tuck.set(HIPS_PITCH, 112.0);
            tuck.set(HIPS_FORWARD, 0.15);
            tuck.set(SPINE_PITCH, 44.0);
            tuck.set(HEAD_PITCH, 40.0);
            both_arms(&mut tuck, 70.0, 60.0, 20.0, 110.0);
            tuck.set_hips_height(0.62);
            let mut over = dive;
            over.set(HIPS_PITCH, 180.0);
            over.set(HIPS_FORWARD, 0.2);
            over.set(SPINE_PITCH, 50.0);
            over.set(HEAD_PITCH, 40.0);
            over.set(FOOT_FLATTEN, 0.0);
            set_both_legs(&mut over, 115.0, 130.0);
            both_arms(&mut over, 70.0, 60.0, 20.0, 110.0);
            over.set_hips_height(0.5);
            // Round onto the seat, the feet coming down under the knees.
            let mut round = over;
            round.set(HIPS_PITCH, 290.0);
            round.set(HIPS_FORWARD, 0.2);
            round.set(SPINE_PITCH, 40.0);
            round.set(FOOT_FLATTEN, 1.0);
            set_both_legs(&mut round, 80.0, 130.0);
            round.stand_on_feet();
            let mut land = *guard;
            land.set(HIPS_YAW, 0.0);
            land.set(SPINE_YAW, 0.0);
            land.set(HIPS_PITCH, 378.0);
            land.set(HIPS_FORWARD, 0.14);
            land.set(SPINE_PITCH, 24.0);
            set_both_legs(&mut land, 100.0, 125.0);
            both_arms(&mut land, 70.0, 55.0, 12.0, 60.0);
            let mut rise = *guard;
            rise.set(HIPS_PITCH, 366.0);
            rise.set(HIPS_FORWARD, 0.06);
            rise.set(SPINE_PITCH, 12.0);
            add_both_legs(&mut rise, 30.0, 50.0);
            let mut end = *guard;
            end.set(HIPS_PITCH, 360.0);
            let keys = vec![
                (0.0, *guard),
                (0.14, dive),
                (0.24, tuck),
                (0.34, over),
                (0.48, round),
                (0.6, land),
                (0.8, rise),
                (1.0, end),
            ];
            // Its key moment is the landing: back on the feet.
            (keys, 0.6, 1.6)
        }
        DefenseStyle::Brace => {
            let mut brace = *guard;
            brace.set(SPINE_PITCH, 14.0);
            brace.set(HEAD_PITCH, 4.0);
            add_both_legs(&mut brace, 16.0, 32.0);
            for side in SIDES {
                brace.add_leg(side, Leg::Abduct, 6.0);
            }
            arm(&mut brace, R, 68.0, 52.0, 20.0, 98.0);
            // A weapon held in both hands stays there, across the body.
            if !guard.holds_grip() {
                arm(&mut brace, L, 66.0, 56.0, 24.0, 102.0);
            }
            let mut hit = brace;
            hit.add(SPINE_PITCH, -6.0);
            hit.add(HIPS_FORWARD, -0.03);
            let keys = vec![
                (0.0, *guard),
                (0.28, brace),
                (0.5, hit),
                (0.68, brace),
                (1.0, *guard),
            ];
            (keys, 0.5, 1.2)
        }
        DefenseStyle::HeavyStagger { dir_xz } => {
            let (x, z) = unit_dir_xz(dir_xz);
            // The foot on the side the body is pushed to catches it; the other stays planted.
            let catching = if x + z > 0.0 { L } else { R };
            let planted = if catching == L { R } else { L };
            let outward = if catching == L { x } else { -x };
            // The blow folds the body away from it...
            let mut reel = *guard;
            reel.add(SPINE_PITCH, 30.0 * z);
            reel.add(SPINE_ROLL, -28.0 * x);
            reel.add(HEAD_PITCH, 22.0 * z);
            reel.add(HEAD_ROLL, -20.0 * x);
            shift_over(&mut reel, planted, 0.05 * x, 0.05 * z);
            add_both_legs(&mut reel, 7.0, 14.0);
            for side in SIDES {
                reel.add_arm(side, Arm::Down, -22.0);
                reel.add_arm(side, Arm::Elbow, -12.0);
            }
            // ...it catches itself on a step that way...
            let mut catch = *guard;
            shift_over(&mut catch, planted, 0.17 * x, 0.17 * z);
            catch.add(SPINE_PITCH, 12.0 * z + 8.0);
            catch.add(SPINE_ROLL, -10.0 * x);
            catch.add(HEAD_PITCH, 12.0);
            catch.add_leg(catching, Leg::Thigh, 16.0 * z + 10.0);
            catch.add_leg(catching, Leg::Abduct, 14.0 * outward);
            catch.add_leg(catching, Leg::Knee, 28.0);
            catch.add_leg(planted, Leg::Knee, 10.0);
            for side in SIDES {
                catch.add_arm(side, Arm::Down, -12.0);
            }
            // ...and comes back over its feet.
            let mut gather = *guard;
            shift_over(&mut gather, planted, 0.08 * x, 0.08 * z);
            gather.add(SPINE_PITCH, 8.0);
            gather.add_leg(catching, Leg::Thigh, 8.0 * z);
            gather.add_leg(catching, Leg::Abduct, 7.0 * outward);
            lift_foot(&mut gather, catching);
            let mut stepping = reel.lerp(&catch, 0.5);
            lift_foot(&mut stepping, catching);
            let keys = vec![
                (0.0, *guard),
                (0.14, reel),
                (0.26, stepping),
                (0.42, catch),
                (0.62, catch),
                (0.8, gather),
                (1.0, *guard),
            ];
            (keys, 0.14, 1.3)
        }
        DefenseStyle::Knockdown => {
            let mut reel = *guard;
            reel.set(SPINE_PITCH, -18.0);
            reel.set(HEAD_PITCH, -10.0);
            reel.set(HIPS_FORWARD, -0.08);
            both_arms(&mut reel, 60.0, 55.0, -10.0, 40.0);
            for side in SIDES {
                reel.add_leg(side, Leg::Knee, 16.0);
            }
            // The knees give way under the body going back...
            let mut buckle = reel;
            buckle.set(HIPS_YAW, 0.0);
            buckle.set(SPINE_YAW, 0.0);
            buckle.set(HIPS_PITCH, -12.0);
            buckle.set(HIPS_FORWARD, -0.2);
            buckle.set(SPINE_PITCH, 6.0);
            buckle.set(HEAD_PITCH, 10.0);
            set_both_legs(&mut buckle, 80.0, 110.0);
            both_arms(&mut buckle, 62.0, 20.0, -10.0, 30.0);
            let rest = supine();
            // ...it sits down hard, the hands thrown back to break the fall...
            let mut sit = rest;
            sit.stand_on_feet();
            sit.set(HIPS_PITCH, -40.0);
            sit.set(HIPS_FORWARD, -0.36);
            sit.set(SPINE_PITCH, 22.0);
            sit.set(HEAD_PITCH, 20.0);
            sit.set(FOOT_FLATTEN, 1.0);
            set_both_legs(&mut sit, 115.0, 146.0);
            both_arms(&mut sit, 62.0, -32.0, 0.0, 18.0);
            for side in SIDES {
                sit.set_leg(side, Leg::Foot, 0.0);
            }
            // ...and the back comes down as the feet kick up.
            let mut land = rest;
            land.set(HIPS_PITCH, -80.0);
            land.set(SPINE_PITCH, 8.0);
            land.set(HEAD_PITCH, 12.0);
            set_both_legs(&mut land, 25.0, 35.0);
            both_arms(&mut land, 50.0, -8.0, 0.0, 25.0);
            land.set_hips_height(LYING_HIPS_HEIGHT);
            let keys = vec![
                (0.0, *guard),
                (0.14, reel),
                (0.32, buckle),
                (0.5, sit),
                (0.74, land),
                (1.0, rest),
            ];
            (keys, 0.74, 1.5)
        }
        DefenseStyle::GetUpFromBack => {
            let rest = supine();
            // Sitting up, the feet drawn in under the knees, the hands on the ground behind.
            let mut sit = rest;
            sit.stand_on_feet();
            sit.set(HIPS_PITCH, -35.0);
            sit.set(SPINE_PITCH, 28.0);
            sit.set(HEAD_PITCH, 14.0);
            sit.set(FOOT_FLATTEN, 1.0);
            set_both_legs(&mut sit, 115.0, 146.0);
            both_arms(&mut sit, 75.0, -30.0, 0.0, 15.0);
            for side in SIDES {
                sit.set_leg(side, Leg::Foot, 0.0);
            }
            // Rocked forward onto the feet in a deep squat.
            let mut squat = *guard;
            squat.set(HIPS_YAW, 0.0);
            squat.set(SPINE_YAW, 0.0);
            squat.set(HIPS_PITCH, 15.0);
            squat.set(HIPS_FORWARD, -0.12);
            squat.set(SPINE_PITCH, 25.0);
            set_both_legs(&mut squat, 110.0, 135.0);
            both_arms(&mut squat, 70.0, 50.0, 6.0, 30.0);
            let mut rise = *guard;
            rise.set(HIPS_PITCH, 8.0);
            rise.set(HIPS_FORWARD, -0.04);
            rise.set(SPINE_PITCH, 16.0);
            add_both_legs(&mut rise, 45.0, 70.0);
            let keys = vec![
                (0.0, rest),
                (0.26, sit),
                (0.52, squat),
                (0.76, rise),
                (1.0, *guard),
            ];
            (keys, 0.52, 2.2)
        }
    }
}
