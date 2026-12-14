use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use df_rig::{ArmSide, Quat, StandardBone, StandardClip, StandardPose, Vec3, WeaponClass};
use serde_json::{Value, json};

use crate::body::BodyProportions;
use crate::combat::{BodyRest, CombatCatalog, CombatMove, HitDirection};
use crate::error::{AnimError, MotionDatabaseCause};
use crate::mask::BoneMask;
use crate::motion_database::{
    AttackLine, BlockLine, DanceMove, DefenceKind, GaitMove, MOTION_DATABASE_FORMAT, MotionArrival,
    MotionDatabase, MotionDirection, MotionEntry, MotionFamily, MotionFile, MotionFit,
    MotionImportFit, MotionIndex, MotionKind, MotionMove, MotionRecord, MotionSource,
    SpellDirection, SpellEffort, SpellHands, SpellMove, SpellQuery, SpellShape, StrikeDirection,
    TauntMove, WeaponMove, blocking_arm, loop_cut, spell_release_s, spell_shape,
};
use crate::retime::WeightClass;
use crate::state_machine::{
    ActOutcome, ActionBody, MotionAction, MotionMachine, MotionMachineConfig,
};
use crate::synth::{
    AnimKind, AttackStyle, ConditionStyle, DefenseStyle, Handedness, LocomotionStyle, PaceLevel,
    SynthRequest, mirror, synthesize,
};

/// A 1.75 m figure's hip height, and the frame rate the machine is stepped at.
const HIP_HEIGHT_M: f32 = 0.9275;
const FPS: f32 = 30.0;
/// The most a bone may turn in one frame at 30 frames a second (crates/df-anim/README.md,
/// "Smooth tweens").
const STEP_LIMIT_DEG: f32 = 40.0;
const SIDE: Vec3 = Vec3::new(1.0, 0.0, 0.0);
const BLADE: WeaponClass = WeaponClass::TwoHandedBlade;
const CUT: MotionMove = MotionMove::Weapon(WeaponMove::Strike(StrikeDirection::RightToLeft));
const RISING_CUT: MotionMove = MotionMove::Weapon(WeaponMove::Strike(StrikeDirection::Up));
const GUARD: MotionMove = MotionMove::Weapon(WeaponMove::Guard);

fn invalid(cause: MotionDatabaseCause) -> AnimError {
    AnimError::InvalidMotionDatabase {
        causes: vec![cause],
    }
}

/// The only cause `error` lists.
fn only_cause(error: &AnimError) -> Option<&MotionDatabaseCause> {
    match error {
        AnimError::InvalidMotionDatabase { causes } if causes.len() == 1 => causes.first(),
        _ => None,
    }
}

/// A machine for a 1.75 m figure holding `weapon`, built by `database`.
fn machine_of(database: &MotionDatabase, weapon: Option<WeaponClass>) -> MotionMachine {
    database
        .machine(
            &BodyProportions::standard(HIP_HEIGHT_M),
            weapon,
            Handedness::Right,
            MotionMachineConfig::default(),
        )
        .expect("the database's guard and gaits make a machine")
}

/// A slow synthesized clip of `kind` for a figure holding `weapon`, and when its blow lands.
fn synthesized(kind: AnimKind, weapon: WeaponClass) -> (StandardClip, Option<f32>) {
    let synth = synthesize(&SynthRequest {
        weapon,
        tempo: 0.6,
        ..SynthRequest::new(kind)
    })
    .expect("the motion synthesizes");
    (synth.clip, synth.impact_s)
}

/// `clip` as a motion model gives a heavy swing: the whole body spun `turn_deg` about the
/// vertical and carried off its place.
fn spun(clip: &StandardClip, turn_deg: f32) -> StandardClip {
    let last = (clip.poses().len() - 1) as f32;
    let poses = clip
        .poses()
        .iter()
        .enumerate()
        .map(|(frame, source)| {
            let share = (1.5 * frame as f32 / last).clamp(0.0, 1.0);
            let share = share * share * (3.0 - 2.0 * share);
            let mut pose = source.clone();
            pose.turn(
                StandardBone::Hips,
                Quat::from_axis_angle(Vec3::UP, (turn_deg * share).to_radians()),
            );
            pose.set_hips_travel(source.hips_travel() + Vec3::new(0.3 * share, 0.0, 0.2 * share));
            pose
        })
        .collect();
    StandardClip::from_poses(clip.id(), clip.frame_s(), poses, None).expect("the poses make a clip")
}

/// The way a pose's hips face about the vertical, in degrees from +Z, by their side axis.
fn heading_deg(pose: &StandardPose) -> f32 {
    let side = pose.rotation(StandardBone::Hips).rotate(SIDE);
    (-side.z).atan2(side.x).to_degrees()
}

/// An index and its clip files, held in memory.
#[derive(Default)]
struct Files {
    records: Vec<MotionRecord>,
    clips: BTreeMap<String, Vec<u8>>,
}

impl Files {
    fn add(
        &mut self,
        id: &str,
        weapon_class: Option<WeaponClass>,
        motion: MotionMove,
        clip: &StandardClip,
        release_s: Option<f32>,
    ) {
        let file = format!("motions/{id}.clip.json");
        self.clips.insert(file.clone(), clip.to_json().into_bytes());
        // A take is filed after the takes of its move already held.
        let variant = self
            .records
            .iter()
            .filter(|held| held.weapon_class == weapon_class && held.motion == motion)
            .count();
        self.records.push(MotionRecord {
            id: id.to_owned(),
            file,
            weapon_class,
            motion,
            variant,
            release_s,
            fit: MotionImportFit {
                trunk_pitch_deg: 0.0,
                cycle: None,
                loop_cut: (motion.kind() == MotionKind::Dance)
                    .then(|| loop_cut(clip))
                    .flatten(),
            },
            spell: (motion.kind() == MotionKind::Spell).then(|| spell_shape(clip, release_s)),
            source: MotionSource {
                model: "a test".to_owned(),
                prompt: "none".to_owned(),
                seed: 7,
                licence: "test only".to_owned(),
            },
        });
    }

    fn index(&self) -> String {
        MotionIndex {
            clips: self.records.clone(),
        }
        .to_json()
    }

    fn load(&self) -> Result<MotionDatabase, AnimError> {
        MotionDatabase::load(self.index().as_bytes(), |file| {
            self.clips.get(file).cloned()
        })
    }
}

/// A small database: guards for any weapon and for the two-handed blade, a walk and a
/// sprint, a spun slash and a parry for any weapon, the blade's own cuts, a kick, a state
/// and a fall, a lying hold and a get-up.
fn files() -> Files {
    let any = WeaponClass::OneHandedBlade;
    let attack = |style| AnimKind::Attack(style);
    let defense = |style| AnimKind::DefenseAndReaction(style);
    let state = |style| AnimKind::Condition(style);
    let gait = |style| AnimKind::Locomotion(style);
    let mut files = Files::default();
    let mut add = |id: &str, weapon: Option<WeaponClass>, motion: MotionMove, kind: AnimKind| {
        let (clip, impact_s) = synthesized(kind, weapon.unwrap_or(any));
        let clip = if motion == MotionMove::Combat(CombatMove::Slash) {
            spun(&clip, 150.0)
        } else {
            clip
        };
        files.add(id, weapon, motion, &clip, impact_s);
    };
    let combat = MotionMove::Combat;
    add("idle_guard", None, GUARD, AnimKind::IdleGuard);
    add("blade__guard", Some(BLADE), GUARD, AnimKind::IdleGuard);
    add(
        "walk",
        None,
        MotionMove::Gait(GaitMove::Walk),
        gait(LocomotionStyle::Walk),
    );
    add(
        "sprint",
        None,
        MotionMove::Gait(GaitMove::Sprint),
        gait(LocomotionStyle::Sprint),
    );
    add(
        "slash",
        None,
        combat(CombatMove::Slash),
        attack(AttackStyle::HorizontalSlash),
    );
    add(
        "parry",
        None,
        combat(CombatMove::Parry),
        defense(DefenseStyle::Parry),
    );
    add(
        "blade__cut",
        Some(BLADE),
        CUT,
        attack(AttackStyle::TwoHandedSwing),
    );
    add(
        "blade__rising_cut",
        Some(BLADE),
        RISING_CUT,
        attack(AttackStyle::OverheadCleave),
    );
    add(
        "kick",
        None,
        combat(CombatMove::Kick),
        attack(AttackStyle::Kick),
    );
    add(
        "stunned",
        None,
        combat(CombatMove::Stunned),
        state(ConditionStyle::StunnedSway),
    );
    add(
        "knockdown",
        None,
        combat(CombatMove::Knockdown),
        defense(DefenseStyle::Knockdown),
    );
    add(
        "supine_hold",
        None,
        combat(CombatMove::SupineHold),
        state(ConditionStyle::SupineHold),
    );
    add(
        "get_up_from_back",
        None,
        combat(CombatMove::GetUpFromBack),
        defense(DefenseStyle::GetUpFromBack),
    );
    files
}

/// The index of `files` with `change` made to its JSON.
fn changed_index(files: &Files, change: impl FnOnce(&mut Value)) -> Vec<u8> {
    let mut index: Value = serde_json::from_str(&files.index()).expect("the index is JSON");
    change(&mut index);
    index.to_string().into_bytes()
}

#[test]
fn every_key_names_one_move_and_reads_back() {
    let combat = CombatMove::ALL.into_iter().map(MotionMove::Combat);
    let weapon = WeaponMove::ALL.into_iter().map(MotionMove::Weapon);
    let gaits = GaitMove::ALL.into_iter().map(MotionMove::Gait);
    let dances = DanceMove::ALL.into_iter().map(MotionMove::Dance);
    let taunts = TauntMove::ALL.into_iter().map(MotionMove::Taunt);
    let spells = SpellMove::ALL.into_iter().map(MotionMove::Spell);
    let moves: Vec<MotionMove> = combat
        .chain(weapon)
        .chain(gaits)
        .chain(dances)
        .chain(taunts)
        .chain(spells)
        .chain([MotionMove::Idle, MotionMove::PainedIdle])
        .collect();
    // Every dance, taunt and spell is an action with a kind of its own.
    assert_eq!(
        (
            DanceMove::ALL.len(),
            TauntMove::ALL.len(),
            SpellMove::ALL.len()
        ),
        (16, 15, 22)
    );
    for motion in &moves {
        let emote = matches!(motion, MotionMove::Dance(_) | MotionMove::Taunt(_));
        if emote || matches!(motion, MotionMove::Spell(_)) {
            assert!(motion.plays_as().is_some(), "{motion:?}");
            assert_eq!(motion.attack_line(), None, "{motion:?}");
        }
    }
    let mut keys = std::collections::BTreeSet::new();
    for motion in &moves {
        assert_eq!(MotionMove::from_key(&motion.key()), Some(*motion));
        assert!(keys.insert(motion.key()), "{} is two moves", motion.key());
    }
    assert_eq!(MotionMove::from_key("not_a_move"), None);
    for kind in MotionKind::ALL {
        assert_eq!(MotionKind::from_key(kind.key()), Some(kind));
    }
    for direction in MotionDirection::ALL {
        assert_eq!(MotionDirection::from_key(direction.key()), Some(direction));
    }

    // A weapon class's thrust and parry are the catalog's moves.
    assert_eq!(
        MotionMove::from_key("thrust"),
        Some(MotionMove::Combat(CombatMove::Thrust))
    );
    // A directed move is named by its family and direction.
    let directed = MotionMove::directed;
    assert_eq!(
        directed(MotionFamily::Strike, MotionDirection::RightToLeft),
        Some(CUT)
    );
    assert_eq!(
        directed(MotionFamily::Block, MotionDirection::High),
        Some(MotionMove::Weapon(WeaponMove::Block(BlockLine::High)))
    );
    assert_eq!(
        directed(MotionFamily::Flinch, MotionDirection::Back),
        Some(MotionMove::Combat(CombatMove::Flinch(HitDirection::Back)))
    );
    assert_eq!(
        directed(MotionFamily::Kick, MotionDirection::Round),
        Some(MotionMove::Weapon(WeaponMove::KickRound))
    );
    assert_eq!(directed(MotionFamily::Strike, MotionDirection::High), None);
    // A directed move's key is its family's and its direction's, for every family.
    for family in MotionFamily::ALL {
        assert_eq!(MotionFamily::from_key(family.key()), Some(family));
        let named: Vec<MotionMove> = MotionDirection::ALL
            .into_iter()
            .filter_map(|direction| {
                let motion = directed(family, direction)?;
                assert_eq!(
                    motion.key(),
                    format!("{}_{}", family.key(), direction.key())
                );
                Some(motion)
            })
            .collect();
        assert!(named.len() >= 2, "{family:?} names {named:?}");
    }
    for kind in DefenceKind::ALL {
        assert_eq!(DefenceKind::from_key(kind.key()), Some(kind));
    }

    // Every weapon move that is an action plays by a catalog move of its own kind of body
    // use; a guard is a stance.
    for weapon_move in WeaponMove::ALL {
        let stance = weapon_move.kind() == MotionKind::Stance;
        assert_eq!(weapon_move.plays_as().is_none(), stance, "{weapon_move:?}");
    }
}

