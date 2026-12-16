//! Hero look lock-in, studio reopen, and library portrait attachment.

use std::sync::Arc;

use df_playground::look::wire::{
    LockState, LookDraft, LookLock, LookLockAsk, LookStudioView, PackItem, VersionState,
};

use super::pack::configured_pack_parallelism;
use super::planning::{VersionCall, check_not_locked};
use super::{LookStudio, SeatHero};
use crate::imagegen::GenerateError;
use crate::look::request::LookError;
use crate::seat::book::Book;
use crate::state::AppState;

impl LookStudio {
    /// Locks the look at `seat` in for the seat's hero: the kept version (or one rendered now from
    /// the draft, REF-059) becomes the portrait, and the reference sheet is made from it on the
    /// frame's three-view pose. With `wait`, answers when both pictures ended.
    pub(crate) async fn lock(
        self: &Arc<Self>,
        app: &Arc<AppState>,
        seat: u64,
        ask: LookLockAsk,
        wait: bool,
    ) -> Result<LookStudioView, LookError> {
        if app.imagegen_required() && !self.generator.generates() {
            app.record_line_and_echo(format!(
                "LOOK refused seat={seat} stage=lock cause=imagegen_unavailable"
            ));
            return Err(LookError::Generate {
                cause: GenerateError::Backend {
                    job: None,
                    backend: crate::imagegen::BackendError::NotSwitchedOn,
                },
            });
        }
        let hero = Self::seat_hero(app, seat).await?;
        let (kept, view) = self
            .with_record(app, seat, |record| {
                record.for_hero(hero.hero);
                check_not_locked(record)?;
                let kept = record.view.kept.and_then(|id| {
                    let version = record.view.versions.iter().find(|known| known.id == id)?;
                    Some((version.picture.clone()?, version.draft.clone()))
                });
                let state = match &kept {
                    Some((portrait, _)) => LockState::Sheet {
                        portrait: Some(portrait.clone()),
                    },
                    None => LockState::Portrait,
                };
                record.view.lock = Some(LookLock {
                    hero: hero.hero,
                    state,
                });
                Ok((kept, record.view.clone()))
            })
            .await?;
        self.cancel_seat_pack(app, seat, Some(hero.hero)).await;
        let hero_id = hero.hero;
        let studio = Arc::clone(self);
        let owner = Arc::clone(app);
        let task = tokio::spawn(async move {
            studio.lock_in(&owner, seat, &hero, &ask.draft, kept).await;
        });
        if !wait {
            self.track_pack(seat, hero_id, task);
            return Ok(self.supplied(app, seat, view).await);
        }
        task.await.map_err(|_| LookError::Stopped)?;
        self.view(app, seat).await
    }

    /// The lock-in's work: the portrait (the kept version, or one rendered now, REF-059), then
    /// the hero's pack: the reference sheet before the lock-in ends, then the headshot, the
    /// half-body portrait and the ready pose. A picture that fails is logged and left out; the
    /// hero locks in all the same.
    async fn lock_in(
        self: &Arc<Self>,
        app: &Arc<AppState>,
        seat: u64,
        hero: &SeatHero,
        draft: &LookDraft,
        kept: Option<(String, LookDraft)>,
    ) {
        let (portrait, look) = match kept {
            Some((portrait, look)) => (Some(portrait), Some(look)),
            None => self.lock_portrait(app, seat, hero, draft).await,
        };
        let locked = async {
            let mut open = app.seats().open().await?;
            open.books().lock_hero(hero.hero, portrait.clone(), look)?;
            open.save(Book::Heroes).await
        }
        .await;
        if let Err(error) = &locked {
            app.record_line_and_echo(format!(
                "LOOK failed seat={seat} hero={} stage=library cause={}",
                hero.hero,
                error.key()
            ));
            // The hero is not locked in the library, so it is not locked in at all: the studio
            // opens again for another Lock in, never a success screen over a hero not saved.
            self.unlock(app, seat, hero.hero).await;
            return;
        }
        let state = LockState::Sheet {
            portrait: portrait.clone(),
        };
        self.set_lock(app, seat, hero.hero, state).await;
        // A failed portrait is made again first, from the look, as every other item follows it.
        if portrait.is_none() {
            let _ = self.make_item(app, hero.hero, PackItem::Portrait).await;
        }
        // Sheet runs next so `ref-<id>` is ready for the remaining items and lock-in completes.
        let sheet = self.make_item(app, hero.hero, PackItem::Sheet).await;
        let state = LockState::Locked {
            portrait: self.pack_portrait(app, hero.hero).await,
            sheet: sheet.clone(),
        };
        self.set_lock(app, seat, hero.hero, state).await;
        app.record_line_and_echo(format!(
            "LOOK locked seat={seat} hero={} sheet={}",
            hero.hero,
            if sheet.is_some() { "ok" } else { "failed" }
        ));
        // Remaining independent pack items run concurrently, bounded by `DF_LOOK_PACK_PARALLEL`
        // with `Headshot` prioritized first.
        let remaining = if portrait.is_none() {
            vec![PackItem::Headshot, PackItem::Ready]
        } else {
            vec![PackItem::Headshot, PackItem::Portrait, PackItem::Ready]
        };
        self.run_parallel_items(app, hero.hero, remaining, configured_pack_parallelism())
            .await;
        // Fire the async two-stage T-pose + 3D model pipeline in the background without blocking.
        let _ = self
            .model_3d
            .trigger_for_hero(app, Some(seat), hero.hero)
            .await;
        // Fire the async two-tier expression strip pipeline in the background without blocking.
        let _ = self.expressions.trigger_for_hero(app, hero.hero).await;
    }

