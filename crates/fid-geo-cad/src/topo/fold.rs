//! Faces that fold back on their neighbours (spec node `GEO.CAD.TOPO.VALID`, REQ-009 and REQ-010).
//!
//! Both sides of a loop on a ball or a torus are a face, so the loops of such a face never disagree
//! with its sense. A patch with the wrong sense is the rest of its surface: at an edge to a tangent
//! face it runs back beside that face instead of going on smoothly. [`folded`] sorts the edges of these
//! faces by the outward normals on either side, joins the faces that go on smoothly into each other, and
//! says which groups are folded back wherever they meet another face.
//!
//! Determinism: D0, KNP-1, as `trim`.

use super::model::{Body, CoedgeIx, EdgeIx, FaceIx, Sense};
use super::pcurve::{Pcurves, Surf};
use super::side;
use super::trim::TrimIndex;

/// Two directions are one when the sine of the angle between them is below this (`2^-10`).
const SAME: f64 = 1.0 / 1024.0;
/// Where along an edge the normals are compared.
const AT: [f64; 3] = [0.25, 0.5, 0.75];

/// The reason of REQ-010.
pub(crate) const FOLDED_BACK: &str = "FoldedBack";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Meet {
    Smooth,
    Folded,
    /// At an angle, or not the same all along.
    Sharp,
}

/// An edge between two faces of a shell, the first of them on a closed surface.
struct Link {
    a: usize,
    b: usize,
    meet: Meet,
}

/// Whether both sides of a loop on the surface of this face are a face.
fn closed(index: &TrimIndex) -> bool {
    let Some(view) = index.view() else { return false };
    if view.cycle.is_empty() {
        return false;
    }
    match view.periods {
        [Some(_), Some(_)] => true,
        [None, None] => false,
        [first, _] => side::ends(&view, usize::from(first.is_none()), true).iter().all(Option::is_some),
    }
}

/// The outward normal of the face of `c` at the parameter `t` of its edge, not of unit length.
fn normal(body: &Body, pcurves: &Pcurves, c: CoedgeIx, t: f64) -> Option<[f64; 3]> {
    let face = body.face(body.r#loop(body.coedge(c)?.r#loop())?.face())?;
    let uv = pcurves.curves.get(c.index())?.as_ref().ok()?.at(t)?;
    let [_, a, b] = Surf::of(face.surface())?.frame(uv)?;
    let n = cross(a, b);
    Some(if face.sense() == Sense::Reversed { n.map(|x| 0.0 - x) } else { n })
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2]
}

fn meet(body: &Body, pcurves: &Pcurves, edge: EdgeIx, a: CoedgeIx, b: CoedgeIx) -> Meet {
    let Some([t0, t1]) = body.edge(edge).map(|e| e.param_range()) else { return Meet::Sharp };
    let mut out = None;
    for k in AT {
        let t = t0 + (t1 - t0) * k;
        let (Some(m), Some(n)) = (normal(body, pcurves, a, t), normal(body, pcurves, b, t)) else { continue };
        let (c, d) = (cross(m, n), dot(m, n));
        let size = dot(m, m) * dot(n, n);
        if !(size > 0.0) {
            // A pole: the chart has no normal there.
            continue;
        }
        if !(dot(c, c) < size * (SAME * SAME)) {
            return Meet::Sharp;
        }
        let here = if d > 0.0 { Meet::Smooth } else { Meet::Folded };
        if out.is_some_and(|o| o != here) {
            return Meet::Sharp;
        }
        out = Some(here);
    }
    out.unwrap_or(Meet::Sharp)
}

/// The first face of the group of `i`.
fn first(group: &[usize], mut i: usize) -> usize {
    while let Some(&g) = group.get(i) {
        if g == i {
            break;
        }
        i = g;
    }
    i
}

