//! Pure-Rust safe (`#![forbid(unsafe_code)]`) FIPS 180-4 SHA-256:
//! - Single-stream 4-wide vectorizable schedule + separate `wk` add + 8-round-unrolled
//!   balanced-tree compression (`sha256_bytes` / `compress_v4`).
//! - 4-wide multi-buffer SIMD-auto-vectorizable batch hasher (`digest_batch` / `compress4`)
//!   with LPT lane scheduling and scalar tail handoff.

use std::fmt;

#[derive(Clone, Copy)]
#[repr(align(16))]
struct W4([u32; 4]);

const IV: [u32; 8] =
    [0x6a09_e667, 0xbb67_ae85, 0x3c6e_f372, 0xa54f_f53a, 0x510e_527f, 0x9b05_688c, 0x1f83_d9ab, 0x5be0_cd19];

const K: [u32; 64] = [
    0x428a_2f98,
    0x7137_4491,
    0xb5c0_fbcf,
    0xe9b5_dba5,
    0x3956_c25b,
    0x59f1_11f1,
    0x923f_82a4,
    0xab1c_5ed5,
    0xd807_aa98,
    0x1283_5b01,
    0x2431_85be,
    0x550c_7dc3,
    0x72be_5d74,
    0x80de_b1fe,
    0x9bdc_06a7,
    0xc19b_f174,
    0xe49b_69c1,
    0xefbe_4786,
    0x0fc1_9dc6,
    0x240c_a1cc,
    0x2de9_2c6f,
    0x4a74_84aa,
    0x5cb0_a9dc,
    0x76f9_88da,
    0x983e_5152,
    0xa831_c66d,
    0xb003_27c8,
    0xbf59_7fc7,
    0xc6e0_0bf3,
    0xd5a7_9147,
    0x06ca_6351,
    0x1429_2967,
    0x27b7_0a85,
    0x2e1b_2138,
    0x4d2c_6dfc,
    0x5338_0d13,
    0x650a_7354,
    0x766a_0abb,
    0x81c2_c92e,
    0x9272_2c85,
    0xa2bf_e8a1,
    0xa81a_664b,
    0xc24b_8b70,
    0xc76c_51a3,
    0xd192_e819,
    0xd699_0624,
    0xf40e_3585,
    0x106a_a070,
    0x19a4_c116,
    0x1e37_6c08,
    0x2748_774c,
    0x34b0_bcb5,
    0x391c_0cb3,
    0x4ed8_aa4a,
    0x5b9c_ca4f,
    0x682e_6ff3,
    0x748f_82ee,
    0x78a5_636f,
    0x84c8_7814,
    0x8cc7_0208,
    0x90be_fffa,
    0xa450_6ceb,
    0xbef9_a3f7,
    0xc671_78f2,
];

const K4: [W4; 64] = build_k4();

const fn build_k4() -> [W4; 64] {
    let mut out = [W4([0; 4]); 64];
    let mut i = 0;
    while i < 64 {
        let k = K[i];
        out[i] = W4([k, k, k, k]);
        i += 1;
    }
    out
}

