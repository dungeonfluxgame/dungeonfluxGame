//! Which cues are new, and what a change of music means.

use crate::controls::Device;
use crate::scene::{Cue, Target, Track};
use crate::sound_plan::{
    AudioPrefs, FreshCues, MAXIMUM_QUEUED_VOICES, MusicChange, QueuedVoice, VoiceQueue,
    apply_local_mute, fresh_cues, is_voice_cue, music_change, volume_of,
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
