//! Closed-schema parsing, validation, and structural coherence checks for stories, moves,
//! Pass-1 spines, authored stories, and the names judge.

use serde::Deserialize;
use serde_json::{Value, json};

use df_content::persona::PersonaSecret;
use df_content::persona::backfill::{Latitude, NarrativeGuidance};
use df_narrative::{
    CharacterBackstory, CharacterBond, EvidenceOrderEntry, PlotSteeringState, StoryBlueprintView,
    StoryEncounter, StoryGenre, StorySurprise, validate_story_coherence,
};

use crate::persona::story_clues::Findings;
use crate::persona::story_present::Company;
use crate::persona::story_way::parse_ways;
use crate::persona::world_experience::WorldExperienceState;

use super::types::{
    HIDDEN_PARTS, PARTS, ROOM, Story, StoryBeat, StoryCharacter, StoryError, StoryEvidence,
    StoryMove, StoryScene, malformed,
};

/// An id of lowercase letters, digits and '_', starting with a letter.
pub(in crate::persona) fn plain_id(id: &str) -> bool {
    id.chars()
        .next()
        .is_some_and(|first| first.is_ascii_lowercase())
        && id
            .chars()
            .all(|char| char.is_ascii_lowercase() || char.is_ascii_digit() || char == '_')
}

/// Whether `scenes` is non-empty and contains distinct plain ids.
pub(super) fn distinct_plain_scenes(scenes: &[String]) -> bool {
    !scenes.is_empty()
        && scenes
            .iter()
            .enumerate()
            .all(|(at, id)| plain_id(id) && !scenes[..at].contains(id))
}

/// A non-empty text. No length is refused: a dev tool takes the answer whole.
pub(in crate::persona) fn text_of(value: &Value, key: &str) -> Result<String, StoryError> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| malformed(format!("'{key}' is not a text")))
}

/// A text that may be left out (absent or null: empty); when given it is a text with something
/// in it, as [`text_of`] has it.
fn optional_text_of(value: &Value, key: &str) -> Result<String, StoryError> {
    match value.get(key) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(_) => text_of(value, key),
    }
}

/// A true or false.
pub(in crate::persona) fn flag_of(value: &Value, key: &str) -> Result<bool, StoryError> {
    value
        .get(key)
        .and_then(Value::as_bool)
        .ok_or_else(|| malformed(format!("'{key}' is not true or false")))
}

fn texts_of(value: &Value, key: &str) -> Result<Vec<String>, StoryError> {
    let listed = value
        .get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| malformed(format!("'{key}' is not a list")))?;
    listed
        .iter()
        .map(|entry| {
            entry
                .as_str()
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_owned)
                .ok_or_else(|| malformed(format!("an entry of '{key}' is not a text")))
        })
        .collect()
}

/// A non-empty list; no count is refused.
fn list_of<'a>(value: &'a Value, key: &str) -> Result<&'a Vec<Value>, StoryError> {
    value
        .get(key)
        .and_then(Value::as_array)
        .filter(|listed| !listed.is_empty())
        .ok_or_else(|| malformed(format!("'{key}' is not a list with something in it")))
}

/// Validates a character's id, `new` flag against `cast`/`others`, hidden-part rule, and `part`
/// in exact schema validation order.
fn read_character_header(
    listed: &Value,
    already_seen: impl FnOnce(&str) -> bool,
    cast: &[String],
    others: &[String],
    new_error: &str,
) -> Result<(String, bool, String), StoryError> {
    let id = text_of(listed, "id")?;
    if !plain_id(&id) || already_seen(&id) {
        return Err(malformed(format!(
            "character id '{id}' is not a new plain id"
        )));
    }
    let new = listed
        .get("new")
        .and_then(Value::as_bool)
        .ok_or_else(|| malformed(new_error))?;
    if new && id.split('_').any(|word| HIDDEN_PARTS.contains(&word)) {
        return Err(malformed(format!(
            "'{id}' names a part its character hides; an id is shown to whoever learns them"
        )));
    }
    // A character of the cast, or anyone else who has a persona, is never new; a new one
    // is neither.
    if new == (cast.iter().any(|c| c == &id) || others.iter().any(|o| o == &id)) {
        return Err(malformed(format!(
            "'{id}' is marked new={new} against the cast"
        )));
    }
    let part = text_of(listed, "part")?;
    if !PARTS.contains(&part.as_str()) {
        return Err(malformed(format!("'{part}' is not a part")));
    }
    Ok((id, new, part))
}

