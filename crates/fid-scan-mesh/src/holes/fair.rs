//! Conforming midpoint refinement and a uniform bi-Laplacian solve. Original
//! boundary edges stay fixed so the patch cannot introduce a T junction.
use crate::{edit::*, MeshOpError};
use fid_geo_types::Mesh;
use fid_num::la::{lstsq, qr_pivoted, solve_upper, Mat};
use std::collections::{BTreeMap, BTreeSet};
const FAILED: MeshOpError = MeshOpError::Op { code: "scan.mesh.fair_failed" };
type Edges = BTreeMap<[u64; 2], Vec<(usize, Tri)>>;
fn incidence(patch: &[Tri]) -> Edges {
    let mut e = Edges::new();
    for (i, &t) in patch.iter().enumerate() {
        for s in sides(t) {
            e.entry(edge(s[0], s[1])).or_default().push((i, s));
        }
    }
    e
}
fn cot(v: &[V], [a, b, c]: Tri) -> Result<f64> {
    let p = sub(point(v, a)?, point(v, c)?);
    let q = sub(point(v, b)?, point(v, c)?);
    let len = norm(cross(p, q))?;
    if len == 0. {
        return Err(FAILED);
    }
    Ok(dot(p, q) / len)
}
fn refine(patch: &mut Vec<Tri>, v: &mut Vec<V>, limit: f64) -> Result<()> {
    let start = v.len();
    let mut attempts = 0;
    loop {
        let edges = incidence(patch);
        let mut longest = None;
        for (&[a, b], pair) in &edges {
            if pair.len() != 2 {
                continue;
            }
            let length = norm(sub(point(v, a)?, point(v, b)?))?;
            if length > limit && longest.is_none_or(|(l, _, _, _)| length.total_cmp(&l).is_gt()) {
                longest = Some((length, a, b, pair));
            }
        }
        if let Some((_, a, b, pair)) = longest {
            if v.len() - start >= 100_000 {
                return Err(MeshOpError::LimitExceeded);
            }
            let id = v.len() as u64;
            let mid = scale(add(point(v, a)?, point(v, b)?), 0.5);
            if mid == point(v, a)? || mid == point(v, b)? {
                return Err(FAILED);
            }
            v.push(mid);
            for &(i, [x, y, z]) in pair {
                patch[i] = [x, id, z];
                patch.push([id, y, z]);
            }
            continue;
        }
        // An opposite angle sum above pi is equivalent to a negative cotangent sum.
        let mut flipped = false;
        for pair in edges.values() {
            let &[(i, [a, b, c]), (j, [_, _, d])] = pair.as_slice() else { continue };
            if c == d || edges.contains_key(&edge(c, d)) || norm(sub(point(v, c)?, point(v, d)?))? > limit {
                continue;
            }
            if cot(v, [a, b, c])? + cot(v, [b, a, d])? >= -1e-12 {
                continue;
            }
            let (left, right) = ([c, a, d], [c, d, b]);
            let axis = add(normal(v, patch[i])?, normal(v, patch[j])?);
            if dot(normal(v, left)?, axis) <= 0. || dot(normal(v, right)?, axis) <= 0. {
                continue;
            }
            patch[i] = left;
            patch[j] = right;
            flipped = true;
            attempts += 1;
            break;
        }
        if !flipped {
            return Ok(());
        }
        if attempts > patch.len().saturating_mul(16) {
            return Err(FAILED);
        }
    }
}

