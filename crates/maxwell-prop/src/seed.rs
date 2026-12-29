//! Deterministic SplitMix64-based random seeds.
//!
//! A [`Seed`] is a pair of words: a mutable state `value` and an odd
//! `gamma` increment, following Steele, Lea and Flood's SplitMix64 design
//! as used by Hedgehog. Every operation is pure integer arithmetic, so runs
//! are reproducible on every platform.

use std::fmt;

/// Odd SplitMix64 increment (the golden ratio in 64-bit fractional form).
const GOLDEN_GAMMA: u64 = 0x9e37_79b9_7f4a_7c15;

#[inline]
fn mix64(mut x: u64) -> u64 {
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

/// A deterministic SplitMix64 random stream.
///
/// `Seed` is `Copy`: the generator state is advanced explicitly by [`next_u64`]
/// and [`split`], so each test owns a small independent stream.
///
/// [`next_u64`]: Seed::next_u64
/// [`split`]: Seed::split
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Seed {
    value: u64,
    gamma: u64,
}

impl Seed {
    /// Builds a seed from a 32/64-bit word.
    ///
    /// The gamma is derived from the word so that different words produce
    /// different streams from the very first draw.
    pub fn from_word(word: u64) -> Seed {
        Seed {
            value: mix64(word),
            gamma: mix64(word.wrapping_add(GOLDEN_GAMMA)) | 1,
        }
    }

    /// Builds a seed from explicit state words. `gamma` is forced odd, since
    /// an even gamma would collapse SplitMix64 to a fixed point.
    pub fn from_parts(value: u64, gamma: u64) -> Seed {
        Seed {
            value,
            gamma: gamma | 1,
        }
    }

    /// The current internal state word.
    pub fn value(&self) -> u64 {
        self.value
    }

    /// The odd increment word.
    pub fn gamma(&self) -> u64 {
        self.gamma
    }

    /// Draws the next 64-bit word, advancing the stream.
    pub fn next_u64(&mut self) -> u64 {
        self.value = self.value.wrapping_add(self.gamma);
        mix64(self.value)
    }

    /// Alias for [`Seed::next_u64`].
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> u64 {
        self.next_u64()
    }

    /// Advances this seed and returns an independent child seed.
    ///
    /// Splitting draws two words from the current stream: one becomes the
    /// child's state and the other its odd gamma. Because the parent
    /// advances, repeated splits from a parent produce different children.
    pub fn split(&mut self) -> Seed {
        let value = self.next_u64();
        let gamma = self.next_u64() | 1;
        Seed { value, gamma }
    }
}

impl fmt::Debug for Seed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Seed {{ value: {:#018x}, gamma: {:#018x} }}",
            self.value, self.gamma
        )
    }
}

impl fmt::Display for Seed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:#018x}/{:#018x}", self.value, self.gamma)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splitmix64_matches_reference_vector() {
        // Reference values for SplitMix64 starting from state 0 with the
        // standard golden gamma increment.
        let mut s = Seed::from_parts(0, GOLDEN_GAMMA);
        assert_eq!(s.next_u64(), 0xe220_a839_7b1d_cdaf);
        assert_eq!(s.next_u64(), 0x6e78_9e6a_a1b9_65f4);
        assert_eq!(s.next_u64(), 0x06c4_5d18_8009_454f);
    }

    #[test]
    fn from_word_is_deterministic_and_distinct() {
        let mut a = Seed::from_word(42);
        let mut b = Seed::from_word(42);
        let mut c = Seed::from_word(43);
        assert_eq!(a.value(), b.value());
        assert_eq!(a.gamma(), b.gamma());
        assert_eq!(a.gamma() & 1, 1);
        assert_ne!(a.value(), c.value());
        for _ in 0..16 {
            assert_eq!(a.next_u64(), b.next_u64());
        }
        let mut a = Seed::from_word(42);
        assert_ne!(a.next_u64(), c.next_u64());
    }

    #[test]
    fn gamma_is_always_odd() {
        let mut s = Seed::from_word(7);
        for _ in 0..100 {
            let child = s.split();
            assert_eq!(child.gamma() & 1, 1);
            assert_eq!(child.gamma(), child.gamma() | 1);
        }
        assert_eq!(Seed::from_parts(1, 2).gamma(), 3);
    }

    #[test]
    fn split_is_deterministic_and_children_differ() {
        let mut a = Seed::from_word(99);
        let mut b = Seed::from_word(99);
        let a1 = a.split();
        let a2 = a.split();
        let b1 = b.split();
        let b2 = b.split();
        assert_eq!(a1, b1);
        assert_eq!(a2, b2);
        assert_ne!(a1, a2);
        assert_ne!(a1.value(), a2.value());
    }

    #[test]
    fn streams_are_reproducible() {
        fn draw(n: usize) -> Vec<u64> {
            let mut seed = Seed::from_word(0xdead_beef);
            (0..n).map(|_| seed.next_u64()).collect()
        }
        assert_eq!(draw(32), draw(32));
        assert_ne!(draw(32), draw(33));
    }
}
