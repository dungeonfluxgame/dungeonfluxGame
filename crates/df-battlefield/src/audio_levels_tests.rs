use std::path::PathBuf;

use crate::audio::{AudioManifest, Bus};
use crate::audio_levels::{
    Ducks, Levels, MOMENT_MEMORY_MS, MOST_MATCH_DB, MUSIC_LUFS, NARRATION_DUCK, NARRATION_LUFS,
    PEAK_HOLD_MS, decibels, integrated_loudness, lufs, matched_gain_db, mean_square, peak, under,
};
use crate::wire::AudioMix;

/// A sine of `amplitude` sampled over many periods.
fn sine(amplitude: f32) -> Vec<f32> {
    (0..4800)
        .map(|index| amplitude * (index as f32 * std::f32::consts::TAU * 997.0 / 48_000.0).sin())
        .collect()
}

#[test]
fn a_full_scale_sine_in_both_channels_reads_about_minus_three_lufs() {
    let one_channel = mean_square(&sine(1.0));
    let both = lufs(2.0 * one_channel).expect("loud");
    assert!(
        (both - (-0.691 + 10.0 * 1.0_f64.log10())).abs() < 0.05,
        "{both}"
    );
    assert!((decibels(peak(&sine(0.5))).expect("loud") - -6.02).abs() < 0.05);
    assert_eq!(lufs(0.0), None, "silence has no loudness");
    assert_eq!(decibels(0.0), None);
}

#[test]
fn momentary_and_short_term_follow_their_windows_and_the_peak_holds() {
    let mut levels = Levels::default();
    let loud = 2.0 * mean_square(&sine(0.5));
    let quiet = 2.0 * mean_square(&sine(0.05));
    let mut now_ms = 0.0;
    while now_ms < 3_000.0 {
        levels.add(now_ms, quiet, 0.05);
        now_ms += 20.0;
    }
    while now_ms < 3_500.0 {
        levels.add(now_ms, loud, 0.5);
        now_ms += 20.0;
    }
    let momentary = levels.momentary(now_ms - 20.0).expect("loud");
    let short_term = levels.short_term(now_ms - 20.0).expect("loud");
    assert!((momentary - lufs(loud).unwrap()).abs() < 0.1, "{momentary}");
    assert!(
        short_term < momentary - 3.0,
        "the quiet past pulls the 3 s reading down"
    );
    assert!((levels.peak_db().unwrap() - -6.02).abs() < 0.05);
    for _ in 0..((PEAK_HOLD_MS / 20.0) as usize + 2) {
        levels.add(now_ms, quiet, 0.05);
        now_ms += 20.0;
    }
    assert!(
        levels.peak_db().unwrap() < -20.0,
        "the peak falls after its hold"
    );
    let loudest = levels.loudest_moment().expect("remembered");
    assert!((loudest - lufs(loud).unwrap()).abs() < 0.1);
    while now_ms < 3_500.0 + MOMENT_MEMORY_MS + 1_000.0 {
        levels.add(now_ms, quiet, 0.05);
        now_ms += 20.0;
    }
    assert!(
        levels.loudest_moment().unwrap() < loudest - 10.0,
        "an old moment is forgotten"
    );
}

#[test]
fn a_bed_sits_under_the_effects_by_the_gap_between_them() {
    assert_eq!(under(Some(-20.0), Some(-36.0)), Some(16.0));
    assert_eq!(under(None, Some(-36.0)), None);
    assert_eq!(under(Some(-20.0), None), None);
}

/// `seconds` of a 997 Hz sine of `amplitude` at 48 kHz.
fn tone(amplitude: f32, seconds: f32) -> Vec<f32> {
    (0..(48_000.0 * seconds) as usize)
        .map(|index| amplitude * (index as f32 * std::f32::consts::TAU * 997.0 / 48_000.0).sin())
        .collect()
}

#[test]
fn a_full_scale_tone_in_one_channel_integrates_to_minus_three_lufs_as_bs_1770_says() {
    let level = integrated_loudness(&[tone(1.0, 3.0)], 48_000.0).expect("loud");
    assert!((level - -3.01).abs() < 0.1, "{level}");
    let both = integrated_loudness(&[tone(0.1, 3.0), tone(0.1, 3.0)], 48_000.0).expect("loud");
    assert!((both - -20.0).abs() < 0.1, "{both}");
    assert_eq!(integrated_loudness(&[vec![0.0; 96_000]], 48_000.0), None);
    assert_eq!(
        integrated_loudness(&[tone(1.0, 0.3)], 48_000.0),
        None,
        "shorter than one gating block"
    );
}

#[test]
fn the_relative_gate_leaves_out_a_long_quiet_tail() {
    let mut signal = tone(0.1, 4.0);
    signal.extend(tone(0.001, 8.0));
    let level = integrated_loudness(&[signal], 48_000.0).expect("loud");
    assert!(
        (level - -23.0).abs() < 0.3,
        "the quiet tail is gated out: {level}"
    );
}

