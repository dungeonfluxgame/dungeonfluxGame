use crate::{
    node::{Element, Node},
    state::{
        Intent, Model, PendingTableAction, PlayScreen, Remote, SLOW_START_POLLS, Screen, TableSync,
    },
    view::view,
    wire::{AccountView, ApiError, ErrorCode, SessionView},
    wire_campaign::{
        GameLaunchView, PlacementAction, PlacementFailureKey, PlacementView, QrModules, Reason,
        StartReasonKey, StartStage, StartView, StopReason,
    },
};

fn model_with(screen: PlayScreen) -> Model {
    let mut model = Model::default();
    model.session = Remote::Ready(SessionView {
        google_enabled: false,
        csrf: "csrf".to_owned(),
        account: Some(AccountView {
            email: "ana@example.com".to_owned(),
            id: "00ab".to_owned(),
            display_name: Some("Ana".to_owned()),
            is_verified: true,
            operator: None,
        }),
        dev_sign_in: None,
        live_session_available: false,
    });
    model.screen = Screen::Play(screen);
    model
}

fn launch(table: PlacementView, can_manage: bool) -> GameLaunchView {
    GameLaunchView {
        session_id: "sess-1".to_owned(),
        campaign_id: "ca".to_owned(),
        campaign_name: "Friday table".to_owned(),
        has_started: false,
        can_manage,
        poll_seconds: 3,
        revision: 7,
        table,
        start: StartView::NotRequested,
        offered_action: None,
        change_in_progress: false,
        funding_needed: false,
        is_simulated: false,
        reports_seen: false,
        display_url: None,
        join_url: None,
        join_qr: None,
        room_code: None,
    }
}

fn screen_of(view: GameLaunchView) -> PlayScreen {
    let mut screen = PlayScreen::new("sess-1".to_owned(), 0);
    screen.launch = Remote::Ready(view);
    screen.operation = Remote::Ready("op-1".to_owned());
    screen
}

fn page(view: GameLaunchView) -> Node {
    page_of(screen_of(view))
}

fn page_of(screen: PlayScreen) -> Node {
    view(&model_with(screen))
}

fn find<'a>(tree: &'a Node, label: &str) -> Option<&'a Element> {
    tree.elements().into_iter().find(|element| {
        matches!(element.tag, "button" | "a" | "span")
            && Node::Element((*element).clone()).text_content() == label
    })
}

fn ready_links(can_manage: bool) -> GameLaunchView {
    let modules = QrModules {
        width: 2,
        dark: "1001".to_owned(),
    };
    let mut view = launch(PlacementView::Ready, can_manage);
    view.display_url = can_manage.then(|| "https://s.tables.example/tv?k=abc".to_owned());
    view.join_url = Some("https://s.tables.example/play?k=abc&code=ABC234".to_owned());
    view.join_qr = Some(modules);
    view.room_code = Some("ABC234".to_owned());
    view
}

#[test]
fn a_table_that_is_not_open_offers_the_manager_open_the_table() {
    let mut view = launch(PlacementView::NotOpened, true);
    view.offered_action = Some(PlacementAction::OpenTable);
    let tree = page(view);
    assert!(tree.text_content().contains("This table is not open yet"));
    let button = find(&tree, "Open the table").expect("the button");
    assert_eq!(button.on_click, Some(Intent::OpenTable));
}

#[test]
fn a_table_that_needs_funding_links_the_manager_to_the_lobby() {
    let mut view = launch(PlacementView::NotOpened, true);
    view.funding_needed = true;
    let tree = page(view);
    assert!(tree.text_content().contains("Set up funding first"));
    let link = find(&tree, "Set up funding").expect("the link");
    assert_eq!(link.attribute("href"), Some("/app/sessions/sess-1/lobby"));
    assert!(find(&tree, "Open the table").is_none());
}

#[test]
fn a_table_that_cannot_open_says_so_to_each_role() {
    let manager = page(launch(PlacementView::NotOpened, true)).text_content();
    assert!(manager.contains("Tables are not open for play yet"));
    let mut busy = launch(PlacementView::NotOpened, true);
    busy.change_in_progress = true;
    assert!(
        page(busy)
            .text_content()
            .contains("A change is in progress. This page updates by itself.")
    );
    let player = page(launch(PlacementView::NotOpened, false)).text_content();
    assert!(player.contains("The host opens the table. This page updates by itself."));
    assert!(!player.contains("Open the table"));
}

