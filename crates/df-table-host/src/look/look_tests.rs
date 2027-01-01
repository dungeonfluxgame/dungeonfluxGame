use serde_json::json;

use df_playground::look::wire::{
    BodyRegion, ControlValue, DetailKind, HeroPack, LockState, LookDetail, LookDraft, LookLockAsk,
    LookVersion, PackStatus, PictureFailure, VersionState,
};

use super::catalog::{PublicHero, built_in_studio, fill};
use super::jev::{DETAILS_INSTRUCTION, details_facts, details_schema, parse_details};
use super::request::{AnswerCause, LookError};
use super::store::StudioRecord;
use super::studio::{arrive, check_details, keep_in};
use crate::seat::{
    book::{HeroOwner, HeroRecord, Holder},
    key::KeyHash,
};
use crate::test_support::{STARTER_FILES, start};

fn scar() -> LookDetail {
    LookDetail {
        kind: DetailKind::Scar,
        place: BodyRegion::Face,
        what: "a jagged scar across the left cheek".to_owned(),
    }
}

fn elf() -> PublicHero {
    PublicHero {
        species: "elf".to_owned(),
        class: "wizard".to_owned(),
    }
}

fn version(id: u64, state: VersionState) -> LookVersion {
    LookVersion {
        id,
        parent: None,
        draft: LookDraft::default(),
        changes: Vec::new(),
        picture: None,
        state,
        asked_ms: 0,
        took_ms: None,
    }
}

#[test]
fn the_built_in_studio_file_reads_and_every_species_has_controls() {
    let studio = built_in_studio();
    for species in [
        "dragonborn",
        "dwarf",
        "elf",
        "gnome",
        "goliath",
        "halfling",
        "human",
        "orc",
        "tiefling",
    ] {
        assert!(!studio.controls(species, 1).unwrap().controls.is_empty());
    }
}

#[test]
fn the_change_list_names_only_what_changed_between_two_drafts() {
    let studio = built_in_studio();
    let before = studio.settle("elf", &LookDraft::default()).unwrap();
    let mut after = before.clone();
    after
        .values
        .insert("hair_length".to_owned(), ControlValue::Number(4));
    after.details.push(scar());
    let changes = studio.changes("elf", &before, &after).unwrap();
    assert_eq!(
        changes,
        vec![
            "hair length from short to shoulder-length".to_owned(),
            "add a jagged scar across the left cheek (scar on the face)".to_owned(),
        ]
    );
    assert!(studio.changes("elf", &after, &after).unwrap().is_empty());
}

#[test]
fn a_draft_with_a_control_the_species_lacks_or_a_value_out_of_range_is_refused() {
    let studio = built_in_studio();
    let mut horns = LookDraft::default();
    horns
        .values
        .insert("horns".to_owned(), ControlValue::Choice("ram".to_owned()));
    assert!(matches!(
        studio.settle("elf", &horns),
        Err(LookError::InvalidDraft { .. })
    ));
    let mut tall = LookDraft::default();
    tall.values
        .insert("height".to_owned(), ControlValue::Number(200));
    assert!(matches!(
        studio.settle("elf", &tall),
        Err(LookError::InvalidDraft { .. })
    ));
}

#[test]
fn a_late_result_after_a_newer_refine_is_stale_and_is_never_kept_ref_032() {
    let mut record = StudioRecord {
        next_version: 3,
        ..StudioRecord::default()
    };
    record.view.versions = vec![
        version(1, VersionState::Pending),
        version(2, VersionState::Pending),
    ];
    let late = arrive(&mut record, 1, Ok("look-1-v1.png".to_owned()), 40).unwrap();
    assert_eq!(late.state, VersionState::Stale);
    assert!(matches!(
        keep_in(&mut record, 1),
        Err(LookError::NotKeepable { version: 1, .. })
    ));
    assert_eq!(record.view.kept, None);
    let current = arrive(&mut record, 2, Ok("look-1-v2.png".to_owned()), 50).unwrap();
    assert_eq!(current.state, VersionState::Ready);
    assert_eq!(keep_in(&mut record, 2).unwrap(), None);
    assert_eq!(record.view.kept, Some(2));
}

#[test]
fn a_failed_refine_keeps_the_old_kept_version() {
    let mut record = StudioRecord::default();
    record.view.versions = vec![
        version(1, VersionState::Ready),
        version(2, VersionState::Pending),
    ];
    record.view.kept = Some(1);
    let failed = VersionState::Failed {
        cause: PictureFailure::Backend,
    };
    arrive(&mut record, 2, Err(failed), 10).unwrap();
    assert_eq!(record.view.kept, Some(1));
}

#[test]
fn details_read_against_the_closed_lists_and_unknown_keys_or_empty_words_are_refused() {
    let controls = built_in_studio().word_controls("human").unwrap();
    let parse_details = |answer: &serde_json::Value| {
        parse_details(answer, &controls).map(|read| (read.details, read.category))
    };
    let answer = json!({
        "controls": [],
        "details": [
            {"kind": "scar", "where": "face", "what": " a jagged scar across the left cheek "},
            {"kind": "scar", "where": "face", "what": "a jagged scar across the left cheek"},
            {"kind": "piercing", "where": "ears", "what": "three silver rings"}
        ],
        "category": "general"
    });
    let (details, category) = parse_details(&answer).unwrap();
    assert_eq!(details.len(), 2);
    assert_eq!(details[0], scar());
    assert_eq!(category.key(), "general");
    let unknown = json!({"controls": [],
        "details": [{"kind": "wings", "where": "back", "what": "bat wings"}],
        "category": "general"});
    assert!(matches!(
        parse_details(&unknown),
        Err(AnswerCause::UnknownKey { .. })
    ));
    let empty = json!({"controls": [],
        "details": [{"kind": "scar", "where": "face", "what": "  "}],
        "category": "general"});
    assert_eq!(parse_details(&empty), Err(AnswerCause::EmptyDetail));
    let category = json!({"controls": [], "details": [], "category": "spicy"});
    assert!(matches!(
        parse_details(&category),
        Err(AnswerCause::UnknownCategory { .. })
    ));
}

#[test]
fn the_heros_name_never_reaches_a_look_prompt() {
    let studio = built_in_studio();
    let hero = HeroRecord {
        id: 7,
        owner: HeroOwner::Friend { profile: 1 },
        name: "Thorin Oakenshield".to_owned(),
        species: "dwarf".to_owned(),
        class: "fighter".to_owned(),
        portrait: None,
        pack: HeroPack::default(),
        locked: true,
        look: None,
        legacy_sheet: None,
        legacy_ready: None,
        last_played_ms: None,
        account_id: None,
        chronicle: Vec::new(),
        carry_over: Default::default(),
        fears_and_scars: Vec::new(),
        backstory: Default::default(),
        base_backstory: Default::default(),
        base_picks: Default::default(),
        revision: 0,
    };
    let public = PublicHero::of(&hero);
    let mut draft = studio.settle("dwarf", &LookDraft::default()).unwrap();
    draft.details.push(scar());
    let description = studio.description(&public, &draft).unwrap();
    let first = studio.first_prompt(&description);
    let edit = studio.edit_prompt(
        &studio
            .changes("dwarf", &LookDraft::default(), &draft)
            .unwrap(),
    );
    for prompt in [&description, &first, &edit] {
        assert!(!prompt.contains("Thorin"), "{prompt}");
        assert!(!prompt.contains("Oakenshield"), "{prompt}");
    }
    assert!(first.contains("species dwarf, class fighter"));
}

#[test]
fn a_players_words_never_fill_a_placeholder() {
    assert_eq!(
        fill("add {detail}", &[("detail", "a {detail} tattoo")]),
        "add a {detail} tattoo"
    );
    assert_eq!(fill("{missing} stays", &[]), "{missing} stays");
}

#[test]
fn the_description_carries_species_class_controls_and_details() {
    let studio = built_in_studio();
    let mut draft = studio.settle("elf", &LookDraft::default()).unwrap();
    draft.details.push(scar());
    let description = studio.description(&elf(), &draft).unwrap();
    // Who the hero presents as is a control like the others, and the first one.
    assert!(
        description
            .starts_with("species elf, class wizard; an androgynous person; about 5 ft 6 in tall"),
        "{description}"
    );
    assert!(description.ends_with("a jagged scar across the left cheek (scar on the face)"));
}

#[tokio::test]
async fn a_lock_in_whose_sheet_fails_still_locks_the_hero_with_its_portrait_ref_059() {
    let running = start(&STARTER_FILES).await;
    let state = &running.state;
    let key = KeyHash::of("seat-key-for-the-lock-in-test");
    let hero = {
        let mut open = state.seats().open().await.unwrap();
        open.books().seat(&key, 1, Holder::Guest, "Ann", 0);
        let card = open
            .books()
            .add_hero(1, "Thorin", "dwarf", "fighter")
            .unwrap();
        open.books().choose_hero(&key, card.id).unwrap();
        card.id
    };
    let studio = state.look().cloned().unwrap();
    studio
        .with_record(state, 1, |record| {
            record.next_version = 2;
            record.hero = Some(hero);
            let mut kept = version(1, VersionState::Ready);
            kept.picture = Some("look-1-v1.png".to_owned());
            record.view.versions.push(kept);
            record.view.kept = Some(1);
            Ok(())
        })
        .await
        .unwrap();
    let ask = LookLockAsk {
        draft: LookDraft::default(),
    };
    // With no template the studio falls back to the portrait. The test image provider
    // refuses the sheet, and the original portrait must still be locked in.
    let view = studio.lock(state, 1, ask, true).await.unwrap();
    let lock = view.lock.unwrap();
    assert_eq!(lock.hero, hero);
    assert_eq!(
        lock.state,
        LockState::Locked {
            portrait: Some("look-1-v1.png".to_owned()),
            sheet: None,
        }
    );
    let mut open = state.seats().open().await.unwrap();
    let record = open.books().hero(hero).unwrap();
    assert!(record.locked);
    assert_eq!(record.portrait.as_deref(), Some("look-1-v1.png"));
    assert_eq!(
        record.pack.sheet,
        PackStatus::Failed {
            cause: PictureFailure::Backend
        }
    );
}
// TODO(DEV-12): a refine through the routes with a scripted Jev and a fake image backend: first
// render edits the base pose, a second edits the kept version with the base pose as a thing.
// TODO(DEV-12): pose candidates and choose through the routes write poses.json and copy the file.
// TODO(DEV-12): the phone's look routes take the seat from the key header, never the body.

