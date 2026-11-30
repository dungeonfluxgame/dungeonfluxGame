//! The session page's transition table (`state/table_flow.rs`) under a controlled clock: the
//! test says what time it is before each reply and timer, as the runtime does.

use super::*;
use crate::{
    state::ReplayBlock,
    wire::{ApiError, ErrorCode},
    wire_campaign::{
        GameLaunchView, PlacementAction, PlacementView, QrModules, Reason, StartStage, StartView,
        StopReason, TableActionRequest,
    },
};

const SESSION: &str = "5e";

fn view(table: PlacementView, revision: u64, poll_seconds: u32) -> GameLaunchView {
    let has_links = table.has_links();
    GameLaunchView {
        session_id: SESSION.to_owned(),
        campaign_id: "ca".to_owned(),
        campaign_name: "The Drowned Lantern".to_owned(),
        has_started: false,
        can_manage: true,
        poll_seconds,
        revision,
        table,
        start: StartView::NotRequested,
        offered_action: None,
        change_in_progress: false,
        funding_needed: false,
        is_simulated: false,
        reports_seen: true,
        display_url: has_links.then(|| "https://x.tables.example/tv?k=a".to_owned()),
        join_url: has_links.then(|| "https://x.tables.example/play?k=a&code=ABC234".to_owned()),
        join_qr: has_links.then(|| QrModules {
            width: 1,
            dark: "1".to_owned(),
        }),
        room_code: has_links.then(|| "ABC234".to_owned()),
    }
}

fn offered(mut view: GameLaunchView, action: PlacementAction) -> GameLaunchView {
    view.offered_action = Some(action);
    view
}

/// The page's monotonic clock reads `now_ms`; the wall clock is set far from it, so a test that
/// passes reads only the monotonic one.
fn at(model: &mut Model, now_ms: u64) {
    model.update(Msg::Clock {
        now_ms: now_ms + WALL_OFFSET_MS,
        elapsed_ms: now_ms,
    });
}

/// Where the wall clock is relative to the page's monotonic clock in these tests.
const WALL_OFFSET_MS: u64 = 1_700_000_000_000;

fn reply_at(model: &mut Model, now_ms: u64, reply: Reply) -> Vec<Effect> {
    at(model, now_ms);
    deliver(model, reply)
}

fn read_ok(model: &mut Model, now_ms: u64, view: GameLaunchView) -> Vec<Effect> {
    reply_at(model, now_ms, Reply::GameLaunch(Ok(view)))
}

fn fire(model: &mut Model, now_ms: u64) -> Vec<Effect> {
    at(model, now_ms);
    model.update(Msg::TimerFired {
        generation: model.generation,
    })
}

fn timer_delay(effects: &[Effect]) -> Option<u32> {
    effects.iter().find_map(|effect| match effect {
        Effect::PollAfter { delay_ms, .. } => Some(*delay_ms),
        _ => None,
    })
}

fn count_timers(effects: &[Effect]) -> usize {
    effects
        .iter()
        .filter(|effect| matches!(effect, Effect::PollAfter { .. }))
        .count()
}

fn read_calls(effects: &[Effect]) -> usize {
    calls(effects)
        .into_iter()
        .filter(|call| matches!(call, ApiCall::GameLaunch { .. }))
        .count()
}

/// The page after its first read (at 0 ms) and the timer that sent the next read (at 5 s), so one
/// read is in flight and no timer is armed for it.
fn play_model(first: GameLaunchView) -> Model {
    let mut model = booted(
        Route::Play {
            session_id: SESSION.to_owned(),
        },
        signed_in(true),
    );
    read_ok(&mut model, 0, first);
    issue(&mut model, OperationSlot::Primary, "op-1");
    fire(&mut model, 5_000);
    model
}

fn screen(model: &Model) -> &PlayScreen {
    let Screen::Play(screen) = &model.screen else {
        panic!("the session page is open");
    };
    screen
}

fn snapshot(model: &Model) -> &GameLaunchView {
    screen(model).launch.ready().expect("a table was read")
}

fn open_table_call(operation: &str, revision: u64) -> ApiCall {
    ApiCall::OpenTable {
        session_id: SESSION.to_owned(),
        request: TableActionRequest {
            operation: operation.to_owned(),
            revision,
        },
    }
}

#[test]
fn opening_the_page_reads_the_table_and_asks_for_an_operation_id() {
    let model = booted(
        Route::Play {
            session_id: SESSION.to_owned(),
        },
        signed_in(true),
    );
    assert!(matches!(model.screen, Screen::Play(_)));
    let mut model = model;
    let effects = model.update(Msg::LocationChanged(Route::Play {
        session_id: SESSION.to_owned(),
    }));
    assert_eq!(read_calls(&effects), 1);
    assert!(effects.iter().any(|effect| matches!(
        effect,
        Effect::IssueOperation {
            slot: OperationSlot::Primary,
            ..
        }
    )));
}

#[test]
fn an_answered_read_replaces_the_snapshot_and_arms_one_timer_one_interval_after_the_read_started() {
    let mut model = play_model(view(PlacementView::NotOpened, 1, 3));
    // The read went out at 5 s and was answered at 5.5 s: the next is due 2 s after it started.
    let effects = read_ok(
        &mut model,
        5_500,
        view(PlacementView::Queued { position: 2 }, 2, 3),
    );
    assert_eq!(
        snapshot(&model).table,
        PlacementView::Queued { position: 2 }
    );
    assert_eq!(count_timers(&effects), 1);
    assert_eq!(timer_delay(&effects), Some(1_500));
    // The timer asks again, and the answer arms the next one.
    let fired = fire(&mut model, 7_000);
    assert_eq!(read_calls(&fired), 1);
    let next = read_ok(
        &mut model,
        7_500,
        view(PlacementView::Queued { position: 1 }, 3, 3),
    );
    assert_eq!(count_timers(&next), 1, "one timer per answer");
    assert_eq!(timer_delay(&next), Some(1_500));
    // A read that takes longer than the interval is followed at once, never a whole interval later.
    let fired = fire(&mut model, 9_000);
    assert_eq!(read_calls(&fired), 1);
    let slow = read_ok(
        &mut model,
        15_000,
        view(PlacementView::Queued { position: 1 }, 4, 3),
    );
    assert_eq!(timer_delay(&slow), Some(1));
}

