use crate::vfx::{Form, Impact, Look, Model, Timing, VfxManifest};
use crate::vfx_play::{Aim, BLOW_AT_MS, FLASH_MS, Place, STAGGER_MS, Staged, StagedArea, VfxPlay};
use crate::vfx_shapes::{Mask, VfxVertex};
use crate::wire::{AreaView, VfxLogEntry, VfxPhase};

/// A frame every this many milliseconds: the page's 30 frames a second.
const FRAME_MS: f64 = 1000.0 / 30.0;

fn place(x: f32, z: f32) -> Place {
    Place {
        base: [x, 0.0, z],
        eye: [x, 1.6, z],
        height_m: 1.8,
        hand: None,
        chest: None,
    }
}

fn look(form: Form, timing: Timing, model: Option<Model>) -> Look {
    Look {
        recipe: format!("test/{}/fire", form.key()),
        form,
        family: "fire".to_owned(),
        timing,
        model,
        impact: Impact::Flare,
        rider: None,
    }
}

fn bolt() -> Timing {
    Timing {
        windup_ms: 250.0,
        speed_mps: 14.0,
        min_travel_ms: 380.0,
        max_travel_ms: 900.0,
        impact_ms: 600.0,
        ..Timing::default()
    }
}

fn shot(seq: u64, look: Look, hit: Option<bool>) -> Staged {
    Staged {
        seq,
        look,
        family: 0,
        actor: Some(("archer".to_owned(), place(0.0, 0.0))),
        aims: vec![Aim {
            id: "goblin".to_owned(),
            place: place(6.0, 0.0),
            hit,
            critical: false,
        }],
        area: None,
        from: None,
        to: None,
        ready_ms: 1000.0,
        rider: None,
    }
}

/// Plays `play` frame by frame from `from_ms` until nothing is left, returning its log.
fn run(play: &mut VfxPlay, from_ms: f64) -> Vec<VfxLogEntry> {
    let mut now = from_ms;
    let mut log = Vec::new();
    while play.any() && now < from_ms + 20_000.0 {
        play.build(now, now - FRAME_MS);
        log.extend(play.take_log());
        now += FRAME_MS;
    }
    assert!(!play.any(), "every effect ends");
    log
}

fn first(log: &[VfxLogEntry], part: &str, phase: VfxPhase) -> VfxLogEntry {
    log.iter()
        .find(|entry| entry.part == part && entry.phase == phase)
        .unwrap_or_else(|| panic!("no {part} {phase:?} in {log:#?}"))
        .clone()
}

#[test]
fn a_hit_launches_after_the_wind_up_flies_at_least_its_least_travel_and_flashes_its_target() {
    let mut play = VfxPlay::default();
    play.add(&shot(1, look(Form::Bolt, bolt(), None), Some(true)));
    let log = run(&mut play, 1000.0);
    let flight = first(&log, "projectile", VfxPhase::Start);
    assert!(flight.at_ms >= 1250.0 && flight.at_ms < 1250.0 + FRAME_MS);
    // Six metres from hand to chest at 14 m/s.
    let flown_ms = 6000.0 / 14.0;
    assert!((flight.duration_ms - flown_ms).abs() < 0.1);
    let impact = first(&log, "impact", VfxPhase::Start);
    assert!((impact.at_ms - (1250.0 + flown_ms)).abs() < FRAME_MS);
    assert_eq!(impact.hit, Some(true));
    let ended = first(&log, "impact", VfxPhase::End);
    assert!((ended.duration_ms - 600.0).abs() <= FRAME_MS + 1.0);
    assert!(log.iter().all(|entry| entry.recipe == "test/bolt/fire"));

    let mut play = VfxPlay::default();
    play.add(&shot(1, look(Form::Bolt, bolt(), None), Some(true)));
    let landed_ms = 1250.0 + flown_ms;
    assert_eq!(play.flash("goblin", landed_ms - 1.0), 0.0);
    assert!(play.flash("goblin", landed_ms + 10.0) > 0.9);
    assert_eq!(play.flash("goblin", landed_ms + FLASH_MS + 1.0), 0.0);

    // A short shot still flies its least travel.
    let mut play = VfxPlay::default();
    let mut close = shot(1, look(Form::Bolt, bolt(), None), Some(true));
    close.aims[0].place = place(2.0, 0.0);
    play.add(&close);
    let log = run(&mut play, 1000.0);
    assert_eq!(
        first(&log, "projectile", VfxPhase::Start).duration_ms,
        380.0
    );
}

#[test]
fn a_miss_strikes_the_floor_past_its_target_and_flashes_nothing() {
    let mut play = VfxPlay::default();
    play.add(&shot(2, look(Form::Bolt, bolt(), None), Some(false)));
    assert!((1000..3000).all(|at| play.flash("goblin", f64::from(at)) == 0.0));
    // On the frame it lands the impact's quads lie past the target, low by the floor.
    let mut now = 1000.0;
    let frame = loop {
        let frame = play.build(now, now - FRAME_MS);
        if play
            .take_log()
            .iter()
            .any(|entry| entry.part == "miss_impact")
        {
            break frame;
        }
        now += FRAME_MS;
        assert!(now < 5000.0, "the miss lands");
    };
    let (x, y) = frame
        .quads
        .iter()
        .fold((f32::MIN, f32::MAX), |(x, y), vertex| {
            (x.max(vertex[0]), y.min(vertex[1]))
        });
    assert!(x > 6.0 + 1.0, "the miss lands beyond the target, at x {x}");
    assert!(y < 0.6, "the miss lands by the floor, at y {y}");
    let log = run(&mut play, now + FRAME_MS);
    assert!(
        log.iter()
            .any(|entry| entry.part == "miss_impact" && entry.hit == Some(false))
    );
}

