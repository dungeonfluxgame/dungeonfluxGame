//! The preview's seed data: three verified accounts made through the real account service, and a
//! world for them in the fake ports (credit, a hosted campaign with a lobby, statement lines, an
//! invitation, a dispute, reconciliation differences, providers and review items).

use std::{io, time::Duration};

use df_account_app::wire::{
    AssetHoldState, AssetKind, AssetRow, PlaySessionRow, ProviderHealth, Quantity,
    ReconciliationKind, ReviewFlag, StatementCategory, TableFundingCommandRow, TableHealth,
    TablePlacementRow,
};
use df_account_app::wire_campaign::{CampaignRole, InvitationKind};
use df_customer::{
    AccountStore, Client, CustomerService, DevOutbox, DeviceLabel, EmailSender, LoginOutcome,
    SignupForm, SignupOutcome, VerifyWithPasswordOutcome,
};
use df_portal::app_api::{
    fakes::{FakePorts, SeededTable},
    ports::{Actor, CampaignDirectory, FinancePort},
};
use df_types::{AccountId, SessionId};

pub const CUSTOMER_EMAIL: &str = "cam@example.test";
pub const OPERATOR_EMAIL: &str = "ops@example.test";
/// A staff member who has not set up two-step sign-in yet (the set-up link is printed).
pub const NEW_STAFF_EMAIL: &str = "new-staff@example.test";
pub const HOST_EMAIL: &str = "robin@example.test";
pub const DEV_CUSTOMER_EMAIL: &str = "dev@example.test";
pub const DEV_OPERATOR_EMAIL: &str = "dev-admin@example.test";

pub struct Seeded {
    /// The once-shown link to Robin's campaign, for a signed-in Cam to open.
    pub invitation_link: String,
    pub room_code: Option<String>,
    /// The new staff member's once-shown set-up link token.
    pub staff_enrolment: Option<String>,
}

fn failed(what: &str) -> io::Error {
    io::Error::other(format!("seed failed: {what}"))
}

fn client() -> Client {
    Client {
        ip: None,
        device: DeviceLabel::Desktop,
    }
}