#[test]
fn a_queue_and_every_start_stage_have_their_words() {
    let queued = page(launch(PlacementView::Queued { position: 2 }, false)).text_content();
    assert!(queued.contains("Waiting for a free table"));
    assert!(queued.contains("You are number 2 in line. This page updates by itself."));
    for (stage, words) in [
        (StartStage::Placing, "Finding a place"),
        (StartStage::Booting, "Starting the game"),
        (StartStage::OpeningLobby, "Opening the lobby"),
        (StartStage::PublishingRoute, "Connecting the screen"),
    ] {
        let text =
            page(launch(PlacementView::Starting { stage, since_ms: 0 }, true)).text_content();
        assert!(text.contains("Getting your table ready"), "{text}");
        assert!(text.contains(words), "{text}");
        assert!(!text.contains("Taking longer than usual"));
    }
    let mut slow = screen_of(launch(
        PlacementView::Starting {
            stage: StartStage::Booting,
            since_ms: 0,
        },
        true,
    ));
    slow.waiting_polls = SLOW_START_POLLS;
    assert!(
        page_of(slow)
            .text_content()
            .contains("Taking longer than usual")
    );
}

#[test]
fn a_ready_table_shows_the_manager_the_tv_and_everyone_the_phone_join() {
    let manager = page(ready_links(true));
    let text = manager.text_content();
    assert!(text.contains("Your table is ready"));
    assert!(text.contains("Players join from their phones"));
    assert!(text.contains("Room code ABC234"));
    let tv = find(&manager, "Open on your TV").expect("the TV button");
    assert_eq!(
        tv.attribute("href"),
        Some("https://s.tables.example/tv?k=abc")
    );
    assert_eq!(tv.attribute("target"), Some("_blank"));
    assert_eq!(tv.attribute("rel"), Some("noopener noreferrer"));
    let image = manager
        .elements()
        .into_iter()
        .find(|element| element.tag == "img")
        .expect("the QR picture");
    assert_eq!(
        image.attribute("alt"),
        Some("QR code for the phone join link")
    );
    assert_eq!(image.attribute("class"), Some("qr"));
    assert!(
        image
            .attribute("src")
            .is_some_and(|src| src.starts_with("data:image/svg+xml,"))
    );
    assert!(
        image.attribute("style").is_none(),
        "the policy forbids inline style"
    );
    assert!(
        find(&manager, "https://s.tables.example/play?k=abc&code=ABC234").is_some(),
        "the join link is also text"
    );

    let player = page(ready_links(false));
    assert!(find(&player, "Open on your TV").is_none());
    assert!(player.text_content().contains("Room code ABC234"));
}

#[test]
fn an_unresponsive_table_keeps_its_links_and_offers_the_manager_a_restart() {
    let mut view = ready_links(true);
    view.table = PlacementView::Unresponsive { since_ms: 5 };
    view.offered_action = Some(PlacementAction::RestartTable);
    let tree = page(view.clone());
    let text = tree.text_content();
    assert!(text.contains("Your table is not answering"));
    assert!(text.contains("Give it a moment, or restart it."));
    assert!(find(&tree, "Open on your TV").is_some());
    assert_eq!(
        find(&tree, "Restart the table").and_then(|button| button.on_click.clone()),
        Some(Intent::RestartTable)
    );
    view.can_manage = false;
    view.display_url = None;
    view.offered_action = None;
    let text = page(view).text_content();
    assert!(text.contains("The host can restart it."));
}

