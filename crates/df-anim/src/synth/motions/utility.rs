//! Synthesized non-combat utility actions: stabilize, drink potion, pick up, interact,
//! help point, search, and taunt.
use super::stance::{Keys, L, R, add_both_legs, arm, both_arms, lead_step};
use crate::synth::UtilityStyle;
use crate::synth::params::{
    Arm, HEAD_PITCH, HEAD_YAW, HIPS_YAW, Leg, Params, SIDES, SPINE_PITCH, SPINE_YAW,
};

pub(super) fn utility_id(style: UtilityStyle) -> &'static str {
    match style {
        UtilityStyle::Stabilize => "synth.stabilize",
        UtilityStyle::DrinkPotion => "synth.drink_potion",
        UtilityStyle::PickUp => "synth.pick_up",
        UtilityStyle::Interact => "synth.interact",
        UtilityStyle::HelpPoint => "synth.help_point",
        UtilityStyle::Search => "synth.search",
        UtilityStyle::Taunt => "synth.taunt",
    }
}

/// A utility move's keys, key-moment share and duration in seconds at medium weight.
pub(super) fn utility(style: UtilityStyle, guard: &Params) -> Keys {
    match style {
        UtilityStyle::Stabilize => {
            // Down on the rear knee, the lead foot planted.
            let mut kneel = *guard;
            kneel.set(HIPS_YAW, 0.0);
            kneel.set(SPINE_YAW, 0.0);
            kneel.set(SPINE_PITCH, 24.0);
            kneel.set(HEAD_PITCH, 22.0);
            kneel.set_leg(L, Leg::Thigh, 95.0);
            kneel.set_leg(L, Leg::Knee, 115.0);
            kneel.set_leg(R, Leg::Thigh, -8.0);
            kneel.set_leg(R, Leg::Knee, 115.0);
            kneel.set_leg(R, Leg::Foot, 30.0);
            arm(&mut kneel, R, 80.0, 55.0, 15.0, 25.0);
            arm(&mut kneel, L, 80.0, 50.0, 15.0, 30.0);
            let mut tend = kneel;
            tend.add(SPINE_PITCH, 5.0);
            tend.add_arm(R, Arm::Forward, 10.0);
            tend.add_arm(R, Arm::Elbow, 22.0);
            tend.add_arm(L, Arm::Elbow, -12.0);
            let keys = vec![
                (0.0, *guard),
                (0.22, kneel),
                (0.4, tend),
                (0.56, kneel),
                (0.72, tend),
                (1.0, *guard),
            ];
            (keys, 0.4, 2.8)
        }
        UtilityStyle::DrinkPotion => {
            let mut belt = *guard;
            belt.set(HEAD_PITCH, 12.0);
            arm(&mut belt, L, 78.0, 10.0, 20.0, 62.0);
            let mut drink = *guard;
            drink.set(SPINE_PITCH, -6.0);
            drink.set(HEAD_PITCH, -22.0);
            arm(&mut drink, L, 50.0, 70.0, 35.0, 140.0);
            let mut drain = drink;
            drain.add(HEAD_PITCH, -8.0);
            drain.add_arm(L, Arm::Forward, 10.0);
            let mut lower = *guard;
            arm(&mut lower, L, 70.0, 40.0, 20.0, 80.0);
            let keys = vec![
                (0.0, *guard),
                (0.2, belt),
                (0.44, drink),
                (0.64, drain),
                (0.82, lower),
                (1.0, *guard),
            ];
            (keys, 0.44, 1.9)
        }
        UtilityStyle::PickUp => {
            let mut crouch = *guard;
            crouch.set(SPINE_PITCH, 36.0);
            crouch.set(HEAD_PITCH, 10.0);
            crouch.set_leg(L, Leg::Thigh, 88.0);
            crouch.set_leg(L, Leg::Knee, 112.0);
            crouch.set_leg(R, Leg::Thigh, 62.0);
            crouch.set_leg(R, Leg::Knee, 118.0);
            arm(&mut crouch, R, 86.0, 46.0, 5.0, 8.0);
            arm(&mut crouch, L, 70.0, 40.0, 10.0, 60.0);
            let mut take = crouch;
            take.add_arm(R, Arm::Elbow, 26.0);
            take.add(SPINE_PITCH, -6.0);
            let keys = vec![(0.0, *guard), (0.38, crouch), (0.54, take), (1.0, *guard)];
            (keys, 0.38, 1.4)
        }
        UtilityStyle::Interact => {
            let mut reach = *guard;
            reach.set(SPINE_YAW, -12.0);
            arm(&mut reach, L, 84.0, 80.0, 5.0, 20.0);
            lead_step(&mut reach, 0.3);
            let mut pull = *guard;
            pull.set(SPINE_YAW, 4.0);
            arm(&mut pull, L, 72.0, 45.0, 10.0, 96.0);
            lead_step(&mut pull, 0.1);
            let keys = vec![(0.0, *guard), (0.34, reach), (0.6, pull), (1.0, *guard)];
            (keys, 0.34, 1.1)
        }
        UtilityStyle::HelpPoint => {
            let mut point = *guard;
            point.set(SPINE_YAW, -8.0);
            point.set(HEAD_YAW, -38.0);
            arm(&mut point, L, 88.0, 88.0, 0.0, 4.0);
            let mut mark = point;
            mark.set(HEAD_YAW, 0.0);
            mark.add_arm(L, Arm::Forward, 6.0);
            let mut nod = mark;
            nod.set(HEAD_PITCH, 10.0);
            nod.set(HEAD_YAW, -20.0);
            let keys = vec![
                (0.0, *guard),
                (0.28, point),
                (0.5, mark),
                (0.72, nod),
                (1.0, *guard),
            ];
            (keys, 0.28, 1.5)
        }
        UtilityStyle::Search => {
            let mut left = *guard;
            left.set(SPINE_YAW, 20.0);
            left.set(SPINE_PITCH, 8.0);
            left.set(HEAD_YAW, 55.0);
            let mut left_low = left;
            left_low.set(HEAD_PITCH, 16.0);
            left_low.add(SPINE_PITCH, 6.0);
            let mut right = *guard;
            right.set(SPINE_YAW, -24.0);
            right.set(SPINE_PITCH, 12.0);
            right.set(HEAD_YAW, -52.0);
            right.set(HEAD_PITCH, 14.0);
            let mut right_far = right;
            right_far.set(HEAD_PITCH, -6.0);
            right_far.add(HEAD_YAW, -8.0);
            let keys = vec![
                (0.0, *guard),
                (0.22, left),
                (0.42, left_low),
                (0.66, right),
                (0.84, right_far),
                (1.0, *guard),
            ];
            (keys, 0.42, 2.8)
        }
        UtilityStyle::Taunt => {
            let mut breath = *guard;
            breath.set(SPINE_PITCH, 10.0);
            both_arms(&mut breath, 65.0, 30.0, 15.0, 100.0);
            let mut roar = *guard;
            roar.set(HIPS_YAW, 0.0);
            roar.set(SPINE_YAW, 0.0);
            roar.set(SPINE_PITCH, -14.0);
            roar.set(HEAD_PITCH, -18.0);
            both_arms(&mut roar, 50.0, 40.0, -30.0, 60.0);
            add_both_legs(&mut roar, 7.0, 14.0);
            for side in SIDES {
                roar.add_leg(side, Leg::Abduct, 6.0);
            }
            let mut shake = roar;
            shake.set(SPINE_YAW, 8.0);
            shake.add(HEAD_PITCH, 4.0);
            let keys = vec![
                (0.0, *guard),
                (0.22, breath),
                (0.42, roar),
                (0.58, shake),
                (0.74, roar),
                (1.0, *guard),
            ];
            (keys, 0.42, 1.8)
        }
    }
}
