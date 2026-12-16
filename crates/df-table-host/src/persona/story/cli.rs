//! Dev CLI client commands for `persona story plot|author|show|apply|reset|moves|beats`.

use df_content::persona::PersonaEdit;
use df_content::persona::backfill::NarrativeGuidance;

use crate::dev::DevError;
use crate::dev_client::{get_json, post_json, reply_value};
use crate::dev_http::DevReply;
use crate::locate::request::{LabelRequest, LocateReply, StoredLayout};
use crate::persona::request::{GenerateRequest, Generation, GuideRequest, Guided, PersonaReply};
use crate::persona::routes::path as persona_path;
use crate::persona::story_present::beyond_the_picture;
use crate::persona::story_way::{phase_shown, ways_shown};

use super::types::{
    AuthorRequest, MovesRequest, PERSONA_STORY, PERSONA_STORY_AUTHOR, PERSONA_STORY_MOVES,
    PERSONA_STORY_RESET, Story, StoryBeat, StoryCharacter, StoryReply, StoryRequest,
};

/// `persona story plot`: plots the story and shows it.
pub(in crate::persona) async fn plot_story(
    port: u16,
    request: StoryRequest,
) -> Result<String, DevError> {
    let reply: StoryReply = post_json(port, PERSONA_STORY, &request).await?;
    Ok(shown(&reply_value(reply)?))
}

/// `persona story author <file> players=<id>,..`: keeps the story the file writes and shows it.
pub(in crate::persona) async fn author_story(
    port: u16,
    request: AuthorRequest,
) -> Result<String, DevError> {
    let reply: StoryReply = post_json(port, PERSONA_STORY_AUTHOR, &request).await?;
    Ok(shown(&reply_value(reply)?))
}

/// `persona story show`: the stored plot.
pub(in crate::persona) async fn show_story(port: u16) -> Result<String, DevError> {
    let reply: StoryReply = get_json(port, PERSONA_STORY).await?;
    Ok(shown(&reply_value(reply)?))
}

/// `persona story reset`: clears the run's play state, keeping the plot and its sheets.
pub(in crate::persona) async fn reset_story(port: u16) -> Result<String, DevError> {
    let response = crate::dev_client::post(port, PERSONA_STORY_RESET, "").await?;
    let reply: StoryReply = crate::dev_client::read_answer(&response)?;
    let story = reply_value(reply)?;
    Ok(format!(
        "story reset: {} (play cleared; plot and {} reference sheet(s) kept)",
        story.title,
        story.items.len()
    ))
}

/// `persona story moves <scene>`: the storyteller plots the moves of one scene of the stored
/// story; they are shown as `persona story beats` shows them.
pub(in crate::persona) async fn plot_scene_moves(
    port: u16,
    scene: String,
    model: Option<String>,
) -> Result<String, DevError> {
    // Who is there is who the shown picture holds: show the scene's picture first.
    let (_, present) = scene_cast(port).await?;
    let request = MovesRequest {
        scene: scene.clone(),
        present,
        model,
    };
    let reply: StoryReply = post_json(port, PERSONA_STORY_MOVES, &request).await?;
    reply_value(reply)?;
    scene_beats(port, scene).await
}

/// `persona story beats <scene>`: the moves of the scene's beats as the market runner's beats
/// (`@keeper <who leads>` and one `speaker | goal` a move), so the scene plays from the plot.
pub(in crate::persona) async fn scene_beats(port: u16, scene: String) -> Result<String, DevError> {
    let reply: StoryReply = get_json(port, PERSONA_STORY).await?;
    let story = reply_value(reply)?;
    let beats: Vec<&StoryBeat> = story
        .beats
        .iter()
        .filter(|beat| beat.scene == scene)
        .collect();
    let mut text = vec![format!("# {} — the {scene}, from the plot", story.title)];
    if let Some(first) = beats.first().filter(|first| !first.leads.is_empty()) {
        text.push(format!("@keeper {}", first.leads));
    }
    // What is in sight there, for the camera (the runner adds it to the frames' scene), and its
    // score. The scene's danger is not given: it is the storyteller's, and nobody there is told it.
    if let Some(place) = story.scenes.iter().find(|place| place.id == scene) {
        text.extend(
            place
                .dressing
                .iter()
                .map(|thing| format!("@dressing {thing}")),
        );
        if !place.music.is_empty() {
            text.push(format!("@music {}", place.music));
        }
    }
    for beat in beats {
        text.push(format!("# {}: {}", beat.id, beat.happens));
        // What is on show, as anyone there sees it up close (the runner adds it to every
        // situation of the scene).
        for piece in &beat.exhibits {
            if let Some(evidence) = story.evidence.iter().find(|seen| &seen.id == piece) {
                // Only the up-close look, written to name nobody: `what` is the plot's own words.
                text.push(format!("@exhibit {}", evidence.up_close));
            }
        }
        for step in &beat.moves {
            text.push(format!("{} | {}", step.speaker, step.goal));
        }
    }
    Ok(text.join("\n"))
}