#[test]
fn every_failure_says_what_happened_and_offers_the_right_button() {
    for (cause, words) in [
        (
            PlacementFailureKey::Capacity,
            "Every table is busy right now.",
        ),
        (
            PlacementFailureKey::NotFunded,
            "There is not enough credit to open a table.",
        ),
        (
            PlacementFailureKey::ProviderKeyMissing,
            "The game service is not ready. Please try again in a little while.",
        ),
        (
            PlacementFailureKey::ReleaseProblem,
            "This adventure cannot start right now.",
        ),
        (
            PlacementFailureKey::StoreFault,
            "The saved game could not be opened safely.",
        ),
        (
            PlacementFailureKey::StoreUnavailable,
            "The saved game could not be opened safely.",
        ),
        (
            PlacementFailureKey::Unavailable,
            "Something went wrong starting the table.",
        ),
    ] {
        let mut view = launch(
            PlacementView::Failed {
                cause,
                can_retry: cause != PlacementFailureKey::ReleaseProblem,
            },
            true,
        );
        view.funding_needed = cause == PlacementFailureKey::NotFunded;
        view.offered_action = match cause {
            PlacementFailureKey::ReleaseProblem => None,
            PlacementFailureKey::StoreFault => Some(PlacementAction::RestartTable),
            _ => Some(PlacementAction::OpenTable),
        };
        let tree = page(view);
        let text = tree.text_content();
        assert!(text.contains("Your table did not start"), "{cause:?}");
        assert!(text.contains(words), "{cause:?}: {text}");
        match cause {
            PlacementFailureKey::ReleaseProblem => {
                assert!(find(&tree, "Try again").is_none());
                assert!(find(&tree, "Restart the table").is_none());
            }
            PlacementFailureKey::StoreFault => assert!(find(&tree, "Restart the table").is_some()),
            _ => assert_eq!(
                find(&tree, "Try again").and_then(|button| button.on_click.clone()),
                Some(Intent::OpenTable)
            ),
        }
        assert_eq!(
            find(&tree, "Set up funding").is_some(),
            cause == PlacementFailureKey::NotFunded,
            "{cause:?}"
        );
    }
}

#[test]
fn an_asleep_table_is_woken_by_the_manager_and_waited_for_by_the_others() {
    let mut view = launch(PlacementView::Asleep { since_ms: 1 }, true);
    view.offered_action = Some(PlacementAction::OpenTable);
    let tree = page(view);
    assert!(tree.text_content().contains("Your table is asleep"));
    assert!(tree.text_content().contains("Your game is saved."));
    assert_eq!(
        find(&tree, "Wake the table").and_then(|button| button.on_click.clone()),
        Some(Intent::OpenTable)
    );
    let player = page(launch(PlacementView::Asleep { since_ms: 1 }, false)).text_content();
    assert!(player.contains("Ask the host to wake it."));
}

#[test]
fn every_stop_has_its_panel() {
    for (reason, words) in [
        (StopReason::Ended, "This game has ended"),
        (
            StopReason::Abandoned,
            "This game was put away after a long time",
        ),
        (StopReason::Crashed, "Your table stopped unexpectedly"),
        (
            StopReason::Superseded,
            "This table was replaced by a newer one",
        ),
    ] {
        let mut view = launch(PlacementView::Stopped { reason }, true);
        if reason == StopReason::Crashed {
            view.offered_action = Some(PlacementAction::RestartTable);
        }
        let tree = page(view);
        assert!(tree.text_content().contains(words), "{reason:?}");
        assert_eq!(
            find(&tree, "Restart the table").is_some(),
            reason == StopReason::Crashed
        );
        assert_eq!(
            find(&tree, "Back to your games").is_some(),
            reason != StopReason::Crashed
        );
    }
    let abandoned = page(launch(
        PlacementView::Stopped {
            reason: StopReason::Abandoned,
        },
        true,
    ))
    .text_content();
    assert!(abandoned.contains("Find it under your games."));
}

#[test]
fn the_start_line_and_every_refusal_reason_have_their_words() {
    for (start, words) in [
        (StartView::Preparing, "The host is getting the story ready"),
        (StartView::Granted, "The story is starting"),
        (StartView::Starting, "The story is starting"),
        (StartView::Active, "The game is running"),
    ] {
        let mut view = launch(PlacementView::Ready, true);
        view.start = start;
        assert!(page(view).text_content().contains(words), "{words}");
    }
    let mut refused = launch(PlacementView::Ready, true);
    refused.start = StartView::Refused {
        reasons: StartReasonKey::ALL.to_vec(),
    };
    let text = page(refused).text_content();
    assert!(text.contains("The game could not start yet:"));
    for words in [
        "No adventure is chosen.",
        "The adventure could not be read.",
        "A hero is not ready.",
        "The opening scene is not ready.",
        "The story service is busy.",
        "The saved game is not available.",
        "Something changed; the host can try again.",
        "The host changed; the new host can start.",
        "There is not enough credit.",
        "Credit is being updated; try again in a moment.",
        "The table is closing.",
        "The party changed; the host can try again.",
    ] {
        assert!(text.contains(words), "{words}");
    }
}

