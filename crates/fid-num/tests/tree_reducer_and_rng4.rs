//! Bit-exact multi-core `TreeReducer` (`BlockAcc` + `reduce_tree`) and 4-wide Philox4x32-10
//! (`block_4` / `fill_u64` / `fill_uniform_f64`) parity tests.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_num::{red, rng};

fn parallel_reduce_sum(xs: &[f64], threads: usize) -> f64 {
    if xs.is_empty() {
        return red::reduce_tree(&[]).unwrap();
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = threads;
        let blocks: Vec<red::BlockAcc> = xs.chunks(red::BLOCK).map(|c| red::reduce_block_slice(c).unwrap()).collect();
        red::reduce_tree(&blocks).unwrap()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let n_blocks = xs.len().div_ceil(red::BLOCK);
        let mut accs: Vec<Option<red::BlockAcc>> = vec![None; n_blocks];
        let per = n_blocks.div_ceil(threads);
        std::thread::scope(|scope| {
            let mut rest = accs.as_mut_slice();
            for t in 0..threads {
                let start_b = t * per;
                if start_b >= n_blocks {
                    break;
                }
                let take = (n_blocks - start_b).min(per);
                let (slot_chunk, tail) = rest.split_at_mut(take);
                rest = tail;
                scope.spawn(move || {
                    for (offset, slot) in slot_chunk.iter_mut().enumerate() {
                        let b = start_b + offset;
                        let lo = b * red::BLOCK;
                        let hi = (lo + red::BLOCK).min(xs.len());
                        *slot = Some(red::reduce_block_slice(&xs[lo..hi]).unwrap());
                    }
                });
            }
        });
        let blocks: Vec<red::BlockAcc> = accs.into_iter().map(|a| a.unwrap()).collect();
        red::reduce_tree(&blocks).unwrap()
    }
}

fn parallel_reduce_dot(a: &[f64], b: &[f64], threads: usize) -> f64 {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = threads;
        let blocks: Vec<red::BlockAcc> = a
            .chunks(red::BLOCK)
            .zip(b.chunks(red::BLOCK))
            .map(|(ac, bc)| red::reduce_block_dot(ac, bc).unwrap())
            .collect();
        red::reduce_tree(&blocks).unwrap()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let n_blocks = a.len().div_ceil(red::BLOCK);
        let mut accs: Vec<Option<red::BlockAcc>> = vec![None; n_blocks];
        let per = n_blocks.div_ceil(threads);
        std::thread::scope(|scope| {
            let mut rest = accs.as_mut_slice();
            for t in 0..threads {
                let start_b = t * per;
                if start_b >= n_blocks {
                    break;
                }
                let take = (n_blocks - start_b).min(per);
                let (slot_chunk, tail) = rest.split_at_mut(take);
                rest = tail;
                scope.spawn(move || {
                    for (offset, slot) in slot_chunk.iter_mut().enumerate() {
                        let blk = start_b + offset;
                        let lo = blk * red::BLOCK;
                        let hi = (lo + red::BLOCK).min(a.len());
                        *slot = Some(red::reduce_block_dot(&a[lo..hi], &b[lo..hi]).unwrap());
                    }
                });
            }
        });
        let blocks: Vec<red::BlockAcc> = accs.into_iter().map(|x| x.unwrap()).collect();
        red::reduce_tree(&blocks).unwrap()
    }
}

