//! The quests of the world state: each authored in the scenario (an id, a title, its giver, the
//! reward and the advance in gold, the site and the ids of its clues), offered on a board and
//! taken by the party. The record lives in the world state (`world::document`) beside the active
//! place (`store`), committed whole or not at all.
//!
//! Taking a quest (`accept`) marks it accepted by the heroes, pays each hero the advance through
//! the inventory's own coin gain (`gain_coins`, gold pieces into the hero's purse, a new gold item
//! when it holds none; never an edit of the file),
//! keeps the quest in each hero's notebook (a `note` memory, the phone's Notes) and puts its title
//! on the shared screen as the story's mark (`SceneChange::Story`). `progress` moves the mark's
//! line to the stop the party reached.
//!
//! Which quest the party's words take is not decided here: Jev picks among the offered ids
//! (`persona quest pick`, `persona::line_judges::judge_quest_pick`), and the runner then accepts
//! the id it named.
//!
//! A Start takes every quest off the board (`clear_quests`): a fresh journey's quests start
//! unoffered.
//!
//! Audit lines: `QUEST completed id= by= reward_gp= each_gp= remainder_to=`, `QUEST offered id=
//! reward_gp= advance_gp= clues=`, `QUEST accepted id= by=`, `QUEST cleared count=`,
//! `QUEST paid id= hero= gp= item= count=`, `QUEST pay_refused id= hero= reason=`, `QUEST noted
//! id= hero= memory=`, `QUEST shown id= at=` (or `QUEST shown_refused status=`) and `WORLD refused
//! verb=quest_* error=<key>`.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::response::Response;
use axum::routing::{get, post};
use serde::{Deserialize, Serialize};

use df_content::world_bible::is_valid_id;
use df_playground::overlay::{Progress, StoryMark};
use df_playground::pages::wire::KeptKind;
use df_playground::scene::SceneChange;

use super::book::WorldCommitError;
use super::document::{WorldDelta, WorldPart};
use super::memory::MemoryDraft;
use super::request::WorldError;
use super::routes::path;
use super::store::{read_quests, world_directory, write_quests};
use crate::blocking::run_blocking;
use crate::dev_http::{parse_body, reply};
use crate::state::AppState;

/// Who keeps a quest's note in a hero's notebook, as the memory records it.
const NOTED_BY: &str = "host";

/// One quest as the scenario authors it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Quest {
    pub id: String,
    pub title: String,
    /// Who offers it, as the table knows them.
    pub giver: String,
    /// The gold paid when it is done.
    pub reward_gp: u64,
    /// The gold paid to each hero when it is taken, part of the reward.
    pub advance_gp: u64,
    /// Where it leads, in words.
    pub site: String,
    /// The ids of the clues that lead to it (the story's evidence).
    #[serde(default)]
    pub clues: Vec<String>,
}

/// Where a quest stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuestStanding {
    /// On the board, not taken.
    Offered,
    /// Taken by the party.
    Accepted,
    /// Done: the reward was paid to the heroes who took it.
    Completed,
}

impl QuestStanding {
    pub fn key(self) -> &'static str {
        match self {
            Self::Offered => "offered",
            Self::Accepted => "accepted",
            Self::Completed => "completed",
        }
    }
}

/// A quest of the world state and where it stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuestRecord {
    pub quest: Quest,
    pub standing: QuestStanding,
    /// The heroes who took it, in seat order; none while it is offered.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accepted_by: Vec<String>,
}

/// `POST path::WORLD_QUEST_OFFER`: the quests a board offers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuestOffer {
    pub quests: Vec<Quest>,
}

/// `POST path::WORLD_QUEST_ACCEPT`: the quest the party takes and its heroes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuestAccept {
    pub quest: String,
    pub heroes: Vec<String>,
}

/// `POST path::WORLD_QUEST_PROGRESS`: the stop the party reached, out of the quest's stops.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuestProgress {
    pub index: u16,
    pub total: u16,
    pub place: String,
}

/// `POST path::WORLD_QUEST_COMPLETE`: the quest whose work is done (the tomb is open).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuestComplete {
    pub quest: String,
}

