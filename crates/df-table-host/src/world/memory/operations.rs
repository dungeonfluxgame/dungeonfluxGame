//! What each memory operation does to the store, with no HTTP and no logging: the routes call
//! these, so there is one validation and one way to change a memory.

use std::path::{Path, PathBuf};

use df_content::world_bible::is_valid_id;
use df_imagery::gallery::{GalleryError, GallerySpec, GalleryTile, compose_gallery};
use df_imagery::picture_check::measure_picture;
use df_playground::kit::ledger::{Ledger, LedgerItem, LedgerKind};

use super::limits::{DEFAULT_PAGE, MAXIMUM_PAGE};
use super::request::MemoryError;
use super::request::{
    CaptureRequest, ComposeRequest, Composed, Deleted, GetQuery, History, HistoryEntry,
    HistoryQuery, InspectQuery, Inspected, ListQuery, MemoryPage, OwnerList, ReferencesRequest,
};
use super::store::{keep_gallery, read_book, read_index, transact, transact_once};
use super::{
    Memory, MemoryFilter, References, SCHEMA, check_memory_id, check_picture_name, named, page,
    references_for, select,
};
use super::{
    MemoryBook, MemoryDraft, Put, check_draft, check_kind, check_owner, derived_id, put_into,
};
use crate::event_log::EventLog;
use crate::io_cause::IoCause;
use crate::world::book::{WorldBook, WorldCommitError};
use crate::world::document::{GallerySidecar, OperationKey};

/// Where the memories and the pictures they name live.
pub(super) struct Paths {
    pub memory: WorldBook,
    pub media: PathBuf,
}

/// The rows of the kit's list panel for `memories`: one for each, titled, with its primary picture.
pub(super) fn ledger_of(memories: &[Memory]) -> Ledger {
    Ledger {
        title: None,
        icon: None,
        kind: LedgerKind::Loot,
        items: memories
            .iter()
            .map(|memory| LedgerItem {
                id: memory.id.clone(),
                name: memory.title.clone(),
                quantity: None,
                price: None,
                picture: memory.primary().map(str::to_owned),
                icon: None,
                rarity: None,
                taken: false,
                highlight: false,
            })
            .collect(),
        framed: true,
    }
}

/// Every owner, from the index.
pub(super) fn list_owners(book: &WorldBook) -> Result<OwnerList, MemoryError> {
    Ok(OwnerList {
        owners: read_index(book)?,
    })
}

/// The memory `query.id` of `query.owner`.
pub(super) fn get(book: &WorldBook, query: &GetQuery) -> Result<Memory, MemoryError> {
    check_owner(&query.owner)?;
    check_memory_id(&query.id)?;
    let book = read_book(book, &query.owner)?;
    book.memory(&query.id)
        .cloned()
        .ok_or_else(|| MemoryError::UnknownMemory {
            owner: query.owner.clone(),
            id: query.id.clone(),
        })
}

/// A page of the memories of `query.owner` that the query's filter means.
pub(super) fn list(book: &WorldBook, query: &ListQuery) -> Result<MemoryPage, MemoryError> {
    check_owner(&query.owner)?;
    let filter = query.filter();
    filter.check()?;
    let limit = query.limit.unwrap_or(DEFAULT_PAGE);
    if limit == 0 || limit > MAXIMUM_PAGE {
        return Err(MemoryError::InvalidQuery(crate::dev_http::QueryError {
            detail: format!("limit must be from 1 to {MAXIMUM_PAGE}"),
        }));
    }
    let book = read_book(book, &query.owner)?;
    let (found, next) = page(&book, &filter, limit, query.after.as_deref())?;
    let memories: Vec<Memory> = found.into_iter().cloned().collect();
    Ok(MemoryPage {
        ledger: ledger_of(&memories),
        memories,
        next,
    })
}

/// Checks every picture of `pictures` is in the media library.
fn check_in_library(media: &Path, pictures: &[String]) -> Result<(), MemoryError> {
    for picture in pictures {
        if !media.join(picture).is_file() {
            return Err(MemoryError::UnknownPicture {
                picture: picture.clone(),
            });
        }
    }
    Ok(())
}

/// Puts `draft` into the memories of its owner (made when it is new).
pub(super) fn put(paths: &Paths, draft: MemoryDraft) -> Result<Put, MemoryError> {
    check_draft(&draft)?;
    check_in_library(&paths.media, &draft.pictures)?;
    let owner = draft.owner.clone();
    transact(&paths.memory, &owner, |stored| {
        let mut book = match stored {
            Some(book) => book,
            None => MemoryBook::new(&draft.owner)?,
        };
        let put = put_into(&mut book, draft)?;
        Ok((book, put))
    })
}

