//! Shared by the tests of the predicates.
#![allow(dead_code, clippy::unwrap_used, clippy::panic)]

use fid_num::pred::{incircle, insphere, orient2d, orient2d_value, orient3d, plane_side, Sign};
use fid_num::NumError;

pub fn hexes(s: &str) -> Vec<f64> {
    s.split_whitespace().map(|w| f64::from_bits(u64::from_str_radix(w, 16).unwrap())).collect()
}

/// The predicate called `name` of flat coordinates.
pub fn call(name: &str, x: &[f64]) -> Result<Sign, NumError> {
    let p = |k: usize| [x[2 * k], x[2 * k + 1]];
    let q = |k: usize| [x[3 * k], x[3 * k + 1], x[3 * k + 2]];
    match name {
        "orient2d" => orient2d(p(0), p(1), p(2)),
        "orient2d_value" => orient2d_value(p(0), p(1), p(2)).map(|x| sign(i8::from(x > 0.0) - i8::from(x < 0.0))),
        "orient3d" => orient3d(q(0), q(1), q(2), q(3)),
        "plane_side" => plane_side(q(0), q(1), q(2)),
        "incircle" => incircle(p(0), p(1), p(2), p(3)),
        "insphere" => insphere(q(0), q(1), q(2), q(3), q(4)),
        _ => panic!("{name}"),
    }
}

pub fn sign(s: i8) -> Sign {
    match s {
        -1 => Sign::Neg,
        0 => Sign::Zero,
        _ => Sign::Pos,
    }
}

/// `(name, coordinates, answer)` of the lines of a fixture.
pub fn cases(text: &str) -> Vec<(&str, Vec<f64>, &str)> {
    text.lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| {
            let (left, want) = l.split_once(" = ").unwrap();
            let (name, x) = left.split_once(' ').unwrap();
            (name, hexes(x), want)
        })
        .collect()
}

/// Every permutation of `0..n` with its parity, by Heap's algorithm.
pub fn permutations(n: usize) -> Vec<(Vec<usize>, bool)> {
    let (mut p, mut c, mut odd): (Vec<usize>, _, _) = ((0..n).collect(), vec![0; n], false);
    let mut out = vec![(p.clone(), odd)];
    let mut i = 0;
    while i < n {
        if c[i] < i {
            p.swap(if i % 2 == 0 { 0 } else { c[i] }, i);
            odd = !odd;
            out.push((p.clone(), odd));
            c[i] += 1;
            i = 0;
        } else {
            c[i] = 0;
            i += 1;
        }
    }
    out
}

/// The sign changes with every exchange of two points, and `-0.0` is `0.0`.
pub fn is_antisymmetric(name: &str, x: &[f64], dim: usize) {
    let base = call(name, x).unwrap();
    for (p, odd) in permutations(x.len() / dim) {
        let y: Vec<f64> = p.iter().flat_map(|k| x[k * dim..(k + 1) * dim].to_vec()).collect();
        assert_eq!(call(name, &y).unwrap(), if odd { base.negate() } else { base }, "{name} {x:?} {p:?}");
    }
    let y: Vec<f64> = x.iter().map(|v| if *v == 0.0 { -*v } else { *v }).collect();
    assert_eq!(call(name, &y).unwrap(), base, "{name} {x:?}");
}

/// NaN and infinities at every place are refused with the first of them.
pub fn refuses_what_is_not_finite(name: &str, n: usize) {
    let signalling = f64::from_bits(0x7ff0_0000_0000_0001);
    for i in 0..n {
        for bad in [f64::NAN, signalling, f64::INFINITY, f64::NEG_INFINITY] {
            let mut x: Vec<f64> = (0..n).map(|k| k as f64).collect();
            x[i] = bad;
            // A later one of the other kind is not the one that is named.
            if let Some(last) = x.get_mut(i + 1..).and_then(|x| x.last_mut()) {
                *last = if bad.is_nan() { f64::INFINITY } else { f64::NAN };
            }
            let e = call(name, &x).unwrap_err();
            let right = match e {
                NumError::NotANumber { index, .. } => bad.is_nan() && index == Some(i),
                NumError::Infinite { index, .. } => !bad.is_nan() && index == Some(i),
                _ => false,
            };
            assert!(right, "{name} {i} {bad}: {e:?}");
        }
    }
}