/// What the quest routes answer: the quests of the world state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestsView {
    pub quests: Vec<QuestRecord>,
}

/// What one hero was paid in gold of a quest (its advance, or their share of its reward), or why
/// not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum GoldPaid {
    Paid {
        hero: String,
        item: String,
        count: u64,
    },
    Refused {
        hero: String,
        reason: String,
    },
}

/// What `POST path::WORLD_QUEST_ACCEPT` answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestAccepted {
    pub quest: Quest,
    /// The heroes who had taken it before: nothing is paid or noted for them again.
    #[serde(default)]
    pub already: Vec<String>,
    pub paid: Vec<GoldPaid>,
    /// The note kept in each hero's notebook, `(hero, memory id)`.
    pub noted: Vec<(String, String)>,
}

/// What `POST path::WORLD_QUEST_COMPLETE` answers: the reward paid to each hero who took the quest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestCompleted {
    pub quest: Quest,
    pub paid: Vec<GoldPaid>,
    /// The note of the finished quest kept in each hero's notebook, `(hero, memory id)`.
    pub noted: Vec<(String, String)>,
}

fn invalid(reason: impl Into<String>) -> WorldError {
    WorldError::InvalidQuest {
        reason: reason.into(),
    }
}

/// Checks a quest as authored: ids in the grammar, words that say something, an advance no
/// larger than the reward, and its clue ids each once.
pub fn check_quest(quest: &Quest) -> Result<(), WorldError> {
    if !is_valid_id(&quest.id) {
        return Err(invalid(format!("'{}' is not an id", quest.id)));
    }
    for (field, text) in [
        ("title", &quest.title),
        ("giver", &quest.giver),
        ("site", &quest.site),
    ] {
        if text.trim().is_empty() {
            return Err(invalid(format!("{} has no {field}", quest.id)));
        }
    }
    if quest.reward_gp == 0 || quest.advance_gp > quest.reward_gp {
        return Err(invalid(format!(
            "{} pays {} gp in advance of a {} gp reward",
            quest.id, quest.advance_gp, quest.reward_gp
        )));
    }
    for (at, clue) in quest.clues.iter().enumerate() {
        if !is_valid_id(clue) || quest.clues[..at].contains(clue) {
            return Err(invalid(format!(
                "{}'s clue '{clue}' is not a new id",
                quest.id
            )));
        }
    }
    Ok(())
}

/// The quests of the world state, oldest first; none when it cannot be read (one `WORLD
/// quests_unavailable error=<key>` line).
pub fn quests_of(app: &AppState) -> Vec<QuestRecord> {
    match read_quests(&world_directory(app)) {
        Ok(quests) => quests,
        Err(error) => {
            app.record_line(format!("WORLD quests_unavailable error={}", error.key()));
            Vec::new()
        }
    }
}

/// Takes every quest off the world state, so a Start's quests start unoffered (a fresh journey,
/// `planning/town-to-tomb.md` part C). One `QUEST cleared count=` line (the quests there were), or
/// `QUEST clear_refused error=`.
pub(crate) async fn clear_quests(app: &AppState) {
    let home = world_directory(app);
    let cleared = run_blocking(
        move || {
            write_quests(&home, |records| {
                let count = records.len();
                records.clear();
                Ok(count)
            })
        },
        WorldError::Stopped,
    )
    .await;
    match cleared {
        Ok((_, count)) => app.record_line(format!("QUEST cleared count={count}")),
        Err(error) => app.record_line(format!("QUEST clear_refused error={}", error.key())),
    }
}

/// `offered` put on the board: each checked and none twice. Offered quests not offered again leave
/// the board; accepted ones stay as they are, and one offered again stays accepted (it is the
/// heroes' already, never offered anew).
pub(super) fn offer(records: &mut Vec<QuestRecord>, offered: Vec<Quest>) -> Result<(), WorldError> {
    if offered.is_empty() {
        return Err(invalid("a board offers at least one quest"));
    }
    for (at, quest) in offered.iter().enumerate() {
        check_quest(quest)?;
        if offered[..at].iter().any(|seen| seen.id == quest.id) {
            return Err(invalid(format!("'{}' is offered twice", quest.id)));
        }
    }
    records.retain(|record| record.standing != QuestStanding::Offered);
    let fresh: Vec<QuestRecord> = offered
        .into_iter()
        .filter(|quest| !records.iter().any(|record| record.quest.id == quest.id))
        .map(|quest| QuestRecord {
            quest,
            standing: QuestStanding::Offered,
            accepted_by: Vec::new(),
        })
        .collect();
    records.extend(fresh);
    Ok(())
}

