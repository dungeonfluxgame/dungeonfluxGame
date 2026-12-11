//! New battle music under a hard budget: at most one composition per
//! [`MINIMUM_COMPOSE_INTERVAL_MS`] (30 minutes), across restarts, checked against a ledger file
//! before any call and reserved in it before the call is made, so a failed or interrupted call
//! still counts. Composition is never on a battle's path: it runs in the background and the new
//! track joins its cue's pool when it is saved; until then, and whenever the window is closed, the
//! battle plays the tracks it has.
//!
//! The composer is a port ([`Composer`]): ElevenLabs `/v1/music` through `df-providers` in the dev
//! host ([`ElevenLabsComposer`]), a counting fake in tests. The key is read from the process
//! environment and never printed, logged or stored. `DF_BATTLE_MUSIC_COMPOSE=off` turns
//! composition off; it is read here, by the code that enforces it, like the providers' other
//! spend switches.
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use df_commerce::margin::ModelKind;
use df_providers::{ElevenMusicConfig, ElevenMusicError, NativeElevenMusicProvider};

use super::limits::{COMPOSE_DEADLINE_MS, MAXIMUM_TRACK_BYTES, MINIMUM_COMPOSE_INTERVAL_MS};
use super::record;
use super::table::plain_name;
use crate::spend::{BattleSpendCharge, BattleSpendLedger};

/// The environment variable that turns composition off (`off`, `0` or `false`); on otherwise.
pub const COMPOSE_SWITCH_VARIABLE: &str = "DF_BATTLE_MUSIC_COMPOSE";
/// The environment variables holding the ElevenLabs key, the first set one counting.
pub const KEY_VARIABLES: [&str; 2] = ["DF_ELEVENLABS_API_KEY", "ELEVENLABS_API_KEY"];
/// The ledger's file in the composed music folder.
pub const LEDGER_FILE: &str = "music-ledger.json";
/// The composed music folder when the host is not told another.
pub const DEFAULT_COMPOSED_DIRECTORY: &str = "artifacts/battle/music";

/// The answer of one composition: MP3 bytes, or why there are none.
pub type ComposeFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Vec<u8>, ComposeError>> + Send + 'a>>;

/// Makes one instrumental of `length_ms` from `prompt` within `deadline`; never retried.
pub trait Composer: Send + Sync {
    fn compose<'a>(
        &'a self,
        prompt: &'a str,
        length_ms: u32,
        deadline: Duration,
    ) -> ComposeFuture<'a>;
}

/// ElevenLabs `/v1/music`.
pub struct ElevenLabsComposer {
    provider: NativeElevenMusicProvider,
}

impl ElevenLabsComposer {
    /// A composer over `key`; refused when the key is not usable.
    pub fn new(key: &str) -> Result<Self, ComposeError> {
        let deadline = Duration::from_millis(COMPOSE_DEADLINE_MS);
        let provider = NativeElevenMusicProvider::new(ElevenMusicConfig::live(), key, deadline)
            .map_err(ComposeError::from)?;
        Ok(Self { provider })
    }
}

impl Composer for ElevenLabsComposer {
    fn compose<'a>(
        &'a self,
        prompt: &'a str,
        length_ms: u32,
        deadline: Duration,
    ) -> ComposeFuture<'a> {
        Box::pin(async move {
            self.provider
                .compose(prompt, length_ms, deadline)
                .await
                .map(|audio| audio.bytes)
                .map_err(ComposeError::from)
        })
    }
}

/// Why a composition produced no track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ComposeError {
    pub cause: ComposeCause,
}

/// The closed causes of a failed composition. Never a prompt, audio or the supplier's text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComposeCause {
    Rejected,
    Denied,
    Capacity,
    Supplier,
    Transport,
    Unusable,
    /// The track or the ledger could not be written or read.
    Storage,
}