#[test]
fn the_index_reads_back_and_names_each_way_it_is_wrong() {
    let files = files();
    let index = MotionIndex::from_json(files.index().as_bytes()).expect("the index reads");
    assert_eq!(index.clips, files.records);
    assert!(files.index().ends_with("}\n"));
    assert!(!files.index().contains('\r'));

    let refused = |change: &dyn Fn(&mut Value)| {
        let mut index: Value = serde_json::from_str(&files.index()).expect("the index is JSON");
        change(&mut index);
        MotionIndex::from_json(index.to_string().as_bytes()).expect_err("the index is refused")
    };
    let id = |id: &str| id.to_owned();
    let unreadable = MotionIndex::from_json(b"{ not json").expect_err("not JSON");
    assert!(matches!(
        only_cause(&unreadable),
        Some(MotionDatabaseCause::UnreadableJson { line: 1, .. })
    ));
    assert!(matches!(
        only_cause(&refused(
            &|index| index["clips"][0]["weight"] = json!("heavy")
        )),
        Some(MotionDatabaseCause::UnreadableJson { .. })
    ));
    assert_eq!(
        refused(&|index| index["format"] = json!("df-anim motion database 0")),
        invalid(MotionDatabaseCause::UnknownFormat)
    );
    assert_eq!(
        refused(&|index| index["clips"][4]["kind"] = json!("ballet")),
        invalid(MotionDatabaseCause::UnknownKind {
            id: id("slash"),
            key: id("ballet"),
        })
    );
    assert_eq!(
        refused(&|index| index["clips"][4]["weapon_class"] = json!("unarmed")),
        invalid(MotionDatabaseCause::UnknownWeaponClass {
            id: id("slash"),
            key: id("unarmed"),
        })
    );
    assert_eq!(
        refused(&|index| index["clips"][4]["move"] = json!("pirouette")),
        invalid(MotionDatabaseCause::UnknownMove {
            id: id("slash"),
            key: id("pirouette"),
        })
    );
    assert_eq!(
        refused(&|index| index["clips"][4]["kind"] = json!("defense")),
        invalid(MotionDatabaseCause::KindMismatch { id: id("slash") })
    );
    assert_eq!(
        refused(&|index| index["clips"][5]["id"] = json!("slash")),
        invalid(MotionDatabaseCause::DuplicateId { id: id("slash") })
    );
    assert_eq!(
        refused(&|index| {
            index["clips"][5]["move"] = json!("slash");
            index["clips"][5]["kind"] = json!("attack");
        }),
        invalid(MotionDatabaseCause::DuplicateMotion {
            id: id("parry"),
            other: id("slash"),
        })
    );
    // An index of the format before takes is refused, not read as best takes.
    assert_eq!(MOTION_DATABASE_FORMAT, "df-anim motion database 2");
    assert_eq!(
        refused(&|index| index["format"] = json!("df-anim motion database 1")),
        invalid(MotionDatabaseCause::UnknownFormat)
    );

    // Every problem is reported at once, in the index's order.
    assert_eq!(
        refused(&|index| {
            index["clips"][1]["weapon_class"] = json!("unarmed");
            index["clips"][4]["kind"] = json!("ballet");
            index["clips"][4]["move"] = json!("pirouette");
            index["clips"][5]["id"] = json!("idle_guard");
        }),
        AnimError::InvalidMotionDatabase {
            causes: vec![
                MotionDatabaseCause::UnknownWeaponClass {
                    id: id("blade__guard"),
                    key: id("unarmed"),
                },
                MotionDatabaseCause::UnknownKind {
                    id: id("slash"),
                    key: id("ballet"),
                },
                MotionDatabaseCause::UnknownMove {
                    id: id("slash"),
                    key: id("pirouette"),
                },
                MotionDatabaseCause::DuplicateId {
                    id: id("idle_guard"),
                },
            ],
        }
    );
}

#[test]
fn a_database_refuses_missing_and_unusable_clip_files() {
    let files = files();
    let index = files.index();
    let load = |loader: &dyn Fn(&str) -> Option<Vec<u8>>| {
        MotionDatabase::load(index.as_bytes(), loader).expect_err("the database is refused")
    };
    let slash = "motions/slash.clip.json";
    assert_eq!(
        load(&|file| files.clips.get(file).filter(|_| file != slash).cloned()),
        invalid(MotionDatabaseCause::MissingFile {
            id: "slash".to_owned(),
            file: slash.to_owned(),
        })
    );
    let unusable = load(&|file| {
        if file == slash {
            Some(b"{}".to_vec())
        } else {
            files.clips.get(file).cloned()
        }
    });
    assert!(matches!(
        only_cause(&unusable),
        Some(MotionDatabaseCause::InvalidClip { id, .. }) if id == "slash"
    ));

    // A walk that was not cut to a cycle has no planted speed to travel by.
    let standing = files.clips.get("motions/idle_guard.clip.json").cloned();
    assert_eq!(
        load(&|file| if file == "motions/walk.clip.json" {
            standing.clone()
        } else {
            files.clips.get(file).cloned()
        }),
        invalid(MotionDatabaseCause::NoPlantedSpeed {
            id: "walk".to_owned()
        })
    );
    // A release time outside its clip is refused, and every clip's problem is reported at
    // once, in the index's order.
    let late = changed_index(&files, |index| index["clips"][6]["release_s"] = json!(90.0));
    let every = MotionDatabase::load(&late, |file| {
        if file == "motions/walk.clip.json" {
            standing.clone()
        } else {
            files.clips.get(file).filter(|_| file != slash).cloned()
        }
    });
    assert_eq!(
        every,
        Err(AnimError::InvalidMotionDatabase {
            causes: vec![
                MotionDatabaseCause::NoPlantedSpeed {
                    id: "walk".to_owned()
                },
                MotionDatabaseCause::MissingFile {
                    id: "slash".to_owned(),
                    file: slash.to_owned(),
                },
                MotionDatabaseCause::InvalidRelease {
                    id: "blade__cut".to_owned()
                },
            ],
        })
    );
    // An unknown key in the index is refused before any clip is asked for.
    let index = changed_index(&files, |index| {
        index["clips"][0]["move"] = json!("pirouette")
    });
    let refused = MotionDatabase::load(&index, |_| panic!("no clip is read"));
    assert!(refused.is_err());
}

#[test]
fn an_answer_falls_back_from_the_weapon_class_to_any_weapon_to_a_typed_error() {
    let database = files().load().expect("the database loads");
    let id = |weapon, motion| {
        database
            .answer(weapon, motion, MotionFit::WholeBody, 0)
            .map(|answer| answer.record.id.as_str())
    };
    let none = |weapon, motion| Err(AnimError::NoMotion { weapon, motion });
    // The class's own clip first.
    assert_eq!(id(Some(BLADE), GUARD), Ok("blade__guard"));
    assert_eq!(id(Some(BLADE), CUT), Ok("blade__cut"));
    // Then the clip for any weapon.
    let parry = MotionMove::Combat(CombatMove::Parry);
    assert_eq!(id(Some(BLADE), parry), Ok("parry"));
    assert_eq!(id(Some(WeaponClass::Bow), GUARD), Ok("idle_guard"));
    assert_eq!(id(None, GUARD), Ok("idle_guard"));
    // Then an error naming the class and the move: another class's clip is never borrowed.
    let bow = Some(WeaponClass::Bow);
    assert_eq!(id(bow, CUT), none(bow, CUT));
    assert_eq!(id(None, CUT), none(None, CUT));
    assert_eq!(
        id(Some(BLADE), MotionMove::Idle),
        none(Some(BLADE), MotionMove::Idle)
    );
    let named = database
        .answer(bow, CUT, MotionFit::WholeBody, 0)
        .expect_err("a bow has no cut")
        .to_string();
    assert!(
        named.contains("strike_right_to_left") && named.contains("bow"),
        "{named}"
    );

    // A catalog move takes the class's clip of the weapon move standing for it before the
    // clip for any weapon.
    let slash = MotionMove::Combat(CombatMove::Slash);
    assert_eq!(id(Some(BLADE), slash), Ok("blade__cut"));
    assert_eq!(id(bow, slash), Ok("slash"));
    let heal = MotionMove::Combat(CombatMove::Heal);
    assert_eq!(id(Some(BLADE), heal), none(Some(BLADE), heal));

    // What it holds: the classes with clips of their own, and each class's moves, its own
    // first and each once.
    assert_eq!(database.weapon_classes(), [BLADE]);
    let any: Vec<MotionMove> = database.moves(None);
    assert_eq!(any.len(), 10);
    assert!(any.contains(&GUARD) && !any.contains(&CUT));
    let blade = database.moves(Some(BLADE));
    assert_eq!(blade[..3], [GUARD, CUT, RISING_CUT]);
    assert_eq!(blade.len(), 12);
    assert_eq!(database.moves(bow), any);
    for motion in blade {
        assert!(
            database
                .answer(Some(BLADE), motion, MotionFit::WholeBody, 0)
                .is_ok()
        );
    }
}