#[test]
fn one_actors_effects_launch_one_after_another() {
    let mut play = VfxPlay::default();
    play.add(&shot(3, look(Form::Bolt, bolt(), None), Some(true)));
    play.add(&shot(4, look(Form::Bolt, bolt(), None), Some(true)));
    let log = run(&mut play, 1000.0);
    let launches: Vec<f64> = log
        .iter()
        .filter(|entry| entry.part == "projectile" && entry.phase == VfxPhase::Start)
        .map(|entry| entry.at_ms)
        .collect();
    assert_eq!(launches.len(), 2);
    assert!(launches[1] - launches[0] >= STAGGER_MS - FRAME_MS);
}

#[test]
fn darts_fly_their_count_at_each_target_and_a_missile_keeps_its_shape_between_frames() {
    let darts = Timing { count: 3, ..bolt() };
    let mut play = VfxPlay::default();
    play.add(&shot(5, look(Form::Darts, darts, None), Some(true)));
    let log = run(&mut play, 1000.0);
    let flown = log
        .iter()
        .filter(|entry| entry.part == "projectile" && entry.phase == VfxPhase::Start)
        .count();
    assert_eq!(flown, 3);
    let mut recorded = shot(55, look(Form::Darts, darts, None), None);
    recorded.aims = vec![recorded.aims[0].clone(); 3];
    play.add(&recorded);
    assert_eq!(
        run(&mut play, 1000.)
            .iter()
            .filter(|e| e.part == "projectile" && e.phase == VfxPhase::Start)
            .count(),
        3
    );

    let mut play = VfxPlay::default();
    play.add(&shot(
        6,
        look(Form::Missile, bolt(), Some(Model::Dagger)),
        Some(true),
    ));
    let frame = play.build(1400.0, 1400.0 - FRAME_MS);
    assert!(!frame.missiles.is_empty());
    assert_eq!(frame.missiles.len(), frame.missiles_before.len());
    assert_eq!(
        frame.quads.len(),
        6,
        "a physical missile is a model with one faint streak"
    );
}

#[test]
fn a_burst_away_from_its_caster_flies_there_first_then_opens_and_flashes_its_creatures() {
    let burst = Timing {
        windup_ms: 300.0,
        speed_mps: 16.0,
        min_travel_ms: 350.0,
        max_travel_ms: 900.0,
        hold_ms: 700.0,
        fade_ms: 600.0,
        ..Timing::default()
    };
    let area = StagedArea {
        view: AreaView {
            shape: "sphere".to_owned(),
            origin: [6, 0],
            origin_h_m: 0.0,
            size_ft: 20,
            squares: vec![[5, 0], [6, 0], [7, 0]],
            damage_type: Some("fire".to_owned()),
        },
        origin: [9.0, 0.0, 0.0],
        squares: vec![[7.6, 0.0, 0.0], [9.0, 0.0, 0.0], [10.4, 0.0, 0.0]],
        square_m: 1.524,
    };
    let staged = Staged {
        area: Some(area),
        ..shot(7, look(Form::Burst, burst, None), None)
    };
    let mut play = VfxPlay::default();
    play.add(&staged);
    let log = run(&mut play, 1000.0);
    let bead = first(&log, "projectile", VfxPhase::Start);
    let opened = first(&log, "area", VfxPhase::Start);
    assert!((opened.at_ms - (bead.at_ms + bead.duration_ms)).abs() <= FRAME_MS);
    assert_eq!(opened.duration_ms, 1300.0);
    assert!(
        log.iter().any(|entry| entry.part == "glow"),
        "the caster glows as it casts"
    );
    assert!(
        play.flash("goblin", opened.at_ms + 130.0) == 0.0,
        "ended effects flash nothing"
    );

    let mut play = VfxPlay::default();
    play.add(&staged);
    let flash_at = opened.at_ms + 120.0 + 10.0;
    assert!(play.flash("goblin", flash_at) > 0.0);

    let mut spell = staged;
    spell.look.recipe = "spell:fireball/burst/fire".into();
    let mut edge = spell.aims[0].clone();
    edge.id = "upper bank".into();
    let raised = [9., 1.2, -6.096];
    edge.place.base = raised;
    spell.aims.push(edge);
    let mut fire = VfxPlay::default();
    fire.add(&spell);
    // Release from a live rig must not move the first ignition back to the caster.
    let release = fire.charge_release("archer", 1200.).unwrap();
    fire.pose_casts(release, |_| Some([[0.1, 1.5, 0.2], [0., 1., 0.]]));
    let contact = fire
        .take_landings()
        .into_iter()
        .find(|l| l.target.as_deref() == Some("upper bank"))
        .unwrap()
        .at_ms;
    let frame = fire.build(contact, contact - FRAME_MS);
    // One continuous pressure sheet for the cast, irrespective of victim count.
    let wave = frame
        .quads
        .iter()
        .filter(|v| mask_of(v) == Mask::FireWave as u32 as f32)
        .count();
    assert_eq!(wave, 6);
    for [x, y, z] in [raised, spell.aims[0].place.base] {
        assert!(
            frame
                .quads
                .iter()
                .any(|v| mask_of(v) == Mask::Combustion as u32 as f32
                    && v[0] == x
                    && v[2] == z
                    && v[1] > y
                    && v[1] < y + 1.
                    && v[15] > 0.5)
        );
        assert!(
            frame
                .quads
                .iter()
                .any(|v| mask_of(v) == Mask::FireSpill as u32 as f32
                    && (v[1] - y - 0.06).abs() < 0.001
                    && v[15] > 0.4)
        );
    }
    assert!(frame.quads.iter().all(|v| v.iter().all(|f| f.is_finite())));
    let remains = fire.build(contact + 1800., contact + 1767.);
    assert!(
        remains
            .quads
            .iter()
            .any(|v| mask_of(v) == Mask::Char as u32 as f32 && v[15] > 0.)
    );
    assert!(
        remains
            .quads
            .iter()
            .all(|v| mask_of(v) != Mask::FireWave as u32 as f32)
    );
    let clear = fire.build(contact + 5400., contact + 5367.);
    assert!(
        clear
            .quads
            .iter()
            .all(|v| mask_of(v) != Mask::Char as u32 as f32)
    );
    spell.aims.pop();
    spell.look.recipe = "spell:acid_splash/burst/acid".into();
    let mut play = VfxPlay::default();
    play.add(&spell);
    let burst = play.build(flash_at, flash_at - FRAME_MS);
    assert!(
        burst
            .quads
            .iter()
            .any(|v| mask_of(v) == Mask::Shockfront as u32 as f32)
    );
    assert!(
        burst
            .quads
            .iter()
            .all(|v| mask_of(v) != Mask::Fill as u32 as f32)
    );
}

