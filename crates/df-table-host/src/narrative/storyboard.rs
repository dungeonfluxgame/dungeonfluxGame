//! Living storyboard display mode and bounded per-room beat inset strip management for `/tv`.

use df_playground::limits::MAXIMUM_STORYBOARD_INSETS;
use df_playground::scene::{SceneChange, StoryboardBoard, StoryboardInset, VisualDisplayMode};

use super::NarrativeDirector;
use crate::state::AppState;

/// Builds the wire [`StoryboardBoard`] pushed to the shared TV: in [`VisualDisplayMode::FullFrame`]
/// the inset list is omitted so the TV renders zero storyboard chrome or inset images.
fn storyboard_board_for(mode: VisualDisplayMode, insets: &[StoryboardInset]) -> StoryboardBoard {
    StoryboardBoard {
        mode,
        insets: if mode.is_collage() {
            insets.to_vec()
        } else {
            Vec::new()
        },
    }
}

/// Pushes the session's current [`StoryboardBoard`] to the shared TV screen immediately.
pub(crate) async fn sync_storyboard_to_tv(app: &AppState) -> StoryboardBoard {
    let board = app.narrative().storyboard_board();
    let _ = crate::playground::apply_scene_changes(
        app,
        vec![SceneChange::Storyboard {
            board: board.clone(),
        }],
    )
    .await;
    board
}

impl NarrativeDirector {
    /// Returns the active TV visual display mode (default [`VisualDisplayMode::FullFrame`]).
    pub fn visual_mode(&self) -> VisualDisplayMode {
        self.lock().visual_mode
    }

    /// Updates the TV visual display mode and returns the resulting [`StoryboardBoard`] to push
    /// to the shared screen. Keeps the current room's recent insets in memory so toggling back
    /// from `FullFrame` to a collage mode in the same room immediately restores them, while
    /// sending an empty inset list whenever `FullFrame` is active.
    pub fn set_visual_mode(&self, mode: VisualDisplayMode) -> StoryboardBoard {
        let mut guard = self.lock();
        guard.visual_mode = mode;
        storyboard_board_for(guard.visual_mode, &guard.storyboard_insets)
    }

    /// Returns the current room's raw persisted beat insets (independent of active mode).
    pub fn storyboard_insets_snapshot(&self) -> Vec<StoryboardInset> {
        self.lock().storyboard_insets.clone()
    }

    /// Returns the authoritative TV [`StoryboardBoard`] for the current mode and room insets.
    pub fn storyboard_board(&self) -> StoryboardBoard {
        let guard = self.lock();
        storyboard_board_for(guard.visual_mode, &guard.storyboard_insets)
    }

    /// Allocates the next monotonic beat inset id for this session.
    pub(crate) fn next_storyboard_inset_id(&self) -> u64 {
        let mut guard = self.lock();
        guard.next_inset_id = guard.next_inset_id.saturating_add(1);
        guard.next_inset_id
    }

    /// Appends a completed beat inset to the current room's bounded FIFO strip (max
    /// `MAXIMUM_STORYBOARD_INSETS`, deduplicating by media filename) and returns the updated TV
    /// [`StoryboardBoard`].
    pub(crate) fn push_storyboard_inset(&self, inset: StoryboardInset) -> StoryboardBoard {
        let mut guard = self.lock();
        guard
            .storyboard_insets
            .retain(|existing| existing.media != inset.media);
        if inset.id > guard.next_inset_id {
            guard.next_inset_id = inset.id;
        }
        guard.storyboard_insets.push(inset);
        while guard.storyboard_insets.len() > MAXIMUM_STORYBOARD_INSETS {
            guard.storyboard_insets.remove(0);
        }
        storyboard_board_for(guard.visual_mode, &guard.storyboard_insets)
    }

    /// Clears the current room's beat insets (called on location change or new adventure start)
    /// and returns the updated TV [`StoryboardBoard`].
    pub(crate) fn clear_storyboard_insets(&self) -> StoryboardBoard {
        let mut guard = self.lock();
        guard.storyboard_insets.clear();
        storyboard_board_for(guard.visual_mode, &guard.storyboard_insets)
    }

    /// Restores persisted `visual_mode` and surviving room beat insets from `live-state.json`.
    pub(crate) fn restore_storyboard(
        &self,
        mode: VisualDisplayMode,
        mut insets: Vec<StoryboardInset>,
    ) -> StoryboardBoard {
        if insets.len() > MAXIMUM_STORYBOARD_INSETS {
            let drain = insets.len() - MAXIMUM_STORYBOARD_INSETS;
            insets.drain(0..drain);
        }
        let max_id = insets.iter().map(|inset| inset.id).max().unwrap_or(0);
        let mut guard = self.lock();
        guard.visual_mode = mode;
        guard.storyboard_insets = insets;
        if max_id > guard.next_inset_id {
            guard.next_inset_id = max_id;
        }
        storyboard_board_for(guard.visual_mode, &guard.storyboard_insets)
    }
}
