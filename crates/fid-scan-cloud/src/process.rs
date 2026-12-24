//! Full-resolution cloud operations. Kernel callers supply either the GEO.INDEX
//! implementation below or the GEO.OOC adapter, with the same query order.
use fid_geo_index::{Neighbour, PointIndex};
use fid_geo_types::{AttributeSet, PointBuffer, PointCloud};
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

fn sum_sq_dev(values: &[f64], mean: f64) -> f64 {
    match values {
        [] => 0.,
        [x] => {
            let d = *x - mean;
            d * d
        }
        _ => {
            let (a, b) = values.split_at(values.len() / 2);
            sum_sq_dev(a, mean) + sum_sq_dev(b, mean)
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
            let limit = mean
                + multiplier * fid_num::f::sqrt(sum_sq_dev(&ds, mean) / ds.len() as f64).map_err(|_| Error::Numeric)?;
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

#[inline]
fn pow2_f64(k: i32) -> f64 {
    f64::from_bits(((k + 1023) as u64) << 52)
}

#[inline]
fn exponent_f64(m: f64) -> i32 {
    let b = m.to_bits();
    let biased = ((b >> 52) & 0x7FF) as i32;
    if biased == 0 {
        (63 - b.leading_zeros() as i32) - 1074
    } else {
        biased - 1023
    }
}

#[inline]
fn pow2_scale_factors_f64(e: i32) -> (f64, f64) {
    if e > 1022 {
        (pow2_f64(-1022), pow2_f64(1022 - e))
    } else if e >= -1022 {
        (pow2_f64(-e), 1.0)
    } else {
        (pow2_f64(1022), pow2_f64(-e - 1022))
    }
}

/// Zero-allocation stack 3x3 cyclic Jacobi symmetric eigensolver bit-identical to
/// `fid_num::la::sym_eig(&Mat::from_rows(cov), 1e-14)`.
///
/// Returns `(sorted_eigenvalues_asc, smallest_eigenvector_canonical_sign)`.
fn sym_eig_3x3(cov: &[[f64; 3]; 3]) -> Result<([f64; 3], V3)> {
    const U: f64 = 1.0 / 9_007_199_254_740_992.0;
    const MAX_SWEEPS: u16 = 50;

    let mut mx = 0.0_f64;
    for row in cov {
        for &x in row {
            if !x.is_finite() {
                return Err(Error::Numeric);
            }
            mx = fid_num::f::total_max(mx, x.abs()).map_err(|_| Error::Numeric)?;
        }
    }
    if mx != 0.0 && mx < f64::MIN_POSITIVE {
        return Err(Error::Numeric);
    }
    let (e, d1, d2) = if mx == 0.0 {
        (0, 1.0, 1.0)
    } else {
        let e = exponent_f64(mx);
        let (d1, d2) = pow2_scale_factors_f64(e);
        (e, d1, d2)
    };

    // Populate W from the scaled upper triangle mirrored symmetrically.
    let w00 = cov[0][0] * d1 * d2;
    let w01 = cov[0][1] * d1 * d2;
    let w02 = cov[0][2] * d1 * d2;
    let w11 = cov[1][1] * d1 * d2;
    let w12 = cov[1][2] * d1 * d2;
    let w22 = cov[2][2] * d1 * d2;
    let mut w = [w00, w01, w02, w01, w11, w12, w02, w12, w22];
    // Column-major eigenvectors initialized to identity.
    let mut v = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];

    let fro_a = fid_num::red::norm2(&w).map_err(|_| Error::Numeric)?;
    let tol_off = (3.0 * U) * fro_a;
    let floor = fro_a * pow2_f64(-600);
    let z_big = pow2_f64(256);
    let small_ratio = 0.01 * U;
    let sqrt2 = fid_num::f::sqrt(2.0).map_err(|_| Error::Numeric)?;

    let off_fro = |wm: &[f64; 9]| -> Result<f64> {
        let u_norm = fid_num::red::norm2(&[wm[1], wm[2], wm[5]]).map_err(|_| Error::Numeric)?;
        let off = u_norm * sqrt2;
        if !off.is_finite() {
            return Err(Error::Numeric);
        }
        Ok(off)
    };

    let mut cur_off = off_fro(&w)?;
    let mut converged = false;
    for sweep in 1..=MAX_SWEEPS {
        let thresh = if sweep <= 3 { cur_off / 15.0 } else { 0.0 };
        for (p, q, k) in [(0usize, 1usize, 2usize), (0, 2, 1), (1, 2, 0)] {
            let apq = w[p * 3 + q];
            let apq_abs = apq.abs();
            if apq_abs == 0.0 || apq_abs <= floor {
                continue;
            }
            if sweep <= 3 && apq_abs < thresh {
                continue;
            }
            let app = w[p * 3 + p];
            let aqq = w[q * 3 + q];
            if sweep > 3 {
                let min_diag = fid_num::f::total_min(app.abs(), aqq.abs()).map_err(|_| Error::Numeric)?;
                if apq_abs <= small_ratio * min_diag {
                    continue;
                }
            }
            let diff = aqq - app;
            let theta = diff / (2.0 * apq);
            let t = if !theta.is_finite() {
                apq / diff
            } else if theta.abs() >= z_big {
                0.5 / theta
            } else {
                let sg = if theta < 0.0 { -1.0 } else { 1.0 };
                sg / (theta.abs() + fid_num::f::sqrt(1.0 + theta * theta).map_err(|_| Error::Numeric)?)
            };
            let cs = 1.0 / fid_num::f::sqrt(1.0 + t * t).map_err(|_| Error::Numeric)?;
            let sn = cs * t;
            let tau = sn / (1.0 + cs);

            let h = t * apq;
            w[p * 3 + p] = app - h;
            w[q * 3 + q] = aqq + h;
            w[p * 3 + q] = 0.0;
            w[q * 3 + p] = 0.0;

            let g = w[k * 3 + p];
            let hk = w[k * 3 + q];
            let np = g - sn * (hk + tau * g);
            let nq = hk + sn * (g - tau * hk);
            w[k * 3 + p] = np;
            w[p * 3 + k] = np;
            w[k * 3 + q] = nq;
            w[q * 3 + k] = nq;

            for i in 0..3 {
                let vp = v[p * 3 + i];
                let vq = v[q * 3 + i];
                v[p * 3 + i] = vp - sn * (vq + tau * vp);
                v[q * 3 + i] = vq + sn * (vp - tau * vq);
            }
        }
        cur_off = off_fro(&w)?;
        if cur_off <= tol_off {
            converged = true;
            break;
        }
    }
    if !converged {
        return Err(Error::Numeric);
    }

    let scale = pow2_f64(e);
    let raw = [w[0] * scale, w[4] * scale, w[8] * scale];
    if !(raw[0].is_finite() && raw[1].is_finite() && raw[2].is_finite()) {
        return Err(Error::Numeric);
    }

    // Sort 3 eigenvalues ascending in total order, ties by original index.
    let mut order = [0usize, 1, 2];
    let less = |i: usize, j: usize| raw[i].total_cmp(&raw[j]).then(i.cmp(&j)).is_lt();
    if less(order[1], order[0]) {
        order.swap(0, 1);
    }
    if less(order[2], order[1]) {
        order.swap(1, 2);
        if less(order[1], order[0]) {
            order.swap(0, 1);
        }
    }

    let vals = [raw[order[0]], raw[order[1]], raw[order[2]]];
    let col = order[0];
    let mut n = [v[col * 3], v[col * 3 + 1], v[col * 3 + 2]];
    let mut best = 0;
    for i in 1..3 {
        if n[i].abs().total_cmp(&n[best].abs()).is_gt() {
            best = i;
        }
    }
    if n[best] < 0.0 {
        n = [-n[0], -n[1], -n[2]];
    }
    Ok((vals, n))
}

/// Unit normal with canonical sign and surface variation. A deficient
/// neighbourhood has no vector, even when the eigensolver supplies a basis.
fn pca(c: &PointCloud, hits: &[Neighbour], threshold: f64) -> Result<Option<LocalPca>> {
    if hits.len() < 3 {
        return Ok(None);
    }
    let (xs, ys, zs) = (c.x(), c.y(), c.z());
    let (mut sx, mut sy, mut sz) = (0.0_f64, 0.0_f64, 0.0_f64);
    for h in hits {
        let idx = usize::try_from(h.index).map_err(|_| Error::Query)?;
        let px = *xs.get(idx).ok_or(Error::Query)?;
        let py = *ys.get(idx).ok_or(Error::Query)?;
        let pz = *zs.get(idx).ok_or(Error::Query)?;
        sx += px;
        sy += py;
        sz += pz;
    }
    let nf = hits.len() as f64;
    let mx = sx / nf;
    let my = sy / nf;
    let mz = sz / nf;
    let (mut c00, mut c01, mut c02, mut c11, mut c12, mut c22) = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
    for h in hits {
        let idx = h.index as usize;
        let dx = *xs.get(idx).ok_or(Error::Query)? - mx;
        let dy = *ys.get(idx).ok_or(Error::Query)? - my;
        let dz = *zs.get(idx).ok_or(Error::Query)? - mz;
        c00 += dx * dx;
        c01 += dx * dy;
        c02 += dx * dz;
        c11 += dy * dy;
        c12 += dy * dz;
        c22 += dz * dz;
    }
    let cov = [[c00, c01, c02], [c01, c11, c12], [c02, c12, c22]];
    let ([lo, mid, hi], n) = sym_eig_3x3(&cov)?;
    if hi <= 0. || mid / hi < threshold {
        return Ok(None);
    }
    let trace = lo + mid + hi;
    if !trace.is_finite() || trace <= 0. {
        return Err(Error::Numeric);
    }
    Ok(Some(LocalPca { normal: n, variation: if lo <= 0. { 0. } else { lo / trace }, population_trace: trace / nf }))
}

#[cfg(test)]
mod pca_eig_tests {
    use super::*;
    use fid_num::la::{sym_eig, Mat};

    #[test]
    fn stack_sym_eig_3x3_matches_fid_num_sym_eig_bit_for_bit() -> std::result::Result<(), String> {
        let mut s = 0x5EED_CAFE_1234_5678u64;
        let mut next = || -> f64 {
            s = s.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = s;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            let u = ((z ^ (z >> 31)) >> 11) as f64 * (1.0 / 9_007_199_254_740_992.0);
            u * 2.0 - 1.0
        };

        let scales = [1e-100, 1e-12, 1.0, 1e12, 1e100];
        for case in 0..500usize {
            let sc = scales[case % scales.len()];
            let cov = if case == 0 {
                [[0.0; 3]; 3]
            } else if case == 1 {
                [[sc, 0.0, 0.0], [0.0, sc, 0.0], [0.0, 0.0, sc]]
            } else if case == 2 {
                [[sc, 0.0, 0.0], [0.0, 2.0 * sc, 0.0], [0.0, 0.0, 2.0 * sc]]
            } else {
                let a = next() * sc;
                let b = next() * sc;
                let c = next() * sc;
                let d = next() * sc;
                let e = next() * sc;
                let f = next() * sc;
                [[a, b, c], [b, d, e], [c, e, f]]
            };
            let mat = Mat::from_rows(&cov).map_err(|e| format!("mat: {e:?}"))?;
            let ref_eig = sym_eig(&mat, 1e-14).map_err(|e| format!("sym_eig: {e:?}"))?;
            let (vals, vec0) = sym_eig_3x3(&cov).map_err(|e| format!("sym_eig_3x3: {e:?}"))?;
            let rv = ref_eig.values();
            for k in 0..3 {
                assert_eq!(vals[k].to_bits(), rv[k].to_bits(), "case {case} eigenvalue {k} mismatch");
                let r_comp = ref_eig.vectors().get(k, 0).map_err(|e| format!("get: {e:?}"))?;
                assert_eq!(vec0[k].to_bits(), r_comp.to_bits(), "case {case} eigenvector {k} mismatch");
            }
        }
        Ok(())
    }
}
