use axum::http::StatusCode;
use serde_json::{Value, json};

use df_account_app::wire::{CheckoutStatus, Quantity, StatementCategory};
use df_types::CheckoutId;

use super::fixtures::{Browser, Harness, PASSWORD, Reply};
use crate::app_api::ports::Actor;

const FORBIDDEN_WORDS: [&str; 4] = ["table_fee", "multiplier", "markup", "provider"];

async fn actor(browser: &Browser<'_>, name: &str) -> Actor {
    Actor {
        account: browser.account_id().await,
        display_name: name.to_owned(),
        is_verified: true,
    }
}

async fn balance(browser: &mut Browser<'_>) -> Value {
    browser.get("/app/api/overview").await.json()["balance"].clone()
}

async fn checkout(browser: &mut Browser<'_>, cents: u32) -> (String, String) {
    let operation = browser.operation().await;
    let reply = browser
        .post(
            "/app/api/credit/checkouts",
            &json!({"amount_cents": cents, "operation": operation}),
        )
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    (
        reply.json()["checkout_id"].as_str().unwrap().to_owned(),
        operation,
    )
}

fn checkout_id(text: &str) -> CheckoutId {
    CheckoutId::from_hex(text).unwrap()
}

#[tokio::test]
async fn the_ten_dollar_trial_is_granted_exactly_once_after_verification() {
    let harness = Harness::new().await;
    let mut browser = harness.browser();
    browser.sign_up_verified("robin@example.test").await;
    for _ in 0..3 {
        let overview = browser.get("/app/api/overview").await.json();
        assert_eq!(
            overview["balance"]["promotional_available_micro_dollars"],
            json!(10_000_000)
        );
        assert_eq!(overview["trial"]["state"], json!("active"));
    }
    let statements = browser.get("/app/api/statements").await.json();
    let trial_lines = statements["lines"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|line| line["category"] == json!("trial_credit"))
        .count();
    assert_eq!(trial_lines, 1);
}

#[tokio::test]
async fn an_unverified_account_awaits_its_trial_and_cannot_buy_credit() {
    let harness = Harness::new().await;
    let mut browser = harness.browser();
    browser.session().await;
    let operation = browser.operation().await;
    browser
        .post(
            "/app/api/sign-up",
            &json!({"email": "robin@example.test", "password": PASSWORD, "is_adult": true,
                "is_us_resident": true, "accepts_terms": true,
                "terms_version": df_account_app::wire::CURRENT_TERMS_VERSION,
                "operation": operation}),
        )
        .await;
    browser.sign_in("robin@example.test", PASSWORD).await;
    let overview = browser.get("/app/api/overview").await.json();
    assert_eq!(overview["trial"]["state"], json!("awaiting_verification"));
    assert_eq!(
        overview["balance"]["promotional_available_micro_dollars"],
        json!(0)
    );
    let operation = browser.operation().await;
    let reply = browser
        .post(
            "/app/api/credit/checkouts",
            &json!({"amount_cents": 1000, "operation": operation}),
        )
        .await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert_eq!(reply.code(), "not_verified");
}

#[tokio::test]
async fn the_checkout_return_never_credits_only_the_processor_webhook_does() {
    let harness = Harness::new().await;
    let mut browser = harness.browser();
    browser.sign_up_verified("robin@example.test").await;
    let (id, _) = checkout(&mut browser, 2_000).await;
    for _ in 0..2 {
        let status = browser
            .get(&format!("/app/api/credit/checkouts/{id}"))
            .await
            .json();
        assert_eq!(status["status"], json!("pending"));
        assert_eq!(
            balance(&mut browser).await["purchased_available_micro_dollars"],
            json!(0)
        );
    }
    assert!(
        harness
            .ports
            .checkout
            .deliver_webhook(checkout_id(&id), CheckoutStatus::Paid)
    );
    let status = browser
        .get(&format!("/app/api/credit/checkouts/{id}"))
        .await
        .json();
    assert_eq!(status["status"], json!("paid"));
    assert_eq!(
        balance(&mut browser).await["purchased_available_micro_dollars"],
        json!(20_000_000)
    );
    harness
        .ports
        .checkout
        .deliver_webhook(checkout_id(&id), CheckoutStatus::Paid);
    assert_eq!(
        balance(&mut browser).await["purchased_available_micro_dollars"],
        json!(20_000_000)
    );
}

#[tokio::test]
async fn a_cancelled_or_failed_checkout_credits_nothing() {
    let harness = Harness::new().await;
    let mut browser = harness.browser();
    browser.sign_up_verified("robin@example.test").await;
    let (id, _) = checkout(&mut browser, 1_000).await;
    harness
        .ports
        .checkout
        .deliver_webhook(checkout_id(&id), CheckoutStatus::Cancelled);
    let status = browser
        .get(&format!("/app/api/credit/checkouts/{id}"))
        .await
        .json();
    assert_eq!(status["status"], json!("cancelled"));
    assert_eq!(
        balance(&mut browser).await["purchased_available_micro_dollars"],
        json!(0)
    );
}

#[tokio::test]
async fn another_accounts_checkout_is_not_found_exactly_like_a_missing_one() {
    let harness = Harness::new().await;
    let mut robin = harness.browser();
    robin.sign_up_verified("robin@example.test").await;
    let (id, _) = checkout(&mut robin, 1_000).await;
    let mut sam = harness.browser();
    sam.sign_up_verified("sam@example.test").await;
    let foreign = sam.get(&format!("/app/api/credit/checkouts/{id}")).await;
    let missing = sam
        .get(&format!("/app/api/credit/checkouts/{}", "ab".repeat(16)))
        .await;
    let malformed = sam.get("/app/api/credit/checkouts/not-an-id").await;
    for reply in [&foreign, &missing, &malformed] {
        assert_eq!(reply.status, StatusCode::NOT_FOUND);
        assert_eq!(reply.body, foreign.body);
    }
}

#[tokio::test]
async fn a_repeated_operation_id_returns_the_first_checkout_instead_of_a_second() {
    let harness = Harness::new().await;
    let mut browser = harness.browser();
    browser.sign_up_verified("robin@example.test").await;
    let (first, operation) = checkout(&mut browser, 1_000).await;
    let again = browser
        .post(
            "/app/api/credit/checkouts",
            &json!({"amount_cents": 1_000, "operation": operation}),
        )
        .await;
    assert_eq!(again.json()["checkout_id"], json!(first));
    let other = checkout(&mut browser, 1_000).await.0;
    assert_ne!(other, first);
}

#[tokio::test]
async fn a_checkout_outside_the_offered_range_is_refused_and_creates_nothing() {
    let harness = Harness::new().await;
    let mut browser = harness.browser();
    browser.sign_up_verified("robin@example.test").await;
    for cents in [0, 100, 50_001] {
        let operation = browser.operation().await;
        let reply = browser
            .post(
                "/app/api/credit/checkouts",
                &json!({"amount_cents": cents, "operation": operation}),
            )
            .await;
        assert_eq!(
            reply.json()["refusal"],
            json!("amount_out_of_range"),
            "{cents}"
        );
    }
}

/// Robin hosts a campaign with an open lobby and holds purchased credit.
async fn funded_host(harness: &Harness) -> (Browser<'_>, String, String) {
    let mut robin = harness.browser();
    robin.sign_up_verified("robin@example.test").await;
    let who = actor(&robin, "Robin").await;
    let campaign = harness
        .ports
        .campaigns
        .seed_campaign(&who, "The Lantern Road");
    let session = harness.ports.campaigns.seed_lobby(campaign).unwrap();
    robin.get("/app/api/overview").await;
    harness
        .ports
        .finance
        .credit_purchase(who.account, 2_000, "seed-checkout");
    (
        robin,
        crate::app_api::ids::hex(campaign.as_bytes()),
        crate::app_api::ids::hex(session.as_bytes()),
    )
}

#[tokio::test]
async fn allocating_moves_credit_to_the_table_once_and_never_below_zero() {
    let harness = Harness::new().await;
    let (mut robin, _, session) = funded_host(&harness).await;
    let operation = robin.operation().await;
    let body = json!({
        "session_id": session,
        "amount_cents": 1_500,
        "consents_to_host_spending": true,
        "operation": operation,
    });
    let first = robin.post("/app/api/funding/allocate", &body).await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.body);
    let again = robin.post("/app/api/funding/allocate", &body).await;
    assert_eq!(again.json(), first.json());
    let overview = balance(&mut robin).await;
    assert_eq!(overview["allocated_micro_dollars"], json!(15_000_000));
    assert_eq!(
        overview["purchased_available_micro_dollars"],
        json!(15_000_000)
    );
    let pot = &first.json()["campaigns"][0]["session"];
    assert_eq!(pot["pot_available_micro_dollars"], json!(15_000_000));
    assert_eq!(pot["own_allocation_micro_dollars"], json!(15_000_000));
    let operation = robin.operation().await;
    let too_much = robin
        .post(
            "/app/api/funding/allocate",
            &json!({
                "session_id": session,
                "amount_cents": 1_000_000,
                "consents_to_host_spending": true,
                "operation": operation,
            }),
        )
        .await;
    assert_eq!(too_much.json()["refusal"], json!("amount_out_of_range"));
    assert_eq!(balance(&mut robin).await, overview);
}