#[test]
fn the_start_form_shows_an_example_picture_only_when_the_library_has_it() {
    let studio = built_in_studio();
    let options = studio.start_options(|picture| picture == "look-species-dwarf.png");
    let dwarf = options
        .species
        .iter()
        .find(|card| card.id == "dwarf")
        .unwrap();
    assert_eq!(dwarf.picture.as_deref(), Some("look-species-dwarf.png"));
    assert!(!dwarf.line.is_empty());
    let elf = options
        .species
        .iter()
        .find(|card| card.id == "elf")
        .unwrap();
    assert_eq!(elf.picture, None);
    assert_eq!(options.classes.len(), 12);
}

#[test]
fn a_roll_sets_every_control_within_its_values_with_one_or_two_details() {
    let studio = built_in_studio();
    let controls = studio.controls("tiefling", 1).unwrap().controls.len();
    for seed in 0..64 {
        let mut entropy = crate::adapters::SeededEntropy::new(seed);
        let rolled = studio
            .roll("tiefling", &LookDraft::default(), true, &mut entropy)
            .unwrap();
        assert_eq!(rolled.values.len(), controls);
        assert!((1..=2).contains(&rolled.details.len()));
        assert_eq!(studio.settle("tiefling", &rolled).unwrap(), rolled);
    }
}

#[test]
fn a_refine_rolls_only_the_controls_the_player_left_unset() {
    let studio = built_in_studio();
    let mut draft = LookDraft::default();
    draft
        .values
        .insert("build".to_owned(), ControlValue::Number(4));
    draft.details.push(scar());
    let mut entropy = crate::adapters::SeededEntropy::new(7);
    let rolled = studio.roll("elf", &draft, false, &mut entropy).unwrap();
    assert_eq!(rolled.values["build"], ControlValue::Number(4));
    assert_eq!(rolled.details, vec![scar()]);
    assert_eq!(
        rolled.values.len(),
        studio.controls("elf", 1).unwrap().controls.len()
    );
}
// TODO(DEV-12): an older heroes.json with `sheet`/`ready` loads them into the pack, and an item a
// stopped run left pending reads as missing.
// TODO(DEV-12): the reference route answers a seated hero's pack sheet for its persona id, and
// `ref-<id>.png` for a persona without one.

#[tokio::test]
async fn a_lock_in_whose_portrait_fails_still_locks_the_hero_in_ref_059() {
    let running = start(&STARTER_FILES).await;
    let state = &running.state;
    let key = KeyHash::of("seat-key-for-the-failed-portrait-test");
    let hero = {
        let mut open = state.seats().open().await.unwrap();
        open.books().seat(&key, 1, Holder::Guest, "Ann", 0);
        let card = open
            .books()
            .add_hero(1, "Thorin", "dwarf", "fighter")
            .unwrap();
        open.books().choose_hero(&key, card.id).unwrap();
        card.id
    };
    let studio = state.look().cloned().unwrap();
    let ask = LookLockAsk {
        draft: LookDraft::default(),
    };
    // No base pose is chosen, so no portrait can be made: the hero locks in without one.
    let view = studio.lock(state, 1, ask, true).await.unwrap();
    assert!(matches!(
        view.lock.unwrap().state,
        LockState::Locked { portrait: None, .. }
    ));
    let mut open = state.seats().open().await.unwrap();
    let record = open.books().hero(hero).unwrap();
    assert!(record.locked, "a hero whose portrait failed still plays");
    assert!(matches!(record.pack.portrait, PackStatus::Failed { .. }));
}

#[test]
fn a_detail_jev_did_not_read_never_reaches_a_picture() {
    let studio = built_in_studio();
    let mut record = StudioRecord::default();
    let mut draft = LookDraft::default();
    draft.details.push(scar());
    assert!(matches!(
        check_details(&studio, &record, &draft),
        Err(LookError::InvalidDraft { .. })
    ));
    record.read_details.push(scar());
    assert!(check_details(&studio, &record, &draft).is_ok());
}

#[tokio::test]
async fn a_locked_heros_details_are_read_for_the_sheet_and_the_runner() {
    let running = start(&STARTER_FILES).await;
    let state = &running.state;
    let key = KeyHash::of("seat-key-for-the-hero-look-test");
    let hero = {
        let mut open = state.seats().open().await.unwrap();
        open.books().seat(&key, 1, Holder::Guest, "Ann", 0);
        let card = open
            .books()
            .add_hero(1, "Thorin", "dwarf", "fighter")
            .unwrap();
        open.books().choose_hero(&key, card.id).unwrap();
        card.id
    };
    // The kept version's look is the one locked in.
    let mut draft = built_in_studio()
        .settle("dwarf", &LookDraft::default())
        .unwrap();
    draft.details.push(scar());
    let studio = state.look().cloned().unwrap();
    let kept_draft = draft.clone();
    studio
        .with_record(state, 1, move |record| {
            record.next_version = 2;
            record.hero = Some(hero);
            let mut kept = version(1, VersionState::Ready);
            kept.picture = Some("look-1-v1.png".to_owned());
            kept.draft = kept_draft;
            record.view.versions.push(kept);
            record.view.kept = Some(1);
            Ok(())
        })
        .await
        .unwrap();
    studio
        .lock(state, 1, LookLockAsk { draft }, true)
        .await
        .unwrap();
    let look = super::LookStudio::hero_look(state, 1).await.unwrap();
    assert_eq!(look.hero, hero);
    assert_eq!(
        look.details.as_deref(),
        Some("a jagged scar across the left cheek (scar on the face)")
    );
    assert!(look.look.is_some_and(|look| look.contains("jagged scar")));
    assert!(matches!(
        super::LookStudio::hero_look(state, 9).await,
        Err(LookError::Seat(_))
    ));
}

#[test]
fn the_details_schema_offers_the_studios_controls_and_their_options() {
    let studio = built_in_studio();
    let controls = studio.word_controls("human").unwrap();
    let schema = details_schema(&controls);
    let pair = &schema["properties"]["controls"]["items"]["properties"];
    let ids: Vec<&str> = pair["control"]["enum"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|id| id.as_str())
        .collect();
    // Every control of the hero but the height slider, from the studio file, presentation first.
    assert_eq!(ids.first(), Some(&"presentation"), "{ids:?}");
    for id in ["hair_colour", "eyes", "age", "hair_length"] {
        assert!(ids.contains(&id), "{id} in {ids:?}");
    }
    assert!(
        !ids.contains(&"height") && !ids.contains(&"horns"),
        "{ids:?}"
    );
    let options = pair["option"]["enum"].as_array().unwrap();
    for option in ["woman", "white", "grey", "1"] {
        assert!(options.contains(&json!(option)), "{option} in {options:?}");
    }
    // The facts give each control's options with their words.
    let facts = details_facts("words", "species human, class wizard", &controls);
    let presentation = &facts["controls"][0];
    assert_eq!(presentation["control"], "presentation");
    assert_eq!(presentation["options"][0]["words"], "a woman");
    let age = facts["controls"]
        .as_array()
        .unwrap()
        .iter()
        .find(|control| control["control"] == "age")
        .unwrap();
    assert_eq!(
        age["options"][4],
        json!({"option": "4", "words": "elderly"})
    );
}

#[test]
fn words_set_controls_and_a_pair_the_studio_does_not_have_is_dropped() {
    let controls = built_in_studio().word_controls("human").unwrap();
    let answer = json!({
        "controls": [
            {"control": "presentation", "option": "woman"},
            {"control": "hair_colour", "option": "white"},
            {"control": "eyes", "option": "grey"},
            {"control": "age", "option": "3"},
            {"control": "hair_length", "option": "1"},
            // An option of another control, a step past the end, a control set twice and a
            // species' extra the human does not have.
            {"control": "eyes", "option": "white"},
            {"control": "age", "option": "9"},
            {"control": "presentation", "option": "man"},
            {"control": "horns", "option": "curled"}
        ],
        "details": [
            {"kind": "other", "where": "face", "what": "round wire-rimmed spectacles"},
            {"kind": "other", "where": "right_hand",
             "what": "a tall wooden staff with a small brass lantern hanging from its crook"}
        ],
        "category": "general"
    });
    let read = parse_details(&answer, &controls).unwrap();
    assert_eq!(read.values.len(), 5, "{:?}", read.values);
    assert_eq!(
        read.values.get("presentation"),
        Some(&ControlValue::Choice("woman".to_owned()))
    );
    assert_eq!(
        read.values.get("hair_colour"),
        Some(&ControlValue::Choice("white".to_owned()))
    );
    assert_eq!(read.values.get("age"), Some(&ControlValue::Number(3)));
    assert_eq!(
        read.values.get("hair_length"),
        Some(&ControlValue::Number(1))
    );
    assert_eq!(read.dropped.len(), 4, "{:?}", read.dropped);
    assert!(
        read.dropped
            .contains(&("horns".to_owned(), "curled".to_owned()))
    );
    assert_eq!(read.details.len(), 2);
    // The values the words set settle as a draft of the hero, and reach the description.
    let draft = LookDraft {
        values: read.values,
        details: read.details,
    };
    let studio = built_in_studio();
    let settled = studio.settle("human", &draft).unwrap();
    let public = PublicHero {
        species: "human".to_owned(),
        class: "wizard".to_owned(),
    };
    let description = studio.description(&public, &settled).unwrap();
    for words in [
        "a woman",
        "white hair",
        "grey eyes",
        "older, greying",
        "cropped hair",
    ] {
        assert!(description.contains(words), "{words} in {description}");
    }
    assert!(description.contains("spectacles") && description.contains("lantern"));
}

