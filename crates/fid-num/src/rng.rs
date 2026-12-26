//! Counter-based random number generator. Spec node `KRN.NUM.RNG`.
//!
//! Philox4x32-10 (Salmon, Moraes, Dror, Shaw, "Parallel random numbers: as easy as
//! 1, 2, 3", SC 2011). Output `index` of stream `stream` under key `seed` is a pure
//! function of those three numbers: there is no hidden state, so any draw can be
//! reproduced on any machine (x86-64, ARM64, wasm32) and replayed exactly.
//!
//! Addressing: the 64-bit key is the seed, as (low word, high word). The 128-bit counter is
//! (index low, index high, stream low, stream high). One output index gives one u64:
//! `word1 << 32 | word0` of that block.

use crate::err::NumError;

const M0: u32 = 0xD251_1F53;
const M1: u32 = 0xCD9E_8D57;
const W0: u32 = 0x9E37_79B9;
const W1: u32 = 0xBB67_AE85;
/// 2^-53, exactly representable.
const TWO_POW_M53: f64 = 1.0 / 9_007_199_254_740_992.0;

fn mulhilo(a: u32, b: u32) -> (u32, u32) {
    let p = u64::from(a) * u64::from(b);
    ((p >> 32) as u32, p as u32)
}

/// The Philox4x32-10 block function (REQ-KRN.NUM.RNG-001).
pub fn philox4x32_10(ctr: [u32; 4], key: [u32; 2]) -> [u32; 4] {
    let [mut c0, mut c1, mut c2, mut c3] = ctr;
    let [mut k0, mut k1] = key;
    for round in 0..10 {
        if round > 0 {
            k0 = k0.wrapping_add(W0);
            k1 = k1.wrapping_add(W1);
        }
        let (hi0, lo0) = mulhilo(M0, c0);
        let (hi1, lo1) = mulhilo(M1, c2);
        let n0 = hi1 ^ c1 ^ k0;
        let n2 = hi0 ^ c3 ^ k1;
        c0 = n0;
        c1 = lo1;
        c2 = n2;
        c3 = lo0;
    }
    [c0, c1, c2, c3]
}

/// One block for the project addressing scheme.
#[inline]
pub fn block(seed: u64, stream: u64, index: u64) -> [u32; 4] {
    philox4x32_10(
        [index as u32, (index >> 32) as u32, stream as u32, (stream >> 32) as u32],
        [seed as u32, (seed >> 32) as u32],
    )
}

/// Four consecutive Philox4x32-10 blocks (`index0`, `index0 + 1`, `index0 + 2`, `index0 + 3`
/// with wrapping addition) evaluated in 4-lane lockstep with a shared round-key schedule.
///
/// Bit-identical to `[block(seed, stream, index0.wrapping_add(k)); k = 0..4]` while allowing
/// LLVM to auto-vectorize the 4 independent 32-bit lanes on SSE2/AVX2/NEON.
#[inline]
pub fn block_4(seed: u64, stream: u64, index0: u64) -> [[u32; 4]; 4] {
    let i0 = index0;
    let i1 = index0.wrapping_add(1);
    let i2 = index0.wrapping_add(2);
    let i3 = index0.wrapping_add(3);
    let s_lo = stream as u32;
    let s_hi = (stream >> 32) as u32;
    let mut c0 = [i0 as u32, i1 as u32, i2 as u32, i3 as u32];
    let mut c1 = [(i0 >> 32) as u32, (i1 >> 32) as u32, (i2 >> 32) as u32, (i3 >> 32) as u32];
    let mut c2 = [s_lo; 4];
    let mut c3 = [s_hi; 4];
    let mut k0 = seed as u32;
    let mut k1 = (seed >> 32) as u32;

    for round in 0..10 {
        if round > 0 {
            k0 = k0.wrapping_add(W0);
            k1 = k1.wrapping_add(W1);
        }
        for lane in 0..4 {
            let (hi0, lo0) = mulhilo(M0, c0[lane]);
            let (hi1, lo1) = mulhilo(M1, c2[lane]);
            let n0 = hi1 ^ c1[lane] ^ k0;
            let n2 = hi0 ^ c3[lane] ^ k1;
            c0[lane] = n0;
            c1[lane] = lo1;
            c2[lane] = n2;
            c3[lane] = lo0;
        }
    }
    [
        [c0[0], c1[0], c2[0], c3[0]],
        [c0[1], c1[1], c2[1], c3[1]],
        [c0[2], c1[2], c2[2], c3[2]],
        [c0[3], c1[3], c2[3], c3[3]],
    ]
}