impl ComposeCause {
    pub fn key(self) -> &'static str {
        match self {
            Self::Rejected => "rejected",
            Self::Denied => "denied",
            Self::Capacity => "capacity",
            Self::Supplier => "supplier",
            Self::Transport => "transport",
            Self::Unusable => "unusable",
            Self::Storage => "storage",
        }
    }
}

impl std::fmt::Display for ComposeError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "the composition failed: {}", self.cause.key())
    }
}

impl std::error::Error for ComposeError {}

impl From<ElevenMusicError> for ComposeError {
    fn from(error: ElevenMusicError) -> Self {
        let cause = match error {
            ElevenMusicError::InvalidRequest => ComposeCause::Rejected,
            ElevenMusicError::Unauthorized => ComposeCause::Denied,
            ElevenMusicError::Provider(429) => ComposeCause::Capacity,
            ElevenMusicError::Provider(_) => ComposeCause::Supplier,
            ElevenMusicError::Transport(_) => ComposeCause::Transport,
            ElevenMusicError::Output => ComposeCause::Unusable,
        };
        Self { cause }
    }
}

/// One composed track in the pool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComposedTrack {
    /// Its track id, also its file's stem.
    pub id: String,
    /// The music table profile it is a variant of.
    pub profile: String,
    pub composed_unix_ms: u64,
    pub length_ms: u32,
}

/// The budget's record: when the last composition was reserved and what the pool holds.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MusicLedger {
    /// When the newest composition was reserved (before its call), Unix milliseconds.
    pub last_compose_unix_ms: Option<u64>,
    /// Every call reserved so far, failed ones included.
    pub calls: u64,
    pub composed: Vec<ComposedTrack>,
}

impl MusicLedger {
    /// Whether a composition may be reserved at `now_unix_ms`: `Err` with the milliseconds until
    /// it may. A clock set back counts as the window still closed.
    pub fn window(&self, now_unix_ms: u64) -> Result<(), u64> {
        let Some(last) = self.last_compose_unix_ms else {
            return Ok(());
        };
        let opens = last.saturating_add(MINIMUM_COMPOSE_INTERVAL_MS);
        if now_unix_ms >= opens && now_unix_ms >= last {
            Ok(())
        } else {
            Err(opens.saturating_sub(now_unix_ms).max(1))
        }
    }

    /// The ledger at `path`; an empty one when there is none yet.
    pub fn read(path: &Path) -> Result<Self, ComposeError> {
        let storage = ComposeError {
            cause: ComposeCause::Storage,
        };
        match std::fs::metadata(path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(_) => return Err(storage),
            Ok(metadata) if metadata.len() > MAXIMUM_TRACK_BYTES => return Err(storage),
            Ok(_) => {}
        }
        let bytes = std::fs::read(path).map_err(|_| storage)?;
        serde_json::from_slice(&bytes).map_err(|_| storage)
    }

    /// Writes the ledger to `path` whole (a new file renamed over the old).
    pub fn write(&self, path: &Path) -> Result<(), ComposeError> {
        let storage = ComposeError {
            cause: ComposeCause::Storage,
        };
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|_| storage)?;
        }
        let bytes = serde_json::to_vec_pretty(self).map_err(|_| storage)?;
        let staged = path.with_extension("json.new");
        std::fs::write(&staged, bytes).map_err(|_| storage)?;
        std::fs::rename(&staged, path).map_err(|_| storage)
    }
}

/// Why no composition started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComposeSkip {
    /// The switch is off.
    Disabled,
    /// No composer: no key in the environment, or one that is not usable.
    NoComposer,
    /// The budget's window is closed for this long.
    Budget { next_allowed_in_ms: u64 },
    /// A composition is already running.
    Busy,
    /// The ledger could not be read or written.
    Storage,
}

impl ComposeSkip {
    pub fn key(self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::NoComposer => "no_composer",
            Self::Budget { .. } => "budget",
            Self::Busy => "busy",
            Self::Storage => "storage",
        }
    }
}

