//! Full-resolution cloud operations. Kernel callers supply either the GEO.INDEX
//! implementation below or the GEO.OOC adapter, with the same query order.
use fid_geo_index::{Neighbour, PointIndex};
use fid_geo_types::{AttributeSet, PointBuffer, PointCloud};
use fid_num::la::{sym_eig, Mat};
use fid_types::Digest;

pub mod normals;
pub mod subsample;
pub type V3 = [f64; 3];
pub type Result<T> = std::result::Result<T, Error>;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    InvalidParameter,
    TooFewPoints,
    EmptyCloud,
    NoNormals,
    MissingSensorOrigin,
    Query,
    Numeric,
    /// The caller asked to stop.
    Cancelled,
}
impl Error {
    pub fn code(self) -> &'static str {
        match self {
            Self::InvalidParameter => "scan.cloud.invalid_parameter",
            Self::TooFewPoints => "scan.cloud.too_few_points",
            Self::EmptyCloud => "scan.cloud.empty_cloud",
            Self::NoNormals => "scan.cloud.no_normals",
            Self::MissingSensorOrigin => "scan.cloud.missing_sensor_origin",
            Self::Query => "scan.cloud.query",
            Self::Numeric => "scan.cloud.numeric",
            Self::Cancelled => "scan.cloud.cancelled",
        }
    }
}
const BAD: Error = Error::InvalidParameter;

pub trait Queries {
    fn knn(&self, q: V3, k: usize) -> Result<Vec<Neighbour>>;
    fn radius(&self, q: V3, r: f64) -> Result<Vec<Neighbour>>;
}
impl Queries for PointIndex<'_> {
    fn knn(&self, q: V3, k: usize) -> Result<Vec<Neighbour>> {
        self.knn(q, k).map_err(|_| Error::Query)
    }
    fn radius(&self, q: V3, r: f64) -> Result<Vec<Neighbour>> {
        self.radius(q, r).map_err(|_| Error::Query)
    }
}
#[derive(Debug, Clone, Copy)]
pub enum Neighbourhood {
    K(usize),
    Radius(f64),
}
impl Neighbourhood {
    fn check(self, min: usize) -> Result<()> {
        match self {
            Self::K(k) if (min..=256).contains(&k) => Ok(()),
            Self::Radius(r) if r.is_finite() && r > 0. => Ok(()),
            _ => Err(BAD),
        }
    }
    fn neighbours(self, c: &PointCloud, q: &dyn Queries, i: u64) -> Result<Vec<Neighbour>> {
        let p = c.point(i).ok_or(BAD)?;
        let (mut v, n) = match self {
            Self::K(k) => (q.knn(p, k + 1)?, k),
            Self::Radius(r) => (q.radius(p, r)?, usize::MAX),
        };
        v.retain(|x| x.index != i);
        v.truncate(n);
        if v.iter().any(|x| x.index >= c.len() || !x.dist2.is_finite() || x.dist2 < 0.) {
            return Err(Error::Query);
        }
        Ok(v)
    }
}

fn selection(c: &PointCloud, mask: Option<&[bool]>) -> Result<Vec<u64>> {
    if mask.is_some_and(|s| s.len() as u64 != c.len()) {
        return Err(BAD);
    }
    Ok((0..c.len()).filter(|&i| mask.is_none_or(|s| s[i as usize])).collect())
}

#[derive(Debug)]
pub struct Filtered {
    pub cloud: PointCloud,
    pub input_digest: Digest,
    pub input_points: u64,
    pub output_points: u64,
    pub removed: u64,
    pub indices: Vec<u64>,
}
fn gather<T: Copy>(v: &[T], idx: &[u64]) -> Vec<T> {
    idx.iter().map(|&i| v[i as usize]).collect()
}

fn filtered(c: &PointCloud, selected: &[u64], kept: &[u64]) -> Result<Filtered> {
    let mut retained = vec![true; c.len() as usize];
    for &i in selected {
        retained[i as usize] = false;
    }
    for &i in kept {
        retained[i as usize] = true;
    }
    let indices: Vec<_> = (0..c.len()).filter(|&i| retained[i as usize]).collect();
    let a = c.attributes();
    let attrs = AttributeSet {
        normal: a.normal.as_ref().map(|n| std::array::from_fn(|k| gather(&n[k], &indices))),
        intensity: a.intensity.as_ref().map(|v| gather(v, &indices)),
        colour: a.colour.as_ref().map(|v| gather(v, &indices)),
        quality: a.quality.as_ref().map(|v| gather(v, &indices)),
        timestamp_ns: a.timestamp_ns.as_ref().map(|v| gather(v, &indices)),
        scanner_id: a.scanner_id.as_ref().map(|v| gather(v, &indices)),
        scan_origins: a.scan_origins.clone(),
        grid: a.grid.filter(|_| indices.len() as u64 == c.len()),
    };
    let buf = PointBuffer::new(gather(c.x(), &indices), gather(c.y(), &indices), gather(c.z(), &indices));
    let cloud = PointCloud::new(c.frame(), buf, attrs).map_err(|_| BAD)?;
    Ok(Filtered {
        input_digest: fid_geo_types::digest_point_cloud(c).into(),
        input_points: c.len(),
        output_points: cloud.len(),
        removed: c.len() - cloud.len(),
        indices,
        cloud,
    })
}

