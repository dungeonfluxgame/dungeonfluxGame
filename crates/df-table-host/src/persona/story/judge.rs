//! Storyteller model calls, retry loops, names judge, handle-masked author view, plotting
//! (single-pass and two-pass), scene moves plotting, and authored-story ingestion.

use std::time::Instant;

use serde_json::{Value, json};

use df_content::persona::{BriefScope, PublicPersona};

use crate::persona::generate::{load_persona, operation_key, text_request};
use crate::persona::handles::Handles;
use crate::persona::judge_route::{ask_request, judge_route};
use crate::persona::story_clues::{Findings, Stretch};
use crate::persona::story_present::{Company, beyond_the_picture};
use crate::state::AppState;
use crate::text::{TextAskError, TextRoute};

use super::parse::{
    check_spine_answer, distinct_plain_scenes, parse_authored, parse_moves, parse_story,
    read_names, with_scene_moves,
};
use super::prompts::{
    MOVES_INSTRUCTION, NAMES_INSTRUCTION, SPINE_INSTRUCTION, STORY_INSTRUCTION, WEAVE_INSTRUCTION,
    moves_answer_schema, spine_schema, story_schema, weave_schema,
};
use super::routes::StoryRoutes;
use super::storage::{
    list_stored_personas, offered_others, read_story, read_story_made, record_story_made,
    story_made_path, story_path, write_story,
};
use super::types::{
    AuthorRequest, HIDDEN_PARTS, MovesRequest, OUTPUT_NAME, PARTS, PLOT_ASKS, Story, StoryBeat,
    StoryError, StoryRequest, StoryRouteError, bad, malformed, player_character, with_ids,
};

/// How many times the names judge is asked about the same texts before the engine stops asking
/// (the story judges' bound, `story_next::JUDGE_ATTEMPTS`).
const NAMES_ATTEMPTS: usize = crate::persona::story_next::JUDGE_ATTEMPTS;

/// One storyteller question: its operation, instruction and closed schema.
pub(in crate::persona) struct Question {
    pub(in crate::persona) operation: &'static str,
    pub(in crate::persona) instruction: &'static str,
    pub(in crate::persona) schema: Value,
}

/// Asks `question` with `facts` once and reads the answer with `read`. An answer the reader
/// refuses (fresh or replayed) is `Ok(Err(why))`, so the caller can ask once more with why.
pub(in crate::persona) async fn ask_once<T>(
    route: &TextRoute,
    question: &Question,
    facts: Value,
    read: impl Fn(&Value) -> Result<T, StoryError>,
) -> Result<Result<T, StoryError>, StoryRouteError> {
    let request = text_request(
        route.profile(),
        question.instruction,
        facts,
        OUTPUT_NAME,
        question.schema.clone(),
    );
    match ask_request(route, question.operation, &request, read).await {
        Ok(value) => Ok(Ok(value)),
        Err(StoryRouteError::AnswerRefused { cause, .. }) => Ok(Err(cause)),
        Err(error) => Err(error),
    }
}

/// Asks `question` up to [`PLOT_ASKS`] times, accumulating each refusal reason into
/// `facts["previous_refusal"]` and recording `PERSONA {retry_event} attempt=.. why=".."`.
async fn ask_with_retries<T>(
    app: &AppState,
    route: &TextRoute,
    question: &Question,
    mut facts: Value,
    retry_event: &str,
    read: impl Fn(&Value) -> Result<T, StoryError>,
) -> Result<T, StoryRouteError> {
    let mut refusals: Vec<String> = Vec::new();
    loop {
        match ask_once(route, question, facts.clone(), &read).await? {
            Ok(value) => return Ok(value),
            Err(cause) if refusals.len() + 1 < PLOT_ASKS => {
                refusals.push(cause.to_string());
                app.record_line(format!(
                    "PERSONA {retry_event} attempt={} why=\"{cause}\"",
                    refusals.len()
                ));
                facts["previous_refusal"] = json!(refusals.join("; "));
            }
            Err(cause) => return Err(bad(cause)),
        }
    }
}

