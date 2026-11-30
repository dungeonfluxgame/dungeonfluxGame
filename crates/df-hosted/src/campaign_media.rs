//! The campaign overview's storage projection: the committed and reserved media bytes of one
//! campaign. [`CampaignStorage`] is the port the campaign service reads them through; the adapter
//! is chosen by configuration (`DF_CAMPAIGN_STORAGE`, [`StorageMode`]): the media catalog's quota
//! row (`df-assets` `CatalogStore::quota_usage`, the owning media service) or none. The read is
//! bounded by a deadline, and any failure, a late answer or a missing adapter is shown as
//! unavailable, never as zero bytes. It is optional and never stops the service from starting: the
//! catalog is opened on first use, and an open that fails is shown as "unavailable" and tried again
//! later with a bounded, doubling delay ([`INITIAL_RETRY`] up to [`MAXIMUM_RETRY`]), so a database
//! that was briefly unreachable, or a grant fixed later, is picked up without a restart.

use std::{future::Future, sync::Arc, time::Duration};

use tokio::{sync::Mutex, time::Instant};

use df_account_app::wire_campaign::StorageView;
use df_assets::{CatalogError, CatalogStore, QuotaScope};
use df_persistence::media_catalog::PostgresMediaCatalog;
use df_types::CampaignId;

/// How long the overview waits for the media catalog before showing storage as unavailable.
pub(crate) const STORAGE_DEADLINE: Duration = Duration::from_secs(2);

/// Which adapter provides campaign storage (`DF_CAMPAIGN_STORAGE`: `media` or `off`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StorageMode {
    /// Read the media catalog's quota row.
    Media,
    /// No adapter: storage is always shown as unavailable.
    Off,
}

impl StorageMode {
    /// The mode named by a configuration value; `None` for an unknown one.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        match text {
            "media" => Some(Self::Media),
            "off" => Some(Self::Off),
            _ => None,
        }
    }
}

/// One campaign's media totals, as the owning service reports them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct CampaignUsage {
    /// Bytes of finished media kept for the campaign.
    pub(crate) committed_bytes: u64,
    /// Bytes set aside for media still being made or uploaded.
    pub(crate) reserved_bytes: u64,
}

/// Why a storage read gave no totals.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StorageError {
    /// The service failed, its answer could not be read, or its catalog could not be opened (and
    /// is waiting out its backoff).
    Unavailable,
    /// The service did not answer within [`STORAGE_DEADLINE`].
    Late,
    /// No adapter is configured: storage is turned off.
    NotConfigured,
}

/// The storage port: one campaign's totals, or why there are none.
pub(crate) trait CampaignStorage: Send + Sync + 'static {
    fn usage(
        &self,
        campaign: CampaignId,
    ) -> impl Future<Output = Result<CampaignUsage, StorageError>> + Send;
}

/// The adapter over any media catalog store.
pub(crate) struct MediaStorage<C>(Arc<C>);

impl<C> MediaStorage<C> {
    pub(crate) fn new(catalog: C) -> Self {
        Self(Arc::new(catalog))
    }
}

impl<C> Clone for MediaStorage<C> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<C: CatalogStore + 'static> MediaStorage<C> {
    /// The read itself, with no deadline of its own: the caller bounds the whole operation.
    async fn read(&self, campaign: CampaignId) -> Result<CampaignUsage, StorageError> {
        match self.0.quota_usage(QuotaScope::Campaign(campaign)).await {
            Ok(usage) => Ok(CampaignUsage {
                committed_bytes: usage.committed_bytes,
                reserved_bytes: usage.reserved_bytes,
            }),
            Err(error) => {
                df_observe::record_audit_line(
                    "hosted.campaign_storage_unavailable",
                    format!(
                        "HOSTED campaign_storage_unavailable reason={}",
                        reason(error)
                    ),
                );
                Err(StorageError::Unavailable)
            }
        }
    }
}

