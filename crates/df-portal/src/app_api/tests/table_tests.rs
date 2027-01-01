//! The session page's API: reads, both actions, replay, authority, the link checks and the
//! reply builder (`P0-session-page.md` section 8).

use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use df_account_app::wire_campaign::{
    CampaignRole, FundingState, PlacementFailureKey, PlacementView, StartView, StopReason,
};
use df_types::{CampaignId, SessionId};

use super::fixtures::{Browser, Harness, Req, TABLE_DOMAIN, TABLE_PORT, table_origin};
use crate::app_api::{
    fakes::{Advance, LossPoint, PlacementScenario},
    ids,
    ports::{Actor, TableLinks, TablePhase, TableScope, TableSnapshot},
    table::{Rejection, launch_view},
    table_origin::LinkRefusal,
};

/// The ids of one table and what is needed to move it; the people are separate so a test can
/// borrow a browser and the table at once.
struct Table<'h> {
    harness: &'h Harness,
    campaign: CampaignId,
    session: SessionId,
    hex: String,
}

struct People<'h> {
    host: Browser<'h>,
    co_host: Browser<'h>,
    player: Browser<'h>,
    stranger: Browser<'h>,
}

async fn actor(browser: &Browser<'_>, name: &str) -> Actor {
    Actor {
        account: browser.account_id().await,
        display_name: name.to_owned(),
        is_verified: true,
    }
}

async fn table(harness: &Harness) -> (Table<'_>, People<'_>) {
    let mut host = harness.browser();
    host.sign_up_verified("table-host@example.test").await;
    let mut co_host = harness.browser();
    co_host.sign_up_verified("table-cohost@example.test").await;
    let mut player = harness.browser();
    player.sign_up_verified("table-player@example.test").await;
    let mut stranger = harness.browser();
    stranger
        .sign_up_verified("table-stranger@example.test")
        .await;
    let campaign = harness
        .ports
        .campaigns
        .seed_campaign(&actor(&host, "Host").await, "The Lantern Road");
    harness.ports.campaigns.seed_member(
        campaign,
        &actor(&co_host, "Cohost").await,
        CampaignRole::CoHost,
    );
    harness.ports.campaigns.seed_member(
        campaign,
        &actor(&player, "Player").await,
        CampaignRole::Player,
    );
    let session = harness.ports.campaigns.seed_lobby(campaign).unwrap();
    (
        Table {
            harness,
            campaign,
            session,
            hex: ids::hex(session.as_bytes()),
        },
        People {
            host,
            co_host,
            player,
            stranger,
        },
    )
}

impl Table<'_> {
    fn path(&self, tail: &str) -> String {
        format!("/app/api/sessions/{}/{tail}", self.hex)
    }

    fn set(&self, scenario: PlacementScenario) {
        self.harness
            .ports
            .placement
            .set_scenario(self.session, scenario);
    }

    fn advance(&self) {
        assert_eq!(
            self.harness.ports.placement.advance(self.session, true),
            Advance::Moved
        );
    }
}

async fn read(browser: &mut Browser<'_>, table: &Table<'_>) -> Value {
    let reply = browser.get(&table.path("game")).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    reply.json()
}

async fn act(
    browser: &mut Browser<'_>,
    table: &Table<'_>,
    route: &str,
    operation: &str,
    revision: u64,
) -> super::fixtures::Reply {
    browser
        .post(
            &table.path(route),
            &json!({"operation": operation, "revision": revision}),
        )
        .await
}

fn revision(view: &Value) -> u64 {
    view["revision"].as_u64().unwrap()
}

fn state(view: &Value) -> &str {
    view["table"]["state"].as_str().unwrap()
}

#[tokio::test]
async fn the_first_read_is_a_table_that_is_not_open_and_offers_the_manager_to_open_it() {
    let harness = Harness::new().await;
    let (t, mut people) = table(&harness).await;
    let view = read(&mut people.host, &t).await;
    assert_eq!(view["table"], json!({"state": "not_opened"}));
    assert_eq!(view["offered_action"], "open_table");
    assert_eq!(view["can_manage"], true);
    assert_eq!(view["campaign_name"], "The Lantern Road");
    assert_eq!(view["funding_needed"], false);
    assert_eq!(view["start"], json!({"state": "not_requested"}));
    for key in ["display_url", "join_url", "join_qr", "room_code"] {
        assert!(view.get(key).is_none(), "{key}");
    }
    let player = read(&mut people.player, &t).await;
    assert_eq!(player["offered_action"], Value::Null);
    assert_eq!(player["can_manage"], false);
}

#[tokio::test]
async fn a_read_never_changes_the_table_however_often_it_is_asked() {
    let harness = Harness::new().await;
    let (t, mut people) = table(&harness).await;
    let first = read(&mut people.host, &t).await;
    for _ in 0..5 {
        assert_eq!(read(&mut people.host, &t).await, first);
        assert_eq!(
            read(&mut people.player, &t).await["revision"],
            first["revision"]
        );
    }
}

#[tokio::test]
async fn a_stranger_gets_not_found_and_a_signed_out_visitor_is_refused() {
    let harness = Harness::new().await;
    let (t, mut people) = table(&harness).await;
    assert_eq!(
        people.stranger.get(&t.path("game")).await.status,
        StatusCode::NOT_FOUND
    );
    let missing = format!("/app/api/sessions/{}/game", "0".repeat(31) + "1");
    assert_eq!(
        people.host.get(&missing).await.status,
        StatusCode::NOT_FOUND
    );
    let mut visitor = harness.browser();
    assert_eq!(
        visitor.get(&t.path("game")).await.status,
        StatusCode::UNAUTHORIZED
    );
    for route in ["open-table", "restart"] {
        let reply = visitor
            .post(
                &t.path(route),
                &json!({"operation": "0".repeat(32), "revision": 1}),
            )
            .await;
        assert_ne!(reply.status, StatusCode::OK, "{route}");
    }
}

#[tokio::test]
async fn opening_the_table_walks_the_stages_and_a_ready_table_has_checked_links_for_the_manager() {
    let harness = Harness::new().await;
    let (t, mut people) = table(&harness).await;
    t.set(PlacementScenario::QueuedThenReady);
    let before = read(&mut people.host, &t).await;
    let operation = people.host.operation().await;
    let opened = act(
        &mut people.host,
        &t,
        "open-table",
        &operation,
        revision(&before),
    )
    .await;
    assert_eq!(opened.status, StatusCode::OK, "{}", opened.body);
    let queued = opened.json();
    assert_eq!(queued["table"], json!({"state": "queued", "position": 2}));
    assert!(revision(&queued) > revision(&before));
    let mut seen = Vec::new();
    while state(&read(&mut people.player, &t).await) != "ready" {
        seen.push(state(&read(&mut people.host, &t).await).to_owned());
        t.advance();
    }
    assert_eq!(
        seen,
        [
            "queued", "queued", "starting", "starting", "starting", "starting"
        ]
    );
    let manager = read(&mut people.host, &t).await;
    let player = read(&mut people.player, &t).await;
    let origin = table_origin();
    let display = manager["display_url"].as_str().unwrap();
    origin.check_display(&t.hex, display).unwrap();
    assert!(display.starts_with(&format!(
        "http://{}.{TABLE_DOMAIN}:{TABLE_PORT}/tv?k=",
        t.hex
    )));
    let code = manager["room_code"].as_str().unwrap();
    origin
        .check_join(&t.hex, manager["join_url"].as_str().unwrap(), code)
        .unwrap();
    assert!(manager["join_qr"]["width"].as_u64().unwrap() >= 21);
    // A player gets the phone join and never the television credential.
    assert!(player.get("display_url").is_none());
    assert_eq!(
        player["join_url"], manager["join_url"],
        "the join link is stable"
    );
    assert_eq!(player["room_code"], manager["room_code"]);
    // The television credential is made fresh for each read.
    let again = read(&mut people.host, &t).await;
    assert_ne!(again["display_url"], manager["display_url"]);
}

#[tokio::test]
async fn the_manager_sees_the_tv_link_while_the_table_is_unresponsive_too() {
    let harness = Harness::new().await;
    let (t, mut people) = table(&harness).await;
    t.set(PlacementScenario::Unresponsive);
    let view = read(&mut people.host, &t).await;
    assert_eq!(state(&view), "unresponsive");
    assert_eq!(view["offered_action"], "restart_table");
    assert!(view.get("display_url").is_some());
    assert!(view.get("join_url").is_some());
}

#[tokio::test]
async fn both_actions_refuse_each_person_who_may_not_or_the_wrong_state() {
    for (route, scenario, wrong_route) in [
        ("open-table", PlacementScenario::Intro, "restart"),
        ("restart", PlacementScenario::Unresponsive, "open-table"),
    ] {
        let harness = Harness::new().await;
        let (t, mut people) = table(&harness).await;
        t.set(scenario);
        let view = read(&mut people.host, &t).await;
        let basis = revision(&view);
        // A player and a stranger: not a manager, and not a member.
        let operation = people.player.operation().await;
        let refused = act(&mut people.player, &t, route, &operation, basis).await;
        assert_eq!(refused.status, StatusCode::FORBIDDEN, "{route}");
        assert_eq!(refused.json()["reason"], "not_manager");
        let operation = people.stranger.operation().await;
        let stranger = act(&mut people.stranger, &t, route, &operation, basis).await;
        assert_eq!(stranger.status, StatusCode::NOT_FOUND, "{route}");
        // An undelegated co-host is not a manager; a delegated one is.
        harness
            .ports
            .campaigns
            .set_co_hosts_can_start(t.campaign, false);
        let operation = people.co_host.operation().await;
        let undelegated = act(&mut people.co_host, &t, route, &operation, basis).await;
        assert_eq!(undelegated.status, StatusCode::FORBIDDEN, "{route}");
        assert_eq!(undelegated.json()["reason"], "not_manager");
        assert_eq!(
            read(&mut people.co_host, &t).await["offered_action"],
            Value::Null
        );
        // The action the table does not offer is not openable.
        let operation = people.host.operation().await;
        let wrong = act(&mut people.host, &t, wrong_route, &operation, basis).await;
        assert_eq!(wrong.status, StatusCode::CONFLICT, "{route}");
        assert_eq!(wrong.json()["reason"], "not_openable");
        // A bad operation id is invalid; a stale revision changes nothing.
        let invalid = act(&mut people.host, &t, route, "not-hex", basis).await;
        assert_eq!(invalid.status, StatusCode::UNPROCESSABLE_ENTITY, "{route}");
        let operation = people.host.operation().await;
        let stale = act(&mut people.host, &t, route, &operation, basis + 1_000_000).await;
        assert_eq!(stale.status, StatusCode::CONFLICT, "{route}");
        assert_eq!(stale.json()["reason"], "stale_revision");
        assert_eq!(
            read(&mut people.host, &t).await["revision"],
            view["revision"]
        );
        // The delegated co-host may act.
        harness
            .ports
            .campaigns
            .set_co_hosts_can_start(t.campaign, true);
        let operation = people.co_host.operation().await;
        let allowed = act(&mut people.co_host, &t, route, &operation, basis).await;
        assert_eq!(allowed.status, StatusCode::OK, "{route} {}", allowed.body);
    }
}

