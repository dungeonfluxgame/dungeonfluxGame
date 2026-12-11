//! Which cues are new, and what a change of music means.

use crate::controls::Device;
use crate::scene::{Cue, Target, Track};
use crate::sound_plan::{
    AUDIO_MIX_TICK_MS, AudioPrefs, DUCK_ATTACK_MS, DUCK_HOLD_MS, DUCK_RELEASE_MS,
    DUCKED_MUSIC_FACTOR, DuckEnvelope, FreshCues, LOOP_TAIL_CROSSFADE_S, MAXIMUM_QUEUED_VOICES,
    MINIMUM_LOOP_CROSSFADE_DURATION_S, MINIMUM_LOOP_CROSSFADE_MS, MusicChange,
    NOMINAL_VOLUME_RAMP_MS, NominalVolumeRamp, QueuedVoice, VoiceQueue, apply_local_mute,
    can_crossfade_loop, effective_music_volume, equal_power_gains, fresh_cues, is_voice_cue,
    loop_crossfade_duration_ms, music_change, should_start_loop_crossfade, volume_of,
};

fn cue(id: u64, target: Target) -> Cue {
    Cue {
        id,
        target,
        media: format!("sound-{id}.wav"),
        volume_percent: 80,
    }
}

fn track(media: &str, target: Target, volume_percent: u8, looping: bool) -> Track {
    Track {
        media: media.to_owned(),
        target,
        volume_percent,
        looping,
    }
}

#[test]
fn the_first_frame_only_learns_the_count_and_plays_nothing_from_before_the_page_opened() {
    let cues = [cue(5, Target::Both), cue(6, Target::Both)];
    assert_eq!(
        fresh_cues(None, 6, &cues, Device::Both),
        FreshCues {
            play: Vec::new(),
            seen: 6,
            missed: 0
        }
    );
}

#[test]
fn a_cue_is_played_once_when_a_late_reply_with_a_lower_count_arrives_between() {
    let six = [cue(5, Target::Both), cue(6, Target::Both)];
    let five = [cue(5, Target::Both)];
    let first = fresh_cues(Some(5), 6, &six, Device::Both);
    assert_eq!(first.play.iter().map(|cue| cue.id).collect::<Vec<_>>(), [6]);
    assert_eq!(first.seen, 6);
    let late = fresh_cues(Some(first.seen), 5, &five, Device::Both);
    assert!(late.play.is_empty());
    assert_eq!(
        late.seen, 6,
        "the count never goes down, so cue 6 does not become fresh again"
    );
    let again = fresh_cues(Some(late.seen), 6, &six, Device::Both);
    assert!(again.play.is_empty(), "counts 6, 5, 6 play cue 6 once");
}

#[test]
fn only_the_cues_meant_for_the_device_are_played_but_all_are_taken_in() {
    let cues = [
        cue(1, Target::Tv),
        cue(2, Target::Phone),
        cue(3, Target::Both),
    ];
    let on_phone = fresh_cues(Some(0), 3, &cues, Device::Phone);
    assert_eq!(
        on_phone.play.iter().map(|cue| cue.id).collect::<Vec<_>>(),
        [2, 3]
    );
    assert_eq!((on_phone.seen, on_phone.missed), (3, 0));
}

#[test]
fn cues_that_are_no_longer_kept_are_counted_as_missed_and_not_hidden() {
    let kept = [cue(9, Target::Both), cue(10, Target::Both)];
    let result = fresh_cues(Some(2), 10, &kept, Device::Both);
    assert_eq!(result.play.len(), 2);
    assert_eq!(result.missed, 6, "cues 3 to 8 were dropped by the host");
}

#[test]
fn music_is_started_stopped_kept_and_replaced() {
    let theme = track("theme.ogg", Target::Both, 80, true);
    assert_eq!(music_change(None, None), MusicChange::Keep);
    assert_eq!(music_change(None, Some(&theme)), MusicChange::Replace);
    assert_eq!(music_change(Some(&theme), None), MusicChange::Stop);
    assert_eq!(music_change(Some(&theme), Some(&theme)), MusicChange::Keep);
    assert_eq!(
        music_change(
            Some(&theme),
            Some(&track("other.ogg", Target::Both, 80, true))
        ),
        MusicChange::Replace
    );
    assert_eq!(
        music_change(
            Some(&theme),
            Some(&track("theme.ogg", Target::Tv, 80, true))
        ),
        MusicChange::Replace,
        "another set of screens is another playing"
    );
}