/// The memory `make` writes for the id the next `seq` of `owner` gives (`derived_id` of `kind`),
/// put as `put` puts one, numbered in the same write so two never share an id.
pub(super) fn put_next(
    paths: &Paths,
    owner: &str,
    kind: &str,
    make: impl FnOnce(String) -> MemoryDraft,
) -> Result<Put, MemoryError> {
    check_owner(owner)?;
    check_kind(kind)?;
    transact(&paths.memory, owner, |stored| {
        let mut book = match stored {
            Some(book) => book,
            None => MemoryBook::new(owner)?,
        };
        let draft = make(derived_id(kind, book.next_seq));
        check_draft(&draft)?;
        check_in_library(&paths.media, &draft.pictures)?;
        let put = put_into(&mut book, draft)?;
        Ok((book, put))
    })
}

/// A memory of one existing picture: the next `seq` gives its id when none is asked for, its title
/// its description. Refused as `duplicate_id` when the id is kept.
pub(super) fn capture(
    paths: &Paths,
    operation: &OperationKey,
    request: CaptureRequest,
) -> Result<(Put, bool), MemoryError> {
    check_owner(&request.owner)?;
    check_kind(&request.kind)?;
    check_picture_name(&request.picture)?;
    let owner = request.owner.clone();
    transact_once(&paths.memory, operation, &owner, |stored| {
        // Looked at only for a request the world has not answered: a repeat of one it has is
        // answered from its receipt, whatever became of the picture since.
        check_in_library(&paths.media, std::slice::from_ref(&request.picture))?;
        let mut book = match stored {
            Some(book) => book,
            None => MemoryBook::new(&request.owner)?,
        };
        let id = request
            .id
            .clone()
            .unwrap_or_else(|| derived_id(&request.kind, book.next_seq));
        if book.memory(&id).is_some() {
            return Err(MemoryError::DuplicateId { id });
        }
        let draft = MemoryDraft {
            id,
            owner: request.owner.clone(),
            kind: request.kind.clone(),
            description: request
                .description
                .clone()
                .unwrap_or_else(|| request.title.clone()),
            title: request.title.clone(),
            place: request.place.clone(),
            pictures: vec![request.picture.clone()],
            links: request.links.clone(),
            tags: request.tags.clone(),
            created_by: request.created_by.clone(),
        };
        let put = put_into(&mut book, draft)?;
        Ok((book, put))
    })
}

/// The memory `id` leaves `owner`. Its `seq` is not given again, and its pictures stay in the media
/// library.
pub(super) fn delete(book: &WorldBook, owner: &str, id: &str) -> Result<Deleted, MemoryError> {
    check_owner(owner)?;
    check_memory_id(id)?;
    transact(book, owner, |stored| {
        let mut book = stored.ok_or_else(|| MemoryError::UnknownOwner {
            owner: owner.to_owned(),
        })?;
        let index = book
            .memories
            .iter()
            .position(|memory| memory.id == id)
            .ok_or_else(|| MemoryError::UnknownMemory {
                owner: owner.to_owned(),
                id: id.to_owned(),
            })?;
        let memory = book.memories.remove(index);
        Ok((book, Deleted { memory }))
    })
}

/// The memories a request selects from `book`: `ids` in the order given, or what `filter` means
/// (every memory when it names nothing), oldest first.
fn selected<'a>(
    book: &'a MemoryBook,
    filter: &MemoryFilter,
    ids: &[String],
) -> Result<Vec<&'a Memory>, MemoryError> {
    if ids.is_empty() {
        filter.check()?;
        Ok(select(book, filter))
    } else if filter.is_empty() {
        named(book, ids)
    } else {
        Err(MemoryError::ConflictingSelection)
    }
}

/// The pictures to attach for a selection, newest first when it is a filter and in the order given
/// when it is ids, within `request.budget`.
pub(super) fn references(
    book: &WorldBook,
    request: &ReferencesRequest,
) -> Result<References, MemoryError> {
    check_owner(&request.owner)?;
    let book = read_book(book, &request.owner)?;
    let mut chosen = selected(&book, &request.filter, &request.ids)?;
    if request.ids.is_empty() {
        chosen.reverse();
    }
    Ok(references_for(&chosen, request.budget))
}

/// The file a sheet's picture is stored in: its name, and a digest of the campaign's scope and the
/// picture's bytes. Two campaigns sharing a media root never name one file, whatever they compose.
pub(super) fn gallery_picture_name(scope: &str, name: &str, png: &[u8]) -> String {
    let digest = crate::engine::commit::Digest::of(&[scope.as_bytes(), png].concat()).to_string();
    format!("{name}-{}.png", &digest[..16])
}

