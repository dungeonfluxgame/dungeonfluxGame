//! The live emotional state of each persona (`planning/persona-emotion.md`): what it feels, what it
//! attends to and how it stands toward the others. The host keeps it, per persona, in the world
//! document of the campaign (`world::document`), which the commit protocol checkpoints with the
//! table, so two campaigns never share a state; it is read from the last committed snapshot on
//! every call and changed whole or not at all. A persona with no state starts at its
//! temperament's rest.
//!
//! Seam of the line pipeline: `load_state` puts the state in a line's facts and `apply_appraisal`
//! takes the model's appraisal of what was said into it. Neither blocks a line: a state or an
//! emotion file that does not read is recorded as `PERSONA state_unavailable id=.. error=<key>`
//! and the line goes on with the built-in list and a state at rest. The rules are
//! `df_content::persona::emotion_logic`; this file only keeps the states.

use df_content::persona::{
    Appraisal, EmotionConfig, EmotionalTrigger, Persona, PersonaId, PersonaState, Temperament,
    fresh_state, set_known_name,
};

use super::emotions::{EmotionError, load_emotions};
use super::storage::{persona_directory, read_persona};
use crate::blocking::WriteLock;
use crate::state::AppState;
use crate::world::book::WorldBook;
use crate::world::document::WorldDelta;

pub(crate) use df_content::persona::state_triggers;

/// Held around every read-then-write of a state, so two appraisals never lose one another.
static STATE_WRITES: WriteLock = WriteLock::new();

/// The world the live states are kept in.
pub(super) fn state_book(app: &AppState) -> WorldBook {
    app.world_book().clone()
}

/// The stored state of `id`, or none when it has no state.
pub(super) fn read_state(book: &WorldBook, id: &str) -> Result<Option<PersonaState>, EmotionError> {
    Ok(book.snapshot().personas.get(id).cloned())
}

/// Keeps `state` as the state of its persona, whole or not at all.
pub(super) fn write_state(book: &WorldBook, state: &PersonaState) -> Result<(), EmotionError> {
    let before = book.snapshot().personas.get(&state.id).cloned();
    keep_state(book, &state.id, before, Some(state.clone()))
}

/// Removes the state of `id`; the state is then the persona's rest again.
pub(super) fn remove_state(book: &WorldBook, id: &str) -> Result<(), EmotionError> {
    let before = book.snapshot().personas.get(id).cloned();
    keep_state(book, id, before, None)
}

fn keep_state(
    book: &WorldBook,
    id: &str,
    before: Option<PersonaState>,
    after: Option<PersonaState>,
) -> Result<(), EmotionError> {
    if before == after {
        return Ok(());
    }
    book.commit(WorldDelta::persona(id, before, after))
        .map_err(|cause| EmotionError::StateNotSaved {
            id: id.to_owned(),
            cause,
        })
}

/// The temperament of the stored persona `id`; a persona with none, or none stored, rests flat.
/// A persona file that does not read is the error of its id.
pub(super) fn temperament_of(app: &AppState, id: &str) -> Result<Temperament, EmotionError> {
    let Ok(id) = PersonaId::new(id) else {
        return Ok(Temperament::default());
    };
    Ok(read_persona(&persona_directory(app), &id)?
        .map(|persona| persona.temperament().clone())
        .unwrap_or_default())
}

/// The state of `id` now: the stored one, or a fresh one at the temperament's rest.
pub(super) fn current_state(
    book: &WorldBook,
    id: &str,
    config: &EmotionConfig,
    temperament: &Temperament,
) -> Result<PersonaState, EmotionError> {
    Ok(read_state(book, id)?.unwrap_or_else(|| fresh_state(id, config, temperament)))
}

/// Records that the emotional layer fell back for `id`.
fn record_unavailable(app: &AppState, id: &str, error: &EmotionError) {
    app.record_line(format!(
        "PERSONA state_unavailable id={id} error={}",
        error.key()
    ));
}

/// The state of `id`, or a fresh one at the persona's rest when it has none.
pub(crate) fn load_state(app: &AppState, id: &str) -> PersonaState {
    let loaded = load_emotions(app).and_then(|config| {
        let temperament = temperament_of(app, id)?;
        current_state(&state_book(app), id, &config, &temperament)
    });
    loaded.unwrap_or_else(|error| {
        record_unavailable(app, id, &error);
        fresh_state(id, &EmotionConfig::default(), &Temperament::default())
    })
}

