//! The signed-in account pages against the real hosted services: an ordinary customer, real ledger
//! and campaign rows, and every page the account navigation reaches.

use super::*;

async fn get(browser: &mut Browser, path: &str) -> Value {
    let (status, body) = browser.request("GET", path, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{path}: {body}");
    body
}

async fn post(browser: &mut Browser, path: &str, body: Value) -> (StatusCode, Value) {
    browser.request("POST", path, body).await
}

/// The first page of up to `limit` records, with room for any size.
fn page(limit: usize) -> df_customer::ExportPageRequest<'static> {
    df_customer::ExportPageRequest {
        cursor: None,
        limit,
        max_bytes: usize::MAX,
    }
}

/// An export preparer wired to the same readers the running service gives it: the ledger's
/// statements and the generated media.
async fn preparer_with_readers(fixture: &Fixture) -> crate::account_records::Extras {
    let transport = df_persistence::postgres_tls::PostgresTransport::PlaintextLoopbackOnly;
    let accounts = df_persistence::account_store::PostgresAccountStore::open(
        fixture.url.parse().unwrap(),
        transport,
        1,
        df_persistence::account_closure::TimeoutPolicy::NotChecked,
    )
    .await
    .unwrap();
    let finance_connection = db(fixture).await;
    finance_connection
        .client
        .batch_execute("SET ROLE df_finance")
        .await
        .unwrap();
    let finance = crate::finance::Finance::new(finance_connection, accounts).unwrap();
    let extras = crate::account_records::Extras::new(db(fixture).await);
    extras.connect_readers(
        finance,
        crate::account_records::Assets::new(db(fixture).await),
    );
    extras
}

async fn db(fixture: &Fixture) -> Connection {
    Connection::open(
        &fixture.url.parse().unwrap(),
        &df_persistence::postgres_tls::PostgresTransport::PlaintextLoopbackOnly,
    )
    .await
    .unwrap()
}

