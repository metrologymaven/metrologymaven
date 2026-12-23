//! Where a NURBS face bends: at a knot line of full multiplicity its two sides can meet at an angle, inside
//! the face, with no edge there. The joints of smooth arcs have such knots too and do not bend.

use fid_geo_cad::FaceIx;

use super::{cross3, dot3, norm3, scale3, sub3, unit3, Incid, IncidError, Incident, Surf, Undefined, V3};
use super::{SignUndefined, FALLBACK_REL, SEAM_TOL_M};

/// Two sides whose normals differ by less than this sine do not bend.
const BENDS: f64 = 1e-6;

/// The knots of full multiplicity next to `x` inside the domain, with the way to a place inside the span on
/// either side of each.
fn joints(knots: &[f64], p: usize, (lo, hi): (f64, f64), x: f64) -> Vec<(f64, [f64; 2])> {
    let mut out: Vec<(f64, [f64; 2])> = Vec::new();
    for (i, &k) in knots.iter().enumerate() {
        let full = k > lo && k < hi && knots.get(i..i + p).is_some_and(|w| w.iter().all(|&y| y == k));
        if !full || out.last().is_some_and(|l| l.0 == k) {
            continue;
        }
        let far = FALLBACK_REL * (hi - lo);
        let step = |other: Option<f64>| {
            let quarter = other.map_or(far, |o| (o - k).abs() / 4.0);
            if quarter < far {
                quarter
            } else {
                far
            }
        };
        let below = step(knots.iter().rev().copied().find(|&y| y < k));
        let above = step(knots.iter().copied().find(|&y| y > k));
        out.push((k, [k - below, k + above]));
    }
    // Only the nearest on either side of `x` can be at the foot.
    let at = out.iter().position(|j| j.0 >= x).unwrap_or(out.len());
    let from = if at > 0 { at - 1 } else { 0 };
    out.into_iter().skip(from).take(2).collect()
}

impl Incid<'_> {
    /// The parts of face `f` that meet at the foot with parameters `uv`, with their normals and angles, where
    /// the face bends there; empty where it does not.
    pub(super) fn bent(&self, f: FaceIx, uv: [f64; 2], foot: V3, gap_m: f64) -> Result<Vec<Incident>, Undefined> {
        let (surf, _, id) = self.surface(f)?;
        let Surf::Nurbs(n) = surf else { return Ok(Vec::new()) };
        let uv = surf.prep(uv);
        let (du, dv) = n.domain();
        let mut at: [Option<(f64, [f64; 2])>; 2] = [None, None];
        for (k, found) in at.iter_mut().enumerate() {
            let (knots, p, d) = match k {
                0 => (n.knots_u().as_slice(), n.degree_u(), du),
                _ => (n.knots_v().as_slice(), n.degree_v(), dv),
            };
            for j in joints(knots, p, d, uv[k]) {
                let mut there = uv;
                there[k] = j.0;
                if norm3(sub3(surf.point(there)?, foot)).ok_or(IncidError::Eval)? <= SEAM_TOL_M {
                    *found = Some(j);
                }
            }
        }
        let sides = |k: usize| match at[k] {
            Some((_, [a, b])) => vec![(a, -1.0), (b, 1.0)],
            None => vec![(uv[k], 0.0)],
        };
        let mut out: Vec<Incident> = Vec::new();
        for (u, su) in sides(0) {
            for (v, sv) in sides(1) {
                let unknown = || Undefined::Sign { reason: SignUndefined::Degenerate, entity: id.clone() };
                let Some((normal, fallback)) = self.outward(f, [u, v])? else { return Err(unknown()) };
                // Half a turn on either side of a line, a corner's angle where two lines cross.
                let mut angle = core::f64::consts::PI;
                if su != 0.0 && sv != 0.0 {
                    let [_, a, b] = surf.first([u, v])?;
                    let (Some(a), Some(b)) = (unit3(scale3(a, su)), unit3(scale3(b, sv))) else {
                        return Err(unknown());
                    };
                    let sine = norm3(cross3(a, b)).ok_or(IncidError::Eval)?;
                    angle = fid_num::f::atan2(sine, dot3(a, b)).map_err(|_| IncidError::Eval)?;
                }
                out.push(Incident { normal, angle, fallback, gap_m });
            }
        }
        let Some(first) = out.first().map(|i| i.normal) else { return Ok(out) };
        let flat = |n: V3| dot3(n, first) > 0.0 && norm3(cross3(n, first)).is_some_and(|s| s <= BENDS);
        if out.iter().all(|i| flat(i.normal)) {
            out.clear();
        }
        Ok(out)
    }

    /// Fails where face `f` bends at `foot`: how its parts and the edge there lie is not told.
    pub(super) fn unbent(&self, f: FaceIx, uv: [f64; 2], foot: V3) -> Result<(), Undefined> {
        if self.bent(f, uv, foot, 0.0)?.is_empty() {
            return Ok(());
        }
        let entity = self.surface(f)?.2.clone();
        Err(Undefined::Sign { reason: SignUndefined::Degenerate, entity })
    }
}
