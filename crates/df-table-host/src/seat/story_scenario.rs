//! The story's scenario: when the adventure picked in the lobby is a story, Start plays the stored
//! story (`persona/story.json`, kept by the New adventure chooser, `adventure`) instead of the
//! table's free-roam beats (`scenario`).
//!
//! `write` seats the party's heroes as the story's players (`persona::story::seat_heroes`: the
//! heroes of an earlier day leave it and its play state is cleared) and writes a beats file for
//! the dev runner under the scenario directory, generated from the story alone (any stored
//! story: the shipped sampler, a rolled plot or the host's own): `@flow <first place>`, the frame
//! watch's options, and for every place its plate's name, what its pictures show and where
//! everyone is (`@place`, `@place_scene`, `@place_situation`), then one `@story_cast <id> | <name>
//! | <role>[ | <look>]` line for every character that is no player (the look when the story's
//! author gave one, `StoryCharacter::look`). The runner plays it as the
//! storyteller's flow from the phones (`play_story` in `development/market-thread.sh`).
//!
//! A place's plate is named `<key>-<place>.png`, where the key is made of the plot and the
//! party's locked looks: the same story played again by the same heroes finds its plates in the
//! media library, and another story or party never does. The runner makes a plate that the
//! library does not hold.
//!
//! One line: `SCENARIO story places= characters= players= beats=` (counts and the file, never
//! story text), and `SCENARIO story_players_removed count= ids=` when the plot had written a
//! player of its own, who leaves at Start. A story that cannot be read or has no place is the
//! cause key `no_story`.

use std::path::PathBuf;
use std::sync::Arc;

use super::scenario::{SCENARIO_DIRECTORY, hero_of_persona};
use crate::blocking::run_blocking;
use crate::io_cause::IoCause;
use crate::persona::story::{Story, seat_heroes, story_path};
use crate::state::AppState;

// TODO(DEV-12): tests owed: a Start with the story adventure picked launching the runner on the
// generated beats (the `SCENARIO started adventure=story beats=` line and the child's argument),
// and a live day of the shipped sampler from one and from two phones.

/// The cause key of a day that did not start because no story stands to play.
pub(crate) const NO_STORY: &str = "no_story";

/// One hero of the party as the story takes it.
#[derive(Debug, Clone)]
pub(crate) struct StoryHero {
    /// The persona the hero plays the day as.
    pub(crate) persona: String,
    /// The name the hero is shown by.
    pub(crate) name: String,
    /// The key of the hero's locked look (`scenario::look_key`).
    pub(crate) look_key: String,
}

/// `text` on one line, as a beats directive takes it.
fn one_line(text: &str) -> String {
    text.replace(['\n', '\r'], " ").trim().to_owned()
}

/// `text` as one field of a `|`-separated directive.
fn one_field(text: &str) -> String {
    one_line(text).replace('|', "/")
}

/// The name the plates of `story` played by `heroes` are kept under: the plot (its title, places
/// and characters) and the party's locked looks, as a short key.
pub(crate) fn plates_key(story: &Story, heroes: &[StoryHero]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(story.title.as_bytes());
    for scene in &story.scenes {
        hasher.update(format!("\nplace {} {}", scene.id, scene.place).as_bytes());
        for thing in &scene.dressing {
            hasher.update(format!("\nthing {thing}").as_bytes());
        }
    }
    for character in &story.characters {
        hasher.update(format!("\ncharacter {} {}", character.id, character.role).as_bytes());
        // Told a look, a character is drawn another way: plates made without it are not theirs.
        if !character.look.is_empty() {
            hasher.update(format!("\nlook {}", character.look).as_bytes());
        }
    }
    for hero in heroes {
        hasher.update(format!("\nhero {} {}", hero.persona, hero.look_key).as_bytes());
    }
    let digest = hasher.finalize();
    format!(
        "story-{}",
        df_playground::seat::wire::hex_digits(&digest[..4])
    )
}

/// The beats the runner plays `story` from, its places' plates named under `plates`
/// (`plates_key`); none when the story has no place to play.
pub(crate) fn beats_of(story: &Story, plates: &str) -> Option<String> {
    beats_of_from(story, plates, None)
}