#[tokio::test]
async fn an_action_without_the_csrf_token_or_the_origin_is_refused_and_changes_nothing() {
    let harness = Harness::new().await;
    let (t, mut people) = table(&harness).await;
    let view = read(&mut people.host, &t).await;
    let operation = people.host.operation().await;
    let body = json!({"operation": operation, "revision": revision(&view)});
    for request in [
        Req::new(Method::POST, &t.path("open-table"))
            .json(&body)
            .csrf(None),
        Req::new(Method::POST, &t.path("open-table"))
            .json(&body)
            .origin(Some("https://elsewhere.example")),
        Req::new(Method::POST, &t.path("open-table"))
            .json(&body)
            .fetch_site(Some("cross-site")),
    ] {
        let reply = people.host.send(request).await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN, "{}", reply.body);
        assert_eq!(reply.json()["code"], "csrf_refused");
    }
    assert_eq!(
        read(&mut people.host, &t).await["revision"],
        view["revision"]
    );
}

#[tokio::test]
async fn funding_that_is_not_ready_withholds_opening_and_names_the_way_to_set_it_up() {
    let harness = Harness::new().await;
    let (t, mut people) = table(&harness).await;
    let host = actor(&people.host, "Host").await;
    let quote = df_account_app::wire_campaign::HostCreditView {
        price_version: [1; 16],
        hourly_micro_dollars: 8_000_000,
        available_micro_dollars: 0,
        cap_micro_dollars: 8_000_000,
        terms_version: 1,
        consented_at_ms: None,
        is_fundable: false,
    };
    harness
        .ports
        .finance
        .seed_host_credit(host.account, t.session, quote);
    let view = read(&mut people.host, &t).await;
    assert_eq!(view["offered_action"], Value::Null);
    assert_eq!(view["funding_needed"], true);
    let operation = people.host.operation().await;
    let refused = act(
        &mut people.host,
        &t,
        "open-table",
        &operation,
        revision(&view),
    )
    .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.body);
    assert_eq!(refused.json()["reason"], "not_funded");
    // A player is not told to set up funding.
    assert_eq!(read(&mut people.player, &t).await["funding_needed"], false);
    // Funded: the same table opens.
    let funded = df_account_app::wire_campaign::HostCreditView {
        consented_at_ms: Some(1),
        available_micro_dollars: 9_000_000,
        is_fundable: true,
        ..quote
    };
    harness
        .ports
        .finance
        .seed_host_credit(host.account, t.session, funded);
    let view = read(&mut people.host, &t).await;
    assert_eq!(view["offered_action"], "open_table");
    let operation = people.host.operation().await;
    let opened = act(
        &mut people.host,
        &t,
        "open-table",
        &operation,
        revision(&view),
    )
    .await;
    assert_eq!(opened.status, StatusCode::OK, "{}", opened.body);
}

#[tokio::test]
async fn the_same_operation_twice_is_one_transition_and_another_request_under_it_is_refused() {
    let harness = Harness::new().await;
    let (t, mut people) = table(&harness).await;
    t.set(PlacementScenario::ReadyQuickly);
    let view = read(&mut people.host, &t).await;
    let basis = revision(&view);
    let operation = people.host.operation().await;
    let first = act(&mut people.host, &t, "open-table", &operation, basis).await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.body);
    let after_first = revision(&first.json());
    let again = act(&mut people.host, &t, "open-table", &operation, basis).await;
    assert_eq!(again.status, StatusCode::OK, "{}", again.body);
    assert_eq!(revision(&again.json()), after_first, "no second transition");
    // Another action, basis or actor under the same operation is a reuse.
    let other_basis = act(&mut people.host, &t, "open-table", &operation, basis + 1).await;
    assert_eq!(other_basis.status, StatusCode::CONFLICT);
    assert_eq!(other_basis.json()["reason"], "operation_reused");
    let other_action = act(&mut people.host, &t, "restart", &operation, basis).await;
    assert_eq!(other_action.json()["reason"], "operation_reused");
    let other_actor = act(&mut people.co_host, &t, "open-table", &operation, basis).await;
    assert_eq!(other_actor.json()["reason"], "operation_reused");
    assert_eq!(
        read(&mut people.host, &t).await["revision"],
        json!(after_first)
    );
}

#[tokio::test]
async fn a_replay_after_a_stop_shows_the_stop_and_mints_credentials_fresh() {
    let harness = Harness::new().await;
    let (t, mut people) = table(&harness).await;
    t.set(PlacementScenario::ReadyQuickly);
    let view = read(&mut people.host, &t).await;
    let operation = people.host.operation().await;
    act(
        &mut people.host,
        &t,
        "open-table",
        &operation,
        revision(&view),
    )
    .await;
    t.advance();
    let ready = read(&mut people.host, &t).await;
    assert_eq!(state(&ready), "ready");
    // The table ends; the page's lost-reply retry is answered with the stop, no links.
    harness
        .ports
        .placement
        .set_scenario(t.session, PlacementScenario::Ended);
    let replay = act(
        &mut people.host,
        &t,
        "open-table",
        &operation,
        revision(&view),
    )
    .await;
    assert_eq!(replay.status, StatusCode::OK, "{}", replay.body);
    let replayed = replay.json();
    assert_eq!(
        replayed["table"],
        json!({"state": "stopped", "reason": "ended"})
    );
    assert!(replayed.get("display_url").is_none());
    // A replay on a ready table gets a new television credential, not the old one.
    t.set(PlacementScenario::ReadyQuickly);
    let view = read(&mut people.host, &t).await;
    let operation = people.host.operation().await;
    let first = act(
        &mut people.host,
        &t,
        "open-table",
        &operation,
        revision(&view),
    )
    .await;
    t.advance();
    let second = act(
        &mut people.host,
        &t,
        "open-table",
        &operation,
        revision(&view),
    )
    .await;
    assert_eq!(second.status, StatusCode::OK);
    assert!(
        first.json().get("display_url").is_none(),
        "not ready at the first answer"
    );
    let replayed = second.json();
    assert_eq!(state(&replayed), "ready");
    let reread = read(&mut people.host, &t).await;
    assert_ne!(replayed["display_url"], reread["display_url"]);
}

#[tokio::test]
async fn revisions_never_repeat_across_set_reread_and_eviction() {
    let harness = Harness::new().await;
    let (t, mut people) = table(&harness).await;
    let mut seen = std::collections::HashSet::new();
    for scenario in PlacementScenario::ALL {
        t.set(scenario);
        let view = read(&mut people.host, &t).await;
        assert!(
            seen.insert(revision(&view)),
            "{scenario:?} repeated a revision"
        );
    }
    // 65 more sessions push the first cursor out; reading it again starts a new revision.
    let before = revision(&read(&mut people.host, &t).await);
    let host = actor(&people.host, "Host").await;
    for index in 0..65 {
        let campaign = harness
            .ports
            .campaigns
            .seed_campaign(&host, &format!("Extra {index}"));
        let session = harness.ports.campaigns.seed_lobby(campaign).unwrap();
        let reply = people
            .host
            .get(&format!(
                "/app/api/sessions/{}/game",
                ids::hex(session.as_bytes())
            ))
            .await;
        assert_eq!(reply.status, StatusCode::OK);
        assert!(seen.insert(revision(&reply.json())));
    }
    let after = read(&mut people.host, &t).await;
    assert!(!seen.contains(&revision(&after)) && revision(&after) != before);
    // The old basis can never match again: nothing changes.
    let operation = people.host.operation().await;
    let stale = act(&mut people.host, &t, "open-table", &operation, before).await;
    assert_eq!(stale.status, StatusCode::CONFLICT, "{}", stale.body);
    assert_eq!(stale.json()["reason"], "stale_revision");
    assert_eq!(
        read(&mut people.host, &t).await["revision"],
        after["revision"]
    );
}

