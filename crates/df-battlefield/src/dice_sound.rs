//! Short felt-lined tray sounds. A few soft, irregular knocks replace the
//! long recorded rattle. A physical bounce can add one quieter contact.
pub const RATE: usize = 24000;
#[derive(Debug, Copy, Clone, Ord, PartialOrd, Eq, PartialEq)]
pub enum Felt {
    Roll,
    Tap,
}
impl Felt {
    pub fn samples(self, variant: u32) -> Vec<f32> {
        let mut state = 0x4df213du32.wrapping_mul(variant + 1);
        let mut noise = || {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            (state >> 8) as f32 / 8388608. - 1.
        };
        let mut samples = vec![
            0.;
            if self == Self::Roll {
                RATE * 24 / 100
            } else {
                RATE / 10
            }
        ];
        let strikes: &[(f32, f32)] = match self {
            Self::Roll => &[(0., 0.86), (0.037, 0.65), (0.086, 0.48), (0.148, 0.29)],
            Self::Tap => &[(0., 1.)],
        };
        for &(offset, gain) in strikes {
            let start = (RATE as f32 * offset * (1. + 0.054 * noise())) as usize;
            let pitch = 1. + noise() * 0.14;
            let mut fibre = 0.;
            let mut wood = 0.;
            for (i, x) in samples[start..].iter_mut().take(RATE * 8 / 100).enumerate() {
                let t = i as f32 / RATE as f32;
                let a = std::f32::consts::TAU * t * pitch;
                fibre += 0.54 * (noise() - fibre);
                wood += 0.38 * (fibre - wood);
                let body =
                    0.29 * (a * 283.).sin() + 0.21 * (a * 491.).sin() + 0.115 * (a * 937.).sin();
                let edge = 0.11 * (a * 1423.).sin() + 0.62 * fibre;
                let attack = 1. - (-t * 3200.).exp();
                *x += gain
                    * attack
                    * ((body + wood * 0.43) * (-t * 103.).exp() + edge * (-t * 326.).exp());
            }
        }
        samples
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn felt_hits_have_headroom_quiet_tails_and_variation() {
        for sound in [Felt::Tap, Felt::Roll] {
            for i in 0..4 {
                let s = sound.samples(i);
                assert!(s.iter().all(|x| x.abs() < 0.99));
                assert!(s.iter().any(|x| x.abs() > 0.12));
                assert_eq!(s.first(), Some(&0.));
                assert!(s.last().unwrap().abs() < 0.001);
                assert_ne!(s, sound.samples((i + 1) % 4));
            }
        }
    }
}
