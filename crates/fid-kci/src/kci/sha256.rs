//! SHA-256 per FIPS 180-4, in portable `u32` code (no intrinsics, no runtime dispatch).
//! Spec node `KRN.MAN.KCI` (REQ-KRN.MAN.KCI-007).

use fid_types::Digest;

/// FIPS 180-4 §4.2.2: the first 32 bits of the fractional parts of the cube roots of the
/// first 64 primes.
const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98,
    0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786,
    0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8,
    0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
    0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819,
    0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a,
    0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
    0xc67178f2,
];

/// FIPS 180-4 §5.3.3: initial hash value.
const H0: [u32; 8] = [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];

/// Incremental SHA-256.
#[derive(Debug, Clone)]
pub struct Sha256 {
    state: [u32; 8],
    block: [u8; 64],
    filled: usize,
    /// Total message length in bytes (the bit length is taken mod 2^64, FIPS 180-4 §5.1.1).
    len: u64,
}

impl Default for Sha256 {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha256 {
    /// A hasher in the initial state.
    pub fn new() -> Self {
        Sha256 { state: H0, block: [0; 64], filled: 0, len: 0 }
    }

    /// Adds message bytes.
    pub fn update(&mut self, mut data: &[u8]) {
        self.len = self.len.wrapping_add(data.len() as u64);
        if self.filled > 0 {
            let room = 64 - self.filled;
            let take = if data.len() < room { data.len() } else { room };
            self.block[self.filled..self.filled + take].copy_from_slice(&data[..take]);
            self.filled += take;
            data = &data[take..];
            if self.filled < 64 {
                return;
            }
            let block = self.block;
            compress(&mut self.state, &block);
            self.filled = 0;
        }
        let mut chunks = data.chunks_exact(64);
        for c in &mut chunks {
            compress(&mut self.state, c);
        }
        let rest = chunks.remainder();
        self.block[..rest.len()].copy_from_slice(rest);
        self.filled = rest.len();
    }

    /// Pads (FIPS 180-4 §5.1.1) and returns the digest.
    pub fn finish(mut self) -> [u8; 32] {
        let bit_len = self.len.wrapping_mul(8);
        let mut block = self.block;
        block[self.filled] = 0x80;
        block[self.filled + 1..].fill(0);
        if self.filled >= 56 {
            compress(&mut self.state, &block);
            block = [0; 64];
        }
        block[56..].copy_from_slice(&bit_len.to_be_bytes());
        compress(&mut self.state, &block);
        let mut out = [0u8; 32];
        for (o, w) in out.chunks_exact_mut(4).zip(self.state) {
            o.copy_from_slice(&w.to_be_bytes());
        }
        out
    }
}

/// One SHA-256 round updating `(d, h)` in place with minimum critical-path latency.
#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn sha_round(a: u32, b: u32, c: u32, d: &mut u32, e: u32, f: u32, g: u32, h: &mut u32, kw: u32) {
    let t1 = h
        .wrapping_add(kw)
        .wrapping_add(e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25))
        .wrapping_add(g ^ (e & (f ^ g)));
    let t2 = (a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22)).wrapping_add((b & c) | (a & (b | c)));
    *d = d.wrapping_add(t1);
    *h = t1.wrapping_add(t2);
}

/// FIPS 180-4 §6.2.2: one block of the compression function (compact 8-round loop that fits
/// inside the CPU decoded-uOp cache with zero register spills).
#[inline(never)]
fn compress(state: &mut [u32; 8], block: &[u8]) {
    let Some(b64) = block.get(..64) else {
        return;
    };
    let mut w = [0u32; 64];
    let mut kw = [0u32; 64];
    for (i, c) in b64.chunks_exact(4).enumerate() {
        let v = u32::from_be_bytes([c[0], c[1], c[2], c[3]]);
        w[i] = v;
        kw[i] = v.wrapping_add(K[i]);
    }
    for i in 16..64 {
        let w15 = w[i - 15];
        let w2 = w[i - 2];
        let s0 = w15.rotate_right(7) ^ w15.rotate_right(18) ^ (w15 >> 3);
        let s1 = w2.rotate_right(17) ^ w2.rotate_right(19) ^ (w2 >> 10);
        let v = w[i - 16].wrapping_add(w[i - 7]).wrapping_add(s0).wrapping_add(s1);
        w[i] = v;
        kw[i] = v.wrapping_add(K[i]);
    }
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
    for chunk in kw.chunks_exact(8) {
        sha_round(a, b, c, &mut d, e, f, g, &mut h, chunk[0]);
        sha_round(h, a, b, &mut c, d, e, f, &mut g, chunk[1]);
        sha_round(g, h, a, &mut b, c, d, e, &mut f, chunk[2]);
        sha_round(f, g, h, &mut a, b, c, d, &mut e, chunk[3]);
        sha_round(e, f, g, &mut h, a, b, c, &mut d, chunk[4]);
        sha_round(d, e, f, &mut g, h, a, b, &mut c, chunk[5]);
        sha_round(c, d, e, &mut f, g, h, a, &mut b, chunk[6]);
        sha_round(b, c, d, &mut e, f, g, h, &mut a, chunk[7]);
    }
    state[0] = state[0].wrapping_add(a);
    state[1] = state[1].wrapping_add(b);
    state[2] = state[2].wrapping_add(c);
    state[3] = state[3].wrapping_add(d);
    state[4] = state[4].wrapping_add(e);
    state[5] = state[5].wrapping_add(f);
    state[6] = state[6].wrapping_add(g);
    state[7] = state[7].wrapping_add(h);
}

/// SHA-256 of a byte string.
pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(data);
    h.finish()
}

/// Lowercase hexadecimal.
pub fn to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(char::from(HEX[usize::from(b >> 4)]));
        s.push(char::from(HEX[usize::from(b & 15)]));
    }
    s
}

/// SHA-256 of a byte string in the shared wire form `sha256:<64 lowercase hex>`.
pub fn sha256_digest(data: &[u8]) -> Digest {
    Digest::from_bytes(sha256(data))
}