/// A reserved composition, ready to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposeJob {
    pub id: String,
    pub profile: String,
    pub prompt: String,
    pub length_ms: u32,
}

/// The battle music composer: the switch, the budget's ledger, the pool of composed tracks and
/// the port that makes them.
pub struct MusicComposer {
    enabled: bool,
    directory: PathBuf,
    composer: Option<Arc<dyn Composer>>,
    spend_ledger: Arc<BattleSpendLedger>,
    state: Mutex<ComposerState>,
}

#[derive(Default)]
struct ComposerState {
    running: bool,
    composed: Vec<ComposedTrack>,
}

impl MusicComposer {
    /// A composer keeping its ledger and tracks in `directory`; `composer` `None` composes
    /// nothing. The pool is what the ledger already lists.
    pub fn new(enabled: bool, directory: PathBuf, composer: Option<Arc<dyn Composer>>) -> Self {
        let composed = MusicLedger::read(&directory.join(LEDGER_FILE))
            .map(|ledger| ledger.composed)
            .unwrap_or_default();
        Self {
            enabled,
            directory,
            composer,
            spend_ledger: Arc::new(BattleSpendLedger::new()),
            state: Mutex::new(ComposerState {
                running: false,
                composed,
            }),
        }
    }

    /// Attaches a shared [`BattleSpendLedger`] so battle music compositions enforce the synced
    /// session pool and flow into `GET /battle/spend/{level}`.
    #[must_use]
    pub fn with_spend_ledger(mut self, spend_ledger: Arc<BattleSpendLedger>) -> Self {
        self.spend_ledger = spend_ledger;
        self
    }

    /// Returns the spend ledger attached to this composer.
    pub fn spend_ledger(&self) -> &Arc<BattleSpendLedger> {
        &self.spend_ledger
    }

    /// The dev host's composer: on unless [`COMPOSE_SWITCH_VARIABLE`] says off, over ElevenLabs
    /// with the environment's key (none without one), keeping its pool in `directory`.
    pub fn from_environment(directory: PathBuf) -> Self {
        let switch = std::env::var(COMPOSE_SWITCH_VARIABLE).unwrap_or_default();
        let enabled = !matches!(switch.trim(), "off" | "0" | "false");
        let composer = KEY_VARIABLES
            .iter()
            .find_map(|variable| std::env::var(variable).ok().filter(|key| !key.is_empty()))
            .and_then(|key| ElevenLabsComposer::new(&key).ok())
            .map(|composer| Arc::new(composer) as Arc<dyn Composer>);
        record(format!(
            "BATTLE music composer enabled={enabled} composer={} interval_s={} directory={:?}",
            if composer.is_some() {
                "elevenlabs"
            } else {
                "none"
            },
            MINIMUM_COMPOSE_INTERVAL_MS / 1000,
            directory.display().to_string(),
        ));
        Self::new(enabled, directory, composer).with_spend_ledger(crate::spend::ledger())
    }

    /// The composed tracks saved so far.
    pub fn composed(&self) -> Vec<ComposedTrack> {
        self.lock().composed.clone()
    }

    /// The folder containing composed music tracks and the ledger.
    pub fn directory(&self) -> &Path {
        &self.directory
    }

    /// The file of composed track `id`, when the pool has it.
    pub fn track_file(&self, id: &str) -> Option<PathBuf> {
        let state = self.lock();
        state
            .composed
            .iter()
            .any(|track| track.id == id)
            .then(|| self.directory.join(format!("{id}.mp3")))
    }