#[test]
fn the_interval_never_exceeds_two_seconds_so_a_stop_shows_within_five_with_the_read_deadline() {
    for (poll_seconds, delay_ms) in [(0, 1_000), (3, 2_000), (5, 2_000), (60, 2_000)] {
        let mut model = play_model(view(PlacementView::NotOpened, 1, poll_seconds));
        let effects = read_ok(
            &mut model,
            5_000,
            view(PlacementView::NotOpened, 1, poll_seconds),
        );
        assert_eq!(timer_delay(&effects), Some(delay_ms), "poll {poll_seconds}");
    }
}

#[test]
fn a_stop_that_happens_just_after_a_read_is_shown_within_five_seconds_of_that_read_starting() {
    // The page reads at 5 s (a table still ready), the table stops at 5.1 s, and the next read goes
    // out one interval (5 s) after the first started, not one after it was answered.
    let mut model = play_model(view(PlacementView::Ready, 1, 5));
    read_ok(&mut model, 5_900, view(PlacementView::Ready, 1, 5));
    let next = fire(&mut model, 7_000);
    assert_eq!(read_calls(&next), 1, "the next read starts at 5 s + 2 s");
    read_ok(
        &mut model,
        7_800,
        view(
            PlacementView::Stopped {
                reason: StopReason::Ended,
            },
            2,
            5,
        ),
    );
    assert_eq!(
        snapshot(&model).table,
        PlacementView::Stopped {
            reason: StopReason::Ended
        }
    );
    assert_eq!(
        read_calls(&fire(&mut model, 15_000)),
        0,
        "an ended table is not asked again"
    );
}

#[test]
fn a_read_answered_under_an_older_generation_is_dropped() {
    let mut model = play_model(offered(
        view(PlacementView::NotOpened, 1, 3),
        PlacementAction::OpenTable,
    ));
    let old = model.generation;
    click_action(&mut model, Intent::OpenTable);
    assert_eq!(model.generation, old + 1);
    let late = model.update(Msg::Replied {
        generation: old,
        reply: Reply::GameLaunch(Ok(view(PlacementView::Ready, 9, 3))),
    });
    assert!(late.is_empty());
    assert_eq!(
        snapshot(&model).revision,
        1,
        "the overtaken read changed nothing"
    );
    let stale_timer = model.update(Msg::TimerFired { generation: old });
    assert!(stale_timer.is_empty());
}

#[test]
fn a_failed_read_keeps_the_snapshot_and_shows_reconnecting_until_a_good_answer() {
    let mut model = play_model(view(PlacementView::Ready, 1, 3));
    reply_at(
        &mut model,
        5_001,
        Reply::GameLaunch(Err(ApiError::of(ErrorCode::Unavailable))),
    );
    assert!(screen(&model).reconnecting);
    assert_eq!(
        snapshot(&model).table,
        PlacementView::Ready,
        "the snapshot stays"
    );
    assert!(snapshot(&model).display_url.is_some(), "so do the links");
    read_ok(&mut model, 12_000, view(PlacementView::Ready, 1, 3));
    assert!(!screen(&model).reconnecting);
}

#[test]
fn the_backoff_between_failed_reads_is_poll_times_two_to_the_failures_up_to_thirty_seconds() {
    // No links on this table, so only the read timer is armed.
    let mut model = play_model(view(PlacementView::NotOpened, 1, 3));
    let mut now = 5_000;
    for expected in [4_000, 8_000, 16_000, 30_000, 30_000] {
        now += 10;
        let effects = reply_at(
            &mut model,
            now,
            Reply::GameLaunch(Err(ApiError::of(ErrorCode::Unavailable))),
        );
        assert_eq!(timer_delay(&effects), Some(expected), "failure at {now}");
        now += u64::from(expected);
        assert_eq!(read_calls(&fire(&mut model, now)), 1);
    }
    // A good answer returns to the poll interval.
    let effects = read_ok(&mut model, now + 10, view(PlacementView::NotOpened, 1, 3));
    assert_eq!(
        timer_delay(&effects),
        Some(1_990),
        "one interval after the read started"
    );
}

#[test]
fn links_go_out_of_date_after_thirty_seconds_without_a_good_answer_even_with_a_read_stalled() {
    let mut model = booted(
        Route::Play {
            session_id: SESSION.to_owned(),
        },
        signed_in(true),
    );
    let armed = read_ok(&mut model, 0, view(PlacementView::Ready, 1, 5));
    assert_eq!(timer_delay(&armed), Some(2_000));
    // The read goes out at 2 s and never answers; the cutoff still has its own timer.
    let sent = fire(&mut model, 2_000);
    assert_eq!(read_calls(&sent), 1);
    assert_eq!(timer_delay(&sent), Some(28_000), "armed for the 30 s mark");
    assert!(!screen(&model).links_stale);
    let cutoff = fire(&mut model, 30_000);
    assert!(screen(&model).links_stale);
    assert_eq!(
        read_calls(&cutoff),
        0,
        "no second read while one is in flight"
    );
    // A good answer brings the links back.
    read_ok(&mut model, 31_000, view(PlacementView::Ready, 2, 5));
    assert!(!screen(&model).links_stale);
}

