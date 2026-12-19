#![forbid(unsafe_code)]

//! Deterministic xorshift64* PRNG with zero external dependencies.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Xorshift64Star {
    state: u64,
}

impl Xorshift64Star {
    /// Creates a new PRNG from a seed. A zero seed is mapped to a non-zero constant
    /// because xorshift64* cannot escape the zero state.
    pub fn new(seed: u64) -> Self {
        let state = if seed == 0 {
            0x9E37_79B9_7F4A_7C15
        } else {
            seed
        };
        Self { state }
    }

    #[inline]
    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.state = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    #[inline]
    pub fn next_f64(&mut self) -> f64 {
        // Use the top 53 bits for uniform [0.0, 1.0)
        ((self.next_u64() >> 11) as f64) * (1.0 / ((1u64 << 53) as f64))
    }

    #[inline]
    pub fn next_usize(&mut self, bound: usize) -> usize {
        if bound <= 1 {
            return 0;
        }
        (self.next_u64() as usize) % bound
    }

    #[inline]
    pub fn gen_range_u32(&mut self, min_inclusive: u32, max_inclusive: u32) -> u32 {
        if max_inclusive <= min_inclusive {
            return min_inclusive;
        }
        let span = (max_inclusive - min_inclusive) as u64 + 1;
        min_inclusive + (self.next_u64() % span) as u32
    }

    /// Returns `true` with probability `percent / 100.0`.
    #[inline]
    pub fn chance_percent(&mut self, percent: u32) -> bool {
        if percent == 0 {
            return false;
        }
        if percent >= 100 {
            return true;
        }
        (self.next_u64() % 100) < (percent as u64)
    }
}
