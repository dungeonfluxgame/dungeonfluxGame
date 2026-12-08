use crate::finisher::{
    Drama, FinisherCue, FinisherEntry, FinisherList, FinisherQueue, FinisherReason, FinisherState,
    KILL_MOMENT_MS, PLAY_WINDOW_MS, RECAP_DELAY_MS,
};

fn entry(id: u64, state: FinisherState) -> FinisherEntry {
    FinisherEntry {
        id,
        seq: id * 10,
        attacker: "Vex".to_owned(),
        target: "Goblin 2".to_owned(),
        move_name: Some("Rapier".to_owned()),
        drama: Drama::Critical,
        state,
        reason: None,
        clip: (state == FinisherState::Ready).then(|| format!("{id:064x}")),
        audio: false,
    }
}

fn list(entries: Vec<FinisherEntry>) -> FinisherList {
    FinisherList {
        enabled: true,
        finishers: entries,
        battle: 0,
        battle_ended: false,
    }
}

fn ended(entries: Vec<FinisherEntry>, battle: u64) -> FinisherList {
    FinisherList {
        battle,
        battle_ended: true,
        ..list(entries)
    }
}

fn recapped(cues: &[FinisherCue]) -> Vec<u64> {
    cues.iter()
        .filter_map(|cue| match cue {
            FinisherCue::Play {
                entry, recap: true, ..
            } => Some(entry.id),
            FinisherCue::Play { .. } | FinisherCue::Skip { .. } => None,
        })
        .collect()
}

fn primed() -> FinisherQueue {
    let mut queue = FinisherQueue::default();
    assert!(queue.cues(&list(Vec::new()), 0.0).is_empty());
    queue
}

fn played(cues: &[FinisherCue]) -> Vec<u64> {
    cues.iter()
        .filter_map(|cue| match cue {
            FinisherCue::Play { entry, .. } => Some(entry.id),
            FinisherCue::Skip { .. } => None,
        })
        .collect()
}

#[test]
fn a_ready_clip_waits_for_its_kill_moment_and_then_plays_once() {
    let mut queue = primed();
    let ready = list(vec![entry(1, FinisherState::Ready)]);

    assert!(queue.cues(&ready, 1000.0).is_empty(), "first seen now");
    assert!(queue.cues(&ready, 1000.0 + KILL_MOMENT_MS - 1.0).is_empty());
    let cues = queue.cues(&ready, 1000.0 + KILL_MOMENT_MS);

    assert_eq!(played(&cues), vec![1]);
    assert!(queue.is_playing());
    queue.finished();
    assert!(queue.cues(&ready, 9000.0).is_empty(), "never twice");
}

#[test]
fn finishers_listed_before_the_page_opened_are_never_played() {
    let mut queue = FinisherQueue::default();
    let ready = list(vec![entry(1, FinisherState::Ready)]);

    assert!(queue.cues(&ready, 0.0).is_empty());
    assert!(queue.cues(&ready, 10_000.0).is_empty());
}

#[test]
fn one_clip_plays_at_a_time_and_the_next_follows_when_it_finishes() {
    let mut queue = primed();
    let both = list(vec![
        entry(1, FinisherState::Ready),
        entry(2, FinisherState::Ready),
    ]);
    queue.cues(&both, 0.0);

    assert_eq!(played(&queue.cues(&both, KILL_MOMENT_MS)), vec![1]);
    assert!(played(&queue.cues(&both, KILL_MOMENT_MS + 500.0)).is_empty());
    queue.finished();
    assert_eq!(played(&queue.cues(&both, KILL_MOMENT_MS + 600.0)), vec![2]);
}

#[test]
fn a_clip_not_ready_within_the_play_window_waits_for_the_recap() {
    let mut queue = primed();
    queue.cues(&list(vec![entry(1, FinisherState::Pending)]), 0.0);

    let cues = queue.cues(
        &list(vec![entry(1, FinisherState::Ready)]),
        PLAY_WINDOW_MS + 1.0,
    );

    assert_eq!(
        cues,
        vec![FinisherCue::Skip {
            id: 1,
            reason: FinisherReason::LateRecap,
            waited_ms: PLAY_WINDOW_MS + 1.0,
        }]
    );
}