#[test]
fn the_details_instruction_asks_for_every_visible_thing_and_for_controls_first() {
    for asked in [
        "nothing visible is left out",
        "every accessory or prop worn or carried",
        "spectacles",
        "a staff with a lantern",
        "twin daggers at the hips",
        "brass caps on horns",
        "Words a control covers never also become a detail",
        "put one pair in controls",
    ] {
        assert!(DETAILS_INSTRUCTION.contains(asked), "{asked}");
    }
}

/// A backend that makes pictures as far as the studio can tell (it is never asked for one).
struct Generating;

impl crate::imagegen::backend::ImageBackend for Generating {
    fn name(&self) -> &'static str {
        "test"
    }

    fn check(&self) -> Result<(), crate::imagegen::backend::BackendError> {
        Ok(())
    }

    fn generate<'a>(
        &'a self,
        _request: &'a crate::imagegen::BackendRequest,
        _deadline: std::time::Duration,
    ) -> futures_util::future::BoxFuture<
        'a,
        Result<crate::imagegen::GeneratedImage, crate::imagegen::backend::BackendError>,
    > {
        Box::pin(std::future::ready(Err(
            crate::imagegen::backend::BackendError::NotSwitchedOn,
        )))
    }
}

/// A studio over `backend` and the seat's key with one hero, a Dwarf Fighter, chosen at seat 1.
async fn studio_over(
    backend: std::sync::Arc<dyn crate::imagegen::backend::ImageBackend>,
    running: &crate::test_support::Running,
) -> (super::studio::LookStudio, u64) {
    let key = KeyHash::of("seat-key-for-the-no-picture-test");
    let hero = {
        let mut open = running.state.seats().open().await.unwrap();
        open.books().seat(&key, 1, Holder::Guest, "Ann", 0);
        let card = open
            .books()
            .add_hero(1, "Thorin", "dwarf", "fighter")
            .unwrap();
        open.books().choose_hero(&key, card.id).unwrap();
        card.id
    };
    let text = crate::text::TextRuntime::new(
        crate::text::BackendChoice::Codex(None),
        std::sync::Arc::new(|_| {}),
    );
    let generator = std::sync::Arc::new(crate::imagegen::ImageGenerator::new(backend));
    (
        super::studio::LookStudio::new(generator, std::sync::Arc::new(text)),
        hero,
    )
}

#[tokio::test]
async fn the_studio_says_why_no_picture_can_be_made_and_says_nothing_when_one_can() {
    use df_playground::look::wire::NoPicture;
    let running = start(&STARTER_FILES).await;
    let state = &running.state;
    let (off, _) = studio_over(
        std::sync::Arc::new(crate::imagegen::backend::SwitchedOff),
        &running,
    )
    .await;
    assert_eq!(
        off.view(state, 1).await.unwrap().no_picture,
        Some(NoPicture::ServiceOff)
    );
    // The service is on, but the test host's assets hold no base pose for the Dwarf's frame.
    let (on, _) = studio_over(std::sync::Arc::new(Generating), &running).await;
    assert_eq!(
        on.view(state, 1).await.unwrap().no_picture,
        Some(NoPicture::NoBasePose)
    );
}

#[tokio::test]
async fn a_hero_with_no_versions_resumes_its_own_studio_over_the_wire() {
    use df_playground::look::studio::{LookPage, LookPhase};
    use df_playground::look::wire::{LookControls, LookStudioView};
    let running = start(&STARTER_FILES).await;
    let state = &running.state;
    let (studio, _) = studio_over(std::sync::Arc::new(Generating), &running).await;
    // What the phone reads when it reopens: the seat's studio, then the controls of its hero.
    let view = studio.view(state, 1).await.unwrap();
    assert!(view.lock.is_none(), "the hero is not locked in");
    assert!(view.versions.is_empty(), "no picture was ever made");
    let controls = studio.controls(state, 1).await.unwrap();
    assert!(controls.hero_words.starts_with("Thorin"));
    let sent_view: LookStudioView =
        serde_json::from_str(&serde_json::to_string(&view).unwrap()).unwrap();
    let sent_controls: LookControls =
        serde_json::from_str(&serde_json::to_string(&controls).unwrap()).unwrap();
    let page = LookPage {
        studio: Some(sent_view),
        controls: Some(sent_controls),
        ..LookPage::default()
    };
    // The page is the hero's own studio, not the start form of a new hero.
    assert_eq!(page.phase(), LookPhase::Editing);
    assert_eq!(page.screen().heading, "Your look");
}

#[test]
fn every_start_card_has_its_own_icon_and_it_is_a_glyph_the_page_draws() {
    let options = built_in_studio().start_options(|_| false);
    for cards in [&options.species, &options.classes] {
        let mut seen = std::collections::BTreeSet::new();
        for card in cards {
            let icon = card.icon.as_deref().expect("a card names its icon");
            assert!(
                df_playground::overlay::Glyph::from_key(icon).is_some(),
                "{} names {icon}",
                card.id
            );
            assert!(seen.insert(icon.to_owned()), "{icon} is on two cards");
        }
    }
}

#[test]
fn a_studio_file_whose_card_names_an_unknown_icon_is_refused() {
    use super::catalog::parse_studio;
    use super::request::StudioCause;
    let built_in = include_str!("../../../../assets/playground/look/studio.json");
    let mut file: serde_json::Value = serde_json::from_str(built_in).unwrap();
    file["species"]["dwarf"]["icon"] = json!("no-such-glyph");
    let refused = parse_studio(&file.to_string()).expect_err("refused");
    assert!(matches!(
        refused,
        LookError::StudioRejected {
            cause: StudioCause::UnknownIcon { ref card, ref icon }
        } if card == "dwarf" && icon == "no-such-glyph"
    ));
}

#[test]
fn the_start_form_offers_the_srd_roster_and_the_studio_only_maps_it_to_looks() {
    let studio = built_in_studio();
    let options = studio.start_options(|_| false);
    let offers = df_rules::hero::hero_offers();
    let ids = |cards: &[df_playground::look::wire::StartCard]| -> Vec<String> {
        cards.iter().map(|card| card.id.clone()).collect()
    };
    let roster = |offers: &[df_rules::hero::HeroOffer]| -> Vec<String> {
        offers.iter().map(|offer| offer.id.clone()).collect()
    };
    assert_eq!(ids(&options.species), roster(&offers.species));
    assert_eq!(ids(&options.classes), roster(&offers.classes));
    // A species the SRD does not print is refused whatever the studio names.
    assert!(studio.check_start("tough-guy", "fighter").is_err());
    assert!(studio.check_start("elf", "artificer").is_err());
    assert!(studio.check_start("elf", "wizard").is_ok());
}

#[test]
fn a_studio_file_with_a_species_outside_the_srd_roster_or_missing_one_is_refused() {
    use super::catalog::parse_studio;
    use super::request::StudioCause;
    let built_in = include_str!("../../../../assets/playground/look/studio.json");
    let mut extra: serde_json::Value = serde_json::from_str(built_in).unwrap();
    let copy = extra["species"]["elf"].clone();
    extra["species"]["homebrew"] = copy;
    let error = parse_studio(&extra.to_string()).expect_err("refused");
    assert!(matches!(
        error,
        LookError::StudioRejected {
            cause: StudioCause::ExtraRoster { ref id, .. }
        } if id == "homebrew"
    ));
    let mut missing: serde_json::Value = serde_json::from_str(built_in).unwrap();
    missing["species"].as_object_mut().unwrap().remove("gnome");
    let error = parse_studio(&missing.to_string()).expect_err("refused");
    assert!(matches!(
        error,
        LookError::StudioRejected {
            cause: StudioCause::UnmappedRoster { ref id, .. }
        } if id == "gnome"
    ));
}

/// One exchange as the phone of `seat_key` with the loopback listener: the status and the JSON
/// body.
async fn as_phone(
    running: &crate::test_support::Running,
    method: &str,
    path: &str,
    seat_key: &str,
    body: &str,
) -> (String, serde_json::Value) {
    use df_playground::path::SEAT_KEY_HEADER;
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n{SEAT_KEY_HEADER}: {seat_key}\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let answer = crate::test_support::raw_exchange(running.port, &request).await;
    let status = answer.split(' ').nth(1).unwrap_or("").to_owned();
    let json = answer
        .split_once("\r\n\r\n")
        .and_then(|(_, body)| serde_json::from_str(body).ok())
        .unwrap_or(serde_json::Value::Null);
    (status, json)
}

