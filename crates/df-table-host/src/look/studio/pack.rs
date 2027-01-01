//! Hero portrait pack scheduling, parallelism, cancellation, and item rendering.

use std::sync::{Arc, PoisonError};
use std::time::Duration;

use tokio::task::{JoinHandle, JoinSet};

use df_playground::look::wire::{HeroPack, LookPackAsk, PackItem, PackStatus, PictureFailure};

use super::planning::{item_name, judge_look_or_fallback, picture_of, trait_constraints_clause};
use super::{ActivePack, LOOK_PACK_PARALLEL_VARIABLE, LookStudio, failure_of};
use crate::blocking::run_blocking;
use crate::imagegen::{ImageRequest, Purpose, SheetPick};
use crate::look::catalog::{PublicHero, Studio, merge_look_style_avoid, with_look_photorealism};
use crate::look::jev::{LookJudgement, held};
use crate::look::request::LookError;
use crate::media_library::media_directory;
use crate::persona::reference_sheet_name;
use crate::seat::book::{Book, HeroRecord};
use crate::state::AppState;

/// Put after the lock-in sheet's prompt, before the kept look's details: the three-view template
/// draws a plain figure, so what sets the hero apart is asked for in every view.
const SHEET_DETAILS_LEAD: &str =
    "In all three views, the same in each, the character shows these features of their look: ";
/// Mandatory headshot framing directive appended whenever a studio file's headshot prompt does not
/// already enforce a tight head-and-shoulders close-up crop.
const HEADSHOT_FRAMING_DIRECTIVE: &str = concat!(
    " STRICT FRAMING: tight square 1:1 head-and-shoulders close-up portrait ONLY — face and eyes ",
    "centered, filling roughly 65% of the square frame, cropped tightly at the upper collarbone and ",
    "shoulders so the face is unmistakable even in a 40px avatar circle; ZERO full-body, ZERO ",
    "torso below the chest, ZERO waist, ZERO legs, ZERO feet or boots."
);
/// Negative-prompt terms attached to every headshot request so full-body framing never leaks in.
const HEADSHOT_AVOID_TERMS: [&str; 12] = [
    "full body",
    "full-length figure",
    "standing full body",
    "torso below chest",
    "waist",
    "hips",
    "legs",
    "knees",
    "feet",
    "boots",
    "wide shot",
    "distant figure",
];
const DEFAULT_LOOK_PACK_PARALLEL: usize = 2;
const MAX_LOOK_PACK_PARALLEL: usize = 3;

/// Parses `DF_LOOK_PACK_PARALLEL`, clamping valid integers to `1..=3` and defaulting to `2`.
pub(in crate::look) fn pack_parallelism(setting: Option<&str>) -> usize {
    setting
        .and_then(|value| value.trim().parse::<usize>().ok())
        .map(|count| count.clamp(1, MAX_LOOK_PACK_PARALLEL))
        .unwrap_or(DEFAULT_LOOK_PACK_PARALLEL)
}

pub(in crate::look::studio) fn configured_pack_parallelism() -> usize {
    pack_parallelism(crate::environment::text(LOOK_PACK_PARALLEL_VARIABLE).as_deref())
}

impl LookStudio {
    /// Tracks a background portrait pack task for `(seat, hero)`, pruning completed tasks.
    pub(in crate::look::studio) fn track_pack(&self, seat: u64, hero: u64, task: JoinHandle<()>) {
        let mut packs = self
            .active_packs
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let entry = packs.entry(seat).or_insert_with(|| ActivePack {
            hero,
            tasks: Vec::new(),
        });
        if entry.hero != hero {
            for old in entry.tasks.drain(..) {
                if !old.is_finished() {
                    old.abort();
                }
            }
            entry.hero = hero;
        } else {
            entry.tasks.retain(|existing| !existing.is_finished());
        }
        entry.tasks.push(task);
    }