#[test]
fn multicore_tree_reducer_is_bit_identical_across_1_2_4_8_threads() {
    // Include lengths spanning 0, partial blocks, odd/even block counts, and 50,000 elements
    // with severe cancellation and extreme scales.
    for len in [0usize, 1, 17, 255, 256, 257, 768, 1024, 1537, 50_000] {
        let mut a = Vec::with_capacity(len);
        let mut b = Vec::with_capacity(len);
        let mut cur = rng::Cursor::new(rng::Address { seed: 0x77EE_1234, stream: len as u64 }, 0);
        for i in 0..len {
            let u = cur.uniform_f64() * 2.0 - 1.0;
            let scale = if i % 13 == 0 {
                1e12
            } else if i % 13 == 1 {
                -1e12
            } else {
                1.0
            };
            a.push(u * scale);
            b.push((cur.uniform_f64() - 0.5) * 3.0);
        }

        let seq_sum = red::sum(&a).unwrap();
        let seq_dot = red::dot(&a, &b).unwrap();
        let seq_sq = red::sum_sq(&a).unwrap();

        #[cfg(not(target_arch = "wasm32"))]
        let thread_counts: &[usize] = &[1, 2, 4, 8];
        #[cfg(target_arch = "wasm32")]
        let thread_counts: &[usize] = &[1];
        for &threads in thread_counts {
            let par_sum = parallel_reduce_sum(&a, threads);
            assert_eq!(par_sum.to_bits(), seq_sum.to_bits(), "len={len} threads={threads} sum diverged");
            if len > 0 {
                let par_dot = parallel_reduce_dot(&a, &b, threads);
                assert_eq!(par_dot.to_bits(), seq_dot.to_bits(), "len={len} threads={threads} dot diverged");
            }
        }

        // Verify reduce_block_sum_sq parity.
        let sq_blocks: Vec<red::BlockAcc> =
            a.chunks(red::BLOCK).map(|c| red::reduce_block_sum_sq(c).unwrap()).collect();
        assert_eq!(red::reduce_tree(&sq_blocks).unwrap().to_bits(), seq_sq.to_bits(), "len={len} sum_sq diverged");
    }

    // All -0.0 must preserve signed -0.0 bit-for-bit.
    let neg_zeros = vec![-0.0_f64; 1025];
    assert_eq!(parallel_reduce_sum(&neg_zeros, 4).to_bits(), red::sum(&neg_zeros).unwrap().to_bits());
    assert_eq!(parallel_reduce_sum(&neg_zeros, 4).to_bits(), (-0.0_f64).to_bits());

    // Overflow during tree combination must remain sticky and return Err(NumError::Infinite).
    // With 4 blocks, `mid = 2` combines `[MAX, MAX]` -> `+Inf` on the left, then combines `+Inf` with `-MAX`.
    let b0 = red::reduce_block_slice(&[f64::MAX]).unwrap();
    let b1 = red::reduce_block_slice(&[f64::MAX]).unwrap();
    let b2 = red::reduce_block_slice(&[-f64::MAX]).unwrap();
    let b3 = red::reduce_block_slice(&[0.0]).unwrap();
    let err = red::reduce_tree(&[b0, b1, b2, b3]).unwrap_err();
    assert!(matches!(err, fid_num::NumError::Infinite { index: None, .. }));
}

#[test]
fn philox_block_4_and_batch_cursor_fill_match_scalar_bit_for_bit() {
    let seed = 0xDEADBEEF_CAFEBABEu64;
    let stream = 0x1234_5678_9ABC_DEF0u64;

    // Test normal indices, u32 boundary rollover, and u64::MAX wrap-around!
    for base in [0u64, 1, 3, 4, (1u64 << 32) - 2, u64::MAX - 2, u64::MAX] {
        let wide = rng::block_4(seed, stream, base);
        for (k, &lane) in wide.iter().enumerate() {
            let scalar = rng::block(seed, stream, base.wrapping_add(k as u64));
            assert_eq!(lane, scalar, "block_4 mismatch at base={base:#x} lane={k}");
        }
    }

    // Verify Cursor::fill_u64 and Cursor::fill_uniform_f64 across unaligned lengths.
    for len in [0usize, 1, 2, 3, 4, 5, 15, 16, 17, 259] {
        let addr = rng::Address { seed, stream: len as u64 };
        let mut c_scalar = rng::Cursor::new(addr, 7);
        let mut c_batch = rng::Cursor::new(addr, 7);
        let expected_u64: Vec<u64> = (0..len).map(|_| c_scalar.next_u64()).collect();
        let mut got_u64 = vec![0u64; len];
        c_batch.fill_u64(&mut got_u64);
        assert_eq!(got_u64, expected_u64);
        assert_eq!(c_batch.index, c_scalar.index);

        let expected_f64: Vec<f64> = (0..len).map(|_| c_scalar.uniform_f64()).collect();
        let mut got_f64 = vec![0.0; len];
        c_batch.fill_uniform_f64(&mut got_f64);
        for (i, (&a, &b)) in got_f64.iter().zip(&expected_f64).enumerate() {
            assert_eq!(a.to_bits(), b.to_bits(), "fill_uniform_f64 mismatch len={len} i={i}");
        }
        assert_eq!(c_batch.index, c_scalar.index);
    }
}