#[test]
fn a_change_of_volume_or_loop_is_made_in_place_and_does_not_restart_the_song() {
    let theme = track("theme.ogg", Target::Both, 80, true);
    assert_eq!(
        music_change(
            Some(&theme),
            Some(&track("theme.ogg", Target::Both, 40, true))
        ),
        MusicChange::Update {
            volume_percent: 40,
            looping: true
        }
    );
    assert_eq!(
        music_change(
            Some(&theme),
            Some(&track("theme.ogg", Target::Both, 80, false))
        ),
        MusicChange::Update {
            volume_percent: 80,
            looping: false
        }
    );
}

#[test]
fn a_volume_is_a_share_of_full_and_is_held_at_full() {
    assert_eq!(volume_of(0), 0.0);
    assert_eq!(volume_of(50), 0.5);
    assert_eq!(volume_of(100), 1.0);
    assert_eq!(volume_of(255), 1.0);
}

#[test]
fn the_master_volume_scales_each_sound_s_own_and_the_toggles_mute_without_losing_it() {
    let prefs = AudioPrefs {
        music_on: true,
        ..AudioPrefs::default()
    };
    assert_eq!(prefs.volume_percent, 80);
    assert!((prefs.volume_for(50) - 0.4).abs() < 1e-9);
    assert!((prefs.volume_for(100) - 0.8).abs() < 1e-9);
    let silent = AudioPrefs {
        volume_percent: 0,
        ..prefs
    };
    assert_eq!(silent.volume_for(100), 0.0);
    let full = AudioPrefs {
        volume_percent: 100,
        ..prefs
    };
    assert!((full.volume_for(30) - 0.3).abs() < 1e-9);
    assert!(prefs.music_plays());
    assert!(
        !AudioPrefs {
            music_on: false,
            ..prefs
        }
        .music_plays()
    );
    let muted = AudioPrefs {
        sound_on: false,
        ..prefs
    };
    assert!(!muted.music_plays(), "muted, the music is off too");
    assert!(muted.music_on, "and comes back with the sound");
    assert!(
        (muted.volume_for(50) - 0.4).abs() < 1e-9,
        "the volume is kept"
    );
}

#[test]
fn a_first_run_has_the_sound_on_the_music_off_and_a_volume_a_slider_can_reach() {
    let prefs = AudioPrefs::default();
    assert!(prefs.sound_on, "sound is harmless");
    assert!(
        !prefs.music_on,
        "composing music spends money, so it starts off"
    );
    assert!(!prefs.music_plays());
    assert!(prefs.volume_percent <= 100);
}

#[test]
fn voice_media_classification_separates_tts_narration_from_sfx_stings() {
    assert!(is_voice_cue("voice-1.mp3"));
    assert!(is_voice_cue("voice-37.mp3"));
    assert!(is_voice_cue("VOICE-2.ogg"));
    assert!(is_voice_cue("media/voice-9.mp3"));
    assert!(!is_voice_cue("sting-reveal.mp3"));
    assert!(!is_voice_cue("bell.mp3"));
    assert!(!is_voice_cue("voice-"));
    assert!(!is_voice_cue("tavern-music.mp3"));
}

#[test]
fn voice_queue_plays_narration_clips_strictly_sequentially_in_fifo_order() {
    let mut queue = VoiceQueue::default();
    let first = QueuedVoice {
        id: 2,
        media: "voice-1.mp3".to_owned(),
        volume_percent: 90,
    };
    let second = QueuedVoice {
        id: 3,
        media: "voice-2.mp3".to_owned(),
        volume_percent: 90,
    };
    let third = QueuedVoice {
        id: 4,
        media: "voice-3.mp3".to_owned(),
        volume_percent: 85,
    };

    // First voice clip starts immediately; subsequent clips wait instead of overlapping.
    assert_eq!(queue.enqueue(first.clone()), Some(first));
    assert_eq!(queue.active(), Some(2));
    assert_eq!(queue.enqueue(second.clone()), None);
    assert_eq!(queue.enqueue(third.clone()), None);
    assert_eq!(queue.pending_len(), 2);

    // Duplicate enqueue for an active or already queued cue is ignored.
    assert_eq!(queue.enqueue(second.clone()), None);
    assert_eq!(queue.pending_len(), 2);

    // Stale finish for a non-active cue does not interrupt the playing clip.
    assert_eq!(queue.finish(99), None);
    assert_eq!(queue.active(), Some(2));

    // When cue 2 ends (or fails), cue 3 starts next, then cue 4, then idle.
    assert_eq!(queue.finish(2), Some(second));
    assert_eq!(queue.active(), Some(3));
    assert_eq!(
        queue.finish(2),
        None,
        "duplicate ended/error for cue 2 ignored"
    );
    assert_eq!(queue.finish(3), Some(third));
    assert_eq!(queue.active(), Some(4));
    assert_eq!(queue.finish(4), None);
    assert_eq!(queue.active(), None);
    assert_eq!(queue.pending_len(), 0);
}