    /// Aborts any still-running background portrait pack tasks for `seat` unless they belong to
    /// `keep_hero`, logs `LOOK pack_cancelled seat=<seat> hero=<hero>`, and resets any unfinished
    /// `Pending` pack items on the abandoned hero back to `Missing`.
    pub(crate) async fn cancel_seat_pack(
        &self,
        app: &AppState,
        seat: u64,
        keep_hero: Option<u64>,
    ) -> Option<u64> {
        let cancelled_hero = {
            let mut packs = self
                .active_packs
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let should_cancel = packs
                .get(&seat)
                .is_some_and(|pack| keep_hero != Some(pack.hero));
            if !should_cancel {
                return None;
            }
            let pack = packs.remove(&seat)?;
            let mut aborted_any = false;
            for task in pack.tasks {
                if !task.is_finished() {
                    task.abort();
                    aborted_any = true;
                }
            }
            aborted_any.then_some(pack.hero)
        };
        let hero = cancelled_hero?;
        self.model_3d.cancel_hero(hero);
        self.expressions.cancel_hero(hero);
        if let Ok(mut open) = app.seats().open().await {
            let pending_items: Vec<PackItem> = open
                .books()
                .hero(hero)
                .map(|record| {
                    PackItem::ALL
                        .into_iter()
                        .filter(|item| *record.pack.get(*item) == PackStatus::Pending)
                        .collect()
                })
                .unwrap_or_default();
            if !pending_items.is_empty() {
                for item in pending_items {
                    if let Err(error) = open.books().set_pack(hero, item, PackStatus::Missing) {
                        app.record_line_and_echo(format!(
                            "LOOK pack_cancel_reset_failed seat={seat} hero={hero} item={} error={}",
                            item.key(),
                            error.key()
                        ));
                    }
                }
                if let Err(error) = open.save(Book::Heroes).await {
                    app.record_line_and_echo(format!(
                        "LOOK pack_cancel_save_failed seat={seat} hero={hero} error={}",
                        error.key()
                    ));
                }
            }
        }
        app.record_line_and_echo(format!("LOOK pack_cancelled seat={seat} hero={hero}"));
        self.pack_notify.notify_waiters();
        Some(hero)
    }

    /// Whether a background portrait pack task is still active for `hero`.
    fn has_active_pack(&self, hero: u64) -> bool {
        let packs = self
            .active_packs
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        packs
            .values()
            .any(|pack| pack.hero == hero && pack.tasks.iter().any(|task| !task.is_finished()))
    }

    /// Runs independent post-sheet pack items concurrently, bounded by `parallel` (clamped
    /// `1..=3`), prioritizing `Headshot` first. Uses a `JoinSet` so aborting the owning pack
    /// task cancels every in-flight sub-task cleanly.
    pub(in crate::look::studio) async fn run_parallel_items(
        self: &Arc<Self>,
        app: &Arc<AppState>,
        hero: u64,
        mut items: Vec<PackItem>,
        parallel: usize,
    ) {
        items.sort_by_key(|item| match item {
            PackItem::Headshot => 0u8,
            PackItem::Portrait => 1u8,
            PackItem::Ready => 2u8,
            PackItem::Sheet => 3u8,
        });
        let limit = parallel.clamp(1, MAX_LOOK_PACK_PARALLEL);
        if limit <= 1 || items.len() <= 1 {
            for item in items {
                self.make_item(app, hero, item).await;
            }
            return;
        }
        let mut pending = items.into_iter();
        let mut running = JoinSet::new();
        for item in pending.by_ref().take(limit) {
            let studio = Arc::clone(self);
            let owner = Arc::clone(app);
            running.spawn(async move {
                studio.make_item(&owner, hero, item).await;
            });
        }
        while running.join_next().await.is_some() {
            if let Some(next) = pending.next() {
                let studio = Arc::clone(self);
                let owner = Arc::clone(app);
                running.spawn(async move {
                    studio.make_item(&owner, hero, next).await;
                });
            }
        }
    }

    /// The approved portrait of `hero` as the library holds it now.
    pub(in crate::look::studio) async fn pack_portrait(
        &self,
        app: &AppState,
        hero: u64,
    ) -> Option<String> {
        let mut open = app.seats().open().await.ok()?;
        open.books().hero(hero)?.portrait.clone()
    }

