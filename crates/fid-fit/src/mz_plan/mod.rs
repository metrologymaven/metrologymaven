//! `fit.slot.mz@1.0.0` and `fit.rectangle.mz@1.0.0`: the minimum-zone slot and rectangle in a plane (spec
//! node `KRN.MZ.EXT.PLAN`), the outline with the least maximum distance from the points.
//!
//! # Steps
//!
//! 1. **Start.** The least-squares outline ([`crate::ls_slot`], [`crate::ls_rect`]) with its own checks and
//!    refusals. The method is `mz`, the only constraint is the projection plane, the weights are uniform.
//! 2. **Distance.** The signed distance from the nearest segment by the closed form of
//!    [`crate::ls_prof`] rule 2, so every evaluation assigns every point anew. The leaf names a
//!    reassignment after every step; this is the same and cannot settle on a wrong one. The parameters are
//!    those of the least-squares fit about the start, with the direction as `(c - y s, s + y c)` over its
//!    length, so that everything is rational but for square roots.
//! 3. **Search** ([`crate::cheb`]) from there and from [`STARTS`] places about it.
//! 4. **Sharp corners.** `sharp` proves over every direction that no band is narrower than
//!    [`MzOutline::lower_bound`]. The search starts from the rectangle that this gives, and where no point is
//!    beyond a corner that one has the least width. For slots and rounded corners nothing narrower is ruled
//!    out, and the lower bound is 0.
//! 5. **Which one.** Seldom does the zone fix the whole outline: the most uneven side decides the width, and
//!    the others can move. The answer is the outline of that width with the least sum of squared distances
//!    (`cheb` step 6). [`MzOutline::one_segment`] says that all contacts are on one segment.
//! 6. **Segments.** Every segment of the answer needs enough points of its own (`under_sampled`).
//!
//! D0; the seed is ignored.

mod sharp;

use fid_kci::AlgorithmId;
use fid_num::f::{self, total_max, total_min};
use fid_solv::cert::recomp::Interval;
use fid_solv::cert::{CertError, Certificate, RowLabel};
use fid_types::Determinism;

use crate::cheb::{self, cb, cert_err, failed, num, Search, Surface, MAXQ};
use crate::contract::{
    self, algorithm_id, command_row, CommandRow, Field, Fit, FitDiagnostics, FitError, FitParams, FitResult,
    FittedFeature, Method, Normalisation, PointsView, Primitive, ResidualStats, StopReason, ValueType, V2,
};
use crate::ls_ell::norm_angle;
use crate::ls_prof::{in_metres, in_space, planar, residuals, sampled, Planar, Shape};
use crate::ls_rect::{self, Corner};
use crate::ls_slot::{self, SlotOptions};
use crate::plan2d_assign::Assignment;

/// Version of both.
pub const VERSION: (u32, u32, u32) = (1, 0, 0);
/// A spread about the least-squares outline up to this fraction of the size of the part counts as a perfect
/// outline.
pub const FORM_FLOOR: f64 = 1e-12;
/// Starts besides the first.
pub const STARTS: u32 = 7;
/// Largest distance between the zone width and its lower bound, as a part of the width, of a rectangle with
/// sharp corners that is not marked \[unverified\].
pub const MAX_GAP: f64 = 0.01;
/// Sectors about the centre, each of which puts its extremes in the program.
const SECTORS: usize = 32;

/// `fit.slot.mz@1.0.0` through the [`Fit`] trait.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SlotMz {
    pub options: SlotOptions,
}

/// `fit.rectangle.mz@1.0.0` through the [`Fit`] trait.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct RectangleMz {
    pub corner: Corner,
}

