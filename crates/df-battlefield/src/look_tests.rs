use std::collections::BTreeMap;

use crate::look::{tilt_from_query, tilt_query};
use crate::wire::TiltShiftSettings;

fn query(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
    let map: BTreeMap<String, String> = pairs
        .iter()
        .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
        .collect();
    move |key: &str| map.get(key).cloned()
}

#[test]
fn the_address_overrides_the_manifest_one_parameter_at_a_time() {
    let manifest = TiltShiftSettings {
        enabled: true,
        blur_px: 10.0,
        ..TiltShiftSettings::default()
    };
    let look = tilt_from_query(
        manifest,
        query(&[("ts", "0"), ("tsc", "0.4"), ("tsb", "x"), ("tsx", "1")]),
    );
    assert!(!look.enabled);
    assert_eq!(look.centre, 0.4);
    assert_eq!(
        look.blur_px, 10.0,
        "an unreadable number keeps the manifest's"
    );
    assert_eq!(look.height, manifest.height, "a missing one keeps it too");
    assert!(look.auto_focus);
}

#[test]
fn a_look_reads_back_from_its_own_address() {
    let look = TiltShiftSettings {
        enabled: true,
        centre: 0.6,
        height: 0.25,
        feather: 0.1,
        blur_px: 14.5,
        angle_deg: -12.0,
        saturation: 1.3,
        contrast: 1.1,
        vignette: 0.3,
        auto_focus: true,
    };
    let pairs = tilt_query(&look);
    assert_eq!(pairs[0], ("ts", "1".to_owned()));
    let borrowed: Vec<(&str, &str)> = pairs.iter().map(|(k, v)| (*k, v.as_str())).collect();
    assert_eq!(
        tilt_from_query(TiltShiftSettings::default(), query(&borrowed)),
        look
    );
}
