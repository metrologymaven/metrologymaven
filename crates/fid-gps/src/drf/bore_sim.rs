//! The simulator of a **bore** as a datum feature, the counterpart of [`super::cyl_sim::simulate_cylinder`]: the
//! maximum inscribed cylinder of `fid-fit` (`KRN.ENV.MIC.CYL`, `fit.cylinder.mi@1.0.0`), accepted by the
//! same checks.
//!
//! `interpretation: provisional`: that a bore is simulated by its largest inscribed cylinder follows the
//! open leaf text of `GDT.DRF.BUILD`; no reviewer of the standards has confirmed it.
//!
//! # What is accepted
//!
//! The `Fit` trait's gate ([`to_fit_result`]): a fit whose optimality is not proven is refused,
//! `flagged_fit{label}`. Then again here: the global search over the trust region must have passed, the
//! optimality must be `global`, and no certificate may carry `local_optimum_only`. A bore whose points leave
//! it open to a side has no such cylinder: `simulation_failed{label:unbounded_envelope}`.
//!
//! The proof is about axes in the region of [`BORE_REGION`] of the least-squares radius about the least-squares
//! axis. `gap` is about the radius only. [`simulate_bore_axis`] and [`simulate_shaft_axis`] also say how far
//! the axis can be from another that is as good (`fid_fit::axis_span`), which every position and orientation
//! that is taken from the axis needs.
//!
//! # Held by higher datums
//!
//! [`simulate_held`] is for a bore or shaft whose axis the datums before it hold more than a direction does
//! (`fid_fit::held_cyl`): square to the first one's normal and free about it, at a distance from it, or from
//! a second plane or bore. Its optimum is proven over the region of [`HELD_REGION`] of the radius about the start, up to
//! `gap`; a fit that is not proven to [`HELD_GAP`] of the form is refused, `flagged_fit{label}` with the reason. So is one that is
//! not about the feature: with a radius or a form that differs by more than [`HELD_FORM`] from the least-squares
//! radius of the points seen along the start axis; and one that is free to turn and has a form of more than
//! [`HELD_LOOSE`] times that about the points' own least-squares axis, because a few points let the envelope turn away
//! from the feature. An accepted one says how far its axis may lean ([`AxisLean`]): with few points on a short feature
//! that can be much, and the least form does not show it. A held axis cannot follow a feature that is not where the hold
//! puts it.

use fid_fit::axis_span::{held_axis_span, mcc_axis_span, mic_axis_span, AxisSpan};
use fid_fit::contract::{
    foot_of_perpendicular, unit_direction, Constraint, FitError, FitParams, FitResult, FittedFeature, Method,
    PointsView,
};
use fid_fit::held_cyl::{fit_held_cylinder, HeldCylinder, Hold, Side, DEFAULT_REACH};
use fid_fit::ls_cyl::{fit_any_cylinder, fit_cylinder_near};
use fid_fit::mcc_cyl::{fit_mcc_cylinder, CrossOutcome, Optimality};
use fid_fit::mic_cirsph::MicParams;
use fid_fit::mic_cyl::{algorithm, fit_mic_cylinder, fit_mic_cylinder_near, to_fit_result, MicCylinder};

use super::cyl_sim::{
    accept_cylinder, cylinder_digest, cylinder_params, fit_error, CylinderSide, Identity, MCC_SEED, PROVEN_ABS,
    PROVEN_REL,
};
use super::plane_sim::{AxisLean, DatumEvidence, Orientation, SimError, V3};
use crate::dmt::AlgId;

/// The seed of every bore fit (recorded in the evidence).
pub const MIC_SEED: u64 = 0;
/// The trust region, as a fraction of the least-squares radius \[unverified\].
pub const BORE_REGION: f64 = 0.2;
/// Least distance of the axis from the end of that region, metres.
pub const BORE_BOUNDARY: f64 = 1e-9;

/// The region of a held cylinder, times the least-squares radius.
pub const HELD_REGION: f64 = DEFAULT_REACH;
/// The largest gap of a held cylinder that is accepted, as a part of its form: that of the other envelopes.
pub const HELD_GAP: f64 = 0.01;
/// The largest form of a held cylinder, and the largest difference of its radius from the least-squares one, as
/// parts of that one \[unverified\].
pub const HELD_FORM: f64 = 0.2;

