//! A seat action is done once by its `said` id: a copy sent while it is being done is refused
//! `in_flight` without running, and a request cut off mid-way still finishes and keeps its outcome
//! for the phone's retry.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use tokio::sync::Notify;

use df_playground::pages::wire::BuyDone;
use df_playground::seat::wire::{SeatAction, SeatOutcome};

use super::once;
use crate::seat::key::KeyHash;
use crate::seat::request::{SeatActionError, SeatError};
use crate::state::AppState;
use crate::test_support::{STARTER_FILES, start};

/// The key that holds seat 1 in these tests.
fn holder() -> KeyHash {
    KeyHash::of(&"01".repeat(32))
}

fn buy_action() -> SeatAction {
    SeatAction::Buy {
        said: 7,
        shop: "smith".to_owned(),
        item: "dagger".to_owned(),
        qty: 1,
    }
}

fn bought() -> SeatOutcome {
    SeatOutcome::Bought {
        buy: BuyDone {
            item: "dagger".to_owned(),
            qty: 1,
            price: "2 gp".to_owned(),
            weight: "1 lb".to_owned(),
            capacity: "150 lb".to_owned(),
        },
    }
}

/// A purchase that says when it starts, waits for `go`, then charges once.
fn purchase(
    charges: &Arc<AtomicU32>,
    started: &Arc<Notify>,
    go: &Arc<Notify>,
) -> impl Future<Output = Result<SeatOutcome, SeatActionError>> + Send + 'static {
    let (charges, started, go) = (Arc::clone(charges), Arc::clone(started), Arc::clone(go));
    async move {
        started.notify_one();
        go.notified().await;
        charges.fetch_add(1, Ordering::SeqCst);
        Ok(bought())
    }
}

/// A purchase that must never run: a repeat or a copy is answered without it.
fn never_run(
    charges: &Arc<AtomicU32>,
) -> impl Future<Output = Result<SeatOutcome, SeatActionError>> + Send + 'static {
    let charges = Arc::clone(charges);
    async move {
        charges.fetch_add(100, Ordering::SeqCst);
        Ok(bought())
    }
}

/// `seat`'s answer to a retry of `action`, once the copy being done has finished.
async fn retried(state: &Arc<AppState>, charges: &Arc<AtomicU32>) -> SeatOutcome {
    for _ in 0..1_000 {
        match once(state, &holder(), 1, buy_action(), never_run(charges)).await {
            Err(SeatActionError::Seat(SeatError::InFlight { said: 7 })) => {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            answer => return answer.expect("the stored outcome"),
        }
    }
    panic!("the purchase never finished");
}

#[tokio::test]
async fn two_copies_of_one_purchase_sent_at_once_charge_once() {
    let running = start(&STARTER_FILES).await;
    let state = Arc::clone(&running.state);
    let (charges, started, go) = (
        Arc::new(AtomicU32::new(0)),
        Arc::new(Notify::new()),
        Arc::new(Notify::new()),
    );
    let first = {
        let (state, work) = (Arc::clone(&state), purchase(&charges, &started, &go));
        tokio::spawn(async move { once(&state, &holder(), 1, buy_action(), work).await })
    };
    started.notified().await;
    // The copy comes while the first is being done: refused, and it never runs.
    let copy = once(&state, &holder(), 1, buy_action(), never_run(&charges)).await;
    assert_eq!(
        copy,
        Err(SeatActionError::Seat(SeatError::InFlight { said: 7 }))
    );
    go.notify_one();
    assert_eq!(first.await.expect("the first finishes"), Ok(bought()));
    // A repeat after it is answered as before.
    assert_eq!(retried(&state, &charges).await, bought());
    assert_eq!(charges.load(Ordering::SeqCst), 1);
    let log = running
        .state
        .log()
        .newest(1_000)
        .iter()
        .map(|event| event.text.clone())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        log.contains("SEAT action seat=1 action=buy repeat=no"),
        "{log}"
    );
    assert!(
        log.contains("SEAT action seat=1 action=buy repeat=yes"),
        "{log}"
    );
}

#[tokio::test]
async fn a_purchase_cut_off_at_its_deadline_finishes_and_its_retry_gets_the_stored_outcome() {
    let running = start(&STARTER_FILES).await;
    let state = Arc::clone(&running.state);
    let (charges, started, go) = (
        Arc::new(AtomicU32::new(0)),
        Arc::new(Notify::new()),
        Arc::new(Notify::new()),
    );
    // The player listener's deadline drops the request while the purchase is being done.
    let cut = tokio::time::timeout(
        Duration::from_millis(20),
        once(
            &state,
            &holder(),
            1,
            buy_action(),
            purchase(&charges, &started, &go),
        ),
    )
    .await;
    assert!(cut.is_err(), "the request was cut off");
    started.notified().await;
    go.notify_one();
    assert_eq!(retried(&state, &charges).await, bought());
    assert_eq!(charges.load(Ordering::SeqCst), 1);
}

#[test]
fn roleplay_indicator_edit_restores_in_flight_plate_banner_instead_of_clearing() {
    use df_playground::overlay::Glyph;

    let acting = super::roleplay_indicator_edit(
        Some(("Bob Marley is acting...".to_owned(), Glyph::Spinner)),
        Some("Updating the scene..."),
    );
    assert_eq!(acting.title.as_deref(), Some("Bob Marley is acting..."));
    assert_eq!(acting.icon, Some(Glyph::Spinner));
    assert!(!acting.title_remove);

    let restored_updating = super::roleplay_indicator_edit(None, Some("Updating the scene..."));
    assert_eq!(
        restored_updating.title.as_deref(),
        Some("Updating the scene...")
    );
    assert_eq!(restored_updating.icon, Some(Glyph::Spinner));
    assert!(!restored_updating.title_remove);

    let restored_painting = super::roleplay_indicator_edit(None, Some("Painting the scene..."));
    assert_eq!(
        restored_painting.title.as_deref(),
        Some("Painting the scene...")
    );
    assert_eq!(restored_painting.icon, Some(Glyph::Spinner));
    assert!(!restored_painting.title_remove);

    let cleared = super::roleplay_indicator_edit(None, None);
    assert_eq!(cleared.title, None);
    assert!(cleared.title_remove);
}