/// Keeps `story`, just plotted or authored, as the table's story (the caller holds the story
/// lock), and records its new characters as made for it ([`record_story_made`]).
// TODO(DEV-12): a route test that a kept story writes `story_made.json` beside it and that the
// next plot is not offered the ids it holds.
async fn keep_story(routes: &StoryRoutes, story: &Story) -> Result<(), StoryRouteError> {
    let (path, made_path) = (story_path(&routes.app), story_made_path(&routes.app));
    let kept = story.clone();
    let (recorded, total) = crate::blocking::run_blocking(
        move || {
            write_story(&path, &kept).map_err(bad)?;
            record_story_made(&made_path, &kept).map_err(bad)
        },
        StoryRouteError::Stopped,
    )
    .await?;
    routes.app.record_line(format!(
        "PERSONA story_made recorded={recorded} total={total}"
    ));
    Ok(())
}

/// Plots `request` and keeps the plot.
pub(super) async fn plot(
    routes: &StoryRoutes,
    request: &StoryRequest,
) -> Result<Story, StoryRouteError> {
    if request.premise.trim().is_empty() {
        return Err(bad(StoryError::EmptyPremise));
    }
    if !distinct_plain_scenes(&request.scenes) {
        return Err(bad(StoryError::BadScenes));
    }
    // The storyteller is the author, not a character: it reads the cast's public side whole.
    let mut cast = Vec::new();
    for id in &request.cast {
        let persona = load_persona(&routes.app, id)
            .await
            .map_err(|_| bad(StoryError::UnknownCast { id: id.clone() }))?;
        cast.push(persona.brief(BriefScope::Listener).public);
    }
    let stored = list_stored_personas(&routes.app).await?;
    let others: Vec<&df_content::persona::Persona> = stored
        .iter()
        .filter(|persona| !request.cast.contains(&persona.id().to_string()))
        .collect();
    let taken: Vec<String> = others
        .iter()
        .map(|persona| persona.id().to_string())
        .collect();
    // Who else lives in the world, as anyone could say of them. A player's hero is no townsfolk
    // and a persona made for another story's new character is that story's (live run 4b: a
    // rolled plot was cast with the sampler's reeve, captain, judge and factor): both stay in
    // `taken`, so no new character takes their id, and neither is offered to the storyteller
    // to cast.
    let made_path = story_made_path(&routes.app);
    let made = crate::blocking::run_blocking(
        move || read_story_made(&made_path).map_err(bad),
        StoryRouteError::Stopped,
    )
    .await?;
    let offered = offered_others(&taken, &made, &request.premise);
    routes.app.record_line(format!(
        "PERSONA story_offered others={} story_made={}",
        offered.len(),
        taken.iter().filter(|id| made.contains_key(*id)).count()
    ));
    let others: Vec<Value> = others
        .iter()
        .filter(|persona| offered.contains(&persona.id().to_string()))
        .map(|persona| {
            let public = persona.brief(BriefScope::Listener).public;
            json!({"id": public.id, "name": public.display_name, "job": public.job})
        })
        .collect();
    let route = judge_route(&routes.text, request.model.as_deref())?;
    let facts = json!({
        "premise": request.premise,
        "cast": cast,
        "scenes": request.scenes,
        "others": others,
        "taken_ids": taken.iter().filter(|id| !offered.contains(id)).collect::<Vec<_>>(),
        "parts": PARTS, "hidden_parts": HIDDEN_PARTS, "players_at_table": request.seated,
        "world": crate::world::context_for(&routes.app, &[])?.facts,
    });
    let started = Instant::now();
    let read = |answer: &Value| {
        let story = parse_story(answer, (&request.cast, &taken), &request.scenes)?;
        // The players of a seated table are its seated heroes: the plot writes none.
        match story
            .characters
            .iter()
            .find(|character| character.is_player())
        {
            Some(written) if request.seated => Err(malformed(format!(
                "'{}' is written in the player part: the players sit at the table and join at \
                 the start, so the story has no character for them",
                written.id
            ))),
            _ => Ok(story),
        }
    };
    let story = if request.two_pass {
        plot_two_pass(routes, &route, request, facts, &taken, &read).await?
    } else {
        let question = Question {
            operation: "story",
            instruction: STORY_INSTRUCTION,
            schema: story_schema(&request.scenes, request.seated),
        };
        // A refused answer is asked again with every reason so far, [`PLOT_ASKS`] asks in all (live
        // run 6: the one retry was logged without its reason, and a custom premise failed twice on
        // an id that named a hidden part).
        ask_with_retries(
            &routes.app,
            &route,
            &question,
            facts,
            "story_plot_retried",
            read,
        )
        .await?
    };
    let _writing = routes.story_write.lock().await;
    keep_story(routes, &story).await?;
    routes.app.record_line(format!(
        "PERSONA story_plotted genre={} characters={} bonds={} beats={} evidence={} \
         encounters={} surprises={} duration_ms={}",
        story.genre.key(),
        story.characters.len(),
        story.bonds.len(),
        story.beats.len(),
        story.evidence.len(),
        story.encounters.len(),
        story.surprises.len(),
        started.elapsed().as_millis()
    ));
    Ok(story)
}

