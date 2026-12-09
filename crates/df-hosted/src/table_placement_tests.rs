//! D0 on a real PostgreSQL (port 55911, one scratch database per test, the whole hosted migration
//! list applied): the directory through its typed client, acting as `df_table_placer`, so every
//! call also proves the role's grants. Time is controlled by moving stored timestamps back (the
//! database clock cannot be set); the only clock reads are `clock_timestamp()` in the functions.

use std::time::Duration;

use sha2::{Digest, Sha256};
use tokio_postgres::Config;

use df_account_app::wire_campaign::{PlacementCause, StartReasonKey};
use df_campaign::table_link::PlacementId;
use df_persistence::postgres_tls::PostgresTransport;
use df_types::{MemberId, OperationId, SessionId};

use super::*;

const TRANSPORT: PostgresTransport = PostgresTransport::PlaintextLoopbackOnly;

fn id(tag: u8, kind: u8) -> [u8; 16] {
    let mut bytes = [0x5a; 16];
    bytes[0] = tag;
    bytes[1] = kind;
    bytes
}

fn operation(tag: u8, kind: u8) -> OperationId {
    OperationId::from_bytes(&id(tag, kind)).unwrap()
}

fn token_of(tag: u8) -> String {
    format!("{tag:02x}").repeat(32)
}

fn limits() -> QueueLimits {
    QueueLimits {
        max_waiting: 16,
        legacy_grace: Duration::from_secs(600),
        reservation_ttl: Duration::from_secs(86_400),
    }
}

/// One hosted campaign with its host, players and a lobby session.
struct Table {
    tag: u8,
    tenant: Vec<u8>,
    campaign: Vec<u8>,
    host_account: Vec<u8>,
    host_member: MemberId,
    session: SessionId,
}

struct World {
    admin: Connection,
    root: Connection,
    database: String,
    config: Config,
    directory: TablePlacementDirectory,
    epoch: PlacerEpoch,
}

impl World {
    async fn new(cutover: bool) -> Self {
        Self::open(cutover, false).await
    }

    /// `before_round_two` leaves migration 0086 out, as a database that ran only 0084 would be.
    async fn open(cutover: bool, before_round_two: bool) -> Self {
        let mut config: Config = "host=127.0.0.1 port=55911 user=postgres dbname=postgres"
            .parse()
            .unwrap();
        let root = Connection::open(&config, &TRANSPORT).await.unwrap();
        root.client
            .batch_execute("SET statement_timeout = 0")
            .await
            .unwrap();
        let token = df_customer::SecretToken::generate().unwrap();
        let database = format!("d0placement_{}", &token.text()[..16]);
        root.client
            .batch_execute(&format!("CREATE DATABASE {database} TEMPLATE template0"))
            .await
            .unwrap();
        config.dbname(&database);
        // The account store owns the accounts migrations and applies them first.
        let accounts = df_persistence::account_store::PostgresAccountStore::open(
            config.clone(),
            TRANSPORT,
            1,
            df_persistence::account_closure::TimeoutPolicy::NotChecked,
        )
        .await
        .unwrap();
        drop(accounts);
        let mut admin = Connection::open(&config, &TRANSPORT).await.unwrap();
        if before_round_two {
            let earlier: Vec<(i32, &str)> = crate::database::MIGRATIONS
                .iter()
                .copied()
                .filter(|(number, _)| *number != 86)
                .collect();
            crate::database::apply(&mut admin, &earlier).await.unwrap();
        } else {
            crate::database::migrate(&mut admin).await.unwrap();
        }
        let directory = TablePlacementDirectory::open(
            &DirectoryTarget::new(format!(
                "host=127.0.0.1 port=55911 user=postgres dbname={database}"
            )),
            &TRANSPORT,
            Some("df_table_placer"),
        )
        .await
        .unwrap();
        let (epoch, _) = directory
            .takeover("placer-a", Duration::from_secs(300))
            .await
            .unwrap()
            .unwrap();
        directory.register_worker(epoch, "m1", 4).await.unwrap();
        if cutover {
            assert_eq!(directory_cutover(&admin).await, 0);
        }
        Self {
            admin,
            root,
            database,
            config,
            directory,
            epoch,
        }
    }

    async fn finish(self) {
        let Self {
            admin,
            root,
            database,
            directory,
            ..
        } = self;
        drop(directory);
        drop(admin);
        root.client
            .batch_execute(&format!("DROP DATABASE {database} WITH (FORCE)"))
            .await
            .unwrap();
    }

    async fn sql(&self, sql: &str, params: &[&(dyn tokio_postgres::types::ToSql + Sync)]) -> u64 {
        self.admin.client.execute(sql, params).await.unwrap()
    }

    async fn count(&self, sql: &str, params: &[&(dyn tokio_postgres::types::ToSql + Sync)]) -> i64 {
        self.admin
            .client
            .query_one(sql, params)
            .await
            .unwrap()
            .get(0)
    }

    async fn text(
        &self,
        sql: &str,
        params: &[&(dyn tokio_postgres::types::ToSql + Sync)],
    ) -> String {
        self.admin
            .client
            .query_one(sql, params)
            .await
            .unwrap()
            .get(0)
    }

    async fn account(&self, tag: u8, kind: u8) -> Vec<u8> {
        let account = id(tag, kind).to_vec();
        let email = format!("d0-{tag}-{kind}@example.test");
        self.sql(
            "INSERT INTO accounts.account \
             (account_id,email_normalized,email_display,email_verified_at_ms,status,\
              credential_generation,created_at_ms) \
             VALUES ($1,$2,$2,1,'active',1,1)",
            &[&account, &email],
        )
        .await;
        account
    }

    async fn member(&self, campaign: &[u8], account: &[u8], tag: u8, role: &str) -> MemberId {
        let member = id(tag, 0x30).to_vec();
        self.sql(
            "INSERT INTO campaigns.campaign_member \
             (member_id,campaign_id,account_id,role,holds_seat,status,joined_at_ms) \
             VALUES ($1,$2,$3,$4,true,'active',1)",
            &[&member, &campaign, &account, &role],
        )
        .await;
        MemberId::from_bytes(&member).unwrap()
    }

    /// A campaign with a host who sits, and a lobby session. `host` reuses an existing host.
    async fn campaign(&self, tag: u8, host: Option<&Table>) -> Table {
        let (host_account, tenant) = match host {
            Some(table) => (table.host_account.clone(), table.tenant.clone()),
            None => {
                let account = self.account(tag, 0x10).await;
                let tenant: Vec<u8> = self
                    .admin
                    .client
                    .query_one(
                        "INSERT INTO accounts.tenant (owner_account_id) \
                         VALUES ($1) RETURNING tenant_id",
                        &[&account],
                    )
                    .await
                    .unwrap()
                    .get(0);
                (account, tenant)
            }
        };
        let campaign = id(tag, 0x20).to_vec();
        self.sql(
            "INSERT INTO campaigns.campaign \
             (campaign_id,tenant_id,owner_account_id,name,seat_count,status,created_at_ms,\
              last_event_at_ms,feed_epoch) \
             VALUES ($1,$3,$2,'D0',6,'active',1,1,$1)",
            &[&campaign, &host_account, &tenant],
        )
        .await;
        let host_member = self.member(&campaign, &host_account, tag, "host").await;
        let session = id(tag, 0x40).to_vec();
        self.sql(
            "INSERT INTO df_runtime.table_sessions \
             (tenant_id,campaign_id,session_id,phase,created_at) \
             VALUES ($1,$2,$3,'lobby',clock_timestamp())",
            &[&tenant, &campaign, &session],
        )
        .await;
        Table {
            tag,
            tenant,
            campaign,
            host_account,
            host_member,
            session: SessionId::from_bytes(&session).unwrap(),
        }
    }

    /// A player who sits, with a lobby row; returns the member.
    async fn player(&self, table: &Table, tag: u8) -> MemberId {
        let account = self.account(tag, 0x11).await;
        let member = self.member(&table.campaign, &account, tag, "player").await;
        self.sql(
            "INSERT INTO campaigns.lobby_member \
             (session_id,member_id,campaign_id,updated_at_ms) \
             VALUES ($1,$2,$3,1)",
            &[
                &table.session.as_bytes().as_slice(),
                &member.as_bytes().as_slice(),
                &table.campaign,
            ],
        )
        .await;
        member
    }

    fn request(&self, tag: u8) -> PlaceRequest {
        let raw = [tag; 32];
        PlaceRequest {
            machine: "m1".to_owned(),
            max_slots: 4,
            base_port: 20_000,
            control_base_port: 21_000,
            placement: PlacementId::from_bytes(&id(tag, 0xee)).unwrap(),
            token_digest: Sha256::digest(raw).into(),
            placing_lease: Duration::from_secs(120),
            revision: "r1".to_owned(),
            root_id: "root-1".to_owned(),
            wait_limit: Duration::from_secs(600),
            reservation_ttl: Duration::from_secs(86_400),
        }
    }

    async fn enter(&self, table: &Table, op: u8) -> Entry {
        self.directory
            .enter(
                self.epoch,
                table.session,
                operation(table.tag, op),
                table.host_member,
                limits(),
            )
            .await
            .unwrap()
    }

    /// Applies every pending funding command of the session; returns how many.
    async fn fund(&self, session: SessionId) -> usize {
        let mut applied = 0;
        while let Some(command) = self
            .directory
            .next_funding(self.epoch, session)
            .await
            .unwrap()
        {
            assert_eq!(
                self.directory
                    .record_funding(
                        self.epoch,
                        session,
                        command.seq,
                        FundingAnswer::Applied,
                        None
                    )
                    .await
                    .unwrap(),
                FundingRecord::Applied
            );
            applied += 1;
        }
        applied
    }

    /// Enter, fund the lobby reservation, place: a table in `placing`.
    async fn placed(&self, table: &Table, tag: u8) -> Placed {
        assert!(matches!(self.enter(table, 1).await, Entry::Queued { .. }));
        self.fund(table.session).await;
        self.directory
            .place(self.epoch, &self.request(tag))
            .await
            .unwrap()
            .expect("a table is placed")
    }

    async fn claim(&self, placed: &Placed, tag: u8) -> Claimed {
        self.directory
            .claim(
                self.epoch,
                placed.placement,
                &token_of(tag),
                Duration::from_secs(300),
                id(tag, 0x77),
            )
            .await
            .unwrap()
            .expect("claimed")
    }

    /// A claimed table moved to `ready`.
    async fn ready(&self, placed: &Placed, tag: u8) -> Claimed {
        let claimed = self.claim(placed, tag).await;
        for state in [TableState::Routing, TableState::Ready] {
            assert_eq!(
                self.directory
                    .advance(self.epoch, placed.placement, state)
                    .await
                    .unwrap(),
                Some(state)
            );
        }
        claimed
    }

    async fn back_date(&self, sql: &str, session: &SessionId) {
        self.sql(sql, &[&session.as_bytes().as_slice()]).await;
    }

    /// A second connection acting as the placer role, for raw transactions.
    async fn placer_connection(&self) -> Connection {
        let connection = Connection::open(&self.config, &TRANSPORT).await.unwrap();
        connection
            .client
            .batch_execute("SET ROLE df_table_placer")
            .await
            .unwrap();
        connection
    }
}

/// The operator's cutover statement, recorded through the function the admin command uses.
async fn directory_cutover(admin: &Connection) -> i32 {
    admin
        .client
        .query_one(
            "SELECT df_runtime.table_cutover_record('m1', \
             'test: the legacy runner is not installed')",
            &[],
        )
        .await
        .unwrap()
        .get(0)
}

#[tokio::test]
async fn the_placer_role_holds_only_the_table_functions_and_no_table() {
    let world = World::new(true).await;
    let forbidden = [
        "place(bytea,bytea,bytea,bytea,bytea,integer)",
        "place_table(bytea,bytea,bytea,bytea,bytea,integer)",
        "claim(bytea,bytea,bytea,text,integer,bytea)",
        "renew(bytea,bytea,bigint,bigint,bytea,integer,boolean,boolean,integer)",
        "release_owner(bytea,bytea,bigint,bigint,bytea,boolean,boolean)",
        "release_clean(bytea,bytea,bigint,bigint,bytea)",
        "release_after_exit(bytea,bytea,bigint,bigint,bytea)",
        "request_placement(bytea,bytea)",
        "table_cutover_record(text,text)",
        "table_enter(bytea,bytea,bytea,integer,integer,integer)",
        "table_release_row(bytea,text,boolean)",
        "table_abort_internal(bytea,bytea,text,boolean)",
        "table_check_epoch(bigint)",
    ];
    for function in forbidden {
        let allowed = world
            .admin
            .client
            .query_one(
                "SELECT has_function_privilege('df_table_placer', \
                 $1::text::regprocedure, 'EXECUTE')",
                &[&format!("df_runtime.{function}")],
            )
            .await
            .unwrap()
            .get::<_, bool>(0);
        assert!(
            !allowed,
            "{function} must not be executable by df_table_placer"
        );
    }
    // Nothing is executable by PUBLIC, every function belongs to the definer.
    assert_eq!(
        world
            .count(
                "SELECT count(*) FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace, \
                    aclexplode(COALESCE(p.proacl, acldefault('f', p.proowner))) a \
                  WHERE n.nspname = 'df_runtime' AND p.proname LIKE 'table\\_%' AND a.grantee = 0",
                &[],
            )
            .await,
        0
    );
    assert_eq!(
        world
            .count(
                "SELECT count(*) FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
                  WHERE n.nspname = 'df_runtime' \
                    AND (p.proname LIKE 'table\\_%' OR p.proname = 'place_table') \
                    AND pg_get_userbyid(p.proowner) <> 'df_runtime_definer'",
                &[],
            )
            .await,
        0
    );
    // The tables: forced row security, owned by the definer, no privilege for the role.
    for table in [
        "table_placer_lease",
        "table_campaigns",
        "table_cutover",
        "table_host_placements",
        "table_session_presence",
        "table_session_links",
        "table_session_funding",
        "table_funding_commands",
        "table_session_ends",
        "table_operations",
        "table_placement_queue",
        "table_start_decisions",
    ] {
        let row = world
            .admin
            .client
            .query_one(
                "SELECT c.relforcerowsecurity, pg_get_userbyid(c.relowner), \
                        has_any_column_privilege('df_table_placer', c.oid, 'SELECT,INSERT,UPDATE') \
                   FROM pg_class c WHERE c.oid = $1::text::regclass",
                &[&format!("df_runtime.{table}")],
            )
            .await
            .unwrap();
        assert!(row.get::<_, bool>(0), "{table} forces row security");
        assert_eq!(row.get::<_, String>(1), "df_runtime_definer");
        assert!(!row.get::<_, bool>(2), "{table} is granted to nobody");
    }
    // Acting as the role, a table read is refused and a table function works.
    let placer = world.placer_connection().await;
    let error = placer
        .client
        .query("SELECT * FROM df_runtime.table_host_placements", &[])
        .await
        .unwrap_err();
    assert_eq!(error.code().map(|code| code.code()), Some("42501"));
    let error = placer
        .client
        .query(
            "SELECT df_runtime.release_after_exit(\
             '\\x00'::bytea, '\\x00'::bytea, 1, 1, '\\x00'::bytea)",
            &[],
        )
        .await
        .unwrap_err();
    assert_eq!(error.code().map(|code| code.code()), Some("42501"));
    drop(placer);
    world.finish().await;
}