/// Runs `work` under the one end-to-end [`STORAGE_DEADLINE`]; a late answer is `Late`.
async fn within_deadline<T>(
    work: impl Future<Output = Result<T, StorageError>>,
) -> Result<T, StorageError> {
    if let Ok(result) = tokio::time::timeout(STORAGE_DEADLINE, work).await {
        result
    } else {
        df_observe::record_audit_line(
            "hosted.campaign_storage_unavailable",
            "HOSTED campaign_storage_unavailable reason=deadline".to_owned(),
        );
        Err(StorageError::Late)
    }
}

impl<C: CatalogStore + 'static> CampaignStorage for MediaStorage<C> {
    async fn usage(&self, campaign: CampaignId) -> Result<CampaignUsage, StorageError> {
        within_deadline(self.read(campaign)).await
    }
}

fn reason(error: CatalogError) -> &'static str {
    match error {
        CatalogError::Unavailable => "unavailable",
        CatalogError::Unknown => "unknown",
        CatalogError::InvalidRecord => "invalid_record",
        CatalogError::ScopeMoved => "scope_moved",
    }
}

/// The longest one attempt to open the catalog may take; the rest of [`STORAGE_DEADLINE`] is left
/// for the read, and the failure is recorded (so the backoff starts) before the deadline ends.
pub(crate) const OPEN_DEADLINE: Duration = Duration::from_secs(1);

/// The first wait after an open fails.
pub(crate) const INITIAL_RETRY: Duration = Duration::from_secs(5);

/// The longest wait between opens.
pub(crate) const MAXIMUM_RETRY: Duration = Duration::from_secs(300);

/// Where a media catalog comes from. The production source opens the PostgreSQL catalog; tests
/// supply their own, so the composed overview runs against any store.
pub(crate) trait CatalogSource: Send + Sync + 'static {
    type Catalog: CatalogStore + 'static;

    /// Opens the catalog, or names why it could not be opened.
    fn open(&self) -> impl Future<Output = Result<Self::Catalog, &'static str>> + Send;
}

/// Opens the PostgreSQL media catalog with the service's own database settings.
pub(crate) struct PostgresSource {
    pub(crate) config: tokio_postgres::Config,
    pub(crate) transport: df_persistence::postgres_tls::PostgresTransport,
}

impl CatalogSource for PostgresSource {
    type Catalog = PostgresMediaCatalog;

    async fn open(&self) -> Result<PostgresMediaCatalog, &'static str> {
        use df_persistence::media_catalog::MediaCatalogOpenError;
        PostgresMediaCatalog::open_existing(self.config.clone(), self.transport.clone(), 2)
            .await
            .map_err(|error| match error {
                MediaCatalogOpenError::Transport(_) => "transport",
                MediaCatalogOpenError::Unreachable => "unreachable",
                MediaCatalogOpenError::MigrationFailed => "not_readable",
            })
    }
}

enum Slot<C> {
    Open(MediaStorage<C>),
    /// Not open: the next attempt is allowed at `retry_at`, and the wait after it fails is twice
    /// `delay` (at most [`MAXIMUM_RETRY`]).
    Waiting {
        retry_at: Instant,
        delay: Duration,
    },
}

/// A storage adapter that opens its catalog on first use and, while it cannot, retries with a
/// bounded backoff instead of being disabled for the life of the process.
pub(crate) struct Reopening<S: CatalogSource> {
    source: S,
    slot: Mutex<Slot<S::Catalog>>,
}

impl<S: CatalogSource> Reopening<S> {
    pub(crate) fn new(source: S) -> Self {
        Self {
            source,
            slot: Mutex::new(Slot::Waiting {
                retry_at: Instant::now(),
                delay: INITIAL_RETRY,
            }),
        }
    }