#[test]
fn a_modelled_figure_s_missile_leaves_its_hand_and_lands_on_its_target_s_posed_chest() {
    let mut play = VfxPlay::default();
    let mut aimed = shot(1, look(Form::Bolt, bolt(), None), Some(true));
    let hand = [0.3, 1.1, 0.4];
    let chest = [8.0, 0.9, 0.0];
    if let Some((_, actor)) = &mut aimed.actor {
        actor.hand = Some(hand);
    }
    aimed.aims[0].place.chest = Some(chest);
    play.add(&aimed);
    let log = run(&mut play, 1000.0);
    let flown_m = (0..3)
        .map(|axis| (chest[axis] - hand[axis]).powi(2))
        .sum::<f32>()
        .sqrt();
    let flight = first(&log, "projectile", VfxPhase::Start);
    assert!((flight.duration_ms - f64::from(flown_m) * 1000.0 / 14.0).abs() < 0.5);
    let landed = play.take_landings();
    assert!(
        landed
            .iter()
            .any(|landing| landing.target.as_deref() == Some("goblin") && landing.point == chest),
        "{landed:?}"
    );
}

#[test]
fn an_arrow_leaves_the_final_draw_only_for_its_own_sequence() {
    let mut play = VfxPlay::default();
    let mut aimed = shot(
        22,
        look(Form::Missile, missile(), Some(Model::Arrow)),
        Some(true),
    );
    aimed.actor.as_mut().unwrap().1.hand = Some([0., 1., 0.]);
    let chest = [6., 0.8, 0.];
    aimed.aims[0].place.chest = Some(chest);
    play.add(&aimed);
    play.clear_ally(21);
    play.clear_ally(22);
    play.align_arrow(22, [1.5, 1., 0.]);
    play.align_arrow(21, [12., 1., 0.]);
    assert_eq!(play.missile_at(21, 1000.), None);
    assert_eq!(play.missile_at(22, 999.), None);
    assert_eq!(play.missile_at(22, 1000.), Some([1.5, 1., 0.]));
    assert!(play.missile_at(22, 1030.).unwrap()[0] > 1.5);
    let start = play.build_exposed(1000., 980., 0.);
    assert!(!start.missiles.is_empty());
    assert!(start.missiles.iter().all(|v| (0.6..1.8).contains(&v[0])));
    play.align_arrow(22, [12., 1., 0.]);
    let following = play.build_exposed(1030., 1000., 0.);
    assert!(following.missiles.iter().all(|v| v[0] < 6.));
    assert!(play.landings().iter().any(|l| l.point == chest));
    let at = play
        .landings()
        .iter()
        .find(|l| l.point == chest)
        .unwrap()
        .at_ms;
    let turn = |angle| df_rig::Quat::from_axis_angle(df_rig::Vec3::new(0., 0., 1.), angle);
    play.follow_contact(at + 50., |_| Some(([6., 1.2, 0.], turn(0.8))));
    let contact = play.build(at + 50., at);
    assert!(!contact.missiles.is_empty());
    assert_eq!(contact.missiles.len(), contact.missiles_before.len());
    assert!(contact.missiles.iter().all(|v| v[1] > 1.1));
    play.follow_contact(at + 1900., |_| Some(([6., 1.2, 0.], turn(1.6))));
    let turned = play.build(at + 1900., at + 50.);
    assert!(turned.missiles.iter().any(|v| v[1] < 0.88));
    play.follow_contact(at + 2400., |_| Some(([6., 0.3, 0.], turn(0.8))));
    let falling = play.build(at + 2400., at + 50.);
    assert_eq!(falling.missiles.len(), contact.missiles.len());
    assert!(falling.missiles.iter().all(|v| v[1] < 0.6));
    play.follow_contact(at + 2600., |_| None);
    assert!(play.build(at + 2600., at + 2400.).missiles.is_empty());
    assert!(play.build(at + 4100., at + 2600.).missiles.is_empty());
    assert!(!play.any());
}

#[test]
fn a_blow_struck_from_beyond_reach_comes_down_at_its_target() {
    // A spell's hand (Arcane Hand's smash) at a target six metres off: every piece of its arc
    // stays by the target, never a sheet swept from the caster.
    let timing = Timing {
        windup_ms: 200.0,
        hold_ms: 300.0,
        fade_ms: 220.0,
        impact_ms: 600.0,
        ..Timing::default()
    };
    for form in [Form::Smash, Form::Slash, Form::Thrust] {
        let mut play = VfxPlay::default();
        play.add(&shot(5, look(form, timing, None), Some(true)));
        let mut drawn = 0;
        let mut now = 1000.0;
        while play.any() && now < 5000.0 {
            for vertex in play.build(now, now - FRAME_MS).quads {
                drawn += 1;
                let gap = (vertex[0] - 6.0).hypot(vertex[2]);
                assert!(
                    gap < 1.6,
                    "{form:?} at {vertex:?}, {gap:.2} m from its target"
                );
            }
            now += FRAME_MS;
        }
        assert!(drawn > 0, "{form:?} draws");
    }
}