/// A minimum-zone slot or rectangle with its record.
#[derive(Debug, Clone, PartialEq)]
pub struct MzOutline {
    pub algorithm: AlgorithmId,
    /// The outline halfway between the two of the band (metres).
    pub feature: FittedFeature,
    /// The centre in the plane's coordinates, metres.
    pub centre: V2,
    /// The direction from the plane's first axis to its second, in `[0, pi)`.
    pub angle: f64,
    /// Of a slot the distance of the end centres, of a rectangle the long side, metres.
    pub length: f64,
    pub width: f64,
    /// Of a rectangle; 0 for sharp corners. `None` for a slot.
    pub corner_radius: Option<f64>,
    /// Width of the band: twice the largest distance over every point (metres).
    pub zone_width: f64,
    /// No outline of this kind has a narrower band; 0 where nothing is proven.
    pub lower_bound: f64,
    /// Signed distance of each point, positive outside (metres).
    pub residuals: Vec<f64>,
    pub stats: ResidualStats,
    /// The contacts, ascending: side 0 on the outer line of the band, side 1 on the inner one. Empty for a
    /// perfect outline.
    pub critical_points: Vec<RowLabel>,
    /// All of them are on one segment: it alone decides the width.
    pub one_segment: bool,
    /// For contacts that prove a strict local minimum by themselves.
    pub certificate: Option<Certificate>,
    /// Starts that ended, and those with the width of the best one.
    pub starts: u32,
    pub agreed: u32,
    /// Sharp corners: the lower bound is more than [`MAX_GAP`] below. Otherwise: some start ended with
    /// another width.
    pub local_optimum_only: bool,
    /// The segment of every point and the statistics of each, metres.
    pub assignment: Assignment,
    /// Spread of the points about the least-squares outline (metres).
    pub start_width: f64,
    /// Linear programs solved.
    pub iterations: u32,
}

fn id(primitive: Primitive) -> AlgorithmId {
    algorithm_id(primitive, Method::MinimumZone, VERSION).unwrap_or_else(|_| AlgorithmId {
        module: "fit".to_string(),
        feature: primitive.slug().to_string(),
        method: Method::MinimumZone.slug().to_string(),
        version: VERSION,
    })
}

fn row(primitive: Primitive, params: &[Field]) -> Result<CommandRow, FitError> {
    const L: Option<(&str, &str)> = Some(("length", "m"));
    const C: Option<(&str, &str)> = Some(("count", "1"));
    let fld = |name, ty, quantity, required| Field { name, ty, quantity, required };
    let mut row = command_row(primitive, Method::MinimumZone, VERSION, Determinism::D0)?;
    row.params.extend_from_slice(params);
    row.result.extend([
        fld("zone_width", ValueType::Number, L, true),
        fld("zone_width_lower_bound", ValueType::Number, L, true),
        fld("local_optimum_only", ValueType::Boolean, None, true),
        fld("one_segment", ValueType::Boolean, None, true),
        fld("starts.ended", ValueType::Integer, C, true),
        fld("starts.agreed", ValueType::Integer, C, true),
        fld("profile.segment_of", ValueType::IntegerArray, C, true),
        fld("certificate.digest", ValueType::String, None, false),
    ]);
    Ok(row)
}

/// The command data row `fit.mz_slot@1` (W2, dry run R1, D0).
pub fn mz_slot_command_row() -> Result<CommandRow, FitError> {
    let given = Field { name: "slot.width", ty: ValueType::Number, quantity: Some(("length", "m")), required: false };
    let one = Some(("dimensionless", "1"));
    let ratio = Field { name: "slot.min_length_ratio", ty: ValueType::Number, quantity: one, required: true };
    row(Primitive::Slot, &[given, ratio])
}

/// The command data row `fit.mz_rectangle@1` (W2, dry run R1, D0).
pub fn mz_rectangle_command_row() -> Result<CommandRow, FitError> {
    let corner = Field { name: "rectangle.corner", ty: ValueType::String, quantity: None, required: true };
    let length = Some(("length", "m"));
    let radius = Field { name: "rectangle.corner_radius", ty: ValueType::Number, quantity: length, required: false };
    row(Primitive::Rectangle, &[corner, radius])
}

/// An outline in scaled units about which the parameters are: centre, `y`, then `p` (a slot) or the half
/// sides (a rectangle), then the radius where it is free.
struct Outline<'a> {
    q: &'a [f64],
    s: Shape,
    sn: f64,
    cs: f64,
    slot: bool,
    fixed_r: bool,
}

/// The outline at some parameters.
struct At {
    c: V2,
    sn: f64,
    cs: f64,
    /// `1 + y^2`.
    w: f64,
    p: f64,
    q: f64,
    r: f64,
}