/// A random stream: a seed and a stream number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Address {
    pub seed: u64,
    pub stream: u64,
}

/// A position in a stream. A plain value: copying it forks the sequence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Cursor {
    pub addr: Address,
    pub index: u64,
}

impl Cursor {
    /// A cursor at `index` of `addr`.
    pub fn new(addr: Address, index: u64) -> Self {
        Cursor { addr, index }
    }

    /// The u64 at the current index; advances by one. After index `u64::MAX` the index
    /// wraps to 0 and the stream repeats; a stream has 2^64 draws.
    pub fn next_u64(&mut self) -> u64 {
        let w = block(self.addr.seed, self.addr.stream, self.index);
        self.index = self.index.wrapping_add(1);
        (u64::from(w[1]) << 32) | u64::from(w[0])
    }

    /// Fills `out` with consecutive `u64` draws using 4-wide lockstep Philox4x32-10;
    /// bit-identical to calling [`Cursor::next_u64`] `out.len()` times.
    pub fn fill_u64(&mut self, out: &mut [u64]) {
        let mut chunks = out.chunks_exact_mut(4);
        for chunk in &mut chunks {
            let ws = block_4(self.addr.seed, self.addr.stream, self.index);
            self.index = self.index.wrapping_add(4);
            for k in 0..4 {
                chunk[k] = (u64::from(ws[k][1]) << 32) | u64::from(ws[k][0]);
            }
        }
        for slot in chunks.into_remainder() {
            *slot = self.next_u64();
        }
    }

    /// A double in [0, 1): the top 53 bits of one draw times 2^-53, exactly (REQ-002).
    pub fn uniform_f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 * TWO_POW_M53
    }

    /// Fills `out` with consecutive `f64` draws in `[0, 1)` using 4-wide lockstep Philox4x32-10;
    /// bit-identical to calling [`Cursor::uniform_f64`] `out.len()` times.
    pub fn fill_uniform_f64(&mut self, out: &mut [f64]) {
        let mut chunks = out.chunks_exact_mut(4);
        for chunk in &mut chunks {
            let ws = block_4(self.addr.seed, self.addr.stream, self.index);
            self.index = self.index.wrapping_add(4);
            for k in 0..4 {
                let u = (u64::from(ws[k][1]) << 32) | u64::from(ws[k][0]);
                chunk[k] = (u >> 11) as f64 * TWO_POW_M53;
            }
        }
        for slot in chunks.into_remainder() {
            *slot = self.uniform_f64();
        }
    }

    /// A uniform integer in [0, n). Rejection sampling; retries use the next indices of
    /// the same stream (REQ-003).
    pub fn below(&mut self, n: u64) -> Result<u64, NumError> {
        if n == 0 {
            return Err(NumError::Domain { op: "rng.below", detail: "n must be greater than zero" });
        }
        // Values below 2^64 mod n would bias the result; reject them.
        let threshold = n.wrapping_neg() % n;
        loop {
            let x = self.next_u64();
            if x >= threshold {
                return Ok(x % n);
            }
        }
    }
}

/// Fisher-Yates shuffle from the last element down, drawing with `below` (REQ-004).
pub fn shuffle<T>(items: &mut [T], cursor: &mut Cursor) -> Result<(), NumError> {
    for i in (1..items.len()).rev() {
        let j = cursor.below(i as u64 + 1)? as usize;
        items.swap(i, j);
    }
    Ok(())
}
