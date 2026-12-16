//! Interactive look refinement, detail extraction, version selection, and draft rolling.

use std::sync::Arc;

use tokio::sync::oneshot;

use df_imagery::CreatorCategory;
use df_playground::look::wire::{
    LockState, LookDetails, LookDraft, LookRefineAsk, LookStudioView, LookVersion, VersionState,
};

use super::planning::{
    CUSTOM_EDIT_TAIL, VersionCall, arrive, check_details, check_not_locked, check_refinable,
    judge_look_or_fallback, keep_in, parent_key, parent_of, picture_of, plan_version_with_pose,
    version_mut, version_name,
};
use super::{LookStudio, SeatHero, failure_of, now_ms};
use crate::adapters::{EntropySource, SeededEntropy, SystemEntropy};
use crate::imagegen::{GenerateError, ImageRequest, JobState, JobView};
use crate::look::jev::{DetailsRead, LookJudgement, held, read_details};
use crate::look::request::{LookError, is_image_refusal};
use crate::state::AppState;

impl LookStudio {
    /// The player's `words` read by Jev, for the hero at `seat`: the controls they set and the
    /// details no control covers. One `LOOK details seat= chips= controls= dropped= category=`
    /// line, and one `LOOK details_dropped seat= control= option=` line for each control pair that
    /// is not the studio's.
    pub(crate) async fn details(
        &self,
        app: &AppState,
        seat: u64,
        words: &str,
    ) -> Result<LookDetails, LookError> {
        if words.trim().is_empty() {
            return Err(LookError::EmptyWords);
        }
        let hero = Self::seat_hero(app, seat).await?;
        let studio = Self::studio(app).await?;
        let context = studio.hero_context(&hero.public);
        let controls = studio.word_controls(&hero.public.species)?;
        let DetailsRead {
            values,
            details,
            dropped,
            category,
        } = read_details(&self.text, words, &context, &controls).await?;
        let read = details.clone();
        self.with_record(app, seat, |record| {
            record.for_hero(hero.hero);
            for detail in read {
                if !record.read_details.contains(&detail) {
                    record.read_details.push(detail);
                }
            }
            Ok(())
        })
        .await?;
        for (control, option) in &dropped {
            app.record_line(format!(
                "LOOK details_dropped seat={seat} control={control} option={option}"
            ));
        }
        app.record_line(format!(
            "LOOK details seat={seat} chips={} controls={} dropped={} category={}",
            details.len(),
            values.len(),
            dropped.len(),
            category.key()
        ));
        Ok(LookDetails { values, details })
    }

    /// Makes a new version of the look at `seat` from the phone's draft and optional custom prompt.
    pub(crate) async fn refine(
        self: &Arc<Self>,
        app: &Arc<AppState>,
        seat: u64,
        ask: LookRefineAsk,
        wait: bool,
    ) -> Result<LookVersion, LookError> {
        let hero = Self::seat_hero(app, seat).await?;
        let call = VersionCall {
            seat,
            kept: ask.kept,
            locking: false,
            wait,
        };
        self.new_version(app, &hero, &ask.draft, ask.prompt.as_deref(), call)
            .await
    }