/// A gallery sheet made but not yet in the media library.
pub(super) struct Prepared {
    pub owner: String,
    pub name: String,
    pub members: Vec<String>,
    pub pictures: Vec<String>,
    pub columns: u32,
    pub rows: u32,
    pub sheet: Vec<u8>,
    /// The file the sheet's picture is stored in: its name and a digest of its bytes, so two
    /// sheets never share one unless they are the same picture.
    pub picture: String,
    /// The number the sheet's automatic name took (`gallery-<owner>-<n>`), to be taken from the
    /// owner's counter when the sheet is kept; none for a name asked for.
    pub auto_number: Option<u64>,
    /// The sidecar that held the name when the sheet was planned: the one a keep replaces.
    pub sidecar_before: Option<GallerySidecar>,
    /// What names the compose to the world, kept in the same change as the sheet.
    pub operation: Option<OperationKey>,
    /// The campaign's gallery scope when this sheet is its first (kept in the same change).
    pub new_scope: Option<String>,
}

impl Prepared {
    /// What the compose answers, as the receipt keeps it.
    pub(super) fn composed(&self) -> Composed {
        Composed {
            picture: self.picture.clone(),
            owner: self.owner.clone(),
            members: self.members.clone(),
            pictures: self.pictures.clone(),
            columns: self.columns,
            rows: self.rows,
        }
    }
}

/// The layout a compose asks for: tiles in the shape of the pictures unless both sides of a tile
/// are given (one side alone is an invalid layout).
fn spec_of(request: &ComposeRequest) -> Result<GallerySpec, MemoryError> {
    let default = GallerySpec::default();
    let tile = match (request.tile_width_px, request.tile_height_px) {
        (None, None) => default.tile,
        (Some(width_px), Some(height_px)) => GalleryTile::Fixed {
            width_px,
            height_px,
        },
        _ => {
            return Err(MemoryError::Gallery {
                cause: GalleryError::InvalidSpec,
            });
        }
    };
    Ok(GallerySpec {
        columns: request.columns,
        tile,
        gap_px: request.gap_px.unwrap_or(default.gap_px),
        background: request.background.unwrap_or(default.background),
    })
}

/// Tiles the primary pictures of the selected memories, in `seq` order, into one sheet, and names
/// it `request.name` or `gallery-<owner>-<n>` with `n` the next number of the owner's galleries
/// (the number is taken only once the sheet is made). Memories with no picture are left out of it.
pub(super) fn prepare_compose(
    paths: &Paths,
    request: &ComposeRequest,
    operation: Option<OperationKey>,
) -> Result<Prepared, MemoryError> {
    check_owner(&request.owner)?;
    if let Some(name) = &request.name
        && !is_valid_id(name)
    {
        return Err(MemoryError::InvalidName { name: name.clone() });
    }
    let book = read_book(&paths.memory, &request.owner)?;
    let mut chosen = selected(&book, &request.filter, &request.ids)?;
    chosen.sort_by_key(|memory| memory.seq);
    let shown: Vec<(&Memory, &str)> = chosen
        .into_iter()
        .filter_map(|memory| memory.primary().map(|picture| (memory, picture)))
        .collect();
    if shown.is_empty() {
        return Err(MemoryError::NothingToCompose);
    }
    let spec = spec_of(request)?;
    let mut bytes: Vec<Vec<u8>> = Vec::with_capacity(shown.len());
    for (_, picture) in &shown {
        let read = std::fs::read(paths.media.join(picture)).map_err(|error| {
            MemoryError::PictureUnreadable {
                picture: (*picture).to_owned(),
                cause: IoCause::from_kind(error.kind()),
            }
        })?;
        bytes.push(read);
    }
    let gallery = compose_gallery(&bytes, &spec).map_err(|cause| MemoryError::Gallery { cause })?;
    // The number is taken from the owner's counter only when the sheet is kept, in the same
    // change as its sidecar (`keep_members`), after the picture is stored.
    let (name, auto_number) = match &request.name {
        Some(name) => (name.clone(), None),
        None => {
            let number = book.galleries.saturating_add(1);
            (format!("gallery-{}-{number}", request.owner), Some(number))
        }
    };
    let sidecar_before = paths.memory.snapshot().galleries.get(&name).cloned();
    // The picture's file is named by the campaign's own scope and the sheet's bytes: no other
    // campaign sharing the media root can name, replace or remove it.
    let snapshot = paths.memory.snapshot();
    let (scope, new_scope) = if snapshot.gallery_scope.is_empty() {
        let made = format!("{:032x}", crate::engine::fresh_id::random_u128());
        (made.clone(), Some(made))
    } else {
        (snapshot.gallery_scope.clone(), None)
    };
    let picture = gallery_picture_name(&scope, &name, &gallery.png);
    Ok(Prepared {
        owner: request.owner.clone(),
        name,
        picture,
        members: shown.iter().map(|(memory, _)| memory.id.clone()).collect(),
        pictures: shown
            .iter()
            .map(|(_, picture)| (*picture).to_owned())
            .collect(),
        columns: gallery.layout.columns,
        rows: gallery.layout.rows,
        sheet: gallery.png,
        auto_number,
        sidecar_before,
        operation,
        new_scope,
    })
}

