use crate::audio_music::{
    MusicAction, MusicFollower, NarrationOnce, SILENCE_FADE_MS, STALE_STINGER_MS,
    STINGER_MOMENT_MS, StingerMoments, stinger_rank,
};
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
        at_seq: 0,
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
        at_seq: 0,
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

#[test]
fn a_stinger_and_a_cue_carry_the_event_whose_dice_they_wait_for() {
    let mut follower = MusicFollower::default();
    let mut down = stinger(1, 100);
    down.at_seq = 128;
    let mut combat = cue(1, 0, 0, 45_000);
    combat.at_seq = 127;
    let actions = follower.follow(Some(&music(1, Some(combat), vec![down])));
    assert!(
        actions
            .iter()
            .any(|action| matches!(action, MusicAction::Start { at_seq: 127, .. }))
    );
    assert!(
        actions
            .iter()
            .any(|action| matches!(action, MusicAction::Stinger { at_seq: 128, .. }))
    );
}

#[test]
fn a_dm_line_is_taken_once_and_a_restart_counts_again() {
    let mut lines = NarrationOnce::default();
    assert!(lines.take(1));
    assert!(!lines.take(1), "the same line handed over again");
    assert!(lines.take(3));
    assert!(!lines.take(2), "an older line read late");
    lines.clear();
    assert!(lines.take(1), "a restarted battle's first line");
}

#[test]
fn a_heros_death_sounds_one_stinger_the_most_important_of_its_moment() {
    // The page plays the ready stingers most important first, as the mixer does.
    let mut ready = vec!["hero_down", "hero_dead"];
    ready.sort_by_key(|kind| std::cmp::Reverse(stinger_rank(kind)));
    let mut moments = StingerMoments::default();
    let sounded: Vec<_> = ready
        .into_iter()
        .filter(|kind| moments.admit(kind, 1_000.0, []))
        .collect();
    assert_eq!(sounded, ["hero_dead"]);
    assert!(
        !moments.admit("hero_down", 1_400.0, []),
        "a lower one read later in the moment is dropped"
    );
    assert!(!moments.admit("critical", 1_500.0, []));
    assert!(
        moments.admit("defeat", 2_000.0, []),
        "a higher one is never held back"
    );
    assert!(
        moments.admit("battle_start", 2_000.0 + STINGER_MOMENT_MS, []),
        "the next moment sounds its own"
    );
}

#[test]
fn a_critical_gives_way_to_a_higher_stinger_waiting_for_its_dice() {
    let mut moments = StingerMoments::default();
    assert!(!moments.admit("critical", 0.0, ["hero_down"]));
    assert!(moments.admit("hero_down", 300.0, []));
    assert!(moments.admit("fumble", 300.0 + STINGER_MOMENT_MS, ["battle_start"]));
    let order = [
        "defeat",
        "hero_dead",
        "hero_down",
        "boss_down",
        "critical",
        "battle_start",
        "unknown",
    ];
    assert!(
        order
            .windows(2)
            .all(|pair| stinger_rank(pair[0]) > stinger_rank(pair[1]))
    );
}