    /// Plans, judges and starts one version.
    pub(in crate::look::studio) async fn new_version(
        self: &Arc<Self>,
        app: &Arc<AppState>,
        hero: &SeatHero,
        draft: &LookDraft,
        custom_prompt: Option<&str>,
        call: VersionCall,
    ) -> Result<LookVersion, LookError> {
        let VersionCall {
            seat,
            kept,
            locking,
            ..
        } = call;
        let studio = Self::studio(app).await?;
        // A control the player left unset is rolled, and the version's draft shows what it was.
        let draft = studio.roll(
            &hero.public.species,
            draft,
            false,
            &mut SystemEntropy::new(),
        )?;
        let draft = studio.settle(&hero.public.species, &draft)?;
        let frame = studio.frame_of(&hero.public.species)?;
        let poses = Self::poses_now(app).await?;
        let (base_pose, reused_medium) = poses
            .base_pose_for(frame)
            .map(|(base, reused)| (base.to_owned(), reused))
            .ok_or(LookError::PoseNotChosen { frame })?;
        let parent = self
            .with_record(app, seat, |record| {
                record.for_hero(hero.hero);
                check_refinable(record, kept, locking)?;
                check_details(&studio, record, &draft)?;
                parent_of(record, kept)
            })
            .await?;
        let trimmed_custom = custom_prompt.map(str::trim).filter(|text| !text.is_empty());
        let mut plan = plan_version_with_pose(
            &studio,
            &hero.public,
            draft,
            parent,
            &base_pose,
            reused_medium,
            trimmed_custom,
        )?;
        // Checked once before Jev is asked, so a request the image service cannot take costs no
        // reading; the stand-in name is replaced by the version's below.
        plan.request(&studio, "look-check")?;
        let mut judged = studio.description(&hero.public, &plan.draft)?;
        if let Some(extra) = trimmed_custom {
            judged.push_str(". ");
            judged.push_str(extra);
        }
        let LookJudgement {
            category,
            safe_visual_prompt,
        } = judge_look_or_fallback(&self.text, app, ("seat", seat), &judged, trimmed_custom)
            .await?;
        if let Some(cause) = held(category) {
            app.record_line(format!(
                "LOOK held seat={seat} category={} cause={}",
                category.key(),
                cause.key()
            ));
            return Err(LookError::Held { cause });
        }
        if let Some(translated) = safe_visual_prompt.as_deref() {
            let original_chars = trimmed_custom.unwrap_or(&judged).chars().count();
            let translated_chars = translated.chars().count();
            app.record_line_and_echo(format!(
                "LOOK trait_translated seat={seat} original_chars={original_chars} \
                 translated_chars={translated_chars}"
            ));
            plan = if trimmed_custom.is_some() {
                plan_version_with_pose(
                    &studio,
                    &hero.public,
                    plan.draft,
                    plan.parent,
                    &base_pose,
                    reused_medium,
                    Some(translated),
                )?
            } else if plan.parent.is_none() {
                plan.prompt = studio.first_prompt_for_frame(translated, frame, reused_medium);
                plan
            } else {
                let prompt_changes = vec![format!(
                    "Apply this requested visual change prominently and visibly: {translated}"
                )];
                plan.prompt = format!("{}{CUSTOM_EDIT_TAIL}", studio.edit_prompt(&prompt_changes));
                plan
            };
            plan.request(&studio, "look-check")?;
        }
        let pending = self
            .with_record(app, seat, |record| {
                record.for_hero(hero.hero);
                check_refinable(record, kept, locking)?;
                let id = record.next_version.max(1);
                record.next_version = id + 1;
                let version = LookVersion {
                    id,
                    parent: plan.parent.as_ref().map(|parent| parent.id),
                    draft: plan.draft.clone(),
                    changes: plan.changes.clone(),
                    picture: None,
                    state: VersionState::Pending,
                    asked_ms: now_ms(),
                    took_ms: None,
                };
                record.view.versions.push(version.clone());
                Ok(version)
            })
            .await?;
        let request = plan.request(&studio, &version_name(seat, pending.id))?;
        self.render(app, pending, request, category, call).await
    }

    /// Starts the picture of `pending` and a follower that records its end.
    async fn render(
        self: &Arc<Self>,
        app: &Arc<AppState>,
        pending: LookVersion,
        request: ImageRequest,
        category: CreatorCategory,
        call: VersionCall,
    ) -> Result<LookVersion, LookError> {
        let VersionCall {
            seat,
            locking,
            wait,
            ..
        } = call;
        let started_at = tokio::time::Instant::now();
        let started = match self.generator.start(app, request).await {
            Ok(started) => started,
            Err(error) => {
                let failed = VersionState::Failed {
                    cause: failure_of(&error),
                };
                self.settle(app, seat, &pending, Err(failed), 0, category)
                    .await?;
                if matches!(
                    &error,
                    GenerateError::Backend {
                        backend: crate::imagegen::BackendError::InsufficientPool { .. },
                        ..
                    }
                ) {
                    return Err(LookError::InsufficientPool);
                }
                if is_image_refusal(&error) {
                    return Err(LookError::ImageRefused);
                }
                return Err(LookError::Generate { cause: error });
            }
        };
        let (answer, answered) = oneshot::channel();
        let studio = Arc::clone(self);
        let owner = Arc::clone(app);
        let version = pending.clone();
        let follower = tokio::spawn(async move {
            let outcome = started.finished.await;
            let refused = matches!(
                &outcome,
                Ok(Err(error))
                    | Ok(Ok(JobView {
                        state: JobState::Failed { error, .. },
                        ..
                    })) if is_image_refusal(error)
            );
            let end = picture_of(outcome);
            let took_ms = df_types::saturating_millis(started_at.elapsed());
            let end = end.map_err(|cause| VersionState::Failed { cause });
            let settled = studio
                .settle(&owner, seat, &version, end, took_ms, category)
                .await;
            let reply = if refused && !locking {
                Err(LookError::ImageRefused)
            } else {
                settled
            };
            // A caller that stopped waiting only stopped waiting; the record holds the end.
            let _ = answer.send(reply);
        });
        self.keep(follower);
        if !wait {
            return Ok(pending);
        }
        answered.await.map_err(|_| LookError::Stopped)?
    }

