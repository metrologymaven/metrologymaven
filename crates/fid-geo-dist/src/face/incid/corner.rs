//! A NURBS face that closes on itself with a corner: the section of a wing, drawn as one closed spline, has one
//! at its trailing edge. The two uses of the seam have the same place but not the same normal there, and a file
//! or an inversion can give the parameters of one end for both. Each use belongs to the end of the surface from
//! which the face goes on beside it; the loop's direction along the seam says which that is.

use fid_geo_cad::{CoedgeIx, FaceIx};

use super::{cross3, dot3, norm3, sub3, Incid, IncidError, Surf, FALLBACK_REL, MAP_TOL_M, V3};

/// Two normals of one face at a place whose sine is at most this belong together.
const SMOOTH: f64 = 1e-6;

/// What one face, or one of its parts that meet at an angle, is at a vertex.
pub(super) struct Part {
    pub normal: V3,
    pub fallback: bool,
    /// The sum of its corners' angles.
    pub angle: f64,
    pub gap_m: f64,
    /// The place on the face where the normal is taken.
    pub on: V3,
}

impl Incid<'_> {
    /// The other use of the edge of coedge `c` by the same face.
    fn on_seam(&self, c: CoedgeIx) -> Result<Option<CoedgeIx>, IncidError> {
        let (_, edge, f) = self.coedge(c)?;
        for id in self.adj.coedges_of_edge(edge.id())? {
            let other = self.coedge_ix(&id)?;
            if other != c && self.coedge(other)?.2 == f {
                return Ok(Some(other));
            }
        }
        Ok(None)
    }

    /// The parameters `uv` of coedge `c`, when they are at an end of a closed direction of a NURBS face, at the
    /// end that is the coedge's own; `None` where `uv` stays.
    pub(super) fn own_end(&self, c: CoedgeIx, t: Option<f64>, at: V3, uv: [f64; 2]) -> Option<[f64; 2]> {
        let (surf, _, _) = self.surface(self.coedge(c).ok()?.2).ok()?;
        let Surf::Nurbs(n) = surf else { return None };
        let ((u0, u1), (v0, v1)) = n.domain();
        let ends = [([u0, u1], n.periodic_u()), ([v0, v1], n.periodic_v())];
        let t = t?;
        for (k, ([lo, hi], periodic)) in ends.into_iter().enumerate() {
            let near = |x: f64, end: f64| (x - end).abs() <= FALLBACK_REL * (hi - lo);
            if !near(uv[k], lo) && !near(uv[k], hi) {
                continue;
            }
            let other = self.on_seam(c).ok()??;
            // The file tells the two ends apart.
            if let (Some((a, _)), Some((b, _))) = (self.trim_at(c, t), self.trim_at(other, t)) {
                if (near(a[k], lo) && near(b[k], hi)) || (near(a[k], hi) && near(b[k], lo)) {
                    return None;
                }
            }
            let to = |end: f64| {
                let mut x = uv;
                x[k] = end;
                x
            };
            let [first, last] = [to(lo), to(hi)];
            if !periodic && norm3(sub3(surf.point(first).ok()?, surf.point(last).ok()?))? > MAP_TOL_M {
                continue;
            }
            // From which end the way into the face leads into the domain.
            let along = self.tangent(c, t, at).ok()??;
            let f = self.coedge(c).ok()?.2;
            let inward = |uv: [f64; 2]| -> Option<f64> {
                let into = cross3(self.outward(f, uv).ok()??.0, along);
                Some(dot3(into, surf.first(uv).ok()?[k + 1]))
            };
            return match (inward(first)? > 0.0, inward(last)? < 0.0) {
                (true, false) => Some(first),
                (false, true) => Some(last),
                _ => None,
            };
        }
        None
    }

    /// Which of the `parts` of face `f` has the corner between the coedges `to` and `from` (with their parameters)
    /// at the vertex point `at`; a new one is added. `None` where its normal is not known.
    pub(super) fn part_of(
        &self,
        f: FaceIx,
        parts: &mut Vec<Part>,
        to: (CoedgeIx, f64),
        from: (CoedgeIx, f64),
        at: V3,
    ) -> Result<Option<usize>, IncidError> {
        let (surf, _, _) = self.surface(f)?;
        if !parts.is_empty() && !matches!(surf, Surf::Nurbs(_)) {
            return Ok(Some(0));
        }
        // The seam says at which end of the surface the corner is.
        let (c, t) = if self.on_seam(from.0)?.is_none() && self.on_seam(to.0)?.is_some() { to } else { from };
        let (uv, gap_m) = self.uv_on(c, Some(t), at)?;
        let Some((normal, fallback)) = self.outward(f, uv)? else { return Ok(None) };
        let same =
            |p: &Part| dot3(p.normal, normal) > 0.0 && norm3(cross3(p.normal, normal)).is_some_and(|s| s <= SMOOTH);
        if let Some(k) = parts.iter().position(same) {
            return Ok(Some(k));
        }
        parts.push(Part { normal, fallback, angle: 0.0, gap_m, on: surf.point(uv)? });
        Ok(Some(parts.len() - 1))
    }
}