#[test]
fn an_answer_says_everything_about_its_move() {
    let database = files().load().expect("the database loads");
    let guard = database
        .answer(Some(BLADE), GUARD, MotionFit::WholeBody, 0)
        .expect("the blade's guard");
    assert!(guard.loops && !guard.holds && guard.action().is_none());
    assert_eq!((guard.release_s, guard.evasion_peak_s), (None, None));

    let cut = database
        .answer(Some(BLADE), CUT, MotionFit::WholeBody, 0)
        .expect("the blade's cut");
    assert_eq!(cut.motion, CUT);
    assert_eq!(cut.record.id, "blade__cut");
    assert_eq!(cut.record.weapon_class, Some(BLADE));
    assert_eq!(cut.record.source.licence, "test only");
    assert_eq!(cut.fit, MotionFit::WholeBody);
    assert_eq!(cut.body, ActionBody::UpperBodyWhenMoving);
    assert_eq!(cut.mask, BoneMask::FULL_BODY);
    assert!(!cut.loops && !cut.holds);
    assert_eq!(cut.release_s, cut.record.release_s);
    assert!(
        cut.release_s
            .is_some_and(|release_s| release_s < cut.length_s)
    );
    assert_eq!(cut.evasion_peak_s, None);
    assert_eq!(cut.length_s, cut.clip.duration_s());
    assert_eq!((cut.starts, cut.ends), (BodyRest::Guard, BodyRest::Guard));
    // The guard it starts from and returns to is the class's, and the very clip the
    // database holds: nothing is copied.
    let its_guard = cut.guard.expect("a move on its feet has a guard");
    assert!(Arc::ptr_eq(its_guard, guard.clip));
    assert_eq!(cut.clip.poses().first(), its_guard.poses().first());

    // The overlay form plays through the upper body, in place.
    let overlay = database
        .answer(Some(BLADE), CUT, MotionFit::Overlay, 0)
        .expect("the blade's cut");
    assert_eq!(overlay.fit, MotionFit::Overlay);
    assert_eq!(overlay.mask, BoneMask::FEATHERED_UPPER);
    assert!(!Arc::ptr_eq(overlay.clip, cut.clip));
    // A move that always takes the whole body has no overlay form.
    let kick = MotionMove::Combat(CombatMove::Kick);
    let kick = database
        .answer(None, kick, MotionFit::Overlay, 0)
        .expect("a kick");
    assert_eq!(
        (kick.fit, kick.mask),
        (MotionFit::WholeBody, BoneMask::FULL_BODY)
    );

    // How far a move travels: the spun slash is carried a third of a hip height over the
    // ground before it is eased back; its overlay stays in place.
    let slash = MotionMove::Combat(CombatMove::Slash);
    let whole = database
        .answer(None, slash, MotionFit::WholeBody, 0)
        .expect("a slash");
    assert_eq!(whole.record.weapon_class, None);
    assert!(whole.travel.length() > 0.2, "{:?}", whole.travel);
    let in_place = database
        .answer(None, slash, MotionFit::Overlay, 0)
        .expect("a slash");
    assert!(in_place.travel.length() < 0.05, "{:?}", in_place.travel);

    // A fall starts on the guard and ends on the ground, and holds there.
    let fall = MotionMove::Combat(CombatMove::Knockdown);
    let fall = database
        .answer(None, fall, MotionFit::WholeBody, 0)
        .expect("a fall");
    assert_eq!(
        (fall.starts, fall.ends),
        (BodyRest::Guard, BodyRest::FaceUp)
    );
    assert!(fall.guard.is_some());
    let lying = MotionMove::Combat(CombatMove::SupineHold);
    let lying = database
        .answer(None, lying, MotionFit::WholeBody, 0)
        .expect("a hold");
    assert_eq!(lying.guard, None);

    // The action an answer gives shares the answer's clip.
    let action = cut.action().expect("a cut is an action");
    assert!(Arc::ptr_eq(&action.clip, cut.clip));
}

/// [`files`] with a duck, a sidestep and a backstep for any weapon.
fn files_with_dodges() -> Files {
    let mut files = files();
    for (id, combat_move, style) in [
        ("duck", CombatMove::Duck, DefenseStyle::Duck),
        (
            "sidestep",
            CombatMove::Sidestep,
            DefenseStyle::SidestepDodge,
        ),
        ("backstep", CombatMove::Backstep, DefenseStyle::Backstep),
    ] {
        let (clip, _) = synthesized(
            AnimKind::DefenseAndReaction(style),
            WeaponClass::OneHandedBlade,
        );
        files.add(id, None, MotionMove::Combat(combat_move), &clip, None);
    }
    files
}

#[test]
fn an_attack_is_paired_with_the_defences_that_answer_it_and_their_lead() {
    let database = files_with_dodges().load().expect("the database loads");
    let answer = |motion| {
        database
            .answer(Some(BLADE), motion, MotionFit::WholeBody, 0)
            .expect("the blade plays it")
    };
    // A cut across the body is ducked or stepped back from, or parried; a cut coming up is
    // sidestepped instead of ducked. Dodges come first.
    let across = answer(CUT);
    assert_eq!(CUT.attack_line(), Some(AttackLine::Across));
    assert_eq!(RISING_CUT.attack_line(), Some(AttackLine::Vertical));
    let ids = |attack| -> Vec<(DefenceKind, String)> {
        database
            .answers_to(attack, Some(BLADE), 0)
            .expect("an attack")
            .iter()
            .map(|defence| (defence.kind, defence.answer.record.id.clone()))
            .collect()
    };
    let (dodge, parry) = (DefenceKind::Dodge, DefenceKind::Parry);
    let named = |kind, id: &str| (kind, id.to_owned());
    assert_eq!(
        ids(&across),
        [
            named(dodge, "duck"),
            named(dodge, "backstep"),
            named(parry, "parry")
        ]
    );
    assert_eq!(
        ids(&answer(RISING_CUT)),
        [
            named(dodge, "sidestep"),
            named(dodge, "backstep"),
            named(parry, "parry")
        ]
    );

    // Each defence's lead puts its evasion peak on the attack's release.
    let release_s = across.release_s.expect("a cut releases");
    for defence in database
        .answers_to(&across, Some(BLADE), 0)
        .expect("an attack")
    {
        let peak_s = defence.answer.evasion_peak_s.expect("a defence peaks");
        assert!(peak_s > 0.0 && peak_s < defence.answer.length_s, "{peak_s}");
        assert!((defence.lead_s + peak_s - release_s).abs() < 1e-5);
        assert_eq!(defence.answer.release_s, None);
        assert_eq!(defence.answer.motion.defence_kind(), Some(defence.kind));

        // Played so through two machines, the defender is at its peak as the blow lands:
        // it has evaded nearly all it will, by the dodge's own measure, within a frame or two.
        if defence.kind != DefenceKind::Dodge {
            continue;
        }
        let mut attacker = machine_of(&database, Some(BLADE));
        let mut defender = machine_of(&database, Some(BLADE));
        let (attack_s, defence_s) = ((-defence.lead_s).max(0.0), defence.lead_s.max(0.0));
        let (mut struck, mut dodged, mut released_frame) = (false, false, None);
        let mut moved = Vec::new();
        let evasion = defence.answer.motion.evasion().expect("a dodge evades");
        let body = BodyProportions::standard(HIP_HEIGHT_M);
        let start = defender.advance(0.0).pose;
        for frame in 0..(4.0 * FPS) as usize {
            let time_s = frame as f32 / FPS;
            if !struck && time_s >= attack_s - 1e-4 {
                assert_eq!(attacker.play(&database, CUT, 0), Ok(ActOutcome::Started));
                struck = true;
            }
            if !dodged && time_s >= defence_s - 1e-4 {
                let outcome = defender.play(&database, defence.answer.motion, 0);
                assert_eq!(outcome, Ok(ActOutcome::Started));
                dodged = true;
            }
            let blow = attacker.advance(1.0 / FPS);
            if released_frame.is_none() && blow.action.is_some_and(|action| action.released) {
                released_frame = Some(frame);
            }
            let pose = defender.advance(1.0 / FPS).pose;
            moved.push(evasion.measure(&body, &start, &pose));
        }
        let most = moved.iter().copied().fold(0.0, f32::max);
        let peak_frame = moved
            .iter()
            .position(|moved| *moved >= 0.9 * most)
            .expect("the defender moves");
        let released_frame = released_frame.expect("the blow lands");
        assert!(
            peak_frame.abs_diff(released_frame) <= 2,
            "{}: peaks at frame {peak_frame}, the blow lands at {released_frame}",
            defence.answer.record.id
        );
    }

    // A stance or a defence is no attack to answer.
    for motion in [GUARD, MotionMove::Combat(CombatMove::Parry)] {
        assert_eq!(
            database.answers_to(&answer(motion), Some(BLADE), 0),
            Err(AnimError::NotAnAttack { motion })
        );
    }
}

/// A clip of `frames` frames in which the arm on `side` is raised ahead to block and the
/// hips drift `ahead` hip heights forward and back.
fn blocking(arm: ArmSide, frames: usize, ahead: f32) -> StandardClip {
    let upper = match arm {
        ArmSide::Left => StandardBone::LeftUpperArm,
        ArmSide::Right => StandardBone::RightUpperArm,
    };
    let poses = (0..frames)
        .map(|frame| {
            let share = frame as f32 / (frames - 1) as f32;
            let raised = (share * std::f32::consts::PI).sin();
            let mut pose = StandardPose::REST;
            // The rest arm points along +-X: a turn about the vertical swings it ahead.
            let swing = match arm {
                ArmSide::Left => -80.0_f32,
                ArmSide::Right => 80.0_f32,
            };
            pose.set_rotation(
                upper,
                Quat::from_axis_angle(Vec3::UP, (swing * raised).to_radians()),
            );
            pose.set_hips_travel(Vec3::new(0.1 * raised, -0.2 * raised, ahead * raised));
            pose
        })
        .collect();
    StandardClip::from_poses("blocking", 1.0 / FPS, poses, None).expect("a clip")
}

/// A shield is strapped to the left arm: a shield clip whose source blocks with the right
/// arm is handed out mirrored, one that blocks with the left as it is, and the answer names
/// the arm. A dodge made on the feet gives no ground forward.
#[test]
fn a_shield_is_carried_on_the_left_arm_and_a_dodge_gives_no_ground() {
    let shield = Some(WeaponClass::Shield);
    let front = MotionMove::Weapon(WeaponMove::Block(BlockLine::Front));
    let high = MotionMove::Weapon(WeaponMove::Block(BlockLine::High));
    let bash = MotionMove::Combat(CombatMove::ShieldBash);
    let (right, left) = (
        blocking(ArmSide::Right, 40, 0.0),
        blocking(ArmSide::Left, 40, 0.0),
    );
    assert_eq!(blocking_arm(&right), ArmSide::Right);
    assert_eq!(blocking_arm(&left), ArmSide::Left);
    let mut files = files_with_dodges();
    files.add("shield__guard", shield, GUARD, &right, None);
    files.add("shield__block_front", shield, front, &right, None);
    files.add("shield__block_high", shield, high, &left, None);
    files.add("shield_bash", None, bash, &right, Some(0.5));
    let database = files.load().expect("the database loads");
    let answer = |weapon, motion| {
        database
            .answer(weapon, motion, MotionFit::WholeBody, 0)
            .expect("the move is answered")
    };
    for (weapon, motion) in [
        (shield, GUARD),
        (shield, front),
        (shield, high),
        (None, bash),
    ] {
        let answer = answer(weapon, motion);
        assert_eq!(answer.shield_arm, Some(ArmSide::Left), "{motion:?}");
        assert_eq!(blocking_arm(answer.clip), ArmSide::Left, "{motion:?}");
    }
    // The guard loops as its source's mirror image, its arms posed by the shield's rule
    // (the shield arm's forearm across the front); the left-armed block is its source.
    let mirrored: Vec<StandardPose> = right.poses().iter().map(mirror).collect();
    let guard = &answer(shield, GUARD).clip.poses()[20];
    assert_eq!(guard.hips_travel(), mirrored[20].hips_travel());
    for bone in StandardBone::ALL {
        let arm = BoneMask::LEFT_ARM.weight(bone) > 0.0 || BoneMask::RIGHT_ARM.weight(bone) > 0.0;
        if !arm {
            assert_eq!(
                guard.rotation(bone),
                mirrored[20].rotation(bone),
                "{bone:?}"
            );
        }
    }
    assert_ne!(*guard, mirrored[20]);
    assert_eq!(answer(shield, high).clip.poses()[20], left.poses()[20]);
    // A move played without a shield names no arm.
    assert_eq!(answer(Some(BLADE), CUT).shield_arm, None);
    assert_eq!(
        answer(shield, MotionMove::Combat(CombatMove::Parry)).shield_arm,
        None
    );

    // A duck that steps half a hip height toward the attacker ducks where it stands; what a
    // dodge travels back or aside is kept.
    let mut files = files_with_dodges();
    let duck = MotionMove::Combat(CombatMove::Duck);
    let backstep = MotionMove::Combat(CombatMove::Backstep);
    files
        .records
        .retain(|record| record.motion != duck && record.motion != backstep);
    files.add("duck", None, duck, &blocking(ArmSide::Left, 40, 0.5), None);
    files.add(
        "backstep",
        None,
        backstep,
        &blocking(ArmSide::Left, 40, -0.5),
        None,
    );
    let database = files.load().expect("the database loads");
    let ducked = database
        .answer(None, duck, MotionFit::WholeBody, 0)
        .unwrap();
    let most_ahead = |clip: &StandardClip| {
        clip.poses()
            .iter()
            .map(|pose| pose.hips_travel().z)
            .fold(f32::MIN, f32::max)
    };
    assert!(
        most_ahead(ducked.clip) <= 1e-4,
        "{}",
        most_ahead(ducked.clip)
    );
    assert!(
        ducked.travel.z <= 1e-4 && ducked.travel.y < -0.15,
        "{:?}",
        ducked.travel
    );
    let stepped = database
        .answer(None, backstep, MotionFit::WholeBody, 0)
        .unwrap();
    assert!(stepped.travel.z < -0.45, "{:?}", stepped.travel);
}