#[tokio::test]
async fn allocating_needs_consent_and_a_table_the_caller_belongs_to() {
    let harness = Harness::new().await;
    let (mut robin, _, session) = funded_host(&harness).await;
    let operation = robin.operation().await;
    let without_consent = robin
        .post(
            "/app/api/funding/allocate",
            &json!({"session_id": session, "amount_cents": 500, "consents_to_host_spending": false,
                "operation": operation}),
        )
        .await;
    assert_eq!(without_consent.json()["refusal"], json!("consent_required"));
    let mut sam = harness.browser();
    sam.sign_up_verified("sam@example.test").await;
    let operation = sam.operation().await;
    let foreign = sam
        .post(
            "/app/api/funding/allocate",
            &json!({"session_id": session, "amount_cents": 500, "consents_to_host_spending": true,
                "operation": operation}),
        )
        .await;
    assert_eq!(foreign.code(), "not_found");
}

#[tokio::test]
async fn only_the_host_chooses_the_pace_and_a_custom_ceiling_stays_in_range() {
    let harness = Harness::new().await;
    let (mut robin, campaign, _) = funded_host(&harness).await;
    let operation = robin.operation().await;
    let set = robin
        .post(
            "/app/api/funding/pace",
            &json!({"campaign_id": campaign, "preset": "cinematic",
                "custom_ceiling_cents_per_hour": null, "operation": operation}),
        )
        .await;
    assert_eq!(set.json()["campaigns"][0]["preset"], json!("cinematic"));
    assert_eq!(
        set.json()["campaigns"][0]["ceiling_cents_per_hour"],
        json!(2_000)
    );
    for ceiling in [Value::Null, json!(5), json!(99_999)] {
        let operation = robin.operation().await;
        let bad = robin
            .post(
                "/app/api/funding/pace",
                &json!({"campaign_id": campaign, "preset": "custom",
                    "custom_ceiling_cents_per_hour": ceiling, "operation": operation}),
            )
            .await;
        assert_eq!(
            bad.json()["refusal"],
            json!("ceiling_out_of_range"),
            "{ceiling}"
        );
    }
    let mut sam = harness.browser();
    sam.sign_up_verified("sam@example.test").await;
    let operation = sam.operation().await;
    let foreign = sam
        .post(
            "/app/api/funding/pace",
            &json!({"campaign_id": campaign, "preset": "story",
                "custom_ceiling_cents_per_hour": null, "operation": operation}),
        )
        .await;
    assert_eq!(foreign.code(), "not_found");
}

#[tokio::test]
async fn statements_page_with_a_cursor_newest_first() {
    let harness = Harness::new().await;
    let mut robin = harness.browser();
    robin.sign_up_verified("robin@example.test").await;
    let who = actor(&robin, "Robin").await;
    robin.get("/app/api/overview").await;
    for index in 0..24_u64 {
        harness.ports.finance.seed_charge(
            who.account,
            StatementCategory::TableTime,
            "The Lantern Road",
            Quantity::Seconds {
                seconds: 60 + index,
            },
            10_000,
        );
    }
    let first = robin.get("/app/api/statements").await.json();
    assert_eq!(first["lines"].as_array().unwrap().len(), 20);
    let cursor = first["next_cursor"].as_str().unwrap().to_owned();
    let second = robin
        .get(&format!("/app/api/statements?cursor={cursor}"))
        .await
        .json();
    assert_eq!(second["lines"].as_array().unwrap().len(), 5);
    assert_eq!(second["next_cursor"], Value::Null);
    assert_eq!(first["lines"][0]["category"], json!("table_time"));
    let bad = robin.get("/app/api/statements?cursor=nope").await;
    assert_eq!(bad.code(), "not_found");
}