/// Safe single-stream FIPS 180-4 SHA-256 block compression over `data.chunks_exact(64)`.
/// Uses a 4-wide auto-vectorizable schedule, a separate `wk[k] = w[k] + K[k]` pass (enabling
/// SSE2/NEON vector add without GPR spills), and balanced-tree `(h + wk) + (sig1 + ch)` rounds.
#[inline(never)]
fn compress_v4(state: &mut [u32; 8], data: &[u8]) {
    let [mut s0, mut s1, mut s2, mut s3, mut s4, mut s5, mut s6, mut s7] = *state;
    for block in data.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (dst, chunk) in w.iter_mut().take(16).zip(block.chunks_exact(4)) {
            *dst = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        }
        let mut i = 16usize;
        while i < 64 {
            let mut t = [0u32; 4];
            for k in 0..4 {
                let a = w[i + k - 15];
                let sig0 = a.rotate_right(7) ^ a.rotate_right(18) ^ (a >> 3);
                t[k] = w[i + k - 16].wrapping_add(sig0).wrapping_add(w[i + k - 7]);
            }
            for k in 0..2 {
                let b = w[i + k - 2];
                let sig1 = b.rotate_right(17) ^ b.rotate_right(19) ^ (b >> 10);
                w[i + k] = t[k].wrapping_add(sig1);
            }
            for k in 2..4 {
                let b = w[i + k - 2];
                let sig1 = b.rotate_right(17) ^ b.rotate_right(19) ^ (b >> 10);
                w[i + k] = t[k].wrapping_add(sig1);
            }
            i += 4;
        }
        let mut wk = [0u32; 64];
        for k in 0..64 {
            wk[k] = w[k].wrapping_add(K[k]);
        }

        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h) = (s0, s1, s2, s3, s4, s5, s6, s7);
        macro_rules! round {
            ($a:ident, $b:ident, $c:ident, $d:ident, $e:ident, $f:ident, $g:ident, $h:ident, $i:expr) => {{
                let hw = $h.wrapping_add(wk[$i]);
                let sig1 = $e.rotate_right(6) ^ $e.rotate_right(11) ^ $e.rotate_right(25);
                let ch = $g ^ ($e & ($f ^ $g));
                let sig0 = $a.rotate_right(2) ^ $a.rotate_right(13) ^ $a.rotate_right(22);
                let maj = ($a & $b) ^ ($c & ($a ^ $b));
                let t1 = hw.wrapping_add(sig1.wrapping_add(ch));
                let t2 = sig0.wrapping_add(maj);
                $d = $d.wrapping_add(t1);
                $h = t1.wrapping_add(t2);
            }};
        }
        macro_rules! round8 {
            ($base:expr) => {{
                round!(a, b, c, d, e, f, g, h, $base);
                round!(h, a, b, c, d, e, f, g, $base + 1);
                round!(g, h, a, b, c, d, e, f, $base + 2);
                round!(f, g, h, a, b, c, d, e, $base + 3);
                round!(e, f, g, h, a, b, c, d, $base + 4);
                round!(d, e, f, g, h, a, b, c, $base + 5);
                round!(c, d, e, f, g, h, a, b, $base + 6);
                round!(b, c, d, e, f, g, h, a, $base + 7);
            }};
        }
        round8!(0);
        round8!(8);
        round8!(16);
        round8!(24);
        round8!(32);
        round8!(40);
        round8!(48);
        round8!(56);

        s0 = s0.wrapping_add(a);
        s1 = s1.wrapping_add(b);
        s2 = s2.wrapping_add(c);
        s3 = s3.wrapping_add(d);
        s4 = s4.wrapping_add(e);
        s5 = s5.wrapping_add(f);
        s6 = s6.wrapping_add(g);
        s7 = s7.wrapping_add(h);
    }
    *state = [s0, s1, s2, s3, s4, s5, s6, s7];
}

/// Computes the FIPS 180-4 SHA-256 digest of `data`.
pub(crate) fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let mut state = IV;
    let full = data.len() & !63;
    if full > 0 {
        compress_v4(&mut state, &data[..full]);
    }
    let rem = &data[full..];
    let bit_len = (data.len() as u64).wrapping_mul(8).to_be_bytes();
    if rem.len() <= 55 {
        let mut pad = [0u8; 64];
        pad[..rem.len()].copy_from_slice(rem);
        pad[rem.len()] = 0x80;
        pad[56..64].copy_from_slice(&bit_len);
        compress_v4(&mut state, &pad);
    } else {
        let mut pad = [0u8; 128];
        pad[..rem.len()].copy_from_slice(rem);
        pad[rem.len()] = 0x80;
        pad[120..128].copy_from_slice(&bit_len);
        compress_v4(&mut state, &pad);
    }

    let mut out = [0u8; 32];
    for (i, chunk) in out.chunks_exact_mut(4).enumerate() {
        chunk.copy_from_slice(&state[i].to_be_bytes());
    }
    out
}

/// Incremental (streaming) FIPS 180-4 SHA-256 hasher for non-secret content digests (D-062).
///
/// Reuses the single-stream block compressor (`compress_v4`) with O(1) memory overhead.
/// Intentionally does not implement `digest` traits and must never be used in keyed, MAC,
/// or secret-bearing constructions.
#[derive(Clone)]
pub struct Sha256Hasher {
    state: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total_len: u64,
}

impl Default for Sha256Hasher {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for Sha256Hasher {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Sha256Hasher").field("total_len", &self.total_len).finish_non_exhaustive()
    }
}

