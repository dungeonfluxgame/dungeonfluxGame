//! Synthesized looping condition states: concentration, dodge guard, prone/supine holds,
//! prone crawl, stunned sway, cower, and restrained struggle.
use super::stance::{
    L, LYING_HIPS_HEIGHT, R, add_both_legs, arm, both_arms, collapse_keys, supine,
};
use crate::synth::ConditionStyle;
use crate::synth::params::{
    Arm, HEAD_PITCH, HEAD_ROLL, HEAD_YAW, HIPS_FORWARD, HIPS_ROLL, HIPS_SIDE, HIPS_YAW, Leg,
    Params, SIDES, SPINE_PITCH, SPINE_ROLL, SPINE_YAW, Side,
};

pub(super) fn condition_id(style: ConditionStyle) -> &'static str {
    match style {
        ConditionStyle::ConcentrationHold => "synth.concentration_hold",
        ConditionStyle::DodgeGuard => "synth.dodge_guard",
        ConditionStyle::ProneHold => "synth.prone_hold",
        ConditionStyle::SupineHold => "synth.supine_hold",
        ConditionStyle::ProneCrawl => "synth.prone_crawl",
        ConditionStyle::StunnedSway => "synth.stunned_sway",
        ConditionStyle::Cower => "synth.cower",
        ConditionStyle::RestrainedStruggle => "synth.restrained_struggle",
    }
}

