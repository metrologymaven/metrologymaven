//! Approximation of `offset_surface` by a NURBS, with the sampled approximation error
//! (REQ-IO.CAD.STEP.GEOM-003, -004).
//!
//! The exact surface is `E(u, v) = S(u, v) + d N(u, v)`, `S` the mapped basis surface and `N` its
//! unit normal (`Su x Sv / |Su x Sv|`, ISO 10303-42 `offset_surface` [unverified clause]). The
//! approximant is a non-rational tensor-product B-spline over the same parameters: in each
//! direction a clamped knot vector on a breakpoint grid, cubic in a
//! direction along which `E` is curved and linear in a direction along which it is exactly
//! linear (the rulings of a plane, cylinder, cone or extrusion basis). It interpolates `E` at the
//! tensor grid of Greville abscissae (Schoenberg-Whitney holds, the collocation matrices are
//! totally positive, so banded Gaussian elimination without pivoting is stable [de Boor, A
//! Practical Guide to Splines, 1978]), solved first along `u` for every `v` column, then along
//! `v` for every row.
//!
//! `N` has one derivative less than `S`. So at a knot of the basis surface, where `S` has `c`
//! continuous derivatives, `E` has `c - 1`, and the knot gets the multiplicity that lets a cubic
//! have no more either, but at most 2: a triple one would be a crease, which nothing can be
//! measured against. A knot of the fit's own is single. Without that the error
//! falls with the first power of the span only.
//!
//! Where the curvature of the basis surface jumps at a knot, `E` goes on in the same tangent plane and its
//! speed `(1 - d k) S'` jumps, which no fit without a crease can follow. For the surface of a face
//! ([`Part::even`]) the parameter of the fit is therefore not that of the basis surface but a
//! piecewise linear function of it, [`Even`], in which the speed goes on (REQ-IO.CAD.STEP.GEOM-007).
//!
//! The error is `max |A(u, v) - E(u, v)|` over a grid of [`SAMPLES_PER_SPAN`] points per knot
//! span of the basis surface in each direction, and of 7 at least per span of the fit, span end
//! points shared. Measured
//! at equal parameters it bounds the distance from each sampled approximant point to the exact
//! surface from above. While it exceeds the tolerance, the spans of the curved directions in which
//! it does are halved, at most [`MAX_REFINEMENTS`] times or until that does not help; the best
//! result, if still above, is `approx_out_of_tolerance` with the achieved error. Everything runs in a fixed order with `+ - * /` written out and `fid_num`
//! square roots, so the result is bit-identical on every platform (D0).

use super::place::{axpy, dot, sub};
use super::{Approx, ApproxStatus, Fail, GeomOptions, ParamBox, SurfaceRef};
use fid_geo_nurbs::{AnalyticSurface, NurbsSurface, NurbsSurfaceParts, Surface};

use core::f64::consts::TAU;

/// Refinements after the first fit (REQ-IO.CAD.STEP.GEOM-004).
pub const MAX_REFINEMENTS: u32 = 10;
/// Steps per span at which a fit is looked at before it is refined.
const ROUGH: usize = 6;
/// A refinement that leaves more than this part of the error is the last one.
const STUCK: f64 = 0.7;
/// Sample points per knot span and direction, end points included (REQ-IO.CAD.STEP.GEOM-003).
pub const SAMPLES_PER_SPAN: usize = 33;
/// The same where there are very many spans, in steps.
const FEWEST: usize = 8;
/// Initial spans per full turn of a periodic analytic parameter.
pub const INITIAL_SPANS_PER_TURN: f64 = 8.0;
/// Largest number of knot spans in one direction of an approximant.
pub const MAX_FIT_SPANS: usize = 4096;

const CUBIC: usize = 3;

/// Steps along a knot at which the speeds on its two sides are compared.
const ALONG: usize = 5;
/// The step to either side for that, in parts of the span.
const BESIDE: f64 = 1.0 / 16_384.0;
/// Two ratios of speeds are one, and two directions are, within this.
const LIKE: f64 = 1e-4;

/// What is fitted, and for whom.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Part {
    /// The parameters of the fit, those of the basis surface.
    pub outer: Option<ParamBox>,
    /// Where the offset must not be turned over; `outer` when it is not known better.
    pub inner: Option<ParamBox>,
    /// Whether the parameter of the fit may differ from that of the basis surface.
    pub even: bool,
}

/// The parameter of the basis surface as a piecewise linear function of that of the fit.
struct Even {
    /// `(fit, basis, basis per fit)` where each piece begins.
    pieces: Vec<(f64, f64, f64)>,
}

impl Even {
    fn same() -> Even {
        Even { pieces: Vec::new() }
    }

    /// The parameter of the basis surface, and how fast it goes.
    fn base(&self, t: f64) -> (f64, f64) {
        let k = self.pieces.partition_point(|p| p.0 <= t).max(1);
        self.pieces.get(k - 1).map_or((t, 1.0), |&(from, at, rate)| (at + (t - from) * rate, rate))
    }

    fn fit(&self, x: f64) -> f64 {
        let k = self.pieces.partition_point(|p| p.1 <= x).max(1);
        self.pieces.get(k - 1).map_or(x, |&(from, at, rate)| from + (x - at) / rate)
    }
}

