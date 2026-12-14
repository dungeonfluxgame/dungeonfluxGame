use crate::dice_moment::{DiceQueue, told_by};
use crate::dice_moment_tests::roll;
use crate::dice_roll::RollKind;
use crate::pause::{FADE_MS, PauseChange, PauseClock, Standing, StateChip, summary};
use crate::turn_order_tests::{battle, combatant};
use crate::wire::{CombatantView, Side};

#[test]
fn demo_waits_for_the_scan_and_only_requests_play_once() {
    use crate::pause::DemoStart;
    let mut start = DemoStart::Waiting(None);
    assert!(!start.present(54000., true, false));
    assert!(!start.present(56400., true, false));
    assert!(start.present(57200., true, true));
    assert!(!start.present(57233., true, true));
    assert!(!start.present(57400., false, true));
    assert_eq!(start, DemoStart::Off);
    assert!(!start.present(61000., true, true));

    let mut running = DemoStart::Waiting(None);
    assert!(!running.present(800., false, false));
    assert!(!running.present(900., true, true));

    let mut loading = DemoStart::Waiting(None);
    assert!(!loading.present_stream(0., true, false, true));
    assert!(!loading.present_stream(12800., true, false, true));
    assert!(loading.present_stream(13900., true, true, false));
    let mut stalled = DemoStart::Waiting(None);
    assert!(!stalled.present_stream(0., true, false, true));
    assert!(stalled.present_stream(24000., true, false, true));

    let mut partial = DemoStart::Waiting(None);
    assert!(!partial.present(100., true, false));
    assert!(partial.present(12100., true, false));
    assert!(!partial.present(15100., true, true));
    assert_eq!(partial, DemoStart::Off);
}

#[test]
fn loading_does_not_flash_the_pause_menu_or_disable_later_manual_fades() {
    let mut clock = PauseClock::default();
    clock.set(true, 500.);
    clock.set(false, 3500.);
    clock.finish_loading();
    assert_eq!(clock.shown(3500.), 0.);
    assert_eq!(clock.play_ms(3500.), 500.);
    clock.set(true, 4000.);
    clock.set(false, 4800.);
    assert_eq!(clock.shown(4800. + FADE_MS * 0.5), 0.5);
}

#[test]
fn the_play_clock_stands_still_while_paused_and_resumes_where_it_stopped() {
    let mut clock = PauseClock::default();
    assert_eq!(clock.play_ms(1000.0), 1000.0);
    assert_eq!(
        clock.set(true, 1000.0),
        Some(PauseChange::Paused { at_ms: 1000.0 })
    );
    assert_eq!(clock.set(true, 1500.0), None, "once a pause");
    assert_eq!(clock.play_ms(9000.0), 1000.0);
    // Idle figures breathe on by as long as the battle stood still.
    assert_eq!(clock.breath_ms(9000.0), 8000.0);
    assert_eq!(
        clock.set(false, 11_000.0),
        Some(PauseChange::Resumed {
            at_ms: 11_000.0,
            paused_ms: 10_000.0
        })
    );
    assert_eq!(clock.play_ms(11_000.0), 1000.0);
    assert_eq!(clock.play_ms(11_250.0), 1250.0);
    assert_eq!(clock.breath_ms(11_250.0), 10_000.0);
}

#[test]
fn the_screen_fades_in_and_out_and_logs_its_show_and_hide_once() {
    let mut clock = PauseClock::default();
    assert_eq!(clock.shown(0.0), 0.0);
    assert_eq!(clock.overlay_change(0.0), None);
    clock.set(true, 1000.0);
    assert_eq!(
        clock.overlay_change(1000.0),
        Some(PauseChange::Shown { at_ms: 1000.0 })
    );
    assert!((clock.shown(1000.0 + FADE_MS / 2.0) - 0.5).abs() < 1e-6);
    assert_eq!(clock.shown(1000.0 + FADE_MS), 1.0);
    assert_eq!(clock.overlay_change(1200.0), None);
    // Resumed half-way through a fade-out's worth: it fades from where it stood.
    clock.set(false, 5000.0);
    assert!((clock.shown(5000.0 + FADE_MS / 2.0) - 0.5).abs() < 1e-6);
    assert_eq!(clock.overlay_change(5000.0 + FADE_MS / 2.0), None);
    assert_eq!(
        clock.overlay_change(5000.0 + FADE_MS),
        Some(PauseChange::Hidden {
            at_ms: 5000.0 + FADE_MS,
            shown_ms: 4000.0 + FADE_MS
        })
    );
}