/// Runs the two-pass coherent plot pipeline:
/// 1. Pass 1 (`story_spine`): generates genre, spine, cast with backstories, and cast bonds,
///    validating cast ids, seated constraints, secrets, and bond coherence.
/// 2. Pass 2 (`story_weave`): feeds the validated Pass 1 spine into scene, evidence, beat, way,
///    encounter, and foreshadowed-surprise generation, then validates full story coherence.
async fn plot_two_pass(
    routes: &StoryRoutes,
    route: &TextRoute,
    request: &StoryRequest,
    facts: Value,
    taken: &[String],
    read_full: &impl Fn(&Value) -> Result<Story, StoryError>,
) -> Result<Story, StoryRouteError> {
    let world = facts["world"].clone();
    let spine_question = Question {
        operation: "story_spine",
        instruction: SPINE_INSTRUCTION,
        schema: spine_schema(request.seated),
    };
    let check_spine = |answer: &Value| -> Result<Value, StoryError> {
        check_spine_answer(answer, &request.cast, taken, request.seated)
    };
    let spine = ask_with_retries(
        &routes.app,
        route,
        &spine_question,
        facts,
        "story_spine_retried",
        check_spine,
    )
    .await?;
    let weave_question = Question {
        operation: "story_weave",
        instruction: WEAVE_INSTRUCTION,
        schema: weave_schema(&request.scenes),
    };
    let weave_facts = json!({
        "premise": request.premise,
        "scenes": request.scenes,
        "spine": spine,
        "world": world,
    });
    let merge_and_read = |weave: &Value| -> Result<Story, StoryError> {
        let mut combined = spine.clone();
        if let (Some(base), Some(extra)) = (combined.as_object_mut(), weave.as_object()) {
            for (key, value) in extra {
                base.insert(key.clone(), value.clone());
            }
        }
        read_full(&combined)
    };
    ask_with_retries(
        &routes.app,
        route,
        &weave_question,
        weave_facts,
        "story_weave_retried",
        merge_and_read,
    )
    .await
}