#[tokio::test]
async fn clearing_player_indicator_while_plate_renders_restores_plate_banner() {
    use df_playground::overlay::{Edit, Glyph};
    use df_playground::seat::wire::hex_digits;
    use futures::future::BoxFuture;

    use crate::imagegen::{
        BackendError, BackendRequest, GeneratedImage, ImageBackend, ImageGenerator,
    };
    use crate::seat::adventure::AdventureMode;
    use crate::seat::book::{Book, Holder};

    struct SlowImageBackend {
        started: Arc<Notify>,
        release: Arc<Notify>,
    }

    impl ImageBackend for SlowImageBackend {
        fn name(&self) -> &'static str {
            "fake-slow"
        }

        fn check(&self) -> Result<(), BackendError> {
            Ok(())
        }

        fn generate<'a>(
            &'a self,
            _request: &'a BackendRequest,
            _deadline: Duration,
        ) -> BoxFuture<'a, Result<GeneratedImage, BackendError>> {
            let started = Arc::clone(&self.started);
            let release = Arc::clone(&self.release);
            Box::pin(async move {
                started.notify_one();
                release.notified().await;
                Err(BackendError::Timeout)
            })
        }
    }

    let running = start(&STARTER_FILES).await;
    let state = Arc::clone(&running.state);

    let fixtures = state.playground().files().assets().join("fixtures");
    std::fs::create_dir_all(&fixtures).expect("create fixtures dir");
    let fixture_src = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/playground/fixtures/painters_day.json");
    std::fs::copy(&fixture_src, fixtures.join("painters_day.json"))
        .expect("copy painters_day.json");
    crate::playground::reconcile_fixtures(&state).expect("reconcile fixtures");

    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let backend = Arc::new(SlowImageBackend {
        started: Arc::clone(&started),
        release: Arc::clone(&release),
    });
    state.set_image_generator(Arc::new(ImageGenerator::new(
        backend as Arc<dyn ImageBackend>,
    )));

    let key = KeyHash::of(&hex_digits(&[0x11; 32]));
    {
        let mut open = state.seats().open().await.expect("open books");
        open.books().seat(&key, 1, Holder::Guest, "Bob Marley", 1);
        let hero = open
            .books()
            .add_hero(1, "Bob Marley", "human", "bard")
            .expect("add hero");
        let _ = open.books().choose_hero(&key, hero.id);
        open.save(Book::Seats).await.expect("save seats");
        open.save(Book::Heroes).await.expect("save heroes");
    }

    state
        .narrative()
        .open_opening_scene(&state, AdventureMode::FreeRoam)
        .await;
    tokio::time::timeout(Duration::from_secs(2), started.notified())
        .await
        .expect("opening plate render started");
    let expected_banner = state
        .narrative()
        .active_plate_indicator()
        .expect("plate render is in flight");

    // Turn 2 overwrites the banner with "<Hero> is acting...".
    super::show_player_action_indicator(
        &state,
        Some(("Bob Marley is acting...".to_owned(), Glyph::Spinner)),
    )
    .await;
    assert!(matches!(
        state.playground().snapshot().scene.roleplay,
        Edit::Set(ref card)
            if card
                .title
                .as_ref()
                .is_some_and(|t| t.text == "Bob Marley is acting...")
    ));

    // Clearing the acting indicator while the plate is still rendering restores the plate banner.
    super::show_player_action_indicator(&state, None).await;
    assert!(matches!(
        state.playground().snapshot().scene.roleplay,
        Edit::Set(ref card)
            if card
                .title
                .as_ref()
                .is_some_and(|t| t.text == expected_banner && t.glyph == Glyph::Spinner)
    ));

    // Once the plate render stops, clearing wipes roleplay.title cleanly to None.
    release.notify_one();
    state.narrative().stop_dm_session();
    assert_eq!(state.narrative().active_plate_indicator(), None);
    super::show_player_action_indicator(&state, None).await;
    assert!(matches!(
        state.playground().snapshot().scene.roleplay,
        Edit::Set(ref card) if card.title.is_none()
    ));
}