/// The verification token mailed to `email`, once the mail worker has written it.
async fn mailed_token(outbox: &DevOutbox, email: &str) -> io::Result<String> {
    for _ in 0..100 {
        for entry in outbox.index().await? {
            let Some(text) = outbox.message(entry.sequence).await? else {
                continue;
            };
            let is_verification = text.contains("X-DungeonFlux-Purpose: verify_email")
                && text.contains(&format!("To: {email}\n"));
            if let (true, Some((_, rest))) = (is_verification, text.split_once("#token=")) {
                return Ok(rest.chars().take_while(char::is_ascii_hexdigit).collect());
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Err(failed("the verification mail never arrived"))
}

async fn verified_account<S: AccountStore, M: EmailSender>(
    service: &CustomerService<S, M>,
    outbox: &DevOutbox,
    email: &str,
    password: &str,
) -> io::Result<AccountId> {
    let operation = service
        .new_operation()
        .map_err(|_| failed("operation id"))?;
    let signup = service
        .signup(
            SignupForm {
                email,
                password,
                operation,
                adult_attested: true,
                terms_version: df_account_app::wire::CURRENT_TERMS_VERSION.to_owned(),
            },
            client(),
        )
        .await
        .map_err(|_| failed("sign up"))?;
    if signup != SignupOutcome::CheckYourEmail {
        return Err(failed("sign up was refused"));
    }
    let token = mailed_token(outbox, email).await?;
    match service
        .verify_email_and_set_password(&token, password, password, client())
        .await
    {
        Ok(VerifyWithPasswordOutcome::Verified(_)) => {}
        _ => return Err(failed("verification")),
    }
    let LoginOutcome::SignedIn(issued) = service
        .login(email, password, client())
        .await
        .map_err(|_| failed("sign in"))?
    else {
        return Err(failed("sign in was refused"));
    };
    let caller = service
        .authenticate(&issued.token.text())
        .await
        .map_err(|_| failed("session"))?
        .ok_or_else(|| failed("session"))?;
    service
        .logout(&caller, client())
        .await
        .map_err(|_| failed("sign out"))?;
    Ok(caller.account.id)
}

fn actor(account: AccountId, name: &str) -> Actor {
    Actor {
        account,
        display_name: name.to_owned(),
        is_verified: true,
    }
}

fn seed_statement_lines(ports: &FakePorts, cam: AccountId) {
    let finance = &ports.finance;
    for index in 0..14_u64 {
        finance.seed_charge(
            cam,
            StatementCategory::TableTime,
            "The Lantern Road",
            Quantity::Seconds {
                seconds: 1_800 + index * 60,
            },
            12_000 + index * 500,
        );
    }
    finance.seed_charge(
        cam,
        StatementCategory::Narration,
        "The Lantern Road",
        Quantity::AudioTenthsOfMinute { tenths: 420 },
        180_000,
    );
    finance.seed_charge(
        cam,
        StatementCategory::SceneImage,
        "The Lantern Road",
        Quantity::Images { count: 6 },
        240_000,
    );
    finance.seed_charge(
        cam,
        StatementCategory::Portrait,
        "Moonfall Keep",
        Quantity::Images { count: 2 },
        90_000,
    );
    finance.seed_charge(
        cam,
        StatementCategory::Music,
        "The Lantern Road",
        Quantity::Seconds { seconds: 600 },
        45_000,
    );
}

const DAY_MS: u64 = 24 * 60 * 60 * 1000;

/// The thumbnail and media paths the preview serves for a seeded asset id, from `media.json`: the
/// preview's own config, so no path is written in code and a new asset is a new entry.
fn preview_media(asset_id: &str) -> (Option<String>, Option<String>) {
    let manifest: serde_json::Value = serde_json::from_str(include_str!("media.json"))
        .expect("the preview media manifest is valid JSON");
    let entry = &manifest["assets"][asset_id];
    let path = |name: &str| entry[name].as_str().map(str::to_owned);
    (path("thumbnail"), path("media"))
}

fn hex_id(bytes: &[u8; 16]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Dated funding history (three months, two campaigns, one refund), play sessions and
/// generated assets of every kind for one account.
pub fn seed_history(ports: &FakePorts, account: AccountId, lantern: &str, moonfall: &str) {
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as u64);
    let finance = &ports.finance;
    finance.seed_credit_at(
        account,
        now_ms - 70 * DAY_MS,
        StatementCategory::Purchase,
        20_000_000,
    );
    finance.seed_credit_at(
        account,
        now_ms - 40 * DAY_MS,
        StatementCategory::Purchase,
        10_000_000,
    );
    finance.seed_credit_at(
        account,
        now_ms - 5 * DAY_MS,
        StatementCategory::Purchase,
        25_000_000,
    );
    finance.seed_credit_at(
        account,
        now_ms - 60 * DAY_MS,
        StatementCategory::GoodwillCredit,
        5_000_000,
    );
    finance.seed_credit_at(
        account,
        now_ms - 10 * DAY_MS,
        StatementCategory::Refund,
        2_000_000,
    );
    finance.seed_charge_at(
        account,
        now_ms - 65 * DAY_MS,
        StatementCategory::TableTime,
        "The Lantern Road",
        Quantity::Seconds { seconds: 7_200 },
        3_600_000,
    );
    finance.seed_charge_at(
        account,
        now_ms - 35 * DAY_MS,
        StatementCategory::Narration,
        "Moonfall Keep",
        Quantity::AudioTenthsOfMinute { tenths: 300 },
        2_400_000,
    );
    finance.seed_charge_at(
        account,
        now_ms - 3 * DAY_MS,
        StatementCategory::SceneImage,
        "The Lantern Road",
        Quantity::Images { count: 4 },
        1_800_000,
    );
    for (index, days_ago) in [70_u64, 45, 20, 6, 1].into_iter().enumerate() {
        let started = now_ms - days_ago * DAY_MS;
        let campaign = if index % 2 == 0 { lantern } else { moonfall };
        let name = if index % 2 == 0 {
            "The Lantern Road"
        } else {
            "Moonfall Keep"
        };
        ports.campaigns.seed_play_session(
            account,
            PlaySessionRow {
                session_id: format!("{index:032x}"),
                campaign_id: campaign.to_owned(),
                campaign_name: name.to_owned(),
                started_at_ms: started,
                ended_at_ms: Some(started + 7_200_000),
                duration_seconds: 7_200,
                players: 4,
                spent_micro_dollars: 2_000_000 + index as u64 * 250_000,
            },
        );
    }
    let kinds = [
        (AssetKind::Portrait, "asset-portrait-1", 240_000_u64),
        (AssetKind::Scene, "asset-scene-1", 1_800_000),
        (AssetKind::Music, "asset-music-1", 3_200_000),
        (AssetKind::Video, "asset-video-1", 18_000_000),
    ];
    for (index, (kind, asset_id, size)) in kinds.into_iter().enumerate() {
        let (thumbnail_url, media_url) = preview_media(asset_id);
        ports.assets.seed_asset(
            account,
            AssetRow {
                asset_id: asset_id.to_owned(),
                kind,
                campaign_id: Some(lantern.to_owned()),
                campaign_name: Some("The Lantern Road".to_owned()),
                created_at_ms: now_ms - (index as u64 + 1) * DAY_MS,
                size_bytes: size,
                thumbnail_url,
                media_url,
                hold_state: AssetHoldState::Ready,
            },
        );
    }
    ports.extras.seed_characters(
        account,
        vec![df_customer::ExportCharacter {
            template_id: "template-vell".to_owned(),
            name: "Vell the Quiet".to_owned(),
            summary: "A ranger of the marsh road.".to_owned(),
            details: "Level 3 ranger; background: guide.".to_owned(),
        }],
    );
    ports.extras.seed_uploads(
        account,
        vec![df_customer::ExportUpload {
            upload_id: "upload-portrait".to_owned(),
            kind: "Portrait".to_owned(),
            uploaded_at_ms: now_ms - 3 * DAY_MS,
            size_bytes: 240_000,
        }],
    );
    ports
        .extras
        .seed_campaign(df_portal::app_api::fakes::SeededCampaign {
            campaign_id: lantern.to_owned(),
            name: "The Lantern Road".to_owned(),
            members: vec![(account, "Host".to_owned())],
            entries: vec![df_portal::app_api::fakes::SeededEntry {
                entry_id: "session-3".to_owned(),
                at_ms: now_ms - 2 * DAY_MS,
                text: "Session 3: the crossing at dusk.".to_owned(),
                audience: df_portal::app_api::fakes::EntryAudience::Everyone,
            }],
        });
    let (held_thumbnail, held_media) = preview_media("asset-scene-held");
    ports.assets.seed_asset(
        account,
        AssetRow {
            asset_id: "asset-scene-held".to_owned(),
            kind: AssetKind::Scene,
            campaign_id: Some(moonfall.to_owned()),
            campaign_name: Some("Moonfall Keep".to_owned()),
            created_at_ms: now_ms - 2 * DAY_MS,
            size_bytes: 1_500_000,
            thumbnail_url: held_thumbnail,
            media_url: held_media,
            hold_state: AssetHoldState::Held,
        },
    );
}

async fn seed_world(ports: &FakePorts, ids: [AccountId; 3]) -> io::Result<Seeded> {
    let [cam, ops, robin] = ids;
    ports
        .finance
        .overview(cam, true)
        .await
        .map_err(|_| failed("trial"))?;
    ports.finance.credit_purchase(cam, 2_000, "seed-purchase");
    seed_statement_lines(ports, cam);
    // A real staff member: enrolled, one grant with every store capability (the roles file's
    // `admin`), and no second step yet, so the console asks for the code (`/preview/staff-code`
    // gives it).
    let everything = df_customer::operator_contract::OperatorCapabilities::new(
        df_customer::operator_contract::OperatorCapability::ALL.to_vec(),
    )
    .map_err(|_| failed("staff capabilities"))?;
    ports
        .operators
        .seed_staff(ops, everything)
        .await
        .map_err(|_| failed("staff"))?;

    let hosting = actor(cam, "Cam");
    let lantern = ports.campaigns.seed_campaign(&hosting, "The Lantern Road");
    ports
        .campaigns
        .seed_member(lantern, &actor(robin, "Robin"), CampaignRole::Player);
    // Ops is a co-host the host did not allow to start sessions: the table page offers Ops no
    // button. The labels name the three people for the placement control's observer barrier.
    ports
        .campaigns
        .seed_member(lantern, &actor(ops, "Ops"), CampaignRole::CoHost);
    ports.campaigns.set_co_hosts_can_start(lantern, false);
    ports.placement.label_account(cam, "host");
    ports.placement.label_account(robin, "player");
    ports.placement.label_account(ops, "cohost");
    let lantern_session = ports
        .campaigns
        .seed_lobby(lantern)
        .ok_or_else(|| failed("lobby"))?;
    ports
        .campaigns
        .rotate_code(&hosting, lantern)
        .await
        .map_err(|_| failed("room code"))?;
    let room_code = ports.campaigns.room_code(lantern);
    ports
        .campaigns
        .seed_join_request(lantern, &actor(ids_for_guest(), "Ivy"));

    let moonfall = ports
        .campaigns
        .seed_campaign(&actor(robin, "Robin"), "Moonfall Keep");
    let invitation_link = ports
        .campaigns
        .seed_invitation(moonfall, InvitationKind::Player)
        .ok_or_else(|| failed("invitation"))?;

    ports.finance.seed_dispute(cam, 1_500);
    ports.finance.seed_reconciliation_difference(
        ReconciliationKind::ProcessorCapture,
        "ch_test_0001",
        20_000,
    );
    ports.finance.seed_reconciliation_difference(
        ReconciliationKind::AgedReservation,
        "res_test_0042",
        5_000,
    );
    ports.finance.seed_provider(
        "voice-a",
        "Aurora Speech",
        ProviderHealth::Healthy,
        4,
        380_000,
    );
    ports.finance.seed_provider(
        "image-a",
        "Lumen Images",
        ProviderHealth::Degraded,
        61,
        1_250_000,
    );
    seed_history(
        ports,
        cam,
        &hex_id(lantern.as_bytes()),
        &hex_id(moonfall.as_bytes()),
    );
    ports
        .finance
        .seed_provider("music-a", "Tessera Music", ProviderHealth::Paused, 0, 0);
    ports.review.seed_item(
        "portrait-0001",
        "The Lantern Road",
        ReviewFlag::PossibleRealPerson,
    );
    ports.review.seed_item(
        "portrait-0002",
        "Moonfall Keep",
        ReviewFlag::ScreenUnavailable,
    );
    seed_live_tables(ports, cam, robin, lantern, lantern_session, moonfall);
    Ok(Seeded {
        invitation_link,
        room_code,
        staff_enrolment: None,
    })
}

fn seed_live_tables(
    ports: &FakePorts,
    cam: AccountId,
    robin: AccountId,
    lantern: df_types::CampaignId,
    lantern_session: SessionId,
    moonfall: df_types::CampaignId,
) {
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(1_764_000_000_000_u64, |d| d.as_millis() as u64);
    let lantern_hex = hex_id(lantern.as_bytes());
    let moonfall_hex = hex_id(moonfall.as_bytes());

    // 1. Running table (Cam's Lantern Road)
    ports.operator_tables.seed_table(SeededTable {
        session_id: lantern_session,
        campaign_id: lantern_hex.clone(),
        campaign_name: "The Lantern Road".to_owned(),
        host_account_id: cam,
        host_email: "c***@example.test".to_owned(),
        health: TableHealth::Running,
        phase: "playing".to_owned(),
        funding_state: "funded".to_owned(),
        ready_at_ms: Some(now_ms.saturating_sub(28 * 60_000)),
        last_heartbeat_ms: Some(now_ms.saturating_sub(4_000)),
        last_phone_seen_ms: Some(now_ms.saturating_sub(9_000)),
        machine: Some("host-east-1".to_owned()),
        slot: Some(1),
        generation: 1,
        revision: 4,
        unclean_releases: 0,
        queue_position: None,
        blocked_reason: None,
        standing_intent: None,
        intent_id: None,
        intent_age_ms: None,
        restart_pending: false,
        start_state: Some("started".to_owned()),
        start_attempt: Some(1),
        start_abort_reason: None,
        seated_count: Some(3),
        placements: vec![TablePlacementRow {
            placement_id: "pl-lantern-g1".to_owned(),
            generation: 1,
            state: "ready".to_owned(),
            machine: Some("host-east-1".to_owned()),
            slot: Some(1),
            requested_at_ms: now_ms.saturating_sub(29 * 60_000),
            ready_at_ms: Some(now_ms.saturating_sub(28 * 60_000)),
            released_at_ms: None,
            release_cause: None,
            ended_outcome: None,
        }],
        funding_commands: vec![TableFundingCommandRow {
            seq: 1,
            operation: "op-open-lantern".to_owned(),
            state: "settled".to_owned(),
            attempts: 1,
            age_ms: 28 * 60_000,
        }],
        end_cause: None,
    });

    // 2. Unresponsive table (Robin's Moonfall Keep)
    let moonfall_session = SessionId::from_bytes(&[0x22; 16]).unwrap_or(lantern_session);
    ports.operator_tables.seed_table(SeededTable {
        session_id: moonfall_session,
        campaign_id: moonfall_hex.clone(),
        campaign_name: "Moonfall Keep".to_owned(),
        host_account_id: robin,
        host_email: "r***@example.test".to_owned(),
        health: TableHealth::Unresponsive,
        phase: "playing".to_owned(),
        funding_state: "funded".to_owned(),
        ready_at_ms: Some(now_ms.saturating_sub(52 * 60_000)),
        last_heartbeat_ms: Some(now_ms.saturating_sub(68_000)),
        last_phone_seen_ms: Some(now_ms.saturating_sub(75_000)),
        machine: Some("host-east-1".to_owned()),
        slot: Some(2),
        generation: 2,
        revision: 9,
        unclean_releases: 1,
        queue_position: None,
        blocked_reason: None,
        standing_intent: None,
        intent_id: None,
        intent_age_ms: None,
        restart_pending: false,
        start_state: Some("started".to_owned()),
        start_attempt: Some(1),
        start_abort_reason: None,
        seated_count: Some(4),
        placements: vec![
            TablePlacementRow {
                placement_id: "pl-moonfall-g1".to_owned(),
                generation: 1,
                state: "released".to_owned(),
                machine: Some("host-east-2".to_owned()),
                slot: Some(4),
                requested_at_ms: now_ms.saturating_sub(90 * 60_000),
                ready_at_ms: Some(now_ms.saturating_sub(89 * 60_000)),
                released_at_ms: Some(now_ms.saturating_sub(54 * 60_000)),
                release_cause: Some("heartbeat_timeout".to_owned()),
                ended_outcome: Some("crashed".to_owned()),
            },
            TablePlacementRow {
                placement_id: "pl-moonfall-g2".to_owned(),
                generation: 2,
                state: "ready".to_owned(),
                machine: Some("host-east-1".to_owned()),
                slot: Some(2),
                requested_at_ms: now_ms.saturating_sub(53 * 60_000),
                ready_at_ms: Some(now_ms.saturating_sub(52 * 60_000)),
                released_at_ms: None,
                release_cause: None,
                ended_outcome: None,
            },
        ],
        funding_commands: vec![TableFundingCommandRow {
            seq: 1,
            operation: "op-open-moonfall".to_owned(),
            state: "settled".to_owned(),
            attempts: 1,
            age_ms: 52 * 60_000,
        }],
        end_cause: None,
    });

    // 3. Crashed table (budget spent, no live row -> offers Restart & Close)
    let crashed_session = SessionId::from_bytes(&[0x33; 16]).unwrap_or(lantern_session);
    ports.operator_tables.seed_table(SeededTable {
        session_id: crashed_session,
        campaign_id: moonfall_hex,
        campaign_name: "Town to Tomb".to_owned(),
        host_account_id: robin,
        host_email: "r***@example.test".to_owned(),
        health: TableHealth::Crashed,
        phase: "lobby".to_owned(),
        funding_state: "held".to_owned(),
        ready_at_ms: None,
        last_heartbeat_ms: None,
        last_phone_seen_ms: Some(now_ms.saturating_sub(4 * 60_000)),
        machine: None,
        slot: None,
        generation: 3,
        revision: 12,
        unclean_releases: 3,
        queue_position: None,
        blocked_reason: None,
        standing_intent: None,
        intent_id: None,
        intent_age_ms: None,
        restart_pending: false,
        start_state: Some("aborted".to_owned()),
        start_attempt: Some(3),
        start_abort_reason: Some("restart_budget_spent".to_owned()),
        seated_count: Some(2),
        placements: vec![TablePlacementRow {
            placement_id: "pl-tomb-g3".to_owned(),
            generation: 3,
            state: "released".to_owned(),
            machine: Some("host-east-2".to_owned()),
            slot: Some(1),
            requested_at_ms: now_ms.saturating_sub(7 * 60_000),
            ready_at_ms: None,
            released_at_ms: Some(now_ms.saturating_sub(5 * 60_000)),
            release_cause: Some("unit_exited".to_owned()),
            ended_outcome: Some("crashed".to_owned()),
        }],
        funding_commands: vec![TableFundingCommandRow {
            seq: 1,
            operation: "op-open-tomb".to_owned(),
            state: "pending".to_owned(),
            attempts: 2,
            age_ms: 4 * 60_000,
        }],
        end_cause: None,
    });

    // 4. Queued / Starting table (waiting for slot)
    let queued_session = SessionId::from_bytes(&[0x44; 16]).unwrap_or(lantern_session);
    ports.operator_tables.seed_table(SeededTable {
        session_id: queued_session,
        campaign_id: lantern_hex,
        campaign_name: "The Charter Beneath the Hill".to_owned(),
        host_account_id: cam,
        host_email: "c***@example.test".to_owned(),
        health: TableHealth::Starting,
        phase: "lobby".to_owned(),
        funding_state: "funded".to_owned(),
        ready_at_ms: None,
        last_heartbeat_ms: None,
        last_phone_seen_ms: Some(now_ms.saturating_sub(14_000)),
        machine: None,
        slot: None,
        generation: 1,
        revision: 2,
        unclean_releases: 0,
        queue_position: Some(1),
        blocked_reason: None,
        standing_intent: None,
        intent_id: None,
        intent_age_ms: None,
        restart_pending: false,
        start_state: Some("queued".to_owned()),
        start_attempt: Some(1),
        start_abort_reason: None,
        seated_count: Some(2),
        placements: Vec::new(),
        funding_commands: Vec::new(),
        end_cause: None,
    });
}

/// A stand-in account for a person who is not signed up (a pending room-code request).
fn ids_for_guest() -> AccountId {
    AccountId::from_bytes(&[7; 16]).unwrap_or_else(|_| unreachable!("sixteen nonzero bytes"))
}

pub async fn seed<S: AccountStore, M: EmailSender>(
    service: &CustomerService<S, M>,
    outbox: &DevOutbox,
    ports: &FakePorts,
    password: &str,
) -> io::Result<Seeded> {
    let cam = verified_account(service, outbox, CUSTOMER_EMAIL, password).await?;
    let ops = verified_account(service, outbox, OPERATOR_EMAIL, password).await?;
    let robin = verified_account(service, outbox, HOST_EMAIL, password).await?;
    let new_staff = verified_account(service, outbox, NEW_STAFF_EMAIL, password).await?;
    let mut seeded = seed_world(ports, [cam, ops, robin]).await?;
    seeded.staff_enrolment = Some(
        ports
            .operators
            .seed_enrolment(new_staff)
            .await
            .map_err(|_| failed("staff enrolment"))?,
    );
    Ok(seeded)
}

pub async fn seed_dev_accounts<S: AccountStore, M: EmailSender>(
    service: &CustomerService<S, M>,
    outbox: &DevOutbox,
    ports: &FakePorts,
    password: &str,
) -> io::Result<()> {
    let customer = verified_account(service, outbox, DEV_CUSTOMER_EMAIL, password).await?;
    let operator = verified_account(service, outbox, DEV_OPERATOR_EMAIL, password).await?;
    ports.operators.grant_all(operator, true);
    ports
        .finance
        .overview(customer, true)
        .await
        .map_err(|_| failed("trial"))?;
    ports
        .finance
        .credit_purchase(customer, 2_500, "dev-purchase");
    let hosting = actor(customer, "Dev");
    let lantern = ports.campaigns.seed_campaign(&hosting, "The Lantern Road");
    let moonfall = ports
        .campaigns
        .seed_campaign(&actor(operator, "Admin"), "Moonfall Keep");
    seed_history(
        ports,
        customer,
        &hex_id(lantern.as_bytes()),
        &hex_id(moonfall.as_bytes()),
    );
    Ok(())
}
