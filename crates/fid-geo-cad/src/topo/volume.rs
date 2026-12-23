//! What a closed shell encloses (spec node `GEO.CAD.TOPO.VALID`, REQ-008).
//!
//! [`shell_volume`] is a third of the flux of the position through the faces, by Green's theorem in
//! the chart: the integral of `F = (S - o) . (Su x Sv) / 3` over a face is that of its primitive
//! along `n` round the counted cycle, plus the whole primitive where the far end of the column is
//! material. Where the chart is periodic both ways and the loops lie in other copies than the material
//! (counted on the reference line of TRIM) there is no answer. Every chord of the boundary is
//! used: a few of them do not even give the sign of a slim face. The error is taken as [`REL`]
//! times the integral of `|F|`, plus what `F` can do on a strip along the boundary as wide as the
//! curve and the flattening tolerance together \[unverified as a proof\]; a volume smaller than that
//! has no sign.
//!
//! Determinism: D0, KNP-1, as `trim`.

use core::f64::consts::FRAC_PI_2;

use fid_geo_nurbs::AnalyticSurface;

use super::model::{Body, FaceIx, Sense, Shell, TopologyId};
use super::pcurve::{derive_pcurves, floor, PcurveError, Surf, DEFAULT_TOL_M};
use super::side::{ends, View};
use super::trim::{Rule, TrimIndex, TrimSeg, DEFAULT_FLATTEN_TOL_M};

/// Error of the integration over a face, in parts of the integral of `|F|`.
const REL: f64 = 1.0 / 1_048_576.0;

/// Nodes and weights of the Gauss rule with 8 points on `[-1, 1]`.
const G8: [(f64, f64); 8] = [
    (-0.960_289_856_497_536_3, 0.101_228_536_290_376_26),
    (-0.796_666_477_413_626_7, 0.222_381_034_453_374_47),
    (-0.525_532_409_916_329, 0.313_706_645_877_887_3),
    (-0.183_434_642_495_649_8, 0.362_683_783_378_362),
    (0.183_434_642_495_649_8, 0.362_683_783_378_362),
    (0.525_532_409_916_329, 0.313_706_645_877_887_3),
    (0.796_666_477_413_626_7, 0.222_381_034_453_374_47),
    (0.960_289_856_497_536_3, 0.101_228_536_290_376_26),
];
/// The same with one point, for the shortest chords, whose own height is of the order of the error.
const G1: [(f64, f64); 1] = [(0.0, 2.0)];
/// The same with 2 points, for short chords.
const G2: [(f64, f64); 2] = [(-0.577_350_269_189_625_8, 1.0), (0.577_350_269_189_625_8, 1.0)];

fn abs(x: f64) -> f64 {
    x.abs()
}

/// `|S_u x S_v|`, `F` and `|F|` (module docs), integrated.
type Sums = [f64; 3];

fn add(to: &mut Sums, f: Sums, w: f64) {
    for (t, x) in to.iter_mut().zip(f) {
        *t += x * w;
    }
}

struct Flux<'a> {
    view: &'a View<'a>,
    o: [f64; 3],
    p: usize,
    /// Knots of a NURBS surface in each direction.
    knots: [Vec<f64>; 2],
}