    /// Checks the switch and the budget and, when both allow, reserves a composition of
    /// `prompt` for `profile` in the ledger at `now_unix_ms`. Blocking: it reads and writes the
    /// ledger.
    pub fn reserve(
        &self,
        profile: &str,
        prompt: &str,
        length_ms: u32,
        now_unix_ms: u64,
    ) -> Result<ComposeJob, ComposeSkip> {
        if !self.enabled {
            return Err(ComposeSkip::Disabled);
        }
        if self.composer.is_none() {
            return Err(ComposeSkip::NoComposer);
        }
        let mut state = self.lock();
        if state.running {
            return Err(ComposeSkip::Busy);
        }
        let path = self.directory.join(LEDGER_FILE);
        let mut ledger = MusicLedger::read(&path).map_err(|_| ComposeSkip::Storage)?;
        ledger
            .window(now_unix_ms)
            .map_err(|next_allowed_in_ms| ComposeSkip::Budget { next_allowed_in_ms })?;
        ledger.last_compose_unix_ms = Some(now_unix_ms);
        ledger.calls = ledger.calls.saturating_add(1);
        ledger.write(&path).map_err(|_| ComposeSkip::Storage)?;
        state.running = true;
        let id = format!("composed-{profile}-{now_unix_ms}");
        Ok(ComposeJob {
            id,
            profile: profile.to_owned(),
            prompt: prompt.to_owned(),
            length_ms,
        })
    }

    /// Runs a reserved composition and saves its track into the pool.
    pub async fn run(
        &self,
        job: ComposeJob,
        now_unix_ms: u64,
    ) -> Result<ComposedTrack, ComposeError> {
        self.run_for_level("", job, now_unix_ms).await
    }

    /// Runs a reserved composition attributed to `level`, reserving and committing spend against
    /// the shared [`BattleSpendLedger`] before saving the track to disk.
    pub async fn run_for_level(
        &self,
        level: &str,
        job: ComposeJob,
        now_unix_ms: u64,
    ) -> Result<ComposedTrack, ComposeError> {
        let outcome = self.compose_and_save(level, &job, now_unix_ms).await;
        let mut state = self.lock();
        state.running = false;
        if let Ok(track) = &outcome {
            state.composed.push(track.clone());
        }
        outcome
    }

    async fn compose_and_save(
        &self,
        level: &str,
        job: &ComposeJob,
        now_unix_ms: u64,
    ) -> Result<ComposedTrack, ComposeError> {
        let storage = ComposeError {
            cause: ComposeCause::Storage,
        };
        let composer = self.composer.as_ref().ok_or(ComposeError {
            cause: ComposeCause::Rejected,
        })?;
        if !plain_name(&job.id) {
            return Err(storage);
        }
        let length_seconds = u64::from(job.length_ms).div_ceil(1_000);
        let supplier_micro_usd = df_commerce::margin::music_supplier_micro_usd(
            length_seconds,
            df_commerce::margin::DEFAULT_MUSIC_MICRO_USD_PER_SECOND,
        );
        let spend_guard = match self.spend_ledger.reserve(level, supplier_micro_usd) {
            Ok(guard) => guard,
            Err(refusal) => {
                df_observe::record_audit_line(
                    "SPEND",
                    format!(
                        "SPEND refused kind=music provider=elevenlabs model=music_v2 \
                         level={level} reason={refusal:?}"
                    ),
                );
                return Err(ComposeError {
                    cause: ComposeCause::Capacity,
                });
            }
        };
        let duration_seconds = u32::try_from(length_seconds).unwrap_or(u32::MAX);
        let bytes = match composer
            .compose(
                &job.prompt,
                job.length_ms,
                Duration::from_millis(COMPOSE_DEADLINE_MS),
            )
            .await
        {
            Ok(bytes) => {
                // Commit spend immediately once ElevenLabs returns audio (BEFORE disk write so a
                // local storage failure never un-bills a succeeded composition).
                let _ = spend_guard.commit(BattleSpendCharge {
                    kind: ModelKind::Music,
                    level: level.to_owned(),
                    clip: format!("{}.mp3", job.id),
                    tier: job.profile.clone(),
                    provider: "elevenlabs".to_owned(),
                    model: "music_v2".to_owned(),
                    fallback_from: None,
                    resolution_height_px: 0,
                    duration_seconds,
                    supplier_micro_usd,
                    timestamp_ms: now_unix_ms,
                });
                bytes
            }
            Err(error) => {
                if matches!(error.cause, ComposeCause::Unusable) {
                    let _ = spend_guard.commit(BattleSpendCharge {
                        kind: ModelKind::Music,
                        level: level.to_owned(),
                        clip: format!("{}.mp3", job.id),
                        tier: job.profile.clone(),
                        provider: "elevenlabs".to_owned(),
                        model: "music_v2".to_owned(),
                        fallback_from: None,
                        resolution_height_px: 0,
                        duration_seconds,
                        supplier_micro_usd,
                        timestamp_ms: now_unix_ms,
                    });
                } else {
                    spend_guard.release();
                }
                return Err(error);
            }
        };
        let track = ComposedTrack {
            id: job.id.clone(),
            profile: job.profile.clone(),
            composed_unix_ms: now_unix_ms,
            length_ms: job.length_ms,
        };
        let (directory, saved) = (self.directory.clone(), track.clone());
        tokio::task::spawn_blocking(move || {
            std::fs::create_dir_all(&directory).map_err(|_| storage)?;
            std::fs::write(directory.join(format!("{}.mp3", saved.id)), &bytes)
                .map_err(|_| storage)?;
            let path = directory.join(LEDGER_FILE);
            let mut ledger = MusicLedger::read(&path)?;
            ledger.composed.push(saved);
            ledger.write(&path)
        })
        .await
        .map_err(|_| storage)??;
        Ok(track)
    }