#[test]
fn voice_queue_stays_bounded_when_flooded_and_clears_on_restart() {
    let mut queue = VoiceQueue::default();
    let _ = queue.enqueue(QueuedVoice {
        id: 1,
        media: "voice-1.mp3".to_owned(),
        volume_percent: 80,
    });
    for id in 2..=(MAXIMUM_QUEUED_VOICES as u64 + 5) {
        assert_eq!(
            queue.enqueue(QueuedVoice {
                id,
                media: format!("voice-{id}.mp3"),
                volume_percent: 80,
            }),
            None
        );
    }
    assert_eq!(queue.pending_len(), MAXIMUM_QUEUED_VOICES);
    queue.clear();
    assert_eq!(queue.active(), None);
    assert_eq!(queue.pending_len(), 0);
}

#[test]
fn local_mute_override_survives_host_audio_pref_updates() {
    let host_on = AudioPrefs {
        sound_on: true,
        music_on: true,
        volume_percent: 85,
    };
    let muted = apply_local_mute(host_on, true);
    assert!(!muted.sound_on);
    assert!(muted.music_on);
    assert_eq!(muted.volume_percent, 85);

    let unmuted = apply_local_mute(host_on, false);
    assert!(unmuted.sound_on);

    let host_off = AudioPrefs {
        sound_on: false,
        ..host_on
    };
    assert!(!apply_local_mute(host_off, false).sound_on);
}

#[test]
fn equal_power_crossfade_maintains_constant_power_at_endpoints_and_midpoint() {
    assert_eq!(equal_power_gains(0.0), (1.0, 0.0));
    assert_eq!(equal_power_gains(-0.5), (1.0, 0.0));
    assert_eq!(equal_power_gains(1.0), (0.0, 1.0));
    assert_eq!(equal_power_gains(1.5), (0.0, 1.0));
    assert_eq!(equal_power_gains(f64::NAN), (0.0, 1.0));

    let (mid_out, mid_in) = equal_power_gains(0.5);
    let expected = std::f64::consts::FRAC_1_SQRT_2;
    assert!((mid_out - expected).abs() < 1e-9, "mid_out={mid_out}");
    assert!((mid_in - expected).abs() < 1e-9, "mid_in={mid_in}");
    assert!((mid_out * mid_out + mid_in * mid_in - 1.0).abs() < 1e-9);

    for step in 0..=20 {
        let progress = f64::from(step) / 20.0;
        let (out_gain, in_gain) = equal_power_gains(progress);
        assert!((0.0..=1.0).contains(&out_gain));
        assert!((0.0..=1.0).contains(&in_gain));
        assert!(
            (out_gain * out_gain + in_gain * in_gain - 1.0).abs() < 1e-9,
            "step={step} out={out_gain} in={in_gain}"
        );
    }
}

#[test]
fn loop_tail_crossfade_triggers_only_for_long_looping_tracks_in_tail_window() {
    assert!(!can_crossfade_loop(f64::NAN));
    assert!(!can_crossfade_loop(f64::INFINITY));
    assert!(!can_crossfade_loop(0.0));
    assert!(!can_crossfade_loop(MINIMUM_LOOP_CROSSFADE_DURATION_S));
    assert!(can_crossfade_loop(MINIMUM_LOOP_CROSSFADE_DURATION_S + 0.1));
    assert!(can_crossfade_loop(60.0));

    // Not looping, unknown duration, or short duration never starts a loop-tail handoff.
    assert!(!should_start_loop_crossfade(false, 60.0, 58.0));
    assert!(!should_start_loop_crossfade(true, f64::NAN, 58.0));
    assert!(!should_start_loop_crossfade(true, 5.5, 4.0));
    assert!(!should_start_loop_crossfade(true, 60.0, f64::NAN));

    // Before the tail window: stays on single deck.
    assert!(!should_start_loop_crossfade(
        true,
        60.0,
        60.0 - LOOP_TAIL_CROSSFADE_S - 0.1
    ));

    // Inside the tail window (0 < remaining <= 2.5s): starts alternate deck at 0:00.
    assert!(should_start_loop_crossfade(
        true,
        60.0,
        60.0 - LOOP_TAIL_CROSSFADE_S
    ));
    assert!(should_start_loop_crossfade(true, 60.0, 58.5));
    assert!(!should_start_loop_crossfade(true, 60.0, 60.0));
    assert!(!should_start_loop_crossfade(true, 60.0, 60.5));

    // Duration is clamped between the minimum ramp and the tail window.
    assert!((loop_crossfade_duration_ms(60.0, 57.5) - 2_500.0).abs() < 1e-9);
    assert!((loop_crossfade_duration_ms(60.0, 58.8) - 1_200.0).abs() < 1e-9);
    assert!((loop_crossfade_duration_ms(60.0, 59.95) - MINIMUM_LOOP_CROSSFADE_MS).abs() < 1e-9);
}