#[tokio::test]
async fn travel_action_validates_atlas_fog_of_war_and_submits_structured_line() {
    use df_playground::seat::wire::{AskKind, SayKind, hex_digits};

    use crate::seat::book::{Book, Holder};
    use crate::seat::key::SeatCaller;
    use crate::seat::talk::{Asking, InboxEntry};
    use crate::world::atlas::{
        CompassDir, DiscoveryState, EdgeKind, EdgeState, FREE_ROAM_START_ID, PlaceKind, PlaceScale,
        SeedLink, SeedPlace, WorldAtlas,
    };

    let running = start(&STARTER_FILES).await;
    let state = Arc::clone(&running.state);

    let phone = hex_digits(&[0x22; 32]);
    let key = KeyHash::of(&phone);
    {
        let mut open = state.seats().open().await.expect("open books");
        open.books().seat(&key, 1, Holder::Guest, "Aria", 1);
        open.books()
            .bind_persona(1, Some("aria"))
            .expect("bind persona");
        open.save(Book::Seats).await.expect("save seats");
    }
    let caller = SeatCaller {
        record: state
            .seats()
            .open()
            .await
            .expect("open")
            .books()
            .seat_of(&key)
            .expect("seated")
            .clone(),
    };

    // Without an active WorldAtlas, travel is refused cleanly with NotReady.
    let no_atlas = super::act(
        &state,
        &caller,
        SeatAction::Travel {
            said: 1,
            place_id: "wayfarers_rest".to_owned(),
        },
    )
    .await;
    assert_eq!(
        no_atlas,
        Err(SeatActionError::Seat(SeatError::NotReady {
            action: "travel".to_owned()
        }))
    );

    // Seed an atlas with reachable, locked, and hidden destinations.
    let atlas = WorldAtlas::seed_from_named_places(
        "test_region",
        "Test Region",
        FREE_ROAM_START_ID,
        "Lantern Crossroads",
        &[
            SeedPlace {
                id: FREE_ROAM_START_ID.to_owned(),
                name: "Lantern Crossroads".to_owned(),
                parent_id: None,
                scale: PlaceScale::Site,
                kind: PlaceKind::Street,
                visibility: Some(DiscoveryState::Visited),
                summary: "Cobbled square.".to_owned(),
                links: vec![
                    SeedLink {
                        to: "wayfarers_rest".to_owned(),
                        label: "Tavern door".to_owned(),
                        kind: EdgeKind::Door,
                        compass: Some(CompassDir::W),
                        state: EdgeState::Open,
                        lock_reason: None,
                        travel_minutes: 1,
                        bidirectional: true,
                    },
                    SeedLink {
                        to: "iron_gate".to_owned(),
                        label: "Locked gate".to_owned(),
                        kind: EdgeKind::Door,
                        compass: Some(CompassDir::N),
                        state: EdgeState::Locked,
                        lock_reason: Some("Barred until dawn.".to_owned()),
                        travel_minutes: 2,
                        bidirectional: true,
                    },
                    SeedLink {
                        to: "secret_vault".to_owned(),
                        label: "Hidden hatch".to_owned(),
                        kind: EdgeKind::Secret,
                        compass: Some(CompassDir::Down),
                        state: EdgeState::Hidden,
                        lock_reason: None,
                        travel_minutes: 1,
                        bidirectional: true,
                    },
                ],
                battle_level: None,
            },
            SeedPlace {
                id: "wayfarers_rest".to_owned(),
                name: "Wayfarer's Rest".to_owned(),
                parent_id: None,
                scale: PlaceScale::Site,
                kind: PlaceKind::Tavern,
                visibility: Some(DiscoveryState::Seen),
                summary: "Warm tavern.".to_owned(),
                links: Vec::new(),
                battle_level: None,
            },
            SeedPlace {
                id: "iron_gate".to_owned(),
                name: "Iron Gate".to_owned(),
                parent_id: None,
                scale: PlaceScale::Site,
                kind: PlaceKind::Landmark,
                visibility: Some(DiscoveryState::Seen),
                summary: "Heavy iron gate.".to_owned(),
                links: Vec::new(),
                battle_level: None,
            },
            SeedPlace {
                id: "secret_vault".to_owned(),
                name: "Secret Vault".to_owned(),
                parent_id: None,
                scale: PlaceScale::Room,
                kind: PlaceKind::Dungeon,
                visibility: Some(DiscoveryState::Hidden),
                summary: "Hidden.".to_owned(),
                links: Vec::new(),
                battle_level: None,
            },
        ],
    )
    .expect("seed atlas");
    state.narrative().set_atlas(atlas);

    // Hidden or unknown places are refused identically with UnknownThing (no spoiler leak).
    let hidden = super::act(
        &state,
        &caller,
        SeatAction::Travel {
            said: 2,
            place_id: "secret_vault".to_owned(),
        },
    )
    .await;
    assert_eq!(
        hidden,
        Err(SeatActionError::Seat(SeatError::UnknownThing {
            thing: "secret_vault".to_owned()
        }))
    );

    // Locked / unreachable place or current location is refused cleanly with NotApplied.
    let locked = super::act(
        &state,
        &caller,
        SeatAction::Travel {
            said: 3,
            place_id: "iron_gate".to_owned(),
        },
    )
    .await;
    assert_eq!(locked, Err(SeatActionError::Seat(SeatError::NotApplied)));

    let already_here = super::act(
        &state,
        &caller,
        SeatAction::Travel {
            said: 4,
            place_id: FREE_ROAM_START_ID.to_owned(),
        },
    )
    .await;
    assert_eq!(
        already_here,
        Err(SeatActionError::Seat(SeatError::NotApplied))
    );

    // With an open ask, traveling submits a structured Answer line with canonical place_id.
    state.seats().talk().ask(
        &[1],
        Asking {
            kind: AskKind::Line,
            prompt: "Where do you go?".to_owned(),
            cards: Vec::new(),
            note: None,
        },
    );
    let answered = super::act(
        &state,
        &caller,
        SeatAction::Travel {
            said: 5,
            place_id: "wayfarers_rest".to_owned(),
        },
    )
    .await;
    assert_eq!(
        answered,
        Ok(SeatOutcome::Traveled {
            place_id: "wayfarers_rest".to_owned()
        })
    );
    let (_, entry) = state
        .seats()
        .talk()
        .take_line(&[1])
        .expect("travel line queued");
    match entry {
        InboxEntry::Line(line) => {
            assert_eq!(line.kind, SayKind::Answer);
            assert_eq!(line.text, "Travel to Wayfarer's Rest");
            assert_eq!(line.travel_place_id.as_deref(), Some("wayfarers_rest"));
            assert_eq!(line.to, None);
        }
        other => panic!("expected inbox line, got {other:?}"),
    }

    // Without an open ask, traveling queues a structured Talk line instead.
    let talked = super::act(
        &state,
        &caller,
        SeatAction::Travel {
            said: 6,
            place_id: "wayfarers_rest".to_owned(),
        },
    )
    .await;
    assert_eq!(
        talked,
        Ok(SeatOutcome::Traveled {
            place_id: "wayfarers_rest".to_owned()
        })
    );
    let (_, talk_entry) = state
        .seats()
        .talk()
        .take_line(&[1])
        .expect("talk travel line queued");
    match talk_entry {
        InboxEntry::Line(line) => {
            assert_eq!(line.kind, SayKind::Talk);
            assert_eq!(line.text, "Travel to Wayfarer's Rest");
            assert_eq!(line.travel_place_id.as_deref(), Some("wayfarers_rest"));
        }
        other => panic!("expected inbox line, got {other:?}"),
    }
}

