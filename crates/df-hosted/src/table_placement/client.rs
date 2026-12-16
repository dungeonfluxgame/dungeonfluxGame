//! Placement directory client core: connection pool, errors, row decoding, and placer leadership.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio_postgres::{Config, Row, types::ToSql};

use df_campaign::table_link::PlacementId;
use df_persistence::postgres_tls::PostgresTransport;
use df_types::{MemberId, SessionId};

use crate::database::DatabaseError;

use super::{EnterRefusal, Entry, Result};

/// Where the directory lives: a PostgreSQL connection string (`host=... port=... user=...
/// dbname=...`). Our own type, so callers never name the database library's.
#[derive(Clone, PartialEq, Eq)]
pub struct DirectoryTarget(String);

impl std::fmt::Debug for DirectoryTarget {
    /// The connection string can carry a password: it is never printed.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("DirectoryTarget(redacted)")
    }
}

impl DirectoryTarget {
    /// Wraps a connection string; it is parsed when the directory opens.
    pub fn new(connection_string: impl Into<String>) -> Self {
        Self(connection_string.into())
    }
}

/// The placer's epoch: the proof, carried in every state change, that the caller still holds the
/// placement loop. Only [`TablePlacementDirectory::takeover`] makes one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct PlacerEpoch(pub(super) i64);

impl PlacerEpoch {
    /// The epoch's number, for logs.
    pub const fn get(self) -> i64 {
        self.0
    }
}

/// Why a directory call did not give an answer. Typed, so the loop can tell "stop, you lost the
/// loop" from "try again".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirectoryError {
    /// The database could not be reached or the call failed; nothing is known to have changed.
    Unavailable,
    /// The epoch is no longer current: another placer took over. Stop issuing requests.
    StalePlacer,
    /// The service is halting or restoring (`DF002`); repeat after a pause.
    Halting,
    /// A session's funding command list is full (`DF011`).
    CommandListFull,
    /// A deploy fact is missing: no cutover evidence or no registered worker for the machine
    /// (`DF012`).
    NotProvisioned,
    /// The arguments were refused (`22023`): a bug in the caller.
    Invalid,
    /// The database answered with a value this module does not know.
    Unexpected,
}

fn failure(error: &tokio_postgres::Error) -> DirectoryError {
    let code = error.code().map(tokio_postgres::error::SqlState::code);
    df_observe::record_audit_line(
        "hosted.table_placement_failed",
        format!(
            "PLACEMENT directory_failed sqlstate={}",
            code.unwrap_or("connection")
        ),
    );
    match code {
        Some("DF010") => DirectoryError::StalePlacer,
        Some("DF002") => DirectoryError::Halting,
        Some("DF011") => DirectoryError::CommandListFull,
        Some("DF012") => DirectoryError::NotProvisioned,
        Some("22023") => DirectoryError::Invalid,
        _ => DirectoryError::Unavailable,
    }
}

pub(super) fn millis(at: SystemTime) -> Result<i64> {
    let since = at
        .duration_since(UNIX_EPOCH)
        .map_err(|_| DirectoryError::Unexpected)?;
    i64::try_from(since.as_millis()).map_err(|_| DirectoryError::Unexpected)
}

pub(super) fn secs(duration: Duration) -> Result<i32> {
    i32::try_from(duration.as_secs()).map_err(|_| DirectoryError::Invalid)
}

pub(super) fn id16<T>(bytes: Vec<u8>, make: impl Fn(&[u8]) -> Option<T>) -> Result<T> {
    make(&bytes).ok_or(DirectoryError::Unexpected)
}

pub(super) fn session_of(bytes: &[u8]) -> Option<SessionId> {
    SessionId::from_bytes(bytes).ok()
}

pub(super) fn placement_of(bytes: &[u8]) -> Option<PlacementId> {
    PlacementId::from_bytes(bytes)
}

pub(super) fn get<'a, T: tokio_postgres::types::FromSql<'a>>(
    row: &'a Row,
    column: &str,
) -> Result<T> {
    row.try_get(column).map_err(|_| DirectoryError::Unexpected)
}

pub(super) fn array16(bytes: [u8; 16]) -> Vec<u8> {
    bytes.to_vec()
}

pub(super) fn members(rows: Vec<Vec<u8>>) -> Result<Vec<MemberId>> {
    rows.into_iter()
        .map(|bytes| MemberId::from_bytes(&bytes).map_err(|_| DirectoryError::Unexpected))
        .collect()
}

pub(super) fn entry(row: &Row) -> Result<Entry> {
    let result: String = get(row, "out_result")?;
    let cause: Option<String> = get(row, "out_cause")?;
    let position: i32 = get(row, "out_position")?;
    let placement: Option<Vec<u8>> = get(row, "out_placement_id")?;
    match (result.as_str(), cause, placement) {
        ("queued", None, None) => Ok(Entry::Queued {
            position: u32::try_from(position).map_err(|_| DirectoryError::Unexpected)?,
        }),
        ("placed", None, Some(placement)) => Ok(Entry::Placed(id16(placement, placement_of)?)),
        ("refused", Some(cause), None) => {
            Ok(Entry::Refused(EnterRefusal::try_from(cause.as_str())?))
        }
        _ => Err(DirectoryError::Unexpected),
    }
}