/// A held seat is rejected by the custody fence BEFORE executing any look mutation (`roll`,
/// `reopen`, `again`, `keep`, `discard`, etc.): the phone receives 503 `withheld` and hero look
/// state on disk is never modified while held.
#[tokio::test]
async fn a_held_seat_is_never_answered_a_look_success() {
    use crate::engine::fence::{FenceUpdate, HoldKey};
    use df_playground::path::{
        PLAY_JOIN, PLAY_LOOK, PLAY_LOOK_AGAIN, PLAY_LOOK_DISCARD, PLAY_LOOK_KEEP, PLAY_LOOK_REOPEN,
        PLAY_LOOK_ROLL, PLAY_LOOK_START,
    };
    use df_table::identity::SeatId;
    let running = start(&STARTER_FILES).await;
    let phone = df_playground::seat::wire::hex_digits(&[7; 32]);
    let join = json!({ "kind": "guest", "name": "Ann", "code": running.state.seats().room_code() })
        .to_string();
    let (status, joined) = as_phone(&running, "POST", PLAY_JOIN, &phone, &join).await;
    assert_eq!(status, "200", "{joined}");
    let start_body =
        json!({ "name": "Thorin", "species": "dwarf", "class": "fighter" }).to_string();
    let (status, started) = as_phone(&running, "POST", PLAY_LOOK_START, &phone, &start_body).await;
    assert_eq!(status, "200", "{started}");
    let (status, rolled) = as_phone(&running, "POST", PLAY_LOOK_ROLL, &phone, "{}").await;
    assert_eq!(status, "200", "a seat not held is answered: {rolled}");
    let (status, before_hold) = as_phone(&running, "GET", PLAY_LOOK, &phone, "").await;
    assert_eq!(status, "200", "{before_hold}");

    let engine = running.state.engine().expect("the dev engine runs");
    let hold = HoldKey::SeatHeld {
        seat: SeatId::new(1),
    };
    engine
        .fence(FenceUpdate::Hold { hold })
        .await
        .expect("applied");
    for (path, body) in [
        (PLAY_LOOK_ROLL, "{}"),
        (PLAY_LOOK_REOPEN, "{}"),
        (PLAY_LOOK_AGAIN, "{}"),
        (PLAY_LOOK_KEEP, "{}"),
        (PLAY_LOOK_DISCARD, "{}"),
    ] {
        let (status, reply) = as_phone(&running, "POST", path, &phone, body).await;
        assert_eq!(status, "503", "held POST {path}: {reply}");
        assert_eq!(
            reply["error"]["cause"]["error"], "withheld",
            "held POST {path} must fail before execution with withheld: {reply}"
        );
    }
    let (status, read) = as_phone(&running, "GET", PLAY_LOOK, &phone, "").await;
    assert_eq!(status, "503", "{read}");
    assert_eq!(read["error"]["cause"]["error"], "withheld", "{read}");

    engine
        .fence(FenceUpdate::Clear { hold })
        .await
        .expect("cleared");
    let (status, read) = as_phone(&running, "GET", PLAY_LOOK, &phone, "").await;
    assert_eq!(status, "200", "after the hold the seat is answered: {read}");
    assert_eq!(
        read["value"]["details"], before_hold["value"]["details"],
        "held look mutations must not have altered hero look state"
    );
}

/// A lock-in whose hero the library cannot keep is not a lock-in: the studio opens again for
/// another Lock in, and the phone is never shown its success screen.
#[tokio::test]
async fn a_lock_in_the_hero_library_cannot_keep_opens_the_studio_again() {
    let running = start(&STARTER_FILES).await;
    let state = &running.state;
    let key = KeyHash::of("seat-key-for-the-failed-lock-in-test");
    let hero = {
        let mut open = state.seats().open().await.unwrap();
        open.books().seat(&key, 1, Holder::Guest, "Ann", 0);
        let card = open
            .books()
            .add_hero(1, "Thorin", "dwarf", "fighter")
            .unwrap();
        open.books().choose_hero(&key, card.id).unwrap();
        card.id
    };
    let studio = state.look().cloned().unwrap();
    studio
        .with_record(state, 1, |record| {
            record.next_version = 2;
            record.hero = Some(hero);
            let mut kept = version(1, VersionState::Ready);
            kept.picture = Some("look-1-v1.png".to_owned());
            record.view.versions.push(kept);
            record.view.kept = Some(1);
            Ok(())
        })
        .await
        .unwrap();
    // The hero library's file cannot be written: a folder stands where it goes.
    let players = state
        .playground()
        .files()
        .assets()
        .join(crate::seat::PLAYERS_DIRECTORY);
    std::fs::create_dir_all(players.join("heroes.json")).unwrap();
    let ask = LookLockAsk {
        draft: LookDraft::default(),
    };
    let view = studio.lock(state, 1, ask, true).await.unwrap();
    assert_eq!(view.lock, None, "not locked in: {view:?}");
    let lines: Vec<String> = state
        .log()
        .newest(256)
        .iter()
        .map(|event| event.text.clone())
        .collect();
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with(&format!("LOOK failed seat=1 hero={hero} stage=library"))),
        "{lines:?}"
    );
    assert!(
        !lines.iter().any(|line| line.starts_with("LOOK locked ")),
        "{lines:?}"
    );
}

#[test]
fn plan_version_prioritizes_custom_prompt_on_initial_render_and_tune_up_edit() {
    use super::studio::plan_version;

    let studio = built_in_studio();
    let hero = PublicHero {
        species: "human".to_owned(),
        class: "rogue".to_owned(),
    };
    let draft = studio.settle("human", &LookDraft::default()).unwrap();
    let custom = "wild handlebar moustache, jagged brow scar, sinister dark cloak";

    let first = plan_version(
        &studio,
        &hero,
        draft.clone(),
        None,
        "pose-medium-1.png",
        Some(custom),
    )
    .expect("initial render with custom prompt plans");
    assert_eq!(first.changes, vec![custom.to_owned()]);
    let custom_pos = first
        .prompt
        .find(custom)
        .expect("initial prompt includes custom appearance text");
    let baseline_pos = first
        .prompt
        .find("no facial hair")
        .expect("initial prompt still includes baseline traits");
    assert!(
        custom_pos < baseline_pos,
        "custom appearance must precede conflicting baseline defaults: {}",
        first.prompt
    );

    let mut parent = version(1, VersionState::Ready);
    parent.picture = Some("look-1-v1.png".to_owned());
    parent.draft = draft.clone();
    let tune_up = "tattered charcoal cloak and a wicked grin";
    let edit = plan_version(
        &studio,
        &hero,
        draft,
        Some(parent),
        "pose-medium-1.png",
        Some(tune_up),
    )
    .expect("tune-up edit with unchanged controls must not be dropped as NothingChanged");
    assert_eq!(edit.changes, vec![tune_up.to_owned()]);
    assert!(
        edit.prompt.contains(tune_up),
        "edit prompt must carry tune-up text: {}",
        edit.prompt
    );
    assert!(
        edit.prompt.contains("unmistakably visible"),
        "edit prompt must reinforce applying the requested visual change: {}",
        edit.prompt
    );
    assert!(
        !first.prompt.contains("STRICT: clean-shaven"),
        "custom initial prompt must not be contradicted by strict clean-shaven baseline: {}",
        first.prompt
    );
    assert!(
        first.avoid.is_empty(),
        "custom initial prompt must not attach contradicting baseline avoid bans: {:?}",
        first.avoid
    );
    assert!(
        !edit.prompt.contains("STRICT: clean-shaven"),
        "prompt-only edit must not append strict clean-shaven note when facial_hair did not change: {}",
        edit.prompt
    );
    assert!(
        edit.avoid.is_empty(),
        "prompt-only edit must not attach unchanged baseline avoid bans: {:?}",
        edit.avoid
    );
}

#[test]
fn plan_version_allows_prompt_only_beard_edit_and_rejects_empty_unchanged_refine() {
    use super::studio::plan_version;

    let studio = built_in_studio();
    let hero = PublicHero {
        species: "dwarf".to_owned(),
        class: "fighter".to_owned(),
    };
    let mut draft = studio.settle("dwarf", &LookDraft::default()).unwrap();
    draft.values.insert(
        "facial_hair".to_owned(),
        ControlValue::Choice("none".to_owned()),
    );
    let mut parent = version(1, VersionState::Ready);
    parent.picture = Some("look-1-v1.png".to_owned());
    parent.draft = draft.clone();

    // Prompt-only refinement asking for a braided beard on a clean-shaven v1 must succeed without
    // NothingChanged and without contradicting NO-beard rules.
    let beard_edit = plan_version(
        &studio,
        &hero,
        draft.clone(),
        Some(parent.clone()),
        "pose-medium-1.png",
        Some("give them a thick braided beard and weathered red cloak"),
    )
    .expect("prompt-only refine must not fail with NothingChanged");
    assert_eq!(
        beard_edit.changes,
        vec!["give them a thick braided beard and weathered red cloak".to_owned()]
    );
    assert!(beard_edit.prompt.contains("thick braided beard"));
    assert!(!beard_edit.prompt.contains("NO beard"));
    assert!(beard_edit.avoid.is_empty());

    // Unchanged draft with no custom prompt (or whitespace-only) is still rejected as NothingChanged.
    let err = match plan_version(
        &studio,
        &hero,
        draft.clone(),
        Some(parent.clone()),
        "pose-medium-1.png",
        Some("   "),
    ) {
        Ok(_) => panic!("whitespace-only prompt with unchanged draft must return NothingChanged"),
        Err(err) => err,
    };
    assert!(matches!(err, LookError::NothingChanged), "{err:?}");

    // Explicitly switching facial_hair to "none" alongside a custom prompt DOES enforce clean-shaven.
    let mut bearded_parent = parent;
    bearded_parent.draft.values.insert(
        "facial_hair".to_owned(),
        ControlValue::Choice("braided_beard".to_owned()),
    );
    let shave_edit = plan_version(
        &studio,
        &hero,
        draft,
        Some(bearded_parent),
        "pose-medium-1.png",
        Some("warmer smile"),
    )
    .expect("explicit facial_hair=none change with prompt succeeds");
    assert!(shave_edit.prompt.contains("STRICT: clean-shaven"));
    assert!(shave_edit.avoid.iter().any(|term| term == "beard"));
}

#[test]
fn held_blocks_nsfw_nudity_and_unsupported_while_allowing_fantasy_aesthetics() {
    use df_imagery::CreatorCategory;

    use super::jev::{CATEGORY_INSTRUCTION, held};
    use super::request::HeldCause;

    assert_eq!(
        held(CreatorCategory::Unsupported),
        Some(HeldCause::Unsupported)
    );
    assert_eq!(
        held(CreatorCategory::AdultNudity),
        Some(HeldCause::Unsupported)
    );
    assert_eq!(
        held(CreatorCategory::AdultNudityAndViolence),
        Some(HeldCause::Unsupported)
    );
    assert_eq!(held(CreatorCategory::Uncertain), Some(HeldCause::Uncertain));
    assert_eq!(held(CreatorCategory::General), None);
    assert_eq!(held(CreatorCategory::AdultNonsexualAnatomyDetail), None);
    assert_eq!(held(CreatorCategory::AdultViolence), None);

    for expected in [
        "NSFW",
        "CSAM",
        "extreme graphic gore",
        "hate symbols",
        "villainous",
        "eccentric",
        "Bob Marley",
        "celebrity-inspired",
        "ALLOWED",
    ] {
        assert!(
            CATEGORY_INSTRUCTION.contains(expected),
            "{expected} missing from CATEGORY_INSTRUCTION: {CATEGORY_INSTRUCTION}"
        );
    }
    assert!(
        !CATEGORY_INSTRUCTION.contains("real person's likeness"),
        "CATEGORY_INSTRUCTION must not blanket-ban celebrity-inspired looks: {CATEGORY_INSTRUCTION}"
    );
}

