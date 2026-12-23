//! Cross-target self-test of the predicates (`KRN.NUM.PRED.ADOPT`): a fixed stream of inputs and one
//! word for each result, whose digests have to be the same on every machine. The inputs are defined in
//! `fixtures/num/make_pred_fixtures.py`, whose golden digests come from exact rational arithmetic.

use super::{incircle, insphere, orient2d, orient2d_value, orient3d, plane_side, Sign};
use crate::NumError;

/// Cases for each predicate.
pub const SELFTEST_CASES_PER_PRED: usize = 2_000;

/// Output word of an error, a NaN pattern that no predicate returns: with `tag << 8 | (index + 1)`, the
/// tag 1 for NaN, 2 for an infinity, 3 for any other error, and 0 without an index.
const ERROR_BITS: u64 = 0x7FF8_DEAD_BEEF_0000;
const SEED_BASE: u64 = 0x5EED_F00D_5000_0000;

/// The predicates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PredId {
    Orient2d,
    Orient2dValue,
    Orient3d,
    PlaneSide,
    Incircle,
    Insphere,
}

impl PredId {
    pub const ALL: [PredId; 6] = [
        PredId::Orient2d,
        PredId::Orient2dValue,
        PredId::Orient3d,
        PredId::PlaneSide,
        PredId::Incircle,
        PredId::Insphere,
    ];

    /// The name of the function.
    pub const fn name(self) -> &'static str {
        match self {
            PredId::Orient2d => "orient2d",
            PredId::Orient2dValue => "orient2d_value",
            PredId::Orient3d => "orient3d",
            PredId::PlaneSide => "plane_side",
            PredId::Incircle => "incircle",
            PredId::Insphere => "insphere",
        }
    }

    /// Number of its coordinates.
    pub const fn coordinates(self) -> usize {
        match self {
            PredId::Orient2d | PredId::Orient2dValue => 6,
            PredId::Orient3d => 12,
            PredId::PlaneSide => 9,
            PredId::Incircle => 8,
            PredId::Insphere => 15,
        }
    }

    /// The predicate of the first [`PredId::coordinates`] numbers as an output word.
    fn word(self, x: &[f64; 15]) -> u64 {
        let p = |k: usize| [x[2 * k], x[2 * k + 1]];
        let q = |k: usize| [x[3 * k], x[3 * k + 1], x[3 * k + 2]];
        let sign = match self {
            PredId::Orient2dValue => return orient2d_value(p(0), p(1), p(2)).map_or_else(|e| error(&e), f64::to_bits),
            PredId::Orient2d => orient2d(p(0), p(1), p(2)),
            PredId::Orient3d => orient3d(q(0), q(1), q(2), q(3)),
            PredId::PlaneSide => plane_side(q(0), q(1), q(2)),
            PredId::Incircle => incircle(p(0), p(1), p(2), p(3)),
            PredId::Insphere => insphere(q(0), q(1), q(2), q(3), q(4)),
        };
        sign.map_or_else(
            |e| error(&e),
            |s| match s {
                Sign::Neg => 0,
                Sign::Zero => 1,
                Sign::Pos => 2,
            },
        )
    }
}

fn error(e: &NumError) -> u64 {
    let (tag, index) = match e {
        NumError::NotANumber { index, .. } => (1, *index),
        NumError::Infinite { index, .. } => (2, *index),
        _ => (3, None),
    };
    ERROR_BITS | tag << 8 | index.map_or(0, |i| i as u64 + 1)
}

struct SplitMix64(u64);

impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

/// The coordinates of case `i`.
fn input(i: usize, n: usize, rng: &mut SplitMix64) -> [f64; 15] {
    let mut x = [0.0; 15];
    let kind = i % 8;
    for x in x.iter_mut().take(n) {
        let u = rng.next();
        let made = |biased: u64| f64::from_bits(u & 1 << 63 | biased << 52 | u & ((1 << 52) - 1));
        let top = u >> 52;
        *x = match kind {
            0 | 7 => made(1019 + top % 8),
            1 => (u % 8) as f64 + ((u >> 32) % 3) as f64 * (4.0 * f64::EPSILON),
            2 => (u % 4) as f64 - 1.0,
            3 => made(1923 + top % 124),
            4 => made(0),
            5 => made(1 + (top & 0x7ff) % 2046),
            _ => f64::from_bits(((633 + i as u64 % 200) << 52) | (u % 8)),
        };
    }
    if kind == 7 {
        let k = (rng.next() % n as u64) as usize;
        let bad = match rng.next() % 3 {
            0 => f64::NAN,
            1 => f64::INFINITY,
            _ => f64::NEG_INFINITY,
        };
        if let Some(x) = x.get_mut(k) {
            *x = bad;
        }
    }
    x
}

/// One word for each case of `id`: 0, 1 or 2 for `Neg`, `Zero` or `Pos`, the bits of a value, or an error
/// pattern.
pub fn selftest_outputs(id: PredId) -> impl Iterator<Item = u64> {
    let mut rng = SplitMix64(SEED_BASE + id as u64);
    (0..SELFTEST_CASES_PER_PRED).map(move |i| id.word(&input(i, id.coordinates(), &mut rng)))
}
