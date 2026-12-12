//! The clue board on the shared screen: every clue found so far, as small notes the table can read
//! at a glance.
//!
//! A note names a thing the party found, says what was found of it (what a close look shows, or,
//! once it is worked out, what it was worked out to mean) and may carry a picture of it from the
//! media library. The host sets the whole board; the page renders it and decides nothing about
//! what a clue means. This module holds the data, its range checks and how the board is laid out
//! (which note is the newest, which are compressed); `view::clues` draws it.

use serde::{Deserialize, Serialize};

use crate::bubble_place::Rect;
use crate::checks;
use crate::limits::{
    CLUE_NOTES_BEFORE_COMPACT, MAXIMUM_CAPTION_CHARACTERS, MAXIMUM_CLUE_NOTES,
    MAXIMUM_CLUE_PICTURES,
};
use crate::scene::SceneError;

/// One clue on the board.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClueNote {
    /// Names the clue across changes of the board, so the page can tell a new note from one it
    /// has shown already.
    pub id: String,
    /// A few words naming the thing.
    pub name: String,
    /// What was found of it: what a close look shows, or, once worked out, what it means.
    pub detail: String,
    /// Whether the party has worked the clue out.
    #[serde(default)]
    pub worked_out: bool,
    /// A picture of the thing from the media library, usually its close-up.
    #[serde(default)]
    pub picture: Option<String>,
    /// Additional visual evidence pictures attached to this clue from the media library
    /// (`ALPHA-125` / `ALPHA-135`). Kept alongside [`Self::picture`] for compatibility.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pictures: Vec<String>,
}

impl ClueNote {
    /// Returns every non-empty evidence picture attached to this clue (`picture` first, followed by
    /// `pictures`), deduplicated in order.
    pub fn all_pictures(&self) -> Vec<&str> {
        let mut all: Vec<&str> = Vec::new();
        if let Some(primary) = self
            .picture
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
        {
            all.push(primary);
        }
        for extra in &self.pictures {
            let trimmed = extra.trim();
            if !trimmed.is_empty() && !all.contains(&trimmed) {
                all.push(trimmed);
            }
        }
        all
    }

    /// The primary cover picture to display on cards and tiles, if any.
    pub fn primary_picture(&self) -> Option<&str> {
        self.all_pictures().into_iter().next()
    }
}

/// The clues found so far, oldest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClueBoard {
    pub notes: Vec<ClueNote>,
}

/// How much of a note is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteLook {
    /// The newest clue: picture, name, status and what was found.
    Newest,
    /// An older clue: picture, name and status.
    Regular,
    /// An older clue on a crowded board: a smaller picture, name and status.
    Compact,
}

/// A note and how it is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlacedNote<'a> {
    pub note: &'a ClueNote,
    pub look: NoteLook,
}

