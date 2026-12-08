use crate::status::{Bearer, PictureLook, Status, add_beacon, add_shadow, add_status};
use crate::vfx_shapes::Mask;

const BEARER: Bearer = Bearer {
    base: [1.0, 0.5, 2.0],
    height_m: 1.7,
    radius_m: 0.62,
    standing: true,
};

fn masks(out: &[[f32; 16]]) -> Vec<u32> {
    let mut masks: Vec<u32> = out.iter().map(|vertex| vertex[12] as u32).collect();
    masks.dedup();
    masks
}

#[test]
fn every_condition_the_rules_name_has_its_own_look() {
    let looks = [
        ("bleeding", Status::Bleeding),
        ("bloodied", Status::Bleeding),
        ("poisoned", Status::Poisoned),
        ("restrained", Status::Restrained),
        ("concentrating", Status::Concentrating),
        ("hunters_mark", Status::Marked),
        ("hex", Status::Cursed),
        ("bardic_inspiration", Status::Inspired),
        ("dodging", Status::Dodging),
    ];
    for (key, status) in looks {
        assert_eq!(Status::of_condition(key), Some(status), "{key}");
    }
    assert_eq!(Status::of_condition("prone"), None, "the pose shows prone");
    assert_eq!(Status::of_condition("dead"), None);
}

#[test]
fn a_look_draws_its_shape_on_its_figure_in_its_family() {
    let mut out = Vec::new();
    add_status(&mut out, Status::Bleeding, 7, &BEARER, 0);
    assert_eq!(masks(&out), vec![Mask::Blood as u32]);
    assert!(
        out.iter().all(|vertex| vertex[11] == 7.0),
        "its family colours it"
    );
    let mut stars = Vec::new();
    add_status(&mut stars, Status::Stunned, 2, &BEARER, 0);
    let lowest = stars
        .iter()
        .map(|vertex| vertex[1])
        .fold(f32::MAX, f32::min);
    assert!(
        lowest > BEARER.base[1] + BEARER.height_m,
        "stunned stars circle over the head"
    );
    let mut lying = Vec::new();
    add_status(
        &mut lying,
        Status::Stunned,
        2,
        &Bearer {
            standing: false,
            ..BEARER
        },
        0,
    );
    let lying_low = lying
        .iter()
        .map(|vertex| vertex[1])
        .fold(f32::MAX, f32::min);
    assert!(lying_low < lowest, "a lying figure's stars sit lower");
}

#[test]
fn looks_change_the_picture_and_combine() {
    let invisible = Status::Invisible.picture();
    assert!(invisible.fade < 0.5 && invisible.shimmer > 0.5);
    let stone = Status::Petrified.picture();
    assert_eq!(stone.grey, 1.0);
    let both = invisible.with(Status::Poisoned.picture());
    assert_eq!(both.fade, invisible.fade);
    assert!(both.tint[1] > both.tint[0], "poison tints it sickly green");
    assert_eq!(Status::Blessed.picture(), PictureLook::PLAIN);
}

#[test]
fn every_figure_has_a_shadow_and_the_active_one_a_beacon_with_light_rising() {
    let mut out = Vec::new();
    add_shadow(&mut out, 0, &BEARER);
    assert_eq!(masks(&out), vec![Mask::Shadow as u32]);
    let mut beacon = Vec::new();
    add_beacon(&mut beacon, 3, &BEARER);
    assert_eq!(
        masks(&beacon),
        vec![Mask::Beacon as u32, Mask::Uplight as u32]
    );
    let widest = beacon
        .iter()
        .map(|vertex| (vertex[0] - BEARER.base[0]).abs())
        .fold(0.0, f32::max);
    assert!(widest > BEARER.radius_m, "the beacon rings the base");
}

#[test]
fn bloodied_and_bleeding_are_drawn_in_the_blood_family() {
    let text = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/battle/vfx/manifest.json"),
    )
    .expect("vfx manifest");
    let manifest: crate::vfx::VfxManifest =
        serde_json::from_str(&text).expect("the vfx manifest parses");
    for key in ["bleeding", "bloodied"] {
        assert_eq!(
            manifest.conditions.get(key).map(String::as_str),
            Some("blood"),
            "{key}"
        );
    }
}
