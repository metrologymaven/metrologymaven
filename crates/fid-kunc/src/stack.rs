//! A chain of dimensions with tolerances, added up in three ways. Spec node `UNC.PROP.STACK`.
//!
//! - worst case: every dimension at the end of its tolerance that hurts most;
//! - root sum of squares: the middle plus and minus the root of the sum of the squared half widths;
//! - trials: the sums of random dimensions, and between which two of them 99.73 % lie.
//!
//! The first holds as long as every part is within its tolerance. The others need independent dimensions, and the last
//! one the distribution that the caller names.
//!
//! Determinism: D0 for a seed: sample `i` of dimension `j` depends on `(seed, j, i)` only. KNP-1: no FMA.

use crate::dist::{DistError, Distribution, Quantity, UnitCode};
use fid_num::red;

/// How many standard deviations of a normal distribution the half width of a tolerance has.
pub const SIGMAS: f64 = 3.0;
/// The part of the sums below the range of the trials, and above it: that of a normal distribution beyond three standard
/// deviations.
pub const TAIL: f64 = 0.001_349_898_031_630_1;
/// Dimensions in one block of trials between two questions whether to go on.
const BLOCK: u64 = 4096;

/// How a dimension lies within its tolerance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// Normal, with the half width at [`SIGMAS`] standard deviations.
    Normal,
    /// Anywhere alike.
    Rectangular,
}

/// One dimension, in metres.
#[derive(Debug, Clone, PartialEq)]
pub struct Dimension {
    /// Whether it is subtracted.
    pub minus: bool,
    /// Its nominal value.
    pub nominal: f64,
    /// The lower deviation.
    pub lower: f64,
    /// The upper deviation, above the lower one.
    pub upper: f64,
    /// Its distribution.
    pub shape: Shape,
}

impl Dimension {
    fn sign(&self) -> f64 {
        if self.minus {
            -1.0
        } else {
            1.0
        }
    }

    /// Half the width of the tolerance.
    pub fn half(&self) -> f64 {
        (self.upper - self.lower) / 2.0
    }

    /// The middle of the tolerance as a deviation.
    fn middle(&self) -> f64 {
        (self.upper + self.lower) / 2.0
    }
}

/// How many standard deviations of their number the trials beyond an end of the range may be off.
const SPREAD: f64 = 3.0;

/// Lowest and highest value.
pub type Range = [f64; 2];

/// What does not need trials.
#[derive(Debug, Clone, PartialEq)]
pub struct Sums {
    /// The sum of the nominal values.
    pub nominal: f64,
    /// The sum of the middles of the tolerances.
    pub middle: f64,
    /// By worst case.
    pub worst: Range,
    /// By root sum of squares.
    pub rss: Range,
    /// What the sums of the decimal inputs can be off by in binary numbers. A limit that is closer is met.
    pub rounding: f64,
    /// The part of each dimension in the width of the worst case.
    pub worst_parts: Vec<f64>,
    /// The part of each dimension in the variance, with its own distribution.
    pub variance_parts: Vec<f64>,
}

/// Why there is no sum.
#[derive(Debug, Clone, PartialEq)]
pub enum StackError {
    /// A dimension or the number of trials is out of range.
    Dist(DistError),
    /// The caller stopped it.
    Cancelled,
}

impl From<DistError> for StackError {
    fn from(e: DistError) -> StackError {
        StackError::Dist(e)
    }
}

impl From<fid_num::NumError> for StackError {
    fn from(e: fid_num::NumError) -> StackError {
        StackError::Dist(DistError::Num(e))
    }
}

/// The distribution of the deviation from the middle.
fn about_the_middle(d: &Dimension) -> Result<Distribution, DistError> {
    let q = |value| Quantity { value, unit: UnitCode::Metre };
    match d.shape {
        Shape::Normal => Distribution::normal(q(0.0), q(d.half() / SIGMAS)),
        Shape::Rectangular => Distribution::rect(q(-d.half()), q(d.half())),
    }
}

/// The sums that need no trials.
pub fn sums(chain: &[Dimension]) -> Result<Sums, StackError> {
    let all = |f: &dyn Fn(&Dimension) -> f64| chain.iter().map(f).collect::<Vec<f64>>();
    let nominal = red::sum(&all(&|d| d.sign() * d.nominal))?;
    let middle = nominal + red::sum(&all(&|d| d.sign() * d.middle()))?;
    let halves = all(&Dimension::half);
    let (width, root) = (red::sum(&halves)?, red::norm2(&halves)?);
    // A few units in the last place of everything that is added.
    let size = red::sum(&all(&|d| d.nominal.abs() + d.lower.abs() + d.upper.abs()))?;
    let mut deviations = Vec::with_capacity(chain.len());
    for d in chain {
        deviations.push(about_the_middle(d)?.std_uncertainty()?);
    }
    let total = red::norm2(&deviations)?;
    Ok(Sums {
        nominal,
        middle,
        worst: [middle - width, middle + width],
        rss: [middle - root, middle + root],
        rounding: size * 8.0 * f64::EPSILON,
        worst_parts: halves.iter().map(|h| h / width).collect(),
        variance_parts: deviations.iter().map(|s| (s / total) * (s / total)).collect(),
    })
}

