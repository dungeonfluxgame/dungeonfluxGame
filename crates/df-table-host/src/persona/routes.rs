//! The persona routes. Each runs its file work on the blocking pool and answers a `PersonaReply`;
//! a refusal is a typed [`PersonaError`] and one `PERSONA refused verb=.. [id=..] error=<key>`
//! audit line, a write is `PERSONA written id=<id>`, an edit `PERSONA edited id=<id> edits=<n>
//! changed=<bool>` and a removal `PERSONA removed id=<id>`. The questions to the text service
//! (`generate`, `generate-cast`, `say`, `ask`, `coverage`, `backfill`) are in `generate` and
//! `backfill` and write their own lines. A line never holds persona text, a hint, a question, a
//! situation or a spoken line.
//!
//! Every paid sequence (a generation, a line and its backfill, a line) runs on a task of
//! its own that the handler waits for, so a client that leaves cannot lose an answer already paid
//! for or stop `ask` between its line and its backfill (`blocking::run_owned`).

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Path, Query, State};
use axum::response::Response;
use axum::routing::{get, post};

use df_content::persona::{Persona, PersonaEdit, PersonaId, check_emotion_ids};
use df_playground::lobby::change::ScreenEdit;
use df_playground::overlay::Edit;
use df_playground::scene::SceneChange;
use df_scene_layout::{CharacterCue, CueKind};
use df_table::ports::Clock;

use super::backfill::{
    BackfillJob, backfill_persona, check_gaps, consider, coverage_of, give_guidance,
};
use super::declare::{DeclareRequest, PERSONA_DECLARE, declared_line};
use super::emotion_routes;
use super::emotions::load_emotions;
use super::generate::{
    ShownScene, Writing, generate_cast, generate_character, load_persona, persona_route, voice_edit,
};
use super::line::{Occasion, say_line};
use super::request::{
    Answered, AskRequest, Audience, BackfillRecord, BackfillRequest, Backfilled, BackfillsQuery,
    CastRow, CoverageRequest, Covered, EditRequest, Edited, GenerateCastRequest, GenerateRequest,
    Generation, GuideRequest, Guided, PersonaError, PersonaRemoved, PersonaStored, RemoveRequest,
    SaidLine, SayExpect, SayRequest, ShowQuery, Spoken, VoiceRequest, summary_of,
};
use super::storage::{
    PERSONA_WRITES, check_reserved, forget_given_guidance, list_personas, persona_directory,
    persona_id, read_backfills, read_persona, remove_persona, write_persona,
};
use crate::adapters::RecordedDice;
use crate::blocking::{run_blocking, run_owned};
use crate::dev_http::{parse_body, read_query, reply};
use crate::observe::WallClock;
use crate::speech::{Speech, SpeechFeature, Voiced, sound_change};
use crate::state::AppState;
use crate::text::{TextRoute, TextRuntime};

/// The addresses of the persona dev API.
pub mod path {
    /// The stored personas (GET), or stores one, replacing a persona of the same id (POST a
    /// persona's JSON).
    pub const PERSONA: &str = df_playground::path::PERSONA_LIST;
    /// One persona (GET, with `?audience=public|owner`).
    pub const PERSONA_ONE: &str = "/dev/persona/{id}";
    /// Removes a persona (POST a `RemoveRequest`). Its backfill record stays.
    pub const PERSONA_REMOVE: &str = "/dev/persona/remove";
    /// Changes a persona with typed edits (POST an `EditRequest`).
    pub const PERSONA_EDIT: &str = "/dev/persona/edit";
    /// Has the text service write the persona of a character (POST a `GenerateRequest`).
    pub const PERSONA_GENERATE: &str = "/dev/persona/generate";
    /// Has it write the persona of every character of the scene (POST a `GenerateCastRequest`).
    pub const PERSONA_GENERATE_CAST: &str = "/dev/persona/generate-cast";
    /// Has it word a line from a character and cues it (POST a `SayRequest`). A dev tool.
    pub const PERSONA_SAY: &str = "/dev/persona/say";
    /// Puts a question to a character: one call words the line and reports its gaps, which are
    /// then backfilled after it (POST an `AskRequest`). A dev tool.
    pub const PERSONA_ASK: &str = df_playground::path::PERSONA_ASK;
    /// Whether the persona holds enough to answer a question (POST a `CoverageRequest`).
    pub const PERSONA_COVERAGE: &str = "/dev/persona/coverage";
    /// Has the text service write only a persona's voice, expertise and packs (POST a
    /// `VoiceRequest`).
    pub const PERSONA_VOICE: &str = "/dev/persona/voice";
    /// Fills gaps of a persona by adding detail (POST a `BackfillRequest`).
    pub const PERSONA_BACKFILL: &str = "/dev/persona/backfill";
    /// The backfills committed to a persona (GET with `?id=`).
    pub const PERSONA_BACKFILLS: &str = "/dev/persona/backfills";
    /// Gives a persona its story guidance once: judged, backfilled and kept as given (POST a
    /// `GuideRequest`).
    pub const PERSONA_GUIDE: &str = "/dev/persona/guide";
    /// Voices and shows a line of the dungeon master, the narrator (POST a `NarrateLine`).
    pub const PERSONA_NARRATE: &str = "/dev/persona/narrate";
    /// The looks of the seated heroes among the characters asked for, by id (POST a
    /// `LooksRequest`): what a plate's brief takes as their look.
    pub const PERSONA_LOOKS: &str = "/dev/persona/looks";
}

