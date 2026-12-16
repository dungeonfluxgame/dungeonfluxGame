//! Seat/hero session queries, hero creation/binding, and 3D/expression status lookups.

use std::sync::Arc;

use df_playground::look::wire::{
    LockState, LookControls, LookLock, LookStartAsk, LookStartOptions, LookStudioView, NoPicture,
};
use df_rules::local_journey::valid_character_name;

use super::LookStudio;
use crate::blocking::run_blocking;
use crate::creation::expressions::{ExpressionManifest, hero_actor_key, load_expression_manifest};
use crate::creation::model_3d::{HeroModelStatusRecord, TriggerOutcome, hero_model_status};
use crate::look::catalog::PublicHero;
use crate::look::request::{HeroBind, HeroLook, LookError};
use crate::media_library::media_directory;
use crate::seat::book::{Book, HeroRecord};
use crate::seat::request::SeatError;
use crate::state::AppState;

async fn read_hero_expression_manifest(app: &AppState, hero: u64) -> Option<ExpressionManifest> {
    let players_dir = app.players_dir().to_path_buf();
    let actor_key = hero_actor_key(hero);
    tokio::task::spawn_blocking(move || load_expression_manifest(&players_dir, &actor_key))
        .await
        .ok()
        .flatten()
}

impl LookStudio {
    /// Reads the persisted expression manifest for `hero`, if present.
    pub(crate) async fn expressions_manifest(
        &self,
        app: &Arc<AppState>,
        hero: u64,
    ) -> Option<ExpressionManifest> {
        let existing = read_hero_expression_manifest(app, hero).await;
        if existing.is_none() {
            let _ = self.expressions.trigger_for_hero(app, hero).await;
            return read_hero_expression_manifest(app, hero).await;
        }
        existing
    }

    /// Reads the persisted 3D hero model pipeline status sidecar for `hero_id`, if present.
    pub(crate) async fn model_3d_status(
        &self,
        app: &AppState,
        hero_id: u64,
    ) -> Result<Option<HeroModelStatusRecord>, LookError> {
        let players_dir = app.players_dir().to_path_buf();
        run_blocking(
            move || Ok(hero_model_status(&players_dir, hero_id)),
            LookError::Stopped,
        )
        .await
    }

    /// Retries async 3D hero model generation for `hero_id` on `seat`.
    pub(crate) async fn retry_model_3d(
        &self,
        app: &Arc<AppState>,
        seat: u64,
        hero_id: u64,
    ) -> TriggerOutcome {
        self.model_3d.retry_for_hero(app, Some(seat), hero_id).await
    }

    /// The studio of `seat`.
    pub(crate) async fn view(
        &self,
        app: &AppState,
        seat: u64,
    ) -> Result<LookStudioView, LookError> {
        let hero = Self::seat_hero_id(app, seat).await?;
        let view = self
            .with_record(app, seat, |record| {
                Ok(match hero {
                    Some(hero) if record.hero == Some(hero) => record.view.clone(),
                    _ => LookStudioView::default(),
                })
            })
            .await?;
        Ok(self.supplied(app, seat, view).await)
    }

    /// `view` with whether the seat has a hero, why no picture can be made now, if none can,
    /// and where the locked-in hero's 3D model stands, if one was asked for.
    pub(in crate::look::studio) async fn supplied(
        &self,
        app: &AppState,
        seat: u64,
        mut view: LookStudioView,
    ) -> LookStudioView {
        view.has_hero = Self::seat_hero(app, seat).await.is_ok();
        view.no_picture = self.no_picture(app, seat).await;
        view.model = match &view.lock {
            Some(lock) => self
                .model_3d_status(app, lock.hero)
                .await
                .ok()
                .flatten()
                .map(|record| record.status.stage()),
            None => None,
        };
        view
    }

    /// Why the studio cannot make a picture of the seat's hero: the image service is off, or the
    /// hero's body frame has no base pose chosen yet. None when it can, or when the seat has no
    /// hero to look up.
    async fn no_picture(&self, app: &AppState, seat: u64) -> Option<NoPicture> {
        if !self.generator.generates() {
            return Some(NoPicture::ServiceOff);
        }
        let hero = Self::seat_hero(app, seat).await.ok()?;
        let frame = Self::studio(app)
            .await
            .ok()?
            .frame_of(&hero.public.species)
            .ok()?;
        let poses = Self::poses_now(app).await.ok()?;
        let base = poses.base_pose_for(frame);
        base.is_none().then_some(NoPicture::NoBasePose)
    }

    /// The controls of the hero at `seat`.
    pub(crate) async fn controls(
        &self,
        app: &AppState,
        seat: u64,
    ) -> Result<LookControls, LookError> {
        let hero = Self::seat_hero(app, seat).await?;
        let studio = Self::studio(app).await?;
        let mut controls = studio.controls(&hero.public.species, hero.hero)?;
        controls.hero_words =
            studio.hero_words(&hero.name, &hero.public.species, &hero.public.class);
        Ok(controls)
    }