#[tokio::test]
async fn story_transcript_preserves_real_speaker_names_and_resolves_persona_ids() {
    use df_content::persona::Persona;
    use df_playground::seat::wire::hex_digits;

    use crate::seat::book::{Book, Holder};

    let running = start(&STARTER_FILES).await;
    let state = Arc::clone(&running.state);

    let key_one = KeyHash::of(&hex_digits(&[0x31; 32]));
    let key_two = KeyHash::of(&hex_digits(&[0x32; 32]));
    {
        let mut open = state.seats().open().await.expect("open books");
        open.books().seat(&key_one, 1, Holder::Guest, "Player 1", 1);
        let kaelen = open
            .books()
            .add_hero(1, "Kaelen", "human", "fighter")
            .expect("add kaelen");
        open.books()
            .choose_hero(&key_one, kaelen.id)
            .expect("choose kaelen");
        open.books()
            .bind_persona(1, Some(&format!("hero-{}", kaelen.id)))
            .expect("bind seat 1 persona");

        open.books().seat(&key_two, 2, Holder::Guest, "Player 2", 2);
        let bob = open
            .books()
            .add_hero(2, "Bob Marley", "human", "bard")
            .expect("add bob");
        open.books()
            .choose_hero(&key_two, bob.id)
            .expect("choose bob");
        open.books()
            .bind_persona(2, Some(&format!("hero-{}", bob.id)))
            .expect("bind seat 2 persona");

        open.save(Book::Seats).await.expect("save seats");
        open.save(Book::Heroes).await.expect("save heroes");
    }

    let persona_dir = state.playground().files().assets().join("personas");
    let mara: Persona = serde_json::from_value(serde_json::json!({
        "schema": 1,
        "id": "mara_fenwick",
        "display_name": "Mara Fenwick",
        "job": "Innkeeper at the Wayfarer's Rest.",
        "personality": ["warm"],
        "fears": ["empty hearths"],
        "backstory": "Keeps the Wayfarer's Rest.",
        "private_backstory": "Hides a chartered ledger."
    }))
    .expect("valid persona");
    crate::persona::write_persona(&persona_dir, &mara).expect("store mara persona");

    {
        let mut talk = state.seats().talk();
        talk.hear(None, "Lanterns sway over the square.");
        talk.hear(Some("Kaelen"), "I grin at Bob's tune.");
        talk.hear(Some("Bob Marley"), "I strike a warm chord.");
        talk.hear(Some("Mara Fenwick"), "I'm Mara Fenwick. I keep the Rest.");
        talk.hear(Some("hero-2"), "Did you see that sign?");
        talk.hear(Some("seat-2"), "Right behind you.");
        talk.hear(Some("mara_fenwick"), "Come in out of the rain.");
    }

    // Seat 1 (Kaelen) sees real display names, seated persona ids resolved to Bob Marley,
    // and unlearned stored persona id masked by job per privacy rules.
    let kaelen_story = super::story_of(&state, 1, "hero-1").await;
    assert_eq!(kaelen_story.hero, "Kaelen");
    let kaelen_labels: Vec<(Option<&str>, bool)> = kaelen_story
        .lines
        .iter()
        .map(|line| (line.speaker.as_deref(), line.you))
        .collect();
    assert_eq!(
        kaelen_labels,
        vec![
            (None, false),
            (Some("Kaelen"), true),
            (Some("Bob Marley"), false),
            (Some("Mara Fenwick"), false),
            (Some("Bob Marley"), false),
            (Some("Bob Marley"), false),
            (Some("The Innkeeper at the Wayfarer's Rest"), false),
        ]
    );
    assert!(
        kaelen_story
            .lines
            .iter()
            .all(|line| line.speaker.as_deref() != Some("Someone")),
        "no known speaker should collapse to Someone: {:?}",
        kaelen_story.lines
    );

    // Once Kaelen learns mara_fenwick's name, the stored persona id resolves to Mara Fenwick.
    running.write_asset(
        "persona-state/hero-1.json",
        r#"{"id": "hero-1", "known_names": ["mara_fenwick"]}"#,
    );
    let after_learning = super::story_of(&state, 1, "hero-1").await;
    assert_eq!(
        after_learning.lines[6].speaker.as_deref(),
        Some("Mara Fenwick")
    );

    // Seat 2 (Bob Marley) sees their own lines marked `you = true` and Kaelen by name.
    let bob_story = super::story_of(&state, 2, "hero-2").await;
    assert_eq!(bob_story.hero, "Bob Marley");
    assert_eq!(bob_story.lines[1].speaker.as_deref(), Some("Kaelen"));
    assert!(!bob_story.lines[1].you);
    assert_eq!(bob_story.lines[2].speaker.as_deref(), Some("Bob Marley"));
    assert!(bob_story.lines[2].you);
    assert_eq!(bob_story.lines[4].speaker.as_deref(), Some("Bob Marley"));
    assert!(bob_story.lines[4].you);

    // Notebook single-line helper matches Story tab resolution and narrator label.
    let raw_lines = state.seats().talk().story_lines("hero-1");
    assert_eq!(
        super::speaker_name(&state, "hero-1", &raw_lines[0]).await,
        "The story"
    );
    assert_eq!(
        super::speaker_name(&state, "hero-1", &raw_lines[3]).await,
        "Mara Fenwick"
    );
    assert_eq!(
        super::speaker_name(&state, "hero-1", &raw_lines[4]).await,
        "Bob Marley"
    );
}

#[tokio::test]
async fn story_speaker_falls_back_to_someone_only_for_blank_or_opaque_unmapped_ids() {
    let running = start(&STARTER_FILES).await;
    let state = Arc::clone(&running.state);

    {
        let mut talk = state.seats().talk();
        talk.hear(Some(""), "Empty speaker.");
        talk.hear(Some("   "), "Whitespace speaker.");
        talk.hear(Some("hero-99"), "Unmapped hero id.");
        talk.hear(Some("seat-9"), "Unmapped seat id.");
        talk.hear(Some("npc-4"), "Unmapped npc id.");
        talk.hear(Some("unmapped_npc"), "Unmapped snake_case persona id.");
        talk.hear(Some("old-town-smith"), "Unmapped kebab-case persona id.");
        talk.hear(Some("innkeeper"), "Unmapped lowercase persona id.");
        talk.hear(Some("12345"), "Numeric id.");
        talk.hear(Some("Tessa"), "Single capitalized name.");
        talk.hear(Some("O'Connor"), "Name with apostrophe.");
        talk.hear(Some("Jean-Luc"), "Hyphenated display name.");
    }

    let story = super::story_of(&state, 1, "hero-1").await;
    let speakers: Vec<Option<&str>> = story
        .lines
        .iter()
        .map(|line| line.speaker.as_deref())
        .collect();
    assert_eq!(
        speakers,
        vec![
            Some("Someone"),
            Some("Someone"),
            Some("Someone"),
            Some("Someone"),
            Some("Someone"),
            Some("Someone"),
            Some("Someone"),
            Some("Someone"),
            Some("Someone"),
            Some("Tessa"),
            Some("O'Connor"),
            Some("Jean-Luc"),
        ]
    );
}