#[tokio::test]
async fn two_hundred_fifty_seven_receipts_keep_the_newest_and_the_evicted_basis_is_stale() {
    let harness = Harness::new().await;
    let (t, mut people) = table(&harness).await;
    let mut first = None;
    for index in 0..257 {
        t.set(PlacementScenario::Intro);
        let view = read(&mut people.host, &t).await;
        let operation = people.host.operation().await;
        let reply = act(
            &mut people.host,
            &t,
            "open-table",
            &operation,
            revision(&view),
        )
        .await;
        assert_eq!(reply.status, StatusCode::OK, "{index} {}", reply.body);
        if index == 0 {
            first = Some((operation, revision(&view)));
        }
    }
    let (operation, basis) = first.unwrap();
    // The newest receipt still answers as applied.
    let newest = people.host.operation().await;
    t.set(PlacementScenario::Intro);
    let view = read(&mut people.host, &t).await;
    let applied = act(&mut people.host, &t, "open-table", &newest, revision(&view)).await;
    assert_eq!(applied.status, StatusCode::OK);
    let again = act(&mut people.host, &t, "open-table", &newest, revision(&view)).await;
    assert_eq!(again.status, StatusCode::OK, "{}", again.body);
    let replay = act(&mut people.host, &t, "open-table", &operation, basis).await;
    assert_eq!(replay.status, StatusCode::CONFLICT, "{}", replay.body);
    assert_eq!(replay.json()["reason"], "stale_revision");
}

#[tokio::test]
async fn concurrent_duplicates_make_one_transition() {
    let harness = Harness::new().await;
    let (t, mut people) = table(&harness).await;
    t.set(PlacementScenario::QueuedThenReady);
    let view = read(&mut people.host, &t).await;
    let operation = people.host.operation().await;
    let body = json!({"operation": operation, "revision": revision(&view)});
    let path = t.path("open-table");
    let (mut a, mut b) = (harness.browser(), harness.browser());
    // Two copies of the same request by the same account, through two connections.
    a.cookies = people.host.cookies.clone();
    a.csrf = people.host.csrf.clone();
    b.cookies = people.host.cookies.clone();
    b.csrf = people.host.csrf.clone();
    let (first, second) = tokio::join!(a.post(&path, &body), b.post(&path, &body));
    assert_eq!(first.status, StatusCode::OK, "{}", first.body);
    assert_eq!(second.status, StatusCode::OK, "{}", second.body);
    assert_eq!(first.json()["revision"], second.json()["revision"]);
    assert_eq!(
        read(&mut people.host, &t).await["table"],
        json!({"state": "queued", "position": 2}),
        "the table moved once"
    );
}

#[tokio::test(start_paused = true)]
async fn a_reply_lost_before_the_commit_changes_nothing_and_the_retry_applies_once() {
    let harness = Harness::new().await;
    let (t, mut people) = table(&harness).await;
    t.set(PlacementScenario::ReadyQuickly);
    let view = read(&mut people.host, &t).await;
    let operation = people.host.operation().await;
    harness
        .ports
        .placement
        .lose_next_reply(LossPoint::BeforeCommit);
    let lost = act(
        &mut people.host,
        &t,
        "open-table",
        &operation,
        revision(&view),
    )
    .await;
    assert_eq!(lost.status, StatusCode::GATEWAY_TIMEOUT, "{}", lost.body);
    assert_eq!(lost.json()["code"], "unknown_outcome");
    assert_eq!(
        read(&mut people.host, &t).await["revision"],
        view["revision"]
    );
    let retry = act(
        &mut people.host,
        &t,
        "open-table",
        &operation,
        revision(&view),
    )
    .await;
    assert_eq!(retry.status, StatusCode::OK, "{}", retry.body);
    assert_eq!(state(&retry.json()), "starting");
}

#[tokio::test(start_paused = true)]
async fn a_reply_lost_after_the_commit_is_answered_by_the_retry_without_a_second_transition() {
    let harness = Harness::new().await;
    let (t, mut people) = table(&harness).await;
    t.set(PlacementScenario::ReadyQuickly);
    let view = read(&mut people.host, &t).await;
    let operation = people.host.operation().await;
    harness
        .ports
        .placement
        .lose_next_reply(LossPoint::AfterCommit);
    let lost = act(
        &mut people.host,
        &t,
        "open-table",
        &operation,
        revision(&view),
    )
    .await;
    assert_eq!(lost.status, StatusCode::GATEWAY_TIMEOUT, "{}", lost.body);
    let applied = read(&mut people.host, &t).await;
    assert_eq!(state(&applied), "starting", "it applied");
    let retry = act(
        &mut people.host,
        &t,
        "open-table",
        &operation,
        revision(&view),
    )
    .await;
    assert_eq!(retry.status, StatusCode::OK, "{}", retry.body);
    assert_eq!(retry.json()["revision"], applied["revision"]);
}

#[tokio::test]
async fn a_demoted_manager_is_refused_on_replay_exactly_as_on_a_new_request() {
    let harness = Harness::new().await;
    let (t, mut people) = table(&harness).await;
    t.set(PlacementScenario::ReadyQuickly);
    let view = read(&mut people.co_host, &t).await;
    let operation = people.co_host.operation().await;
    let first = act(
        &mut people.co_host,
        &t,
        "open-table",
        &operation,
        revision(&view),
    )
    .await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.body);
    t.advance();
    assert!(
        read(&mut people.co_host, &t)
            .await
            .get("display_url")
            .is_some()
    );
    harness
        .ports
        .campaigns
        .set_co_hosts_can_start(t.campaign, false);
    // The stored success is not handed back: the person is refused as they are now.
    let replay = act(
        &mut people.co_host,
        &t,
        "open-table",
        &operation,
        revision(&view),
    )
    .await;
    assert_eq!(replay.status, StatusCode::FORBIDDEN, "{}", replay.body);
    assert_eq!(replay.json()["reason"], "not_manager");
    let fresh = people.co_host.operation().await;
    let new_request = act(
        &mut people.co_host,
        &t,
        "open-table",
        &fresh,
        revision(&view),
    )
    .await;
    assert_eq!(new_request.status, replay.status);
    assert_eq!(
        new_request.json(),
        replay.json(),
        "a replay is indistinguishable"
    );
    // Reads still work, without the television credential.
    let read_after = read(&mut people.co_host, &t).await;
    assert!(read_after.get("display_url").is_none());
    assert!(read_after.get("join_url").is_some());
}

#[tokio::test]
async fn ending_the_session_through_the_campaign_gives_the_table_a_new_revision_once() {
    let harness = Harness::new().await;
    let (t, mut people) = table(&harness).await;
    let host = actor(&people.host, "Host").await;
    harness.ports.finance.seed_host_credit(
        host.account,
        t.session,
        df_account_app::wire_campaign::HostCreditView {
            price_version: [1; 16],
            hourly_micro_dollars: 1,
            available_micro_dollars: 1,
            cap_micro_dollars: 1,
            terms_version: 1,
            consented_at_ms: Some(1),
            is_fundable: true,
        },
    );
    let before = read(&mut people.host, &t).await;
    let operation = people.host.operation().await;
    let cancelled = people
        .host
        .post(&t.path("lobby/cancel"), &json!({"operation": operation}))
        .await;
    assert_eq!(cancelled.status, StatusCode::OK, "{}", cancelled.body);
    let after = read(&mut people.host, &t).await;
    assert_ne!(
        after["revision"], before["revision"],
        "a new state, a new revision"
    );
    assert_eq!(
        after["table"],
        json!({"state": "stopped", "reason": "ended"})
    );
    assert_eq!(
        read(&mut people.player, &t).await["revision"],
        after["revision"]
    );
    assert_eq!(
        read(&mut people.host, &t).await["revision"],
        after["revision"]
    );
}

#[tokio::test]
async fn another_change_in_progress_refuses_the_action_and_the_offer_at_route_level() {
    let harness = Harness::new().await;
    let (t, mut people) = table(&harness).await;
    harness
        .ports
        .placement
        .set_change_in_progress(t.session, true);
    let view = read(&mut people.host, &t).await;
    assert_eq!(view["offered_action"], Value::Null);
    assert_eq!(view["change_in_progress"], true);
    let operation = people.host.operation().await;
    let refused = act(
        &mut people.host,
        &t,
        "open-table",
        &operation,
        revision(&view),
    )
    .await;
    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.body);
    assert_eq!(refused.json()["reason"], "intent_open");
    harness
        .ports
        .placement
        .set_change_in_progress(t.session, false);
    let view = read(&mut people.host, &t).await;
    assert_eq!(view["offered_action"], "open_table");
}

fn quote(is_funded: bool) -> df_account_app::wire_campaign::HostCreditView {
    df_account_app::wire_campaign::HostCreditView {
        price_version: [1; 16],
        hourly_micro_dollars: 1,
        available_micro_dollars: if is_funded { 9 } else { 0 },
        cap_micro_dollars: 1,
        terms_version: 1,
        consented_at_ms: is_funded.then_some(1),
        is_fundable: is_funded,
    }
}

#[tokio::test]
async fn funding_that_changes_between_the_read_and_the_action_refuses_the_action() {
    let harness = Harness::new().await;
    let (t, mut people) = table(&harness).await;
    let host = actor(&people.host, "Host").await;
    harness
        .ports
        .finance
        .seed_host_credit(host.account, t.session, quote(true));
    let view = read(&mut people.host, &t).await;
    assert_eq!(view["offered_action"], "open_table");
    harness
        .ports
        .finance
        .seed_host_credit(host.account, t.session, quote(false));
    let operation = people.host.operation().await;
    let refused = act(
        &mut people.host,
        &t,
        "open-table",
        &operation,
        revision(&view),
    )
    .await;
    // The host's credit changed, so the table is a new state under a new revision: the action
    // offered under the old one is stale, and nothing moved.
    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.body);
    assert_eq!(refused.json()["reason"], "stale_revision");
    let now = read(&mut people.host, &t).await;
    assert_ne!(now["revision"], view["revision"]);
    assert_eq!(now["table"], json!({"state": "not_opened"}));
    assert_eq!(
        now["offered_action"],
        Value::Null,
        "the offer follows the new funding"
    );
}