/// The plot as the operator reads it, the truth included.
fn shown(story: &Story) -> String {
    let mut text = vec![
        format!("story: {}", story.title),
        format!("  hook (public): {}", story.hook),
        format!("  truth (tooling only): {}", story.truth),
        format!("  culprit: {} — {}", story.culprit, story.motive),
    ];
    for character in &story.characters {
        text.push(format!(
            "  {} {} ({}{}): {}",
            character.id,
            character.name,
            character.part,
            if character.new { ", new" } else { "" },
            character.role
        ));
    }
    for evidence in &story.evidence {
        text.push(format!(
            "  evidence {} by {}: {} (flaw: {})",
            evidence.id, evidence.planted_by, evidence.what, evidence.flaw
        ));
    }
    for beat in &story.beats {
        text.push(format!(
            "  beat {} [{}]: {} (turns on: {})",
            beat.id, beat.scene, beat.happens, beat.turns_on
        ));
    }
    text.extend(ways_shown(story));
    text.push(phase_shown(story.phase.as_ref()));
    // What play has found so far, as the clue route kept it.
    for (found, how) in [
        (&story.findings.seen, "seen"),
        (&story.findings.worked_out, "worked out"),
    ] {
        text.extend(
            found
                .iter()
                .map(|found| format!("  {how} {} at {}", found.piece, found.place)),
        );
    }
    text.join("\n")
}

/// `persona story apply`: gives every character of the plot that is in the shown scene its own
/// guidance and secrets, and only its own: a new character's persona is generated from it (its
/// name is established by the guidance), a character with a persona (a new one's kept from
/// before included) gets it through a guided
/// backfill of its private backstory, and the plot's secrets are put into the persona's. A
/// character not in the scene yet is left for a later apply.
pub(in crate::persona) async fn apply_story(
    port: u16,
    model: Option<String>,
) -> Result<String, DevError> {
    let reply: StoryReply = get_json(port, PERSONA_STORY).await?;
    let story = reply_value(reply)?;
    // Who is with the party beyond the picture is in the scene too: a place played on a
    // stand-in picture shows nobody, and its people still get their part.
    let (picture, painted) = picture_cast(port).await?;
    let mut in_scene = painted.clone();
    in_scene.extend(beyond_the_picture(&story));
    let mut text = vec![format!("story: {}", story.title)];
    for character in &story.characters {
        if !in_scene.contains(&character.id) {
            text.push(format!(
                "  {}: not in the scene yet, left for later",
                character.id
            ));
            continue;
        }
        let guidance = guidance_with_backstory(&story, character);
        let done = if character.new {
            let request = GenerateRequest {
                character: character.id.clone(),
                // Who they are and, when the author said, how they look: the persona's job is
                // written to agree with the pictures.
                hint: Some([character.role.as_str(), character.look.as_str()].join(" ")),
                guidance: Some(guidance.clone()),
                model: model.clone(),
                overwrite: false,
                unplaced: false,
                names_taken: Vec::new(),
                as_painted: None,
            };
            let reply: PersonaReply<Generation> =
                post_json(port, persona_path::PERSONA_GENERATE, &request).await?;
            let (written, persona) = match reply_value(reply)? {
                Generation::Generated { persona, .. } => {
                    ("persona written from its guidance".to_owned(), persona)
                }
                // A persona kept from before (written plain, before the plot gave it a part) gets
                // its part as a player's does: its job and look, which the plates identify it
                // by, and the names it has learned stay (a framer kept plain never struck).
                Generation::KeptExisting { persona } => {
                    let guided =
                        give_guidance(port, &story.title, &character.id, guidance, &model).await?;
                    (format!("a persona was already kept; {guided}"), persona)
                }
            };
            // The picture names them as their persona does, so their tag and bubble show it: the
            // scan named their region before they had a persona (the guards showed their ids).
            // Someone the picture does not hold has no region to name.
            match picture.as_ref().filter(|_| painted.contains(&character.id)) {
                Some(picture) => {
                    let label = LabelRequest {
                        picture: picture.clone(),
                        region: character.id.clone(),
                        label: Some(character.id.clone()),
                        display_name: Some(persona.display_name.clone()),
                    };
                    let labelled: LocateReply<StoredLayout> =
                        post_json(port, crate::locate::routes::path::LOCATE_LABEL, &label).await?;
                    reply_value(labelled)?;
                    format!("{written}; shown as {} in {picture}", persona.display_name)
                }
                None => format!("{written}; not in the shown picture"),
            }
        } else {
            give_guidance(port, &story.title, &character.id, guidance, &model).await?
        };
        // The plot's secrets become the persona's own (an id put again replaces it), so the
        // persona engine keeps them and judges when each may be let out.
        let secrets = if character.secrets.is_empty() {
            String::new()
        } else {
            let id = crate::persona::cli::id_word(&character.id).map_err(DevError::Command)?;
            let edits = character
                .secrets
                .iter()
                .map(|secret| PersonaEdit::PutSecret {
                    secret: secret.clone(),
                })
                .collect();
            crate::persona::cli::send_edits(port, &id, edits).await?;
            format!("; {} secret(s) kept", character.secrets.len())
        };
        text.push(format!(
            "  {} ({}): {done}{secrets}",
            character.id, character.part
        ));
    }
    Ok(text.join("\n"))
}