#[test]
fn a_not_found_or_forbidden_read_clears_the_snapshot_and_stops_asking() {
    for code in [ErrorCode::NotFound, ErrorCode::Forbidden] {
        let mut model = play_model(view(PlacementView::Ready, 1, 3));
        let effects = reply_at(&mut model, 5, Reply::GameLaunch(Err(ApiError::of(code))));
        assert!(screen(&model).launch.ready().is_none(), "{code:?}");
        assert_eq!(count_timers(&effects), 0);
        assert_eq!(read_calls(&fire(&mut model, 6_000)), 0);
    }
}

#[test]
fn an_ended_table_stops_all_requests_and_a_crashed_one_keeps_asking() {
    for (reason, keeps_asking) in [
        (StopReason::Ended, false),
        (StopReason::Abandoned, false),
        (StopReason::Superseded, false),
        (StopReason::Crashed, true),
    ] {
        let mut model = play_model(view(PlacementView::Ready, 1, 3));
        let effects = read_ok(&mut model, 0, view(PlacementView::Stopped { reason }, 2, 3));
        assert_eq!(count_timers(&effects) == 1, keeps_asking, "{reason:?}");
    }
}

#[test]
fn clicking_the_offered_action_sends_it_with_the_operation_and_revision_and_drops_the_timer() {
    let mut model = play_model(offered(
        view(PlacementView::NotOpened, 4, 3),
        PlacementAction::OpenTable,
    ));
    let armed = model.generation;
    let effects = click_action(&mut model, Intent::OpenTable);
    assert_eq!(calls(&effects), vec![&open_table_call("op-1", 4)]);
    assert!(matches!(screen(&model).sync, TableSync::Sending(_)));
    assert_eq!(screen(&model).operation, Remote::Loading);
    assert!(model.generation > armed);
    // The old timer is dropped and a second click is ignored while sending.
    assert!(
        model
            .update(Msg::TimerFired { generation: armed })
            .is_empty()
    );
    assert!(click_action(&mut model, Intent::OpenTable).is_empty());
}

#[test]
fn only_the_offered_action_can_be_sent() {
    let mut model = play_model(offered(
        view(PlacementView::NotOpened, 4, 3),
        PlacementAction::OpenTable,
    ));
    assert!(click_action(&mut model, Intent::RestartTable).is_empty());
    let mut model = play_model(view(PlacementView::NotOpened, 4, 3));
    assert!(
        click_action(&mut model, Intent::OpenTable).is_empty(),
        "none offered"
    );
}

#[test]
fn a_restart_goes_to_its_own_route() {
    let mut model = play_model(offered(
        view(PlacementView::Unresponsive { since_ms: 1 }, 4, 3),
        PlacementAction::RestartTable,
    ));
    let effects = click_action(&mut model, Intent::RestartTable);
    assert!(matches!(
        first_call(&effects),
        Some(ApiCall::RestartTable { .. })
    ));
}

#[test]
fn an_accepted_action_shows_the_reply_asks_for_a_new_operation_and_re_arms_one_timer() {
    let mut model = play_model(offered(
        view(PlacementView::NotOpened, 4, 3),
        PlacementAction::OpenTable,
    ));
    click_action(&mut model, Intent::OpenTable);
    let effects = reply_at(
        &mut model,
        1_000,
        Reply::Table(Ok(view(
            PlacementView::Starting {
                stage: StartStage::Placing,
                since_ms: 0,
            },
            5,
            3,
        ))),
    );
    assert_eq!(screen(&model).sync, TableSync::Idle);
    assert_eq!(snapshot(&model).revision, 5);
    assert_eq!(count_timers(&effects), 1);
    assert!(effects.iter().any(|effect| matches!(
        effect,
        Effect::IssueOperation {
            slot: OperationSlot::Primary,
            ..
        }
    )));
}

#[test]
fn a_definite_refusal_shows_its_words_drops_the_operation_and_resumes_polling() {
    let mut model = play_model(offered(
        view(PlacementView::NotOpened, 4, 3),
        PlacementAction::OpenTable,
    ));
    click_action(&mut model, Intent::OpenTable);
    let refusal = ApiError::because(ErrorCode::Forbidden, Reason::NotManager);
    let effects = reply_at(&mut model, 1_000, Reply::Table(Err(refusal)));
    assert_eq!(screen(&model).sync, TableSync::Idle);
    assert_eq!(screen(&model).refusal, Some(refusal));
    assert_eq!(count_timers(&effects), 1);
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, Effect::IssueOperation { .. }))
    );
}

#[test]
fn a_stale_revision_refusal_reads_the_latest_straight_away() {
    let mut model = play_model(offered(
        view(PlacementView::NotOpened, 4, 3),
        PlacementAction::OpenTable,
    ));
    click_action(&mut model, Intent::OpenTable);
    let refusal = ApiError::because(ErrorCode::StaleForm, Reason::StaleRevision);
    let effects = reply_at(&mut model, 1_000, Reply::Table(Err(refusal)));
    assert_eq!(screen(&model).sync, TableSync::Idle);
    // The timer is due now: it fires at once and reads.
    assert_eq!(timer_delay(&effects), Some(1));
    assert_eq!(read_calls(&fire(&mut model, 1_001)), 1);
}

#[test]
fn a_lost_answer_keeps_the_action_until_its_replay_is_answered_and_polling_goes_on() {
    for code in [
        ErrorCode::UnknownOutcome,
        ErrorCode::Unavailable,
        ErrorCode::Busy,
    ] {
        let mut model = play_model(offered(
            view(PlacementView::NotOpened, 4, 3),
            PlacementAction::OpenTable,
        ));
        click_action(&mut model, Intent::OpenTable);
        let effects = reply_at(&mut model, 1_000, Reply::Table(Err(ApiError::of(code))));
        assert!(
            matches!(screen(&model).sync, TableSync::Unconfirmed(_)),
            "{code:?}"
        );
        assert_eq!(count_timers(&effects), 1, "polling resumes");
        // Another person's change moves the revision on: the lost action is not forgotten.
        read_ok(
            &mut model,
            4_000,
            view(PlacementView::Queued { position: 1 }, 6, 3),
        );
        assert!(
            matches!(screen(&model).sync, TableSync::Unconfirmed(_)),
            "{code:?}"
        );
    }
}

