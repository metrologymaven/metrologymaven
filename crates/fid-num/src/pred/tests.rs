//! AC-1 to AC-5 of KRN.NUM.PRED.EXPAN: what is private to the predicates.

use super::expan::*;
use super::*;

/// Read, not included: the scan of KRN.MAN.MANI.IMPL refuses files outside the crate, and `env!`.
const FIXTURE: &str = "fixtures/num/pred-expan-v1/cases.txt";

/// `2^e` of a normal number.
fn two(e: i32) -> f64 {
    f64::from_bits(((e + 1023) as u64) << 52)
}

fn hexes(s: &str) -> Vec<f64> {
    s.split_whitespace().map(|w| f64::from_bits(u64::from_str_radix(w, 16).unwrap())).collect()
}

/// `+1f p-3` without the blank: an integer in hex times a power of two.
fn number(s: &str) -> Dyadic {
    let zero = Dyadic::from_f64(0.0).unwrap();
    if s == "0" {
        return zero;
    }
    let (m, e) = s[1..].split_once('p').unwrap();
    let mut e: i32 = e.parse().unwrap();
    let mut out = zero;
    let double = Dyadic::from_f64(2.0).unwrap();
    for d in m.chars() {
        for _ in 0..4 {
            out = out.mul(&double).unwrap();
        }
        out = out.add(&Dyadic::from_f64(f64::from(d.to_digit(16).unwrap())).unwrap()).unwrap();
    }
    while e != 0 {
        let step = e.clamp(-1000, 1000);
        out = out.mul(&Dyadic::from_f64(two(step)).unwrap()).unwrap();
        e -= step;
    }
    if s.starts_with('-') {
        out.negated()
    } else {
        out
    }
}

fn same(a: &Dyadic, b: &Dyadic) -> bool {
    a.sub(b).unwrap().sign() == Sign::Zero
}

fn sum(parts: &[f64]) -> Dyadic {
    parts.iter().fold(Dyadic::from_f64(0.0).unwrap(), |s, x| s.add(&Dyadic::from_f64(*x).unwrap()).unwrap())
}

/// The lowest bit of a part is above the highest one of the part before it.
fn apart(parts: &[f64]) -> bool {
    let low = |x: f64| {
        let b = x.to_bits();
        let m = b & ((1 << 52) - 1) | 1 << 52;
        ((b >> 52 & 0x7ff) as i64 - 1075) + i64::from(m.trailing_zeros())
    };
    let high = |x: f64| (x.to_bits() >> 52 & 0x7ff) as i64 - 1023;
    parts.iter().all(|x| x.is_normal()) && parts.windows(2).all(|w| high(w[0]) < low(w[1]))
}

fn expansion<const N: usize>(parts: &[f64]) -> Expansion<N> {
    let mut down = parts.to_vec();
    down.reverse();
    Expansion::of(&down).unwrap()
}