/// The offset over the parameters of the fit.
struct Exact<'a> {
    base: &'a dyn Surface,
    d: f64,
    even: [Even; 2],
}

/// The place, the normal and the first derivatives of the basis surface.
type Frame = ([f64; 3], [f64; 3], [[f64; 3]; 2]);

impl Exact<'_> {
    fn at(&self, u: f64, v: f64) -> Result<[f64; 3], Fail> {
        exact(self.base, self.d, self.even[0].base(u).0, self.even[1].base(v).0)
    }

    fn frame(&self, u: f64, v: f64) -> Result<Frame, Fail> {
        let ((u, a), (v, b)) = (self.even[0].base(u), self.even[1].base(v));
        let e = self.base.eval(u, v, 1).map_err(|_| Fail::Fit)?;
        let n = e.normal().map_err(|_| Fail::Fit)?.ok_or(Fail::DegenerateNormal)?;
        let (su, sv) = e.su.zip(e.sv).ok_or(Fail::Fit)?;
        Ok((e.p, n, [su.map(|x| x * a), sv.map(|x| x * b)]))
    }

    /// The derivative of the offset on the side of `x` that `h` points to, along the direction `dir`.
    fn speed(&self, dir: usize, x: f64, h: f64, across: f64) -> Result<[f64; 3], Fail> {
        let at = |x: f64| {
            let (u, v) = if dir == 0 { (x, across) } else { (across, x) };
            exact(self.base, self.d, u, v)
        };
        // At the knot itself the derivatives of a spline are those of its upper side; the place and the
        // normal are the same from both when it runs on in one tangent plane, so it is looked at beside it.
        let near = h * 1e-3;
        let (a, b, c) = (at(x + near)?, at(x + near + h)?, at(x + near + 2.0 * h)?);
        Ok([0, 1, 2].map(|k| ((4.0 * b[k] - 3.0 * a[k]) - c[k]) / (2.0 * h)))
    }

    /// The parameter in which the speed of the offset goes on over the breaks `at` of direction `dir`.
    fn even(&self, dir: usize, at: &[f64], times: &[usize], across: (f64, f64)) -> Result<Even, Fail> {
        let mut pieces = Vec::with_capacity(at.len());
        let (mut fit, mut rate, mut last) = (0.0, 1.0, 0.0);
        let mut jumps = false;
        for (i, &x) in at.iter().enumerate() {
            fit += if i > 0 { (x - last) / rate } else { x };
            last = x;
            if let (Some(&before), Some(&after)) = (i.checked_sub(1).and_then(|k| at.get(k)), at.get(i + 1)) {
                // A single knot of a cubic: the curvature goes on.
                if times.get(i).is_some_and(|&t| t > 1) {
                    if let Some(r) = self.ratio(dir, x, [before, after], across)? {
                        rate /= r;
                        jumps |= (r - 1.0).abs() > 1e-9;
                    }
                }
            }
            pieces.push((fit, x, rate));
        }
        Ok(if jumps { Even { pieces } } else { Even::same() })
    }

    /// Speed above the knot `x` by that below, when it is one number all along the knot and the direction
    /// goes on.
    fn ratio(&self, dir: usize, x: f64, to: [f64; 2], across: (f64, f64)) -> Result<Option<f64>, Fail> {
        let mut all: Option<(f64, f64)> = None;
        for k in 0..ALONG {
            let y = across.0 + (across.1 - across.0) * ((k as f64 + 0.5) / ALONG as f64);
            let [a, b] = to.map(|t| self.speed(dir, x, (t - x) * BESIDE, y));
            let (a, b) = (a?, b?);
            let size = |v: [f64; 3]| fid_num::f::sqrt(dot(v, v)).map_err(|_| Fail::NonFinite);
            let (la, lb) = (size(a)?, size(b)?);
            if !(la > 0.0 && lb > 0.0) || dot(a, b) < (1.0 - LIKE * LIKE) * (la * lb) {
                return Ok(None);
            }
            let r = lb / la;
            all = Some(all.map_or((r, r), |(lo, hi)| (if r < lo { r } else { lo }, if r > hi { r } else { hi })));
        }
        Ok(all.filter(|(lo, hi)| hi - lo <= LIKE * lo).map(|(lo, hi)| (lo + hi) / 2.0))
    }
}

/// One parameter direction of the fit.
#[derive(Clone)]
struct Axis {
    /// Breakpoints, strictly increasing.
    breaks: Vec<f64>,
    /// How often each breakpoint is a knot (the ends are clamped whatever it says).
    times: Vec<usize>,
    /// How often each span has been halved.
    halved: Vec<u32>,
    /// Steps in a span of the basis surface.
    fine: usize,
    /// True when `E` is curved along this direction (cubic, refined).
    curved: bool,
}

impl Axis {
    fn spans(&self) -> usize {
        self.breaks.len().saturating_sub(1)
    }

    fn degree(&self) -> usize {
        if self.curved {
            CUBIC
        } else {
            1
        }
    }

    /// Clamped knot vector with single interior knots.
    fn knots(&self) -> Vec<f64> {
        let q = self.degree();
        let mut k = Vec::with_capacity(self.breaks.len() + 2 * q);
        let last = self.breaks.len().saturating_sub(1);
        for (i, (&b, &t)) in self.breaks.iter().zip(&self.times).enumerate() {
            let t = if i == 0 || i == last { q + 1 } else { t.clamp(1, q) };
            k.extend(core::iter::repeat_n(b, t));
        }
        k
    }

