use crate::audio_music::{MusicAction, MusicFollower, SILENCE_FADE_MS, STALE_STINGER_MS};
use crate::wire::{MusicCueView, MusicPhase, MusicView, StingerView};

fn cue(seq: u64, offset_ms: u32, elapsed_ms: u64, loop_ms: u32) -> MusicCueView {
    MusicCueView {
        seq,
        profile: "combat".to_owned(),
        track: format!("track-{seq}"),
        address: format!("/battle/music/track-{seq}"),
        offset_ms,
        elapsed_ms,
        loop_ms,
        looping: true,
        crossfade_ms: 2000,
        gain: 0.8,
    }
}

fn music(epoch: u64, cue: Option<MusicCueView>, stingers: Vec<StingerView>) -> MusicView {
    MusicView {
        epoch,
        phase: MusicPhase::Build,
        intensity: 0.4,
        cue,
        stingers,
    }
}

fn stinger(seq: u64, age_ms: u64) -> StingerView {
    StingerView {
        seq,
        kind: "hero_down".to_owned(),
        track: "sting".to_owned(),
        address: "/battle/music/sting".to_owned(),
        gain: 1.0,
        age_ms,
        duck_ms: 2500,
    }
}

fn starts(actions: &[MusicAction]) -> Vec<(String, u64)> {
    actions
        .iter()
        .filter_map(|action| match action {
            MusicAction::Start {
                track, position_ms, ..
            } => Some((track.clone(), *position_ms)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_cue_starts_where_the_host_is_in_it_and_keeps_playing_across_reads() {
    let mut follower = MusicFollower::default();
    let first = follower.follow(Some(&music(1, Some(cue(1, 1000, 50_500, 45_000)), vec![])));
    assert_eq!(
        starts(&first),
        vec![("track-1".to_owned(), 6_500)],
        "(1000 + 50500) % 45000"
    );
    let again = follower.follow(Some(&music(1, Some(cue(1, 1000, 52_000, 45_000)), vec![])));
    assert!(again.is_empty(), "the same seq never restarts");
    let next = follower.follow(Some(&music(1, Some(cue(2, 0, 0, 0)), vec![])));
    assert_eq!(starts(&next), vec![("track-2".to_owned(), 0)]);
}

#[test]
fn a_new_epoch_starts_its_cue_again_and_silence_fades_out() {
    let mut follower = MusicFollower::default();
    follower.follow(Some(&music(1, Some(cue(1, 0, 0, 0)), vec![])));
    let replay = follower.follow(Some(&music(2, Some(cue(1, 0, 3_000, 0)), vec![])));
    assert_eq!(starts(&replay), vec![("track-1".to_owned(), 3_000)]);
    let silent = follower.follow(Some(&music(2, None, vec![])));
    assert_eq!(silent, vec![MusicAction::Stop { crossfade_ms: 2000 }]);
    follower.follow(Some(&music(2, Some(cue(3, 0, 0, 0)), vec![])));
    let gone = follower.follow(None);
    assert_eq!(
        gone,
        vec![MusicAction::Stop {
            crossfade_ms: SILENCE_FADE_MS
        }]
    );
    assert!(follower.follow(None).is_empty(), "nothing left to stop");
}

#[test]
fn each_stinger_plays_once_and_a_stale_one_is_skipped() {
    let mut follower = MusicFollower::default();
    let view = music(
        1,
        None,
        vec![stinger(1, 200), stinger(2, STALE_STINGER_MS + 1)],
    );
    let actions = follower.follow(Some(&view));
    assert!(matches!(
        &actions[0],
        MusicAction::Stinger { duck_ms: 2500, .. }
    ));
    assert!(matches!(&actions[1], MusicAction::SkipStinger { .. }));
    assert!(follower.follow(Some(&view)).is_empty(), "played once");
    let restarted = follower.follow(Some(&music(2, None, vec![stinger(1, 100)])));
    assert_eq!(restarted.len(), 1, "a new epoch counts its stingers again");
}