impl Outline<'_> {
    fn lengths(&self) -> usize {
        1 + usize::from(!self.slot)
    }

    fn point(&self, i: u32) -> Result<V2, CertError> {
        let i = i as usize;
        match self.q.get(3 * i..3 * i + 2) {
            Some(&[u, v]) => Ok([u, v]),
            _ => Err(cb("point index")),
        }
    }

    fn outline(&self, x: &[f64]) -> Result<At, CertError> {
        let (s, get) = (&self.s, |k: usize| x.get(k).copied().ok_or(cb("parameters")));
        let y = get(2)?;
        let w = 1.0 + y * y;
        let l = f::sqrt(w).map_err(num)?;
        let r = if self.fixed_r { s.r } else { s.r + get(2 + self.lengths() + 1)? };
        let (p, q) =
            if self.slot { (s.p + get(3)?, 0.0) } else { ((s.p + s.r + get(3)?) - r, (s.q + s.r + get(4)?) - r) };
        if !(p > 0.0 && q >= 0.0 && r >= 0.0) {
            return Err(cb("outline"));
        }
        let c = [s.c[0] + get(0)?, s.c[1] + get(1)?];
        Ok(At { c, sn: (self.sn + y * self.cs) / l, cs: (self.cs - y * self.sn) / l, w, p, q, r })
    }

    /// The shape at some parameters.
    fn shape(&self, x: &[f64]) -> Result<Shape, FitError> {
        let m = self.outline(x).map_err(cert_err)?;
        Ok(Shape { c: m.c, angle: f::atan2(m.sn, m.cs)?, p: m.p, q: m.q, r: m.r })
    }
}

fn sign(x: f64, n: f64) -> f64 {
    if x < 0.0 {
        -n
    } else {
        n
    }
}

/// `max(x, 0)`, `|x|` and the larger and the smaller of two, for bounds.
fn positive(x: Interval) -> Result<Interval, CertError> {
    larger(x, Interval::point(0.0)?)
}

fn larger(a: Interval, b: Interval) -> Result<Interval, CertError> {
    Interval::new(total_max(a.lo(), b.lo()).map_err(num)?, total_max(a.hi(), b.hi()).map_err(num)?)
}

fn magnitude(x: Interval) -> Result<Interval, CertError> {
    if x.lo() >= 0.0 {
        Ok(x)
    } else if x.hi() <= 0.0 {
        Ok(x.neg())
    } else {
        Interval::new(0.0, x.mag())
    }
}

/// Bounds of the outline and of a point in its own frame.
struct Boxed {
    sn: Interval,
    cs: Interval,
    w: Interval,
    at: [Interval; 2],
    /// `|x| - p` and `|y| - q`.
    e: [Interval; 2],
    r: Interval,
}

impl Outline<'_> {
    fn boxed(&self, i: u32, x: &[Interval]) -> Result<Boxed, CertError> {
        let pt = Interval::point;
        let get = |k: usize| x.get(k).copied().ok_or(cb("parameters"));
        let (s, y) = (&self.s, get(2)?);
        let w = pt(1.0)?.add(y.sqr()?)?;
        let l = w.sqrt()?;
        let (c0, s0) = (pt(self.cs)?, pt(self.sn)?);
        let (sn, cs) = (s0.add(y.mul(c0)?)?.div(l)?, c0.sub(y.mul(s0)?)?.div(l)?);
        let r = if self.fixed_r { pt(s.r)? } else { pt(s.r)?.add(get(2 + self.lengths() + 1)?)? };
        let (p, q) = if self.slot {
            (pt(s.p)?.add(get(3)?)?, pt(0.0)?)
        } else {
            // As the numbers of `outline` do, from the rounded sum.
            (pt(s.p + s.r)?.add(get(3)?)?.sub(r)?, pt(s.q + s.r)?.add(get(4)?)?.sub(r)?)
        };
        let q0 = self.point(i)?;
        let du = pt(q0[0])?.sub(pt(s.c[0])?.add(get(0)?)?)?;
        let dv = pt(q0[1])?.sub(pt(s.c[1])?.add(get(1)?)?)?;
        let at = [cs.mul(du)?.add(sn.mul(dv)?)?, cs.mul(dv)?.sub(sn.mul(du)?)?];
        let e = [magnitude(at[0])?.sub(p)?, magnitude(at[1])?.sub(q)?];
        Ok(Boxed { sn, cs, w, at, e, r })
    }
}