impl ClueBoard {
    /// The board's notes top to bottom: the newest first, then the older ones, compressed once the
    /// board holds more than `CLUE_NOTES_BEFORE_COMPACT`.
    pub fn placed(&self) -> Vec<PlacedNote<'_>> {
        let crowded = self.notes.len() > CLUE_NOTES_BEFORE_COMPACT;
        self.notes
            .iter()
            .enumerate()
            .rev()
            .map(|(index, note)| {
                let look = if index + 1 == self.notes.len() {
                    NoteLook::Newest
                } else if crowded {
                    NoteLook::Compact
                } else {
                    NoteLook::Regular
                };
                PlacedNote { note, look }
            })
            .collect()
    }

    /// The note of the clue `id`, when it is on the board.
    pub fn note(&self, id: &str) -> Option<&ClueNote> {
        self.notes.iter().find(|note| note.id == id)
    }

    /// The board's timeline id: it changes when a note comes, goes, is worked out or is worded
    /// differently, and never carries the words.
    pub fn board_identity(&self) -> String {
        let mut hash = 0x811c_9dc5_u32;
        for note in &self.notes {
            let picture = note.picture.as_deref().unwrap_or("");
            let parts = [
                note.id.as_bytes(),
                note.name.as_bytes(),
                note.detail.as_bytes(),
                picture.as_bytes(),
                &[u8::from(note.worked_out)],
            ];
            for part in parts {
                for byte in part.iter().chain(&[0xff]) {
                    hash = (hash ^ u32::from(*byte)).wrapping_mul(0x0100_0193);
                }
            }
            for extra in &note.pictures {
                for byte in extra.as_bytes().iter().chain(&[0xfe]) {
                    hash = (hash ^ u32::from(*byte)).wrapping_mul(0x0100_0193);
                }
            }
        }
        format!("clues-{}-{hash:08x}", self.notes.len())
    }

    /// Checks the board the way a live change and a scene file are checked.
    pub fn check(&self) -> Result<(), SceneError> {
        if self.notes.is_empty() {
            return Err(SceneError::Empty("the clue board"));
        }
        if self.notes.len() > MAXIMUM_CLUE_NOTES {
            return Err(SceneError::TooMany {
                what: "the clue board",
                limit: MAXIMUM_CLUE_NOTES,
            });
        }
        for (index, note) in self.notes.iter().enumerate() {
            checks::labelled("a clue's id", &note.id)?;
            checks::labelled("a clue's name", &note.name)?;
            if note.detail.chars().count() > MAXIMUM_CAPTION_CHARACTERS {
                return Err(SceneError::TooLong {
                    what: "a clue's detail",
                    limit: MAXIMUM_CAPTION_CHARACTERS,
                });
            }
            if let Some(picture) = &note.picture {
                checks::labelled("a media name", picture)?;
            }
            if note.pictures.len() > MAXIMUM_CLUE_PICTURES {
                return Err(SceneError::TooMany {
                    what: "a clue's pictures",
                    limit: MAXIMUM_CLUE_PICTURES,
                });
            }
            for picture in &note.pictures {
                checks::labelled("a media name", picture)?;
            }
            if self.notes[..index].iter().any(|other| other.id == note.id) {
                return Err(SceneError::DuplicateClue(note.id.clone()));
            }
        }
        Ok(())
    }
}

/// Whether the board is open (large, for a while after it changes) or shut (a slim strip).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Open,
    Shut,
}

impl Phase {
    /// The end of the timeline id of the record that follows the board in this phase.
    pub fn suffix(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Shut => "shut",
        }
    }
}

/// What a look at the board found compared with the one before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Observed {
    /// There was no board and there is none.
    Absent,
    /// The board went away.
    Cleared,
    /// The same board is drawn again: its phase and its clock carry on.
    Continuing,
    /// A new board or a changed one: it opens, and its clock starts.
    Changed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Shown {
    key: String,
    since_ms: u64,
    phase: Phase,
}

/// What the page remembers of the board between draws, so a redraw that did not change it does not
/// open it again or restart its clock.
#[derive(Debug, Default)]
pub struct BoardState {
    shown: Option<Shown>,
}

impl BoardState {
    /// Notes the board now drawn (`key` is `ClueBoard::board_identity`, or `None` for no board).
    pub fn observe(&mut self, key: Option<String>, now_ms: u64) -> Observed {
        match (key, &self.shown) {
            (None, None) => Observed::Absent,
            (None, Some(_)) => {
                self.shown = None;
                Observed::Cleared
            }
            (Some(key), Some(shown)) if shown.key == key => Observed::Continuing,
            (Some(key), _) => {
                self.shown = Some(Shown {
                    key,
                    since_ms: now_ms,
                    phase: Phase::Open,
                });
                Observed::Changed
            }
        }
    }

    pub fn phase(&self) -> Option<Phase> {
        self.shown.as_ref().map(|shown| shown.phase)
    }

    /// The key of the board shown.
    pub fn key(&self) -> Option<&str> {
        self.shown.as_ref().map(|shown| shown.key.as_str())
    }

    /// How long the board has been open at `now_ms`, or 0 when it is shut or absent.
    pub fn open_for_ms(&self, now_ms: u64) -> u64 {
        match &self.shown {
            Some(shown) if shown.phase == Phase::Open => now_ms.saturating_sub(shown.since_ms),
            _ => 0,
        }
    }

    /// Shuts an open board. Returns whether it was open.
    pub fn shut(&mut self) -> bool {
        match &mut self.shown {
            Some(shown) if shown.phase == Phase::Open => {
                shown.phase = Phase::Shut;
                true
            }
            _ => false,
        }
    }
}