#[test]
fn check_again_replays_the_same_request_and_each_answer_settles_it() {
    let lost = || {
        let mut model = play_model(offered(
            view(PlacementView::NotOpened, 4, 3),
            PlacementAction::OpenTable,
        ));
        click_action(&mut model, Intent::OpenTable);
        reply_at(
            &mut model,
            1_000,
            Reply::Table(Err(ApiError::of(ErrorCode::UnknownOutcome))),
        );
        model
    };
    // Lost before the commit: the replay applies it once.
    let mut model = lost();
    let effects = click(&mut model, Intent::CheckAgain);
    assert_eq!(calls(&effects), vec![&open_table_call("op-1", 4)]);
    reply_at(
        &mut model,
        2_000,
        Reply::Table(Ok(view(PlacementView::Ready, 5, 3))),
    );
    assert_eq!(screen(&model).sync, TableSync::Idle);
    assert_eq!(snapshot(&model).table, PlacementView::Ready);

    // Lost after the commit and the table moved on: the replay is answered with the stop it shows.
    let mut model = lost();
    click(&mut model, Intent::CheckAgain);
    reply_at(
        &mut model,
        2_000,
        Reply::Table(Ok(view(
            PlacementView::Stopped {
                reason: StopReason::Ended,
            },
            9,
            3,
        ))),
    );
    assert_eq!(screen(&model).sync, TableSync::Idle);
    assert_eq!(
        snapshot(&model).table,
        PlacementView::Stopped {
            reason: StopReason::Ended
        }
    );

    // The old basis is stale: the operation is dropped and the latest shown.
    let mut model = lost();
    click(&mut model, Intent::CheckAgain);
    reply_at(
        &mut model,
        2_000,
        Reply::Table(Err(ApiError::because(
            ErrorCode::StaleForm,
            Reason::StaleRevision,
        ))),
    );
    assert_eq!(screen(&model).sync, TableSync::Idle);
    assert!(screen(&model).refusal.is_some());

    // Lost again: still unconfirmed, and check again stays available.
    let mut model = lost();
    click(&mut model, Intent::CheckAgain);
    reply_at(
        &mut model,
        2_000,
        Reply::Table(Err(ApiError::of(ErrorCode::UnknownOutcome))),
    );
    assert!(matches!(screen(&model).sync, TableSync::Unconfirmed(_)));
    assert!(!click(&mut model, Intent::CheckAgain).is_empty());
}

#[test]
fn check_again_does_nothing_unless_an_action_is_unconfirmed() {
    let mut model = play_model(view(PlacementView::NotOpened, 1, 3));
    assert!(click(&mut model, Intent::CheckAgain).is_empty());
}

#[test]
fn a_table_that_has_been_starting_for_ten_minutes_stops_being_asked_and_try_again_asks_again() {
    let mut model = play_model(view(PlacementView::Queued { position: 1 }, 1, 5));
    let mut now = 0;
    let mut last = Vec::new();
    while !screen(&model).polling_timed_out {
        now += 5_000;
        assert!(now <= crate::state::GIVE_UP_MS + 10_000, "it must give up");
        last = read_ok(
            &mut model,
            now,
            view(PlacementView::Queued { position: 1 }, 1, 5),
        );
    }
    assert_eq!(count_timers(&last), 0);
    assert!(now + 5_000 >= crate::state::GIVE_UP_MS);
    // The timed-out panel replaces the table panel: no step is drawn, so none is acknowledged.
    assert_eq!(model.shown_table(), None);
    // "Try again" opens the page again, which asks again.
    let effects = click(&mut model, Intent::Retry);
    assert_eq!(read_calls(&effects), 1);
    assert!(!screen(&model).polling_timed_out);
}

#[test]
fn the_launch_view_has_no_link_keys_unless_it_has_links() {
    let without = serde_json::to_value(view(PlacementView::NotOpened, 1, 3)).unwrap();
    for key in ["display_url", "join_url", "join_qr", "room_code"] {
        assert!(without.get(key).is_none(), "{key}");
    }
    let with = serde_json::to_value(view(PlacementView::Ready, 1, 3)).unwrap();
    assert!(with.get("display_url").is_some());
    let back: GameLaunchView = serde_json::from_value(without).unwrap();
    assert_eq!(back.display_url, None);
}

/// Clicks an action and tells the page the tab kept it, as the runtime does; the effects are the
/// ones that send it.
fn click_action(model: &mut Model, intent: Intent) -> Vec<Effect> {
    let kept = click(model, intent);
    if !kept
        .iter()
        .any(|effect| matches!(effect, Effect::RememberTableAction { .. }))
    {
        return kept;
    }
    model.update(Msg::TableActionKept {
        session_id: SESSION.to_owned(),
        is_kept: true,
    })
}

fn remembers(effects: &[Effect]) -> bool {
    effects
        .iter()
        .any(|effect| matches!(effect, Effect::RememberTableAction { .. }))
}

fn forgets(effects: &[Effect]) -> bool {
    effects
        .iter()
        .any(|effect| matches!(effect, Effect::ForgetTableAction { .. }))
}

