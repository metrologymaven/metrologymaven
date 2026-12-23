//! Whether a body can be measured against, asked with the same geometry a comparison uses.
//!
//! **Blind faces.** A face without a decidable boundary, or of a kind that has no projection, makes a
//! comparison fail only when it runs. Every face is projected onto once here, so that the import can
//! name it.
//!
//! **Material side.** The sign of a deviation says on which side of a face the material is. Two flags of
//! the file decide that, the sense of the face and the direction of its bounds, and nothing in the file
//! says that they are right. Three rules, each true of every solid:
//! - The bound of a face goes round it with the material of the face on its left. The area it encloses
//!   says so, and on a plane, a cylinder and a cone the face must not go on without an end.
//! - Two faces of a closed shell run along a common edge in opposite directions
//!   (the plan of the body looks at that).
//! - From far away one sees the outside of the outer shell, and the inside of the shell of a void.
//!
//! Faces on surfaces without an end have a rule of their own ([`super::region`]).

use std::collections::{BTreeMap, BTreeSet};

use fid_geo_cad::{
    classify_uv, Adjacency, Body, EntityIx, Face, FaceIx, Pcurves, Sense, TopologyId, TrimClass, TrimIndex,
    DEFAULT_TOL_M,
};
use fid_geo_dist::{FaceError, FaceHit, FaceProjection, FaceProjector, FaceQueryOptions, Incid, SignStatus};
use fid_geo_nurbs::{AnalyticSurface, Curve, Surface};

use super::extent::{Corners, Indexes};
use super::region::{regions, Regions};
use super::{BrepError, Run};
use crate::geom::place::{dot, sub};

/// Directions from the middle of a body to the points from which it is looked at. They are no axes, so
/// that the nearest point is seldom an edge between faces that lie along them.
const LOOKS: [[f64; 3]; 14] = [
    [1.0, 0.13, 0.07],
    [-1.0, 0.11, -0.17],
    [0.19, 1.0, 0.05],
    [-0.03, -1.0, 0.23],
    [0.12, -0.16, 1.0],
    [0.21, 0.09, -1.0],
    [0.9, 0.7, 0.8],
    [-0.7, 0.8, 0.9],
    [0.8, -0.9, 0.7],
    [0.7, 0.9, -0.8],
    [-0.8, -0.7, 0.9],
    [-0.9, 0.8, -0.7],
    [0.8, -0.7, -0.9],
    [-0.7, -0.9, -0.8],
];
/// Looks that agree before no more are needed.
const ENOUGH: usize = 5;
/// An area smaller than this part of its terms has no sign.
const NO_AREA: f64 = 1e-9;

/// What [`look`] found.
#[derive(Debug, Default)]
pub(super) struct Sides {
    /// Faces that no point can be projected onto, with the reason.
    pub blind: Vec<(u64, &'static str)>,
    /// Faces whose sense and bounds contradict each other.
    pub turned: BTreeSet<u64>,
    /// Those that are the wrong part of a surface without an end, told by their own seam or the end of a tube.
    pub proven: BTreeSet<u64>,
    /// Faces that are the larger part of a surface without an end, when the shape does not say that this
    /// part is meant.
    pub unsure: BTreeSet<u64>,
    /// Faces that are half of such a surface, when the shape does not say which half is meant.
    pub half: BTreeSet<u64>,
    /// All faces on such a surface of which the shape does not say which part is meant.
    pub open: BTreeSet<u64>,
    /// Faces that show the wrong side while others of their shell show the right one. The turned one can
    /// be a neighbour, so they are named only when nothing else names it.
    pub shown: BTreeSet<u64>,
    /// Closed shells that show their inside as a whole, by place.
    pub inside_out: BTreeSet<usize>,
    /// Closed shells of which it is not known what they show.
    pub unseen: BTreeSet<usize>,
}

fn number(id: &TopologyId) -> Option<u64> {
    let TopologyId::Imported(label) = id else { return None };
    label.as_str().strip_prefix('#')?.parse().ok()
}

/// A stable word for why a face takes no projection.
fn reason(e: &FaceError) -> &'static str {
    match e {
        FaceError::Trim(_) | FaceError::Pcurve(_) => "boundary_undecided",
        FaceError::Unsupported(_) => "surface_unsupported",
        FaceError::NonConvergence { .. } => "no_closest_point",
        _ => "not_evaluated",
    }
}