/// The largest form of the points about a held axis that is free to turn, in units of their form about the
/// least-squares axis that is turned as the hold allows \[unverified\]. With more the axis went where the points do not
/// put it: a few of them do not stop the envelope from turning.
pub const HELD_LOOSE: f64 = 4.0;

/// The largest lean that is given as a bound, radians \[unverified\]. The bound neglects the square of the angle.
pub const LEAN_MOST: f64 = 0.1;

/// The algorithm ID of the bore simulator, `fit.cylinder.mi@1.0.0` (`fid-fit`'s ID).
pub fn mic_algorithm_id() -> String {
    algorithm().to_string()
}

/// The parameters of an inscribed cylinder: free, or along the fixed direction `fixed`.
pub fn bore_params(fixed: Option<V3>) -> FitParams {
    let mut fp = FitParams::new(Method::MaximumInscribed);
    fp.constraints.extend(fixed.map(Constraint::FixedAxisDirection));
    fp
}

/// The gate of the module documentation. Returns the accepted contract result and the evidence.
pub fn accept_bore(label: &str, m: &MicCylinder, fixed: bool) -> Result<(FitResult, DatumEvidence), SimError> {
    let accepted = to_fit_result(m.clone()).map_err(|e| fit_error(label, e))?;
    let certified_local = m.certificate.as_ref().is_some_and(|c| c.flags().local_optimum_only);
    if m.local_optimum_only
        || certified_local
        || m.cross_check.outcome != CrossOutcome::Passed
        || m.optimality != Optimality::Global
    {
        return Err(SimError::FlaggedFit { label: label.to_owned() });
    }
    let FittedFeature::Cylinder { p, d, r } = accepted.feature else {
        return Err(SimError::Fit { label: label.to_owned(), code: "not_a_cylinder" });
    };
    let cert = m.certificate.as_ref().map(|c| *c.digest());
    let orientation = if fixed { Orientation::Fixed } else { Orientation::Free };
    // Cubes, distances (their low and high halves), in place of the caps of a circumscribed cylinder.
    let work = [m.cross_check.cells, m.cross_check.work as u32, (m.cross_check.work >> 32) as u32];
    let outcome = m.cross_check.outcome.as_str();
    let alg = m.algorithm.to_string();
    let identity = Identity {
        alg: &alg,
        seed: MIC_SEED,
        optimality: "global_in_region",
        orientation: orientation.as_str(),
        max_violation: m.max_violation,
        cross_check: Some((outcome, work)),
    };
    let ev = DatumEvidence {
        orientation,
        optimality: "global_in_region",
        certificate: cert,
        local_optimum_only: false,
        fit_digest: cylinder_digest(p, d, r, &m.contacts, cert.as_ref(), &identity),
        points: m.residuals.len() as u32,
        candidates: 1,
        objective: r,
        max_violation: m.max_violation,
        contacts: m.contacts.clone(),
        cross_check: Some(outcome),
        cross_check_work: Some(work),
        seed: Some(MIC_SEED),
        gap: m.gap,
        lean: AxisLean::NotAsked,
        proven: m.gap <= PROVEN_ABS || m.gap <= PROVEN_REL * (accepted.stats.max - accepted.stats.min),
    };
    Ok((accepted, ev))
}

fn fit(label: &str, pts: &PointsView<'_>, fixed: Option<V3>) -> Result<MicCylinder, SimError> {
    let region = MicParams::new(BORE_REGION, BORE_BOUNDARY);
    fit_mic_cylinder(pts, &bore_params(fixed), &region, Some(MIC_SEED)).map_err(|e| fit_error(label, e))
}

/// The largest empty cylinder in the trust region about the least-squares axis near `nominal`.
#[allow(clippy::result_large_err)]
pub(super) fn fit_bore_near(pts: &PointsView<'_>, nominal: V3) -> Result<MicCylinder, FitError> {
    fit_mic_cylinder_near(pts, &bore_params(None), &MicParams::new(BORE_REGION, BORE_BOUNDARY), nominal, Some(MIC_SEED))
}

/// The simulator of one bore, free (`fixed` `None`) or along a fixed direction: `fit_mic_cylinder` with
/// [`bore_params`] and [`MIC_SEED`], then [`accept_bore`].
pub fn simulate_bore(label: &str, xyz: &[f64], fixed: Option<V3>) -> Result<(FitResult, DatumEvidence), SimError> {
    let pts = PointsView::new(xyz, None).map_err(|e| fit_error(label, e))?;
    bore(label, &pts, fixed)
}