#[tokio::test]
async fn seat_view_populates_public_party_hero_profiles_and_omits_private_account_info() {
    use std::collections::{BTreeMap, BTreeSet};

    use axum::http::{HeaderMap, HeaderValue};
    use df_playground::pages::creation::HeroBackstory;
    use df_playground::path::{PLAY_CREATION_SURPRISE, SEAT_KEY_HEADER};
    use df_playground::seat::wire::hex_digits;

    use crate::seat::book::{Book, Holder};
    use crate::test_support::raw_exchange;

    let running = start(&STARTER_FILES).await;
    let state = Arc::clone(&running.state);

    let phone_one = hex_digits(&[0x41; 32]);
    let phone_two = hex_digits(&[0x42; 32]);
    let phone_three = hex_digits(&[0x43; 32]);
    let key_one = KeyHash::of(&phone_one);
    let key_two = KeyHash::of(&phone_two);
    let key_three = KeyHash::of(&phone_three);

    // Fill a legal SRD level-1 Fighter build for Seat 1's locked/imported hero.
    let mut base_seed = BTreeMap::new();
    base_seed.insert("species".to_owned(), "human".to_owned());
    base_seed.insert("class".to_owned(), "fighter".to_owned());
    let base_picks = df_rules::hero::fill_build(&base_seed, &BTreeSet::new(), &mut |_| 0)
        .expect("fills valid level-1 SRD build");

    let (hero_one_id, hero_two_id) = {
        let mut open = state.seats().open().await.expect("open books");
        open.books()
            .seat_with_account(&key_one, 1, "Host", "acct_secret_999".to_owned(), 10);
        let hero_one = open
            .books()
            .add_hero(1, "Bram Ironwood", "human", "fighter")
            .expect("add seat 1 hero");
        open.books()
            .lock_hero(hero_one.id, Some("bram-portrait.png".to_owned()), None)
            .expect("lock seat 1 hero");
        open.books()
            .snapshot_base(hero_one.id, base_picks)
            .expect("save seat 1 base picks");
        open.books()
            .set_backstory(
                hero_one.id,
                HeroBackstory {
                    quick: "Veteran shield-bearer of the harbor watch.".to_owned(),
                    details: "Carries a dented lantern from the siege of Old Quay.".to_owned(),
                },
            )
            .expect("save seat 1 backstory");
        open.books()
            .choose_hero(&key_one, hero_one.id)
            .expect("choose seat 1 hero");

        open.books().seat(&key_two, 2, Holder::Guest, "Ally", 20);
        let hero_two = open
            .books()
            .add_hero(2, "Lyra Quill", "elf", "ranger")
            .expect("add seat 2 hero");
        open.books()
            .lock_hero(hero_two.id, Some("lyra-portrait.png".to_owned()), None)
            .expect("lock seat 2 hero");
        open.books()
            .set_backstory(
                hero_two.id,
                HeroBackstory {
                    quick: "Tracks river barges along the misty coast.".to_owned(),
                    details: "Searches for her vanished guild mentor.".to_owned(),
                },
            )
            .expect("save seat 2 backstory");
        open.books()
            .choose_hero(&key_two, hero_two.id)
            .expect("choose seat 2 hero");

        // Seat 3 has joined but is still choosing a hero (no hero chosen yet).
        open.books()
            .seat(&key_three, 3, Holder::Guest, "Newcomer", 30);

        open.save(Book::Seats).await.expect("save seats");
        open.save(Book::Heroes).await.expect("save heroes");
        (hero_one.id, hero_two.id)
    };

    let engine = state.engine().expect("engine runs");
    for seat in [1, 2, 3] {
        crate::seat::table::sit_down(engine, seat)
            .await
            .expect("seats join lobby");
    }

    // Build Seat 2's hero via Surprise me so it enters `Reviewing` state with a live derived sheet.
    let body = "{}";
    let creation_req = format!(
        "POST {PLAY_CREATION_SURPRISE} HTTP/1.1\r\nHost: 127.0.0.1\r\n\
         {SEAT_KEY_HEADER}: {phone_two}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let creation_res = raw_exchange(running.port, &creation_req).await;
    assert!(
        creation_res.starts_with("HTTP/1.1 200"),
        "expected Seat 2 creation surprise 200 OK, got: {creation_res}"
    );

    let mut headers = HeaderMap::new();
    headers.insert(
        SEAT_KEY_HEADER,
        HeaderValue::from_str(&phone_one).expect("valid header"),
    );
    let view = super::build_seat_view(&state, &headers)
        .await
        .expect("builds seat view");

    assert_eq!(
        view.party_profiles.len(),
        2,
        "only seats with a chosen hero have public lobby profiles"
    );
    assert!(view.hero_profile(3, None).is_none());

    let bram = view
        .hero_profile(1, Some(hero_one_id))
        .expect("seat 1 profile present from base_picks");
    assert_eq!(bram.name, "Bram Ironwood");
    assert_eq!(bram.portrait.as_deref(), Some("bram-portrait.png"));
    assert!(bram.max_hp.is_some_and(|hp| hp > 0));
    assert!(bram.armor_class.is_some_and(|ac| ac >= 10));
    assert!(bram.initiative.is_some());
    assert!(bram.speed_feet.is_some());
    assert_eq!(bram.ability_scores.len(), 6);
    assert!(bram.background.is_some());
    assert!(!bram.skills.is_empty());
    assert!(!bram.languages.is_empty());
    assert!(!bram.equipment.is_empty());
    assert_eq!(
        bram.backstory_summary.as_deref(),
        Some("Veteran shield-bearer of the harbor watch.")
    );
    assert_eq!(
        bram.backstory_detail.as_deref(),
        Some("Carries a dented lantern from the siege of Old Quay.")
    );

    let lyra = view
        .hero_profile(2, Some(hero_two_id))
        .expect("seat 2 profile present from live Reviewing creation state");
    assert_eq!(lyra.name, "Lyra Quill");
    assert_eq!(lyra.portrait.as_deref(), Some("lyra-portrait.png"));
    assert!(lyra.max_hp.is_some_and(|hp| hp > 0));
    assert!(lyra.armor_class.is_some_and(|ac| ac >= 10));
    assert_eq!(lyra.ability_scores.len(), 6);
    assert!(lyra.background.is_some());
    assert!(!lyra.equipment.is_empty());
    assert_eq!(
        lyra.backstory_summary.as_deref(),
        Some("Tracks river barges along the misty coast.")
    );

    // Audience safety: never expose private account IDs or seat keys in SeatView JSON.
    let serialized = serde_json::to_string(&view).expect("serializes seat view");
    assert!(!serialized.contains("acct_secret_999"), "{serialized}");
    assert!(!serialized.contains(&phone_one), "{serialized}");
    assert!(!serialized.contains(&phone_two), "{serialized}");
}

#[tokio::test]
async fn say_accepts_live_atlas_npcs_and_party_heroes_by_id_or_name_and_tracks_room_moves() {
    use df_playground::path::{PLAY_SEAT_ACTION, SEAT_KEY_HEADER};
    use df_playground::seat::wire::{AskKind, SayKind, hex_digits};

    use crate::seat::book::{Book, Holder};
    use crate::seat::talk::{Asking, InboxEntry};
    use crate::test_support::raw_exchange;
    use crate::world::atlas::{
        CompassDir, DiscoveryState, EdgeKind, EdgeState, FREE_ROAM_START_ID, PartyStaging,
        PlaceKind, PlaceScale, RoomBlueprint, RoomOccupant, RoomState, RoomZone, ScreenPosition,
        SeedLink, SeedPlace, SpatialUpdate, WorldAtlas,
    };

    let running = start(&STARTER_FILES).await;
    let state = Arc::clone(&running.state);

    let phone_one = hex_digits(&[0x61; 32]);
    let phone_two = hex_digits(&[0x62; 32]);
    let key_one = KeyHash::of(&phone_one);
    let key_two = KeyHash::of(&phone_two);
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock")
        .as_millis() as u64;
    let bob_persona = {
        let mut open = state.seats().open().await.expect("open books");
        open.books()
            .seat(&key_one, 1, Holder::Guest, "Player 1", now_ms);
        let kaelen = open
            .books()
            .add_hero(1, "Kaelen", "human", "fighter")
            .expect("add kaelen");
        open.books()
            .choose_hero(&key_one, kaelen.id)
            .expect("choose kaelen");
        open.books()
            .bind_persona(1, Some(&format!("hero-{}", kaelen.id)))
            .expect("bind seat 1 persona");

        open.books()
            .seat(&key_two, 2, Holder::Guest, "Player 2", now_ms);
        let bob = open
            .books()
            .add_hero(2, "Bob Marley", "human", "bard")
            .expect("add bob");
        open.books()
            .choose_hero(&key_two, bob.id)
            .expect("choose bob");
        let bob_persona = format!("hero-{}", bob.id);
        open.books()
            .bind_persona(2, Some(&bob_persona))
            .expect("bind seat 2 persona");

        open.save(Book::Seats).await.expect("save seats");
        open.save(Book::Heroes).await.expect("save heroes");
        bob_persona
    };

    let mut atlas = WorldAtlas::seed_from_named_places(
        "free_roam_region",
        "Lantern Crossroads",
        FREE_ROAM_START_ID,
        "Lantern Crossroads",
        &[
            SeedPlace {
                id: FREE_ROAM_START_ID.to_owned(),
                name: "Lantern Crossroads".to_owned(),
                parent_id: None,
                scale: PlaceScale::Site,
                kind: PlaceKind::Street,
                visibility: Some(DiscoveryState::Visited),
                summary: "Cobbled square.".to_owned(),
                links: vec![SeedLink {
                    to: "wayfarers_rest".to_owned(),
                    label: "Tavern door".to_owned(),
                    kind: EdgeKind::Door,
                    compass: Some(CompassDir::W),
                    state: EdgeState::Open,
                    lock_reason: None,
                    travel_minutes: 1,
                    bidirectional: true,
                }],
                battle_level: None,
            },
            SeedPlace {
                id: "wayfarers_rest".to_owned(),
                name: "Wayfarer's Rest".to_owned(),
                parent_id: None,
                scale: PlaceScale::Site,
                kind: PlaceKind::Tavern,
                visibility: Some(DiscoveryState::Seen),
                summary: "Warm tavern.".to_owned(),
                links: Vec::new(),
                battle_level: None,
            },
        ],
    )
    .expect("seed atlas");
    atlas
        .install_room_blueprint(
            FREE_ROAM_START_ID,
            RoomBlueprint {
                architecture: "Cobbled square.".to_owned(),
                lighting: "Brass lamps.".to_owned(),
                palette: "Warm ochre.".to_owned(),
                entry_threshold: "South gate.".to_owned(),
                zones: vec![RoomZone {
                    id: "desk".to_owned(),
                    name: "Guild Desk".to_owned(),
                    screen_position: ScreenPosition::Left,
                    description: "Posting desk.".to_owned(),
                }],
                discovered_features: Vec::new(),
            },
            RoomState {
                party_staging: PartyStaging::Threshold {
                    entrance: "South gate.".to_owned(),
                },
                occupants: vec![RoomOccupant {
                    name: "Guild Clerk".to_owned(),
                    look: "Half-elf clerk.".to_owned(),
                    voice_gender: Some("female".to_owned()),
                    voice_age: None,
                    portrait_media: None,
                    zone_id: "desk".to_owned(),
                    activity: "sorting ledgers".to_owned(),
                }],
                state_changes: Vec::new(),
            },
        )
        .expect("install room 1");
    atlas
        .install_room_blueprint(
            "wayfarers_rest",
            RoomBlueprint {
                architecture: "Timber tavern.".to_owned(),
                lighting: "Hearthlight.".to_owned(),
                palette: "Amber.".to_owned(),
                entry_threshold: "Oak door.".to_owned(),
                zones: vec![RoomZone {
                    id: "bar".to_owned(),
                    name: "Bar".to_owned(),
                    screen_position: ScreenPosition::Center,
                    description: "Oak bar.".to_owned(),
                }],
                discovered_features: Vec::new(),
            },
            RoomState {
                party_staging: PartyStaging::Threshold {
                    entrance: "Oak door.".to_owned(),
                },
                occupants: vec![RoomOccupant {
                    name: "Mera Flint".to_owned(),
                    look: "Innkeeper.".to_owned(),
                    voice_gender: Some("female".to_owned()),
                    voice_age: None,
                    portrait_media: None,
                    zone_id: "bar".to_owned(),
                    activity: "wiping glasses".to_owned(),
                }],
                state_changes: Vec::new(),
            },
        )
        .expect("install room 2");
    state.narrative().set_atlas(atlas);

    let post_action = |body: &str| {
        let phone = phone_one.clone();
        let port = running.port;
        let payload = body.to_owned();
        async move {
            let req = format!(
                "POST {PLAY_SEAT_ACTION} HTTP/1.1\r\nHost: 127.0.0.1\r\n\
                 {SEAT_KEY_HEADER}: {phone}\r\nContent-Type: application/json\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                payload.len()
            );
            raw_exchange(port, &req).await
        }
    };

    // 1. Talk targeting Guild Clerk by slug ID succeeds (200 OK) and passes clean target.
    let by_id = post_action(
        r#"{"action":"talk","said":1,"text":"Any open guild work?","to":"guild_clerk"}"#,
    )
    .await;
    assert!(
        by_id.starts_with("HTTP/1.1 200"),
        "expected 200 OK: {by_id}"
    );
    match state.seats().talk().take_line(&[1]).expect("talk queued").1 {
        InboxEntry::Line(line) => {
            assert_eq!(line.kind, SayKind::Talk);
            assert_eq!(line.to.as_deref(), Some("Guild Clerk"));
        }
        other => panic!("expected line, got {other:?}"),
    }

    // 2. Answer targeting Guild Clerk by display name succeeds (200 OK).
    let ask_id = state.seats().talk().ask(
        &[1],
        Asking {
            kind: AskKind::Line,
            prompt: "What do you do?".to_owned(),
            cards: Vec::new(),
            note: None,
        },
    );
    let by_name = post_action(&format!(
        r#"{{"action":"answer","said":2,"ask":{ask_id},"text":"Sign us up.","to":"Guild Clerk"}}"#
    ))
    .await;
    assert!(
        by_name.starts_with("HTTP/1.1 200"),
        "expected 200 OK: {by_name}"
    );
    match state
        .seats()
        .talk()
        .take_line(&[1])
        .expect("answer queued")
        .1
    {
        InboxEntry::Line(line) => {
            assert_eq!(line.kind, SayKind::Answer);
            assert_eq!(line.to.as_deref(), Some("Guild Clerk"));
        }
        other => panic!("expected line, got {other:?}"),
    }

    // 3. Talk targeting another seated party hero resolves cleanly to "Bob Marley".
    let to_party = post_action(&format!(
        r#"{{"action":"talk","said":3,"text":"Play us something lively.","to":"{bob_persona}"}}"#
    ))
    .await;
    assert!(
        to_party.starts_with("HTTP/1.1 200"),
        "expected 200 OK: {to_party}"
    );
    match state.seats().talk().take_line(&[1]).expect("party talk").1 {
        InboxEntry::Line(line) => {
            assert_eq!(line.to.as_deref(), Some("Bob Marley"));
        }
        other => panic!("expected line, got {other:?}"),
    }

    // 4. After moving to Wayfarer's Rest, Guild Clerk is rejected and Mera Flint succeeds.
    let outcome = state.narrative().with_atlas_mut(|atlas| {
        atlas
            .apply_spatial_update(
                SpatialUpdate::MoveToKnown {
                    place_id: "wayfarers_rest".to_owned(),
                    edge_id: None,
                },
                &[],
                &[],
            )
            .expect("moved")
    });
    assert!(outcome.moved, "expected atlas move: {outcome:?}");

    let left_behind = post_action(
        r#"{"action":"talk","said":4,"text":"Are you still there?","to":"guild_clerk"}"#,
    )
    .await;
    assert!(
        left_behind.starts_with("HTTP/1.1 404") && left_behind.contains("unknown_listener"),
        "occupant left in old room must be rejected: {left_behind}"
    );

    let new_room = post_action(
        r#"{"action":"talk","said":5,"text":"Two mugs of cider, please.","to":"mera_flint"}"#,
    )
    .await;
    assert!(
        new_room.starts_with("HTTP/1.1 200"),
        "new room occupant must be accepted: {new_room}"
    );
    match state
        .seats()
        .talk()
        .take_line(&[1])
        .expect("new room talk")
        .1
    {
        InboxEntry::Line(line) => {
            assert_eq!(line.to.as_deref(), Some("Mera Flint"));
        }
        other => panic!("expected line, got {other:?}"),
    }
}

#[tokio::test]
async fn seat_clue_delete_restore_combine_and_metered_illustrate_routes_work_end_to_end() {
    use df_playground::clues::ClueNote;
    use df_playground::overlay::Edit;
    use df_playground::path::SEAT_KEY_HEADER;
    use df_playground::scene::SceneChange;
    use df_playground::seat::wire::{
        ClueCombineReply, ClueDeleteReply, ClueIllustrateReply, ClueRestoreReply,
        PLAY_SEAT_CLUES_COMBINE, PLAY_SEAT_CLUES_DELETE, PLAY_SEAT_CLUES_ILLUSTRATE,
        PLAY_SEAT_CLUES_RESTORE, hex_digits,
    };
    use futures::future::BoxFuture;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use crate::imagegen::{
        BackendError, BackendRequest, GeneratedImage, ImageBackend, ImageGenerator,
    };
    use crate::seat::book::{Book, Holder};

    // Valid minimal 1x1 PNG bytes for the fake image backend.
    const TINY_PNG: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f,
        0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0a, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d, 0xb4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];

    struct FastEvidenceBackend {
        calls: Arc<AtomicU32>,
    }

    impl ImageBackend for FastEvidenceBackend {
        fn name(&self) -> &'static str {
            "openai"
        }

        fn check(&self) -> Result<(), BackendError> {
            Ok(())
        }

        fn generate<'a>(
            &'a self,
            _request: &'a BackendRequest,
            _deadline: Duration,
        ) -> BoxFuture<'a, Result<GeneratedImage, BackendError>> {
            let calls = Arc::clone(&self.calls);
            Box::pin(async move {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(GeneratedImage {
                    bytes: TINY_PNG.to_vec(),
                    mime: "image/png".to_owned(),
                    width_px: 1024,
                    height_px: 1024,
                    sha256_hex: "0".repeat(64),
                    duration: Duration::from_millis(5),
                    input_tokens: None,
                    output_tokens: None,
                    cleanup: None,
                })
            })
        }
    }

    let running = start(&STARTER_FILES).await;
    let state = Arc::clone(&running.state);
    let fixtures = state.playground().files().assets().join("fixtures");
    std::fs::create_dir_all(&fixtures).expect("create fixtures dir");
    let fixture_src = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/playground/fixtures/painters_day.json");
    std::fs::copy(&fixture_src, fixtures.join("painters_day.json"))
        .expect("copy painters_day.json");
    crate::playground::reconcile_fixtures(&state).expect("reconcile fixtures");
    let _ = crate::playground::go_fixture(&state, "painters_day.json").await;
    let media_dir = crate::media_library::media_directory(state.playground().files());
    std::fs::create_dir_all(&media_dir).expect("create media dir");
    std::fs::write(media_dir.join("ev-seal.png"), TINY_PNG).expect("write ev-seal");
    std::fs::write(media_dir.join("ev-wax.png"), TINY_PNG).expect("write ev-wax");
    std::fs::write(media_dir.join("ev-ink.png"), TINY_PNG).expect("write ev-ink");

    let backend_calls = Arc::new(AtomicU32::new(0));
    state.set_image_generator(Arc::new(ImageGenerator::new(
        Arc::new(FastEvidenceBackend {
            calls: Arc::clone(&backend_calls),
        }) as Arc<dyn ImageBackend>,
    )));

    let phone_key = hex_digits(&[0x5a; 32]);
    let key_hash = KeyHash::of(&phone_key);
    {
        let mut open = state.seats().open().await.expect("open books");
        open.books().seat(&key_hash, 1, Holder::Guest, "Lyra", 1);
        let hero = open
            .books()
            .add_hero(1, "Lyra", "elf", "wizard")
            .expect("add hero");
        let _ = open.books().choose_hero(&key_hash, hero.id);
        let _ = open.books().bind_persona(1, Some("hero-1"));
        open.save(Book::Seats).await.expect("save seats");
        open.save(Book::Heroes).await.expect("save heroes");
    }

    // Seed 3 clues (including multi-image evidence) and project one on TV.
    crate::playground::apply_scene_changes(
        &state,
        vec![
            SceneChange::Clues {
                notes: vec![
                    ClueNote {
                        id: "c_seal".to_owned(),
                        name: "Broken Seal".to_owned(),
                        detail: "Red wax crest.".to_owned(),
                        worked_out: true,
                        picture: Some("ev-seal.png".to_owned()),
                        pictures: vec!["ev-wax.png".to_owned()],
                    },
                    ClueNote {
                        id: "c_ink".to_owned(),
                        name: "Scraped Ink".to_owned(),
                        detail: "Altered midnight cargo.".to_owned(),
                        worked_out: true,
                        picture: Some("ev-ink.png".to_owned()),
                        pictures: vec!["ev-wax.png".to_owned()],
                    },
                    ClueNote {
                        id: "c_rumor".to_owned(),
                        name: "Tavern Rumor".to_owned(),
                        detail: "A passing whisper.".to_owned(),
                        worked_out: false,
                        picture: None,
                        pictures: Vec::new(),
                    },
                ],
            },
            SceneChange::ShowClue {
                clue: "c_rumor".to_owned(),
            },
        ],
    )
    .await
    .expect("seed clues");

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let router = super::player_router(Arc::clone(&state));
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    let post_json = |path: &'static str, body: String| {
        let key = phone_key.clone();
        async move {
            let mut stream = tokio::net::TcpStream::connect(addr).await.expect("connect");
            let req = format!(
                "POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\n\
                 {SEAT_KEY_HEADER}: {key}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(req.as_bytes()).await.expect("write");
            let mut raw = String::new();
            stream.read_to_string(&mut raw).await.expect("read");
            let status = raw.lines().next().unwrap_or("").to_owned();
            let json_body = raw.split_once("\r\n\r\n").map_or("", |(_, b)| b).to_owned();
            (status, json_body)
        }
    };

    // 1. Delete `c_rumor` (which was projected on TV): clears TV shown_clue & persists tombstone.
    let (status, body) = post_json(PLAY_SEAT_CLUES_DELETE, r#"{"clue_id":"c_rumor"}"#.into()).await;
    assert!(status.starts_with("HTTP/1.1 200"), "{status} {body}");
    let deleted: ClueDeleteReply = serde_json::from_str(&body).expect("delete reply");
    assert_eq!(deleted.clue_id, "c_rumor");
    assert_eq!(deleted.remaining, 2);
    assert_eq!(state.playground().snapshot().scene.shown_clue, Edit::Clear);
    let saved = crate::seat::live_state::load_clues_state(&state);
    assert!(saved.is_dismissed("c_rumor", "Tavern Rumor"));

    // 2. Restore `c_rumor` via Undo route: returns cleanly to the board.
    let (status, body) =
        post_json(PLAY_SEAT_CLUES_RESTORE, r#"{"clue_id":"c_rumor"}"#.into()).await;
    assert!(status.starts_with("HTTP/1.1 200"), "{status} {body}");
    let restored: ClueRestoreReply = serde_json::from_str(&body).expect("restore reply");
    assert_eq!(restored.clue.id, "c_rumor");
    assert_eq!(restored.total, 3);

    // 3. Combine `c_seal` + `c_ink` -> merges details, preserves worked_out=true, deduplicates all
    //    3 unique evidence pictures (`ev-seal.png`, `ev-wax.png`, `ev-ink.png`).
    let (status, body) = post_json(
        PLAY_SEAT_CLUES_COMBINE,
        r#"{"clue_ids":["c_seal","c_ink"],"name":"Smuggler Ledger"}"#.into(),
    )
    .await;
    assert!(status.starts_with("HTTP/1.1 200"), "{status} {body}");
    let combined: ClueCombineReply = serde_json::from_str(&body).expect("combine reply");
    assert_eq!(combined.merged_count, 2);
    assert_eq!(combined.total, 2);
    assert_eq!(combined.clue.name, "Smuggler Ledger");
    assert!(combined.clue.worked_out);
    assert!(combined.clue.detail.contains("Red wax crest."));
    assert!(combined.clue.detail.contains("Altered midnight cargo."));
    assert_eq!(
        combined.clue.all_pictures(),
        vec!["ev-seal.png", "ev-wax.png", "ev-ink.png"]
    );

    // 4. Illustrate `c_rumor` through metered `ImageGenerator::start(...)` -> queues non-blocking
    //    background job and attaches the stored media filename to `c_rumor`.
    let (status, body) = post_json(
        PLAY_SEAT_CLUES_ILLUSTRATE,
        r#"{"clue_id":"c_rumor"}"#.into(),
    )
    .await;
    assert!(status.starts_with("HTTP/1.1 200"), "{status} {body}");
    let illustrated: ClueIllustrateReply = serde_json::from_str(&body).expect("illustrate reply");
    assert_eq!(illustrated.clue_id, "c_rumor");
    assert_eq!(illustrated.status, "generating");

    let mut attached = false;
    for _ in 0..80 {
        if let Edit::Set(board) = state.playground().snapshot().scene.clues
            && let Some(note) = board.note("c_rumor")
            && !note.all_pictures().is_empty()
        {
            attached = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        attached,
        "background clue illustration must attach to board"
    );
    assert_eq!(backend_calls.load(Ordering::SeqCst), 1);

    // 5. Deleting all remaining clues emits `ClearClues` instead of failing `ClueBoard::check`.
    let (status, _) = post_json(PLAY_SEAT_CLUES_DELETE, r#"{"clue_id":"c_seal"}"#.into()).await;
    assert!(status.starts_with("HTTP/1.1 200"));
    let (status, body) = post_json(PLAY_SEAT_CLUES_DELETE, r#"{"clue_id":"c_rumor"}"#.into()).await;
    assert!(status.starts_with("HTTP/1.1 200"), "{status} {body}");
    assert_eq!(state.playground().snapshot().scene.clues, Edit::Clear);

    server.abort();
}