fn sum(values: &[f64]) -> f64 {
    match values {
        [] => 0.,
        [x] => *x,
        _ => {
            let (a, b) = values.split_at(values.len() / 2);
            sum(a) + sum(b)
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum Filter {
    Statistical { k: usize, multiplier: f64 },
    Radius { radius: f64, min_count: usize },
}
pub fn remove_outliers(c: &PointCloud, q: &dyn Queries, method: Filter, mask: Option<&[bool]>) -> Result<Filtered> {
    let selected = selection(c, mask)?;
    let mut kept = Vec::new();
    match method {
        Filter::Statistical { k, multiplier } => {
            let hood = Neighbourhood::K(k);
            hood.check(1)?;
            if !multiplier.is_finite() || multiplier <= 0. {
                return Err(BAD);
            }
            if c.len() <= k as u64 || selected.is_empty() {
                return Err(Error::TooFewPoints);
            }
            let mut ds = Vec::with_capacity(selected.len());
            for &i in &selected {
                let ns = hood.neighbours(c, q, i)?;
                if ns.len() != k {
                    return Err(Error::TooFewPoints);
                }
                let mut d = 0.;
                for hit in ns {
                    d += fid_num::f::sqrt(hit.dist2).map_err(|_| Error::Numeric)?;
                }
                ds.push(d / k as f64);
            }
            let mean = sum(&ds) / ds.len() as f64;
            let sq: Vec<_> = ds.iter().map(|v| (v - mean) * (v - mean)).collect();
            let limit = mean + multiplier * fid_num::f::sqrt(sum(&sq) / ds.len() as f64).map_err(|_| Error::Numeric)?;
            if !limit.is_finite() {
                return Err(Error::Numeric);
            }
            kept.extend(selected.iter().zip(ds).filter_map(|(&i, d)| (d <= limit).then_some(i)));
        }
        Filter::Radius { radius, min_count } => {
            let hood = Neighbourhood::Radius(radius);
            hood.check(1)?;
            if min_count == 0 {
                return Err(BAD);
            }
            for &i in &selected {
                if hood.neighbours(c, q, i)?.len() >= min_count {
                    kept.push(i);
                }
            }
        }
    }
    filtered(c, &selected, &kept)
}

struct LocalPca {
    normal: V3,
    variation: f64,
    // The eigensolver receives scatter, so divide its trace by the actual neighbour count.
    population_trace: f64,
}

/// Unit normal with canonical sign and surface variation. A deficient
/// neighbourhood has no vector, even when the eigensolver supplies a basis.
fn pca(c: &PointCloud, hits: &[Neighbour], threshold: f64) -> Result<Option<LocalPca>> {
    if hits.len() < 3 {
        return Ok(None);
    }
    let pts = hits.iter().map(|h| c.point(h.index).ok_or(Error::Query)).collect::<Result<Vec<_>>>()?;
    let mean: V3 = std::array::from_fn(|k| pts.iter().map(|p| p[k]).sum::<f64>() / pts.len() as f64);
    let mut cov = [[0.; 3]; 3];
    for p in pts {
        for i in 0..3 {
            for j in 0..3 {
                cov[i][j] += (p[i] - mean[i]) * (p[j] - mean[j]);
            }
        }
    }
    let a = Mat::from_rows(&cov).map_err(|_| Error::Numeric)?;
    let eig = sym_eig(&a, 1e-14).map_err(|_| Error::Numeric)?;
    let [lo, mid, hi] = eig.values() else { return Err(Error::Numeric) };
    if *hi <= 0. || mid / hi < threshold {
        return Ok(None);
    }
    let v = eig.vectors();
    let mut n = [0.; 3];
    for (i, x) in n.iter_mut().enumerate() {
        *x = v.get(i, 0).map_err(|_| Error::Numeric)?;
    }
    let mut best = 0;
    for i in 1..3 {
        if n[i].abs().total_cmp(&n[best].abs()).is_gt() {
            best = i;
        }
    }
    if n[best] < 0. {
        n = n.map(|x| -x);
    }
    let trace = lo + mid + hi;
    if !trace.is_finite() || trace <= 0. {
        return Err(Error::Numeric);
    }
    Ok(Some(LocalPca {
        normal: n,
        variation: if *lo <= 0. { 0. } else { lo / trace },
        population_trace: trace / hits.len() as f64,
    }))
}