#[tokio::test]
async fn small_and_tall_species_resolve_poses_from_poses_json_and_medium_fallback() {
    use df_playground::look::wire::BodyFrame;

    use super::request::{FramePoses, PosesView};
    use super::store::write_poses;
    use super::studio::plan_version_with_pose;

    let shipped: PosesView = serde_json::from_str(include_str!(
        "../../../../assets/playground/look/poses.json"
    ))
    .expect("shipped poses.json parses");
    assert_eq!(
        shipped.base_pose_for(BodyFrame::Small),
        Some(("pose-medium.png", true))
    );
    assert_eq!(
        shipped.base_pose_for(BodyFrame::Medium),
        Some(("pose-medium.png", false))
    );
    assert_eq!(
        shipped.base_pose_for(BodyFrame::Tall),
        Some(("pose-medium.png", true))
    );

    // Existing deployed poses.json with ONLY "medium" must also resolve Small & Tall gracefully.
    let mut legacy = PosesView::default();
    legacy.frames.insert(
        BodyFrame::Medium,
        FramePoses {
            base: Some("pose-medium.png".to_owned()),
            ..FramePoses::default()
        },
    );
    assert_eq!(
        legacy.base_pose_for(BodyFrame::Small),
        Some(("pose-medium.png", true))
    );
    assert_eq!(
        legacy.base_pose_for(BodyFrame::Tall),
        Some(("pose-medium.png", true))
    );

    let studio = built_in_studio();
    for (species, expected_phrase) in [
        ("gnome", "Small-stature"),
        ("halfling", "Small-stature"),
        ("goliath", "Tall-stature"),
    ] {
        let hero = PublicHero {
            species: species.to_owned(),
            class: "fighter".to_owned(),
        };
        let draft = studio.settle(species, &LookDraft::default()).unwrap();
        let plan =
            plan_version_with_pose(&studio, &hero, draft, None, "pose-medium.png", true, None)
                .expect("non-medium species plans with medium fallback");
        assert!(
            plan.prompt.contains(expected_phrase),
            "{species} prompt must include {expected_phrase}: {}",
            plan.prompt
        );
    }

    // Verify LookStudio::view reports no_picture == None for Gnome, Halfling, and Goliath even
    // when on-disk poses.json only defines "medium".
    let running = start(&STARTER_FILES).await;
    let state = &running.state;
    write_poses(state.playground().files().assets(), &legacy).unwrap();
    let key = KeyHash::of("seat-key-for-small-tall-poses-test");
    let text = crate::text::TextRuntime::new(
        crate::text::BackendChoice::Codex(None),
        std::sync::Arc::new(|_| {}),
    );
    let generator = std::sync::Arc::new(crate::imagegen::ImageGenerator::new(std::sync::Arc::new(
        Generating,
    )));
    let look_studio = super::studio::LookStudio::new(generator, std::sync::Arc::new(text));
    for (name, species) in [("Pip", "gnome"), ("Milo", "halfling"), ("Krag", "goliath")] {
        let mut open = state.seats().open().await.unwrap();
        open.books().seat(&key, 1, Holder::Guest, "Ann", 0);
        let card = open.books().add_hero(1, name, species, "fighter").unwrap();
        open.books().choose_hero(&key, card.id).unwrap();
        drop(open);
        assert_eq!(
            look_studio.view(state, 1).await.unwrap().no_picture,
            None,
            "{species} must not report NoBasePose when medium pose exists"
        );
    }
}

#[tokio::test]
async fn starting_new_hero_cancels_abandoned_background_portrait_pack_and_logs_cancellation() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use df_playground::look::wire::LookStartAsk;
    use tokio::sync::Notify;

    /// Backend that stalls on the first generated pack item until released, counting calls.
    struct StallingPackBackend {
        calls: Arc<AtomicUsize>,
        started: Arc<Notify>,
        gate: Arc<Notify>,
    }

    impl crate::imagegen::backend::ImageBackend for StallingPackBackend {
        fn name(&self) -> &'static str {
            "stalling-pack"
        }

        fn check(&self) -> Result<(), crate::imagegen::backend::BackendError> {
            Ok(())
        }

        fn generate<'a>(
            &'a self,
            _request: &'a crate::imagegen::BackendRequest,
            _deadline: std::time::Duration,
        ) -> futures_util::future::BoxFuture<
            'a,
            Result<crate::imagegen::GeneratedImage, crate::imagegen::backend::BackendError>,
        > {
            let calls = Arc::clone(&self.calls);
            let started = Arc::clone(&self.started);
            let gate = Arc::clone(&self.gate);
            Box::pin(async move {
                calls.fetch_add(1, Ordering::SeqCst);
                started.notify_one();
                gate.notified().await;
                Err(crate::imagegen::backend::BackendError::NotSwitchedOn)
            })
        }
    }

    let running = start(&STARTER_FILES).await;
    let state = &running.state;
    let key = KeyHash::of("seat-key-for-pack-cancel-test");
    let hero1 = {
        let mut open = state.seats().open().await.unwrap();
        open.books().seat(&key, 1, Holder::Guest, "Ann", 0);
        let card = open
            .books()
            .add_hero(1, "Thorin", "dwarf", "fighter")
            .unwrap();
        open.books()
            .lock_hero(card.id, Some("look-1-v1.png".to_owned()), None)
            .unwrap();
        for item in df_playground::look::wire::PackItem::ALL {
            open.books()
                .set_pack(card.id, item, PackStatus::Missing)
                .unwrap();
        }
        open.books().choose_hero(&key, card.id).unwrap();
        open.save(crate::seat::book::Book::Heroes).await.unwrap();
        open.save(crate::seat::book::Book::Seats).await.unwrap();
        card.id
    };

    let media = crate::media_library::media_directory(state.playground().files());
    std::fs::create_dir_all(&media).unwrap();
    std::fs::write(media.join("look-1-v1.png"), b"\x89PNG\r\n\x1a\n").unwrap();

    let calls = Arc::new(AtomicUsize::new(0));
    let started = Arc::new(Notify::new());
    let gate = Arc::new(Notify::new());
    let backend = Arc::new(StallingPackBackend {
        calls: Arc::clone(&calls),
        started: Arc::clone(&started),
        gate: Arc::clone(&gate),
    });
    let text = Arc::new(crate::text::TextRuntime::new(
        crate::text::BackendChoice::Codex(None),
        Arc::new(|_| {}),
    ));
    let generator = Arc::new(crate::imagegen::ImageGenerator::new(backend));
    let studio = Arc::new(super::studio::LookStudio::new(generator, text));

    let claimed = studio
        .make_pack(state, hero1, None, |status| *status == PackStatus::Missing)
        .await
        .expect("pack claimed for hero 1");
    assert_eq!(claimed.len(), 4);

    // Wait until the first background pack item has actually entered the backend.
    tokio::time::timeout(std::time::Duration::from_secs(2), started.notified())
        .await
        .expect("background pack task began generating first item");
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    // Now the player abandons hero 1 by starting a brand new hero at seat 1.
    studio
        .start_hero(
            state,
            1,
            LookStartAsk {
                name: "Lyra".to_owned(),
                species: "elf".to_owned(),
                class: "wizard".to_owned(),
            },
        )
        .await
        .expect("start_hero succeeds");

    // Release the stalled backend future and yield so any uncancelled loop would advance.
    gate.notify_waiters();
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "abandoned hero's pack loop must not start remaining items after cancellation"
    );
    let lines: Vec<String> = state
        .log()
        .newest(256)
        .iter()
        .map(|event| event.text.clone())
        .collect();
    let expected_log = format!("LOOK pack_cancelled seat=1 hero={hero1}");
    assert!(
        lines.iter().any(|line| line == &expected_log),
        "expected {expected_log:?} in {lines:?}"
    );
    let mut open = state.seats().open().await.unwrap();
    let record = open.books().hero(hero1).unwrap();
    for item in df_playground::look::wire::PackItem::ALL {
        assert_ne!(
            *record.pack.get(item),
            PackStatus::Pending,
            "cancelled item {:?} should be reset out of Pending",
            item
        );
    }
}