/// A weapon's look in the steel family striking as `impact`.
fn weapon(form: Form, timing: Timing, model: Option<Model>, impact: Impact) -> Look {
    Look {
        recipe: format!("test/{}/steel", form.key()),
        family: "steel".to_owned(),
        impact,
        ..look(form, timing, model)
    }
}

fn thrust() -> Timing {
    Timing {
        windup_ms: 120.0,
        hold_ms: 250.0,
        fade_ms: 180.0,
        impact_ms: 450.0,
        ..Timing::default()
    }
}

fn missile() -> Timing {
    Timing {
        windup_ms: 300.0,
        speed_mps: 24.0,
        min_travel_ms: 300.0,
        max_travel_ms: 800.0,
        fade_ms: 100.0,
        impact_ms: 450.0,
        arc_share: 0.06,
        ..Timing::default()
    }
}

/// Every effect vertex drawn while `play` runs from `from_ms` to its end.
fn every_vertex(play: &mut VfxPlay, from_ms: f64) -> Vec<VfxVertex> {
    let mut now = from_ms;
    let mut drawn = Vec::new();
    while play.any() && now < from_ms + 20_000.0 {
        drawn.extend(play.build(now, now - FRAME_MS).quads);
        now += FRAME_MS;
    }
    drawn
}

/// The vertex's mask, as `vfx_shapes::vertex` packs it.
fn mask_of(vertex: &VfxVertex) -> f32 {
    vertex[12]
}

#[test]
fn a_thrust_stays_by_its_target_s_chest_whatever_the_gap() {
    for gap in [1.2, 2.5, 6.0] {
        for hit in [Some(false), Some(true)] {
            let mut play = VfxPlay::default();
            let mut stab = shot(
                9,
                weapon(Form::Thrust, thrust(), None, Impact::Puncture),
                hit,
            );
            stab.aims[0].place = place(gap, 0.0);
            let chest = [gap, 1.6 - 1.8 * 0.3, 0.0];
            play.add(&stab);
            // Every piece but the hit's flying sparks (its impact's, not the stab's).
            let drawn: Vec<VfxVertex> = every_vertex(&mut play, 1000.0)
                .into_iter()
                .filter(|vertex| mask_of(vertex) != Mask::Spark as u32 as f32)
                .collect();
            assert!(!drawn.is_empty(), "a stab at {gap} m draws");
            for vertex in drawn {
                let off = (0..3)
                    .map(|axis| (vertex[axis] - chest[axis]).powi(2))
                    .sum::<f32>()
                    .sqrt()
                    + vertex[3].hypot(vertex[4]);
                assert!(
                    off <= 0.6,
                    "a stab at {gap} m ({hit:?}) draws {off:.2} m from the chest: {vertex:?}"
                );
            }
        }
    }
}

#[test]
fn coverage_follows_the_visible_launch_including_recipe_windup_and_stagger() {
    let mut play = VfxPlay::default();
    let mut cast = shot(20, look(Form::Bolt, bolt(), None), Some(true));
    play.add(&cast);
    assert_eq!(play.launch_ms(20), Some(1250.));
    cast.seq = 21;
    cast.actor.as_mut().unwrap().1.hand = Some([0.2, 1., 0.]);
    play.add(&cast);
    assert_eq!(play.launch_ms(21), Some(1000. + STAGGER_MS));
    assert_eq!(play.launch_ms(22), None);
    play.clear();
    assert_eq!(play.launch_ms(20), None);
}

#[test]
fn a_bonus_shares_the_physical_hit_without_a_second_swing_or_camera_kick() {
    for form in [Form::Slash, Form::Missile] {
        for early in [true, false] {
            for hit in [true, false] {
                let mut play = VfxPlay::default();
                let primary = shot(128, look(form, bolt(), None), Some(hit));
                let accent = shot(129, look(Form::Slash, bolt(), None), None);
                if early {
                    play.accent(128, accent.clone());
                }
                play.add(&primary);
                if !early {
                    play.accent(128, accent);
                }
                let landed = play.take_landings();
                assert_eq!(landed.len(), 1);
                assert_eq!(landed[0].seq, 128);
                let mut control = VfxPlay::default();
                control.add(&primary);
                control.take_landings();
                let follow = shot(135, look(form, bolt(), None), Some(true));
                for p in [&mut control, &mut play] {
                    p.add(&follow);
                }
                assert_eq!(play.landings(), control.landings());
                let log = run(&mut play, 1000.);
                let extra: Vec<_> = log
                    .iter()
                    .filter(|e| e.seq == 129 && e.phase == VfxPhase::Start)
                    .collect();
                assert_eq!(extra.len(), usize::from(hit));
                if hit {
                    let first = log
                        .iter()
                        .find(|e| e.seq == 128 && e.phase == VfxPhase::Start && e.part == "impact")
                        .unwrap();
                    assert_eq!(extra[0].part, "impact");
                    assert_eq!(extra[0].at_ms, first.at_ms);
                }
            }
        }
    }
}

#[test]
fn a_strike_accent_cannot_cross_a_reset_or_switch_targets() {
    for restart in [true, false] {
        let mut play = VfxPlay::default();
        let mut extra = shot(129, look(Form::Slash, bolt(), None), None);
        if !restart {
            extra.aims[0].id = "another".into();
        }
        play.accent(128, extra);
        if restart {
            play.clear();
        }
        play.add(&shot(128, look(Form::Slash, bolt(), None), Some(true)));
        assert_eq!(play.take_landings().len(), 1);
        assert!(run(&mut play, 1000.).iter().all(|e| e.seq != 129));
    }
}