#[test]
fn a_pause_mid_roll_freezes_the_dice_and_keeps_its_reveal_on_the_play_clock() {
    let mut clock = PauseClock::default();
    let mut queue = DiceQueue::default();
    queue.offer(&[roll(7, RollKind::Attack, &["vex"])], clock.play_ms(0.0));
    queue.advance(clock.play_ms(0.0), &|_| None);
    queue.advance(clock.play_ms(400.0), &|_| None);
    let reveal_before = queue.reveals(clock.play_ms(400.0));
    clock.set(true, 400.0);
    // Ten seconds of page time pass under the screen; the moment neither reveals nor ends.
    for page_ms in [2000.0, 6000.0, 10_400.0] {
        queue.advance(clock.play_ms(page_ms), &|_| None);
        assert!(queue.playing().is_some(), "still mid-roll at {page_ms}");
        assert_eq!(queue.reveals(clock.play_ms(page_ms)), reveal_before);
    }
    clock.set(false, 10_400.0);
    assert_eq!(queue.reveals(clock.play_ms(10_400.0)), reveal_before);
    let reveal_ms = reveal_before[0].1;
    // It reveals as long after the resume as it was due after the pause.
    let page_reveal_ms = reveal_ms + 10_000.0;
    queue.advance(clock.play_ms(page_reveal_ms + 1.0), &|_| None);
    assert!(
        queue
            .reveals(clock.play_ms(page_reveal_ms + 1.0))
            .is_empty()
    );
}

#[test]
fn the_screen_tells_only_what_the_panels_show_the_party_and_the_foes_still_standing() {
    let mut kaelen = combatant("hero-3", Side::Heroes, "ranger");
    kaelen.name = "Kaelen".to_owned();
    let mut wren = combatant("hero-4", Side::Heroes, "cleric");
    wren.name = "Wren".to_owned();
    wren.hit_points = 0;
    wren.death_saves = Some((1, 2));
    let mut ogre_1 = combatant("ogre_1", Side::Enemies, "ogre");
    ogre_1.name = "Ogre 1".to_owned();
    let mut ogre_2 = combatant("ogre_2", Side::Enemies, "ogre");
    ogre_2.name = "Ogre 2".to_owned();
    ogre_2.hit_points = 0;
    ogre_2.conditions = vec!["dead".to_owned()];
    let mut read = battle(
        vec![kaelen.clone(), wren.clone(), ogre_1.clone(), ogre_2.clone()],
        Some("hero-3"),
    );
    read.round = 3;
    let told = summary(&read, "Church of the Holy Apostles");
    assert_eq!(told.place, "Church of the Holy Apostles");
    assert_eq!((told.round, told.turn.as_deref()), (3, Some("Kaelen")));
    assert_eq!(
        told.heroes
            .iter()
            .map(|hero| (hero.name.as_str(), hero.standing))
            .collect::<Vec<_>>(),
        vec![("Kaelen", Standing::Up), ("Wren", Standing::Down)]
    );
    assert_eq!(told.heroes[1].death_saves, Some((1, 2)));
    assert_eq!(
        told.foes
            .iter()
            .map(|foe| foe.name.as_str())
            .collect::<Vec<_>>(),
        vec!["Ogre 1"],
        "a dead foe is not listed"
    );
    // While the die deciding Ogre 1's death still rolls, the screen does not tell it.
    let mut later = read.clone();
    later.combatants[2].hit_points = 0;
    later.combatants[2].conditions = vec!["dead".to_owned()];
    let shown = told_by(&later, &read.combatants, &[(40, 5000.0)], 1000.0);
    let told = summary(&shown, "Church of the Holy Apostles");
    assert_eq!(told.foes.len(), 1, "Ogre 1 still stands on the screen");
    assert!(!told.over);
    // Once it is over, the screen tells who won, not whose turn it was; not before the die that
    // ended it lands.
    let mut won = later.clone();
    won.phase = "ended".to_owned();
    won.winner = Some("heroes".to_owned());
    let told = summary(
        &told_by(&won, &read.combatants, &[(40, 5000.0)], 1000.0),
        "Church",
    );
    assert_eq!((told.over, told.winner), (false, None), "still rolling");
    let told = summary(
        &told_by(&won, &read.combatants, &[(40, 5000.0)], 6000.0),
        "Church",
    );
    assert_eq!((told.over, told.winner), (true, Some(Side::Heroes)));
}

#[test]
fn a_hero_shows_one_state_chip_its_most_severe() {
    let hero = |id: &str, hit_points: i64| CombatantView {
        hit_points,
        ..combatant(id, Side::Heroes, "fighter")
    };
    let mut dead = hero("hero-1", 0);
    dead.conditions = vec![
        "unconscious".to_owned(),
        "dead".to_owned(),
        "prone".to_owned(),
    ];
    let mut down = hero("hero-2", 0);
    down.conditions = vec!["prone".to_owned(), "unconscious".to_owned()];
    down.death_saves = Some((1, 2));
    let mut held = hero("hero-3", 9);
    held.conditions = vec![
        "bardic_inspiration".to_owned(),
        "prone".to_owned(),
        "grappled".to_owned(),
    ];
    let well = hero("hero-4", 9);
    let told = summary(&battle(vec![dead, down, held, well], None), "Church");
    let chips: Vec<Option<StateChip>> = told.heroes.iter().map(|hero| hero.state_chip()).collect();
    assert_eq!(
        chips,
        vec![
            Some(StateChip::Dead),
            Some(StateChip::Down(Some((1, 2)))),
            Some(StateChip::Condition("grappled".to_owned())),
            None,
        ]
    );
}
