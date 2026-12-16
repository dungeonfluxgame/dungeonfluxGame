//! The look studio's work over one picture generator and one text service: the frames' base poses,
//! each seat's versions (refine, keep, discard, start again) and the lock-in.
//!
//! A refine never replaces the kept version: it adds a pending version, and only the player's keep
//! makes it the kept one. A picture that arrives after a newer refine began is stale and can never
//! be kept (REF-032). Nothing is retried and nothing is counted against a quota (REF-034). A
//! picture is made on its own task, so a phone that stops waiting does not cancel what was paid
//! for. Every step is one `LOOK` line with ids, keys and counts only, never a name or the player's
//! words.

mod lock;
mod pack;
mod planning;
mod poses;
mod refine;
mod session;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::Notify;
use tokio::task::JoinHandle;

use df_playground::look::wire::PictureFailure;
use df_table::ports::Clock;

use super::catalog::{PublicHero, Studio, read_studio};
use super::request::{LookError, PosesView, is_image_refusal};
use super::store::{
    StudioRecord, read_poses, read_record_in_players_dir, write_record_in_players_dir,
};
use crate::blocking::run_blocking;
use crate::creation::expressions::HeroExpressionPipeline;
use crate::creation::model_3d::HeroModelPipeline;
use crate::imagegen::{GenerateError, ImageGenerator};
use crate::observe::WallClock;
use crate::seat::book::HeroRecord;
use crate::seat::request::SeatError;
use crate::state::AppState;
use crate::text::TextRuntime;

/// Environment variable controlling how many independent post-sheet pack items (`Headshot`,
/// `Portrait`, `Ready`) generate concurrently per hero (default `2`, clamped `1..=3`).
pub const LOOK_PACK_PARALLEL_VARIABLE: &str = "DF_LOOK_PACK_PARALLEL";

#[cfg(test)]
pub(in crate::look) use self::pack::pack_parallelism;
#[cfg(test)]
pub(in crate::look) use self::planning::{
    arrive, check_details, keep_in, plan_version, plan_version_with_pose,
};

/// The hero a seat plays, as the studio needs it.
#[derive(Debug, Clone)]
struct SeatHero {
    hero: u64,
    name: String,
    public: PublicHero,
}

/// Active background portrait pack tasks owned by a seat for one hero.
struct ActivePack {
    hero: u64,
    tasks: Vec<JoinHandle<()>>,
}

/// The look studio of the host.
pub struct LookStudio {
    generator: Arc<ImageGenerator>,
    text: Arc<TextRuntime>,
    /// Async two-stage 3D hero model pipeline triggered non-blockingly after hero lock-in.
    model_3d: Arc<HeroModelPipeline>,
    /// Async two-tier character expression strip pipeline triggered non-blockingly after lock-in.
    expressions: Arc<HeroExpressionPipeline>,
    /// Each seat's record, read from its file on first use. Held only to read or change a record
    /// and write its file, never across a model call or a picture.
    records: tokio::sync::Mutex<BTreeMap<u64, StudioRecord>>,
    /// Held around a read-then-write of the poses file.
    poses: tokio::sync::Mutex<()>,
    /// The tasks that wait for a picture and record it, owned until they end.
    followers: Mutex<Vec<JoinHandle<()>>>,
    /// Active background portrait pack tasks per seat so abandoning or switching heroes cancels
    /// remaining pack generation before it spends on discarded heroes.
    active_packs: Mutex<BTreeMap<u64, ActivePack>>,
    /// Wakes waiters (such as `ensure_reference_pack`) whenever a pack item's status changes.
    pack_notify: Notify,
}

fn assets(app: &AppState) -> PathBuf {
    app.playground().files().assets().to_path_buf()
}

fn now_ms() -> u64 {
    WallClock.now_ms()
}

/// The closed failure of a picture the image service did not store.
pub(crate) fn failure_of(error: &GenerateError) -> PictureFailure {
    if is_image_refusal(error) {
        return PictureFailure::Held;
    }
    match error {
        GenerateError::InvalidBody(_)
        | GenerateError::InvalidRequest(_)
        | GenerateError::NameBusy { .. }
        | GenerateError::Backend { .. } => PictureFailure::Backend,
        GenerateError::InvalidPicture { .. } | GenerateError::StoreFailed { .. } => {
            PictureFailure::NotStored
        }
        GenerateError::BaseUnreadable { .. } | GenerateError::ReferenceUnreadable { .. } => {
            PictureFailure::Unreadable
        }
        GenerateError::Stopped { .. } => PictureFailure::Stopped,
    }
}