// A quadratic graph is biharmonic in its tangent coordinates. Use it as
// a lifting of the measured boundary data and solve the uniform bi-Laplacian
// for the residual. Without this step, nonuniform patch valences introduce
// artificial normal curvature even on an exact quadratic cap.
struct Lifting {
    origin: V,
    x: V,
    y: V,
    normal: V,
    height: [f64; 6],
}
impl Lifting {
    fn terms(&self, p: V) -> [f64; 6] {
        let d = sub(p, self.origin);
        let (x, y) = (dot(d, self.x), dot(d, self.y));
        [1., x, y, x * x, x * y, y * y]
    }
    fn offset(&self, p: V) -> V {
        let h = self.height.iter().zip(self.terms(p)).map(|(a, b)| a * b).sum();
        scale(self.normal, h)
    }
    fn fit(v: &[V], patch: &[Tri], base: usize, ring: &Adjacency) -> Result<Option<Self>> {
        let rim = patch.iter().flatten().map(|&i| i as usize).filter(|&i| i < base).collect::<BTreeSet<_>>();
        let mut fixed = rim.clone();
        for &i in &rim {
            fixed.extend(ring.neighbors(i).iter().copied().filter(|&j| j < base));
        }
        if rim.len() < 3 || fixed.len() < 6 {
            return Ok(None);
        }
        let origin = scale(rim.iter().fold([0.; 3], |acc, &i| add(acc, v[i])), 1. / rim.len() as f64);
        let mut axis = [0.; 3];
        for &t in patch {
            axis = add(axis, normal(v, t)?);
        }
        let len = norm(axis)?;
        if len == 0. {
            return Ok(None);
        }
        let n = scale(axis, 1. / len);
        let reference = if n[0].abs() < 0.8 { [1., 0., 0.] } else { [0., 1., 0.] };
        let tangent = cross(n, reference);
        let x = scale(tangent, 1. / norm(tangent)?);
        let mut size = 0f64;
        for &i in &fixed {
            let d = norm(sub(v[i], origin))?;
            if d > size {
                size = d;
            }
        }
        if size == 0. {
            return Ok(None);
        }
        let mut fit =
            Self { origin, x: scale(x, 1. / size), y: scale(cross(n, x), 1. / size), normal: n, height: [0.; 6] };
        let mut a = Vec::new();
        let mut b = Vec::new();
        for i in fixed {
            a.extend(fit.terms(v[i]));
            b.push(dot(n, sub(v[i], origin)));
        }
        let design = Mat::new(b.len(), 6, a).map_err(|_| FAILED)?;
        // Non-graph rims (for example a vertical return wall) may not
        // constrain a quadratic. Fall back to the unlifted system there.
        let Ok(solution) = lstsq(&design, &b, 1e-10) else {
            return Ok(None);
        };
        if solution.diag.rank != 6 {
            return Ok(None);
        }
        fit.height = solution.x.try_into().map_err(|_| FAILED)?;
        Ok(Some(fit))
    }
}

type Sparse = Vec<BTreeMap<usize, f64>>;

struct Csr {
    offsets: Vec<usize>,
    cols: Vec<usize>,
    vals: Vec<f64>,
    diag: Vec<f64>,
}
impl Csr {
    fn from_sparse(a: &Sparse) -> Result<Self> {
        let n = a.len();
        let nnz: usize = a.iter().map(BTreeMap::len).sum();
        let mut offsets = Vec::with_capacity(n + 1);
        let mut cols = Vec::with_capacity(nnz);
        let mut vals = Vec::with_capacity(nnz);
        let mut diag = Vec::with_capacity(n);
        offsets.push(0);
        for (i, row) in a.iter().enumerate() {
            let d = row.get(&i).copied().filter(|d| *d > 0.).ok_or(FAILED)?;
            diag.push(d);
            for (&j, &x) in row {
                cols.push(j);
                vals.push(x);
            }
            offsets.push(cols.len());
        }
        Ok(Self { offsets, cols, vals, diag })
    }
    fn spmv(&self, p: &[f64], out: &mut [f64]) {
        for (i, slot) in out.iter_mut().enumerate() {
            let mut sum = 0.0;
            let start = self.offsets[i];
            let end = self.offsets[i + 1];
            for k in start..end {
                sum += self.vals[k] * p[self.cols[k]];
            }
            *slot = sum;
        }
    }
    fn solve_cg(&self, b: &[f64]) -> Result<Vec<f64>> {
        let n = b.len();
        let mut x = vec![0.0; n];
        let mut r = b.to_vec();
        let mut z = vec![0.0; n];
        for i in 0..n {
            z[i] = r[i] / self.diag[i];
        }
        let mut p = z.clone();
        let mut ap = vec![0.0; n];
        let mut rho = inner(&r, &p);
        for _ in 0..500 {
            if rho == 0. {
                break;
            }
            self.spmv(&p, &mut ap);
            let alpha = rho / inner(&p, &ap);
            if !alpha.is_finite() {
                return Err(FAILED);
            }
            let mut next = 0.0;
            for i in 0..n {
                x[i] += alpha * p[i];
                r[i] -= alpha * ap[i];
                let zi = r[i] / self.diag[i];
                z[i] = zi;
                next += r[i] * zi;
            }
            let beta = next / rho;
            for i in 0..n {
                p[i] = z[i] + beta * p[i];
            }
            rho = next;
        }
        Ok(x)
    }
}