    /// The kept look of the hero `seat` plays, for a runner's scene prompts: the hero, its details
    /// (the chips) and its whole look in the studio's words; none of them for a hero locked with
    /// no design.
    pub(crate) async fn hero_look(app: &AppState, seat: u64) -> Result<HeroLook, LookError> {
        let record = {
            let mut open = app.seats().open().await?;
            let books = open.books();
            let hero = books
                .records()
                .iter()
                .find(|record| record.seat == seat)
                .ok_or(SeatError::UnknownSeat { seat })?
                .hero
                .ok_or(LookError::NoHero { seat })?;
            books
                .hero(hero)
                .cloned()
                .ok_or(SeatError::UnknownHero { hero })?
        };
        let studio = Self::studio(app).await?;
        let details = record
            .look
            .as_ref()
            .and_then(|draft| studio.details_text(draft));
        Ok(HeroLook {
            hero: record.id,
            details,
            look: Self::locked_look(app, &record).await?,
        })
    }

    /// The whole public look of `hero`'s locked design in the studio's words (species, class, each
    /// control, each detail); none for a hero locked with no design.
    pub(crate) async fn locked_look(
        app: &AppState,
        hero: &HeroRecord,
    ) -> Result<Option<String>, LookError> {
        let Some(draft) = &hero.look else {
            return Ok(None);
        };
        let studio = Self::studio(app).await?;
        studio.description(&PublicHero::of(hero), draft).map(Some)
    }

    /// What a new hero may be started as.
    pub(crate) async fn start_options(
        &self,
        app: &AppState,
    ) -> Result<LookStartOptions, LookError> {
        let studio = Self::studio(app).await?;
        let pictures = studio.example_pictures();
        let media = media_directory(app.playground().files());
        let held = run_blocking(
            move || {
                Ok(pictures
                    .into_iter()
                    .filter(|picture| media.join(picture).is_file())
                    .collect::<Vec<_>>())
            },
            LookError::Stopped,
        )
        .await?;
        Ok(studio.start_options(|picture| held.iter().any(|known| known == picture)))
    }

    /// A new hero for the player at `seat`, played at the seat, with its look studio afresh (the
    /// version numbers go on, so no picture is overwritten). Its build is made later (P2).
    pub(crate) async fn start_hero(
        &self,
        app: &AppState,
        seat: u64,
        ask: LookStartAsk,
    ) -> Result<LookStudioView, LookError> {
        let name = ask.name.trim();
        if !valid_character_name(name) {
            return Err(SeatError::InvalidName.into());
        }
        Self::studio(app)
            .await?
            .check_start(&ask.species, &ask.class)?;
        self.with_record(app, seat, |record| match &record.view.lock {
            Some(LookLock {
                state: LockState::Portrait | LockState::Sheet { .. },
                ..
            }) => Err(LookError::LockBusy),
            _ => Ok(()),
        })
        .await?;
        let hero = {
            let mut open = app.seats().open().await?;
            // The day's Start holds the party it claimed: a new hero is not bound under it. Checked
            // while the seat book is held, as the Hero action does (`seat::routes::choose_hero`).
            if crate::creation::start_claimed(app).await {
                return Err(SeatError::NotApplied.into());
            }
            let key = open
                .books()
                .record_at(seat)
                .ok_or(SeatError::UnknownSeat { seat })?
                .key
                .clone();
            // The seat's lobby Ready was for its old hero: taken back first, under the same lock,
            // and a Ready that cannot be taken back keeps the old hero (the phone may ask again).
            if let Ok(engine) = app.engine()
                && !matches!(
                    crate::seat::table::take_ready_back(engine, seat).await,
                    Ok(true)
                )
            {
                return Err(SeatError::NotApplied.into());
            }
            let card = open
                .books()
                .add_hero(seat, name, &ask.species, &ask.class)?;
            open.books().choose_hero(&key, card.id)?;
            open.save(Book::Heroes).await?;
            open.save(Book::Seats).await?;
            card.id
        };
        self.cancel_seat_pack(app, seat, Some(hero)).await;
        let view = self
            .with_record(app, seat, |record| {
                record.view = LookStudioView::default();
                record.read_details.clear();
                record.hero = Some(hero);
                Ok(record.view.clone())
            })
            .await?;
        app.record_line(format!("LOOK start seat={seat} hero={hero}"));
        Ok(self.supplied(app, seat, view).await)
    }

    /// Makes `bind.hero`, one of the seat player's own heroes, the hero they play: the dev command
    /// line's way to what the phone's hero choice does.
    pub(crate) async fn bind_hero(app: &AppState, bind: HeroBind) -> Result<HeroBind, LookError> {
        let mut open = app.seats().open().await?;
        if crate::creation::start_claimed(app).await {
            return Err(SeatError::NotApplied.into());
        }
        let key = open
            .books()
            .record_at(bind.seat)
            .ok_or(SeatError::UnknownSeat { seat: bind.seat })?
            .key
            .clone();
        open.books().choose_hero(&key, bind.hero)?;
        open.save(Book::Seats).await?;
        drop(open);
        if let Some(studio) = app.look() {
            studio
                .cancel_seat_pack(app, bind.seat, Some(bind.hero))
                .await;
        }
        app.record_line(format!("LOOK hero seat={} hero={}", bind.seat, bind.hero));
        Ok(bind)
    }
}
