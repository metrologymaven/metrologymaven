//! Normal validity is explicit. Invalid rows never acquire a synthetic normal.
use super::*;
use crate::Bitmask;
use std::{cmp::Reverse, collections::BinaryHeap};

#[derive(Clone, Debug, PartialEq)]
pub struct Normals {
    pub input_digest: Digest,
    pub vectors: Vec<Option<V3>>,
    pub valid: Bitmask,
    pub valid_count: u64,
    pub invalid_count: u64,
    pub flipped: u64,
    pub components: u64,
}
impl Normals {
    pub fn from_vectors(c: &PointCloud, v: Vec<Option<V3>>) -> Result<Self> {
        if v.len() as u64 != c.len() || v.iter().flatten().any(|n| !fid_geo_types::is_unit_normal(*n)) {
            return Err(BAD);
        }
        make(c, v, 0, 0)
    }

    pub fn from_cloud(c: &PointCloud) -> Result<Self> {
        if c.attributes().normal.is_none() {
            return Err(Error::NoNormals);
        }
        make(c, (0..c.len()).map(|i| c.attributes().normal_at(i)).collect(), 0, 0)
    }
    /// Attach a complete normal channel when the dense GEO representation supports it.
    pub fn dense(&self, c: &PointCloud) -> Result<PointCloud> {
        if self.input_digest != Digest::from(fid_geo_types::digest_point_cloud(c)) || self.invalid_count != 0 {
            return Err(BAD);
        }
        let mut attrs = c.attributes().clone();
        attrs.normal = Some(std::array::from_fn(|k| self.vectors.iter().flatten().map(|v| v[k]).collect()));
        PointCloud::new(c.frame(), c.buffer().clone(), attrs).map_err(|_| BAD)
    }
}
fn make(c: &PointCloud, vectors: Vec<Option<V3>>, flipped: u64, components: u64) -> Result<Normals> {
    let valid = Bitmask::from_bools(&vectors.iter().map(Option::is_some).collect::<Vec<_>>()).map_err(|_| BAD)?;
    let valid_count = valid.count_ones();
    Ok(Normals {
        input_digest: fid_geo_types::digest_point_cloud(c).into(),
        valid,
        valid_count,
        invalid_count: c.len() - valid_count,
        vectors,
        flipped,
        components,
    })
}
pub fn estimate(
    c: &PointCloud,
    q: &dyn Queries,
    hood: Neighbourhood,
    rank_threshold: f64,
    mask: Option<&[bool]>,
) -> Result<Normals> {
    estimate_into(c, q, hood, rank_threshold, mask, None)
}

/// Re-estimate only the selection. An existing partial channel is authoritative
/// outside the selection, even when the underlying cloud has dense normals.
pub fn estimate_into(
    c: &PointCloud,
    q: &dyn Queries,
    hood: Neighbourhood,
    rank_threshold: f64,
    mask: Option<&[bool]>,
    previous: Option<&Normals>,
) -> Result<Normals> {
    hood.check(3)?;
    if !(0.0..=1.).contains(&rank_threshold) || rank_threshold == 0. {
        return Err(BAD);
    }
    let mut v = if let Some(previous) = previous {
        if previous.input_digest != Digest::from(fid_geo_types::digest_point_cloud(c))
            || previous.vectors.len() as u64 != c.len()
        {
            return Err(BAD);
        }
        previous.vectors.clone()
    } else {
        (0..c.len()).map(|i| c.attributes().normal_at(i)).collect()
    };
    for i in selection(c, mask)? {
        v[i as usize] = pca(c, &hood.neighbours(c, q, i)?, rank_threshold)?.map(|local| local.normal);
    }
    make(c, v, 0, 0)
}

#[derive(Debug, Clone, Copy)]
pub enum Orientation {
    Sensor { origin: Option<V3>, outward: bool },
    Propagate { axis: usize, k: usize },
}
fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn flip(n: &mut V3, reference: V3) -> u64 {
    if dot(*n, reference) < 0. {
        *n = n.map(|x| -x);
        1
    } else {
        0
    }
}