#[test]
fn a_file_is_matched_to_its_reference_within_bounds() {
    assert!((matched_gain_db(Some(-14.0), MUSIC_LUFS) - -9.0).abs() < 1e-9);
    assert!((matched_gain_db(Some(-23.4), MUSIC_LUFS) - 0.4).abs() < 1e-9);
    assert_eq!(matched_gain_db(Some(-65.0), MUSIC_LUFS), MOST_MATCH_DB);
    assert_eq!(
        matched_gain_db(None, MUSIC_LUFS),
        0.0,
        "unmeasured plays as it is"
    );
}

#[test]
fn a_short_deep_duck_returns_to_the_longer_duck_still_holding_not_to_full() {
    let mut ducks = Ducks::default();
    // The DM's line holds the music at 0.4 for 6 s; a stinger at 0.25 for 3.5 s comes at 1 s.
    assert_eq!(ducks.add(0.4, 0.0, 6.0), Some(vec![(0.0, 0.4), (6.0, 1.0)]));
    assert_eq!(
        ducks.add(0.25, 1.0, 4.5),
        Some(vec![(1.0, 0.25), (4.5, 0.4), (6.0, 1.0)])
    );
    assert_eq!(
        ducks.add(0.6, 2.0, 3.0),
        None,
        "a shallower, shorter duck changes nothing"
    );
    assert_eq!(
        ducks.add(0.6, 7.0, 8.0),
        Some(vec![(7.0, 0.6), (8.0, 1.0)]),
        "ended ducks are forgotten"
    );
}

fn assets() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/battle/audio")
}

fn read_json(file: &str) -> serde_json::Value {
    let text = std::fs::read_to_string(assets().join(file)).expect("readable");
    serde_json::from_str(&text).expect("json")
}

fn volume_db(volume_percent: &serde_json::Value) -> f64 {
    20.0 * (volume_percent.as_f64().expect("a volume") / 100.0).log10()
}

fn duck_db(bus: Bus) -> f64 {
    let (_, share) = NARRATION_DUCK
        .iter()
        .find(|(ducked, _)| *ducked == bus)
        .expect("ducked");
    20.0 * f64::from(*share).log10()
}

#[test]
fn the_fight_music_sits_14_lu_under_the_voice_and_22_under_while_it_speaks() {
    let mix = AudioMix::default();
    let voice = NARRATION_LUFS + f64::from(mix.voice);
    let music = read_json("music.json");
    let level_of =
        |volume: &serde_json::Value| MUSIC_LUFS + volume_db(volume) + f64::from(mix.music);
    let fight = ["combat", "tension"];
    for profile in music["profiles"].as_array().expect("profiles") {
        let id = profile["id"].as_str().expect("an id");
        let under = voice - level_of(&profile["volume_percent"]);
        let speaking = under - duck_db(Bus::Music);
        if fight.contains(&id) {
            assert!(
                (13.5..=14.5).contains(&under),
                "{id} in play: {under:.1} LU"
            );
            assert!(
                (21.5..=22.5).contains(&speaking),
                "{id} under a line: {speaking:.1}"
            );
        } else {
            assert!(
                under >= 14.5,
                "{id} stays under the fight music: {under:.1}"
            );
        }
    }
    // A stinger is played at full volume: N-9 integrated, its loudest moment about N-3, 2 dB
    // under the hits (N-1), as far as the full volume reaches.
    for stinger in music["stingers"].as_array().expect("stingers") {
        let under = voice - level_of(&stinger["volume_percent"]);
        assert!(
            (8.5..=9.5).contains(&under),
            "{} stinger {under:.1}",
            stinger["kind"]
        );
    }
}

#[test]
fn every_scenes_ambience_beds_sit_6_db_under_the_fight_music() {
    let mix = AudioMix::default();
    let text = std::fs::read_to_string(assets().join("manifest.json")).expect("manifest");
    let manifest: AudioManifest = serde_json::from_str(&text).expect("manifest parses");
    let sources = read_json("source-manifest.json");
    let measured = |file: &str| {
        let inside = file.strip_prefix("battle/").expect("a library file");
        sources["files"]
            .as_array()
            .expect("files")
            .iter()
            .find(|entry| entry["file"] == inside)
            .and_then(|entry| entry["measured_lufs"].as_f64())
            .expect("measured")
    };
    let music = read_json("music.json");
    let tension = music["profiles"]
        .as_array()
        .expect("profiles")
        .iter()
        .find(|profile| profile["id"] == "tension")
        .expect("tension");
    let fight = MUSIC_LUFS + volume_db(&tension["volume_percent"]) + f64::from(mix.music);
    for (id, set) in &manifest.ambience {
        let energy: f64 = set
            .beds
            .iter()
            .map(|bed| {
                let sound = &manifest.sounds[&bed.sound];
                let level = measured(&sound.files[0])
                    + f64::from(sound.gain_db + bed.gain_db + mix.ambience);
                10f64.powf(level / 10.0)
            })
            .sum();
        let beds = 10.0 * energy.log10();
        assert!(
            fight - beds >= 6.0,
            "{id} beds {beds:.1} under the music {fight:.1}"
        );
    }
}