impl LookStudio {
    pub fn new(generator: Arc<ImageGenerator>, text: Arc<TextRuntime>) -> Self {
        let model_3d = Arc::new(HeroModelPipeline::disabled(Arc::clone(&generator)));
        let expressions = Arc::new(HeroExpressionPipeline::disabled(Arc::clone(&generator)));
        Self {
            generator,
            text,
            model_3d,
            expressions,
            records: tokio::sync::Mutex::new(BTreeMap::new()),
            poses: tokio::sync::Mutex::new(()),
            followers: Mutex::new(Vec::new()),
            active_packs: Mutex::new(BTreeMap::new()),
            pack_notify: Notify::new(),
        }
    }

    /// Replaces the studio's async 3D hero model pipeline (enabled in production host startup or
    /// injected with fakes in tests).
    #[must_use]
    pub fn with_model_3d(mut self, model_3d: Arc<HeroModelPipeline>) -> Self {
        self.model_3d = model_3d;
        self
    }

    /// Replaces the studio's async character expression pipeline (enabled in host startup or
    /// injected with fakes in tests).
    #[must_use]
    pub fn with_expressions(mut self, expressions: Arc<HeroExpressionPipeline>) -> Self {
        self.expressions = expressions;
        self
    }

    /// Returns a shared handle to the character expression & NPC conjuration pipeline.
    #[must_use]
    pub(crate) fn expressions_pipeline(&self) -> Arc<HeroExpressionPipeline> {
        Arc::clone(&self.expressions)
    }

    /// The shared text runtime used for hero creation generation and moderation.
    pub(crate) fn text(&self) -> &Arc<TextRuntime> {
        &self.text
    }

    /// Whether the underlying image generator is switched on and able to produce artwork.
    pub(crate) fn generates(&self) -> bool {
        self.generator.generates()
    }

    /// Keeps a follower task until it ends, dropping those already ended.
    fn keep(&self, task: JoinHandle<()>) {
        let mut followers = self
            .followers
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        followers.retain(|follower| !follower.is_finished());
        followers.push(task);
    }

    async fn studio(app: &AppState) -> Result<Studio, LookError> {
        let assets = assets(app);
        run_blocking(move || read_studio(&assets), LookError::Stopped).await
    }

    async fn poses_now(app: &AppState) -> Result<PosesView, LookError> {
        let assets = assets(app);
        run_blocking(move || read_poses(&assets), LookError::Stopped).await
    }

    /// The hero the player at `seat` plays.
    async fn seat_hero(app: &AppState, seat: u64) -> Result<SeatHero, LookError> {
        let mut open = app.seats().open().await?;
        let books = open.books();
        let record = books
            .record_at(seat)
            .ok_or(SeatError::UnknownSeat { seat })?;
        let hero = record.hero.ok_or(LookError::NoHero { seat })?;
        let found = books.hero(hero).ok_or(SeatError::UnknownHero { hero })?;
        Ok(SeatHero {
            hero,
            name: found.name.clone(),
            public: PublicHero::of(found),
        })
    }

    /// The hero the player at `seat` plays, if any.
    async fn seat_hero_id(app: &AppState, seat: u64) -> Result<Option<u64>, LookError> {
        let mut open = app.seats().open().await?;
        let record = open
            .books()
            .record_at(seat)
            .ok_or(SeatError::UnknownSeat { seat })?;
        Ok(record.hero)
    }

    /// Clones `hero`'s record from the hero library.
    async fn load_hero_record(app: &AppState, hero: u64) -> Result<HeroRecord, LookError> {
        let mut open = app.seats().open().await?;
        open.books()
            .hero(hero)
            .cloned()
            .ok_or_else(|| SeatError::UnknownHero { hero }.into())
    }

    /// Runs `change` on `seat`'s record, read from its file on first use, and writes the file when
    /// the record changed. A change that fails leaves the record as it was.
    pub(in crate::look) async fn with_record<T>(
        &self,
        app: &AppState,
        seat: u64,
        change: impl FnOnce(&mut StudioRecord) -> Result<T, LookError>,
    ) -> Result<T, LookError> {
        let mut records = self.records.lock().await;
        let players_dir = app.players_dir().to_path_buf();
        let current = match records.get(&seat) {
            Some(record) => record.clone(),
            None => {
                let reading = players_dir.clone();
                let mut record = run_blocking(
                    move || read_record_in_players_dir(&reading, seat),
                    LookError::Stopped,
                )
                .await?;
                if record.interrupted() {
                    app.record_line_and_echo(format!("LOOK failed seat={seat} cause=interrupted"));
                }
                record
            }
        };
        let mut changed = current.clone();
        let answer = change(&mut changed)?;
        if changed != current {
            let written = changed.clone();
            run_blocking(
                move || write_record_in_players_dir(&players_dir, seat, &written),
                LookError::Stopped,
            )
            .await?;
        }
        records.insert(seat, changed);
        Ok(answer)
    }
}
