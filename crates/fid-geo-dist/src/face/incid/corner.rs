//! A NURBS face that closes on itself with a corner: the section of a wing, drawn as one closed spline, has one
//! at its trailing edge. The two uses of the seam have the same place but not the same normal there, and a file
//! or an inversion can give the parameters of one end for both. Each use belongs to the end of the surface from
//! which the face goes on beside it; the loop's direction along the seam says which that is. The same holds where
//! the wall is cut into several faces on the one surface, and where its ends do not quite meet.

use fid_geo_cad::{CoedgeIx, EntityIx, FaceIx, TopologyId};
use fid_geo_nurbs::Curve;

use super::side::Around;
use super::{cross3, dot3, norm3, sub3, unit3, Incid, IncidError, Surf, FALLBACK_REL, FOOT_ERROR_M, V3};
use super::{SignUndefined, Undefined};

/// Two normals of one face at a place whose sine is at most this belong together.
const SMOOTH: f64 = 1e-6;
/// An edge runs along an end of a surface when the sine between them is at most this.
const ALONG: f64 = 1e-2;
/// The ends of a surface that are this many times farther apart than an edge may lie off its faces do not belong
/// together.
const NEARLY_CLOSED: f64 = 16.0;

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

    /// The parameters `uv` of coedge `c`, when they are at an end of a closed direction of a NURBS face and the
    /// coedge runs along that end, at the end that is the coedge's own; `None` where `uv` stays. The ends need not
    /// meet: when they are farther apart than an edge may lie off its faces, the own end has no answer, and the
    /// other one would have a wrong one.
    pub(super) fn own_end(&self, c: CoedgeIx, t: Option<f64>, at: V3, uv: [f64; 2]) -> Option<[f64; 2]> {
        let f = self.coedge(c).ok()?.2;
        let (surf, _, _) = self.surface(f).ok()?;
        let Surf::Nurbs(n) = surf else { return None };
        let ((u0, u1), (v0, v1)) = n.domain();
        let ends = [([u0, u1], n.periodic_u()), ([v0, v1], n.periodic_v())];
        let t = t?;
        for (k, ([lo, hi], periodic)) in ends.into_iter().enumerate() {
            let near = |x: f64, end: f64| (x - end).abs() <= FALLBACK_REL * (hi - lo);
            if !near(uv[k], lo) && !near(uv[k], hi) {
                continue;
            }
            let to = |end: f64| {
                let mut x = uv;
                x[k] = end;
                x
            };
            let [first, last] = [to(lo), to(hi)];
            // The file tells the two ends apart, though its curves may lie beside the place along the seam.
            let twice = self.on_seam(c).ok()?;
            if let Some(other) = twice {
                if let (Some((a, _)), Some((b, _))) = (self.trim_at(c, t), self.trim_at(other, t)) {
                    if near(a[k], lo) && near(b[k], hi) {
                        return Some(first);
                    }
                    if near(a[k], hi) && near(b[k], lo) {
                        return Some(last);
                    }
                }
            }
            let apart = || norm3(sub3(surf.point(first).ok()?, surf.point(last).ok()?));
            if !periodic && twice.is_none() && apart()? > NEARLY_CLOSED * self.gap_limit_m {
                continue;
            }
            // The way into the face leads into the domain from its own end.
            let along = unit3(self.tangent(c, t, at).ok()??)?;
            let inward = |uv: [f64; 2]| -> Option<f64> {
                let d = surf.first(uv).ok()?;
                let runs = norm3(cross3(along, unit3(d[2 - k])?))? <= ALONG;
                Some(if runs { dot3(cross3(self.outward(f, uv).ok()??.0, along), d[k + 1]) } else { 0.0 })
            };
            match (inward(first)?, inward(last)?) {
                (a, b) if a > 0.0 && b > 0.0 => return Some(first),
                (a, b) if a < 0.0 && b < 0.0 => return Some(last),
                _ => {}
            }
        }
        None
    }

    /// The vertex of the closed edge `id` when `foot` is there and the edge has a corner there. The closest point of
    /// a face on a closed edge is reported as one of the edge, also there.
    pub(super) fn at_its_corner(&self, id: &TopologyId, foot: V3) -> Option<&TopologyId> {
        let Some(EntityIx::Edge(e)) = self.body().lookup(id) else { return None };
        let edge = self.body().edge(e)?;
        if edge.start() != edge.end() {
            return None;
        }
        let ends = edge.param_range().map(|t| {
            let curve = edge.curve()?;
            let d = match (curve.as_analytic(), curve.as_nurbs()) {
                (Some(a), _) => a.eval(t, 1),
                (None, Some(n)) => n.eval(t, 1),
                (None, None) => return None,
            };
            d.ok().and_then(|d| Some((d.p, unit3(d.d1?)?)))
        });
        let [Some((p, a)), Some((q, b))] = ends else { return None };
        let is_at = |x: V3| norm3(sub3(x, foot)).is_some_and(|d| d <= FOOT_ERROR_M);
        let smooth = dot3(a, b) > 0.0 && norm3(cross3(a, b)).is_some_and(|s| s <= SMOOTH);
        ((is_at(p) || is_at(q)) && !smooth).then(|| self.vertex_id(edge.start()).ok()).flatten()
    }

    /// The vertex rule, and at the end of a knife that is the seam of one skin what the edges there say.
    pub(super) fn at_corner(&self, face: &TopologyId, vertex: &TopologyId, foot: V3) -> Result<Around, Undefined> {
        let there = self.at_vertex(face, vertex);
        if matches!(there, Err(Undefined::Sign { reason: SignUndefined::Degenerate, .. })) {
            if let Some(end) = self.end_of_a_knife(vertex, foot) {
                return Ok(end);
            }
        }
        there
    }

    /// What lies around `vertex` when nothing but a closed rim and the seam of the skin end there, and the skin's two
    /// ends meet in a knife. The other face at the rim has a corner there, of angle 0 or of a full turn; rounding
    /// does not tell which, but the edges do. When the seam and the rim are of one kind the corner is thin, and all
    /// there is on one side of any point nearest to it, as along the seam. Otherwise that face goes round the
    /// whole vertex, and its normal tells.
    fn end_of_a_knife(&self, vertex: &TopologyId, foot: V3) -> Option<Around> {
        let Some(EntityIx::Vertex(v)) = self.body().lookup(vertex) else { return None };
        let edges = self.adj.edges_of_vertex(vertex).ok()?;
        let [a, b] = edges.as_slice() else { return None };
        let uses = |id: &TopologyId| {
            let uses = self.two_uses(id).ok()?;
            let [(_, c), (_, d)] = uses.as_slice() else { return None };
            Some([self.coedge(*c).ok()?, self.coedge(*d).ok()?])
        };
        let is_seam = |id| uses(id).is_some_and(|[c, d]| c.2 == d.2);
        let (rim, seam) = match (is_seam(a), is_seam(b)) {
            (true, false) => (b, a),
            (false, true) => (a, b),
            _ => return None,
        };
        let ([(_, line, skin), _], [(_, _, face), _]) = (uses(seam)?, uses(rim)?);
        let Some(EntityIx::Edge(e)) = self.body().lookup(seam) else { return None };
        let [t0, t1] = line.param_range();
        let t = if line.start() == v { t0 } else { t1 };
        let mut along = self.at_edge(skin, seam, foot, Some(t), self.gap_limit_m).ok()?;
        let joint = along.joints.first_mut()?;
        joint.knife?;
        // Right at its end the faces are not apart.
        joint.knife = self.knife_from(e, v);
        let around = self.at_edge(face, rim, foot, None, self.gap_limit_m).ok()?;
        Some(if along.cuts(true)? == around.cuts(true)? { along } else { around })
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
    ) -> Result<Option<usize>, Undefined> {
        let (surf, _, _) = self.surface(f)?;
        if !parts.is_empty() && !matches!(surf, Surf::Nurbs(_)) {
            return Ok(Some(0));
        }
        // The one that runs along an end of the surface says at which end the corner is.
        let place = |(c, t): (CoedgeIx, f64)| self.uv_on(c, Some(t), at);
        let (mut uv, mut gap_m) = place(from)?;
        if self.own_end(from.0, Some(from.1), at, uv).is_none() {
            if let Ok((other, gap)) = place(to) {
                if self.own_end(to.0, Some(to.1), at, other).is_some() {
                    (uv, gap_m) = (other, gap);
                }
            }
        }
        self.unbent(f, uv, at)?;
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
