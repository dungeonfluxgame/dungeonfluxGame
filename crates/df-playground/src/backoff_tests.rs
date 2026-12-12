use crate::backoff::{
    RECONNECT_BASE_MS, RECONNECT_CAP_MS, full_jitter_delay_ms, retry_ceiling_ms, retry_delay_ms,
};

#[test]
fn the_wait_starts_at_500ms_and_doubles_with_each_failure() {
    assert_eq!(retry_ceiling_ms(0), RECONNECT_BASE_MS);
    assert_eq!(retry_ceiling_ms(1), 500);
    assert_eq!(retry_ceiling_ms(2), 1_000);
    assert_eq!(retry_ceiling_ms(3), 2_000);
    assert_eq!(retry_ceiling_ms(4), 4_000);
    assert_eq!(retry_ceiling_ms(5), 8_000);
}

#[test]
fn the_wait_stops_growing_at_the_15s_ceiling_however_many_failures() {
    assert_eq!(retry_ceiling_ms(6), RECONNECT_CAP_MS);
    assert_eq!(retry_ceiling_ms(50), RECONNECT_CAP_MS);
    assert_eq!(retry_ceiling_ms(u32::MAX), RECONNECT_CAP_MS);
}

#[test]
fn the_wait_ceiling_never_shrinks_as_failures_pile_up() {
    let mut last = 0;
    for failures in 0..40 {
        let delay = retry_delay_ms(failures);
        assert!(delay >= last, "{failures}");
        last = delay;
    }
}

#[test]
fn full_jitter_spreads_delays_across_zero_to_ceiling_and_clamps_bad_draws() {
    assert_eq!(full_jitter_delay_ms(3, 0.0), 0);
    assert_eq!(full_jitter_delay_ms(3, 0.5), 1_000);
    assert_eq!(full_jitter_delay_ms(3, 1.0), 2_000);
    assert_eq!(full_jitter_delay_ms(6, 0.25), 3_750);
    assert_eq!(full_jitter_delay_ms(6, 0.75), 11_250);
    assert_eq!(full_jitter_delay_ms(6, f64::NAN), 7_500);
    assert_eq!(full_jitter_delay_ms(6, f64::INFINITY), 7_500);
    assert_eq!(full_jitter_delay_ms(6, -1.0), 0);
    assert_eq!(full_jitter_delay_ms(6, 5.0), RECONNECT_CAP_MS);

    // Distinct random draws must not synchronize on the exact same delay.
    let spread: Vec<u64> = [0.05, 0.23, 0.47, 0.71, 0.93]
        .into_iter()
        .map(|draw| full_jitter_delay_ms(6, draw))
        .collect();
    assert!(
        spread.windows(2).all(|pair| pair[0] < pair[1]),
        "{spread:?}"
    );
    assert!(spread.iter().all(|delay| *delay <= RECONNECT_CAP_MS));
}