/// The voice the dungeon master speaks in (`speech voice narrator <voice>`).
pub(super) const NARRATOR: &str = "narrator";
/// How long the dungeon master's box stays after its line is cued: long enough to read across a
/// room and hear out (a base and a time per character, as a spoken line's rest).
const NARRATION_REST_MS: u64 = 12_000;

/// How long the dungeon master's box stays up for `text` once it is cued. A voiced line's clip
/// length is not known to the host (a played clip answers its bytes and synthesis time only), so
/// the rest is the line's reading time.
pub(crate) fn rest_of_narration(text: &str) -> Duration {
    Duration::from_millis(crate::cast::routes::line_rest_ms(
        NARRATION_REST_MS,
        text.chars().count(),
    ))
}

/// The body of `POST /dev/persona/narrate`: the dungeon master's line, and whether it is voiced.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NarrateLine {
    pub text: String,
    #[serde(default)]
    pub speak: bool,
}

/// What `persona narrate` did: the scene's revision and the voice, when one was asked for.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Narrated {
    pub revision: u64,
    pub voice: Option<Voiced>,
}

/// What every persona route works with: the host, the text surface the questions go to, and the
/// speech service that voices a line when asked.
pub(super) struct PersonaRoutes {
    pub(super) app: Arc<AppState>,
    pub(super) text: Arc<TextRuntime>,
    pub(super) speech: Speech,
}

/// `text` when it is a persona id, so it can go into an audit line.
fn known_id(text: &str) -> Option<&str> {
    PersonaId::new(text).ok().map(|_| text)
}

/// Answers `result`, recording a refusal first as `PERSONA refused verb=.. [id=..] error=<key>`.
fn answer<T: serde::Serialize>(
    app: &AppState,
    verb: &str,
    id: Option<&str>,
    result: Result<T, PersonaError>,
) -> Response {
    if let Err(error) = &result {
        let id = id.map_or_else(String::new, |id| format!(" id={id}"));
        app.record_line(format!(
            "PERSONA refused verb={verb}{id} error={}",
            error.key()
        ));
    }
    reply(result)
}

/// The stored persona of `id`, or `UnknownPersona`.
fn stored(directory: &std::path::Path, id: &PersonaId) -> Result<Persona, PersonaError> {
    read_persona(directory, id)?.ok_or_else(|| PersonaError::UnknownPersona { id: id.to_string() })
}

async fn list(State(routes): State<Arc<PersonaRoutes>>) -> Response {
    let directory = persona_directory(&routes.app);
    let result = run_blocking(move || list_personas(&directory), PersonaError::Stopped)
        .await
        .map(|personas| personas.iter().map(summary_of).collect::<Vec<_>>());
    answer(&routes.app, "list", None, result)
}