    async fn adapter(&self) -> Result<MediaStorage<S::Catalog>, StorageError> {
        let mut slot = self.slot.lock().await;
        let delay = match &*slot {
            Slot::Open(adapter) => return Ok(adapter.clone()),
            Slot::Waiting { retry_at, .. } if Instant::now() < *retry_at => {
                return Err(StorageError::Unavailable);
            }
            Slot::Waiting { delay, .. } => *delay,
        };
        let cause = match tokio::time::timeout(OPEN_DEADLINE, self.source.open()).await {
            Ok(Ok(catalog)) => {
                let adapter = MediaStorage::new(catalog);
                *slot = Slot::Open(adapter.clone());
                return Ok(adapter);
            }
            Ok(Err(cause)) => cause,
            Err(_) => "open_deadline",
        };
        df_observe::record_audit_line(
            "hosted.campaign_storage_unavailable",
            format!("HOSTED campaign_storage_unavailable reason=open_failed cause={cause}"),
        );
        let next = (delay * 2).min(MAXIMUM_RETRY);
        *slot = Slot::Waiting {
            retry_at: Instant::now() + delay,
            delay: next,
        };
        Err(StorageError::Unavailable)
    }
}

impl<S: CatalogSource> CampaignStorage for Reopening<S> {
    async fn usage(&self, campaign: CampaignId) -> Result<CampaignUsage, StorageError> {
        // One deadline covers waiting for the slot, opening the catalog and reading it.
        within_deadline(async {
            let adapter = self.adapter().await?;
            adapter.read(campaign).await
        })
        .await
    }
}

/// The configured adapter, chosen at startup.
pub(crate) enum Storage {
    /// The media catalog's quota row, opened on first use and reopened after a failure.
    Media(Box<Reopening<PostgresSource>>),
    /// No adapter; nothing is opened.
    Off,
}

impl Storage {
    /// The adapter `mode` names. `Off` never touches the database; `Media` opens it lazily, so a
    /// runtime login without read access (or a database that is down) never stops startup.
    pub(crate) fn new(mode: StorageMode, source: PostgresSource) -> Self {
        match mode {
            StorageMode::Media => Self::Media(Box::new(Reopening::new(source))),
            StorageMode::Off => Self::Off,
        }
    }
}

impl CampaignStorage for Storage {
    async fn usage(&self, campaign: CampaignId) -> Result<CampaignUsage, StorageError> {
        match self {
            Self::Media(adapter) => adapter.usage(campaign).await,
            Self::Off => Err(StorageError::NotConfigured),
        }
    }
}

