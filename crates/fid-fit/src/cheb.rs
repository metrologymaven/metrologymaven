//! The least maximum distance of points from a surface or an outline: the solver shared by the
//! minimum-zone fits of `KRN.MZ.EXT` ([`crate::mz_cone`] and the planar ones).
//!
//! A [`Surface`] gives the signed distance `e_i(x)` of every point and its gradient for parameters `x`
//! about a frame. The zone is the band `|e| <= t` and [`Search::run`] looks for the least `t`.
//!
//! # Steps
//!
//! 1. **Units.** Lengths are in units of `k`, a power of two of the size of the largest distance at the
//!    start: `x = k p`, `h_i = e_i / k`. The gradient of `h` with respect to `p` is that of `e` with
//!    respect to `x`, so the rows are of order one whatever the size of the form deviation.
//! 2. **Step.** The linear program `min t` subject to `|h_i + g_i . dp| <= t` and `|dp_j| <= radius` on a
//!    part of the points. The step is taken when the largest distance falls by more than a tenth of what
//!    the program promised; the radius is a quarter after a bad step and double after a good one that
//!    reached it. The end is a promise below [`PROMISE`] of `t`, or a radius below [`LEAST_RADIUS`].
//! 3. **Points.** The part starts with the extremes of every cell of the surface and grows by those of
//!    the points that lie outside the band until there are none.
//! 4. **Contacts.** The points with weight in the last program that are as far as [`TOUCH`] of `t`; where
//!    there was no program, the farthest points. As many as there are parameters and one
//!    more fix the answer alone: `fid_solv::cert::certify_set` computes it from them and proves, with
//!    every point, that it is a strict local minimum. Fewer carry the minimum where the points are
//!    symmetric or where the curvature of the surface holds it; there is no certificate then.
//!
//! `fid_solv::seq` has the same steps and gives no answer where the contacts are fewer, which is the
//! usual case for evenly spaced points; hence the loop here.
//!
//! 5. **Starts.** Steps 2 and 3 from the start and from [`Search::starts`] places about it, drawn with
//!    the seed. The least `t` is the answer, for which
//!    step 4 follows. `agreed` counts the starts that end within [`AGREE`] of it.
//!    No start proves that nothing is less: the result is the best one that was found.
//! 6. **Settling.** Without a certificate other parameters can have the same `t`: where one side of a
//!    rectangle is the most uneven one, the others can move. The answer is then the one of them with the
//!    least sum of squared distances: quadratic programs with `|e| <= t (1 + `[`ROOM`]`)`.
//!
//! # Determinism
//!
//! D0 for a seed: one thread, no FMA, no `f64::min` or `max`, no hash containers.

use fid_num::f::{total_max, total_min};
use fid_num::la::Mat;
use fid_num::red;
use fid_solv::cert::recomp::{ActiveSetProblem, Interval};
use fid_solv::cert::{certify_set, CertConfig, CertError, CertKind, Certified, RowLabel};
use fid_solv::conic::{solve_lp, solve_qp, Cone, ConicProblemBuilder, Csc};
use fid_solv::mstart::{generate_starts, StartSpec};

use crate::contract::{FitError, PointsView};

/// Most parameters of a surface.
pub(crate) const MAXQ: usize = 6;
/// A promise of the linear program that ends the search, as a part of `t`.
pub(crate) const PROMISE: f64 = 1e-11;
/// The radius that ends it, in units of `k`.
pub(crate) const LEAST_RADIUS: f64 = 1.0 / (1u64 << 36) as f64;
/// Two starts agree when their `t` differ by no more than this part of it.
pub(crate) const AGREE: f64 = 1e-6;
/// Half the width of the box of the starts, in units of the largest distance at the first one
/// \[unverified\].
pub(crate) const SPREAD: f64 = 4.0;
/// By what part the band of step 6 may be wider.
pub(crate) const ROOM: f64 = 1e-9;
/// By what part of `t` a contact may be nearer.
pub(crate) const TOUCH: f64 = 1e-6;
const MAX_STEPS: u32 = 200;
const MAX_ROUNDS: u32 = 64;
const MAX_SETTLE: u32 = 30;
/// Least weight of a contact; the weights add up to 1.
const WEIGHT: f64 = 1e-7;

