//! Prints how a rigged model holds a weapon: the hand's measure and the hold's numbers, in the
//! fields the Rig Explorer's hold report shows, so the viewer and the library can be compared.
//!
//! Usage:
//!   cargo run -p df-rig --example hold_report -- <skeletons.json> <convention> <model.glb> \
//!     <height_m> <weapons/manifest.json> <weapon_id> [weapon_scale] [left|right] [raw]
//!
//! `weapon_scale` is the weapon's size on this wielder; left out, it is
//! `df_rig::wielder_weapon_scale(height_m)`. The hand is the right one unless `left` is given.
//! The skin is repaired first (`RiggedModel::repair_skin`), as the game and the viewer draw
//! it, unless `raw` is given.

use std::env;
use std::fs;
use std::process;

use df_rig::{
    ArmSide, Conventions, HandMeasure, OffHandHold, RigProfile, RiggedModel, ShieldStrap,
    WeaponClass, WeaponHold, WeaponMeta, wielder_weapon_scale,
};

const USAGE: &str = concat!(
    "usage: hold_report <skeletons.json> <convention> <model.glb> <height_m> ",
    "<weapons/manifest.json> <weapon_id> [weapon_scale] [left|right] [raw]"
);

fn fail(message: &str) -> ! {
    eprintln!("{message}");
    process::exit(2);
}

fn cm(metres: f32) -> f32 {
    (metres * 1000.0).round() / 10.0
}

fn hand_line(name: &str, hand: &HandMeasure) {
    println!(
        "{name}: length_cm {:.1}  finger_thick_cm {:.1}  finger_vertices {}  thumb_vertices {}  \
         vertices {}  (on the hand bone {}, walk_cm {:.1})",
        cm(hand.length_m()),
        cm(hand.finger_thickness_m()),
        hand.finger_places(),
        hand.thumb_places(),
        hand.hand_places(),
        hand.skin_places(),
        cm(hand.walk_length_m()),
    );
    let votes = hand.palm_votes();
    println!(
        "{name} palm votes: thumb_cm {:.1}  standard {:.2}  curl {:.2}",
        cm(votes.thumb_m),
        votes.standard,
        votes.curl
    );
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.len() < 6 {
        fail(USAGE);
    }
    let read =
        |path: &str| fs::read(path).unwrap_or_else(|error| fail(&format!("{path}: {error}")));
    let conventions = Conventions::from_json(&read(&args[0]))
        .unwrap_or_else(|error| fail(&format!("{}: {error}", args[0])));
    let convention = conventions
        .get(&args[1])
        .unwrap_or_else(|error| fail(&error.to_string()));
    let mut model = RiggedModel::from_glb(&read(&args[2]))
        .unwrap_or_else(|error| fail(&format!("{}: {error}", args[2])));
    let height_m: f32 = args[3]
        .parse()
        .unwrap_or_else(|_| fail("height_m is not a number"));
    let manifest: serde_json::Value = serde_json::from_slice(&read(&args[4]))
        .unwrap_or_else(|error| fail(&format!("{}: {error}", args[4])));
    let meta: WeaponMeta = serde_json::from_value(manifest["meshes"][&args[5]]["meta"].clone())
        .unwrap_or_else(|error| fail(&format!("weapon {}: {error}", args[5])));
    let mut size = wielder_weapon_scale(height_m);
    let mut side = ArmSide::Right;
    let mut repairs = true;
    for arg in &args[6..] {
        match arg.as_str() {
            "left" => side = ArmSide::Left,
            "right" => side = ArmSide::Right,
            "raw" => repairs = false,
            number => {
                size = number
                    .parse()
                    .unwrap_or_else(|_| fail("weapon_scale is not a number"));
            }
        }
    }
    let profile =
        RigProfile::new(&model.rig, convention).unwrap_or_else(|error| fail(&error.to_string()));
    if repairs {
        model.repair_skin(&profile);
    }
    let heights = model.mesh.positions.iter().map(|position| position[1]);
    let (low, high) = heights.fold((f32::MAX, f32::MIN), |(low, high), y| {
        (low.min(y), high.max(y))
    });
    let rig_unit_m = height_m / (high - low).max(1e-3);
    let measure = |side: ArmSide| {
        HandMeasure::new(&model, &profile, convention, side, rig_unit_m)
            .unwrap_or_else(|error| fail(&format!("{side:?} hand: {error}")))
    };
    let hand = measure(side);
    println!(
        "model {}  height_m {height_m}  weapon {} ({})",
        args[2],
        args[5],
        meta.class.key()
    );
    if meta.class == WeaponClass::Shield {
        let strap = ShieldStrap::new(&hand, size).unwrap_or_else(|error| fail(&error.to_string()));
        println!("size {size:.3}  bar_cm {:.1}", cm(strap.bar_radius_m * 2.0));
        hand_line("hand", &hand);
        return;
    }
    let hold = WeaponHold::new(&hand, &meta, size, height_m)
        .unwrap_or_else(|error| fail(&error.to_string()));
    println!(
        "size {:.3}  girth {:.3}  handle_cm {:.1}",
        hold.size,
        hold.girth,
        cm(hold.handle_radius_m * 2.0)
    );
    hand_line("hand", &hand);
    let other = match side {
        ArmSide::Left => ArmSide::Right,
        ArmSide::Right => ArmSide::Left,
    };
    let off_hand = measure(other);
    match OffHandHold::new(&hold, &off_hand, &meta, None) {
        Some(off) => {
            hand_line("off_hand", &off_hand);
            match off.closing_radius_m() {
                Some(radius_m) => {
                    println!("off_hand closes on handle_cm {:.1}", cm(radius_m * 2.0))
                }
                None => println!("off_hand rests open under the stock"),
            }
        }
        None => println!("off_hand: none"),
    }
}