    /// Claims `hero`'s pack items to make, marking them pending in one change of the library,
    /// then makes them on a task of its own: `item`, or every item `unmade` takes. Answers the
    /// items claimed; nothing is claimed twice, so nothing is paid for twice.
    pub(crate) async fn make_pack(
        self: &Arc<Self>,
        app: &Arc<AppState>,
        hero: u64,
        item: Option<PackItem>,
        unmade: fn(&PackStatus) -> bool,
    ) -> Result<Vec<PackItem>, LookError> {
        let (seat, has_portrait, items) = {
            let mut open = app.seats().open().await?;
            let seat = open
                .books()
                .records()
                .iter()
                .find(|record| record.hero == Some(hero))
                .map(|record| record.seat);
            let has_portrait = open
                .books()
                .hero(hero)
                .is_some_and(|record| record.portrait.is_some());
            let items = open.books().claim_pack(hero, item, unmade)?;
            if !items.is_empty() {
                open.save(Book::Heroes).await?;
            }
            (seat, has_portrait, items)
        };
        if let Some(seat) = seat {
            self.cancel_seat_pack(app, seat, Some(hero)).await;
        }
        if items.is_empty() {
            return Ok(items);
        }
        let studio = Arc::clone(self);
        let owner = Arc::clone(app);
        let claimed = items.clone();
        let task = tokio::spawn(async move {
            let mut remaining = claimed;
            if !has_portrait
                && let Some(pos) = remaining.iter().position(|it| *it == PackItem::Portrait)
            {
                let portrait = remaining.remove(pos);
                studio.make_item(&owner, hero, portrait).await;
            }
            if let Some(pos) = remaining.iter().position(|it| *it == PackItem::Sheet) {
                let sheet = remaining.remove(pos);
                studio.make_item(&owner, hero, sheet).await;
            }
            studio
                .run_parallel_items(&owner, hero, remaining, configured_pack_parallelism())
                .await;
        });
        match seat {
            Some(seat) => self.track_pack(seat, hero, task),
            None => self.keep(task),
        }
        Ok(items)
    }

    async fn has_media_file(app: &AppState, name: Option<String>) -> Result<bool, LookError> {
        let Some(name) = name else {
            return Ok(false);
        };
        let media = media_directory(app.playground().files());
        run_blocking(move || Ok(media.join(name).is_file()), LookError::Stopped).await
    }

    /// Waits cleanly while a background pack task or running image job is already producing
    /// `item` for `hero`, avoiding duplicate generation and `NameBusy` collisions.
    async fn wait_for_pending_item(&self, app: &AppState, hero: u64, item: PackItem) {
        let job_name = item_name(item, hero);
        let max_wait = self
            .generator
            .deadline()
            .saturating_add(Duration::from_secs(10));
        let started = tokio::time::Instant::now();
        loop {
            let notified = self.pack_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let status = match app.seats().open().await {
                Ok(mut open) => open
                    .books()
                    .hero(hero)
                    .map(|record| record.pack.get(item).clone()),
                Err(_) => None,
            };
            let job_running = self.generator.is_job_running(&job_name);
            let pending_active = status == Some(PackStatus::Pending) && self.has_active_pack(hero);
            if !job_running && !pending_active {
                break;
            }
            if started.elapsed() >= max_wait {
                break;
            }
            let _ = tokio::time::timeout(Duration::from_millis(50), notified).await;
        }
    }

    /// Ensures one pack `item` exists on disk for `hero`, waiting if an in-flight job is already
    /// producing it and generating it otherwise. Returns `true` when the item is present or was
    /// newly produced, `false` when generation failed.
    async fn ensure_pack_item(
        &self,
        app: &Arc<AppState>,
        hero: u64,
        item: PackItem,
    ) -> Result<bool, LookError> {
        let current_file = |record: &HeroRecord| match item {
            PackItem::Portrait => record.portrait.clone(),
            _ => record.pack.get(item).picture().map(str::to_owned),
        };
        let mut record = Self::load_hero_record(app, hero).await?;
        let mut has_file = Self::has_media_file(app, current_file(&record)).await?;
        if !has_file
            && (*record.pack.get(item) == PackStatus::Pending
                || self.generator.is_job_running(&item_name(item, hero)))
        {
            self.wait_for_pending_item(app, hero, item).await;
            record = Self::load_hero_record(app, hero).await?;
            has_file = Self::has_media_file(app, current_file(&record)).await?;
        }
        if has_file {
            return Ok(true);
        }
        if item == PackItem::Portrait && record.portrait.is_some() {
            self.attach(app, hero, None).await?;
        }
        self.set_item(app, hero, item, PackStatus::Pending).await;
        Ok(self.make_item(app, hero, item).await.is_some())
    }