/// The quest `id` taken by `heroes`, once for each hero: answers the quest and the heroes who take
/// it now. A hero who took it before takes it again as theirs already, so no advance is paid twice
/// (a later day's board offers the same quest).
pub(super) fn accept(
    records: &mut [QuestRecord],
    id: &str,
    heroes: &[String],
) -> Result<(Quest, Vec<String>), WorldError> {
    if heroes.is_empty() {
        return Err(invalid("a quest is taken by at least one hero"));
    }
    if let Some((at, hero)) = heroes
        .iter()
        .enumerate()
        .find(|(at, hero)| !is_valid_id(hero) || heroes[..*at].contains(hero))
    {
        return Err(invalid(format!(
            "hero {} ('{hero}') is not a new id",
            at + 1
        )));
    }
    let record = records
        .iter_mut()
        .find(|record| record.quest.id == id)
        .ok_or_else(|| WorldError::UnknownQuest { id: id.to_owned() })?;
    let newly: Vec<String> = heroes
        .iter()
        .filter(|hero| !record.accepted_by.contains(hero))
        .cloned()
        .collect();
    // A quest done stays done: a repeat of an acceptance (a retry, a replay after a restart) is
    // answered and changes nothing, and new heroes cannot take a quest already completed.
    if record.standing == QuestStanding::Completed && !newly.is_empty() {
        return Err(invalid(format!("{id} is completed, not a quest to take")));
    }
    if record.standing == QuestStanding::Offered {
        record.standing = QuestStanding::Accepted;
    }
    record.accepted_by.extend(newly.iter().cloned());
    Ok((record.quest.clone(), newly))
}

/// Marks the accepted quest `id` completed: answers it and the heroes who took it, in seat order.
/// A quest not taken, or already done, is refused so the reward is never paid twice.
pub(super) fn complete(
    records: &mut [QuestRecord],
    id: &str,
) -> Result<(Quest, Vec<String>), WorldError> {
    let record = records
        .iter_mut()
        .find(|record| record.quest.id == id)
        .ok_or_else(|| WorldError::UnknownQuest { id: id.to_owned() })?;
    if record.standing != QuestStanding::Accepted {
        return Err(invalid(format!(
            "{id} is {}, not a quest in hand",
            record.standing.key()
        )));
    }
    record.standing = QuestStanding::Completed;
    Ok((record.quest.clone(), record.accepted_by.clone()))
}

/// The hero's share of `reward_gp` among `heroes`: an even split in whole gold pieces. The few
/// gold pieces left over (the table's own simple rule; the SRD sets none) go to the first hero.
pub(super) fn share_of(reward_gp: u64, heroes: usize, position: usize) -> u64 {
    let count = heroes as u64;
    reward_gp / count + if position == 0 { reward_gp % count } else { 0 }
}

/// The notes a quest's heroes keep, planned with the change that earns them: the notes kept and
/// the heroes whose note was refused (with why).
#[derive(Debug, Default)]
struct Notes {
    kept: Vec<(String, super::memory::Put)>,
    refused: Vec<(String, String)>,
}

