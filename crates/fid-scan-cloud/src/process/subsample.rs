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
                let variation = pca(c, &hood.neighbours(c, q, i)?, 1e-14)?.map_or(0., |(_, v)| v);
                ranked.push((variation, i));
            }
            ranked.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
            // PCA variation is a variance fraction. Scale its RMS amplitude
            // over this selection, since even the most curved observed patch
            // can have a variance far below the isotropic limit of 1/3.
            // A constant or numerically planar field uses the coarse spacing.
            let high = ranked.first().map_or(0., |p| p.0);
            let low = ranked.last().map_or(0., |p| p.0);
            let mut accepted = vec![false; c.len() as usize];
            let mut chosen = Vec::new();
            for (v, i) in ranked {
                // Earlier choices have no larger spacing. Testing this radius enforces both.
                let relative = if high - low > 1e-14 {
                    fid_num::f::sqrt((v - low) / (high - low)).map_err(|_| Error::Numeric)?
                } else {
                    0.
                };
                let s = min_spacing + (max_spacing - min_spacing) * (1. - relative);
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