    /// Records how `version` ended: ready, or stale when a newer refine began meanwhile, or
    /// failed. Writes its `LOOK` line.
    async fn settle(
        &self,
        app: &AppState,
        seat: u64,
        version: &LookVersion,
        end: Result<String, VersionState>,
        took_ms: u64,
        category: CreatorCategory,
    ) -> Result<LookVersion, LookError> {
        let id = version.id;
        let settled = self
            .with_record(app, seat, |record| arrive(record, id, end, took_ms))
            .await?;
        let line = match settled.state {
            VersionState::Ready => format!(
                concat!(
                    "LOOK refine seat={} version={} parent={} changes={} category={} ",
                    "ms={}"
                ),
                seat,
                id,
                parent_key(version.parent),
                version.changes.len(),
                category.key(),
                took_ms
            ),
            VersionState::Stale => format!("LOOK stale seat={seat} version={id} ms={took_ms}"),
            VersionState::Failed { cause } => format!(
                "LOOK failed seat={seat} version={id} stage=refine cause={} ms={took_ms}",
                cause.key()
            ),
            VersionState::Pending | VersionState::Discarded => return Ok(settled),
        };
        app.record_line_and_echo(line);
        Ok(settled)
    }

    /// Makes `version` the kept one: the player kept a new version, or went back to an earlier one.
    pub(crate) async fn keep_version(
        &self,
        app: &AppState,
        seat: u64,
        version: u64,
    ) -> Result<LookStudioView, LookError> {
        let (previous, view) = self
            .with_record(app, seat, |record| {
                check_not_locked(record)?;
                let previous = keep_in(record, version)?;
                Ok((previous, record.view.clone()))
            })
            .await?;
        app.record_line(format!(
            "LOOK kept seat={seat} version={version} previous={}",
            parent_key(previous)
        ));
        Ok(self.supplied(app, seat, view).await)
    }

    /// The player kept the old version over `version`.
    pub(crate) async fn discard_version(
        &self,
        app: &AppState,
        seat: u64,
        version: u64,
    ) -> Result<LookStudioView, LookError> {
        let view = self
            .with_record(app, seat, |record| {
                let found = version_mut(record, version)?;
                match found.state {
                    VersionState::Ready | VersionState::Discarded => {
                        found.state = VersionState::Discarded;
                    }
                    state => return Err(LookError::NotKeepable { version, state }),
                }
                Ok(record.view.clone())
            })
            .await?;
        app.record_line(format!("LOOK discarded seat={seat} version={version}"));
        Ok(self.supplied(app, seat, view).await)
    }

    /// Start again: the next refine renders anew from the base pose. After a lock-in it also
    /// clears the versions, for a new hero; their pictures stay in the media library.
    pub(crate) async fn start_again(
        &self,
        app: &AppState,
        seat: u64,
    ) -> Result<LookStudioView, LookError> {
        let (cleared, view) = self
            .with_record(app, seat, |record| {
                let cleared = match record.view.lock.as_ref().map(|lock| &lock.state) {
                    Some(LockState::Locked { .. }) => {
                        record.view = LookStudioView::default();
                        true
                    }
                    Some(LockState::Portrait | LockState::Sheet { .. }) => {
                        return Err(LookError::LockBusy);
                    }
                    None => {
                        record.view.kept = None;
                        false
                    }
                };
                Ok((cleared, record.view.clone()))
            })
            .await?;
        if cleared {
            self.cancel_seat_pack(app, seat, None).await;
        }
        app.record_line(format!(
            "LOOK again seat={seat} cleared={}",
            if cleared { "yes" } else { "no" }
        ));
        Ok(self.supplied(app, seat, view).await)
    }

    /// A random look for the hero at `seat`: every control and one or two common details, from a
    /// logged seed. Nothing is spent; the phone shows it as the draft to adjust.
    pub(crate) async fn roll(&self, app: &AppState, seat: u64) -> Result<LookDraft, LookError> {
        let hero = Self::seat_hero(app, seat).await?;
        let studio = Self::studio(app).await?;
        let seed = SystemEntropy::new().next_u64();
        let rolled = studio.roll(
            &hero.public.species,
            &LookDraft::default(),
            true,
            &mut SeededEntropy::new(seed),
        )?;
        let draft = studio.settle(&hero.public.species, &rolled)?;
        app.record_line(format!(
            "LOOK rolled seat={seat} controls={} details={} seed={seed}",
            draft.values.len(),
            draft.details.len()
        ));
        Ok(draft)
    }
}