#[test]
fn stale_links_disable_the_tv_and_hide_the_phone_join() {
    let mut screen = screen_of(ready_links(true));
    screen.links_stale = true;
    let tree = page_of(screen);
    let text = tree.text_content();
    assert!(text.contains("These links may be out of date"));
    let tv = find(&tree, "Open on your TV").expect("a disabled TV button");
    assert_eq!(tv.tag, "span");
    assert_eq!(tv.attribute("aria-disabled"), Some("true"));
    assert!(tv.attribute("href").is_none());
    assert!(
        tree.elements()
            .into_iter()
            .all(|element| element.tag != "img")
    );
    assert!(!text.contains("Room code"));
}

#[test]
fn reconnecting_and_an_unconfirmed_action_say_so() {
    let mut screen = screen_of(ready_links(false));
    screen.reconnecting = true;
    assert!(page_of(screen).text_content().contains("Reconnecting..."));

    let mut view = launch(PlacementView::NotOpened, true);
    view.offered_action = Some(PlacementAction::OpenTable);
    let mut screen = screen_of(view);
    screen.sync = TableSync::Unconfirmed(PendingTableAction {
        account: "ana@example.com".to_owned(),
        operation: "op-1".to_owned(),
        action: PlacementAction::OpenTable,
        revision: 7,
    });
    let tree = page_of(screen);
    assert!(tree.text_content().contains("We couldn't confirm that."));
    assert_eq!(
        find(&tree, "Check again").and_then(|button| button.on_click.clone()),
        Some(Intent::CheckAgain)
    );
}

#[test]
fn a_refusal_of_the_action_is_shown_in_words() {
    let mut view = launch(PlacementView::NotOpened, true);
    view.offered_action = Some(PlacementAction::OpenTable);
    let mut screen = screen_of(view);
    screen.refusal = Some(ApiError::because(
        ErrorCode::StaleForm,
        Reason::StaleRevision,
    ));
    let text = page_of(screen).text_content();
    assert!(text.contains("That has already changed."));
    assert!(text.contains("Showing the latest."));
}

#[test]
fn the_ten_minute_give_up_offers_try_again() {
    let mut screen = screen_of(launch(PlacementView::Queued { position: 1 }, true));
    screen.polling_timed_out = true;
    let tree = page_of(screen);
    assert!(tree.text_content().contains("We couldn't start your table"));
    assert_eq!(
        find(&tree, "Try again").and_then(|button| button.on_click.clone()),
        Some(Intent::Retry)
    );
}

#[test]
fn the_session_page_is_the_game_launcher_in_every_state() {
    let mut views = vec![ready_links(true), ready_links(false)];
    for table in [
        PlacementView::NotOpened,
        PlacementView::Queued { position: 1 },
        PlacementView::Starting {
            stage: StartStage::Booting,
            since_ms: 0,
        },
        PlacementView::Unresponsive { since_ms: 0 },
        PlacementView::Asleep { since_ms: 0 },
        PlacementView::Failed {
            cause: PlacementFailureKey::Unavailable,
            can_retry: true,
        },
        PlacementView::Stopped {
            reason: StopReason::Ended,
        },
    ] {
        views.push(launch(table, true));
    }
    let heading = |tree: &Node| {
        tree.elements()
            .into_iter()
            .find(|element| element.tag == "h1")
            .map(|element| Node::Element(element.clone()).text_content())
    };
    for view in views {
        assert_eq!(heading(&page(view)).as_deref(), Some("Game launcher"));
    }
    for screen in [PlayScreen::new("s".to_owned(), 0), {
        let mut failed = PlayScreen::new("s".to_owned(), 0);
        failed.launch = Remote::Failed(ApiError::of(ErrorCode::Unavailable));
        failed
    }] {
        assert_eq!(heading(&page_of(screen)).as_deref(), Some("Game launcher"));
    }
}