#[test]
fn an_action_cancels_the_armed_timer_and_the_read_in_flight_and_keeps_the_action_first() {
    let mut model = play_model(offered(
        view(PlacementView::NotOpened, 4, 3),
        PlacementAction::OpenTable,
    ));
    let kept = click(&mut model, Intent::OpenTable);
    assert!(remembers(&kept), "kept before it is sent");
    assert!(
        !kept
            .iter()
            .any(|effect| matches!(effect, Effect::Api { .. })),
        "nothing is sent until the tab says it kept the action"
    );
    let effects = model.update(Msg::TableActionKept {
        session_id: SESSION.to_owned(),
        is_kept: true,
    });
    let cancel = effects
        .iter()
        .position(|effect| *effect == Effect::CancelPending)
        .expect("the runtime is told to drop the timer and the read");
    let send = effects
        .iter()
        .position(|effect| matches!(effect, Effect::Api { .. }))
        .unwrap();
    assert!(cancel < send);
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, Effect::PollAfter { .. } | Effect::CancelPoll)),
        "the poll timer is replaced or cancelled"
    );
}

#[test]
fn the_links_still_go_out_of_date_at_thirty_seconds_while_an_action_is_out() {
    let mut model = play_model(offered(
        view(PlacementView::Unresponsive { since_ms: 0 }, 4, 3),
        PlacementAction::RestartTable,
    ));
    let effects = click_action(&mut model, Intent::RestartTable);
    // The last good answer was at 0 ms; the freshness timer is armed for the 30 s mark.
    assert_eq!(timer_delay(&effects), Some(25_000), "{effects:?}");
    fire(&mut model, 30_000);
    assert!(screen(&model).links_stale);
    assert!(matches!(screen(&model).sync, TableSync::Sending(_)));
    // The answer that finally comes brings fresh links and recovery goes on.
    let answered = reply_at(
        &mut model,
        31_000,
        Reply::Table(Ok(view(PlacementView::Ready, 5, 3))),
    );
    assert!(!screen(&model).links_stale);
    assert_eq!(count_timers(&answered), 1);
}

#[test]
fn a_first_read_that_fails_is_asked_again_and_the_next_good_answer_shows_the_table() {
    let mut model = booted(
        Route::Play {
            session_id: SESSION.to_owned(),
        },
        signed_in(true),
    );
    let effects = reply_at(
        &mut model,
        1_000,
        Reply::GameLaunch(Err(ApiError::of(ErrorCode::Unavailable))),
    );
    assert!(matches!(screen(&model).launch, Remote::Failed(_)));
    assert_eq!(
        count_timers(&effects),
        1,
        "recovery goes on after a first 503"
    );
    let fired = fire(&mut model, 3_000);
    assert_eq!(read_calls(&fired), 1);
    read_ok(&mut model, 3_200, view(PlacementView::NotOpened, 1, 3));
    assert_eq!(snapshot(&model).revision, 1);
}

#[test]
fn the_give_up_counts_elapsed_time_not_the_number_of_reads() {
    let mut model = play_model(view(PlacementView::Queued { position: 1 }, 1, 5));
    // A read at 5 s starts the clock; slow answers every 20 s still run it out at ten minutes.
    let mut now = 5_000;
    read_ok(
        &mut model,
        now,
        view(PlacementView::Queued { position: 1 }, 1, 5),
    );
    while now + 20_000 < crate::state::GIVE_UP_MS + 5_000 {
        now += 20_000;
        read_ok(
            &mut model,
            now,
            view(PlacementView::Queued { position: 1 }, 1, 5),
        );
        assert!(!screen(&model).polling_timed_out, "at {now}");
    }
    now += 20_000;
    read_ok(
        &mut model,
        now,
        view(PlacementView::Queued { position: 1 }, 1, 5),
    );
    assert!(screen(&model).polling_timed_out);
    assert!(now < crate::state::GIVE_UP_MS + 30_000);
}

#[test]
fn a_lost_answer_is_kept_and_is_not_shown_as_an_error_and_a_definite_answer_forgets_it() {
    let mut model = play_model(offered(
        view(PlacementView::NotOpened, 4, 3),
        PlacementAction::OpenTable,
    ));
    click_action(&mut model, Intent::OpenTable);
    let lost = reply_at(
        &mut model,
        1_000,
        Reply::Table(Err(ApiError::of(ErrorCode::UnknownOutcome))),
    );
    assert!(!forgets(&lost), "kept until its replay is answered");
    assert_eq!(
        screen(&model).refusal,
        None,
        "no generic error to reload on"
    );
    click(&mut model, Intent::CheckAgain);
    let answered = reply_at(
        &mut model,
        2_000,
        Reply::Table(Ok(view(PlacementView::Ready, 5, 3))),
    );
    assert!(forgets(&answered));
}

const ACCOUNT: &str = "00ab";

fn kept_by(account: &str) -> crate::state::PendingTableAction {
    crate::state::PendingTableAction {
        account: account.to_owned(),
        operation: "op-kept".to_owned(),
        action: PlacementAction::OpenTable,
        revision: 4,
    }
}

fn recalled(session: &str, own: Option<crate::state::PendingTableAction>, other: bool) -> Msg {
    Msg::TableActionRecalled {
        session_id: session.to_owned(),
        own,
        has_other_account: other,
    }
}

#[test]
fn a_reload_finds_the_signed_in_accounts_unconfirmed_action_and_check_again_replays_it() {
    let mut model = play_model(offered(
        view(PlacementView::NotOpened, 4, 3),
        PlacementAction::OpenTable,
    ));
    model.update(recalled("another", Some(kept_by(ACCOUNT)), false));
    assert_eq!(
        screen(&model).sync,
        TableSync::Idle,
        "another table's is not ours"
    );
    model.update(recalled(SESSION, Some(kept_by(ACCOUNT)), false));
    assert!(matches!(screen(&model).sync, TableSync::Unconfirmed(_)));
    let replay = click(&mut model, Intent::CheckAgain);
    assert!(calls(&replay).contains(&&open_table_call("op-kept", 4)));
}

