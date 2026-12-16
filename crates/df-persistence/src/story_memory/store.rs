use std::time::Duration;

use tokio::{sync::Mutex, task::JoinHandle, time::timeout};
use tokio_postgres::{Client, Config, NoTls};

use super::types::{StoryMemoryError, VectorState, database};
use super::{BITEMPORAL_MIGRATION, CORE_MIGRATION, VECTOR_MIGRATION};

const OPERATION_DEADLINE: Duration = Duration::from_secs(8);
const CONNECT_DEADLINE: Duration = Duration::from_secs(5);

/// Applies migrations 0003, 0084 (bi-temporal), and 0004 (idempotent, serialised by an advisory
/// lock). 0003 or 0084 failing is an error; 0004 failing is reported as [`VectorState::Unavailable`].
pub async fn ensure_story_memory(client: &mut Client) -> Result<VectorState, StoryMemoryError> {
    {
        let transaction = client.transaction().await.map_err(database)?;
        transaction
            .batch_execute("SELECT pg_advisory_xact_lock(7283410001)")
            .await
            .map_err(database)?;
        transaction
            .batch_execute(CORE_MIGRATION)
            .await
            .map_err(database)?;
        transaction
            .batch_execute(BITEMPORAL_MIGRATION)
            .await
            .map_err(database)?;
        transaction.commit().await.map_err(database)?;
    }
    let attempt = async {
        let transaction = client.transaction().await?;
        transaction
            .batch_execute("SELECT pg_advisory_xact_lock(7283410001)")
            .await?;
        transaction.batch_execute(VECTOR_MIGRATION).await?;
        transaction.commit().await
    }
    .await;
    Ok(match attempt {
        Ok(()) => VectorState::Ready,
        Err(error) => VectorState::Unavailable(
            error
                .as_db_error()
                .map_or_else(|| error.to_string(), |db| db.message().to_owned()),
        ),
    })
}

pub(super) struct Slot {
    client: Option<Client>,
    driver: Option<JoinHandle<()>>,
}

impl Slot {
    pub(super) fn client(&self) -> Result<&Client, StoryMemoryError> {
        self.client
            .as_ref()
            .ok_or(StoryMemoryError::Invalid("no client"))
    }

    pub(super) fn client_mut(&mut self) -> Result<&mut Client, StoryMemoryError> {
        self.client
            .as_mut()
            .ok_or(StoryMemoryError::Invalid("no client"))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        if let Some(driver) = self.driver.take() {
            driver.abort();
        }
    }
}

/// The story memory's connection to the run's database. One connection, used one operation at a
/// time; it reconnects when the server dropped it.
pub struct StoryMemoryDb {
    config: Config,
    slot: Mutex<Slot>,
    pub(super) vector: bool,
    vector_reason: Option<String>,
}

impl StoryMemoryDb {
    /// Connects, applies the migrations and reports whether the semantic half is available.
    pub async fn connect(config: &Config) -> Result<Self, StoryMemoryError> {
        let mut slot = Self::open(config).await?;
        let state = ensure_story_memory(
            slot.client
                .as_mut()
                .ok_or(StoryMemoryError::Connect("no client".to_owned()))?,
        )
        .await?;
        let (vector, vector_reason) = match state {
            VectorState::Ready => (true, None),
            VectorState::Unavailable(reason) => (false, Some(reason)),
        };
        Ok(Self {
            config: config.clone(),
            slot: Mutex::new(slot),
            vector,
            vector_reason,
        })
    }

    /// Re-applies the idempotent core (`0003`), bi-temporal (`0084`), and optional pgvector
    /// (`0004`) story-memory migrations on the current connection.
    pub async fn migrate(&self) -> Result<VectorState, StoryMemoryError> {
        self.bounded(async {
            let mut slot = self.lock().await?;
            let client = slot.client_mut()?;
            ensure_story_memory(client).await
        })
        .await
    }

    async fn open(config: &Config) -> Result<Slot, StoryMemoryError> {
        let (client, connection) = timeout(CONNECT_DEADLINE, config.connect(NoTls))
            .await
            .map_err(|_| StoryMemoryError::Timeout)?
            .map_err(|error| StoryMemoryError::Connect(error.to_string()))?;
        let driver = tokio::spawn(async move {
            let _ended = connection.await;
        });
        client
            .batch_execute("SET statement_timeout = '6s'")
            .await
            .map_err(database)?;
        Ok(Slot {
            client: Some(client),
            driver: Some(driver),
        })
    }

    pub fn vector_enabled(&self) -> bool {
        self.vector
    }

    /// Why the semantic half is off, when it is.
    pub fn vector_reason(&self) -> Option<&str> {
        self.vector_reason.as_deref()
    }

    pub(super) async fn bounded<T>(
        &self,
        work: impl std::future::Future<Output = Result<T, StoryMemoryError>>,
    ) -> Result<T, StoryMemoryError> {
        timeout(OPERATION_DEADLINE, work)
            .await
            .unwrap_or(Err(StoryMemoryError::Timeout))
    }

    pub(super) async fn lock(&self) -> Result<tokio::sync::MutexGuard<'_, Slot>, StoryMemoryError> {
        let mut slot = self.slot.lock().await;
        if slot.client.as_ref().is_none_or(Client::is_closed) {
            *slot = Self::open(&self.config).await?;
        }
        Ok(slot)
    }
}