/// Like [`beats_of`], starting `@flow` at `start_place` when given (for resuming a saved story).
pub(crate) fn beats_of_from(
    story: &Story,
    plates: &str,
    start_place: Option<&str>,
) -> Option<String> {
    let first = start_place
        .and_then(|id| story.scenes.iter().find(|scene| scene.id == id))
        .or_else(|| story.scenes.first())?;
    let mut lines = vec![
        "# The story's scenario, written by the host at Start from the stored story".to_owned(),
        "# (crates/df-table-host/src/seat/story_scenario.rs): the storyteller's flow, played from"
            .to_owned(),
        "# the phones by the seated heroes. Written anew at every Start; never edited by hand."
            .to_owned(),
        format!("@flow {}", first.id),
        format!("@frames frames={plates}"),
        "@frames every=60".to_owned(),
        // One scheduled plate at a time, a slot apart, and no plate cued by a line (`gate=100`):
        // a close-up of a found clue still paints beside it.
        "@frames parallel=1".to_owned(),
        "@frames gate=100".to_owned(),
        "@frames insert_hold=20".to_owned(),
    ];
    for scene in &story.scenes {
        let place = one_line(&scene.place);
        lines.push(format!("@place {} {plates}-{}.png", scene.id, scene.id));
        lines.push(format!("@place_scene {} {place}", scene.id));
        lines.push(format!(
            "@place_situation {} Where you are: {place}",
            scene.id
        ));
    }
    for character in &story.characters {
        if character.is_player() {
            continue;
        }
        // The look the author gave them comes last, when they gave one: the runner's plates
        // describe them by it, ahead of who they are.
        let look = Some(one_field(&character.look))
            .filter(|look| !look.is_empty())
            .map(|look| format!(" | {look}"))
            .unwrap_or_default();
        lines.push(format!(
            "@story_cast {} | {} | {}{look}",
            character.id,
            one_field(&character.name),
            one_field(&character.role)
        ));
    }
    lines.push(String::new());
    Some(lines.join("\n"))
}

/// Seats `heroes` as the stored story's players and writes the story's beats for the day stamped
/// `stamp`; the beats file. `Err` is the cause key of a day that cannot start: `no_story`, or a
/// file's.
pub(crate) async fn write(
    app: &Arc<AppState>,
    heroes: Vec<StoryHero>,
    stamp: u128,
) -> Result<PathBuf, &'static str> {
    let story = story_path(app);
    let beats = PathBuf::from(format!("{SCENARIO_DIRECTORY}/story-{stamp}.beats"));
    let file = beats.clone();
    let written = run_blocking(
        move || {
            let players: Vec<(String, String)> = heroes
                .iter()
                .map(|hero| (hero.persona.clone(), hero.name.clone()))
                .collect();
            let seated = |id: &str| hero_of_persona(id).is_some();
            let (story, removed) = seat_heroes(&story, &players, seated).map_err(|_| NO_STORY)?;
            let text = beats_of(&story, &plates_key(&story, &heroes)).ok_or(NO_STORY)?;
            let io = |error: std::io::Error| IoCause::from_kind(error.kind()).key();
            std::fs::create_dir_all(SCENARIO_DIRECTORY).map_err(io)?;
            std::fs::write(&file, text).map_err(io)?;
            Ok((
                story.scenes.len(),
                story.characters.len(),
                players.len(),
                removed,
            ))
        },
        IoCause::Other.key(),
    )
    .await;
    match written {
        Ok((places, characters, players, removed)) => {
            // A player the plot wrote is no player of a seated table: it left the story.
            if !removed.is_empty() {
                app.record_line(format!(
                    "SCENARIO story_players_removed count={} ids={}",
                    removed.len(),
                    removed.join(",")
                ));
            }
            app.record_line(format!(
                "SCENARIO story places={places} characters={characters} players={players} \
                 beats={}",
                beats.display()
            ));
            Ok(beats)
        }
        Err(cause) => {
            app.record_line(format!("SCENARIO story_failed cause={cause}"));
            Err(cause)
        }
    }
}