async fn show(
    State(routes): State<Arc<PersonaRoutes>>,
    Path(id): Path<String>,
    query: Result<Query<ShowQuery>, QueryRejection>,
) -> Response {
    let app = &routes.app;
    let known = known_id(&id);
    let checked = read_query(query)
        .map_err(PersonaError::InvalidQuery)
        .and_then(|query| persona_id(&id).map(|id| (id, query.audience)));
    let (id, audience) = match checked {
        Ok(checked) => checked,
        Err(error) => return answer::<Persona>(app, "show", known, Err(error)),
    };
    let directory = persona_directory(app);
    let shown = id.to_string();
    let read = run_blocking(move || stored(&directory, &id), PersonaError::Stopped).await;
    match audience {
        Audience::Public => answer(
            app,
            "show",
            Some(&shown),
            read.map(|persona| persona.public_view()),
        ),
        Audience::Owner => answer(app, "show", Some(&shown), read),
    }
}

async fn write(State(routes): State<Arc<PersonaRoutes>>, bytes: Bytes) -> Response {
    let app = &routes.app;
    let written = async {
        let persona: Persona = parse_body(&bytes)?;
        check_reserved(persona.id())?;
        let directory = persona_directory(app);
        run_blocking(
            move || {
                let _writing = PERSONA_WRITES.lock();
                let replaced = write_persona(&directory, &persona)?;
                forget_given_guidance(&directory, persona.id())?;
                Ok(PersonaStored {
                    persona: summary_of(&persona),
                    replaced,
                })
            },
            PersonaError::Stopped,
        )
        .await
    }
    .await;
    if let Ok(stored) = &written {
        app.record_line(format!("PERSONA written id={}", stored.persona.id));
    }
    answer(app, "write", None, written)
}

/// Applies `edits` to the stored persona `id`, all together or not at all, and records
/// `PERSONA edited`. When the edits change the temperament or the emotional triggers, every
/// emotion they name must be on the emotion list; a list that does not read leaves that check
/// undone and is recorded as `PERSONA emotions_unchecked error=<key>`.
pub(super) async fn apply_edits(
    app: &AppState,
    id: &str,
    edits: Vec<PersonaEdit>,
) -> Result<Edited, PersonaError> {
    let id = persona_id(id)?;
    let directory = persona_directory(app);
    let count = edits.len();
    let emotions = load_emotions(app);
    if let Err(error) = &emotions {
        app.record_line(format!("PERSONA emotions_unchecked error={}", error.key()));
    }
    let edited = run_blocking(
        move || {
            let _writing = PERSONA_WRITES.lock();
            let before = stored(&directory, &id)?;
            let after = before
                .edit(&edits)
                .map_err(|cause| PersonaError::InvalidEdit { cause })?;
            if let Ok(config) = &emotions
                && (after.temperament() != before.temperament()
                    || after.emotional_triggers() != before.emotional_triggers())
            {
                check_emotion_ids(&after, config)
                    .map_err(|cause| PersonaError::InvalidEdit { cause })?;
            }
            let changed = after != before;
            if changed {
                write_persona(&directory, &after)?;
            }
            Ok(Edited {
                persona: after,
                changed,
            })
        },
        PersonaError::Stopped,
    )
    .await?;
    app.record_line(format!(
        "PERSONA edited id={} edits={count} changed={}",
        edited.persona.id(),
        edited.changed
    ));
    Ok(edited)
}

async fn edit(State(routes): State<Arc<PersonaRoutes>>, bytes: Bytes) -> Response {
    let app = &routes.app;
    let request: EditRequest = match parse_body(&bytes) {
        Ok(request) => request,
        Err(error) => return answer::<Edited>(app, "edit", None, Err(error.into())),
    };
    let known = known_id(&request.id).map(str::to_owned);
    let edited = apply_edits(app, &request.id, request.edits).await;
    answer(app, "edit", known.as_deref(), edited)
}

async fn voice(State(routes): State<Arc<PersonaRoutes>>, bytes: Bytes) -> Response {
    let request: VoiceRequest = match parse_body(&bytes) {
        Ok(request) => request,
        Err(error) => return answer::<Edited>(&routes.app, "voice", None, Err(error.into())),
    };
    let known = known_id(&request.id).map(str::to_owned);
    let owned = Arc::clone(&routes);
    let result = run_owned(
        async move {
            let route = persona_route(&owned.text, request.model.as_deref())?;
            let own = load_persona(&owned.app, &request.id).await?;
            let edit = voice_edit(&owned.app, &route, &own).await?;
            apply_edits(&owned.app, &request.id, vec![edit]).await
        },
        PersonaError::Stopped,
    )
    .await;
    answer(&routes.app, "voice", known.as_deref(), result)
}