/// Minimum fraction of the clue board's area an obstacle must cover before hiding it.
pub const CLUE_BOARD_HIDE_BOARD_SHARE: f32 = 0.15;
/// Hysteresis floor for the clue board's covered area fraction before unhiding it.
pub const CLUE_BOARD_UNHIDE_BOARD_SHARE: f32 = 0.05;
/// Minimum fraction of a character's face area an open clue board must cover before hiding.
pub const CLUE_BOARD_HIDE_FACE_SHARE: f32 = 0.20;
/// Hysteresis floor for a character's face area fraction before unhiding an open clue board.
pub const CLUE_BOARD_UNHIDE_FACE_SHARE: f32 = 0.08;
/// Minimum fraction of a character's face area the folded corner strip must cover before hiding.
pub const CLUE_FOLDED_HIDE_FACE_SHARE: f32 = 0.25;
/// Hysteresis floor for a character's face area fraction before unhiding the folded corner strip.
pub const CLUE_FOLDED_UNHIDE_FACE_SHARE: f32 = 0.10;

/// Whether the board, at `board` on the stage, covers any of `faces` (the people of the plate) or
/// `boxes` (the narration, the caption bar, the speech bubbles): then it fades out instead
/// of hiding them.
pub fn board_covers(board: &Rect, faces: &[Rect], boxes: &[Rect]) -> bool {
    faces
        .iter()
        .chain(boxes)
        .any(|other| board.overlap_area(other) > 0.0)
}

/// Whether the clue board at `board` should stay hidden given `faces` and UI `boxes` (captions,
/// plus bubbles when `folded`), applying overlap thresholds and hysteresis from `currently_hidden`
/// so camera micro-shifts at the boundary never cause flickering.
pub fn clue_board_should_hide(
    board: &Rect,
    faces: &[Rect],
    boxes: &[Rect],
    folded: bool,
    currently_hidden: bool,
) -> bool {
    let board_area = board.width.max(0.0) * board.height.max(0.0);
    if board_area <= 0.0 {
        return false;
    }
    let board_threshold = if currently_hidden {
        CLUE_BOARD_UNHIDE_BOARD_SHARE
    } else {
        CLUE_BOARD_HIDE_BOARD_SHARE
    };
    let box_overlap = boxes.iter().any(|other| {
        let overlap = board.overlap_area(other);
        overlap > 0.0 && overlap / board_area >= board_threshold
    });
    if box_overlap {
        return true;
    }
    let face_threshold = match (folded, currently_hidden) {
        (true, true) => CLUE_FOLDED_UNHIDE_FACE_SHARE,
        (true, false) => CLUE_FOLDED_HIDE_FACE_SHARE,
        (false, true) => CLUE_BOARD_UNHIDE_FACE_SHARE,
        (false, false) => CLUE_BOARD_HIDE_FACE_SHARE,
    };
    faces.iter().any(|face| {
        let overlap = board.overlap_area(face);
        if overlap <= 0.0 {
            return false;
        }
        let face_area = face.width.max(0.0) * face.height.max(0.0);
        let covers_face = face_area > 0.0 && overlap / face_area >= face_threshold;
        let covers_board = !folded && overlap / board_area >= board_threshold;
        covers_face || covers_board
    })
}

/// Replaces `clue-open` with `clue-shut` on a clue board's class list while preserving modifiers
/// such as `clue-hidden` and `clue-redrawn`.
pub fn shut_board_classes(current: &str) -> String {
    let mut classes: Vec<&str> = current
        .split_whitespace()
        .filter(|name| *name != "clue-open" && *name != "clue-shut")
        .collect();
    classes.push("clue-shut");
    classes.join(" ")
}

/// Marks a redrawn clue board with `clue-redrawn` so glass entrance animations do not replay, and
/// preserves `clue-hidden` from `previous_classes` so a hidden board never flashes visible before
/// layout settles.
pub fn redrawn_board_classes(next_classes: &str, previous_classes: &str) -> String {
    let mut classes: Vec<&str> = next_classes.split_whitespace().collect();
    if !classes.contains(&"clue-redrawn") {
        classes.push("clue-redrawn");
    }
    if previous_classes
        .split_whitespace()
        .any(|name| name == "clue-hidden")
        && !classes.contains(&"clue-hidden")
    {
        classes.push("clue-hidden");
    }
    classes.join(" ")
}