#[test]
fn late_clips_play_in_order_after_the_battle_ends_and_its_moment_has_passed() {
    let mut queue = primed();
    let pending = vec![
        entry(1, FinisherState::Pending),
        entry(2, FinisherState::Pending),
    ];
    queue.cues(&list(pending.clone()), 0.0);
    let late = PLAY_WINDOW_MS + 1.0;
    assert!(recapped(&queue.cues(&list(pending), late)).is_empty());
    let ready = vec![
        entry(1, FinisherState::Ready),
        entry(2, FinisherState::Ready),
    ];

    assert!(
        queue.cues(&list(ready.clone()), late + 1000.0).is_empty(),
        "never live once late, nor before the battle ends"
    );
    let end = late + 2000.0;
    assert!(queue.cues(&ended(ready.clone(), 0), end).is_empty());
    assert!(
        queue
            .cues(&ended(ready.clone(), 0), end + RECAP_DELAY_MS - 1.0)
            .is_empty()
    );
    let first = queue.cues(&ended(ready.clone(), 0), end + RECAP_DELAY_MS);
    assert_eq!(recapped(&first), vec![1]);
    let waited = match &first[0] {
        FinisherCue::Play { waited_ms, .. } => *waited_ms,
        FinisherCue::Skip { .. } => panic!("a recap play"),
    };
    assert_eq!(waited, end + RECAP_DELAY_MS, "seen at 0");
    assert!(
        queue
            .cues(&ended(ready.clone(), 0), end + RECAP_DELAY_MS + 500.0)
            .is_empty(),
        "one at a time"
    );
    queue.finished();
    let second = queue.cues(&ended(ready.clone(), 0), end + RECAP_DELAY_MS + 600.0);
    assert_eq!(recapped(&second), vec![2]);
    queue.finished();
    assert!(
        queue
            .cues(&ended(ready, 0), end + RECAP_DELAY_MS * 3.0)
            .is_empty(),
        "never twice"
    );
}

#[test]
fn a_late_clip_the_host_gave_up_on_or_a_restart_leaves_the_recap() {
    let mut queue = primed();
    let pending = vec![
        entry(1, FinisherState::Pending),
        entry(2, FinisherState::Pending),
    ];
    queue.cues(&list(pending.clone()), 0.0);
    queue.cues(&list(pending), PLAY_WINDOW_MS + 1.0);
    let mut failed = entry(1, FinisherState::Skipped);
    failed.reason = Some(FinisherReason::Deadline);
    let after = PLAY_WINDOW_MS + 2.0 + RECAP_DELAY_MS;
    queue.cues(
        &ended(vec![failed.clone(), entry(2, FinisherState::Pending)], 0),
        PLAY_WINDOW_MS + 2.0,
    );

    let cues = queue.cues(
        &ended(vec![failed.clone(), entry(2, FinisherState::Ready)], 0),
        after,
    );
    assert_eq!(recapped(&cues), vec![2], "the failed one is dropped");
    queue.finished();

    let mut restarted = primed();
    let pending = vec![entry(3, FinisherState::Pending)];
    restarted.cues(&list(pending.clone()), 0.0);
    restarted.cues(&list(pending), PLAY_WINDOW_MS + 1.0);
    let ready = vec![entry(3, FinisherState::Ready)];
    restarted.cues(&ended(ready.clone(), 1), PLAY_WINDOW_MS + 2.0);
    assert!(
        restarted
            .cues(&ended(ready, 1), PLAY_WINDOW_MS + 2.0 + RECAP_DELAY_MS)
            .is_empty(),
        "the restarted battle has no recap of the old one"
    );
}

#[test]
fn a_finisher_the_host_skipped_is_settled_without_a_page_cue() {
    let mut queue = primed();
    let mut skipped = entry(1, FinisherState::Skipped);
    skipped.reason = Some(FinisherReason::BattleCap);

    assert!(queue.cues(&list(vec![skipped.clone()]), 0.0).is_empty());
    assert!(
        queue
            .cues(&list(vec![skipped]), PLAY_WINDOW_MS * 2.0)
            .is_empty()
    );
}

#[test]
fn closed_keys_read_back_as_themselves() {
    for drama in Drama::ALL {
        assert_eq!(Drama::from_key(drama.key()), Some(drama));
    }
    for reason in FinisherReason::ALL {
        assert_eq!(FinisherReason::from_key(reason.key()), Some(reason));
    }
}
