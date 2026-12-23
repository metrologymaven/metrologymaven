//! Subsampling chooses indices before projecting all original attributes.
use super::*;
use fid_geo_index::dist2;
use std::{cmp::Ordering, collections::BTreeMap};

#[derive(Debug, Clone, Copy)]
pub enum Target {
    Count(u64),
    Fraction(f64),
}
#[derive(Debug, Clone, Copy)]
pub enum Method {
    Grid { spacing: f64 },
    Count { target: u64 },
    Random { seed: u64, target: Target },
    Curvature { min_spacing: f64, max_spacing: f64, k: usize },
}

/// Compare interleaved bits without restricting cell coordinates to 21 bits.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Cell([u64; 3]);
impl Ord for Cell {
    fn cmp(&self, b: &Self) -> Ordering {
        let mut best = 0;
        for i in 1..3 {
            if (self.0[i] ^ b.0[i]).leading_zeros() <= (self.0[best] ^ b.0[best]).leading_zeros() {
                best = i;
            }
        }
        self.0[best].cmp(&b.0[best])
    }
}
impl PartialOrd for Cell {
    fn partial_cmp(&self, b: &Self) -> Option<Ordering> {
        Some(self.cmp(b))
    }
}

fn grid(c: &PointCloud, ids: &[u64], origin: V3, s: f64) -> Result<Vec<u64>> {
    if s <= 0. || !s.is_finite() {
        return Err(BAD);
    }
    let mut cells = BTreeMap::new();
    for &i in ids {
        let p = c.point(i).ok_or(BAD)?;
        let coord: V3 = std::array::from_fn(|k| (p[k] - origin[k]) / s);
        if coord.iter().any(|x| !x.is_finite() || *x >= 9_007_199_254_740_992.) {
            return Err(BAD);
        }
        let cell = Cell(coord.map(|x| x as u64));
        let centre = std::array::from_fn(|k| origin[k] + (cell.0[k] as f64 + 0.5) * s);
        let d = dist2(p, centre);
        if !d.is_finite() {
            return Err(BAD);
        }
        let slot = cells.entry(cell).or_insert((d, i));
        if d.total_cmp(&slot.0).is_lt() {
            *slot = (d, i);
        }
    }
    Ok(cells.into_values().map(|(_, i)| i).collect())
}