/// The view of one campaign's storage: totals, or unavailable (never zero) when there are none.
pub(crate) fn view(result: Result<CampaignUsage, StorageError>) -> StorageView {
    match result {
        Ok(usage) => StorageView::Known {
            committed_bytes: usage.committed_bytes,
            reserved_bytes: usage.reserved_bytes,
        },
        Err(_) => StorageView::Unavailable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn totals_become_a_known_view_and_every_failure_becomes_unavailable() {
        assert_eq!(
            view(Ok(CampaignUsage {
                committed_bytes: 5_000,
                reserved_bytes: 700
            })),
            StorageView::Known {
                committed_bytes: 5_000,
                reserved_bytes: 700
            }
        );
        for error in [
            StorageError::Unavailable,
            StorageError::Late,
            StorageError::NotConfigured,
        ] {
            assert_eq!(view(Err(error)), StorageView::Unavailable);
        }
    }

    #[tokio::test]
    async fn the_media_adapter_reads_a_campaigns_quota_through_any_catalog_store() {
        let adapter = MediaStorage::new(df_assets::InMemoryCatalog::new());
        // A campaign the catalog has never charged is known zero, not unavailable.
        let usage = adapter
            .usage(CampaignId::from_bytes(&[5; 16]).unwrap())
            .await
            .unwrap();
        assert_eq!(
            usage,
            CampaignUsage {
                committed_bytes: 0,
                reserved_bytes: 0
            }
        );
    }

    #[tokio::test]
    async fn no_adapter_is_not_configured_and_the_mode_parses_closed() {
        let storage = Storage::Off;
        assert_eq!(
            storage
                .usage(CampaignId::from_bytes(&[5; 16]).unwrap())
                .await,
            Err(StorageError::NotConfigured)
        );
        assert_eq!(StorageMode::parse("media"), Some(StorageMode::Media));
        assert_eq!(StorageMode::parse("off"), Some(StorageMode::Off));
        assert_eq!(StorageMode::parse("postgres"), None);
    }

    struct Flaky {
        failures_left: std::sync::atomic::AtomicU32,
        opens: std::sync::atomic::AtomicU32,
    }

    impl CatalogSource for Arc<Flaky> {
        type Catalog = df_assets::InMemoryCatalog;

        async fn open(&self) -> Result<df_assets::InMemoryCatalog, &'static str> {
            use std::sync::atomic::Ordering::SeqCst;
            self.opens.fetch_add(1, SeqCst);
            if self.failures_left.load(SeqCst) > 0 {
                self.failures_left.fetch_sub(1, SeqCst);
                return Err("unreachable");
            }
            Ok(df_assets::InMemoryCatalog::new())
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_catalog_that_fails_to_open_is_retried_later_with_a_bounded_backoff() {
        use std::sync::atomic::Ordering::SeqCst;
        let source = Arc::new(Flaky {
            failures_left: 2.into(),
            opens: 0.into(),
        });
        let storage = Reopening::new(Arc::clone(&source));
        let campaign = CampaignId::from_bytes(&[5; 16]).unwrap();
        assert_eq!(
            storage.usage(campaign).await,
            Err(StorageError::Unavailable)
        );
        assert_eq!(source.opens.load(SeqCst), 1);
        // Inside the wait nothing is opened, however often the overview is read.
        assert_eq!(
            storage.usage(campaign).await,
            Err(StorageError::Unavailable)
        );
        assert_eq!(source.opens.load(SeqCst), 1);
        tokio::time::advance(INITIAL_RETRY).await;
        assert_eq!(
            storage.usage(campaign).await,
            Err(StorageError::Unavailable)
        );
        assert_eq!(source.opens.load(SeqCst), 2);
        // The second wait doubled.
        tokio::time::advance(INITIAL_RETRY).await;
        assert_eq!(
            storage.usage(campaign).await,
            Err(StorageError::Unavailable)
        );
        assert_eq!(source.opens.load(SeqCst), 2);
        tokio::time::advance(INITIAL_RETRY).await;
        assert_eq!(
            storage.usage(campaign).await,
            Ok(CampaignUsage {
                committed_bytes: 0,
                reserved_bytes: 0
            })
        );
        assert_eq!(source.opens.load(SeqCst), 3);
        // Once open it stays open.
        storage.usage(campaign).await.unwrap();
        assert_eq!(source.opens.load(SeqCst), 3);
    }

    struct Hanging;

    impl CatalogSource for Hanging {
        type Catalog = df_assets::InMemoryCatalog;

        async fn open(&self) -> Result<df_assets::InMemoryCatalog, &'static str> {
            tokio::time::sleep(Duration::from_secs(3_600)).await;
            Err("unreachable")
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_hanging_open_is_bounded_by_the_one_deadline_for_every_waiting_read() {
        let storage = std::sync::Arc::new(Reopening::new(Hanging));
        let campaign = CampaignId::from_bytes(&[5; 16]).unwrap();
        let started = Instant::now();
        // The first read hangs in the open; a second one waits for the slot behind it. Neither
        // outlasts the one deadline, and the hung open is recorded so the backoff starts.
        let first = tokio::spawn({
            let storage = std::sync::Arc::clone(&storage);
            async move { storage.usage(campaign).await }
        });
        tokio::task::yield_now().await;
        let second = storage.usage(campaign).await;
        let first = first.await.unwrap();
        assert!(
            started.elapsed() <= STORAGE_DEADLINE,
            "{:?}",
            started.elapsed()
        );
        assert!(matches!(
            first,
            Err(StorageError::Unavailable | StorageError::Late)
        ));
        assert!(matches!(
            second,
            Err(StorageError::Unavailable | StorageError::Late)
        ));
        assert_eq!(
            storage.usage(campaign).await,
            Err(StorageError::Unavailable)
        );
    }
}
