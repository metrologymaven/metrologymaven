//! Local PCA normal and surface-variation (curvature proxy) estimation via `fid-geo-index` k-d
//! tree and `fid_num::la::sym_eig` (pure KNP-1).

use fid_geo_index::PointTree;
use fid_geo_types::PointBuffer;
use fid_num::la::{sym_eig, Mat};

use crate::error::SegmentError;
use crate::geom::{dot3, exponent, finite3, scale2, sub3, unit3, V3};

/// Minimum eigenvalue gap ratio `(l1 - l0) / l2` for a local PCA normal to be considered
/// well-defined (matches `ALN.PRE.GLOBAL.SAMPLE`).
pub const NORMAL_GAP_MIN: f64 = 1e-3;

/// Per-point local differential geometry used by the multi-primitive proposer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LocalGeometry {
    /// Unit surface normal (caller-provided or local PCA eigenvector of smallest eigenvalue).
    pub normal: Option<V3>,
    /// Surface variation `l0 / (l0 + l1 + l2)` in `[0, 1/3]`: near 0 on flat planes, larger on
    /// curved surfaces and edges.
    pub surface_variation: f64,
}

/// Estimates local PCA normals and surface variation for every point in `points`.
/// If `caller_normals` is provided, each validated unit normal is used directly (while still
/// computing local surface variation from PCA).
pub(crate) fn estimate_local_geometry(
    points: &[V3],
    caller_normals: Option<&[V3]>,
    tree: &PointTree,
    buf: &PointBuffer,
    k_neighbors: usize,
) -> Result<Vec<LocalGeometry>, SegmentError> {
    let n = points.len();
    let mut out = Vec::new();
    out.try_reserve_exact(n).map_err(|_| SegmentError::AllocationFailed)?;

    let k = if k_neighbors < n { k_neighbors } else { n };
    for (idx, &p) in points.iter().enumerate() {
        let neigh = tree.knn(buf, p, k).map_err(SegmentError::Index)?;
        let caller_n = caller_normals.and_then(|ns| ns.get(idx).copied());

        if neigh.len() < 3 {
            out.push(LocalGeometry { normal: caller_n, surface_variation: 0.0 });
            continue;
        }

        // Local centroid of k-NN neighborhood in ascending k-NN order.
        let mut cx = 0.0_f64;
        let mut cy = 0.0_f64;
        let mut cz = 0.0_f64;
        let mut count = 0usize;
        for nb in &neigh {
            let ni = nb.index as usize;
            if let Some(&q) = points.get(ni) {
                cx += q[0];
                cy += q[1];
                cz += q[2];
                count += 1;
            }
        }
        if count < 3 {
            out.push(LocalGeometry { normal: caller_n, surface_variation: 0.0 });
            continue;
        }
        let inv_c = 1.0 / (count as f64);
        let centroid = [cx * inv_c, cy * inv_c, cz * inv_c];
        if !finite3(centroid) {
            return Err(SegmentError::NanInput { field: "local_centroid" });
        }

        let mut max_abs = 0.0_f64;
        for nb in &neigh {
            if let Some(&q) = points.get(nb.index as usize) {
                let d = sub3(q, centroid);
                for x in d {
                    if !x.is_finite() {
                        return Err(SegmentError::NanInput { field: "local_offset" });
                    }
                    let a = x.abs();
                    if a > max_abs {
                        max_abs = a;
                    }
                }
            }
        }
        if max_abs == 0.0 {
            out.push(LocalGeometry { normal: caller_n, surface_variation: 0.0 });
            continue;
        }

        let shift = -exponent(max_abs);
        let mut c00 = 0.0_f64;
        let mut c01 = 0.0_f64;
        let mut c02 = 0.0_f64;
        let mut c11 = 0.0_f64;
        let mut c12 = 0.0_f64;
        let mut c22 = 0.0_f64;
        for nb in &neigh {
            if let Some(&q) = points.get(nb.index as usize) {
                let d = sub3(q, centroid);
                let d0 = scale2(d[0], shift);
                let d1 = scale2(d[1], shift);
                let d2 = scale2(d[2], shift);
                c00 += d0 * d0;
                c01 += d0 * d1;
                c02 += d0 * d2;
                c11 += d1 * d1;
                c12 += d1 * d2;
                c22 += d2 * d2;
            }
        }

        let mut cov_data = Vec::new();
        cov_data.try_reserve_exact(9).map_err(|_| SegmentError::AllocationFailed)?;
        cov_data.extend_from_slice(&[c00, c01, c02, c01, c11, c12, c02, c12, c22]);
        let cov = match Mat::new(3, 3, cov_data) {
            Ok(m) => m,
            Err(_) => {
                out.push(LocalGeometry { normal: caller_n, surface_variation: 0.0 });
                continue;
            }
        };
        let eig = match sym_eig(&cov, 0.0) {
            Ok(e) => e,
            Err(_) => {
                out.push(LocalGeometry { normal: caller_n, surface_variation: 0.0 });
                continue;
            }
        };
        let vals = eig.values();
        let l0 = if vals[0] > 0.0 { vals[0] } else { 0.0 };
        let l1 = if vals[1] > 0.0 { vals[1] } else { 0.0 };
        let l2 = if vals[2] > 0.0 { vals[2] } else { 0.0 };
        let tr = (l0 + l1) + l2;
        let surface_variation = if tr > 0.0 && tr.is_finite() { l0 / tr } else { 0.0 };

        let normal = if let Some(cn) = caller_n {
            Some(cn)
        } else if l2 > 0.0 && (l1 - l0) > NORMAL_GAP_MIN * l2 {
            let v0 = [
                eig.vectors().get(0, 0).unwrap_or(0.0),
                eig.vectors().get(1, 0).unwrap_or(0.0),
                eig.vectors().get(2, 0).unwrap_or(0.0),
            ];
            let mut u = unit3(v0);
            // Canonicalize sign deterministically (positive largest-magnitude component).
            if let Some(mut nv) = u {
                let mut best_k = 0usize;
                let mut best_a = nv[0].abs();
                if nv[1].abs() > best_a {
                    best_k = 1;
                    best_a = nv[1].abs();
                }
                if nv[2].abs() > best_a {
                    best_k = 2;
                }
                if nv[best_k] < 0.0 {
                    nv = [-nv[0], -nv[1], -nv[2]];
                }
                // Guard dot3 finite.
                if dot3(nv, nv).is_finite() {
                    u = Some(nv);
                }
            }
            u
        } else {
            None
        };

        out.push(LocalGeometry { normal, surface_variation });
    }

    Ok(out)
}