pub fn orient(c: &PointCloud, q: &dyn Queries, input: &Normals, mode: Orientation) -> Result<Normals> {
    orient_patches(c, q, input, mode).map(|(normals, _)| normals)
}

/// [`orient`], and for every point the number of its patch: `Propagate` guesses one side for all points that are
/// neighbours of neighbours. `None` for a point without a normal and with another mode.
pub fn orient_patches(
    c: &PointCloud,
    q: &dyn Queries,
    input: &Normals,
    mode: Orientation,
) -> Result<(Normals, Vec<Option<u32>>)> {
    if input.input_digest != Digest::from(fid_geo_types::digest_point_cloud(c)) || input.vectors.len() as u64 != c.len()
    {
        return Err(BAD);
    }
    let mut vectors = input.vectors.clone();
    let mut flipped = 0;
    let mut components = 0;
    let mut patch = vec![None; vectors.len()];
    match mode {
        Orientation::Sensor { origin, outward } => {
            if origin.is_some_and(|o| o.iter().any(|x| !x.is_finite())) {
                return Err(BAD);
            }
            let a = c.attributes();
            for (i, v) in vectors.iter_mut().enumerate() {
                let Some(n) = v else { continue };
                let o = origin
                    .or_else(|| a.scan_origin(*a.scanner_id.as_ref()?.get(i)?))
                    .ok_or(Error::MissingSensorOrigin)?;
                let p = c.point(i as u64).ok_or(BAD)?;
                let reference: V3 = std::array::from_fn(|k| if outward { p[k] - o[k] } else { o[k] - p[k] });
                if !dot(*n, reference).is_finite() {
                    return Err(Error::Numeric);
                }
                flipped += flip(n, reference);
            }
        }
        Orientation::Propagate { axis, k } => {
            if axis >= 3 {
                return Err(BAD);
            }
            let hood = Neighbourhood::K(k);
            hood.check(1)?;
            let mut graph = vec![Vec::new(); vectors.len()];
            let mut seeds = Vec::new();
            for (i, v) in vectors.iter().enumerate() {
                let Some(n) = v else { continue };
                seeds.push((c.point(i as u64).ok_or(BAD)?[axis], i));
                for h in hood.neighbours(c, q, i as u64)? {
                    let j = h.index as usize;
                    let Some(m) = vectors[j] else { continue };
                    // Non-negative finite IEEE values have unsigned bit order.
                    let along = dot(*n, m).abs();
                    let weight = (1. - if along > 1. { 1. } else { along }).to_bits();
                    let edge = Reverse((weight, i.min(j), i.max(j)));
                    graph[i].push(edge);
                    graph[j].push(edge);
                }
            }
            seeds.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
            let mut seen = vec![false; vectors.len()];
            let mut heap = BinaryHeap::new();
            for (_, root) in seeds {
                if seen[root] {
                    continue;
                }
                seen[root] = true;
                let own = u32::try_from(components).map_err(|_| BAD)?;
                patch[root] = Some(own);
                components += 1;
                let mut unit = [0.; 3];
                unit[axis] = 1.;
                flipped += flip(vectors[root].as_mut().ok_or(BAD)?, unit);
                heap.extend(graph[root].iter().copied());
                while let Some(Reverse((_, a, b))) = heap.pop() {
                    if seen[a] == seen[b] {
                        continue;
                    }
                    let (from, to) = if seen[a] { (a, b) } else { (b, a) };
                    let parent = vectors[from].ok_or(BAD)?;
                    flipped += flip(vectors[to].as_mut().ok_or(BAD)?, parent);
                    seen[to] = true;
                    patch[to] = Some(own);
                    heap.extend(graph[to].iter().copied());
                }
            }
        }
    }
    Ok((make(c, vectors, flipped, components)?, patch))
}