#[test]
fn voice_ducking_envelope_ramps_smoothly_and_scales_through_prefs_and_crossfade() {
    assert_eq!(AUDIO_MIX_TICK_MS, 25);
    assert!((DUCKED_MUSIC_FACTOR - 0.50).abs() < 1e-9);
    assert!((DUCK_ATTACK_MS - 650.0).abs() < 1e-9);
    assert!((DUCK_HOLD_MS - 1_600.0).abs() < 1e-9);
    assert!((DUCK_RELEASE_MS - 2_400.0).abs() < 1e-9);

    let mut duck = DuckEnvelope::default();
    assert_eq!(duck.gain(), 1.0);
    assert!(!duck.is_ducked());
    assert!(!duck.is_ramping());
    assert!(!duck.is_holding());

    // Voice starts: smoothly eases 1.0 -> 0.50 over DUCK_ATTACK_MS (650ms) on a cosine S-curve.
    duck.set_voice_active(true);
    assert!(duck.is_ducked());
    assert!(duck.is_ramping());
    let quarter_attack = duck.step(DUCK_ATTACK_MS * 0.25);
    let linear_quarter = 1.0 - (1.0 - DUCKED_MUSIC_FACTOR) * 0.25;
    assert!(
        quarter_attack > linear_quarter,
        "cosine ease-in starts gentler than linear: {quarter_attack} vs {linear_quarter}"
    );
    let mid_attack = duck.step(DUCK_ATTACK_MS * 0.25);
    assert!(
        (mid_attack - (1.0 + DUCKED_MUSIC_FACTOR) / 2.0).abs() < 1e-9,
        "mid_attack={mid_attack}"
    );
    let ducked = duck.step(DUCK_ATTACK_MS / 2.0);
    assert!((ducked - DUCKED_MUSIC_FACTOR).abs() < 1e-9);
    assert!(!duck.is_ramping());

    // Changing AudioPrefs (set_prefs) or scene nominal volume (sync_music) keeps ducking intact.
    let prefs_a = AudioPrefs {
        sound_on: true,
        music_on: true,
        volume_percent: 100,
    };
    let prefs_b = AudioPrefs {
        volume_percent: 50,
        ..prefs_a
    };
    let full_nominal = effective_music_volume(34.0, prefs_a, 1.0, 1.0);
    let ducked_nominal = effective_music_volume(34.0, prefs_a, duck.gain(), 1.0);
    assert!((ducked_nominal - full_nominal * DUCKED_MUSIC_FACTOR).abs() < 1e-9);

    let after_set_prefs = effective_music_volume(34.0, prefs_b, duck.gain(), 1.0);
    assert!((after_set_prefs - 0.34 * 0.50 * DUCKED_MUSIC_FACTOR).abs() < 1e-9);

    let after_sync_music_mid_crossfade = effective_music_volume(28.0, prefs_b, duck.gain(), 0.5);
    assert!(
        (after_sync_music_mid_crossfade - 0.28 * 0.50 * DUCKED_MUSIC_FACTOR * 0.5).abs() < 1e-9
    );

    // Voice queue becomes idle: holds at DUCKED_MUSIC_FACTOR for DUCK_HOLD_MS (1600ms) first,
    // staying `is_ramping() == true` so the mix loop remains alive.
    duck.set_voice_active(false);
    assert!(!duck.is_ducked());
    assert!(duck.is_holding());
    assert!(duck.is_ramping());
    let still_holding = duck.step(DUCK_HOLD_MS * 0.5);
    assert!(
        (still_holding - DUCKED_MUSIC_FACTOR).abs() < 1e-9,
        "gain stays flat during hold: {still_holding}"
    );
    assert!(duck.is_holding());
    assert!(duck.is_ramping());

    // After the hold completes, music smoothly eases 0.50 -> 1.0 over DUCK_RELEASE_MS (2400ms).
    let mid_release = duck.step(DUCK_HOLD_MS * 0.5 + DUCK_RELEASE_MS / 2.0);
    assert!(!duck.is_holding());
    assert!(
        (mid_release - (1.0 + DUCKED_MUSIC_FACTOR) / 2.0).abs() < 1e-9,
        "mid_release={mid_release}"
    );

    // Another voice arriving mid-release turns around smoothly without jumping.
    duck.set_voice_active(true);
    let re_ducked = duck.step(DUCK_ATTACK_MS / 2.0);
    assert!((re_ducked - DUCKED_MUSIC_FACTOR).abs() < 1e-9);

    // Final release waits through hold and then returns cleanly to 1.0.
    duck.set_voice_active(false);
    let restored = duck.step(DUCK_HOLD_MS + DUCK_RELEASE_MS);
    assert!((restored - 1.0).abs() < 1e-9);
    assert!(!duck.is_ramping());
    assert!(!duck.is_holding());
}