#[tokio::test]
async fn a_session_being_prepared_never_sends_the_host_to_the_lobby_for_funding() {
    let harness = Harness::new().await;
    let (t, mut people) = table(&harness).await;
    let host = actor(&people.host, "Host").await;
    harness
        .ports
        .finance
        .seed_host_credit(host.account, t.session, quote(false));
    assert_eq!(read(&mut people.host, &t).await["funding_needed"], true);
    harness
        .ports
        .campaigns
        .set_session_preparing(t.session, true);
    let view = read(&mut people.host, &t).await;
    assert_eq!(
        view["funding_needed"], false,
        "a preparing session settles its own funding"
    );
    assert_eq!(view["offered_action"], Value::Null);
}

#[tokio::test]
async fn a_scripted_funding_failure_stays_until_funding_is_restored() {
    let harness = Harness::new().await;
    let (t, mut people) = table(&harness).await;
    t.set(PlacementScenario::FailsNotFunded);
    let view = read(&mut people.host, &t).await;
    let operation = people.host.operation().await;
    act(
        &mut people.host,
        &t,
        "open-table",
        &operation,
        revision(&view),
    )
    .await;
    t.advance();
    let failed = read(&mut people.host, &t).await;
    assert_eq!(failed["table"]["cause"], "not_funded");
    assert_eq!(
        failed["offered_action"],
        Value::Null,
        "no retry without credit"
    );
    harness.ports.placement.restore_funding(t.session);
    let restored = read(&mut people.host, &t).await;
    assert_eq!(restored["offered_action"], "open_table");
    assert_ne!(restored["revision"], failed["revision"]);
}