/// Plans `quest` as a note in each of `heroes` notebooks: taken, or `done` (beside the one made
/// when it was taken). The notebooks change in the same committed change as the quest itself
/// (`delta` takes their writes), so a kill never keeps the quest without its note or the note
/// without the quest. A notebook that cannot take the note is left as it is, and said so.
fn plan_notes(
    snapshot: &super::document::WorldDocument,
    quest: &Quest,
    heroes: &[String],
    done: bool,
    mut delta: WorldDelta,
) -> (WorldDelta, Notes) {
    let kind = KeptKind::Note.key();
    let (title, description) = if done {
        (
            format!("{} (complete)", quest.title),
            format!(
                "Done: {}. The way to {} is open and the reward from {} was paid.",
                quest.title, quest.site, quest.giver
            ),
        )
    } else {
        (
            quest.title.clone(),
            format!(
                "Taken from {}: {}. The reward is {} gp; {} gp each was paid in advance. It leads \
                 to {}.",
                quest.giver, quest.title, quest.reward_gp, quest.advance_gp, quest.site
            ),
        )
    };
    let mut notes = Notes::default();
    for hero in heroes {
        let before = snapshot.memory.get(hero).cloned();
        let planned = match before.clone() {
            Some(book) => Ok(book),
            None => super::memory::MemoryBook::new(hero),
        }
        .and_then(|mut book| {
            let draft = MemoryDraft {
                id: super::memory::derived_id(kind, book.next_seq),
                owner: hero.clone(),
                kind: kind.to_owned(),
                title: title.clone(),
                description: description.clone(),
                place: Some(quest.id.clone()),
                pictures: Vec::new(),
                links: Vec::new(),
                tags: Vec::new(),
                created_by: Some(NOTED_BY.to_owned()),
            };
            super::memory::put_into(&mut book, draft).map(|put| (book, put))
        });
        match planned {
            Ok((book, put)) => {
                delta = delta.then(WorldDelta::memory(hero, before, book));
                notes.kept.push((hero.clone(), put));
            }
            Err(error) => notes.refused.push((hero.clone(), error.key().to_owned())),
        }
    }
    (delta, notes)
}

/// Records the notes a committed change kept: one `QUEST noted id= hero= memory=` line for each
/// (`done=yes` for a finished one), or `QUEST note_refused`; answers `(hero, memory id)` for each.
fn record_notes(app: &AppState, quest: &Quest, notes: &Notes, done: bool) -> Vec<(String, String)> {
    for (hero, error) in &notes.refused {
        app.record_line(format!(
            "QUEST note_refused id={} hero={hero} error={error}",
            quest.id
        ));
    }
    notes
        .kept
        .iter()
        .map(|(hero, put)| {
            super::memory::routes::record_put(app, put);
            app.record_line(format!(
                "QUEST noted id={} hero={hero} memory={}{}",
                quest.id,
                put.memory.id,
                if done { " done=yes" } else { "" }
            ));
            (hero.clone(), put.memory.id.clone())
        })
        .collect()
}

/// Puts the quest's mark on the shared screen: its title and, once the party is on its way, the
/// stop reached.
async fn show(app: &AppState, quest: &Quest, progress: Option<Progress>) {
    let at = progress.as_ref().map_or(0, |progress| progress.index);
    let mark = StoryMark {
        title: quest.title.clone(),
        progress,
    };
    if let Err(error) = mark.check() {
        app.record_line(format!(
            "QUEST shown_refused id={} reason={error:?}",
            quest.id
        ));
        return;
    }
    match crate::playground::apply_scene_changes(app, vec![SceneChange::Story { mark }]).await {
        Ok(_) => app.record_line(format!("QUEST shown id={} at={at}", quest.id)),
        Err(error) => app.record_line(format!(
            "QUEST shown_refused id={} status={}",
            quest.id,
            error.status.as_u16()
        )),
    }
}

/// Answers `result`, recording a refusal first as `WORLD refused verb=.. error=<key>`.
fn answer<T: Serialize>(app: &AppState, verb: &str, result: Result<T, WorldError>) -> Response {
    if let Err(error) = &result {
        app.record_line(format!("WORLD refused verb={verb} error={}", error.key()));
    }
    reply::<T, WorldError>(result)
}

async fn get_quests(State(app): State<Arc<AppState>>) -> Response {
    let home = world_directory(&app);
    let result = run_blocking(
        move || read_quests(&home).map(|quests| QuestsView { quests }),
        WorldError::Stopped,
    )
    .await;
    answer(&app, "quests", result)
}