/// The built database's shield clips were generated blocking with the right arm: both the
/// guard and the front block are handed out with the shield arm, the left, doing the block.
#[test]
fn the_built_shield_clips_block_with_the_shield_arm() {
    let models = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/battle/models");
    let index = std::fs::read(models.join("motions.json")).expect("the built index");
    let database = MotionDatabase::load(&index, |file| std::fs::read(models.join(file)).ok())
        .expect("the built database loads");
    let shield = Some(WeaponClass::Shield);
    let front = MotionMove::Weapon(WeaponMove::Block(BlockLine::Front));
    for motion in [GUARD, front] {
        let answer = database
            .answer(shield, motion, MotionFit::WholeBody, 0)
            .expect("the shield class has the move");
        assert_eq!(answer.record.weapon_class, shield, "the class's own clip");
        let source = std::fs::read(models.join(&answer.record.file)).expect("its file");
        let source = StandardClip::from_json(&source).expect("a clip");
        assert_eq!(
            blocking_arm(&source),
            ArmSide::Right,
            "{motion:?}: as generated"
        );
        assert_eq!(
            blocking_arm(answer.clip),
            ArmSide::Left,
            "{motion:?}: as handed out"
        );
        assert_eq!(answer.shield_arm, Some(ArmSide::Left));
    }
    // Every clip played with a shield has the block on the shield arm.
    for motion in database.moves(shield) {
        let answer = database
            .answer(shield, motion, MotionFit::WholeBody, 0)
            .unwrap();
        if let Some(arm) = answer.shield_arm {
            assert_eq!(blocking_arm(answer.clip), arm, "{motion:?}");
        }
    }
}

#[test]
fn a_database_builds_a_ready_machine_that_plays_its_moves_by_key() {
    let database = files().load().expect("the database loads");
    let mut machine = machine_of(&database, Some(BLADE));
    assert_eq!(machine.weapon(), Some(BLADE));
    assert_eq!(machine.handedness(), Handedness::Right);
    // It stands in the class's guard and travels by the database's walk and sprint.
    let guard = database
        .answer(Some(BLADE), GUARD, MotionFit::WholeBody, 0)
        .expect("the blade's guard");
    let (stood, guarded) = (machine.advance(0.0).pose, guard.clip.sample(0.0, true));
    for bone in StandardBone::ALL {
        assert!(stood.rotation(bone).angle_to(guarded.rotation(bone)) < 1e-3);
    }
    assert_eq!(machine.gait_speeds_m_s().len(), 2);
    // Its paces are shares of the database's walk (it has no run, so of its fastest gait).
    let speeds = machine.gait_speeds_m_s();
    assert_eq!(machine.pace_speed_m_s(PaceLevel::Walk2), speeds[0]);
    assert_eq!(machine.pace_speed_m_s(PaceLevel::Run2), speeds[1]);

    // At a stand a move takes the whole body; asked to travel, its overlay form.
    assert_eq!(machine.play(&database, CUT, 0), Ok(ActOutcome::Started));
    let whole = database.answer(Some(BLADE), CUT, MotionFit::WholeBody, 0);
    let whole = whole.expect("the blade's cut");
    let mut last = machine.advance(1.0 / FPS);
    assert_eq!(
        last.action.as_ref().map(|action| action.id.as_str()),
        Some("strike_right_to_left")
    );
    for _ in 0..(whole.length_s * FPS) as usize + 30 {
        last = machine.advance(1.0 / FPS);
    }
    assert_eq!(last.action, None);
    machine.set_pace(Some(PaceLevel::Walk2));
    assert!(machine.asked_to_travel());
    assert_eq!(machine.play(&database, CUT, 0), Ok(ActOutcome::Started));

    // A stance is not an action, and a move the class lacks is refused by name.
    assert_eq!(
        machine.play(&database, GUARD, 0),
        Err(AnimError::NotAnAction { motion: GUARD })
    );
    let mut unarmed = machine_of(&database, None);
    assert_eq!(
        unarmed.play(&database, CUT, 0),
        Err(AnimError::NoMotion {
            weapon: None,
            motion: CUT
        })
    );

    // A left-handed figure plays the same clips mirrored, its feet's phases swapped.
    let left_handed = |handedness| {
        let body = BodyProportions::standard(HIP_HEIGHT_M);
        let config = MotionMachineConfig::default();
        let mut machine = database
            .machine(&body, Some(BLADE), handedness, config)
            .expect("a machine");
        machine.set_pace(Some(PaceLevel::Walk2));
        let mut frames = Vec::new();
        for frame in 0..90 {
            if frame == 30 {
                assert_eq!(machine.play(&database, CUT, 0), Ok(ActOutcome::Started));
            }
            frames.push(machine.advance(1.0 / FPS));
        }
        frames
    };
    let (right, left) = (
        left_handed(Handedness::Right),
        left_handed(Handedness::Left),
    );
    for (right, left) in right.iter().zip(&left) {
        assert_eq!(left.pose, mirror(&right.pose));
        assert_eq!(
            (left.phases.left, left.phases.right),
            (right.phases.right, right.phases.left)
        );
        assert!(((left.stride_phase - right.stride_phase).abs() - 0.5).abs() < 1e-4);
    }
    assert_ne!(left[45].pose, right[45].pose);
}

#[test]
fn each_clip_is_fitted_once_at_load() {
    let files = files();
    let database = files.load().expect("the database loads");
    let clip = |weapon, motion, fit| -> &StandardClip {
        let answer = database.answer(weapon, motion, fit, 0);
        answer.expect("the move is held").clip
    };
    let whole = |weapon, motion| clip(weapon, motion, MotionFit::WholeBody);
    let first = |clip: &StandardClip| clip.poses()[0].clone();
    let last = |clip: &StandardClip| clip.poses()[clip.poses().len() - 1].clone();
    let guard = first(whole(None, GUARD));
    let blade_guard = first(whole(Some(BLADE), GUARD));
    assert_ne!(guard, blade_guard);

    // A one-shot move starts and ends exactly on its own weapon class's guard.
    let slash = MotionMove::Combat(CombatMove::Slash);
    for fit in [MotionFit::WholeBody, MotionFit::Overlay] {
        assert_eq!(first(clip(None, slash, fit)), guard);
        assert_eq!(last(clip(None, slash, fit)), guard);
        assert_eq!(first(clip(Some(BLADE), CUT, fit)), blade_guard);
        assert_eq!(last(clip(Some(BLADE), CUT, fit)), blade_guard);
    }

    // Whole, the slash keeps facing ahead (its hips turn under 25 degrees of the 150 its
    // source spins) and still goes as far over the ground; as an overlay the hips keep their
    // heading and the trunk twists no more than 70 degrees.
    let most_heading = |clip: &StandardClip| {
        clip.poses()
            .iter()
            .map(|pose| heading_deg(pose).abs())
            .fold(0.0, f32::max)
    };
    assert!(most_heading(whole(None, slash)) < 25.5);
    let carried = whole(None, slash)
        .poses()
        .iter()
        .map(|pose| pose.hips_travel().length())
        .fold(0.0, f32::max);
    assert!(carried > 0.2, "carried {carried} hip heights");
    let overlay = clip(None, slash, MotionFit::Overlay);
    assert!(most_heading(overlay) < 2.0 + heading_deg(&guard).abs());
    let source = StandardClip::from_json(&files.clips["motions/slash.clip.json"]).expect("a clip");
    let mut most_twist = 0.0_f32;
    for (pose, raw) in overlay.poses().iter().zip(source.poses()) {
        let trunk = |pose: &StandardPose| {
            pose.rotation(StandardBone::Spine)
                * pose.rotation(StandardBone::Chest)
                * pose.rotation(StandardBone::UpperChest)
        };
        most_twist = most_twist.max(trunk(pose).angle_to(trunk(raw)).to_degrees());
        let place = pose.hips_travel();
        assert!(place.x.abs() < 0.05 && place.z.abs() < 0.05, "in place");
    }
    assert!(
        most_twist > 55.0 && most_twist <= 70.5,
        "twisted {most_twist}"
    );

    // A move that always takes the whole body has no overlay form.
    let kick = MotionMove::Combat(CombatMove::Kick);
    assert_eq!(clip(None, kick, MotionFit::Overlay), whole(None, kick));

    // A stance and a state are loops; a gait is left as its cycle was cut.
    for looped in [GUARD, MotionMove::Combat(CombatMove::Stunned)] {
        let clip = whole(None, looped);
        assert_eq!(last(clip), first(clip), "{looped:?} loops");
    }
    let cut = StandardClip::from_json(&files.clips["motions/walk.clip.json"]).expect("a clip");
    assert_eq!(whole(None, MotionMove::Gait(GaitMove::Walk)), &cut);

    // A fall ends on the pose the body lies in, and the get-up starts there.
    let lying = first(whole(None, MotionMove::Combat(CombatMove::SupineHold)));
    let fall = whole(None, MotionMove::Combat(CombatMove::Knockdown));
    let get_up = whole(None, MotionMove::Combat(CombatMove::GetUpFromBack));
    assert_eq!((first(fall), last(fall)), (guard.clone(), lying.clone()));
    assert_eq!((first(get_up), last(get_up)), (lying, guard));
}

#[test]
fn an_action_plays_by_the_rules_of_the_catalog_move_it_stands_for() {
    let database = files().load().expect("the database loads");
    let catalog = CombatCatalog::synthesized(BLADE, Handedness::Right, WeightClass::Medium)
        .expect("the catalog synthesizes");
    let rules = catalog.action(CombatMove::Slash);
    let held = database
        .answer(Some(BLADE), RISING_CUT, MotionFit::Overlay, 0)
        .expect("the blade has a rising cut");
    let cut = held.action().expect("a cut is an action");
    assert_eq!(cut.id, "strike_up");
    assert_eq!(
        (cut.priority, cut.body, cut.hold, cut.looped),
        (rules.priority, rules.body, rules.hold, rules.looped)
    );
    assert_eq!(cut.body, ActionBody::UpperBodyWhenMoving);
    assert_eq!(cut.release_s, held.record.release_s);
    assert!(
        cut.release_s.is_some(),
        "a strike releases as its blow lands"
    );
    assert!(Arc::ptr_eq(&cut.clip, held.clip));

    let action = |weapon, motion| {
        let answer = database.answer(weapon, motion, MotionFit::WholeBody, 0);
        answer.expect("the move is held").action()
    };
    let stunned = MotionMove::Combat(CombatMove::Stunned);
    let state = action(Some(BLADE), stunned).expect("a state for any weapon");
    assert!(state.looped && state.hold);
    assert_eq!(state.id, "stunned");
    // A catalog move asked for by its own key is named by it, whichever clip answers.
    let slash = MotionMove::Combat(CombatMove::Slash);
    let slash = action(Some(BLADE), slash).expect("the blade's cut stands for a slash");
    assert_eq!(slash.id, "slash");

    // A stance and a gait are not actions.
    assert_eq!(action(Some(BLADE), GUARD), None);
    assert_eq!(action(None, MotionMove::Gait(GaitMove::Walk)), None);
}

