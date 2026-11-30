//! The bible and the active place: the bible is read from the playground's `world` folder, the
//! active place from the world document of the campaign.
//!
//! The bible (`bible.json`) is read fresh on every call, so a designer's edit needs no rebuild and
//! no restart. A missing bible is an empty one; a file that does not read or is not a valid bible
//! is a typed error. The designer's file is the one thing here that stays a file.
//!
//! The active place is `WorldState` of the world document (`world::document`), which the commit
//! protocol checkpoints with the table: `{"place": "<id>"}` for a place of the bible, or
//! `{"place": "<id>", "designed": {<place>}}` for a place designed in play (a move's destination),
//! which the state holds whole. A read takes the last committed snapshot; a change is planned over
//! it and committed whole or not at all, and a state with no place is no active place.

use std::collections::BTreeMap;
use std::sync::Arc;

use df_content::world_bible::{Place, Thing, WorldBible, is_valid_id};

use super::quest::QuestRecord;
use super::region::Region;
use super::request::WorldError;
use super::town::Town;
use super::visited::Visited;
use crate::blocking::WriteLock;
use crate::io_cause::IoCause;
use crate::playground::PlaygroundFiles;
use crate::state::AppState;
use crate::world::book::WorldBook;
use crate::world::document::{WorldDelta, WorldState};

/// Held around every change of the state, so two changes never plan from the same snapshot.
pub(super) static WORLD_WRITES: WriteLock = WriteLock::new();

/// Where the world is kept: the playground's files (which say where the designer's bible is) and
/// the committed state.
#[derive(Debug, Clone)]
pub(super) struct WorldHome {
    files: PlaygroundFiles,
    book: WorldBook,
}

/// The configured bible file of the host's playground and the world the state is committed in.
pub(super) fn world_directory(app: &AppState) -> WorldHome {
    WorldHome {
        files: app.playground().files().clone(),
        book: app.world_book().clone(),
    }
}

/// The bible in the home's file, read now. No configured file is an empty bible; a configured
/// file that cannot be read (a missing one included) is an error.
pub(super) fn read_bible(home: &WorldHome) -> Result<WorldBible, WorldError> {
    let unreadable = |kind| WorldError::BibleUnreadable {
        cause: IoCause::from_kind(kind),
    };
    let Some(file) = home.files.world_bible().map_err(unreadable)? else {
        return Ok(WorldBible::default());
    };
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        // A bible the content names and that is gone is a failure to read it, never an empty
        // bible: the stalls and prices it holds must not vanish quietly while the host runs.
        Err(error) => {
            return Err(WorldError::BibleUnreadable {
                cause: IoCause::from_kind(error.kind()),
            });
        }
    };
    WorldBible::from_json_str(&text).map_err(|cause| WorldError::BibleInvalid { cause })
}

/// The committed state: the default when nothing was ever committed.
fn read_state(home: &WorldHome) -> Arc<WorldState> {
    Arc::clone(&home.book.snapshot().place)
}

/// The id of the active place: none when there is no state, or it names none.
pub(super) fn read_place(home: &WorldHome) -> Result<Option<String>, WorldError> {
    Ok(read_state(home)
        .place
        .clone()
        .filter(|place| is_valid_id(place)))
}

/// The active place as `bible` has it, or as it was designed in play: none when there is no
/// active place, or the bible no longer holds it.
pub(super) fn read_active_place(
    home: &WorldHome,
    bible: &WorldBible,
) -> Result<Option<Place>, WorldError> {
    let state = read_state(home);
    Ok(match &state.designed {
        Some(designed) => Some(with_notes(designed.clone(), &state.notes)),
        None => state
            .place
            .clone()
            .filter(|place| is_valid_id(place))
            .and_then(|id| bible.place(&id).cloned()),
    })
}

/// `place` with each thing's notes told after its own look (a note its look has already, as a
/// thing carried to a pose plate's place has, is not told twice).
fn with_notes(mut place: Place, notes: &BTreeMap<String, BTreeMap<String, String>>) -> Place {
    for thing in &mut place.things {
        for note in notes.get(&thing.id).into_iter().flat_map(BTreeMap::values) {
            if !thing.look.contains(note.as_str()) {
                thing.look = format!("{} {note}", thing.look.trim_end());
            }
        }
    }
    place
}

