//! Batch FIPS 180-4 SHA-256 wrapper delegating to `fid_canon::digest_batch` (safe
//! `#![forbid(unsafe_code)]` 4-wide balanced-tree SSE2 + `sha256_v4` scalar tail).

use fid_types::Digest;

/// Computes raw 32-byte SHA-256 digests for every slice in `inputs`, storing results into `out`
/// at the matching indices without ASCII hex formatting.
pub(crate) fn hash_batch_raw(inputs: &[&[u8]], out: &mut [[u8; 32]]) {
    fid_canon::digest_batch(inputs, out);
}

/// Computes SHA-256 digests for every slice in `inputs`, storing results into `out` at the
/// matching indices (`out.len() == inputs.len()`). Runs up to 4 messages concurrently using
/// LPT lane scheduling and scalar tail handoff.
pub(crate) fn hash_batch(inputs: &[&[u8]], out: &mut [Digest]) {
    let count = inputs.len().min(out.len());
    if count == 0 {
        return;
    }
    if count <= 64 {
        let mut raw = [[0u8; 32]; 64];
        fid_canon::digest_batch(&inputs[..count], &mut raw[..count]);
        for (dst, &r) in out[..count].iter_mut().zip(&raw[..count]) {
            *dst = Digest::from_bytes(r);
        }
    } else {
        let mut raw = vec![[0u8; 32]; count];
        fid_canon::digest_batch(&inputs[..count], &mut raw);
        for (dst, r) in out[..count].iter_mut().zip(raw) {
            *dst = Digest::from_bytes(r);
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