impl Sha256Hasher {
    /// Creates a new incremental SHA-256 hasher initialized to the FIPS 180-4 IV.
    pub fn new() -> Self {
        Self { state: IV, buf: [0u8; 64], buf_len: 0, total_len: 0 }
    }

    /// Absorbs `data` into the running digest without allocating.
    pub fn update(&mut self, mut data: &[u8]) {
        if data.is_empty() {
            return;
        }
        self.total_len = self.total_len.wrapping_add(data.len() as u64);

        if self.buf_len > 0 {
            let need = 64 - self.buf_len;
            if data.len() < need {
                self.buf[self.buf_len..self.buf_len + data.len()].copy_from_slice(data);
                self.buf_len += data.len();
                return;
            }
            self.buf[self.buf_len..64].copy_from_slice(&data[..need]);
            compress_v4(&mut self.state, &self.buf);
            self.buf_len = 0;
            data = &data[need..];
        }

        let full = data.len() & !63;
        if full > 0 {
            compress_v4(&mut self.state, &data[..full]);
        }
        let rem = &data[full..];
        if !rem.is_empty() {
            self.buf[..rem.len()].copy_from_slice(rem);
            self.buf_len = rem.len();
        }
    }

    /// Consumes the hasher, applies FIPS 180-4 padding, and returns the raw 32-byte digest.
    pub fn finalize_bytes(mut self) -> [u8; 32] {
        let rem_len = self.buf_len;
        let bit_len = self.total_len.wrapping_mul(8).to_be_bytes();
        if rem_len <= 55 {
            let mut pad = [0u8; 64];
            pad[..rem_len].copy_from_slice(&self.buf[..rem_len]);
            pad[rem_len] = 0x80;
            pad[56..64].copy_from_slice(&bit_len);
            compress_v4(&mut self.state, &pad);
        } else {
            let mut pad = [0u8; 128];
            pad[..rem_len].copy_from_slice(&self.buf[..rem_len]);
            pad[rem_len] = 0x80;
            pad[120..128].copy_from_slice(&bit_len);
            compress_v4(&mut self.state, &pad);
        }

        let mut out = [0u8; 32];
        for (i, chunk) in out.chunks_exact_mut(4).enumerate() {
            chunk.copy_from_slice(&self.state[i].to_be_bytes());
        }
        out
    }

    /// Consumes the hasher and returns a formatted [`crate::Digest`].
    pub fn finalize(self) -> crate::Digest {
        crate::Digest(self.finalize_bytes())
    }
}

/// Compresses one 64-byte block (already transposed into `w[0..16]`) across all 4 lanes in-place.
#[inline(never)]
fn compress4(state: &mut [W4; 8], w: &mut [W4; 16], wk: &mut [W4; 64]) {
    for r in 0..16 {
        let wr = w[r].0;
        let kr = K4[r].0;
        let mut out = [0u32; 4];
        for i in 0..4 {
            out[i] = wr[i].wrapping_add(kr[i]);
        }
        wk[r] = W4(out);
    }
    for r in 16..64 {
        let idx = r & 15;
        let w0 = w[idx].0;
        let w1 = w[(idx + 1) & 15].0;
        let w9 = w[(idx + 9) & 15].0;
        let w14 = w[(idx + 14) & 15].0;
        let kr = K4[r].0;
        let mut nv = [0u32; 4];
        let mut nvk = [0u32; 4];
        for i in 0..4 {
            let x0 = w1[i];
            let s0 = ((x0 >> 7) ^ (x0 >> 18) ^ (x0 >> 3)) ^ ((x0 << 25) ^ (x0 << 14));
            let x1 = w14[i];
            let s1 = ((x1 >> 17) ^ (x1 >> 19) ^ (x1 >> 10)) ^ ((x1 << 15) ^ (x1 << 13));
            let val = w0[i].wrapping_add(s0).wrapping_add(w9[i]).wrapping_add(s1);
            nv[i] = val;
            nvk[i] = val.wrapping_add(kr[i]);
        }
        w[idx] = W4(nv);
        wk[r] = W4(nvk);
    }

    let mut a = state[0].0;
    let mut b = state[1].0;
    let mut c = state[2].0;
    let mut d = state[3].0;
    let mut e = state[4].0;
    let mut f = state[5].0;
    let mut g = state[6].0;
    let mut h = state[7].0;

    macro_rules! vround {
        ($a:ident, $b:ident, $c:ident, $d:ident, $e:ident, $f:ident, $g:ident, $h:ident, $wk:expr) => {{
            let wkr = $wk;
            for i in 0..4 {
                let ev = $e[i];
                let s1 = ((ev >> 6) ^ (ev >> 11) ^ (ev >> 25)) ^ ((ev << 26) ^ (ev << 21) ^ (ev << 7));
                let ch = $g[i] ^ (ev & ($f[i] ^ $g[i]));
                let hw = $h[i].wrapping_add(wkr[i]);
                let t1 = hw.wrapping_add(s1.wrapping_add(ch));
                let av = $a[i];
                let s0 = ((av >> 2) ^ (av >> 13) ^ (av >> 22)) ^ ((av << 30) ^ (av << 19) ^ (av << 10));
                let maj = (av & $b[i]) ^ ($c[i] & (av ^ $b[i]));
                let t2 = s0.wrapping_add(maj);
                $d[i] = $d[i].wrapping_add(t1);
                $h[i] = t1.wrapping_add(t2);
            }
        }};
    }

    for quad in wk.chunks_exact(4) {
        vround!(a, b, c, d, e, f, g, h, quad[0].0);
        vround!(h, a, b, c, d, e, f, g, quad[1].0);
        vround!(g, h, a, b, c, d, e, f, quad[2].0);
        vround!(f, g, h, a, b, c, d, e, quad[3].0);
        let (na, nb, nc, nd, ne, nf, ng, nh) = (e, f, g, h, a, b, c, d);
        a = na;
        b = nb;
        c = nc;
        d = nd;
        e = ne;
        f = nf;
        g = ng;
        h = nh;
    }

    let finals = [a, b, c, d, e, f, g, h];
    for j in 0..8 {
        for i in 0..4 {
            state[j].0[i] = state[j].0[i].wrapping_add(finals[j][i]);
        }
    }
}