impl Surface for Outline<'_> {
    fn params(&self) -> usize {
        3 + self.lengths() + usize::from(!self.fixed_r)
    }

    fn points(&self) -> usize {
        self.q.len() / 3
    }

    fn at(&self, i: u32, x: &[f64]) -> Result<(f64, [f64; MAXQ]), CertError> {
        let m = self.outline(x)?;
        let q = self.point(i)?;
        let (du, dv) = (q[0] - m.c[0], q[1] - m.c[1]);
        let at = [m.cs * du + m.sn * dv, m.cs * dv - m.sn * du];
        let (ex, ey) = (at[0].abs() - m.p, at[1].abs() - m.q);
        let (h, nx, ny) = if ex > 0.0 && ey > 0.0 {
            let h = f::sqrt(ex * ex + ey * ey).map_err(num)?;
            (h, ex / h, ey / h)
        } else if ex > ey {
            (ex, 1.0, 0.0)
        } else {
            (ey, 0.0, 1.0)
        };
        let n = [sign(at[0], nx), sign(at[1], ny)];
        let mut g = [0.0; MAXQ];
        g[0] = m.sn * n[1] - m.cs * n[0];
        g[1] = -(m.sn * n[0] + m.cs * n[1]);
        g[2] = (n[0] * at[1] - n[1] * at[0]) / m.w;
        g[3] = -nx;
        match (self.slot, self.fixed_r) {
            (true, false) => g[4] = -1.0,
            (true, true) => {}
            (false, true) => g[4] = -ny,
            (false, false) => (g[4], g[5]) = (-ny, (nx + ny) - 1.0),
        }
        Ok((h - m.r, g))
    }

    fn at_box(&self, i: u32, x: &[Interval]) -> Result<Interval, CertError> {
        let b = self.boxed(i, x)?;
        let [ex, ey] = b.e;
        let far = positive(ex)?.sqr()?.add(positive(ey)?.sqr()?)?;
        let far = if far.hi() == 0.0 { far } else { far.sqrt()? };
        // Inside of both: the nearer side.
        let inside = positive(larger(ex, ey)?.neg())?.neg();
        far.add(inside)?.sub(b.r)
    }

    fn slope_box(&self, i: u32, x: &[Interval]) -> Result<Option<[Interval; MAXQ]>, CertError> {
        let pt = Interval::point;
        let b = self.boxed(i, x)?;
        let ([ex, ey], zero, one) = (b.e, pt(0.0)?, pt(1.0)?);
        let side = |x: Interval| {
            if x.lo() > 0.0 {
                Some(false)
            } else if x.hi() < 0.0 {
                Some(true)
            } else {
                None
            }
        };
        let signed = |n: Interval, minus: bool| if minus { n.neg() } else { n };
        let (n, size) = if ex.lo() > 0.0 && (self.slot || ey.lo() > 0.0) {
            let h = ex.sqr()?.add(ey.sqr()?)?.sqrt()?;
            let Some(sx) = side(b.at[0]) else { return Ok(None) };
            let (nx, ny) = (ex.div(h)?, ey.div(h)?);
            // On the end of a slot the normal across is `y / h`, whose sign needs no care.
            let across = if self.slot {
                b.at[1].div(h)?
            } else {
                match side(b.at[1]) {
                    Some(sy) => signed(ny, sy),
                    None => return Ok(None),
                }
            };
            ([signed(nx, sx), across], [nx, ny])
        } else if ex.lo() > ey.hi() && ey.hi() <= 0.0 {
            let Some(sx) = side(b.at[0]) else { return Ok(None) };
            ([signed(one, sx), zero], [one, zero])
        } else if ey.lo() > ex.hi() && ex.hi() <= 0.0 {
            let Some(sy) = side(b.at[1]) else { return Ok(None) };
            ([zero, signed(one, sy)], [zero, one])
        } else {
            return Ok(None);
        };
        let mut g = [zero; MAXQ];
        g[0] = b.sn.mul(n[1])?.sub(b.cs.mul(n[0])?)?;
        g[1] = b.sn.mul(n[0])?.add(b.cs.mul(n[1])?)?.neg();
        g[2] = n[0].mul(b.at[1])?.sub(n[1].mul(b.at[0])?)?.div(b.w)?;
        g[3] = size[0].neg();
        match (self.slot, self.fixed_r) {
            (true, false) => g[4] = pt(-1.0)?,
            (true, true) => {}
            (false, true) => g[4] = size[1].neg(),
            (false, false) => (g[4], g[5]) = (size[1].neg(), size[0].add(size[1])?.sub(one)?),
        }
        Ok(Some(g))
    }
}