async fn remove(State(routes): State<Arc<PersonaRoutes>>, bytes: Bytes) -> Response {
    let app = &routes.app;
    let request: RemoveRequest = match parse_body(&bytes) {
        Ok(request) => request,
        Err(error) => return answer::<PersonaRemoved>(app, "remove", None, Err(error.into())),
    };
    let known = known_id(&request.id).map(str::to_owned);
    let removed = async {
        let id = persona_id(&request.id)?;
        let directory = persona_directory(app);
        run_blocking(
            move || {
                let _writing = PERSONA_WRITES.lock();
                if remove_persona(&directory, &id)? {
                    forget_given_guidance(&directory, &id)?;
                    Ok(PersonaRemoved { id: id.to_string() })
                } else {
                    Err(PersonaError::UnknownPersona { id: id.to_string() })
                }
            },
            PersonaError::Stopped,
        )
        .await
    }
    .await;
    if let Ok(removed) = &removed {
        app.record_line(format!("PERSONA removed id={}", removed.id));
    }
    answer(app, "remove", known.as_deref(), removed)
}

async fn generate(State(routes): State<Arc<PersonaRoutes>>, bytes: Bytes) -> Response {
    let request: GenerateRequest = match parse_body(&bytes) {
        Ok(request) => request,
        Err(error) => {
            return answer::<Generation>(&routes.app, "generate", None, Err(error.into()));
        }
    };
    let known = known_id(&request.character).map(str::to_owned);
    let owned = Arc::clone(&routes);
    let result = run_owned(
        async move {
            // A character not in the shown scene is written with no scene read.
            let scene = if request.unplaced {
                None
            } else {
                let scene = ShownScene::read(&owned.app).await?;
                scene.check(&request.character)?;
                Some(scene)
            };
            let writing = Writing {
                hint: request.hint.as_deref(),
                guidance: request.guidance.as_ref(),
                model: request.model.as_deref(),
                overwrite: request.overwrite,
                names_taken: &request.names_taken,
                as_painted: request.as_painted.as_deref(),
            };
            // A failure of the generation itself is recorded where it happened.
            Ok(generate_character(
                &owned.app,
                &owned.text,
                scene.as_ref(),
                &request.character,
                writing,
            )
            .await)
        },
        PersonaError::Stopped,
    )
    .await;
    match result {
        Ok(generation) => reply(generation),
        Err(error) => answer::<Generation>(&routes.app, "generate", known.as_deref(), Err(error)),
    }
}

async fn generate_scene_cast(State(routes): State<Arc<PersonaRoutes>>, bytes: Bytes) -> Response {
    let request: GenerateCastRequest = match parse_body(&bytes) {
        Ok(request) => request,
        Err(error) => {
            return answer::<Vec<CastRow>>(&routes.app, "generate-cast", None, Err(error.into()));
        }
    };
    let owned = Arc::clone(&routes);
    let result = run_owned(
        async move {
            let scene = ShownScene::read(&owned.app).await?;
            let writing = Writing {
                hint: request.hint.as_deref(),
                guidance: request.guidance.as_ref(),
                model: request.model.as_deref(),
                overwrite: request.overwrite,
                names_taken: &[],
                as_painted: None,
            };
            Ok(generate_cast(&owned.app, &owned.text, &scene, writing).await)
        },
        PersonaError::Stopped,
    )
    .await;
    answer(&routes.app, "generate-cast", None, result)
}

/// The scene change that shows `kind` over `character`.
fn cue_change(character: &str, kind: CueKind) -> SceneChange {
    SceneChange::Screen {
        edit: ScreenEdit::Cue {
            cue: CharacterCue {
                character: character.to_owned(),
                display_name: None,
                kind,
            },
        },
    }
}

/// The scene changes that take the bubbles of `others` away when a line is cued, so that one
/// character at a time has the floor: the last speaker's bubble stays up until this one arrives.
fn quiet_changes(others: &[String]) -> Vec<SceneChange> {
    others
        .iter()
        .map(|other| cue_change(other, CueKind::Quiet))
        .collect()
}