#[derive(Clone, Copy)]
struct LaneJob {
    msg_idx: usize,
    offset: usize,
    /// `0` = reading data / first pad block; `1` = emit final zero+length pad block.
    pad_stage: u8,
}

fn finish_scalar_lane(state: &[W4; 8], lane: usize, data: &[u8], job: LaneJob) -> [u8; 32] {
    let mut h = [
        state[0].0[lane],
        state[1].0[lane],
        state[2].0[lane],
        state[3].0[lane],
        state[4].0[lane],
        state[5].0[lane],
        state[6].0[lane],
        state[7].0[lane],
    ];
    let len = data.len();
    let bits = (len as u64).wrapping_mul(8).to_be_bytes();
    if job.pad_stage == 0 {
        let remaining = data.get(job.offset..).unwrap_or(&[]);
        let full = remaining.len() & !63;
        if full > 0 {
            compress_v4(&mut h, &remaining[..full]);
        }
        let tail = &remaining[full..];
        let mut pad = [0u8; 128];
        pad[..tail.len()].copy_from_slice(tail);
        pad[tail.len()] = 0x80;
        let pad_len = if tail.len() <= 55 { 64 } else { 128 };
        pad[pad_len - 8..pad_len].copy_from_slice(&bits);
        compress_v4(&mut h, &pad[..pad_len]);
    } else {
        let mut pad2 = [0u8; 64];
        pad2[56..64].copy_from_slice(&bits);
        compress_v4(&mut h, &pad2);
    }

    let mut out = [0u8; 32];
    for (i, chunk) in out.chunks_exact_mut(4).enumerate() {
        chunk.copy_from_slice(&h[i].to_be_bytes());
    }
    out
}

#[inline]
fn write_be_words(block: &[u8; 64], w: &mut [W4; 16], lane: usize) {
    for (slot, chunk) in w.iter_mut().zip(block.chunks_exact(4)) {
        slot.0[lane] = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
    }
}

