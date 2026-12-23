//! A NURBS surface cut where it may bend.
//!
//! At an interior knot of full multiplicity (the degree) the surface is only continuous: it can have a
//! crease there, or be smooth, as the joints of a circle or an ellipse written as rational quadratic arcs
//! are. The surface is cut along every such knot line. The cut moves nothing: the control points are shared
//! out, not computed. Each piece is evaluated from its own side.
//!
//! The closest point of the surface is then a stationary point inside a piece, a stationary point of a knot
//! line, or a crossing of two knot lines (or a point of the face's boundary, seams and poles, which the caller
//! handles).

use fid_geo_nurbs::{NurbsSurface, NurbsSurfaceParts, Surface};

use super::patch::{mult, Found, Patches, Search};
use super::{norm3, sub3, FaceError, Unsupported};

/// A knot line whose control points agree within this part of the surface's largest coordinate is a point.
const POINT_REL: f64 = 1.0 / 1_099_511_627_776.0;

/// One smooth piece; without a surface of its own it is the whole face surface.
#[derive(Debug, Clone)]
struct Piece {
    surface: Option<NurbsSurface>,
    patches: Patches,
    /// The knot lines at the piece's lower end in u and in v.
    lines: Vec<Patches>,
    /// Points where knot lines cross, or knot lines that are points.
    points: Vec<([f64; 2], [f64; 3])>,
}

/// The pieces of a NURBS surface, u-major.
#[derive(Debug, Clone)]
pub(super) struct Pieces {
    list: Vec<Piece>,
}

/// One direction's part of a cut: control points `first .. first + count`, the knots, and whether the
/// surface goes on below.
struct Span {
    first: usize,
    count: usize,
    knots: Vec<f64>,
    cut: bool,
}

/// Cuts a direction of degree `p` at its interior knots of multiplicity `p`.
fn spans(knots: &[f64], p: usize, n: usize, domain: (f64, f64)) -> Result<Vec<Span>, Unsupported> {
    let mut out: Vec<Span> = Vec::new();
    // The knots and the control points of the span that is open.
    let (mut head, mut from, mut first, mut last) = (None, 0, 0, None);
    for (i, &x) in knots.iter().enumerate() {
        if !(x > domain.0 && x < domain.1) || last == Some(x) {
            continue;
        }
        last = Some(x);
        if mult(knots, x) < p {
            continue;
        }
        // `x` stands at `i .. i + p`, and control point `i - 1` lies on the knot line.
        let mut own: Vec<f64> = head.iter().copied().collect();
        own.extend_from_slice(knots.get(from..i + p).ok_or(Unsupported::KnotLayout)?);
        own.push(x);
        out.push(Span { first, count: i - first, knots: own, cut: head.is_some() });
        (head, from, first) = (Some(x), i, i - 1);
    }
    let mut own: Vec<f64> = head.iter().copied().collect();
    own.extend_from_slice(knots.get(from..).ok_or(Unsupported::KnotLayout)?);
    out.push(Span { first, count: n - first, knots: own, cut: head.is_some() });
    Ok(out)
}

impl Pieces {
    /// Cuts `s` and decomposes every piece.
    pub(super) fn new(s: &NurbsSurface) -> Result<Pieces, FaceError> {
        let (n_u, n_v) = s.shape();
        let (du, dv) = s.domain();
        let (p, q) = (s.degree_u(), s.degree_v());
        let us = spans(s.knots_u().as_slice(), p, n_u, du)?;
        let vs = spans(s.knots_v().as_slice(), q, n_v, dv)?;
        if us.len() == 1 && vs.len() == 1 {
            let patches = Patches::new(s)?;
            return Ok(Pieces { list: vec![Piece { surface: None, patches, lines: Vec::new(), points: Vec::new() }] });
        }
        let mut list = Vec::with_capacity(us.len() * vs.len());
        for a in &us {
            for b in &vs {
                let ix =
                    (a.first..a.first + a.count).flat_map(|i| (b.first..b.first + b.count).map(move |j| i * n_v + j));
                let ctrl: Option<Vec<[f64; 3]>> = ix.clone().map(|k| s.ctrl().get(k).copied()).collect();
                let weights = match s.weights() {
                    Some(w) => Some(ix.map(|k| w.get(k).copied()).collect::<Option<Vec<f64>>>()),
                    None => None,
                };
                let surface = NurbsSurface::new(NurbsSurfaceParts {
                    degree_u: p,
                    degree_v: q,
                    knots_u: a.knots.clone(),
                    knots_v: b.knots.clone(),
                    n_u: a.count,
                    n_v: b.count,
                    ctrl: ctrl.ok_or(Unsupported::KnotLayout)?,
                    weights: weights.map(|w| w.ok_or(Unsupported::KnotLayout)).transpose()?,
                    periodic_u: false,
                    periodic_v: false,
                })
                .map_err(|_| Unsupported::KnotLayout)?;
                list.push(Piece::new(surface, a.cut, b.cut)?);
            }
        }
        Ok(Pieces { list })
    }

    /// Number of Bézier patches.
    pub(super) fn len(&self) -> usize {
        self.list.iter().map(|x| x.patches.len()).sum()
    }

    /// Stationary points of the pieces and of the knot lines between them, and the crossings of those, within
    /// `best` of `q` and accepted by `accept`.
    pub(super) fn search(
        &self,
        whole: &NurbsSurface,
        q: [f64; 3],
        mut best: f64,
        accept: &mut dyn FnMut([f64; 2], [f64; 3]) -> Result<bool, FaceError>,
    ) -> Result<Search, FaceError> {
        if let [Piece { surface: None, patches, .. }] = self.list.as_slice() {
            return patches.search(whole, q, best, accept);
        }
        // The nearest pieces first.
        let mut order: Vec<(f64, usize)> = Vec::with_capacity(self.list.len());
        for (k, x) in self.list.iter().enumerate() {
            order.push((x.patches.nearest(q)?, k));
        }
        order.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let mut out = Search::default();
        for (lb, k) in order {
            if lb > best {
                break;
            }
            let Some(x) = self.list.get(k) else { continue };
            for &(uv, foot) in &x.points {
                let distance = norm3(sub3(foot, q))?;
                if distance <= best && accept(uv, foot)? {
                    best = distance;
                    out.found.push(Found { uv, foot, distance });
                }
            }
            let s = x.surface.as_ref().unwrap_or(whole);
            for net in x.lines.iter().chain([&x.patches]) {
                let part = net.search(s, q, best, accept)?;
                for f in part.found {
                    if f.distance < best {
                        best = f.distance;
                    }
                    out.found.push(f);
                }
                if part.open < out.open {
                    out.open = part.open;
                }
            }
        }
        Ok(out)
    }
}

impl Piece {
    fn new(surface: NurbsSurface, cut_u: bool, cut_v: bool) -> Result<Piece, FaceError> {
        let patches = Patches::new(&surface)?;
        let ((u, _), (v, _)) = surface.domain();
        let at = |uv: [f64; 2]| surface.eval(uv[0], uv[1], 0).map(|d| (uv, d.p)).map_err(|_| FaceError::NonFinite);
        let (mut lines, mut points) = (Vec::new(), Vec::new());
        if cut_u && cut_v {
            points.push(at([u, v])?);
        }
        for (cut, along_t) in [(cut_u, true), (cut_v, false)] {
            if cut {
                let line = patches.first_line(along_t);
                if line.is_point(POINT_REL * patches.scale()) {
                    points.push(at([u, v])?);
                } else {
                    lines.push(line);
                }
            }
        }
        Ok(Piece { surface: Some(surface), patches, lines, points })
    }
}