/// The sums of random dimensions, in ascending order.
pub fn trials(chain: &[Dimension], seed: u64, count: u64, go_on: &dyn Fn() -> bool) -> Result<Vec<f64>, StackError> {
    let middle = sums(chain)?.middle;
    let mut out = Vec::new();
    for start in (0..count).step_by(usize::try_from(BLOCK).unwrap_or(1)) {
        let end = if start + BLOCK < count { start + BLOCK } else { count };
        let mut block = vec![middle; usize::try_from(end - start).unwrap_or(0)];
        for (stream, d) in (0_u64..).zip(chain) {
            if !go_on() {
                return Err(StackError::Cancelled);
            }
            let drawn = about_the_middle(d)?.sample(seed, stream, start..end)?;
            block.iter_mut().zip(drawn).for_each(|(sum, x)| *sum += d.sign() * x);
        }
        out.extend(block);
    }
    out.sort_by(f64::total_cmp);
    Ok(out)
}

/// The range of the sums in ascending order that leaves out [`TAIL`] on each side.
pub fn range(sorted: &[f64]) -> Option<Range> {
    let last = sorted.len().checked_sub(1)?;
    // Below 2^53 trials the product is far from any integer that matters: the count of trials outside.
    let out = (sorted.len() as f64 * TAIL) as usize;
    Some([*sorted.get(out)?, *sorted.get(last.checked_sub(out)?)?])
}

/// Between which sums the lower and the upper end of [`range`] lie for another seed: the count of trials beyond an end
/// scatters like its root.
pub fn range_scatter(sorted: &[f64]) -> Option<[Range; 2]> {
    let last = sorted.len().checked_sub(1)?;
    let mean = sorted.len() as f64 * TAIL;
    let around = SPREAD * fid_num::f::sqrt(mean).ok()?;
    let (few, many) = (if mean > around { mean - around } else { 0.0 } as usize, (mean + around) as usize + 1);
    let from = |i: usize| sorted.get(i).copied();
    let back = |i: usize| last.checked_sub(i).and_then(from);
    Some([[from(few)?, from(many)?], [back(many)?, back(few)?]])
}

/// How many of the sums in ascending order are below `lower` or above `upper`.
pub fn outside(sorted: &[f64], lower: Option<f64>, upper: Option<f64>) -> usize {
    let below = lower.map_or(0, |l| sorted.partition_point(|x| *x < l));
    below + upper.map_or(0, |u| sorted.len() - sorted.partition_point(|x| *x <= u))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn one(minus: bool, nominal: f64, lower: f64, upper: f64, shape: Shape) -> Dimension {
        Dimension { minus, nominal, lower, upper, shape }
    }

    fn near(a: f64, b: f64, within: f64) {
        assert!((a - b).abs() <= within, "{a} {b}");
    }

    /// AC-1.
    #[test]
    fn a_gap_between_three_parts() {
        let chain = [
            one(false, 50.0, 0.0, 0.2, Shape::Normal),
            one(true, 20.0, -0.1, 0.1, Shape::Normal),
            one(true, 29.5, -0.1, 0.1, Shape::Normal),
        ];
        let s = sums(&chain).unwrap();
        near(s.nominal, 0.5, 1e-14);
        near(s.middle, 0.6, 1e-14);
        near(s.worst[0], 0.3, 1e-14);
        near(s.worst[1], 0.9, 1e-14);
        near(s.rss[1] - s.middle, 0.03_f64.sqrt(), 1e-14);
        s.worst_parts.iter().chain(&s.variance_parts).for_each(|p| near(*p, 1.0 / 3.0, 1e-14));
    }

    /// AC-2, AC-3 and AC-5.
    #[test]
    fn trials_agree_with_what_is_known() {
        let yes = || true;
        let chain: Vec<_> = (0..4).map(|i| one(i % 2 == 1, 1.0, -0.1, 0.1, Shape::Normal)).collect();
        let sorted = trials(&chain, 1, 200_000, &yes).unwrap();
        let [low, high] = range(&sorted).unwrap();
        near(high, 0.2, 0.004);
        near(low, -0.2, 0.004);
        // Two standard deviations of the sum are 0.4 / 3.
        let beyond = outside(&sorted, None, Some(0.4 / 3.0)) as f64 / 2e5;
        near(beyond, 0.022_750, 4.0 * (0.02275_f64 * 0.97725 / 2e5).sqrt());
        assert_eq!(outside(&sorted, Some(-1.0), Some(1.0)), 0);
        assert_eq!(trials(&chain, 1, 200_000, &yes).unwrap(), sorted);
        assert_ne!(trials(&chain, 2, 200_000, &yes).unwrap(), sorted);
        assert_eq!(trials(&chain, 1, 200_000, &|| false), Err(StackError::Cancelled));

        let alone = [one(false, 0.0, -0.1, 0.1, Shape::Rectangular)];
        let [low, high] = range(&trials(&alone, 1, 200_000, &yes).unwrap()).unwrap();
        near(high - low, 0.2 * 0.9973, 0.0002);
        assert_eq!(range(&[]), None);

        // The ends of other seeds lie where the scatter says, and it is not wider than it has to be.
        let few = trials(&chain, 1, 10_000, &yes).unwrap();
        let [low_end, high_end] = range_scatter(&few).unwrap();
        for seed in 2..40 {
            let [l, h] = range(&trials(&chain, seed, 10_000, &yes).unwrap()).unwrap();
            assert!(l > low_end[0] - 0.01 && l < low_end[1] + 0.01 && h > high_end[0] - 0.01 && h < high_end[1] + 0.01);
        }
        assert!(high_end[1] - high_end[0] < 0.1 && range_scatter(&few[..100]).is_some());
    }
}