/// A held state's keys (a loop: the last key is the first) and its duration in seconds.
pub(super) fn condition(style: ConditionStyle, guard: &Params) -> (Vec<(f32, Params)>, f32) {
    // Two poses traded back and forth.
    let pair = |one: Params, other: Params| vec![(0.0, one), (0.5, other), (1.0, one)];
    match style {
        ConditionStyle::ConcentrationHold => {
            let mut held = *guard;
            held.set(HEAD_PITCH, 4.0);
            arm(&mut held, L, 60.0, 70.0, 15.0, 95.0);
            held.set_arm(L, Arm::Wrist, -20.0);
            let mut breath = held;
            breath.add(SPINE_PITCH, -1.5);
            breath.add_arm(L, Arm::Forward, 4.0);
            breath.add_arm(L, Arm::Down, -3.0);
            (pair(held, breath), 3.0)
        }
        ConditionStyle::DodgeGuard => {
            let mut low = *guard;
            low.set(SPINE_PITCH, 10.0);
            add_both_legs(&mut low, 14.0, 28.0);
            arm(&mut low, R, 62.0, 45.0, 18.0, 100.0);
            arm(&mut low, L, 62.0, 50.0, 20.0, 105.0);
            let (mut left, mut right) = (low, low);
            left.add(HIPS_SIDE, 0.05);
            left.add(HIPS_ROLL, 2.0);
            left.add_leg(L, Leg::Knee, 8.0);
            left.add(HEAD_YAW, 5.0);
            right.add(HIPS_SIDE, -0.05);
            right.add(HIPS_ROLL, -2.0);
            right.add_leg(R, Leg::Knee, 8.0);
            right.add(HEAD_YAW, -5.0);
            (pair(left, right), 1.3)
        }
        ConditionStyle::ProneHold => {
            let (_, _, rest) = collapse_keys(guard);
            let mut breath = rest;
            breath.add(SPINE_PITCH, -2.0);
            breath.add(HEAD_PITCH, 2.0);
            (pair(rest, breath), 4.0)
        }
        ConditionStyle::SupineHold => {
            let rest = supine();
            let mut breath = rest;
            breath.add(SPINE_PITCH, -2.0);
            for side in SIDES {
                breath.add_arm(side, Arm::Down, -2.0);
            }
            (pair(rest, breath), 4.0)
        }
        ConditionStyle::ProneCrawl => {
            let (_, _, mut base) = collapse_keys(guard);
            base.set(HEAD_PITCH, -40.0);
            // One arm reaches while the other has pulled, the opposite knee drawn up.
            let reach = |lead: Side, trail: Side| {
                let mut params = base;
                // Both arms lie on the ground: the leading one reaches past the head, the
                // other has pulled back with its elbow out and its hand by the shoulder. The
                // upper arms are turned so the elbows fold along the ground.
                for (side, lowered, elbow) in [(lead, -62.0, 28.0), (trail, -8.0, 118.0)] {
                    arm(&mut params, side, lowered, 0.0, 0.0, elbow);
                    params.set_arm(side, Arm::Twist, -90.0);
                }
                params.set_leg(trail, Leg::Thigh, 4.0);
                params.set_leg(trail, Leg::Knee, 8.0);
                // The drawn-up knee goes out to the side along the ground, not under the body.
                let turn = if lead == L { 1.0 } else { -1.0 };
                params.set_leg(lead, Leg::Thigh, 0.0);
                params.set_leg(lead, Leg::Abduct, 45.0);
                params.set_leg(lead, Leg::Twist, 85.0 * turn);
                params.set_leg(lead, Leg::Knee, 80.0);
                params.set(SPINE_ROLL, 6.0 * turn);
                params.set(HIPS_YAW, -6.0 * turn);
                params.set(HEAD_YAW, 8.0 * turn);
                params.set_hips_height(LYING_HIPS_HEIGHT + 0.03);
                params
            };
            (pair(reach(L, R), reach(R, L)), 1.6)
        }
        ConditionStyle::StunnedSway => {
            let mut dazed = *guard;
            dazed.set(HIPS_YAW, 0.0);
            dazed.set(SPINE_YAW, 0.0);
            dazed.set(SPINE_PITCH, 10.0);
            dazed.set(HEAD_PITCH, 22.0);
            both_arms(&mut dazed, 78.0, 6.0, 0.0, 14.0);
            let sway = |side_m: f32, forward_m: f32, roll: f32, pitch: f32| {
                let mut params = dazed;
                params.add(HIPS_SIDE, side_m);
                params.add(HIPS_FORWARD, forward_m);
                params.add(SPINE_ROLL, roll);
                params.add(HEAD_ROLL, 1.6 * roll);
                params.add(HEAD_YAW, roll);
                params.add(SPINE_PITCH, pitch);
                params.add(HEAD_PITCH, pitch);
                params.add_leg(L, Leg::Knee, 6.0 + roll.max(0.0));
                params.add_leg(R, Leg::Knee, 6.0 + (-roll).max(0.0));
                params
            };
            let first = sway(0.04, 0.0, 6.0, 0.0);
            let keys = vec![
                (0.0, first),
                (0.25, sway(0.0, 0.03, 1.0, 6.0)),
                (0.5, sway(-0.04, 0.0, -7.0, 1.0)),
                (0.75, sway(0.0, -0.03, -1.0, -5.0)),
                (1.0, first),
            ];
            (keys, 3.2)
        }
        ConditionStyle::Cower => {
            let mut shrunk = *guard;
            shrunk.set(SPINE_PITCH, 26.0);
            shrunk.set(SPINE_YAW, 14.0);
            shrunk.set(HEAD_PITCH, 18.0);
            shrunk.set(HEAD_YAW, 25.0);
            shrunk.set(HIPS_FORWARD, -0.06);
            add_both_legs(&mut shrunk, 30.0, 55.0);
            arm(&mut shrunk, R, 45.0, 80.0, 30.0, 125.0);
            arm(&mut shrunk, L, 50.0, 85.0, 34.0, 130.0);
            let mut tremble = shrunk;
            tremble.add(SPINE_PITCH, 2.0);
            tremble.add(HEAD_YAW, 3.0);
            for side in SIDES {
                tremble.add_arm(side, Arm::Down, 3.0);
                tremble.add_leg(side, Leg::Knee, 3.0);
            }
            (pair(shrunk, tremble), 0.5)
        }
        ConditionStyle::RestrainedStruggle => {
            let mut bound = *guard;
            bound.set(HIPS_YAW, 0.0);
            bound.set(SPINE_PITCH, 4.0);
            both_arms(&mut bound, 84.0, -6.0, 0.0, 8.0);
            let strain = |turn: f32| {
                let mut params = bound;
                params.set(SPINE_YAW, 16.0 * turn);
                params.set(SPINE_ROLL, 6.0 * turn);
                params.set(HEAD_YAW, -20.0 * turn);
                params.set(HEAD_PITCH, -4.0 - 6.0 * turn);
                params.add(HIPS_SIDE, 0.02 * turn);
                params.add_arm(L, Arm::ClavicleRaise, 6.0 * turn.max(0.0));
                params.add_arm(R, Arm::ClavicleRaise, 6.0 * (-turn).max(0.0));
                params.add_leg(L, Leg::Knee, 6.0 * turn.max(0.0));
                params.add_leg(R, Leg::Knee, 6.0 * (-turn).max(0.0));
                params
            };
            (pair(strain(1.0), strain(-1.0)), 1.4)
        }
    }
}