/// [`simulate_bore`] on a view.
pub(super) fn bore(
    label: &str,
    pts: &PointsView<'_>,
    fixed: Option<V3>,
) -> Result<(FitResult, DatumEvidence), SimError> {
    accept_bore(label, &fit(label, pts, fixed)?, fixed.is_some())
}

/// [`simulate_bore`] with the bounds on its axis, over the length of the points and, between the feet of two
/// given points, over a projected zone.
pub fn simulate_bore_axis(
    label: &str,
    xyz: &[f64],
    fixed: Option<V3>,
    projected: Option<[V3; 2]>,
) -> Result<(FitResult, DatumEvidence, AxisSpan), SimError> {
    let pts = PointsView::new(xyz, None).map_err(|e| fit_error(label, e))?;
    let m = fit(label, &pts, fixed)?;
    let (r, ev) = accept_bore(label, &m, fixed.is_some())?;
    let span = mic_axis_span(&pts, &bore_params(fixed), &m, projected).map_err(|e| fit_error(label, e))?;
    Ok((r, ev, span))
}

/// `cyl_sim::simulate_cylinder` with the bounds on its axis, as [`simulate_bore_axis`].
pub fn simulate_shaft_axis(
    label: &str,
    xyz: &[f64],
    fixed: Option<V3>,
    projected: Option<[V3; 2]>,
) -> Result<(FitResult, DatumEvidence, AxisSpan), SimError> {
    let pts = PointsView::new(xyz, None).map_err(|e| fit_error(label, e))?;
    let params = cylinder_params(fixed);
    let m = fit_mcc_cylinder(&pts, &params, Some(MCC_SEED)).map_err(|e| fit_error(label, e))?;
    let (r, ev) = accept_cylinder(label, &m, fixed.is_some())?;
    let span = mcc_axis_span(&pts, &params, &m, projected).map_err(|e| fit_error(label, e))?;
    Ok((r, ev, span))
}

/// The evidence of a held cylinder, or its refusal, which says what is wrong, the numbers and what helps.
pub fn accept_held(
    label: &str,
    m: &HeldCylinder,
    orientation: Orientation,
) -> Result<(FitResult, DatumEvidence), SimError> {
    let accepted = m.clone().summary().map_err(|e| fit_error(label, e))?;
    let form = accepted.stats.max - accepted.stats.min;
    let far = (m.radius - m.seen_radius).abs();
    let limit = HELD_FORM * m.seen_radius;
    let refused = |why| Err(SimError::HeldFit { label: label.to_owned(), why });
    // A NaN is not within anything.
    let within = |x: f64, most: f64| x <= most;
    if !within(far, limit) {
        return refused(format!(
            "held by the datums before it, the cylinder has a radius of {:.4e} m, and its points alone show {:.4e} m; they may differ by {limit:.1e} m. The feature is not where these datums put it: check the points, the nominal direction and the order of the datums",
            m.radius, m.seen_radius
        ));
    }
    if !within(form, limit) {
        return refused(format!(
            "about the axis that the datums before it hold, the points have a form of {form:.4e} m, and {limit:.1e} m is allowed. The feature is not where these datums put it, or has stray points: check the points, the nominal direction and the order of the datums"
        ));
    }
    let allowed = if PROVEN_ABS > HELD_GAP * form { PROVEN_ABS } else { HELD_GAP * form };
    if !within(m.gap, allowed) {
        return refused(format!(
            "the search ended before it was proven that no better cylinder exists: another radius can be better by {:.1e} m, and {allowed:.1e} m is allowed. More points, or points over a longer part of the feature, help; a few points on a short pin mostly do not hold its axis",
            m.gap
        ));
    }
    let alg = m.algorithm.to_string();
    let optimality = if m.free == 0 { "closed_form" } else { "global_in_region" };
    let identity = Identity {
        alg: &alg,
        seed: 0,
        optimality,
        orientation: orientation.as_str(),
        max_violation: 0.0,
        cross_check: None,
    };
    let ev = DatumEvidence {
        orientation,
        optimality,
        certificate: None,
        local_optimum_only: false,
        fit_digest: cylinder_digest(m.point, m.direction, m.radius, &m.contacts, None, &identity),
        points: m.residuals.len() as u32,
        candidates: 1,
        objective: m.radius,
        max_violation: 0.0,
        contacts: m.contacts.clone(),
        cross_check: None,
        cross_check_work: None,
        // It draws no random starts.
        seed: None,
        gap: m.gap,
        lean: AxisLean::NotAsked,
        proven: m.gap <= PROVEN_ABS || m.gap <= PROVEN_REL * form,
    };
    Ok((accepted, ev))
}