/// The most any bone turns in one machine frame while `action`, which plays by `rules`, is
/// asked of a figure travelling at `speed_m_s`: from a stand or the run, through whatever fall
/// puts the body where the move starts, the move itself, and the get-up or the return to the
/// guard after it. `catalog` gives the falls and get-ups.
fn most_step_playing(
    machine: &MotionMachine,
    catalog: &CombatCatalog,
    rules: CombatMove,
    action: &MotionAction,
    speed_m_s: f32,
) -> f32 {
    let mut machine = machine.clone();
    let mut poses = Vec::new();
    let mut run = |machine: &mut MotionMachine, seconds: f32| {
        for _ in 0..(seconds * FPS).round() as usize {
            poses.push(machine.advance(1.0 / FPS).pose);
        }
    };
    let time_s = |action: &MotionAction| action.clip.duration_s() / action.rate;
    machine.set_speed(speed_m_s);
    run(&mut machine, 2.0);
    let fall = match rules.starts() {
        BodyRest::Guard => None,
        BodyRest::FaceUp => Some(CombatMove::Knockdown),
        BodyRest::FaceDown => Some(CombatMove::DeathCollapse),
    };
    if let Some(fall) = fall {
        let fall = catalog.action(fall);
        assert_eq!(machine.act(fall.clone()), ActOutcome::Started);
        run(&mut machine, time_s(fall) + 1.0);
    }
    assert_eq!(machine.act(action.clone()), ActOutcome::Started);
    run(
        &mut machine,
        if action.looped {
            2.5
        } else {
            time_s(action) + 0.5
        },
    );
    match rules.recovery() {
        Some(get_up) => {
            let get_up = catalog.action(get_up);
            assert_eq!(machine.act(get_up.clone()), ActOutcome::Started);
            run(&mut machine, time_s(get_up) + 1.0);
        }
        None => {
            machine.release_hold();
            run(&mut machine, 1.0);
        }
    }
    poses
        .windows(2)
        .flat_map(|pair| {
            StandardBone::ALL
                .into_iter()
                .map(move |bone| pair[0].rotation(bone).angle_to(pair[1].rotation(bone)))
        })
        .fold(0.0, f32::max)
        .to_degrees()
}

/// Plays through the machine every catalog move `database` fills for `weapon` and every
/// weapon move it holds for that class, at a stand (whole body) and over the run (the overlay
/// form, for a move that starts and ends on its feet), and returns how many it played. No
/// bone may turn over [`STEP_LIMIT_DEG`] in a frame.
fn assert_plays_through_the_machine(database: &MotionDatabase, weapon: WeaponClass) -> usize {
    let filled = |fit: MotionFit| {
        let mut catalog =
            CombatCatalog::synthesized(weapon, Handedness::Right, WeightClass::Medium)
                .expect("the catalog synthesizes");
        let moves = database.fill_catalog(&mut catalog, weapon, fit);
        (catalog, moves)
    };
    let (standing, moves) = filled(MotionFit::WholeBody);
    let (moving, _) = filled(MotionFit::Overlay);
    let stance = database
        .answer(Some(weapon), GUARD, MotionFit::WholeBody, 0)
        .expect("a guard to stand in");
    assert_eq!(standing.stand(), &**stance.clip);
    let machine = machine_of(database, Some(weapon));
    let run_m_s = machine
        .gait_speeds_m_s()
        .last()
        .copied()
        .expect("a machine has a gait");

    let catalog_moves = moves.iter().map(|&combat_move| {
        let both = (
            standing.action(combat_move).clone(),
            moving.action(combat_move).clone(),
        );
        (combat_move.id(), combat_move, both)
    });
    let weapon_moves = database
        .moves(Some(weapon))
        .into_iter()
        .filter_map(|motion| {
            let MotionMove::Weapon(weapon_move) = motion else {
                return None;
            };
            let rules = weapon_move.plays_as()?;
            let action = |fit| database.answer(Some(weapon), motion, fit, 0).ok()?.action();
            let both = (action(MotionFit::WholeBody)?, action(MotionFit::Overlay)?);
            Some((motion.key(), rules, both))
        });
    let mut played = 0;
    for (id, rules, (whole_body, overlay)) in catalog_moves.chain(weapon_moves) {
        let step = most_step_playing(&machine, &standing, rules, &whole_body, 0.0);
        assert!(
            step <= STEP_LIMIT_DEG,
            "{weapon:?} {id} at a stand turns a bone {step} degrees in a frame"
        );
        if rules.starts() == BodyRest::Guard && rules.ends() == BodyRest::Guard {
            let step = most_step_playing(&machine, &moving, rules, &overlay, run_m_s);
            assert!(
                step <= STEP_LIMIT_DEG,
                "{weapon:?} {id} over a run turns a bone {step} degrees in a frame"
            );
        }
        played += 1;
    }
    played
}

#[test]
fn a_catalog_filled_from_the_database_plays_through_the_machine() {
    let database = files().load().expect("the database loads");
    let mut catalog = CombatCatalog::synthesized(BLADE, Handedness::Right, WeightClass::Medium)
        .expect("the catalog synthesizes");
    let synthesized = catalog.clone();
    let moves = database.fill_catalog(&mut catalog, BLADE, MotionFit::WholeBody);
    assert_eq!(
        moves,
        [
            CombatMove::Slash,
            CombatMove::Kick,
            CombatMove::Parry,
            CombatMove::Stunned,
            CombatMove::Knockdown,
            CombatMove::SupineHold,
            CombatMove::GetUpFromBack,
        ]
    );
    // A move the database lacks stays synthesized; a filled one keeps its rules.
    assert_eq!(
        catalog.action(CombatMove::Heal),
        synthesized.action(CombatMove::Heal)
    );
    let (slash, was) = (
        catalog.action(CombatMove::Slash),
        synthesized.action(CombatMove::Slash),
    );
    assert_ne!(slash.clip, was.clip);
    assert_eq!((slash.id.as_str(), slash.priority), ("slash", was.priority));
    let guard = database.answer(Some(BLADE), GUARD, MotionFit::WholeBody, 0);
    assert_eq!(catalog.stand(), &**guard.expect("the blade's guard").clip);

    // Seven catalog moves and the blade's two cuts.
    assert_eq!(assert_plays_through_the_machine(&database, BLADE), 9);
}

#[test]
fn the_built_database_loads_and_plays_through_the_machine() {
    let models = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/battle/models");
    let index = std::fs::read(models.join("motions.json")).expect("the built index");
    let database = MotionDatabase::load(&index, |file| std::fs::read(models.join(file)).ok())
        .expect("the built database loads");
    assert!(!database.entries().is_empty());
    for entry in database.entries() {
        let source = &entry.record().source;
        assert!(!source.model.is_empty() && !source.licence.is_empty());
    }
    // Every weapon class plays what the database gives it: its own clips where it has them,
    // the clips for any weapon otherwise.
    for weapon in WeaponClass::ALL {
        let played = assert_plays_through_the_machine(&database, weapon);
        assert!(played > 0, "{weapon:?} plays nothing from the database");
    }
}

/// The built database has one looping cycle of each gait, and a machine's paces are their own
/// speeds: each cycle closes with no bone turning over 40 degrees in a frame and no bone's
/// turn changing more across the seam than it does somewhere else in the cycle.
#[test]
fn the_built_gaits_close_their_loops_and_give_the_machine_its_paces() {
    let models = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/battle/models");
    let index = std::fs::read(models.join("motions.json")).expect("the built index");
    let database = MotionDatabase::load(&index, |file| std::fs::read(models.join(file)).ok())
        .expect("the built database loads");
    for gait in GaitMove::ALL {
        let answer = database
            .answer(None, MotionMove::Gait(gait), MotionFit::WholeBody, 0)
            .expect("the gait's cycle");
        let clip = answer.clip;
        let frames = (clip.duration_s() / clip.frame_s()).round() as usize;
        let pose = |frame: usize| clip.sample((frame % frames) as f32 * clip.frame_s(), true);
        // Each bone's turn from a frame to the next, and how much that turn changes from
        // one frame to the next, around the loop; frame 0 is the seam.
        let turn_deg = |frame: usize, bone| {
            let (from, to) = (pose(frame), pose(frame + 1));
            from.rotation(bone).angle_to(to.rotation(bone)).to_degrees()
        };
        let (mut most_step, mut seam, mut elsewhere) = (0.0_f32, 0.0_f32, 0.0_f32);
        for frame in 0..frames {
            for bone in StandardBone::ALL {
                let (before, after) = (turn_deg(frame + frames - 1, bone), turn_deg(frame, bone));
                most_step = most_step.max(after);
                let change = (after - before).abs();
                if frame == 0 {
                    seam = seam.max(change);
                } else {
                    elsewhere = elsewhere.max(change);
                }
            }
        }
        assert!(
            most_step <= 40.0,
            "{gait:?}: a bone turns {most_step} degrees in a frame"
        );
        assert!(
            seam <= elsewhere,
            "{gait:?}: a bone's turn changes {seam} degrees at the seam, {elsewhere} elsewhere"
        );
    }

    // The machine travels by all five, slowest first, and spaces the three runs evenly.
    let machine = machine_of(&database, Some(BLADE));
    let speeds = machine.gait_speeds_m_s();
    assert_eq!(speeds.len(), GaitMove::ALL.len());
    assert!(
        speeds.windows(2).all(|pair| pair[0] < pair[1]),
        "{speeds:?}"
    );
    let paces = PaceLevel::ALL.map(|pace| machine.pace_speed_m_s(pace));
    let [_, _, _, jog, run, sprint] = paces;
    assert!(run > jog * 1.12 && sprint > run * 1.12, "{paces:?}");
    assert_eq!(paces[1..4], speeds[..3]);
    assert_eq!(sprint, speeds[4]);
    assert!((run / jog - sprint / run).abs() < 0.01, "{paces:?}");
    assert!((paces[0] - PaceLevel::Walk1.speed_share() * speeds[0]).abs() < 1e-6);
}

/// A clip of `frames` frames at 30 a second that sways: the trunk twists and the hips shift
/// side to side `rounds` times, between a still stand at each end, the whole of it carried
/// `drift` off its place and turned `turn_deg` by its end, and turned `back_deg` further
/// and back again on the way.
fn swaying(frames: usize, rounds: f32, drift: Vec3, turn_deg: f32, back_deg: f32) -> StandardClip {
    let poses = (0..frames)
        .map(|frame| {
            let share = frame as f32 / (frames - 1) as f32;
            // Still for the first and last tenth.
            let danced = ((share - 0.1) / 0.8).clamp(0.0, 1.0);
            let sway = (danced * rounds * std::f32::consts::TAU).sin();
            let mut pose = StandardPose::REST;
            pose.set_rotation(
                StandardBone::Spine,
                Quat::from_axis_angle(Vec3::UP, (30.0 * sway).to_radians()),
            );
            let turned = turn_deg * danced + back_deg * (danced * std::f32::consts::PI).sin();
            pose.turn(
                StandardBone::Hips,
                Quat::from_axis_angle(Vec3::UP, turned.to_radians()),
            );
            pose.set_hips_travel(Vec3::new(0.1 * sway, 0.0, 0.0) + drift * danced);
            pose
        })
        .collect();
    StandardClip::from_poses("swaying", 1.0 / FPS, poses, None).expect("a clip")
}