fn inner(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

pub fn fair_patch(mesh: &Mesh, patch: &mut Vec<Tri>, target: f64, v: &mut Vec<V>) -> Result<f64> {
    if !positive(target) || (v.len() as u64) < mesh.vertex_count() {
        return Err(BAD);
    }
    let base = v.len();
    for &t in patch.iter() {
        if t.iter().any(|&i| i >= base as u64) {
            return Err(BAD);
        }
    }
    refine(patch, v, target * (4. / 3.))?;
    let n = v.len() - base;
    if n > 0 {
        let ring = adjacency(v.len(), mesh.triangles().chain(patch.iter().copied()))?;
        let lifting = Lifting::fit(v, patch, base, &ring)?;
        let offset = |p: V| lifting.as_ref().map_or([0.; 3], |m| m.offset(p));
        let mut a = vec![BTreeMap::new(); n];
        let mut rhs = vec![[0.; 3]; n];
        let mut free = Vec::with_capacity(16);
        // Assemble L^T L from every row touching an interior vertex, including
        // boundary rows with the outside one-ring held at measured positions.
        for i in 0..ring.len() {
            let ns = ring.neighbors(i);
            if i < base && !ns.iter().any(|&j| j >= base) {
                continue;
            }
            if ns.is_empty() {
                return Err(FAILED);
            }
            let mut fixed = [0.; 3];
            free.clear();
            let inv_deg = -1. / ns.len() as f64;
            for (j, w) in std::iter::once((i, 1.)).chain(ns.iter().map(|&j| (j, inv_deg))) {
                if j < base {
                    fixed = add(fixed, scale(sub(v[j], offset(v[j])), w));
                } else {
                    free.push((j - base, w));
                }
            }
            for &(k, w) in &free {
                for &(j, t) in &free {
                    *a[k].entry(j).or_default() += w * t;
                }
                rhs[k] = sub(rhs[k], scale(fixed, w));
            }
        }
        let qr_fac = if n <= 3000 {
            let mut data = vec![0.; n * n];
            for (i, row) in a.iter().enumerate() {
                for (&j, &x) in row {
                    data[i * n + j] = x;
                }
            }
            let mat = Mat::new(n, n, data).map_err(|_| FAILED)?;
            let q = qr_pivoted(&mat, 1e-14).map_err(|_| FAILED)?;
            if q.diag().rank < n {
                return Err(FAILED);
            }
            let r = q.r().map_err(|_| FAILED)?;
            Some((q, r))
        } else {
            None
        };
        let csr = if qr_fac.is_none() { Some(Csr::from_sparse(&a)?) } else { None };
        let mut b = vec![0.0; n];
        for k in 0..3 {
            for (slot, row) in b.iter_mut().zip(&rhs) {
                *slot = row[k];
            }
            let sol = if let Some((q, r)) = &qr_fac {
                let c = q.apply_qt(&b).map_err(|_| FAILED)?;
                let y = solve_upper(r, &c[..n], 1e-14).map_err(|_| FAILED)?;
                let mut x = vec![0.0; n];
                for (&p, &yi) in q.perm().iter().zip(&y) {
                    x[p] = yi;
                }
                x
            } else if let Some(csr) = &csr {
                csr.solve_cg(&b)?
            } else {
                return Err(FAILED);
            };
            for (p, x) in v[base..].iter_mut().zip(sol) {
                if !x.is_finite() {
                    return Err(FAILED);
                }
                p[k] = x;
            }
        }
        for p in &mut v[base..] {
            *p = add(*p, offset(*p));
        }
    }
    patch.iter().try_fold(0., |sum, &t| Ok(sum + area(v, t)?))
}