#[test]
fn blow_lands_at_contact_regardless_of_result_or_smear_length() {
    for hit in [false, true] {
        for hold_ms in [100., 650.] {
            let timing = Timing {
                hold_ms,
                impact_ms: 450.,
                ..Timing::default()
            };
            for form in [
                Form::Slash,
                Form::Thrust,
                Form::Smash,
                Form::Claw,
                Form::Bite,
            ] {
                let mut swing = shot(
                    3,
                    weapon(
                        form,
                        Timing {
                            windup_ms: 224.,
                            ..timing
                        },
                        None,
                        Impact::Cut,
                    ),
                    Some(hit),
                );
                swing.actor.as_mut().unwrap().1.hand = Some([0.4, 1., 0.]);
                let mut play = VfxPlay::default();
                play.add(&swing);
                let l = &play.landings()[0];
                assert_eq!(l.hit, Some(hit));
                assert_eq!(l.at_ms, 1000. + BLOW_AT_MS, "{form:?}");
            }
        }
    }
}

#[test]
fn a_swing_s_smear_faces_the_eye_about_its_path_without_a_crack() {
    let timing = Timing {
        windup_ms: 150.0,
        hold_ms: 300.0,
        fade_ms: 200.0,
        impact_ms: 450.0,
        ..Timing::default()
    };
    let mut play = VfxPlay::default();
    let mut swing = shot(
        3,
        weapon(Form::Slash, timing, None, Impact::Cut),
        Some(true),
    );
    swing.aims[0].place = place(1.5, 0.0);
    if let Some((_, actor)) = &mut swing.actor {
        actor.hand = Some([0.55, 1.15, 0.25]);
    }
    play.add(&swing);
    // The blow meets its target `BLOW_AT_MS` after its actor is ready (1000 ms).
    let frame = play.build(1000.0 + BLOW_AT_MS, 1000.0 + BLOW_AT_MS - FRAME_MS);
    let smear: Vec<VfxVertex> = frame
        .quads
        .into_iter()
        .filter(|vertex| mask_of(vertex) == Mask::Swing as u32 as f32)
        .collect();
    assert!(smear.len() >= 6 * 4, "the smear is drawn at its contact");
    // A low cinematic eye, off to one side.
    let eye = [-2.5, 1.0, -3.5];
    let unit = |v: [f32; 3]| {
        let length = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        v.map(|value| value / length)
    };
    let sub = |a: [f32; 3], b: [f32; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let cross = |a: [f32; 3], b: [f32; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    // Where `vfx.wgsl`'s `vs_piece` puts a beam's corner: across its axis, square to the eye.
    let placed = |vertex: &VfxVertex| {
        let at = [vertex[0], vertex[1], vertex[2]];
        let side = unit(cross(
            unit([vertex[5], vertex[6], vertex[7]]),
            unit(sub(eye, at)),
        ));
        std::array::from_fn::<f32, 3, _>(|axis| at[axis] + side[axis] * vertex[3])
    };
    for (index, quad) in smear.chunks(6).enumerate() {
        let (a, b, c) = (placed(&quad[0]), placed(&quad[1]), placed(&quad[2]));
        let normal = unit(cross(sub(b, a), sub(c, a)));
        let middle = std::array::from_fn(|axis| (a[axis] + b[axis] + c[axis]) / 3.0);
        let to_eye = unit(sub(eye, middle));
        let path = unit(sub(
            [quad[1][0], quad[1][1], quad[1][2]],
            [quad[0][0], quad[0][1], quad[0][2]],
        ));
        // The best a strip along `path` can face the eye: all of it where the path crosses the
        // view, less where the path runs toward the eye and a bend twists the stretch.
        let best = (1.0 - dot(path, to_eye).powi(2)).sqrt();
        let facing = dot(normal, to_eye).abs();
        let least = if best >= 0.8 { 0.95 } else { 0.55 };
        assert!(
            facing >= least * best,
            "stretch {index} faces the eye {facing:.3} of a possible {best:.3}"
        );
    }
    let stretches: Vec<&[VfxVertex]> = smear.chunks(6).collect();
    for pair in stretches.windows(2) {
        // A stretch's near edge (its first and last corners) is the one before's far edge.
        assert_eq!(pair[1][0], pair[0][1], "the smear bends without a crack");
        assert_eq!(pair[1][5], pair[0][2], "the smear bends without a crack");
    }
}

#[test]
fn the_first_contact_frame_uses_the_live_prop_and_keeps_the_original_event_clock() {
    use crate::vfx_play::{LandingKind, VfxFrame};
    let mut play = VfxPlay::default();
    let mut hit = shot(
        4,
        weapon(Form::Thrust, thrust(), None, Impact::Puncture),
        Some(true),
    );
    hit.aims[0].place = place(1.5, 0.);
    play.add(&hit);
    let landing = play
        .take_landings()
        .into_iter()
        .find(|l| l.kind == LandingKind::Strike)
        .unwrap();
    let time = landing.at_ms;
    let mut tip = landing.point;
    tip[0] -= 0.2;
    let mut other = tip;
    other[1] += 0.17;
    play.place_melee_contact(4, time - 1., other, Some(landing.point));
    play.place_melee_contact(4, time, tip, Some(landing.point));
    play.place_melee_contact(4, time, [20., 0., 1.], Some(landing.point));
    let frame = play.build(time, time - FRAME_MS);
    let anchored = |frame: &VfxFrame| {
        frame
            .quads
            .iter()
            .any(|v| mask_of(v) == Mask::Disc as u32 as f32 && v[..3] == tip && v[15] > 0.85)
    };
    assert!(anchored(&frame));
    let contact = |v: &VfxVertex| mask_of(v) == Mask::Contact as u32 as f32;
    assert_eq!(
        frame
            .quads
            .iter()
            .filter(|v| contact(v) && v[..3] == tip)
            .count(),
        6
    );
    let sparks: Vec<_> = frame
        .quads
        .iter()
        .filter(|v| mask_of(v) == Mask::Spark as u32 as f32)
        .collect();
    assert_eq!(sparks.len(), 5 * 6);
    assert!(sparks.iter().all(|v| v[0] <= tip[0] + 1e-5));
    assert!(sparks.iter().any(|v| v[0] < tip[0] - 0.002));
    play.place_melee_contact(4, time + 10., other, Some(landing.point));
    assert!(anchored(&play.build(time + 10., time)));
    assert!(
        !play
            .build(time + 170., time + 10.)
            .quads
            .iter()
            .any(contact)
    );
    assert_eq!(
        first(&play.take_log(), "impact", VfxPhase::Start).at_ms,
        time
    );
}

#[test]
fn a_fitted_parry_replaces_the_sprite_arc_with_one_stationary_clash() {
    use crate::animator::Crossing;
    use crate::weapons::WeaponAnchors;
    use df_rig::Vec3;
    let bind = Crossing {
        point: Vec3::new(0., 1.4, 0.7),
        share: 1.,
    };
    let edge = |x: f32| WeaponAnchors {
        grip_world_pos: [x, 1.4, 0.7],
        blade_base_world_pos: [x * 0.35, 1.4, 0.7],
        tip_world_pos: [x * (1. - 1. / Crossing::EDGE_SHARE), 1.4, 0.7],
    };
    let meet = bind.contact(edge(-1.), edge(1.)).unwrap();
    let mut far = edge(1.);
    far.tip_world_pos[2] += 1.;
    assert!(bind.contact(edge(-1.), far).is_none());
    let look = weapon(
        Form::Slash,
        Timing {
            windup_ms: 150.,
            hold_ms: 300.,
            fade_ms: 200.,
            impact_ms: 450.,
            ..Timing::default()
        },
        None,
        Impact::Cut,
    );
    for deflected in [false, true] {
        let mut play = VfxPlay::default();
        let mut attack = shot(4, look.clone(), Some(false));
        attack.aims[0].place = place(1.5, 0.);
        play.add(&attack);
        let at = play
            .take_landings()
            .into_iter()
            .find(|l| l.kind == crate::vfx_play::LandingKind::Strike)
            .unwrap()
            .at_ms;
        play.pose_blow(4, at - 30., Some(meet));
        assert!(play.build(at - 30., at - 60.).quads.is_empty());
        play.pose_blow(4, at, deflected.then_some(meet));
        play.pose_blow(4, at + 27., deflected.then_some([5.; 3]));
        let frame = play.build(at + 30., at);
        let has = |mask: Mask| frame.quads.iter().any(|v| mask_of(v) == mask as u32 as f32);
        assert!(!has(Mask::Swing));
        assert_eq!(has(Mask::Spark), deflected);
        assert_eq!(
            frame
                .quads
                .iter()
                .any(|v| mask_of(v) == Mask::Star as u32 as f32 && v[..3] == meet),
            deflected
        );
        assert!(play.build(at + 255., at + 225.).quads.is_empty());
    }
}

#[test]
fn a_miss_strikes_no_sparks_and_a_hit_does() {
    let spark = Mask::Spark as u32 as f32;
    let blow = Timing {
        windup_ms: 150.0,
        hold_ms: 300.0,
        fade_ms: 200.0,
        impact_ms: 450.0,
        ..Timing::default()
    };
    for (look, gap) in [
        (
            weapon(
                Form::Missile,
                missile(),
                Some(Model::Arrow),
                Impact::Puncture,
            ),
            6.0,
        ),
        (weapon(Form::Slash, blow, None, Impact::Cut), 1.5),
        (weapon(Form::Thrust, thrust(), None, Impact::Puncture), 1.5),
    ] {
        for hit in [false, true] {
            let mut play = VfxPlay::default();
            let mut attack = shot(4, look.clone(), Some(hit));
            attack.aims[0].place = place(gap, 0.0);
            play.add(&attack);
            let sparks = every_vertex(&mut play, 1000.0)
                .iter()
                .filter(|vertex| mask_of(vertex) == spark)
                .count();
            assert_eq!(
                sparks > 0,
                hit,
                "{} (hit {hit}) strikes {sparks} spark vertices",
                look.recipe
            );
        }
    }
}

#[test]
fn steel_reads_a_cold_silver_white_never_green() {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/battle/vfx/manifest.json");
    let text = std::fs::read_to_string(path).expect("the effect manifest");
    let manifest: VfxManifest = serde_json::from_str(&text).expect("the effect manifest reads");
    let steel = &manifest.families["steel"];
    for [red, green, blue] in [steel.core, steel.edge] {
        // Green never leads (a cool light over the grass reads mint), blue a touch over the rest
        // (cold), and nearly grey (silver, not a blue laser).
        assert!(green <= red && green <= blue, "{steel:?}");
        assert!(blue >= red && blue <= red * 1.2, "{steel:?}");
    }
    assert!(
        steel.core.iter().all(|channel| *channel > 1.5),
        "its glint is over white, so the tone map keeps it"
    );
}

#[test]
fn travelling_magic_uses_only_the_open_shutter_path() {
    use crate::vfx_shapes::Expand;
    let render = |before, exposure| {
        let mut play = VfxPlay::default();
        play.add(&shot(1, look(Form::Bolt, bolt(), None), Some(true)));
        play.build_exposed(1400.0, before, exposure)
    };
    let still = render(1380.0, 0.0);
    let exposed = render(1380.0, 0.5);
    let shorter = render(1390.0, 1.0);
    assert_eq!(exposed, shorter);
    assert_eq!(still, render(1400.0, 1.0));
    assert_eq!(still, render(1100.0, 1.0));
    assert!(exposed.missiles.is_empty());
    assert_eq!(exposed.quads.len(), still.quads.len());
    let mut count = 0;
    for (a, b) in exposed.quads.iter().zip(&still.quads) {
        if a[8] == Expand::Exposed as u32 as f32 {
            count += 1;
            assert_eq!(&a[0..5], &b[0..5]);
            assert_eq!(&a[9..], &b[9..]);
            assert!(a[5] < 0.0);
        } else {
            assert_eq!(a, b);
        }
    }
    assert_eq!(count, 12, "only the moving head and its inscription");
}

#[test]
fn slower_preview_scales_magic_blur_while_physical_history_is_unchanged() {
    use crate::projectiles::Flight;
    use crate::vfx_play::{ShotPreview, VfxFrame};
    let sample = |previous, model, exposure| {
        let mut frame = VfxFrame::default();
        ShotPreview {
            flight: Flight {
                from: [0.0; 3],
                to: [3.0, 0.0, 0.0],
                arc_m: 0.15,
            },
            model,
            previous,
            seconds: 0.25,
        }
        .emit_exposed(&mut frame, 2, exposure);
        frame
    };
    let long = sample(0.23, None, 1.0);
    let short = sample(0.245, None, 1.0);
    let dx = |frame: &VfxFrame| frame.quads.last().unwrap()[5];
    assert!(dx(&long) < 0.0 && (dx(&short) * 4.0 - dx(&long)).abs() < 1e-5);
    for model in [Model::Arrow, Model::Quarrel] {
        assert_eq!(
            sample(0.23, Some(model), 0.0),
            sample(0.23, Some(model), 1.0)
        );
    }
}

#[test]
fn lightning_stays_on_the_moving_casting_hand_through_its_return_strokes() {
    let mut cast = shot(23, look(Form::Line, bolt(), None), Some(true));
    cast.look.recipe = "spell:lightning_bolt/line/lightning".into();
    cast.look.family = "lightning".into();
    cast.actor.as_mut().unwrap().1.hand = Some([0., 1., 0.]);
    cast.area = Some(StagedArea {
        view: AreaView {
            shape: "line".into(),
            origin: [0, 0],
            origin_h_m: 0.,
            size_ft: 30,
            squares: vec![[0, 0], [4, 0]],
            damage_type: Some("lightning".into()),
        },
        origin: [0.; 3],
        squares: vec![[0.; 3], [6., 0., 0.]],
        square_m: 1.524,
    });
    let mut play = VfxPlay::default();
    play.add(&cast);
    for (ms, hand) in [
        (1000., [0., 1., 0.]),
        (1120., [0.4, 1.21, 0.]),
        (1340., [0.62, 1.15, 0.]),
    ] {
        play.pose_casts(ms, |_| Some([hand, [0.; 3]]));
        let frame = play.build(ms, ms - 33.);
        if ms > 1000. {
            assert!(
                frame
                    .quads
                    .iter()
                    .any(|v| mask_of(v) == Mask::Radiance as u32 as f32 && v[..3] == hand)
            );
        }
    }
}

#[test]
fn spell_gathers_at_live_focus_detaches_once_and_hits_without_stagger() {
    let mut play = VfxPlay::default();
    let mut cast = shot(21, look(Form::Glow, bolt(), None), Some(true));
    cast.actor.as_mut().unwrap().1.hand = Some([0.1, 1.2, 0.]);
    cast.look.recipe = "spell:test/glow/fire".into();
    play.add(&cast);
    cast.seq = 22;
    cast.look.form = Form::Bolt;
    cast.look.recipe = "spell:test/bolt/fire".into();
    play.add(&cast);
    assert_eq!(play.launch_ms(22), Some(1000.));
    let tip = [0.6, 1.8, 0.];
    assert_eq!(play.charge_release("archer", 800.), Some(1000.));
    assert_eq!(play.charge_release("goblin", 800.), None);
    assert_eq!(play.charge_release("archer", 1550.), None);
    play.pose_casts(800., |_| Some([tip, [0., 1., 0.]]));
    let frame = play.build(800., 770.);
    assert_eq!(
        frame
            .quads
            .iter()
            .filter(|v| mask_of(v) == Mask::Mandala as u32 as f32)
            .count(),
        6
    );
    assert!(
        frame
            .quads
            .iter()
            .any(|v| mask_of(v) == Mask::Combustion as u32 as f32
                && v[0] > tip[0]
                && v[0] < tip[0] + 0.35)
    );
    play.pose_casts(1000., |_| Some([tip, [0., 1., 0.]]));
    let launch = play.build(1000., 970.);
    assert!(launch.quads.iter().all(|v| v.iter().all(|f| f.is_finite())));
    play.pose_casts(1060., |_| Some([[9., 9., 9.]; 2]));
    let shot = play.build_exposed(1060., 1030., 0.5);
    assert!(shot.quads.iter().all(|v| v[0] < 5.));
    assert!(
        shot.quads
            .iter()
            .any(|v| mask_of(v) == Mask::FireCore as u32 as f32
                && v[8] == crate::vfx_shapes::Expand::Exposed as u32 as f32)
    );
    let arrival = play.take_landings()[0].at_ms;
    let hit = play.build(arrival + 80., arrival + 50.);
    assert!(
        hit.quads
            .iter()
            .any(|v| mask_of(v) == Mask::Combustion as u32 as f32)
    );
    play.clear();
    assert!(!play.any());
    assert!(play.build(arrival + 120., arrival + 80.).quads.is_empty());
}

#[test]
fn sustained_frost_ray_follows_the_hand_even_after_the_initial_flash() {
    let mut play = VfxPlay::default();
    let mut timing = bolt();
    timing.hold_ms = 1100.;
    let mut cast = shot(70, look(Form::Beam, timing, None), Some(true));
    cast.look.recipe = "spell:ray_of_frost/beam/frost".into();
    cast.actor.as_mut().unwrap().1.hand = Some([0., 1., 0.]);
    play.add(&cast);
    for ms in [1000., 1280., 1610., 1880., 2100.] {
        let hand = [0.1, 1. + (ms - 1000.) as f32 * 0.0003, 0.2];
        play.pose_casts(ms, |_| Some([hand, [0.; 3]]));
        let frame = play.build(ms, ms - 32.);
        if ms > 1000. {
            assert!(
                frame
                    .quads
                    .iter()
                    .any(|v| mask_of(v) == Mask::Torrent as u32 as f32 && v[..3] == hand)
            );
        }
    }
    let _ = run(&mut play, 2110.);
}

#[test]
fn live_blade_swings_emit_swing_mask_for_all_blade_sizes_and_dissolve() {
    use crate::vfx_shapes::Expand;
    use crate::weapons::{BladeSwingSample, WeaponSlotKind, is_blade_class};
    use df_rig::WeaponClass;

    // Closed blade class check covers one-handed blades, two-handed blades, and daggers.
    assert!(is_blade_class(WeaponClass::OneHandedBlade));
    assert!(is_blade_class(WeaponClass::TwoHandedBlade));
    assert!(is_blade_class(WeaponClass::Dagger));
    assert!(!is_blade_class(WeaponClass::Bow));
    assert!(!is_blade_class(WeaponClass::Shield));
    assert!(!is_blade_class(WeaponClass::Staff));
    assert!(!is_blade_class(WeaponClass::OneHandedHafted));

    // Test dagger (0.28m), one-handed sword (0.85m), and two-handed greatsword (1.25m).
    for (actor, blade_len_m) in [
        ("dagger-wielder", 0.28_f32),
        ("sword-wielder", 0.85),
        ("greatsword-wielder", 1.25),
    ] {
        let mut play = VfxPlay::default();
        // Slow wind-up drift should not ignite a smear.
        for step in 0..3 {
            let t = step as f64 * 16.0;
            let angle = (step as f32) * 0.01;
            let (s, c) = angle.sin_cos();
            play.record_blade_swing(
                actor,
                BladeSwingSample {
                    slot: WeaponSlotKind::MainHand,
                    blade_base_world_pos: [0.0, 1.2, 0.0],
                    tip_world_pos: [s * blade_len_m, 1.2, c * blade_len_m],
                    at_ms: t,
                },
                3,
            );
        }
        assert!(
            play.build(32.0, 16.0).quads.is_empty(),
            "{actor} slow drift must not emit a swing smear"
        );

        // Fast slash arc ignites `Mask::Swing` (`swing_mask`) ribbon quads in `Expand::Fixed`.
        for step in 0..5 {
            let t = 100.0 + step as f64 * 16.0;
            let angle = -0.8 + (step as f32) * 0.4;
            let (s, c) = angle.sin_cos();
            play.record_blade_swing(
                actor,
                BladeSwingSample {
                    slot: WeaponSlotKind::MainHand,
                    blade_base_world_pos: [0.0, 1.2, 0.0],
                    tip_world_pos: [s * blade_len_m, 1.2, c * blade_len_m],
                    at_ms: t,
                },
                3,
            );
        }
        let active = play.build(164.0, 148.0);
        let swings: Vec<&VfxVertex> = active
            .quads
            .iter()
            .filter(|v| mask_of(v) == Mask::Swing as u32 as f32)
            .collect();
        assert!(
            swings.len() >= 18,
            "{actor} fast swing emits smooth Mask::Swing ribbon quads (got {})",
            swings.len()
        );
        assert!(
            swings
                .iter()
                .all(|v| v[8] == Expand::Fixed as u32 as f32 && v[11] == 3.0 && v[15] > 0.0),
            "{actor} ribbon uses world-space Expand::Fixed vertices with steel family"
        );
        // Dissolves smoothly after swing stops and cleans up completely.
        let dissolving = play.build(234.0, 218.0);
        assert!(
            dissolving
                .quads
                .iter()
                .any(|v| mask_of(v) == Mask::Swing as u32 as f32 && v[13] > 0.4),
            "{actor} ribbon dissolves with rising life"
        );
        let expired = play.build(320.0, 304.0);
        assert!(
            expired.quads.is_empty(),
            "{actor} ribbon clears after dissolve"
        );
        assert!(!play.any());
    }
}

#[test]
fn dual_wielding_blades_emit_independent_trails() {
    use crate::weapons::{BladeSwingSample, WeaponSlotKind};

    let mut play = VfxPlay::default();
    for step in 0..4 {
        let t = 50.0 + step as f64 * 16.0;
        let x = -0.4 + step as f32 * 0.25;
        play.record_blade_swing(
            "rogue",
            BladeSwingSample {
                slot: WeaponSlotKind::MainHand,
                blade_base_world_pos: [x, 1.1, 0.2],
                tip_world_pos: [x, 1.1, 0.55],
                at_ms: t,
            },
            3,
        );
        play.record_blade_swing(
            "rogue",
            BladeSwingSample {
                slot: WeaponSlotKind::OffHand,
                blade_base_world_pos: [-x, 1.1, -0.2],
                tip_world_pos: [-x, 1.1, -0.55],
                at_ms: t,
            },
            3,
        );
    }
    let frame = play.build(98.0, 82.0);
    let swing_quads = frame
        .quads
        .iter()
        .filter(|v| mask_of(v) == Mask::Swing as u32 as f32)
        .count();
    // 4 samples -> 3 segments * 3 substeps = 9 quads * 6 verts = 54 verts per blade -> 108 total.
    assert_eq!(swing_quads, 108);
}
