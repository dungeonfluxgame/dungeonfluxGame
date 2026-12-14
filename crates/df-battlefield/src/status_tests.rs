use crate::sprites::FEET_LIFT_M;
use crate::status::{Bearer, BodyLook, PictureLook, Status, add_shadow, add_status, body_slots};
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
fn rage_leaves_the_contact_shadow_and_boot_clear_at_different_scales() {
    assert_eq!(Status::of_condition("raging"), Some(Status::Raging));
    for height_m in [1.1, 1.75, 2.8] {
        let body = Bearer { height_m, ..BEARER };
        let mut aura = vec![];
        let mut flames = vec![];
        add_status(&mut aura, Status::Raging, 1, &body, 0);
        add_status(&mut flames, Status::Burning, 1, &body, 0);
        assert_eq!(aura.len(), 6);
        for (a, b) in aura.iter().zip(flames) {
            assert!(a[1] >= body.base[1] + height_m * 0.10);
            assert!(a[1] + a[6] < body.base[1] + height_m * 0.85);
            assert!(a[15] > 0. && a[15] < b[15] * 0.5);
            assert_eq!(b[1], body.base[1]);
        }
    }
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
fn every_figure_has_one_soft_shadow_on_the_floor_and_no_ring() {
    let mut out = Vec::new();
    add_shadow(&mut out, 0, &BEARER);
    // One flat quad: a soft pool the shader fades to nothing at its edge, no ring or beacon.
    assert_eq!(masks(&out), vec![Mask::Shadow as u32]);
    assert!(
        out.iter()
            .all(|vertex| (vertex[1] - BEARER.base[1] - FEET_LIFT_M).abs() < 1e-5),
        "at the feet's lift"
    );
    let widest = out
        .iter()
        .map(|vertex| (vertex[0] - BEARER.base[0]).abs())
        .fold(0.0, f32::max);
    assert!(widest <= BEARER.radius_m * 0.6 + 1e-4, "{widest}");
    assert!(widest >= BEARER.radius_m * 0.5, "{widest}");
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

#[test]
fn a_modelled_figure_wears_its_conditions_on_its_body_in_their_family_colour() {
    let text = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/battle/vfx/manifest.json"),
    )
    .expect("vfx manifest");
    let manifest: crate::vfx::VfxManifest =
        serde_json::from_str(&text).expect("the vfx manifest parses");
    for (condition, look) in [
        ("bleeding", BodyLook::Blood),
        ("bloodied", BodyLook::Blood),
        ("poisoned", BodyLook::Veins),
        ("burning", BodyLook::Embers),
        ("frozen", BodyLook::Frost),
        ("invisible", BodyLook::Shimmer),
        ("blessed", BodyLook::Shimmer),
    ] {
        assert_eq!(
            manifest.body_looks.get(condition),
            Some(&look),
            "{condition}"
        );
        assert!(
            manifest.conditions.contains_key(condition),
            "{condition} has a family colour"
        );
    }
    let conditions = ["poisoned".to_owned(), "hunters_mark".to_owned()];
    let slots = body_slots(&conditions, &manifest.body_looks, |condition| {
        assert_eq!(condition, "poisoned");
        [0.2, 0.9, 0.1]
    });
    assert_eq!(slots[BodyLook::Veins.index()], [0.2, 0.9, 0.1, 1.0]);
    let worn = slots.iter().filter(|slot| slot[3] > 0.0).count();
    assert_eq!(worn, 1, "a condition with no body look wears none");
}

#[test]
fn a_look_over_the_head_reaches_over_it_and_the_plate_keeps_clear_of_it() {
    use crate::status::reach_over_head_m;
    let conditions = |keys: &[&str]| keys.iter().map(|key| (*key).to_owned()).collect::<Vec<_>>();
    assert_eq!(
        reach_over_head_m(&conditions(&["bleeding", "concentrating"]), 1.8),
        0.0
    );
    // A hunter's mark over the head reaches as high as its pieces stand.
    let marked = reach_over_head_m(&conditions(&["hunters_mark", "bleeding"]), BEARER.height_m);
    let mut mark = Vec::new();
    add_status(&mut mark, Status::Marked, 2, &BEARER, 0);
    let centre = mark.iter().map(|vertex| vertex[1]).fold(f32::MIN, f32::max);
    assert!(
        marked > centre - (BEARER.base[1] + BEARER.height_m),
        "{marked}"
    );
}

#[test]
fn embers_hold_their_world_paths_when_paused_and_follow_the_body() {
    let embers = |base, clock| {
        let mut out = Vec::new();
        crate::status::add_embers(&mut out, 1, &Bearer { base, ..BEARER }, "barbarian", clock);
        out
    };
    let first = embers(BEARER.base, 1510.);
    assert_eq!(first, embers(BEARER.base, 1510.));
    assert_ne!(first, embers(BEARER.base, 1543.));
    assert_eq!(masks(&first), vec![Mask::Cinder as u32]);
    assert!(first.len() <= 15 * 6);
    for (a, b) in first.iter().zip(embers(BEARER.base.map(|v| v + 1.), 1510.)) {
        assert!(a.iter().all(|v| v.is_finite()));
        for axis in 0..3 {
            assert!((b[axis] - a[axis] - 1.).abs() < 1e-5);
        }
        assert!(a[1] > BEARER.base[1]);
    }
}
