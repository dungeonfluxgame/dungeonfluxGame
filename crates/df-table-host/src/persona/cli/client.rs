//! HTTP client helpers for persona CRUD, generation, dialogue, backfill, and emotion-state routes.

use std::path::Path;
use std::time::Instant;

use serde::Deserialize;

use df_content::persona::backfill::{Gap, NarrativeGuidance};
use df_content::persona::{Persona, PersonaEdit, PersonaId, PublicPersona};

use super::command::GenerateTarget;
use crate::dev::{DevError, ReplyError, read_text_file};
use crate::dev_client::{self, get_json, post_json};
use crate::dev_http::{DevReply, parse_body};
use crate::persona::emotion_routes::path as emotion_path;
use crate::persona::emotions::EmotionError;
use crate::persona::format::{
    format_answered, format_backfilled, format_backfills, format_covered, format_generation,
    format_owner, format_public, format_spoken, format_voice_generated,
};
use crate::persona::options::{Asking, GuidanceArgs};
use crate::persona::request::{
    Answered, AskRequest, Audience, BackfillRecord, BackfillRequest, Backfilled, CastOutcome,
    CastRow, CoverageRequest, Covered, EditRequest, Edited, GenerateCastRequest, GenerateRequest,
    Generation, PersonaError, PersonaRemoved, PersonaReply, PersonaStored, RemoveRequest,
    SayRequest, Spoken, VoiceRequest,
};
use crate::persona::routes::{NarrateLine, Narrated, path};
use crate::persona::state_view::{
    SetEmotionRequest, SetKnownRequest, SetRapportRequest, StateTarget, StateView,
    TemperamentRequest, format_state,
};
use crate::speech::format_voiced;

/// The file `persona edit` reads.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct EditFile {
    edits: Vec<PersonaEdit>,
}

/// A refusal found by the command line itself, as the failure a route's refusal would be.
fn refused(error: PersonaError) -> DevError {
    DevError::Rejected {
        message: error.to_string(),
        error: ReplyError::Persona(error),
    }
}

/// The value of a persona reply, or its refusal (the typed `PersonaError`) as the command's
/// failure.
pub(in crate::persona) fn reply_value<T>(reply: PersonaReply<T>) -> Result<T, DevError> {
    dev_client::reply_value(reply)
}

/// The value of an emotion route's reply, or its refusal (the typed `EmotionError`) as the
/// command's failure.
fn emotion_value<T>(reply: DevReply<T, EmotionError>) -> Result<T, DevError> {
    dev_client::reply_value(reply)
}

/// The address of one persona's view for `audience`.
fn show_path(id: &PersonaId, audience: Audience) -> String {
    format!(
        "{}?audience={}",
        path::PERSONA_ONE.replace("{id}", id.as_str()),
        audience.key()
    )
}

/// The persona in the JSON `text`, which must be the persona `id`.
fn persona_of_file(id: &PersonaId, text: &str) -> Result<Persona, PersonaError> {
    let persona: Persona = parse_body(text.as_bytes())?;
    if persona.id() == id {
        Ok(persona)
    } else {
        Err(PersonaError::IdMismatch {
            expected: id.to_string(),
            found: persona.id().to_string(),
        })
    }
}

pub(super) async fn write_file(port: u16, id: &PersonaId, file: &Path) -> Result<String, DevError> {
    let text = read_text_file(file).await?;
    let persona = persona_of_file(id, &text).map_err(refused)?;
    let stored: PersonaStored = reply_value(post_json(port, path::PERSONA, &persona).await?)?;
    Ok(format!(
        "ok {} {}: {}, {}",
        if stored.replaced {
            "replaced"
        } else {
            "created"
        },
        stored.persona.id,
        stored.persona.display_name,
        stored.persona.job
    ))
}

/// Sends `edits` to the edit route and tells what came of them.
pub(in crate::persona) async fn send_edits(
    port: u16,
    id: &PersonaId,
    edits: Vec<PersonaEdit>,
) -> Result<String, DevError> {
    let count = edits.len();
    let request = EditRequest {
        id: id.to_string(),
        edits,
    };
    let edited: Edited = reply_value(post_json(port, path::PERSONA_EDIT, &request).await?)?;
    Ok(format!(
        "ok edited {id} ({count} edit{}, {})",
        if count == 1 { "" } else { "s" },
        if edited.changed {
            "changed"
        } else {
            "unchanged"
        }
    ))
}

pub(super) async fn edit_file(port: u16, id: &PersonaId, file: &Path) -> Result<String, DevError> {
    let text = read_text_file(file).await?;
    let EditFile { edits } = parse_body(text.as_bytes())
        .map_err(PersonaError::from)
        .map_err(refused)?;
    send_edits(port, id, edits).await
}