/// Encodes `runner` as tab-separated lines for `development/market-thread.sh` to restore without
/// external JSON tools.
fn runner_resume_lines(runner: &super::saves::RunnerResumeState) -> String {
    let clean = |text: &str| text.replace(['\r', '\n', '\t'], " ");
    let mut lines = vec![
        format!("STEP\t{}", runner.step),
        format!("ARRIVED\t{}", runner.arrived),
        format!("OPENING\t{}", if runner.opening { "true" } else { "false" }),
    ];
    if let Some(after) = &runner.after {
        lines.push(format!("AFTER\t{}", clean(after)));
    }
    if let Some(struck) = &runner.story_struck {
        lines.push(format!("STRUCK\t{}", clean(struck)));
    }
    if let Some(stage) = &runner.stage {
        lines.push(format!("STAGE\t{}", clean(stage)));
    }
    if let Some(number) = runner.stage_number {
        lines.push(format!("STAGE_NUMBER\t{number}"));
    }
    if let Some(look) = &runner.stage_look {
        lines.push(format!("STAGE_LOOK\t{}", clean(look)));
    }
    for (place, ids) in &runner.place_presence {
        lines.push(format!(
            "PRESENT\t{}\t{}",
            clean(place),
            clean(&ids.join(" "))
        ));
    }
    for entry in &runner.history {
        lines.push(format!("HISTORY\t{}", clean(entry)));
    }
    lines.push(String::new());
    lines.join("\n")
}