#[tokio::test]
async fn no_offered_action_is_ever_refused_by_the_fake() {
    let harness = Harness::new().await;
    let (t, mut people) = table(&harness).await;
    for scenario in PlacementScenario::ALL {
        t.set(scenario);
        if scenario == PlacementScenario::FailsNotFunded {
            continue;
        }
        for _ in 0..20 {
            let view = read(&mut people.host, &t).await;
            let route = match view["offered_action"].as_str() {
                Some("open_table") => "open-table",
                Some("restart_table") => "restart",
                _ => {
                    if harness.ports.placement.advance(t.session, true) != Advance::Moved {
                        break;
                    }
                    continue;
                }
            };
            let operation = people.host.operation().await;
            let reply = act(&mut people.host, &t, route, &operation, revision(&view)).await;
            assert_eq!(
                reply.status,
                StatusCode::OK,
                "{scenario:?} {route}: {}",
                reply.body
            );
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_read_that_never_answers_ends_at_the_two_second_deadline() {
    let harness = Harness::new().await;
    let (t, mut people) = table(&harness).await;
    harness.ports.placement.stall_next_read();
    let reply = people.host.get(&t.path("game")).await;
    assert_eq!(
        reply.status,
        StatusCode::SERVICE_UNAVAILABLE,
        "{}",
        reply.body
    );
    assert_eq!(reply.json()["code"], "unavailable");
    assert_eq!(
        people.host.get(&t.path("game")).await.status,
        StatusCode::OK
    );
}

fn seen_by(harness: &Harness) -> Vec<String> {
    harness.ports.placement.status().sessions[0].seen_by.clone()
}

/// Reads the table and tells the server the page drew it, as the runtime does after its patch.
async fn see(browser: &mut Browser<'_>, table: &Table<'_>) -> Value {
    let view = read(browser, table).await;
    let reply = browser
        .post(
            &table.path("seen"),
            &json!({"revision": revision(&view), "step": state(&view)}),
        )
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    view
}

#[tokio::test]
async fn only_the_clients_acknowledgement_credits_a_step_never_a_read() {
    let harness = Harness::new().await;
    let (t, mut people) = table(&harness).await;
    let host = actor(&people.host, "Host").await;
    harness.ports.placement.label_account(host.account, "host");
    let view = read(&mut people.host, &t).await;
    assert!(
        seen_by(&harness).is_empty(),
        "a read, written in full, credits nobody"
    );
    let ack = |revision: u64, step: &str| json!({"revision": revision, "step": step});
    // A wrong revision, or a wrong step for the revision, credits nobody.
    for body in [
        ack(revision(&view) + 1, "not_opened"),
        ack(revision(&view), "ready"),
    ] {
        let reply = people.host.post(&t.path("seen"), &body).await;
        assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
        assert!(seen_by(&harness).is_empty(), "{body}");
    }
    // A step the browser has not got is not a step: an unknown name is refused.
    let invalid = people
        .host
        .post(&t.path("seen"), &ack(revision(&view), "nonsense"))
        .await;
    assert_eq!(invalid.status, StatusCode::UNPROCESSABLE_ENTITY);
    // A stranger's acknowledgement is a missing session.
    let stranger = people
        .stranger
        .post(&t.path("seen"), &ack(revision(&view), "not_opened"))
        .await;
    assert_eq!(stranger.status, StatusCode::NOT_FOUND);
    let reply = people
        .host
        .post(&t.path("seen"), &ack(revision(&view), "not_opened"))
        .await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(seen_by(&harness), ["host"]);
}

#[tokio::test]
async fn an_acknowledgement_needs_the_csrf_token_like_any_change() {
    let harness = Harness::new().await;
    let (t, mut people) = table(&harness).await;
    let view = read(&mut people.host, &t).await;
    let body = json!({"revision": revision(&view), "step": "not_opened"});
    let reply = people
        .host
        .send(
            Req::new(Method::POST, &t.path("seen"))
                .json(&body)
                .csrf(None),
        )
        .await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert!(seen_by(&harness).is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_reply_finished_after_its_deadline_is_refused_not_sent_and_nothing_is_queued() {
    use crate::app_api::{state::TableTasks, table::Timing};
    let origin = std::sync::Arc::new(table_origin());
    let tasks = TableTasks::default();
    let late = tokio::time::Instant::now() - std::time::Duration::from_secs(30);
    let mut snapshot = ready_snapshot(Some(good_display()), good_join(), "ABC234");
    snapshot.scope = scope(true);
    let session = ids::session(HEX).unwrap();
    let timing = |started| Timing {
        started,
        deadline: std::time::Duration::from_secs(2),
        late: df_account_app::wire::ErrorCode::Unavailable,
    };
    let refused = crate::app_api::table::project_within(
        &origin,
        &tasks,
        session,
        snapshot.clone(),
        timing(late),
    )
    .await
    .expect_err("the deadline was over before the projection");
    assert_eq!(
        refused.error.code,
        df_account_app::wire::ErrorCode::Unavailable
    );
    assert_eq!(
        tasks.running(),
        0,
        "no blocking work is enqueued once the time is over"
    );
    assert!(
        crate::app_api::table::project_within(
            &origin,
            &tasks,
            session,
            snapshot,
            timing(tokio::time::Instant::now()),
        )
        .await
        .is_ok()
    );
}

#[tokio::test(start_paused = true)]
async fn an_action_whose_request_disconnected_is_still_owned_and_ends_at_its_limit() {
    let harness = Harness::new().await;
    let (t, mut people) = table(&harness).await;
    t.set(PlacementScenario::ReadyQuickly);
    let view = read(&mut people.host, &t).await;
    let operation = people.host.operation().await;
    harness
        .ports
        .placement
        .lose_next_reply(LossPoint::AfterCommit);
    // The browser goes away a second into the request: its future is dropped.
    let request = act(
        &mut people.host,
        &t,
        "open-table",
        &operation,
        revision(&view),
    );
    let gone = tokio::time::timeout(std::time::Duration::from_secs(1), request).await;
    assert!(
        gone.is_err(),
        "the request was still waiting when it was dropped"
    );
    assert_eq!(
        harness.tasks.running(),
        1,
        "the action is still owned and tracked"
    );
    // It cannot run unbounded: at its limit it is cancelled and leaves the owner.
    tokio::time::sleep(std::time::Duration::from_secs(61)).await;
    assert_eq!(harness.tasks.running(), 0);
}

#[tokio::test]
async fn too_many_actions_in_flight_are_refused_as_busy() {
    let tasks = crate::app_api::state::TableTasks::default();
    for _ in 0..256 {
        assert!(tasks.spawn(std::future::pending()).is_ok());
    }
    let refused = tasks.spawn(std::future::pending()).expect_err("busy");
    assert_eq!(refused.error.code, df_account_app::wire::ErrorCode::Busy);
}

#[tokio::test]
async fn a_cancellation_between_the_locks_never_mixes_a_live_phase_with_cancelled_funding() {
    let harness = Harness::new().await;
    let (t, mut people) = table(&harness).await;
    let host = actor(&people.host, "Host").await;
    harness
        .ports
        .finance
        .seed_host_credit(host.account, t.session, quote(true));
    // A table that is Ready, with a television link for its host.
    t.set(PlacementScenario::ReadyQuickly);
    let view = read(&mut people.host, &t).await;
    let operation = people.host.operation().await;
    act(
        &mut people.host,
        &t,
        "open-table",
        &operation,
        revision(&view),
    )
    .await;
    t.advance();
    assert_eq!(state(&read(&mut people.host, &t).await), "ready");
    // The host's lobby is cancelled after the campaign lock is taken and before the finance lock.
    let finance = harness.ports.finance.clone();
    let (account, session) = (host.account, t.session);
    harness.ports.placement.on_next_lock_gap(move || {
        let cancel = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap();
            runtime.block_on(async {
                crate::app_api::ports::FinancePort::cancel_host_lobby(&finance, account, session)
                    .await
                    .unwrap();
            });
        });
        cancel.join().unwrap();
    });
    let during = read(&mut people.host, &t).await;
    // The answer is one moment's: the session has ended, so it is a stop with no credentials,
    // not a ready table whose host funding is already gone.
    assert_eq!(
        during["table"],
        json!({"state": "stopped", "reason": "ended"}),
        "{during}"
    );
    assert!(during.get("display_url").is_none());
    assert!(during.get("join_url").is_none());
    assert_eq!(during["offered_action"], Value::Null);
}

#[tokio::test]
async fn cancelling_again_queues_nothing_and_the_queue_is_bounded() {
    let harness = Harness::new().await;
    let (t, mut people) = table(&harness).await;
    let host = actor(&people.host, "Host").await;
    harness
        .ports
        .finance
        .seed_host_credit(host.account, t.session, quote(true));
    for _ in 0..50 {
        let operation = people.host.operation().await;
        let reply = people
            .host
            .post(&t.path("lobby/cancel"), &json!({"operation": operation}))
            .await;
        assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    }
    assert!(harness.ports.finance.ended_queue_len() <= 1);
}

#[tokio::test]
async fn advancing_by_hand_waits_for_the_cohort_unless_forced() {
    let harness = Harness::new().await;
    let (t, mut people) = table(&harness).await;
    harness
        .ports
        .placement
        .set_cohort(&["host".to_owned(), "player".to_owned()]);
    let host = actor(&people.host, "Host").await;
    let player = actor(&people.player, "Player").await;
    harness.ports.placement.label_account(host.account, "host");
    harness
        .ports
        .placement
        .label_account(player.account, "player");
    t.set(PlacementScenario::Intro);
    let view = read(&mut people.host, &t).await;
    let operation = people.host.operation().await;
    act(
        &mut people.host,
        &t,
        "open-table",
        &operation,
        revision(&view),
    )
    .await;
    see(&mut people.host, &t).await;
    assert_eq!(
        harness.ports.placement.advance(t.session, false),
        Advance::WaitingFor(vec!["player".to_owned()])
    );
    see(&mut people.player, &t).await;
    assert_eq!(
        harness.ports.placement.advance(t.session, false),
        Advance::Moved
    );
    assert_eq!(
        harness.ports.placement.advance(t.session, false),
        Advance::WaitingFor(vec!["host".to_owned(), "player".to_owned()])
    );
    assert_eq!(
        harness.ports.placement.advance(t.session, true),
        Advance::Moved
    );
}

#[tokio::test]
async fn the_preview_state_stays_bounded() {
    let harness = Harness::new().await;
    let (t, mut people) = table(&harness).await;
    t.set(PlacementScenario::ReadyQuickly);
    let view = read(&mut people.host, &t).await;
    let operation = people.host.operation().await;
    act(
        &mut people.host,
        &t,
        "open-table",
        &operation,
        revision(&view),
    )
    .await;
    harness.ports.placement.fail_reads(t.session, 1_000_000);
    let host = actor(&people.host, "Host").await;
    for index in 0..70 {
        let campaign = harness
            .ports
            .campaigns
            .seed_campaign(&host, &format!("Extra {index}"));
        let session = harness.ports.campaigns.seed_lobby(campaign).unwrap();
        harness.ports.placement.fail_reads(session, 1);
    }
    assert!(harness.ports.placement.status().sessions.len() <= 64);
    // The first table's cursor and its receipts were dropped together: the old operation no longer
    // answers as applied.
    let replay = act(
        &mut people.host,
        &t,
        "open-table",
        &operation,
        revision(&view),
    )
    .await;
    assert_eq!(replay.status, StatusCode::CONFLICT, "{}", replay.body);
    assert_eq!(replay.json()["reason"], "stale_revision");
}

#[tokio::test]
async fn a_cancelled_table_reads_as_ended_not_missing_and_a_reader_sees_it_stop() {
    let harness = Harness::new().await;
    let (t, mut people) = table(&harness).await;
    let host = actor(&people.host, "Host").await;
    // The page was open on an unopened table; the host cancels the lobby.
    harness.ports.finance.seed_host_credit(
        host.account,
        t.session,
        df_account_app::wire_campaign::HostCreditView {
            price_version: [1; 16],
            hourly_micro_dollars: 1,
            available_micro_dollars: 1,
            cap_micro_dollars: 1,
            terms_version: 1,
            consented_at_ms: Some(1),
            is_fundable: true,
        },
    );
    assert_eq!(state(&read(&mut people.player, &t).await), "not_opened");
    let operation = people.host.operation().await;
    let cancelled = people
        .host
        .post(&t.path("lobby/cancel"), &json!({"operation": operation}))
        .await;
    assert_eq!(cancelled.status, StatusCode::OK, "{}", cancelled.body);
    for browser in [&mut people.player, &mut people.host] {
        let view = browser.get(&t.path("game")).await;
        assert_eq!(view.status, StatusCode::OK, "{}", view.body);
        let view = view.json();
        assert_eq!(
            view["table"],
            json!({"state": "stopped", "reason": "ended"})
        );
        assert_eq!(view["offered_action"], Value::Null);
    }
    assert_eq!(
        people.stranger.get(&t.path("game")).await.status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn a_failed_read_is_unavailable_and_a_repeat_succeeds() {
    let harness = Harness::new().await;
    let (t, mut people) = table(&harness).await;
    harness.ports.placement.fail_reads(t.session, 2);
    for _ in 0..2 {
        let reply = people.host.get(&t.path("game")).await;
        assert_eq!(reply.status, StatusCode::SERVICE_UNAVAILABLE);
    }
    assert_eq!(
        people.host.get(&t.path("game")).await.status,
        StatusCode::OK
    );
}

// ---- the reply builder -----------------------------------------------------------------------

/// `launch_view` over a snapshot read under `scope`.
fn launch(
    origin: &crate::app_api::TableOrigin,
    scope: &TableScope,
    mut snapshot: TableSnapshot,
) -> (
    df_account_app::wire_campaign::GameLaunchView,
    Option<Rejection>,
) {
    snapshot.scope = scope.clone();
    launch_view(origin, HEX, snapshot)
}

const HEX: &str = "0123456789abcdef0123456789abcdef";

fn scope(can_manage: bool) -> TableScope {
    TableScope {
        campaign: CampaignId::from_hex("07070707070707070707070707070707").expect("campaign id"),
        campaign_name: "Friday".to_owned(),
        phase: TablePhase::Lobby,
        can_manage,
        poll_seconds: 3,
    }
}

fn ready_snapshot(display: Option<String>, join: String, room: &str) -> TableSnapshot {
    TableSnapshot {
        revision: 9,
        table: PlacementView::Ready,
        start: StartView::Active,
        funding: FundingState::Ready,
        scope: scope(true),
        is_simulated: false,
        reports_seen: false,
        change_in_progress: false,
        placement_available: true,
        links: Some(TableLinks {
            display_url: display,
            join_url: join,
            room_code: room.to_owned(),
        }),
    }
}

fn good_display() -> String {
    format!("http://{HEX}.{TABLE_DOMAIN}:{TABLE_PORT}/tv?k=abc")
}

fn good_join() -> String {
    format!("http://{HEX}.{TABLE_DOMAIN}:{TABLE_PORT}/play?k=abc&code=ABC234")
}

#[test]
fn good_links_pass_with_a_valid_qr_and_the_manager_only_gets_the_tv_credential() {
    let origin = table_origin();
    let snapshot = ready_snapshot(Some(good_display()), good_join(), "ABC234");
    let (view, rejection) = launch(&origin, &scope(true), snapshot.clone());
    assert_eq!(rejection, None);
    assert_eq!(view.table, PlacementView::Ready);
    assert_eq!(view.display_url.as_deref(), Some(good_display().as_str()));
    assert!(view.join_qr.as_ref().is_some_and(|qr| qr.is_valid()));
    assert_eq!(view.start, StartView::Active);
    // A person who cannot manage now never gets the credential an earlier read made for a manager.
    let (view, rejection) = launch(&origin, &scope(false), snapshot);
    assert_eq!(rejection, None);
    assert_eq!(view.display_url, None);
    assert!(view.join_url.is_some());
    assert_eq!(view.offered_action, None);
}

#[test]
fn a_person_promoted_after_the_read_gets_no_credential_the_read_did_not_make_for_them() {
    let origin = table_origin();
    let snapshot = ready_snapshot(None, good_join(), "ABC234");
    let (view, rejection) = launch(&origin, &scope(true), snapshot);
    assert_eq!(rejection, None);
    assert_eq!(view.display_url, None, "the next read makes one");
}

#[test]
fn every_bad_link_replaces_the_table_with_a_failure_and_offers_nothing() {
    let origin = table_origin();
    let cases: Vec<(String, String, &str, Rejection)> = vec![
        (
            good_display().replace("http://", "https://"),
            good_join(),
            "ABC234",
            Rejection::Link(LinkRefusal::Scheme),
        ),
        (
            good_display().replace(HEX, "feedfeedfeedfeedfeedfeedfeedfeed"),
            good_join(),
            "ABC234",
            Rejection::Link(LinkRefusal::Host),
        ),
        (
            good_display().replace("/tv", "/play"),
            good_join(),
            "ABC234",
            Rejection::Link(LinkRefusal::Path),
        ),
        (
            good_display().replace("://", "://u:p@"),
            good_join(),
            "ABC234",
            Rejection::Link(LinkRefusal::Host),
        ),
        (
            format!("{}#x", good_display()),
            good_join(),
            "ABC234",
            Rejection::Link(LinkRefusal::Query),
        ),
        (
            good_display().replace("?k=abc", "?k=abc&k=def"),
            good_join(),
            "ABC234",
            Rejection::Link(LinkRefusal::Query),
        ),
        (
            good_display().replace("?k=abc", ""),
            good_join(),
            "ABC234",
            Rejection::Link(LinkRefusal::Query),
        ),
        (
            "/tv?k=abc".to_owned(),
            good_join(),
            "ABC234",
            Rejection::Link(LinkRefusal::Scheme),
        ),
        (
            good_display(),
            good_join().replace("&code=ABC234", ""),
            "ABC234",
            Rejection::Link(LinkRefusal::RoomCode),
        ),
        (
            good_display(),
            good_join().replace("ABC234", "ABC0O1"),
            "ABC0O1",
            Rejection::Link(LinkRefusal::RoomCode),
        ),
        (
            good_display(),
            good_join(),
            "ZZZ999",
            Rejection::Link(LinkRefusal::RoomCode),
        ),
        (
            good_display(),
            good_join(),
            "",
            Rejection::Link(LinkRefusal::RoomCode),
        ),
    ];
    for (display, join, room, expected) in cases {
        let snapshot = ready_snapshot(Some(display.clone()), join.clone(), room);
        let (view, rejection) = launch(&origin, &scope(true), snapshot);
        assert_eq!(rejection, Some(expected), "{display} {join} {room}");
        assert_eq!(
            view.table,
            PlacementView::Failed {
                cause: PlacementFailureKey::Unavailable,
                can_retry: false
            }
        );
        assert_eq!(view.offered_action, None);
        assert!(view.display_url.is_none() && view.join_url.is_none());
        assert!(view.join_qr.is_none() && view.room_code.is_none());
    }
}

#[test]
fn missing_links_on_a_ready_table_fail_it_and_an_unconfigured_origin_shows_none_ready() {
    let origin = table_origin();
    let mut snapshot = ready_snapshot(None, good_join(), "ABC234");
    snapshot.links = None;
    let (view, rejection) = launch(&origin, &scope(true), snapshot.clone());
    assert_eq!(rejection, Some(Rejection::MissingLinks));
    assert!(matches!(view.table, PlacementView::Failed { .. }));
    let none = crate::app_api::TableOrigin::none();
    let good = ready_snapshot(Some(good_display()), good_join(), "ABC234");
    let (view, rejection) = launch(&none, &scope(true), good);
    assert!(rejection.is_some());
    assert!(matches!(view.table, PlacementView::Failed { .. }));
}

#[test]
fn a_session_that_ended_shows_as_ended_with_no_links_whatever_the_snapshot_says() {
    let origin = table_origin();
    let mut ended = scope(true);
    ended.phase = TablePhase::Ended;
    let snapshot = ready_snapshot(Some(good_display()), good_join(), "ABC234");
    let (view, rejection) = launch(&origin, &ended, snapshot);
    assert_eq!(rejection, None);
    assert_eq!(
        view.table,
        PlacementView::Stopped {
            reason: StopReason::Ended
        }
    );
    assert!(view.display_url.is_none() && view.join_url.is_none());
    assert_eq!(view.offered_action, None);
}

#[test]
fn links_are_not_kept_for_a_table_that_is_not_ready_even_if_the_port_made_some() {
    let origin = table_origin();
    let mut snapshot = ready_snapshot(Some(good_display()), good_join(), "ABC234");
    snapshot.table = PlacementView::Queued { position: 1 };
    let (view, rejection) = launch(&origin, &scope(true), snapshot);
    assert_eq!(rejection, None);
    assert!(view.display_url.is_none() && view.join_url.is_none());
}

#[test]
fn the_debug_text_of_links_and_views_prints_no_credential_code_or_module() {
    let links = TableLinks {
        display_url: Some(good_display()),
        join_url: good_join(),
        room_code: "ABC234".to_owned(),
    };
    let text = format!("{links:?}");
    for secret in ["abc", "ABC234", TABLE_DOMAIN, HEX] {
        assert!(!text.contains(secret), "{text}");
    }
    let snapshot = ready_snapshot(Some(good_display()), good_join(), "ABC234");
    let (view, _) = launch(&table_origin(), &scope(true), snapshot);
    let text = format!("{view:?}");
    for secret in ["abc", "ABC234", TABLE_DOMAIN, "crispEdges"] {
        assert!(!text.contains(secret), "{text}");
    }
    assert!(!text.contains(&view.join_qr.unwrap().dark));
}

#[tokio::test]
async fn an_actions_own_reply_never_counts_as_a_sighting() {
    let harness = Harness::new().await;
    let (t, mut people) = table(&harness).await;
    let host = actor(&people.host, "Host").await;
    harness.ports.placement.label_account(host.account, "host");
    t.set(PlacementScenario::ReadyQuickly);
    let view = see(&mut people.host, &t).await;
    assert_eq!(seen_by(&harness), ["host"]);
    let operation = people.host.operation().await;
    let reply = act(
        &mut people.host,
        &t,
        "open-table",
        &operation,
        revision(&view),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);
    // The action moved the table to a new step; its reply was written in full, and nobody is
    // credited with having seen the step until a read of it is shown.
    assert!(seen_by(&harness).is_empty());
    see(&mut people.host, &t).await;
    assert_eq!(seen_by(&harness), ["host"]);
}

#[tokio::test]
async fn a_replay_refused_before_the_receipt_changes_nothing_and_the_receipt_answers_later() {
    let harness = Harness::new().await;
    let (t, mut people) = table(&harness).await;
    t.set(PlacementScenario::ReadyQuickly);
    let view = read(&mut people.co_host, &t).await;
    let operation = people.co_host.operation().await;
    let first = act(
        &mut people.co_host,
        &t,
        "open-table",
        &operation,
        revision(&view),
    )
    .await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.body);
    let applied = read(&mut people.host, &t).await["revision"].clone();
    let body = json!({"operation": operation, "revision": revision(&view)});
    // Signed out: refused by the guard before any receipt is looked up.
    let mut signed_out = harness.browser();
    let refused = signed_out.post(&t.path("open-table"), &body).await;
    assert_eq!(refused.status, StatusCode::UNAUTHORIZED, "{}", refused.body);
    // Not a manager now: refused before the receipt, and the table did not move.
    harness
        .ports
        .campaigns
        .set_co_hosts_can_start(t.campaign, false);
    let refused = people.co_host.post(&t.path("open-table"), &body).await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.body);
    assert_eq!(refused.json()["reason"], "not_manager");
    assert_eq!(read(&mut people.host, &t).await["revision"], applied);
    // Allowed again: the same operation is answered from its receipt, not applied twice.
    harness
        .ports
        .campaigns
        .set_co_hosts_can_start(t.campaign, true);
    let replay = people.co_host.post(&t.path("open-table"), &body).await;
    assert_eq!(replay.status, StatusCode::OK, "{}", replay.body);
    assert_eq!(replay.json()["revision"], applied);
}

#[test]
fn writers_are_held_back_while_an_action_is_decided() {
    use std::sync::{Arc, Mutex};
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let harness = Harness::new().await;
        let (t, mut people) = table(&harness).await;
        let host = actor(&people.host, "Host").await;
        harness
            .ports
            .finance
            .seed_host_credit(host.account, t.session, quote(true));
        t.set(PlacementScenario::ReadyQuickly);
        let view = read(&mut people.host, &t).await;
        let operation = people.host.operation().await;
        // Inside the decision, a writer tries to change what it was decided on: the delegation
        // and the host's credit. It must wait until the action is done.
        let writer = Arc::new(Mutex::new(None));
        let campaigns = Arc::clone(&harness.ports.campaigns);
        let finance = harness.ports.finance.clone();
        let (campaign, session, account) = (t.campaign, t.session, host.account);
        let slot = Arc::clone(&writer);
        harness.ports.placement.on_next_commit(move || {
            let handle = std::thread::spawn(move || {
                campaigns.set_co_hosts_can_start(campaign, false);
                finance.seed_host_credit(account, session, quote(false));
            });
            // Give the writer every chance to get in; it must not.
            std::thread::sleep(std::time::Duration::from_millis(200));
            assert!(!handle.is_finished(), "a writer got in during the decision");
            *slot.lock().unwrap() = Some(handle);
        });
        let reply = act(
            &mut people.host,
            &t,
            "open-table",
            &operation,
            revision(&view),
        )
        .await;
        assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
        // Once the action is done the writer lands: the next action sees the new funding.
        let handle = writer.lock().unwrap().take().expect("the hook ran");
        handle.join().unwrap();
        let after = read(&mut people.host, &t).await;
        assert_eq!(
            after["table"]["state"], "starting",
            "opened under what it was decided on"
        );
        let view_after = harness.ports.finance.clone();
        let _ = view_after;
    });
}

/// Starts keeping the audit lines this test binary records (the one sink the crate's tests share).
fn capture_audit() {
    let _ = df_observe::install_audit_sink(crate::router_tests::capture);
}

fn hex_of(table: &Table<'_>) -> String {
    ids::hex(table.session.as_bytes())
}

/// The table-action audit lines of one table.
fn audit_of(session_hex: &str) -> Vec<String> {
    let prefix = format!("SESSION table_action session={session_hex} ");
    crate::router_tests::captured()
        .lock()
        .unwrap()
        .iter()
        .filter(|line| line.starts_with(&prefix))
        .cloned()
        .collect()
}

#[tokio::test(start_paused = true)]
async fn shutdown_ends_a_disconnected_action_and_records_it_as_abandoned() {
    capture_audit();
    let harness = Harness::new().await;
    let (t, mut people) = table(&harness).await;
    t.set(PlacementScenario::ReadyQuickly);
    let view = read(&mut people.host, &t).await;
    let operation = people.host.operation().await;
    harness
        .ports
        .placement
        .lose_next_reply(LossPoint::AfterCommit);
    let request = act(
        &mut people.host,
        &t,
        "open-table",
        &operation,
        revision(&view),
    );
    assert!(
        tokio::time::timeout(std::time::Duration::from_secs(1), request)
            .await
            .is_err()
    );
    assert_eq!(harness.tasks.running(), 1);
    assert!(audit_of(&hex_of(&t)).is_empty());
    harness
        .tasks
        .shutdown(std::time::Duration::from_secs(2))
        .await;
    assert_eq!(
        harness.tasks.running(),
        0,
        "the action was cancelled and joined"
    );
    let lines = audit_of(&hex_of(&t));
    assert_eq!(lines.len(), 1, "one terminal record: {lines:?}");
    assert!(lines[0].contains("result=abandoned"), "{}", lines[0]);
    // Nothing is admitted after shutdown.
    let refused = harness
        .tasks
        .spawn(std::future::ready(()))
        .expect_err("closed");
    assert_eq!(
        refused.error.code,
        df_account_app::wire::ErrorCode::Unavailable
    );
}

#[tokio::test(start_paused = true)]
async fn shutdown_lets_a_finishing_action_complete_within_its_grace() {
    capture_audit();
    let harness = Harness::new().await;
    let (t, mut people) = table(&harness).await;
    t.set(PlacementScenario::ReadyQuickly);
    let view = read(&mut people.host, &t).await;
    let operation = people.host.operation().await;
    let request = act(
        &mut people.host,
        &t,
        "open-table",
        &operation,
        revision(&view),
    );
    // The request is polled first: its action is admitted, then shutdown starts while the action
    // has not run yet, and the action finishes inside the grace.
    let stop = harness.tasks.shutdown(std::time::Duration::from_secs(2));
    let (reply, ()) = tokio::join!(request, stop);
    let lines = audit_of(&hex_of(&t));
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("result=ok"), "{}", lines[0]);
    assert_eq!(harness.tasks.running(), 0);
    // The action applied, but its reply could not be projected once shutdown began: the page is
    // told the outcome is unknown and its replay answers.
    assert_eq!(
        reply.status,
        StatusCode::SERVICE_UNAVAILABLE,
        "{}",
        reply.body
    );
}