/// Deserializes a character's `secrets` list and checks each secret id is a plain id.
fn parse_secrets_for(listed: &Value, id: &str) -> Result<Vec<PersonaSecret>, StoryError> {
    let secrets = listed
        .get("secrets")
        .and_then(Value::as_array)
        .ok_or_else(|| malformed("a character's 'secrets' is not a list"))?
        .iter()
        .map(|secret| {
            PersonaSecret::deserialize(secret)
                .map_err(|error| malformed(format!("a secret of '{id}': {error}")))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if let Some(bad) = secrets.iter().find(|secret| !plain_id(&secret.id)) {
        return Err(malformed(format!(
            "secret id '{}' is not a plain id",
            bad.id
        )));
    }
    Ok(secrets)
}

/// A beat's lead and moves from `listed`, each naming a character of `story` (by `known`).
fn read_moves(
    listed: &Value,
    known: &dyn Fn(&str) -> bool,
) -> Result<(String, Vec<StoryMove>), StoryError> {
    let leads = text_of(listed, "leads")?;
    if !known(&leads) {
        return Err(malformed(format!(
            "a beat is led by '{leads}', no character"
        )));
    }
    let mut moves = Vec::new();
    for listed in list_of(listed, "moves")? {
        let speaker = text_of(listed, "speaker")?;
        if !known(&speaker) {
            return Err(malformed(format!("a move by '{speaker}', no character")));
        }
        let to = text_of(listed, "to")?;
        if to != ROOM && !known(&to) {
            return Err(malformed(format!("a move put to '{to}', no character")));
        }
        if to == speaker {
            return Err(malformed(format!("'{speaker}' puts a move to themself")));
        }
        moves.push(StoryMove {
            speaker,
            to,
            goal: text_of(listed, "goal")?,
        });
    }
    Ok((leads, moves))
}

/// `stored` with the beats of `scene` taken from `played`, and the up-close look of each piece of
/// evidence on show in them.
pub(in crate::persona) fn with_scene_moves(
    mut stored: Story,
    played: &Story,
    scene: &str,
) -> Story {
    for beat in stored.beats.iter_mut().filter(|beat| beat.scene == scene) {
        if let Some(new) = played.beats.iter().find(|new| new.id == beat.id) {
            *beat = new.clone();
        }
    }
    let shown: Vec<&String> = played
        .beats
        .iter()
        .filter(|beat| beat.scene == scene)
        .flat_map(|beat| &beat.exhibits)
        .collect();
    for piece in stored
        .evidence
        .iter_mut()
        .filter(|piece| shown.contains(&&piece.id))
    {
        if let Some(new) = played.evidence.iter().find(|new| new.id == piece.id) {
            piece.up_close = new.up_close.clone();
        }
    }
    stored
}

/// `story` with the moves of `scene` read from a moves answer: every beat of the scene, and only
/// those, gets its lead and moves.
pub(in crate::persona) fn parse_moves(
    answer: &Value,
    story: &Story,
    (scene, present): (&str, &[String]),
) -> Result<Story, StoryError> {
    // Only who is there makes a move, is put one or leads a beat.
    let known = |id: &str| {
        present.iter().any(|here| here == id) && story.characters.iter().any(|seen| seen.id == id)
    };
    let mut updated = story.clone();
    let mut given = Vec::new();
    for listed in list_of(answer, "beats")? {
        let id = text_of(listed, "id")?;
        let Story {
            beats, evidence, ..
        } = &mut updated;
        let Some(beat) = beats
            .iter_mut()
            .find(|beat| beat.id == id && beat.scene == scene)
        else {
            return Err(malformed(format!("'{id}' is no beat of the {scene}")));
        };
        let (leads, moves) = read_moves(listed, &known)?;
        beat.leads = leads;
        beat.moves = moves;
        beat.exhibits.clear();
        // A beat may show nothing, so an empty list is an answer here.
        let exhibits = listed
            .get("exhibits")
            .and_then(Value::as_array)
            .ok_or_else(|| malformed("'exhibits' is not a list".to_owned()))?;
        for shown in exhibits {
            let piece = text_of(shown, "id")?;
            let Some(shown_piece) = evidence.iter_mut().find(|seen| seen.id == piece) else {
                return Err(malformed(format!("'{piece}' is no piece of evidence")));
            };
            shown_piece.up_close = text_of(shown, "up_close")?;
            beat.exhibits.push(piece);
        }
        given.push(id);
    }
    if let Some(missing) = story
        .beats
        .iter()
        .find(|beat| beat.scene == scene && !given.contains(&beat.id))
    {
        return Err(malformed(format!("the beat '{}' has no moves", missing.id)));
    }
    // Everyone there is played: each present character makes a move of their own (run 73's
    // first plot of a scene had five moves and left most of those present silent).
    let spoken = |id: &String| {
        updated
            .beats
            .iter()
            .filter(|beat| beat.scene == scene)
            .flat_map(|beat| &beat.moves)
            .any(|step| &step.speaker == id)
    };
    if let Some(silent) = present.iter().find(|id| known(id) && !spoken(id)) {
        return Err(malformed(format!(
            "'{silent}' is in the {scene} but makes no move of their own"
        )));
    }
    Ok(updated)
}

/// Validates a model's answer against [`story_schema`] for a story whose existing characters are
/// `cast`, where `others` are the ids of the other stored personas, who may be cast too (never
/// as new: a new character's persona would be kept instead of written); anything outside it is
/// refused, never repaired.
pub(in crate::persona) fn parse_story(
    answer: &Value,
    (cast, others): (&[String], &[String]),
    scenes: &[String],
) -> Result<Story, StoryError> {
    let title = text_of(answer, "title")?;
    let mut characters: Vec<StoryCharacter> = Vec::new();
    for listed in list_of(answer, "characters")? {
        let (id, new, part) = read_character_header(
            listed,
            |id| characters.iter().any(|seen| seen.id == id),
            cast,
            others,
            "a character's 'new' is not true or false",
        )?;
        let guidance = listed
            .get("guidance")
            .ok_or_else(|| malformed("a character has no guidance"))?;
        let secrets = parse_secrets_for(listed, &id)?;
        let backstory = match listed.get("backstory") {
            None | Some(Value::Null) => CharacterBackstory::default(),
            Some(value) => CharacterBackstory::deserialize(value)
                .map_err(|error| malformed(format!("backstory of '{id}': {error}")))?,
        };
        characters.push(StoryCharacter {
            name: text_of(listed, "name")?,
            new,
            part,
            role: text_of(listed, "role")?,
            look: optional_text_of(listed, "look")?,
            guidance: NarrativeGuidance {
                arc: Some(title.clone()),
                phase: Some(text_of(guidance, "phase")?),
                beat: Some(text_of(guidance, "beat")?),
                hooks: texts_of(guidance, "hooks")?,
                threads: texts_of(guidance, "threads")?,
                must_establish: texts_of(guidance, "must_establish")?,
                must_avoid: texts_of(guidance, "must_avoid")?,
                tone: Some(text_of(guidance, "tone")?),
                latitude: Latitude::Guided,
                note: Some(text_of(guidance, "note")?),
            },
            backstory,
            secrets,
            id,
        });
    }
    if let Some(missing) = cast
        .iter()
        .find(|id| !characters.iter().any(|seen| seen.id == **id))
    {
        return Err(malformed(format!("the cast's '{missing}' takes no part")));
    }
    let known = |id: &str| characters.iter().any(|seen| seen.id == id);
    // Someone of the town may know a secret without a part in the story.
    if let Some(stranger) = characters
        .iter()
        .flat_map(|character| &character.secrets)
        .flat_map(|secret| &secret.known_by)
        .find(|id| !known(id) && !others.contains(id))
    {
        return Err(malformed(format!(
            "a secret is known by '{stranger}', nobody of the story or the town"
        )));
    }
    let mut listed_scenes = Vec::new();
    for listed in list_of(answer, "scenes")? {
        let id = text_of(listed, "id")?;
        if !scenes.contains(&id) || listed_scenes.iter().any(|seen: &StoryScene| seen.id == id) {
            return Err(malformed(format!("'{id}' is not one of the scenes, once")));
        }
        listed_scenes.push(StoryScene {
            id,
            place: text_of(listed, "place")?,
            dressing: texts_of(listed, "dressing")?,
            danger: text_of(listed, "danger")?,
            music: text_of(listed, "music")?,
        });
    }
    // The scenes as they were asked for, in their order.
    let mut story_scenes = Vec::new();
    for id in scenes {
        let Some(at) = listed_scenes.iter().position(|seen| &seen.id == id) else {
            return Err(malformed(format!("the {id} scene is not described")));
        };
        story_scenes.push(listed_scenes.remove(at));
    }
    let culprit = text_of(answer, "culprit")?;
    if !known(&culprit) {
        return Err(malformed(format!(
            "the culprit '{culprit}' is not a character"
        )));
    }
    let mut evidence = Vec::new();
    for listed in list_of(answer, "evidence")? {
        let planted_by = text_of(listed, "planted_by")?;
        if !known(&planted_by) {
            return Err(malformed(format!(
                "evidence planted by '{planted_by}', no character"
            )));
        }
        evidence.push(StoryEvidence {
            id: text_of(listed, "id")?,
            what: text_of(listed, "what")?,
            planted_by,
            flaw: text_of(listed, "flaw")?,
            up_close: text_of(listed, "up_close")?,
            needs: texts_of(listed, "needs")?,
        });
    }
    check_needs(&evidence)?;
    let mut beats = Vec::new();
    for listed in list_of(answer, "beats")? {
        let scene = text_of(listed, "scene")?;
        if !scenes.contains(&scene) {
            return Err(malformed(format!("'{scene}' is not a scene")));
        }
        // What is on show at the place, so a careful look finds it (run 96: no beat had its
        // evidence, so a close look at the shifted marker found nothing).
        let exhibits = texts_of(listed, "exhibits")?;
        if let Some(unknown) = exhibits.iter().find(|shown| {
            !evidence
                .iter()
                .any(|piece: &StoryEvidence| &&piece.id == shown)
        }) {
            return Err(malformed(format!("'{unknown}' is not a piece of evidence")));
        }
        // A beat is plotted without moves: they are played (`story next`) or scripted later.
        beats.push(StoryBeat {
            id: text_of(listed, "id")?,
            scene,
            happens: text_of(listed, "happens")?,
            turns_on: text_of(listed, "turns_on")?,
            leads: String::new(),
            moves: Vec::new(),
            exhibits,
        });
    }
    if let Some(scene) = scenes
        .iter()
        .find(|scene| !beats.iter().any(|beat| &beat.scene == *scene))
    {
        return Err(malformed(format!("the {scene} scene has no beat")));
    }
    let genre = match answer.get("genre") {
        None | Some(Value::Null) => StoryGenre::default(),
        Some(value) => {
            let key = value
                .as_str()
                .ok_or_else(|| malformed("'genre' is not a text"))?;
            StoryGenre::from_key(key)
                .ok_or_else(|| malformed(format!("'{key}' is not a story genre")))?
        }
    };
    let closing_questions = match answer.get("closing_questions") {
        None | Some(Value::Null) => Vec::new(),
        Some(_) => texts_of(answer, "closing_questions")?,
    };
    let bonds = match answer.get("bonds") {
        None | Some(Value::Null) => Vec::new(),
        Some(value) => Vec::<CharacterBond>::deserialize(value)
            .map_err(|error| malformed(format!("'bonds': {error}")))?,
    };
    let encounters = match answer.get("encounters") {
        None | Some(Value::Null) => Vec::new(),
        Some(value) => Vec::<StoryEncounter>::deserialize(value)
            .map_err(|error| malformed(format!("'encounters': {error}")))?,
    };
    let surprises = match answer.get("surprises") {
        None | Some(Value::Null) => Vec::new(),
        Some(value) => Vec::<StorySurprise>::deserialize(value)
            .map_err(|error| malformed(format!("'surprises': {error}")))?,
    };
    let evidence_ids: Vec<String> = evidence.iter().map(|piece| piece.id.clone()).collect();
    let story = Story {
        genre,
        title,
        hook: text_of(answer, "hook")?,
        truth: text_of(answer, "truth")?,
        culprit,
        motive: text_of(answer, "motive")?,
        closing_questions,
        scenes: story_scenes,
        characters,
        bonds,
        evidence,
        beats,
        encounters,
        surprises,
        ways: parse_ways(answer, scenes, &evidence_ids)?,
        items: Vec::new(),
        narration: Vec::new(),
        struck: Vec::new(),
        served: Vec::new(),
        revealable: None,
        findings: Findings::default(),
        phase: None,
        company: Company::default(),
        steering: PlotSteeringState::default(),
        world_experience: WorldExperienceState::default(),
    };
    check_story_coherence(&story)?;
    Ok(story)
}

/// Validates structural coherence of `story` via `df_narrative::validate_story_coherence`
/// (cast bonds, encounters, foreshadowed surprises, and evidence scene-order/acyclicity).
pub(crate) fn check_story_coherence(story: &Story) -> Result<(), StoryError> {
    let character_ids: Vec<&str> = story
        .characters
        .iter()
        .map(|character| character.id.as_str())
        .collect();
    let scene_ids: Vec<&str> = story.scenes.iter().map(|scene| scene.id.as_str()).collect();
    let way_stage_ids: Vec<&str> = story
        .ways
        .iter()
        .flat_map(|way| way.stages.iter().map(|stage| stage.id.as_str()))
        .collect();
    let first_scene_for = |evidence_id: &str| -> Option<&str> {
        story
            .scenes
            .iter()
            .find(|scene| {
                story.beats.iter().any(|beat| {
                    beat.scene == scene.id && beat.exhibits.iter().any(|e| e == evidence_id)
                })
            })
            .map(|scene| scene.id.as_str())
    };
    let evidence_entries: Vec<EvidenceOrderEntry<'_>> = story
        .evidence
        .iter()
        .map(|piece| EvidenceOrderEntry {
            id: piece.id.as_str(),
            first_scene: first_scene_for(&piece.id),
            needs: &piece.needs,
        })
        .collect();
    let view = StoryBlueprintView {
        character_ids: &character_ids,
        scene_ids: &scene_ids,
        way_stage_ids: &way_stage_ids,
        evidence: &evidence_entries,
        bonds: &story.bonds,
        encounters: &story.encounters,
        surprises: &story.surprises,
    };
    if let Err(issues) = validate_story_coherence(&view) {
        let summary = issues
            .into_iter()
            .map(|issue| issue.to_string())
            .collect::<Vec<_>>()
            .join("; ");
        return Err(malformed(format!(
            "story coherence check failed: {summary}"
        )));
    }
    Ok(())
}

/// Refuses needs that name no other piece of evidence, or that go round so that no piece of
/// the circle could ever be worked out.
fn check_needs(evidence: &[StoryEvidence]) -> Result<(), StoryError> {
    for piece in evidence {
        if let Some(unknown) = piece.needs.iter().find(|needed| {
            **needed == piece.id || !evidence.iter().any(|other| &other.id == *needed)
        }) {
            return Err(malformed(format!(
                "{} needs '{unknown}', which is no other piece of evidence",
                piece.id
            )));
        }
    }
    // Work out every piece whose needs are worked out, until none is left or none can be.
    let mut worked: Vec<&str> = Vec::new();
    while worked.len() < evidence.len() {
        let before = worked.len();
        for piece in evidence {
            if !worked.contains(&piece.id.as_str())
                && piece
                    .needs
                    .iter()
                    .all(|needed| worked.contains(&needed.as_str()))
            {
                worked.push(&piece.id);
            }
        }
        if worked.len() == before {
            return Err(malformed(
                "the needs of the evidence go round in a circle, so none of it can be worked out",
            ));
        }
    }
    Ok(())
}

/// Validates a Pass-1 (`story_spine`) answer before Pass 2 runs: non-empty `hook`/`truth`/`motive`,
/// valid character ids/parts/seated constraints, `secrets` (`plain_id`, non-empty `text` and
/// `reveal_conditions`, every `known_by` in Pass-1 `characters`), valid `culprit`, and coherent
/// `bonds`.
pub(super) fn check_spine_answer(
    answer: &Value,
    cast: &[String],
    taken: &[String],
    seated: bool,
) -> Result<Value, StoryError> {
    let _ = text_of(answer, "hook")?;
    let _ = text_of(answer, "truth")?;
    let _ = text_of(answer, "motive")?;

    let mut character_ids: Vec<String> = Vec::new();
    let mut character_secrets: Vec<(String, Vec<PersonaSecret>)> = Vec::new();
    for listed in list_of(answer, "characters")? {
        let (id, _new, part) = read_character_header(
            listed,
            |id| character_ids.iter().any(|seen| seen == id),
            cast,
            taken,
            "'new' is not true or false",
        )?;
        if seated && part == crate::persona::story_next::PLAYER {
            return Err(malformed(format!(
                "'{id}' is written in the player part at a seated table"
            )));
        }
        let secrets = parse_secrets_for(listed, &id)?;
        for secret in &secrets {
            if secret.text.trim().is_empty() {
                return Err(malformed(format!(
                    "secret '{}' of '{id}' has empty text",
                    secret.id
                )));
            }
            if secret.reveal_conditions.is_empty()
                || secret
                    .reveal_conditions
                    .iter()
                    .any(|condition| condition.trim().is_empty())
            {
                return Err(malformed(format!(
                    "secret '{}' of '{id}' must include non-empty reveal_conditions",
                    secret.id
                )));
            }
        }
        character_secrets.push((id.clone(), secrets));
        character_ids.push(id);
    }
    let culprit = text_of(answer, "culprit")?;
    if !character_ids.contains(&culprit) {
        return Err(malformed(format!("culprit '{culprit}' is no character")));
    }
    for (holder, secrets) in &character_secrets {
        for secret in secrets {
            if let Some(stranger) = secret
                .known_by
                .iter()
                .find(|known_id| !character_ids.contains(known_id))
            {
                return Err(malformed(format!(
                    "secret '{}' of '{holder}' is known_by '{stranger}', not in Pass-1 characters",
                    secret.id
                )));
            }
        }
    }
    let bonds = match answer.get("bonds") {
        None | Some(Value::Null) => Vec::new(),
        Some(value) => Vec::<CharacterBond>::deserialize(value)
            .map_err(|error| malformed(format!("'bonds': {error}")))?,
    };
    let char_refs: Vec<&str> = character_ids.iter().map(String::as_str).collect();
    let view = StoryBlueprintView {
        character_ids: &char_refs,
        scene_ids: &[],
        way_stage_ids: &[],
        evidence: &[],
        bonds: &bonds,
        encounters: &[],
        surprises: &[],
    };
    if let Err(issues) = validate_story_coherence(&view) {
        let summary = issues
            .into_iter()
            .map(|issue| issue.to_string())
            .collect::<Vec<_>>()
            .join("; ");
        return Err(malformed(format!(
            "spine coherence check failed: {summary}"
        )));
    }
    Ok(answer.clone())
}

/// Resolve the supplied cast against known personas before validating all authored scenes,
/// including the way stages that carry extra authoring fields absent from a saved story.
pub(super) fn parse_authored(mut answer: Value, taken: &[String]) -> Result<Story, StoryError> {
    if let Some(characters) = answer.get_mut("characters").and_then(Value::as_array_mut) {
        for character in characters {
            let character = character
                .as_object_mut()
                .ok_or_else(|| malformed("a character is not an object"))?;
            let new = character
                .get("id")
                .and_then(Value::as_str)
                .is_some_and(|id| !taken.iter().any(|kept| kept == id));
            character.insert("new".to_owned(), json!(new));
        }
    }
    let scenes: Vec<String> = answer
        .get("scenes")
        .and_then(Value::as_array)
        .map(|scenes| {
            scenes
                .iter()
                .filter_map(|scene| scene.get("id").and_then(Value::as_str))
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    if !distinct_plain_scenes(&scenes) {
        return Err(StoryError::BadScenes);
    }
    parse_story(&answer, (&[], taken), &scenes)
}

/// The names judge's answer: each listed text by its index (below `count`) and the name it uses.
pub(in crate::persona) fn read_names(
    answer: &Value,
    count: usize,
) -> Result<Vec<(usize, String)>, StoryError> {
    let listed = answer
        .get("naming")
        .and_then(Value::as_array)
        .ok_or_else(|| malformed("'naming' is not a list".to_owned()))?;
    let mut named = Vec::new();
    for entry in listed {
        let index = entry
            .get("index")
            .and_then(Value::as_u64)
            .and_then(|index| usize::try_from(index).ok())
            .filter(|index| *index < count)
            .ok_or_else(|| malformed("a naming index is no text".to_owned()))?;
        named.push((index, text_of(entry, "name")?));
    }
    Ok(named)
}