#[test]
fn the_debug_text_of_a_launch_view_never_prints_a_link_a_code_or_a_picture() {
    let text = format!("{:?}", ready_links(true));
    for secret in ["abc", "ABC234", "tables.example", "1001"] {
        assert!(!text.contains(secret), "{text}");
    }
    assert!(text.contains("<redacted>"));
}

#[test]
fn the_join_link_wraps_inside_its_card_on_a_phone() {
    let tree = page(ready_links(false));
    let link = tree
        .elements()
        .into_iter()
        .find(|element| {
            element
                .attribute("href")
                .is_some_and(|href| href.contains("/play?k="))
        })
        .expect("the join link");
    assert_eq!(link.attribute("class"), Some("join-link"));
    let css = include_str!("../../../web/css/campaign.css");
    let rule = css
        .split(".join-link")
        .nth(1)
        .expect("a rule for the join link");
    assert!(
        rule.split('}')
            .next()
            .unwrap()
            .contains("overflow-wrap: anywhere")
    );
}

#[test]
fn a_simulated_start_says_it_is_simulated() {
    let mut view = ready_links(true);
    view.start = StartView::Active;
    view.is_simulated = true;
    let text = page(view.clone()).text_content();
    assert!(text.contains("Simulated start"));
    view.is_simulated = false;
    assert!(!page(view).text_content().contains("Simulated start"));
}

fn unconfirmed_page(block: Option<crate::state::ReplayBlock>) -> Node {
    let mut view = launch(PlacementView::NotOpened, true);
    view.offered_action = Some(PlacementAction::OpenTable);
    let mut screen = screen_of(view);
    screen.sync = TableSync::Unconfirmed(PendingTableAction {
        account: "ana@example.com".to_owned(),
        operation: "op-1".to_owned(),
        action: PlacementAction::OpenTable,
        revision: 7,
    });
    screen.replay_block = block;
    page_of(screen)
}

#[test]
fn the_offered_action_is_disabled_while_one_is_unconfirmed_and_check_again_is_not() {
    let tree = unconfirmed_page(None);
    let open = find(&tree, "Open the table").expect("the button is shown");
    assert!(open.attribute("disabled").is_some());
    assert!(
        find(&tree, "Check again")
            .unwrap()
            .attribute("disabled")
            .is_none()
    );
}

#[test]
fn a_blocked_replay_says_what_to_do() {
    use crate::state::ReplayBlock;
    assert!(
        unconfirmed_page(Some(ReplayBlock::SignIn))
            .text_content()
            .contains("Sign in again, then check again.")
    );
    assert!(
        unconfirmed_page(Some(ReplayBlock::AskHost))
            .text_content()
            .contains("Ask the host to check the table.")
    );
    assert!(
        !unconfirmed_page(None)
            .text_content()
            .contains("Ask the host")
    );
}

#[test]
fn an_action_that_could_not_be_kept_says_so_calmly_and_leaves_the_button_enabled() {
    let mut view = launch(PlacementView::NotOpened, true);
    view.offered_action = Some(PlacementAction::OpenTable);
    let mut screen = screen_of(view);
    screen.storage_failed = true;
    let tree = page_of(screen);
    assert!(
        tree.text_content()
            .contains("We couldn't save this action on this device; try again.")
    );
    assert!(
        find(&tree, "Open the table")
            .unwrap()
            .attribute("disabled")
            .is_none()
    );
}

#[test]
fn unsafe_display_and_join_urls_are_omitted_instead_of_rendered_as_anchors() {
    for bad in [
        "javascript:alert(1)",
        "data:text/html,<script>alert(1)</script>",
        "//evil.example/steal",
    ] {
        let mut view = ready_links(true);
        view.display_url = Some(bad.to_owned());
        view.join_url = Some(bad.to_owned());
        let tree = page(view);
        assert!(
            !tree
                .elements()
                .into_iter()
                .any(|element| element.tag == "a" && element.attribute("href") == Some(bad)),
            "unsafe href rendered for {bad}"
        );
    }
}
