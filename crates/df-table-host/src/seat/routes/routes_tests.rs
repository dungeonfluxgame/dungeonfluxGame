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
            assert_eq!(
                line.text,
                "Travel to Wayfarer's Rest [place_id=wayfarers_rest]"
            );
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
            assert_eq!(
                line.text,
                "Travel to Wayfarer's Rest [place_id=wayfarers_rest]"
            );
        }
        other => panic!("expected inbox line, got {other:?}"),
    }
}