/// The form of the points about their own least-squares axis, made square to `normal`: what a held cylinder that is
/// about the feature shows but for a small factor.
fn own_form(label: &str, pts: &PointsView<'_>, normal: V3, held: V3) -> Result<f64, SimError> {
    let error = |e| fit_error(label, e);
    // A few points can lie on several cylinders. The one that is meant is near the held one.
    let params = FitParams::new(Method::LeastSquares);
    let m = match fit_cylinder_near(pts, &params, held, None) {
        Err(FitError::Undefined { .. }) => fit_any_cylinder(pts, &params, None),
        m => m,
    }
    .map_err(error)?;
    let FittedFeature::Cylinder { p, d, .. } = m.result.feature else {
        return Err(SimError::Fit { label: label.to_owned(), code: "not_a_cylinder" });
    };
    let n = unit_direction(normal).map_err(error)?;
    let dot = |a: &V3, b: &V3| (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2];
    let (axis, off) = (d, dot(&d, &n));
    let d = unit_direction([d[0] - off * n[0], d[1] - off * n[1], d[2] - off * n[2]]).map_err(error)?;
    // Through the point of the axis beside the middle of the points, about which the turn moves them least.
    let count = pts.len() as f64;
    let mut c = [0.0; 3];
    for q in pts.xyz().chunks_exact(3) {
        for k in 0..3 {
            c[k] += q[k] / count;
        }
    }
    let foot = foot_of_perpendicular(c, p, axis).map_err(error)?;
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for q in pts.xyz().chunks_exact(3) {
        let w = [q[0] - foot[0], q[1] - foot[1], q[2] - foot[2]];
        let t = dot(&w, &d);
        let across = [w[0] - t * d[0], w[1] - t * d[1], w[2] - t * d[2]];
        let r = fid_num::f::sqrt(dot(&across, &across)).map_err(|e| error(e.into()))?;
        lo = if r < lo { r } else { lo };
        hi = if r > hi { r } else { hi };
    }
    Ok(hi - lo)
}

/// How far an axis may lean from that of `m` about `normal` if the points show no more form about it than `form`, the
/// form about `m`.
///
/// Turning the axis by a small `q` and moving it changes the distance of a point from it by `q t s + a s + b k + c`:
/// `t` is its place along the axis, `s` and `k` the parts of its direction from the axis along the turn and along the
/// normal. Both sets of distances have a range of at most `form`, so the change has one of at most `2 form`, and a set
/// of numbers has a standard deviation of at most half its range. That of the change is at least `q` times what is left
/// of `t s` after the best `a`, `b` and `c`. So `q` is at most `form` over that rest.
fn lean(label: &str, m: &HeldCylinder, normal: V3, form: f64, pts: &PointsView<'_>) -> Result<AxisLean, SimError> {
    let error = |e| fit_error(label, e);
    let dot = |a: &V3, b: &V3| (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2];
    let (d, n) = (m.direction, unit_direction(normal).map_err(error)?);
    let side = [n[1] * d[2] - n[2] * d[1], n[2] * d[0] - n[0] * d[2], n[0] * d[1] - n[1] * d[0]];
    // The columns `s`, `k` and `t s`, less what the ones before leave no doubt of.
    let mut columns: [Vec<f64>; 3] = Default::default();
    for q in pts.xyz().chunks_exact(3) {
        let w = [q[0] - m.point[0], q[1] - m.point[1], q[2] - m.point[2]];
        let (x, y) = (dot(&w, &side), dot(&w, &n));
        let r = fid_num::f::sqrt(x * x + y * y).map_err(|e| error(e.into()))?;
        let (s, k) = if r > 0.0 { (x / r, y / r) } else { (0.0, 0.0) };
        for (column, v) in columns.iter_mut().zip([s, k, dot(&w, &d) * s]) {
            column.push(v);
        }
    }
    let count = pts.len() as f64;
    let sum = |v: &mut dyn Iterator<Item = f64>| v.fold(0.0, |a, b| a + b);
    for k in 0..3 {
        let (before, rest) = columns.split_at_mut(k);
        let Some(v) = rest.first_mut() else { continue };
        // Twice, so that the rounding of the first round goes too.
        for _ in 0..2 {
            let mean = sum(&mut v.iter().copied()) / count;
            v.iter_mut().for_each(|x| *x -= mean);
            for u in before.iter() {
                let own = sum(&mut u.iter().map(|x| x * x));
                if own > 1e-12 * count {
                    let by = sum(&mut u.iter().zip(v.iter()).map(|(a, b)| a * b)) / own;
                    v.iter_mut().zip(u).for_each(|(x, a)| *x -= by * a);
                }
            }
        }
    }
    let rest = fid_num::f::sqrt(sum(&mut columns[2].iter().map(|x| x * x)) / count).map_err(|e| error(e.into()))?;
    // The gap is what the form itself may be off by, and the rest is for rounding.
    let most = (form + m.gap) * (1.0 + 1e-9);
    Ok(if most <= LEAN_MOST * rest { AxisLean::UpTo(most / rest) } else { AxisLean::Unknown })
}

