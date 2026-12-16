use std::sync::Arc;

use df_rig::{StandardClip, StandardPose, WeaponClass};

use super::fit::{eases_by_class, fitted, is_rest, place, read, rest_motion};
use super::index::{MotionIndex, MotionRecord, invalid};
use super::moves::{GaitMove, MotionMove, WeaponMove};
use super::types::{MotionArrival, MotionEntry, MotionFile};
use crate::combat::BodyRest;
use crate::error::{AnimError, MotionDatabaseCause};
use crate::synth::GaitCycle;

/// A clip that has arrived and is not fitted yet.
#[derive(Debug, Clone, PartialEq)]
struct Arrived {
    /// Its record's place in the index.
    place: usize,
    clip: StandardClip,
    cycle: Option<Arc<GaitCycle>>,
}

/// A motion database: the front door to a figure's motion (see the module). It holds its
/// whole index and the clips given to it so far: all of them after [`MotionDatabase::load`],
/// those that have arrived after [`MotionDatabase::of_index`].
#[derive(Debug, Clone, PartialEq)]
pub struct MotionDatabase {
    /// Every record of the index, in its order.
    pub(super) records: Vec<MotionRecord>,
    /// The fitted entries, in the index's order, and each one's place in the index.
    pub(super) entries: Vec<MotionEntry>,
    pub(super) places: Vec<usize>,
    /// By place in the index: the pose a body rests in, of each arrived clip that is one (a
    /// guard, a lying hold): what other clips are eased onto.
    pub(super) rests: Vec<Option<StandardPose>>,
    /// The clips that have arrived before the rests they are eased onto.
    waiting: Vec<Arrived>,
}

impl MotionDatabase {
    /// The database of index file `index`, each entry's clip file read by `loader` (given
    /// the entry's `file`; `None` when the caller has no such file) and fitted once (see the
    /// module). The whole file is checked before anything is refused: the error lists every
    /// [`MotionDatabaseCause`] found, in the index's order: what [`MotionIndex::from_json`]
    /// refuses, then, entry by entry, a missing or unreadable clip file, a locomotion clip
    /// with no planted speed or that never steps, and a release time outside its clip.
    ///
    /// It is the database [`MotionDatabase::of_index`] becomes once every clip has been
    /// given to it, in whatever order.
    pub fn load(
        index: &[u8],
        mut loader: impl FnMut(&str) -> Option<Vec<u8>>,
    ) -> Result<Self, AnimError> {
        let mut database = Self::of_index(MotionIndex::from_json(index)?);
        let mut causes = Vec::new();
        for place in 0..database.records.len() {
            let record = &database.records[place];
            let Some(bytes) = loader(&record.file) else {
                causes.push(MotionDatabaseCause::MissingFile {
                    id: record.id.clone(),
                    file: record.file.clone(),
                });
                continue;
            };
            if let Err(found) = database.arrive(place, &bytes) {
                causes.extend(found);
            }
        }
        if !causes.is_empty() {
            return Err(invalid(causes));
        }
        // Every clip is in: each is fitted, and the first that cannot be is the error.
        match database.settle().into_iter().next() {
            Some(cause) => Err(invalid(vec![cause])),
            None => Ok(database),
        }
    }

    /// A database of `index` with no clip in it yet: the form for a caller that cannot read
    /// every clip file up front (a page that fetches them). It lists its moves at once
    /// ([`MotionDatabase::moves`], [`MotionDatabase::spells`]); [`MotionDatabase::missing`],
    /// [`MotionDatabase::missing_for_machine`] and [`MotionDatabase::missing_for_move`] name
    /// the clip files to fetch, and [`MotionDatabase::insert`] takes each as it arrives.
    /// Until a move's clip is in, [`MotionDatabase::answer`], [`MotionDatabase::machine`] and
    /// [`MotionMachine::play`](crate::MotionMachine::play) refuse it as
    /// [`AnimError::MotionNotLoaded`], naming the file.
    /// Nothing here reads a file or the network: the caller hands over bytes.
    pub fn of_index(index: MotionIndex) -> Self {
        Self {
            rests: vec![None; index.clips.len()],
            records: index.clips,
            entries: Vec::new(),
            places: Vec::new(),
            waiting: Vec::new(),
        }
    }