    /// Asks for a new variant of `profile` from `prompt` for `level`'s battle, in the
    /// background: logged when it is skipped, starts, is saved or fails.
    pub fn request(self: &Arc<Self>, level: &str, profile: &str, prompt: &str, length_ms: u32) {
        let (this, level, profile, prompt) = (
            Arc::clone(self),
            level.to_owned(),
            profile.to_owned(),
            prompt.to_owned(),
        );
        tokio::spawn(async move {
            let now = unix_ms();
            let reserving = Arc::clone(&this);
            let reserved = tokio::task::spawn_blocking(move || {
                reserving.reserve(&profile, &prompt, length_ms, now)
            })
            .await;
            let job = match reserved {
                Ok(Ok(job)) => job,
                Ok(Err(skip)) => {
                    let next = match skip {
                        ComposeSkip::Budget { next_allowed_in_ms } => {
                            format!(" next_allowed_in_s={}", next_allowed_in_ms.div_ceil(1000))
                        }
                        _ => String::new(),
                    };
                    record(format!(
                        "BATTLE music compose skipped level={level} reason={}{next}",
                        skip.key()
                    ));
                    return;
                }
                Err(_) => return,
            };
            record(format!(
                "BATTLE music compose started level={level} id={} profile={} length_ms={}",
                job.id, job.profile, job.length_ms
            ));
            let started = Instant::now();
            match this.run_for_level(&level, job.clone(), now).await {
                Ok(track) => record(format!(
                    "BATTLE music composed level={level} id={} profile={} ms={}",
                    track.id,
                    track.profile,
                    started.elapsed().as_millis(),
                )),
                Err(error) => record(format!(
                    "BATTLE music compose failed level={level} id={} cause={} ms={}",
                    job.id,
                    error.cause.key(),
                    started.elapsed().as_millis()
                )),
            }
        });
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ComposerState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// The process's composer, once the host installs one.
static INSTALLED: OnceLock<Arc<MusicComposer>> = OnceLock::new();

/// Makes `composer` the battles' composer for the life of the process; a second install is
/// ignored. A host that installs none never composes.
pub fn install(composer: Arc<MusicComposer>) {
    let _ = INSTALLED.set(composer);
}

/// The installed composer.
pub fn installed() -> Option<Arc<MusicComposer>> {
    INSTALLED.get().cloned()
}

/// Now, in Unix milliseconds; 0 before 1970.
pub fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| u64::try_from(since.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}
