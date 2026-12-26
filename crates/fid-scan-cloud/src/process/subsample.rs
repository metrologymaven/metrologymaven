//! Subsampling chooses indices before projecting all original attributes.
use super::*;
use fid_geo_index::dist2;
use std::cmp::Ordering;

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

/// Flat sort-and-deduplicate voxel grid subsampling bit-identical to `BTreeMap<Cell, (f64, u64)>`
/// while reusing caller-owned buffers with zero per-cell tree allocations.
fn grid_into(
    c: &PointCloud,
    ids: &[u64],
    origin: V3,
    s: f64,
    scratch: &mut Vec<(Cell, f64, u64)>,
    out: &mut Vec<u64>,
) -> Result<()> {
    if s <= 0. || !s.is_finite() {
        return Err(BAD);
    }
    let (xs, ys, zs) = (c.x(), c.y(), c.z());
    scratch.clear();
    scratch.reserve(ids.len());
    for &i in ids {
        let idx = usize::try_from(i).map_err(|_| BAD)?;
        let p = [*xs.get(idx).ok_or(BAD)?, *ys.get(idx).ok_or(BAD)?, *zs.get(idx).ok_or(BAD)?];
        let cx = (p[0] - origin[0]) / s;
        let cy = (p[1] - origin[1]) / s;
        let cz = (p[2] - origin[2]) / s;
        if !(cx.is_finite()
            && cy.is_finite()
            && cz.is_finite()
            && cx < 9_007_199_254_740_992.
            && cy < 9_007_199_254_740_992.
            && cz < 9_007_199_254_740_992.)
        {
            return Err(BAD);
        }
        let cell = Cell([cx as u64, cy as u64, cz as u64]);
        let centre = [
            origin[0] + (cell.0[0] as f64 + 0.5) * s,
            origin[1] + (cell.0[1] as f64 + 0.5) * s,
            origin[2] + (cell.0[2] as f64 + 0.5) * s,
        ];
        let d = dist2(p, centre);
        if !d.is_finite() {
            return Err(BAD);
        }
        scratch.push((cell, d, i));
    }
    // Ascending Cell order, then smallest squared distance, then smallest original index on ties.
    scratch.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)).then_with(|| a.2.cmp(&b.2)));
    out.clear();
    let mut prev: Option<Cell> = None;
    for &(cell, _, i) in scratch.iter() {
        if prev != Some(cell) {
            prev = Some(cell);
            out.push(i);
        }
    }
    Ok(())
}

pub fn subsample(c: &PointCloud, q: &dyn Queries, method: Method, mask: Option<&[bool]>) -> Result<Filtered> {
    if c.is_empty() {
        return Err(Error::EmptyCloud);
    }
    let ids = selection(c, mask)?;
    let aabb = c.aabb().map_err(|_| BAD)?;
    let origin = aabb.min();
    let ids_len_u64 = ids.len() as u64;
    let count = |n: u64| if n < ids_len_u64 { n as usize } else { ids.len() };
    let kept = match method {
        Method::Grid { spacing } => {
            let mut scratch = Vec::new();
            let mut out = Vec::new();
            grid_into(c, &ids, origin, spacing, &mut scratch, &mut out)?;
            out
        }
        Method::Count { target } => {
            let n = count(target);
            let mut choice = ids.clone();
            if n > 0 && n < ids.len() {
                let mut high = (0..3).map(|k| aabb.max()[k] - origin[k]).max_by(f64::total_cmp).ok_or(BAD)?;
                let mut low = 0.;
                let mut scratch = Vec::with_capacity(ids.len());
                let mut trial = Vec::with_capacity(ids.len());
                for _ in 0..48 {
                    let mid = low + (high - low) * 0.5;
                    if mid == 0. {
                        continue;
                    }
                    grid_into(c, &ids, origin, mid, &mut scratch, &mut trial)?;
                    if trial.len() >= n {
                        core::mem::swap(&mut choice, &mut trial);
                        low = mid;
                    } else {
                        high = mid;
                    }
                }
                // Coincident points can prevent any positive spacing attaining n.
                // Keep every distinct representative and fill remaining slots by index.
                if low == 0. && high > 0. {
                    let mut unique = Vec::new();
                    grid_into(c, &ids, origin, high, &mut scratch, &mut unique)?;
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
            if n == 0 {
                Vec::new()
            } else if n >= ids.len() {
                ids.clone()
            } else {
                // Evaluate Philox4x32-10 once per point (N calls instead of O(N log N)), then
                // partition the exact n smallest keys in O(N); `filtered` emits indices in order.
                let mut keyed: Vec<([u32; 4], u64)> =
                    ids.iter().map(|&i| (fid_num::rng::block(seed, 0, i), i)).collect();
                keyed.select_nth_unstable(n);
                keyed.truncate(n);
                keyed.into_iter().map(|(_, i)| i).collect()
            }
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
    let gain = (max / rms).max(1.);
    // Multiply in this order so gain squared cannot overflow before scaling.
    Ok((3. * variation * gain * gain).min(1.))
}

fn local_spacing(fraction: f64, min: f64, max: f64) -> f64 {
    (min + (max - min) * (1. - fraction)).min(max)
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