#[test]
fn the_fixture() {
    let mut seen = std::collections::BTreeMap::new();
    let text = std::fs::read_to_string(format!("{}/{FIXTURE}", fid_testkit::WORKSPACE_ROOT)).unwrap();
    for line in text.lines().filter(|l| !l.starts_with('#')) {
        let (op, rest) = line.split_once(' ').unwrap();
        *seen.entry(op).or_insert(0) += 1;
        let (left, want) = rest.split_once(" = ").unwrap_or((rest, ""));
        let (e, f) = left.split_once(" ; ").unwrap_or((left, ""));
        match op {
            "sum" | "diff" | "product" => {
                let v = hexes(rest);
                let (a, b) = (v[0], v[1]);
                let got = match op {
                    "sum" => two_sum(a, b),
                    "diff" => two_diff(a, b),
                    _ => two_product(a, b).unwrap(),
                };
                assert_eq!((got.0.to_bits(), got.1 + 0.0), (v[2].to_bits(), v[3]), "{line}");
                if op == "sum" {
                    let (a, b) = if a.abs() < b.abs() { (b, a) } else { (a, b) };
                    assert_eq!(fast_two_sum(a, b), got, "{line}");
                }
            }
            "split" => {
                let (x, word) = rest.split_once(' ').unwrap();
                let x = hexes(x)[0];
                let got = split(x);
                if word == "refused" {
                    assert_eq!(got, Err(NumError::Infinite { op: "split", index: None }), "{line}");
                    continue;
                }
                let (hi, lo) = got.unwrap();
                assert!(hi.is_finite() && lo.is_finite() && same(&sum(&[hi, lo]), &sum(&[x])), "{line}");
                let bits = |x: f64| if x == 0.0 { 0 } else { 53 - x.to_bits().trailing_zeros().min(52) };
                assert!(bits(hi) <= 26 && bits(lo) <= 26, "{line}: {hi:e} {lo:e}");
            }
            "grow" | "scale" | "add" | "compress" | "sum-compress" => {
                let (e, f) = (hexes(e), hexes(f));
                let e8 = expansion::<16>(&e);
                let got: Vec<f64> = match op {
                    "grow" => e8.grow_expansion(f[0]).unwrap().parts().to_vec(),
                    "scale" => e8.scale_expansion_zeroelim::<16>(f[0]).unwrap().parts().to_vec(),
                    "add" => e8.expansion_sum_zeroelim::<16, 16>(&expansion(&f)).unwrap().parts().to_vec(),
                    "compress" => {
                        let c = e8.compress().unwrap();
                        let (top, all) = (*c.parts().last().unwrap(), sum(&e).to_f64_preserving_sign("t").unwrap());
                        assert!((top - all).abs() <= f64::EPSILON * all.abs(), "{line}");
                        assert_eq!(c.expansion_sign(), sum(&e).sign());
                        assert!((c.estimate() - all).abs() <= f64::EPSILON * all.abs(), "{line}");
                        c.parts().to_vec()
                    }
                    _ => {
                        let s: Expansion<16> = e8.expansion_sum_zeroelim::<16, 16>(&expansion(&f)).unwrap();
                        assert_eq!(s.compress().unwrap().parts(), hexes(want), "{line}");
                        continue;
                    }
                };
                assert!(same(&sum(&got), &number(want)) && apart(&got), "{line}: {got:?}");
            }
            "dyadic" => {
                let v: Vec<Dyadic> = hexes(left).into_iter().map(|x| Dyadic::from_f64(x).unwrap()).collect();
                let want: Vec<&str> = want.split(' ').collect();
                let ab = v[0].mul(&v[1]).unwrap();
                let all = exact_minor(&v[0], &v[2], &v[3], &v[1]).unwrap();
                assert!(same(&ab, &number(want[0])) && same(&all, &number(want[1])), "{line}");
                let sign = if want[1] == "0" {
                    Sign::Zero
                } else {
                    Sign::of(if want[1].starts_with('-') { -1.0 } else { 1.0 })
                };
                assert_eq!(all.sign(), sign, "{line}");
                match all.to_f64_preserving_sign("t") {
                    Ok(x) => assert_eq!(x.to_bits(), hexes(want[2])[0].to_bits(), "{line}"),
                    Err(e) => assert_eq!((e, want[2]), (NumError::Infinite { op: "t", index: None }, "inf"), "{line}"),
                }
            }
            "window" => {
                let (d, x) = left.split_once(' ').unwrap();
                assert_eq!(within(d.parse().unwrap(), &hexes(x)), want == "in", "{line}");
            }
            _ => panic!("{line}"),
        }
    }
    assert_eq!(seen.values().sum::<i32>(), text.lines().count() as i32 - 1);
    assert_eq!(seen.len(), 11);
}

/// Without room, or with a part that is not normal, an operation says so.
#[test]
fn an_expansion_that_does_not_fit_is_none() {
    let e = expansion::<2>(&[1.0, two(60)]);
    assert!(e.grow_expansion(two(-60)).is_none());
    assert!(e.expansion_sum_zeroelim::<2, 3>(&expansion(&[two(-120), two(-60)])).is_none());
    assert!(e.scale_expansion_zeroelim::<4>(f64::MAX).is_none());
    assert!(e.scale_expansion_zeroelim::<4>(f64::MIN_POSITIVE / 4.0).is_none());
    assert!(Expansion::<2>::of(&[f64::INFINITY]).is_none());
    assert_eq!(Expansion::<2>::ZERO.compress().unwrap().parts(), [0.0; 0]);
    assert_eq!(Expansion::<2>::of(&[0.0, -0.0]).unwrap().expansion_sign(), Sign::Zero);
    // Where a product underflows the transform is not exact, which is what the windows are for.
    let (a, b) = (f64::from_bits(0x1ff0_0000_0000_0001), f64::from_bits(0x1ff0_0000_0200_0001));
    let (x, y) = two_product(a, b).unwrap();
    let exact = Dyadic::from_f64(a).unwrap().mul(&Dyadic::from_f64(b).unwrap()).unwrap();
    assert!(!same(&sum(&[x, y]), &exact) && !within(2, &[a, b]));
    assert!(split(f64::NAN).is_err() && Dyadic::from_f64(f64::INFINITY).is_err());
}

/// The sums of two pairs, which the predicates use as differences only.
#[test]
fn sums_of_pairs() {
    let (a, b) = (two_sum(1.0, two(-70)), two_sum(two(-20), -two(-90)));
    assert!(same(&sum(&two_two_sum(a, b)), &sum(&[a.0, a.1, b.0, b.1])));
    assert!(same(&sum(&two_two_diff(a, b)), &sum(&[a.0, a.1, -b.0, -b.1])));
}