/// Refuses a held cylinder that is free to turn and whose axis went where its points do not put it ([`HELD_LOOSE`]), and
/// says of an accepted one how far its axis may lean.
fn accept_turn(label: &str, m: &HeldCylinder, pts: &PointsView<'_>) -> Result<AxisLean, SimError> {
    let Hold::Across { normal, .. } = m.hold else { return Ok(AxisLean::NotAsked) };
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for r in &m.residuals {
        lo = if *r < lo { *r } else { lo };
        hi = if *r > hi { *r } else { hi };
    }
    let (form, own) = (hi - lo, own_form(label, pts, normal, m.direction)?);
    if form <= HELD_LOOSE * own + PROVEN_ABS {
        return lean(label, m, normal, form, pts);
    }
    Err(SimError::HeldFit {
        label: label.to_owned(),
        why: format!(
            "the points do not hold the direction of the axis: the best cylinder has a form of {form:.4e} m about it, and about their own axis they show {own:.4e} m. Measure more points, all around and over a longer part of the feature"
        ),
    })
}

/// The simulator of a bore or shaft whose axis is held, with the bounds on its axis.
pub fn simulate_held(
    label: &str,
    side: CylinderSide,
    xyz: &[f64],
    hold: &Hold,
    projected: Option<[V3; 2]>,
) -> Result<(HeldCylinder, DatumEvidence, AxisSpan), SimError> {
    let pts = PointsView::new(xyz, None).map_err(|e| fit_error(label, e))?;
    let m = held(label, side, &pts, hold)?;
    let orientation = if matches!(hold, Hold::Across { .. }) { Orientation::AboutZ } else { Orientation::Fixed };
    let (_, mut ev) = accept_held(label, &m, orientation)?;
    ev.lean = accept_turn(label, &m, &pts)?;
    let span = held_axis_span(&pts, &m, projected).map_err(|e| fit_error(label, e))?;
    Ok((m, ev, span))
}

fn held(label: &str, side: CylinderSide, pts: &PointsView<'_>, hold: &Hold) -> Result<HeldCylinder, SimError> {
    let side = match side {
        CylinderSide::Internal => Side::Inscribed,
        CylinderSide::External => Side::Circumscribed,
    };
    fit_held_cylinder(pts, side, hold, HELD_REGION).map_err(|e| match e {
        FitError::UnboundedEnvelope { .. } => SimError::HeldFit {
            label: label.to_owned(),
            why: "unbounded_envelope: the points do not enclose the axis, and the best cylinder is at the end of the region that is searched. Measure points all around the feature and over a longer part of it".to_owned(),
        },
        e => fit_error(label, e),
    })
}

/// The axis square to `z` and free about it, near `nominal`: a cross hole or a lying shaft on a first plane.
pub(super) fn across_z(
    label: &str,
    side: CylinderSide,
    pts: &PointsView<'_>,
    z: V3,
    nominal: V3,
) -> Result<(V3, V3, DatumEvidence, AlgId), SimError> {
    let m = held(label, side, pts, &Hold::Across { normal: z, near: nominal, height: None })?;
    let (_, mut ev) = accept_held(label, &m, Orientation::AboutZ)?;
    ev.lean = accept_turn(label, &m, pts)?;
    let id = m.algorithm.to_string();
    let alg = AlgId::parse(&id).map_err(|_| SimError::UnsupportedSimulator { alg: id })?;
    Ok((m.point, m.direction, ev, alg))
}