async fn post_offer(State(app): State<Arc<AppState>>, bytes: Bytes) -> Response {
    let result = async {
        let request: QuestOffer = parse_body(&bytes)?;
        let home = world_directory(&app);
        let offered = request.quests.clone();
        let (quests, ()) = run_blocking(
            move || write_quests(&home, |records| offer(records, request.quests)),
            WorldError::Stopped,
        )
        .await?;
        for quest in &offered {
            app.record_line(format!(
                "QUEST offered id={} reward_gp={} advance_gp={} clues={}",
                quest.id,
                quest.reward_gp,
                quest.advance_gp,
                quest.clues.join(",")
            ));
        }
        Ok::<_, WorldError>(QuestsView { quests })
    }
    .await;
    answer(&app, "quest_offer", result)
}

async fn post_accept(State(app): State<Arc<AppState>>, bytes: Bytes) -> Response {
    let result = async {
        let request: QuestAccept = parse_body(&bytes)?;
        let heroes = request.heroes.clone();
        let (quest, newly, items, notes) =
            accept_and_pay(&app, &request.quest, &request.heroes).await?;
        let already: Vec<String> = heroes
            .iter()
            .filter(|hero| !newly.contains(hero))
            .cloned()
            .collect();
        if !already.is_empty() {
            app.record_line(format!(
                "QUEST already_yours id={} by={}",
                quest.id,
                already.join(",")
            ));
        }
        if !newly.is_empty() {
            app.record_line(format!(
                "QUEST accepted id={} by={} reward_gp={} advance_gp={}",
                quest.id,
                newly.join(","),
                quest.reward_gp,
                quest.advance_gp
            ));
        }
        let mut paid = Vec::new();
        for hero in &newly {
            if quest.advance_gp > 0 {
                let item = items.get(hero).cloned().unwrap_or_default();
                app.record_line(format!(
                    "QUEST paid id={} hero={hero} gp={} item={item} count={}",
                    quest.id, quest.advance_gp, quest.advance_gp
                ));
                paid.push(GoldPaid::Paid {
                    hero: hero.clone(),
                    item,
                    count: quest.advance_gp,
                });
            }
        }
        let noted = record_notes(&app, &quest, &notes, false);
        // A repeat (every hero held the quest already) redraws nothing: the mark on the screen
        // is the quest's standing now, which a repeat must not put back to its first.
        if !newly.is_empty() {
            show(&app, &quest, None).await;
        }
        Ok::<_, WorldError>(QuestAccepted {
            quest,
            already,
            paid,
            noted,
        })
    }
    .await;
    answer(&app, "quest_accept", result)
}

/// What accepting a quest came to: the quest, the heroes who took it now and the item each was
/// paid the advance into.
type Accepted = (Quest, Vec<String>, BTreeMap<String, String>, Notes);

/// What one try at accepting a quest came to.
enum StagedAcceptance {
    Done(Box<Accepted>),
    /// The heroes who are new to the quest now, one of whom has no capacity asked yet.
    NeedCapacity(Vec<String>),
}

/// Accepts the quest `id` for `heroes` and pays each new hero the advance, as ONE committed
/// change: the hero's place among those who hold the quest and the advance are one delta, so a kill
/// cannot lose the advance or pay it twice (a repeat finds the hero already holding the quest and
/// pays nothing). Capacities are asked for the new heroes read now and again under the lock, as
/// completion does.
async fn accept_and_pay(
    app: &Arc<AppState>,
    id: &str,
    heroes: &[String],
) -> Result<Accepted, WorldError> {
    let mut capacities: BTreeMap<String, df_rules::srd_equipment_prices::Weight> = BTreeMap::new();
    let mut asked: Vec<String> = heroes_not_holding(app, id, heroes)?;
    for _ in 0..COMPLETION_ROUNDS {
        for hero in &asked {
            if capacities.contains_key(hero) {
                continue;
            }
            let capacity = super::inventory::capacity_of(app, hero)
                .await
                .map_err(|error| WorldError::PayoutRefused {
                    hero: hero.clone(),
                    reason: error.key().to_owned(),
                })?;
            capacities.insert(hero.clone(), capacity);
        }
        let (reader, quest_id, taking, known) = (
            Arc::clone(app),
            id.to_owned(),
            heroes.to_vec(),
            capacities.clone(),
        );
        let staged = run_blocking(
            move || commit_acceptance(&reader, &quest_id, &taking, &known),
            WorldError::Stopped,
        )
        .await?;
        match staged {
            StagedAcceptance::Done(done) => return Ok(*done),
            StagedAcceptance::NeedCapacity(newly) => asked = newly,
        }
    }
    Err(WorldError::NotSaved {
        cause: WorldCommitError::Conflict {
            part: WorldPart::Place,
        },
    })
}