pub(crate) fn cb(reason: &'static str) -> CertError {
    CertError::Callback { reason }
}

pub(crate) fn num(e: fid_num::NumError) -> CertError {
    CertError::Numeric(e)
}

pub(crate) fn failed(detail: &'static str) -> FitError {
    FitError::Num(fid_num::NumError::Domain { op: "fit.cheb", detail })
}

pub(crate) fn cert_err(e: CertError) -> FitError {
    match e {
        CertError::Numeric(n) => FitError::Num(n),
        CertError::Callback { reason } => failed(reason),
        _ => failed("problem"),
    }
}

/// Signed distances of points in scaled units.
pub(crate) trait Surface {
    /// Parameters, at most [`MAXQ`].
    fn params(&self) -> usize;
    /// Points.
    fn points(&self) -> usize;
    /// The distance of point `i` and its gradient; the unused places of the gradient are 0.
    fn at(&self, i: u32, x: &[f64]) -> Result<(f64, [f64; MAXQ]), CertError>;
    /// Bounds of the distance over a box.
    fn at_box(&self, i: u32, x: &[Interval]) -> Result<Interval, CertError>;
    /// Bounds of the gradient over a box; `None` where it jumps in the box.
    fn slope_box(&self, i: u32, x: &[Interval]) -> Result<Option<[Interval; MAXQ]>, CertError>;
}

/// The program of some of the points about `from`, for the certificate. The parameters are those of the
/// surface over `k`, and `t` over `k`.
struct Rows<'a, S: Surface + ?Sized> {
    s: &'a S,
    idx: Vec<u32>,
    k: f64,
    from: &'a [f64],
    data_scale: f64,
}

impl<S: Surface + ?Sized> Rows<'_, S> {
    fn x(&self, p: &[f64]) -> Result<(Vec<f64>, f64), CertError> {
        match p.split_last() {
            Some((t, p)) if p.len() == self.s.params() => Ok((p.iter().map(|p| self.k * p).collect(), *t)),
            _ => Err(CertError::Shape { field: "p", expected: self.s.params() + 1, got: p.len() }),
        }
    }

    fn x_box(&self, b: &[Interval]) -> Result<(Vec<Interval>, Interval), CertError> {
        let k = Interval::point(self.k)?;
        match b.split_last() {
            Some((t, p)) if p.len() == self.s.params() => {
                Ok((p.iter().map(|p| p.mul(k)).collect::<Result<_, _>>()?, *t))
            }
            _ => Err(CertError::Shape { field: "box", expected: self.s.params() + 1, got: b.len() }),
        }
    }

    /// `h - t` on side 0 and `-h - t` on side 1.
    fn value_of(side: u8, h: f64, t: f64) -> f64 {
        if side == 0 {
            h - t
        } else {
            -h - t
        }
    }
}

struct SetSystem<'a, 'b, S: Surface + ?Sized> {
    rows: &'a Rows<'b, S>,
    set: &'a [RowLabel],
}

impl<S: Surface + ?Sized> fid_solv::nlls::NllsProblem for SetSystem<'_, '_, S> {
    fn n_params(&self) -> usize {
        self.rows.s.params() + 1
    }

    fn n_resid(&self) -> usize {
        self.set.len()
    }

    fn eval(&self, p: &[f64], r: &mut [f64], j: &mut [f64]) -> Result<(), fid_num::NumError> {
        let dom = |detail| fid_num::NumError::Domain { op: "fit.cheb.start", detail };
        let (value, jac) = self.rows.residuals_and_jacobian(self.set, p).map_err(|_| dom("distance"))?;
        let n = self.n_params();
        for (i, v) in value.iter().enumerate() {
            *r.get_mut(i).ok_or(dom("resid"))? = *v;
            for c in 0..n {
                *j.get_mut(i * n + c).ok_or(dom("jac"))? = jac.get(i, c)?;
            }
        }
        Ok(())
    }
}