    /// Ensures `hero` has its portrait, three-view reference sheet (`ref-<id>.png`), and
    /// headshot (`head-<id>.png`) generated and present on disk before a game starts. If an
    /// item is already `Pending` in a background pack job, waits cleanly for it to finish
    /// instead of colliding with `NameBusy`.
    pub(crate) async fn ensure_reference_pack(
        self: &Arc<Self>,
        app: &Arc<AppState>,
        hero: u64,
    ) -> Result<(), LookError> {
        if !self.ensure_pack_item(app, hero, PackItem::Portrait).await? {
            return Ok(());
        }
        let _ = self.ensure_pack_item(app, hero, PackItem::Sheet).await?;
        let _ = self.ensure_pack_item(app, hero, PackItem::Headshot).await?;
        Ok(())
    }

    async fn pack_of(&self, app: &AppState, hero: u64) -> Result<HeroPack, LookError> {
        Ok(Self::load_hero_record(app, hero).await?.pack)
    }

    /// Records `status` for `item` of `hero`'s pack; a library that will not take it is logged.
    async fn set_item(&self, app: &AppState, hero: u64, item: PackItem, status: PackStatus) {
        let written = async {
            let mut open = app.seats().open().await?;
            open.books().set_pack(hero, item, status)?;
            open.save(Book::Heroes).await
        }
        .await;
        if let Err(error) = written {
            app.record_line_and_echo(format!(
                "LOOK failed hero={hero} item={} stage=library cause={}",
                item.key(),
                error.key()
            ));
        }
        self.pack_notify.notify_waiters();
    }

    /// Makes one pack item and records how it ended; its picture when it was made.
    pub(in crate::look::studio) async fn make_item(
        &self,
        app: &Arc<AppState>,
        hero: u64,
        item: PackItem,
    ) -> Option<String> {
        let started = tokio::time::Instant::now();
        let made = self.item_picture(app, hero, item).await;
        let ms = df_types::saturating_millis(started.elapsed());
        let (status, line) = match &made {
            Ok(picture) => (
                PackStatus::Ready {
                    picture: picture.clone(),
                },
                format!("LOOK pack hero={hero} item={} ok ms={ms}", item.key()),
            ),
            Err(cause) => (
                PackStatus::Failed { cause: *cause },
                format!(
                    "LOOK pack hero={hero} item={} failed cause={} ms={ms}",
                    item.key(),
                    cause.key()
                ),
            ),
        };
        self.set_item(app, hero, item, status).await;
        app.record_line_and_echo(line);
        made.ok()
    }