/// Corrects `flips`, what the loops say per face: a group of faces on closed surfaces that is folded back
/// at every other face it meets looks the wrong way (`Ok(true)`), one that is folded back somewhere, goes on
/// smoothly nowhere and has sharp edges too is [`FOLDED_BACK`]. `uses` are the coedges of each edge.
pub(crate) fn folded(
    body: &Body,
    pcurves: &Pcurves,
    indexes: &[TrimIndex],
    uses: &[Vec<CoedgeIx>],
    flips: &mut [Result<bool, &'static str>],
) {
    let closed: Vec<bool> = indexes.iter().zip(flips.iter()).map(|(x, f)| *f == Ok(false) && closed(x)).collect();
    let is = |f: usize| closed.get(f).copied().unwrap_or(false);
    let mut group: Vec<usize> = (0..indexes.len()).collect();
    let mut links = Vec::new();
    for (ei, cs) in uses.iter().enumerate() {
        let &[ca, cb] = cs.as_slice() else { continue };
        let face = |c| body.coedge(c).and_then(|x| body.r#loop(x.r#loop())).map(|l| l.face());
        let (Some(fa), Some(fb)) = (face(ca), face(cb)) else { continue };
        let shell = |f: FaceIx| body.face(f).map(|f| f.shell());
        let (a, b) = (fa.index(), fb.index());
        if a == b || !(is(a) || is(b)) || shell(fa) != shell(fb) {
            continue;
        }
        let mut meet = meet(body, pcurves, EdgeIx::at(ei), ca, cb);
        // Beside a face that is known to look the wrong way it is the other way round.
        let wrong = |f: usize| flips.get(f) == Some(&Ok(true));
        if wrong(a) || wrong(b) {
            meet = match meet {
                Meet::Smooth => Meet::Folded,
                Meet::Folded => Meet::Smooth,
                Meet::Sharp => Meet::Sharp,
            };
        }
        if is(a) && is(b) && meet == Meet::Smooth {
            let (x, y) = (first(&group, a), first(&group, b));
            let (lo, hi) = if x < y { (x, y) } else { (y, x) };
            if let Some(g) = group.get_mut(hi) {
                *g = lo;
            }
        } else if is(a) {
            links.push(Link { a, b, meet });
        } else {
            links.push(Link { a: b, b: a, meet });
        }
    }
    let of: Vec<usize> = (0..group.len()).map(|i| first(&group, i)).collect();
    let group_of = |f: usize| of.get(f).copied().unwrap_or(f);
    // Per group how many of its edges are smooth, folded and sharp, and whether it meets a face whose side its
    // own loops tell.
    let mut count = vec![([0usize; 3], false); group.len()];
    let mut turned = vec![false; group.len()];
    let mut add = |g: usize, m: Meet, known: bool| {
        if let Some((n, k)) = count.get_mut(g) {
            n[m as usize] += 1;
            *k |= known;
        }
    };
    for l in &links {
        let (g, h) = (group_of(l.a), group_of(l.b));
        if is(l.b) && g == h {
            // Two faces of one group that do not go on smoothly here.
            continue;
        }
        add(g, l.meet, !is(l.b));
        if is(l.b) {
            add(h, l.meet, false);
        }
    }
    // The groups beside faces whose side is known first: another group is then compared with what those are.
    for known in [true, false] {
        for g in 0..count.len() {
            let Some(&([smooth, folds, sharp], k)) = count.get(g) else { continue };
            if k != known || folds == 0 || smooth > 0 {
                continue;
            }
            let verdict = if sharp == 0 { Ok(true) } else { Err(FOLDED_BACK) };
            for f in (0..of.len()).filter(|&f| is(f) && group_of(f) == g) {
                if let Some(x) = flips.get_mut(f) {
                    *x = verdict;
                }
            }
            if verdict.is_err() {
                continue;
            }
            if let Some(t) = turned.get_mut(g) {
                *t = true;
            }
            // Seen from its neighbours the turned group goes on smoothly.
            for l in links.iter().filter(|l| is(l.b) && l.meet == Meet::Folded) {
                let (x, y) = (group_of(l.a), group_of(l.b));
                let other = if x == g { y } else { x };
                if (x == g || y == g) && x != y && !turned.get(other).copied().unwrap_or(false) {
                    if let Some((n, _)) = count.get_mut(other) {
                        n[Meet::Folded as usize] -= 1;
                        n[Meet::Smooth as usize] += 1;
                    }
                }
            }
        }
    }
}