/// The heroes of `heroes` who do not hold the quest `id` yet, when it pays an advance (none are
/// asked for capacity otherwise).
fn heroes_not_holding(
    app: &Arc<AppState>,
    id: &str,
    heroes: &[String],
) -> Result<Vec<String>, WorldError> {
    let records = read_quests(&world_directory(app))?;
    let record = records
        .iter()
        .find(|record| record.quest.id == id)
        .ok_or_else(|| WorldError::UnknownQuest { id: id.to_owned() })?;
    if record.quest.advance_gp == 0 {
        return Ok(Vec::new());
    }
    Ok(heroes
        .iter()
        .filter(|hero| !record.accepted_by.contains(hero))
        .cloned()
        .collect())
}

/// Accepts and pays in one committed change, from the heroes read under the locks.
fn commit_acceptance(
    app: &Arc<AppState>,
    id: &str,
    heroes: &[String],
    known: &BTreeMap<String, df_rules::srd_equipment_prices::Weight>,
) -> Result<StagedAcceptance, WorldError> {
    let _world = super::store::WORLD_WRITES.lock();
    let _inventories = super::inventory::writing();
    let snapshot = app.world_book().snapshot();
    let before = (*snapshot.place).clone();
    let mut state = before.clone();
    let (quest, newly) = accept(&mut state.quests, id, heroes)?;
    let paying = quest.advance_gp > 0;
    if paying && newly.iter().any(|hero| !known.contains_key(hero)) {
        return Ok(StagedAcceptance::NeedCapacity(newly));
    }
    let why = format!("a reward advance from {} on {}", quest.giver, quest.title);
    let payouts: Vec<(String, u64)> = if paying {
        newly
            .iter()
            .map(|hero| (hero.clone(), quest.advance_gp))
            .collect()
    } else {
        Vec::new()
    };
    let (expect, puts, items) = plan_payouts(&snapshot, &payouts, known, &why)?;
    if state == before {
        return Ok(StagedAcceptance::Done(Box::new((
            quest,
            newly,
            items,
            Notes::default(),
        ))));
    }
    let mut delta = WorldDelta::place(before, state);
    if !puts.is_empty() {
        delta = delta.then(WorldDelta::inventories(expect, puts));
    }
    let (delta, notes) = plan_notes(&snapshot, &quest, &newly, false, delta);
    app.world_book()
        .commit(delta)
        .map_err(|cause| WorldError::NotSaved { cause })?;
    Ok(StagedAcceptance::Done(Box::new((
        quest, newly, items, notes,
    ))))
}

/// What paying each of `payouts` (hero, gold pieces) does to the inventories of `snapshot`: the
/// inventories each plan read, the ones to put and the item each was paid into. A hero who cannot
/// be paid refuses the whole.
fn plan_payouts(
    snapshot: &super::document::WorldDocument,
    payouts: &[(String, u64)],
    known: &BTreeMap<String, df_rules::srd_equipment_prices::Weight>,
    why: &str,
) -> Result<PayoutPlan, WorldError> {
    let (mut expect, mut puts, mut items) = (Vec::new(), Vec::new(), BTreeMap::new());
    for (hero, gp) in payouts {
        let refused = |reason: &str| WorldError::PayoutRefused {
            hero: hero.clone(),
            reason: reason.to_owned(),
        };
        let held = snapshot
            .inventories
            .get(hero)
            .ok_or_else(|| refused("unknown_owner"))?;
        if *gp == 0 {
            continue;
        }
        let capacity = known
            .get(hero)
            .copied()
            .ok_or_else(|| refused("no_capacity"))?;
        let (after, applied, _) = super::inventory::plan_gold(held, *gp, why, capacity)
            .map_err(|error| refused(error.key()))?;
        items.insert(
            hero.clone(),
            applied
                .first()
                .map_or_else(String::new, |applied| applied.item.clone()),
        );
        expect.push((hero.clone(), Some(held.clone())));
        puts.push(after);
    }
    Ok((expect, puts, items))
}

