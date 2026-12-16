//! Synthesized spell-casting keyframes.
use super::stance::{Keys, L, R, add_both_legs, arm, both_arms, lead_step, strike_keys};
use crate::synth::SpellStyle;
use crate::synth::params::{Arm, HEAD_PITCH, Params, SPINE_PITCH, SPINE_YAW};

pub(super) fn spell_id(style: SpellStyle) -> &'static str {
    match style {
        SpellStyle::ArcaneBolt => "synth.arcane_bolt",
        SpellStyle::DivineSmite => "synth.divine_smite",
        SpellStyle::ChannelAura => "synth.channel_aura",
        SpellStyle::HealHands => "synth.heal_hands",
        SpellStyle::BardInspire => "synth.bard_inspire",
        SpellStyle::TouchSpell => "synth.touch_spell",
        SpellStyle::ConeSweep => "synth.cone_sweep",
        SpellStyle::CounterGesture => "synth.counter_gesture",
    }
}

/// A spell's keys, release share and duration in seconds at medium weight.
pub(super) fn spell(style: SpellStyle, guard: &Params) -> Keys {
    let (mut gather, mut release) = (*guard, *guard);
    match style {
        SpellStyle::ArcaneBolt => {
            gather.set(SPINE_YAW, -12.0);
            both_arms(&mut gather, 80.0, 50.0, 30.0, 120.0);
            release.set(SPINE_YAW, 12.0);
            arm(&mut release, R, 88.0, 88.0, 10.0, 5.0);
            arm(&mut release, L, 72.0, 30.0, -10.0, 60.0);
            lead_step(&mut release, 0.4);
            let mut hold = release;
            hold.add_arm(R, Arm::Elbow, 15.0);
            (strike_keys(guard, gather, release, hold), 0.56, 1.2)
        }
        SpellStyle::DivineSmite => {
            gather.set(SPINE_PITCH, -10.0);
            gather.set(HEAD_PITCH, -20.0);
            both_arms(&mut gather, 88.0, 160.0, 15.0, 30.0);
            release.set(SPINE_PITCH, 25.0);
            both_arms(&mut release, 85.0, 60.0, 20.0, 15.0);
            lead_step(&mut release, 0.7);
            let mut hold = release;
            hold.add(SPINE_PITCH, 4.0);
            (strike_keys(guard, gather, release, hold), 0.56, 1.4)
        }
        SpellStyle::ChannelAura => {
            both_arms(&mut gather, 70.0, 50.0, 30.0, 110.0);
            release.set(HEAD_PITCH, -15.0);
            release.set(SPINE_PITCH, -6.0);
            both_arms(&mut release, 30.0, 25.0, 0.0, 20.0);
            let mut hold = release;
            hold.add_arm(R, Arm::Down, -6.0);
            hold.add_arm(L, Arm::Down, -6.0);
            let keys = vec![
                (0.0, *guard),
                (0.25, gather),
                (0.45, release),
                (0.8, hold),
                (1.0, *guard),
            ];
            (keys, 0.45, 2.0)
        }
        SpellStyle::HealHands => {
            gather.set(HEAD_PITCH, 15.0);
            both_arms(&mut gather, 75.0, 60.0, 25.0, 60.0);
            release = gather;
            release.set(SPINE_PITCH, 12.0);
            both_arms(&mut release, 80.0, 72.0, 22.0, 35.0);
            add_both_legs(&mut release, 12.0, 22.0);
            let keys = vec![
                (0.0, *guard),
                (0.3, gather),
                (0.5, release),
                (0.8, release),
                (1.0, *guard),
            ];
            (keys, 0.5, 1.6)
        }
        SpellStyle::BardInspire => {
            gather.set(SPINE_PITCH, -6.0);
            arm(&mut gather, R, 80.0, 70.0, 20.0, 60.0);
            release.set(SPINE_PITCH, -10.0);
            release.set(HEAD_PITCH, -15.0);
            arm(&mut release, R, 88.0, 130.0, -20.0, 30.0);
            arm(&mut release, L, 40.0, 20.0, 0.0, 20.0);
            let mut hold = release;
            hold.add_arm(R, Arm::Forward, 10.0);
            (strike_keys(guard, gather, release, hold), 0.56, 1.5)
        }
        SpellStyle::TouchSpell => {
            gather.set(SPINE_YAW, -10.0);
            arm(&mut gather, R, 68.0, 45.0, 26.0, 118.0);
            release.set(SPINE_YAW, 12.0);
            release.set(SPINE_PITCH, 8.0);
            arm(&mut release, R, 86.0, 80.0, 10.0, 14.0);
            release.set_arm(R, Arm::Wrist, -35.0);
            lead_step(&mut release, 0.6);
            let mut hold = release;
            hold.add_arm(R, Arm::Elbow, 10.0);
            lead_step(&mut hold, -0.1);
            (strike_keys(guard, gather, release, hold), 0.56, 1.1)
        }
        SpellStyle::ConeSweep => {
            gather.set(SPINE_YAW, -24.0);
            arm(&mut gather, R, 75.0, 32.0, -8.0, 92.0);
            arm(&mut gather, L, 80.0, 52.0, 44.0, 100.0);
            release.set(SPINE_YAW, -6.0);
            release.set(SPINE_PITCH, 8.0);
            arm(&mut release, R, 86.0, 85.0, -16.0, 10.0);
            arm(&mut release, L, 86.0, 85.0, 30.0, 14.0);
            lead_step(&mut release, 0.4);
            let mut sweep = release;
            sweep.set(SPINE_YAW, 28.0);
            arm(&mut sweep, R, 86.0, 84.0, 30.0, 16.0);
            arm(&mut sweep, L, 86.0, 82.0, -30.0, 14.0);
            let keys = vec![
                (0.0, *guard),
                (0.3, gather),
                (0.5, release),
                (0.76, sweep),
                (1.0, *guard),
            ];
            (keys, 0.5, 1.5)
        }
        SpellStyle::CounterGesture => {
            gather.set(SPINE_YAW, -8.0);
            arm(&mut gather, L, 72.0, 60.0, 22.0, 110.0);
            release.set(SPINE_YAW, -12.0);
            release.set(HEAD_PITCH, -6.0);
            arm(&mut release, L, 82.0, 96.0, 6.0, 32.0);
            release.set_arm(L, Arm::Wrist, -35.0);
            let mut close = release;
            arm(&mut close, L, 72.0, 62.0, 20.0, 100.0);
            let keys = vec![
                (0.0, *guard),
                (0.2, gather),
                (0.36, release),
                (0.62, close),
                (1.0, *guard),
            ];
            (keys, 0.36, 0.75)
        }
    }
}
