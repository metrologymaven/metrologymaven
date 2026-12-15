//! REQ-TRUST.VERIFY.CLI-004, in-tree part: changed packages never make the program panic or
//! hang, and none passes. CI runs the cargo-fuzz target `fuzz/fuzz_targets/verify.rs` on the same
//! check for 10 minutes.
//!
//! `VERIFY_FUZZ_RUNS` sets the number of inputs (default 1000).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{check, signed_members, SIGNED};
use std::time::{Duration, Instant};

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % n.max(1) as u64).unwrap()
    }
}

const PIECES: [&[u8]; 12] = [
    b"\"",
    b"{",
    b"]",
    b",",
    b"null",
    b"-1",
    b"1e999",
    b"\\u202e",
    b"\xff",
    b"\n",
    b"{\"a\":[[[[[[[[[[",
    b"18446744073709551616",
];

fn mutate(rng: &mut Rng, seed: &[u8]) -> Vec<u8> {
    let mut v = seed.to_vec();
    for _ in 0..=rng.below(3) {
        let at = rng.below(v.len());
        let end = (at + 1 + rng.below(60)).min(v.len());
        match rng.below(5) {
            0 if !v.is_empty() => v[at] ^= 1 << rng.below(8),
            1 => drop(v.drain(at..end)),
            2 => {
                let copy = v[at..end].to_vec();
                let to = rng.below(v.len());
                v.splice(to..to, copy);
            }
            3 => v.truncate(at),
            _ => drop(v.splice(at..at, PIECES[rng.below(PIECES.len())].iter().copied())),
        }
    }
    v
}

#[test]
fn ac5_changed_packages_never_panic_hang_or_pass() {
    let runs: usize = std::env::var("VERIFY_FUZZ_RUNS").ok().and_then(|s| s.parse().ok()).unwrap_or(1000);
    let base = signed_members();
    let mut rng = Rng(0x2545_F491_4F6C_DD1D);
    check(SIGNED, &base);
    check(b"", &base);
    for i in 0..runs {
        let which = rng.below(base.members.len() + 1);
        let input = match base.members.get(which) {
            Some(m) => [&[u8::try_from(which).unwrap()], mutate(&mut rng, &m.body).as_slice()].concat(),
            None => mutate(&mut rng, SIGNED),
        };
        let started = Instant::now();
        check(&input, &base);
        assert!(started.elapsed() < Duration::from_secs(5), "input {i}: {:?}", started.elapsed());
    }
}
