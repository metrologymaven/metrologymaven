//! The section of a whole CAD body, joined over its edges (spec node `KRN.CONS.DERIV.SECT.CMD`).
//!
//! The pieces of [`cut_analytic_face`] end on edges of the body. Two faces that share an edge have the
//! same end there bit for bit. Where the plane passes through a corner the ends come from different
//! edges; they are joined within the distance threshold, but at least within [`CORNER_TOL_M`]. An edge
//! that lies in the plane is a piece of both of its faces; one is kept.
//!
//! Chains start at ends that an odd number of pieces share, in the order in which the ends were found,
//! then come the closed curves. Where more than two pieces meet the piece found first is taken.
use super::*;
use crate::contract::ConstructError;
use fid_fit::contract::V3;
use fid_geo_cad::{derive_pcurves, Body, FaceIx, DEFAULT_TOL_M};
use fid_num::{f, red};
use std::collections::{BTreeMap, BTreeSet};

/// Ends this close are one corner, in metres.
pub const CORNER_TOL_M: f64 = 1e-9;

fn distance(a: V3, b: V3) -> Result<f64, ConstructError> {
    let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    Ok(f::sqrt(red::dot(&d, &d)?)?)
}

/// The places where pieces end.
struct Corners {
    points: Vec<V3>,
    exact: BTreeMap<[u64; 3], usize>,
    tolerance: f64,
}
impl Corners {
    fn number(&mut self, p: V3) -> Result<usize, ConstructError> {
        let key = p.map(|x| (x + 0.0).to_bits());
        if let Some(i) = self.exact.get(&key) {
            return Ok(*i);
        }
        let mut near = None;
        for (i, q) in self.points.iter().enumerate() {
            let d = distance(p, *q)?;
            if d <= self.tolerance && near.is_none_or(|(_, best)| d < best) {
                near = Some((i, d));
            }
        }
        let i = match near {
            Some((i, _)) => i,
            None => {
                self.points.push(p);
                self.points.len() - 1
            }
        };
        self.exact.insert(key, i);
        Ok(i)
    }
}

/// The curves in which `plane` cuts the chosen faces of a body, or all of them.
///
/// # Errors
///
/// `open_outline` when a body with closed shells, cut whole, has an outline that does not close: then a
/// crossing was missed. `PlaneMissesSurface` when it cuts none, `face_filter` for a face the body does not have, and what
/// [`cut_analytic_face`] refuses, among it a face that lies in the plane.
pub fn cut_cad_body(
    body: &Body,
    faces: Option<&[FaceIx]>,
    plane: &SectionPlane,
    params: &SectionParams,
) -> Result<SectionResult, ConstructError> {
    let chosen: BTreeSet<FaceIx> = match faces {
        Some(list) => {
            if list.iter().any(|f| body.face(*f).is_none()) {
                return Err(ConstructError::InvalidParams { field: "face_filter" });
            }
            list.iter().copied().collect()
        }
        None => body
            .faces()
            .iter()
            .filter_map(|f| match body.lookup(f.id()) {
                Some(fid_geo_cad::EntityIx::Face(ix)) => Some(ix),
                _ => None,
            })
            .collect(),
    };
    if chosen.is_empty() {
        return Err(plane_misses_surface());
    }
    // Cut whole, a body whose shells are closed has closed outlines.
    let solid = chosen.len() == body.faces().len() && body.shells().iter().all(|s| s.closed());
    let pcurves = derive_pcurves(body, DEFAULT_TOL_M).map_err(|e| pcurve_error(&e))?;
    let mut branches = Vec::new();
    let mut open: Vec<(FaceSegment, [usize; 2])> = Vec::new();
    // Edges that lie in the plane; alone they are where the body only touches it.
    let mut touching: Vec<bool> = Vec::new();
    let threshold = params.distance_threshold_m();
    let mut corners = Corners {
        points: Vec::new(),
        exact: BTreeMap::new(),
        tolerance: if threshold > CORNER_TOL_M { threshold } else { CORNER_TOL_M },
    };
    for face in chosen {
        for piece in cut_analytic_face(body, &pcurves, face, plane, params)? {
            if piece.closed {
                let source_ids = vec![piece.face_id; piece.uv.len()];
                branches.push(SectionBranch { closed: true, uv: piece.uv, xyz: piece.xyz, source_ids });
                continue;
            }
            let (Some(a), Some(b)) = (piece.xyz.first(), piece.xyz.last()) else { continue };
            let ends = [corners.number(*a)?, corners.number(*b)?];
            let mut twin = false;
            for ((other, theirs), touching) in open.iter().zip(&mut touching) {
                let same = *theirs == ends || [theirs[1], theirs[0]] == ends;
                if same && distance(middle(other)?, middle(&piece)?)? <= CORNER_TOL_M {
                    twin = true;
                    *touching = true;
                }
            }
            if !twin {
                open.push((piece, ends));
                touching.push(false);
            }
        }
    }
    let mut at: Vec<Vec<usize>> = vec![Vec::new(); corners.points.len()];
    for (i, (_, ends)) in open.iter().enumerate() {
        ends.iter().for_each(|e| at[*e].push(i));
    }
    let mut used = vec![false; open.len()];
    let odd: Vec<usize> = (0..at.len()).filter(|c| at[*c].len() % 2 == 1).collect();
    for start in odd.into_iter().chain(0..corners.points.len()) {
        loop {
            let mut here = start;
            let mut only_touching = true;
            let mut branch = SectionBranch { closed: false, uv: Vec::new(), xyz: Vec::new(), source_ids: Vec::new() };
            while let Some(&i) = at[here].iter().find(|i| !used[**i]) {
                used[i] = true;
                only_touching &= touching[i];
                let (piece, ends) = &open[i];
                let forward = ends[0] == here;
                here = if forward { ends[1] } else { ends[0] };
                let mut points: Vec<([f64; 2], V3)> = piece.uv.iter().copied().zip(piece.xyz.iter().copied()).collect();
                if !forward {
                    points.reverse();
                }
                branch.source_ids.extend(std::iter::repeat_n(piece.face_id, points.len().saturating_sub(1)));
                let skip = usize::from(!branch.uv.is_empty());
                for (q, p) in points.into_iter().skip(skip) {
                    branch.uv.push(q);
                    branch.xyz.push(p);
                }
                if here == start {
                    break;
                }
            }
            if branch.uv.is_empty() {
                break;
            }
            if here == start {
                branch.closed = true;
                branch.uv.pop();
                branch.xyz.pop();
            }
            if solid && !branch.closed && !only_touching {
                return Err(ConstructError::InvalidFeature { index: None, code: "open_outline" });
            }
            branches.push(branch);
        }
    }
    if branches.is_empty() {
        return Err(plane_misses_surface());
    }
    SectionResult::new(*plane, branches)
}

/// The point halfway along the list of vertices; for a line of two the middle between them.
fn middle(piece: &FaceSegment) -> Result<V3, ConstructError> {
    let n = piece.xyz.len();
    let missing = ConstructError::InvalidFeature { index: None, code: "empty_piece" };
    match (piece.xyz.get((n.saturating_sub(1)) / 2), piece.xyz.get(n / 2)) {
        (Some(a), Some(b)) => Ok(std::array::from_fn(|k| 0.5 * (a[k] + b[k]))),
        _ => Err(missing),
    }
}