/// Keeps a story written in the scenario (`request.story`), checked as a plotted one is
/// (`parse_story`: every id, part, scene, piece of evidence and way), with each player's hero
/// added in the `player` part. Its characters are new unless a persona is stored for them; the
/// heroes are the host's own, named as their personas are, so their ids (`hero-6`) need not be
/// the story's plain ids. A story kept before is replaced, with no play state.
pub(super) async fn author(
    routes: &StoryRoutes,
    request: &AuthorRequest,
) -> Result<Story, StoryRouteError> {
    let started = Instant::now();
    let mut players = Vec::new();
    for id in &request.players {
        let persona = load_persona(&routes.app, id)
            .await
            .map_err(|_| bad(StoryError::UnknownCast { id: id.clone() }))?;
        players.push(player_character(
            id.clone(),
            persona.brief(BriefScope::Listener).public.display_name,
        ));
    }
    let stored = list_stored_personas(&routes.app).await?;
    let taken: Vec<String> = stored
        .iter()
        .map(|persona| persona.id().to_string())
        .filter(|id| !request.players.contains(id))
        .collect();
    let mut story = parse_authored(request.story.clone(), &taken).map_err(bad)?;
    if let Some(twice) = players
        .iter()
        .find(|player| story.characters.iter().any(|seen| seen.id == player.id))
    {
        return Err(bad(malformed(format!(
            "'{}' is a player's hero and a character of the story",
            twice.id
        ))));
    }
    story.characters.extend(players);
    let _writing = routes.story_write.lock().await;
    keep_story(routes, &story).await?;
    *routes
        .stretch
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Stretch::default();
    routes.app.record_line(format!(
        "PERSONA story_authored characters={} players={} scenes={} beats={} evidence={} \
         duration_ms={}",
        story.characters.len(),
        request.players.len(),
        story.scenes.len(),
        story.beats.len(),
        story.evidence.len(),
        started.elapsed().as_millis()
    ));
    Ok(story)
}

/// What one moves question is read against: the story as asked, the scene, who is there (all
/// under handles) and the names the characters go by (for the names judge only).
struct MovesQuestion<'a> {
    app: &'a AppState,
    handles: &'a Handles,
    asked: &'a Story,
    scene: &'a str,
    present: &'a [String],
    names: &'a [String],
}

/// Asks the moves question once. An answer its reader refuses, or whose goals or exhibits call
/// someone by name (the names judge), is `Ok(Err(why))`, so it can be asked again with why.
async fn ask_moves(
    route: &TextRoute,
    facts: Value,
    moves: &MovesQuestion<'_>,
) -> Result<Result<Story, StoryError>, StoryRouteError> {
    let question = Question {
        operation: "story_moves",
        instruction: MOVES_INSTRUCTION,
        schema: moves_answer_schema(),
    };
    let read = |answer: &Value| parse_moves(answer, moves.asked, (moves.scene, moves.present));
    let story = match ask_once(route, &question, facts, read).await? {
        Ok(story) => story,
        Err(cause) => return Ok(Err(cause)),
    };
    let texts = scene_texts(&story, moves.scene);
    // A handle in a goal would point at someone else in the speaker's own prompt.
    if texts.iter().any(|text| moves.handles.carried_by(text)) {
        return Ok(Err(malformed(
            "a goal or exhibit calls someone by a handle (person-N); say them by their look",
        )));
    }
    let named = names_in(route, &texts, moves.names).await?;
    moves.app.record_line(format!(
        "PERSONA story_names scene={} texts={} named={}",
        moves.scene,
        texts.len(),
        named.len()
    ));
    if named.is_empty() {
        return Ok(Ok(story));
    }
    let said: Vec<String> = named
        .iter()
        .map(|(index, name)| format!("'{}' calls someone {name}", texts[*index]))
        .collect();
    Ok(Err(malformed(format!(
        "a goal or exhibit names someone, though it is read by people who may not know them: {}",
        said.join("; ")
    ))))
}

/// The goals and exhibits of `scene` in `story`: the texts people in the scene are given.
fn scene_texts(story: &Story, scene: &str) -> Vec<String> {
    let mut texts = Vec::new();
    for beat in story.beats.iter().filter(|beat| beat.scene == scene) {
        texts.extend(beat.moves.iter().map(|step| step.goal.clone()));
        texts.extend(beat.exhibits.iter().filter_map(|piece| {
            story
                .evidence
                .iter()
                .find(|evidence| &evidence.id == piece)
                .map(|evidence| evidence.up_close.clone())
        }));
    }
    texts
}