/// The named characters of `scene` other than `character`.
fn others_of(scene: &ShownScene, character: &str) -> Vec<String> {
    let mut names = scene.names();
    names.retain(|name| name != character);
    names
}

// TODO(DEV-12): a two-character host test that a thinking cue leaves the other's bubble up.
/// Shows the wordless thinking indicator over `character` while the model and the voice work. It
/// takes nothing else away: the last speaker's bubble stays up until the next line replaces it.
async fn cue_thinking(app: &AppState, character: &str) -> Result<(), PersonaError> {
    crate::playground::apply_scene_change(app, cue_change(character, CueKind::Thinking)).await?;
    Ok(())
}

/// Takes the thinking indicator away after a turn that failed.
async fn clear_thinking(app: &AppState, character: &str) {
    // A refusal is recorded by the scene path, and the failure being reported is the turn's own.
    let _ = crate::playground::apply_scene_change(app, cue_change(character, CueKind::Quiet)).await;
}

/// Applies `said` as the speaking cue of `character` through the one scene path `scene cue` takes,
/// which records its own refusals. When `speak` is asked the line is voiced first and its sound
/// is cued in the same scene change, so the bubble and the voice start together; a voice that
/// fails is reported and the bubble is cued without it. The camera's gentle push-in on the
/// speaker (or its pull back to the wide plate) is part of the same change.
async fn cue_line(
    routes: &PersonaRoutes,
    character: String,
    said: SaidLine,
    speak: bool,
    others: &[String],
) -> Result<Spoken, PersonaError> {
    let voice = if speak && routes.speech.is_on(SpeechFeature::Tts) {
        Some(routes.speech.voice_line(&character, &said.line).await)
    } else {
        None
    };
    let shot = crate::cast::routes::speaker_shot(&routes.app, &character, &said.line).await;
    let mut changes = quiet_changes(others);
    changes.extend(shot.change());
    changes.push(cue_change(
        &character,
        CueKind::Speaking {
            line: said.line.clone(),
        },
    ));
    if let Some(Voiced::Played { clip, .. }) = &voice {
        changes.push(sound_change(clip));
    }
    let applied = crate::playground::apply_scene_changes(&routes.app, changes).await?;
    shot.applied(&routes.app, applied.revision);
    routes.app.on_character_speaking();
    routes.app.seats().hear(Some(&character), &said.line);
    Ok(Spoken {
        character,
        said,
        revision: applied.revision,
        voice,
    })
}

/// Shows `line` in the dungeon master's box, voiced first when asked so the box and the voice
/// start together, and takes the box away once it has been up long enough to read and hear out
/// (a later line keeps it up).
pub(super) async fn narrate_line(
    routes: &PersonaRoutes,
    line: &NarrateLine,
) -> Result<Narrated, PersonaError> {
    let text = line.text.trim().to_owned();
    if text.is_empty() {
        return Err(PersonaError::EmptyLine);
    }
    let voice = if line.speak && routes.speech.is_on(SpeechFeature::Tts) {
        Some(routes.speech.voice_line(NARRATOR, &text).await)
    } else {
        None
    };
    routes.app.narration_rest().cancel();
    let mut changes = vec![SceneChange::Narration {
        text: Some(text.clone()),
        speaker: Edit::Keep,
        badge: Edit::Keep,
        continue_label: Edit::Keep,
        voice: None,
        placement: None,
        progress: Edit::Keep,
    }];
    if let Some(Voiced::Played { clip, .. }) = &voice {
        changes.push(sound_change(clip));
    }
    let applied = crate::playground::apply_scene_changes(&routes.app, changes).await?;
    routes.app.seats().hear(None, &text);
    let rest = rest_of_narration(&text);
    let clip = match &voice {
        Some(Voiced::Played { clip, .. }) => Some(clip.clone()),
        _ => None,
    };
    routes.app.schedule_dm_narration_clear(clip, rest);
    routes.app.record_line(format!(
        "PERSONA narrated chars={} voiced={} rest_ms={} revision={}",
        text.chars().count(),
        matches!(voice, Some(Voiced::Played { .. })),
        rest.as_millis(),
        applied.revision
    ));
    Ok(Narrated {
        revision: applied.revision,
        voice,
    })
}

