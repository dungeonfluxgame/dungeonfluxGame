//! Percussion for the host's 16-bar battle loops, locked to the audible
//! playback head. Changing the phase changes the orchestration on the next
//! subdivision. No note can move a spell, roll, or reaction in time.
use std::f32::consts::TAU;

pub(crate) const RATE_HZ: u32 = 24_000;
const LOOP_MS: u32 = 45_714;
const SIXTEENTHS: f64 = 16. * 16.;
const LOOKAHEAD_S: f64 = 0.105;
const SKIN_DELAY_S: f64 = 0.022;
/// Keep the extra percussion within the score's narration margin.
const PULSE_GAIN: f32 = 0.56;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Instrument {
    Drum,
    Frame,
    Brush,
    Fire,
    Storm,
    Glass,
}

/// An extra contact layer shares its parent's time stamp, stereo placement
/// and gain. Rolls never receive the extra low end.
pub(crate) fn contact(sound: &str, cause: &str) -> Option<(Instrument, f32)> {
    match (sound, cause) {
        ("fire_impact", "strike" | "release") => Some((Instrument::Fire, 0.49)),
        ("thunder_boom", "release" | "strike") => Some((Instrument::Storm, 0.57)),
        ("radiant_chime", "strike") => Some((Instrument::Glass, 0.85)),
        ("cold_impact", "strike") => Some((Instrument::Glass, 0.095)),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Note {
    pub(crate) instrument: Instrument,
    pub(crate) gain: f32,
    pub(crate) when_s: f64,
}

#[derive(Debug)]
pub(crate) struct Pulse {
    origin_s: f64,
    step_s: f64,
    next: u64,
}

impl Pulse {
    pub(crate) fn for_track(
        looping: bool,
        loop_ms: u32,
        length_s: f64,
        start_s: f64,
        offset_s: f64,
    ) -> Option<Self> {
        // Generated variants share the table's exact duration. Leave
        // unaligned, silent and truncated tracks alone.
        if !looping || loop_ms != LOOP_MS || (length_s - f64::from(LOOP_MS) / 1000.).abs() > 0.003 {
            return None;
        }
        Some(Self {
            origin_s: start_s - offset_s + SKIN_DELAY_S,
            step_s: length_s / SIXTEENTHS,
            next: 0,
        })
    }

    pub(crate) fn due(&mut self, now_s: f64, drive: f32) -> Option<Note> {
        // Re-join the grid after frame loss. Never bunch up missed notes.
        let current = ((now_s - self.origin_s - 0.012) / self.step_s).ceil() as u64;
        self.next = self.next.max(current);
        let when_s = self.origin_s + self.next as f64 * self.step_s;
        if when_s > now_s + LOOKAHEAD_S {
            return None;
        }
        let index = self.next;
        self.next += 1;
        let (instrument, gain) = stroke(index, drive)?;
        Some(Note {
            instrument,
            gain,
            when_s: when_s.max(now_s),
        })
    }
}

fn stroke(index: u64, drive: f32) -> Option<(Instrument, f32)> {
    if !drive.is_finite() || drive <= 0. {
        return None;
    }
    let energy = drive.min(1.);
    let bar = index / 16;
    let step = index % 16;
    let turn = bar % 4 == 3;
    let break_bar = bar % 8 == 7;
    let (instrument, weight) = match step {
        0 if break_bar => (Instrument::Frame, 0.43),
        0 => (
            Instrument::Drum,
            if bar.is_multiple_of(4) { 1. } else { 0.81 },
        ),
        6 if !turn && energy > 0.43 => (Instrument::Frame, 0.46),
        8 if !break_bar => (Instrument::Drum, 0.61),
        10 if !turn && energy > 0.68 => (Instrument::Brush, 0.57),
        11 if bar % 2 == 1 && energy > 0.5 => (Instrument::Frame, 0.46),
        12 if turn => (Instrument::Frame, 0.72),
        14 if turn => (Instrument::Drum, 0.58),
        15 if turn && energy > 0.64 => (Instrument::Frame, 0.41),
        14 if energy > 0.55 => (Instrument::Brush, 0.48),
        3 if energy > 0.72 && !break_bar => (Instrument::Brush, 0.33),
        _ => return None,
    };
    let velocity = 0.92 + 0.08 * ((index % 13) as f32 / 12.);
    Some((instrument, weight * velocity * energy * PULSE_GAIN))
}

impl Instrument {
    /// A damped membrane, its noisy attack and short diffuse reflections.
    /// Each timbre is rendered once per context and replayed from a buffer.
    pub(crate) fn samples(self) -> Vec<f32> {
        let (length_s, pitch_hz, sweep_hz, hiss): (f32, f32, f32, f32) = match self {
            Self::Drum => (0.78, 73.4, 55., 0.22),
            Self::Frame => (0.38, 146.8, 73., 0.46),
            Self::Brush => (0.24, 220., 17., 0.93),
            Self::Fire => (0.61, 59., 73., 0.67),
            Self::Storm => (0.76, 69., 118., 0.83),
            Self::Glass => (0.33, 587.3, 5., 0.24),
        };
        let mut noise = 0x8bdbb763u32;
        let mut band = 0.;
        let mut bass = 0.;
        let mut phase = 0.;
        let count = (length_s * RATE_HZ as f32) as usize;
        let mut samples = Vec::with_capacity(count);
        let bright = matches!(self, Self::Glass | Self::Brush | Self::Storm);
        for i in 0..count {
            let time = i as f32 / RATE_HZ as f32;
            noise ^= noise << 13;
            noise ^= noise >> 17;
            noise ^= noise << 5;
            let white = noise as i32 as f32 / 2147483648.;
            band += (white - band) * if bright { 0.75 } else { 0.33 };
            bass += (band - bass) * 0.086;
            phase += TAU * (pitch_hz + sweep_hz * (-time * 62.).exp()) / RATE_HZ as f32;
            let attack = (time * 560.).min(1.);
            let decay = (-time * 6. / length_s).exp();
            let body = phase.sin() + 0.47 * (1.58 * phase).sin() + 0.29 * (2.34 * phase).sin();
            let skin = body * (1. - hiss) * 0.56;
            let snap = (band - bass) * 0.94 * (-time * 27.).exp();
            let air = bass * 1.34 + snap;
            let mut value = attack * decay * (skin + hiss * air);
            for (delay, gain) in [(719, 0.21), (1193, -0.14), (2167, 0.11)] {
                if i >= delay {
                    value += samples[i - delay] * gain;
                }
            }
            samples.push(value * ((length_s - time) * 54.).min(1.));
        }
        samples
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unaligned_or_truncated_cue_does_not_get_a_pulse() {
        for (looping, length_ms, actual_s) in [
            (false, LOOP_MS, 45.714),
            (true, 0, 45.714),
            (true, LOOP_MS, 42.),
        ] {
            assert!(Pulse::for_track(looping, length_ms, actual_s, 0., 0.).is_none());
        }
    }

    #[test]
    fn a_rejoin_keeps_phase_and_a_late_frame_never_causes_a_roll() {
        let mut beat = Pulse::for_track(true, LOOP_MS, 45.714, 0., 0.).unwrap();
        let downbeat = beat.due(0., 0.8).unwrap();
        assert_eq!(downbeat.when_s, SKIN_DELAY_S);
        assert!(beat.due(0., 0.8).is_none());
        let mut joined = Pulse::for_track(true, LOOP_MS, 45.714, 4., 22.857).unwrap();
        let rejoin = joined.due(4., 0.8).unwrap();
        let late = beat.due(22.857, 0.8).unwrap();
        assert!((late.when_s - rejoin.when_s - (22.857 - 4.)).abs() < 1e-8);
        assert_eq!(late.instrument, rejoin.instrument);
        assert!(beat.due(22.857, 0.8).is_none());
        assert!(beat.due(45.714, 0.8).is_some());
    }

    #[test]
    fn more_pressure_fills_the_bar_without_a_wall_of_drums() {
        let count = |drive| (0..256).filter(|i| stroke(*i, drive).is_some()).count();
        assert_eq!(count(0.), 0);
        assert_eq!(count(f32::NAN), 0);
        assert!(count(0.35) < count(0.55));
        assert!(count(0.55) < count(0.8));
        assert!(count(1.) < 128);
    }

    #[test]
    fn samples_are_bounded_and_tails_die_out_without_clicks() {
        for instrument in [
            Instrument::Drum,
            Instrument::Frame,
            Instrument::Brush,
            Instrument::Storm,
            Instrument::Fire,
            Instrument::Glass,
        ] {
            let samples = instrument.samples();
            let peak = samples.iter().copied().map(f32::abs).fold(0., f32::max);
            assert!(samples.len() < RATE_HZ as usize);
            assert!(samples.iter().all(|x| x.is_finite()));
            assert!((0.08..1.).contains(&peak), "{instrument:?} {peak}");
            assert_eq!(samples[0], 0.);
            assert!(samples.last().unwrap().abs() < 0.0001);
        }
    }

    #[test]
    fn only_matching_contacts_receive_the_extra_attack() {
        assert_eq!(
            contact("fire_impact", "strike").unwrap().0,
            Instrument::Fire
        );
        assert_eq!(
            contact("thunder_boom", "release").unwrap().0,
            Instrument::Storm
        );
        assert_eq!(
            contact("radiant_chime", "strike").unwrap().0,
            Instrument::Glass
        );
        assert!(contact("radiant_chime", "glow").is_none());
        assert!(contact("felt_roll", "roll").is_none());
    }
}