fn plane(primitive: Primitive, pts: &PointsView<'_>, params: &FitParams) -> Result<(Planar, FitParams), FitError> {
    if params.method != Method::MinimumZone {
        return Err(FitError::InvalidParams { field: "method" });
    }
    let mut lp = params.clone();
    lp.method = Method::LeastSquares;
    Ok((planar(primitive, pts, &lp)?, lp))
}

/// A place in the plane in scaled units.
fn flat(map: &Normalisation, p: V2) -> Result<V2, FitError> {
    let [u, v, _] = map.forward([p[0], p[1], 0.0])?;
    Ok([u, v])
}

/// Steps 2 to 6 from the least-squares outline `s`. `about` refuses what is no outline of the kind.
fn solve(
    primitive: Primitive,
    pts: PointsView<'_>,
    plane: &Planar,
    s: Shape,
    fixed_r: bool,
    about: impl Fn(&Shape) -> Result<(), FitError>,
) -> Result<MzOutline, FitError> {
    let (q, map) = (plane.c.xyz(), plane.c.map());
    let slot = primitive == Primitive::Slot;
    let make = |s: Shape| -> Result<Outline<'_>, FitError> {
        Ok(Outline { q, s, sn: f::sin(s.angle)?, cs: f::cos(s.angle)?, slot, fixed_r })
    };
    let n = u32::try_from(plane.c.len()).map_err(|_| failed("index"))?;
    let size = cheb::size(q)?;
    let mut start = make(s)?;
    let zero = vec![0.0; start.params()];
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    let mut cell = Vec::with_capacity(plane.c.len());
    let at = start.outline(&zero).map_err(cert_err)?;
    for i in 0..n {
        let e = start.at(i, &zero).map_err(cert_err)?.0;
        (lo, hi) = (total_min(lo, e)?, total_max(hi, e)?);
        let p = start.point(i).map_err(cert_err)?;
        let (du, dv) = (p[0] - at.c[0], p[1] - at.c[1]);
        let (x, y) = (at.cs * du + at.sn * dv, at.cs * dv - at.sn * du);
        let turn = f::atan2(y / (s.q + s.r), x / (s.p + s.r))? / core::f64::consts::TAU + 0.5;
        // The cast saturates.
        cell.push(((turn * SECTORS as f64) as usize).min(SECTORS - 1));
    }
    let start_width = hi - lo;

    let (mut found, mut lower) = (None, 0.0);
    if start_width > FORM_FLOOR {
        let search = |s: &Outline<'_>, starts: u32| {
            Search { s, cell: &cell, n_cells: SECTORS, size, starts, seed: 0, pts }.run(&zero)
        };
        if !slot && fixed_r && s.r == 0.0 {
            let points: Vec<V2> = q.chunks_exact(3).filter_map(|p| Some([*p.first()?, *p.get(1)?])).collect();
            let b = sharp::least(&points, 64.0 * f64::EPSILON * size)?;
            lower = b.lower;
            let (sn, cs) = (f::sin(b.angle)?, f::cos(b.angle)?);
            let (x, y) = (0.5 * (b.sides[0] + b.sides[1]), 0.5 * (b.sides[2] + b.sides[3]));
            let half = |a: f64, z: f64| 0.5 * ((z - a) - b.t);
            start = make(Shape {
                c: [cs * x - sn * y, sn * x + cs * y],
                angle: b.angle,
                p: half(b.sides[0], b.sides[1]),
                q: half(b.sides[2], b.sides[3]),
                r: 0.0,
            })?;
            let one = search(&start, 0)?;
            // A point beyond a corner is farther from it than from both sides.
            let good = 2.0 * one.band.half <= lower * (1.0 + 2.0 * cheb::AGREE);
            found = Some(if good { one } else { search(&start, STARTS)? });
        } else {
            found = Some(search(&start, STARTS)?);
        }
    }
    let mut s = found.as_ref().map_or(Ok(s), |f| start.shape(&f.band.x))?;
    if !slot && s.p < s.q {
        (s.p, s.q, s.angle) = (s.q, s.p, s.angle + core::f64::consts::FRAC_PI_2);
    }
    s.angle = norm_angle(s.angle)?;
    about(&s)?;
    let assignment = in_metres(sampled(q, &s, fixed_r)?, &plane.c)?;
    let residuals = residuals(&plane.c, &s)?;
    let mut most = 0.0;
    for e in &residuals {
        most = total_max(most, e.abs())?;
    }
    let zone_width = 2.0 * most;
    let sharp = !slot && s.r == 0.0;
    let lower_bound = total_min(map.inverse_length(lower)?, zone_width)?;
    let (starts, agreed, iterations) = found.as_ref().map_or((0, 0, 0), |f| (f.ended, f.agreed, f.programs));
    let (critical_points, certified) = found.map_or((Vec::new(), None), |f| (f.band.contacts, f.band.certified));
    let segment = |l: &RowLabel| assignment.segment_of.get(l.point as usize).copied();
    let first = critical_points.first().map(segment);
    let one_segment = first.is_some() && critical_points.iter().all(|l| Some(segment(l)) == first);
    let local_optimum_only =
        starts > 0 && if sharp { zone_width - lower_bound > MAX_GAP * zone_width } else { agreed < starts };
    let mut certificate = certified.map(|c| c.into_certificate());
    if let Some(c) = certificate.as_mut().filter(|_| local_optimum_only) {
        c.set_local_optimum_only().map_err(|_| failed("cert_flag"))?;
    }
    let centre = map.inverse2(s.c)?;
    let (c, n, d) = in_space(&plane.frame, centre, s.angle)?;
    let (length, width) = if slot { (s.p, s.r) } else { (s.p + s.r, s.q + s.r) };
    let (length, width) = (map.inverse_length(2.0 * length)?, map.inverse_length(2.0 * width)?);
    let feature = if slot {
        FittedFeature::Slot { c, n, d, length, width }
    } else {
        FittedFeature::Rectangle { c, n, d, length, width }
    };
    Ok(MzOutline {
        algorithm: id(primitive),
        feature: feature.canonical()?,
        centre,
        angle: s.angle,
        length,
        width,
        corner_radius: if slot { None } else { Some(map.inverse_length(s.r)?) },
        zone_width,
        lower_bound,
        stats: ResidualStats::of(&residuals)?,
        residuals,
        critical_points,
        one_segment,
        certificate,
        starts,
        agreed,
        local_optimum_only,
        assignment,
        start_width: map.inverse_length(start_width)?,
        iterations,
    })
}

