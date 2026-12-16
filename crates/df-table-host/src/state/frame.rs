//! Shared and player frame assembly, canvas JSON caching, party hero sheets, and asset revisions.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, PoisonError};

use axum::body::Bytes;

use df_playground::controls::ControlsReply;
use df_playground::frame::{FrameCanvas, player_controls};
use df_playground::overlay::Edit;

use super::app::AppState;
use crate::creation::HeroSheetSummary;
use crate::playground::FileError;
use crate::view::{ViewError, frame_canvas};

/// A frame as the pieces of its JSON: the canvas half is built once for a change count and shared
/// by every reader of it; the head (the count) and the tail (what the playground shows, with each
/// move's age as of now) are made for each reader, because a move's age grows while the canvas
/// does not change.
#[derive(Debug, Clone)]
pub(crate) struct BuiltFrame {
    pub(crate) canvas: Arc<[u8]>,
    count: u64,
    head: Vec<u8>,
    tail: Vec<u8>,
}

impl BuiltFrame {
    /// The change count the frame was built at (its `frame` value).
    pub(crate) fn count(&self) -> u64 {
        self.count
    }

    /// The JSON of the whole frame as the pieces in order, without copying the canvas.
    pub(crate) fn chunks(&self) -> [Bytes; 3] {
        [
            Bytes::copy_from_slice(&self.head),
            Bytes::from_owner(Arc::clone(&self.canvas)),
            Bytes::copy_from_slice(&self.tail),
        ]
    }

    /// The JSON of the whole frame in one piece, for a test.
    #[cfg(all(test, feature = "dev-surfaces"))]
    pub(crate) fn to_vec(&self) -> Vec<u8> {
        [self.head.as_slice(), &self.canvas, self.tail.as_slice()].concat()
    }
}

/// The sheets of the party strip's heroes, read at one change count.
#[derive(Debug)]
pub(super) struct PartySheets {
    count: u64,
    sheets: BTreeMap<String, PartyHero>,
}

/// The characters the party's cards name.
fn party_characters(party: &[df_playground::fixture::PartyMember]) -> BTreeSet<String> {
    party
        .iter()
        .filter_map(|member| member.character.clone())
        .collect()
}

/// What a party card's hero has: its sheet's numbers and its pack's headshot, each once made.
#[derive(Debug, Clone, PartialEq)]
struct PartyHero {
    sheet: Option<HeroSheetSummary>,
    headshot: Option<String>,
}

/// Who a frame is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FrameAudience {
    /// The shared screen and the developer's pages: all of it.
    Shared,
    /// A phone on the player listener: what a phone draws, nothing of another seat's.
    Player,
}

/// The canvas half of the frame for one change count.
#[derive(Debug, Clone)]
pub(super) struct CachedCanvas {
    count: u64,
    json: Arc<[u8]>,
}

/// Why a frame could not be built.
#[derive(Debug)]
pub(crate) enum FrameError {
    View(ViewError),
    Json(serde_json::Error),
    /// The thread that builds the canvas half did not finish.
    Task(tokio::task::JoinError),
    /// The playground's files could not be read for their revision.
    Files(FileError),
}

impl std::fmt::Display for FrameError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::View(error) => write!(formatter, "{error}"),
            Self::Json(error) => write!(formatter, "the frame could not be written: {error}"),
            Self::Task(error) => write!(formatter, "the frame could not be built: {error}"),
            Self::Files(error) => write!(formatter, "the playground's files: {error}"),
        }
    }
}

impl std::error::Error for FrameError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::View(_) => None,
            Self::Json(error) => Some(error),
            Self::Task(error) => Some(error),
            Self::Files(error) => Some(error),
        }
    }
}

impl AppState {
    fn cached_canvas(&self, count: u64) -> Option<Arc<[u8]>> {
        self.frame
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .filter(|cached| cached.count == count)
            .map(|cached| Arc::clone(&cached.json))
    }

    /// The canvas half of the frame as JSON: every element is copied once under the canvas lock,
    /// and written after the lock is released. Blocking work: call it off the runtime threads.
    fn build_canvas_json(&self) -> Result<Arc<[u8]>, FrameError> {
        let canvas = frame_canvas(&self.canvas()).map_err(FrameError::View)?;
        let json = serde_json::to_vec(&canvas).map_err(FrameError::Json)?;
        Ok(json.into())
    }

    /// The shared screen's frame for the current change count (`frame_for`), for a test.
    #[cfg(all(test, feature = "dev-surfaces"))]
    pub(crate) async fn frame(self: &Arc<Self>) -> Result<BuiltFrame, FrameError> {
        self.frame_for(FrameAudience::Shared).await
    }