#[tokio::test]
async fn directory_exclusion_and_cutover_keep_the_legacy_runner_and_the_hosted_placement_apart() {
    let world = World::new(false).await;
    // Without evidence of the legacy runner's exit nothing is queued, and nothing is placed.
    let first = world.campaign(1, None).await;
    assert_eq!(
        world.enter(&first, 1).await,
        Entry::Refused(EnterRefusal::CutoverMissing)
    );
    assert_eq!(
        world
            .directory
            .place(world.epoch, &world.request(1))
            .await
            .unwrap_err(),
        DirectoryError::NotProvisioned
    );
    // A campaign with a legacy owner that is live right now: the evidence cannot be recorded.
    let legacy = world.campaign(2, None).await;
    let worker = id(0xc0, 1).to_vec();
    world
        .sql(
            "SELECT df_runtime.worker_heartbeat($1, 'legacy-runner', 4)",
            &[&worker],
        )
        .await;
    let (placement, token) = (id(0xc0, 2).to_vec(), token_of(0xc0));
    let digest: Vec<u8> = Sha256::digest([0xc0_u8; 32]).to_vec();
    world
        .sql(
            "SELECT df_runtime.request_placement($1, $2)",
            &[&legacy.tenant, &legacy.campaign],
        )
        .await;
    let placed = world
        .admin
        .client
        .query(
            "SELECT * FROM df_runtime.place($1, $2, $3, $4, $5, 120)",
            &[
                &legacy.tenant,
                &legacy.campaign,
                &placement,
                &worker,
                &digest,
            ],
        )
        .await
        .unwrap();
    assert_eq!(
        placed.len(),
        1,
        "the legacy path still places a campaign it owns"
    );
    world
        .admin
        .client
        .batch_execute(&format!(
            "BEGIN; SELECT set_config('df.placement_token', '{token}', true); \
             SELECT df_runtime.claim('\\x{}'::bytea, '\\x{}'::bytea, '\\x{}'::bytea, NULL, 300, \
             '\\x{}'::bytea); COMMIT",
            hex(&legacy.tenant),
            hex(&legacy.campaign),
            hex(&placement),
            hex(&id(0xc0, 3)),
        ))
        .await
        .unwrap();
    assert_eq!(world.directory_record().await, 1, "one live legacy owner");
    assert_eq!(
        world
            .count("SELECT count(*) FROM df_runtime.table_cutover", &[])
            .await,
        0
    );
    // The legacy owner's lease lapses; the evidence is recorded; the grace still holds the
    // campaign until its lease has been expired for `legacy_grace`.
    world
        .sql(
            "UPDATE df_runtime.campaign_owners \
             SET lease_until = clock_timestamp() - interval '30 seconds' WHERE campaign_id = $1",
            &[&legacy.campaign],
        )
        .await;
    assert_eq!(world.directory_record().await, 0);
    assert_eq!(
        world
            .count("SELECT count(*) FROM df_runtime.table_cutover", &[])
            .await,
        1
    );
    assert_eq!(
        world.enter(&legacy, 1).await,
        Entry::Refused(EnterRefusal::LegacyOwnerLive)
    );
    world
        .sql(
            "UPDATE df_runtime.campaign_owners \
             SET lease_until = clock_timestamp() - interval '1 hour' WHERE campaign_id = $1",
            &[&legacy.campaign],
        )
        .await;
    assert!(matches!(
        world.enter(&legacy, 2).await,
        Entry::Queued { position: 1 }
    ));
    // The campaign now belongs to the hosted placement: the legacy functions refuse it.
    assert_eq!(
        world
            .count(
                "SELECT count(*) FROM df_runtime.table_campaigns WHERE campaign_id = $1",
                &[&legacy.campaign]
            )
            .await,
        1
    );
    let refused = world
        .admin
        .client
        .query(
            "SELECT * FROM df_runtime.place($1, $2, $3, $4, $5, 120)",
            &[
                &legacy.tenant,
                &legacy.campaign,
                &id(0xc1, 2).to_vec(),
                &worker,
                &digest,
            ],
        )
        .await
        .unwrap();
    assert!(
        refused.is_empty(),
        "a legacy runner can no longer place a hosted campaign"
    );
    world
        .sql(
            "SELECT df_runtime.request_placement($1, $2)",
            &[&legacy.tenant, &legacy.campaign],
        )
        .await;
    assert_eq!(
        world
            .count(
                "SELECT count(*) FROM df_runtime.placement_requests WHERE campaign_id = $1",
                &[&legacy.campaign]
            )
            .await,
        0,
        "a legacy request for a hosted campaign records nothing"
    );
    // A campaign nobody ever owned is free as soon as the evidence exists.
    assert!(matches!(
        world.enter(&first, 2).await,
        Entry::Queued { position: 2 }
    ));
    world.finish().await;
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

impl World {
    async fn directory_record(&self) -> i32 {
        directory_cutover(&self.admin).await
    }
}

#[tokio::test]
async fn the_queue_orders_promotes_settles_stale_entries_and_replays_operations() {
    let world = World::new(true).await;
    let tables: Vec<Table> = {
        let mut tables = Vec::new();
        for tag in 1..=6 {
            tables.push(world.campaign(tag, None).await);
        }
        tables
    };
    let mut request = world.request(1);
    request.max_slots = 1;
    let small = QueueLimits {
        max_waiting: 2,
        ..limits()
    };
    let enter = |table: &Table, op: u8| {
        world.directory.enter(
            world.epoch,
            table.session,
            operation(table.tag, op),
            table.host_member,
            small,
        )
    };
    // One slot: the first table is placed, the next two wait, the fourth is over the bound.
    assert!(matches!(
        enter(&tables[0], 1).await.unwrap(),
        Entry::Queued { position: 1 }
    ));
    world.fund(tables[0].session).await;
    let first = world
        .directory
        .place(world.epoch, &request)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (first.slot, first.port, first.control_port, first.generation),
        (0, 20_000, 21_000, 1)
    );
    assert_eq!(first.session, tables[0].session);
    assert_eq!(
        enter(&tables[1], 1).await.unwrap(),
        Entry::Queued { position: 1 }
    );
    assert_eq!(
        enter(&tables[2], 1).await.unwrap(),
        Entry::Queued { position: 2 }
    );
    assert_eq!(
        enter(&tables[3], 1).await.unwrap(),
        Entry::Refused(EnterRefusal::Capacity)
    );
    // The same operation answers the same, whatever happened since; a new one for a queued
    // session keeps its place.
    assert_eq!(
        enter(&tables[2], 1).await.unwrap(),
        Entry::Queued { position: 2 }
    );
    assert_eq!(
        enter(&tables[2], 2).await.unwrap(),
        Entry::Queued { position: 2 }
    );
    assert_eq!(
        world
            .directory
            .operation(tables[3].session, operation(4, 1))
            .await
            .unwrap(),
        Some(Entry::Refused(EnterRefusal::Capacity))
    );
    // Reservations are applied for both queued sessions, but the only slot is taken.
    world.fund(tables[1].session).await;
    world.fund(tables[2].session).await;
    request = world.request(2);
    request.max_slots = 1;
    assert!(
        world
            .directory
            .place(world.epoch, &request)
            .await
            .unwrap()
            .is_none()
    );
    // The first table's host is gone: the slot frees. The head has waited past the limit and is
    // settled `capacity`; the next entry is promoted into the same slot.
    assert!(
        world
            .directory
            .confirm_released(
                world.epoch,
                first.placement,
                ReleaseCause::Failed(PlacementCause::ExitedEarly)
            )
            .await
            .unwrap()
    );
    world
        .back_date(
            "UPDATE df_runtime.table_placement_queue \
             SET entered_at = entered_at - interval '1 hour' WHERE session_id = $1",
            &tables[1].session,
        )
        .await;
    let second = world
        .directory
        .place(world.epoch, &request)
        .await
        .unwrap()
        .unwrap();
    assert_eq!((second.session, second.slot), (tables[2].session, 0));
    assert_eq!(
        world
            .directory
            .operation(tables[1].session, operation(2, 1))
            .await
            .unwrap(),
        Some(Entry::Refused(EnterRefusal::Capacity)),
        "a settled wait is a terminal result"
    );
    assert_eq!(
        enter(&tables[1], 1).await.unwrap(),
        Entry::Refused(EnterRefusal::Capacity),
        "and replays as one"
    );
    assert_eq!(
        enter(&tables[2], 3).await.unwrap(),
        Entry::Placed(second.placement),
        "opening an open table is not a new placement"
    );
    // The indexes: one live row per slot, campaign and account.
    for (name, column) in [
        ("table_host_placements_one_slot", "(worker_id, slot)"),
        ("table_host_placements_one_campaign", "(campaign_id)"),
        ("table_host_placements_one_account", "(account_id)"),
    ] {
        let definition = world
            .text(
                "SELECT indexdef FROM pg_indexes \
                 WHERE schemaname = 'df_runtime' AND indexname = $1",
                &[&name],
            )
            .await;
        assert!(
            definition.contains("UNIQUE")
                && definition.contains(column)
                && definition.contains("state <> 'released'"),
            "{name}: {definition}"
        );
    }
    // The database itself refuses a second live row on a taken slot (a stand-in row, no process).
    let (tenant, campaign) = (&tables[5].tenant, &tables[5].campaign);
    world
        .sql(
            "INSERT INTO df_runtime.placements \
             (placement_id, tenant_id, campaign_id, worker_id, created_at) \
             VALUES ($1, $2, $3, df_runtime.table_worker_id('m1'), clock_timestamp())",
            &[&id(0xd0, 1).to_vec(), tenant, campaign],
        )
        .await;
    let error = world
        .admin
        .client
        .execute(
            "INSERT INTO df_runtime.table_host_placements \
             (placement_id, tenant_id, campaign_id, session_id, account_id, worker_id, slot, \
              port, control_port, generation, placer_epoch, revision, root_id, requested_at) \
             VALUES ($1, $2, $3, $4, $5, df_runtime.table_worker_id('m1'), 0, 20000, 21000, 1, \
                     1, 'r1', 'root-1', clock_timestamp())",
            &[
                &id(0xd0, 1).to_vec(),
                tenant,
                campaign,
                &tables[5].session.as_bytes().as_slice(),
                &tables[5].host_account,
            ],
        )
        .await
        .unwrap_err();
    assert_eq!(error.code().map(|code| code.code()), Some("23505"));
    assert_eq!(
        error.as_db_error().and_then(|db| db.constraint()),
        Some("table_host_placements_one_slot")
    );
    // One placed table per host account.
    let same_host = world.campaign(7, Some(&tables[2])).await;
    assert_eq!(
        world.enter(&same_host, 1).await,
        Entry::Refused(EnterRefusal::AccountBusy)
    );

    // A session that ended while queued is settled `cancelled` by the next placement pass.
    let big = limits();
    assert!(matches!(
        world
            .directory
            .enter(
                world.epoch,
                tables[4].session,
                operation(5, 1),
                tables[4].host_member,
                big
            )
            .await
            .unwrap(),
        Entry::Queued { .. }
    ));
    world.fund(tables[4].session).await;
    world
        .sql(
            "UPDATE df_runtime.table_sessions SET phase = 'ended', ended_at = clock_timestamp() \
             WHERE session_id = $1",
            &[&tables[4].session.as_bytes().as_slice()],
        )
        .await;
    world
        .directory
        .confirm_released(
            world.epoch,
            second.placement,
            ReleaseCause::Failed(PlacementCause::ExitedEarly),
        )
        .await
        .unwrap();
    request = world.request(3);
    request.max_slots = 1;
    assert!(
        world
            .directory
            .place(world.epoch, &request)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        world
            .directory
            .operation(tables[4].session, operation(5, 1))
            .await
            .unwrap(),
        Some(Entry::Refused(EnterRefusal::Cancelled))
    );
    world.finish().await;
}

impl World {
    async fn next(&self, session: SessionId) -> FundingCommand {
        self.directory
            .next_funding(self.epoch, session)
            .await
            .unwrap()
            .expect("a pending funding command")
    }

    async fn record(&self, session: SessionId, seq: i64, answer: FundingAnswer) -> FundingRecord {
        self.directory
            .record_funding(self.epoch, session, seq, answer, Some("test"))
            .await
            .unwrap()
    }

    async fn view(&self, session: SessionId) -> TableView {
        self.directory
            .view(session)
            .await
            .unwrap()
            .expect("a known session")
    }

    fn start_request(
        &self,
        placed: &Placed,
        outbox: u8,
        present: &[MemberId],
        grant: u8,
    ) -> StartRequest {
        StartRequest {
            placement: placed.placement,
            session: placed.session,
            outbox: operation(0xb0, outbox),
            prepared_digest: Sha256::digest([outbox; 4]).into(),
            present: present.to_vec(),
            grant: id(grant, 0x66),
        }
    }

    async fn start(&self, request: &StartRequest) -> StartAnswer {
        self.directory.start(self.epoch, request).await.unwrap()
    }

    /// A table in `ready` with a lobby of two seated players.
    async fn lobby(&self, tag: u8) -> (Table, Placed, [MemberId; 2]) {
        let table = self.campaign(tag, None).await;
        let players = [
            self.player(&table, tag.wrapping_add(0x40)).await,
            self.player(&table, tag.wrapping_add(0x80)).await,
        ];
        let placed = self.placed(&table, tag).await;
        self.ready(&placed, tag).await;
        (table, placed, players)
    }
}