/// The inventories each payout read, the ones to put, and the item each hero was paid into.
type PayoutPlan = (
    Vec<(String, Option<super::inventory::Inventory>)>,
    Vec<super::inventory::Inventory>,
    BTreeMap<String, String>,
);

/// Completes the quest `id` and pays each hero who holds it their share of the reward, as ONE
/// committed change: the quest's standing and every hero's gold are one delta, so a refusal (a hero
/// who cannot carry the gold, a save the table did not take) completes nothing and pays nobody.
/// Answers the quest, its heroes, each one's share and the item each was paid into.
async fn complete_and_pay(app: &Arc<AppState>, id: &str) -> Result<Completed, WorldError> {
    // What each hero can carry is asked before the commit, for the heroes who hold the quest now;
    // the plan is made from the list of heroes read again under the lock, and a hero who joined in
    // between (not asked yet) sends it round again, so no hero of the split goes unpaid.
    let mut capacities: BTreeMap<String, df_rules::srd_equipment_prices::Weight> = BTreeMap::new();
    let mut asked = heroes_holding(app, id)?;
    for _ in 0..COMPLETION_ROUNDS {
        for hero in &asked {
            if capacities.contains_key(hero) {
                continue;
            }
            let capacity = super::inventory::capacity_of(app, hero)
                .await
                .map_err(|error| WorldError::PayoutRefused {
                    hero: hero.clone(),
                    reason: error.key().to_owned(),
                })?;
            capacities.insert(hero.clone(), capacity);
        }
        let (reader, quest_id, known) = (Arc::clone(app), id.to_owned(), capacities.clone());
        let staged = run_blocking(
            move || commit_completion(&reader, &quest_id, &known),
            WorldError::Stopped,
        )
        .await?;
        match staged {
            Staged::Done(done) => return Ok(*done),
            Staged::NeedCapacity(heroes) => asked = heroes,
        }
    }
    Err(WorldError::NotSaved {
        cause: WorldCommitError::Conflict {
            part: WorldPart::Place,
        },
    })
}

/// How many times completing a quest asks again for the capacity of heroes who joined it meanwhile.
const COMPLETION_ROUNDS: usize = 4;

/// A quest completed: the quest, its heroes, each one's share and the item each was paid into.
type Completed = (
    Quest,
    Vec<String>,
    Vec<u64>,
    BTreeMap<String, String>,
    Notes,
);

/// What one try at completing a quest came to.
enum Staged {
    Done(Box<Completed>),
    /// The heroes who hold the quest now, one of whom has no capacity asked yet.
    NeedCapacity(Vec<String>),
}

/// The heroes who hold the quest `id` now.
fn heroes_holding(app: &Arc<AppState>, id: &str) -> Result<Vec<String>, WorldError> {
    let records = read_quests(&world_directory(app))?;
    records
        .iter()
        .find(|record| record.quest.id == id)
        .map(|record| record.accepted_by.clone())
        .ok_or_else(|| WorldError::UnknownQuest { id: id.to_owned() })
}

