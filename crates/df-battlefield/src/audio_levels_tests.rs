use crate::audio_levels::{
    Levels, MOMENT_MEMORY_MS, PEAK_HOLD_MS, decibels, lufs, mean_square, peak, under,
};

/// A sine of `amplitude` sampled over many periods.
fn sine(amplitude: f32) -> Vec<f32> {
    (0..4800)
        .map(|index| amplitude * (index as f32 * std::f32::consts::TAU * 997.0 / 48_000.0).sin())
        .collect()
}

#[test]
fn a_full_scale_sine_in_both_channels_reads_about_minus_three_lufs() {
    let one_channel = mean_square(&sine(1.0));
    let both = lufs(2.0 * one_channel).expect("loud");
    assert!(
        (both - (-0.691 + 10.0 * 1.0_f64.log10())).abs() < 0.05,
        "{both}"
    );
    assert!((decibels(peak(&sine(0.5))).expect("loud") - -6.02).abs() < 0.05);
    assert_eq!(lufs(0.0), None, "silence has no loudness");
    assert_eq!(decibels(0.0), None);
}

#[test]
fn momentary_and_short_term_follow_their_windows_and_the_peak_holds() {
    let mut levels = Levels::default();
    let loud = 2.0 * mean_square(&sine(0.5));
    let quiet = 2.0 * mean_square(&sine(0.05));
    let mut now_ms = 0.0;
    while now_ms < 3_000.0 {
        levels.add(now_ms, quiet, 0.05);
        now_ms += 20.0;
    }
    while now_ms < 3_500.0 {
        levels.add(now_ms, loud, 0.5);
        now_ms += 20.0;
    }
    let momentary = levels.momentary(now_ms - 20.0).expect("loud");
    let short_term = levels.short_term(now_ms - 20.0).expect("loud");
    assert!((momentary - lufs(loud).unwrap()).abs() < 0.1, "{momentary}");
    assert!(
        short_term < momentary - 3.0,
        "the quiet past pulls the 3 s reading down"
    );
    assert!((levels.peak_db().unwrap() - -6.02).abs() < 0.05);
    for _ in 0..((PEAK_HOLD_MS / 20.0) as usize + 2) {
        levels.add(now_ms, quiet, 0.05);
        now_ms += 20.0;
    }
    assert!(
        levels.peak_db().unwrap() < -20.0,
        "the peak falls after its hold"
    );
    let loudest = levels.loudest_moment().expect("remembered");
    assert!((loudest - lufs(loud).unwrap()).abs() < 0.1);
    while now_ms < 3_500.0 + MOMENT_MEMORY_MS + 1_000.0 {
        levels.add(now_ms, quiet, 0.05);
        now_ms += 20.0;
    }
    assert!(
        levels.loudest_moment().unwrap() < loudest - 10.0,
        "an old moment is forgotten"
    );
}

#[test]
fn a_bed_sits_under_the_effects_by_the_gap_between_them() {
    assert_eq!(under(Some(-20.0), Some(-36.0)), Some(16.0));
    assert_eq!(under(None, Some(-36.0)), None);
    assert_eq!(under(Some(-20.0), None), None);
}