/// Builds the [`NarrativeGuidance`] applied to `character`'s persona: their name, their authored
/// guidance, their structured personal backstory (history, interests, values, sore spots), and
/// any cast bonds they directly hold (or public bonds that touch them).
pub(in crate::persona) fn guidance_with_backstory(
    story: &Story,
    character: &StoryCharacter,
) -> NarrativeGuidance {
    let mut guidance = character.guidance.clone();
    guidance
        .must_establish
        .insert(0, format!("Their name is {}.", character.name));
    if !character.backstory.history.trim().is_empty() {
        guidance.must_establish.push(format!(
            "Personal history: {}",
            character.backstory.history.trim()
        ));
    }
    if !character.backstory.interests.is_empty() {
        guidance.must_establish.push(format!(
            "Personal tastes and interests they enjoy discussing: {}.",
            character.backstory.interests.join("; ")
        ));
    }
    if !character.backstory.values.is_empty() {
        guidance.must_establish.push(format!(
            "What they value most: {}.",
            character.backstory.values.join("; ")
        ));
    }
    if !character.backstory.sore_spots.is_empty() {
        guidance.must_establish.push(format!(
            "Flaws or sore spots: {}.",
            character.backstory.sore_spots.join("; ")
        ));
    }
    for bond in &story.bonds {
        let name_of = |id: &str| -> String {
            story
                .characters
                .iter()
                .find(|other| other.id == id)
                .map_or_else(|| id.to_owned(), |other| other.name.clone())
        };
        if bond.from == character.id {
            guidance.must_establish.push(format!(
                "Relationship with {} ({}): {}",
                name_of(&bond.to),
                bond.kind,
                bond.history
            ));
        } else if bond.to == character.id && bond.public {
            guidance.must_establish.push(format!(
                "Known relationship with {} ({}): {}",
                name_of(&bond.from),
                bond.kind,
                bond.history
            ));
        }
    }
    guidance
}

/// Gives the kept persona of `character` its `guidance` for the story titled `title`, through a
/// guided backfill of its private backstory, which only adds (its name, job and look stay as they
/// are). The host judges and fills it once and keeps it as given: a second apply of the same plot
/// asks nothing and adds nothing.
async fn give_guidance(
    port: u16,
    title: &str,
    character: &str,
    guidance: NarrativeGuidance,
    model: &Option<String>,
) -> Result<String, DevError> {
    let request = GuideRequest {
        character: character.to_owned(),
        topic: format!("what they know, want and fear as {title} begins, before any of its scenes"),
        guidance,
        model: model.clone(),
    };
    let reply: PersonaReply<Guided> =
        post_json(port, persona_path::PERSONA_GUIDE, &request).await?;
    Ok(match reply_value(reply)? {
        Guided::AlreadyGiven => "its guidance was given before; nothing added".to_owned(),
        Guided::Held => "already holds its guidance; nothing added".to_owned(),
        Guided::Backfilled { edits, .. } => format!("{edits} edit(s) from its guidance"),
    })
}

/// The shown scene's picture and the ids of its named characters, with a persona or not.
async fn scene_cast(port: u16) -> Result<(String, Vec<String>), DevError> {
    let listed: crate::cast::request::CastReply<crate::cast::request::CastList> =
        get_json(port, crate::cast::routes::path::CAST).await?;
    let cast = reply_value(listed)?;
    let ids = cast.members.into_iter().map(|member| member.name).collect();
    Ok((cast.picture, ids))
}

/// Who the shown picture holds, for `persona story next`, `persona story phase` and `persona
/// story apply`: the picture and the ids of its named characters, and no picture and nobody
/// when it has no scan to name anyone (a place played on a stand-in picture: the host adds who
/// is there, `author_view`). Any other failure is the command's.
pub(in crate::persona) async fn picture_cast(
    port: u16,
) -> Result<(Option<String>, Vec<String>), DevError> {
    use crate::cast::request::{CastError, CastList, CastReply};
    use crate::shown_scene::ShownSceneError;
    let listed: CastReply<CastList> = get_json(port, crate::cast::routes::path::CAST).await?;
    if let DevReply::Rejected {
        error:
            CastError::Shown {
                cause: ShownSceneError::NoLayout { .. } | ShownSceneError::NoBackdrop,
            },
        ..
    } = &listed
    {
        return Ok((None, Vec::new()));
    }
    let cast = reply_value(listed)?;
    let ids = cast.members.into_iter().map(|member| member.name).collect();
    Ok((Some(cast.picture), ids))
}
