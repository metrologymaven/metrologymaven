//! Pure-Rust, safe (`#![forbid(unsafe_code)]`) 4-wide multi-buffer FIPS 180-4 SHA-256.
//!
//! Computes SHA-256 digests of up to 4 independent byte slices in parallel using 16-byte
//! aligned `[u32; 4]` lanes with grouped shifts so LLVM auto-vectorizes the compression
//! core into 128-bit SIMD (SSE2 / NEON) with zero `unsafe`, zero `std::arch`, and zero
//! scalar rotate spilling.

use fid_types::Digest;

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

/// Compresses one 64-byte block (already transposed into `w_init[0..16]`) across all 4 lanes.
/// Uses a compact 2-loop structure with pre-added `K4` so the hot round loop stays in the
/// CPU decoded uOp cache and vectorizes cleanly to 128-bit SSE2/NEON without spilling.
#[inline(never)]
fn compress4(state: &mut [W4; 8], w_init: &[W4; 16]) {
    let mut w = [[0u32; 4]; 64];
    let mut wk = [[0u32; 4]; 64];
    for r in 0..16 {
        let wr = w_init[r].0;
        let kr = K4[r].0;
        w[r] = wr;
        for i in 0..4 {
            wk[r][i] = wr[i].wrapping_add(kr[i]);
        }
    }
    for r in 16..64 {
        let w0 = w[r - 16];
        let w1 = w[r - 15];
        let w9 = w[r - 7];
        let w14 = w[r - 2];
        let kr = K4[r].0;
        let mut next = [0u32; 4];
        let mut next_k = [0u32; 4];
        for i in 0..4 {
            let x0 = w1[i];
            let s0 = ((x0 >> 7) ^ (x0 >> 18) ^ (x0 >> 3)) ^ ((x0 << 25) ^ (x0 << 14));
            let x1 = w14[i];
            let s1 = ((x1 >> 17) ^ (x1 >> 19) ^ (x1 >> 10)) ^ ((x1 << 15) ^ (x1 << 13));
            let nv = w0[i].wrapping_add(s0).wrapping_add(w9[i]).wrapping_add(s1);
            next[i] = nv;
            next_k[i] = nv.wrapping_add(kr[i]);
        }
        w[r] = next;
        wk[r] = next_k;
    }

    let mut s = [state[0].0, state[1].0, state[2].0, state[3].0, state[4].0, state[5].0, state[6].0, state[7].0];
    for wkr in wk {
        let mut t1 = [0u32; 4];
        let mut t2 = [0u32; 4];
        for i in 0..4 {
            let ev = s[4][i];
            let s1 = ((ev >> 6) ^ (ev >> 11) ^ (ev >> 25)) ^ ((ev << 26) ^ (ev << 21) ^ (ev << 7));
            let ch = s[6][i] ^ (ev & (s[5][i] ^ s[6][i]));
            t1[i] = s[7][i].wrapping_add(s1).wrapping_add(ch).wrapping_add(wkr[i]);
            let av = s[0][i];
            let s0 = ((av >> 2) ^ (av >> 13) ^ (av >> 22)) ^ ((av << 30) ^ (av << 19) ^ (av << 10));
            let maj = (av & s[1][i]) ^ (s[2][i] & (av ^ s[1][i]));
            t2[i] = s0.wrapping_add(maj);
        }
        s[7] = s[6];
        s[6] = s[5];
        s[5] = s[4];
        for i in 0..4 {
            s[4][i] = s[3][i].wrapping_add(t1[i]);
        }
        s[3] = s[2];
        s[2] = s[1];
        s[1] = s[0];
        for i in 0..4 {
            s[0][i] = t1[i].wrapping_add(t2[i]);
        }
    }

    for j in 0..8 {
        for i in 0..4 {
            state[j].0[i] = state[j].0[i].wrapping_add(s[j][i]);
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

#[inline]
fn write_be_words(block: &[u8; 64], w: &mut [W4; 16], lane: usize) {
    for (slot, chunk) in w.iter_mut().zip(block.chunks_exact(4)) {
        slot.0[lane] = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
    }
}

/// Loads the next 64-byte block for `job` directly into lane `lane` of `w[0..16]`.
/// Returns `true` if this is the final block of the message.
#[inline]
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
fn extract_digest(state: &[W4; 8], lane: usize) -> Digest {
    let mut bytes = [0u8; 32];
    for (i, chunk) in bytes.chunks_exact_mut(4).enumerate() {
        chunk.copy_from_slice(&state[i].0[lane].to_be_bytes());
    }
    Digest::from_bytes(bytes)
}

#[inline]
fn reset_lane(state: &mut [W4; 8], lane: usize) {
    for i in 0..8 {
        state[i].0[lane] = IV[i];
    }
}

/// Computes SHA-256 digests for every slice in `inputs`, storing results into `out` at the
/// matching indices (`out.len() == inputs.len()`). Runs up to 4 messages concurrently using
/// dynamic lane refilling so short and long messages pack tightly across lanes.
pub(crate) fn hash_batch(inputs: &[&[u8]], out: &mut [Digest]) {
    let count = inputs.len().min(out.len());
    if count == 0 {
        return;
    }
    if count == 1 {
        if let (Some(&msg), Some(slot)) = (inputs.first(), out.first_mut()) {
            *slot = crate::manifest::hash_bytes(msg);
        }
        return;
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
    let mut next_msg = 0usize;
    let mut active = 0usize;

    for slot in &mut jobs {
        if next_msg < count {
            *slot = Some(LaneJob { msg_idx: next_msg, offset: 0, pad_stage: 0 });
            next_msg += 1;
            active += 1;
        }
    }

    let mut w = [W4([0u32; 4]); 16];
    let mut finished = [false; 4];

    while active > 0 {
        for lane in 0..4 {
            if let Some(job) = jobs[lane].as_mut() {
                if let Some(&msg) = inputs.get(job.msg_idx) {
                    finished[lane] = fill_lane_block(msg, job, &mut w, lane);
                }
            } else {
                finished[lane] = false;
            }
        }

        compress4(&mut state, &w);

        for lane in 0..4 {
            if finished[lane] {
                if let Some(job) = jobs[lane] {
                    if let Some(slot) = out.get_mut(job.msg_idx) {
                        *slot = extract_digest(&state, lane);
                    }
                }
                if next_msg < count {
                    reset_lane(&mut state, lane);
                    jobs[lane] = Some(LaneJob { msg_idx: next_msg, offset: 0, pad_stage: 0 });
                    next_msg += 1;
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
}