/// The guidance `args` make, reading the file they name, if any.
async fn guidance_of(args: GuidanceArgs) -> Result<Option<NarrativeGuidance>, DevError> {
    let file = match &args.file {
        Some(path) => {
            let text = read_text_file(path).await?;
            let guidance = parse_body(text.as_bytes())
                .map_err(PersonaError::from)
                .map_err(refused)?;
            Some(guidance)
        }
        None => None,
    };
    Ok(args.merge(file))
}

pub(super) async fn generate(
    port: u16,
    target: GenerateTarget,
    overwrite: bool,
    unplaced: bool,
    hint: Option<String>,
    asking: Asking,
) -> Result<String, DevError> {
    let model = asking.model;
    let guidance = guidance_of(asking.guidance).await?;
    match target {
        GenerateTarget::Character(character) => {
            let request = GenerateRequest {
                character: character.to_string(),
                hint,
                guidance,
                model,
                overwrite,
                unplaced,
                names_taken: Vec::new(),
                as_painted: None,
            };
            let done: Generation =
                reply_value(post_json(port, path::PERSONA_GENERATE, &request).await?)?;
            let outcome = CastOutcome::from(Ok::<_, PersonaError>(done));
            Ok(format_generation(character.as_str(), &outcome))
        }
        GenerateTarget::All => {
            let request = GenerateCastRequest {
                hint,
                guidance,
                model,
                overwrite,
            };
            let rows: Vec<CastRow> =
                reply_value(post_json(port, path::PERSONA_GENERATE_CAST, &request).await?)?;
            if rows.is_empty() {
                return Ok("no named characters in the shown scene".to_owned());
            }
            let lines: Vec<String> = rows
                .iter()
                .map(|row| format_generation(&row.character, &row.outcome))
                .collect();
            Ok(lines.join("\n"))
        }
    }
}

/// What `persona ask` takes besides the model and the guidance.
pub(super) struct AskExtras {
    pub(super) backfill: bool,
    pub(super) backfill_sync: bool,
    pub(super) coverage: bool,
    pub(super) speak: bool,
    pub(super) situation: Option<String>,
    pub(super) recent: Vec<String>,
    pub(super) asked_by: Option<String>,
    pub(super) keep_back: Vec<String>,
}

pub(super) async fn ask_character(
    port: u16,
    character: PersonaId,
    question: String,
    extras: AskExtras,
    asking: Asking,
) -> Result<String, DevError> {
    let request = AskRequest {
        character: character.to_string(),
        question,
        guidance: guidance_of(asking.guidance).await?,
        model: asking.model,
        backfill: extras.backfill,
        backfill_sync: extras.backfill_sync,
        coverage: extras.coverage,
        speak: extras.speak,
        situation: extras.situation,
        recent: extras.recent,
        asked_by: extras.asked_by,
        keep_back: extras.keep_back,
    };
    let started = Instant::now();
    let answered: Answered = reply_value(post_json(port, path::PERSONA_ASK, &request).await?)?;
    let sheets = crate::persona::plate::sheets_for_gains(
        port,
        &answered.spoken.character,
        &answered.spoken.said.inventory,
    )
    .await;
    Ok(format!(
        "{}\n  total: {} ms{}",
        format_answered(&answered),
        started.elapsed().as_millis(),
        sheets
            .iter()
            .map(|line| format!("\n  {line}"))
            .collect::<String>()
    ))
}

pub(super) async fn cover(
    port: u16,
    character: PersonaId,
    question: String,
    asking: Asking,
) -> Result<String, DevError> {
    let request = CoverageRequest {
        character: character.to_string(),
        question,
        guidance: guidance_of(asking.guidance).await?,
        model: asking.model,
    };
    let covered: Covered = reply_value(post_json(port, path::PERSONA_COVERAGE, &request).await?)?;
    Ok(format_covered(&covered))
}

pub(super) async fn backfill_character(
    port: u16,
    character: PersonaId,
    gaps: Vec<Gap>,
    asking: Asking,
) -> Result<String, DevError> {
    let request = BackfillRequest {
        character: character.to_string(),
        gaps,
        guidance: guidance_of(asking.guidance).await?,
        model: asking.model,
    };
    let done: Backfilled = reply_value(post_json(port, path::PERSONA_BACKFILL, &request).await?)?;
    Ok(format_backfilled(&character, &done))
}