/// Which of `texts` call someone by one of `names`, as the names judge reads them: each with
/// its index in `texts` and the name it uses. An index out of range refuses the answer, which is
/// asked again with every reason so far (`previous_refusal`), at most [`NAMES_ATTEMPTS`] times;
/// with no reading the texts stand as naming nobody, after one `PERSONA judge_gave_up
/// operation=story_names after=` line (the judge has no name to refuse them with).
pub(in crate::persona) async fn names_in(
    route: &TextRoute,
    texts: &[String],
    names: &[String],
) -> Result<Vec<(usize, String)>, StoryRouteError> {
    if texts.is_empty() {
        return Ok(Vec::new());
    }
    let schema = json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["naming"],
        "properties": {
            "naming": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["index", "name"],
                    "properties": {"index": {"type": "integer"}, "name": {"type": "string"}}
                }
            }
        }
    });
    let read = |answer: &Value| read_names(answer, texts.len());
    // An answer its reader refuses is asked again (each is a `TEXT rejected` line), never the end
    // of play (run 100: a blank name stopped the story).
    let mut facts = json!({"texts": texts, "names": names});
    let mut refusals: Vec<String> = Vec::new();
    for _ in 0..NAMES_ATTEMPTS {
        // A question asked again with why is a new operation, under a key of its own.
        let key = operation_key("story_names").map_err(|_| StoryRouteError::InvalidOperationKey)?;
        let question = text_request(
            route.profile(),
            NAMES_INSTRUCTION,
            facts.clone(),
            "story_names",
            schema.clone(),
        );
        match route.ask(&key, &question, read).await {
            Ok(asked) => return Ok(asked.value),
            Err(TextAskError::AnswerRefused(cause) | TextAskError::ReplayRefused(cause)) => {
                let cause = cause.to_string();
                if !refusals.contains(&cause) {
                    refusals.push(cause);
                }
                facts["previous_refusal"] = json!(refusals.join("; "));
            }
            Err(error) => return Err(error.into()),
        }
    }
    route.record_line(crate::persona::story_next::gave_up_line("story_names"));
    Ok(Vec::new())
}

/// The stored story as the storyteller is asked about it (the moves question and the game
/// master): everyone under a `person-N` handle (an id may carry a name or a hidden part, so
/// `bought_guard` is never echoed into a goal), no character's name in the characters or the
/// cast, and who of the story is in the shown scene. Free text (the truth, the hook, guidance)
/// is the author's and keeps its names; the names judge keeps them out of what characters read.
pub(in crate::persona) struct AuthorView {
    pub(in crate::persona) stored: Story,
    pub(in crate::persona) handles: Handles,
    /// Each character's public side, under their handle and without their name.
    pub(in crate::persona) cast: Vec<PublicPersona>,
    /// The stored story under handles, every character's name blank.
    pub(in crate::persona) asked: Story,
    /// The handles of the story's characters among `present_ids`.
    pub(in crate::persona) present: Vec<String>,
    /// The names the characters go by, for the names judge only.
    pub(in crate::persona) names: Vec<String>,
}

/// The [`AuthorView`] of the stored story, with `present_ids` (the shown picture's ids) there,
/// and with them whoever is with the party beyond the picture ([`beyond_the_picture`]: its
/// companions, and everyone at a place played on a stand-in picture).
pub(in crate::persona) async fn author_view(
    routes: &StoryRoutes,
    present_ids: &[String],
) -> Result<AuthorView, StoryRouteError> {
    let path = story_path(&routes.app);
    let stored = crate::blocking::run_blocking(
        move || read_story(&path).map_err(bad),
        StoryRouteError::Stopped,
    )
    .await?;
    let handles = Handles::author(
        stored
            .characters
            .iter()
            .map(|character| character.id.as_str()),
    );
    // How each character looks and is spoken of, from their persona's public side.
    let mut cast = Vec::new();
    for character in &stored.characters {
        let persona = load_persona(&routes.app, &character.id)
            .await
            .map_err(|_| {
                bad(StoryError::UnknownCast {
                    id: character.id.clone(),
                })
            })?;
        let mut public = persona.brief(BriefScope::Listener).public;
        public.id = handles.shown(&public.id);
        public.display_name.clear();
        cast.push(public);
    }
    let mut asked = with_ids(stored.clone(), |id| handles.shown(id));
    for character in &mut asked.characters {
        character.name.clear();
    }
    // What was found is given by its pieces' ids where it is asked about: a finding's line is
    // said under its speaker's id, never a handle.
    asked.findings = Findings::default();
    // What is revealable is given as its own fact where it is asked about (`story_next`).
    asked.revealable = None;
    // Who is with the party is the host's record under ids: no question is told it whole.
    asked.company = Company::default();
    let beyond = beyond_the_picture(&stored);
    let present = stored
        .characters
        .iter()
        .filter(|character| present_ids.contains(&character.id) || beyond.contains(&character.id))
        .map(|character| handles.shown(&character.id))
        .collect();
    let names = stored
        .characters
        .iter()
        .map(|character| character.name.clone())
        .collect();
    Ok(AuthorView {
        stored,
        handles,
        cast,
        asked,
        present,
        names,
    })
}