/// Starts the campaign's open lobby with its host seated, then ends it: one played session.
async fn play_and_end_one_session(fixture: &Fixture, campaign: df_types::CampaignId) {
    use df_campaign::lobby_state::SeatedMember;
    use df_campaign::store::SessionDirectory;
    let sessions = crate::campaign_sessions::Sessions::new(db(fixture).await);
    let (session, _) = sessions.open_session(campaign).await.unwrap();
    let db = db(fixture).await;
    let row = db
        .client
        .query_one(
            "SELECT member_id, account_id FROM campaigns.campaign_member WHERE campaign_id = $1",
            &[&campaign.as_bytes().as_slice()],
        )
        .await
        .unwrap();
    let member = df_types::MemberId::from_bytes(&row.get::<_, Vec<u8>>(0)).unwrap();
    let account = df_types::AccountId::from_bytes(&row.get::<_, Vec<u8>>(1)).unwrap();
    db.client
        .execute(
            "INSERT INTO campaigns.lobby_member (session_id, member_id, campaign_id, \
             character_choice, character_ref, ready, updated_at_ms) \
             VALUES ($1, $2, $3, 'template', $4, true, 1)",
            &[
                &session.as_bytes().as_slice(),
                &member.as_bytes().as_slice(),
                &campaign.as_bytes().as_slice(),
                &vec![12_u8; 16],
            ],
        )
        .await
        .unwrap();
    // Fixture-only O1 owner: the production adapter never inserts or renews this fence.
    db.client
        .execute(
            "INSERT INTO df_runtime.campaign_owners (tenant_id, campaign_id, recovery_epoch, \
             claim_seq, state, placement_id, lease_until) \
             SELECT tenant_id, campaign_id, 1, 1, 'serving', $2, \
             clock_timestamp() + interval '1 hour' \
             FROM campaigns.campaign WHERE campaign_id = $1",
            &[&campaign.as_bytes().as_slice(), &vec![13_u8; 16]],
        )
        .await
        .unwrap();
    sessions
        .start_session(session, campaign, &[SeatedMember { member, account }])
        .await
        .unwrap();
    db.client
        .execute(
            "UPDATE df_runtime.table_sessions SET phase = 'ended', ended_at = clock_timestamp() \
             WHERE session_id = $1",
            &[&session.as_bytes().as_slice()],
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn every_account_page_answers_an_ordinary_customer_from_the_real_services() {
    with_fixture(async |fixture| {
        let hosted = Hosted::open(fixture.config()).await.unwrap();
        let mut browser = Browser::new(hosted.router());
        browser.verified(fixture).await;
        browser.top_up().await;

        // Overview and Credit before anything was played: real balances, a statement with the
        // purchase and the trial, and nothing spent.
        let overview = get(&mut browser, "/app/api/overview").await;
        assert_eq!(
            overview["balance"]["purchased_available_micro_dollars"],
            20_000_000
        );
        let statements = get(&mut browser, "/app/api/statements").await;
        let lines = statements["lines"].as_array().unwrap();
        let categories: Vec<&str> = lines
            .iter()
            .map(|line| line["category"].as_str().unwrap())
            .collect();
        assert_eq!(lines.len(), 2, "{statements}");
        assert!(categories.contains(&"purchase") && categories.contains(&"trial_credit"));
        assert_eq!(statements["totals"]["topped_up_micro_dollars"], 20_000_000);
        assert_eq!(
            statements["totals"]["promotional_granted_micro_dollars"],
            10_000_000
        );
        assert_eq!(statements["totals"]["spent_micro_dollars"], 0);
        assert_eq!(statements["monthly"].as_array().unwrap().len(), 1);
        assert!(statements["next_cursor"].is_null());
        let spend = get(&mut browser, "/app/api/statements?filter=spend").await;
        assert_eq!(spend["lines"], json!([]));
        let top_ups = get(&mut browser, "/app/api/statements?filter=top_ups&from_ms=0").await;
        assert_eq!(top_ups["lines"].as_array().unwrap().len(), 2);
        let (status, _) = browser
            .request("GET", "/app/api/statements?cursor=garbage", Value::Null)
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        get(&mut browser, "/app/api/credit/offers").await;

        // Play history and the numbers built from it.
        assert_eq!(
            get(&mut browser, "/app/api/play-sessions").await["sessions"],
            json!([])
        );
        let campaign = create_bound_campaign(&mut browser).await;
        let campaign_id = df_types::CampaignId::from_hex(&campaign).unwrap();
        play_and_end_one_session(fixture, campaign_id).await;
        let history = get(&mut browser, "/app/api/play-sessions").await;
        let sessions = history["sessions"].as_array().unwrap();
        assert_eq!(sessions.len(), 1, "{history}");
        assert_eq!(sessions[0]["campaign_id"], campaign);
        assert_eq!(sessions[0]["players"], 1);
        assert!(!sessions[0]["ended_at_ms"].is_null());
        assert!(
            sessions[0]["campaign_name"]
                .as_str()
                .is_some_and(|name| !name.is_empty())
        );
        assert!(history["next_cursor"].is_null());
        // Removing a member clears their lobby rows; the played session, its start and its player
        // count come from the durable start record and do not change.
        db(fixture)
            .await
            .client
            .execute("DELETE FROM campaigns.lobby_member", &[])
            .await
            .unwrap();
        assert_eq!(get(&mut browser, "/app/api/play-sessions").await, history);
        let stats = get(&mut browser, "/app/api/account-stats").await;
        assert_eq!(stats["play_sessions"], 1, "{stats}");
        assert_eq!(stats["spent_lifetime_micro_dollars"], 0);
        assert_eq!(stats["assets_generated"], 0);

        // Credit, Spending limits: the published presets, the campaign's pace and changing it.
        let funding = get(&mut browser, "/app/api/funding").await;
        assert_eq!(funding["presets"].as_array().unwrap().len(), 4, "{funding}");
        assert_eq!(funding["presets"][0]["ceiling_cents_per_hour"], 300);
        assert_eq!(funding["custom_minimum_cents_per_hour"], 1);
        let table = &funding["campaigns"][0];
        assert_eq!(table["campaign_id"], campaign);
        assert_eq!(table["preset"], "story");
        assert_eq!(table["ceiling_cents_per_hour"], 300);
        assert_eq!(table["can_choose_pace"], true);
        let operation = browser.operation().await;
        let first_pace = json!({"campaign_id": campaign, "preset": "cinematic",
            "custom_ceiling_cents_per_hour": null, "operation": operation});
        let (status, changed) =
            post(&mut browser, "/app/api/funding/pace", first_pace.clone()).await;
        assert_eq!(status, StatusCode::OK, "{changed}");
        assert_eq!(changed["campaigns"][0]["preset"], "cinematic");
        assert_eq!(changed["campaigns"][0]["ceiling_cents_per_hour"], 2_000);
        let operation = browser.operation().await;
        let (status, custom) = post(
            &mut browser,
            "/app/api/funding/pace",
            json!({"campaign_id": campaign, "preset": "custom",
                "custom_ceiling_cents_per_hour": 1_234, "operation": operation}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{custom}");
        assert_eq!(custom["campaigns"][0]["preset"], "custom");
        assert_eq!(custom["campaigns"][0]["ceiling_cents_per_hour"], 1_234);
        // A retry of the first change, after a later one, answers and applies nothing: the later
        // choice stays. The same operation for another pace is a conflict.
        let (status, retried) =
            post(&mut browser, "/app/api/funding/pace", first_pace.clone()).await;
        assert_eq!(status, StatusCode::OK, "{retried}");
        assert_eq!(retried["campaigns"][0]["preset"], "custom");
        assert_eq!(retried["campaigns"][0]["ceiling_cents_per_hour"], 1_234);
        let mut other_pace = first_pace.clone();
        other_pace["preset"] = json!("story");
        let (status, reused) = post(&mut browser, "/app/api/funding/pace", other_pace).await;
        assert_eq!(status, StatusCode::CONFLICT, "{reused}");
        let row = db(fixture)
            .await
            .client
            .query_one(
                "SELECT spend_preset, custom_hourly_micro_dollars, session_ceiling_micro_dollars \
                 FROM campaigns.campaign WHERE campaign_id = $1",
                &[&campaign_id.as_bytes().as_slice()],
            )
            .await
            .unwrap();
        assert_eq!(row.get::<_, String>(0), "custom");
        assert_eq!(row.get::<_, i64>(1), 12_340_000);
        assert!(row.get::<_, i64>(2) >= 12_340_000);
        let operation = browser.operation().await;
        let (status, refused) = post(
            &mut browser,
            "/app/api/funding/pace",
            json!({"campaign_id": campaign, "preset": "custom",
                "custom_ceiling_cents_per_hour": 0, "operation": operation}),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
        assert_eq!(refused["refusal"], "ceiling_out_of_range");

        // Assets: none yet, then one real catalog row, filtered by kind.
        let none = get(&mut browser, "/app/api/assets").await;
        assert_eq!(
            (none["assets"].clone(), none["total"].clone()),
            (json!([]), json!(0))
        );
        let owner = df_types::AccountId::from_bytes(
            &db(fixture)
                .await
                .client
                .query_one(
                    "SELECT account_id FROM campaigns.campaign_member WHERE campaign_id = $1",
                    &[&campaign_id.as_bytes().as_slice()],
                )
                .await
                .unwrap()
                .get::<_, Vec<u8>>(0),
        )
        .unwrap();
        db(fixture)
            .await
            .client
            .execute(
                "INSERT INTO media.asset (asset_id, kind, provenance, charge_scope_kind, \
                 charge_scope_id, origin_account, campaign_id, audience_kind, audience_account, \
                 dedupe_scope, state, attempt, mime, byte_length, sha256, winning_writes, \
                 retention_class, ready_at_ms, created_at_ms, updated_at_ms) \
                 VALUES ($1, 'image', 'generated', 'account', $2, $2, $3, 'owner_private', $2, \
                 $3, 'ready', $4, 'image/png', 2048, $5, ARRAY[$4::bytea], 'personal', 5, 5, 5)",
                &[
                    &vec![0x31_u8; 16],
                    &owner.as_bytes().as_slice(),
                    &campaign_id.as_bytes().as_slice(),
                    &vec![0x32_u8; 16],
                    &vec![0x33_u8; 32],
                ],
            )
            .await
            .unwrap();
        let assets = get(&mut browser, "/app/api/assets").await;
        assert_eq!(assets["total"], 1, "{assets}");
        assert_eq!(assets["assets"][0]["kind"], "scene");
        assert_eq!(assets["assets"][0]["campaign_id"], campaign);
        assert_eq!(assets["assets"][0]["size_bytes"], 2048);
        assert_eq!(assets["assets"][0]["hold_state"], "ready");
        assert_eq!(
            get(&mut browser, "/app/api/assets?kind=scene").await["total"],
            1
        );
        assert_eq!(
            get(&mut browser, "/app/api/assets?kind=music").await["total"],
            0
        );
        assert_eq!(
            get(
                &mut browser,
                &format!("/app/api/assets?campaign={campaign}")
            )
            .await["total"],
            1
        );
        assert_eq!(
            get(&mut browser, "/app/api/account-stats").await["assets_generated"],
            1
        );

        // Account: profile, devices, closure blockers and email choices that persist.
        let settings = get(&mut browser, "/app/api/settings").await;
        assert_eq!(settings["email"], "journey@example.test");
        assert_eq!(
            settings["sessions"].as_array().unwrap().len(),
            1,
            "{settings}"
        );
        assert_eq!(settings["sessions"][0]["is_current"], true);
        assert_eq!(settings["email_preferences"]["product_news"], false);
        assert_eq!(settings["email_preferences"]["session_reminders"], true);
        assert_eq!(settings["export_status"], "not_requested");
        let blockers: Vec<&str> = settings["closure_blockers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|blocker| blocker["kind"].as_str().unwrap())
            .collect();
        assert!(blockers.contains(&"hosts_active_campaign"), "{settings}");
        assert!(blockers.contains(&"purchased_balance"), "{settings}");
        let opt_in = browser.operation().await;
        let opt_in_body = json!({"product_news": true, "session_reminders": false,
            "operation": opt_in});
        let (status, saved) = post(
            &mut browser,
            "/app/api/settings/preferences",
            opt_in_body.clone(),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{saved}");
        let settings = get(&mut browser, "/app/api/settings").await;
        assert_eq!(settings["email_preferences"]["product_news"], true);
        assert_eq!(settings["email_preferences"]["session_reminders"], false);
        // A later choice, then a late retry of the first: the retry changes nothing.
        let opt_out = browser.operation().await;
        let (status, _) = post(
            &mut browser,
            "/app/api/settings/preferences",
            json!({"product_news": false, "session_reminders": false, "operation": opt_out}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, retried) =
            post(&mut browser, "/app/api/settings/preferences", opt_in_body).await;
        assert_eq!(status, StatusCode::OK, "{retried}");
        assert_eq!(
            get(&mut browser, "/app/api/settings").await["email_preferences"]["product_news"],
            false,
            "an older retry never undoes a newer choice"
        );
        // The same operation carrying other choices is refused.
        let (status, reused) = post(
            &mut browser,
            "/app/api/settings/preferences",
            json!({"product_news": true, "session_reminders": true, "operation": opt_out}),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{reused}");
        let operation = browser.operation().await;
        let (status, exported) = post(
            &mut browser,
            "/app/api/settings/export",
            json!({"password": PASSWORD, "operation": operation}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{exported}");
        // Asking prepares the copy at once when every section can be read.
        assert_eq!(exported["status"], "ready");
        assert_eq!(
            get(&mut browser, "/app/api/settings").await["export_status"],
            "ready"
        );

        // Another customer sees none of it.
        let mut other = Browser::new(hosted.router());
        other.verified_as(fixture, "other@example.test").await;
        assert_eq!(
            get(&mut other, "/app/api/play-sessions").await["sessions"],
            json!([])
        );
        assert_eq!(get(&mut other, "/app/api/assets").await["total"], 0);
        assert_eq!(
            get(&mut other, "/app/api/funding").await["campaigns"],
            json!([])
        );
        let theirs = get(&mut other, "/app/api/statements").await;
        assert!(
            theirs["lines"]
                .as_array()
                .unwrap()
                .iter()
                .all(|line| line["category"] != "purchase"),
            "{theirs}"
        );
        assert_eq!(
            get(&mut other, "/app/api/settings").await["closure_blockers"],
            json!([])
        );
        let operation = other.operation().await;
        let (status, _) = post(
            &mut other,
            "/app/api/funding/pace",
            json!({"campaign_id": campaign, "preset": "story",
                "custom_ceiling_cents_per_hour": null, "operation": operation}),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        drop(other);
        drop(browser);
        hosted.shutdown().await;
    })
    .await;
}

#[tokio::test]
async fn a_funded_table_shows_its_pot_and_takes_more_credit() {
    with_fixture(async |fixture| {
        let hosted = Hosted::open(fixture.config()).await.unwrap();
        let mut browser = Browser::new(hosted.router());
        browser.verified(fixture).await;
        browser.top_up().await;
        let operation = browser.operation().await;
        let (status, opened) = post(
            &mut browser,
            "/app/api/campaigns/play-now",
            json!({"operation": operation, "adventure_id": "town-to-tomb"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{opened}");
        let session = opened["lobby"]["session_id"].as_str().unwrap().to_owned();
        let campaign = opened["campaign_id"].as_str().unwrap().to_owned();
        let quote = opened["lobby"]["funding_note"]["host_credit"].clone();
        let operation = browser.operation().await;
        let (status, consented) = post(
            &mut browser,
            "/app/api/campaigns/play-now",
            json!({"operation": operation, "adventure_id": "town-to-tomb", "quote": {
                "session_id": session, "price_version": quote["price_version"],
                "hourly_micro_dollars": quote["hourly_micro_dollars"],
                "cap_micro_dollars": quote["cap_micro_dollars"],
                "terms_version": quote["terms_version"]}}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{consented}");

        // Before the table is funded the page shows an empty pot that needs funding.
        let before = get(&mut browser, "/app/api/funding").await;
        let table = &before["campaigns"][0];
        assert_eq!(table["campaign_id"], campaign);
        assert_eq!(table["session"]["session_id"], session, "{before}");
        assert_eq!(table["session"]["pot_available_micro_dollars"], 0);
        assert_eq!(table["session"]["funds"], "funding_required");

        // Funding opens the way the table start does: on the host's consented quote.
        let connection = Connection::open(
            &fixture.url.parse().unwrap(),
            &df_persistence::postgres_tls::PostgresTransport::PlaintextLoopbackOnly,
        )
        .await
        .unwrap();
        connection
            .client
            .batch_execute("SET ROLE df_finance")
            .await
            .unwrap();
        df_finance::host_funding::HostFunding::new(connection.client)
            .open(
                df_commerce::finance_ids::CampaignKey::from_array(
                    *df_types::CampaignId::from_hex(&campaign)
                        .unwrap()
                        .as_bytes(),
                ),
                df_commerce::finance_ids::SessionKey::from_array(
                    *df_types::SessionId::from_hex(&session).unwrap().as_bytes(),
                ),
                i64::try_from(df_customer::Clock::now_ms(&df_customer::SystemClock)).unwrap(),
            )
            .await
            .unwrap();
        let funded = get(&mut browser, "/app/api/funding").await;
        let pot = &funded["campaigns"][0]["session"];
        let pot_before = pot["pot_available_micro_dollars"].as_u64().unwrap();
        assert!(pot_before > 0, "{funded}");
        assert_eq!(pot["own_allocation_micro_dollars"], pot_before);
        assert_ne!(pot["funds"], "funding_required");
        // The open table shows the policy it was opened with, the one an allocation consents to.
        assert_eq!(funded["campaigns"][0]["preset"], "story");
        assert_eq!(funded["campaigns"][0]["ceiling_cents_per_hour"], 300);
        // Changing the campaign's default pace does not change the open table's pinned one.
        let operation = browser.operation().await;
        let (status, changed) = post(
            &mut browser,
            "/app/api/funding/pace",
            json!({"campaign_id": campaign, "preset": "cinematic",
                "custom_ceiling_cents_per_hour": null, "operation": operation}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{changed}");
        assert_eq!(changed["campaigns"][0]["preset"], "story");
        assert_eq!(changed["campaigns"][0]["ceiling_cents_per_hour"], 300);

        // Adding credit moves the customer's own credit into the pot, once per operation.
        let operation = browser.operation().await;
        let body = json!({"session_id": session, "amount_cents": 100,
            "consents_to_host_spending": true, "operation": operation});
        let (status, added) = post(&mut browser, "/app/api/funding/allocate", body.clone()).await;
        assert_eq!(status, StatusCode::OK, "{added}");
        assert_eq!(
            added["campaigns"][0]["session"]["pot_available_micro_dollars"],
            pot_before + 1_000_000
        );
        let (status, repeated) =
            post(&mut browser, "/app/api/funding/allocate", body.clone()).await;
        assert_eq!(status, StatusCode::OK, "{repeated}");
        assert_eq!(
            repeated["campaigns"][0]["session"]["pot_available_micro_dollars"],
            pot_before + 1_000_000,
            "a replayed operation adds nothing"
        );
        // The same operation for another amount is a conflict, not a success.
        let (status, conflict) = post(
            &mut browser,
            "/app/api/funding/allocate",
            json!({"session_id": session, "amount_cents": 200,
                "consents_to_host_spending": true, "operation": operation}),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{conflict}");
        assert_eq!(conflict["reason"], "operation_reused");
        let operation = browser.operation().await;
        let (status, too_much) = post(
            &mut browser,
            "/app/api/funding/allocate",
            json!({"session_id": session, "amount_cents": 9_000_000,
                "consents_to_host_spending": true, "operation": operation}),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{too_much}");
        assert_eq!(too_much["refusal"], "amount_out_of_range");
        // A member who has left the campaign cannot add credit to its table.
        db(fixture)
            .await
            .client
            .execute("UPDATE campaigns.campaign_member SET status = 'left'", &[])
            .await
            .unwrap();
        let operation = browser.operation().await;
        let (status, gone) = post(
            &mut browser,
            "/app/api/funding/allocate",
            json!({"session_id": session, "amount_cents": 100,
                "consents_to_host_spending": true, "operation": operation}),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{gone}");
        // The table is no longer one this member can add to, yet a retry of the request that did
        // add credit still gets its original answer; a changed request does not.
        let (status, replayed) =
            post(&mut browser, "/app/api/funding/allocate", body.clone()).await;
        assert_eq!(status, StatusCode::OK, "{replayed}");
        let mut changed_amount = body.clone();
        changed_amount["amount_cents"] = json!(300);
        let (status, different) =
            post(&mut browser, "/app/api/funding/allocate", changed_amount).await;
        assert_eq!(status, StatusCode::CONFLICT, "{different}");
        drop(browser);
        hosted.shutdown().await;
    })
    .await;
}

#[tokio::test]
async fn assets_are_listed_only_while_the_account_is_in_their_audience() {
    with_fixture(async |fixture| {
        let hosted = Hosted::open(fixture.config()).await.unwrap();
        let mut browser = Browser::new(hosted.router());
        browser.verified(fixture).await;
        let campaign = create_bound_campaign(&mut browser).await;
        let campaign_id = df_types::CampaignId::from_hex(&campaign).unwrap();
        let connection = db(fixture).await;
        let owner: Vec<u8> = connection
            .client
            .query_one(
                "SELECT account_id FROM campaigns.campaign_member WHERE campaign_id = $1",
                &[&campaign_id.as_bytes().as_slice()],
            )
            .await
            .unwrap()
            .get(0);
        let member: Vec<u8> = connection
            .client
            .query_one(
                "SELECT member_id FROM campaigns.campaign_member WHERE campaign_id = $1",
                &[&campaign_id.as_bytes().as_slice()],
            )
            .await
            .unwrap()
            .get(0);
        let someone_else = vec![0x44_u8; 16];
        let asset = vec![0x31_u8; 16];
        // The originator's picture, shown to the whole table.
        connection
            .client
            .execute(
                "INSERT INTO media.asset (asset_id, kind, provenance, charge_scope_kind, \
                 charge_scope_id, origin_account, campaign_id, audience_kind, audience_campaign, \
                 dedupe_scope, state, attempt, mime, byte_length, sha256, winning_writes, \
                 retention_class, ready_at_ms, created_at_ms, updated_at_ms) \
                 VALUES ($1, 'image', 'generated', 'campaign', $3, $2, $3, 'campaign_shared', $3, \
                 $3, 'ready', $4, 'image/png', 2048, $5, ARRAY[$4::bytea], 'campaign_media', \
                 5, 5, 5)",
                &[
                    &asset,
                    &owner,
                    &campaign_id.as_bytes().as_slice(),
                    &vec![0x32_u8; 16],
                    &vec![0x33_u8; 32],
                ],
            )
            .await
            .unwrap();
        let listed = |browser: &mut Browser| {
            let path = "/app/api/assets".to_owned();
            let mut browser = browser.clone();
            async move { get(&mut browser, &path).await }
        };
        let shown = listed(&mut browser).await;
        assert_eq!(shown["total"], 1, "{shown}");
        assert_eq!(shown["assets"][0]["campaign_id"], campaign);

        // Narrowed to one other person: the originator is no longer in the audience.
        connection
            .client
            .execute(
                "UPDATE media.asset SET audience_kind = 'owner_private', \
                 audience_campaign = NULL, audience_account = $2 WHERE asset_id = $1",
                &[&asset, &someone_else],
            )
            .await
            .unwrap();
        let hidden = listed(&mut browser).await;
        assert_eq!(
            (hidden["total"].clone(), hidden["assets"].clone()),
            (json!(0), json!([]))
        );

        // Shown to exactly some other members of the campaign.
        connection
            .client
            .execute(
                "UPDATE media.asset SET audience_kind = 'members', audience_campaign = $2, \
                 audience_account = NULL, audience_members = ARRAY[$3::bytea] WHERE asset_id = $1",
                &[
                    &asset,
                    &campaign_id.as_bytes().as_slice(),
                    &vec![0x55_u8; 16],
                ],
            )
            .await
            .unwrap();
        assert_eq!(listed(&mut browser).await["total"], 0);
        // ...and then to the originator's own member.
        connection
            .client
            .execute(
                "UPDATE media.asset SET audience_members = ARRAY[$2::bytea] WHERE asset_id = $1",
                &[&asset, &member],
            )
            .await
            .unwrap();
        assert_eq!(listed(&mut browser).await["total"], 1);
        // The host's own notes follow the host role.
        connection
            .client
            .execute(
                "UPDATE media.asset SET audience_kind = 'host', audience_members = NULL \
                 WHERE asset_id = $1",
                &[&asset],
            )
            .await
            .unwrap();
        assert_eq!(listed(&mut browser).await["total"], 1);
        // Nobody may see a withheld asset, the originator included.
        connection
            .client
            .execute(
                "UPDATE media.asset SET audience_kind = 'withheld', audience_campaign = NULL \
                 WHERE asset_id = $1",
                &[&asset],
            )
            .await
            .unwrap();
        assert_eq!(listed(&mut browser).await["total"], 0);

        // Back to the table, then the originator leaves the campaign: the asset leaves their list.
        connection
            .client
            .execute(
                "UPDATE media.asset SET audience_kind = 'campaign_shared', audience_campaign = $2 \
                 WHERE asset_id = $1",
                &[&asset, &campaign_id.as_bytes().as_slice()],
            )
            .await
            .unwrap();
        assert_eq!(listed(&mut browser).await["total"], 1);
        connection
            .client
            .execute("UPDATE campaigns.campaign_member SET status = 'left'", &[])
            .await
            .unwrap();
        let gone = listed(&mut browser).await;
        assert_eq!(
            (gone["total"].clone(), gone["assets"].clone()),
            (json!(0), json!([]))
        );
        // A cursor that is not an asset id is not a page.
        let (status, _) = browser
            .request("GET", "/app/api/assets?cursor=5.abcd", Value::Null)
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        drop(connection);
        drop(browser);
        hosted.shutdown().await;
    })
    .await;
}

#[tokio::test]
async fn a_data_export_is_admitted_once_prepared_and_downloaded_with_every_section() {
    with_fixture(async |fixture| {
        let hosted = Hosted::open(fixture.config()).await.unwrap();
        // A customer who has played: the copy takes what their own audience may read from each
        // campaign (their membership and the session they played), and is delivered once prepared.
        let mut player = Browser::new(hosted.router());
        player.verified_as(fixture, "played@example.test").await;
        let campaign = create_bound_campaign(&mut player).await;
        let campaign_id = df_types::CampaignId::from_hex(&campaign).unwrap();
        play_and_end_one_session(fixture, campaign_id).await;
        let operation = player.operation().await;
        let (status, requested) = post(
            &mut player,
            "/app/api/settings/export",
            json!({"password": PASSWORD, "operation": operation}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{requested}");
        assert_eq!(requested["status"], "ready", "{requested}");
        let operation = player.operation().await;
        let (status, taken) = post(
            &mut player,
            "/app/api/settings/export/download",
            json!({"password": PASSWORD, "operation": operation}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{taken}");
        let document: Value = serde_json::from_str(taken["document"].as_str().unwrap()).unwrap();
        let excerpts = document["campaign_excerpts"].as_array().unwrap();
        assert_eq!(excerpts.len(), 1, "{excerpts:?}");
        assert_eq!(excerpts[0]["campaign_id"], campaign);
        let entries = excerpts[0]["entries"].as_array().unwrap();
        assert!(
            entries
                .iter()
                .any(|entry| entry["entry_id"].as_str().unwrap().starts_with("session-")),
            "the session the account played in: {entries:?}"
        );

        // A campaign whose deletion is pending leaves the copy entirely (its header and its
        // events alike) and never makes the copy unreadable.
        let connection = db(fixture).await;
        connection
            .client
            .execute(
                "UPDATE campaigns.campaign SET status = 'deleting' WHERE campaign_id = $1",
                &[&campaign_id.as_bytes().as_slice()],
            )
            .await
            .unwrap();
        let account: Vec<u8> = connection
            .client
            .query_one(
                "SELECT account_id FROM accounts.account WHERE email_normalized = $1",
                &[&"played@example.test"],
            )
            .await
            .unwrap()
            .get(0);
        let account = df_types::AccountId::from_bytes(&account).unwrap();
        use df_portal::app_api::ports::AccountExtrasPort as _;
        let preparer = preparer_with_readers(fixture).await;
        let after_deletion = preparer
            .campaign_excerpts(account, page(10))
            .await
            .expect("a pending deletion does not poison the copy");
        assert!(after_deletion.records.is_empty(), "{after_deletion:?}");
        assert!(preparer.prepare_waiting().await.is_ok());

        // A customer with no campaign: every section can be read, and the copy is complete.
        let mut browser = Browser::new(hosted.router());
        browser.verified_as(fixture, "solo@example.test").await;
        browser.top_up().await;
        let connection = db(fixture).await;
        let owner: Vec<u8> = connection
            .client
            .query_one(
                "SELECT account_id FROM accounts.account WHERE email_normalized = $1",
                &[&"solo@example.test"],
            )
            .await
            .unwrap()
            .get(0);
        // 120 generated pictures (assets, not uploads), 3 uploads, and one character template of
        // the account and one of someone else's.
        connection
            .client
            .execute(
                "INSERT INTO media.asset (asset_id, kind, provenance, charge_scope_kind, \
                 charge_scope_id, origin_account, audience_kind, audience_account, dedupe_scope, \
                 state, attempt, mime, byte_length, sha256, winning_writes, retention_class, \
                 ready_at_ms, created_at_ms, updated_at_ms) \
                 SELECT decode(lpad(to_hex(g), 32, '0'), 'hex'), 'image', \
                 CASE WHEN g <= 3 THEN 'uploaded' ELSE 'generated' END, 'account', \
                 $1, $1, 'owner_private', $1, $1, 'ready', $2, 'image/png', 10, $3, \
                 ARRAY[$2::bytea], 'personal', 5, g, g FROM generate_series(1, 120) g",
                &[&owner, &vec![0x32_u8; 16], &vec![0x33_u8; 32]],
            )
            .await
            .unwrap();
        connection
            .client
            .batch_execute("SET session_replication_role = replica")
            .await
            .unwrap();
        connection
            .client
            .execute(
                "INSERT INTO media.upload (upload_id, asset_id, account_id, purpose, \
                 declared_mime, declared_bytes, declared_sha256, attempt, object_key, \
                 ticket_expires_ms, attests_rights, depicts_real_person) \
                 SELECT decode(lpad(to_hex(g + 1000), 32, '0'), 'hex'), \
                 decode(lpad(to_hex(g), 32, '0'), 'hex'), $1, 'portrait', 'image/png', 10, $2, \
                 $3, 'k', 9, true, false FROM generate_series(1, 3) g",
                &[&owner, &vec![0x33_u8; 32], &vec![0x32_u8; 16]],
            )
            .await
            .unwrap();
        for (template, account, record) in [
            (
                vec![0x71_u8; 16],
                owner.clone(),
                "{\"name\":\"Brindle\",\"species\":\"gnome\"}",
            ),
            (
                vec![0x72_u8; 16],
                vec![0x44_u8; 16],
                "{\"name\":\"Someone else\"}",
            ),
        ] {
            connection
                .client
                .execute(
                    "INSERT INTO library.character_template (template_id, account_id, \
                     current_revision, created_at_ms) VALUES ($1, $2, 1, 1000)",
                    &[&template, &account],
                )
                .await
                .unwrap();
            connection
                .client
                .execute(
                    "INSERT INTO library.template_revision (template_id, revision, \
                     identity_record, identity_digest, rules_version, content_version, \
                     provenance, created_at_ms) \
                     VALUES ($1, 1, convert_to($3, 'UTF8'), $2, 'srd-5.2.1', 'c1', 'created', \
                     1000)",
                    &[&template, &vec![0x01_u8; 32], &record],
                )
                .await
                .unwrap();
        }
        connection
            .client
            .batch_execute("SET session_replication_role = origin")
            .await
            .unwrap();

        // Nothing requested: not ready, and nothing to download.
        assert_eq!(
            get(&mut browser, "/app/api/settings").await["export_status"],
            "not_requested"
        );
        let operation = browser.operation().await;
        let (status, early) = post(
            &mut browser,
            "/app/api/settings/export/download",
            json!({"password": PASSWORD, "operation": operation}),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{early}");

        // Two tabs ask at once: one job and one spend, the same answer to both.
        let (first, second) = (browser.operation().await, browser.operation().await);
        let mut tab = browser.clone();
        let (left, right) = tokio::join!(
            post(
                &mut browser,
                "/app/api/settings/export",
                json!({"password": PASSWORD, "operation": first})
            ),
            post(
                &mut tab,
                "/app/api/settings/export",
                json!({"password": PASSWORD, "operation": second})
            ),
        );
        assert_eq!(left.0, StatusCode::OK, "{}", left.1);
        assert_eq!(right.0, StatusCode::OK, "{}", right.1);
        assert_eq!(left.1["requested_at_ms"], right.1["requested_at_ms"]);
        let count = async |table: &str| -> i64 {
            connection
                .client
                .query_one(
                    &format!("SELECT count(*) FROM hosted.{table} WHERE account_id = $1"),
                    &[&owner],
                )
                .await
                .unwrap()
                .get(0)
        };
        assert_eq!(count("data_export_request").await, 1);
        assert_eq!(count("data_action").await, 1, "one request, one spend");
        assert_eq!(left.1["status"], "ready");
        assert_eq!(
            get(&mut browser, "/app/api/settings").await["export_status"],
            "ready"
        );
        // A job that is not prepared is not ready, and reading its status does not prepare it;
        // asking again (the job exists, nothing is spent) prepares it.
        connection
            .client
            .execute(
                "UPDATE hosted.data_export_request SET prepared_at_ms = NULL",
                &[],
            )
            .await
            .unwrap();
        assert_eq!(
            get(&mut browser, "/app/api/settings").await["export_status"],
            "requested"
        );
        // Asking again answers the job as it is and spends nothing; the preparer, which runs
        // regularly in the service, prepares it.
        let operation = browser.operation().await;
        let (status, again) = post(
            &mut browser,
            "/app/api/settings/export",
            json!({"password": PASSWORD, "operation": operation}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{again}");
        assert_eq!(again["status"], "requested");
        assert_eq!(count("data_action").await, 1, "asking again spends nothing");
        let preparer = preparer_with_readers(fixture).await;
        assert!(preparer.prepare_waiting().await.unwrap() >= 1);
        assert_eq!(preparer.prepare_waiting().await.unwrap(), 0);
        assert_eq!(
            get(&mut browser, "/app/api/settings").await["export_status"],
            "ready"
        );

        // The download carries every section, complete, and spends one more action.
        let operation = browser.operation().await;
        let (status, downloaded) = post(
            &mut browser,
            "/app/api/settings/export/download",
            json!({"password": PASSWORD, "operation": operation}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{downloaded}");
        assert_eq!(count("data_action").await, 2);
        let document: Value =
            serde_json::from_str(downloaded["document"].as_str().unwrap()).unwrap();
        let templates = document["character_templates"].as_array().unwrap();
        assert_eq!(templates.len(), 1, "only the account's own template");
        assert_eq!(templates[0]["template_id"], "71".repeat(16));
        assert_eq!(templates[0]["name"], "Brindle");
        assert!(
            templates[0]["details"]
                .as_str()
                .unwrap()
                .contains("\"species\":\"gnome\"")
        );
        assert_eq!(document["campaign_excerpts"], json!([]));
        let statements = document["usage_statements"].as_array().unwrap();
        assert!(statements.len() >= 2, "{statements:?}");
        assert_eq!(document["uploads"].as_array().unwrap().len(), 3);
        assert_eq!(
            document["generated_media"].as_array().unwrap().len(),
            117,
            "uploads and generated media are kept apart"
        );

        // The allowance runs out: a further download is refused, and a job asked for after the
        // allowance is used up is neither recorded nor charged.
        let operation = browser.operation().await;
        let (status, _) = post(
            &mut browser,
            "/app/api/settings/export/download",
            json!({"password": PASSWORD, "operation": operation}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(count("data_action").await, 3);
        let operation = browser.operation().await;
        let (status, refused) = post(
            &mut browser,
            "/app/api/settings/export/download",
            json!({"password": PASSWORD, "operation": operation}),
        )
        .await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{refused}");
        assert_eq!(
            count("data_action").await,
            3,
            "a refused download spends nothing"
        );
        connection
            .client
            .execute("DELETE FROM hosted.data_export_request", &[])
            .await
            .unwrap();
        let operation = browser.operation().await;
        let (status, throttled) = post(
            &mut browser,
            "/app/api/settings/export",
            json!({"password": PASSWORD, "operation": operation}),
        )
        .await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{throttled}");
        assert_eq!(
            count("data_export_request").await,
            0,
            "a refused request leaves no job"
        );
        assert_eq!(count("data_action").await, 3);
        drop(connection);
        drop(tab);
        drop(player);
        drop(browser);
        hosted.shutdown().await;
    })
    .await;
}

/// The roles `deploy/demo/provision-portal-db.sh` creates, made the same way (cluster-wide, so one
/// migration at a time, as the other fixtures do).
async fn provision_portal_roles() {
    let admin = Connection::open(
        &"host=127.0.0.1 port=55911 user=postgres dbname=postgres"
            .parse()
            .unwrap(),
        &df_persistence::postgres_tls::PostgresTransport::PlaintextLoopbackOnly,
    )
    .await
    .unwrap();
    // The roles are made once with the attributes provisioning gives them and never altered here:
    // changing a role the other tests are using at the same moment is what PostgreSQL refuses.
    for attempt in 0..6 {
        let made = admin
            .client
            .batch_execute(
                "SELECT pg_advisory_lock(7000021); \
                 DO $$ BEGIN \
                   IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'df_portal_owner') THEN \
                     CREATE ROLE df_portal_owner NOLOGIN; END IF; \
                   IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'df_portal_migrator') \
                   THEN \
                     CREATE ROLE df_portal_migrator LOGIN; END IF; \
                   IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'df_portal_runtime') THEN \
                     CREATE ROLE df_portal_runtime LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE \
                       NOREPLICATION NOBYPASSRLS; END IF; \
                 END $$; \
                 SELECT pg_advisory_unlock(7000021)",
            )
            .await;
        match made {
            Ok(()) => return,
            Err(error) if attempt < 5 => {
                let _ = error;
                let _ = admin
                    .client
                    .batch_execute("SELECT pg_advisory_unlock_all()")
                    .await;
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            }
            Err(error) => panic!("provisioning the roles: {error:?}"),
        }
    }
}

/// The grants provisioning gives the runtime login on a database whose objects migrations made
/// (the script's database step, run again after a migration, as its header says).
const PORTAL_RUNTIME_GRANTS: &str = "DO $$ DECLARE v_schema text; BEGIN \
    FOREACH v_schema IN ARRAY ARRAY['accounts', 'campaigns', 'finance', 'hosted'] LOOP \
      EXECUTE format('GRANT USAGE ON SCHEMA %I TO df_portal_runtime', v_schema); \
      EXECUTE format('GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA %I \
                      TO df_portal_runtime', v_schema); \
      EXECUTE format('GRANT USAGE, SELECT, UPDATE ON ALL SEQUENCES IN SCHEMA %I \
                      TO df_portal_runtime', v_schema); \
      EXECUTE format('GRANT EXECUTE ON ALL FUNCTIONS IN SCHEMA %I \
                      TO df_portal_runtime', v_schema); \
    END LOOP; \
    GRANT USAGE ON SCHEMA media TO df_portal_runtime; \
    GRANT SELECT ON ALL TABLES IN SCHEMA media TO df_portal_runtime; \
    GRANT USAGE ON SCHEMA library TO df_portal_runtime; \
    GRANT SELECT ON ALL TABLES IN SCHEMA library TO df_portal_runtime; \
  END $$";

#[tokio::test]
async fn the_account_reads_work_for_the_provisioned_runtime_login() {
    use df_finance::{
        customer_reads::{AllocateError, StatementFilter},
        fakes::{FakeFence, FakeMedia, FakeMembers, SeededIds, SystemClock},
        ports::{FenceVerdict, MediaVerdict},
        service::{FinanceConfig, FinanceService},
    };
    provision_portal_roles().await;
    with_fixture(async |fixture| {
        let hosted = Hosted::open(fixture.config()).await.unwrap();
        let mut browser = Browser::new(hosted.router());
        browser.verified(fixture).await;
        browser.top_up().await;
        let campaign = create_bound_campaign(&mut browser).await;
        let campaign_id = df_types::CampaignId::from_hex(&campaign).unwrap();
        play_and_end_one_session(fixture, campaign_id).await;
        let admin = db(fixture).await;
        let owner: Vec<u8> = admin
            .client
            .query_one(
                "SELECT account_id FROM campaigns.campaign_member WHERE campaign_id = $1",
                &[&campaign_id.as_bytes().as_slice()],
            )
            .await
            .unwrap()
            .get(0);
        let account = df_types::AccountId::from_bytes(&owner).unwrap();
        // A picture of the account's own, an upload of it, and a library template.
        admin
            .client
            .execute(
                "INSERT INTO media.asset (asset_id, kind, provenance, charge_scope_kind, \
                 charge_scope_id, origin_account, audience_kind, audience_account, dedupe_scope, \
                 state, attempt, mime, byte_length, sha256, winning_writes, retention_class, \
                 ready_at_ms, created_at_ms, updated_at_ms) \
                 VALUES ($1, 'image', 'uploaded', 'account', $2, $2, 'owner_private', $2, $2, \
                 'ready', $3, 'image/png', 10, $4, ARRAY[$3::bytea], 'personal', 5, 5, 5)",
                &[
                    &vec![0x61_u8; 16],
                    &owner,
                    &vec![0x62_u8; 16],
                    &vec![0x63_u8; 32],
                ],
            )
            .await
            .unwrap();
        admin
            .client
            .batch_execute("SET session_replication_role = replica")
            .await
            .unwrap();
        admin
            .client
            .execute(
                "INSERT INTO media.upload (upload_id, asset_id, account_id, purpose, \
                 declared_mime, declared_bytes, declared_sha256, attempt, object_key, \
                 ticket_expires_ms, attests_rights, depicts_real_person) \
                 VALUES ($1, $2, $3, 'portrait', 'image/png', 10, $4, $5, 'k', 9, true, false)",
                &[
                    &vec![0x64_u8; 16],
                    &vec![0x61_u8; 16],
                    &owner,
                    &vec![0x63_u8; 32],
                    &vec![0x62_u8; 16],
                ],
            )
            .await
            .unwrap();
        admin
            .client
            .execute(
                "INSERT INTO library.character_template (template_id, account_id, \
                 current_revision, created_at_ms) VALUES ($1, $2, 1, 1000)",
                &[&vec![0x71_u8; 16], &owner],
            )
            .await
            .unwrap();
        admin
            .client
            .execute(
                "INSERT INTO library.template_revision (template_id, revision, identity_record, \
                 identity_digest, rules_version, content_version, provenance, created_at_ms) \
                 VALUES ($1, 1, convert_to('{\"name\":\"Brindle\"}', 'UTF8'), $2, 'srd-5.2.1', \
                 'c1', 'created', 1000)",
                &[&vec![0x71_u8; 16], &vec![0x01_u8; 32]],
            )
            .await
            .unwrap();
        admin
            .client
            .batch_execute("SET session_replication_role = origin")
            .await
            .unwrap();
        admin
            .client
            .batch_execute(PORTAL_RUNTIME_GRANTS)
            .await
            .unwrap();

        // From here on, only the runtime login.
        let runtime_url: tokio_postgres::Config = format!(
            "host=127.0.0.1 port=55911 user=df_portal_runtime dbname={}",
            fixture.database
        )
        .parse()
        .unwrap();
        let transport = df_persistence::postgres_tls::PostgresTransport::PlaintextLoopbackOnly;
        let open = async || Connection::open(&runtime_url, &transport).await.unwrap();

        use df_portal::app_api::ports::{
            AccountExtrasPort, AssetsPort, DownloadAdmission, ExportAdmission,
            MAXIMUM_DOWNLOAD_REPLAYS,
        };
        let sessions = crate::campaign_sessions::Sessions::new(open().await);
        let played = sessions.played_sessions(account, None, 10).await.unwrap();
        assert_eq!(
            played.len(),
            1,
            "history is readable: the table-session read is a definer"
        );
        assert!(played[0].ended_at_ms.is_some());
        let campaigns = sessions
            .funding_campaigns(account, 10, None, None)
            .await
            .unwrap();
        assert_eq!(campaigns.len(), 1);
        assert!(campaigns[0].is_host && campaigns[0].live_session.is_none());

        let extras = crate::account_records::Extras::new(open().await);
        let templates = extras.character_templates(account, page(10)).await.unwrap();
        assert_eq!(templates.records.len(), 1, "the library is readable");
        assert_eq!(templates.records[0].name, "Brindle");
        assert_eq!(templates.next_cursor, None);
        let uploads = extras.owned_uploads(account, page(10)).await.unwrap();
        assert_eq!(uploads.records.len(), 1);
        let excerpts = extras.campaign_excerpts(account, page(10)).await.unwrap();
        assert_eq!(excerpts.records.len(), 1, "the campaign the account hosts");
        let quota = df_customer::DataQuota {
            limit: 3,
            window_ms: 86_400_000,
        };
        assert_eq!(extras.export_allowance(account, quota).await.unwrap(), 3);
        let operation = df_types::OperationId::from_bytes(&[0x81; 16]).unwrap();
        assert!(matches!(
            extras
                .admit_export_request(account, operation, quota)
                .await
                .unwrap(),
            ExportAdmission::Created(_)
        ));
        let download = df_types::OperationId::from_bytes(&[0x83; 16]).unwrap();
        let DownloadAdmission::Reserved(reservation) = extras
            .admit_export_download(account, download, quota)
            .await
            .unwrap()
        else {
            panic!("the allowance had room");
        };
        assert_eq!(extras.export_allowance(account, quota).await.unwrap(), 1);
        // While the first request is still preparing its copy, a repeat is told so.
        assert_eq!(
            extras
                .admit_export_download(account, download, quota)
                .await
                .unwrap(),
            DownloadAdmission::InProgress
        );
        extras
            .confirm_export_download(account, &reservation)
            .await
            .unwrap();
        assert!(
            extras
                .export_download_held(account, download)
                .await
                .unwrap()
        );
        // A repeat of the operation is served again without spending, at most twice.
        // Admission does not count a repeat; confirming its delivery does.
        for _ in 0..MAXIMUM_DOWNLOAD_REPLAYS {
            assert_eq!(
                extras
                    .admit_export_download(account, download, quota)
                    .await
                    .unwrap(),
                DownloadAdmission::Replayed(reservation.clone())
            );
            extras
                .confirm_export_download(account, &reservation)
                .await
                .unwrap();
        }
        assert_eq!(
            extras
                .admit_export_download(account, download, quota)
                .await
                .unwrap(),
            DownloadAdmission::QuotaExhausted
        );
        assert_eq!(
            extras.confirm_export_download(account, &reservation).await,
            Err(df_portal::app_api::ports::PortError::Throttled)
        );
        let missing = df_portal::app_api::ports::ExportReservation {
            id: "999999".to_owned(),
        };
        assert_eq!(
            extras.confirm_export_download(account, &missing).await,
            Err(df_portal::app_api::ports::PortError::NotFound)
        );
        assert_eq!(extras.export_allowance(account, quota).await.unwrap(), 1);
        // A delivered reservation is never given back.
        extras
            .release_export_download(account, &reservation)
            .await
            .unwrap();
        assert_eq!(extras.export_allowance(account, quota).await.unwrap(), 1);
        // The slot an unconfirmed reservation took is given back by that reservation only: once,
        // and never another's.
        let second = df_types::OperationId::from_bytes(&[0x84; 16]).unwrap();
        let DownloadAdmission::Reserved(pending) = extras
            .admit_export_download(account, second, quota)
            .await
            .unwrap()
        else {
            panic!("the allowance had room");
        };
        assert_eq!(extras.export_allowance(account, quota).await.unwrap(), 0);
        let other = df_portal::app_api::ports::ExportReservation {
            id: "999999".to_owned(),
        };
        extras
            .release_export_download(account, &other)
            .await
            .unwrap();
        assert_eq!(extras.export_allowance(account, quota).await.unwrap(), 0);
        extras
            .release_export_download(account, &pending)
            .await
            .unwrap();
        assert_eq!(extras.export_allowance(account, quota).await.unwrap(), 1);
        extras
            .release_export_download(account, &pending)
            .await
            .unwrap();
        assert_eq!(extras.export_allowance(account, quota).await.unwrap(), 1);
        extras
            .save_preferences(
                account,
                df_account_app::wire::EmailPreferences {
                    product_news: true,
                    session_reminders: true,
                    transactional_always_on: true,
                },
                df_types::OperationId::from_bytes(&[0x82; 16]).unwrap(),
            )
            .await
            .unwrap();

        let assets = crate::account_records::Assets::new(open().await);
        assert_eq!(
            assets.list(account, None, None, None).await.unwrap().total,
            0,
            "an upload is not generated media"
        );

        let ledger = open().await;
        let (client, _driver) = (ledger.client, ledger.driver);
        let mut service = FinanceService::new(
            client,
            FakeFence::new(FenceVerdict::Current),
            FakeMedia::new(MediaVerdict::Admitted),
            FakeMembers::new(vec![]),
            Box::new(SystemClock),
            Box::new(SeededIds::new(7)),
            FinanceConfig::default(),
        );
        let payer = df_commerce::finance_ids::PayerId::from_array(*account.as_bytes());
        let page = service
            .statement_page(payer, StatementFilter::All, &[], None, 50)
            .await
            .unwrap();
        assert!(
            page.rows.len() >= 2,
            "the ledger is readable: {:?}",
            page.rows
        );
        assert!(service.published_presets().await.unwrap().is_some());
        // The membership check runs as a definer: an unknown table is refused as such, not as a
        // permission failure.
        assert_eq!(
            service
                .allocate_at_session_policy(
                    payer,
                    df_commerce::finance_ids::SessionKey::from_array([0x91; 16]),
                    df_commerce::finance_ids::OperationKey::from_array([0x92; 16]),
                    1,
                )
                .await,
            Err(AllocateError::SessionNotOpen)
        );
        drop(service);
        drop(admin);
        drop(browser);
        hosted.shutdown().await;
    })
    .await;
}

#[tokio::test]
async fn the_table_lifecycle_works_for_the_provisioned_runtime_login() {
    use df_campaign::lobby_state::SeatedMember;
    use df_campaign::store::{SessionDirectory, SessionPhase};
    provision_portal_roles().await;
    with_fixture(async |fixture| {
        // The first start migrates as the migrator and makes an account; provisioning's grants
        // are then given on what it made, as its header says a re-run does.
        let first = Hosted::open(fixture.config()).await.unwrap();
        let mut browser = Browser::new(first.router());
        browser.verified(fixture).await;
        drop(browser);
        first.shutdown().await;
        db(fixture)
            .await
            .client
            .batch_execute(PORTAL_RUNTIME_GRANTS)
            .await
            .unwrap();

        // From here the service connects as the runtime login only.
        fixture.as_runtime_login.set(true);
        let hosted = Hosted::open(fixture.config()).await.unwrap();
        let mut browser = Browser::new(hosted.router());
        assert_eq!(
            browser
                .request("GET", "/app/api/session", Value::Null)
                .await
                .0,
            StatusCode::OK
        );
        let (status, signed_in) = browser
            .request(
                "POST",
                "/app/api/sign-in",
                json!({"email": "journey@example.test", "password": PASSWORD}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{signed_in}");
        // Your tables, then Open (Play now opens the lobby), then the lobby page.
        let (status, tables) = browser
            .request("GET", "/app/api/campaigns", Value::Null)
            .await;
        assert_eq!(status, StatusCode::OK, "{tables}");
        let operation = browser.operation().await;
        let (status, opened) = browser
            .request(
                "POST",
                "/app/api/campaigns/play-now",
                json!({"operation": operation, "adventure_id": "town-to-tomb"}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{opened}");
        let session = opened["lobby"]["session_id"].as_str().unwrap().to_owned();
        let campaign = opened["campaign_id"].as_str().unwrap().to_owned();
        let (status, lobby) = browser
            .request(
                "GET",
                &format!("/app/api/sessions/{session}/lobby"),
                Value::Null,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{lobby}");
        let (status, tables) = browser
            .request("GET", "/app/api/campaigns", Value::Null)
            .await;
        assert_eq!(status, StatusCode::OK, "{tables}");
        assert_eq!(
            tables["campaigns"][0]["live_session_id"], session,
            "Your tables shows the open table"
        );
        let (status, page) = browser
            .request(
                "GET",
                &format!("/app/api/sessions/{session}/game"),
                Value::Null,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{page}");

        // Start, through the session directory on a runtime-login connection, under the owner's
        // fence (the fixture stands in for the runtime owner, as the other start tests do).
        let session_id = df_types::SessionId::from_hex(&session).unwrap();
        let campaign_id = df_types::CampaignId::from_hex(&campaign).unwrap();
        let admin = db(fixture).await;
        let row = admin
            .client
            .query_one(
                "SELECT member_id, account_id FROM campaigns.campaign_member \
                 WHERE campaign_id = $1",
                &[&campaign_id.as_bytes().as_slice()],
            )
            .await
            .unwrap();
        let member = df_types::MemberId::from_bytes(&row.get::<_, Vec<u8>>(0)).unwrap();
        let account = df_types::AccountId::from_bytes(&row.get::<_, Vec<u8>>(1)).unwrap();
        admin
            .client
            .execute(
                "INSERT INTO campaigns.lobby_member (session_id, member_id, campaign_id, \
                 character_choice, character_ref, ready, updated_at_ms) \
                 VALUES ($1, $2, $3, 'template', $4, true, 1) \
                 ON CONFLICT (session_id, member_id) DO UPDATE SET ready = true",
                &[
                    &session_id.as_bytes().as_slice(),
                    &member.as_bytes().as_slice(),
                    &campaign_id.as_bytes().as_slice(),
                    &vec![12_u8; 16],
                ],
            )
            .await
            .unwrap();
        admin
            .client
            .execute(
                "INSERT INTO df_runtime.campaign_owners (tenant_id, campaign_id, \
                 recovery_epoch, claim_seq, state, placement_id, lease_until) \
                 SELECT tenant_id, campaign_id, 1, 1, 'serving', $2, \
                 clock_timestamp() + interval '1 hour' FROM campaigns.campaign \
                 WHERE campaign_id = $1",
                &[&campaign_id.as_bytes().as_slice(), &vec![13_u8; 16]],
            )
            .await
            .unwrap();
        let runtime_url: tokio_postgres::Config = format!(
            "host=127.0.0.1 port=55911 user=df_portal_runtime dbname={}",
            fixture.database
        )
        .parse()
        .unwrap();
        let sessions = crate::campaign_sessions::Sessions::new(
            Connection::open(
                &runtime_url,
                &df_persistence::postgres_tls::PostgresTransport::PlaintextLoopbackOnly,
            )
            .await
            .unwrap(),
        );
        sessions
            .start_session(session_id, campaign_id, &[SeatedMember { member, account }])
            .await
            .unwrap();
        assert_eq!(
            sessions.session(session_id).await.unwrap().unwrap().phase,
            SessionPhase::PreparingFundingOpen
        );
        // Only what the lifecycle needs is open to the login: it cannot write the owner rows.
        let denied = Connection::open(
            &runtime_url,
            &df_persistence::postgres_tls::PostgresTransport::PlaintextLoopbackOnly,
        )
        .await
        .unwrap();
        assert!(
            denied
                .client
                .execute(
                    "UPDATE df_runtime.campaign_owners SET state = 'released'",
                    &[]
                )
                .await
                .is_err()
        );
        drop(sessions);
        drop(denied);
        drop(admin);
        drop(browser);
        hosted.shutdown().await;
    })
    .await;
}