impl Flux<'_> {
    fn at(&self, p: f64, n: f64) -> Option<Sums> {
        self.look(p, n).map(|(sums, _)| sums)
    }

    /// [`Flux::at`] with `S_u` and `S_v`.
    fn look(&self, p: f64, n: f64) -> Option<(Sums, [[f64; 3]; 2])> {
        let mut uv = [n; 2];
        uv[self.p] = p;
        for (i, x) in uv.iter_mut().enumerate() {
            if self.view.periods[i].is_none() {
                let (lo, hi) = self.view.domain[i];
                if *x < lo {
                    *x = lo;
                } else if *x > hi {
                    *x = hi;
                }
            }
        }
        let [q, a, b] = self.view.s.frame(uv)?;
        let c = [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
        let len = (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt();
        let f = ((q[0] - self.o[0]) * c[0] + (q[1] - self.o[1]) * c[1] + (q[2] - self.o[2]) * c[2]) / 3.0;
        f.is_finite().then_some(([len, f, abs(f)], [a, b]))
    }

    /// Where `[lo, hi]` in direction `i` is cut: at the knots, and into quarters of a turn.
    fn cuts(&self, i: usize, lo: f64, hi: f64) -> Vec<f64> {
        let mut out = vec![lo];
        match (self.knots.get(i).filter(|k| !k.is_empty()), self.view.periods[i]) {
            (Some(k), period) => {
                let turns = period.map_or((0.0, 0.0), |q| {
                    let first = self.view.domain[i].0;
                    (floor((lo - first) / q), floor((hi - first) / q))
                });
                let mut t = turns.0;
                while t <= turns.1 {
                    let by = t * period.unwrap_or(0.0);
                    out.extend(k.iter().map(|x| x + by).filter(|x| *x > lo && *x < hi));
                    t += 1.0;
                }
            }
            // The angle of an analytic surface, or the latitude of a sphere.
            (None, period) if period.is_some() || matches!(self.view.s, Surf::A(AnalyticSurface::Sphere(_))) => {
                let pieces = (floor((hi - lo) / FRAC_PI_2) + 1.0).clamp(1.0, 64.0);
                let mut k = 1.0;
                while k < pieces {
                    out.push(lo + (hi - lo) * (k / pieces));
                    k += 1.0;
                }
            }
            _ => {}
        }
        out.push(hi);
        out
    }

    /// The primitive along `n` from `n0` to `n1` at `p`.
    fn inner(&self, p: f64, n0: f64, n1: f64) -> Option<Sums> {
        let (lo, hi, sign) = if n0 <= n1 { (n0, n1, 1.0) } else { (n1, n0, -1.0) };
        let mut out = [0.0; 3];
        for w in self.cuts(1 - self.p, lo, hi).windows(2) {
            let [a, b] = w else { continue };
            let half = (b - a) * 0.5;
            for (x, weight) in G8 {
                add(&mut out, self.at(p, (a + half) + half * x)?, sign * (half * weight));
            }
        }
        Some(out)
    }

    /// The integral of the primitive from `n0` along the chord from `a` to `b` (`p`, `n`).
    fn along(&self, a: [f64; 2], b: [f64; 2], n0: f64) -> Option<Sums> {
        let mut out = [0.0; 3];
        let dp = b[0] - a[0];
        if dp == 0.0 {
            return Some(out);
        }
        let (lo, hi) = if dp < 0.0 { (b[0], a[0]) } else { (a[0], b[0]) };
        let (d0, d1) = self.view.domain[self.p];
        let whole = self.view.periods[self.p].unwrap_or(d1 - d0);
        let rule: &[(f64, f64)] = match hi - lo {
            w if !whole.is_finite() || w >= whole / 64.0 => &G8,
            w if w >= whole / 2048.0 => &G2,
            _ => &G1,
        };
        for w in self.cuts(self.p, lo, hi).windows(2) {
            let [c, d] = w else { continue };
            let half = (d - c) * 0.5;
            for &(x, weight) in rule {
                let p = (c + half) + half * x;
                let n = a[1] + (b[1] - a[1]) * ((p - a[0]) / dp);
                add(&mut out, self.inner(p, n0, n)?, half * weight);
            }
        }
        Some(if dp < 0.0 { out.map(|x| 0.0 - x) } else { out })
    }

    /// The integral over the columns of the whole surface from `n0` to `n1`.
    fn columns(&self, n0: f64, n1: f64) -> Option<Sums> {
        let (lo, hi) = self.view.domain[self.p];
        let width = self.view.periods[self.p].unwrap_or(hi - lo);
        self.along([lo, n1], [lo + width, n1], n0)
    }

    /// The integral round the boundary.
    fn round(&self, segments: &[TrimSeg], n0: f64) -> Option<Sums> {
        let mut out = [0.0; 3];
        for g in segments {
            add(&mut out, self.along([g.a[self.p], g.a[1 - self.p]], [g.b[self.p], g.b[1 - self.p]], n0)?, 1.0);
        }
        Some(out)
    }
}

/// The integral of the height of the surface over the origin, a third of it, along the boundary: what a
/// boundary moved by one metre could change.
fn rim(flux: &Flux<'_>, segments: &[TrimSeg]) -> Option<f64> {
    let mut out = 0.0;
    for g in segments {
        let (du, dv) = (g.b[0] - g.a[0], g.b[1] - g.a[1]);
        let mid = [g.a[0] + du * 0.5, g.a[1] + dv * 0.5];
        let ([area, _, size], [su, sv]) = flux.look(mid[flux.p], mid[1 - flux.p])?;
        // At a pole the chart has length and the surface has none.
        if area > 0.0 {
            let d = [du * su[0] + dv * sv[0], du * su[1] + dv * sv[1], du * su[2] + dv * sv[2]];
            out += (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt() * (size / area);
        }
    }
    Some(out)
}

/// The area of a face, `F` and `|F|` over it along its surface normal, and its [`rim`]. `None` when its side is not
/// known.
fn face_flux(view: &View<'_>, index: &TrimIndex, o: [f64; 3]) -> Option<[f64; 4]> {
    let knots = match view.s {
        Surf::A(_) => [Vec::new(), Vec::new()],
        Surf::N(n) => [n.knots_u().as_slice().to_vec(), n.knots_v().as_slice().to_vec()],
    };
    let flux = |p: usize| Flux { view, o, p, knots: knots.clone() };
    // The boundary runs round the material on its left: against +p for p = u.
    let left = |p: usize| if (p == 0) != view.reversed { -1.0 } else { 1.0 };
    let mut out = [0.0; 3];
    match (index.rule(), view.periods) {
        (_, _) if index.unlimited() => {
            let [lo, hi] = match view.periods[1] {
                Some(q) => [Some(0.0), Some(q)],
                None => ends(view, 0, false),
            };
            out = flux(0).columns(lo?, hi?)?;
        }
        (_, [None, None]) => {
            let f = flux(0);
            let segments = index.segments();
            let r = f.round(segments, segments.first()?.a[1])?;
            // The material is inside, whichever way the loops run.
            add(&mut out, r, if r[0] < 0.0 { -1.0 } else { 1.0 });
        }
        (Some(Rule::Column { p, far_end, .. }), _) => {
            let f = flux(p);
            let [lo, hi] = ends(view, p, false);
            let first = view.cycle.first().map(|g| g.a[1 - p]);
            let n0 = lo.or(hi).or(first)?;
            add(&mut out, f.round(view.cycle, n0)?, left(p));
            if far_end {
                add(&mut out, f.columns(n0, hi?)?, 1.0);
            }
        }
        (Some(Rule::EvenOdd { far_end }), _) => {
            let f = flux(0);
            if let Some(g) = view.cycle.first() {
                add(&mut out, f.round(view.cycle, g.a[1])?, left(0));
            }
            if far_end {
                add(&mut out, f.columns(0.0, view.periods[1]?)?, 1.0);
            }
        }
        (Some(Rule::Reference { p, n, at, .. }), _) => {
            // A loop that winds along `n` has no place on the line; then the other way.
            let (p, n, line) = if index.winds(n) { (n, p, None) } else { (p, n, Some(at[0][p])) };
            if index.winds(n) {
                return None;
            }
            let f = flux(p);
            let q = view.periods[n]?;
            let line = match line {
                Some(l) => l,
                None => {
                    let long = view.longest_of_all(p)?;
                    (long.a[p] + long.b[p]) * 0.5
                }
            };
            let first = view.cycle.first()?.a[n];
            // The material on the line, as the crossings have it and as the lifted loops do.
            let hits = view.hits(p, line, view.cycle.iter())?;
            if view.turns(p, &hits) != Some(true) {
                return None;
            }
            let mut length = 0.0;
            for h in &hits {
                length += if h.enters { 0.0 - h.n } else { h.n };
            }
            if hits.first().is_some_and(|h| !h.enters) {
                length += q;
            }
            let lifted = view.lifted(p, line)? * left(p);
            let turns = floor((length - lifted) / q + 0.5);
            if turns != 0.0 || abs((length - lifted) / q) > 1.0 / 1024.0 {
                // Loops in other copies of the chart than the material: not met yet, so not trusted.
                return None;
            }
            add(&mut out, f.round(view.cycle, first)?, left(p));
        }
        _ => return None,
    }
    let rim = rim(&flux(0), if view.periods == [None, None] { index.segments() } else { view.cycle })?;
    // A face as slim as the tolerances can come out with an area of nothing or less.
    (out.iter().all(|x| x.is_finite()) && rim.is_finite()).then_some([out[0], out[1], out[2], rim])
}

impl View<'_> {
    fn longest_of_all(&self, p: usize) -> Option<&TrimSeg> {
        let long = |g: &TrimSeg| abs(g.b[p] - g.a[p]);
        let mut best: Option<&TrimSeg> = None;
        for g in self.cycle {
            if long(g) > best.map_or(0.0, long) {
                best = Some(g);
            }
        }
        best
    }

    /// The sum of the places along `n`, periods and all, at which the loops cross `p = at`, each with
    /// the sign of its way along `p`.
    fn lifted(&self, p: usize, at: f64) -> Option<f64> {
        let (n, period) = (1 - p, self.periods[p]?);
        let mut sum = 0.0;
        for g in self.cycle {
            let dp = g.b[p] - g.a[p];
            let (lo, hi) = if dp < 0.0 { (g.b[p], g.a[p]) } else { (g.a[p], g.b[p]) };
            let mut k = floor((lo - at) / period);
            while at + k * period < hi {
                let line = at + k * period;
                k += 1.0;
                if line >= lo {
                    let place = g.a[n] + (line - g.a[p]) * ((g.b[n] - g.a[n]) / dp);
                    sum += if dp > 0.0 { place } else { 0.0 - place };
                }
            }
        }
        Some(sum)
    }
}

/// The area of a face, what it adds to the volume seen from `o`, and the error of that.
fn face_part(body: &Body, f: FaceIx, index: Option<&TrimIndex>, o: [f64; 3]) -> Result<[f64; 3], &'static str> {
    let (Some(face), Some(index)) = (body.face(f), index) else { return Err("NoVolume") };
    let view = index.view().ok_or("NoBoundary")?;
    let [area, flux, size, rim] = face_flux(&view, index, o).ok_or("NoVolume")?;
    let volume = if face.sense() == Sense::Reversed { 0.0 - flux } else { flux };
    Ok([area, volume, REL * abs(size) + (view.tol + DEFAULT_FLATTEN_TOL_M) * rim])
}