    /// Steps in span `i`: `fine` for a span of the basis surface and half as many with
    /// each halving, but [`ROUGH`] at least; always so few when `rough`.
    fn steps(&self, i: usize, rough: bool) -> usize {
        let halved = self.halved.get(i).map_or(0, |&h| h.min(16));
        if rough {
            ROUGH
        } else {
            (self.fine >> halved).max(ROUGH)
        }
    }

    /// Sample parameters, span ends shared, each with its span and whether it begins it.
    fn samples(&self, rough: bool) -> Vec<(f64, usize, bool)> {
        let mut out = Vec::with_capacity(self.sample_count(rough));
        for (i, w) in self.breaks.windows(2).enumerate() {
            let (lo, hi) = (w[0], w[1]);
            let steps = self.steps(i, rough);
            for k in 0..steps {
                out.push((lo + (hi - lo) * (k as f64 / steps as f64), i, k == 0));
            }
        }
        if let Some(&last) = self.breaks.last() {
            out.push((last, self.spans(), true));
        }
        out
    }

    fn sample_count(&self, rough: bool) -> usize {
        (0..self.spans()).map(|i| self.steps(i, rough)).fold(1, usize::saturating_add)
    }

    /// Halves the spans that `which` names by their place.
    fn refine(&mut self, which: impl Fn(usize) -> bool) {
        let (mut breaks, mut times, mut halved) = (Vec::new(), Vec::new(), Vec::new());
        for (i, (&b, &t)) in self.breaks.iter().zip(&self.times).enumerate() {
            breaks.push(b);
            times.push(t);
            let Some((&next, &h)) = self.breaks.get(i + 1).zip(self.halved.get(i)) else { continue };
            if which(i) {
                breaks.push(b + (next - b) / 2.0);
                times.push(1);
                halved.extend([h.saturating_add(1); 2]);
            } else {
                halved.push(h);
            }
        }
        self.breaks = breaks;
        self.times = times;
        self.halved = halved;
    }
}

