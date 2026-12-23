//! Area, volume and centre of a body by integrating its exact surfaces over its trimming
//! curves (Green's theorem in the parameter plane). Independent of every tessellation; used to
//! compare imported bodies with another program.

#![allow(dead_code, clippy::unwrap_used, clippy::unreachable)]

use fid_geo_cad::topo::trim::Rule;
use fid_geo_cad::{derive_pcurves, Body, Face, Sense, SurfaceDef, TrimIndex, DEFAULT_TOL_M};
use fid_geo_nurbs::{AnalyticSurface, Surface, SurfaceDerivs};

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
const G3: [(f64, f64); 3] =
    [(-0.774_596_669_241_483_4, 5.0 / 9.0), (0.0, 8.0 / 9.0), (0.774_596_669_241_483_4, 5.0 / 9.0)];

#[derive(Debug, Clone, Default)]
pub struct Measures {
    pub area: f64,
    pub volume: f64,
    /// Faces whose boundary is not known, with the reason.
    pub undecided: Vec<(String, &'static str)>,
}

fn eval(s: &SurfaceDef, u: f64, v: f64) -> Option<SurfaceDerivs> {
    if let Some(a) = s.as_analytic() {
        return a.eval(u, v, 1).ok();
    }
    let n = s.as_nurbs()?;
    let ((u0, u1), (v0, v1)) = n.domain();
    let wrap = |x: f64, lo: f64, hi: f64, p: bool| {
        if p {
            let r = x - ((x - lo) / (hi - lo)).floor() * (hi - lo);
            r.clamp(lo, hi)
        } else {
            x.clamp(lo, hi)
        }
    };
    n.eval(wrap(u, u0, u1, n.periodic_u()), wrap(v, v0, v1, n.periodic_v()), 1).ok()
}

/// `(|Su x Sv|, (S - o) . (Su x Sv) / 3)`.
fn integrand(s: &SurfaceDef, u: f64, v: f64, o: [f64; 3]) -> [f64; 2] {
    let Some(d) = eval(s, u, v) else { return [f64::NAN; 2] };
    let (Some(a), Some(b)) = (d.su, d.sv) else { return [f64::NAN; 2] };
    let c = [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let len = (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt();
    let dot = (0..3).map(|i| (d.p[i] - o[i]) * c[i]).sum::<f64>();
    [len, dot / 3.0]
}

/// Knots of the surface in direction `n`, or none.
fn breaks(s: &SurfaceDef, n: usize) -> Vec<f64> {
    match s.as_nurbs() {
        Some(x) => {
            let mut k = if n == 0 { x.knots_u().as_slice() } else { x.knots_v().as_slice() }.to_vec();
            k.dedup();
            k
        }
        None => Vec::new(),
    }
}

/// The inner integral from `n0` to `n1` in direction `n` at `p` in the other one.
fn inner(s: &SurfaceDef, n: usize, p: f64, n0: f64, n1: f64, o: [f64; 3], cuts: &[f64]) -> [f64; 2] {
    let (lo, hi, sign) = if n0 <= n1 { (n0, n1, 1.0) } else { (n1, n0, -1.0) };
    let mut at = vec![lo];
    at.extend(cuts.iter().copied().filter(|&c| c > lo && c < hi));
    at.push(hi);
    let parts = if cuts.is_empty() { 4 } else { 2 };
    let mut out = [0.0; 2];
    for w in at.windows(2) {
        let h = (w[1] - w[0]) / parts as f64;
        for i in 0..parts {
            let mid = w[0] + h * (i as f64 + 0.5);
            for (x, weight) in G8 {
                let q = mid + 0.5 * h * x;
                let f = if n == 1 { integrand(s, p, q, o) } else { integrand(s, q, p, o) };
                out[0] += 0.5 * h * weight * f[0];
                out[1] += 0.5 * h * weight * f[1];
            }
        }
    }
    [sign * out[0], sign * out[1]]
}

fn domain(s: &SurfaceDef) -> [[f64; 2]; 2] {
    use std::f64::consts::{FRAC_PI_2, TAU};
    match (s.as_analytic(), s.as_nurbs()) {
        (Some(AnalyticSurface::Sphere(_)), _) => [[0.0, TAU], [-FRAC_PI_2, FRAC_PI_2]],
        (Some(AnalyticSurface::Torus(_)), _) => [[0.0, TAU], [0.0, TAU]],
        (Some(AnalyticSurface::Cone(c)), _) => [[0.0, TAU], [-c.radius() / c.half_angle().tan(), f64::INFINITY]],
        (_, Some(n)) => {
            let ((u0, u1), (v0, v1)) = n.domain();
            [[u0, u1], [v0, v1]]
        }
        _ => [[0.0, TAU], [f64::NEG_INFINITY, f64::INFINITY]],
    }
}

fn whole(s: &SurfaceDef, o: [f64; 3]) -> [f64; 2] {
    let [[u0, u1], [v0, v1]] = domain(s);
    let cuts = breaks(s, 1);
    let mut ub = vec![u0];
    ub.extend(breaks(s, 0).into_iter().filter(|&k| k > u0 && k < u1));
    ub.push(u1);
    let mut out = [0.0; 2];
    for w in ub.windows(2) {
        let h = (w[1] - w[0]) / 4.0;
        for i in 0..4 {
            for (x, weight) in G8 {
                let u = w[0] + h * (i as f64 + 0.5) + 0.5 * h * x;
                let f = inner(s, 1, u, v0, v1, o, &cuts);
                out[0] += 0.5 * h * weight * f[0];
                out[1] += 0.5 * h * weight * f[1];
            }
        }
    }
    out
}

/// Whether every edge of the face is used twice by it: its loops hold nothing but seams.
fn only_seams(body: &Body, f: &Face) -> bool {
    let mut uses = std::collections::BTreeMap::new();
    for l in f.loops() {
        for &c in body.r#loop(*l).unwrap().coedges() {
            *uses.entry(body.coedge(c).unwrap().edge().index()).or_insert(0) += 1;
        }
    }
    uses.values().all(|&n| n == 2)
}

pub fn measure(body: &Body, origin: [f64; 3]) -> Measures {
    let mut out = Measures::default();
    let pcurves = derive_pcurves(body, DEFAULT_TOL_M).unwrap();
    for f in body.faces() {
        let Some(fid_geo_cad::EntityIx::Face(ix)) = body.lookup(f.id()) else { unreachable!() };
        let s = f.surface();
        let sign = if f.sense() == Sense::Same { 1.0 } else { -1.0 };
        let index = TrimIndex::build(body, &pcurves, ix).unwrap();
        let add = |out: &mut Measures, r: [f64; 2]| {
            out.area += r[0].abs();
            out.volume += sign * r[1] * r[0].signum();
        };
        let torus = matches!(s.as_analytic(), Some(AnalyticSurface::Torus(_)));
        if f.loops().is_empty() || (torus && only_seams(body, f)) {
            add(&mut out, whole(s, origin));
            continue;
        }
        if let Some(u) = index.undecidable() {
            out.undecided.push((f.id().to_string(), u.code()));
            continue;
        }
        if index.segments().iter().all(|g| g.seam) {
            add(&mut out, whole(s, origin));
            continue;
        }
        // Direction the ray goes in, and where the inner integral starts.
        let (p, n, far) = match index.rule() {
            Some(Rule::Column { p, n, far_end }) => (p, n, far_end),
            _ => (0, 1, false),
        };
        let winding: f64 = index.segments().iter().map(|g| g.b[p] - g.a[p]).sum();
        let d = domain(s)[n];
        let start = if winding.abs() > 1e-3 {
            // One end of the ray is material: a pole, an apex or the end of the surface.
            if far {
                d[1]
            } else {
                d[0]
            }
        } else {
            index.segments()[0].a[n]
        };
        let cuts = breaks(s, n);
        let mut r = [0.0; 2];
        for g in index.segments() {
            let dp = g.b[p] - g.a[p];
            if dp == 0.0 {
                continue;
            }
            let long = (g.b[0] - g.a[0]).abs().max((g.b[1] - g.a[1]).abs()) > 0.05 && s.as_analytic().is_none()
                || (dp.abs() > 0.05);
            let (pieces, rule): (usize, &[(f64, f64)]) = if long { (8, &G8) } else { (1, &G3) };
            for i in 0..pieces {
                for &(x, weight) in rule {
                    let t = (i as f64 + 0.5 + 0.5 * x) / pieces as f64;
                    let at = |k: usize| g.a[k] + t * (g.b[k] - g.a[k]);
                    let f = inner(s, n, at(p), start, at(n), origin, &cuts);
                    let w = 0.5 * weight * dp / pieces as f64;
                    r[0] += w * f[0];
                    r[1] += w * f[1];
                }
            }
        }
        add(&mut out, r);
    }
    out
}