/// Completes the quest and pays the heroes in one committed change, from the list of heroes read
/// under the locks of the quests and the inventories. A hero with no capacity in `known` is not
/// paid by guesswork: the caller is told to ask for them and come again.
fn commit_completion(
    app: &Arc<AppState>,
    id: &str,
    known: &BTreeMap<String, df_rules::srd_equipment_prices::Weight>,
) -> Result<Staged, WorldError> {
    let _world = super::store::WORLD_WRITES.lock();
    let _inventories = super::inventory::writing();
    let snapshot = app.world_book().snapshot();
    let before = (*snapshot.place).clone();
    let mut state = before.clone();
    let (quest, heroes) = complete(&mut state.quests, id)?;
    if heroes.iter().any(|hero| !known.contains_key(hero)) {
        return Ok(Staged::NeedCapacity(heroes));
    }
    let why = format!("the reward from {} for {}", quest.giver, quest.title);
    let shares: Vec<u64> = (0..heroes.len())
        .map(|position| share_of(quest.reward_gp, heroes.len(), position))
        .collect();
    let payouts: Vec<(String, u64)> = heroes.iter().cloned().zip(shares.iter().copied()).collect();
    let (expect, puts, items) = plan_payouts(&snapshot, &payouts, known, &why)?;
    let mut delta = WorldDelta::place(before, state);
    if !puts.is_empty() {
        delta = delta.then(WorldDelta::inventories(expect, puts));
    }
    let (delta, notes) = plan_notes(&snapshot, &quest, &heroes, true, delta);
    app.world_book()
        .commit(delta)
        .map_err(|cause| WorldError::NotSaved { cause })?;
    Ok(Staged::Done(Box::new((
        quest, heroes, shares, items, notes,
    ))))
}

async fn post_complete(State(app): State<Arc<AppState>>, bytes: Bytes) -> Response {
    let result = async {
        let request: QuestComplete = parse_body(&bytes)?;
        let (quest, heroes, shares, payouts, notes) =
            complete_and_pay(&app, &request.quest).await?;
        // Each hero's share past the first, who also takes what is left over.
        app.record_line(format!(
            "QUEST completed id={} by={} reward_gp={} each_gp={} remainder_to={}",
            quest.id,
            heroes.join(","),
            quest.reward_gp,
            shares.last().copied().unwrap_or(0),
            heroes.first().map_or("-", String::as_str)
        ));
        let mut paid = Vec::new();
        for (hero, gp) in heroes.iter().zip(shares) {
            app.record_line(format!(
                "QUEST paid id={} hero={hero} gp={gp} item={} count={gp}",
                quest.id,
                payouts.get(hero).map_or("", String::as_str)
            ));
            paid.push(GoldPaid::Paid {
                hero: hero.clone(),
                item: payouts.get(hero).cloned().unwrap_or_default(),
                count: gp,
            });
        }
        let noted = record_notes(&app, &quest, &notes, true);
        let progress = Progress {
            index: 1,
            total: 1,
            title: Some("Complete".to_owned()),
        };
        show(&app, &quest, Some(progress)).await;
        Ok::<_, WorldError>(QuestCompleted { quest, paid, noted })
    }
    .await;
    answer(&app, "quest_complete", result)
}

async fn post_progress(State(app): State<Arc<AppState>>, bytes: Bytes) -> Response {
    let result = async {
        let request: QuestProgress = parse_body(&bytes)?;
        if request.index == 0 || request.index > request.total || request.place.trim().is_empty() {
            return Err(invalid(format!(
                "stop {} of {} at '{}' is not a stop of the way",
                request.index, request.total, request.place
            )));
        }
        let home = world_directory(&app);
        let quests = run_blocking(move || read_quests(&home), WorldError::Stopped).await?;
        let quest = quests
            .iter()
            .rev()
            .find(|record| record.standing == QuestStanding::Accepted)
            .map(|record| record.quest.clone())
            .ok_or(WorldError::NoQuestTaken)?;
        let progress = Progress {
            index: request.index,
            total: request.total,
            title: Some(request.place.trim().to_owned()),
        };
        show(&app, &quest, Some(progress)).await;
        Ok::<_, WorldError>(QuestsView { quests })
    }
    .await;
    answer(&app, "quest_progress", result)
}

/// The quest routes.
pub(super) fn router_with(app: Arc<AppState>) -> Router {
    Router::new()
        .route(path::WORLD_QUESTS, get(get_quests))
        .route(path::WORLD_QUEST_OFFER, post(post_offer))
        .route(path::WORLD_QUEST_ACCEPT, post(post_accept))
        .route(path::WORLD_QUEST_PROGRESS, post(post_progress))
        .route(path::WORLD_QUEST_COMPLETE, post(post_complete))
        .with_state(app)
}

#[cfg(all(test, feature = "dev-surfaces"))]
mod completion_tests;
