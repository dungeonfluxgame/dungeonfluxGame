//! Base pose and three-view sheet template candidate generation and selection.

use std::sync::Arc;

use super::planning::{candidate_name, invalid_request};
use super::{LookStudio, assets};
use crate::blocking::run_blocking;
use crate::imagegen::{ImageRequest, Purpose};
use crate::look::request::{
    FramePoses, LookError, PoseCandidates, PoseCandidatesAsk, PoseChoose, PoseView, PosesView,
};
use crate::look::store::{read_picture, read_poses, write_poses};
use crate::media_library::{media_directory, store_bytes};
use crate::state::AppState;

impl LookStudio {
    /// Asks the image service for `count` candidates of a frame's base pose or sheet; the owner
    /// picks one (`choose_pose`).
    pub(crate) async fn pose_candidates(
        &self,
        app: &Arc<AppState>,
        ask: PoseCandidatesAsk,
    ) -> Result<PoseCandidates, LookError> {
        if ask.count == 0 {
            return Err(LookError::InvalidCount);
        }
        let studio = Self::studio(app).await?;
        let (prompt, aspect, references) = match ask.view {
            PoseView::Base => (
                studio.pose_prompt(ask.frame),
                studio.prompts.pose_aspect,
                Vec::new(),
            ),
            PoseView::Sheet => {
                let base = Self::poses_now(app)
                    .await?
                    .frames
                    .get(&ask.frame)
                    .and_then(|poses| poses.base.clone())
                    .ok_or(LookError::PoseNotChosen { frame: ask.frame })?;
                (
                    studio.prompts.sheet.clone(),
                    studio.prompts.sheet_aspect,
                    vec![base],
                )
            }
        };
        let first = self
            .change_poses(app, move |poses| {
                let frame = poses.frames.entry(ask.frame).or_default();
                let next = match ask.view {
                    PoseView::Base => &mut frame.next_base,
                    PoseView::Sheet => &mut frame.next_sheet,
                };
                let first = (*next).max(1);
                *next = first + u64::from(ask.count);
                Ok(first)
            })
            .await?;
        let mut candidates = PoseCandidates {
            names: Vec::new(),
            jobs: Vec::new(),
        };
        for number in first..first + u64::from(ask.count) {
            let name = candidate_name(ask.frame, ask.view, number);
            let request = ImageRequest::new(&prompt, &name, Some(Purpose::Figure), Some(aspect))
                .and_then(|request| request.following(&references))
                .map_err(invalid_request)?;
            let started = self
                .generator
                .start(app, request)
                .await
                .map_err(|cause| LookError::Generate { cause })?;
            candidates.jobs.push(started.view.job);
            candidates.names.push(name);
        }
        app.record_line(format!(
            "LOOK pose_candidates frame={} view={} n={} first={first}",
            ask.frame.key(),
            ask.view.key(),
            candidates.jobs.len()
        ));
        Ok(candidates)
    }

    /// Makes `picture` the frame's base pose (`pose-<frame>.<ext>`) or sheet
    /// (`pose-<frame>-sheet.<ext>`), copied in the media library, and records the choice.
    pub(crate) async fn choose_pose(
        &self,
        app: &AppState,
        ask: PoseChoose,
    ) -> Result<PosesView, LookError> {
        let invalid = || LookError::InvalidPicture {
            picture: ask.picture.clone(),
        };
        crate::locate::check_picture_name(&ask.picture).map_err(|_| invalid())?;
        let (_, extension) = ask.picture.rsplit_once('.').ok_or_else(invalid)?;
        let chosen = match ask.view {
            PoseView::Base => format!("pose-{}.{extension}", ask.frame.key()),
            PoseView::Sheet => format!("pose-{}-sheet.{extension}", ask.frame.key()),
        };
        if chosen != ask.picture {
            let media = media_directory(app.playground().files());
            let reading = media.clone();
            let from = ask.picture.clone();
            let bytes =
                run_blocking(move || read_picture(&reading, &from), LookError::Stopped).await?;
            store_bytes(media, &chosen, &bytes)
                .await
                .map_err(|error| LookError::StoreFailed {
                    detail: error.to_string(),
                })?;
        }
        let (picture, recorded) = (ask.picture.clone(), chosen.clone());
        let (frame_key, view) = (ask.frame, ask.view);
        let poses = self
            .change_poses(app, move |poses| {
                let frame: &mut FramePoses = poses.frames.entry(frame_key).or_default();
                match view {
                    PoseView::Base => {
                        frame.base = Some(recorded);
                        frame.base_from = Some(picture);
                    }
                    PoseView::Sheet => {
                        frame.sheet = Some(recorded);
                        frame.sheet_from = Some(picture);
                    }
                }
                Ok(poses.clone())
            })
            .await?;
        app.record_line(format!(
            "LOOK pose_chosen frame={} view={} picture={chosen} from={}",
            ask.frame.key(),
            ask.view.key(),
            ask.picture
        ));
        Ok(poses)
    }

    /// The frames' chosen poses.
    pub(crate) async fn poses(&self, app: &AppState) -> Result<PosesView, LookError> {
        Self::poses_now(app).await
    }

    /// Runs `change` on the poses file under its lock and writes it.
    async fn change_poses<T: Send + 'static>(
        &self,
        app: &AppState,
        change: impl FnOnce(&mut PosesView) -> Result<T, LookError> + Send + 'static,
    ) -> Result<T, LookError> {
        let _held = self.poses.lock().await;
        let assets = assets(app);
        run_blocking(
            move || {
                let mut poses = read_poses(&assets)?;
                let answer = change(&mut poses)?;
                write_poses(&assets, &poses)?;
                Ok(answer)
            },
            LookError::Stopped,
        )
        .await
    }
}