async fn narrate(State(routes): State<Arc<PersonaRoutes>>, bytes: Bytes) -> Response {
    let request: NarrateLine = match parse_body(&bytes) {
        Ok(request) => request,
        Err(error) => return answer::<Narrated>(&routes.app, "narrate", None, Err(error.into())),
    };
    let owned = Arc::clone(&routes);
    let result = run_owned(
        async move { narrate_line(&owned, &request).await },
        PersonaError::Stopped,
    )
    .await;
    answer(&routes.app, "narrate", None, result)
}

/// The checked scene, route and stored persona a question about `character` is asked of.
/// Characters present with the party beyond the current picture (recruited companions or
/// stand-in scene cast) are also allowed to speak off-picture.
async fn asked_of(
    routes: &PersonaRoutes,
    character: &str,
    model: Option<&str>,
) -> Result<(ShownScene, Arc<TextRoute>, Persona), PersonaError> {
    let scene = ShownScene::read(&routes.app).await?;
    if let Err(error) = scene.check(character) {
        let beyond = super::story::present_beyond_picture(&routes.app).await;
        if !beyond.iter().any(|id| id == character) {
            return Err(error.into());
        }
    }
    let own = load_persona(&routes.app, character).await?;
    let route = persona_route(&routes.text, model)?;
    Ok((scene, route, own))
}

async fn say(State(routes): State<Arc<PersonaRoutes>>, bytes: Bytes) -> Response {
    let request: SayRequest = match parse_body(&bytes) {
        Ok(request) => request,
        Err(error) => return answer::<Spoken>(&routes.app, "say", None, Err(error.into())),
    };
    let known = known_id(&request.character).map(str::to_owned);
    let owned = Arc::clone(&routes);
    let result = run_owned(
        async move {
            let (scene, route, own) =
                asked_of(&owned, &request.character, request.model.as_deref()).await?;
            let others = others_of(&scene, &request.character);
            // A line said already is only judged for what it moves: no cue, no voice.
            let said_already = request.expect == Some(SayExpect::SaidInventory);
            if !said_already {
                cue_thinking(&owned.app, &request.character).await?;
            }
            let occasion = Occasion {
                situation: &request.situation,
                question: None,
                guidance: None,
                not_established: &[],
                recent: &request.recent,
                asked_by: request.asked_by.as_deref(),
                intent: request.intent.as_deref(),
                strike: request.strike,
                declare: false,
                given: request.text.as_deref(),
                expect: request.expect,
                keep_back: &request.keep_back,
            };
            let said = match say_line(&owned.app, &route, &scene, &own, occasion).await {
                Ok(said) => said,
                Err(error) => {
                    if !said_already {
                        clear_thinking(&owned.app, &request.character).await;
                    }
                    return Err(error);
                }
            };
            if said_already {
                return Ok(Ok(Spoken {
                    character: request.character.clone(),
                    said,
                    revision: 0,
                    voice: None,
                }));
            }
            // The cue goes through the scene path, which records its own refusals.
            let spoken = cue_line(
                &owned,
                request.character.clone(),
                said,
                request.speak,
                &others,
            )
            .await;
            if spoken.is_err() {
                clear_thinking(&owned.app, &request.character).await;
            }
            Ok(spoken)
        },
        PersonaError::Stopped,
    )
    .await;
    match result {
        Ok(spoken) => reply(spoken),
        Err(error) => answer::<Spoken>(&routes.app, "say", known.as_deref(), Err(error)),
    }
}

