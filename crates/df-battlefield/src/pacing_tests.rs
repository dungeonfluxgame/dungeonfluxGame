use crate::pacing::{FrameLock, Pacer};

/// Which of the first `ticks` vsyncs of a 60 Hz display render.
fn rendered_ticks(pacer: &mut Pacer, ticks: u32) -> Vec<u32> {
    (0..ticks)
        .filter(|&tick| pacer.due(f64::from(tick) * 1000.0 / 60.0).is_some())
        .collect()
}

#[test]
fn thirty_fps_on_sixty_hertz_renders_every_second_vsync() {
    let mut pacer = Pacer::new(FrameLock::Fps30);
    let rendered = rendered_ticks(&mut pacer, 60);
    assert_eq!(rendered, (0..60).step_by(2).collect::<Vec<_>>());
    assert_eq!(pacer.skips(), 0);
}

#[test]
fn twenty_four_fps_on_sixty_hertz_alternates_two_and_three_vsyncs() {
    let mut pacer = Pacer::new(FrameLock::Fps24);
    let rendered = rendered_ticks(&mut pacer, 60);
    assert_eq!(rendered.len(), 24, "{rendered:?}");
    let gaps: Vec<u32> = rendered.windows(2).map(|pair| pair[1] - pair[0]).collect();
    assert!(gaps.iter().all(|gap| *gap == 2 || *gap == 3), "{gaps:?}");
    assert_eq!(pacer.skips(), 0);
}

#[test]
fn jittered_timestamps_keep_the_cadence() {
    let mut pacer = Pacer::new(FrameLock::Fps30);
    let jitter = [0.0, -1.5, 1.2, -0.8, 1.9, -1.9];
    let rendered = (0..60)
        .filter(|&tick| {
            let now = f64::from(tick) * 1000.0 / 60.0 + jitter[tick as usize % jitter.len()];
            pacer.due(now).is_some()
        })
        .count();
    assert_eq!(rendered, 30);
}

#[test]
fn a_long_stall_resyncs_once_and_counts_a_paced_skip() {
    let mut pacer = Pacer::new(FrameLock::Fps30);
    assert!(pacer.due(0.0).is_some());
    let stalled = pacer.due(200.0).expect("a stalled tick renders");
    assert!(stalled.resynced && stalled.missed);
    assert_eq!(pacer.skips(), 1);
    // The cadence restarts from the stalled tick: the next deadline is one interval later.
    assert!(pacer.due(200.0 + 1000.0 / 60.0).is_none());
    let next = pacer.due(200.0 + 2000.0 / 60.0).expect("renders");
    assert!(!next.missed && !next.resynced);
}

#[test]
fn unlocked_renders_every_tick_and_switching_restarts_the_cadence() {
    let mut pacer = Pacer::new(FrameLock::Unlocked);
    assert_eq!(rendered_ticks(&mut pacer, 10).len(), 10);
    pacer.set_lock(FrameLock::Fps30);
    assert!(pacer.due(1000.0).is_some());
    assert!(pacer.due(1000.0 + 1000.0 / 60.0).is_none());
}

#[test]
fn sixty_fps_on_120_hertz_renders_every_second_vsync() {
    let mut pacer = Pacer::new(FrameLock::Fps60);
    let rendered: Vec<u32> = (0..120)
        .filter(|&tick| pacer.due(f64::from(tick) * 1000.0 / 120.0).is_some())
        .collect();
    assert_eq!(rendered, (0..120).step_by(2).collect::<Vec<_>>());
    assert_eq!(pacer.skips(), 0);
}

#[test]
fn locks_round_trip_through_their_keys() {
    for lock in FrameLock::ALL {
        assert_eq!(FrameLock::from_key(lock.key()), Some(lock));
    }
    assert_eq!(FrameLock::from_key("60"), Some(FrameLock::Fps60));
    assert_eq!(FrameLock::from_key("off"), Some(FrameLock::Unlocked));
    assert_eq!(FrameLock::from_key("unlocked"), Some(FrameLock::Unlocked));
    assert_eq!(FrameLock::from_key("45"), None);
    assert_eq!(FrameLock::default(), FrameLock::Fps30);
}