/// Writes the sidecar that lists the members of the sheet `prepared` made.
fn keep_members(book: &WorldBook, prepared: &Prepared) -> Result<(), MemoryError> {
    keep_gallery(
        book,
        (&prepared.owner, &prepared.name),
        prepared.auto_number,
        prepared.sidecar_before.clone(),
        GallerySidecar {
            schema: SCHEMA,
            owner: prepared.owner.clone(),
            picture: prepared.picture.clone(),
            members: prepared.members.clone(),
            pictures: prepared.pictures.clone(),
            columns: prepared.columns,
            rows: prepared.rows,
        },
        (
            prepared.operation.as_ref().and_then(|key| {
                serde_json::to_value(prepared.composed())
                    .ok()
                    .map(|value| (key, value))
            }),
            prepared.new_scope.as_deref(),
        ),
    )
}

/// Keeps the sheet `prepared` made, whose picture is already stored in `media` under its own name
/// (`Prepared::picture`, named by its bytes, so it can never be another sheet's): the counter and
/// the sidecar are committed in one change, checked against what the plan read, and the sidecar
/// points at a file that exists. A sheet that lost (a conflict, a save that did not happen)
/// removes its picture unless a sidecar of the world names it (the same bytes under the same name
/// are the winner's), so nothing the world points at is ever missing or replaced.
pub(super) fn publish_sheet(
    media: &Path,
    book: &WorldBook,
    prepared: Prepared,
) -> Result<Prepared, MemoryError> {
    if let Err(error) = keep_members(book, &prepared) {
        // A save the table could not confirm may be in the head: the picture stays, because a
        // sidecar that landed names it. Only a change known not to have landed removes it.
        let unknown = matches!(
            error,
            MemoryError::NotSaved {
                cause: WorldCommitError::Unconfirmed
            }
        );
        let named = unknown
            || book
                .snapshot()
                .galleries
                .values()
                .any(|sidecar| sidecar.picture == prepared.picture);
        if !named {
            // A failure to remove only leaves a file of its own name in the library.
            let _ = std::fs::remove_file(media.join(&prepared.picture));
        }
        return Err(error);
    }
    Ok(prepared)
}

/// Whether the picture `query.picture` of the media library is near blank (see
/// `df_imagery::picture_check`), with what was measured.
pub(super) fn inspect(media: &Path, query: &InspectQuery) -> Result<Inspected, MemoryError> {
    check_picture_name(&query.picture)?;
    check_in_library(media, std::slice::from_ref(&query.picture))?;
    let bytes = std::fs::read(media.join(&query.picture)).map_err(|error| {
        MemoryError::PictureUnreadable {
            picture: query.picture.clone(),
            cause: IoCause::from_kind(error.kind()),
        }
    })?;
    let stats = measure_picture(&bytes).map_err(|_| MemoryError::PictureUndecodable {
        picture: query.picture.clone(),
    })?;
    Ok(Inspected {
        picture: query.picture.clone(),
        blank: stats.is_near_blank(),
        luminance_deviation: stats.luminance_deviation,
        edge_energy: stats.edge_energy,
    })
}

/// The memory lines the host's log still holds (`WORLD memory_put`, `memory_deleted` and
/// `memory_composed`), oldest first: those of `query.owner` when given, the newest `query.limit`.
pub(super) fn history(log: &EventLog, query: &HistoryQuery) -> Result<History, MemoryError> {
    if let Some(owner) = &query.owner {
        check_owner(owner)?;
    }
    let mut entries: Vec<HistoryEntry> = log
        .after_sequence_in(0, usize::MAX, "WORLD")
        .into_iter()
        .filter(|line| {
            let mut words = line.text.split(' ').skip(1);
            matches!(
                words.next(),
                Some("memory_put" | "memory_deleted" | "memory_composed")
            ) && query.owner.as_ref().is_none_or(|owner| {
                line.text
                    .split(' ')
                    .any(|word| word.strip_prefix("owner=") == Some(owner.as_str()))
            })
        })
        .map(|line| HistoryEntry {
            sequence: line.sequence,
            at_ms: line.at_ms,
            line: line.text,
        })
        .collect();
    if let Some(limit) = query.limit {
        entries.drain(..entries.len().saturating_sub(limit));
    }
    Ok(History { entries })
}