/// Loads the next 64-byte block for `job` directly into lane `lane` of `w[0..16]`.
/// Returns `true` if this is the final block of the message.
#[inline(always)]
fn fill_lane_block(data: &[u8], job: &mut LaneJob, w: &mut [W4; 16], lane: usize) -> bool {
    let len = data.len();
    if job.pad_stage == 0 {
        if let Some(chunk) = data.get(job.offset..job.offset + 64) {
            for (slot, b) in w.iter_mut().zip(chunk.chunks_exact(4)) {
                slot.0[lane] = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
            }
            job.offset += 64;
            return false;
        }
        let rem = len.saturating_sub(job.offset);
        let mut block = [0u8; 64];
        if let (Some(dst), Some(src)) = (block.get_mut(..rem), data.get(job.offset..len)) {
            dst.copy_from_slice(src);
        }
        if let Some(slot) = block.get_mut(rem) {
            *slot = 0x80;
        }
        if rem <= 55 {
            let bits = (len as u64).wrapping_mul(8).to_be_bytes();
            block[56..64].copy_from_slice(&bits);
            write_be_words(&block, w, lane);
            return true;
        }
        job.pad_stage = 1;
        write_be_words(&block, w, lane);
        false
    } else {
        for slot in w.iter_mut().take(14) {
            slot.0[lane] = 0;
        }
        let bits = (len as u64).wrapping_mul(8);
        w[14].0[lane] = (bits >> 32) as u32;
        w[15].0[lane] = bits as u32;
        true
    }
}

#[inline]
fn extract_raw_digest(state: &[W4; 8], lane: usize) -> [u8; 32] {
    let mut bytes = [0u8; 32];
    for (i, chunk) in bytes.chunks_exact_mut(4).enumerate() {
        chunk.copy_from_slice(&state[i].0[lane].to_be_bytes());
    }
    bytes
}

#[inline]
fn reset_lane(state: &mut [W4; 8], lane: usize) {
    for i in 0..8 {
        state[i].0[lane] = IV[i];
    }
}