impl<S: Surface + ?Sized> ActiveSetProblem for Rows<'_, S> {
    fn n_params(&self) -> usize {
        self.s.params() + 1
    }

    fn expected_active(&self) -> usize {
        self.s.params() + 1
    }

    fn row_labels(&self) -> Vec<RowLabel> {
        self.idx.iter().flat_map(|&point| [0, 1].map(|side| RowLabel { point, side })).collect()
    }

    fn is_linear(&self) -> bool {
        false
    }

    /// Levenberg-Marquardt on the set's equations from the start of the search, which is a part of the
    /// problem; never from an iterate.
    fn start_from_set(&self, set: &[RowLabel]) -> Result<Vec<f64>, CertError> {
        use fid_solv::nlls::{solve, NllsConfig, SolverError};
        let mut p: Vec<f64> = self.from.iter().map(|x| x / self.k).collect();
        p.push(0.0);
        match solve(&SetSystem { rows: self, set }, &p, &NllsConfig::default()) {
            Ok(r) => Ok(r.p),
            Err(SolverError::Numeric { error, .. }) => Err(CertError::Numeric(error)),
            Err(_) => Ok(p),
        }
    }

    fn residuals_and_jacobian(&self, set: &[RowLabel], p: &[f64]) -> Result<(Vec<f64>, Mat), CertError> {
        let (x, t) = self.x(p)?;
        let (mut res, mut rows) = (Vec::with_capacity(set.len()), Vec::with_capacity(set.len()));
        for l in set {
            let (e, g) = self.s.at(l.point, &x)?;
            res.push(Self::value_of(l.side, e / self.k, t));
            let mut row: Vec<f64> = g.iter().take(x.len()).map(|g| if l.side == 0 { *g } else { -g }).collect();
            row.push(-1.0);
            rows.push(row);
        }
        Ok((res, Mat::from_rows(&rows).map_err(num)?))
    }

    /// The width of the band, `2 t`.
    fn value(&self, p: &[f64]) -> Result<f64, CertError> {
        fid_num::check_finite("fit.cheb.value", 2.0 * self.x(p)?.1).map_err(num)
    }

    fn constraint_values(&self, p: &[f64]) -> Result<Vec<f64>, CertError> {
        let (x, t) = self.x(p)?;
        let mut out = Vec::with_capacity(2 * self.idx.len());
        for &i in &self.idx {
            let h = self.s.at(i, &x)?.0 / self.k;
            out.extend([0, 1].map(|side| Self::value_of(side, h, t)));
        }
        Ok(out)
    }

    fn objective_gradient(&self, _p: &[f64]) -> Result<Vec<f64>, CertError> {
        let mut g = vec![0.0; self.s.params()];
        g.push(2.0);
        Ok(g)
    }

    fn constraint_gradients(&self, set: &[RowLabel], p: &[f64]) -> Result<Mat, CertError> {
        Ok(self.residuals_and_jacobian(set, p)?.1)
    }

    fn residual_enclosure(&self, set: &[RowLabel], p: &[f64]) -> Result<Option<Vec<Interval>>, CertError> {
        let b = p.iter().map(|x| Interval::point(*x)).collect::<Result<Vec<_>, _>>()?;
        let (x, t) = self.x_box(&b)?;
        let k = Interval::point(self.k)?;
        let mut out = Vec::with_capacity(set.len());
        for l in set {
            let h = self.s.at_box(l.point, &x)?.div(k)?;
            out.push(if l.side == 0 { h } else { h.neg() }.sub(t)?);
        }
        Ok(Some(out))
    }

    fn jacobian_enclosure(&self, set: &[RowLabel], b: &[Interval]) -> Result<Option<Vec<Interval>>, CertError> {
        let (x, _) = self.x_box(b)?;
        let minus = Interval::point(-1.0)?;
        let mut out = Vec::with_capacity(set.len() * b.len());
        for l in set {
            let Some(g) = self.s.slope_box(l.point, &x)? else { return Ok(None) };
            out.extend(g.iter().take(x.len()).map(|g| if l.side == 0 { *g } else { g.neg() }));
            out.push(minus);
        }
        Ok(Some(out))
    }

    fn value_enclosure(&self, b: &[Interval]) -> Result<Option<Interval>, CertError> {
        Ok(Some(self.x_box(b)?.1.mul(Interval::point(2.0)?)?))
    }

    fn data_scale(&self) -> Result<f64, CertError> {
        Ok(self.data_scale)
    }

    fn constraint_enclosure(&self, b: &[Interval]) -> Result<Option<Vec<Interval>>, CertError> {
        let (x, t) = self.x_box(b)?;
        let k = Interval::point(self.k)?;
        let mut out = Vec::with_capacity(2 * self.idx.len());
        for &i in &self.idx {
            let h = self.s.at_box(i, &x)?.div(k)?;
            out.push(h.sub(t)?);
            out.push(h.neg().sub(t)?);
        }
        Ok(Some(out))
    }

    fn objective_gradient_enclosure(&self, _b: &[Interval]) -> Result<Option<Vec<Interval>>, CertError> {
        let mut g = vec![Interval::point(0.0)?; self.s.params()];
        g.push(Interval::point(2.0)?);
        Ok(Some(g))
    }

    fn constraint_gradient_enclosure(
        &self,
        set: &[RowLabel],
        b: &[Interval],
    ) -> Result<Option<Vec<Interval>>, CertError> {
        self.jacobian_enclosure(set, b)
    }
}