    /// The frame for the current change count, as `audience` is sent it. The shared screen's
    /// canvas half is built once per count, on the blocking pool, and every reader of that count
    /// shares the same bytes; the playground half is made for each reader, so a move's
    /// `elapsed_ms` is its age now and a late reader continues from where the move is. A phone's
    /// frame leaves out what a phone does not draw (`df_playground::frame::Frame::for_player`).
    pub(crate) async fn frame_for(
        self: &Arc<Self>,
        audience: FrameAudience,
    ) -> Result<BuiltFrame, FrameError> {
        if audience == FrameAudience::Player {
            return self.player_frame().await;
        }
        let mut count = self.change_count();
        let canvas = match self.cached_canvas(count) {
            Some(canvas) => canvas,
            None => {
                let _building = self.building.lock().await;
                // Another reader may have built it while this one waited.
                count = self.change_count();
                match self.cached_canvas(count) {
                    Some(canvas) => canvas,
                    None => {
                        let builder = Arc::clone(self);
                        let json = tokio::task::spawn_blocking(move || builder.build_canvas_json())
                            .await
                            .map_err(FrameError::Task)??;
                        *self.frame.lock().unwrap_or_else(PoisonError::into_inner) =
                            Some(CachedCanvas {
                                count,
                                json: Arc::clone(&json),
                            });
                        json
                    }
                }
            }
        };
        let controls = self.party_with_sheets(self.playground.snapshot()).await;
        self.assemble_frame(count, canvas, &controls).await
    }

    /// A phone's frame: the canvas's revision without its elements, and the controls a phone
    /// draws (`df_playground::frame::player_controls`). Small, so it is made for each reader.
    async fn player_frame(&self) -> Result<BuiltFrame, FrameError> {
        let count = self.change_count();
        let canvas = FrameCanvas {
            revision: self.canvas().revision(),
            elements: Vec::new(),
        };
        let canvas = serde_json::to_vec(&canvas).map_err(FrameError::Json)?;
        let mut controls =
            player_controls(self.party_with_sheets(self.playground.snapshot()).await);
        // Defense-in-depth: never expose room join code or join link on player frames.
        controls.scene.lobby = Edit::Keep;
        self.assemble_frame(count, canvas.into(), &controls).await
    }

    /// The frame's JSON pieces around its canvas half: its count, its controls and the revision of
    /// the playground's files.
    async fn assemble_frame(
        &self,
        count: u64,
        canvas: Arc<[u8]>,
        controls: &ControlsReply,
    ) -> Result<BuiltFrame, FrameError> {
        let controls = serde_json::to_vec(controls).map_err(FrameError::Json)?;
        let files = serde_json::to_vec(&self.files_revision().await?).map_err(FrameError::Json)?;
        let head = format!("{{\"frame\":{count},\"canvas\":").into_bytes();
        let tail = [
            b",\"controls\":".as_slice(),
            controls.as_slice(),
            b",\"asset_revision\":",
            files.as_slice(),
            b"}",
        ]
        .concat();
        Ok(BuiltFrame {
            canvas,
            count,
            head,
            tail,
        })
    }

    /// The controls with the party strip's heroes' numbers from their sheets: a card that names
    /// its character (`PartyMember::character`) shows the hit points and Armor Class of that
    /// hero's sheet, and none until the hero has one (never a sample), and the headshot of the
    /// hero's pack as its picture once it is made. A card that names no character keeps what it
    /// was given.
    pub(crate) async fn party_with_sheets(&self, mut reply: ControlsReply) -> ControlsReply {
        let Edit::Set(party) = &mut reply.scene.party else {
            return reply;
        };
        let characters = party_characters(party);
        if characters.is_empty() {
            return reply;
        }
        let sheets = self.party_sheets(characters).await;
        for member in party.iter_mut() {
            let Some(character) = &member.character else {
                continue;
            };
            let Some(hero) = sheets.get(character) else {
                continue;
            };
            let sheet = hero.sheet;
            member.hit_points = sheet.map(|sheet| sheet.current_hp);
            member.maximum_hit_points = sheet.map(|sheet| sheet.max_hp);
            member.armor_class = sheet.map(|sheet| sheet.armor_class);
            if hero.headshot.is_some() {
                member.portrait.clone_from(&hero.headshot);
            }
        }
        reply
    }