#[tokio::test]
async fn settings_list_the_signed_in_devices_and_revoking_others_signs_them_out() {
    let harness = Harness::new().await;
    let mut laptop = harness.browser();
    laptop.sign_up_verified("robin@example.test").await;
    let mut phone = harness.browser();
    phone.sign_in("robin@example.test", PASSWORD).await;
    let settings = laptop.get("/app/api/settings").await.json();
    assert_eq!(settings["email"], json!("robin@example.test"));
    let sessions = settings["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 2);
    assert_eq!(
        sessions
            .iter()
            .filter(|session| session["is_current"] == json!(true))
            .count(),
        1
    );
    let revoked = laptop
        .post("/app/api/settings/sessions/revoke-others", &json!({}))
        .await;
    assert_eq!(revoked.json(), json!({"revoked": 1}));
    assert_eq!(phone.get("/app/api/overview").await.code(), "signed_out");
    assert_eq!(laptop.get("/app/api/overview").await.status, StatusCode::OK);
}

#[tokio::test]
async fn saving_a_profile_shows_the_name_and_refuses_a_too_long_or_control_name() {
    let harness = Harness::new().await;
    let mut browser = harness.browser();
    browser.sign_up_verified("robin@example.test").await;
    let operation = browser.operation().await;
    let saved = browser
        .post(
            "/app/api/settings/profile",
            &json!({"display_name": "Robin", "operation": operation}),
        )
        .await;
    assert_eq!(saved.json(), json!({"accepted": true}));
    assert_eq!(
        browser.session().await["account"]["display_name"],
        json!("Robin")
    );
    for (name, refusal) in [
        ("x".repeat(61), "display_name_too_long"),
        ("bad\u{7}name".to_owned(), "display_name_control_character"),
    ] {
        let operation = browser.operation().await;
        let reply = browser
            .post(
                "/app/api/settings/profile",
                &json!({"display_name": name, "operation": operation}),
            )
            .await;
        assert_eq!(reply.json()["refusal"], json!(refusal));
    }
}

#[tokio::test]
async fn closing_an_account_needs_the_password_and_no_blockers() {
    let harness = Harness::new().await;
    let (mut robin, _, _) = funded_host(&harness).await;
    let blockers = robin.get("/app/api/settings").await.json()["closure_blockers"].clone();
    assert!(
        blockers
            .as_array()
            .unwrap()
            .iter()
            .any(|blocker| blocker["kind"] == json!("hosts_active_campaign"))
    );
    assert!(
        blockers
            .as_array()
            .unwrap()
            .iter()
            .any(|blocker| blocker["kind"] == json!("purchased_balance"))
    );
    let operation = robin.operation().await;
    let blocked = robin
        .post(
            "/app/api/settings/close",
            &json!({"password": PASSWORD, "operation": operation}),
        )
        .await;
    assert_eq!(blocked.code(), "invalid");
    assert_eq!(robin.get("/app/api/overview").await.status, StatusCode::OK);

    let mut sam = harness.browser();
    sam.sign_up_verified("sam@example.test").await;
    let operation = sam.operation().await;
    let wrong = sam
        .post(
            "/app/api/settings/close",
            &json!({"password": "not the password", "operation": operation}),
        )
        .await;
    assert_eq!(wrong.json()["refusal"], json!("wrong_password"));
    let closed = sam
        .post(
            "/app/api/settings/close",
            &json!({"password": PASSWORD, "operation": operation}),
        )
        .await;
    assert_eq!(closed.status, StatusCode::OK, "{}", closed.body);
    assert!(closed.json()["delete_after_ms"].as_u64().unwrap() > 0);
    assert_eq!(sam.get("/app/api/overview").await.code(), "signed_out");
}

#[tokio::test]
async fn no_customer_reply_names_a_table_fee_a_multiplier_a_markup_or_a_provider() {
    let harness = Harness::new().await;
    let (mut robin, campaign, session) = funded_host(&harness).await;
    let who = actor(&robin, "Robin").await;
    harness.ports.finance.seed_charge(
        who.account,
        StatementCategory::Narration,
        "The Lantern Road",
        Quantity::Seconds { seconds: 90 },
        250_000,
    );
    harness.ports.finance.seed_charge(
        who.account,
        StatementCategory::SceneImage,
        "The Lantern Road",
        Quantity::Images { count: 2 },
        120_000,
    );
    let (checkout_id, _) = checkout(&mut robin, 1_000).await;
    let operation = robin.operation().await;
    let allocation = json!({"session_id": session, "amount_cents": 500,
        "consents_to_host_spending": true, "operation": operation});
    let mut bodies = vec![
        robin
            .post("/app/api/funding/allocate", &allocation)
            .await
            .body,
        robin.session().await.to_string(),
    ];
    let reads = [
        "overview",
        "credit/offers",
        "funding",
        "statements",
        "settings",
        "campaigns",
        "join/pending",
    ];
    for read in reads {
        bodies.push(robin.get(&format!("/app/api/{read}")).await.body);
    }
    for path in [
        format!("credit/checkouts/{checkout_id}"),
        format!("campaigns/{campaign}"),
        format!("sessions/{session}/lobby"),
    ] {
        bodies.push(robin.get(&format!("/app/api/{path}")).await.body);
    }
    let mut operations = Vec::new();
    for _ in 0..5 {
        operations.push(robin.operation().await);
    }
    let writes = [
        (
            "funding/pace".to_owned(),
            json!({"campaign_id": campaign, "preset": "cinematic",
                "custom_ceiling_cents_per_hour": null, "operation": operations[0]}),
        ),
        (
            "credit/checkouts".to_owned(),
            json!({"amount_cents": 2_000, "operation": operations[1]}),
        ),
        (
            format!("campaigns/{campaign}/invitations"),
            json!({"kind": "contributor", "operation": operations[2]}),
        ),
        (
            "settings/profile".to_owned(),
            json!({"display_name": "Robin", "operation": operations[4]}),
        ),
        ("settings/sessions/revoke-others".to_owned(), json!({})),
    ];
    for (path, body) in writes {
        let reply = robin.post(&format!("/app/api/{path}"), &body).await;
        assert_eq!(reply.status, StatusCode::OK, "{path}: {}", reply.body);
        bodies.push(reply.body);
    }
    // The old Start route is disabled: it answers a refusal that names nothing private.
    let disabled = robin
        .post(
            &format!("/app/api/sessions/{session}/lobby/start"),
            &json!({"operation": operations[3]}),
        )
        .await;
    assert_eq!(disabled.status, StatusCode::CONFLICT, "{}", disabled.body);
    bodies.push(disabled.body);
    assert!(bodies.iter().all(|body| body.len() > 2));
    for body in bodies {
        let text = body.to_ascii_lowercase();
        for word in FORBIDDEN_WORDS {
            assert!(!text.contains(word), "{word} in {body}");
        }
    }
}

#[tokio::test]
async fn statements_filter_totals_and_monthly_summary_cover_the_filtered_range() {
    let harness = Harness::new().await;
    let mut browser = harness.browser();
    browser.sign_up_verified("robin@example.test").await;
    let account = browser.account_id().await;
    harness.ports.finance.seed_credit_at(
        account,
        1_700_000_000_000,
        StatementCategory::Purchase,
        20_000_000,
    );
    harness.ports.finance.seed_charge_at(
        account,
        1_700_100_000_000,
        StatementCategory::TableTime,
        "The Lantern Road",
        Quantity::Seconds { seconds: 3600 },
        3_000_000,
    );
    let topups = browser
        .get("/app/api/statements?filter=top_ups")
        .await
        .json();
    assert!(
        topups["lines"]
            .as_array()
            .unwrap()
            .iter()
            .all(|line| line["direction"] == json!("credit"))
    );
    assert_eq!(
        topups["totals"]["topped_up_micro_dollars"],
        json!(20_000_000)
    );
    let spend = browser.get("/app/api/statements?filter=spend").await.json();
    assert_eq!(spend["totals"]["spent_micro_dollars"], json!(3_000_000));
    assert_eq!(
        spend["per_campaign"][0]["campaign_name"],
        json!("The Lantern Road")
    );
    assert!(!spend["monthly"].as_array().unwrap().is_empty());
    let ranged = browser
        .get("/app/api/statements?ranges=1700000000000-1700050000000")
        .await
        .json();
    assert_eq!(
        ranged["totals"]["topped_up_micro_dollars"],
        json!(20_000_000)
    );
    assert_eq!(ranged["totals"]["spent_micro_dollars"], json!(0));
    // The union of two stretches (a repeated midnight): totals cover exactly both, and nothing
    // between them.
    let union = browser
        .get("/app/api/statements?ranges=1700000000000-1700000000001,1700100000000-1700100000001")
        .await
        .json();
    assert_eq!(
        union["totals"]["topped_up_micro_dollars"],
        json!(20_000_000)
    );
    assert_eq!(union["totals"]["spent_micro_dollars"], json!(3_000_000));
    let gap = browser
        .get("/app/api/statements?ranges=1700000000002-1700099999999")
        .await
        .json();
    assert_eq!(gap["lines"].as_array().unwrap().len(), 0);
    for bad in [
        "5-4",
        "x-1",
        "1",
        "1-2,3-4,5-6,7-8,9-10,11-12,13-14,15-16,17-18",
    ] {
        let refused = browser
            .get(&format!("/app/api/statements?ranges={bad}"))
            .await;
        assert_eq!(refused.code(), "invalid", "{bad}");
    }
    let bad = browser.get("/app/api/statements?filter=nope").await;
    assert_eq!(bad.code(), "invalid");
    for word in FORBIDDEN_WORDS {
        assert!(!topups.to_string().to_ascii_lowercase().contains(word));
    }
}

#[tokio::test]
async fn play_sessions_assets_and_stats_come_from_the_ports_and_are_paged() {
    let harness = Harness::new().await;
    let mut browser = harness.browser();
    browser.sign_up_verified("robin@example.test").await;
    let account = browser.account_id().await;
    harness.ports.campaigns.seed_play_session(
        account,
        df_account_app::wire::PlaySessionRow {
            session_id: "s1".to_owned(),
            campaign_id: "c1".to_owned(),
            campaign_name: "The Lantern Road".to_owned(),
            started_at_ms: 1_700_000_000_000,
            ended_at_ms: Some(1_700_007_200_000),
            duration_seconds: 7200,
            players: 4,
            spent_micro_dollars: 2_000_000,
        },
    );
    harness.ports.assets.seed_asset(
        account,
        df_account_app::wire::AssetRow {
            asset_id: "asset-1".to_owned(),
            kind: df_account_app::wire::AssetKind::Portrait,
            campaign_id: Some("c1".to_owned()),
            campaign_name: Some("The Lantern Road".to_owned()),
            created_at_ms: 1_700_000_000_000,
            size_bytes: 1234,
            thumbnail_url: Some("/app/media/thumb/asset-1".to_owned()),
            media_url: None,
            hold_state: df_account_app::wire::AssetHoldState::Ready,
        },
    );
    let sessions = browser.get("/app/api/play-sessions").await.json();
    assert_eq!(
        sessions["sessions"][0]["campaign_name"],
        json!("The Lantern Road")
    );
    assert_eq!(sessions["sessions"][0]["duration_seconds"], json!(7200));
    let assets = browser.get("/app/api/assets?kind=portrait").await.json();
    assert_eq!(assets["total"], json!(1));
    assert_eq!(assets["assets"][0]["kind"], json!("portrait"));
    let none = browser.get("/app/api/assets?kind=video").await.json();
    assert_eq!(none["total"], json!(0));
    let stats = browser.get("/app/api/account-stats").await.json();
    assert_eq!(stats["play_sessions"], json!(1));
    assert_eq!(stats["played_seconds_total"], json!(7200));
    assert_eq!(stats["assets_generated"], json!(1));
    // Another account sees none of it.
    let mut other = harness.browser();
    other.sign_up_verified("ana@example.test").await;
    assert_eq!(
        other.get("/app/api/play-sessions").await.json()["sessions"],
        json!([])
    );
    assert_eq!(other.get("/app/api/assets").await.json()["total"], json!(0));
    let mut visitor = harness.browser();
    assert_eq!(
        visitor.get("/app/api/play-sessions").await.code(),
        "signed_out"
    );
    assert_eq!(visitor.get("/app/api/assets").await.code(), "signed_out");
    assert_eq!(
        visitor.get("/app/api/account-stats").await.code(),
        "signed_out"
    );
}

#[tokio::test]
async fn settings_shows_account_details_and_the_management_forms_work() {
    let harness = Harness::new().await;
    let mut browser = harness.browser();
    browser.sign_up_verified("robin@example.test").await;
    let settings = browser.get("/app/api/settings").await.json();
    assert_eq!(settings["email"], json!("robin@example.test"));
    assert_eq!(settings["is_verified"], json!(true));
    assert!(settings["created_at_ms"].as_u64().unwrap() > 0);
    assert_eq!(settings["sign_in_methods"], json!(["password"]));
    assert_eq!(
        settings["email_preferences"]["transactional_always_on"],
        json!(true)
    );
    // Change password needs the current password and signs out other devices.
    let wrong = browser
        .post(
            "/app/api/settings/password",
            &json!({
                "current_password": "not the password",
                "password": "a brand new passphrase",
                "confirmation": "a brand new passphrase",
            }),
        )
        .await;
    assert_eq!(wrong.json()["refusal"], json!("wrong_password"));
    let changed = browser
        .post(
            "/app/api/settings/password",
            &json!({
                "current_password": PASSWORD,
                "password": "a brand new passphrase",
                "confirmation": "a brand new passphrase",
            }),
        )
        .await;
    assert_eq!(changed.status, StatusCode::OK, "{}", changed.body);
    browser.csrf = changed.json()["csrf"].as_str().unwrap().to_owned();
    // Email change only sends a confirmation; the address does not change yet.
    let operation = browser.operation().await;
    let sent = browser
        .post(
            "/app/api/settings/email",
            &json!({
                "new_email": "new@example.test",
                "password": "a brand new passphrase",
                "operation": operation,
            }),
        )
        .await;
    assert_eq!(sent.json(), json!({"accepted": true}));
    let after = browser.get("/app/api/settings").await.json();
    assert_eq!(after["email"], json!("robin@example.test"));
    // Preferences and export.
    let operation = browser.operation().await;
    let saved = browser
        .post(
            "/app/api/settings/preferences",
            &json!({"product_news": true, "session_reminders": false, "operation": operation}),
        )
        .await;
    assert_eq!(saved.json(), json!({"accepted": true}));
    let after = browser.get("/app/api/settings").await.json();
    assert_eq!(after["email_preferences"]["product_news"], json!(true));
    // The whole export journey, as the browser takes it: nothing to download before asking; asking
    // records the job and generates nothing; the next settings read says it is ready; the copy is
    // fetched with the password checked again, and fetching does not spend the allowance twice.
    let operation = browser.operation().await;
    let early = browser
        .post(
            "/app/api/settings/export/download",
            &json!({"password": "a brand new passphrase", "operation": operation}),
        )
        .await;
    assert!(early.json().get("document").is_none(), "{}", early.json());
    assert_eq!(
        browser.get("/app/api/settings").await.json()["export_status"],
        json!("not_requested")
    );

    let operation = browser.operation().await;
    let request_operation = operation.clone();
    let export = browser
        .post(
            "/app/api/settings/export",
            &json!({"password": "a brand new passphrase", "operation": operation}),
        )
        .await;
    assert_eq!(export.json()["status"], json!("requested"));
    assert_eq!(
        browser.get("/app/api/settings").await.json()["export_status"],
        json!("ready")
    );

    // Asking again with the same operation (a repeat after a lost answer) says where the job stands
    // and spends nothing.
    let replay = browser
        .post(
            "/app/api/settings/export",
            &json!({"password": "a brand new passphrase", "operation": request_operation}),
        )
        .await;
    assert_eq!(replay.json()["status"], json!("ready"));

    // Downloads are bounded: the quota is three data actions a day. The request spent one; a
    // refused password spends none (it counts against the password-attempt limit instead); so two
    // good downloads fit and the third is refused.
    let operation = browser.operation().await;
    let wrong = browser
        .post(
            "/app/api/settings/export/download",
            &json!({"password": "not the password", "operation": operation}),
        )
        .await;
    assert!(wrong.json().get("document").is_none(), "{}", wrong.json());
    let operation = browser.operation().await;
    let download = browser
        .post(
            "/app/api/settings/export/download",
            &json!({"password": "a brand new passphrase", "operation": operation}),
        )
        .await;
    let body = download.json();
    assert_eq!(body["filename"], json!("dungeonflux-account-data.json"));
    assert!(
        body["document"]
            .as_str()
            .is_some_and(|text| text.contains("robin@example.test")),
        "{body}"
    );
    let operation = browser.operation().await;
    let second = browser
        .post(
            "/app/api/settings/export/download",
            &json!({"password": "a brand new passphrase", "operation": operation}),
        )
        .await;
    assert!(second.json().get("document").is_some(), "{}", second.json());
    let operation = browser.operation().await;
    let third = browser
        .post(
            "/app/api/settings/export/download",
            &json!({"password": "a brand new passphrase", "operation": operation}),
        )
        .await;
    assert!(third.json().get("document").is_none(), "{}", third.json());
}

#[tokio::test]
async fn signing_out_one_device_and_everywhere_revokes_those_sessions() {
    let harness = Harness::new().await;
    let mut first = harness.browser();
    first.sign_up_verified("robin@example.test").await;
    let mut second = harness.browser();
    second.sign_in("robin@example.test", PASSWORD).await;
    let settings = first.get("/app/api/settings").await.json();
    let sessions = settings["sessions"].as_array().unwrap();
    assert!(sessions.len() >= 2, "{settings}");
    let other_id = sessions
        .iter()
        .find(|session| session["is_current"] == json!(false))
        .unwrap()["session_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let revoked = first
        .post(
            "/app/api/settings/sessions/revoke",
            &json!({"session_id": other_id}),
        )
        .await;
    assert_eq!(revoked.json(), json!({"revoked": 1}));
    assert_eq!(second.get("/app/api/overview").await.code(), "signed_out");
    assert_eq!(first.get("/app/api/overview").await.status, StatusCode::OK);
    let all = first
        .post("/app/api/settings/sessions/revoke-all", &json!({}))
        .await;
    assert!(all.json()["revoked"].as_u64().unwrap() >= 1);
    assert_eq!(first.get("/app/api/overview").await.code(), "signed_out");
}

#[tokio::test]
async fn a_test_mode_purchase_and_the_trial_grant_both_show_in_the_dashboard_balance() {
    let harness = Harness::new().await;
    let mut browser = harness.browser();
    browser.sign_up_verified("robin@example.test").await;
    let (id, _) = checkout(&mut browser, 2_000).await;
    harness
        .ports
        .checkout
        .deliver_webhook(checkout_id(&id), CheckoutStatus::Paid);
    let balance = balance(&mut browser).await;
    assert_eq!(
        balance["promotional_available_micro_dollars"],
        json!(10_000_000)
    );
    assert_eq!(
        balance["purchased_available_micro_dollars"],
        json!(20_000_000)
    );
}

const EXPORT_URL: &str = "/app/api/settings/export";
const DOWNLOAD_URL: &str = "/app/api/settings/export/download";

async fn ask(browser: &mut Browser<'_>, password: &str) -> Reply {
    let operation = browser.operation().await;
    browser
        .post(
            EXPORT_URL,
            &json!({"password": password, "operation": operation}),
        )
        .await
}

async fn download(browser: &mut Browser<'_>, password: &str) -> Reply {
    let operation = browser.operation().await;
    browser
        .post(
            DOWNLOAD_URL,
            &json!({"password": password, "operation": operation}),
        )
        .await
}

/// A fixed operation id, distinct per `number` (1 or more).
fn operation_number(number: u8) -> df_types::OperationId {
    df_types::OperationId::from_bytes(&[number; 16]).unwrap()
}

/// Reserves a download slot under operation `number`; `None` when the quota is used up.
async fn reserve_slot(
    harness: &Harness,
    account: df_types::AccountId,
    number: u8,
    quota: df_customer::DataQuota,
) -> Option<crate::app_api::ports::ExportReservation> {
    use crate::app_api::ports::{AccountExtrasPort, DownloadAdmission};
    match harness
        .ports
        .extras
        .admit_export_download(account, operation_number(number), quota)
        .await
        .unwrap()
    {
        DownloadAdmission::Reserved(reservation) => Some(reservation),
        DownloadAdmission::Replayed(_)
        | DownloadAdmission::InProgress
        | DownloadAdmission::QuotaExhausted => None,
    }
}

async fn ready_export_for<'h>(
    harness: &'h Harness,
    email: &str,
) -> (Browser<'h>, df_types::AccountId) {
    let mut browser = harness.browser();
    browser.sign_up_verified(email).await;
    let account = browser.account_id().await;
    ask(&mut browser, PASSWORD).await;
    assert_eq!(
        browser.get("/app/api/settings").await.json()["export_status"],
        json!("ready")
    );
    (browser, account)
}

#[tokio::test]
async fn two_tabs_asking_at_once_create_one_job_and_spend_one_daily_action() {
    let harness = Harness::new().await;
    let mut first = harness.browser();
    first.sign_up_verified("robin@example.test").await;
    let mut second = harness.browser();
    second.sign_in("robin@example.test", PASSWORD).await;
    let (first_operation, second_operation) = (first.operation().await, second.operation().await);
    let first_body = json!({"password": PASSWORD, "operation": first_operation});
    let second_body = json!({"password": PASSWORD, "operation": second_operation});
    let (one, two) = tokio::join!(
        first.post(EXPORT_URL, &first_body),
        second.post(EXPORT_URL, &second_body),
    );
    for answer in [one.json(), two.json()] {
        assert!(
            ["requested", "ready"].contains(&answer["status"].as_str().unwrap_or("")),
            "{answer}"
        );
    }
    let account = first.account_id().await;
    let quota = df_customer::DataQuota {
        limit: 3,
        window_ms: 86_400_000,
    };
    assert_eq!(harness.ports.extras.spent_in_window(account, quota), 1);
    assert_eq!(
        first.get("/app/api/settings").await.json()["export_status"],
        json!("ready")
    );
    // The quota is three: the request spent one, so exactly two downloads fit.
    let mut delivered = 0;
    for _ in 0..3 {
        if download(&mut first, PASSWORD)
            .await
            .json()
            .get("document")
            .is_some()
        {
            delivered += 1;
        }
    }
    assert_eq!(delivered, 2);
}

#[tokio::test]
async fn a_request_with_no_quota_left_shows_no_job_and_spends_nothing() {
    let harness = Harness::new().await;
    let mut browser = harness.browser();
    browser.sign_up_verified("robin@example.test").await;
    let account = browser.account_id().await;
    let quota = df_customer::DataQuota {
        limit: 3,
        window_ms: 86_400_000,
    };
    for number in 1..=3 {
        assert!(
            reserve_slot(&harness, account, number, quota)
                .await
                .is_some()
        );
    }
    let refused = ask(&mut browser, PASSWORD).await;
    assert_eq!(refused.code(), "throttled", "{}", refused.json());
    // No job was ever visible, and nothing more was spent.
    assert_eq!(
        browser.get("/app/api/settings").await.json()["export_status"],
        json!("not_requested")
    );
    assert_eq!(harness.ports.extras.spent_in_window(account, quota), 3);
}

#[tokio::test]
async fn a_failed_job_write_records_nothing_spends_nothing_and_can_be_retried() {
    let harness = Harness::new().await;
    let mut browser = harness.browser();
    browser.sign_up_verified("robin@example.test").await;
    let account = browser.account_id().await;
    let quota = df_customer::DataQuota {
        limit: 3,
        window_ms: 86_400_000,
    };
    harness.ports.extras.fail_export_writes(true);
    let failed = ask(&mut browser, PASSWORD).await;
    assert!(failed.json().get("status").is_none(), "{}", failed.json());
    assert_eq!(
        browser.get("/app/api/settings").await.json()["export_status"],
        json!("not_requested")
    );
    assert_eq!(harness.ports.extras.spent_in_window(account, quota), 0);
    harness.ports.extras.fail_export_writes(false);
    assert_eq!(
        ask(&mut browser, PASSWORD).await.json()["status"],
        json!("requested")
    );
    assert_eq!(harness.ports.extras.spent_in_window(account, quota), 1);
}

#[tokio::test]
async fn the_quota_and_the_password_limit_are_applied_before_the_password_is_checked() {
    let harness = Harness::new().await;
    // Password-attempt limit: five wrong passwords, then even the right one is refused as
    // throttled.
    let mut browser = harness.browser();
    browser.sign_up_verified("robin@example.test").await;
    for _ in 0..5 {
        let wrong = ask(&mut browser, "not the password").await;
        assert_ne!(wrong.code(), "throttled", "{}", wrong.json());
    }
    let blocked = ask(&mut browser, PASSWORD).await;
    assert_eq!(blocked.code(), "throttled", "{}", blocked.json());

    // Quota: with none left a download is refused as throttled even with a wrong password, and
    // no record is read to find out.
    let (mut ready, account) = ready_export_for(&harness, "sam@example.test").await;
    let quota = df_customer::DataQuota {
        limit: 3,
        window_ms: 86_400_000,
    };
    for number in 1..=2 {
        reserve_slot(&harness, account, number, quota).await;
    }
    let none_left = download(&mut ready, "not the password").await;
    assert_eq!(none_left.code(), "throttled", "{}", none_left.json());
}

#[tokio::test]
async fn the_downloaded_copy_is_complete_exact_and_keeps_uploads_apart_from_generated_media() {
    use df_customer::{ExportCharacter, ExportUpload};
    let harness = Harness::new().await;
    let mut browser = harness.browser();
    browser.sign_up_verified("robin@example.test").await;
    let account = browser.account_id().await;
    harness.ports.extras.seed_characters(
        account,
        vec![ExportCharacter {
            template_id: "t1".to_owned(),
            name: "Vell the Quiet".to_owned(),
            summary: "A ranger of the marsh road.".to_owned(),
            details: "Level 3 ranger; background: guide; proficiency: survival.".to_owned(),
        }],
    );
    harness.ports.extras.seed_uploads(
        account,
        vec![ExportUpload {
            upload_id: "upload-1".to_owned(),
            kind: "Portrait".to_owned(),
            uploaded_at_ms: 1_700_000_000_000,
            size_bytes: 4321,
        }],
    );
    harness.ports.assets.seed_asset(
        account,
        df_account_app::wire::AssetRow {
            asset_id: "generated-1".to_owned(),
            kind: df_account_app::wire::AssetKind::Scene,
            campaign_id: None,
            campaign_name: None,
            created_at_ms: 1_700_000_000_000,
            size_bytes: 1234,
            thumbnail_url: None,
            media_url: None,
            hold_state: df_account_app::wire::AssetHoldState::Ready,
        },
    );
    harness
        .ports
        .finance
        .credit_purchase(account, 2_000, "export-purchase");
    ask(&mut browser, PASSWORD).await;
    browser.get("/app/api/settings").await;
    let reply = download(&mut browser, PASSWORD).await;
    let text = reply.json()["document"].as_str().unwrap().to_owned();
    let copy: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(copy["schema"], json!("dungeonflux.account-export/2"));
    assert_eq!(copy["account"]["email"], json!("robin@example.test"));
    for section in df_customer::EXPORT_SECTIONS {
        assert!(copy[section].is_array(), "the copy lacks {section}: {text}");
    }
    assert_eq!(
        copy["character_templates"][0]["name"],
        json!("Vell the Quiet")
    );
    assert_eq!(
        copy["character_templates"][0]["details"],
        json!("Level 3 ranger; background: guide; proficiency: survival.")
    );
    // Uploads hold only what the person uploaded; generated media has its own key.
    let uploads: Vec<_> = copy["uploads"]
        .as_array()
        .unwrap()
        .iter()
        .map(|upload| upload["upload_id"].clone())
        .collect();
    assert_eq!(uploads, vec![json!("upload-1")]);
    assert_eq!(copy["generated_media"][0]["asset_id"], json!("generated-1"));
    // The usage statement keeps the exact micro-dollars beside what the screen shows.
    let purchase = copy["usage_statements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|line| {
            line["direction"] == json!("credit")
                && line["amount_micro_dollars"] == json!(20_000_000)
        })
        .unwrap_or_else(|| panic!("no exact purchase line in {text}"));
    assert_eq!(purchase["amount_usd_shown"], json!("20.00"));
}