/// The largest power of two not above `x`; 1 for zero and subnormal values.
pub(crate) fn power_of_two(x: f64) -> f64 {
    if x.is_normal() && x > 0.0 {
        f64::from_bits(x.to_bits() & 0xFFF0_0000_0000_0000)
    } else {
        1.0
    }
}

/// The best band that was found.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Band {
    /// Parameters, scaled units.
    pub x: Vec<f64>,
    /// The signed distance of every point there, scaled units.
    pub e: Vec<f64>,
    /// The largest of them without its sign.
    pub half: f64,
    /// The contacts, ascending: side 0 at `+t`, side 1 at `-t`.
    pub contacts: Vec<RowLabel>,
    pub certified: Option<Certified>,
    /// The unit `k` of the certificate.
    pub k: f64,
}

/// What a search did.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Found {
    pub band: Band,
    /// Starts that ended, and those of them that agree with the best one.
    pub ended: u32,
    pub agreed: u32,
    /// Linear programs.
    pub programs: u32,
}

/// Those of `contacts` that are at the distance `half` on their side, or else the farthest points.
fn touching(e: &[f64], half: f64, mut contacts: Vec<RowLabel>) -> Result<Vec<RowLabel>, FitError> {
    let at = |l: &RowLabel| e.get(l.point as usize).map_or(0.0, |e| if l.side == 0 { *e } else { -e });
    contacts.retain(|l| at(l) >= half * (1.0 - TOUCH));
    if contacts.is_empty() {
        for (i, e) in e.iter().enumerate().filter(|(_, e)| e.abs() >= half * (1.0 - ROOM)) {
            let point = u32::try_from(i).map_err(|_| failed("index"))?;
            contacts.push(RowLabel { point, side: u8::from(*e < 0.0) });
        }
    }
    Ok(contacts)
}

/// A point in a program: its distance over `k` and the gradient.
type Row = (f64, [f64; MAXQ]);
/// What a program gives: the step, by how much `t` falls, and the weights of the rows.
type Program = (Vec<f64>, f64, Vec<f64>);

/// The search for a surface.
pub(crate) struct Search<'a, S: Surface + ?Sized> {
    pub s: &'a S,
    /// The cell of the surface that each point lies on, below `n_cells`.
    pub cell: &'a [usize],
    pub n_cells: usize,
    /// Largest coordinate of a point.
    pub size: f64,
    /// Starts besides the first.
    pub starts: u32,
    pub seed: u64,
    /// Asked at every step whether to go on.
    pub pts: PointsView<'a>,
}

