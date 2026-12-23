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
/// Initial spans per full turn of a periodic analytic parameter.
pub const INITIAL_SPANS_PER_TURN: f64 = 8.0;
/// Largest number of knot spans in one direction of an approximant.
pub const MAX_FIT_SPANS: usize = 4096;

const CUBIC: usize = 3;

/// One parameter direction of the fit.
#[derive(Clone)]
struct Axis {
    /// Breakpoints, strictly increasing.
    breaks: Vec<f64>,
    /// How often each breakpoint is a knot (the ends are clamped whatever it says).
    times: Vec<usize>,
    /// How often each span has been halved.
    halved: Vec<u32>,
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

    /// Steps in span `i`: [`SAMPLES_PER_SPAN`] points for a span of the basis surface and half as many with
    /// each halving, but [`ROUGH`] at least; always so few when `rough`.
    fn steps(&self, i: usize, rough: bool) -> usize {
        let halved = self.halved.get(i).map_or(0, |&h| h.min(16));
        if rough {
            ROUGH
        } else {
            ((SAMPLES_PER_SPAN - 1) >> halved).max(ROUGH)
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
        return Ok(Axis { breaks: vec![lo, hi], times: vec![1; 2], halved: vec![0], curved });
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
    let mut axis = Axis { breaks, times, halved, curved };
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
fn fit(base: &dyn Surface, d: f64, au: &Axis, av: &Axis) -> Result<NurbsSurface, Fail> {
    let (ku, kv) = (au.knots(), av.knots());
    let (qu, qv) = (au.degree(), av.degree());
    let (mu, xi) = Banded::collocation(&ku, qu)?;
    let (mv, eta) = Banded::collocation(&kv, qv)?;
    let (n_u, n_v) = (xi.len(), eta.len());
    // net[i * n_v + j] = E(xi_i, eta_j)
    let mut net = Vec::with_capacity(n_u * n_v);
    for &u in &xi {
        for &v in &eta {
            net.push(exact(base, d, u, v)?);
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
fn error2(base: &dyn Surface, d: f64, approx: &NurbsSurface, u: f64, v: f64) -> Result<f64, Fail> {
    let a = approx.eval(u, v, 0).map_err(|_| Fail::Fit)?.p;
    let r = sub(a, exact(base, d, u, v)?);
    Some(dot(r, r)).filter(|x| x.is_finite()).ok_or(Fail::NonFinite)
}

/// `max |A - E|` over the sample grid.
fn measure(base: &dyn Surface, d: f64, approx: &NurbsSurface, au: &Axis, av: &Axis) -> Result<f64, Fail> {
    let (us, vs) = (au.samples(false), av.samples(false));
    let mut most = 0.0_f64;
    for &(u, ..) in &us {
        for &(v, ..) in &vs {
            let d2 = error2(base, d, approx, u, v)?;
            if d2 > most {
                most = d2;
            }
        }
    }
    fid_num::f::sqrt(most).map_err(|_| Fail::NonFinite)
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
    hint: Option<&ParamBox>,
) -> Result<(NurbsSurface, Approx), Fail> {
    let s = as_surface(base)?;
    let (domain, domain_defaulted) = fit_domain(s, hint)?;
    let (cu, cv) = curvature_dirs(base);
    let mut au = initial_axis(base, true, domain.u.0, domain.u.1, cu)?;
    let mut av = initial_axis(base, false, domain.v.0, domain.v.1, cv)?;
    let mut best: Option<(NurbsSurface, Axis, Axis, u32, f64)> = None;
    let mut refined = 0u32;
    let mut done = None;
    loop {
        let samples = (au.sample_count(false) as u64).saturating_mul(av.sample_count(false) as u64);
        if samples > opts.max_approx_samples || au.spans() > MAX_FIT_SPANS || av.spans() > MAX_FIT_SPANS {
            break;
        }
        let nurbs = fit(s, distance_m, &au, &av)?;
        let mut at = |u, v| error2(s, distance_m, &nurbs, u, v);
        let eu = errors(&mut at, &au, &av)?;
        let ev = errors(&mut |v, u| at(u, v), &av, &au)?;
        // The error of both directions together is about the sum, and not more than a few times that.
        let largest = |e: &[f64]| e.iter().fold(0.0_f64, |m, &x| if x > m { x } else { m });
        let mut most = largest(&eu) + largest(&ev);
        let last = refined >= MAX_REFINEMENTS || !(cu || cv);
        if most <= opts.approx_tol_m || last {
            // Good at a few points: now at all of them.
            most = measure(s, distance_m, &nurbs, &au, &av)?;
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
        let most = measure(s, distance_m, &nurbs, &au, &av)?;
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
        samples: (au.sample_count(false) as u64).saturating_mul(av.sample_count(false) as u64),
        grid: [au.sample_count(false), av.sample_count(false)],
        spans: [au.spans(), av.spans()],
        refined,
        domain,
        domain_defaulted,
        status: if most <= opts.approx_tol_m { ApproxStatus::WithinTolerance } else { ApproxStatus::OutOfTolerance },
    };
    Ok((nurbs, approx))
}