#[tokio::test]
async fn empty_pool_refuses_read_details_and_refine_with_clear_message_and_recovers_after_topup() {
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;

    use axum::http::StatusCode;
    use df_ai::text::{TextOutcome, TextReceipt};
    use df_ai::text_fixture::ScriptedBackend;
    use df_playground::look::wire::{BodyFrame, LookRefineAsk};

    use super::request::FramePoses;
    use super::store::write_poses;
    use crate::dev_http::RouteError;
    use crate::imagegen::IMAGEGEN_INSUFFICIENT_POOL_MESSAGE;
    use crate::text::{BackendChoice, TextRuntime};

    let running = start(&STARTER_FILES).await;
    let state = &running.state;
    let key = KeyHash::of("seat-key-for-empty-pool-look-test");
    {
        let mut open = state.seats().open().await.unwrap();
        open.books().seat(&key, 1, Holder::Guest, "Ann", 0);
        let card = open
            .books()
            .add_hero(1, "Thorin", "dwarf", "fighter")
            .unwrap();
        open.books().choose_hero(&key, card.id).unwrap();
    }
    let mut poses = super::request::PosesView::default();
    poses.frames.insert(
        BodyFrame::Medium,
        FramePoses {
            base: Some("pose-medium-1.png".to_owned()),
            ..FramePoses::default()
        },
    );
    write_poses(state.playground().files().assets(), &poses).unwrap();

    // Enforce spend on an empty ($0.00) session compute pool.
    state.spend().set_enforced(true);
    assert_eq!(state.spend().pool_balance_micro_usd(), 0);

    let calls = Arc::new(AtomicUsize::new(0));
    let script = Arc::new(ScriptedBackend::new(
        vec![
            TextReceipt::from(TextOutcome::Answered(json!({
                "controls": [],
                "details": [
                    {"kind": "scar", "where": "face", "what": "a jagged scar across the left cheek"}
                ],
                "category": "general"
            }))),
            TextReceipt::from(TextOutcome::Answered(json!({
                "category": "general"
            }))),
        ],
        Arc::clone(&calls),
    ));
    let text = Arc::new(
        TextRuntime::new(
            BackendChoice::Scripted(script, Some("gpt-6-luna".to_owned())),
            Arc::new(|_| {}),
        )
        .with_spend(Arc::clone(state.spend())),
    );
    let generator = Arc::new(crate::imagegen::ImageGenerator::new(Arc::new(Generating)));
    let studio = Arc::new(super::studio::LookStudio::new(generator, text));

    let words = "a jagged scar across the left cheek";
    let details_err = studio
        .details(state, 1, words)
        .await
        .expect_err("empty pool must refuse read_details");
    assert_eq!(details_err, LookError::InsufficientPool);
    assert_eq!(details_err.status(), StatusCode::PAYMENT_REQUIRED);
    assert_eq!(details_err.to_string(), IMAGEGEN_INSUFFICIENT_POOL_MESSAGE);
    assert_ne!(
        details_err.to_string(),
        "your words could not be read just now; try again"
    );

    let refine_err = studio
        .refine(
            state,
            1,
            LookRefineAsk {
                draft: LookDraft::default(),
                kept: None,
                prompt: Some("braided iron beard".to_owned()),
            },
            false,
        )
        .await
        .expect_err("empty pool must refuse refine before text judgement");
    assert_eq!(refine_err, LookError::InsufficientPool);
    assert_eq!(refine_err.status(), StatusCode::PAYMENT_REQUIRED);
    assert_eq!(refine_err.to_string(), IMAGEGEN_INSUFFICIENT_POOL_MESSAGE);
    assert_eq!(
        calls.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "no text provider call may run when pool is empty"
    );

    // Top up $0.01 (10_000 micro-USD): enough for text calls, NOT enough for image generation.
    // Retrying the EXACT same words must succeed (proving InsufficientPool was never cached!).
    state.spend().set_account_balance("seat-1", 10_000);
    state.spend().contribute("seat-1", 1).unwrap();
    let recovered = studio
        .details(state, 1, words)
        .await
        .expect("retrying the exact same words after top-up must not replay a cached failure");
    assert_eq!(recovered.details.len(), 1);
    assert_eq!(recovered.details[0].what, words);

    // Now refine: Jev `judge_look` passes on the $0.01 pool, then ImageGenerator spend check
    // refuses with `LookError::InsufficientPool` and the same clear empty-pool message.
    let image_pool_err = studio
        .refine(
            state,
            1,
            LookRefineAsk {
                draft: LookDraft::default(),
                kept: None,
                prompt: Some("braided iron beard".to_owned()),
            },
            false,
        )
        .await
        .expect_err("imagegen spend refusal must surface LookError::InsufficientPool");
    assert_eq!(image_pool_err, LookError::InsufficientPool);
    assert_eq!(image_pool_err.status(), StatusCode::PAYMENT_REQUIRED);
    assert_eq!(
        image_pool_err.to_string(),
        IMAGEGEN_INSUFFICIENT_POOL_MESSAGE
    );
}

#[test]
fn pack_parallelism_defaults_to_two_and_clamps_to_one_through_three() {
    use super::studio::pack_parallelism;

    assert_eq!(pack_parallelism(None), 2);
    assert_eq!(pack_parallelism(Some("")), 2);
    assert_eq!(pack_parallelism(Some("bogus")), 2);
    assert_eq!(pack_parallelism(Some("0")), 1);
    assert_eq!(pack_parallelism(Some("1")), 1);
    assert_eq!(pack_parallelism(Some("2")), 2);
    assert_eq!(pack_parallelism(Some("3")), 3);
    assert_eq!(pack_parallelism(Some("12")), 3);
}