impl<S: Surface + ?Sized> Search<'_, S> {
    fn distances(&self, x: &[f64]) -> Result<(Vec<f64>, f64), FitError> {
        let n = self.s.points();
        let mut e = Vec::new();
        e.try_reserve_exact(n).map_err(|_| failed("allocation_failed"))?;
        let mut most = 0.0;
        for i in 0..u32::try_from(n).map_err(|_| failed("index"))? {
            let v = self.s.at(i, x).map_err(cert_err)?.0;
            most = total_max(most, v.abs())?;
            e.push(v);
        }
        Ok((e, most))
    }

    /// Of each cell, the lowest point below `-t` and the highest above `t`.
    fn extremes(&self, e: &[f64], t: f64) -> Result<Vec<u32>, FitError> {
        let mut far = vec![[(t, None); 2]; self.n_cells];
        for (i, (v, c)) in e.iter().zip(self.cell).enumerate() {
            let [up, down] = far.get_mut(*c).ok_or(failed("cell"))?;
            for (place, v) in [(up, *v), (down, -v)] {
                if v > place.0 {
                    *place = (v, Some(u32::try_from(i).map_err(|_| failed("index"))?));
                }
            }
        }
        Ok(far.into_iter().flatten().filter_map(|x| x.1).collect())
    }

    /// Steps 2 and 3 from `from`, and the contacts. `subset` keeps the points added.
    fn local(&self, from: &[f64], subset: &mut Vec<u32>, programs: &mut u32) -> Result<Band, FitError> {
        let (mut e, mut half) = self.distances(from)?;
        let k = power_of_two(half);
        let mut x = from.to_vec();
        let mut contacts = Vec::new();
        subset.extend(self.extremes(&e, f64::NEG_INFINITY)?);
        for _ in 0..MAX_ROUNDS {
            subset.sort_unstable();
            subset.dedup();
            let t;
            (x, t, contacts) = self.descend(x, subset, k, programs)?;
            (e, half) = self.distances(&x)?;
            if half <= t {
                break;
            }
            let more = self.extremes(&e, t)?;
            subset.extend(more);
        }
        let contacts = touching(&e, half, contacts)?;
        Ok(Band { x, e, half, contacts, certified: None, k })
    }

    /// Step 4 for a band that was found from `from`.
    fn certify(&self, mut b: Band, from: &[f64]) -> Result<Band, FitError> {
        if b.contacts.len() != self.s.params() + 1 {
            return Ok(b);
        }
        let n = u32::try_from(self.s.points()).map_err(|_| failed("index"))?;
        // The certificate's bounds of the parameters are some 1000 roundings of the size wide where the
        // contacts hold the axis weakly. Its tolerance is 1e-9 of this scale: 5e-13 of the size, which
        // is 1e-14 m for a part of 20 mm, or 1e-9 of the form where that is more.
        let data_scale = total_max(1.0, 5e-4 * self.size / b.k)?;
        let rows = Rows { s: self.s, idx: (0..n).collect(), k: b.k, from, data_scale };
        b.certified = certify_set(&rows, &b.contacts, CertKind::Zone, &CertConfig::default()).ok();
        if let Some(c) = &b.certified {
            (b.x, _) = rows.x(c.params()).map_err(cert_err)?;
            (b.e, b.half) = self.distances(&b.x)?;
        }
        Ok(b)
    }

    /// Step 2 on `subset`: the parameters, the largest distance of its points and the contacts.
    fn descend(
        &self,
        mut x: Vec<f64>,
        subset: &[u32],
        k: f64,
        programs: &mut u32,
    ) -> Result<(Vec<f64>, f64, Vec<RowLabel>), FitError> {
        let n = x.len();
        let look = |x: &[f64]| -> Result<(Vec<Row>, f64), FitError> {
            let (mut rows, mut most) = (Vec::with_capacity(subset.len()), 0.0);
            for &i in subset {
                let (e, g) = self.s.at(i, x).map_err(cert_err)?;
                most = total_max(most, e.abs())?;
                rows.push((e / k, g));
            }
            Ok((rows, most))
        };
        let (mut rows, mut most) = look(&x)?;
        let (mut radius, mut contacts) = (4.0, Vec::new());
        for _ in 0..MAX_STEPS {
            self.pts.go_on()?;
            *programs += 1;
            let t = most / k;
            // The conic solver fails now and then where rows are nearly alike; another box is another problem.
            let mut made = None;
            for size in [1.0, 0.5, 2.0, 0.125] {
                made = self.program(&rows, t, size * radius, n)?;
                if made.is_some() {
                    break;
                }
            }
            let Some((step, tau, weights)) = made else { break };
            contacts = weights
                .iter()
                .enumerate()
                .filter(|(_, w)| **w > WEIGHT)
                .filter_map(|(r, _)| {
                    subset.get(r / 2).map(|&point| RowLabel { point, side: if r % 2 == 0 { 0 } else { 1 } })
                })
                .collect();
            if tau.is_nan() || tau <= PROMISE * t {
                break;
            }
            let next: Vec<f64> = x.iter().zip(&step).map(|(x, d)| x + k * d).collect();
            let mut reach = 0.0;
            for d in &step {
                reach = total_max(reach, d.abs())?;
            }
            // Where the surface is not defined the step was too long.
            let tried = look(&next).ok();
            let gain = tried.as_ref().map_or(f64::NEG_INFINITY, |(_, m)| (most - m) / k / tau);
            if gain > 0.1 {
                if let Some(t) = tried {
                    (x, (rows, most)) = (next, t);
                }
            }
            if gain < 0.25 {
                radius = 0.25 * total_min(radius, reach)?;
            } else if gain > 0.75 && reach > 0.99 * radius {
                radius *= 2.0;
            }
            if radius < LEAST_RADIUS {
                break;
            }
        }
        Ok((x, most, contacts))
    }

    /// The linear program of step 2: the step, by how much `t` falls, and the weights of the rows, side 0
    /// and side 1 of each point in turn.
    fn program(&self, rows: &[Row], t: f64, radius: f64, n: usize) -> Result<Option<Program>, FitError> {
        let m = 2 * rows.len();
        let (mut ptr, mut row, mut val) = (vec![0], Vec::new(), Vec::new());
        for j in 0..n {
            for (i, (_, g)) in rows.iter().enumerate() {
                let g = g.get(j).copied().unwrap_or(0.0);
                if g != 0.0 {
                    row.extend([2 * i, 2 * i + 1]);
                    val.extend([g, -g]);
                }
            }
            row.extend([m + 2 * j, m + 2 * j + 1]);
            val.extend([1.0, -1.0]);
            ptr.push(row.len());
        }
        // The last variable is by how much `t` falls.
        row.extend(0..m);
        val.extend(core::iter::repeat_n(1.0, m));
        ptr.push(row.len());
        let mut rhs = Vec::with_capacity(m + 2 * n);
        for (h, _) in rows {
            rhs.extend([t - h, t + h]);
        }
        rhs.extend(core::iter::repeat_n(radius, 2 * n));
        let mut q = vec![0.0; n];
        q.push(-1.0);
        let total = m + 2 * n;
        let a = Csc::new(total, n + 1, ptr, row, val);
        let Ok(p) = ConicProblemBuilder::new(q, a, rhs, vec![Cone::Nonneg(total)]).build() else { return Ok(None) };
        let Ok(sol) = solve_lp(&p) else { return Ok(None) };
        let mut x = sol.x;
        let Some(tau) = x.pop() else { return Ok(None) };
        let mut y = sol.y;
        y.truncate(m);
        Ok(Some((x, tau, y)))
    }

    /// The quadratic program of step 6: the step with the least sum of squares of `h + g . dp` over `all`
    /// among those that keep `rows` within `t`.
    fn squares(all: &[Row], rows: &[Row], t: f64, n: usize) -> Result<Option<Vec<f64>>, FitError> {
        let column = |j: usize| -> Vec<f64> { all.iter().map(|(_, g)| g.get(j).copied().unwrap_or(0.0)).collect() };
        let cols: Vec<Vec<f64>> = (0..n).map(column).collect();
        let h: Vec<f64> = all.iter().map(|x| x.0).collect();
        let count = all.len() as f64;
        let (mut q, mut ptr, mut row, mut val) = (Vec::with_capacity(n), vec![0], Vec::new(), Vec::new());
        for (j, b) in cols.iter().enumerate() {
            q.push(red::dot(b, &h)? / count);
            for (i, a) in cols.iter().take(j + 1).enumerate() {
                let x = red::dot(a, b)? / count;
                row.push(i);
                // A Gram matrix; the addition keeps its rounding on the convex side.
                val.push(if i == j { x + 1e-13 } else { x });
            }
            ptr.push(row.len());
        }
        let square = Csc::new(n, n, ptr, row, val);
        let (mut ptr, mut row, mut val) = (vec![0], Vec::new(), Vec::new());
        for j in 0..n {
            for (i, (_, g)) in rows.iter().enumerate() {
                let g = g.get(j).copied().unwrap_or(0.0);
                if g != 0.0 {
                    row.extend([2 * i, 2 * i + 1]);
                    val.extend([g, -g]);
                }
            }
            ptr.push(row.len());
        }
        let m = 2 * rows.len();
        let rhs = rows.iter().flat_map(|(h, _)| [t - h, t + h]).collect();
        let built = ConicProblemBuilder::new(q, Csc::new(m, n, ptr, row, val), rhs, vec![Cone::Nonneg(m)]).p(square);
        let Ok(p) = built.build() else { return Ok(None) };
        Ok(solve_qp(&p).ok().map(|s| s.x))
    }

    /// Step 6. Where it does not end within the band, the band stays as it is.
    fn settle(&self, b: Band) -> Result<Band, FitError> {
        let (k, n) = (b.k, b.x.len());
        let limit = b.half * (1.0 + ROOM);
        let mut used: Vec<u32> = b.contacts.iter().map(|l| l.point).collect();
        let mut x = b.x.clone();
        for _ in 0..MAX_SETTLE {
            self.pts.go_on()?;
            let mut all = Vec::with_capacity(self.s.points());
            for i in 0..u32::try_from(self.s.points()).map_err(|_| failed("index"))? {
                let (e, g) = self.s.at(i, &x).map_err(cert_err)?;
                all.push((e / k, g));
            }
            let mut step = None;
            for _ in 0..MAX_ROUNDS {
                used.sort_unstable();
                used.dedup();
                let rows: Vec<_> = used.iter().filter_map(|i| all.get(*i as usize).copied()).collect();
                let Some(d) = Self::squares(&all, &rows, limit / k, n)? else { return Ok(b) };
                let after = all
                    .iter()
                    .map(|(h, g)| Ok::<_, FitError>(k * (h + red::dot(g.get(..n).unwrap_or(&[]), &d)?)))
                    .collect::<Result<Vec<_>, _>>()?;
                let more = self.extremes(&after, limit * (1.0 + 1e-3 * ROOM))?;
                let before = used.len();
                used.extend(&more);
                used.sort_unstable();
                used.dedup();
                step = Some(d);
                if used.len() == before {
                    break;
                }
            }
            let Some(d) = step else { return Ok(b) };
            let mut far = 0.0;
            for (x, d) in x.iter_mut().zip(&d) {
                *x += k * d;
                far = total_max(far, d.abs())?;
            }
            if far <= 1e-9 {
                break;
            }
        }
        let (e, half) = self.distances(&x)?;
        if half <= limit * (1.0 + ROOM) {
            return Ok(Band { x, e, half, ..b });
        }
        Ok(b)
    }

    /// Steps 5 and 6.
    pub(crate) fn run(&self, from: &[f64]) -> Result<Found, FitError> {
        let (mut subset, mut programs) = (Vec::new(), 0);
        let first = self.local(from, &mut subset, &mut programs)?;
        let wide = SPREAD * total_max(first.half, first.k)?;
        let n = from.len();
        let spec = StartSpec {
            primary: from.to_vec(),
            half_widths: vec![wide; n],
            count: self.starts + 1,
            seed: self.seed,
            stream: 0,
            tolerances: vec![0.0; n],
        };
        let starts = generate_starts(&spec).map_err(|_| failed("starts"))?;
        let mut all = vec![first.half];
        let (mut best, mut origin) = (first, from);
        let full = n + 1;
        for start in starts.iter().skip(1) {
            let b = match self.local(start, &mut subset, &mut programs) {
                Ok(b) => b,
                Err(FitError::Cancelled) => return Err(FitError::Cancelled),
                // A start that leads nowhere says nothing against the others.
                Err(_) => continue,
            };
            all.push(b.half);
            let less = b.half < best.half * (1.0 - AGREE);
            // Among equals one whose contacts can hold it alone is the better.
            let more = b.contacts.len() == full && best.contacts.len() != full;
            if less || more && b.half <= best.half * (1.0 + AGREE) {
                (best, origin) = (b, start);
            }
        }
        let same = |t: &&f64| **t <= best.half * (1.0 + AGREE);
        let count = |n: usize| u32::try_from(n).map_err(|_| failed("starts"));
        let (ended, agreed) = (count(all.len())?, count(all.iter().filter(same).count())?);
        let best = self.certify(best, origin)?;
        let (e, half) = self.distances(from)?;
        let band = if best.certified.is_some() {
            best
        } else if half <= best.half * (1.0 + 2.0 * ROOM) {
            // The start is as good, and nothing is gained by a band that is wider by the room.
            Band { x: from.to_vec(), e, half, ..best }
        } else {
            self.settle(best)?
        };
        let contacts =
            if band.certified.is_some() { band.contacts } else { touching(&band.e, band.half, band.contacts)? };
        Ok(Found { ended, agreed, programs, band: Band { contacts, ..band } })
    }
}