#[tokio::test]
async fn shutdown_records_an_admitted_action_that_never_ran_as_abandoned() {
    capture_audit();
    let harness = Harness::new().await;
    let (t, mut people) = table(&harness).await;
    t.set(PlacementScenario::ReadyQuickly);
    let view = read(&mut people.host, &t).await;
    let operation = people.host.operation().await;
    {
        let request = act(
            &mut people.host,
            &t,
            "open-table",
            &operation,
            revision(&view),
        );
        let mut request = std::pin::pin!(request);
        // Polled by hand, never yielding to the runtime: the action is admitted, and its task has
        // not run once.
        std::future::poll_fn(|context| {
            for _ in 0..10_000 {
                assert!(request.as_mut().poll(context).is_pending(), "answered");
                if harness.tasks.running() == 1 {
                    return std::task::Poll::Ready(());
                }
            }
            panic!("the action was never admitted");
        })
        .await;
        // The request goes away (a disconnect) before the action ever ran.
    }
    assert!(audit_of(&hex_of(&t)).is_empty());
    harness.tasks.shutdown(std::time::Duration::ZERO).await;
    assert_eq!(harness.tasks.running(), 0);
    let lines = audit_of(&hex_of(&t));
    assert_eq!(lines.len(), 1, "one terminal record: {lines:?}");
    assert!(lines[0].contains("result=abandoned"), "{}", lines[0]);
}