/// A character declares the action they are doing right now (`persona declare`): worded and
/// checked by `declared_line`, then cued and voiced like any line.
async fn declare_action(State(routes): State<Arc<PersonaRoutes>>, bytes: Bytes) -> Response {
    let request: DeclareRequest = match parse_body(&bytes) {
        Ok(request) => request,
        Err(error) => return answer::<Spoken>(&routes.app, "declare", None, Err(error.into())),
    };
    let known = known_id(&request.character).map(str::to_owned);
    let owned = Arc::clone(&routes);
    let result = run_owned(
        async move {
            let (scene, route, own) =
                asked_of(&owned, &request.character, request.model.as_deref()).await?;
            let others = others_of(&scene, &request.character);
            cue_thinking(&owned.app, &request.character).await?;
            let said = match declared_line(&owned.app, &route, &scene, &own, &request).await {
                Ok(said) => said,
                Err(error) => {
                    clear_thinking(&owned.app, &request.character).await;
                    return Err(error);
                }
            };
            let spoken = cue_line(
                &owned,
                request.character.clone(),
                said,
                request.speak,
                &others,
            )
            .await;
            if spoken.is_err() {
                clear_thinking(&owned.app, &request.character).await;
            }
            Ok(spoken)
        },
        PersonaError::Stopped,
    )
    .await;
    match result {
        Ok(spoken) => reply(spoken),
        Err(error) => answer::<Spoken>(&routes.app, "declare", known.as_deref(), Err(error)),
    }
}

async fn ask(State(routes): State<Arc<PersonaRoutes>>, bytes: Bytes) -> Response {
    let request: AskRequest = match parse_body(&bytes) {
        Ok(request) => request,
        Err(error) => return answer::<Answered>(&routes.app, "ask", None, Err(error.into())),
    };
    let known = known_id(&request.character).map(str::to_owned);
    let owned = Arc::clone(&routes);
    let result = run_owned(
        async move {
            let (scene, route, _) =
                asked_of(&owned, &request.character, request.model.as_deref()).await?;
            let others = others_of(&scene, &request.character);
            cue_thinking(&owned.app, &request.character).await?;
            let at_ms = WallClock.now_ms();
            let considered = match consider(&owned.app, &route, &scene, &request, at_ms).await {
                Ok(considered) => considered,
                Err(error) => {
                    clear_thinking(&owned.app, &request.character).await;
                    return Err(error);
                }
            };
            let said = considered.said.clone();
            let spoken = cue_line(
                &owned,
                request.character.clone(),
                said,
                request.speak,
                &others,
            )
            .await;
            if spoken.is_err() {
                clear_thinking(&owned.app, &request.character).await;
            }
            Ok(spoken.map(|spoken| considered.answered(spoken)))
        },
        PersonaError::Stopped,
    )
    .await;
    match result {
        Ok(answered) => reply(answered),
        Err(error) => answer::<Answered>(&routes.app, "ask", known.as_deref(), Err(error)),
    }
}

async fn coverage(State(routes): State<Arc<PersonaRoutes>>, bytes: Bytes) -> Response {
    let request: CoverageRequest = match parse_body(&bytes) {
        Ok(request) => request,
        Err(error) => return answer::<Covered>(&routes.app, "coverage", None, Err(error.into())),
    };
    let known = known_id(&request.character).map(str::to_owned);
    let owned = Arc::clone(&routes);
    let result = run_owned(
        async move {
            let (_, route, own) =
                asked_of(&owned, &request.character, request.model.as_deref()).await?;
            let found = coverage_of(
                &owned.app,
                &route,
                &own,
                &request.question,
                request.guidance.as_ref(),
            )
            .await?;
            Ok(Covered {
                enough: found.enough,
                gaps: found.gaps,
                profile: route.profile().as_str().to_owned(),
            })
        },
        PersonaError::Stopped,
    )
    .await;
    answer(&routes.app, "coverage", known.as_deref(), result)
}

async fn backfill(State(routes): State<Arc<PersonaRoutes>>, bytes: Bytes) -> Response {
    let request: BackfillRequest = match parse_body(&bytes) {
        Ok(request) => request,
        Err(error) => {
            return answer::<Backfilled>(&routes.app, "backfill", None, Err(error.into()));
        }
    };
    let known = known_id(&request.character).map(str::to_owned);
    if let Err(error) = check_gaps(&request.gaps) {
        return answer::<Backfilled>(&routes.app, "backfill", known.as_deref(), Err(error));
    }
    let owned = Arc::clone(&routes);
    let result = run_owned(
        async move {
            let (scene, route, own) =
                asked_of(&owned, &request.character, request.model.as_deref()).await?;
            let job = BackfillJob {
                question: None,
                gaps: &request.gaps,
                guidance: request.guidance.as_ref(),
                at_ms: WallClock.now_ms(),
            };
            // A failure of the backfill itself is recorded where it happened.
            Ok(backfill_persona(&owned.app, &route, &scene, &own, job)
                .await
                .map(|committed| committed.done))
        },
        PersonaError::Stopped,
    )
    .await;
    match result {
        Ok(done) => reply(done),
        Err(error) => answer::<Backfilled>(&routes.app, "backfill", known.as_deref(), Err(error)),
    }
}