/// Changes the state with `change` and commits it, whole or not at all: a refusal commits
/// nothing, and a change that leaves the state as it was needs no commit.
fn change_state<T>(
    home: &WorldHome,
    change: impl FnOnce(&mut WorldState) -> Result<T, WorldError>,
) -> Result<T, WorldError> {
    let _writing = WORLD_WRITES.lock();
    let before = (*read_state(home)).clone();
    let mut state = before.clone();
    let value = change(&mut state)?;
    keep_designed(&mut state);
    if state != before {
        home.book
            .commit(WorldDelta::place(before, state))
            .map_err(|cause| WorldError::NotSaved { cause })?;
    }
    Ok(value)
}

/// The active place designed in play is kept, as it stands now, to go back to.
fn keep_designed(state: &mut WorldState) {
    if let Some(designed) = &state.designed {
        state.kept.retain(|place| place.id != designed.id);
        if state.kept.len() >= crate::limits::MAXIMUM_KEPT_PLACES {
            state.kept.remove(0);
        }
        state.kept.push(designed.clone());
    }
}

/// Notes `text` on the thing `id` of the active place designed in play, as its note of kind
/// `label` (replacing the one before), and names it `name` when given. Answers the place's id.
pub(super) fn note_thing(
    home: &WorldHome,
    id: &str,
    label: &str,
    (text, name): (&str, Option<&str>),
) -> Result<String, WorldError> {
    change_state(home, |state| {
        let designed = state.designed.as_mut().ok_or(WorldError::NotDesigned)?;
        let thing = designed
            .things
            .iter_mut()
            .find(|thing| thing.id == id)
            .ok_or_else(|| WorldError::UnknownThing { id: id.to_owned() })?;
        if let Some(name) = name {
            name.clone_into(&mut thing.name);
        }
        let place = designed.id.clone();
        state
            .notes
            .entry(id.to_owned())
            .or_default()
            .insert(label.to_owned(), text.to_owned());
        Ok(place)
    })
}

/// Makes the bible's `place` the active one (none for no place), whole or not at all. The quests
/// taken stay with the world from one day to the next; the town, the places and the region end.
pub(super) fn write_place(home: &WorldHome, place: Option<&str>) -> Result<(), WorldError> {
    change_state(home, |state| {
        let quests = std::mem::take(&mut state.quests);
        *state = WorldState {
            place: place.map(str::to_owned),
            designed: None,
            town: None,
            visited: Vec::new(),
            kept: Vec::new(),
            quests,
            region: None,
            notes: BTreeMap::new(),
        };
        Ok(())
    })
}

/// Makes `designed`, a place designed in play, the active one, whole or not at all. The town the
/// party is in stays, and `feature` (when the design gave one) is kept with the place.
pub(super) fn write_designed(
    home: &WorldHome,
    designed: Place,
    feature: Option<String>,
) -> Result<(), WorldError> {
    change_state(home, |state| {
        let mut visited = std::mem::take(&mut state.visited);
        if let Some(feature) = feature {
            visited.push(Visited {
                name: designed.name.clone(),
                feature,
            });
        }
        *state = WorldState {
            place: Some(designed.id.clone()),
            designed: Some(designed),
            town: state.town.take(),
            visited,
            kept: std::mem::take(&mut state.kept),
            quests: std::mem::take(&mut state.quests),
            region: state.region.take(),
            notes: std::mem::take(&mut state.notes),
        };
        Ok(())
    })
}

/// Makes the kept place designed in play `id` the active one again, as it was left, keeping the
/// town and the places visited; `None` when no such place is kept.
pub(super) fn revisit(home: &WorldHome, id: &str) -> Result<Option<Place>, WorldError> {
    change_state(home, |state| {
        let Some(place) = state.kept.iter().find(|place| place.id == id).cloned() else {
            return Ok(None);
        };
        state.place = Some(place.id.clone());
        state.designed = Some(place.clone());
        Ok(Some(place))
    })
}

/// The places designed in play the party can go back to, oldest first: every kept one but the
/// active place.
pub(super) fn read_kept(home: &WorldHome) -> Result<Vec<Place>, WorldError> {
    let state = read_state(home);
    Ok(state
        .kept
        .iter()
        .filter(|place| state.place.as_deref() != Some(place.id.as_str()))
        .cloned()
        .collect())
}