/// Fits the minimum-zone slot. Read [`MzOutline::local_optimum_only`]: the fit comes back with it.
///
/// # Errors
///
/// Those of [`ls_slot::fit_slot`] for the start and for the answer, and `Num`.
pub fn fit_mz_slot(pts: &PointsView<'_>, params: &FitParams, options: &SlotOptions) -> Result<MzOutline, FitError> {
    let (plane, lp) = plane(Primitive::Slot, pts, params)?;
    let map = plane.c.map();
    let ls = ls_slot::fit_slot(pts, &lp, options)?;
    let half = |x: f64| map.forward_length(0.5 * x);
    let s = Shape { c: flat(map, ls.centre)?, angle: ls.angle, p: half(ls.length)?, q: 0.0, r: half(ls.width)? };
    let mut m = solve(Primitive::Slot, *pts, &plane, s, options.width.is_some(), |s| {
        let ratio = s.p / s.r;
        if ratio >= options.min_length_ratio && s.r > 0.0 {
            Ok(())
        } else {
            Err(FitError::IllConditionedMeasure { measure: "length_over_width", value: ratio })
        }
    })?;
    if let (Some(w), FittedFeature::Slot { width, .. }) = (options.width, &mut m.feature) {
        (m.width, *width) = (w, w);
    }
    Ok(m)
}

/// Fits the minimum-zone rectangle. Read [`MzOutline::local_optimum_only`]: the fit comes back with it.
///
/// # Errors
///
/// Those of [`ls_rect::fit_rectangle`] for the start and for the answer, and `Num`.
pub fn fit_mz_rectangle(pts: &PointsView<'_>, params: &FitParams, corner: Corner) -> Result<MzOutline, FitError> {
    let (plane, lp) = plane(Primitive::Rectangle, pts, params)?;
    let map = plane.c.map();
    let ls = ls_rect::fit_rectangle(pts, &lp, corner)?;
    let half = |x: f64| map.forward_length(0.5 * x);
    let r = map.forward_length(ls.corner_radius)?;
    let (p, q) = (half(ls.length)? - r, half(ls.width)? - r);
    let s = Shape { c: flat(map, ls.centre)?, angle: ls.angle, p, q, r };
    let mut m = solve(Primitive::Rectangle, *pts, &plane, s, corner != Corner::Free, |s| {
        if s.p > 0.0 && s.q > 0.0 && (corner != Corner::Free || s.r > 0.0) {
            return Ok(());
        }
        Err(FitError::IllConditionedMeasure { measure: "corner_radius", value: s.r / (s.q + s.r) })
    })?;
    if let Corner::Fixed(r) = corner {
        m.corner_radius = Some(r);
    }
    Ok(m)
}

