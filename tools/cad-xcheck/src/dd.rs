//! Double-double arithmetic (about 31 decimal digits): the arbiter where a closed form or a NURBS
//! definition has to be evaluated more accurately than either kernel does. Dekker and Knuth's
//! error-free sum and product; neither kernel's code is used here.

use std::ops::{Add, Div, Mul, Neg, Sub};

/// An unevaluated sum `hi + lo`, `|lo| <= ulp(hi) / 2`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Dd {
    pub hi: f64,
    pub lo: f64,
}

fn two_sum(a: f64, b: f64) -> Dd {
    let s = a + b;
    let bb = s - a;
    Dd { hi: s, lo: (a - (s - bb)) + (b - bb) }
}

fn quick(a: f64, b: f64) -> Dd {
    let s = a + b;
    Dd { hi: s, lo: b - (s - a) }
}

fn two_prod(a: f64, b: f64) -> Dd {
    let p = a * b;
    Dd { hi: p, lo: a.mul_add(b, -p) }
}

/// The numbers the generic reference evaluators run on.
pub trait Real:
    Copy + Add<Output = Self> + Sub<Output = Self> + Mul<Output = Self> + Div<Output = Self> + Neg<Output = Self>
{
    fn of(x: f64) -> Self;
    fn f(self) -> f64;
}

impl Real for f64 {
    fn of(x: f64) -> f64 {
        x
    }
    fn f(self) -> f64 {
        self
    }
}

impl Real for Dd {
    fn of(x: f64) -> Dd {
        Dd { hi: x, lo: 0.0 }
    }
    fn f(self) -> f64 {
        self.hi + self.lo
    }
}

impl Add for Dd {
    type Output = Dd;
    fn add(self, o: Dd) -> Dd {
        let s = two_sum(self.hi, o.hi);
        let t = two_sum(self.lo, o.lo);
        let u = quick(s.hi, s.lo + t.hi);
        quick(u.hi, u.lo + t.lo)
    }
}

impl Neg for Dd {
    type Output = Dd;
    fn neg(self) -> Dd {
        Dd { hi: -self.hi, lo: -self.lo }
    }
}

impl Sub for Dd {
    type Output = Dd;
    fn sub(self, o: Dd) -> Dd {
        self + (-o)
    }
}

impl Mul for Dd {
    type Output = Dd;
    fn mul(self, o: Dd) -> Dd {
        let p = two_prod(self.hi, o.hi);
        quick(p.hi, p.lo + (self.hi * o.lo + self.lo * o.hi))
    }
}

impl Div for Dd {
    type Output = Dd;
    fn div(self, o: Dd) -> Dd {
        let q1 = self.hi / o.hi;
        let r = self - o * Dd::of(q1);
        let q2 = r.hi / o.hi;
        let r = r - o * Dd::of(q2);
        let q3 = r.hi / o.hi;
        quick(q1, q2) + Dd::of(q3)
    }
}

/// pi / 2 to 32 digits.
const HALF_PI: Dd = Dd { hi: std::f64::consts::FRAC_PI_2, lo: 6.123233995736766e-17 };

impl Dd {
    pub const ZERO: Dd = Dd { hi: 0.0, lo: 0.0 };

    pub fn abs(self) -> Dd {
        if self.hi < 0.0 {
            -self
        } else {
            self
        }
    }

    pub fn sqrt(self) -> Dd {
        if self.hi <= 0.0 {
            return Dd::ZERO;
        }
        let x = Dd::of(self.hi.sqrt());
        // Two Newton steps from a double: far past 31 digits.
        let x = (x + self / x) * Dd::of(0.5);
        (x + self / x) * Dd::of(0.5)
    }

    /// `(sin, cos)` for `|self|` up to a few turns: reduction by quarter turns, then Taylor.
    pub fn sin_cos(self) -> (Dd, Dd) {
        let k = (self.hi / HALF_PI.hi).round();
        let r = self - HALF_PI * Dd::of(k);
        let (mut s, mut c) = (Dd::ZERO, Dd::ZERO);
        let mut term = Dd::of(1.0);
        for i in 0..30 {
            match i % 4 {
                0 => c = c + term,
                1 => s = s + term,
                2 => c = c - term,
                _ => s = s - term,
            }
            term = term * r / Dd::of(f64::from(i + 1));
        }
        match (k as i64).rem_euclid(4) {
            0 => (s, c),
            1 => (c, -s),
            2 => (-s, -c),
            _ => (-c, s),
        }
    }
}

pub type V<T> = [T; 3];

pub fn dot<T: Real>(a: V<T>, b: V<T>) -> T {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub fn cross<T: Real>(a: V<T>, b: V<T>) -> V<T> {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

pub fn dd3(a: [f64; 3]) -> V<Dd> {
    a.map(Dd::of)
}

pub fn sub<T: Real>(a: V<T>, b: V<T>) -> V<T> {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub fn norm(a: V<Dd>) -> Dd {
    dot(a, a).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Published constants (OEIS A002193, A049469, A049470), split into two doubles by hand.
    #[test]
    fn constants_to_thirty_digits() {
        let two = Dd::of(2.0).sqrt();
        assert!((two * two - Dd::of(2.0)).f().abs() < 1e-31);
        let (s, c) = Dd::of(1.0).sin_cos();
        // sin 1 = 0.841470984807896506652502321630298999622...
        // cos 1 = 0.540302305868139717400936607442976603732...
        assert!((s - Dd { hi: 0.8414709848078965, lo: 1.776845092935536e-18 }).f().abs() < 1e-30);
        assert!((c - Dd { hi: 0.5403023058681398, lo: -4.760954612604417e-17 }).f().abs() < 1e-30);
        assert!((s * s + c * c - Dd::of(1.0)).f().abs() < 1e-30);
        // sin(3x) = 3 sin x - 4 sin^3 x, across the reduction.
        let x = Dd::of(1.1);
        let (s1, _) = x.sin_cos();
        let (s3, _) = (x * Dd::of(3.0)).sin_cos();
        assert!((s3 - (Dd::of(3.0) * s1 - Dd::of(4.0) * s1 * s1 * s1)).f().abs() < 1e-30);
        let q = Dd::of(1.0) / Dd::of(3.0);
        assert!((q * Dd::of(3.0) - Dd::of(1.0)).f().abs() < 1e-31);
    }
}