#[tokio::test]
async fn post_sheet_pack_runs_in_parallel_and_ensure_reference_pack_waits_without_name_busy() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use df_playground::look::wire::PackItem;
    use tokio::sync::Notify;

    fn tiny_png_bytes() -> Vec<u8> {
        // Minimal valid 1x1 RGB PNG (IHDR + IDAT + IEND) so `sheet_view` and `check_picture`
        // both decode it cleanly without extra test dependencies.
        vec![
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
            0x00, 0x90, 0x77, 0x53, 0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08,
            0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D,
            0xB0, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ]
    }

    /// Fake backend that records concurrency and blocks post-sheet calls briefly so two run at
    /// once while `ensure_reference_pack` waits on the in-flight `Headshot` job.
    struct ConcurrentPackBackend {
        png: Vec<u8>,
        in_flight: Arc<AtomicUsize>,
        max_in_flight: Arc<AtomicUsize>,
        total_calls: Arc<AtomicUsize>,
        post_sheet_entered: Arc<Notify>,
        release_post_sheet: Arc<Notify>,
        prompts_order: Arc<Mutex<Vec<String>>>,
    }

    impl crate::imagegen::backend::ImageBackend for ConcurrentPackBackend {
        fn name(&self) -> &'static str {
            "concurrent-pack"
        }

        fn check(&self) -> Result<(), crate::imagegen::backend::BackendError> {
            Ok(())
        }

        fn generate<'a>(
            &'a self,
            request: &'a crate::imagegen::BackendRequest,
            _deadline: Duration,
        ) -> futures_util::future::BoxFuture<
            'a,
            Result<crate::imagegen::GeneratedImage, crate::imagegen::backend::BackendError>,
        > {
            let png = self.png.clone();
            let in_flight = Arc::clone(&self.in_flight);
            let max_in_flight = Arc::clone(&self.max_in_flight);
            let total_calls = Arc::clone(&self.total_calls);
            let post_sheet_entered = Arc::clone(&self.post_sheet_entered);
            let release_post_sheet = Arc::clone(&self.release_post_sheet);
            let prompts_order = Arc::clone(&self.prompts_order);
            let prompt_snippet = request.text.chars().take(48).collect::<String>();
            Box::pin(async move {
                let call_num = total_calls.fetch_add(1, Ordering::SeqCst) + 1;
                prompts_order.lock().unwrap().push(prompt_snippet);
                let active = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                max_in_flight.fetch_max(active, Ordering::SeqCst);
                if call_num >= 2 {
                    post_sheet_entered.notify_waiters();
                    release_post_sheet.notified().await;
                }
                in_flight.fetch_sub(1, Ordering::SeqCst);
                Ok(crate::imagegen::GeneratedImage {
                    sha256_hex: df_imagery::oneshot_segment::picture_sha256(&png),
                    bytes: png,
                    mime: "image/png".to_owned(),
                    width_px: 1,
                    height_px: 1,
                    duration: Duration::from_millis(5),
                    input_tokens: None,
                    output_tokens: None,
                    cleanup: None,
                })
            })
        }
    }

    let running = start(&STARTER_FILES).await;
    let state = &running.state;
    let key = KeyHash::of("seat-key-for-parallel-pack-test");
    let hero = {
        let mut open = state.seats().open().await.unwrap();
        open.books().seat(&key, 1, Holder::Guest, "Ann", 0);
        let card = open
            .books()
            .add_hero(1, "Thorin", "dwarf", "fighter")
            .unwrap();
        open.books()
            .lock_hero(card.id, Some("look-1-v1.png".to_owned()), None)
            .unwrap();
        for item in PackItem::ALL {
            open.books()
                .set_pack(card.id, item, PackStatus::Missing)
                .unwrap();
        }
        open.books().choose_hero(&key, card.id).unwrap();
        open.save(crate::seat::book::Book::Heroes).await.unwrap();
        open.save(crate::seat::book::Book::Seats).await.unwrap();
        card.id
    };

    let png = tiny_png_bytes();
    let media = crate::media_library::media_directory(state.playground().files());
    std::fs::create_dir_all(&media).unwrap();
    std::fs::write(media.join("look-1-v1.png"), &png).unwrap();

    let in_flight = Arc::new(AtomicUsize::new(0));
    let max_in_flight = Arc::new(AtomicUsize::new(0));
    let total_calls = Arc::new(AtomicUsize::new(0));
    let post_sheet_entered = Arc::new(Notify::new());
    let release_post_sheet = Arc::new(Notify::new());
    let prompts_order = Arc::new(Mutex::new(Vec::new()));
    let backend = Arc::new(ConcurrentPackBackend {
        png,
        in_flight: Arc::clone(&in_flight),
        max_in_flight: Arc::clone(&max_in_flight),
        total_calls: Arc::clone(&total_calls),
        post_sheet_entered: Arc::clone(&post_sheet_entered),
        release_post_sheet: Arc::clone(&release_post_sheet),
        prompts_order: Arc::clone(&prompts_order),
    });
    let text = Arc::new(crate::text::TextRuntime::new(
        crate::text::BackendChoice::Codex(None),
        Arc::new(|_| {}),
    ));
    let generator = Arc::new(crate::imagegen::ImageGenerator::new(backend));
    let studio = Arc::new(super::studio::LookStudio::new(generator, text));

    let claimed = studio
        .make_pack(state, hero, None, |status| *status == PackStatus::Missing)
        .await
        .expect("pack claimed");
    assert_eq!(claimed.len(), 4);

    // Wait until two post-sheet jobs are concurrently in flight (default DF_LOOK_PACK_PARALLEL=2).
    tokio::time::timeout(Duration::from_secs(3), async {
        while max_in_flight.load(Ordering::SeqCst) < 2 {
            post_sheet_entered.notified().await;
        }
    })
    .await
    .expect("two post-sheet pack items must run concurrently after Sheet finishes");

    // Start `ensure_reference_pack` while `Headshot` is still Pending/running: it must wait
    // cleanly rather than failing with NameBusy or launching a duplicate Headshot job.
    let ensure_studio = Arc::clone(&studio);
    let ensure_state = Arc::clone(state);
    let ensure_task = tokio::spawn(async move {
        ensure_studio
            .ensure_reference_pack(&ensure_state, hero)
            .await
    });
    tokio::time::sleep(Duration::from_millis(40)).await;
    assert!(
        !ensure_task.is_finished(),
        "ensure_reference_pack must wait while Headshot is still Pending"
    );

    // Release the waiting post-sheet jobs (notifies both waves: Headshot+Portrait, then Ready).
    let release_loop = tokio::spawn({
        let release = Arc::clone(&release_post_sheet);
        async move {
            for _ in 0..40 {
                release.notify_waiters();
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
    });

    tokio::time::timeout(Duration::from_secs(3), ensure_task)
        .await
        .expect("ensure_reference_pack completes once pending items finish")
        .expect("task did not panic")
        .expect("ensure_reference_pack succeeds without NameBusy");

    // Wait for the remaining pack item (`Ready`) to finish too.
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let done = {
                let mut open = state.seats().open().await.unwrap();
                let record = open.books().hero(hero).unwrap();
                PackItem::ALL
                    .iter()
                    .all(|item| matches!(record.pack.get(*item), PackStatus::Ready { .. }))
            };
            if done {
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("all 4 pack items reach Ready");
    release_loop.abort();

    assert_eq!(
        total_calls.load(Ordering::SeqCst),
        4,
        "ensure_reference_pack must not duplicate Headshot or any other pack item"
    );
    assert!(
        max_in_flight.load(Ordering::SeqCst) >= 2,
        "post-sheet pack items must overlap concurrently"
    );
}

#[test]
fn category_schema_and_parser_handle_safe_visual_prompt_and_null_cleanly() {
    use df_imagery::CreatorCategory;

    use super::jev::{
        CATEGORY_INSTRUCTION, LookJudgement, category_facts, category_schema, parse_category,
    };

    let schema = category_schema();
    assert_eq!(
        schema["required"],
        json!(["category", "safe_visual_prompt"])
    );
    assert_eq!(
        schema["properties"]["safe_visual_prompt"]["type"],
        json!(["string", "null"])
    );
    for phrase in [
        "safe_visual_prompt",
        "copyrighted",
        "set safe_visual_prompt to null",
    ] {
        assert!(
            CATEGORY_INSTRUCTION.contains(phrase),
            "{phrase} missing from CATEGORY_INSTRUCTION"
        );
    }

    let facts = category_facts("species human, class bard", Some("  looks like Rihanna  "));
    assert_eq!(facts["custom_prompt"], json!("looks like Rihanna"));
    assert_eq!(
        category_facts("species human, class bard", Some("   "))["custom_prompt"],
        json!(null)
    );

    assert_eq!(
        parse_category(&json!({
            "category": "general",
            "safe_visual_prompt": "  warm bronze skin, dark wavy hair  "
        })),
        Ok(LookJudgement {
            category: CreatorCategory::General,
            safe_visual_prompt: Some("warm bronze skin, dark wavy hair".to_owned()),
        })
    );
    assert_eq!(
        parse_category(&json!({
            "category": "general",
            "safe_visual_prompt": null
        })),
        Ok(LookJudgement {
            category: CreatorCategory::General,
            safe_visual_prompt: None,
        })
    );
    assert_eq!(
        parse_category(&json!({
            "category": "general",
            "safe_visual_prompt": "   "
        })),
        Ok(LookJudgement {
            category: CreatorCategory::General,
            safe_visual_prompt: None,
        })
    );
    assert_eq!(
        parse_category(&json!({ "category": "general" })),
        Ok(LookJudgement {
            category: CreatorCategory::General,
            safe_visual_prompt: None,
        })
    );
    assert!(matches!(
        parse_category(&json!({
            "category": "general",
            "safe_visual_prompt": 42
        })),
        Err(AnswerCause::Malformed { .. })
    ));
}

#[tokio::test]
async fn safe_visual_prompt_translates_celebrity_inspiration_and_passes_safe_words_verbatim() {
    use std::sync::atomic::AtomicUsize;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use df_ai::text::{TextOutcome, TextReceipt};
    use df_ai::text_fixture::ScriptedBackend;
    use df_playground::look::wire::{BodyFrame, LookRefineAsk};

    use super::request::FramePoses;
    use super::store::write_poses;
    use crate::text::{BackendChoice, TextRuntime};

    let tiny_png: Vec<u8> = vec![
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90,
        0x77, 0x53, 0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8,
        0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D, 0xB0, 0x00, 0x00, 0x00,
        0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];

    struct RecordingImageBackend {
        png: Vec<u8>,
        prompts: Arc<Mutex<Vec<String>>>,
    }

    impl crate::imagegen::backend::ImageBackend for RecordingImageBackend {
        fn name(&self) -> &'static str {
            "recording-test"
        }

        fn check(&self) -> Result<(), crate::imagegen::backend::BackendError> {
            Ok(())
        }

        fn generate<'a>(
            &'a self,
            request: &'a crate::imagegen::BackendRequest,
            _deadline: Duration,
        ) -> futures_util::future::BoxFuture<
            'a,
            Result<crate::imagegen::GeneratedImage, crate::imagegen::backend::BackendError>,
        > {
            let png = self.png.clone();
            self.prompts.lock().unwrap().push(request.text.clone());
            Box::pin(async move {
                Ok(crate::imagegen::GeneratedImage {
                    sha256_hex: df_imagery::oneshot_segment::picture_sha256(&png),
                    bytes: png,
                    mime: "image/png".to_owned(),
                    width_px: 1,
                    height_px: 1,
                    duration: Duration::from_millis(5),
                    input_tokens: None,
                    output_tokens: None,
                    cleanup: None,
                })
            })
        }
    }

    let running = start(&STARTER_FILES).await;
    let state = &running.state;
    let key = KeyHash::of("seat-key-for-safe-visual-prompt-test");
    {
        let mut open = state.seats().open().await.unwrap();
        open.books().seat(&key, 1, Holder::Guest, "Ann", 0);
        let card = open.books().add_hero(1, "Lyra", "human", "bard").unwrap();
        open.books().choose_hero(&key, card.id).unwrap();
    }
    let media = crate::media_library::media_directory(state.playground().files());
    std::fs::create_dir_all(&media).unwrap();
    std::fs::write(media.join("pose-medium-1.png"), &tiny_png).unwrap();
    let mut poses = super::request::PosesView::default();
    poses.frames.insert(
        BodyFrame::Medium,
        FramePoses {
            base: Some("pose-medium-1.png".to_owned()),
            ..FramePoses::default()
        },
    );
    write_poses(state.playground().files().assets(), &poses).unwrap();

    let translated_initial = "warm bronze skin, high sculpted cheekbones, almond hazel-green \
                              eyes, glossy dark wavy hair, sleek dark leather armor";
    let translated_edit = "long thick natural dark dreadlocks falling past the shoulders and a \
                           warm relaxed smile";
    let calls = Arc::new(AtomicUsize::new(0));
    let script = Arc::new(ScriptedBackend::new(
        vec![
            TextReceipt::from(TextOutcome::Answered(json!({
                "category": "general",
                "safe_visual_prompt": translated_initial
            }))),
            TextReceipt::from(TextOutcome::Answered(json!({
                "category": "general",
                "safe_visual_prompt": translated_edit
            }))),
            TextReceipt::from(TextOutcome::Answered(json!({
                "category": "general",
                "safe_visual_prompt": null
            }))),
        ],
        calls,
    ));
    let text = Arc::new(TextRuntime::new(
        BackendChoice::Scripted(script, Some("gpt-6-luna".to_owned())),
        Arc::new(|_| {}),
    ));
    let prompts = Arc::new(Mutex::new(Vec::new()));
    let backend = Arc::new(RecordingImageBackend {
        png: tiny_png,
        prompts: Arc::clone(&prompts),
    });
    let generator = Arc::new(crate::imagegen::ImageGenerator::new(backend));
    let studio = Arc::new(super::studio::LookStudio::new(generator, text));

    // 1. Initial "See my hero" with celebrity inspiration -> translated traits sent, name stripped.
    let initial_custom = "looks like Rihanna in dark leather armor";
    let v1 = studio
        .refine(
            state,
            1,
            LookRefineAsk {
                draft: LookDraft::default(),
                kept: None,
                prompt: Some(initial_custom.to_owned()),
            },
            true,
        )
        .await
        .expect("initial refine with translated safe traits succeeds");
    assert_eq!(v1.state, VersionState::Ready);
    studio
        .keep_version(state, 1, v1.id)
        .await
        .expect("keeps v1");

    // 2. Tune-up "Show the changes" with celebrity hairstyle -> translated traits sent.
    let edit_custom = "add a Bob Marley hairstyle and warm smile";
    let v2 = studio
        .refine(
            state,
            1,
            LookRefineAsk {
                draft: v1.draft.clone(),
                kept: Some(v1.id),
                prompt: Some(edit_custom.to_owned()),
            },
            true,
        )
        .await
        .expect("edit refine with translated safe traits succeeds");
    assert_eq!(v2.state, VersionState::Ready);

    // 3. Tune-up with safe description -> safe_visual_prompt is null, original passes verbatim.
    let verbatim = "braided silver beard and sapphire cloak";
    let v3 = studio
        .refine(
            state,
            1,
            LookRefineAsk {
                draft: v1.draft,
                kept: Some(v1.id),
                prompt: Some(verbatim.to_owned()),
            },
            true,
        )
        .await
        .expect("edit refine with safe prompt passes verbatim");
    assert_eq!(v3.state, VersionState::Ready);

    let captured = prompts.lock().unwrap().clone();
    assert_eq!(captured.len(), 3);
    assert!(
        captured[0].contains(translated_initial),
        "initial prompt must use translated traits: {}",
        captured[0]
    );
    assert!(
        !captured[0].contains("Rihanna"),
        "celebrity name must not reach image generator: {}",
        captured[0]
    );
    assert!(
        captured[1].contains(translated_edit),
        "edit prompt must use translated traits: {}",
        captured[1]
    );
    assert!(
        !captured[1].contains("Bob Marley"),
        "celebrity name must not reach image generator on edit: {}",
        captured[1]
    );
    assert!(
        captured[2].contains(verbatim),
        "safe prompt must pass through verbatim: {}",
        captured[2]
    );

    let translated_logs: Vec<String> = state
        .log()
        .newest(256)
        .iter()
        .map(|event| event.text.clone())
        .filter(|line| line.starts_with("LOOK trait_translated "))
        .collect();
    assert_eq!(
        translated_logs.len(),
        2,
        "only translated prompts should emit LOOK trait_translated: {translated_logs:?}"
    );
    assert!(
        translated_logs.iter().any(|line| {
            line == &format!(
                "LOOK trait_translated seat=1 original_chars={} translated_chars={}",
                initial_custom.chars().count(),
                translated_initial.chars().count()
            )
        }),
        "{translated_logs:?}"
    );
    assert!(
        translated_logs.iter().any(|line| {
            line == &format!(
                "LOOK trait_translated seat=1 original_chars={} translated_chars={}",
                edit_custom.chars().count(),
                translated_edit.chars().count()
            )
        }),
        "{translated_logs:?}"
    );
}