#[tokio::test]
async fn a_claim_repeats_to_the_stored_fence_and_a_lapsed_lease_leaves_no_fence() {
    let world = World::new(true).await;
    let table = world.campaign(1, None).await;
    let placed = world.placed(&table, 1).await;
    // A wrong token claims nothing.
    assert!(
        world
            .directory
            .claim(
                world.epoch,
                placed.placement,
                &token_of(9),
                Duration::from_secs(300),
                id(1, 1)
            )
            .await
            .unwrap()
            .is_none()
    );
    let first = world.claim(&placed, 1).await;
    assert!(!first.replayed && !first.money_needs_reconstruction);
    let again = world.claim(&placed, 1).await;
    assert_eq!(
        (again.recovery_epoch, again.claim_seq, again.replayed),
        (first.recovery_epoch, first.claim_seq, true),
        "a repeat after a committed claim is the same fence, not a second claim"
    );
    assert_eq!(
        world
            .count(
                "SELECT claim_seq FROM df_runtime.campaign_owners WHERE campaign_id = $1",
                &[&table.campaign]
            )
            .await,
        first.claim_seq
    );
    assert!(
        world
            .directory
            .renew(
                world.epoch,
                placed.placement,
                &token_of(1),
                Duration::from_secs(300)
            )
            .await
            .unwrap()
            .is_some()
    );
    // Rotating the guest invite leaves the TV link alone; a new link generation does not.
    assert_eq!(
        world
            .directory
            .new_links(world.epoch, table.session, LinkKind::Join)
            .await
            .unwrap(),
        Some((1, 2))
    );
    assert_eq!(
        world
            .directory
            .new_links(world.epoch, table.session, LinkKind::Link)
            .await
            .unwrap(),
        Some((2, 2))
    );
    // Once the owner lease lapsed there is no fence to hand back, and no renewal.
    world
        .sql(
            "UPDATE df_runtime.campaign_owners \
             SET lease_until = clock_timestamp() - interval '1 second' \
             WHERE campaign_id = $1",
            &[&table.campaign],
        )
        .await;
    assert!(
        world
            .directory
            .claim(
                world.epoch,
                placed.placement,
                &token_of(1),
                Duration::from_secs(300),
                id(1, 1)
            )
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        !world
            .directory
            .renew(
                world.epoch,
                placed.placement,
                &token_of(1),
                Duration::from_secs(300)
            )
            .await
            .unwrap()
            .is_some()
    );
    world.finish().await;
}

#[tokio::test]
async fn an_expired_lease_is_stopped_released_and_replaced_within_the_restart_budget() {
    let world = World::new(true).await;
    let table = world.campaign(1, None).await;
    let first = world.placed(&table, 1).await;
    world.ready(&first, 1).await;
    world
        .sql(
            "UPDATE df_runtime.campaign_owners \
             SET lease_until = clock_timestamp() - interval '1 second' \
             WHERE campaign_id = $1",
            &[&table.campaign],
        )
        .await;
    let expired = world.directory.expired(world.epoch).await.unwrap();
    assert_eq!(
        expired,
        vec![Expired {
            placement: first.placement,
            session: table.session,
            state: TableState::Ready
        }]
    );
    // The legacy placement could supersede an expired owner without a process check; the hosted
    // table is never replaced until its row is released, whoever asks.
    let superseded = world
        .admin
        .client
        .query(
            "SELECT * FROM df_runtime.place($1, $2, $3, df_runtime.table_worker_id('m1'), $4, 120)",
            &[
                &table.tenant,
                &table.campaign,
                &id(0xf0, 1).to_vec(),
                &Sha256::digest([1_u8; 32]).to_vec(),
            ],
        )
        .await
        .unwrap();
    assert!(superseded.is_empty());
    let window = Duration::from_secs(600);
    assert_eq!(
        world
            .directory
            .replace(
                world.epoch,
                table.session,
                operation(1, 10),
                3,
                window,
                limits()
            )
            .await
            .unwrap(),
        Replacement::NotReleased
    );
    assert_eq!(
        world
            .directory
            .set_desired(world.epoch, first.placement, DesiredProcess::Stop)
            .await
            .unwrap(),
        Some(2)
    );
    assert!(
        world
            .directory
            .confirm_released(world.epoch, first.placement, ReleaseCause::LeaseExpired)
            .await
            .unwrap()
    );
    assert!(
        !world
            .directory
            .confirm_released(world.epoch, first.placement, ReleaseCause::LeaseExpired)
            .await
            .unwrap(),
        "an observed gone is applied once"
    );
    let view = world.view(table.session).await;
    assert_eq!(
        (view.state, view.release_cause, view.desired),
        (
            Some(TableState::Released),
            Some(ReleaseCause::LeaseExpired),
            Some(DesiredProcess::Stop)
        )
    );
    // The same session is placed again, a new generation in the same slot; the old fence is dead.
    assert_eq!(
        world
            .directory
            .replace(
                world.epoch,
                table.session,
                operation(1, 10),
                3,
                window,
                limits()
            )
            .await
            .unwrap(),
        Replacement::Entered(Entry::Queued { position: 1 })
    );
    let second = world
        .directory
        .place(world.epoch, &world.request(2))
        .await
        .unwrap()
        .expect("re-placed");
    assert_eq!(
        (second.slot, second.generation, second.session),
        (0, 2, table.session)
    );
    assert!(
        world
            .directory
            .claim(
                world.epoch,
                first.placement,
                &token_of(1),
                Duration::from_secs(300),
                id(1, 1)
            )
            .await
            .unwrap()
            .is_none()
    );
    // Unclean releases beyond the budget in the window stop the re-placing.
    let mut current = second;
    for round in 3..=5 {
        world
            .directory
            .confirm_released(
                world.epoch,
                current.placement,
                ReleaseCause::Failed(PlacementCause::ExitedEarly),
            )
            .await
            .unwrap();
        let outcome = world
            .directory
            .replace(
                world.epoch,
                table.session,
                operation(1, 10 + round),
                3,
                window,
                limits(),
            )
            .await
            .unwrap();
        if round < 5 {
            assert!(
                matches!(outcome, Replacement::Entered(Entry::Queued { .. })),
                "round {round}"
            );
            current = world
                .directory
                .place(world.epoch, &world.request(round))
                .await
                .unwrap()
                .expect("placed again");
        } else {
            assert_eq!(outcome, Replacement::BudgetExhausted);
        }
    }
    world.finish().await;
}

#[tokio::test]
async fn a_takeover_restamps_the_rows_and_fences_the_old_placer() {
    let world = World::new(true).await;
    let table = world.campaign(1, None).await;
    let placed = world.placed(&table, 1).await;
    assert_eq!(
        world
            .count(
                "SELECT placer_epoch FROM df_runtime.table_host_placements",
                &[]
            )
            .await,
        world.epoch.get()
    );
    // Another holder cannot take a live lease; the same holder takes the next epoch.
    assert!(
        world
            .directory
            .takeover("placer-b", Duration::from_secs(300))
            .await
            .unwrap()
            .is_none()
    );
    let (second, restamped) = world
        .directory
        .takeover("placer-a", Duration::from_secs(300))
        .await
        .unwrap()
        .unwrap();
    assert_eq!((second.get(), restamped), (world.epoch.get() + 1, 1));
    assert_eq!(
        world
            .count(
                "SELECT placer_epoch FROM df_runtime.table_host_placements",
                &[]
            )
            .await,
        second.get()
    );
    // Every state change by the old epoch is refused, reads still work.
    assert_eq!(
        world
            .directory
            .enter(
                world.epoch,
                table.session,
                operation(1, 5),
                table.host_member,
                limits()
            )
            .await,
        Err(DirectoryError::StalePlacer)
    );
    assert_eq!(
        world
            .directory
            .begin_intent(world.epoch, placed.placement, Intent::Idle, operation(1, 6))
            .await,
        Err(DirectoryError::StalePlacer)
    );
    assert!(
        !world
            .directory
            .renew_placer(world.epoch, Duration::from_secs(300))
            .await
            .unwrap()
    );
    assert!(
        world
            .directory
            .renew_placer(second, Duration::from_secs(300))
            .await
            .unwrap()
    );
    assert!(world.directory.view(table.session).await.unwrap().is_some());
    // A lapsed lease passes to the other holder, who re-stamps the live row again.
    world
        .sql(
            "UPDATE df_runtime.table_placer_lease \
             SET lease_until = clock_timestamp() - interval '1 second'",
            &[],
        )
        .await;
    let (third, restamped) = world
        .directory
        .takeover("placer-b", Duration::from_secs(300))
        .await
        .unwrap()
        .unwrap();
    assert_eq!((third.get(), restamped), (second.get() + 1, 1));
    assert_eq!(
        world
            .directory
            .renew(
                second,
                placed.placement,
                &token_of(1),
                Duration::from_secs(5)
            )
            .await,
        Err(DirectoryError::StalePlacer)
    );
    world.finish().await;
}