#[test]
fn an_action_another_account_kept_is_never_sent_never_erased_and_can_be_dismissed_locally() {
    let mut model = play_model(offered(
        view(PlacementView::NotOpened, 4, 3),
        PlacementAction::OpenTable,
    ));
    // The tab holds an action of another account for this table: this account is told, and it
    // has nothing of its own to resume.
    let recall = model.update(recalled(SESSION, None, true));
    assert!(screen(&model).other_account_action);
    assert_eq!(screen(&model).sync, TableSync::Idle);
    assert!(!forgets(&recall), "nothing is erased by looking");
    // Even if the other account's record were handed over as this account's, it is not replayed.
    model.update(recalled(SESSION, Some(kept_by("robin@example.test")), true));
    assert_eq!(screen(&model).sync, TableSync::Idle);
    assert!(calls(&click(&mut model, Intent::CheckAgain)).is_empty());
    // This account's own new action does not touch the other's record.
    let own = click_action(&mut model, Intent::OpenTable);
    assert!(
        calls(&own)
            .iter()
            .any(|call| matches!(call, ApiCall::OpenTable { .. }))
    );
    assert!(!forgets(&own));
    // Dismissing it is local: one effect that drops other accounts' records, no request at all.
    let dismissed = click(&mut model, Intent::DismissOtherAccountAction);
    assert!(calls(&dismissed).is_empty());
    assert_eq!(
        dismissed,
        vec![Effect::ForgetOtherAccountActions {
            session_id: SESSION.to_owned(),
            keep_account: ACCOUNT.to_owned(),
        }]
    );
    assert!(!screen(&model).other_account_action);
    assert!(click(&mut model, Intent::DismissOtherAccountAction).is_empty());
}

#[test]
fn the_same_account_signing_back_in_resumes_its_kept_operation_with_the_same_id() {
    // The page was left (signed out) with the action unconfirmed; the same account signs in and
    // opens the table page again: it asks the tab for its own record and replays that operation.
    let mut model = play_model(offered(
        view(PlacementView::NotOpened, 4, 3),
        PlacementAction::OpenTable,
    ));
    click_action(&mut model, Intent::OpenTable);
    reply_at(
        &mut model,
        1_000,
        Reply::Table(Err(ApiError::of(ErrorCode::UnknownOutcome))),
    );
    let signed_out = {
        click(&mut model, Intent::CheckAgain);
        reply_at(
            &mut model,
            2_000,
            Reply::Table(Err(ApiError::of(ErrorCode::SignedOut))),
        )
    };
    assert!(!forgets(&signed_out));
    assert!(!matches!(model.screen, Screen::Play(_)));
    let mut again = booted(
        Route::Play {
            session_id: SESSION.to_owned(),
        },
        signed_in(true),
    );
    let asked = again.update(Msg::LocationChanged(Route::Play {
        session_id: SESSION.to_owned(),
    }));
    assert!(asked.contains(&Effect::RecallTableAction {
        session_id: SESSION.to_owned(),
        account: ACCOUNT.to_owned(),
    }));
    again.update(recalled(SESSION, Some(kept_by(ACCOUNT)), false));
    read_ok(
        &mut again,
        0,
        offered(
            view(PlacementView::NotOpened, 4, 3),
            PlacementAction::OpenTable,
        ),
    );
    let replay = click(&mut again, Intent::CheckAgain);
    assert!(calls(&replay).contains(&&open_table_call("op-kept", 4)));
}

#[test]
fn changing_the_email_keeps_the_same_accounts_kept_operation_because_the_id_is_stable() {
    let mut session = signed_in(true);
    session.account.as_mut().unwrap().email = "ana.new@example.test".to_owned();
    let mut model = booted(
        Route::Play {
            session_id: SESSION.to_owned(),
        },
        session,
    );
    let asked = model.update(Msg::LocationChanged(Route::Play {
        session_id: SESSION.to_owned(),
    }));
    assert!(asked.contains(&Effect::RecallTableAction {
        session_id: SESSION.to_owned(),
        account: ACCOUNT.to_owned(),
    }));
    model.update(recalled(SESSION, Some(kept_by(ACCOUNT)), false));
    read_ok(
        &mut model,
        0,
        offered(
            view(PlacementView::NotOpened, 4, 3),
            PlacementAction::OpenTable,
        ),
    );
    assert!(!screen(&model).other_account_action);
    let replay = click(&mut model, Intent::CheckAgain);
    assert!(calls(&replay).contains(&&open_table_call("op-kept", 4)));
}

#[test]
fn a_change_of_the_devices_time_neither_stalls_nor_hurries_the_polling() {
    let mut model = booted(
        Route::Play {
            session_id: SESSION.to_owned(),
        },
        signed_in(true),
    );
    read_ok(&mut model, 0, view(PlacementView::Ready, 4, 2));
    // The device's time steps back an hour while the page's own clock moves on 2 s: the read due
    // then is sent.
    model.update(Msg::Clock {
        now_ms: WALL_OFFSET_MS - 3_600_000,
        elapsed_ms: 2_000,
    });
    let effects = model.update(Msg::TimerFired {
        generation: model.generation,
    });
    assert_eq!(read_calls(&effects), 1, "{effects:?}");
    // It steps forward two hours: the links are not out of date.
    model.update(Msg::Clock {
        now_ms: WALL_OFFSET_MS + 3_600_000,
        elapsed_ms: 2_100,
    });
    model.update(Msg::TimerFired {
        generation: model.generation,
    });
    assert!(!screen(&model).links_stale);
}