/// The typed client over a bounded connection pool; every call is one short transaction, and every
/// function it calls takes the service's shared lock without waiting (`require_service`), so a
/// halt refuses it with [`DirectoryError::Halting`] and it never straddles a halt.
#[derive(Clone)]
pub struct TablePlacementDirectory(crate::database::Pool);

impl TablePlacementDirectory {
    /// Connects to `target`. `role` is the role to act as (`SET ROLE`) when the login is a member
    /// of `df_table_placer` but not itself that role; `None` uses the login as it is.
    pub async fn open(
        target: &DirectoryTarget,
        transport: &PostgresTransport,
        role: Option<&str>,
    ) -> std::result::Result<Self, DirectoryError> {
        let config: Config = target.0.parse().map_err(|_| DirectoryError::Invalid)?;
        if let Some(role) = role
            && !role
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte == b'_')
        {
            return Err(DirectoryError::Invalid);
        }
        let pool = crate::database::Pool::open_with_role(
            config,
            transport.clone(),
            crate::database::SECONDARY_POOL_SIZE,
            role,
        )
        .await
        .map_err(|error| match error {
            DatabaseError::Query(cause) => failure(&cause),
            DatabaseError::Connect | DatabaseError::Migration { .. } => DirectoryError::Unavailable,
        })?;
        Ok(Self(pool))
    }

    pub(super) async fn rows(&self, sql: &str, params: &[&(dyn ToSql + Sync)]) -> Result<Vec<Row>> {
        let mut connection = self.0.acquire().await.map_err(|error| match error {
            DatabaseError::Query(cause) => failure(&cause),
            DatabaseError::Connect | DatabaseError::Migration { .. } => DirectoryError::Unavailable,
        })?;
        let transaction = connection
            .client
            .transaction()
            .await
            .map_err(|error| failure(&error))?;
        let rows = transaction
            .query(sql, params)
            .await
            .map_err(|error| failure(&error))?;
        transaction
            .commit()
            .await
            .map_err(|error| failure(&error))?;
        Ok(rows)
    }

    pub(super) async fn one(
        &self,
        sql: &str,
        params: &[&(dyn ToSql + Sync)],
    ) -> Result<Option<Row>> {
        Ok(self.rows(sql, params).await?.into_iter().next())
    }

    /// Takes the placement loop for `holder` for `lease`. `None` while another holder's lease
    /// lives. Re-stamps every non-released row with the new epoch in the same transaction.
    pub async fn takeover(
        &self,
        holder: &str,
        lease: Duration,
    ) -> Result<Option<(PlacerEpoch, u32)>> {
        let lease = secs(lease)?;
        let Some(row) = self
            .one(
                "SELECT * FROM df_runtime.table_takeover($1, $2)",
                &[&holder, &lease],
            )
            .await?
        else {
            return Ok(None);
        };
        let restamped: i32 = get(&row, "out_restamped")?;
        Ok(Some((
            PlacerEpoch(get(&row, "out_epoch")?),
            u32::try_from(restamped).map_err(|_| DirectoryError::Unexpected)?,
        )))
    }

    /// Keeps the lease of this epoch; false when the epoch is no longer the current one.
    pub async fn renew_placer(&self, epoch: PlacerEpoch, lease: Duration) -> Result<bool> {
        let lease = secs(lease)?;
        let row = self
            .one(
                "SELECT df_runtime.table_placer_renew($1, $2) AS ok",
                &[&epoch.0, &lease],
            )
            .await?;
        row.map_or(Ok(false), |row| get(&row, "ok"))
    }

    /// Registers the machine's worker row (`table-<machine>`).
    pub async fn register_worker(
        &self,
        epoch: PlacerEpoch,
        machine: &str,
        slots: u32,
    ) -> Result<()> {
        let slots = i32::try_from(slots).map_err(|_| DirectoryError::Invalid)?;
        self.rows(
            "SELECT df_runtime.table_worker_register($1, $2, $3)",
            &[&epoch.0, &machine, &slots],
        )
        .await
        .map(|_| ())
    }

    /// Records the deploy fact that the legacy runner is not on `machine`. Returns the number of
    /// campaigns with a live legacy owner; the evidence is stored only when that is 0.
    pub async fn record_cutover(&self, machine: &str, evidence: &str) -> Result<u32> {
        let row = self
            .one(
                "SELECT df_runtime.table_cutover_record($1, $2) AS live",
                &[&machine, &evidence],
            )
            .await?
            .ok_or(DirectoryError::Unexpected)?;
        let live: i32 = get(&row, "live")?;
        u32::try_from(live).map_err(|_| DirectoryError::Unexpected)
    }
}