/// A move has one take or several, and the caller chooses: variation 0 is the best take,
/// any other number that take modulo the number of takes, the same everywhere a variation
/// is taken; the index refuses takes that are not numbered from 0 with none left out.
#[test]
fn a_move_plays_the_take_the_caller_chooses() {
    let slash = MotionMove::Combat(CombatMove::Slash);
    let parry = MotionMove::Combat(CombatMove::Parry);
    let mut files = files();
    // A second and third take of the slash for any weapon, and a second parry.
    let (other, _) = synthesized(AnimKind::Attack(AttackStyle::OverheadCleave), BLADE);
    let (third, _) = synthesized(AnimKind::Attack(AttackStyle::TwoHandedSwing), BLADE);
    let (parried, peak_s) = synthesized(AnimKind::DefenseAndReaction(DefenseStyle::Parry), BLADE);
    files.add("slash-v1", None, slash, &other, Some(0.4));
    files.add("slash-v2", None, slash, &third, Some(0.5));
    files.add("parry-v1", None, parry, &spun(&parried, 10.0), peak_s);
    assert_eq!(files.records.last().map(|record| record.variant), Some(1));
    let database = files.load().expect("the database loads");
    let take = |variation: u64| {
        database
            .answer(None, slash, MotionFit::WholeBody, variation)
            .expect("the slash is answered")
    };
    let ids: Vec<&str> = (0..7)
        .map(|variation| take(variation).record.id.as_str())
        .collect();
    assert_eq!(
        ids,
        [
            "slash", "slash-v1", "slash-v2", "slash", "slash-v1", "slash-v2", "slash"
        ]
    );
    for variation in [0, 1, 2, 3, u64::MAX] {
        let answer = take(variation);
        assert_eq!(answer.takes, 3);
        assert_eq!(answer.variant as u64, variation % 3);
        assert_eq!(answer.motion, slash);
    }
    assert_ne!(take(0).clip, take(1).clip);
    assert_eq!(take(1).release_s, Some(0.4));
    // A move with one take answers every variation with it, and is listed once.
    let kick = MotionMove::Combat(CombatMove::Kick);
    let kicked = |variation| database.answer(None, kick, MotionFit::WholeBody, variation);
    assert_eq!(kicked(5).unwrap().record, kicked(0).unwrap().record);
    assert_eq!(kicked(5).unwrap().takes, 1);
    let listed = database.moves(None);
    assert_eq!(listed.iter().filter(|motion| **motion == slash).count(), 1);
    // The blade's own cut stands in for the slash: its takes are the cut's, one.
    let stood_in = database
        .answer(Some(BLADE), slash, MotionFit::WholeBody, 4)
        .unwrap();
    assert_eq!(
        (stood_in.record.id.as_str(), stood_in.takes),
        ("blade__cut", 1)
    );

    // The machine plays the take asked for: frame for frame that take's own action.
    let played = |start: &dyn Fn(&mut MotionMachine) -> ActOutcome| {
        let mut machine = machine_of(&database, None);
        assert_eq!(start(&mut machine), ActOutcome::Started);
        (0..30)
            .map(|_| machine.advance(1.0 / FPS).pose)
            .collect::<Vec<StandardPose>>()
    };
    let by_key = played(&|machine| machine.play(&database, slash, 4).expect("the slash plays"));
    let action_of = |variation| take(variation).action().expect("an action");
    assert_eq!(by_key, played(&|machine| machine.act(action_of(1))));
    assert_ne!(by_key, played(&|machine| machine.act(action_of(0))));
    // A defence is answered in the take asked for too.
    let defences = |variation| {
        database
            .answers_to(&take(0), None, variation)
            .expect("the slash is an attack")
    };
    let parries = |variation: u64| -> Vec<String> {
        defences(variation)
            .iter()
            .filter(|defence| defence.answer.motion == parry)
            .map(|defence| defence.answer.record.id.clone())
            .collect()
    };
    assert_eq!(parries(0), ["parry"]);
    assert_eq!(parries(1), ["parry-v1"]);
    assert_eq!(parries(2), ["parry"]);

    // Takes are numbered from 0 with none left out, each once.
    let refused = |change: &dyn Fn(&mut Value)| {
        MotionIndex::from_json(&changed_index(&files, |index| change(index)))
            .expect_err("the index is refused")
    };
    let place = |id: &str| {
        files
            .records
            .iter()
            .position(|record| record.id == id)
            .expect("the record is held")
    };
    let second = place("slash-v1");
    // Take 1 renumbered 3 leaves take 2 with no take before it.
    assert_eq!(
        refused(&|index| index["clips"][second]["variant"] = json!(3)),
        invalid(MotionDatabaseCause::MissingVariant {
            id: "slash-v2".to_owned()
        })
    );
    // Take 1 renumbered 2 is the take the next entry is, and has itself no take before it.
    assert_eq!(
        refused(&|index| index["clips"][second]["variant"] = json!(2)),
        AnimError::InvalidMotionDatabase {
            causes: vec![
                MotionDatabaseCause::DuplicateMotion {
                    id: "slash-v2".to_owned(),
                    other: "slash-v1".to_owned(),
                },
                MotionDatabaseCause::MissingVariant {
                    id: "slash-v1".to_owned()
                },
            ],
        }
    );
}

/// Dances and taunts are typed moves of their own kinds. Each ends where and facing as it
/// began whatever its source did between; a dance also loops on request, in place, and a
/// move with no looping form answers a call for one with its whole body.
#[test]
fn emotes_are_listed_by_kind_end_as_they_began_and_a_dance_loops() {
    let dance = MotionMove::Dance(DanceMove::SpinningReel);
    let jig = MotionMove::Dance(DanceMove::StompingJig);
    let taunt = MotionMove::Taunt(TauntMove::BackWaveOff);
    let cheer = MotionMove::Combat(CombatMove::Victory);
    assert_eq!(dance.kind(), MotionKind::Dance);
    assert_eq!(taunt.kind(), MotionKind::Taunt);
    // The catalog's taunt and cheer are filed with the taunts, nowhere else.
    assert_eq!(
        MotionMove::Combat(CombatMove::Taunt).kind(),
        MotionKind::Taunt
    );
    assert_eq!(cheer.kind(), MotionKind::Taunt);
    assert_eq!(MotionMove::from_key("dance_spinning_reel"), Some(dance));
    assert_eq!(MotionMove::from_key("taunt_back_wave_off"), Some(taunt));

    let mut files = files();
    // A dance that spins a turn and a half and wanders off; one that stays; a taunt that
    // turns its back and ends a quarter turn off; the catalog's cheer.
    let spin = swaying(180, 6.0, Vec3::new(0.4, 0.0, -0.3), 540.0, 0.0);
    files.add("dance_spinning_reel", None, dance, &spin, None);
    let still = |frames, rounds| swaying(frames, rounds, Vec3::ZERO, 0.0, 0.0);
    files.add("dance_stomping_jig", None, jig, &still(150, 5.0), None);
    let turned = swaying(120, 1.0, Vec3::new(0.0, 0.0, 0.2), 90.0, 120.0);
    files.add("taunt_back_wave_off", None, taunt, &turned, None);
    files.add("victory", None, cheer, &still(60, 1.0), None);
    let database = files.load().expect("the database loads");
    assert_eq!(database.moves_of(None, MotionKind::Dance), [dance, jig]);
    assert_eq!(
        database.moves_of(Some(BLADE), MotionKind::Taunt),
        [taunt, cheer]
    );
    assert!(
        !database
            .moves_of(None, MotionKind::Utility)
            .contains(&cheer)
    );

    let guard = database
        .answer(None, GUARD, MotionFit::WholeBody, 0)
        .unwrap();
    let rest = &guard.clip.poses()[0];
    for motion in [dance, jig, taunt] {
        let answer = database
            .answer(None, motion, MotionFit::WholeBody, 0)
            .unwrap();
        assert!(!answer.loops && answer.fit == MotionFit::WholeBody);
        assert_eq!(
            (answer.starts, answer.ends),
            (BodyRest::Guard, BodyRest::Guard)
        );
        // It starts and ends on the guard: where and facing as it began.
        let poses = answer.clip.poses();
        for end in [&poses[0], &poses[poses.len() - 1]] {
            assert_eq!(end, rest, "{motion:?}");
        }
    }
    // Between, a spin is still a spin and a turned back still a turned back.
    let most_turn = |clip: &StandardClip| {
        clip.poses()
            .iter()
            .map(|pose| heading_deg(pose).abs())
            .fold(0.0, f32::max)
    };
    let spun = database
        .answer(None, dance, MotionFit::WholeBody, 0)
        .unwrap();
    assert!(most_turn(spun.clip) > 170.0, "{}", most_turn(spun.clip));
    let waved = database
        .answer(None, taunt, MotionFit::WholeBody, 0)
        .unwrap();
    assert!(most_turn(waved.clip) > 100.0, "{}", most_turn(waved.clip));
    // A dance takes the whole body; a taunt keeps walking legs.
    assert_eq!(spun.body, ActionBody::WholeBody);
    assert_eq!(waved.body, ActionBody::UpperBodyWhenMoving);
    let over_legs = database.answer(None, taunt, MotionFit::Overlay, 0).unwrap();
    assert_eq!(over_legs.fit, MotionFit::Overlay);

    // The loop: the stretch the build found, where the figure stands, its end on its start.
    for motion in [dance, jig] {
        let looped = database.answer(None, motion, MotionFit::Loop, 0).unwrap();
        let cut = looped.record.fit.loop_cut.expect("a dance has its loop");
        assert!(looped.loops && looped.fit == MotionFit::Loop);
        let poses = looped.clip.poses();
        assert_eq!(poses.len(), cut.last_frame - cut.first_frame + 1);
        assert!((looped.length_s - (poses.len() - 1) as f32 / FPS).abs() < 1e-4);
        assert!(looped.length_s >= 2.0);
        assert_eq!(poses[0], poses[poses.len() - 1], "{motion:?}");
        // It stays within its own footprint, however far its source wandered.
        let from = poses[0].hips_travel();
        for pose in poses {
            let off = pose.hips_travel() - from;
            assert!(off.x.hypot(off.z) < 0.25, "{motion:?} wanders {off:?}");
        }
        for pair in poses.windows(2) {
            for bone in StandardBone::ALL {
                let step = pair[0].rotation(bone).angle_to(pair[1].rotation(bone));
                assert!(step.to_degrees() <= STEP_LIMIT_DEG, "{motion:?} {bone:?}");
            }
        }
        let action = looped.action().expect("a dance is an action");
        assert!(action.looped && action.hold);
        assert!(
            !database
                .answer(None, motion, MotionFit::WholeBody, 0)
                .unwrap()
                .action()
                .expect("an action")
                .looped
        );
    }
    // A taunt has no loop: it answers with its whole body, once.
    let once = database.answer(None, taunt, MotionFit::Loop, 0).unwrap();
    assert_eq!((once.fit, once.loops), (MotionFit::WholeBody, false));

    // The machine dances round until let go, and comes back to its guard.
    let mut machine = machine_of(&database, None);
    let round = database.answer(None, jig, MotionFit::Loop, 0).unwrap();
    assert_eq!(machine.act(round.action().unwrap()), ActOutcome::Started);
    for _ in 0..(3.0 * round.length_s * FPS) as usize {
        let frame = machine.advance(1.0 / FPS);
        let playing = frame.action.as_ref().map(|action| action.id.as_str());
        assert_eq!(playing, Some("dance_stomping_jig"));
    }
    machine.release_hold();
    let mut last = machine.advance(1.0 / FPS);
    for _ in 0..(2.0 * FPS) as usize {
        last = machine.advance(1.0 / FPS);
    }
    assert_eq!(last.action, None);

    // An index whose loop is not a stretch of its clip is refused.
    let broken = changed_index(&files, |index| {
        let dance = index["clips"]
            .as_array_mut()
            .and_then(|clips| {
                clips
                    .iter_mut()
                    .find(|clip| clip["id"] == "dance_stomping_jig")
            })
            .expect("the jig is listed");
        dance["fit"]["loop"]["last_frame"] = json!(150);
    });
    let refused = MotionDatabase::load(&broken, |file| files.clips.get(file).cloned())
        .expect_err("the database is refused");
    assert_eq!(
        refused,
        invalid(MotionDatabaseCause::InvalidLoop {
            id: "dance_stomping_jig".to_owned()
        })
    );
}

