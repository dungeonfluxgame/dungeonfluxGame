//! Synthesized weapon, unarmed, and ranged attack keyframes.
use df_rig::WeaponClass;

use super::stance::{
    Keys, L, R, arm, both_arms, couple_off_hand, lay_flat, lead_step, strike_keys, two_handed,
};
use crate::synth::AttackStyle;
use crate::synth::params::{
    Arm, HEAD_PITCH, HEAD_YAW, HIPS_FORWARD, HIPS_YAW, Leg, Params, SPINE_PITCH, SPINE_YAW,
};

pub(super) fn attack_id(style: AttackStyle) -> &'static str {
    match style {
        AttackStyle::HorizontalSlash => "synth.horizontal_slash",
        AttackStyle::OverheadCleave => "synth.overhead_cleave",
        AttackStyle::LungingThrust => "synth.lunging_thrust",
        AttackStyle::DualFlurry => "synth.dual_flurry",
        AttackStyle::ShieldBash => "synth.shield_bash",
        AttackStyle::BowDrawLoose => "synth.bow_draw_loose",
        AttackStyle::CrossbowAimFire => "synth.crossbow_aim_fire",
        AttackStyle::ThrowWeapon => "synth.throw_weapon",
        AttackStyle::TwoHandedSwing => "synth.two_handed_swing",
        AttackStyle::UnarmedStrike => "synth.unarmed_strike",
        AttackStyle::Kick => "synth.kick",
        AttackStyle::Grapple => "synth.grapple",
        AttackStyle::Shove => "synth.shove",
        AttackStyle::OpportunityStrike => "synth.opportunity_strike",
    }
}