    /// The sheets of `characters`, read from the creation record when a non-motion content change
    /// moved since they were last read (a sheet is made or changed through a content change). A
    /// record that cannot be read gives no sheet and writes `PARTY sheet_unreadable character=
    /// error=`.
    async fn party_sheets(&self, characters: BTreeSet<String>) -> BTreeMap<String, PartyHero> {
        let count = self.last_content_change();
        let mut kept = self.party_sheets.lock().await;
        if let Some(sheets) = kept.as_ref().filter(|sheets| {
            sheets.count == count
                && characters
                    .iter()
                    .all(|character| sheets.sheets.contains_key(character))
        }) {
            return sheets.sheets.clone();
        }
        let sheets = self.read_party_heroes(characters).await;
        *kept = Some(PartySheets {
            count,
            sheets: sheets.clone(),
        });
        sheets
    }

    /// The party strip's heroes now: what the cards name, read again. A hero's headshot is made
    /// in the background and a sheet can change with no change of the table, so the files watch
    /// asks this: a difference is kept and announced as a change, and the cards follow within its
    /// interval. Whether it changed.
    pub(crate) async fn refresh_party_heroes(&self) -> bool {
        let reply = self.playground.snapshot();
        let Edit::Set(party) = &reply.scene.party else {
            return false;
        };
        let characters = party_characters(party);
        if characters.is_empty() {
            return false;
        }
        let fresh = self.read_party_heroes(characters).await;
        let unchanged = self
            .party_sheets
            .lock()
            .await
            .as_ref()
            .is_some_and(|kept| kept.sheets == fresh);
        if unchanged {
            return false;
        }
        self.announce_change();
        *self.party_sheets.lock().await = Some(PartySheets {
            count: self.last_content_change(),
            sheets: fresh,
        });
        true
    }

    /// Reads the sheet and the headshot of each of `characters` in one batched creation load and
    /// one seat-book lock.
    async fn read_party_heroes(&self, characters: BTreeSet<String>) -> BTreeMap<String, PartyHero> {
        let chars: Vec<String> = characters.into_iter().collect();
        let mut summaries = match crate::creation::hero_summaries(self, &chars).await {
            Ok(summaries) => summaries,
            Err(error) => {
                for character in &chars {
                    self.record_line(format!(
                        "PARTY sheet_unreadable character={character} error={}",
                        error.key()
                    ));
                }
                BTreeMap::new()
            }
        };
        let mut headshots = self.headshots_of(&chars).await;
        let mut sheets = BTreeMap::new();
        for character in chars {
            let sheet = summaries.remove(&character).flatten();
            let headshot = headshots.remove(&character);
            sheets.insert(character, PartyHero { sheet, headshot });
        }
        sheets
    }

    /// The headshot of the pack of each hero in `characters` (a seat's hero, as its persona names
    /// it), read under one lock of the seat book.
    async fn headshots_of(&self, characters: &[String]) -> BTreeMap<String, String> {
        let mut headshots = BTreeMap::new();
        let Ok(mut open) = self.seats().open().await else {
            return headshots;
        };
        let books = open.books();
        for hero in books.records().iter().filter_map(|record| record.hero) {
            let persona = crate::seat::scenario::persona_of(hero);
            if characters.iter().any(|character| character == &persona)
                && !headshots.contains_key(&persona)
                && let Some(picture) = books
                    .hero(hero)
                    .and_then(|record| record.pack.headshot.picture())
            {
                headshots.insert(persona, picture.to_owned());
            }
        }
        headshots
    }

    /// The revision of the playground's files the frames carry: the one kept, or the files read
    /// now (off the runtime threads) when none is kept yet.
    async fn files_revision(&self) -> Result<String, FrameError> {
        let kept = self
            .files_revision
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        match kept {
            Some(revision) => Ok(revision),
            None => {
                let revision = self
                    .read_files_revision()
                    .await
                    .map_err(FrameError::Files)?;
                *self
                    .files_revision
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = Some(revision.clone());
                Ok(revision)
            }
        }
    }

    async fn read_files_revision(&self) -> Result<String, FileError> {
        let files = self.playground.files().clone();
        crate::blocking::run_blocking(
            move || crate::playground::revision(&files),
            FileError::Stopped,
        )
        .await
    }

    /// Reads the playground's files again: a revision other than the one kept is kept and
    /// announced as a change, so every page learns of a new theme, fixture or package from its
    /// next frame. The new revision, when it changed. One read serves every page, however many
    /// follow the host.
    pub(crate) async fn refresh_files_revision(&self) -> Result<Option<String>, FileError> {
        let revision = self.read_files_revision().await?;
        let changed = {
            let mut kept = self
                .files_revision
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let changed = kept.as_ref().is_some_and(|kept| *kept != revision);
            *kept = Some(revision.clone());
            changed
        };
        if !changed {
            return Ok(None);
        }
        self.announce_change();
        Ok(Some(revision))
    }
}