/// Whether the bounds of a face run the wrong way round for its sense; `None` when they do not say.
fn contradicts(face: &Face, index: &TrimIndex) -> Option<bool> {
    if index.undecidable().is_some() || index.segments().is_empty() {
        return None;
    }
    let mut lo = [f64::INFINITY; 2];
    let mut hi = [f64::NEG_INFINITY; 2];
    let (mut area, mut terms) = (0.0f64, 0.0f64);
    let mut closed = true;
    let mut ends: Option<(usize, [f64; 2], [f64; 2])> = None;
    let origin = index.segments().first()?.a;
    let meets = |a: [f64; 2], b: [f64; 2]| (0..2).all(|k| (a[k] - b[k]).abs() <= 1e-6 * (1.0 + a[k].abs()));
    for g in index.segments() {
        for k in 0..2 {
            lo[k] = lo[k].min(g.bbox[0][k]);
            hi[k] = hi[k].max(g.bbox[1][k]);
        }
        let [a, b] = [g.a, g.b].map(|p| [p[0] - origin[0], p[1] - origin[1]]);
        area += a[0] * b[1] - a[1] * b[0];
        terms += (a[0] * b[1]).abs() + (a[1] * b[0]).abs();
        ends = match ends {
            Some((l, first, _)) if l == g.loop_ix => Some((l, first, g.b)),
            Some((_, first, last)) => {
                closed &= meets(first, last);
                Some((g.loop_ix, g.a, g.b))
            }
            None => Some((g.loop_ix, g.a, g.b)),
        };
    }
    closed &= ends.is_some_and(|(_, first, last)| meets(first, last));
    // On a sphere or a torus a bound can also go round what is not the face: a ball with a window.
    let surface = face.surface();
    let endless = match (surface.as_analytic(), surface.as_nurbs()) {
        (Some(a), _) => !matches!(a, AnalyticSurface::Sphere(_) | AnalyticSurface::Torus(_)),
        (_, Some(n)) => !n.periodic_u() && !n.periodic_v(),
        _ => false,
    };
    if endless && closed && area.is_finite() && area.abs() > NO_AREA * terms {
        return Some((area > 0.0) != (face.sense() == Sense::Same));
    }
    // A bound that goes round the surface: what lies beyond the last one is no part of the face.
    let span = 1.0f64.max(hi[1] - lo[1]);
    let beyond: &[f64] = match face.surface().as_analytic()? {
        AnalyticSurface::Cylinder(_) => &[hi[1] + span, lo[1] - span],
        AnalyticSurface::Cone(c) => {
            let tip = -c.radius() / fid_num::f::tan(c.half_angle()).ok()?;
            if lo[1] >= tip - DEFAULT_TOL_M {
                &[hi[1] + span]
            } else if hi[1] <= tip + DEFAULT_TOL_M {
                &[lo[1] - span]
            } else {
                return None;
            }
        }
        _ => return None,
    };
    let u = (lo[0] + hi[0]) * 0.5;
    let mut endless = false;
    for &v in beyond {
        match classify_uv(index, u, v, DEFAULT_TOL_M) {
            Ok(TrimClass::Outside) => {}
            Ok(TrimClass::Inside) => endless = true,
            _ => return None,
        }
    }
    Some(endless)
}

