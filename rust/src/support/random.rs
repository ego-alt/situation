//! The few random draws the app makes: Dispatch's sections shuffle what they haven't run
//! with a seed of the edition, so remaking an issue picks the same; the forecast breaks ties
//! and /label picks its next question with a fresh one. SplitMix64: small, fast and even
//! enough for choosing among a few hundred things. Nothing here is for secrets.

use sha2::{Digest, Sha256};

pub struct Random(u64);

impl Random {
    /// The same draws for the same text, on any machine.
    pub fn from_str(seed: &str) -> Random {
        let hash = Sha256::digest(seed.as_bytes());
        Random(u64::from_le_bytes(hash[..8].try_into().expect("8 bytes")))
    }

    /// Different draws each time: the clock and the process.
    pub fn fresh() -> Random {
        let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
        Random(n ^ (u64::from(std::process::id()) << 32))
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// In [0, 1).
    pub fn random(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// In [0, n), without the bias of a plain remainder.
    fn below(&mut self, n: usize) -> usize {
        let n = n as u64;
        let zone = u64::MAX - u64::MAX % n;
        loop {
            let x = self.next();
            if x < zone {
                return (x % n) as usize;
            }
        }
    }

    /// Fisher–Yates.
    pub fn shuffle<T>(&mut self, x: &mut [T]) {
        for i in (1..x.len()).rev() {
            x.swap(i, self.below(i + 1));
        }
    }

    /// One of `x`, which mustn't be empty.
    pub fn choice<'a, T>(&mut self, x: &'a [T]) -> &'a T {
        &x[self.below(x.len())]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_seed_gives_the_same_order_and_shuffles_keep_everything() {
        let mut a: Vec<u32> = (0..50).collect();
        let mut b = a.clone();
        Random::from_str("poem:2026-12-11").shuffle(&mut a);
        Random::from_str("poem:2026-12-11").shuffle(&mut b);
        assert_eq!(a, b);
        assert_ne!(a, (0..50).collect::<Vec<_>>());
        let mut c = b.clone();
        Random::from_str("poem:2026-12-12").shuffle(&mut c);
        assert_ne!(b, c);
        c.sort();
        assert_eq!(c, (0..50).collect::<Vec<_>>());
    }

    #[test]
    fn draws_are_in_range_and_spread() {
        let mut r = Random::from_str("x");
        let mut seen = [0usize; 4];
        for _ in 0..4000 {
            let f = r.random();
            assert!((0.0..1.0).contains(&f));
            seen[*r.choice(&[0, 1, 2, 3])] += 1;
        }
        assert!(seen.iter().all(|n| (850..1150).contains(n)), "{seen:?}");
    }
}
