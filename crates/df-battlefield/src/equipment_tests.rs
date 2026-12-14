use super::*;
use crate::weapons::{SRD_WEAPON_SPECS, WeaponSlotKind, at_rest};
use df_rig::Vec3;

fn ready(id: &str, slot: WeaponSlotKind) -> WeaponPlacement {
    let spec = srd_weapon_spec(id).unwrap();
    WeaponPlacement {
        slot,
        weapon_id: id.into(),
        socket: spec.class.default_active_socket(),
        mode: match spec.class {
            WeaponClass::Shield => WeaponUseMode::Shield,
            WeaponClass::Bow => WeaponUseMode::Bow,
            _ if spec.is_two_handed => WeaponUseMode::TwoHanded,
            _ => WeaponUseMode::OneHanded,
        },
        is_primary_active: true,
    }
}

#[test]
fn every_item_moves_in_both_directions_at_the_recorded_contact() {
    let Some(db) = crate::performance::library().unwrap() else {
        return;
    };
    for class in WeaponClass::ALL {
        for m in [WeaponMove::Equip, WeaponMove::Stow] {
            let take = db
                .answer(Some(class), MotionMove::Weapon(m), MotionFit::WholeBody, 0)
                .unwrap();
            assert_eq!(take.record.weapon_class, Some(class));
            assert_eq!(take.record.kind(), df_anim::MotionKind::Utility);
            assert!(
                take.clip
                    .poses()
                    .windows(2)
                    .all(|pair| StandardBone::ALL.into_iter().all(|b| pair[0]
                        .rotation(b)
                        .angle_to(pair[1].rotation(b))
                        .to_degrees()
                        < 40.0)),
                "{}",
                take.record.id
            );
        }
    }
    for spec in SRD_WEAPON_SPECS {
        let drawn = ready(spec.id, WeaponSlotKind::MainHand);
        let mut stored = drawn.clone();
        at_rest(std::slice::from_mut(&mut stored));
        for (from, to) in [(&stored, &drawn), (&drawn, &stored)] {
            let mut state = Changes::default();
            let mut p = StandardPose::REST;
            p.set_hips_travel(Vec3::UP);
            state.update(&mut [from.clone()], 0., true, &mut p);
            let mut item = [to.clone()];
            state.update(&mut item, 50., true, &mut p);
            assert_eq!(&item[0], from, "{}", spec.id);
            let track = &state.tracks[0];
            let at = track.start + f64::from(track.contact) * track.duration;
            assert_eq!(
                track.clip.id().contains("-v1"),
                spec.class == WeaponClass::Thrown && stored.socket == WeaponSocket::BackDiagonal
            );
            let mut transferred = false;
            for frame in 0..=30 {
                let now = 50. + frame as f64 * 1000. / 30.;
                let mut item = [to.clone()];
                let mut pose = p.clone();
                let transfers = state.update(&mut item, now, true, &mut pose);
                assert_eq!(
                    carried(&item[0]),
                    carried(if now < at { from } else { to }),
                    "{} at {now}",
                    spec.id
                );
                assert_eq!(pose.hips_travel(), Vec3::UP);
                assert_eq!(pose.rotation(StandardBone::LeftFoot), Quat::IDENTITY);
                if let Some(x) = transfer_for(&transfers, &item[0]) {
                    assert_eq!(x.socket, stored.socket);
                    assert_eq!(x.mode, stored.mode);
                    let origin = SocketFrame {
                        origin: Vec3::ZERO,
                        rotation: Quat::IDENTITY,
                    };
                    let end = SocketFrame {
                        origin: Vec3::UP,
                        ..origin
                    };
                    assert!((0.0..=1.0).contains(&x.frame(origin, end).origin.y));
                    transferred = true;
                }
            }
            assert!(transferred && state.tracks.is_empty(), "{}", spec.id);
        }
    }
}

#[test]
fn unarmed_cues_put_gear_away_without_erasing_the_inventory() {
    use crate::{
        models::{AnimProfile, AnimState},
        weapons::{LoadoutContext, LoadoutStance, resolve_loadout_placements},
        wire::WeaponLoadout,
    };
    let items = resolve_loadout_placements(
        &WeaponLoadout {
            main_hand: Some("longsword".into()),
            off_hand: Some("shield".into()),
            ..Default::default()
        },
        &LoadoutContext {
            stance: LoadoutStance::Melee,
            anim_state: AnimState::Idle,
            active_attack_id: Some("unarmed_strike"),
            thrown_released: false,
            profile: &AnimProfile::default(),
        },
    );
    assert_eq!(items.len(), 2);
    assert!(items.iter().all(carried));
}

#[test]
fn swap_releases_before_equip_and_cancels_on_fall_or_rewind() {
    let Some(_) = crate::performance::library().unwrap() else {
        return;
    };
    let mut old = [
        ready("longsword", WeaponSlotKind::MainHand),
        ready("longbow", WeaponSlotKind::Ranged),
    ];
    let mut new = old.clone();
    at_rest(&mut old[1..]);
    at_rest(&mut new[..1]);
    let mut state = Changes::default();
    for i in 0..60 {
        let mut items = if i == 0 { old.clone() } else { new.clone() };
        state.update(
            &mut items,
            i as f64 * 1000. / 30.,
            true,
            &mut StandardPose::default(),
        );
        assert!(items.iter().filter(|p| !carried(p)).count() <= 1);
        if i == 59 {
            assert_eq!(items, new);
        }
    }
    state.update(&mut old.clone(), 2100., true, &mut StandardPose::default());
    assert_eq!(state.tracks.len(), 2);
    let mut reset = state.clone();
    state.update(&mut [], 2200., false, &mut StandardPose::default());
    assert!(state.tracks.is_empty());
    reset.update(&mut new.clone(), 0., true, &mut StandardPose::default());
    assert!(reset.tracks.is_empty());
}