pub fn subsample(c: &PointCloud, q: &dyn Queries, method: Method, mask: Option<&[bool]>) -> Result<Filtered> {
    if c.is_empty() {
        return Err(Error::EmptyCloud);
    }
    let ids = selection(c, mask)?;
    let aabb = c.aabb().map_err(|_| BAD)?;
    let origin = aabb.min();
    let count = |n: u64| n.min(ids.len() as u64) as usize;
    let kept = match method {
        Method::Grid { spacing } => grid(c, &ids, origin, spacing)?,
        Method::Count { target } => {
            let n = count(target);
            let mut choice = ids.clone();
            if n > 0 && n < ids.len() {
                let mut high = (0..3).map(|k| aabb.max()[k] - origin[k]).max_by(f64::total_cmp).ok_or(BAD)?;
                let mut low = 0.;
                for _ in 0..48 {
                    let mid = low + (high - low) * 0.5;
                    if mid == 0. {
                        continue;
                    }
                    let trial = grid(c, &ids, origin, mid)?;
                    if trial.len() >= n {
                        choice = trial;
                        low = mid;
                    } else {
                        high = mid;
                    }
                }
                // Coincident points can prevent any positive spacing attaining n.
                // Keep every distinct representative and fill remaining slots by index.
                if low == 0. && high > 0. {
                    let mut unique = grid(c, &ids, origin, high)?;
                    let mut taken = vec![false; c.len() as usize];
                    for &i in &unique {
                        taken[i as usize] = true;
                    }
                    unique.extend(ids.iter().copied().filter(|i| !taken[*i as usize]));
                    choice = unique;
                }
            }
            choice.truncate(n);
            choice
        }
        Method::Random { target, seed } => {
            let n = match target {
                Target::Count(n) => count(n),
                Target::Fraction(f) if f > 0. && f <= 1. => ((ids.len() as f64 * f) + 0.5) as usize,
                _ => return Err(BAD),
            };
            let mut chosen = ids.clone();
            chosen.sort_unstable_by_key(|i| (fid_num::rng::block(seed, 0, *i), *i));
            chosen.truncate(n);
            chosen
        }
        Method::Curvature { min_spacing, max_spacing, k } => {
            if min_spacing <= 0. || min_spacing > max_spacing || !min_spacing.is_finite() || !max_spacing.is_finite() {
                return Err(BAD);
            }
            let hood = Neighbourhood::K(k);
            hood.check(3)?;
            let mut ranked = Vec::new();
            for &i in &ids {
                let fraction = match pca(c, &hood.neighbours(c, q, i)?, 1e-14)? {
                    Some(local) => adjusted_fraction(local.variation, local.population_trace, max_spacing)?,
                    None => 0.,
                };
                ranked.push((fraction, i));
            }
            ranked.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
            let mut accepted = vec![false; c.len() as usize];
            let mut chosen = Vec::new();
            for (fraction, i) in ranked {
                // Earlier choices have no larger spacing. Testing this radius enforces both.
                let s = local_spacing(fraction, min_spacing, max_spacing);
                let hits = q.radius(c.point(i).ok_or(BAD)?, s)?;
                if !hits.iter().any(|h| h.dist2 < s * s && accepted.get(h.index as usize) == Some(&true)) {
                    accepted[i as usize] = true;
                    chosen.push(i);
                }
            }
            chosen
        }
    };
    filtered(c, &ids, &kept)
}

// D-067. The neighbourhood shrinks with sample pitch. Predict variation
// at the coarse spacing without using extrema from other parts of the cloud.
fn adjusted_fraction(variation: f64, population_trace: f64, max: f64) -> Result<f64> {
    if variation == 0. || population_trace == 0. {
        return Ok(0.);
    }
    let rms = fid_num::f::sqrt(population_trace).map_err(|_| Error::Numeric)?;
    let gain = max / rms;
    let gain = if gain > 1. { gain } else { 1. };
    // Multiply in this order so gain squared cannot overflow before scaling.
    let fraction = 3. * variation * gain * gain;
    Ok(if fraction < 1. { fraction } else { 1. })
}

fn local_spacing(fraction: f64, min: f64, max: f64) -> f64 {
    let spacing = min + (max - min) * (1. - fraction);
    if spacing < max {
        spacing
    } else {
        max
    }
}

#[test]
fn coarse_neighbourhoods_retain_linear_variation_spacing() -> Result<()> {
    for (v, s) in [(0., 0.004), (0.001, 0.0039895), (1. / 6., 0.00225), (1. / 3., 0.0005)] {
        let f = adjusted_fraction(v, 0.005 * 0.005, 0.004)?;
        assert!((local_spacing(f, 0.0005, 0.004) - s).abs() < 1e-17);
    }
    Ok(())
}

#[test]
fn variation_at_output_scale_is_local_and_dimensionless() -> Result<()> {
    let f = adjusted_fraction(0.01, 0.001 * 0.001, 0.004)?;
    assert!((f - 0.48).abs() < 1e-14);
    // Same geometry in millimetres, then sampled at half the pitch.
    assert!((adjusted_fraction(0.01, 1., 4.)? - f).abs() < 1e-14);
    assert!((adjusted_fraction(0.0025, 0.25, 4.)? - f).abs() < 1e-14);
    assert_eq!(adjusted_fraction(0., 0., 4.)?, 0.);
    assert_eq!(adjusted_fraction(0., 1e-200, 1e250)?, 0.);
    assert_eq!(adjusted_fraction(0.01, 1e-200, 1e250)?, 1.);
    Ok(())
}
