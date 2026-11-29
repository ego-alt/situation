//! Python's `random.Random`: the Mersenne Twister, seeded as CPython seeds it (an int, or a
//! str through SHA-512), with `random()`, `shuffle()` and `choice()` drawing as CPython's do.
//! Dispatch's sections shuffle with a seed of the edition (models.Shown.order), so the same
//! issue comes out of either app.

use sha2::{Digest, Sha512};

pub struct Random {
    mt: [u32; 624],
    index: usize,
}

impl Random {
    fn init_genrand(s: u32) -> [u32; 624] {
        let mut mt = [0u32; 624];
        mt[0] = s;
        for i in 1..624 {
            mt[i] = 1812433253u32.wrapping_mul(mt[i - 1] ^ (mt[i - 1] >> 30)).wrapping_add(i as u32);
        }
        mt
    }

    fn by_array(key: &[u32]) -> Random {
        let mut mt = Self::init_genrand(19650218);
        let (mut i, mut j) = (1usize, 0usize);
        let n = 624;
        let len = key.len().max(1);
        for _ in 0..n.max(len) {
            mt[i] = (mt[i] ^ (mt[i - 1] ^ (mt[i - 1] >> 30)).wrapping_mul(1664525)).wrapping_add(*key.get(j).unwrap_or(&0)).wrapping_add(j as u32);
            i += 1;
            j += 1;
            if i >= n {
                mt[0] = mt[n - 1];
                i = 1;
            }
            if j >= len {
                j = 0;
            }
        }
        for _ in 0..n - 1 {
            mt[i] = (mt[i] ^ (mt[i - 1] ^ (mt[i - 1] >> 30)).wrapping_mul(1566083941)).wrapping_sub(i as u32);
            i += 1;
            if i >= n {
                mt[0] = mt[n - 1];
                i = 1;
            }
        }
        mt[0] = 0x8000_0000;
        Random { mt, index: 624 }
    }

    /// `random.Random(n)` for a non-negative int.
    pub fn from_int(n: u128) -> Random {
        let mut key = vec![];
        let mut v = n;
        while v > 0 {
            key.push(v as u32);
            v >>= 32;
        }
        if key.is_empty() {
            key.push(0);
        }
        Self::by_array(&key)
    }

    /// `random.Random(s)` for a str: the int of its bytes followed by their SHA-512.
    pub fn from_str(s: &str) -> Random {
        let mut bytes = s.as_bytes().to_vec();
        bytes.extend_from_slice(&Sha512::digest(s.as_bytes()));
        // big-endian bytes → 32-bit words, least significant first
        let mut key = vec![];
        for chunk in bytes.rchunks(4) {
            let mut w = 0u32;
            for &b in chunk {
                w = (w << 8) | b as u32;
            }
            key.push(w);
        }
        while key.len() > 1 && *key.last().unwrap() == 0 {
            key.pop();
        }
        Self::by_array(&key)
    }

    fn next_u32(&mut self) -> u32 {
        if self.index >= 624 {
            for k in 0..624 {
                let y = (self.mt[k] & 0x8000_0000) | (self.mt[(k + 1) % 624] & 0x7fff_ffff);
                let mut v = self.mt[(k + 397) % 624] ^ (y >> 1);
                if y & 1 != 0 {
                    v ^= 0x9908_b0df;
                }
                self.mt[k] = v;
            }
            self.index = 0;
        }
        let mut y = self.mt[self.index];
        self.index += 1;
        y ^= y >> 11;
        y ^= (y << 7) & 0x9d2c_5680;
        y ^= (y << 15) & 0xefc6_0000;
        y ^ (y >> 18)
    }

    pub fn random(&mut self) -> f64 {
        let a = (self.next_u32() >> 5) as f64;
        let b = (self.next_u32() >> 6) as f64;
        (a * 67108864.0 + b) / 9007199254740992.0
    }

    fn getrandbits(&mut self, k: u32) -> u64 {
        if k == 0 {
            return 0;
        }
        if k <= 32 {
            return (self.next_u32() >> (32 - k)) as u64;
        }
        let lo = self.next_u32() as u64;
        let hi = (self.next_u32() >> (64 - k)) as u64;
        lo | (hi << 32)
    }

    fn randbelow(&mut self, n: usize) -> usize {
        let k = usize::BITS - n.leading_zeros();
        loop {
            let r = self.getrandbits(k) as usize;
            if r < n {
                return r;
            }
        }
    }

    pub fn shuffle<T>(&mut self, x: &mut [T]) {
        for i in (1..x.len()).rev() {
            let j = self.randbelow(i + 1);
            x.swap(i, j);
        }
    }

    pub fn choice<'a, T>(&mut self, x: &'a [T]) -> &'a T {
        &x[self.randbelow(x.len())]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn as_cpython_draws() {
        // python3 -c "import random; r=random.Random(0); print(r.random())"  0.8444218515250481
        assert_eq!(Random::from_int(0).random(), 0.8444218515250481);
        // random.Random("poem:2026-11-29"): random() and a shuffle of range(10)
        let mut r = Random::from_str("poem:2026-11-29");
        let mut x: Vec<u32> = (0..10).collect();
        r.shuffle(&mut x);
        assert_eq!(x, PY_SHUFFLE);
    }
    const PY_SHUFFLE: [u32; 10] = [1, 3, 5, 7, 2, 0, 4, 9, 6, 8];
}