/// A clip that stands still for `still` frames and in which `arms` then reach out,
/// `reach_deg` round from hanging at the side toward straight ahead (90) and on overhead
/// (180), and come back, over `frames` frames.
fn casting(arms: &[ArmSide], reach_deg: f32, still: usize, frames: usize) -> StandardClip {
    let poses = (0..still + frames)
        .map(|frame| {
            let share = frame.saturating_sub(still) as f32 / (frames - 1) as f32;
            let out = (share * std::f32::consts::PI).sin();
            let mut pose = StandardPose::REST;
            for arm in [ArmSide::Left, ArmSide::Right] {
                // The rest arm points along +-X: it hangs turned 90 degrees about the
                // body's front, and swings ahead and up about its side.
                let (upper, hang) = match arm {
                    ArmSide::Left => (StandardBone::LeftUpperArm, -90.0_f32),
                    ArmSide::Right => (StandardBone::RightUpperArm, 90.0_f32),
                };
                let raised = if arms.contains(&arm) {
                    reach_deg * out
                } else {
                    0.0
                };
                let swing = Quat::from_axis_angle(SIDE, (-raised).to_radians());
                let hung = Quat::from_axis_angle(Vec3::new(0.0, 0.0, 1.0), hang.to_radians());
                pose.set_rotation(upper, swing * hung);
            }
            pose
        })
        .collect();
    StandardClip::from_poses("casting", 1.0 / FPS, poses, None).expect("a clip")
}

/// What casting a spell looks like is measured from its clip: how many hands, where they
/// send it, how long it takes, and whether a hand must be free; the release is where a hand
/// is thrown out fastest. The database lists its spells by shape.
#[test]
fn a_spell_is_measured_and_listed_by_its_shape() {
    let both = [ArmSide::Left, ArmSide::Right];
    let shape = |arms: &[ArmSide], reach_deg: f32, still: usize, frames: usize| {
        let clip = casting(arms, reach_deg, still, frames);
        let release_s = spell_release_s(&clip, None);
        (spell_shape(&clip, Some(release_s)), release_s, clip)
    };
    // One hand thrust ahead from 0.4 s on: it leaves as the hand goes out fastest.
    let (bolt, release_s, bolt_clip) = shape(&[ArmSide::Right], 90.0, 12, 30);
    assert_eq!(
        bolt,
        SpellShape {
            hands: SpellHands::One,
            direction: SpellDirection::Forward,
            effort: SpellEffort::Quick,
            needs_free_hand: false,
        }
    );
    assert!((0.4..0.9).contains(&release_s), "{release_s}");
    // The off hand casts: a hand must be free.
    let (off_hand, ..) = shape(&[ArmSide::Left], 90.0, 12, 30);
    assert_eq!(
        (off_hand.hands, off_hand.needs_free_hand),
        (SpellHands::One, true)
    );
    // Both hands thrown overhead after three seconds: a channel sent up, read where the
    // throw ends.
    let (raised, release_s, raised_clip) = shape(&both, 180.0, 90, 60);
    assert_eq!(
        (
            raised.hands,
            raised.direction,
            raised.effort,
            raised.needs_free_hand
        ),
        (
            SpellHands::Two,
            SpellDirection::Up,
            SpellEffort::Channel,
            true
        )
    );
    assert!((3.0..4.0).contains(&release_s), "{release_s}");
    // A hint is kept to where a hand really goes out near it, and passed over where none
    // does.
    let hinted = spell_release_s(&raised_clip, Some(3.5));
    assert!((3.0..4.0).contains(&hinted), "{hinted}");
    assert_eq!(spell_release_s(&raised_clip, Some(1.0)), release_s);
    // Hands that hang at the sides are read down; a hold with no release is a channel.
    let (held, ..) = shape(&both, 0.0, 0, 60);
    assert_eq!(held.direction, SpellDirection::Down);
    assert_eq!(spell_shape(&bolt_clip, None).effort, SpellEffort::Channel);
    // A caster who turns right round casts around.
    let around = spell_shape(&swaying(120, 1.0, Vec3::ZERO, 360.0, 0.0), Some(2.0));
    assert_eq!(around.direction, SpellDirection::Around);
    for hands in SpellHands::ALL {
        assert_eq!(SpellHands::from_key(hands.key()), Some(hands));
    }
    for direction in SpellDirection::ALL {
        assert_eq!(SpellDirection::from_key(direction.key()), Some(direction));
    }
    for effort in SpellEffort::ALL {
        assert_eq!(SpellEffort::from_key(effort.key()), Some(effort));
    }

    // The database keeps each spell's shape and lists by it.
    let push = MotionMove::Spell(SpellMove::PushOneHand);
    let lift = MotionMove::Spell(SpellMove::LiftPalms);
    let mut files = files();
    files.add("spell_push_one_hand", None, push, &bolt_clip, Some(0.5));
    files.add("spell_lift_palms", None, lift, &raised_clip, Some(3.2));
    let database = files.load().expect("the database loads");
    assert_eq!(push.kind(), MotionKind::Spell);
    assert_eq!(database.spells(None, &SpellQuery::default()), [push, lift]);
    let one_handed = SpellQuery {
        hands: Some(SpellHands::One),
        ..SpellQuery::default()
    };
    assert_eq!(database.spells(Some(BLADE), &one_handed), [push]);
    let overhead = SpellQuery {
        direction: Some(SpellDirection::Up),
        effort: Some(SpellEffort::Channel),
        needs_free_hand: Some(true),
        ..SpellQuery::default()
    };
    assert_eq!(database.spells(None, &overhead), [lift]);
    let none = SpellQuery {
        direction: Some(SpellDirection::Down),
        ..SpellQuery::default()
    };
    assert_eq!(database.spells(None, &none), []);
    let answer = database
        .answer(None, push, MotionFit::WholeBody, 0)
        .unwrap();
    assert_eq!(answer.spell, Some(bolt));
    assert_eq!(answer.release_s, Some(0.5));
    assert_eq!(answer.body, ActionBody::UpperBodyWhenMoving);
    let cut = database
        .answer(Some(BLADE), CUT, MotionFit::WholeBody, 0)
        .unwrap();
    assert_eq!(cut.spell, None);

    // A spell without its shape, a shape on a clip that is no spell, and a shape key that
    // names nothing are each refused.
    let refused = |change: &dyn Fn(&mut Value)| {
        MotionIndex::from_json(&changed_index(&files, |index| change(index)))
            .expect_err("the index is refused")
    };
    let spell = files.records.len() - 2;
    let id = || "spell_push_one_hand".to_owned();
    assert_eq!(
        refused(&|index| index["clips"][spell]["spell"] = Value::Null),
        invalid(MotionDatabaseCause::SpellShapeMismatch { id: id() })
    );
    assert_eq!(
        refused(&|index| index["clips"][0]["spell"] = index["clips"][spell]["spell"].clone()),
        invalid(MotionDatabaseCause::SpellShapeMismatch {
            id: "idle_guard".to_owned()
        })
    );
    assert_eq!(
        refused(&|index| index["clips"][spell]["spell"]["direction"] = json!("sideways")),
        invalid(MotionDatabaseCause::UnknownSpellShape {
            id: id(),
            key: "sideways".to_owned(),
        })
    );
}

/// The built database: at least 14 dances, 12 taunts and 30 spells, every dance with its
/// loop and every spell with its shape; and every take of every dance, taunt and spell, and
/// every take beyond the best of any other move, plays through a machine with no bone
/// turning over the limit and leaves the figure in its guard.
#[test]
fn the_built_emotes_spells_and_takes_play_through_the_machine() {
    let models = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/battle/models");
    let index = std::fs::read(models.join("motions.json")).expect("the built index");
    let database = MotionDatabase::load(&index, |file| std::fs::read(models.join(file)).ok())
        .expect("the built database loads");
    let dances = database.moves_of(None, MotionKind::Dance);
    let taunts = database.moves_of(None, MotionKind::Taunt);
    let wand = Some(WeaponClass::Wand);
    // Every way of casting any class has: the ones for any weapon and each class's own.
    let spells = database
        .entries()
        .iter()
        .map(MotionEntry::record)
        .filter(|record| record.kind() == MotionKind::Spell && record.variant == 0)
        .count();
    assert!(dances.len() >= 14, "{} dances", dances.len());
    assert!(taunts.len() >= 12, "{} taunts", taunts.len());
    assert!(spells >= 30, "{spells} spells");
    for effort in SpellEffort::ALL {
        let query = SpellQuery {
            effort: Some(effort),
            ..SpellQuery::default()
        };
        assert!(
            !database.spells(wand, &query).is_empty(),
            "no {effort:?} spell"
        );
    }
    // An answer says whether its cast needs a hand free of the weapon, as the query does.
    for needs_free_hand in [false, true] {
        let query = SpellQuery {
            needs_free_hand: Some(needs_free_hand),
            ..SpellQuery::default()
        };
        let cast = database.spells(wand, &query);
        let cast = cast.first().expect("a spell either way");
        let answer = database.answer(wand, *cast, MotionFit::WholeBody, 0);
        let answer = answer.expect("the spell answers");
        assert_eq!(answer.needs_free_hand(), needs_free_hand);
        assert_eq!(answer.kind(), MotionKind::Spell);
    }
    // Each direction a spell is sent has its casts: a concentration is held inward.
    for direction in SpellDirection::ALL {
        let query = SpellQuery {
            direction: Some(direction),
            ..SpellQuery::default()
        };
        assert!(
            !database.spells(wand, &query).is_empty(),
            "no {direction:?} spell"
        );
    }
    let in_hand = SpellQuery {
        needs_free_hand: Some(false),
        ..SpellQuery::default()
    };
    // The wand's own casts work with the wand in hand.
    let flick = MotionMove::Weapon(WeaponMove::FlickForward);
    assert!(database.spells(wand, &in_hand).contains(&flick));
    for entry in database.entries() {
        let record = entry.record();
        assert_eq!(record.spell.is_some(), record.kind() == MotionKind::Spell);
        assert_eq!(
            record.fit.loop_cut.is_some(),
            record.kind() == MotionKind::Dance
        );
    }

    let step_of = |poses: &[StandardPose]| {
        poses
            .windows(2)
            .flat_map(|pair| {
                StandardBone::ALL
                    .into_iter()
                    .map(move |bone| pair[0].rotation(bone).angle_to(pair[1].rotation(bone)))
            })
            .fold(0.0, f32::max)
            .to_degrees()
    };
    let mut played = 0;
    for weapon in [None]
        .into_iter()
        .chain(WeaponClass::ALL.into_iter().map(Some))
    {
        let rest = machine_of(&database, weapon).advance(0.0).pose;
        for motion in database.moves(weapon) {
            let Ok(best) = database.answer(weapon, motion, MotionFit::WholeBody, 0) else {
                continue;
            };
            let emote = matches!(
                motion.kind(),
                MotionKind::Dance | MotionKind::Taunt | MotionKind::Spell
            );
            // Its own clips only, once: a class's fallbacks are played with no weapon.
            if best.record.weapon_class != weapon || best.action().is_none() {
                continue;
            }
            let on_feet = best.starts == BodyRest::Guard && best.ends == BodyRest::Guard;
            for variation in 0..best.takes as u64 {
                if (variation == 0 && !emote) || !on_feet || best.loops || best.holds {
                    continue;
                }
                let answer = database
                    .answer(weapon, motion, MotionFit::WholeBody, variation)
                    .unwrap();
                assert_eq!(answer.variant as u64, variation);
                let mut machine = machine_of(&database, weapon);
                let mut poses = vec![machine.advance(1.0 / FPS).pose];
                assert_eq!(
                    machine.play(&database, motion, variation),
                    Ok(ActOutcome::Started)
                );
                for _ in 0..((answer.length_s + 1.5) * FPS) as usize {
                    poses.push(machine.advance(1.0 / FPS).pose);
                }
                let step = step_of(&poses);
                let id = &answer.record.id;
                assert!(
                    step <= STEP_LIMIT_DEG,
                    "{id} turns a bone {step} degrees in a frame"
                );
                // Back in its guard: where and facing as it began.
                let last = &poses[poses.len() - 1];
                let off = last.hips_travel() - rest.hips_travel();
                assert!(off.length() < 0.05, "{id} ends {off:?} from its guard");
                let turned = heading_deg(last) - heading_deg(&rest);
                assert!(turned.abs() < 5.0, "{id} ends turned {turned} degrees");
                played += 1;
            }
        }
    }
    assert!(played >= 150, "{played} takes played");

    // Every dance loops round through the machine.
    for dance in dances {
        let looped = database.answer(None, dance, MotionFit::Loop, 0).unwrap();
        assert!(looped.loops && looped.length_s >= 2.0, "{dance:?}");
        let mut machine = machine_of(&database, None);
        assert_eq!(machine.act(looped.action().unwrap()), ActOutcome::Started);
        let poses: Vec<StandardPose> = (0..(2.5 * looped.length_s * FPS) as usize)
            .map(|_| machine.advance(1.0 / FPS).pose)
            .collect();
        let step = step_of(&poses);
        assert!(
            step <= STEP_LIMIT_DEG,
            "{dance:?} looped turns a bone {step} degrees"
        );
    }
}