#[test]
fn a_server_older_than_the_account_id_still_signs_in_and_the_page_keeps_actions_by_email() {
    // The signed-in reply of a server from before `AccountView.id` (a rolling deploy).
    let mut older = serde_json::to_value(signed_in(true)).unwrap();
    older["account"].as_object_mut().unwrap().remove("id");
    let session: crate::wire::SessionView = serde_json::from_value(older).unwrap();
    let email = session.account.as_ref().unwrap().email.clone();
    assert!(session.account.as_ref().unwrap().id.is_empty());
    let mut model = booted(
        Route::Play {
            session_id: SESSION.to_owned(),
        },
        session,
    );
    read_ok(
        &mut model,
        0,
        offered(
            view(PlacementView::NotOpened, 4, 3),
            PlacementAction::OpenTable,
        ),
    );
    issue(&mut model, OperationSlot::Primary, "op-1");
    let kept = click(&mut model, Intent::OpenTable);
    assert!(kept.iter().any(|effect| matches!(
        effect,
        Effect::RememberTableAction { pending, .. } if pending.account == email
    )));
}

#[test]
fn opening_the_page_asks_the_tab_for_this_accounts_kept_action() {
    let mut model = booted(
        Route::Play {
            session_id: SESSION.to_owned(),
        },
        signed_in(true),
    );
    let effects = model.update(Msg::LocationChanged(Route::Play {
        session_id: SESSION.to_owned(),
    }));
    assert!(effects.contains(&Effect::RecallTableAction {
        session_id: SESSION.to_owned(),
        account: ACCOUNT.to_owned(),
    }));
}

#[test]
fn an_action_that_cannot_be_kept_in_this_tab_is_not_sent_and_the_button_stays_usable() {
    let mut model = play_model(offered(
        view(PlacementView::NotOpened, 4, 3),
        PlacementAction::OpenTable,
    ));
    let asked = click(&mut model, Intent::OpenTable);
    assert!(remembers(&asked));
    let failed = model.update(Msg::TableActionKept {
        session_id: SESSION.to_owned(),
        is_kept: false,
    });
    assert!(calls(&failed).is_empty(), "nothing was sent");
    assert_eq!(screen(&model).sync, TableSync::Idle);
    assert!(screen(&model).storage_failed);
    assert_eq!(screen(&model).operation, Remote::Ready("op-1".to_owned()));
    // The same click works again, with the same operation, once the tab can keep it.
    let again = click_action(&mut model, Intent::OpenTable);
    assert_eq!(calls(&again), vec![&open_table_call("op-1", 4)]);
    assert!(!screen(&model).storage_failed);
}

#[test]
fn a_replay_refused_before_the_receipt_is_looked_up_keeps_the_action_and_says_what_to_do() {
    for (error, block) in [
        (ApiError::of(ErrorCode::CsrfRefused), ReplayBlock::SignIn),
        (
            ApiError::because(ErrorCode::Forbidden, Reason::NotManager),
            ReplayBlock::AskHost,
        ),
        (ApiError::of(ErrorCode::NotFound), ReplayBlock::AskHost),
    ] {
        let mut model = play_model(offered(
            view(PlacementView::NotOpened, 4, 3),
            PlacementAction::OpenTable,
        ));
        click_action(&mut model, Intent::OpenTable);
        reply_at(
            &mut model,
            1_000,
            Reply::Table(Err(ApiError::of(ErrorCode::UnknownOutcome))),
        );
        click(&mut model, Intent::CheckAgain);
        let refused = reply_at(&mut model, 2_000, Reply::Table(Err(error)));
        assert!(
            matches!(screen(&model).sync, TableSync::Unconfirmed(_)),
            "{error:?}"
        );
        assert_eq!(screen(&model).replay_block, Some(block), "{error:?}");
        assert!(!forgets(&refused), "the stored operation stays: {error:?}");
        // Once signed in (or allowed) again the replay is answered and settles it.
        click(&mut model, Intent::CheckAgain);
        assert_eq!(screen(&model).replay_block, None);
        let answered = reply_at(
            &mut model,
            3_000,
            Reply::Table(Ok(view(PlacementView::Ready, 5, 3))),
        );
        assert!(forgets(&answered));
    }
}

#[test]
fn only_a_receipt_backed_or_explicit_answer_to_a_replay_clears_the_action() {
    for error in [
        ApiError::because(ErrorCode::StaleForm, Reason::StaleRevision),
        ApiError::because(ErrorCode::StaleForm, Reason::OperationReused),
        ApiError::because(ErrorCode::Forbidden, Reason::NotFunded),
        ApiError::because(ErrorCode::StaleForm, Reason::NotOpenable),
    ] {
        let mut model = play_model(offered(
            view(PlacementView::NotOpened, 4, 3),
            PlacementAction::OpenTable,
        ));
        click_action(&mut model, Intent::OpenTable);
        reply_at(
            &mut model,
            1_000,
            Reply::Table(Err(ApiError::of(ErrorCode::UnknownOutcome))),
        );
        click(&mut model, Intent::CheckAgain);
        let settled = reply_at(&mut model, 2_000, Reply::Table(Err(error)));
        assert_eq!(screen(&model).sync, TableSync::Idle, "{error:?}");
        assert!(forgets(&settled), "{error:?}");
    }
}

#[test]
fn a_first_send_the_server_refuses_for_authority_is_a_definite_refusal_of_that_operation() {
    let mut model = play_model(offered(
        view(PlacementView::NotOpened, 4, 3),
        PlacementAction::OpenTable,
    ));
    click_action(&mut model, Intent::OpenTable);
    let refused = reply_at(
        &mut model,
        1_000,
        Reply::Table(Err(ApiError::because(
            ErrorCode::Forbidden,
            Reason::NotManager,
        ))),
    );
    assert_eq!(screen(&model).sync, TableSync::Idle);
    assert!(forgets(&refused), "the server refused this very operation");
}

#[test]
fn the_offered_action_is_not_taken_while_one_is_unconfirmed() {
    let mut model = play_model(offered(
        view(PlacementView::NotOpened, 4, 3),
        PlacementAction::OpenTable,
    ));
    click_action(&mut model, Intent::OpenTable);
    reply_at(
        &mut model,
        1_000,
        Reply::Table(Err(ApiError::of(ErrorCode::UnknownOutcome))),
    );
    assert!(click(&mut model, Intent::OpenTable).is_empty());
}