    /// Gives the database the clip file `clip` of record `id`. It is checked and fitted as
    /// [`MotionDatabase::load`] does it, at once where the clips it is eased onto are in
    /// ([`MotionArrival::Ready`]), and when they arrive otherwise
    /// ([`MotionArrival::Waiting`]); a clip the database has is left as it is
    /// ([`MotionArrival::AlreadyIn`]). Refused as [`AnimError::UnknownMotionRecord`] for an
    /// id the index does not hold, and as [`AnimError::InvalidMotionDatabase`] with every
    /// cause found: this clip's own (it is not kept, and may be given again), and that of
    /// any clip that waited for this one and cannot be fitted (this one is kept).
    pub fn insert(&mut self, id: &str, clip: &[u8]) -> Result<MotionArrival, AnimError> {
        let place = self
            .records
            .iter()
            .position(|record| record.id == id)
            .ok_or_else(|| AnimError::UnknownMotionRecord { id: id.to_owned() })?;
        if self.has_arrived(place) {
            return Ok(MotionArrival::AlreadyIn);
        }
        self.arrive(place, clip).map_err(invalid)?;
        let causes = self.settle();
        if !causes.is_empty() {
            return Err(invalid(causes));
        }
        Ok(if self.places.binary_search(&place).is_ok() {
            MotionArrival::Ready
        } else {
            MotionArrival::Waiting
        })
    }

    /// Whether the clip of the record at `place` has been given (fitted or waiting).
    fn has_arrived(&self, place: usize) -> bool {
        self.places.binary_search(&place).is_ok()
            || self.waiting.iter().any(|arrived| arrived.place == place)
    }

    /// Reads the clip file of the record at `place` and keeps it to be fitted.
    fn arrive(&mut self, place: usize, bytes: &[u8]) -> Result<(), Vec<MotionDatabaseCause>> {
        let record = &self.records[place];
        let (clip, cycle) = read(record, bytes)?;
        if record.variant == 0 && is_rest(record.motion) {
            self.rests[place] = clip.poses().first().cloned();
        }
        self.waiting.push(Arrived { place, clip, cycle });
        Ok(())
    }

    /// The places in the index of the clips the record at `place` is eased onto: where its
    /// move starts and ends, for its own weapon class ([`place`]'s fallbacks).
    fn rests_of(&self, place: usize) -> Vec<usize> {
        let record = &self.records[place];
        let Some(rules) = record.motion.plays_as().filter(|rules| !rules.loops()) else {
            return Vec::new();
        };
        let mut rests = Vec::new();
        for rest in [rules.starts(), rules.ends()] {
            let held =
                super::fit::place(self.records.iter(), record.weapon_class, rest_motion(rest));
            if let Some(held) = held.filter(|held| !rests.contains(held)) {
                rests.push(held);
            }
        }
        rests
    }

    /// Fits every waiting clip whose rests have arrived, in the index's order. Returns why
    /// each that could not be fitted was refused (it is dropped).
    fn settle(&mut self) -> Vec<MotionDatabaseCause> {
        let mut causes = Vec::new();
        self.waiting.sort_by_key(|arrived| arrived.place);
        let waiting = std::mem::take(&mut self.waiting);
        for arrived in waiting {
            let ready = self
                .rests_of(arrived.place)
                .into_iter()
                .all(|rest| self.rests[rest].is_some());
            if !ready {
                self.waiting.push(arrived);
                continue;
            }
            let record = &self.records[arrived.place];
            let rest_pose = |rest: BodyRest| {
                let held = place(self.records.iter(), record.weapon_class, rest_motion(rest))?;
                self.rests[held].as_ref()
            };
            match fitted(record, &arrived.clip, arrived.cycle, rest_pose) {
                Ok(entry) => {
                    let at = self.places.partition_point(|place| *place < arrived.place);
                    self.entries.insert(at, entry);
                    self.places.insert(at, arrived.place);
                }
                Err(cause) => causes.push(cause),
            }
        }
        causes
    }