/// A database made of its index alone lists its moves at once, names the clip files it
/// lacks (a machine's first), refuses a move by the file it waits for, keeps a clip that
/// arrives before the guard it is eased onto, and is the loaded database once every clip is
/// in, whatever the order they came in.
#[test]
fn a_database_takes_its_clips_one_at_a_time() {
    let files = files();
    let loaded = files.load().expect("the database loads");
    let index = MotionIndex::from_json(files.index().as_bytes()).expect("the index reads");
    let mut database = MotionDatabase::of_index(index);
    let file_of = |id: &str| format!("motions/{id}.clip.json");
    let bytes = |id: &str| files.clips[&file_of(id)].clone();
    let ids = |missing: Vec<MotionFile<'_>>| -> Vec<String> {
        missing.iter().map(|file| file.id.to_owned()).collect()
    };
    let not_loaded = |id: &str| AnimError::MotionNotLoaded {
        id: id.to_owned(),
        file: file_of(id),
    };
    let body = BodyProportions::standard(HIP_HEIGHT_M);
    let machine = |database: &MotionDatabase| {
        database.machine(
            &body,
            Some(BLADE),
            Handedness::Right,
            MotionMachineConfig::default(),
        )
    };

    // The index alone lists what there is to play, with no clip in.
    assert!(database.entries().is_empty());
    assert_eq!(database.records().len(), files.records.len());
    assert_eq!(database.moves(Some(BLADE)), loaded.moves(Some(BLADE)));
    assert_eq!(database.weapon_classes(), loaded.weapon_classes());
    // A machine needs the class's guard and the gaits; a move its own clip and the guard it
    // is eased onto. Each is named as the index names it.
    let needed = database.missing_for_machine(Some(BLADE));
    assert_eq!(needed[0].file, file_of("blade__guard"));
    assert_eq!(ids(needed), ["blade__guard", "walk", "sprint"]);
    assert_eq!(machine(&database).err(), Some(not_loaded("blade__guard")));
    assert_eq!(
        ids(database.missing_for_move(Some(BLADE), CUT, 0)),
        ["blade__guard", "blade__cut"]
    );
    // Everything the class can play or is eased onto, the machine's first: every record
    // but the slash for any weapon, which the blade's own cut stands for.
    let all = ids(database.missing(Some(BLADE)));
    assert_eq!(all[..3], ["blade__guard", "walk", "sprint"]);
    assert_eq!(all.len(), files.records.len() - 1);
    assert!(!all.contains(&"slash".to_owned()));
    assert_eq!(database.missing(None).len(), files.records.len() - 3);

    // A cut that arrives before its guard waits for it, and plays once the guard is in.
    let cut = database.insert("blade__cut", &bytes("blade__cut"));
    assert_eq!(cut, Ok(MotionArrival::Waiting));
    assert_eq!(
        database
            .answer(Some(BLADE), CUT, MotionFit::WholeBody, 0)
            .err(),
        Some(not_loaded("blade__cut"))
    );
    assert_eq!(
        ids(database.missing_for_move(Some(BLADE), CUT, 0)),
        ["blade__guard"]
    );
    let guard = database.insert("blade__guard", &bytes("blade__guard"));
    assert_eq!(guard, Ok(MotionArrival::Ready));
    assert!(database.missing_for_move(Some(BLADE), CUT, 0).is_empty());
    assert_eq!(
        database.answer(Some(BLADE), CUT, MotionFit::WholeBody, 0),
        loaded.answer(Some(BLADE), CUT, MotionFit::WholeBody, 0)
    );
    // The machine waits for its gaits, then stands and plays what is in.
    assert_eq!(machine(&database).err(), Some(not_loaded("walk")));
    for gait in ["walk", "sprint"] {
        assert_eq!(
            database.insert(gait, &bytes(gait)),
            Ok(MotionArrival::Ready)
        );
    }
    assert!(database.missing_for_machine(Some(BLADE)).is_empty());
    let mut machine = machine(&database).expect("the machine is ready");
    assert_eq!(machine.play(&database, CUT, 0), Ok(ActOutcome::Started));
    // A move whose clip has not arrived is refused by the file to fetch, and the machine
    // plays on.
    let kick = MotionMove::Combat(CombatMove::Kick);
    assert_eq!(machine.play(&database, kick, 0), Err(not_loaded("kick")));
    assert_eq!(
        machine.advance(1.0 / FPS).action.map(|action| action.id),
        Some("strike_right_to_left".to_owned())
    );
    assert_eq!(
        ids(database.missing_for_move(Some(BLADE), kick, 0)),
        ["idle_guard", "kick"]
    );

    // An id the index lacks and a file that is no clip are refused; a clip given twice is
    // left as it is.
    assert_eq!(
        database.insert("nothing", b"{}"),
        Err(AnimError::UnknownMotionRecord {
            id: "nothing".to_owned()
        })
    );
    assert!(matches!(
        database.insert("kick", b"not a clip").as_ref().map_err(only_cause),
        Err(Some(MotionDatabaseCause::InvalidClip { id, .. })) if id == "kick"
    ));
    assert_eq!(
        database.insert("walk", &bytes("walk")),
        Ok(MotionArrival::AlreadyIn)
    );

    // The rest, last to first: it is the loaded database.
    for record in files.records.iter().rev() {
        database
            .insert(&record.id, &bytes(&record.id))
            .expect("the clip is taken");
    }
    assert!(database.missing(Some(BLADE)).is_empty() && database.missing(None).is_empty());
    assert!(
        database == loaded,
        "the database given clip by clip is not the loaded one"
    );
}

/// A move for any weapon starts and ends in the guard of the weapon class that plays it,
/// once that guard is in (it is named among the files the move needs); until then, and for
/// no weapon class, it is eased onto the guard for any weapon. The class's form is fitted
/// once and shared.
#[test]
fn a_move_for_any_weapon_starts_and_ends_in_the_guard_of_the_class_that_plays_it() {
    let files = files();
    let index = MotionIndex::from_json(files.index().as_bytes()).expect("the index reads");
    let mut database = MotionDatabase::of_index(index);
    let kick = MotionMove::Combat(CombatMove::Kick);
    let whole = MotionFit::WholeBody;
    let parry = MotionMove::Combat(CombatMove::Parry);
    for id in ["idle_guard", "kick", "parry"] {
        let bytes = &files.clips[&format!("motions/{id}.clip.json")];
        database.insert(id, bytes).expect("the clip is taken");
    }
    let for_any = Arc::clone(
        database
            .answer(None, kick, whole, 0)
            .expect("the kick")
            .clip,
    );
    let missing = database.missing_for_move(Some(BLADE), kick, 0);
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].id, "blade__guard");
    let early = database.answer(Some(BLADE), kick, whole, 0);
    assert!(Arc::ptr_eq(early.expect("the kick").clip, &for_any));

    let bytes = &files.clips["motions/blade__guard.clip.json"];
    database.insert("blade__guard", bytes).expect("the guard");
    assert!(database.missing_for_move(Some(BLADE), kick, 0).is_empty());
    let guard = database
        .answer(Some(BLADE), GUARD, whole, 0)
        .expect("the guard");
    let stance = guard.clip.poses()[0].clone();
    assert_ne!(for_any.poses()[0], stance);
    // The kick takes the whole body; the parry also plays over walking legs.
    let answer = |motion, fit| database.answer(Some(BLADE), motion, fit, 0);
    for (motion, fit) in [(kick, whole), (parry, whole), (parry, MotionFit::Overlay)] {
        let held = answer(motion, fit).expect("the move");
        assert_eq!(held.fit, fit);
        assert_eq!(held.clip.poses().first(), Some(&stance), "{motion:?}");
        assert_eq!(held.clip.poses().last(), Some(&stance), "{motion:?}");
        let again = answer(motion, fit).expect("the move");
        assert!(Arc::ptr_eq(held.clip, again.clip));
    }
    let unarmed = database.answer(None, kick, whole, 0).expect("the kick");
    assert!(Arc::ptr_eq(unarmed.clip, &for_any));
}

/// The built database given its clips one at a time, last to first, is the loaded one.
#[test]
fn the_built_database_given_clip_by_clip_is_the_loaded_one() {
    let models = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/battle/models");
    let index = std::fs::read(models.join("motions.json")).expect("the built index");
    let read = |file: &str| std::fs::read(models.join(file)).ok();
    let loaded = MotionDatabase::load(&index, read).expect("the built database loads");
    let index = MotionIndex::from_json(&index).expect("the built index reads");
    let mut database = MotionDatabase::of_index(index.clone());
    // Every class's files are named before any is in: each record once at the most.
    for weapon in WeaponClass::ALL {
        let missing = database.missing(Some(weapon));
        assert!(missing.len() >= database.missing_for_machine(Some(weapon)).len());
        assert!(missing.len() <= index.clips.len());
    }
    for record in index.clips.iter().rev() {
        let bytes = read(&record.file).expect("the clip file");
        database
            .insert(&record.id, &bytes)
            .expect("the clip is taken");
    }
    for weapon in WeaponClass::ALL {
        assert!(database.missing(Some(weapon)).is_empty());
    }
    assert!(
        database == loaded,
        "the database given clip by clip is not the loaded one"
    );
}

/// An answer gives a rules caller its facts without playing anything: the move's kind, the
/// moment to time it by, whether it needs a free hand, and the lines a defence answers.
#[test]
fn an_answer_gives_the_facts_a_rules_caller_asks_for() {
    let database = files().load().expect("the database loads");
    let cut = database.answer(Some(BLADE), CUT, MotionFit::WholeBody, 0);
    let cut = cut.expect("the blade's cut");
    assert_eq!(cut.kind(), MotionKind::Attack);
    assert!(cut.release_s.is_some());
    assert_eq!(cut.key_moment_s(), cut.release_s);
    assert!(!cut.needs_free_hand() && cut.answers().is_empty());

    let parry = MotionMove::Combat(CombatMove::Parry);
    let parried = database.answer(None, parry, MotionFit::WholeBody, 0);
    let parried = parried.expect("the parry");
    assert_eq!(parried.kind(), MotionKind::Defense);
    assert!(parried.release_s.is_none() && parried.evasion_peak_s.is_some());
    assert_eq!(parried.key_moment_s(), parried.evasion_peak_s);
    // A defence answers the lines whose defences list it.
    assert!(!parried.answers().is_empty());
    for line in AttackLine::ALL {
        let listed = MotionMove::defences(line, Some(BLADE)).any(|(defence, _)| defence == parry);
        assert_eq!(parried.answers().contains(&line), listed, "{line:?}");
        assert_eq!(AttackLine::from_key(line.key()), Some(line));
    }
    assert_eq!(AttackLine::from_key("sideways"), None);
}