/// `g . w` of two vectors of three.
pub(crate) fn dot_box(x: &[Interval; 3], y: &[Interval; 3]) -> Result<Interval, CertError> {
    x[0].mul(y[0])?.add(x[1].mul(y[1])?)?.add(x[2].mul(y[2])?)
}

pub(crate) fn points_box(x: [f64; 3]) -> Result<[Interval; 3], CertError> {
    Ok([Interval::point(x[0])?, Interval::point(x[1])?, Interval::point(x[2])?])
}

/// Largest coordinate.
pub(crate) fn size(q: &[f64]) -> Result<f64, FitError> {
    let mut size = 0.0;
    for x in q {
        size = total_max(size, x.abs())?;
    }
    Ok(size)
}

pub(crate) fn dot(x: &[f64; 3], y: &[f64; 3]) -> Result<f64, CertError> {
    red::dot(x, y).map_err(num)
}

/// For the tests of the surfaces: at places about the start, the gradient is the derivative, and the bounds
/// over boxes hold the values at places in them and are narrow. At least `slopes` of the points have bounds
/// of the gradient.
#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub(crate) fn check_bounds<S: Surface>(s: &S, slopes: usize) {
    let mut state = 4711u64;
    let mut u = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        2.0 * (state >> 11) as f64 / (1u64 << 53) as f64 - 1.0
    };
    let n = s.params();
    for wide in [0.0, 1e-9, 1e-4] {
        let x: Vec<f64> = (0..n).map(|_| 0.02 * u()).collect();
        let b: Vec<Interval> = x.iter().map(|x| Interval::new(x - wide, x + wide).unwrap()).collect();
        let (mut seen, mut open) = (0, 0);
        for i in 0..s.points() as u32 {
            // Beyond the centres of curvature of an ellipse there are no bounds.
            let Ok(d) = s.at_box(i, &b) else { continue };
            // Where the side of the surface is open the bounds are even about 0.
            let even = d.lo() == -d.hi();
            open += usize::from(even);
            assert!(even || d.hi() - d.lo() <= 30.0 * wide + 1e-14, "{i} {wide}: {d:?}");
            let g = s.slope_box(i, &b).unwrap();
            seen += usize::from(g.is_some());
            for _ in 0..8 {
                let y: Vec<f64> = x.iter().map(|x| x + wide * u()).collect();
                let (e, slope) = s.at(i, &y).unwrap();
                // The rounding of the number itself.
                assert!(e >= d.lo() - 1e-15 && e <= d.hi() + 1e-15, "{i} {wide}: {e} {d:?}");
                let Some(g) = &g else { continue };
                for (a, b) in slope.iter().zip(g) {
                    assert!(*a >= b.lo() - 1e-11 && *a <= b.hi() + 1e-11, "{i} {wide}: {a} {b:?}");
                    assert!(b.hi() - b.lo() <= 1e3 * wide + 1e-10, "{i} {wide}: {b:?}");
                }
            }
            if g.is_some() && wide > 0.0 {
                let slope = s.at(i, &x).unwrap().1;
                for (k, want) in slope.iter().take(n).enumerate() {
                    let step = |h: f64| {
                        let mut y = x.clone();
                        y[k] += h;
                        s.at(i, &y).unwrap().0
                    };
                    let got = (step(1e-6) - step(-1e-6)) / 2e-6;
                    assert!((got - want).abs() < 1e-7, "{i} {k}: {got} {want}");
                }
            }
        }
        assert!(seen >= slopes && 50 * open <= s.points(), "{seen} {open}");
    }
}