    /// `places` of the index as the files to fetch: those whose clips have not arrived,
    /// each once, in the order given.
    fn files(&self, places: impl IntoIterator<Item = usize>) -> Vec<MotionFile<'_>> {
        let mut listed = Vec::new();
        for place in places {
            if !self.has_arrived(place) && !listed.contains(&place) {
                listed.push(place);
            }
        }
        listed
            .into_iter()
            .map(|place| MotionFile {
                id: &self.records[place].id,
                file: &self.records[place].file,
            })
            .collect()
    }

    /// The places in the index of what [`MotionDatabase::machine`] needs for `weapon`: the
    /// guard and each walk and run.
    fn machine_places(&self, weapon: Option<WeaponClass>) -> Vec<usize> {
        let guard = MotionMove::Weapon(WeaponMove::Guard);
        std::iter::once(guard)
            .chain(GaitMove::ALL.into_iter().map(MotionMove::Gait))
            .filter_map(|motion| place(self.records.iter(), weapon, motion))
            .collect()
    }

    /// The clip files a machine for a figure holding `weapon` needs that have not arrived:
    /// its guard and its walks and runs. Empty once [`MotionDatabase::machine`] can be made.
    pub fn missing_for_machine(&self, weapon: Option<WeaponClass>) -> Vec<MotionFile<'_>> {
        self.files(self.machine_places(weapon))
    }

    /// The clip files `motion`'s take `variation` needs, for a figure holding `weapon`, that
    /// have not arrived: its own, and those it is eased onto (the guard of the clip's own
    /// class and, for a move for any weapon, the guard of `weapon`; a lying hold). Empty
    /// once [`MotionDatabase::answer`] answers the move as that figure plays it, and for a
    /// move the index has no clip for.
    pub fn missing_for_move(
        &self,
        weapon: Option<WeaponClass>,
        motion: MotionMove,
        variation: u64,
    ) -> Vec<MotionFile<'_>> {
        let Some((taken, _)) = self.take_place(weapon, motion, variation) else {
            return Vec::new();
        };
        let mut places = self.rests_of(taken);
        if eases_by_class(&self.records[taken]) {
            places.extend(place(
                self.records.iter(),
                weapon,
                rest_motion(BodyRest::Guard),
            ));
        }
        places.push(taken);
        self.files(places)
    }

    /// Every clip file a figure holding `weapon` can play that has not arrived, in the order
    /// to fetch them: what its machine needs ([`MotionDatabase::missing_for_machine`]), the
    /// clips others are eased onto, then every take of every move
    /// [`MotionDatabase::moves`] lists for it, in the index's order. Empty once the class
    /// is whole.
    pub fn missing(&self, weapon: Option<WeaponClass>) -> Vec<MotionFile<'_>> {
        let plays = |candidate: &usize| {
            let record = &self.records[*candidate];
            place(self.records.iter(), weapon, record.motion).is_some_and(|best| {
                let best = &self.records[best];
                best.weapon_class == record.weapon_class && best.motion == record.motion
            })
        };
        let played: Vec<usize> = (0..self.records.len()).filter(plays).collect();
        let rests = played.iter().flat_map(|place| self.rests_of(*place));
        let places: Vec<usize> = self
            .machine_places(weapon)
            .into_iter()
            .chain(rests)
            .chain(played.iter().copied())
            .collect();
        self.files(places)
    }

    /// Every record of the index, in its order: the clips that have arrived and those that
    /// have not.
    pub fn records(&self) -> &[MotionRecord] {
        &self.records
    }

    /// Every entry whose clip is in (all of them after [`MotionDatabase::load`]), in the
    /// index's order.
    pub fn entries(&self) -> &[MotionEntry] {
        &self.entries
    }
}