#[tokio::test]
async fn another_players_notes_game_masters_secrets_and_hidden_state_stay_out_of_a_players_copy() {
    use crate::app_api::fakes::{EntryAudience, SeededCampaign, SeededEntry};
    let harness = Harness::new().await;
    let mut robin = harness.browser();
    robin.sign_up_verified("robin@example.test").await;
    let robin_account = robin.account_id().await;
    let mut sam = harness.browser();
    sam.sign_up_verified("sam@example.test").await;
    let sam_account = sam.account_id().await;
    let entry = |id: &str, text: &str, audience| SeededEntry {
        entry_id: id.to_owned(),
        at_ms: 1_700_000_000_000,
        text: text.to_owned(),
        audience,
    };
    // One campaign: Sam hosts, Robin plays. Its record mixes every audience.
    harness.ports.extras.seed_campaign(SeededCampaign {
        campaign_id: "c1".to_owned(),
        name: "The Lantern Road".to_owned(),
        members: vec![
            (sam_account, "Host".to_owned()),
            (robin_account, "Player".to_owned()),
        ],
        entries: vec![
            entry(
                "public",
                "The party crossed the ford at dusk.",
                EntryAudience::Everyone,
            ),
            entry(
                "robin-note",
                "Robin's own note: ask the ferryman about the bell.",
                EntryAudience::Private(robin_account),
            ),
            entry(
                "sam-note",
                "Sam's private note: Robin's character is secretly cursed.",
                EntryAudience::Private(sam_account),
            ),
            entry(
                "gm-secret",
                "GM secret: the duke is the traitor and holds the key.",
                EntryAudience::GameMasterOnly,
            ),
            entry(
                "hidden",
                "Hidden state: the third trap is armed behind the altar.",
                EntryAudience::Hidden,
            ),
        ],
    });
    ask(&mut robin, PASSWORD).await;
    robin.get("/app/api/settings").await;
    let text = download(&mut robin, PASSWORD).await.json()["document"]
        .as_str()
        .unwrap()
        .to_owned();
    let copy: serde_json::Value = serde_json::from_str(&text).unwrap();
    // What the player's own audience may read is there, by content...
    let entries: Vec<(String, String)> = copy["campaign_excerpts"][0]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| {
            (
                entry["entry_id"].as_str().unwrap().to_owned(),
                entry["text"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        entries,
        vec![
            (
                "public".to_owned(),
                "The party crossed the ford at dusk.".to_owned()
            ),
            (
                "robin-note".to_owned(),
                "Robin's own note: ask the ferryman about the bell.".to_owned()
            ),
        ]
    );
    // ...and none of the text of anything else is anywhere in the copy, whatever key it is under.
    for forbidden in [
        "Robin's character is secretly cursed",
        "the duke is the traitor",
        "third trap is armed",
    ] {
        assert!(!text.contains(forbidden), "{forbidden} leaked into {text}");
    }
}

#[tokio::test]
async fn concurrent_downloads_are_bounded_by_the_quota_before_any_record_is_read() {
    let harness = Harness::new().await;
    let (mut first, account) = ready_export_for(&harness, "robin@example.test").await;
    let mut others = Vec::new();
    for _ in 0..3 {
        let mut browser = harness.browser();
        browser.sign_in("robin@example.test", PASSWORD).await;
        others.push(browser);
    }
    let mut bodies = Vec::new();
    bodies.push(json!({"password": PASSWORD, "operation": first.operation().await}));
    for browser in &mut others {
        bodies.push(json!({"password": PASSWORD, "operation": browser.operation().await}));
    }
    let mut rest = others.iter_mut();
    let (a, b, c) = (
        rest.next().unwrap(),
        rest.next().unwrap(),
        rest.next().unwrap(),
    );
    let (one, two, three, four) = tokio::join!(
        first.post(DOWNLOAD_URL, &bodies[0]),
        a.post(DOWNLOAD_URL, &bodies[1]),
        b.post(DOWNLOAD_URL, &bodies[2]),
        c.post(DOWNLOAD_URL, &bodies[3]),
    );
    let delivered = [one, two, three, four]
        .iter()
        .filter(|reply| reply.json().get("document").is_some())
        .count();
    // Three data actions a day: the request spent one, so exactly two downloads are admitted. Only
    // those two read any record; the other two were refused before reading anything.
    assert_eq!(delivered, 2);
    assert_eq!(harness.ports.extras.section_reads(), 2);
    let quota = df_customer::DataQuota {
        limit: 3,
        window_ms: 86_400_000,
    };
    assert_eq!(harness.ports.extras.spent_in_window(account, quota), 3);
}

#[tokio::test]
async fn a_copy_that_cannot_be_prepared_after_admission_gives_the_slot_back() {
    use df_customer::ExportCharacter;
    let harness = Harness::new().await;
    let (mut browser, account) = ready_export_for(&harness, "robin@example.test").await;
    let quota = df_customer::DataQuota {
        limit: 3,
        window_ms: 86_400_000,
    };
    let template = |id: &str| ExportCharacter {
        template_id: id.to_owned(),
        name: "Vell".to_owned(),
        summary: String::new(),
        details: String::new(),
    };
    // Two templates with one id fail section validation after the slot was reserved.
    harness
        .ports
        .extras
        .seed_characters(account, vec![template("t"), template("t")]);
    assert_eq!(harness.ports.extras.spent_in_window(account, quota), 1);
    let failed = download(&mut browser, PASSWORD).await;
    assert!(failed.json().get("document").is_none(), "{}", failed.json());
    assert_eq!(
        harness.ports.extras.spent_in_window(account, quota),
        1,
        "the slot came back"
    );
    // Repeating the failure never uses the allowance up, and a good copy still comes after.
    for _ in 0..4 {
        download(&mut browser, PASSWORD).await;
    }
    assert_eq!(harness.ports.extras.spent_in_window(account, quota), 1);
    harness
        .ports
        .extras
        .seed_characters(account, vec![template("a"), template("b")]);
    assert!(
        download(&mut browser, PASSWORD)
            .await
            .json()
            .get("document")
            .is_some()
    );
}

#[tokio::test]
async fn the_usage_statement_keeps_the_exact_amount_the_reference_and_the_quantity() {
    let harness = Harness::new().await;
    let mut browser = harness.browser();
    browser.sign_up_verified("robin@example.test").await;
    let account = browser.account_id().await;
    browser.get("/app/api/overview").await;
    // 12,345 micro-dollars is not a whole cent: a copy rebuilt from the rounded cents would differ.
    harness.ports.finance.seed_charge(
        account,
        StatementCategory::TableTime,
        "The Lantern Road",
        Quantity::Seconds { seconds: 90 },
        12_345,
    );
    ask(&mut browser, PASSWORD).await;
    browser.get("/app/api/settings").await;
    let text = download(&mut browser, PASSWORD).await.json()["document"]
        .as_str()
        .unwrap()
        .to_owned();
    let copy: serde_json::Value = serde_json::from_str(&text).unwrap();
    let line = copy["usage_statements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|line| line["direction"] == json!("charge"))
        .unwrap_or_else(|| panic!("no charge in {text}"));
    assert_eq!(line["amount_micro_dollars"], json!(12_345));
    assert_eq!(line["amount_usd_shown"], json!("-0.02"));
    assert!(line["reference"].as_str().is_some_and(|id| !id.is_empty()));
    assert_eq!(line["quantity"], json!({"unit": "seconds", "amount": 90}));
}

#[tokio::test]
async fn a_release_returns_only_its_own_reservation_even_when_it_arrives_late() {
    use crate::app_api::ports::AccountExtrasPort;
    let harness = Harness::new().await;
    let (_browser, account) = ready_export_for(&harness, "robin@example.test").await;
    let extras = &harness.ports.extras;
    let quota = df_customer::DataQuota {
        limit: 3,
        window_ms: 86_400_000,
    };
    // The request spent one; two downloads reserve the other two.
    let slow = reserve_slot(&harness, account, 1, quota).await.unwrap();
    let fast = reserve_slot(&harness, account, 2, quota).await.unwrap();
    assert_ne!(slow.id, fast.id);
    assert!(reserve_slot(&harness, account, 3, quota).await.is_none());
    assert_eq!(extras.spent_in_window(account, quota), 3);
    // The newer download succeeds; the older one fails late and releases: only its own slot
    // returns, the newer request's record stays.
    extras
        .release_export_download(account, &slow)
        .await
        .unwrap();
    assert_eq!(extras.spent_in_window(account, quota), 2);
    // Releasing it again, or a stranger's id, changes nothing; the newer one can still be released.
    extras
        .release_export_download(account, &slow)
        .await
        .unwrap();
    assert_eq!(extras.spent_in_window(account, quota), 2);
    extras
        .release_export_download(account, &fast)
        .await
        .unwrap();
    assert_eq!(extras.spent_in_window(account, quota), 1);
}

#[tokio::test]
async fn a_copy_that_could_not_fit_stops_while_collecting_and_a_good_one_is_compact_json() {
    use df_customer::ExportCharacter;
    let harness = Harness::new().await;
    let (mut browser, account) = ready_export_for(&harness, "robin@example.test").await;
    let quota = df_customer::DataQuota {
        limit: 3,
        window_ms: 86_400_000,
    };
    // Eight templates of 900,000 characters each, every one a newline: JSON writes each as two
    // bytes, so together they are about 14 MB, past the 8 MiB cap, though the plain text length
    // (7.2 MB) fits. Each is under the per-record limit.
    let big: Vec<ExportCharacter> = (0..8)
        .map(|index| ExportCharacter {
            template_id: format!("t{index}"),
            name: "Vell".to_owned(),
            summary: String::new(),
            details: "\n".repeat(900_000),
        })
        .collect();
    harness.ports.extras.seed_characters(account, big);
    let refused = download(&mut browser, PASSWORD).await;
    assert!(
        refused.json().get("document").is_none(),
        "{}",
        refused.json()
    );
    assert_eq!(
        harness.ports.extras.spent_in_window(account, quota),
        1,
        "the slot came back"
    );
    assert_eq!(
        harness.ports.extras.later_section_reads(),
        0,
        "the campaign and upload sections were never read once the copy could not fit"
    );
    harness.ports.extras.seed_characters(
        account,
        vec![ExportCharacter {
            template_id: "t".to_owned(),
            name: "Vell".to_owned(),
            summary: "A ranger.".to_owned(),
            details: String::new(),
        }],
    );
    let text = download(&mut browser, PASSWORD).await.json()["document"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(!text.contains('\n'), "the complete copy is compact JSON");
}

#[tokio::test]
async fn a_download_asked_again_under_the_same_operation_id_is_served_without_spending_again() {
    let harness = Harness::new().await;
    let (mut browser, account) = ready_export_for(&harness, "robin@example.test").await;
    let quota = df_customer::DataQuota {
        limit: 3,
        window_ms: 86_400_000,
    };
    let operation = browser.operation().await;
    let body = json!({"password": PASSWORD, "operation": operation});
    // The first answer is "lost": the customer asks again with the same operation id.
    let first = browser.post(DOWNLOAD_URL, &body).await;
    assert!(first.json().get("document").is_some(), "{}", first.json());
    assert_eq!(harness.ports.extras.spent_in_window(account, quota), 2);
    for _ in 0..crate::app_api::ports::MAXIMUM_DOWNLOAD_REPLAYS {
        let again = browser.post(DOWNLOAD_URL, &body).await;
        assert!(again.json().get("document").is_some(), "{}", again.json());
        assert_eq!(
            harness.ports.extras.spent_in_window(account, quota),
            2,
            "a replay spends nothing"
        );
    }
    // The replays are bounded: a file is not free without limit.
    let beyond = browser.post(DOWNLOAD_URL, &body).await;
    assert_eq!(beyond.code(), "throttled", "{}", beyond.json());
    // A deliberate second download is a new operation and spends.
    assert!(
        download(&mut browser, PASSWORD)
            .await
            .json()
            .get("document")
            .is_some()
    );
    assert_eq!(harness.ports.extras.spent_in_window(account, quota), 3);
}

#[tokio::test]
async fn a_failed_copy_releases_its_slot_and_the_same_operation_id_can_try_again() {
    use df_customer::ExportCharacter;
    let harness = Harness::new().await;
    let (mut browser, account) = ready_export_for(&harness, "robin@example.test").await;
    let quota = df_customer::DataQuota {
        limit: 3,
        window_ms: 86_400_000,
    };
    let template = |id: &str| ExportCharacter {
        template_id: id.to_owned(),
        name: "Vell".to_owned(),
        summary: String::new(),
        details: String::new(),
    };
    harness
        .ports
        .extras
        .seed_characters(account, vec![template("t"), template("t")]);
    let operation = browser.operation().await;
    let body = json!({"password": PASSWORD, "operation": operation});
    let failed = browser.post(DOWNLOAD_URL, &body).await;
    assert!(failed.json().get("document").is_none());
    assert_eq!(harness.ports.extras.spent_in_window(account, quota), 1);
    harness
        .ports
        .extras
        .seed_characters(account, vec![template("a")]);
    let retried = browser.post(DOWNLOAD_URL, &body).await;
    assert!(
        retried.json().get("document").is_some(),
        "{}",
        retried.json()
    );
    assert_eq!(harness.ports.extras.spent_in_window(account, quota), 2);
}

#[tokio::test]
async fn a_section_longer_than_one_page_is_read_page_by_page_and_arrives_whole() {
    use df_customer::ExportUpload;
    let harness = Harness::new().await;
    let (mut browser, account) = ready_export_for(&harness, "robin@example.test").await;
    let uploads: Vec<ExportUpload> = (0..1_200)
        .map(|index| ExportUpload {
            upload_id: format!("u{index}"),
            kind: "portrait".to_owned(),
            uploaded_at_ms: 1,
            size_bytes: 10,
        })
        .collect();
    harness.ports.extras.seed_uploads(account, uploads);
    let text = download(&mut browser, PASSWORD).await.json()["document"]
        .as_str()
        .unwrap()
        .to_owned();
    let copy: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(copy["uploads"].as_array().unwrap().len(), 1_200);
    assert!(harness.ports.extras.later_section_reads() >= 3);
}

#[tokio::test]
async fn a_lost_answer_on_the_last_slot_is_served_again_with_no_allowance_left() {
    let harness = Harness::new().await;
    let (mut browser, account) = ready_export_for(&harness, "robin@example.test").await;
    let quota = df_customer::DataQuota {
        limit: 3,
        window_ms: 86_400_000,
    };
    assert!(
        download(&mut browser, PASSWORD)
            .await
            .json()
            .get("document")
            .is_some()
    );
    // The last slot: this download's answer is lost on its way.
    let operation = browser.operation().await;
    let body = json!({"password": PASSWORD, "operation": operation});
    assert!(
        browser
            .post(DOWNLOAD_URL, &body)
            .await
            .json()
            .get("document")
            .is_some()
    );
    assert_eq!(harness.ports.extras.spent_in_window(account, quota), 3);
    // Allowance is zero, yet asking again under the same operation id serves the copy.
    let again = browser.post(DOWNLOAD_URL, &body).await;
    assert!(again.json().get("document").is_some(), "{}", again.json());
    assert_eq!(harness.ports.extras.spent_in_window(account, quota), 3);
    // A different operation id has nothing to recover and is refused.
    let other = download(&mut browser, PASSWORD).await;
    assert_eq!(other.code(), "throttled", "{}", other.json());
}

#[tokio::test]
async fn a_duplicate_while_the_first_is_still_preparing_builds_nothing() {
    let harness = Harness::new().await;
    let (mut browser, account) = ready_export_for(&harness, "robin@example.test").await;
    let quota = df_customer::DataQuota {
        limit: 3,
        window_ms: 86_400_000,
    };
    assert!(
        download(&mut browser, PASSWORD)
            .await
            .json()
            .get("document")
            .is_some()
    );
    let operation = browser.operation().await;
    // The first request for this operation holds the last slot and has not confirmed it yet, so
    // no allowance is left: the duplicate is still told "in progress", not "used up".
    let id = df_types::OperationId::from_hex(&operation).unwrap();
    {
        use crate::app_api::ports::AccountExtrasPort;
        harness
            .ports
            .extras
            .admit_export_download(account, id, quota)
            .await
            .unwrap();
    }
    let reads_before = harness.ports.extras.section_reads();
    let duplicate = browser
        .post(
            DOWNLOAD_URL,
            &json!({"password": PASSWORD, "operation": operation}),
        )
        .await;
    assert_eq!(duplicate.code(), "busy", "{}", duplicate.json());
    assert_eq!(
        harness.ports.extras.section_reads(),
        reads_before,
        "the duplicate read nothing and built no copy"
    );
    assert_eq!(harness.ports.extras.spent_in_window(account, quota), 3);
}

#[tokio::test]
async fn a_copy_finished_after_its_reservation_was_abandoned_is_not_delivered() {
    let harness = Harness::new().await;
    let (mut browser, account) = ready_export_for(&harness, "robin@example.test").await;
    let quota = df_customer::DataQuota {
        limit: 3,
        window_ms: 86_400_000,
    };
    harness.ports.extras.block_character_reads(true);
    let operation = browser.operation().await;
    let body = json!({"password": PASSWORD, "operation": operation});
    let late = {
        let request = browser.post(DOWNLOAD_URL, &body);
        tokio::pin!(request);
        tokio::select! {
            reply = &mut request => panic!("the request ended before collecting: {}", reply.json()),
            () = harness.ports.extras.character_read_blocked() => {}
        }
        assert_eq!(harness.ports.extras.spent_in_window(account, quota), 2);
        // The build outlives its deadline: the port treats the reservation as abandoned.
        harness
            .clock
            .advance_ms(crate::app_api::ports::EXPORT_BUILD_DEADLINE_MS + 1);
        harness.ports.extras.block_character_reads(false);
        request.await
    };
    assert!(late.json().get("document").is_none(), "{}", late.json());
    assert_eq!(late.code(), "unavailable", "{}", late.json());
    assert_eq!(
        harness.ports.extras.spent_in_window(account, quota),
        1,
        "no copy was delivered and no slot is spent for it"
    );
    // Trying again under the same operation id reserves anew and is delivered.
    let retried = browser.post(DOWNLOAD_URL, &body).await;
    assert!(
        retried.json().get("document").is_some(),
        "{}",
        retried.json()
    );
    assert_eq!(harness.ports.extras.spent_in_window(account, quota), 2);
}

#[tokio::test]
async fn repeats_whose_copy_could_not_be_prepared_do_not_use_up_the_recovery() {
    use df_customer::ExportCharacter;
    let harness = Harness::new().await;
    let (mut browser, account) = ready_export_for(&harness, "robin@example.test").await;
    let quota = df_customer::DataQuota {
        limit: 3,
        window_ms: 86_400_000,
    };
    let template = |id: &str| ExportCharacter {
        template_id: id.to_owned(),
        name: "Vell".to_owned(),
        summary: String::new(),
        details: String::new(),
    };
    let operation = browser.operation().await;
    let body = json!({"password": PASSWORD, "operation": operation});
    // Delivered, but the answer is lost.
    assert!(
        browser
            .post(DOWNLOAD_URL, &body)
            .await
            .json()
            .get("document")
            .is_some()
    );
    // The repeats fail while a source is broken (a repeated template id), more times than the
    // replay bound.
    harness
        .ports
        .extras
        .seed_characters(account, vec![template("t"), template("t")]);
    for _ in 0..=crate::app_api::ports::MAXIMUM_DOWNLOAD_REPLAYS {
        let failed = browser.post(DOWNLOAD_URL, &body).await;
        assert!(failed.json().get("document").is_none());
        assert_ne!(failed.code(), "throttled", "{}", failed.json());
    }
    // Once the source recovers, the copy is served again, still bounded by delivered repeats.
    harness
        .ports
        .extras
        .seed_characters(account, vec![template("a")]);
    for _ in 0..crate::app_api::ports::MAXIMUM_DOWNLOAD_REPLAYS {
        let again = browser.post(DOWNLOAD_URL, &body).await;
        assert!(again.json().get("document").is_some(), "{}", again.json());
    }
    let beyond = browser.post(DOWNLOAD_URL, &body).await;
    assert_eq!(beyond.code(), "throttled", "{}", beyond.json());
    assert_eq!(harness.ports.extras.spent_in_window(account, quota), 2);
}

#[tokio::test]
async fn a_release_that_fails_leaves_a_reservation_the_next_admission_gives_back() {
    use df_customer::ExportCharacter;
    let harness = Harness::new().await;
    let (mut browser, account) = ready_export_for(&harness, "robin@example.test").await;
    let quota = df_customer::DataQuota {
        limit: 3,
        window_ms: 86_400_000,
    };
    // One download delivered; one that fails while the give-back also fails.
    assert!(
        download(&mut browser, PASSWORD)
            .await
            .json()
            .get("document")
            .is_some()
    );
    let template = |id: &str| ExportCharacter {
        template_id: id.to_owned(),
        name: "Vell".to_owned(),
        summary: String::new(),
        details: String::new(),
    };
    harness
        .ports
        .extras
        .seed_characters(account, vec![template("t"), template("t")]);
    harness.ports.extras.fail_releases(true);
    let failed = download(&mut browser, PASSWORD).await;
    assert!(failed.json().get("document").is_none());
    assert_eq!(
        harness.ports.extras.spent_in_window(account, quota),
        3,
        "the slot is stranded for now"
    );
    // Past the build deadline the port treats it as abandoned and gives it back at the next
    // admission, with nothing else to run.
    harness.ports.extras.fail_releases(false);
    harness
        .ports
        .extras
        .seed_characters(account, vec![template("a")]);
    harness
        .clock
        .advance_ms(crate::app_api::ports::EXPORT_BUILD_DEADLINE_MS + 1);
    let retried = download(&mut browser, PASSWORD).await;
    assert!(
        retried.json().get("document").is_some(),
        "{}",
        retried.json()
    );
    assert_eq!(harness.ports.extras.spent_in_window(account, quota), 3);
}

#[tokio::test]
async fn a_request_cancelled_while_collecting_gives_its_slot_back() {
    let harness = Harness::new().await;
    let (mut browser, account) = ready_export_for(&harness, "robin@example.test").await;
    let quota = df_customer::DataQuota {
        limit: 3,
        window_ms: 86_400_000,
    };
    harness.ports.extras.block_character_reads(true);
    let operation = browser.operation().await;
    let body = json!({"password": PASSWORD, "operation": operation});
    {
        let request = browser.post(DOWNLOAD_URL, &body);
        tokio::pin!(request);
        // Drive the request until it waits inside the first section read: it passed the password
        // check and holds its reservation.
        tokio::select! {
            reply = &mut request => panic!("the request ended before collecting: {}", reply.json()),
            () = harness.ports.extras.character_read_blocked() => {}
        }
        assert_eq!(
            harness.ports.extras.spent_in_window(account, quota),
            2,
            "the request reserved its slot"
        );
    }
    // The request was cancelled mid-collection (its future dropped above); the guard's drop gives
    // the slot back from an owned task, and the release itself signals when it has run.
    harness.ports.extras.release_finished().await;
    assert_eq!(harness.ports.extras.spent_in_window(account, quota), 1);
    harness.ports.extras.block_character_reads(false);
    let retried = browser.post(DOWNLOAD_URL, &body).await;
    assert!(
        retried.json().get("document").is_some(),
        "{}",
        retried.json()
    );
}

#[tokio::test]
async fn a_port_page_stops_at_the_byte_budget_instead_of_handing_over_the_whole_page() {
    use crate::app_api::ports::AccountExtrasPort;
    use df_customer::{ExportCharacter, ExportPageRequest};
    let harness = Harness::new().await;
    let (_browser, account) = ready_export_for(&harness, "robin@example.test").await;
    let templates: Vec<ExportCharacter> = (0..20)
        .map(|index| ExportCharacter {
            template_id: format!("t{index}"),
            name: "Vell".to_owned(),
            summary: String::new(),
            details: "x".repeat(900_000),
        })
        .collect();
    harness.ports.extras.seed_characters(account, templates);
    let page = harness
        .ports
        .extras
        .character_templates(
            account,
            ExportPageRequest {
                cursor: None,
                limit: 500,
                max_bytes: 8 * 1024 * 1024,
            },
        )
        .await
        .unwrap();
    // Nine records reach 8 MiB: the page ends at the record that crossed, not at the limit.
    assert_eq!(page.records.len(), 10);
    assert!(page.next_cursor.is_some());
    // With no room left the page still holds the one record that cannot fit, and the cursor
    // moves, so the caller refuses the copy instead of asking for the same empty page again.
    let full = harness
        .ports
        .extras
        .character_templates(
            account,
            ExportPageRequest {
                cursor: page.next_cursor.as_deref(),
                limit: 500,
                max_bytes: 0,
            },
        )
        .await
        .unwrap();
    assert_eq!(full.records.len(), 1);
    assert_eq!(full.records[0].template_id, "t10");
    assert_eq!(full.next_cursor.as_deref(), Some("11"));
}

#[tokio::test]
async fn campaign_excerpts_stop_at_the_byte_budget_and_move_on_with_no_room() {
    use crate::app_api::{
        fakes::{EntryAudience, SeededCampaign, SeededEntry},
        ports::AccountExtrasPort,
    };
    use df_customer::ExportPageRequest;
    let harness = Harness::new().await;
    let (_browser, account) = ready_export_for(&harness, "robin@example.test").await;
    let entry = |index: usize| SeededEntry {
        entry_id: format!("e{index}"),
        at_ms: 1,
        text: "x".repeat(1_000),
        audience: EntryAudience::Everyone,
    };
    harness.ports.extras.seed_campaign(SeededCampaign {
        campaign_id: "c1".to_owned(),
        name: "Ashes".to_owned(),
        members: vec![(account, "Player".to_owned())],
        entries: (0..50).map(entry).collect(),
    });
    let extras = &harness.ports.extras;
    let first = extras
        .campaign_excerpts(
            account,
            ExportPageRequest {
                cursor: None,
                limit: 500,
                max_bytes: 3_000,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        first.records.len(),
        3,
        "the third entry crosses 3,000 bytes"
    );
    assert_eq!(first.next_cursor.as_deref(), Some("3"));
    let no_room = extras
        .campaign_excerpts(
            account,
            ExportPageRequest {
                cursor: Some("3"),
                limit: 500,
                max_bytes: 0,
            },
        )
        .await
        .unwrap();
    assert_eq!(no_room.records.len(), 1);
    assert_eq!(no_room.records[0].entries[0].entry_id, "e3");
    assert_eq!(no_room.next_cursor.as_deref(), Some("4"));
}