/// The places designed in play that the party has been to, oldest first.
pub(super) fn read_visited(home: &WorldHome) -> Result<Vec<Visited>, WorldError> {
    Ok(read_state(home).visited.clone())
}

/// The town the party is in, if there is one.
pub(super) fn read_town(home: &WorldHome) -> Result<Option<Town>, WorldError> {
    Ok(read_state(home).town.clone())
}

/// Keeps `town` as the one the party is in (none: the party is in no town), whole or not at all,
/// and answers the town it replaced.
pub(super) fn write_town(home: &WorldHome, town: Option<Town>) -> Result<Option<Town>, WorldError> {
    change_state(home, |state| Ok(std::mem::replace(&mut state.town, town)))
}

/// The quests of the world state, oldest first.
pub(super) fn read_quests(home: &WorldHome) -> Result<Vec<QuestRecord>, WorldError> {
    Ok(read_state(home).quests.clone())
}

/// Changes the quests with `change`, whole or not at all: a refusal writes nothing. Answers the
/// quests as written and what `change` answered.
pub(super) fn write_quests<T>(
    home: &WorldHome,
    change: impl FnOnce(&mut Vec<QuestRecord>) -> Result<T, WorldError>,
) -> Result<(Vec<QuestRecord>, T), WorldError> {
    change_state(home, |state| {
        let answered = change(&mut state.quests)?;
        Ok((state.quests.clone(), answered))
    })
}

/// The region the party is in, if any.
pub(super) fn read_region(home: &WorldHome) -> Result<Option<Region>, WorldError> {
    Ok(read_state(home).region.clone())
}

/// The party crosses into `region`: no place is active, and the town, the places visited and the
/// places kept to go back to end with the land left; the quests stay. Answers the region left.
pub(super) fn enter_region(home: &WorldHome, region: Region) -> Result<Option<Region>, WorldError> {
    change_state(home, |state| {
        let left = state.region.take();
        *state = WorldState {
            place: None,
            designed: None,
            town: None,
            visited: Vec::new(),
            kept: Vec::new(),
            quests: std::mem::take(&mut state.quests),
            region: Some(region),
            notes: BTreeMap::new(),
        };
        Ok(left)
    })
}

/// Keeps `picture` as the close-up of the thing `item` at the active place, which must be a place
/// designed in play (a bible place is the designer's file, never written by the host).
pub(super) fn keep_thing_picture(
    home: &WorldHome,
    item: &str,
    picture: &str,
) -> Result<String, WorldError> {
    change_state(home, |state| {
        let designed = state.designed.as_mut().ok_or(WorldError::NotDesigned)?;
        let thing = designed
            .things
            .iter_mut()
            .find(|thing| thing.id == item)
            .ok_or_else(|| WorldError::UnknownThing {
                id: item.to_owned(),
            })?;
        thing.picture = Some(picture.to_owned());
        Ok(designed.id.clone())
    })
}

/// Adds `things` to the active place, which must be a place designed in play, after checking the
/// whole place as a designed place is checked (`check_place`: ids in the grammar, none twice among
/// the place's things and the bible's items, a name and a look that say something). All of them
/// are added, or none. Answers the place's id.
pub(super) fn add_things(
    home: &WorldHome,
    bible: &WorldBible,
    things: Vec<Thing>,
    replace: bool,
) -> Result<String, WorldError> {
    change_state(home, |state| {
        let designed = state.designed.as_mut().ok_or(WorldError::NotDesigned)?;
        // Put again under its own id (`replace`), a thing is that thing as it is now (what it
        // reads): it replaces the one kept, never a second thing with the same id. Added, a thing
        // the place has already is refused by the place's check.
        for mut thing in things {
            match designed.things.iter_mut().find(|kept| kept.id == thing.id) {
                Some(kept) if replace => {
                    // Its close-up kept stays with it.
                    if thing.picture.is_none() {
                        thing.picture = kept.picture.take();
                    }
                    *kept = thing;
                }
                _ => designed.things.push(thing),
            }
        }
        bible
            .check_place(designed)
            .map_err(|cause| WorldError::PlaceInvalid { cause })?;
        Ok(designed.id.clone())
    })
}
