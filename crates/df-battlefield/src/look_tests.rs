use std::collections::BTreeMap;

use crate::grade::{PRESETS, preset, white_balance};
use crate::look::{
    grade_from_query, grade_query, shutter_from_query, shutter_query, tilt_from_query, tilt_query,
};
use crate::shutter::{self, ShutterSettings};
use crate::wire::{GradeSettings, TiltShiftSettings, Tonemap};

#[test]
fn both_film_prints_preserve_the_mix_across_copied_urls() {
    use crate::look::FilmPrint;
    assert_eq!(FilmPrint::read(query(&[])).strength, 0.85);
    assert!(FilmPrint::read(query(&[])).fantasy);
    for (name, strength) in [("off", 0.), ("stage", 0.), ("desert", 1.), ("fantasy", 1.)] {
        let print = FilmPrint::read(query(&[("film", name)]));
        assert_eq!(print.strength, strength);
        assert_eq!(print.fantasy, name != "desert");
        let custom = FilmPrint {
            strength: 0.41,
            ..print
        };
        let params = custom.query();
        assert_eq!(
            FilmPrint::read(query(&params.each_ref().map(|(key, v)| (*key, v.as_str())))),
            custom
        );
    }
    for (raw, mix) in [("1.5", 1.), ("-1", 0.), ("NaN", 0.85)] {
        assert_eq!(FilmPrint::read(query(&[("filmMix", raw)])).strength, mix);
    }
}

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

#[test]
fn every_preset_reads_back_from_its_own_address() {
    for (key, _) in PRESETS {
        let grade = preset(key).expect("a preset");
        let pairs = grade_query(&grade);
        let borrowed: Vec<(&str, &str)> = pairs.iter().map(|(k, v)| (*k, v.as_str())).collect();
        assert_eq!(
            grade_from_query(GradeSettings::NEUTRAL, query(&borrowed)),
            grade,
            "{key}"
        );
    }
    assert_eq!(preset("sepia"), None);
}

#[test]
fn a_preset_in_the_address_is_the_base_its_values_change() {
    let grade = grade_from_query(
        GradeSettings::default(),
        query(&[
            ("gp", "neutral"),
            ("gx", "0.5"),
            ("gl", "0.1, 0,0.2"),
            ("gm", "1,2"),
            ("gtm", "filmic"),
            ("gs", "lots"),
        ]),
    );
    assert_eq!(grade.exposure_ev, 0.5);
    assert_eq!(grade.lift, [0.1, 0.0, 0.2]);
    assert_eq!(grade.gamma, [1.0; 3], "two numbers are no colour");
    assert_eq!(grade.tonemap, Tonemap::Filmic);
    assert_eq!(
        grade.saturation, 1.0,
        "an unreadable number keeps the preset's"
    );
    assert_eq!(grade.vignette, 0.0);
    let unknown = grade_from_query(GradeSettings::default(), query(&[("gp", "sepia")]));
    assert_eq!(
        unknown,
        GradeSettings::default(),
        "an unknown preset keeps the base"
    );
}

#[test]
fn white_balance_is_neutral_at_zero_and_warms_and_cools_the_ends() {
    let neutral = white_balance(0.0, 0.0);
    assert!(
        neutral.iter().all(|gain| (gain - 1.0).abs() < 0.01),
        "{neutral:?}"
    );
    let warm = white_balance(50.0, 0.0);
    assert!(warm[0] > warm[2], "warmer keeps long over short: {warm:?}");
    let cool = white_balance(-50.0, 0.0);
    assert!(cool[2] > cool[0], "cooler keeps short over long: {cool:?}");
}

#[test]
fn every_shutter_preset_reads_back_from_its_own_address() {
    for (key, _) in shutter::PRESETS {
        let settings = shutter::preset(key).expect("a preset");
        let pairs = shutter_query(&settings);
        let borrowed: Vec<(&str, &str)> = pairs.iter().map(|(k, v)| (*k, v.as_str())).collect();
        assert_eq!(
            shutter_from_query(ShutterSettings::default(), query(&borrowed)),
            settings,
            "{key}"
        );
    }
}

#[test]
fn a_shutter_preset_is_the_base_and_values_are_kept_in_range() {
    let settings = shutter_from_query(
        ShutterSettings::default(),
        query(&[("mbp", "crisp"), ("mbs", "500"), ("mbv", "1")]),
    );
    assert_eq!(settings.angle_deg, 90.0);
    assert_eq!(settings.samples, shutter::MAX_SAMPLES);
    assert!(settings.show_velocity);
    let wide = shutter_from_query(ShutterSettings::default(), query(&[("mba", "720")]));
    assert_eq!(wide.angle_deg, 360.0);
}