#[tokio::test]
async fn a_manager_demoted_after_the_commit_gets_no_television_credential() {
    let harness = Harness::new().await;
    let (t, mut people) = table(&harness).await;
    t.set(PlacementScenario::ReadyQuickly);
    // The co-host (not the host) opens the table; delegation lets it manage.
    let view = read(&mut people.co_host, &t).await;
    let operation = people.co_host.operation().await;
    let first = act(
        &mut people.co_host,
        &t,
        "open-table",
        &operation,
        revision(&view),
    )
    .await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.body);
    t.advance();
    // A replay while the co-host still manages carries the credential.
    let before = act(
        &mut people.co_host,
        &t,
        "open-table",
        &operation,
        revision(&view),
    )
    .await;
    assert_eq!(before.status, StatusCode::OK, "{}", before.body);
    assert!(
        before.json().get("display_url").is_some(),
        "{}",
        before.body
    );
    // Demoted between the commit and the projection: no credential, nothing offered.
    let campaigns = harness.ports.campaigns.clone();
    let campaign = t.campaign;
    harness.ports.placement.on_next_commit_done(move || {
        campaigns.set_co_hosts_can_start(campaign, false);
    });
    let after = act(
        &mut people.co_host,
        &t,
        "open-table",
        &operation,
        revision(&view),
    )
    .await;
    assert_eq!(after.status, StatusCode::OK, "{}", after.body);
    let body = after.json();
    assert!(body.get("display_url").is_none(), "{body}");
    assert!(!body["can_manage"].as_bool().unwrap(), "{body}");
    assert_eq!(body["offered_action"], Value::Null);
    assert!(
        body.get("join_url").is_some(),
        "a player's phone link stays"
    );
}

#[tokio::test]
async fn a_table_stopped_after_the_commit_is_answered_stopped_without_links() {
    let harness = Harness::new().await;
    let (t, mut people) = table(&harness).await;
    t.set(PlacementScenario::ReadyQuickly);
    let view = read(&mut people.host, &t).await;
    let operation = people.host.operation().await;
    let first = act(
        &mut people.host,
        &t,
        "open-table",
        &operation,
        revision(&view),
    )
    .await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.body);
    t.advance();
    // The replay commits against a ready table, and the table ends before the reply is built,
    // while the host still manages it.
    let ports = std::sync::Arc::clone(&harness.ports);
    let session = t.session;
    harness.ports.placement.on_next_commit_done(move || {
        ports
            .placement
            .set_scenario(session, PlacementScenario::Ended);
    });
    let after = act(
        &mut people.host,
        &t,
        "open-table",
        &operation,
        revision(&view),
    )
    .await;
    assert_eq!(after.status, StatusCode::OK, "{}", after.body);
    let body = after.json();
    assert_eq!(
        body["table"],
        json!({"state": "stopped", "reason": "ended"})
    );
    for link in ["display_url", "join_url", "join_qr", "room_code"] {
        assert!(body.get(link).is_none(), "{link}: {body}");
    }
    assert!(body["can_manage"].as_bool().unwrap(), "{body}");
}

#[tokio::test]
async fn an_acknowledgement_counts_only_for_the_step_last_sent_to_that_account_and_its_label() {
    let harness = Harness::new().await;
    let (t, mut people) = table(&harness).await;
    harness
        .ports
        .placement
        .set_cohort(&["host".to_owned(), "player".to_owned()]);
    let host = actor(&people.host, "Host").await;
    let player = actor(&people.player, "Player").await;
    harness.ports.placement.label_account(host.account, "host");
    harness
        .ports
        .placement
        .label_account(player.account, "player");
    let view = read(&mut people.host, &t).await;
    let body = json!({"revision": revision(&view), "step": state(&view)});
    // The player was never sent this step: its acknowledgement credits nobody.
    let reply = people.player.post(&t.path("seen"), &body).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert!(seen_by(&harness).is_empty());
    // Once it was sent the step, it counts, and only under the player's own label.
    read(&mut people.player, &t).await;
    people.player.post(&t.path("seen"), &body).await;
    assert_eq!(seen_by(&harness), ["player"]);
    // An account with no label (the co-host, whatever its name) is never waited for.
    read(&mut people.co_host, &t).await;
    people.co_host.post(&t.path("seen"), &body).await;
    assert_eq!(seen_by(&harness), ["player"]);
}

#[tokio::test]
async fn a_full_cancellation_queue_refuses_more_and_never_discards_one() {
    let harness = Harness::new().await;
    let (t, mut people) = table(&harness).await;
    let host = actor(&people.host, "Host").await;
    for index in 0..1_024_u32 {
        let other = ids::session(&format!("{:032x}", index + 1)).unwrap();
        harness
            .ports
            .finance
            .seed_host_credit(host.account, other, quote(true));
        crate::app_api::ports::FinancePort::cancel_host_lobby(
            &harness.ports.finance,
            host.account,
            other,
        )
        .await
        .unwrap();
    }
    assert_eq!(harness.ports.finance.ended_queue_len(), 1_024);
    // The real table's cancellation is refused as busy, not accepted and then lost.
    harness
        .ports
        .finance
        .seed_host_credit(host.account, t.session, quote(true));
    let operation = people.host.operation().await;
    let refused = people
        .host
        .post(&t.path("lobby/cancel"), &json!({"operation": operation}))
        .await;
    assert_eq!(
        refused.status,
        StatusCode::SERVICE_UNAVAILABLE,
        "{}",
        refused.body
    );
    assert_eq!(harness.ports.finance.ended_queue_len(), 1_024);
    // Reading a table drains what is queued; the cancellation then goes through and holds.
    read(&mut people.host, &t).await;
    assert_eq!(harness.ports.finance.ended_queue_len(), 0);
    let operation = people.host.operation().await;
    let accepted = people
        .host
        .post(&t.path("lobby/cancel"), &json!({"operation": operation}))
        .await;
    assert_eq!(accepted.status, StatusCode::OK, "{}", accepted.body);
    let view = read(&mut people.host, &t).await;
    assert_eq!(
        view["table"],
        json!({"state": "stopped", "reason": "ended"}),
        "{view}"
    );
}