/// Writes the beats file (starting `@flow` at `save.place_id`, preserving all play state) and the
/// runner resume state file for continuing `save` with `heroes`.
pub(crate) async fn write_resume(
    app: &Arc<AppState>,
    save: &super::saves::SavedAdventure,
    heroes: Vec<StoryHero>,
    stamp: u128,
) -> Result<(PathBuf, PathBuf), &'static str> {
    let beats = PathBuf::from(format!("{SCENARIO_DIRECTORY}/story-{stamp}.beats"));
    let resume_file = PathBuf::from(format!("{SCENARIO_DIRECTORY}/resume-{stamp}.state"));
    let beats_out = beats.clone();
    let resume_out = resume_file.clone();
    let story = save.story.clone();
    let place_id = save.place_id.clone();
    let runner = save.runner.clone();
    let written = run_blocking(
        move || {
            let text = beats_of_from(&story, &plates_key(&story, &heroes), Some(&place_id))
                .ok_or(NO_STORY)?;
            let resume_text = runner_resume_lines(&runner);
            let io = |error: std::io::Error| IoCause::from_kind(error.kind()).key();
            std::fs::create_dir_all(SCENARIO_DIRECTORY).map_err(io)?;
            std::fs::write(&beats_out, text).map_err(io)?;
            std::fs::write(&resume_out, resume_text).map_err(io)?;
            Ok((story.scenes.len(), story.characters.len(), heroes.len()))
        },
        IoCause::Other.key(),
    )
    .await;
    match written {
        Ok((places, characters, players)) => {
            app.record_line(format!(
                "SCENARIO story_resume id={} place={} places={places} characters={characters} \
                 players={players} beats={}",
                save.id,
                save.place_id,
                beats.display()
            ));
            Ok((beats, resume_file))
        }
        Err(cause) => {
            app.record_line(format!("SCENARIO story_failed cause={cause}"));
            Err(cause)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{StoryHero, beats_of, plates_key};
    use crate::persona::story::Story;

    const SHIPPED_SAMPLER: &str =
        include_str!("../../../../assets/playground/stories/the-bell-before-dusk.json");

    /// A stored story of two places, a townsman and one seated hero.
    fn story() -> Story {
        serde_json::from_value(serde_json::json!({
            "title": "The Vault", "hook": "h", "truth": "t", "culprit": "reeve", "motive": "m",
            "scenes": [
                {"id": "square", "place": "The market square\nat noon.", "dressing": ["A well"],
                 "danger": "d", "music": "m"},
                {"id": "vault", "place": "The vault under the hall.", "dressing": [],
                 "danger": "d", "music": "m"}
            ],
            "evidence": [], "beats": [],
            "characters": [
                {"id": "reeve", "name": "Oswin | Harrow", "new": true, "part": "framer",
                 "role": "The town reeve", "guidance": {}, "secrets": []},
                {"id": "hero-3", "name": "Kaelen", "new": false, "part": "player",
                 "role": "a hero of the party", "guidance": {}, "secrets": []}
            ]
        }))
        .expect("a story")
    }

    fn hero(look_key: &str) -> StoryHero {
        StoryHero {
            persona: "hero-3".to_owned(),
            name: "Kaelen".to_owned(),
            look_key: look_key.to_owned(),
        }
    }

    #[test]
    fn the_beats_flow_from_the_first_place_with_every_place_and_everyone_but_the_players() {
        let beats = beats_of(&story(), "story-ab12cd34").expect("the story has places");
        let directives: Vec<&str> = beats.lines().filter(|line| line.starts_with('@')).collect();
        assert_eq!(
            directives,
            [
                "@flow square",
                "@frames frames=story-ab12cd34",
                "@frames every=60",
                "@frames parallel=1",
                "@frames gate=100",
                "@frames insert_hold=20",
                "@place square story-ab12cd34-square.png",
                "@place_scene square The market square at noon.",
                "@place_situation square Where you are: The market square at noon.",
                "@place vault story-ab12cd34-vault.png",
                "@place_scene vault The vault under the hall.",
                "@place_situation vault Where you are: The vault under the hall.",
                "@story_cast reeve | Oswin / Harrow | The town reeve",
            ]
        );
        // Every other line is a comment: the runner plays no scripted beat of it.
        assert!(
            beats
                .lines()
                .all(|line| line.is_empty() || line.starts_with('@') || line.starts_with('#'))
        );
    }

    /// The runner's plate prompt says who is at a place by the fourth field of their
    /// `@story_cast` line when there is one (`One of the people there: <look>`), and the same
    /// words find them in the picture.
    #[test]
    fn a_character_given_a_look_carries_it_to_the_plates_and_into_their_key() {
        let mut told = story();
        let reeve = told
            .characters
            .iter_mut()
            .find(|character| character.id == "reeve")
            .expect("the reeve");
        reeve.look = "A tall man | near sixty.".to_owned();
        let beats = beats_of(&told, "story-ab12cd34").expect("the story has places");
        let cast = "@story_cast reeve | Oswin / Harrow | The town reeve | A tall man / near sixty.";
        assert!(beats.lines().any(|line| line == cast), "{beats}");
        assert_ne!(
            plates_key(&told, &[hero("aa")]),
            plates_key(&story(), &[hero("aa")]),
            "plates made before the look are not kept"
        );
    }

    #[test]
    fn a_story_with_no_place_has_no_beats() {
        let mut empty = story();
        empty.scenes.clear();
        assert!(beats_of(&empty, "story-ab12cd34").is_none());
    }

    #[test]
    fn the_plates_key_follows_the_plot_and_the_partys_looks() {
        let key = plates_key(&story(), &[hero("aa")]);
        assert!(key.starts_with("story-") && key.len() == "story-".len() + 8);
        assert_eq!(key, plates_key(&story(), &[hero("aa")]));
        assert_ne!(key, plates_key(&story(), &[hero("bb")]));
        let mut other = story();
        other.scenes[0].place = "The harbour.".to_owned();
        assert_ne!(key, plates_key(&other, &[hero("aa")]));
    }

    #[test]
    fn the_shipped_sampler_makes_beats_for_each_of_its_places_and_characters() {
        // The sampler as the chooser keeps it: the host adds `new` to each character. Its ways
        // are read by the story's own parser and are no part of the beats.
        let mut sampler: serde_json::Value =
            serde_json::from_str(SHIPPED_SAMPLER).expect("the sampler is JSON");
        sampler["ways"] = serde_json::json!([]);
        for character in sampler["characters"].as_array_mut().into_iter().flatten() {
            character["new"] = serde_json::json!(false);
        }
        let story: Story = serde_json::from_value(sampler).expect("the sampler reads");
        let beats = beats_of(&story, "story-00000000").expect("the sampler has places");
        let count = |directive: &str| {
            beats
                .lines()
                .filter(|line| line.starts_with(directive))
                .count()
        };
        assert_eq!(count("@flow "), 1);
        assert_eq!(count("@place "), story.scenes.len());
        assert_eq!(count("@place_scene "), story.scenes.len());
        assert_eq!(count("@place_situation "), story.scenes.len());
        assert_eq!(count("@story_cast "), story.characters.len());
        // Everyone of the sampler has a look, which the plates draw them by.
        let looks = beats
            .lines()
            .filter(|line| line.starts_with("@story_cast ") && line.matches(" | ").count() == 3)
            .count();
        assert_eq!(looks, story.characters.len());
        let elf = beats
            .lines()
            .find(|line| line.starts_with("@story_cast elf "))
            .expect("the mapmaker");
        assert!(elf.ends_with("a leather map case on a strap."), "{elf}");
    }
}