pub(super) async fn show_backfills(port: u16, id: PersonaId) -> Result<String, DevError> {
    let address = format!("{}?id={id}", path::PERSONA_BACKFILLS);
    let records: Vec<BackfillRecord> = reply_value(get_json(port, &address).await?)?;
    Ok(format_backfills(&id, &records))
}

pub(super) async fn say(port: u16, request: SayRequest) -> Result<String, DevError> {
    let spoken: Spoken = reply_value(post_json(port, path::PERSONA_SAY, &request).await?)?;
    let sheets =
        crate::persona::plate::sheets_for_gains(port, &spoken.character, &spoken.said.inventory)
            .await;
    Ok(format!(
        "{}{}",
        format_spoken(&spoken),
        sheets
            .iter()
            .map(|line| format!("\n  {line}"))
            .collect::<String>()
    ))
}

pub(super) async fn narrate(port: u16, line: NarrateLine) -> Result<String, DevError> {
    let narrated: Narrated = reply_value(post_json(port, path::PERSONA_NARRATE, &line).await?)?;
    let mut lines = vec![format!(
        "ok (revision {}) the storyteller says: {}",
        narrated.revision,
        line.text.trim()
    )];
    lines.extend(narrated.voice.as_ref().map(format_voiced));
    Ok(lines.join("\n"))
}

pub(super) async fn generate_voice(
    port: u16,
    id: PersonaId,
    model: Option<String>,
) -> Result<String, DevError> {
    let request = VoiceRequest {
        id: id.to_string(),
        model,
    };
    let edited: Edited = reply_value(post_json(port, path::PERSONA_VOICE, &request).await?)?;
    Ok(format_voice_generated(&edited.persona))
}

pub(super) async fn generate_temperament(
    port: u16,
    id: PersonaId,
    model: Option<String>,
) -> Result<String, DevError> {
    let request = TemperamentRequest {
        id: id.to_string(),
        model,
    };
    let edited: Edited =
        emotion_value(post_json(port, emotion_path::TEMPERAMENT, &request).await?)?;
    Ok(format!(
        "ok temperament written for {}",
        edited.persona.id()
    ))
}

pub(super) async fn show_state(port: u16, id: PersonaId) -> Result<String, DevError> {
    let address = format!("{}?id={id}", emotion_path::STATE);
    let view: StateView = emotion_value(get_json(port, &address).await?)?;
    Ok(format_state(&view))
}

pub(super) async fn reset_state(port: u16, id: PersonaId) -> Result<String, DevError> {
    let request = StateTarget { id: id.to_string() };
    let view: StateView =
        emotion_value(post_json(port, emotion_path::STATE_RESET, &request).await?)?;
    Ok(format_state(&view))
}

pub(super) async fn set_state(
    port: u16,
    id: PersonaId,
    emotion: String,
    level: u8,
) -> Result<String, DevError> {
    let request = SetEmotionRequest {
        id: id.to_string(),
        emotion,
        level,
    };
    let view: StateView = emotion_value(post_json(port, emotion_path::STATE_SET, &request).await?)?;
    Ok(format_state(&view))
}

pub(super) async fn set_rapport_state(
    port: u16,
    id: PersonaId,
    toward: String,
    rapport: i8,
) -> Result<String, DevError> {
    let request = SetRapportRequest {
        id: id.to_string(),
        toward,
        rapport,
    };
    let view: StateView =
        emotion_value(post_json(port, emotion_path::STATE_RAPPORT, &request).await?)?;
    Ok(format_state(&view))
}

pub(super) async fn set_knows_state(
    port: u16,
    id: PersonaId,
    toward: String,
    known: bool,
) -> Result<String, DevError> {
    let request = SetKnownRequest {
        id: id.to_string(),
        toward,
        known,
    };
    let view: StateView =
        emotion_value(post_json(port, emotion_path::STATE_KNOWS, &request).await?)?;
    Ok(format_state(&view))
}

pub(super) async fn show(port: u16, id: PersonaId, audience: Audience) -> Result<String, DevError> {
    let address = show_path(&id, audience);
    Ok(match audience {
        Audience::Public => {
            let shown: PublicPersona = reply_value(get_json(port, &address).await?)?;
            format_public(&shown)
        }
        Audience::Owner => {
            let shown: Persona = reply_value(get_json(port, &address).await?)?;
            format_owner(&shown)
        }
    })
}

pub(super) async fn remove(port: u16, id: PersonaId) -> Result<String, DevError> {
    let request = RemoveRequest { id: id.to_string() };
    let removed: PersonaRemoved =
        reply_value(post_json(port, path::PERSONA_REMOVE, &request).await?)?;
    Ok(format!("ok removed {}", removed.id))
}