/// What a closed shell encloses, with its error; `Err` when the side of a face is not known.
pub(crate) fn shell_volume(body: &Body, shell: &Shell, indexes: &[TrimIndex]) -> Result<(f64, f64), &'static str> {
    let (mut volume, mut error) = (0.0, 0.0);
    let o = shell.faces().first().and_then(|&f| origin(body, f)).ok_or("NoVolume")?;
    for &f in shell.faces() {
        let [_, v, e] = face_part(body, f, indexes.get(f.index()), o)?;
        volume += v;
        error += e;
    }
    Ok((volume, error))
}

/// Area and volume of a body. The volume means something for closed shells only.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Measures {
    pub area_m2: f64,
    /// Voids taken off.
    pub volume_m3: f64,
    /// An estimate \[unverified as a bound\].
    pub volume_error_m3: f64,
    /// Faces that are not in the sums, with the reason.
    pub undecided: Vec<(TopologyId, &'static str)>,
}

/// Measures `body` by its surfaces and trimming curves (no tessellation).
pub fn measures(body: &Body) -> Result<Measures, PcurveError> {
    let pcurves = derive_pcurves(body, DEFAULT_TOL_M)?;
    let o = origin(body, FaceIx::at(0)).unwrap_or([0.0; 3]);
    let mut out = Measures::default();
    for (i, face) in body.faces().iter().enumerate() {
        let f = FaceIx::at(i);
        let index = TrimIndex::build(body, &pcurves, f).ok();
        let undecidable = index.as_ref().and_then(|x| x.undecidable()).map(|u| u.code());
        match face_part(body, f, index.as_ref(), o) {
            Ok([area, volume, error]) => {
                out.area_m2 += area;
                out.volume_m3 += volume;
                out.volume_error_m3 += error;
            }
            Err(why) => out.undecided.push((face.id().clone(), undecidable.unwrap_or(why))),
        }
    }
    Ok(out)
}

/// A point near the shell: a vertex of the face, or a point of its surface.
fn origin(body: &Body, f: FaceIx) -> Option<[f64; 3]> {
    let face = body.face(f)?;
    let vertex = face.loops().iter().find_map(|&l| {
        let c = body.r#loop(l)?.coedges().first()?;
        Some(body.vertex(body.edge(body.coedge(*c)?.edge())?.start())?.point())
    });
    vertex.or_else(|| Surf::of(face.surface())?.point([0.0, 0.0]).ok())
}