    /// The request for `item` of `hero`: the sheet painted on the frame's three-view template
    /// after the portrait; every other item an edit of the portrait following the sheet's view
    /// that suits it.
    async fn item_request(
        &self,
        app: &AppState,
        record: &HeroRecord,
        item: PackItem,
    ) -> Result<ImageRequest, PictureFailure> {
        let studio = Self::studio(app)
            .await
            .map_err(|_| PictureFailure::NoPrompt)?;
        let portrait = match (&record.portrait, item) {
            (Some(portrait), _) => portrait.clone(),
            (None, PackItem::Portrait) => return self.fresh_portrait(app, &studio, record).await,
            (None, _) => return Err(PictureFailure::NoPortrait),
        };
        let prompts = &studio.prompts;
        let name = item_name(item, record.id);
        let trait_avoid = record
            .look
            .as_ref()
            .map(|draft| studio.trait_avoid_terms(draft))
            .unwrap_or_default();
        let (prompt, aspect, view) = match item {
            PackItem::Sheet => {
                let frame = studio
                    .frame_of(&record.species)
                    .map_err(|_| PictureFailure::NoTemplate)?;
                let template = Self::poses_now(app).await.ok().and_then(|poses| {
                    poses
                        .frames
                        .get(&frame)
                        .and_then(|poses| poses.sheet.clone())
                });
                // The template draws a plain figure: the kept look's details (an aura, a scar, its
                // jewellery) are asked for in every view, as the portrait shows them. When no
                // three-view template exists yet for this frame, generate the three-view sheet
                // directly from the hero's approved portrait.
                let details = record
                    .look
                    .as_ref()
                    .and_then(|draft| studio.details_text(draft));
                let (base_prompt, editing_image, follow_images) = match template {
                    Some(template) => (&prompts.lock_sheet, template, vec![portrait]),
                    None => (&prompts.sheet, portrait, Vec::new()),
                };
                let prompt = match details {
                    Some(details) => {
                        format!("{base_prompt} {SHEET_DETAILS_LEAD}{details}.")
                    }
                    None => base_prompt.clone(),
                };
                let prompt = with_look_photorealism(prompt);
                let avoid = merge_look_style_avoid(&trait_avoid);
                let mut req = ImageRequest::new(
                    &prompt,
                    &name,
                    Some(Purpose::Figure),
                    Some(prompts.sheet_aspect),
                )
                .and_then(|request| request.editing(&editing_image))
                .map_err(|_| PictureFailure::Backend)?;
                if !follow_images.is_empty() {
                    req = req
                        .following(&follow_images)
                        .map_err(|_| PictureFailure::Backend)?;
                }
                return Ok(req.avoiding(&avoid));
            }
            PackItem::Headshot => {
                let prompt = if prompts.headshot.contains("ZERO full-body") {
                    prompts.headshot.clone()
                } else {
                    format!("{}{HEADSHOT_FRAMING_DIRECTIVE}", prompts.headshot)
                };
                let prompt = with_look_photorealism(prompt);
                let mut references = vec![portrait];
                if let Some(sheet_pic) = record.pack.sheet.picture() {
                    references.push(sheet_pic.to_owned());
                }
                let mut avoid: Vec<String> = HEADSHOT_AVOID_TERMS
                    .iter()
                    .map(|term| (*term).to_owned())
                    .collect();
                avoid.extend(trait_avoid);
                let avoid = merge_look_style_avoid(&avoid);
                return ImageRequest::new(
                    &prompt,
                    &name,
                    Some(Purpose::Figure),
                    Some(prompts.headshot_aspect),
                )
                .and_then(|request| request.following(&references))
                .map(|request| {
                    request
                        .showing_sheets(Some(SheetPick::Front))
                        .avoiding(&avoid)
                })
                .map_err(|_| PictureFailure::Backend);
            }
            PackItem::Portrait => (
                with_look_photorealism(prompts.half_portrait.clone()),
                prompts.half_portrait_aspect,
                SheetPick::Front,
            ),
            PackItem::Ready => (
                studio
                    .ready_prompt(&record.class)
                    .map_err(|_| PictureFailure::NoPrompt)?,
                prompts.pose_aspect,
                SheetPick::FullLength,
            ),
        };
        let sheet: Vec<String> = record
            .pack
            .sheet
            .picture()
            .map(str::to_owned)
            .into_iter()
            .collect();
        let avoid = merge_look_style_avoid(&trait_avoid);
        ImageRequest::new(&prompt, &name, Some(Purpose::Figure), Some(aspect))
            .and_then(|request| request.editing(&portrait))
            .and_then(|request| request.following(&sheet))
            .map(|request| request.showing_sheets(Some(view)).avoiding(&avoid))
            .map_err(|_| PictureFailure::Backend)
    }