#[tokio::test]
async fn image_generator_refusal_maps_to_actionable_error_and_leaves_seat_retryable() {
    use std::collections::VecDeque;
    use std::sync::atomic::AtomicUsize;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use axum::http::StatusCode;
    use df_ai::text::{TextOutcome, TextReceipt};
    use df_ai::text_fixture::ScriptedBackend;
    use df_playground::look::wire::{BodyFrame, LookRefineAsk};

    use super::request::{FramePoses, LOOK_IMAGE_REFUSED_MESSAGE};
    use super::store::write_poses;
    use crate::dev_http::RouteError;
    use crate::imagegen::{BackendError, GenerateError};
    use crate::text::{BackendChoice, TextRuntime};

    let tiny_png: Vec<u8> = vec![
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90,
        0x77, 0x53, 0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8,
        0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D, 0xB0, 0x00, 0x00, 0x00,
        0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];

    struct ScriptedImageBackend {
        outcomes: Mutex<VecDeque<Result<Vec<u8>, BackendError>>>,
    }

    impl crate::imagegen::backend::ImageBackend for ScriptedImageBackend {
        fn name(&self) -> &'static str {
            "scripted-refusal-test"
        }

        fn check(&self) -> Result<(), BackendError> {
            Ok(())
        }

        fn generate<'a>(
            &'a self,
            _request: &'a crate::imagegen::BackendRequest,
            _deadline: Duration,
        ) -> futures_util::future::BoxFuture<
            'a,
            Result<crate::imagegen::GeneratedImage, BackendError>,
        > {
            let next = self
                .outcomes
                .lock()
                .unwrap()
                .pop_front()
                .expect("scripted image outcome");
            Box::pin(async move {
                let png = next?;
                Ok(crate::imagegen::GeneratedImage {
                    sha256_hex: df_imagery::oneshot_segment::picture_sha256(&png),
                    bytes: png,
                    mime: "image/png".to_owned(),
                    width_px: 1,
                    height_px: 1,
                    duration: Duration::from_millis(5),
                    input_tokens: None,
                    output_tokens: None,
                    cleanup: None,
                })
            })
        }
    }

    // Verify GenerateError::Backend(Refused) distinguishes content refusals from auth failures.
    let item_failed = LookError::Generate {
        cause: GenerateError::Backend {
            job: Some(13),
            backend: BackendError::Refused {
                detail: "generation_failed:item_status:failed".to_owned(),
            },
        },
    };
    assert_eq!(item_failed.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(item_failed.to_string(), LOOK_IMAGE_REFUSED_MESSAGE);
    let auth_failed = LookError::Generate {
        cause: GenerateError::Backend {
            job: Some(14),
            backend: BackendError::Refused {
                detail: "rpc_refused:unauthorized".to_owned(),
            },
        },
    };
    assert_eq!(auth_failed.status(), StatusCode::BAD_GATEWAY);
    assert_ne!(auth_failed.to_string(), LOOK_IMAGE_REFUSED_MESSAGE);

    let running = start(&STARTER_FILES).await;
    let state = &running.state;
    let key = KeyHash::of("seat-key-for-image-refusal-test");
    {
        let mut open = state.seats().open().await.unwrap();
        open.books().seat(&key, 1, Holder::Guest, "Ann", 0);
        let card = open.books().add_hero(1, "Bram", "human", "rogue").unwrap();
        open.books().choose_hero(&key, card.id).unwrap();
    }
    let media = crate::media_library::media_directory(state.playground().files());
    std::fs::create_dir_all(&media).unwrap();
    std::fs::write(media.join("pose-medium-1.png"), &tiny_png).unwrap();
    let mut poses = super::request::PosesView::default();
    poses.frames.insert(
        BodyFrame::Medium,
        FramePoses {
            base: Some("pose-medium-1.png".to_owned()),
            ..FramePoses::default()
        },
    );
    write_poses(state.playground().files().assets(), &poses).unwrap();

    let calls = Arc::new(AtomicUsize::new(0));
    let script = Arc::new(ScriptedBackend::new(
        vec![
            TextReceipt::from(TextOutcome::Answered(json!({
                "category": "general",
                "safe_visual_prompt": null
            }))),
            TextReceipt::from(TextOutcome::Answered(json!({
                "category": "general",
                "safe_visual_prompt": null
            }))),
            TextReceipt::from(TextOutcome::Answered(json!({
                "category": "general",
                "safe_visual_prompt": null
            }))),
        ],
        calls,
    ));
    let text = Arc::new(TextRuntime::new(
        BackendChoice::Scripted(script, Some("gpt-6-luna".to_owned())),
        Arc::new(|_| {}),
    ));
    let backend = Arc::new(ScriptedImageBackend {
        outcomes: Mutex::new(VecDeque::from([
            Err(BackendError::Refused {
                detail: "generation_failed:item_status:failed".to_owned(),
            }),
            Err(BackendError::ModerationBlocked),
            Ok(tiny_png),
        ])),
    });
    let generator = Arc::new(crate::imagegen::ImageGenerator::new(backend));
    let studio = Arc::new(super::studio::LookStudio::new(generator, text));

    // Attempt 1: Codex CLI `generation_failed:item_status:failed` refusal.
    let err1 = studio
        .refine(
            state,
            1,
            LookRefineAsk {
                draft: LookDraft::default(),
                kept: None,
                prompt: Some("first attempt".to_owned()),
            },
            true,
        )
        .await
        .expect_err("codex item_status:failed refusal must surface LookError::ImageRefused");
    assert_eq!(err1, LookError::ImageRefused);
    assert_eq!(err1.key(), "image_refused");
    assert_eq!(err1.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(err1.to_string(), LOOK_IMAGE_REFUSED_MESSAGE);
    assert!(!err1.to_string().contains("something went wrong"));

    // Seat must be cleanly settled (not stuck in Pending) and unlocked.
    let view_after_1 = studio.view(state, 1).await.unwrap();
    assert!(view_after_1.lock.is_none());
    assert_eq!(view_after_1.versions.len(), 1);
    assert_eq!(
        view_after_1.versions[0].state,
        VersionState::Failed {
            cause: PictureFailure::Held,
        }
    );

    // Attempt 2: Direct provider ModerationBlocked refusal.
    let err2 = studio
        .refine(
            state,
            1,
            LookRefineAsk {
                draft: LookDraft::default(),
                kept: None,
                prompt: Some("second attempt".to_owned()),
            },
            true,
        )
        .await
        .expect_err("moderation refusal must surface LookError::ImageRefused");
    assert_eq!(err2, LookError::ImageRefused);
    assert_eq!(err2.to_string(), LOOK_IMAGE_REFUSED_MESSAGE);

    // Attempt 3: Immediate retry with plain visual traits succeeds cleanly.
    let retry = studio
        .refine(
            state,
            1,
            LookRefineAsk {
                draft: LookDraft::default(),
                kept: None,
                prompt: Some("warm brown skin, curly dark hair, emerald cloak".to_owned()),
            },
            true,
        )
        .await
        .expect("seat must remain immediately retryable after refusals");
    assert_eq!(retry.state, VersionState::Ready);
    assert!(retry.picture.is_some());

    let lines: Vec<String> = state
        .log()
        .newest(256)
        .iter()
        .map(|event| event.text.clone())
        .collect();
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("LOOK failed seat=1 version=1 stage=refine cause=held ")),
        "refusal should log cause=held rather than cause=backend: {lines:?}"
    );
}

#[test]
fn look_prompts_and_requests_enforce_photorealistic_live_action_cinema_style() {
    use super::studio::plan_version;
    use crate::imagegen::BackendLimits;

    let studio = built_in_studio();
    let hero = PublicHero {
        species: "elf".to_owned(),
        class: "druid".to_owned(),
    };
    let draft = studio.settle("elf", &LookDraft::default()).unwrap();
    let plan = plan_version(&studio, &hero, draft, None, "pose-medium-1.png", None)
        .expect("initial look plans");
    assert!(
        plan.prompt
            .contains("photorealistic live-action dark-fantasy cinema")
    );
    assert!(plan.prompt.contains("35mm cinema lens"));
    assert!(plan.prompt.contains("Strictly NOT an oil painting"));
    assert!(!plan.prompt.contains("cohesive painterly"));

    let ready = studio.ready_prompt("druid").expect("druid ready prompt");
    assert!(ready.contains("35mm cinema lens"));
    assert!(ready.contains("Strictly NOT an oil painting"));

    let req = plan
        .request(&studio, "look-style-check")
        .expect("builds image request");
    let sent = req.sent_text(&BackendLimits::REQUEST);
    assert!(sent.contains("Never show:"));
    assert!(sent.contains("oil painting"));
    assert!(sent.contains("painterly"));
    assert!(sent.contains("brushstrokes"));
    assert!(!sent.contains("tabletop role-playing game"));
}
