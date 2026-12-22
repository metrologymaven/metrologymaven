//! AC-1 to AC-5 of spec node KRN.NUM.PRED.SPHERE, against `fixtures/num/make_pred_fixtures.py` (exact
//! rational arithmetic, by cofactors).
#![allow(clippy::unwrap_used, clippy::panic)]

mod pred_common;

use fid_num::pred::*;
use pred_common::*;

const FIXTURE: &str = include_str!("../../../fixtures/num/pred-sphere-v1/cases.txt");

/// AC-1 and AC-2: the exact sign of every case, those of the leaf and the seeded ones.
#[test]
fn signs_are_exact() {
    let mut n = [0; 3];
    for (name, x, want) in cases(FIXTURE) {
        let want = sign(want.parse().unwrap());
        assert_eq!(call(name, &x).unwrap(), want, "{name} {x:?}");
        n[(want.as_i8() + 1) as usize] += 1;
    }
    assert!(n.iter().all(|n| *n > 80), "{n:?}");
}

/// AC-3: every order of the points and both zeros. AC-4: what is not finite.
#[test]
fn orders_zeros_and_refusals() {
    for (k, (name, x, _)) in cases(FIXTURE).into_iter().enumerate() {
        if name == "incircle" {
            is_antisymmetric(name, &x, 2);
        } else if k % 8 == 0 || k < 25 {
            is_antisymmetric(name, &x, 3);
        }
    }
    refuses_what_is_not_finite("incircle", 8);
    refuses_what_is_not_finite("insphere", 15);
}

/// AC-5.
#[test]
fn constants() {
    for (x, bits) in [
        (ICC_ERRBOUND_A, 0x3cd4000000000006_u64),
        (ICC_ERRBOUND_B, 0x3cc0000000000006),
        (ICC_ERRBOUND_C, 0x39a6000000000009),
        (ISP_ERRBOUND_A, 0x3ce0000000000007),
        (ISP_ERRBOUND_B, 0x3cc4000000000009),
        (ISP_ERRBOUND_C, 0x39b1c0000000000b),
    ] {
        assert_eq!(x.to_bits(), bits);
    }
}
