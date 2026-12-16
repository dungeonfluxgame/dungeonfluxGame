use std::sync::Arc;

use df_playground::fixture::RollView;
use df_playground::scene::SceneChange;
use df_playground::seat::wire::hex_digits;
use df_table::canvas::Canvas;
use df_table::kind::KindRegistry;

use super::context::fallback_hero_display_name;
use super::narrative::{load_seat_or_baseline_sheet, should_show_delayed_damage_roll};
use crate::event_log::EventLog;
use crate::observe::{HostEventSink, WallClock};
use crate::playground::PlaygroundFiles;
use crate::seat::book::{Book, Holder};
use crate::seat::key::KeyHash;
use crate::state::AppState;

#[tokio::test]
async fn fallback_hero_display_name_resolves_created_hero_without_persona_file() {
    let dir = tempfile::tempdir().expect("temp dir");
    let assets = dir.path().join("assets");
    let pkg = dir.path().join("pkg");
    std::fs::create_dir_all(&assets).unwrap();
    std::fs::create_dir_all(&pkg).unwrap();
    let app = Arc::new(AppState::new(
        Canvas::new(KindRegistry::default()),
        HostEventSink::new(Arc::new(EventLog::default()), Arc::new(WallClock)),
        None,
        dir.path().join("kinds"),
        PlaygroundFiles::new(assets, pkg),
    ));

    let key = KeyHash::of(&hex_digits(&[7_u8; 32]));
    let hero_id = {
        let mut open = app.seats().open().await.expect("open books");
        open.books().seat(&key, 1, Holder::Guest, "Lyra", 1);
        let hero = open
            .books()
            .add_hero(1, "Lyra", "human", "wizard")
            .expect("add hero");
        let _ = open.books().choose_hero(&key, hero.id);
        open.save(Book::Seats).await.expect("save seats");
        open.save(Book::Heroes).await.expect("save heroes");
        hero.id
    };
    let char_id = format!("hero-{hero_id}");
    let sheet = load_seat_or_baseline_sheet(&app, 1).await;

    let resolved = fallback_hero_display_name(&app, &char_id, &sheet).await;
    assert_eq!(resolved.as_deref(), Some("Lyra"));

    // Non-hero unknown persona (no persona file, not seated, not hero-N) must remain None.
    let non_hero = fallback_hero_display_name(&app, "gauntlet_warrior", &sheet).await;
    assert_eq!(non_hero, None);
}

#[tokio::test]
async fn delayed_damage_roll_card_is_suppressed_while_battle_is_active() {
    let dir = tempfile::tempdir().expect("temp dir");
    let assets = dir.path().join("assets");
    let fixtures = assets.join("fixtures");
    let pkg = dir.path().join("pkg");
    std::fs::create_dir_all(&fixtures).unwrap();
    std::fs::create_dir_all(&pkg).unwrap();
    let fixture_src = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/playground/fixtures/painters_day.json");
    std::fs::copy(&fixture_src, fixtures.join("painters_day.json")).unwrap();
    let log = Arc::new(EventLog::default());
    let app = Arc::new(AppState::new(
        Canvas::new(KindRegistry::default()),
        HostEventSink::new(Arc::clone(&log), Arc::new(WallClock)),
        None,
        dir.path().join("kinds"),
        PlaygroundFiles::new(assets, pkg),
    ));
    crate::playground::reconcile_fixtures(&app).expect("reconciles fixtures");
    let _ = crate::playground::go_fixture(&app, "painters_day.json").await;

    let roll_id = "roll-attack-1";
    let damage_id = "roll-attack-1-damage";
    let sample_view = RollView {
        id: roll_id.to_owned(),
        title: "Longsword Attack".to_owned(),
        kind: df_playground::fixture::RollKind::MeleeAttack,
        mode: df_playground::fixture::RollMode::Normal,
        dice: vec![df_playground::fixture::RollDie {
            sides: 20,
            face: 17,
            role: df_playground::fixture::DieRole::Test,
            kept: true,
        }],
        modifiers: Vec::new(),
        total: 17,
        target: Some(df_playground::fixture::RollTarget {
            label: "AC".to_owned(),
            value: 14,
        }),
        outcome: Some(df_playground::fixture::RollOutcome::Hit),
        natural: df_playground::fixture::NaturalMark::Unmarked,
        inspiration_reroll: None,
        physics: None,
    };
    crate::playground::apply_scene_changes(
        &app,
        vec![SceneChange::Roll {
            view: sample_view,
            min_hold_ms: 1_000,
        }],
    )
    .await
    .expect("applies attack roll card");
    assert!(
        should_show_delayed_damage_roll(&app, roll_id, damage_id),
        "delayed damage roll must show when no battle is active"
    );

    app.battle_session()
        .set_test_active(std::collections::BTreeMap::from([(1, "hero-1".to_owned())]));
    assert!(
        !should_show_delayed_damage_roll(&app, roll_id, damage_id),
        "delayed damage roll must be suppressed when 3D battle is active"
    );
    assert!(
        log.after_sequence(0, 1_000).iter().any(|line| {
            line.text.contains("CHECK damage_roll_suppressed")
                && line.text.contains("reason=battle_active")
        }),
        "suppression must emit a clean CHECK damage_roll_suppressed trace"
    );
}
