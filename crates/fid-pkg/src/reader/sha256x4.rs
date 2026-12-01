//! Pure-Rust, safe (`#![forbid(unsafe_code)]`) 4-wide multi-buffer FIPS 180-4 SHA-256.
//!
//! Computes SHA-256 digests of up to 4 independent byte slices in parallel using 16-byte
//! aligned `[u32; 4]` lanes with grouped shifts so LLVM auto-vectorizes the compression
//! core into 128-bit SIMD (SSE2 / NEON) with zero `unsafe`, zero `std::arch`, and zero
//! scalar rotate spilling.

use fid_types::Digest;
use sha2::Digest as _;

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

/// Compresses one 64-byte block (already transposed into `w[0..16]`) across all 4 lanes in-place.
/// Reuses caller-owned `wk: &mut [W4; 64]` so every block call has zero `memset`, zero `memcpy`,
/// zero XMM spills in the compression loop, and compact uOp-cache-resident loops.
#[inline(never)]
fn compress4(state: &mut [W4; 8], w: &mut [W4; 16], wk: &mut [W4; 64]) {
    // Phase 1: expand schedule in-place over rolling `w[0..16]` and pre-add `K4[r]`.
    // `state` is not yet live in XMM registers, so schedule expansion needs only ~6 XMM regs.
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

    // Phase 2: compact 4-round-unrolled compression over `&*wk` (8 state regs + 5 temps <= 16 XMM).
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
                let t1 = $h[i].wrapping_add(s1).wrapping_add(ch).wrapping_add(wkr[i]);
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

/// Scalar 8-round-unrolled SHA-256 block compression using hardware `rotate_right` for the
/// `active == 1` tail handoff (higher IPC than 4-wide SSE2 shifts when only one lane remains).
#[inline(never)]
fn compress_scalar(state: &mut [u32; 8], block: &[u8]) {
    let mut w = [0u32; 16];
    for (slot, chunk) in w.iter_mut().zip(block.chunks_exact(4)) {
        *slot = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
    }

    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;

    macro_rules! round {
        ($a:ident, $b:ident, $c:ident, $d:ident, $e:ident, $f:ident, $g:ident, $h:ident, $wk:expr) => {{
            let s1 = $e.rotate_right(6) ^ $e.rotate_right(11) ^ $e.rotate_right(25);
            let ch = $g ^ ($e & ($f ^ $g));
            let t1 = $h.wrapping_add(s1).wrapping_add(ch).wrapping_add($wk);
            let s0 = $a.rotate_right(2) ^ $a.rotate_right(13) ^ $a.rotate_right(22);
            let maj = ($a & $b) ^ ($c & ($a ^ $b));
            $d = $d.wrapping_add(t1);
            $h = t1.wrapping_add(s0.wrapping_add(maj));
        }};
    }

    macro_rules! expand {
        ($idx:expr) => {{
            let x0 = w[($idx + 1) & 15];
            let s0 = x0.rotate_right(7) ^ x0.rotate_right(18) ^ (x0 >> 3);
            let x1 = w[($idx + 14) & 15];
            let s1 = x1.rotate_right(17) ^ x1.rotate_right(19) ^ (x1 >> 10);
            let nv = w[$idx].wrapping_add(s0).wrapping_add(w[($idx + 9) & 15]).wrapping_add(s1);
            w[$idx] = nv;
            nv
        }};
    }

    // Rounds 0..16 (2 x 8 unrolled).
    for half in 0..2 {
        let base = half * 8;
        round!(a, b, c, d, e, f, g, h, w[base].wrapping_add(K[base]));
        round!(h, a, b, c, d, e, f, g, w[base + 1].wrapping_add(K[base + 1]));
        round!(g, h, a, b, c, d, e, f, w[base + 2].wrapping_add(K[base + 2]));
        round!(f, g, h, a, b, c, d, e, w[base + 3].wrapping_add(K[base + 3]));
        round!(e, f, g, h, a, b, c, d, w[base + 4].wrapping_add(K[base + 4]));
        round!(d, e, f, g, h, a, b, c, w[base + 5].wrapping_add(K[base + 5]));
        round!(c, d, e, f, g, h, a, b, w[base + 6].wrapping_add(K[base + 6]));
        round!(b, c, d, e, f, g, h, a, w[base + 7].wrapping_add(K[base + 7]));
    }

    // Rounds 16..64 (6 x 8 unrolled with rolling 16-word schedule).
    for step in 0..6 {
        let base = 16 + step * 8;
        let idx = (step & 1) * 8;
        let w0 = expand!(idx);
        round!(a, b, c, d, e, f, g, h, w0.wrapping_add(K[base]));
        let w1 = expand!(idx + 1);
        round!(h, a, b, c, d, e, f, g, w1.wrapping_add(K[base + 1]));
        let w2 = expand!(idx + 2);
        round!(g, h, a, b, c, d, e, f, w2.wrapping_add(K[base + 2]));
        let w3 = expand!(idx + 3);
        round!(f, g, h, a, b, c, d, e, w3.wrapping_add(K[base + 3]));
        let w4 = expand!(idx + 4);
        round!(e, f, g, h, a, b, c, d, w4.wrapping_add(K[base + 4]));
        let w5 = expand!(idx + 5);
        round!(d, e, f, g, h, a, b, c, w5.wrapping_add(K[base + 5]));
        let w6 = expand!(idx + 6);
        round!(c, d, e, f, g, h, a, b, w6.wrapping_add(K[base + 6]));
        let w7 = expand!(idx + 7);
        round!(b, c, d, e, f, g, h, a, w7.wrapping_add(K[base + 7]));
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

fn finish_scalar_lane(state: &[W4; 8], lane: usize, data: &[u8], mut job: LaneJob) -> [u8; 32] {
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
        while let Some(chunk) = data.get(job.offset..job.offset + 64) {
            compress_scalar(&mut h, chunk);
            job.offset += 64;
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
            block[56..64].copy_from_slice(&bits);
            compress_scalar(&mut h, &block);
        } else {
            compress_scalar(&mut h, &block);
            let mut pad2 = [0u8; 64];
            pad2[56..64].copy_from_slice(&bits);
            compress_scalar(&mut h, &pad2);
        }
    } else {
        let mut pad2 = [0u8; 64];
        pad2[56..64].copy_from_slice(&bits);
        compress_scalar(&mut h, &pad2);
    }

    let mut out = [0u8; 32];
    for (i, chunk) in out.chunks_exact_mut(4).enumerate() {
        chunk.copy_from_slice(&h[i].to_be_bytes());
    }
    out
}

#[derive(Clone, Copy)]
struct LaneJob {
    msg_idx: usize,
    offset: usize,
    /// `0` = reading data / first pad block; `1` = emit final zero+length pad block.
    pad_stage: u8,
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

fn hash_batch_with(inputs: &[&[u8]], count: usize, mut emit: impl FnMut(usize, [u8; 32])) {
    if count == 0 {
        return;
    }
    if count == 1 {
        if let Some(&msg) = inputs.first() {
            let raw: [u8; 32] = sha2::Sha256::digest(msg).into();
            emit(0, raw);
        }
        return;
    }

    // Longest-Processing-Time-first ordering for batches <= 64 packs lanes tightly and exposes
    // a clean single-lane tail for hardware-rotate scalar handoff.
    let mut order = [0u8; 64];
    let use_lpt = count <= 64;
    if use_lpt {
        for (i, slot) in order.iter_mut().take(count).enumerate() {
            *slot = i as u8;
        }
        for i in 1..count {
            let idx = order[i];
            let len = inputs[usize::from(idx)].len();
            let mut j = i;
            while j > 0 && inputs[usize::from(order[j - 1])].len() < len {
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
                    if let Some(&msg) = inputs.get(job.msg_idx) {
                        emit(job.msg_idx, finish_scalar_lane(&state, lane, msg, job));
                    }
                    break;
                }
            }
            break;
        }

        for lane in 0..4 {
            if let Some(job) = jobs[lane].as_mut() {
                if let Some(&msg) = inputs.get(job.msg_idx) {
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
                    emit(job.msg_idx, extract_raw_digest(&state, lane));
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

/// Computes raw 32-byte SHA-256 digests for every slice in `inputs`, storing results into `out`
/// at the matching indices without ASCII hex formatting.
pub(crate) fn hash_batch_raw(inputs: &[&[u8]], out: &mut [[u8; 32]]) {
    let count = inputs.len().min(out.len());
    hash_batch_with(inputs, count, |idx, raw| {
        if let Some(slot) = out.get_mut(idx) {
            *slot = raw;
        }
    });
}

/// Computes SHA-256 digests for every slice in `inputs`, storing results into `out` at the
/// matching indices (`out.len() == inputs.len()`). Runs up to 4 messages concurrently using
/// LPT lane scheduling and scalar tail handoff.
pub(crate) fn hash_batch(inputs: &[&[u8]], out: &mut [Digest]) {
    let count = inputs.len().min(out.len());
    hash_batch_with(inputs, count, |idx, raw| {
        if let Some(slot) = out.get_mut(idx) {
            *slot = Digest::from_bytes(raw);
        }
    });
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::manifest::hash_bytes;

    #[test]
    fn matches_sha2_across_block_boundaries_and_batch_sizes() {
        let lengths =
            [0usize, 1, 2, 3, 54, 55, 56, 57, 63, 64, 65, 119, 120, 127, 128, 129, 511, 1024, 2442, 4096, 8193];
        let msgs: Vec<Vec<u8>> = lengths
            .iter()
            .enumerate()
            .map(|(k, &len)| (0..len).map(|i| ((i * 131 + k * 37 + 17) & 0xff) as u8).collect())
            .collect();
        let expected: Vec<Digest> = msgs.iter().map(|m| hash_bytes(m)).collect();

        for batch_len in 1..=msgs.len() {
            let refs: Vec<&[u8]> = msgs[..batch_len].iter().map(Vec::as_slice).collect();
            let mut got = vec![Digest::from_bytes([0; 32]); batch_len];
            hash_batch(&refs, &mut got);
            assert_eq!(got, expected[..batch_len], "batch_len={batch_len}");
        }

        let rev_refs: Vec<&[u8]> = msgs.iter().rev().map(Vec::as_slice).collect();
        let mut rev_got = vec![Digest::from_bytes([0; 32]); msgs.len()];
        hash_batch(&rev_refs, &mut rev_got);
        let rev_want: Vec<Digest> = expected.iter().rev().copied().collect();
        assert_eq!(rev_got, rev_want);
    }

    #[test]
    fn fips_180_4_vectors() {
        let inputs: [&[u8]; 4] = [
            b"",
            b"abc",
            b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq",
            b"abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmnoijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu",
        ];
        let mut got = [Digest::from_bytes([0; 32]); 4];
        hash_batch(&inputs, &mut got);
        assert_eq!(got[0].hex(), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(got[1].hex(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(got[2].hex(), "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1");
        assert_eq!(got[3].hex(), "cf5b16a778af8380036ce59e7b0492370b249b11e8f07a51afac45037afee9d1");
    }

    #[test]
    fn scalar_tail_handoff_all_pad_stages_and_large_batches() {
        // Specifically trigger active == 1 handoff when the surviving lane is in pad_stage == 1
        // (short msg finishes in 1 block while 56..=63-byte msg enters pad_stage == 1 for block 2)
        // as well as multi-block tails (64..=200 bytes).
        let short = b"x";
        for tail_len in 55..=140usize {
            let tail: Vec<u8> = (0..tail_len).map(|i| ((i * 73 + 19) & 0xff) as u8).collect();
            let inputs: [&[u8]; 2] = [short, &tail];
            let mut raw = [[0u8; 32]; 2];
            hash_batch_raw(&inputs, &mut raw);
            assert_eq!(Digest::from_bytes(raw[0]), hash_bytes(short), "short tail_len={tail_len}");
            assert_eq!(Digest::from_bytes(raw[1]), hash_bytes(&tail), "tail_len={tail_len}");
        }

        // Batch > 64 entries (non-LPT path).
        let msgs: Vec<Vec<u8>> =
            (0..75usize).map(|k| (0..(k * 17)).map(|i| ((i + k * 29) & 0xff) as u8).collect()).collect();
        let refs: Vec<&[u8]> = msgs.iter().map(Vec::as_slice).collect();
        let mut raw = vec![[0u8; 32]; msgs.len()];
        hash_batch_raw(&refs, &mut raw);
        for (i, m) in msgs.iter().enumerate() {
            assert_eq!(Digest::from_bytes(raw[i]), hash_bytes(m), "large batch idx={i}");
        }
    }
}