/// Takes `appraisal` into the state of `persona`: validates the emotions against the emotion list,
/// scales each change by the temperament, fades the rest toward the baseline, derives the mood and
/// keeps the result. Answers the new state.
pub(crate) fn apply_appraisal(
    app: &AppState,
    persona: &Persona,
    appraisal: &Appraisal,
) -> PersonaState {
    let id = persona.id().as_str();
    let config = load_emotions(app).unwrap_or_else(|error| {
        record_unavailable(app, id, &error);
        EmotionConfig::default()
    });
    let book = state_book(app);
    let _writing = STATE_WRITES.lock();
    let before = current_state(&book, id, &config, persona.temperament()).unwrap_or_else(|error| {
        record_unavailable(app, id, &error);
        fresh_state(id, &config, persona.temperament())
    });
    let (after, dropped) =
        df_content::persona::apply_appraisal(&config, persona.temperament(), &before, appraisal);
    if let Err(error) = write_state(&book, &after) {
        record_unavailable(app, id, &error);
    }
    app.record_line(format!(
        concat!(
            "PERSONA state_applied id={} turn={} mood_valence={} mood_arousal={} ",
            "dropped_emotions={} dropped_relationships={} dropped_noticed={} deltas={} toward={} ",
            "rapport_delta={}"
        ),
        id,
        after.turn,
        after.mood.valence,
        after.mood.arousal,
        dropped.emotions,
        dropped.relationships,
        dropped.noticed,
        delta_list(appraisal),
        appraisal.toward.as_deref().unwrap_or("-"),
        appraisal
            .rapport_delta
            .map_or_else(|| "-".to_owned(), |delta| delta.to_string()),
    ));
    after
}

/// Adds `ids` to the names `persona` knows, under the write lock, each once, and records it. A
/// state that cannot be written is recorded, never fatal: the line is still said.
pub(crate) fn learn_names(app: &AppState, persona: &Persona, ids: &[String]) {
    if ids.is_empty() {
        return;
    }
    let id = persona.id().as_str();
    let config = load_emotions(app).unwrap_or_else(|error| {
        record_unavailable(app, id, &error);
        EmotionConfig::default()
    });
    let learned = ids.to_vec();
    let changed = change_state(
        &state_book(app),
        id,
        &config,
        persona.temperament(),
        |state| {
            // A name that cannot be kept (not a character, the character itself, or the list is
            // full) is left out; the line is still said.
            for name in &learned {
                set_known_name(state, name, true);
            }
            Ok(())
        },
    );
    match changed {
        Ok(_) => app.record_line(format!(
            "PERSONA names_learned id={id} learned={}",
            ids.join(",")
        )),
        Err(error) => record_unavailable(app, id, &error),
    }
}

/// The emotional triggers of `persona` whose state condition `appraisal` makes start to hold:
/// below their level now and at or above it once the appraisal is taken in. A preview only;
/// nothing is kept.
pub(crate) fn crossing_triggers<'a>(
    app: &AppState,
    persona: &'a Persona,
    appraisal: &Appraisal,
) -> Vec<&'a EmotionalTrigger> {
    let id = persona.id().as_str();
    let config = load_emotions(app).unwrap_or_else(|error| {
        record_unavailable(app, id, &error);
        EmotionConfig::default()
    });
    let before = load_state(app, id);
    let (after, _) =
        df_content::persona::apply_appraisal(&config, persona.temperament(), &before, appraisal);
    let held = state_triggers(persona, &before);
    state_triggers(persona, &after)
        .into_iter()
        .filter(|trigger| !held.iter().any(|seen| seen.id == trigger.id))
        .collect()
}

/// Replaces the state of `id` with the one `change` makes of it, under the write lock, and answers
/// it. The one place the dev routes change a state by hand.
pub(super) fn change_state(
    book: &WorldBook,
    id: &str,
    config: &EmotionConfig,
    temperament: &Temperament,
    change: impl FnOnce(&mut PersonaState) -> Result<(), EmotionError>,
) -> Result<PersonaState, EmotionError> {
    let _writing = STATE_WRITES.lock();
    let mut state = current_state(book, id, config, temperament)?;
    change(&mut state)?;
    write_state(book, &state)?;
    Ok(state)
}

/// Removes the state file of `id` under the write lock.
pub(super) fn reset_state(book: &WorldBook, id: &str) -> Result<(), EmotionError> {
    let _writing = STATE_WRITES.lock();
    remove_state(book, id)
}

/// The emotion changes of `appraisal` as the audit line writes them: `joy:+4,trust:+2`, or `-`.
fn delta_list(appraisal: &Appraisal) -> String {
    if appraisal.emotions.is_empty() {
        return "-".to_owned();
    }
    appraisal
        .emotions
        .iter()
        .map(|change| format!("{}:{:+}", change.emotion, change.delta))
        .collect::<Vec<_>>()
        .join(",")
}