#[tokio::test]
async fn a_refused_lobby_reservation_ends_the_queue_entry_and_a_lost_reply_repeats_safely() {
    let world = World::new(true).await;
    let table = world.campaign(1, None).await;
    assert_eq!(world.enter(&table, 1).await, Entry::Queued { position: 1 });
    let command = world.next(table.session).await;
    assert_eq!(
        (
            command.seq,
            command.op,
            command.ttl_seconds,
            command.attempts
        ),
        (1, FundingOp::OpenLobbyReservation, Some(86_400), 0)
    );
    // Promotion waits for the reservation: nothing is placed, the entry keeps its place.
    assert!(
        world
            .directory
            .place(world.epoch, &world.request(1))
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(world.view(table.session).await.queue_position, 1);
    assert_eq!(
        world.record(table.session, 7, FundingAnswer::Applied).await,
        FundingRecord::Unknown
    );
    // Refused: the entry ends `not_funded`, replayably.
    assert_eq!(
        world.record(table.session, 1, FundingAnswer::Refused).await,
        FundingRecord::Refused
    );
    assert_eq!(
        world.record(table.session, 1, FundingAnswer::Refused).await,
        FundingRecord::Replayed
    );
    assert_eq!(
        world.record(table.session, 1, FundingAnswer::Applied).await,
        FundingRecord::Conflict
    );
    assert_eq!(
        world
            .directory
            .operation(table.session, operation(1, 1))
            .await
            .unwrap(),
        Some(Entry::Refused(EnterRefusal::NotFunded))
    );
    assert_eq!(world.view(table.session).await.queue_position, 0);
    // Asking again re-issues the reservation; its applied reply may be lost and sent again.
    assert_eq!(world.enter(&table, 2).await, Entry::Queued { position: 1 });
    let command = world.next(table.session).await;
    assert_eq!(command.seq, 2);
    assert_eq!(
        world.record(table.session, 2, FundingAnswer::Applied).await,
        FundingRecord::Applied
    );
    assert_eq!(
        world.record(table.session, 2, FundingAnswer::Applied).await,
        FundingRecord::Replayed
    );
    assert_eq!(
        world.view(table.session).await.funding,
        Some(FundingState::Reserved)
    );
    let placed = world
        .directory
        .place(world.epoch, &world.request(1))
        .await
        .unwrap()
        .unwrap();
    // An expired reservation is issued again when the table is re-placed.
    world
        .sql(
            "UPDATE df_runtime.table_session_funding \
             SET reservation_expires_at = clock_timestamp() - interval '1 second'",
            &[],
        )
        .await;
    world
        .directory
        .confirm_released(
            world.epoch,
            placed.placement,
            ReleaseCause::Failed(PlacementCause::SpawnFailed),
        )
        .await
        .unwrap();
    assert!(matches!(
        world
            .directory
            .replace(
                world.epoch,
                table.session,
                operation(1, 3),
                3,
                Duration::from_secs(600),
                limits()
            )
            .await
            .unwrap(),
        Replacement::Entered(Entry::Queued { .. })
    ));
    assert_eq!(
        world.next(table.session).await.op,
        FundingOp::OpenLobbyReservation
    );
    assert!(
        world
            .directory
            .place(world.epoch, &world.request(2))
            .await
            .unwrap()
            .is_none()
    );
    world.fund(table.session).await;
    assert!(
        world
            .directory
            .place(world.epoch, &world.request(2))
            .await
            .unwrap()
            .is_some()
    );
    world.finish().await;
}

#[tokio::test]
async fn start_funding_refusals_aborts_and_late_replies_keep_the_command_order() {
    let world = World::new(true).await;
    let (table, placed, [a, b]) = world.lobby(1).await;
    let session = table.session;
    // A refused run funding aborts the Start: the lobby is open again, nothing to revert.
    let first = world.start_request(&placed, 1, &[a, b], 1);
    assert!(matches!(
        world.start(&first).await,
        StartAnswer::Pending { attempt: 1, .. }
    ));
    let open = world.next(session).await;
    assert_eq!(
        (open.op, open.grant),
        (FundingOp::OpenRunFunding, Some(id(1, 0x66)))
    );
    assert_eq!(
        world
            .record(session, open.seq, FundingAnswer::Refused)
            .await,
        FundingRecord::Refused
    );
    let view = world.view(session).await;
    assert_eq!(
        (
            view.session_phase.as_str(),
            view.decision,
            view.decision_reason
        ),
        (
            "lobby",
            Some(DecisionState::Aborted),
            Some(AbortReason::NotFunded)
        )
    );
    assert!(
        world
            .directory
            .next_funding(world.epoch, session)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        world.start(&first).await,
        StartAnswer::Refused(StartRefusal::Reason(StartReasonKey::NotFunded)),
        "a replay of the refused request is the stored refusal"
    );
    assert_eq!(
        world
            .count(
                "SELECT count(*) FROM campaigns.lobby_member \
                 WHERE session_id = $1 AND frozen_at_ms IS NOT NULL",
                &[&session.as_bytes().as_slice()],
            )
            .await,
        0
    );
    // An aborted Start that starts again: granted, aborted after the grant, funding reverts first.
    let second = world.start_request(&placed, 2, &[a, b], 2);
    assert!(matches!(
        world.start(&second).await,
        StartAnswer::Pending { attempt: 2, .. }
    ));
    let open = world.next(session).await;
    world
        .record(session, open.seq, FundingAnswer::Applied)
        .await;
    assert!(matches!(
        world.start(&second).await,
        StartAnswer::Granted { attempt: 2, .. }
    ));
    assert!(
        world
            .directory
            .abort_start(
                world.epoch,
                placed.placement,
                session,
                id(2, 0x66),
                AbortReason::HostAborted
            )
            .await
            .unwrap()
    );
    assert_eq!(world.next(session).await.op, FundingOp::RevertRunFunding);
    let third = world.start_request(&placed, 3, &[a, b], 3);
    assert_eq!(
        world.start(&third).await,
        StartAnswer::Refused(StartRefusal::Reason(StartReasonKey::FundingBusy)),
        "no Start while a command is unapplied"
    );
    world.fund(session).await;
    assert_eq!(
        world.view(session).await.funding,
        Some(FundingState::Reserved)
    );
    // An abort behind a pending open: the revert waits, a late success changes no decision.
    assert!(matches!(
        world.start(&third).await,
        StartAnswer::Pending { attempt: 3, .. }
    ));
    assert!(
        world
            .directory
            .abort_start(
                world.epoch,
                placed.placement,
                session,
                id(3, 0x66),
                AbortReason::MemberLeft
            )
            .await
            .unwrap()
    );
    let (open, revert) = {
        let open = world.next(session).await;
        let revert_seq: i64 = world
            .count(
                "SELECT seq FROM df_runtime.table_funding_commands \
                 WHERE session_id = $1 AND state = 'pending' AND op = 'revert_run_funding'",
                &[&session.as_bytes().as_slice()],
            )
            .await;
        (open, revert_seq)
    };
    assert_eq!(open.op, FundingOp::OpenRunFunding);
    assert_eq!(
        world.record(session, revert, FundingAnswer::Applied).await,
        FundingRecord::OutOfOrder
    );
    assert_eq!(
        world
            .record(session, open.seq, FundingAnswer::Applied)
            .await,
        FundingRecord::Applied
    );
    let view = world.view(session).await;
    assert_eq!(
        (view.decision, view.funding),
        (Some(DecisionState::Aborted), Some(FundingState::Running))
    );
    assert_eq!(
        world.record(session, revert, FundingAnswer::Applied).await,
        FundingRecord::Applied
    );
    assert_eq!(
        world.view(session).await.funding,
        Some(FundingState::Reserved)
    );
    // A revert is never refused for good: it stays pending and is retried.
    let fourth = world.start_request(&placed, 4, &[a, b], 4);
    assert!(matches!(
        world.start(&fourth).await,
        StartAnswer::Pending { attempt: 4, .. }
    ));
    world.fund(session).await;
    assert!(
        world
            .directory
            .abort_start(
                world.epoch,
                placed.placement,
                session,
                id(4, 0x66),
                AbortReason::MemberLeft
            )
            .await
            .unwrap()
    );
    let revert = world.next(session).await;
    assert_eq!(
        world
            .record(session, revert.seq, FundingAnswer::Refused)
            .await,
        FundingRecord::Retry
    );
    assert_eq!(
        world
            .record(session, revert.seq, FundingAnswer::Refused)
            .await,
        FundingRecord::Retry
    );
    let revert = world.next(session).await;
    assert_eq!(revert.attempts, 2);
    assert_eq!(
        world
            .record(session, revert.seq, FundingAnswer::Applied)
            .await,
        FundingRecord::Applied
    );
    world.finish().await;
}

#[tokio::test]
async fn ending_a_session_queues_its_close_behind_pending_funding_and_a_crash_loses_neither() {
    let world = World::new(true).await;
    let (table, placed, [a, b]) = world.lobby(1).await;
    let session = table.session;
    let request = world.start_request(&placed, 1, &[a, b], 1);
    assert!(matches!(
        world.start(&request).await,
        StartAnswer::Pending { .. }
    ));
    world
        .directory
        .record_ended(world.epoch, placed.placement, EndedOutcome::End)
        .await
        .unwrap();
    // A crash between the phase write and the funding command rolls both back together.
    let raw = world.placer_connection().await;
    raw.client.batch_execute("BEGIN").await.unwrap();
    raw.client
        .query(
            "SELECT * FROM df_runtime.table_session_end($1, $2, 'end', $3, NULL)",
            &[
                &world.epoch.get(),
                &session.as_bytes().as_slice(),
                &placed.placement.as_bytes().as_slice(),
            ],
        )
        .await
        .unwrap();
    raw.client.batch_execute("ROLLBACK").await.unwrap();
    drop(raw);
    assert_eq!(world.view(session).await.session_phase, "preparing");
    assert_eq!(
        world
            .count(
                "SELECT count(*) FROM df_runtime.table_funding_commands \
                 WHERE op = 'close_session_funding'",
                &[],
            )
            .await,
        0
    );
    // Committed, the phase and the close command appear together; the close waits behind the open.
    assert_eq!(
        world
            .directory
            .end_session(
                world.epoch,
                session,
                SessionEnd::End,
                Some(placed.placement),
                None
            )
            .await
            .unwrap(),
        EndAnswer::Ended
    );
    assert_eq!(
        world
            .directory
            .end_session(
                world.epoch,
                session,
                SessionEnd::Abandoned,
                None,
                Some(Duration::from_secs(43_200))
            )
            .await
            .unwrap(),
        EndAnswer::Replayed,
        "the first recorded cause wins"
    );
    assert_eq!(
        world
            .text("SELECT cause FROM df_runtime.table_session_ends", &[])
            .await,
        "end"
    );
    let view = world.view(session).await;
    assert_eq!(
        (
            view.session_phase.as_str(),
            view.decision,
            view.decision_reason
        ),
        (
            "ended",
            Some(DecisionState::Aborted),
            Some(AbortReason::TableClosing)
        )
    );
    let open = world.next(session).await;
    assert_eq!(open.op, FundingOp::OpenRunFunding);
    let close: i64 = world
        .count(
            "SELECT seq FROM df_runtime.table_funding_commands WHERE op = 'close_session_funding'",
            &[],
        )
        .await;
    assert_eq!(
        world.record(session, close, FundingAnswer::Applied).await,
        FundingRecord::OutOfOrder
    );
    // A delayed open lands after the end; the close then settles the funding for good.
    assert_eq!(
        world
            .record(session, open.seq, FundingAnswer::Applied)
            .await,
        FundingRecord::Applied
    );
    assert_eq!(
        world.view(session).await.funding,
        Some(FundingState::Running)
    );
    assert_eq!(
        world.record(session, close, FundingAnswer::Applied).await,
        FundingRecord::Applied
    );
    assert_eq!(
        world.view(session).await.funding,
        Some(FundingState::Closed)
    );
    assert!(
        world
            .directory
            .sweep(world.epoch, 10)
            .await
            .unwrap()
            .is_empty()
    );
    // The sweeper repairs an ended session that never got its close command.
    let other = world.campaign(2, None).await;
    let placed = world.placed(&other, 2).await;
    world.ready(&placed, 2).await;
    world
        .sql(
            "UPDATE df_runtime.table_sessions \
             SET phase = 'ended', ended_at = clock_timestamp() \
             WHERE session_id = $1",
            &[&other.session.as_bytes().as_slice()],
        )
        .await;
    assert_eq!(
        world.directory.sweep(world.epoch, 10).await.unwrap(),
        vec![other.session]
    );
    assert_eq!(
        world.next(other.session).await.op,
        FundingOp::CloseSessionFunding
    );
    world.finish().await;
}

#[tokio::test]
async fn a_start_decision_replays_by_outbox_and_the_party_freeze_binds_only_the_present_seats() {
    let world = World::new(true).await;
    let (table, placed, [a, b]) = world.lobby(1).await;
    let absent = world.player(&table, 0x33).await;
    let session = table.session;
    let request = world.start_request(&placed, 1, &[b, a, a], 1);
    let StartAnswer::Pending { grant, attempt } = world.start(&request).await else {
        panic!("the first request is pending until the funding is applied");
    };
    assert_eq!((grant, attempt), (id(1, 0x66), 1));
    // The freeze: the present seats only; the absent signed-in member neither blocks nor joins.
    assert_eq!(
        (
            world.frozen(session, a).await,
            world.frozen(session, b).await,
            world.frozen(session, absent).await
        ),
        (1, 1, 0)
    );
    assert_eq!(world.view(session).await.session_phase, "preparing");
    assert_eq!(
        world
            .count(
                "SELECT cardinality(players)::bigint FROM hosted.session_start \
                 WHERE session_id = $1",
                &[&session.as_bytes().as_slice()]
            )
            .await,
        2,
        "the durable start record names the present players"
    );
    // Replay: the same outbox and digest is the same decision; another digest or another outbox is
    // refused.
    assert_eq!(
        world.start(&request).await,
        StartAnswer::Pending { grant, attempt }
    );
    let mut changed = request.clone();
    changed.prepared_digest = Sha256::digest(b"another").into();
    assert_eq!(
        world.start(&changed).await,
        StartAnswer::Refused(StartRefusal::Reason(StartReasonKey::PreparedStale))
    );
    let other = world.start_request(&placed, 2, &[a, b], 2);
    assert_eq!(
        world.start(&other).await,
        StartAnswer::Refused(StartRefusal::StartInProgress)
    );
    // Activation waits for the funding, then needs the right grant.
    assert_eq!(
        world
            .directory
            .activate(world.epoch, placed.placement, session, grant)
            .await
            .unwrap(),
        Activation::Refused(StartRefusal::Reason(StartReasonKey::FundingBusy))
    );
    world.fund(session).await;
    assert_eq!(
        world.view(session).await.decision,
        Some(DecisionState::Granted)
    );
    let mut roster = vec![a, b];
    roster.sort_by_key(|member| *member.as_bytes());
    assert_eq!(
        world.start(&request).await,
        StartAnswer::Granted {
            grant,
            attempt,
            roster
        }
    );
    assert_eq!(
        world
            .directory
            .activate(world.epoch, placed.placement, session, id(9, 9))
            .await
            .unwrap(),
        Activation::NotGranted
    );
    assert_eq!(
        world
            .directory
            .activate(world.epoch, placed.placement, session, grant)
            .await
            .unwrap(),
        Activation::Activated
    );
    assert_eq!(
        world
            .directory
            .activate(world.epoch, placed.placement, session, grant)
            .await
            .unwrap(),
        Activation::Replayed
    );
    let view = world.view(session).await;
    assert_eq!(
        (view.session_phase.as_str(), view.decision, view.funding),
        (
            "active",
            Some(DecisionState::Activated),
            Some(FundingState::Running)
        )
    );
    assert_eq!(
        world.start(&other).await,
        StartAnswer::Refused(StartRefusal::StartInProgress)
    );
    assert!(
        !world
            .directory
            .abort_start(
                world.epoch,
                placed.placement,
                session,
                grant,
                AbortReason::HostAborted
            )
            .await
            .unwrap(),
        "an activated Start cannot be aborted"
    );
    world.finish().await;
}

#[tokio::test]
async fn a_member_change_cannot_slip_between_the_grant_and_activation() {
    let world = World::new(true).await;
    // The loop's check: a roster member who left aborts the live decision and reopens the lobby.
    let (table, placed, [a, b]) = world.lobby(1).await;
    let request = world.start_request(&placed, 1, &[a, b], 1);
    world.start(&request).await;
    world.fund(table.session).await;
    assert_eq!(
        world
            .directory
            .check_party(world.epoch, table.session)
            .await
            .unwrap(),
        PartyCheck::Ok
    );
    world
        .sql(
            "UPDATE campaigns.campaign_member SET status = 'left' WHERE member_id = $1",
            &[&a.as_bytes().as_slice()],
        )
        .await;
    assert_eq!(
        world
            .directory
            .check_party(world.epoch, table.session)
            .await
            .unwrap(),
        PartyCheck::Aborted
    );
    let view = world.view(table.session).await;
    assert_eq!(
        (
            view.session_phase.as_str(),
            view.decision,
            view.decision_reason
        ),
        (
            "lobby",
            Some(DecisionState::Aborted),
            Some(AbortReason::PartyChanged)
        )
    );
    assert_eq!(
        world.next(table.session).await.op,
        FundingOp::RevertRunFunding
    );
    assert_eq!(
        world
            .directory
            .check_party(world.epoch, table.session)
            .await
            .unwrap(),
        PartyCheck::None
    );
    // Without the loop's check, activation itself validates the party in its own transaction.
    let (table, placed, [a, b]) = world.lobby(2).await;
    let request = world.start_request(&placed, 1, &[a, b], 2);
    world.start(&request).await;
    world.fund(table.session).await;
    world
        .sql(
            "UPDATE campaigns.campaign_member SET status = 'removed' WHERE member_id = $1",
            &[&b.as_bytes().as_slice()],
        )
        .await;
    assert_eq!(
        world
            .directory
            .activate(world.epoch, placed.placement, table.session, id(2, 0x66))
            .await
            .unwrap(),
        Activation::Refused(StartRefusal::Reason(StartReasonKey::PartyChanged))
    );
    let view = world.view(table.session).await;
    assert_eq!(
        (view.session_phase.as_str(), view.decision),
        ("lobby", Some(DecisionState::Aborted))
    );
    // A host change aborts too; a present member who is not seated, nobody present, a session that
    // is not in the lobby and a stale owner fence are each refused before anything is written.
    let (table, placed, [a, b]) = world.lobby(3).await;
    let request = world.start_request(&placed, 1, &[a, b], 3);
    world.start(&request).await;
    world.fund(table.session).await;
    world
        .sql(
            "UPDATE campaigns.campaign_member SET role = 'player' WHERE member_id = $1",
            &[&table.host_member.as_bytes().as_slice()],
        )
        .await;
    world
        .sql(
            "UPDATE campaigns.campaign_member SET role = 'host' WHERE member_id = $1",
            &[&a.as_bytes().as_slice()],
        )
        .await;
    assert_eq!(
        world
            .directory
            .check_party(world.epoch, table.session)
            .await
            .unwrap(),
        PartyCheck::Aborted
    );
    let (table, placed, [a, _]) = world.lobby(4).await;
    world
        .sql(
            "UPDATE campaigns.campaign_member SET status = 'left' WHERE member_id = $1",
            &[&a.as_bytes().as_slice()],
        )
        .await;
    assert_eq!(
        world.start(&world.start_request(&placed, 1, &[a], 4)).await,
        StartAnswer::Refused(StartRefusal::Reason(StartReasonKey::PartyChanged))
    );
    assert_eq!(
        world.start(&world.start_request(&placed, 2, &[], 5)).await,
        StartAnswer::Refused(StartRefusal::Reason(StartReasonKey::PartyChanged))
    );
    world
        .sql(
            "UPDATE df_runtime.table_sessions SET phase = 'paused' WHERE session_id = $1",
            &[&table.session.as_bytes().as_slice()],
        )
        .await;
    assert_eq!(
        world.start(&world.start_request(&placed, 3, &[a], 6)).await,
        StartAnswer::Refused(StartRefusal::NotLobby)
    );
    world
        .sql(
            "UPDATE df_runtime.campaign_owners \
             SET lease_until = clock_timestamp() - interval '1 second' WHERE campaign_id = $1",
            &[&table.campaign],
        )
        .await;
    assert_eq!(
        world.start(&world.start_request(&placed, 4, &[a], 7)).await,
        StartAnswer::Refused(StartRefusal::Reason(StartReasonKey::AuthorityChanged))
    );
    world.finish().await;
}

#[tokio::test]
async fn intents_take_priority_by_compare_and_set_and_a_committed_outcome_is_recorded_once() {
    let world = World::new(true).await;
    let (table, placed, [a, b]) = world.lobby(1).await;
    let p = placed.placement;
    let intent = |kind: Intent, tag: u8| {
        world
            .directory
            .begin_intent(world.epoch, p, kind, operation(1, tag))
    };
    assert_eq!(
        intent(Intent::Idle, 1).await.unwrap(),
        IntentOutcome::Applied
    );
    assert_eq!(
        intent(Intent::Idle, 1).await.unwrap(),
        IntentOutcome::Applied,
        "same id, a replay"
    );
    assert_eq!(
        intent(Intent::Idle, 2).await.unwrap(),
        IntentOutcome::LowerPriority
    );
    assert_eq!(
        intent(Intent::Restart, 3).await.unwrap(),
        IntentOutcome::Applied
    );
    let view = world.view(table.session).await;
    assert_eq!(
        (view.intent, view.restart_pending),
        (Some(Intent::Restart), true)
    );
    assert_eq!(
        intent(Intent::Abandon, 4).await.unwrap(),
        IntentOutcome::Applied
    );
    assert_eq!(
        intent(Intent::Idle, 5).await.unwrap(),
        IntentOutcome::LowerPriority
    );
    assert_eq!(
        intent(Intent::End, 6).await.unwrap(),
        IntentOutcome::Applied
    );
    assert!(
        !world
            .directory
            .clear_intent(world.epoch, p, operation(1, 3))
            .await
            .unwrap()
    );
    assert!(
        world
            .directory
            .clear_intent(world.epoch, p, operation(1, 6))
            .await
            .unwrap()
    );
    let view = world.view(table.session).await;
    assert_eq!((view.intent, view.restart_pending), (None, false));
    // A Start in progress refuses `cancel`; a standing `cancel` refuses the Start.
    let request = world.start_request(&placed, 1, &[a, b], 1);
    world.start(&request).await;
    assert_eq!(
        intent(Intent::Cancel, 7).await.unwrap(),
        IntentOutcome::StartInProgress
    );
    let (second, second_placed, [c, d]) = world.lobby(2).await;
    assert_eq!(
        world
            .directory
            .begin_intent(
                world.epoch,
                second_placed.placement,
                Intent::Cancel,
                operation(2, 1)
            )
            .await
            .unwrap(),
        IntentOutcome::Applied
    );
    assert_eq!(
        world
            .start(&world.start_request(&second_placed, 1, &[c, d], 2))
            .await,
        StartAnswer::Refused(StartRefusal::Reason(StartReasonKey::TableClosing))
    );
    world
        .directory
        .record_ended(world.epoch, second_placed.placement, EndedOutcome::Cancel)
        .await
        .unwrap();
    assert_eq!(
        world
            .directory
            .end_session(
                world.epoch,
                second.session,
                SessionEnd::Cancel,
                Some(second_placed.placement),
                None
            )
            .await
            .unwrap(),
        EndAnswer::Ended
    );
    world
        .directory
        .record_ended(world.epoch, p, EndedOutcome::Cancel)
        .await
        .unwrap();
    assert_eq!(
        world
            .directory
            .end_session(
                world.epoch,
                table.session,
                SessionEnd::Cancel,
                Some(p),
                None
            )
            .await
            .unwrap(),
        EndAnswer::Refused(EndRefusal::StartInProgress)
    );
    // The outcome the host committed is kept whatever the intent says, once.
    assert_eq!(
        world
            .directory
            .record_ended(world.epoch, p, EndedOutcome::Cancel)
            .await
            .unwrap(),
        EndedRecord::Replayed
    );
    assert_eq!(
        world
            .directory
            .record_ended(world.epoch, p, EndedOutcome::Cancel)
            .await
            .unwrap(),
        EndedRecord::Replayed
    );
    assert_eq!(
        world
            .directory
            .record_ended(world.epoch, p, EndedOutcome::End)
            .await
            .unwrap(),
        EndedRecord::Refused
    );
    let view = world.view(table.session).await;
    assert_eq!(
        (view.state, view.ended_outcome),
        (Some(TableState::Releasing), Some(EndedOutcome::Cancel))
    );
    // A clean release leaves the owner clean (the next claim needs no reconstruction); an unclean
    // one makes the next claim reconstruct money.
    assert!(
        world
            .directory
            .release_clean(world.epoch, p, &token_of(1))
            .await
            .unwrap()
    );
    assert!(
        !world
            .directory
            .release_clean(world.epoch, p, &token_of(1))
            .await
            .unwrap()
    );
    assert!(matches!(
        world
            .directory
            .replace(
                world.epoch,
                table.session,
                operation(1, 20),
                3,
                Duration::from_secs(600),
                limits()
            )
            .await
            .unwrap(),
        Replacement::Entered(Entry::Queued { .. })
    ));
    let again = world
        .directory
        .place(world.epoch, &world.request(3))
        .await
        .unwrap()
        .unwrap();
    assert!(!world.claim(&again, 3).await.money_needs_reconstruction);
    world
        .directory
        .confirm_released(
            world.epoch,
            again.placement,
            ReleaseCause::Failed(PlacementCause::ExitedEarly),
        )
        .await
        .unwrap();
    world
        .directory
        .replace(
            world.epoch,
            table.session,
            operation(1, 21),
            3,
            Duration::from_secs(600),
            limits(),
        )
        .await
        .unwrap();
    let third = world
        .directory
        .place(world.epoch, &world.request(4))
        .await
        .unwrap()
        .unwrap();
    assert!(world.claim(&third, 4).await.money_needs_reconstruction);
    assert!(
        world
            .directory
            .freeze_money(world.epoch, third.placement, &token_of(4))
            .await
            .unwrap()
    );
    assert_eq!(
        world
            .text(
                "SELECT money_state FROM df_runtime.campaign_owners WHERE campaign_id = $1",
                &[&table.campaign]
            )
            .await,
        "frozen"
    );
    assert!(
        !world
            .directory
            .freeze_money(world.epoch, third.placement, &token_of(4))
            .await
            .unwrap(),
        "only a reconstructing owner can be frozen"
    );
    world.finish().await;
}

#[tokio::test]
async fn the_idle_and_abandon_clocks_and_a_committed_end_race_on_the_database_clock() {
    let world = World::new(true).await;
    let (table, placed, _) = world.lobby(1).await;
    let session = table.session;
    let due = |wake: u64, idle: u64, abandon: u64| {
        world.directory.due(
            world.epoch,
            Duration::from_secs(wake),
            Duration::from_secs(idle),
            Duration::from_secs(abandon),
        )
    };
    // Just ready: inside the wake grace and the idle window, nothing is due.
    assert!(due(300, 900, 43_200).await.unwrap().is_empty());
    // Twenty minutes ready with no phone: idle. A phone seen resets the clock; the presence write
    // is coalesced to a minute.
    world
        .back_date(
            "UPDATE df_runtime.table_host_placements \
             SET ready_at = ready_at - interval '20 minutes' WHERE session_id = $1",
            &session,
        )
        .await;
    assert_eq!(
        due(300, 900, 43_200).await.unwrap(),
        vec![Due {
            session,
            placement: Some(placed.placement),
            kind: DueKind::Idle
        }]
    );
    world
        .directory
        .presence(world.epoch, session, true)
        .await
        .unwrap();
    assert!(due(300, 900, 43_200).await.unwrap().is_empty());
    let seen = world
        .text(
            "SELECT last_phone_seen_at::text FROM df_runtime.table_session_presence",
            &[],
        )
        .await;
    world
        .directory
        .presence(world.epoch, session, true)
        .await
        .unwrap();
    assert_eq!(
        world
            .text(
                "SELECT last_phone_seen_at::text FROM df_runtime.table_session_presence",
                &[]
            )
            .await,
        seen
    );
    world
        .back_date(
            "UPDATE df_runtime.table_session_presence \
             SET last_phone_seen_at = clock_timestamp() - interval '20 minutes' \
             WHERE session_id = $1",
            &session,
        )
        .await;
    assert_eq!(due(300, 900, 43_200).await.unwrap().len(), 1);
    // A table that became ready two minutes ago is inside the wake grace whatever the phones did.
    world
        .back_date(
            "UPDATE df_runtime.table_host_placements \
             SET ready_at = clock_timestamp() - interval '2 minutes' WHERE session_id = $1",
            &session,
        )
        .await;
    assert!(due(300, 900, 43_200).await.unwrap().is_empty());
    // An intent in flight is not due again.
    world
        .back_date(
            "UPDATE df_runtime.table_host_placements \
             SET ready_at = clock_timestamp() - interval '1 hour' WHERE session_id = $1",
            &session,
        )
        .await;
    world
        .directory
        .begin_intent(world.epoch, placed.placement, Intent::Idle, operation(1, 1))
        .await
        .unwrap();
    assert!(due(300, 900, 43_200).await.unwrap().is_empty());
    // The host commits End and dies: the End obligation survives, and no abandon may record
    // `abandoned` over it, however long nobody came.
    world
        .directory
        .record_ended(world.epoch, placed.placement, EndedOutcome::End)
        .await
        .unwrap();
    world
        .directory
        .confirm_released(
            world.epoch,
            placed.placement,
            ReleaseCause::Failed(PlacementCause::ExitedEarly),
        )
        .await
        .unwrap();
    world
        .back_date(
            "UPDATE df_runtime.table_session_presence \
             SET opened_at = clock_timestamp() - interval '13 hours', last_phone_seen_at = NULL \
             WHERE session_id = $1",
            &session,
        )
        .await;
    assert_eq!(
        due(300, 900, 43_200).await.unwrap(),
        vec![Due {
            session,
            placement: Some(placed.placement),
            kind: DueKind::EndPending
        }]
    );
    assert_eq!(
        world
            .directory
            .end_session(
                world.epoch,
                session,
                SessionEnd::Abandoned,
                None,
                Some(Duration::from_secs(43_200))
            )
            .await
            .unwrap(),
        EndAnswer::Refused(EndRefusal::EndCommitted)
    );
    // The loop re-places the table, the booted head reports End, and the End is applied.
    world
        .directory
        .replace(
            world.epoch,
            session,
            operation(1, 2),
            3,
            Duration::from_secs(600),
            limits(),
        )
        .await
        .unwrap();
    let again = world
        .directory
        .place(world.epoch, &world.request(9))
        .await
        .unwrap()
        .unwrap();
    world.claim(&again, 9).await;
    world
        .directory
        .record_ended(world.epoch, again.placement, EndedOutcome::End)
        .await
        .unwrap();
    assert_eq!(
        world
            .directory
            .end_session(
                world.epoch,
                session,
                SessionEnd::End,
                Some(again.placement),
                None
            )
            .await
            .unwrap(),
        EndAnswer::Ended
    );
    assert!(due(300, 900, 43_200).await.unwrap().is_empty());
    // A never-ready lobby is abandoned after twelve hours, only once no row is live.
    let (second, second_placed, _) = world.lobby(2).await;
    world
        .back_date(
            "UPDATE df_runtime.table_session_presence \
             SET opened_at = clock_timestamp() - interval '13 hours' WHERE session_id = $1",
            &second.session,
        )
        .await;
    assert!(
        due(300, 900, 43_200)
            .await
            .unwrap()
            .iter()
            .all(|due| due.kind != DueKind::Abandon)
    );
    assert_eq!(
        world
            .directory
            .end_session(
                world.epoch,
                second.session,
                SessionEnd::Abandoned,
                None,
                Some(Duration::from_secs(43_200))
            )
            .await
            .unwrap(),
        EndAnswer::Refused(EndRefusal::TableLive)
    );
    world
        .directory
        .confirm_released(
            world.epoch,
            second_placed.placement,
            ReleaseCause::Failed(PlacementCause::ExitedEarly),
        )
        .await
        .unwrap();
    assert_eq!(
        due(300, 900, 43_200).await.unwrap(),
        vec![Due {
            session: second.session,
            placement: None,
            kind: DueKind::Abandon
        }]
    );
    assert_eq!(
        world
            .directory
            .end_session(
                world.epoch,
                second.session,
                SessionEnd::Abandoned,
                None,
                Some(Duration::from_secs(43_200))
            )
            .await
            .unwrap(),
        EndAnswer::Ended
    );
    assert_eq!(world.view(second.session).await.session_phase, "ended");
    world.finish().await;
}

#[tokio::test]
async fn an_idle_placed_table_charges_nothing_over_an_idle_hour_on_the_real_finance_schema() {
    let world = World::new(true).await;
    let (table, placed, _) = world.lobby(1).await;
    // An active session with an open meter segment, and a funding read that would pay for another
    // hour, so a roll would visibly open the next segment.
    world
        .sql(
            "UPDATE df_runtime.table_sessions SET phase = 'active' WHERE session_id = $1",
            &[&table.session.as_bytes().as_slice()],
        )
        .await;
    world
        .sql(
            "INSERT INTO df_runtime.meter_segments (tenant_id, session_id, opened_at) \
             VALUES ($1, $2, clock_timestamp() - interval '2 hours')",
            &[&table.tenant, &table.session.as_bytes().as_slice()],
        )
        .await;
    world
        .admin
        .client
        .batch_execute(
            "CREATE OR REPLACE FUNCTION df_runtime.meter_funded_until(\
             p_tenant_id bytea, p_campaign_id bytea, p_session_id bytea) RETURNS timestamptz \
             LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog, df_runtime, \
             pg_temp \
             AS $$ SELECT clock_timestamp() + interval '1 hour' $$",
        )
        .await
        .unwrap();
    let progress_before = world
        .text(
            "SELECT last_progress_at::text FROM df_runtime.campaign_owners",
            &[],
        )
        .await;
    assert_eq!(
        (
            world.segments("IS NULL").await,
            world.segments("IS NOT NULL").await
        ),
        (1, 0)
    );
    // An idle hour of renewals every five minutes.
    for _ in 0..12 {
        assert!(
            world
                .directory
                .renew(
                    world.epoch,
                    placed.placement,
                    &token_of(1),
                    Duration::from_secs(300)
                )
                .await
                .unwrap()
                .is_some()
        );
    }
    assert_eq!(
        (
            world.segments("IS NULL").await,
            world.segments("IS NOT NULL").await
        ),
        (1, 0),
        "no segment rolled or opened"
    );
    assert_eq!(
        world
            .text(
                "SELECT last_progress_at::text FROM df_runtime.campaign_owners",
                &[]
            )
            .await,
        progress_before,
        "no progress was claimed"
    );
    for (table_name, filter) in [
        ("finance.meter_segment_priced", "true"),
        (
            "finance.journal_entry",
            "kind IN ('meter_hold', 'meter_charge')",
        ),
        (
            "finance.session_funding",
            "meter_priced_ms <> 0 OR meter_charged_micro_dollars <> 0",
        ),
    ] {
        assert_eq!(
            world
                .count(
                    &format!("SELECT count(*) FROM {table_name} WHERE {filter}"),
                    &[]
                )
                .await,
            0,
            "{table_name}"
        );
    }
    // The control: the legacy renewal with a roll over the same state does roll the segment.
    let claim = world
        .admin
        .client
        .query_one(
            "SELECT recovery_epoch, claim_seq FROM df_runtime.campaign_owners \
             WHERE campaign_id = $1",
            &[&table.campaign],
        )
        .await
        .unwrap();
    let (epoch, seq): (i64, i64) = (claim.get(0), claim.get(1));
    world
        .admin
        .client
        .batch_execute(&format!(
            "BEGIN; SELECT set_config('df.placement_token', '{}', true); \
             SELECT * FROM df_runtime.renew('\\x{}'::bytea, '\\x{}'::bytea, {epoch}, {seq}, \
             '\\x{}'::bytea, 300, true, true, 300); COMMIT",
            token_of(1),
            hex(&table.tenant),
            hex(&table.campaign),
            hex(placed.placement.as_bytes()),
        ))
        .await
        .unwrap();
    assert_eq!(
        world.segments("IS NOT NULL").await,
        1,
        "a metered renewal rolls the segment"
    );
    assert_eq!(world.segments("IS NULL").await, 1);
    // Ending the session closes whatever is open.
    world
        .directory
        .record_ended(world.epoch, placed.placement, EndedOutcome::End)
        .await
        .unwrap();
    assert_eq!(
        world
            .directory
            .end_session(
                world.epoch,
                table.session,
                SessionEnd::End,
                Some(placed.placement),
                None
            )
            .await
            .unwrap(),
        EndAnswer::Ended
    );
    assert_eq!(world.segments("IS NULL").await, 0);
    world.finish().await;
}

#[tokio::test]
async fn every_typed_cause_and_key_the_wire_names_is_one_the_database_accepts() {
    let world = World::new(false).await;
    let causes = world
        .constraint("table_host_placements", "release_cause")
        .await;
    for cause in PlacementCause::ALL {
        assert!(
            causes.contains(&format!("'{}'", cause.key())),
            "{}",
            cause.key()
        );
    }
    for key in ["clean", "lease_expired", "restart_forced"] {
        assert!(causes.contains(&format!("'{key}'")), "{key}");
    }
    let refusals = world.constraint("table_operations", "cause").await;
    for refusal in [
        EnterRefusal::Capacity,
        EnterRefusal::NotFunded,
        EnterRefusal::Cancelled,
        EnterRefusal::NotManager,
        EnterRefusal::CutoverMissing,
        EnterRefusal::LegacyOwnerLive,
        EnterRefusal::Erased,
        EnterRefusal::AccountBusy,
    ] {
        assert!(
            refusals.contains(&format!("'{}'", refusal.key())),
            "{}",
            refusal.key()
        );
    }
    let ops = world.constraint("table_funding_commands", "op").await;
    for op in [
        FundingOp::OpenLobbyReservation,
        FundingOp::OpenRunFunding,
        FundingOp::RevertRunFunding,
        FundingOp::CloseSessionFunding,
    ] {
        assert!(ops.contains(&format!("'{}'", op.key())), "{}", op.key());
    }
    world.finish().await;
}

impl World {
    async fn frozen(&self, session: SessionId, member: MemberId) -> i64 {
        self.count(
            "SELECT count(*) FROM campaigns.lobby_member \
             WHERE session_id = $1 AND member_id = $2 AND frozen_at_ms IS NOT NULL",
            &[
                &session.as_bytes().as_slice(),
                &member.as_bytes().as_slice(),
            ],
        )
        .await
    }

    async fn segments(&self, closed: &str) -> i64 {
        self.count(
            &format!("SELECT count(*) FROM df_runtime.meter_segments WHERE closed_at {closed}"),
            &[],
        )
        .await
    }

    async fn constraint(&self, table: &str, column: &str) -> String {
        self.text(
            &format!(
                "SELECT string_agg(pg_get_constraintdef(oid), ' ') FROM pg_constraint \
                  WHERE conrelid = 'df_runtime.{table}'::regclass AND contype = 'c' \
                    AND pg_get_constraintdef(oid) LIKE '%{column}%'"
            ),
            &[],
        )
        .await
    }
}

// Round 2 (the Sol round-1 verdict, `artifacts/tmp/prod/D0/code1-verdict.md`).

impl World {
    /// Waits until `count` sessions of this database are blocked on a lock.
    async fn wait_for_lock_waiters(&self, count: i64) {
        for _ in 0..200 {
            let waiting = self
                .count(
                    "SELECT count(*) FROM pg_stat_activity \
                     WHERE datname = current_database() AND wait_event_type = 'Lock'",
                    &[],
                )
                .await;
            if waiting >= count {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("{count} sessions never waited on a lock");
    }

    async fn second_directory(&self) -> TablePlacementDirectory {
        TablePlacementDirectory::open(
            &DirectoryTarget::new(format!(
                "host=127.0.0.1 port=55911 user=postgres dbname={}",
                self.database
            )),
            &TRANSPORT,
            Some("df_table_placer"),
        )
        .await
        .unwrap()
    }
}

#[tokio::test]
async fn a_stale_placer_cannot_commit_behind_a_takeover() {
    let world = World::new(true).await;
    let table = world.campaign(1, None).await;
    assert!(matches!(world.enter(&table, 1).await, Entry::Queued { .. }));
    world.fund(table.session).await;
    let session = table.session.as_bytes().to_vec();
    // A writer has passed the epoch check and holds its transaction open.
    let writer = world.placer_connection().await;
    writer.client.batch_execute("BEGIN").await.unwrap();
    writer
        .client
        .query(
            "SELECT df_runtime.table_presence($1, $2, true)",
            &[&world.epoch.get(), &session],
        )
        .await
        .unwrap();
    // The takeover waits for it. A placement by the old epoch queues at the same time.
    let new_placer = world.second_directory().await;
    let takeover = tokio::spawn(async move {
        new_placer
            .takeover("placer-a", Duration::from_secs(300))
            .await
    });
    world.wait_for_lock_waiters(1).await;
    let old_placer = world.second_directory().await;
    let (old_epoch, request) = (world.epoch, world.request(1));
    let late = tokio::spawn(async move { old_placer.place(old_epoch, &request).await });
    writer.client.batch_execute("COMMIT").await.unwrap();
    let (epoch, _) = takeover.await.unwrap().unwrap().unwrap();
    assert_eq!(epoch.get(), world.epoch.get() + 1);
    // Whichever of the two the database ran first, no live row carries the old epoch: the
    // placement either failed as stale or committed before the takeover and was re-stamped by it.
    match late.await.unwrap() {
        Err(DirectoryError::StalePlacer) | Ok(None | Some(_)) => {}
        Err(other) => panic!("unexpected {other:?}"),
    }
    assert_eq!(
        world
            .count(
                "SELECT count(*) FROM df_runtime.table_host_placements \
                 WHERE state <> 'released' AND placer_epoch <> $1",
                &[&epoch.get()]
            )
            .await,
        0
    );
    // And once the takeover has committed, the old epoch writes nothing at all.
    assert_eq!(
        world.directory.place(world.epoch, &world.request(2)).await,
        Err(DirectoryError::StalePlacer)
    );
    world.finish().await;
}

#[tokio::test]
async fn the_legacy_placement_and_the_hosted_entry_serialize_on_the_owner_lock() {
    let world = World::new(true).await;
    let table = world.campaign(1, None).await;
    let worker = id(0xc0, 1).to_vec();
    world
        .sql(
            "SELECT df_runtime.worker_heartbeat($1, 'legacy-runner', 4)",
            &[&worker],
        )
        .await;
    world
        .sql(
            "SELECT df_runtime.request_placement($1, $2)",
            &[&table.tenant, &table.campaign],
        )
        .await;
    // The hosted entry holds the owner lock and has not committed its marker.
    let entering = world.placer_connection().await;
    entering.client.batch_execute("BEGIN").await.unwrap();
    entering
        .client
        .query(
            "SELECT * FROM df_runtime.table_queue_enter($1, $2, $3, $4, 16, 600, 86400)",
            &[
                &world.epoch.get(),
                &table.session.as_bytes().as_slice(),
                &operation(1, 1).as_bytes().as_slice(),
                &table.host_member.as_bytes().as_slice(),
            ],
        )
        .await
        .unwrap();
    let legacy = Connection::open(&world.config, &TRANSPORT).await.unwrap();
    let (tenant, campaign, digest) = (
        table.tenant.clone(),
        table.campaign.clone(),
        Sha256::digest([0xc0_u8; 32]).to_vec(),
    );
    let placing = tokio::spawn(async move {
        legacy
            .client
            .query(
                "SELECT * FROM df_runtime.place($1, $2, $3, $4, $5, 120)",
                &[&tenant, &campaign, &id(0xc0, 2).to_vec(), &worker, &digest],
            )
            .await
            .map(|rows| rows.len())
    });
    world.wait_for_lock_waiters(1).await;
    entering.client.batch_execute("COMMIT").await.unwrap();
    assert_eq!(
        placing.await.unwrap().unwrap(),
        0,
        "the legacy placement waited, then saw the hosted marker"
    );
    world.finish().await;
}

#[tokio::test]
async fn an_end_needs_this_sessions_placement_and_its_committed_outcome() {
    let world = World::new(true).await;
    let (first, first_placed, _) = world.lobby(1).await;
    let (second, _, _) = world.lobby(2).await;
    let end = |session: SessionId, placement: PlacementId| {
        world
            .directory
            .end_session(world.epoch, session, SessionEnd::End, Some(placement), None)
    };
    assert_eq!(
        end(first.session, first_placed.placement).await.unwrap(),
        EndAnswer::Refused(EndRefusal::EndNotCommitted),
        "no committed End from the host"
    );
    world
        .directory
        .record_ended(world.epoch, first_placed.placement, EndedOutcome::End)
        .await
        .unwrap();
    assert_eq!(
        end(second.session, first_placed.placement).await.unwrap(),
        EndAnswer::Refused(EndRefusal::AuthorityChanged),
        "another campaign's fence ends nothing"
    );
    assert_eq!(world.view(second.session).await.session_phase, "lobby");
    assert_eq!(
        end(first.session, first_placed.placement).await.unwrap(),
        EndAnswer::Ended
    );
    assert_eq!(
        world
            .count(
                "SELECT count(*) FROM df_runtime.table_funding_commands \
                 WHERE session_id = $1 AND op = 'close_session_funding'",
                &[&second.session.as_bytes().as_slice()]
            )
            .await,
        0
    );
    world.finish().await;
}

#[tokio::test]
async fn the_funding_cap_never_blocks_a_close_and_a_refused_entry_leaves_no_command() {
    let world = World::new(true).await;
    let table = world.campaign(1, None).await;
    assert_eq!(world.enter(&table, 1).await, Entry::Queued { position: 1 });
    world.fund(table.session).await;
    // Fill the list to its limit for ordinary commands.
    world
        .sql(
            "INSERT INTO df_runtime.table_funding_commands \
             (session_id, seq, op, state, created_at, resolved_at) \
             SELECT $1, n, 'open_lobby_reservation', 'applied', clock_timestamp(), \
                    clock_timestamp() \
               FROM generate_series(100, 290) AS n",
            &[&table.session.as_bytes().as_slice()],
        )
        .await;
    world
        .sql(
            "UPDATE df_runtime.table_session_funding \
             SET reservation_expires_at = clock_timestamp() - interval '1 second'",
            &[],
        )
        .await;
    assert_eq!(
        world
            .directory
            .enter(
                world.epoch,
                table.session,
                operation(1, 2),
                table.host_member,
                limits()
            )
            .await,
        Err(DirectoryError::CommandListFull)
    );
    // The session can still be ended: its close is a cleanup command.
    world
        .directory
        .cancel_queued(world.epoch, table.session)
        .await
        .unwrap();
    world
        .back_date(
            "UPDATE df_runtime.table_session_presence \
             SET opened_at = clock_timestamp() - interval '13 hours' WHERE session_id = $1",
            &table.session,
        )
        .await;
    assert_eq!(
        world
            .directory
            .end_session(
                world.epoch,
                table.session,
                SessionEnd::Abandoned,
                None,
                Some(Duration::from_secs(43_200))
            )
            .await
            .unwrap(),
        EndAnswer::Ended
    );
    assert_eq!(
        world.next(table.session).await.op,
        FundingOp::CloseSessionFunding
    );
    // A refused capacity entry appends no reservation.
    let (first, second) = (world.campaign(2, None).await, world.campaign(3, None).await);
    let one = QueueLimits {
        max_waiting: 1,
        ..limits()
    };
    for (table, expected) in [(&first, 1), (&second, 0)] {
        let entry = world
            .directory
            .enter(
                world.epoch,
                table.session,
                operation(table.tag, 1),
                table.host_member,
                one,
            )
            .await
            .unwrap();
        assert_eq!(matches!(entry, Entry::Queued { .. }), expected == 1);
        assert_eq!(
            world
                .count(
                    "SELECT count(*) FROM df_runtime.table_funding_commands WHERE session_id = $1",
                    &[&table.session.as_bytes().as_slice()]
                )
                .await,
            expected
        );
    }
    world.finish().await;
}

#[tokio::test]
async fn two_sweepers_append_one_close() {
    let world = World::new(true).await;
    let (table, _, _) = world.lobby(1).await;
    world
        .sql(
            "UPDATE df_runtime.table_sessions SET phase = 'ended', ended_at = clock_timestamp() \
             WHERE session_id = $1",
            &[&table.session.as_bytes().as_slice()],
        )
        .await;
    let other = world.second_directory().await;
    let epoch = world.epoch;
    let (first, second) = tokio::join!(world.directory.sweep(epoch, 10), other.sweep(epoch, 10));
    first.unwrap();
    second.unwrap();
    assert_eq!(
        world
            .count(
                "SELECT count(*) FROM df_runtime.table_funding_commands \
                 WHERE op = 'close_session_funding'",
                &[]
            )
            .await,
        1
    );
    world.finish().await;
}

#[tokio::test]
async fn promotion_uses_the_host_the_campaign_has_now() {
    let world = World::new(true).await;
    let table = world.campaign(1, None).await;
    let new_host = world.account(0x70, 0x10).await;
    let new_member = world
        .member(&table.campaign, &new_host, 0x70, "co_host")
        .await;
    assert_eq!(world.enter(&table, 1).await, Entry::Queued { position: 1 });
    world.fund(table.session).await;
    // A host transfer: the old host stays a co-host with the start delegation.
    world
        .sql(
            "UPDATE campaigns.campaign_member SET role = 'co_host', delegations = 2 \
             WHERE member_id = $1",
            &[&table.host_member.as_bytes().as_slice()],
        )
        .await;
    world
        .sql(
            "UPDATE campaigns.campaign_member SET role = 'host' WHERE member_id = $1",
            &[&new_member.as_bytes().as_slice()],
        )
        .await;
    let placed = world
        .directory
        .place(world.epoch, &world.request(1))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(placed.account.as_bytes().to_vec(), new_host);
    world.finish().await;
}

#[tokio::test]
async fn the_adapter_hands_over_the_lease_the_token_contract_and_the_rows_to_rebuild_from() {
    let world = World::new(true).await;
    let (table, placed, _) = world.lobby(1).await;
    let claimed = world.claim(&placed, 1).await;
    assert!(claimed.replayed);
    let before = claimed.lease_until_ms;
    let renewed = world
        .directory
        .renew(
            world.epoch,
            placed.placement,
            &token_of(1),
            Duration::from_secs(300),
        )
        .await
        .unwrap()
        .expect("renewed");
    assert!(renewed >= before, "the renewal's end is handed back");
    // The token contract: a repeat and a clean release both answer only to the placement token.
    assert!(
        world
            .directory
            .claim(
                world.epoch,
                placed.placement,
                &token_of(9),
                Duration::from_secs(300),
                id(1, 1)
            )
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        !world
            .directory
            .release_clean(world.epoch, placed.placement, &token_of(9))
            .await
            .unwrap()
    );
    // After a takeover the new placer rebuilds from the rows alone.
    let (second, _) = world
        .directory
        .takeover("placer-a", Duration::from_secs(300))
        .await
        .unwrap()
        .unwrap();
    let live = world.directory.live(second).await.unwrap();
    assert_eq!(live.len(), 1);
    let record = &live[0];
    assert_eq!(
        (
            record.placement,
            record.session,
            record.slot,
            record.port,
            record.control_port,
            record.generation,
            record.revision.as_str(),
            record.state,
            record.desired,
            record.fence
        ),
        (
            placed.placement,
            table.session,
            0,
            20_000,
            21_000,
            1,
            "r1",
            TableState::Ready,
            DesiredProcess::Run,
            Some((claimed.recovery_epoch, claimed.claim_seq))
        )
    );
    assert!(
        world
            .directory
            .release_clean(second, placed.placement, &token_of(1))
            .await
            .unwrap()
    );
    assert!(world.directory.live(second).await.unwrap().is_empty());
    world.finish().await;
}

#[tokio::test]
async fn an_abort_reason_is_closed_and_its_replay_decodes() {
    let world = World::new(true).await;
    let (table, placed, [a, b]) = world.lobby(1).await;
    let request = world.start_request(&placed, 1, &[a, b], 1);
    world.start(&request).await;
    world.fund(table.session).await;
    assert!(
        world
            .directory
            .abort_start(
                world.epoch,
                placed.placement,
                table.session,
                id(1, 0x66),
                AbortReason::HostAborted
            )
            .await
            .unwrap()
    );
    assert_eq!(
        world.start(&request).await,
        StartAnswer::Refused(StartRefusal::Aborted(AbortReason::HostAborted)),
        "the replay of an aborted request names the stored reason"
    );
    let error = world
        .admin
        .client
        .execute(
            "UPDATE df_runtime.table_start_decisions SET reason = 'anything'",
            &[],
        )
        .await
        .unwrap_err();
    assert_eq!(error.code().map(|code| code.code()), Some("23514"));
    world.finish().await;
}

#[tokio::test]
async fn an_abandon_rechecks_presence_and_a_queued_wake_under_the_lock() {
    let world = World::new(true).await;
    let table = world.campaign(1, None).await;
    assert!(matches!(world.enter(&table, 1).await, Entry::Queued { .. }));
    world
        .directory
        .cancel_queued(world.epoch, table.session)
        .await
        .unwrap();
    world
        .back_date(
            "UPDATE df_runtime.table_session_presence \
             SET opened_at = clock_timestamp() - interval '13 hours' WHERE session_id = $1",
            &table.session,
        )
        .await;
    let window = Some(Duration::from_secs(43_200));
    let abandon = || {
        world.directory.end_session(
            world.epoch,
            table.session,
            SessionEnd::Abandoned,
            None,
            window,
        )
    };
    // It was due; a phone shows up before the write.
    assert_eq!(
        world
            .directory
            .due(
                world.epoch,
                Duration::from_secs(300),
                Duration::from_secs(900),
                Duration::from_secs(43_200)
            )
            .await
            .unwrap()
            .len(),
        1
    );
    world
        .directory
        .presence(world.epoch, table.session, true)
        .await
        .unwrap();
    assert_eq!(
        abandon().await.unwrap(),
        EndAnswer::Refused(EndRefusal::PresenceFresh)
    );
    // Quiet again, but a wake was accepted meanwhile.
    world
        .back_date(
            "UPDATE df_runtime.table_session_presence \
             SET last_phone_seen_at = NULL WHERE session_id = $1",
            &table.session,
        )
        .await;
    assert!(matches!(world.enter(&table, 2).await, Entry::Queued { .. }));
    assert_eq!(
        abandon().await.unwrap(),
        EndAnswer::Refused(EndRefusal::WakeQueued)
    );
    world
        .directory
        .cancel_queued(world.epoch, table.session)
        .await
        .unwrap();
    assert_eq!(abandon().await.unwrap(), EndAnswer::Ended);
    world.finish().await;
}

#[tokio::test]
async fn the_placer_role_may_execute_exactly_the_listed_functions() {
    let world = World::new(true).await;
    let mut granted: Vec<String> = world
        .admin
        .client
        .query(
            "SELECT p.proname FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
              WHERE n.nspname = 'df_runtime' \
                AND has_function_privilege('df_table_placer', p.oid, 'EXECUTE') \
              ORDER BY 1",
            &[],
        )
        .await
        .unwrap()
        .iter()
        .map(|row| row.get(0))
        .collect();
    let mut expected: Vec<String> = [
        "table_takeover",
        "table_placer_renew",
        "table_worker_register",
        "table_queue_enter",
        "table_queue_cancel",
        "table_place",
        "table_claim",
        "table_renew",
        "table_advance",
        "table_observe",
        "table_set_desired",
        "table_begin_intent",
        "table_clear_intent",
        "table_record_ended",
        "table_release_clean",
        "table_confirm_released",
        "table_expired",
        "table_replace",
        "table_funding_next",
        "table_funding_result",
        "table_start",
        "table_session_activate",
        "table_abort_start",
        "table_check_party",
        "table_session_end",
        "table_cancel_lobby",
        "table_new_links",
        "table_presence",
        "table_idle_due",
        "table_sweep",
        "table_view",
        "table_operation",
        "table_reconstruction_deadline",
        "table_live",
        "table_operator_fleet",
        "table_operator_tables",
        "table_operator_placements",
        "table_operator_commands",
    ]
    .iter()
    .map(|name| (*name).to_owned())
    .collect();
    granted.sort();
    expected.sort();
    assert_eq!(granted, expected);
    world.finish().await;
}

// Round 3 (Sol round 2, `artifacts/tmp/prod/D0/code2-verdict.md`).

#[tokio::test]
async fn the_legacy_placement_waits_for_a_first_hosted_entry_even_with_no_owner_row() {
    let world = World::new(true).await;
    let table = world.campaign(1, None).await;
    let worker = id(0xc0, 1).to_vec();
    world
        .sql(
            "SELECT df_runtime.worker_heartbeat($1, 'legacy-runner', 4)",
            &[&worker],
        )
        .await;
    assert_eq!(
        world
            .count("SELECT count(*) FROM df_runtime.campaign_owners", &[])
            .await,
        0,
        "no owner row exists yet"
    );
    let entering = world.placer_connection().await;
    entering.client.batch_execute("BEGIN").await.unwrap();
    entering
        .client
        .query(
            "SELECT * FROM df_runtime.table_queue_enter($1, $2, $3, $4, 16, 600, 86400)",
            &[
                &world.epoch.get(),
                &table.session.as_bytes().as_slice(),
                &operation(1, 1).as_bytes().as_slice(),
                &table.host_member.as_bytes().as_slice(),
            ],
        )
        .await
        .unwrap();
    let legacy = Connection::open(&world.config, &TRANSPORT).await.unwrap();
    let (tenant, campaign, digest) = (
        table.tenant.clone(),
        table.campaign.clone(),
        Sha256::digest([0xc0_u8; 32]).to_vec(),
    );
    let placing = tokio::spawn(async move {
        legacy
            .client
            .query(
                "SELECT * FROM df_runtime.place($1, $2, $3, $4, $5, 120)",
                &[&tenant, &campaign, &id(0xc0, 2).to_vec(), &worker, &digest],
            )
            .await
            .map(|rows| rows.len())
    });
    world.wait_for_lock_waiters(1).await;
    entering.client.batch_execute("COMMIT").await.unwrap();
    assert_eq!(placing.await.unwrap().unwrap(), 0);
    world.finish().await;
}

#[tokio::test]
async fn reopening_a_table_cannot_deadlock_with_a_start_that_holds_the_owner() {
    let world = World::new(true).await;
    let (table, placed, _) = world.lobby(1).await;
    // A Start holds the owner share lock and will ask for the session next.
    let start = Connection::open(&world.config, &TRANSPORT).await.unwrap();
    start.client.batch_execute("BEGIN").await.unwrap();
    start
        .client
        .query(
            "SELECT 1 FROM df_runtime.campaign_owners WHERE campaign_id = $1 FOR SHARE",
            &[&table.campaign],
        )
        .await
        .unwrap();
    let reopening = world.second_directory().await;
    let (epoch, session, manager) = (world.epoch, table.session, table.host_member);
    let reopened = tokio::spawn(async move {
        reopening
            .enter(epoch, session, operation(1, 9), manager, limits())
            .await
    });
    world.wait_for_lock_waiters(1).await;
    // The reopen waits on the owner without holding the session, so the Start gets it.
    start
        .client
        .query(
            "SELECT 1 FROM df_runtime.table_sessions WHERE session_id = $1 FOR UPDATE",
            &[&table.session.as_bytes().as_slice()],
        )
        .await
        .unwrap();
    start.client.batch_execute("COMMIT").await.unwrap();
    assert_eq!(
        reopened.await.unwrap().unwrap(),
        Entry::Placed(placed.placement)
    );
    world.finish().await;
}

#[tokio::test]
async fn upgrading_from_0084_maps_legacy_abort_reasons_before_the_check() {
    let world = World::open(true, true).await;
    for (attempt, reason) in [
        (1_i32, "host_cancelled"),
        (2, "aborted"),
        (3, "member_left"),
    ] {
        let tag = u8::try_from(attempt).unwrap();
        world
            .sql(
                "INSERT INTO df_runtime.table_start_decisions \
                 (session_id, attempt, bound_placement, outbox_id, prepared_digest, grant_id, \
                  roster, party_digest, state, reason, created_at) \
                 VALUES ($1, $2, $3, $3, decode(repeat('ab', 32), 'hex'), $4, ARRAY[$3::bytea], \
                         decode(repeat('cd', 32), 'hex'), 'aborted', $5, clock_timestamp())",
                &[
                    &id(1, 0x40).to_vec(),
                    &attempt,
                    &id(9, tag).to_vec(),
                    &id(8, tag).to_vec(),
                    &reason,
                ],
            )
            .await;
    }
    let mut admin = Connection::open(&world.config, &TRANSPORT).await.unwrap();
    crate::database::apply(&mut admin, crate::database::MIGRATIONS)
        .await
        .unwrap();
    let rows = world
        .admin
        .client
        .query(
            "SELECT reason FROM df_runtime.table_start_decisions ORDER BY attempt",
            &[],
        )
        .await
        .unwrap();
    let reasons: Vec<String> = rows.iter().map(|row| row.get(0)).collect();
    assert_eq!(reasons, ["host_aborted", "host_aborted", "member_left"]);
    assert!(
        world
            .admin
            .client
            .query_one(
                "SELECT convalidated FROM pg_constraint \
                 WHERE conname = 'table_start_decisions_reason_closed'",
                &[]
            )
            .await
            .unwrap()
            .get::<_, bool>(0)
    );
    world.finish().await;
}

#[tokio::test]
async fn a_lobby_with_a_full_command_list_is_skipped_and_marked_not_blocking_the_rest() {
    let world = World::new(true).await;
    let (stuck, other) = (world.campaign(1, None).await, world.campaign(2, None).await);
    assert!(matches!(world.enter(&stuck, 1).await, Entry::Queued { .. }));
    world.fund(stuck.session).await;
    assert!(matches!(world.enter(&other, 1).await, Entry::Queued { .. }));
    world.fund(other.session).await;
    world
        .sql(
            "INSERT INTO df_runtime.table_funding_commands \
             (session_id, seq, op, state, created_at, resolved_at) \
             SELECT $1, n, 'open_lobby_reservation', 'applied', clock_timestamp(), \
                    clock_timestamp() \
               FROM generate_series(100, 290) AS n",
            &[&stuck.session.as_bytes().as_slice()],
        )
        .await;
    world
        .sql(
            "UPDATE df_runtime.table_session_funding \
             SET reservation_expires_at = clock_timestamp() - interval '1 second' \
             WHERE session_id = $1",
            &[&stuck.session.as_bytes().as_slice()],
        )
        .await;
    let placed = world
        .directory
        .place(world.epoch, &world.request(1))
        .await
        .unwrap()
        .expect("the entry behind the stuck lobby is placed");
    assert_eq!(placed.session, other.session);
    let view = world.view(stuck.session).await;
    assert!(view.queue_blocked);
    assert_eq!(view.queue_position, 1);
    assert!(!world.view(other.session).await.queue_blocked);
    world.finish().await;
}

#[tokio::test]
async fn a_heartbeat_in_flight_wins_over_an_abandon_and_the_window_must_be_positive() {
    let world = World::new(true).await;
    let table = world.campaign(1, None).await;
    assert!(matches!(world.enter(&table, 1).await, Entry::Queued { .. }));
    world
        .directory
        .cancel_queued(world.epoch, table.session)
        .await
        .unwrap();
    world
        .back_date(
            "UPDATE df_runtime.table_session_presence \
             SET opened_at = clock_timestamp() - interval '13 hours' WHERE session_id = $1",
            &table.session,
        )
        .await;
    assert_eq!(
        world
            .directory
            .end_session(
                world.epoch,
                table.session,
                SessionEnd::Abandoned,
                None,
                Some(Duration::ZERO)
            )
            .await,
        Err(DirectoryError::Invalid)
    );
    let heartbeat = world.placer_connection().await;
    heartbeat.client.batch_execute("BEGIN").await.unwrap();
    heartbeat
        .client
        .query(
            "SELECT df_runtime.table_presence($1, $2, true)",
            &[&world.epoch.get(), &table.session.as_bytes().as_slice()],
        )
        .await
        .unwrap();
    let ender = world.second_directory().await;
    let (epoch, session) = (world.epoch, table.session);
    let abandon = tokio::spawn(async move {
        ender
            .end_session(
                epoch,
                session,
                SessionEnd::Abandoned,
                None,
                Some(Duration::from_secs(43_200)),
            )
            .await
    });
    world.wait_for_lock_waiters(1).await;
    heartbeat.client.batch_execute("COMMIT").await.unwrap();
    assert_eq!(
        abandon.await.unwrap().unwrap(),
        EndAnswer::Refused(EndRefusal::PresenceFresh)
    );
    world.finish().await;
}

#[tokio::test]
async fn a_reservation_with_half_its_life_left_is_renewed_by_a_phone_or_by_ready() {
    let world = World::new(true).await;
    let (table, placed, _) = world.lobby(1).await;
    let session = table.session;
    // Fresh: nothing to renew.
    world
        .directory
        .presence(world.epoch, session, true)
        .await
        .unwrap();
    assert!(
        world
            .directory
            .next_funding(world.epoch, session)
            .await
            .unwrap()
            .is_none()
    );
    let soon = "UPDATE df_runtime.table_session_funding \
        SET reservation_expires_at = clock_timestamp() + interval '1 hour' WHERE session_id = $1";
    world.back_date(soon, &session).await;
    world
        .directory
        .presence(world.epoch, session, false)
        .await
        .unwrap();
    assert!(
        world
            .directory
            .next_funding(world.epoch, session)
            .await
            .unwrap()
            .is_none()
    );
    world
        .directory
        .presence(world.epoch, session, true)
        .await
        .unwrap();
    world
        .directory
        .presence(world.epoch, session, true)
        .await
        .unwrap();
    let command = world.next(session).await;
    assert_eq!(
        (command.op, command.ttl_seconds),
        (FundingOp::OpenLobbyReservation, Some(86_400))
    );
    assert_eq!(
        world
            .count(
                "SELECT count(*) FROM df_runtime.table_funding_commands \
                 WHERE session_id = $1 AND state = 'pending'",
                &[&session.as_bytes().as_slice()]
            )
            .await,
        1,
        "one renewal at a time"
    );
    // The directory's expiry moves only when commerce answers.
    assert_eq!(
        world
            .count(
                "SELECT (reservation_expires_at < clock_timestamp() + interval '2 hours')\
                 ::int::bigint FROM df_runtime.table_session_funding WHERE session_id = $1",
                &[&session.as_bytes().as_slice()]
            )
            .await,
        1
    );
    world.fund(session).await;
    assert_eq!(
        world
            .count(
                "SELECT (reservation_expires_at > clock_timestamp() + interval '23 hours')\
                 ::int::bigint FROM df_runtime.table_session_funding WHERE session_id = $1",
                &[&session.as_bytes().as_slice()]
            )
            .await,
        1
    );
    // `ready` asks too.
    world.back_date(soon, &session).await;
    for state in [TableState::Draining, TableState::Ready] {
        world
            .directory
            .advance(world.epoch, placed.placement, state)
            .await
            .unwrap();
    }
    assert_eq!(
        world.next(session).await.op,
        FundingOp::OpenLobbyReservation
    );
    world.finish().await;
}

#[tokio::test]
async fn a_takeover_keeps_the_id_of_an_in_flight_drain_and_a_lapsed_placer_cannot_write() {
    let world = World::new(true).await;
    let (table, placed, _) = world.lobby(1).await;
    world
        .directory
        .begin_intent(
            world.epoch,
            placed.placement,
            Intent::Restart,
            operation(1, 5),
        )
        .await
        .unwrap();
    let (second, _) = world
        .directory
        .takeover("placer-a", Duration::from_secs(300))
        .await
        .unwrap()
        .unwrap();
    let live = world.directory.live(second).await.unwrap();
    assert_eq!(
        (live[0].intent, live[0].intent_id, live[0].restart_pending),
        (Some(Intent::Restart), Some(operation(1, 5)), true)
    );
    assert!(
        world
            .directory
            .clear_intent(second, placed.placement, operation(1, 5))
            .await
            .unwrap()
    );
    // A lease that has lapsed is no authority, and is not renewed.
    world
        .sql(
            "UPDATE df_runtime.table_placer_lease \
             SET lease_until = clock_timestamp() - interval '1 second'",
            &[],
        )
        .await;
    assert_eq!(
        world.directory.presence(second, table.session, true).await,
        Err(DirectoryError::StalePlacer)
    );
    assert!(
        !world
            .directory
            .renew_placer(second, Duration::from_secs(300))
            .await
            .unwrap()
    );
    let (third, _) = world
        .directory
        .takeover("placer-a", Duration::from_secs(300))
        .await
        .unwrap()
        .unwrap();
    assert!(
        world
            .directory
            .presence(third, table.session, true)
            .await
            .is_ok()
    );
    world.finish().await;
}

#[test]
fn a_directory_target_never_prints_its_connection_string() {
    let target = DirectoryTarget::new("host=db user=portal password=hunter2 dbname=x");
    assert!(!format!("{target:?}").contains("hunter2"));
    assert!(!format!("{target:#?}").contains("portal"));
}

// Live tables D1 (`planning/live-tables.md` 2.1-2.5, migration 0091).

#[tokio::test]
async fn the_operator_reads_list_live_queued_and_crashed_tables_and_find_any_session() {
    let world = World::new(true).await;
    let window = Duration::from_secs(600);
    // A ready table, a crashed one, a cleanly released one, then a queued one.
    let (ready, _, _) = world.lobby(1).await;
    let crashed = world.campaign(3, None).await;
    let placed = world.placed(&crashed, 3).await;
    assert!(
        world
            .directory
            .confirm_released(
                world.epoch,
                placed.placement,
                ReleaseCause::Failed(PlacementCause::SpawnFailed)
            )
            .await
            .unwrap()
    );
    let asleep = world.campaign(4, None).await;
    let placed = world.placed(&asleep, 4).await;
    assert!(
        world
            .directory
            .confirm_released(world.epoch, placed.placement, ReleaseCause::Clean)
            .await
            .unwrap()
    );
    let queued = world.campaign(2, None).await;
    assert_eq!(world.enter(&queued, 1).await, Entry::Queued { position: 1 });

    let rows = world
        .directory
        .operator_tables(None, 10, window)
        .await
        .unwrap();
    let find = |session: SessionId| rows.iter().find(|row| row.session == session);
    assert_eq!(rows.len(), 3, "the asleep table is not listed");
    assert!(find(asleep.session).is_none());
    let row = find(ready.session).expect("the ready table");
    let newest = row.newest.as_ref().expect("its row");
    assert_eq!(newest.state, TableState::Ready);
    assert_eq!(newest.machine.as_deref(), Some("m1"));
    assert_eq!((row.phase, row.queue), (SessionPhase::Lobby, None));
    assert_eq!(
        row.account,
        Some(AccountId::from_bytes(&ready.host_account).unwrap())
    );
    assert!(row.now_ms >= newest.requested_at_ms);
    let row = find(queued.session).expect("the queued table");
    assert!(row.newest.is_none());
    assert_eq!(row.queue.map(|queue| queue.position), Some(1));
    assert!(row.funding_pending.is_some(), "its lobby reservation waits");
    let row = find(crashed.session).expect("the crashed table");
    assert_eq!(
        row.newest.as_ref().and_then(|newest| newest.release_cause),
        Some(ReleaseCause::Failed(PlacementCause::SpawnFailed))
    );
    assert_eq!(row.unclean_in_window, 1);
    // The exact search reaches a session the list leaves out.
    let found = world
        .directory
        .operator_tables(Some(asleep.session), 1, window)
        .await
        .unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(
        found[0]
            .newest
            .as_ref()
            .and_then(|newest| newest.release_cause),
        Some(ReleaseCause::Clean)
    );
    // Bounded: the caller learns of truncation by asking for one more than it shows.
    assert_eq!(
        world
            .directory
            .operator_tables(None, 2, window)
            .await
            .unwrap()
            .len(),
        2
    );
    assert!(
        world
            .directory
            .operator_tables(None, 0, window)
            .await
            .is_err()
    );
    // The fleet header counts every row.
    let fleet = world.directory.operator_fleet().await.unwrap();
    assert_eq!(
        fleet.placer.map(|placer| placer.holder).as_deref(),
        Some("placer-a")
    );
    assert_eq!(
        fleet.machines,
        vec![MachineSlots {
            machine: "m1".to_owned(),
            used: 1,
            total: 4,
        }]
    );
    assert_eq!((fleet.queue_length, fleet.queue_blocked), (1, 0));
    assert!(fleet.queue_oldest_ms.is_some());
    // The detail's history and commands.
    assert_eq!(
        world
            .directory
            .operator_placements(crashed.session)
            .await
            .unwrap()
            .len(),
        1
    );
    let commands = world
        .directory
        .operator_commands(ready.session)
        .await
        .unwrap();
    assert!(commands.iter().any(|command| {
        command.op == FundingOp::OpenLobbyReservation && command.state == CommandState::Applied
    }));
    world.finish().await;
}

#[tokio::test]
async fn intent_at_follows_the_standing_intent() {
    let world = World::new(true).await;
    let (table, placed, _) = world.lobby(1).await;
    let window = Duration::from_secs(600);
    let intent_at = || async {
        world
            .directory
            .operator_tables(Some(table.session), 1, window)
            .await
            .unwrap()[0]
            .newest
            .as_ref()
            .unwrap()
            .intent_at_ms
    };
    assert_eq!(intent_at().await, None);
    let begin = |intent: Intent, tag: u8| {
        world
            .directory
            .begin_intent(world.epoch, placed.placement, intent, operation(1, tag))
    };
    assert_eq!(
        begin(Intent::Idle, 1).await.unwrap(),
        IntentOutcome::Applied
    );
    let first = intent_at().await.expect("set with the intent");
    world
        .back_date(
            "UPDATE df_runtime.table_host_placements SET intent_at = intent_at - interval '1 hour' \
             WHERE session_id = $1",
            &table.session,
        )
        .await;
    assert_eq!(intent_at().await, Some(first - 3_600_000));
    assert_eq!(
        begin(Intent::Restart, 2).await.unwrap(),
        IntentOutcome::Applied
    );
    assert!(
        intent_at().await.expect("still set") >= first,
        "a higher intent sets it again"
    );
    assert!(
        world
            .directory
            .clear_intent(world.epoch, placed.placement, operation(1, 2))
            .await
            .unwrap()
    );
    assert_eq!(intent_at().await, None, "cleared with the intent");
    // The column and the intent cannot disagree.
    let error = world
        .admin
        .client
        .execute(
            "UPDATE df_runtime.table_host_placements SET intent_at = clock_timestamp() \
             WHERE session_id = $1",
            &[&table.session.as_bytes().as_slice()],
        )
        .await
        .unwrap_err();
    assert_eq!(error.code().map(|code| code.code()), Some("23514"));
    world.finish().await;
}

#[tokio::test]
async fn the_operator_reads_return_no_secret_column() {
    let world = World::new(true).await;
    let rows = world
        .admin
        .client
        .query(
            "SELECT p.proname::text, a.name FROM pg_proc p \
             JOIN pg_namespace n ON n.oid = p.pronamespace \
             CROSS JOIN LATERAL unnest(p.proargnames, p.proargmodes::text[]) AS a(name, mode) \
             WHERE n.nspname = 'df_runtime' AND p.proname LIKE 'table_operator_%' AND a.mode = 't'",
            &[],
        )
        .await
        .unwrap();
    assert!(rows.len() > 40, "every operator read is checked");
    for row in rows {
        let (function, column): (String, String) = (row.get(0), row.get(1));
        for secret in [
            "token",
            "root",
            "port",
            "fence",
            "claim",
            "invocation",
            "epoch",
            "digest",
        ] {
            assert!(
                !column.contains(secret),
                "{function} returns {column}, which looks like a secret"
            );
        }
    }
    world.finish().await;
}