#[test]
fn a_replay_refused_because_the_person_is_signed_out_keeps_the_stored_action() {
    let mut model = play_model(offered(
        view(PlacementView::NotOpened, 4, 3),
        PlacementAction::OpenTable,
    ));
    click_action(&mut model, Intent::OpenTable);
    reply_at(
        &mut model,
        1_000,
        Reply::Table(Err(ApiError::of(ErrorCode::UnknownOutcome))),
    );
    click(&mut model, Intent::CheckAgain);
    let signed_out = reply_at(
        &mut model,
        2_000,
        Reply::Table(Err(ApiError::of(ErrorCode::SignedOut))),
    );
    assert!(!forgets(&signed_out), "the kept action is not erased");
    // The page goes to sign in; the record stays in the tab (resuming is covered by
    // `the_same_account_signing_back_in_resumes_its_kept_operation_with_the_same_id`).
    assert!(!matches!(model.screen, Screen::Play(_)));
}

#[test]
fn the_bound_is_two_client_read_timeouts_and_slow_replies_near_the_timeout_meet_it() {
    use crate::state::{READ_CLIENT_TIMEOUT_MS, STOP_VISIBLE_BOUND_MS};
    assert_eq!(STOP_VISIBLE_BOUND_MS, 5_000);
    const {
        assert!(
            STOP_VISIBLE_BOUND_MS <= 5_000,
            "the parent's one poll of at most five seconds"
        );
    }
    let mut model = booted(
        Route::Play {
            session_id: SESSION.to_owned(),
        },
        signed_in(true),
    );
    read_ok(&mut model, 0, view(PlacementView::Ready, 1, 5));
    // The worst case: the read starts at 2 s and takes its snapshot at once, the table stops a
    // moment later, and the reply (authentication, fetch and decoding included) comes at the
    // browser's timeout for a read.
    let second = fire(&mut model, 2_000);
    assert_eq!(read_calls(&second), 1);
    let stop_at = 2_001;
    read_ok(
        &mut model,
        2_000 + READ_CLIENT_TIMEOUT_MS - 1,
        view(PlacementView::Ready, 1, 5),
    );
    // The next read starts as soon as the slow one is answered (never later than an interval after
    // it started, unless the slow one answered later) and its reply, again at the timeout, shows
    // the stop.
    let third_at = 2_000 + READ_CLIENT_TIMEOUT_MS - 1;
    let third = fire(&mut model, third_at);
    assert_eq!(read_calls(&third), 1);
    let shown_at = third_at + READ_CLIENT_TIMEOUT_MS - 1;
    read_ok(
        &mut model,
        shown_at,
        view(
            PlacementView::Stopped {
                reason: StopReason::Ended,
            },
            2,
            5,
        ),
    );
    assert_eq!(
        snapshot(&model).table,
        PlacementView::Stopped {
            reason: StopReason::Ended
        }
    );
    assert!(
        shown_at - stop_at <= STOP_VISIBLE_BOUND_MS,
        "shown {} ms after the stop",
        shown_at - stop_at
    );
}

#[test]
fn a_mutation_in_flight_delays_a_stop_by_at_most_its_timeout_and_then_the_bound_holds() {
    use crate::state::{
        ACTION_CLIENT_TIMEOUT_MS, READ_CLIENT_TIMEOUT_MS, STOP_VISIBLE_WITH_ACTION_BOUND_MS,
    };
    let mut model = play_model(offered(
        view(PlacementView::NotOpened, 4, 3),
        PlacementAction::OpenTable,
    ));
    let sent_at = 5_000;
    at(&mut model, sent_at);
    click_action(&mut model, Intent::OpenTable);
    // The table stops while the action is out; reads are paused until it answers, at its timeout.
    let stop_at = sent_at + 1;
    let answered_at = sent_at + ACTION_CLIENT_TIMEOUT_MS - 1;
    reply_at(
        &mut model,
        answered_at,
        Reply::Table(Ok(view(PlacementView::Ready, 5, 3))),
    );
    let next = fire(&mut model, answered_at + 2_000);
    assert_eq!(
        read_calls(&next),
        1,
        "the next read is one interval after the answer"
    );
    let shown_at = answered_at + 2_000 + READ_CLIENT_TIMEOUT_MS - 1;
    read_ok(
        &mut model,
        shown_at,
        view(
            PlacementView::Stopped {
                reason: StopReason::Ended,
            },
            6,
            3,
        ),
    );
    assert!(
        matches!(snapshot(&model).table, PlacementView::Stopped { .. }),
        "the stop is shown"
    );
    assert!(shown_at - stop_at <= STOP_VISIBLE_WITH_ACTION_BOUND_MS);
}

#[test]
fn a_table_read_and_a_table_action_have_their_own_browser_timeouts() {
    use crate::api::{ApiCall, DEFAULT_TIMEOUT_MS};
    use crate::state::{ACTION_CLIENT_TIMEOUT_MS, READ_CLIENT_TIMEOUT_MS};
    let session_id = SESSION.to_owned();
    assert_eq!(
        ApiCall::GameLaunch {
            session_id: session_id.clone()
        }
        .timeout_ms(),
        READ_CLIENT_TIMEOUT_MS
    );
    assert_eq!(
        open_table_call("op", 1).timeout_ms(),
        ACTION_CLIENT_TIMEOUT_MS
    );
    assert_eq!(ApiCall::Session.timeout_ms(), DEFAULT_TIMEOUT_MS);
    const {
        assert!(READ_CLIENT_TIMEOUT_MS < DEFAULT_TIMEOUT_MS);
    }
}
