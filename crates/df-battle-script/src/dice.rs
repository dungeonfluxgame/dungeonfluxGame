//! Seeded dice: the same seed gives the same faces in the same order, so a fight replays.

/// A SplitMix64 stream of die faces.
pub(crate) struct SeededDice {
    state: u64,
}

impl SeededDice {
    pub(crate) fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    /// Where the stream stands; [`SeededDice::new`] with it continues the same faces.
    pub(crate) fn position(&self) -> u64 {
        self.state
    }

    /// One face from 1 to `sides`, without modulo bias. `sides` is at least 1.
    pub(crate) fn face(&mut self, sides: u32) -> u32 {
        let sides = u64::from(sides.max(1));
        let unbiased_below = u64::MAX - u64::MAX % sides;
        loop {
            let value = self.next();
            if value < unbiased_below {
                // The remainder is below `sides`, which came from a u32.
                return (value % sides) as u32 + 1;
            }
        }
    }

    fn next(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut mixed = self.state;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        mixed ^ (mixed >> 31)
    }
}

#[cfg(test)]
mod tests {
    use super::SeededDice;

    #[test]
    fn the_same_seed_gives_the_same_faces_and_every_face_is_on_the_die() {
        let mut first = SeededDice::new(7);
        let mut second = SeededDice::new(7);
        let faces: Vec<u32> = (0..200).map(|_| first.face(20)).collect();
        let again: Vec<u32> = (0..200).map(|_| second.face(20)).collect();
        assert_eq!(faces, again);
        assert!(faces.iter().all(|face| (1..=20).contains(face)));
        assert!((1..=20).all(|face| faces.contains(&face)));
    }
}