    /// A portrait of a hero locked in without one, painted anew from its locked look (or its
    /// name, species, and class when locked without a look draft), after Jev's judgement.
    async fn fresh_portrait(
        &self,
        app: &AppState,
        studio: &Studio,
        record: &HeroRecord,
    ) -> Result<ImageRequest, PictureFailure> {
        let public = PublicHero::of(record);
        let (description, positive_constraints, avoid) = match record.look.as_ref() {
            Some(look) => {
                let desc = studio
                    .description(&public, look)
                    .map_err(|_| PictureFailure::NoPrompt)?;
                let (pos, neg) = studio.trait_constraints(&public, look);
                (desc, pos, neg)
            }
            None => (
                format!("{}, a {} {}", record.name, record.species, record.class),
                Vec::new(),
                Vec::new(),
            ),
        };
        let LookJudgement {
            category,
            safe_visual_prompt,
        } = judge_look_or_fallback(&self.text, app, ("hero", record.id), &description, None)
            .await
            .map_err(|_| PictureFailure::Backend)?;
        if held(category).is_some() {
            return Err(PictureFailure::Held);
        }
        let mut description = match safe_visual_prompt {
            Some(translated) => {
                app.record_line_and_echo(format!(
                    "LOOK trait_translated hero={} original_chars={} translated_chars={}",
                    record.id,
                    description.chars().count(),
                    translated.chars().count()
                ));
                translated
            }
            None => description,
        };
        description.push_str(&trait_constraints_clause(&positive_constraints));
        let frame = studio.frame_of(&record.species).ok();
        let pose = match frame {
            Some(frame) => Self::poses_now(app).await.ok().and_then(|poses| {
                poses
                    .base_pose_for(frame)
                    .map(|(base, reused)| (base.to_owned(), reused))
            }),
            None => None,
        };
        let prompt = match (frame, &pose) {
            (Some(frame), Some((_, reused_medium))) => {
                studio.first_prompt_for_frame(&description, frame, *reused_medium)
            }
            _ => studio.first_prompt(&description),
        };
        let avoid = merge_look_style_avoid(&avoid);
        let mut request = ImageRequest::new(
            &prompt,
            &item_name(PackItem::Portrait, record.id),
            Some(Purpose::Figure),
            Some(studio.prompts.pose_aspect),
        )
        .map_err(|_| PictureFailure::Backend)?
        .avoiding(&avoid);
        if let Some((base, _)) = pose {
            request = request
                .editing(&base)
                .map_err(|_| PictureFailure::Backend)?;
        }
        Ok(request)
    }

    /// The picture of `item` for `hero`, made and stored.
    async fn item_picture(
        &self,
        app: &Arc<AppState>,
        hero: u64,
        item: PackItem,
    ) -> Result<String, PictureFailure> {
        let record = Self::load_hero_record(app, hero)
            .await
            .map_err(|_| PictureFailure::Library)?;
        let request = self.item_request(app, &record, item).await?;
        let started = self
            .generator
            .start(app, request)
            .await
            .map_err(|error| failure_of(&error))?;
        let picture = picture_of(started.finished.await)?;
        if item == PackItem::Portrait && record.portrait.is_none() {
            self.attach(app, hero, Some(picture.clone()))
                .await
                .map_err(|_| PictureFailure::Library)?;
        }
        Ok(picture)
    }

    /// The reference sheet of the character `id` for a picture: a seated player's hero whose
    /// persona `id` is, by its pack; otherwise `ref-<id>` when the media library holds it.
    pub(crate) async fn reference_of(
        app: &AppState,
        id: &str,
    ) -> Result<Option<String>, LookError> {
        {
            let mut open = app.seats().open().await?;
            let books = open.books();
            // A seat that plays this character answers for it: its hero's sheet, or none yet,
            // never the stock character's.
            if let Some(record) = books
                .records()
                .iter()
                .find(|record| record.persona.as_deref() == Some(id))
            {
                return Ok(record
                    .hero
                    .and_then(|hero| books.hero(hero))
                    .and_then(|hero| hero.pack.sheet.picture().map(str::to_owned)));
            }
        }
        let named = reference_sheet_name(id);
        let media = media_directory(app.playground().files());
        let held = {
            let named = named.clone();
            run_blocking(move || Ok(media.join(named).is_file()), LookError::Stopped).await?
        };
        Ok(held.then_some(named))
    }

    /// Makes the pack of the hero at `seat` again: `ask.item`, or every item not made. Answers
    /// the pack as it stands now; the pictures follow on their own task.
    pub(crate) async fn remake_pack(
        self: &Arc<Self>,
        app: &Arc<AppState>,
        seat: u64,
        ask: LookPackAsk,
    ) -> Result<HeroPack, LookError> {
        let hero = Self::seat_hero(app, seat).await?;
        self.make_pack(app, hero.hero, ask.item, |status| {
            matches!(status, PackStatus::Missing | PackStatus::Failed { .. })
        })
        .await?;
        app.record_line(format!(
            "LOOK pack_asked seat={seat} hero={} item={}",
            hero.hero,
            ask.item.map_or("missing", PackItem::key)
        ));
        self.pack_of(app, hero.hero).await
    }
}