#[tokio::test]
async fn table_token_refuses_unscoped_or_unowned_host_and_scopes_verified_host() {
    use df_account_app::wire::ErrorCode;
    use df_campaign::account_grant::{AccountRole, verify};

    use crate::{
        PortalOrigin,
        app_api::{
            AppApiState,
            session::{TableTokenRequest, mint_table_token_with_secret},
        },
    };

    const SECRET: &[u8] = b"portal-table-token-test-secret-0123456789";

    let harness = Harness::new().await;
    let (t, people) = table(&harness).await;
    let state = AppApiState::new(
        harness.service.clone(),
        PortalOrigin::parse(super::fixtures::ORIGIN).unwrap(),
        std::sync::Arc::clone(&harness.ports),
    );
    let auth = |browser: &Browser<'_>| {
        let token = browser
            .cookie(crate::SESSION_COOKIE)
            .expect("signed-in cookie")
            .to_owned();
        let service = harness.service.clone();
        async move { service.authenticate(&token).await.unwrap().unwrap() }
    };
    let host = auth(&people.host).await;
    let player = auth(&people.player).await;
    let stranger = auth(&people.stranger).await;

    // 1. Unscoped Host request (no session_id) is forbidden even for a verified host.
    let unscoped = mint_table_token_with_secret(
        &state,
        &host,
        TableTokenRequest {
            role: Some(AccountRole::Host),
            session_id: None,
        },
        SECRET,
    )
    .await
    .unwrap_err();
    assert_eq!(unscoped.error.code, ErrorCode::Forbidden);

    // 2. Non-host player and stranger cannot mint Host for someone else's session.
    for caller in [&player, &stranger] {
        let refused = mint_table_token_with_secret(
            &state,
            caller,
            TableTokenRequest {
                role: Some(AccountRole::Host),
                session_id: Some(t.hex.clone()),
            },
            SECRET,
        )
        .await
        .unwrap_err();
        assert_eq!(refused.error.code, ErrorCode::Forbidden);
    }

    // 3. Default / Player request succeeds and never elevates to Host.
    let player_reply = mint_table_token_with_secret(
        &state,
        &player,
        TableTokenRequest {
            role: None,
            session_id: None,
        },
        SECRET,
    )
    .await
    .expect("player token mints");
    assert_eq!(player_reply.role, AccountRole::Player);
    assert_eq!(player_reply.table_id, None);
    let player_claims = verify(SECRET, &player_reply.token, 0).expect("verifies");
    assert_eq!(player_claims.role, AccountRole::Player);
    assert_eq!(player_claims.table_id, None);

    // 4. Verified host of the live session mints a table-scoped Host token.
    let host_reply = mint_table_token_with_secret(
        &state,
        &host,
        TableTokenRequest {
            role: Some(AccountRole::Host),
            session_id: Some(t.hex.clone()),
        },
        SECRET,
    )
    .await
    .expect("verified host mints scoped host token");
    assert_eq!(host_reply.role, AccountRole::Host);
    assert_eq!(host_reply.table_id.as_deref(), Some(t.hex.as_str()));
    let host_claims = verify(SECRET, &host_reply.token, 0).expect("verifies");
    assert_eq!(host_claims.role, AccountRole::Host);
    assert_eq!(host_claims.table_id.as_deref(), Some(t.hex.as_str()));
}

#[tokio::test]
async fn live_session_mints_unique_session_ids_and_strictly_scoped_tv_and_player_grants() {
    use df_account_app::wire::{ErrorCode, LiveSessionRequest};
    use df_campaign::account_grant::{AccountRole, is_valid_session_id, verify, verify_display};

    use crate::{
        PortalOrigin,
        app_api::{AppApiState, session::create_live_session_with_secret},
    };

    const SECRET: &[u8] = b"portal-live-session-test-secret-0123456789";

    let harness = Harness::new().await;
    let (t, people) = table(&harness).await;
    let state = AppApiState::new(
        harness.service.clone(),
        PortalOrigin::parse(super::fixtures::ORIGIN).unwrap(),
        std::sync::Arc::clone(&harness.ports),
    );
    let auth = |browser: &Browser<'_>| {
        let token = browser
            .cookie(crate::SESSION_COOKIE)
            .expect("signed-in cookie")
            .to_owned();
        let service = harness.service.clone();
        async move { service.authenticate(&token).await.unwrap().unwrap() }
    };
    let host = auth(&people.host).await;
    let stranger = auth(&people.stranger).await;

    // 1. Verified account starts two ad-hoc sessions and gets two distinct cryptographic IDs.
    let first = create_live_session_with_secret(
        &state,
        &host,
        LiveSessionRequest {
            session_id: None,
            adventure_id: Some("charter-beneath-the-hill".to_owned()),
        },
        SECRET,
    )
    .await
    .expect("first session mints");
    let second = create_live_session_with_secret(
        &state,
        &host,
        LiveSessionRequest {
            session_id: None,
            adventure_id: None,
        },
        SECRET,
    )
    .await
    .expect("second session mints");
    assert!(is_valid_session_id(&first.session_id));
    assert!(is_valid_session_id(&second.session_id));
    assert_ne!(first.session_id, second.session_id);

    // 2. TV and player URLs carry valid session-bound grants and never cross-verify.
    let tv_prefix = format!("/s/{}/tv#display_token=", first.session_id);
    let play_prefix = format!("/s/{}/play#account_token=", first.session_id);
    let display_token = first
        .tv_url
        .strip_prefix(&tv_prefix)
        .expect("session-scoped TV URL");
    let account_token = first
        .play_url
        .strip_prefix(&play_prefix)
        .expect("session-scoped player URL");
    assert_eq!(
        first.join_url,
        format!("{}/s/{}/play", super::fixtures::ORIGIN, first.session_id)
    );
    let display_claims =
        verify_display(SECRET, display_token, &first.session_id, 0).expect("display token valid");
    assert!(
        verify_display(SECRET, display_token, &second.session_id, 0).is_err(),
        "display token from session A must fail on session B"
    );
    let acct_claims = verify(SECRET, account_token, 0).expect("account token valid");
    assert_eq!(acct_claims.role, AccountRole::Host);
    assert_eq!(
        acct_claims.table_id.as_deref(),
        Some(first.session_id.as_str())
    );
    assert_eq!(
        acct_claims.account_balance_micro_usd,
        Some(10_000_000),
        "verified host with $10 trial carries real available balance"
    );
    assert_eq!(
        display_claims.host_account_id.as_deref(),
        Some(acct_claims.account_id.as_str()),
        "display token carries host account id for automatic pool opening"
    );
    assert_eq!(
        display_claims.host_account_balance_micro_usd,
        Some(10_000_000),
        "display token carries host verified available balance"
    );

    // 3. Stranger cannot start a live session for a campaign session they do not manage.
    let refused = create_live_session_with_secret(
        &state,
        &stranger,
        LiveSessionRequest {
            session_id: Some(t.hex.clone()),
            adventure_id: None,
        },
        SECRET,
    )
    .await
    .unwrap_err();
    assert_eq!(refused.error.code, ErrorCode::Forbidden);

    // 4. Verified host can open a live session bound to their campaign session ID.
    let managed = create_live_session_with_secret(
        &state,
        &host,
        LiveSessionRequest {
            session_id: Some(t.hex.clone()),
            adventure_id: None,
        },
        SECRET,
    )
    .await
    .expect("host opens live session for campaign session");
    assert_eq!(managed.session_id, t.hex);

    // 5. Malformed adventure_id is rejected as Invalid.
    let invalid_adv = create_live_session_with_secret(
        &state,
        &host,
        LiveSessionRequest {
            session_id: None,
            adventure_id: Some("../evil/path".to_owned()),
        },
        SECRET,
    )
    .await
    .unwrap_err();
    assert_eq!(invalid_adv.error.code, ErrorCode::Invalid);
}

#[tokio::test]
async fn minted_account_grants_embed_real_balance_clamped_to_fincen_pilot_cap() {
    use df_account_app::wire::LiveSessionRequest;
    use df_campaign::account_grant::{AccountRole, verify};

    use crate::{
        PortalOrigin,
        app_api::{
            AppApiState,
            session::{
                TableTokenRequest, create_live_session_with_secret, mint_table_token_with_secret,
            },
        },
    };

    const SECRET: &[u8] = b"portal-balance-grant-test-secret-0123456789";

    let harness = Harness::new().await;
    let (_t, people) = table(&harness).await;
    let state = AppApiState::new(
        harness.service.clone(),
        PortalOrigin::parse(super::fixtures::ORIGIN).unwrap(),
        std::sync::Arc::clone(&harness.ports),
    );
    let token_cookie = people
        .host
        .cookie(crate::SESSION_COOKIE)
        .expect("signed-in cookie")
        .to_owned();
    let host = harness
        .service
        .authenticate(&token_cookie)
        .await
        .unwrap()
        .unwrap();

    // 1. Freshly verified account starts with $10.00 (10_000_000 micro-USD) free-play credit.
    let table_reply = mint_table_token_with_secret(
        &state,
        &host,
        TableTokenRequest {
            role: Some(AccountRole::Player),
            session_id: None,
        },
        SECRET,
    )
    .await
    .expect("mints player token");
    let claims = verify(SECRET, &table_reply.token, 0).expect("verifies");
    assert_eq!(claims.account_balance_micro_usd, Some(10_000_000));

    // 2. Purchasing $25.00 adds to free-play credit -> $35.00 (35_000_000 micro-USD).
    harness
        .ports
        .finance
        .credit_purchase(host.account.id, 2_500, "chk-alpha-25");
    let live =
        create_live_session_with_secret(&state, &host, LiveSessionRequest::default(), SECRET)
            .await
            .expect("mints live session");
    let prefix = format!("/s/{}/play#account_token=", live.session_id);
    let acct_token = live.play_url.strip_prefix(&prefix).expect("play token");
    let live_claims = verify(SECRET, acct_token, 0).expect("verifies");
    assert_eq!(live_claims.account_balance_micro_usd, Some(35_000_000));

    // 3. Any balance above the $500 FinCEN pilot ceiling is strictly clamped to 500_000_000.
    harness
        .ports
        .finance
        .credit_purchase(host.account.id, 100_000, "chk-alpha-1000");
    let capped_reply = mint_table_token_with_secret(
        &state,
        &host,
        TableTokenRequest {
            role: Some(AccountRole::Player),
            session_id: None,
        },
        SECRET,
    )
    .await
    .expect("mints capped token");
    let capped_claims = verify(SECRET, &capped_reply.token, 0).expect("verifies");
    assert_eq!(
        capped_claims.account_balance_micro_usd,
        Some(df_commerce::margin::DEFAULT_PILOT_BALANCE_CAP_MICRO_USD)
    );
    assert!(
        capped_claims.account_balance_micro_usd.unwrap()
            < 2_000 * df_commerce::margin::MICRO_USD_PER_DOLLAR
    );
}