/// Computes raw 32-byte FIPS 180-4 SHA-256 digests for every slice in `slices`, storing results
/// into `out` at the matching indices (`min(slices.len(), out.len())`). Runs up to 4 messages
/// concurrently using LPT lane scheduling and scalar `compress_v4` tail handoff.
pub(crate) fn digest_batch(slices: &[&[u8]], out: &mut [[u8; 32]]) {
    let count = slices.len().min(out.len());
    if count == 0 {
        return;
    }
    if count == 1 {
        if let (Some(&msg), Some(slot)) = (slices.first(), out.first_mut()) {
            *slot = sha256_bytes(msg);
        }
        return;
    }

    let mut order = [0u8; 64];
    let use_lpt = count <= 64;
    if use_lpt {
        for (i, slot) in order.iter_mut().take(count).enumerate() {
            *slot = i as u8;
        }
        for i in 1..count {
            let idx = order[i];
            let len = slices[usize::from(idx)].len();
            let mut j = i;
            while j > 0 && slices[usize::from(order[j - 1])].len() < len {
                order[j] = order[j - 1];
                j -= 1;
            }
            order[j] = idx;
        }
    }

    let mut state: [W4; 8] = [
        W4([IV[0]; 4]),
        W4([IV[1]; 4]),
        W4([IV[2]; 4]),
        W4([IV[3]; 4]),
        W4([IV[4]; 4]),
        W4([IV[5]; 4]),
        W4([IV[6]; 4]),
        W4([IV[7]; 4]),
    ];
    let mut jobs: [Option<LaneJob>; 4] = [None; 4];
    let mut next_pos = 0usize;
    let mut active = 0usize;

    for slot in &mut jobs {
        if next_pos < count {
            let msg_idx = if use_lpt { usize::from(order[next_pos]) } else { next_pos };
            *slot = Some(LaneJob { msg_idx, offset: 0, pad_stage: 0 });
            next_pos += 1;
            active += 1;
        }
    }

    let mut w = [W4([0u32; 4]); 16];
    let mut wk = [W4([0u32; 4]); 64];
    let mut finished = [false; 4];

    while active > 0 {
        if active == 1 && next_pos >= count {
            for (lane, slot) in jobs.iter().enumerate() {
                if let Some(job) = *slot {
                    if let (Some(&msg), Some(dst)) = (slices.get(job.msg_idx), out.get_mut(job.msg_idx)) {
                        *dst = finish_scalar_lane(&state, lane, msg, job);
                    }
                    break;
                }
            }
            break;
        }

        for lane in 0..4 {
            if let Some(job) = jobs[lane].as_mut() {
                if let Some(&msg) = slices.get(job.msg_idx) {
                    finished[lane] = fill_lane_block(msg, job, &mut w, lane);
                }
            } else {
                finished[lane] = false;
            }
        }

        compress4(&mut state, &mut w, &mut wk);

        for lane in 0..4 {
            if finished[lane] {
                if let Some(job) = jobs[lane] {
                    if let Some(dst) = out.get_mut(job.msg_idx) {
                        *dst = extract_raw_digest(&state, lane);
                    }
                }
                if next_pos < count {
                    reset_lane(&mut state, lane);
                    let msg_idx = if use_lpt { usize::from(order[next_pos]) } else { next_pos };
                    jobs[lane] = Some(LaneJob { msg_idx, offset: 0, pad_stage: 0 });
                    next_pos += 1;
                } else {
                    jobs[lane] = None;
                    active -= 1;
                }
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use sha2::{Digest as _, Sha256};

    fn ref_sha256(data: &[u8]) -> [u8; 32] {
        Sha256::digest(data).into()
    }

    #[test]
    fn single_stream_matches_sha2_for_all_boundary_lengths_and_large_inputs() {
        for len in 0..=260usize {
            let msg: Vec<u8> = (0..len).map(|i| ((i * 131 + len * 17 + 7) & 0xff) as u8).collect();
            assert_eq!(sha256_bytes(&msg), ref_sha256(&msg), "len={len}");
        }
        for len in [511usize, 512, 513, 1024, 2442, 4096, 5329, 8193] {
            let msg: Vec<u8> = (0..len).map(|i| ((i * 73 + 29) & 0xff) as u8).collect();
            assert_eq!(sha256_bytes(&msg), ref_sha256(&msg), "len={len}");
        }
    }

    #[test]
    fn fips_180_4_vectors_single_and_batch() {
        let inputs: [&[u8]; 4] = [
            b"",
            b"abc",
            b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq",
            b"abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmnoijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu",
        ];
        let expected_hex = [
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1",
            "cf5b16a778af8380036ce59e7b0492370b249b11e8f07a51afac45037afee9d1",
        ];
        let to_hex = |b: [u8; 32]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();

        let mut batch_out = [[0u8; 32]; 4];
        digest_batch(&inputs, &mut batch_out);
        for i in 0..4 {
            assert_eq!(to_hex(sha256_bytes(inputs[i])), expected_hex[i], "single[{i}]");
            assert_eq!(to_hex(batch_out[i]), expected_hex[i], "batch[{i}]");
        }
    }

    /// D-062 rule 2 for the batch path (the one `fid-pkg` verification uses): every length
    /// 0..=260 in every lane position, for batch sizes 2 to 5, with neighbours of other lengths.
    #[test]
    fn digest_batch_matches_sha2_for_every_length_in_every_lane() {
        let msg = |len: usize, salt: usize| -> Vec<u8> {
            (0..len).map(|i| ((i * 131 + len * 17 + salt) & 0xff) as u8).collect()
        };
        for batch in 2usize..=5 {
            for lane in 0..batch {
                for len in 0..=260usize {
                    let msgs: Vec<Vec<u8>> = (0..batch)
                        .map(|k| if k == lane { msg(len, 7) } else { msg((len * 7 + k * 61) % 300, k + 11) })
                        .collect();
                    let refs: Vec<&[u8]> = msgs.iter().map(Vec::as_slice).collect();
                    let mut out = vec![[0u8; 32]; batch];
                    digest_batch(&refs, &mut out);
                    for (k, m) in msgs.iter().enumerate() {
                        assert_eq!(out[k], ref_sha256(m), "batch={batch} lane={lane} len={len} k={k}");
                    }
                }
            }
        }
    }

    #[test]
    fn digest_batch_matches_sha2_across_sizes_orders_and_tail_handoffs() {
        let lengths =
            [0usize, 1, 2, 3, 54, 55, 56, 57, 63, 64, 65, 119, 120, 127, 128, 129, 511, 1024, 2442, 4096, 8193];
        let msgs: Vec<Vec<u8>> = lengths
            .iter()
            .enumerate()
            .map(|(k, &len)| (0..len).map(|i| ((i * 131 + k * 37 + 17) & 0xff) as u8).collect())
            .collect();
        let expected: Vec<[u8; 32]> = msgs.iter().map(|m| ref_sha256(m)).collect();

        let mut empty_out: [[u8; 32]; 0] = [];
        digest_batch(&[], &mut empty_out);

        for batch_len in 1..=msgs.len() {
            let refs: Vec<&[u8]> = msgs[..batch_len].iter().map(Vec::as_slice).collect();
            let mut got = vec![[0u8; 32]; batch_len];
            digest_batch(&refs, &mut got);
            assert_eq!(got, expected[..batch_len], "batch_len={batch_len}");
        }

        // Scalar tail handoff when surviving lane is in pad_stage == 1 (56..=63) and multi-block.
        let short = b"x";
        for tail_len in 55..=140usize {
            let tail: Vec<u8> = (0..tail_len).map(|i| ((i * 73 + 19) & 0xff) as u8).collect();
            let inputs: [&[u8]; 2] = [short, &tail];
            let mut raw = [[0u8; 32]; 2];
            digest_batch(&inputs, &mut raw);
            assert_eq!(raw[0], ref_sha256(short), "short tail_len={tail_len}");
            assert_eq!(raw[1], ref_sha256(&tail), "tail_len={tail_len}");
        }

        // Batch > 64 entries (non-LPT path).
        let big: Vec<Vec<u8>> =
            (0..75usize).map(|k| (0..(k * 17)).map(|i| ((i + k * 29) & 0xff) as u8).collect()).collect();
        let refs: Vec<&[u8]> = big.iter().map(Vec::as_slice).collect();
        let mut raw = vec![[0u8; 32]; big.len()];
        digest_batch(&refs, &mut raw);
        for (i, m) in big.iter().enumerate() {
            assert_eq!(raw[i], ref_sha256(m), "large batch idx={i}");
        }
    }

    /// D-062 rule 2 for the streaming hasher: every length 0..=260 and larger sizes across
    /// all boundary chunk sizes, plus interleaved empty updates and FIPS 180-4 vectors.
    #[test]
    fn streaming_hasher_matches_sha2_across_all_lengths_and_chunk_sizes() {
        let chunk_sizes = [1usize, 2, 3, 7, 13, 31, 63, 64, 65, 127, 128, 1024, 4096];

        for len in 0..=260usize {
            let msg: Vec<u8> = (0..len).map(|i| ((i * 131 + len * 17 + 7) & 0xff) as u8).collect();
            let expected = ref_sha256(&msg);
            for &chunk in &chunk_sizes {
                let mut h = Sha256Hasher::new();
                h.update(&[]);
                for part in msg.chunks(chunk) {
                    h.update(part);
                    h.update(&[]);
                }
                assert_eq!(h.finalize_bytes(), expected, "len={len} chunk={chunk}");
            }
        }

        for len in [511usize, 512, 513, 1024, 2442, 4096, 5329, 8193, 65536, 131073] {
            let msg: Vec<u8> = (0..len).map(|i| ((i * 73 + 29) & 0xff) as u8).collect();
            let expected = ref_sha256(&msg);
            for &chunk in &[1usize, 7, 63, 64, 65, 1024, 4096] {
                let mut h = Sha256Hasher::default();
                for part in msg.chunks(chunk) {
                    h.update(part);
                }
                assert_eq!(h.finalize().0, expected, "large len={len} chunk={chunk}");
            }
        }

        // Uneven chunking hitting partial-buffer completion, aligned multi-block, and remainder.
        let pattern_msg: Vec<u8> = (0..400usize).map(|i| ((i * 43 + 11) & 0xff) as u8).collect();
        let mut h = Sha256Hasher::new();
        let splits = [0usize, 1, 0, 62, 1, 64, 130, 5, 0, 137];
        let mut off = 0usize;
        for sz in splits {
            h.update(&pattern_msg[off..off + sz]);
            off += sz;
        }
        assert_eq!(off, pattern_msg.len());
        let cloned = h.clone();
        assert!(format!("{cloned:?}").contains("total_len: 400"));
        assert_eq!(h.finalize_bytes(), ref_sha256(&pattern_msg));
        assert_eq!(cloned.finalize_bytes(), ref_sha256(&pattern_msg));

        // FIPS 180-4 standard test vectors.
        let vectors: [(&[u8], &str); 4] = [
            (b"", "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"),
            (b"abc", "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"),
            (
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq",
                "sha256:248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1",
            ),
            (
                b"abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmnoijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu",
                "sha256:cf5b16a778af8380036ce59e7b0492370b249b11e8f07a51afac45037afee9d1",
            ),
        ];
        for (input, expected) in vectors {
            let mut h = Sha256Hasher::new();
            for &b in input {
                h.update(&[b]);
            }
            assert_eq!(h.finalize().to_string(), expected);
        }
    }
}