    /// The one portrait of a design with no kept version, kept once made; none when it failed.
    async fn lock_portrait(
        self: &Arc<Self>,
        app: &Arc<AppState>,
        seat: u64,
        hero: &SeatHero,
        draft: &LookDraft,
    ) -> (Option<String>, Option<LookDraft>) {
        let call = VersionCall {
            seat,
            kept: None,
            locking: true,
            wait: true,
        };
        match self.new_version(app, hero, draft, None, call).await {
            Ok(version) if version.state == VersionState::Ready => {
                let kept = self
                    .with_record(app, seat, |record| {
                        record.view.kept = Some(version.id);
                        Ok(())
                    })
                    .await;
                if let Err(error) = kept {
                    app.record_line_and_echo(format!(
                        "LOOK failed seat={seat} stage=portrait cause={}",
                        error.key()
                    ));
                }
                (version.picture, Some(version.draft))
            }
            // The version's draft was read and checked: a portrait made later follows it.
            Ok(version) => (None, Some(version.draft)),
            Err(error) => {
                app.record_line_and_echo(format!(
                    "LOOK failed seat={seat} stage=portrait cause={}",
                    error.key()
                ));
                (None, None)
            }
        }
    }

    /// Reopens the look studio for `seat`'s locked-in hero, preserving all previous versions and
    /// the kept portrait so the player can refine it further.
    pub(crate) async fn reopen(
        &self,
        app: &Arc<AppState>,
        seat: u64,
    ) -> Result<LookStudioView, LookError> {
        let hero = Self::seat_hero(app, seat).await?;
        {
            let mut open = app.seats().open().await?;
            open.books().unlock_hero(hero.hero)?;
            open.save(Book::Heroes).await?;
        }
        self.cancel_seat_pack(app, seat, None).await;
        self.model_3d.cancel_hero(hero.hero);
        self.expressions.cancel_hero(hero.hero);
        self.unlock(app, seat, hero.hero).await;
        crate::seat::lobby::show(app).await;
        app.record_line_and_echo(format!("LOOK reopened seat={seat} hero={}", hero.hero));
        self.view(app, seat).await
    }

    /// Clears the lock-in under way at `seat` for `hero`, when the seat's studio is still that
    /// hero's; a studio that cannot be written is logged.
    async fn unlock(&self, app: &AppState, seat: u64, hero: u64) {
        self.expressions.cancel_hero(hero);
        let cleared = self
            .with_record(app, seat, |record| {
                if record.hero == Some(hero)
                    && record
                        .view
                        .lock
                        .as_ref()
                        .is_some_and(|lock| lock.hero == hero)
                {
                    record.view.lock = None;
                }
                Ok(())
            })
            .await;
        if let Err(error) = cleared {
            app.record_line_and_echo(format!(
                "LOOK failed seat={seat} hero={hero} stage=record cause={}",
                error.key()
            ));
        }
    }

    async fn set_lock(&self, app: &AppState, seat: u64, hero: u64, state: LockState) {
        let set = self
            .with_record(app, seat, |record| {
                // The seat may have changed hands meanwhile: only its hero's studio is written.
                if record.hero == Some(hero) {
                    record.view.lock = Some(LookLock { hero, state });
                }
                Ok(())
            })
            .await;
        if let Err(error) = set {
            app.record_line_and_echo(format!(
                "LOOK failed seat={seat} hero={hero} stage=record cause={}",
                error.key()
            ));
        }
    }

    /// Points the hero in the hero library at its locked-in portrait.
    pub(in crate::look::studio) async fn attach(
        &self,
        app: &AppState,
        hero: u64,
        portrait: Option<String>,
    ) -> Result<(), LookError> {
        let mut open = app.seats().open().await?;
        open.books().set_portrait(hero, portrait)?;
        open.save(Book::Heroes).await?;
        Ok(())
    }
}