/// An attack's keys, impact share and duration in seconds at medium weight.
pub(super) fn attack(style: AttackStyle, weapon: WeaponClass, guard: &Params) -> Keys {
    let both = two_handed(weapon);
    let grip = |mut params: Params| {
        if both {
            couple_off_hand(&mut params);
        }
        params
    };
    let (mut wind, mut impact, mut follow) = (*guard, *guard, *guard);
    match style {
        AttackStyle::HorizontalSlash => {
            wind.set(SPINE_YAW, -30.0);
            wind.set(HIPS_YAW, -5.0);
            arm(&mut wind, R, 85.0, 70.0, -45.0, 70.0);
            impact.set(SPINE_YAW, 18.0);
            impact.set(HIPS_YAW, 15.0);
            arm(&mut impact, R, 88.0, 88.0, 35.0, 18.0);
            lead_step(&mut impact, 0.5);
            follow.set(SPINE_YAW, 28.0);
            follow.set(HIPS_YAW, 18.0);
            arm(&mut follow, R, 85.0, 80.0, 62.0, 35.0);
            lead_step(&mut follow, 0.4);
            lay_flat([&mut wind, &mut impact, &mut follow]);
            let keys = strike_keys(guard, grip(wind), grip(impact), grip(follow));
            (keys, 0.56, 1.1)
        }
        AttackStyle::OverheadCleave => {
            wind.set(SPINE_PITCH, -10.0);
            arm(&mut wind, R, 88.0, 165.0, 10.0, 95.0);
            impact.set(SPINE_PITCH, 24.0);
            arm(&mut impact, R, 85.0, 70.0, 15.0, 12.0);
            lead_step(&mut impact, 0.6);
            follow.set(SPINE_PITCH, 28.0);
            arm(&mut follow, R, 82.0, 45.0, 15.0, 20.0);
            lead_step(&mut follow, 0.6);
            let keys = strike_keys(guard, grip(wind), grip(impact), grip(follow));
            (keys, 0.56, 1.25)
        }
        AttackStyle::LungingThrust => {
            wind.set(SPINE_YAW, -22.0);
            // Drawn back to the ribs, the point already on its line.
            arm(&mut wind, R, 80.0, -25.0, -8.0, 95.0);
            wind.set_arm(R, Arm::Deviate, 35.0);
            lead_step(&mut wind, -0.2);
            impact.set(SPINE_YAW, 14.0);
            impact.set(SPINE_PITCH, 12.0);
            // The arm reaches down and forward, so the blade (which stands up off the
            // forearm) lies level along the line of the thrust.
            arm(&mut impact, R, 90.0, 55.0, -14.0, 8.0);
            impact.set_arm(R, Arm::Deviate, 35.0);
            lead_step(&mut impact, 1.0);
            follow.set(SPINE_YAW, 10.0);
            arm(&mut follow, R, 88.0, 58.0, -12.0, 22.0);
            follow.set_arm(R, Arm::Deviate, 35.0);
            lead_step(&mut follow, 0.8);
            let keys = strike_keys(guard, grip(wind), grip(impact), grip(follow));
            (keys, 0.56, 1.0)
        }
        AttackStyle::DualFlurry => {
            let mut right = *guard;
            right.set(SPINE_YAW, 15.0);
            arm(&mut right, R, 86.0, 85.0, 40.0, 25.0);
            arm(&mut right, L, 75.0, 30.0, -10.0, 70.0);
            lead_step(&mut right, 0.3);
            let mut left = *guard;
            left.set(SPINE_YAW, -15.0);
            arm(&mut left, L, 86.0, 85.0, 40.0, 25.0);
            arm(&mut left, R, 75.0, 30.0, -10.0, 70.0);
            lead_step(&mut left, 0.4);
            wind.set(SPINE_YAW, -12.0);
            arm(&mut wind, R, 80.0, 60.0, -20.0, 80.0);
            let keys = vec![
                (0.0, *guard),
                (0.2, wind),
                (0.36, right),
                (0.52, left),
                (0.68, right),
                (1.0, *guard),
            ];
            (keys, 0.36, 1.5)
        }
        AttackStyle::ShieldBash => {
            wind.set(SPINE_YAW, 18.0);
            arm(&mut wind, L, 70.0, 40.0, 10.0, 105.0);
            lead_step(&mut wind, -0.2);
            impact.set(SPINE_YAW, -10.0);
            impact.set(SPINE_PITCH, 10.0);
            arm(&mut impact, L, 70.0, 75.0, 30.0, 70.0);
            lead_step(&mut impact, 0.9);
            follow.set(SPINE_YAW, -6.0);
            arm(&mut follow, L, 68.0, 65.0, 28.0, 80.0);
            lead_step(&mut follow, 0.6);
            (strike_keys(guard, wind, impact, follow), 0.56, 1.0)
        }
        AttackStyle::BowDrawLoose => {
            let mut nock = *guard;
            nock.set(HIPS_YAW, 40.0);
            nock.set(SPINE_YAW, -30.0);
            nock.set(HEAD_YAW, -15.0);
            arm(&mut nock, L, 88.0, 85.0, 5.0, 6.0);
            arm(&mut nock, R, 85.0, 80.0, 25.0, 100.0);
            let mut draw = nock;
            arm(&mut draw, R, 88.0, 88.0, -25.0, 140.0);
            let mut loose = draw;
            arm(&mut loose, R, 86.0, 86.0, -38.0, 120.0);
            let keys = vec![
                (0.0, *guard),
                (0.25, nock),
                (0.6, draw),
                (0.66, loose),
                (0.82, loose),
                (1.0, *guard),
            ];
            (keys, 0.66, 1.8)
        }
        AttackStyle::CrossbowAimFire => {
            let mut aim = *guard;
            arm(&mut aim, R, 85.0, 85.0, 18.0, 70.0);
            couple_off_hand(&mut aim);
            aim.set(HEAD_PITCH, 6.0);
            let mut recoil = aim;
            recoil.set(SPINE_PITCH, -6.0);
            recoil.add_arm(R, Arm::Forward, 8.0);
            recoil.add_arm(L, Arm::Forward, 8.0);
            let keys = vec![
                (0.0, *guard),
                (0.35, aim),
                (0.6, aim),
                (0.68, recoil),
                (1.0, *guard),
            ];
            (keys, 0.62, 1.4)
        }
        AttackStyle::ThrowWeapon => {
            wind.set(SPINE_YAW, -28.0);
            wind.set(SPINE_PITCH, -6.0);
            arm(&mut wind, R, 88.0, 155.0, -35.0, 100.0);
            impact.set(SPINE_YAW, 22.0);
            impact.set(SPINE_PITCH, 14.0);
            arm(&mut impact, R, 86.0, 85.0, 20.0, 10.0);
            lead_step(&mut impact, 0.7);
            follow.set(SPINE_YAW, 26.0);
            arm(&mut follow, R, 80.0, 50.0, 40.0, 25.0);
            lead_step(&mut follow, 0.6);
            // A throw is one hand's: the off hand lets go of a weapon held in both.
            for params in [&mut wind, &mut impact, &mut follow] {
                params.release_grip();
            }
            (strike_keys(guard, wind, impact, follow), 0.56, 1.1)
        }
        AttackStyle::TwoHandedSwing => {
            wind.set(SPINE_YAW, -38.0);
            wind.set(HIPS_YAW, -8.0);
            arm(&mut wind, R, 84.0, 82.0, -48.0, 85.0);
            lead_step(&mut wind, -0.2);
            impact.set(SPINE_YAW, 24.0);
            impact.set(HIPS_YAW, 20.0);
            impact.set(SPINE_PITCH, 8.0);
            arm(&mut impact, R, 88.0, 84.0, 28.0, 24.0);
            lead_step(&mut impact, 0.6);
            follow.set(SPINE_YAW, 36.0);
            follow.set(HIPS_YAW, 22.0);
            arm(&mut follow, R, 85.0, 74.0, 58.0, 48.0);
            lead_step(&mut follow, 0.5);
            for params in [&mut wind, &mut impact, &mut follow] {
                couple_off_hand(params);
            }
            (strike_keys(guard, wind, impact, follow), 0.56, 1.3)
        }
        AttackStyle::UnarmedStrike => {
            let mut fists = *guard;
            arm(&mut fists, R, 60.0, 45.0, 20.0, 120.0);
            arm(&mut fists, L, 62.0, 50.0, 20.0, 115.0);
            let mut jab = fists;
            jab.set(SPINE_YAW, -14.0);
            arm(&mut jab, L, 86.0, 86.0, 10.0, 8.0);
            lead_step(&mut jab, 0.3);
            let mut cock = fists;
            cock.set(SPINE_YAW, -18.0);
            lead_step(&mut cock, 0.2);
            let mut cross = fists;
            cross.set(SPINE_YAW, 24.0);
            cross.set(HIPS_YAW, 20.0);
            cross.set(SPINE_PITCH, 8.0);
            arm(&mut cross, R, 87.0, 88.0, 14.0, 6.0);
            lead_step(&mut cross, 0.5);
            let mut recover = fists;
            lead_step(&mut recover, 0.2);
            let keys = vec![
                (0.0, *guard),
                (0.16, fists),
                (0.3, jab),
                (0.44, cock),
                (0.58, cross),
                (0.76, recover),
                (1.0, *guard),
            ];
            (keys, 0.58, 1.1)
        }
        AttackStyle::Kick => {
            let mut chamber = *guard;
            chamber.set(SPINE_PITCH, -4.0);
            chamber.set_leg(R, Leg::Thigh, 72.0);
            chamber.set_leg(R, Leg::Knee, 105.0);
            chamber.set_leg(L, Leg::Thigh, 4.0);
            chamber.set_leg(L, Leg::Knee, 10.0);
            arm(&mut chamber, R, 62.0, 40.0, 18.0, 110.0);
            arm(&mut chamber, L, 62.0, 45.0, 18.0, 110.0);
            let mut snap = chamber;
            snap.set(SPINE_PITCH, -14.0);
            snap.set(HIPS_FORWARD, 0.05);
            snap.set_leg(R, Leg::Thigh, 82.0);
            snap.set_leg(R, Leg::Knee, 8.0);
            snap.set_leg(R, Leg::Foot, -10.0);
            let mut back = chamber;
            back.set_leg(R, Leg::Thigh, 55.0);
            back.set_leg(R, Leg::Knee, 85.0);
            let keys = vec![
                (0.0, *guard),
                (0.3, chamber),
                (0.48, snap),
                (0.66, back),
                (1.0, *guard),
            ];
            (keys, 0.48, 1.0)
        }
        AttackStyle::Grapple => {
            wind.set(SPINE_PITCH, -2.0);
            both_arms(&mut wind, 70.0, 60.0, -25.0, 55.0);
            impact.set(SPINE_PITCH, 16.0);
            both_arms(&mut impact, 84.0, 82.0, 26.0, 38.0);
            lead_step(&mut impact, 0.8);
            follow.set(SPINE_PITCH, 6.0);
            both_arms(&mut follow, 68.0, 52.0, 34.0, 112.0);
            lead_step(&mut follow, 0.4);
            (strike_keys(guard, wind, impact, follow), 0.56, 1.2)
        }
        AttackStyle::Shove => {
            wind.set(SPINE_PITCH, -4.0);
            both_arms(&mut wind, 60.0, 40.0, 20.0, 128.0);
            lead_step(&mut wind, -0.15);
            impact.set(SPINE_PITCH, 18.0);
            both_arms(&mut impact, 86.0, 84.0, 8.0, 8.0);
            impact.set_arm(R, Arm::Wrist, -30.0);
            impact.set_arm(L, Arm::Wrist, -30.0);
            lead_step(&mut impact, 0.8);
            follow.set(SPINE_PITCH, 12.0);
            both_arms(&mut follow, 84.0, 76.0, 8.0, 24.0);
            lead_step(&mut follow, 0.6);
            (strike_keys(guard, wind, impact, follow), 0.56, 0.95)
        }
        AttackStyle::OpportunityStrike => {
            wind.set(SPINE_YAW, -14.0);
            arm(&mut wind, R, 82.0, 62.0, -22.0, 88.0);
            impact.set(SPINE_YAW, 16.0);
            impact.set(HIPS_YAW, 14.0);
            arm(&mut impact, R, 88.0, 86.0, 32.0, 16.0);
            lead_step(&mut impact, 0.25);
            follow.set(SPINE_YAW, 22.0);
            arm(&mut follow, R, 84.0, 76.0, 52.0, 40.0);
            lead_step(&mut follow, 0.15);
            let keys = vec![
                (0.0, *guard),
                (0.2, grip(wind)),
                (0.4, grip(impact)),
                (0.6, grip(follow)),
                (1.0, *guard),
            ];
            (keys, 0.4, 0.7)
        }
    }
}