#[test]
fn consecutive_voice_clips_during_duck_hold_cancel_release_with_zero_pumping() {
    let mut duck = DuckEnvelope::default();
    duck.set_voice_active(true);
    let _ = duck.step(DUCK_ATTACK_MS);
    assert!((duck.gain() - DUCKED_MUSIC_FACTOR).abs() < 1e-9);

    // First clip finishes: hold begins, gain stays completely flat across 1.2s of pause.
    duck.set_voice_active(false);
    for _ in 0..48 {
        let gain = duck.step(f64::from(AUDIO_MIX_TICK_MS));
        assert!(
            (gain - DUCKED_MUSIC_FACTOR).abs() < 1e-9,
            "music must not swell between consecutive clips: {gain}"
        );
    }
    assert!(duck.is_holding());
    assert!(duck.is_ramping());

    // Next voice clip arrives during the hold: hold cancels with zero dip or bump.
    duck.set_voice_active(true);
    assert!(!duck.is_holding());
    assert!(!duck.is_ramping());
    assert!((duck.gain() - DUCKED_MUSIC_FACTOR).abs() < 1e-9);
    assert!((duck.step(100.0) - DUCKED_MUSIC_FACTOR).abs() < 1e-9);
}

#[test]
fn nominal_volume_ramp_eases_smoothly_and_reverses_without_snapping() {
    assert!((NOMINAL_VOLUME_RAMP_MS - 1_800.0).abs() < 1e-9);

    let mut ramp = NominalVolumeRamp::new(30);
    assert_eq!(ramp.current_percent(), 30.0);
    assert_eq!(ramp.target_percent(), 30.0);
    assert!(!ramp.is_ramping());

    // Tempo updates nominal volume 30 -> 70: never jumps on tick 0, eases over 1800ms.
    ramp.set_target(70);
    assert!(ramp.is_ramping());
    assert_eq!(ramp.current_percent(), 30.0, "never snaps immediately");
    assert_eq!(ramp.target_percent(), 70.0);

    // Repeated same-target call mid-ramp does not reset elapsed progress.
    let quarter = ramp.step(NOMINAL_VOLUME_RAMP_MS * 0.25);
    assert!(
        quarter > 30.0 && quarter < 40.0,
        "cosine ease-in: {quarter}"
    );
    ramp.set_target(70);
    let mid = ramp.step(NOMINAL_VOLUME_RAMP_MS * 0.25);
    assert!((mid - 50.0).abs() < 1e-9, "exact midpoint: {mid}");

    // Mid-ramp reversal to 40 starts from 50 with zero discontinuity.
    ramp.set_target(40);
    assert!((ramp.current_percent() - 50.0).abs() < 1e-9);
    let halfway_back = ramp.step(NOMINAL_VOLUME_RAMP_MS * 0.5);
    assert!((halfway_back - 45.0).abs() < 1e-9);
    let done = ramp.step(NOMINAL_VOLUME_RAMP_MS * 0.5);
    assert!((done - 40.0).abs() < 1e-9);
    assert!(!ramp.is_ramping());

    // Smooth float percent flows directly into effective_music_volume without u8 quantization.
    let prefs = AudioPrefs {
        sound_on: true,
        music_on: true,
        volume_percent: 100,
    };
    let vol = effective_music_volume(42.5, prefs, 0.5, 1.0);
    assert!((vol - 0.2125).abs() < 1e-9, "vol={vol}");
}