/// Plots the moves of `request.scene` for the stored story and keeps them.
pub(super) async fn plot_moves(
    routes: &StoryRoutes,
    request: &MovesRequest,
) -> Result<Story, StoryRouteError> {
    let AuthorView {
        stored,
        handles,
        cast,
        mut asked,
        present,
        names,
    } = author_view(routes, &request.present).await?;
    if !stored.beats.iter().any(|beat| beat.scene == request.scene) {
        return Err(bad(malformed(format!(
            "the story has no beat in a scene called '{}'",
            request.scene
        ))));
    }
    let route = judge_route(&routes.text, request.model.as_deref())?;
    // The scene's beats go without their old moves: they are plotted afresh, not copied.
    for beat in &mut asked.beats {
        if beat.scene == request.scene {
            beat.moves.clear();
        }
    }
    // An exhibit's old look is not given either, or it is copied back with the names in it.
    for evidence in &mut asked.evidence {
        evidence.up_close.clear();
    }
    let beats: Vec<&StoryBeat> = asked
        .beats
        .iter()
        .filter(|beat| beat.scene == request.scene)
        .collect();
    if present.is_empty() {
        return Err(bad(malformed(
            "nobody of the story is in the shown scene".to_owned(),
        )));
    }
    let mut facts = json!({
        "story": asked, "cast": cast, "scene": request.scene, "beats": beats, "present": present
    });
    let started = Instant::now();
    let moves = MovesQuestion {
        app: &routes.app,
        handles: &handles,
        asked: &asked,
        scene: &request.scene,
        present: &present,
        names: &names,
    };
    // A refused answer is asked once more with why it was refused, as a backfill is.
    let story = match ask_moves(&route, facts.clone(), &moves).await? {
        Ok(story) => story,
        Err(cause) => {
            routes.app.record_line(format!(
                "PERSONA story_moves_retried scene={}",
                request.scene
            ));
            facts["previous_refusal"] = json!(cause.to_string());
            ask_moves(&route, facts, &moves).await?.map_err(bad)?
        }
    };
    // Every id of the answer was checked against the handles (`parse_moves`), so each maps back.
    let played = with_ids(story, |called| {
        handles.id_of(called).unwrap_or_else(|| called.to_owned())
    });
    // Only what the question answers is kept: this scene's beats and the look of what is on show
    // in it. The rest is the stored story as it is now, read again under the write lock: never
    // the view the question was asked with (run 96: saving that view blanked every name and every
    // other scene's exhibits), nor the copy read before the question (a sheet kept meanwhile
    // would be lost).
    let _writing = routes.story_write.lock().await;
    let path = story_path(&routes.app);
    let scene = request.scene.clone();
    let story = crate::blocking::run_blocking(
        move || {
            let story = with_scene_moves(read_story(&path).map_err(bad)?, &played, &scene);
            write_story(&path, &story).map_err(bad)?;
            Ok(story)
        },
        StoryRouteError::Stopped,
    )
    .await?;
    routes.app.record_line(format!(
        "PERSONA story_moves scene={} moves={} duration_ms={}",
        request.scene,
        story
            .beats
            .iter()
            .filter(|beat| beat.scene == request.scene)
            .map(|beat| beat.moves.len())
            .sum::<usize>(),
        started.elapsed().as_millis()
    ));
    Ok(story)
}