/// A point on the boundary of a face, or on its surface when it has none.
fn point_of(body: &Body, face: &Face) -> Option<[f64; 3]> {
    for &l in face.loops() {
        for &c in body.r#loop(l)?.coedges() {
            let e = body.edge(body.coedge(c)?.edge())?;
            let [t0, t1] = e.param_range();
            let t = t0 + (t1 - t0) * 0.375;
            let curve = e.curve()?;
            let at = match (curve.as_analytic(), curve.as_nurbs()) {
                (Some(a), _) => a.eval(t, 0),
                (_, Some(n)) => n.eval(t, 0),
                _ => continue,
            };
            return Some(at.ok()?.p);
        }
    }
    let s = face.surface();
    match (s.as_analytic(), s.as_nurbs()) {
        (Some(a), _) => Some(a.eval(0.7, 0.3, 0).ok()?.p),
        (_, Some(n)) => {
            let ((u0, u1), (v0, v1)) = n.domain();
            Some(n.eval(u0 + (u1 - u0) * 0.375, v0 + (v1 - v0) * 0.375, 0).ok()?.p)
        }
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
/// Looks at `body`, which lies within the corners given. Its first `outer` shells are seen from outside, the
/// others are around voids. `off` is how far edges lie from their faces at most, in metres.
pub(super) fn look(
    run: &mut Run<'_>,
    body: &Body,
    pcurves: &Pcurves,
    (lo, hi): Corners,
    outer: usize,
    entity: u64,
    mut indexes: Indexes,
    off: f64,
) -> Result<Sides, BrepError> {
    let mut out = Sides::default();
    let mut ready: Vec<(FaceIx, FaceProjector<'_>)> = Vec::new();
    let mut against: BTreeSet<FaceIx> = BTreeSet::new();
    for f in body.faces() {
        run.step(number(f.id()).unwrap_or(entity), 0)?;
        let Some(EntityIx::Face(ix)) = body.lookup(f.id()) else { continue };
        let n = number(f.id()).unwrap_or(entity);
        let at = point_of(body, f);
        // A little beside the surface, as a measured point is.
        let probe = at.map(|p| [p[0] + 1e-5, p[1] - 0.7e-5, p[2] + 0.4e-5]);
        let made = match indexes.remove(&ix) {
            Some(index) => FaceProjector::with_index(body, ix, index),
            None => FaceProjector::new(body, pcurves, ix),
        };
        // A point beside the boundary can have an answer though nobody knows what the face is.
        if made.as_ref().is_ok_and(|to| to.index().undecidable().is_some()) {
            out.blind.push((n, "boundary_undecided"));
            continue;
        }
        let tried = made.and_then(|to| {
            if let Some(p) = probe {
                to.project(p, FaceQueryOptions::default())?;
            }
            Ok(to)
        });
        match tried {
            Ok(to) => {
                if contradicts(f, to.index()) == Some(true) {
                    out.turned.insert(n);
                    against.insert(ix);
                }
                ready.push((ix, to));
            }
            Err(e) => out.blind.push((n, reason(&e))),
        }
    }
    run.step(entity, 0)?;
    let known: BTreeMap<FaceIx, &TrimIndex> = ready.iter().map(|(ix, to)| (*ix, to.index())).collect();
    let Regions { turned, proven, open, large, half } = regions(body, pcurves, &known, &against, off);
    let numbers = |set: BTreeSet<FaceIx>| -> Vec<u64> {
        set.into_iter().filter_map(|ix| Some(body.face(ix).map(|f| number(f.id()))?.unwrap_or(entity))).collect()
    };
    out.turned.extend(numbers(turned));
    out.proven.extend(numbers(proven));
    out.open.extend(numbers(open));
    out.unsure.extend(numbers(large));
    out.half.extend(numbers(half));
    let Ok(incid) = Incid::from_parts(Adjacency::build(body), pcurves.clone()) else { return Ok(out) };
    let middle = [0, 1, 2].map(|k| (lo[k] + hi[k]) * 0.5);
    let d = sub(hi, lo);
    let far = fid_num::f::sqrt(dot(d, d)).unwrap_or(f64::NAN);
    if !(far.is_finite() && far > 0.0) {
        return Ok(out);
    }
    for (place, shell) in body.shells().iter().enumerate().filter(|(_, s)| s.closed()) {
        let mine: Vec<_> = ready.iter().filter(|(ix, _)| shell.faces().contains(ix)).collect();
        let whole = mine.len() == shell.faces().len();
        let should = if place < outer { SignStatus::Outside } else { SignStatus::Inside };
        let (mut right, mut wrong) = (0usize, BTreeSet::new());
        let mut wrongs = 0usize;
        for look in LOOKS {
            run.step(entity, 0)?;
            let p = [0, 1, 2].map(|k| middle[k] + far * look[k]);
            let Some(hit) = nearest(&mine, p) else { continue };
            let Ok(signed) = incid.signed(p, &hit) else { continue };
            match signed.status {
                s if s == should => right += 1,
                SignStatus::Outside | SignStatus::Inside => {
                    wrongs += 1;
                    wrong.extend(number(&hit.face));
                }
                _ => {}
            }
            if (right == 0 && wrongs >= ENOUGH) || (wrongs == 0 && right >= ENOUGH) {
                break;
            }
        }
        match (right, wrongs) {
            // With a blind face no comparison is made, so there is no sign to doubt.
            (0, 0) if !whole => {}
            (0, 0) => {
                out.unseen.insert(place);
            }
            (_, 0) => {}
            (0, _) => {
                out.inside_out.insert(place);
            }
            _ if whole => out.shown.extend(wrong),
            // Behind a face that is missing here the inside of another one can be seen.
            _ => {}
        }
    }
    Ok(out)
}

/// The closest point of `faces`; faces that do not answer are passed over.
fn nearest(faces: &[&(FaceIx, FaceProjector<'_>)], p: [f64; 3]) -> Option<FaceHit> {
    let mut best: Option<FaceHit> = None;
    for (_, to) in faces {
        let options =
            FaceQueryOptions { max_distance: best.as_ref().map(|b| b.distance), ..FaceQueryOptions::default() };
        if let Ok(FaceProjection::Hit(h)) = to.project(p, options) {
            if best.as_ref().is_none_or(|b| h.distance < b.distance) {
                best = Some(h);
            }
        }
    }
    best
}
