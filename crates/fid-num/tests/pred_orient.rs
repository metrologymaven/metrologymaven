//! AC-1 to AC-5 of spec node KRN.NUM.PRED.ORIENT, against `fixtures/num/make_pred_fixtures.py` (exact
//! rational arithmetic, by cofactors).
#![allow(clippy::unwrap_used, clippy::panic)]

mod pred_common;

use fid_num::pred::*;
use fid_num::NumError;
use pred_common::*;

const FIXTURE: &str = include_str!("../../../fixtures/num/pred-orient-v1/cases.txt");

/// AC-1, AC-3 and AC-4: the exact sign of every case, those of the leaf and the seeded ones.
#[test]
fn signs_are_exact() {
    let mut n = 0;
    for (name, x, want) in cases(FIXTURE).into_iter().filter(|c| c.0 != "orient2d_value") {
        assert_eq!(call(name, &x).unwrap(), sign(want.parse().unwrap()), "{name} {x:?}");
        n += 1;
    }
    assert!(n > 1500);
    let low = [[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, -1.0]];
    assert_eq!(orient3d(low[0], low[1], low[2], low[3]), Ok(Sign::Pos));
}

/// AC-2: eight digits of the determinant, its sign always, and a refusal beyond the largest number.
#[test]
fn values_have_the_sign_and_eight_digits() {
    let mut n = [0; 2];
    for (name, x, want) in cases(FIXTURE).into_iter().filter(|c| c.0 == "orient2d_value") {
        let (a, b, c) = ([x[0], x[1]], [x[2], x[3]], [x[4], x[5]]);
        let got = orient2d_value(a, b, c);
        if want == "inf" {
            assert_eq!(got, Err(NumError::Infinite { op: "pred.orient2d_value", index: None }), "{x:?}");
            n[0] += 1;
            continue;
        }
        let (got, want) = (got.unwrap(), hexes(want)[0]);
        assert!(got.is_finite() && call(name, &x) == call("orient2d", &x), "{x:?}: {got:e}");
        assert_eq!(got == 0.0, want == 0.0, "{x:?}");
        if want.is_normal() {
            assert!((got / want - 1.0).abs() <= 1e-8, "{x:?}: {got:e} {want:e}");
        }
        n[1] += 1;
    }
    assert!(n[0] >= 2 && n[1] > 450, "{n:?}");
}

/// AC-5: every order of the points, both zeros, and what is not finite.
#[test]
fn orders_zeros_and_refusals() {
    for (k, (name, x, _)) in cases(FIXTURE).into_iter().enumerate() {
        match name {
            "orient2d" => is_antisymmetric(name, &x, 2),
            "orient3d" if k % 4 == 0 || k < 40 => is_antisymmetric(name, &x, 3),
            _ => {}
        }
    }
    for (name, n) in [("orient2d", 6), ("orient2d_value", 6), ("orient3d", 12), ("plane_side", 9)] {
        refuses_what_is_not_finite(name, n);
    }
}

/// The bounds, bit for bit, and `Sign`.
#[test]
fn constants() {
    for (x, bits) in [
        (RESULT_ERRBOUND, 0x3cb8000000000002_u64),
        (CCW_ERRBOUND_A, 0x3cb8000000000004),
        (CCW_ERRBOUND_B, 0x3cb0000000000003),
        (CCW_ERRBOUND_C, 0x3982000000000004),
        (O3D_ERRBOUND_A, 0x3ccc000000000007),
        (O3D_ERRBOUND_B, 0x3cb8000000000007),
        (O3D_ERRBOUND_C, 0x399a000000000009),
        (PLANE_SIDE_ERRBOUND_A, 0x3cc0000000000004),
    ] {
        assert_eq!(x.to_bits(), bits);
    }
    assert_eq!([Sign::Neg, Sign::Zero, Sign::Pos].map(Sign::as_i8), [-1, 0, 1]);
    assert_eq!([Sign::Neg, Sign::Zero, Sign::Pos].map(Sign::negate), [Sign::Pos, Sign::Zero, Sign::Neg]);
}