/// The knot span index of `t` in `knots` (degree `q`, `n` basis functions): the largest `s` in
/// `q..n` with `knots[s] <= t`, `n - 1` at the right end.
fn find_span(knots: &[f64], q: usize, n: usize, t: f64) -> usize {
    if t >= knots[n] {
        return n - 1;
    }
    let (mut lo, mut hi) = (q, n);
    while hi - lo > 1 {
        let mid = lo + (hi - lo) / 2;
        if t < knots[mid] {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    lo
}

/// The `q + 1` non-zero basis functions at `t` in span `s` (Cox-de Boor, The NURBS Book A2.2).
fn basis_funs(knots: &[f64], q: usize, s: usize, t: f64) -> [f64; CUBIC + 1] {
    let mut nb = [0.0_f64; CUBIC + 1];
    let mut left = [0.0_f64; CUBIC + 1];
    let mut right = [0.0_f64; CUBIC + 1];
    nb[0] = 1.0;
    for j in 1..=q {
        left[j] = t - knots[s + 1 - j];
        right[j] = knots[s + j] - t;
        let mut saved = 0.0;
        for (r, slot) in nb.iter_mut().enumerate().take(j) {
            let tmp = *slot / (right[r + 1] + left[j - r]);
            *slot = saved + right[r + 1] * tmp;
            saved = left[j - r] * tmp;
        }
        nb[j] = saved;
    }
    nb
}

/// The Greville abscissae of `knots` for degree `q`: the mean of `q` knots in a row.
fn greville(knots: &[f64], q: usize) -> Vec<f64> {
    let inner = knots.get(1..knots.len().saturating_sub(1)).unwrap_or_default();
    inner.windows(q.max(1)).map(|w| w.iter().sum::<f64>() / q as f64).collect()
}

/// LU factors (no pivoting) of a banded collocation matrix. Only the band is stored: row `i`
/// holds columns `i - w ..= i + w` at `i * (2w + 1) + (j + w - i)`, `w` the degree. At the
/// Greville abscissae every non-zero `N_j(xi_i)` has `|i - j| <= w` (the span holding `xi_i` is
/// in `i ..= i + w`), and elimination without pivoting creates no fill outside the band, so the
/// storage is `n (2w + 1)` values, linear in the knot count.
struct Banded {
    n: usize,
    band: usize,
    a: Vec<f64>,
}

impl Banded {
    /// Index of `(i, j)`, `|i - j| <= band` (callers stay inside the band).
    fn at(&self, i: usize, j: usize) -> usize {
        i * (2 * self.band + 1) + (j + self.band - i)
    }

    /// Collocation matrix `N_j(xi_i)` at the Greville abscissae of `knots`, factored.
    fn collocation(knots: &[f64], q: usize) -> Result<(Banded, Vec<f64>), Fail> {
        let n = knots.len() - q - 1;
        let xi = greville(knots, q);
        let width = n.checked_mul(2 * q + 1).ok_or(Fail::ApproxBudget)?;
        let mut m = Banded { n, band: q, a: vec![0.0_f64; width] };
        for (i, &t) in xi.iter().enumerate() {
            let s = find_span(knots, q, n, t);
            let nb = basis_funs(knots, q, s, t);
            for (r, &b) in nb.iter().enumerate().take(q + 1) {
                let j = s - q + r;
                if i.abs_diff(j) > q {
                    if b != 0.0 {
                        return Err(Fail::Fit);
                    }
                    continue;
                }
                let k = m.at(i, j);
                m.a[k] = b;
            }
        }
        m.factor()?;
        Ok((m, xi))
    }

    fn factor(&mut self) -> Result<(), Fail> {
        let (n, w) = (self.n, self.band);
        for k in 0..n {
            let piv = self.a[self.at(k, k)];
            if !piv.is_finite() || piv == 0.0 {
                return Err(Fail::Fit);
            }
            for i in k + 1..n.min(k + w + 1) {
                let ik = self.at(i, k);
                let f = self.a[ik] / piv;
                self.a[ik] = f;
                if f != 0.0 {
                    // Row k's band ends at k + w, row i's at i + w > k + w.
                    for j in k + 1..n.min(k + w + 1) {
                        let (ij, kj) = (self.at(i, j), self.at(k, j));
                        self.a[ij] -= f * self.a[kj];
                    }
                }
            }
        }
        Ok(())
    }

    /// Solves in place for one right-hand side of points.
    fn solve(&self, b: &mut [[f64; 3]]) -> Result<(), Fail> {
        let (n, w) = (self.n, self.band);
        for k in 0..n {
            for i in k + 1..n.min(k + w + 1) {
                let f = self.a[self.at(i, k)];
                if f != 0.0 {
                    b[i] = axpy(b[i], -f, b[k]);
                }
            }
        }
        for i in (0..n).rev() {
            let mut s = b[i];
            for (j, bj) in b.iter().enumerate().skip(i + 1).take(w) {
                s = axpy(s, -self.a[self.at(i, j)], *bj);
            }
            let d = self.a[self.at(i, i)];
            b[i] = [s[0] / d, s[1] / d, s[2] / d];
            if !b[i].iter().all(|c| c.is_finite()) {
                return Err(Fail::NonFinite);
            }
        }
        Ok(())
    }
}

/// The base surface behind the evaluation traits.
fn as_surface(base: &SurfaceRef) -> Result<&dyn Surface, Fail> {
    match base {
        SurfaceRef::Analytic(a) => Ok(a),
        SurfaceRef::Nurbs(s) | SurfaceRef::Extrusion { nurbs: s, .. } | SurfaceRef::Revolution { nurbs: s, .. } => {
            Ok(s)
        }
        SurfaceRef::Approximated(_) => Err(Fail::Unsupported { at: 0 }),
    }
}

/// `(u curved, v curved)` of the offset of `base`.
fn curvature_dirs(base: &SurfaceRef) -> (bool, bool) {
    match base {
        SurfaceRef::Analytic(AnalyticSurface::Plane(_)) => (false, false),
        SurfaceRef::Analytic(AnalyticSurface::Cylinder(_) | AnalyticSurface::Cone(_)) => (true, false),
        SurfaceRef::Extrusion { .. } => (true, false),
        _ => (true, true),
    }
}

/// Initial breakpoints of one direction over `[lo, hi]`.
fn initial_axis(base: &SurfaceRef, dir_u: bool, lo: f64, hi: f64, curved: bool) -> Result<Axis, Fail> {
    if !curved {
        return Ok(Axis {
            breaks: vec![lo, hi],
            times: vec![1; 2],
            halved: vec![0],
            fine: SAMPLES_PER_SPAN - 1,
            curved,
        });
    }
    let mut breaks = vec![lo];
    let mut times = vec![1];
    match base {
        SurfaceRef::Analytic(_) => {
            let k = INITIAL_SPANS_PER_TURN * ((hi - lo) / TAU);
            let k = if k.is_finite() && k > 2.0 { k.ceil() } else { 2.0 };
            if k > MAX_FIT_SPANS as f64 {
                return Err(Fail::ApproxBudget);
            }
            let k = k as usize;
            for i in 1..k {
                breaks.push(lo + (hi - lo) * (i as f64 / k as f64));
                times.push(1);
            }
        }
        SurfaceRef::Nurbs(s) | SurfaceRef::Extrusion { nurbs: s, .. } | SurfaceRef::Revolution { nurbs: s, .. } => {
            let (kv, p) = if dir_u { (s.knots_u(), s.degree_u()) } else { (s.knots_v(), s.degree_v()) };
            for &k in kv.as_slice() {
                if k > lo && k < hi && breaks.last().is_some_and(|&b| k > b) {
                    breaks.push(k);
                    let m = kv.as_slice().iter().filter(|&&x| x == k).count();
                    times.push((CUBIC + 1 + m).saturating_sub(p).clamp(1, CUBIC - 1));
                }
            }
        }
        SurfaceRef::Approximated(_) => return Err(Fail::Unsupported { at: 0 }),
    }
    breaks.push(hi);
    times.push(1);
    let halved = vec![0; breaks.len().saturating_sub(1)];
    let mut axis = Axis { breaks, times, halved, fine: SAMPLES_PER_SPAN - 1, curved };
    if axis.spans() < 2 {
        axis.refine(|_| true);
    }
    if axis.spans() > MAX_FIT_SPANS {
        return Err(Fail::ApproxBudget);
    }
    Ok(axis)
}

/// `E(u, v) = S(u, v) + d N(u, v)`.
fn exact(base: &dyn Surface, d: f64, u: f64, v: f64) -> Result<[f64; 3], Fail> {
    let e = base.eval(u, v, 1).map_err(|_| Fail::Fit)?;
    let nrm = e.normal().map_err(|_| Fail::Fit)?.ok_or(Fail::DegenerateNormal)?;
    Ok(axpy(e.p, d, nrm))
}

/// One fit on the grid `(au, av)`.
fn fit(base: &Exact<'_>, au: &Axis, av: &Axis) -> Result<NurbsSurface, Fail> {
    let (ku, kv) = (au.knots(), av.knots());
    let (qu, qv) = (au.degree(), av.degree());
    let (mu, xi) = Banded::collocation(&ku, qu)?;
    let (mv, eta) = Banded::collocation(&kv, qv)?;
    let (n_u, n_v) = (xi.len(), eta.len());
    // net[i * n_v + j] = E(xi_i, eta_j)
    let mut net = Vec::with_capacity(n_u * n_v);
    for &u in &xi {
        for &v in &eta {
            net.push(base.at(u, v)?);
        }
    }
    let mut col = vec![[0.0_f64; 3]; n_u];
    for j in 0..n_v {
        for (i, c) in col.iter_mut().enumerate() {
            *c = net[i * n_v + j];
        }
        mu.solve(&mut col)?;
        for (i, c) in col.iter().enumerate() {
            net[i * n_v + j] = *c;
        }
    }
    for row in net.chunks_mut(n_v) {
        mv.solve(row)?;
    }
    NurbsSurface::new(NurbsSurfaceParts {
        degree_u: qu,
        degree_v: qv,
        knots_u: ku,
        knots_v: kv,
        n_u,
        n_v,
        ctrl: net,
        weights: None,
        periodic_u: false,
        periodic_v: false,
    })
    .map_err(|_| Fail::Fit)
}

/// The squared distance `|A - E|` at `(u, v)`.
fn error2(base: &Exact<'_>, approx: &NurbsSurface, u: f64, v: f64) -> Result<f64, Fail> {
    let a = approx.eval(u, v, 0).map_err(|_| Fail::Fit)?.p;
    let r = sub(a, base.at(u, v)?);
    Some(dot(r, r)).filter(|x| x.is_finite()).ok_or(Fail::NonFinite)
}

/// `max |A - E|` over the sample grid.
fn measure(base: &Exact<'_>, approx: &NurbsSurface, au: &Axis, av: &Axis) -> Result<f64, Fail> {
    let (us, vs) = (au.samples(false), av.samples(false));
    let mut most = 0.0_f64;
    for &(u, ..) in &us {
        for &(v, ..) in &vs {
            let d2 = error2(base, approx, u, v)?;
            if d2 > most {
                most = d2;
            }
        }
    }
    fid_num::f::sqrt(most).map_err(|_| Fail::NonFinite)
}

/// Whether the approximated offset is turned over against its basis surface at a sample point in `inner`
/// (parameters of the basis surface).
fn folds(base: &Exact<'_>, approx: &NurbsSurface, au: &Axis, av: &Axis, inner: &ParamBox) -> Result<bool, Fail> {
    let cross =
        |a: [f64; 3], b: [f64; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let within = |x: f64, (lo, hi): (f64, f64)| x >= lo && x <= hi;
    let vs: Vec<f64> =
        av.samples(true).iter().map(|s| s.0).filter(|&v| within(base.even[1].base(v).0, inner.v)).collect();
    for u in au.samples(true).iter().map(|s| s.0).filter(|&u| within(base.even[0].base(u).0, inner.u)) {
        for &v in &vs {
            let (_, n, [su, sv]) = base.frame(u, v)?;
            let a = approx.eval(u, v, 1).map_err(|_| Fail::Fit)?;
            let (Some(au), Some(av)) = (a.su, a.sv) else { return Err(Fail::Fit) };
            let determinant = dot(cross(au, av), n);
            let trace = dot(cross(au, sv), n) + dot(cross(su, av), n);
            if !(determinant > 0.0 && trace > 0.0) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// The error of each span of `along`, looked at in a few points. On a line at an abscissa of the other
/// direction, `across`, the fit interpolates in that direction, so only `along` is to blame for what is off.
fn errors(at: &mut dyn FnMut(f64, f64) -> Result<f64, Fail>, along: &Axis, across: &Axis) -> Result<Vec<f64>, Fail> {
    let lines = greville(&across.knots(), across.degree());
    let mut out = vec![0.0_f64; along.spans()];
    for &(x, span, first) in &along.samples(true) {
        for &y in &lines {
            let d2 = at(x, y)?;
            // The end of a span counts for the one before it too.
            for k in [Some(span), span.checked_sub(1).filter(|_| first)].into_iter().flatten() {
                if let Some(m) = out.get_mut(k).filter(|m| d2 > **m) {
                    *m = d2;
                }
            }
        }
    }
    for x in &mut out {
        *x = fid_num::f::sqrt(*x).map_err(|_| Fail::NonFinite)?;
    }
    Ok(out)
}

/// The parameter box of the fit: the base's domain where finite, else the caller's box, else
/// `[0, 1]` (then `defaulted`). A caller box always wins.
fn fit_domain(base: &dyn Surface, hint: Option<&ParamBox>) -> Result<(ParamBox, bool), Fail> {
    if let Some(b) = hint {
        let ok = |r: (f64, f64)| r.0.is_finite() && r.1.is_finite() && r.0 < r.1;
        if !(ok(b.u) && ok(b.v)) {
            return Err(Fail::BadDomain);
        }
        return Ok((*b, false));
    }
    let (du, dv) = base.domain();
    let mut defaulted = false;
    let mut fix = |r: (f64, f64)| {
        if r.0.is_finite() && r.1.is_finite() {
            r
        } else {
            defaulted = true;
            (0.0, 1.0)
        }
    };
    let b = ParamBox { u: fix(du), v: fix(dv) };
    Ok((b, defaulted))
}

/// Approximates the offset of `base` by `distance_m` (REQ-IO.CAD.STEP.GEOM-003, -004).
pub(crate) fn offset(
    base: &SurfaceRef,
    distance_m: f64,
    opts: &GeomOptions,
    part: &Part,
) -> Result<(NurbsSurface, Approx), Fail> {
    let s = as_surface(base)?;
    let (domain, domain_defaulted) = fit_domain(s, part.outer.as_ref())?;
    let (cu, cv) = curvature_dirs(base);
    let mut au = initial_axis(base, true, domain.u.0, domain.u.1, cu)?;
    let mut av = initial_axis(base, false, domain.v.0, domain.v.1, cv)?;
    let same = || [Even::same(), Even::same()];
    let mut base = Exact { base: s, d: distance_m, even: same() };
    if part.even {
        let u = if cu { base.even(0, &au.breaks, &au.times, domain.v)? } else { Even::same() };
        let v = if cv { base.even(1, &av.breaks, &av.times, domain.u)? } else { Even::same() };
        base.even = [u, v];
        for (axis, even) in [&mut au, &mut av].into_iter().zip(&base.even) {
            axis.breaks.iter_mut().for_each(|x| *x = even.fit(*x));
        }
    }
    // Very many spans are looked at in fewer places each, rather than not at all.
    let samples = |au: &Axis, av: &Axis| (au.sample_count(false) as u64).saturating_mul(av.sample_count(false) as u64);
    while samples(&au, &av) > opts.max_approx_samples / 4 && au.fine > FEWEST {
        au.fine /= 2;
        av.fine /= 2;
    }
    let mut best: Option<(NurbsSurface, Axis, Axis, u32, f64)> = None;
    let mut refined = 0u32;
    let mut done = None;
    loop {
        if samples(&au, &av) > opts.max_approx_samples || au.spans() > MAX_FIT_SPANS || av.spans() > MAX_FIT_SPANS {
            break;
        }
        let nurbs = fit(&base, &au, &av)?;
        let mut at = |u, v| error2(&base, &nurbs, u, v);
        let eu = errors(&mut at, &au, &av)?;
        let ev = errors(&mut |v, u| at(u, v), &av, &au)?;
        // The error of both directions together is about the sum, and not more than a few times that.
        let largest = |e: &[f64]| e.iter().fold(0.0_f64, |m, &x| if x > m { x } else { m });
        let mut most = largest(&eu) + largest(&ev);
        let last = refined >= MAX_REFINEMENTS || !(cu || cv);
        if most <= opts.approx_tol_m || last {
            // Good at a few points: now at all of them.
            most = measure(&base, &nurbs, &au, &av)?;
        }
        let kept = (nurbs, au.clone(), av.clone(), refined, most);
        if most <= opts.approx_tol_m || last {
            done = Some(kept);
            break;
        }
        // Halving that does not help any more (a fold of the surface itself) is not worth its time.
        let before = best.as_ref().map_or(f64::INFINITY, |b| b.4);
        let stuck = refined >= 4 && most > STUCK * before;
        if most < before {
            best = Some(kept);
        }
        if stuck {
            break;
        }
        // Only the spans that are off; the error of the others is mostly far below.
        let off = |e: &[f64], i: usize| e.get(i).is_some_and(|x| *x > 0.25 * opts.approx_tol_m);
        if cu {
            au.refine(|i| off(&eu, i));
        }
        if cv {
            av.refine(|i| off(&ev, i));
        }
        refined += 1;
    }
    let full = |(nurbs, au, av, refined, _): (NurbsSurface, Axis, Axis, u32, f64)| {
        let most = measure(&base, &nurbs, &au, &av)?;
        Ok::<_, Fail>((nurbs, au, av, refined, most))
    };
    let chosen = match (done, best) {
        (Some(d), Some(b)) if d.4 > b.4 => {
            let b = full(b)?;
            if b.4 < d.4 {
                b
            } else {
                d
            }
        }
        (Some(d), _) => d,
        (None, Some(b)) => full(b)?,
        (None, None) => return Err(Fail::ApproxBudget),
    };
    let (nurbs, au, av, refined, most) = chosen;
    let approx = Approx {
        max_dev_m: most,
        tolerance_m: opts.approx_tol_m,
        samples: samples(&au, &av),
        grid: [au.sample_count(false), av.sample_count(false)],
        spans: [au.spans(), av.spans()],
        refined,
        domain,
        domain_defaulted,
        folds: folds(&base, &nurbs, &au, &av, part.inner.as_ref().unwrap_or(&domain))?,
        status: if most <= opts.approx_tol_m { ApproxStatus::WithinTolerance } else { ApproxStatus::OutOfTolerance },
    };
    Ok((nurbs, approx))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use fid_geo_nurbs::{invert_surface, InvertError};

    fn surface(du: usize, ku: &[f64], dv: usize, kv: &[f64], ctrl: Vec<[f64; 3]>) -> SurfaceRef {
        let (n_u, n_v) = (ku.len() - du - 1, kv.len() - dv - 1);
        let parts = NurbsSurfaceParts {
            degree_u: du,
            degree_v: dv,
            knots_u: ku.to_vec(),
            knots_v: kv.to_vec(),
            n_u,
            n_v,
            ctrl,
            weights: None,
            periodic_u: false,
            periodic_v: false,
        };
        SurfaceRef::Nurbs(NurbsSurface::new(parts).unwrap())
    }

    /// 20 mm of a flat that runs into the parabola `z = x^2 / (2 r)`, 20 mm wide. The second piece has `step`
    /// times the parameters of the first one. Smooth, but for the curvature.
    fn flat_into_round(r: f64, step: f64) -> SurfaceRef {
        let l = 0.02;
        let xz = [[-l, 0.0], [-l / 2.0, 0.0], [0.0, 0.0], [l / 2.0, 0.0], [l, l * l / (2.0 * r)]];
        let ctrl = xz.iter().flat_map(|p| [0.0, 0.02].map(|y| [p[0], y, p[1]])).collect();
        let end = 1.0 + step;
        surface(2, &[0.0, 0.0, 0.0, 1.0, 1.0, end, end, end], 1, &[0.0, 0.0, 1.0, 1.0], ctrl)
    }

    /// A cubic sheet of 20 x 20 mm whose curvature jumps at the double knot in the middle, by another amount
    /// at every `v`: no parameter helps there. With `kink` the knot is triple and the tangent jumps.
    fn uneven(kink: bool) -> SurfaceRef {
        let xs: &[f64] = if kink { &[0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0] } else { &[0.0, 1.0, 2.0, 4.0, 5.0, 6.0] };
        let mut ctrl = Vec::new();
        for &x in xs {
            for j in 0..4 {
                let j = f64::from(j);
                let past = (x - 4.0).max(0.0) / 2.0;
                let bend = past * past * (0.06 + j * j / 60.0);
                let up = if kink { (x - 3.0).max(0.0) * 0.1 } else { 0.0 };
                ctrl.push([0.02 * x / 6.0, 0.02 * j / 3.0, 0.02 * (bend + up)]);
            }
        }
        let k: &[f64] = if kink { &[0.0, 0.0, 0.0, 0.0, 0.5, 0.5, 0.5, 1.0, 1.0, 1.0, 1.0] } else { &DOUBLE };
        surface(3, k, 3, &[0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0], ctrl)
    }

    const DOUBLE: [f64; 10] = [0.0, 0.0, 0.0, 0.0, 0.5, 0.5, 1.0, 1.0, 1.0, 1.0];

    fn options() -> GeomOptions {
        GeomOptions::default()
    }

    /// The largest distance from the base surface, less the offset, over a grid of its own.
    fn far(base: &SurfaceRef, d: f64, fit: &NurbsSurface) -> f64 {
        let SurfaceRef::Nurbs(b) = base else { panic!() };
        let ((u0, u1), (v0, v1)) = fit.domain();
        let mut most = 0.0_f64;
        for i in 0..=61 {
            for j in 0..=23 {
                let at = (u0 + (u1 - u0) * f64::from(i) / 61.0, v0 + (v1 - v0) * f64::from(j) / 23.0);
                let p = fit.eval(at.0, at.1, 0).unwrap().p;
                let (Ok(foot) | Err(InvertError::NonConvergence { best: foot })) = invert_surface(b, p) else {
                    panic!()
                };
                most = most.max((foot.distance - d.abs()).abs());
            }
        }
        most
    }

    #[test]
    fn a_jump_of_the_curvature_needs_no_fine_spans() {
        for step in [1.0, 3.0] {
            for d in [0.002, -0.002] {
                let base = flat_into_round(0.015, step);
                let even = Part { even: true, ..Part::default() };
                let (fit, a) = offset(&base, d, &options(), &even).unwrap();
                assert!(a.max_dev_m <= 1e-7 && a.spans[0] <= 40 && !a.folds, "{step} {d}: {a:?}");
                assert!(far(&base, d, &fit) <= 1.2e-7, "{step} {d}");
                // Over the parameters of the base surface it takes many more, or does not get there.
                let (_, same) = offset(&base, d, &options(), &Part::default()).unwrap();
                assert!(same.spans[0] > a.spans[0] || same.max_dev_m > 1e-7, "{step} {d}: {same:?} {a:?}");
            }
        }
    }

    #[test]
    fn the_ratio_of_the_speeds_is_that_of_the_offset() {
        // z = x^2 / (2 r) has the curvature 1 / r at x = 0, so the speed jumps by 1 - d / r, times 1 / step.
        for (step, d) in [(1.0, 0.003), (3.0, 0.003), (3.0, -0.003)] {
            let SurfaceRef::Nurbs(s) = flat_into_round(0.015, step) else { panic!() };
            let e = Exact { base: &s, d, even: [Even::same(), Even::same()] };
            let r = e.ratio(0, 1.0, [0.0, 1.0 + step], (0.0, 1.0)).unwrap().unwrap();
            assert!((r * step / (1.0 - d / 0.015) - 1.0).abs() < 1e-3, "{step} {d}: {r}");
        }
        let SurfaceRef::Nurbs(s) = uneven(false) else { panic!() };
        let e = Exact { base: &s, d: 0.002, even: [Even::same(), Even::same()] };
        assert_eq!(e.ratio(0, 0.5, [0.0, 1.0], (0.0, 1.0)).unwrap(), None);
    }

    #[test]
    fn even_parameters_go_there_and_back() {
        let even = Even { pieces: vec![(0.0, 0.0, 1.0), (1.0, 1.0, 4.0), (1.5, 3.0, 0.5)] };
        for (t, x, rate) in [(0.5, 0.5, 1.0), (1.0, 1.0, 4.0), (1.25, 2.0, 4.0), (1.5, 3.0, 0.5), (3.5, 4.0, 0.5)] {
            assert_eq!(even.base(t), (x, rate));
            assert_eq!(even.fit(x), t);
        }
        assert_eq!(Even::same().base(7.0), (7.0, 1.0));
    }

    /// Where no parameter helps, the knots of the base surface are double in the fit, and it is refined on
    /// for as long as that helps.
    #[test]
    fn a_curvature_that_jumps_unevenly_is_followed_by_refining() {
        let base = uneven(false);
        let (fit, a) = offset(&base, 0.002, &options(), &Part { even: true, ..Part::default() }).unwrap();
        // The error halves with each step there, and no faster.
        assert!(a.max_dev_m <= 5e-7 && a.refined > 4, "{a:?}");
        assert!(far(&base, 0.002, &fit) <= 5e-7);
        let twice = fit.knots_u().as_slice().windows(2).filter(|w| w[0] == w[1]).count();
        assert_eq!(twice, 3 + 1 + 3);
    }

    /// The error of a fit that stays bad is measured on all points and not told too small, and no time is
    /// spent on halving that does not help.
    #[test]
    fn an_offset_with_a_gap_is_told_with_its_error() {
        let base = uneven(true);
        let (fit, a) = offset(&base, 0.002, &options(), &Part { even: true, ..Part::default() }).unwrap();
        assert!(a.max_dev_m > 1e-5 && a.refined <= 6, "{a:?}");
        assert_eq!(a.status, ApproxStatus::OutOfTolerance);
        let SurfaceRef::Nurbs(b) = &base else { panic!() };
        let e = Exact { base: b, d: 0.002, even: [Even::same(), Even::same()] };
        let mut most = 0.0_f64;
        for i in 0..=400 {
            for j in 0..=40 {
                let d2 = error2(&e, &fit, f64::from(i) / 400.0, f64::from(j) / 40.0).unwrap();
                most = most.max(d2.sqrt());
            }
        }
        assert!(a.max_dev_m >= 0.9 * most, "{most} {a:?}");
    }

    #[test]
    fn an_offset_deeper_than_the_bend_folds() {
        // The smallest radius is 10 mm, at x = 0, on the side of +z.
        let base = flat_into_round(0.01, 1.0);
        let folds = |d: f64, inner: Option<ParamBox>| {
            offset(&base, d, &options(), &Part { outer: None, inner, even: true }).unwrap().1.folds
        };
        let up = if folds(0.012, None) { 1.0 } else { -1.0 };
        assert!(folds(up * 0.012, None) && !folds(up * 0.008, None) && !folds(-up * 0.012, None));
        // On the flat part nothing is turned over.
        assert!(!folds(up * 0.012, Some(ParamBox { u: (0.1, 0.8), v: (0.0, 1.0) })));
        // A ball-like cap turned over in both directions looks at first as if it were not.
        let mut ctrl = Vec::new();
        for i in 0..3 {
            for j in 0..3 {
                let (x, y) = (0.01 * f64::from(i - 1), 0.01 * f64::from(j - 1));
                ctrl.push([x, y, 0.005 * f64::from((i - 1) * (i - 1) + (j - 1) * (j - 1))]);
            }
        }
        let k = [0.0, 0.0, 0.0, 1.0, 1.0, 1.0];
        let cap = surface(2, &k, 2, &k, ctrl);
        let small = Some(ParamBox { u: (0.45, 0.55), v: (0.45, 0.55) });
        let part = Part { outer: small, inner: small, even: true };
        let both: Vec<bool> = [0.03, -0.03].map(|d| offset(&cap, d, &options(), &part).unwrap().1.folds).to_vec();
        assert_eq!(both.iter().filter(|f| **f).count(), 1);
    }

    #[test]
    fn very_many_spans_are_looked_at_in_fewer_places() {
        let base = uneven(false);
        let few = GeomOptions { max_approx_samples: 6_000, approx_tol_m: 1e-4, ..options() };
        let (_, a) = offset(&base, 0.002, &few, &Part::default()).unwrap();
        assert!(a.samples <= 1_500 && a.max_dev_m <= 1e-4, "{a:?}");
        let (_, b) = offset(&base, 0.002, &GeomOptions { approx_tol_m: 1e-4, ..options() }, &Part::default()).unwrap();
        assert!(b.samples > a.samples && b.grid[0] >= 65, "{b:?}");
    }
}