/// The contract's result. The gap of its certificate is the distance between the zone width and its lower
/// bound, so the whole width where no narrower zone is ruled out. A perfect outline has no certificate.
///
/// # Errors
///
/// [`FitError::FlaggedFit`] for a fit marked `local_optimum_only`, and the contract's own checks.
pub fn to_fit_result(m: MzOutline) -> Result<FitResult, FitError> {
    match with_flag(m)? {
        (r, false) => Ok(r),
        (_, true) => Err(FitError::FlaggedFit { local_optimum_only: true, suspect_axis: false, rms_ratio: 1.0 }),
    }
}

/// The same for a fit whatever its mark, with the mark.
///
/// # Errors
///
/// The contract's own checks.
pub fn with_flag(m: MzOutline) -> Result<(FitResult, bool), FitError> {
    let flag = m.local_optimum_only;
    let (stop, certificate) = if m.starts == 0 {
        (StopReason::ClosedForm, None)
    } else {
        let mut support: Vec<usize> = m.critical_points.iter().map(|l| l.point as usize).collect();
        support.sort_unstable();
        support.dedup();
        (StopReason::Exchange, Some(contract::Certificate { support, gap: m.zone_width - m.lower_bound }))
    };
    let cond = m.certificate.as_ref().map_or(0.0, Certificate::cond);
    let rank = m.critical_points.len();
    let diagnostics = FitDiagnostics { grad_norm: 0.0, rank, cond, iterations: m.iterations as usize, stop };
    Ok((FitResult::assemble(&m.feature, m.residuals, diagnostics, certificate, m.algorithm)?, flag))
}

impl Fit for SlotMz {
    fn algorithm_id(&self) -> AlgorithmId {
        id(Primitive::Slot)
    }

    fn fit(&self, pts: &PointsView<'_>, params: &FitParams, _seed: Option<u64>) -> Result<FitResult, FitError> {
        to_fit_result(fit_mz_slot(pts, params, &self.options)?)
    }

    fn fit_flagged(
        &self,
        pts: &PointsView<'_>,
        params: &FitParams,
        _seed: Option<u64>,
    ) -> Result<(FitResult, bool), FitError> {
        with_flag(fit_mz_slot(pts, params, &self.options)?)
    }
}

impl Fit for RectangleMz {
    fn algorithm_id(&self) -> AlgorithmId {
        id(Primitive::Rectangle)
    }

    fn fit(&self, pts: &PointsView<'_>, params: &FitParams, _seed: Option<u64>) -> Result<FitResult, FitError> {
        to_fit_result(fit_mz_rectangle(pts, params, self.corner)?)
    }

    fn fit_flagged(
        &self,
        pts: &PointsView<'_>,
        params: &FitParams,
        _seed: Option<u64>,
    ) -> Result<(FitResult, bool), FitError> {
        with_flag(fit_mz_rectangle(pts, params, self.corner)?)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// The gradient and the bounds of the certificate, inside, outside and beyond the corners.
    #[test]
    fn bounds() {
        let q: Vec<f64> =
            (0..400).flat_map(|i| [f64::from(i % 20) / 10.0 - 0.953, f64::from(i / 20) / 10.0 - 0.947, 0.0]).collect();
        for (slot, fixed_r, r) in
            [(true, false, 0.3), (true, true, 0.3), (false, false, 0.1), (false, true, 0.1), (false, true, 0.0)]
        {
            let s = Shape { c: [0.02, -0.03], angle: 0.5, p: 0.5, q: if slot { 0.0 } else { 0.35 }, r };
            let o = Outline { q: &q, s, sn: 0.5f64.sin(), cs: 0.5f64.cos(), slot, fixed_r };
            crate::cheb::check_bounds(&o, 300);
        }
    }
}