async fn guide(State(routes): State<Arc<PersonaRoutes>>, bytes: Bytes) -> Response {
    let request: GuideRequest = match parse_body(&bytes) {
        Ok(request) => request,
        Err(error) => return answer::<Guided>(&routes.app, "guide", None, Err(error.into())),
    };
    let known = known_id(&request.character).map(str::to_owned);
    let owned = Arc::clone(&routes);
    let result = run_owned(
        async move {
            let (scene, route, own) =
                asked_of(&owned, &request.character, request.model.as_deref()).await?;
            let at_ms = WallClock.now_ms();
            give_guidance(&owned.app, &route, &scene, &own, &request, at_ms).await
        },
        PersonaError::Stopped,
    )
    .await;
    answer(&routes.app, "guide", known.as_deref(), result)
}

async fn backfills(
    State(routes): State<Arc<PersonaRoutes>>,
    query: Result<Query<BackfillsQuery>, QueryRejection>,
) -> Response {
    let app = &routes.app;
    let query = read_query(query);
    let known = query
        .as_ref()
        .ok()
        .and_then(|query| known_id(&query.id))
        .map(str::to_owned);
    let read = async {
        let query = query.map_err(PersonaError::InvalidQuery)?;
        let id = persona_id(&query.id)?;
        let directory = persona_directory(app);
        run_blocking(
            move || read_backfills(&directory, &id),
            PersonaError::Stopped,
        )
        .await
    }
    .await;
    answer::<Vec<BackfillRecord>>(app, "backfills", known.as_deref(), read)
}

/// The check kit's dice: the fixture host's when this process runs one, else the system's.
#[cfg(feature = "dev-surfaces")]
fn check_dice() -> RecordedDice {
    crate::fixture_host::dice::check_dice()
}

/// The check kit's dice: the system's.
#[cfg(not(feature = "dev-surfaces"))]
fn check_dice() -> RecordedDice {
    RecordedDice::from_system_entropy()
}

/// The persona routes, asking the text service of `text` and voicing lines with `speech`.
pub fn router_with(app: Arc<AppState>, text: Arc<TextRuntime>, speech: Speech) -> Router {
    let routes = Arc::new(PersonaRoutes {
        app: Arc::clone(&app),
        text: Arc::clone(&text),
        speech,
    });
    Router::new()
        .route(path::PERSONA, get(list).post(write))
        .route(path::PERSONA_ONE, get(show))
        .route(path::PERSONA_REMOVE, post(remove))
        .route(path::PERSONA_EDIT, post(edit))
        .route(path::PERSONA_VOICE, post(voice))
        .route(path::PERSONA_GENERATE, post(generate))
        .route(path::PERSONA_GENERATE_CAST, post(generate_scene_cast))
        .route(path::PERSONA_SAY, post(say))
        .route(PERSONA_DECLARE, post(declare_action))
        .route(path::PERSONA_NARRATE, post(narrate))
        .route(path::PERSONA_LOOKS, post(super::hero_look::looks))
        .route(path::PERSONA_ASK, post(ask))
        .route(path::PERSONA_COVERAGE, post(coverage))
        .route(path::PERSONA_BACKFILL, post(backfill))
        .route(path::PERSONA_BACKFILLS, get(backfills))
        .route(path::PERSONA_GUIDE, post(guide))
        .route(
            super::intent::PERSONA_INTENT,
            post(super::intent::post_intent),
        )
        .route(
            super::intent::PERSONA_INTENT_SCENE,
            post(super::intent::post_scene),
        )
        .with_state(Arc::clone(&routes))
        .merge(super::check::router_over(routes, Arc::new(check_dice())))
        .merge(super::perceive::router_with(
            Arc::clone(&app),
            Arc::clone(&text),
        ))
        .merge(emotion_routes::router(app, text))
}
