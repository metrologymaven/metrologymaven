//! The measured path of a DRF with planar **and cylindrical** datum features (spec node
//! `GDT.DRF.BUILD`, P1a at RMB): from the measured points of one to three datum features, in
//! precedence order, to certified simulated datums (planes and axes) and the DRF
//! [`build_drf`] assembles from them.
//!
//! Planes are simulated exactly as in [`super::plane_sim`] (its tangential planes and its
//! orientation table). An **external** cylinder (a shaft, a boss, a pin) is simulated by the
//! minimum circumscribed cylinder of `fid-fit` (`KRN.ENV.MCC.CYL`, `fit.cylinder.mc@1.0.0`):
//! [`fit_mcc_cylinder`] followed by [`to_fit_result`], which is exactly what the `Fit` trait's
//! `MccCylinderFit::fit` does, so the datum geometry is the trait's output and the trait's
//! fail-closed gate applies (a fit with `local_optimum_only`, `suspect_axis`, or a strict local
//! minimum whose global cross-check did not pass is `flagged_fit{label}`). The full record is
//! kept only as evidence, and it is re-checked here too (defence in depth): a free direction
//! must have a `passed` cross-check, a fixed direction be the global minimum of the convex problem,
//! and no certificate may carry `local_optimum_only`. An envelope whose contacts are no vertex (oval
//! or evenly spaced sections) has no certificate and stands on the cross-check or the duality gap.
//! Every other `fid-fit` refusal passes through typed as `simulation_failed{label:code}`.
//!
//! An **internal** cylinder (a bore) is simulated by the maximum inscribed cylinder
//! (`KRN.ENV.MIC.CYL`) through [`super::bore_sim`], when the chain names it (`fit.cylinder.mi@1.0.0`).
//! Without it the bore is refused before anything is fitted, `unsupported_datum_type_p1a{label}`; no
//! other fit ever stands in for it.
//!
//! # Orientation constraint per datum (pinned)
//!
//! As for planes, the constraint follows from the DoFs the predecessors left free and from the
//! datum's **nominal** direction (a plane's outward normal, a cylinder's axis direction)
//! compared with the predecessors' nominals within [`ANGLE_TOL`](super::build::ANGLE_TOL);
//! `nz` is the primary's nominal:
//!
//! | free rotations before it | nominal relationship | plane | cylinder |
//! |---|---|---|---|
//! | all (primary) | any | free normal, certified | free direction, certified, cross-checked |
//! | `rz` only | parallel to `nz` | normal fixed at `+-z` | direction fixed at `+-z` (global) |
//! | `rz` only | perpendicular to `nz` | normal perpendicular to `z`, free about it | direction perpendicular to `z`, free about it (`fid_fit::held_cyl`, proven in its region) |
//! | none | parallel to `nz`, or (secondary a plane) to its `y` or `x` | normal fixed at that measured axis | direction fixed at that measured axis (global) |
//! | none, after two parallel axes | not parallel to `nz` | refused, `orientation_constraint_unsupported{label}` | same |
//! | any | any other angle | refused, `oblique_datum_unsupported{label}` | same |
//!
//! "Fixed" directions are signed by the nominal. A cross hole or a horizontal shaft after a primary plane is
//! held square to `z` only, by the held variant of the envelope that the chain names; the datum records that
//! one's ID (`fit.cylinder.mi_held@1.0.0`, `fit.cylinder.mc_held@1.0.0`). **Its height above the plane is not held**: the features here come without a
//! nominal location. `bore_sim::simulate_held` takes one.
//! A free direction has to lie along the feature. If the envelope among all directions does not, or is not
//! proven, the one near the nominal axis is looked for (`global_in_region`); an axis more than
//! [`MAX_AXIS_LEAN`] from the nominal one is refused, `axis_across{label}`.
//! The simulated axis is the fit's axis through the foot of the points' centroid, its direction
//! signed by the nominal.
//!
//! # Determinism
//!
//! D0: `fid-fit`'s envelope with the pinned seed [`MCC_SEED`] (eight seeded starts for a free
//! direction, one for a fixed one), and the planar path's own D0 rules.

use super::bore_sim::{accept_bore, across_z, bore, fit_bore_near};
use super::build::{build_drf, DatumKind, Dof, DrfError, SimGeometry, SimulatedDatum, MAX_DATUMS, UNIT_TOL};
use super::plane_sim::{
    about_z, cross, norm, parallel, perpendicular, plane_of, reject, sign_toward, unit, variant_of, AxisLean, Ctx,
    DatumEvidence, MeasuredDrf, Orientation, SimError, V3,
};
use crate::dmt::{AlgId, DmtKey};
use fid_fit::contract::{Constraint, FitError, FitParams, FitResult, FittedFeature, Method, PointsView};
use fid_fit::mcc_cyl::{
    fit_datum_cylinder, fit_mcc_cylinder, to_fit_result, CrossOutcome, MccCylinder, Optimality as MccOptimality,
};
use fid_fit::tan_rock::TanVariant;
use fid_types::Digest;

/// The seed of every cylinder fit (recorded in the evidence).
pub const MCC_SEED: u64 = 0;

/// The algorithm ID of the cylinder simulator, `fit.cylinder.mc@1.0.0` (`fid-fit`'s ID).
pub fn mcc_algorithm_id() -> String {
    fid_fit::mcc_cyl::algorithm().to_string()
}

/// The material side of a cylindrical datum feature.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CylinderSide {
    /// A shaft, boss or pin: material inside (simulated by the minimum circumscribed cylinder).
    External,
    /// A bore or hole: material outside (simulated by the maximum inscribed cylinder).
    Internal,
}

impl CylinderSide {
    /// `external` or `internal`.
    pub fn as_str(self) -> &'static str {
        match self {
            CylinderSide::External => "external",
            CylinderSide::Internal => "internal",
        }
    }

    /// Parses `external` or `internal`.
    pub fn parse(s: &str) -> Option<CylinderSide> {
        match s {
            "external" => Some(CylinderSide::External),
            "internal" => Some(CylinderSide::Internal),
            _ => None,
        }
    }
}

/// What a measured datum feature is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeasuredKind {
    /// A planar face; its nominal is the outward unit normal.
    Plane,
    /// A cylindrical feature; its nominal is the unit axis direction (its sign is the datum
    /// axis's sense).
    Cylinder(CylinderSide),
}

/// One measured datum feature.
#[derive(Debug, Clone, Copy)]
pub struct MeasuredFeature<'a> {
    /// The datum label (`A`, `B`, ...).
    pub label: &'a str,
    /// The measured points as contiguous `x, y, z` triples (m, part frame).
    pub xyz: &'a [f64],
    /// The nominal direction from the CAD model (module documentation): it gives the basic
    /// relationship to the other datums (and, for a plane, the material-free side).
    pub nominal: [f64; 3],
    /// Plane or cylinder.
    pub kind: MeasuredKind,
}

/// The simulators the DMT row's chain names: at most one tangential plane, one circumscribed cylinder
/// for shafts and one inscribed cylinder for bores.
#[derive(Debug, Clone)]
pub struct Simulators {
    plane: Option<(AlgId, TanVariant)>,
    cylinder: Option<AlgId>,
    bore: Option<AlgId>,
}

impl Simulators {
    /// From the algorithm IDs of the chain's association steps: each must be one of `fid-fit`'s
    /// tangential planes (`fit.plane.tan_*@1.0.0`) or its minimum circumscribed cylinder
    /// (`fit.cylinder.mc@1.0.0`) or its maximum inscribed one (`fit.cylinder.mi@1.0.0`), at most one of each (`unsupported_simulator{alg}` otherwise,
    /// naming the offending or repeated step; `unsupported_simulator{none}` for no step).
    pub fn from_association(algs: &[&AlgId]) -> Result<Simulators, SimError> {
        if algs.is_empty() {
            return Err(SimError::UnsupportedSimulator { alg: "none".to_owned() });
        }
        const MCC_ALG_ID: &str = "fit.cylinder.mc@1.0.0";
        const MIC_ALG_ID: &str = "fit.cylinder.mi@1.0.0";
        let mut plane: Option<(AlgId, TanVariant)> = None;
        let mut cylinder: Option<AlgId> = None;
        let mut bore: Option<AlgId> = None;
        for alg in algs {
            let bad = || SimError::UnsupportedSimulator { alg: alg.as_str().to_owned() };
            if let Some(v) = variant_of(alg) {
                if plane.is_some() {
                    return Err(bad());
                }
                plane = Some(((*alg).clone(), v));
            } else if alg.as_str() == MCC_ALG_ID {
                if cylinder.is_some() {
                    return Err(bad());
                }
                cylinder = Some((*alg).clone());
            } else if alg.as_str() == MIC_ALG_ID {
                if bore.is_some() {
                    return Err(bad());
                }
                bore = Some((*alg).clone());
            } else {
                return Err(bad());
            }
        }
        Ok(Simulators { plane, cylinder, bore })
    }

    /// The plane simulator, if the chain names one.
    pub fn plane(&self) -> Option<&AlgId> {
        self.plane.as_ref().map(|(a, _)| a)
    }

    /// The cylinder simulator, if the chain names one.
    pub fn cylinder(&self) -> Option<&AlgId> {
        self.cylinder.as_ref()
    }

    /// The bore simulator, if the chain names one.
    pub fn bore(&self) -> Option<&AlgId> {
        self.bore.as_ref()
    }
}

/// The largest gap of an envelope that is called proven: this part of the form of the measured surface about
/// it, or [`PROVEN_ABS`] metres. The words of the fit commands follow the same limits.
pub const PROVEN_REL: f64 = 1e-4;
/// The absolute limit, metres.
pub const PROVEN_ABS: f64 = 1e-10;

/// The largest angle between the axis of a free cylinder and its nominal axis, radians (10 degrees) \[unverified\].
/// With few points another cylinder can lie across the feature and touch them all: of 6 000 random parts every wrong
/// axis was more than 86 degrees off, and no other was off by more than its form explains.
pub const MAX_AXIS_LEAN: f64 = 0.174_532_925_199_432_95;

/// The angle between the lines along `d` and `nominal`, radians.
pub(crate) fn lean_from(d: V3, nominal: V3) -> Option<f64> {
    let along = d[0] * nominal[0] + d[1] * nominal[1] + d[2] * nominal[2];
    fid_num::f::atan2(norm(cross(d, nominal))?, along.abs()).ok()
}

/// A cylinder that lies across the feature is never its datum.
fn along_the_feature(label: &str, d: V3, nominal: V3) -> Result<(), SimError> {
    match lean_from(d, nominal) {
        Some(a) if a <= MAX_AXIS_LEAN => Ok(()),
        // The angle is at most 90 degrees; one that cannot be calculated is refused as such.
        a => Err(SimError::AxisAcross {
            label: label.to_owned(),
            degrees: a.map_or(90, |a| a.to_degrees().round() as u32),
        }),
    }
}

/// The orientation the predecessors impose on a datum.
#[derive(Debug, Clone, Copy)]
enum Hold {
    Free,
    Fixed(V3),
    AboutZ(V3),
}

pub(super) fn fit_error(label: &str, e: FitError) -> SimError {
    match e {
        FitError::FlaggedFit { .. } => SimError::FlaggedFit { label: label.to_owned() },
        other => SimError::Fit { label: label.to_owned(), code: other.code() },
    }
}

/// The `Fit` trait's gate on an envelope record ([`to_fit_result`]), then the re-check of the module documentation for a free (`fixed` false)
/// or fixed direction. Returns the accepted contract result and the evidence; any flag, an
/// unchecked or failed cross-check, or an optimality that does not match the orientation is
/// `flagged_fit{label}`.
pub fn accept_cylinder(label: &str, m: &MccCylinder, fixed: bool) -> Result<(FitResult, DatumEvidence), SimError> {
    accept(label, m, fixed, "strict_local_cross_checked")
}

/// [`accept_cylinder`] with the words for the optimality of a free one: its cross-check was among every axis or in a
/// region.
fn accept(
    label: &str,
    m: &MccCylinder,
    fixed: bool,
    checked: &'static str,
) -> Result<(FitResult, DatumEvidence), SimError> {
    let accepted = to_fit_result(m.clone()).map_err(|e| fit_error(label, e))?;
    let flagged = || SimError::FlaggedFit { label: label.to_owned() };
    if m.local_optimum_only || m.suspect_axis || m.certificate.as_ref().is_some_and(|c| c.flags().local_optimum_only) {
        return Err(flagged());
    }
    let (orientation, optimality, check) = match (fixed, m.optimality) {
        (false, MccOptimality::StrictLocal) => match m.cross_check {
            Some(c) if m.cross_check_passed && c.outcome == CrossOutcome::Passed => {
                (Orientation::Free, checked, Some(c))
            }
            _ => return Err(flagged()),
        },
        (true, MccOptimality::Global) => (Orientation::Fixed, "global", None),
        _ => return Err(flagged()),
    };
    let (p, d, r) = match &accepted.feature {
        FittedFeature::Cylinder { p, d, r } => (*p, *d, *r),
        _ => return Err(SimError::Fit { label: label.to_owned(), code: "not_a_cylinder" }),
    };
    // A fit without a certificate rests on its cross-check, or on the duality gap of a fixed direction.
    let cert = m.certificate.as_ref().map(|c| *c.digest());
    let cross_check_work = check.map(|c| [c.caps, c.full_tests, c.depth]);
    let alg = m.algorithm.to_string();
    let identity = Identity {
        alg: &alg,
        seed: MCC_SEED,
        optimality,
        orientation: orientation.as_str(),
        max_violation: m.max_violation,
        cross_check: check.map(|c| (c.outcome.as_str(), [c.caps, c.full_tests, c.depth])),
    };
    let ev = DatumEvidence {
        orientation,
        optimality,
        certificate: cert,
        local_optimum_only: false,
        fit_digest: cylinder_digest(p, d, r, &m.contacts, cert.as_ref(), &identity),
        points: m.residuals.len() as u32,
        candidates: 1,
        objective: r,
        max_violation: m.max_violation,
        contacts: m.contacts.clone(),
        cross_check: check.map(|c| c.outcome.as_str()),
        cross_check_work,
        seed: Some(MCC_SEED),
        gap: m.gap,
        lean: AxisLean::NotAsked,
        proven: m.gap <= PROVEN_ABS || m.gap <= PROVEN_REL * (accepted.stats.max - accepted.stats.min),
    };
    Ok((accepted, ev))
}

/// How an envelope was obtained and accepted, beyond its geometry (hashed by
/// [`cylinder_digest`]).
pub(super) struct Identity<'a> {
    pub alg: &'a str,
    pub seed: u64,
    pub optimality: &'a str,
    pub orientation: &'a str,
    pub max_violation: f64,
    /// The cross-check outcome and its work: cap tests, full tests, deepest level.
    pub cross_check: Option<(&'a str, [u32; 3])>,
}

/// SHA-256 of `fid.gdt-drf-cylinder-fit/2\n`, then, each text followed by `\n`: the algorithm
/// ID, the seed (decimal), the optimality, the orientation, the cross-check outcome (`none` for
/// a fixed direction); then as little-endian bits: the axis point, direction and radius and the
/// largest violation (`f64`), the cross-check's cap tests, full tests and depth (`u32`, zeros
/// for none), the contact count and contacts (`u32`); then the certificate digest text, or
/// `none` for a fit that rests on its cross-check or duality gap alone. The
/// selected envelope's identity (`fid-fit` has no output digest for it yet): a change in the
/// algorithm, seed, acceptance or the way the cross-check passed changes it, so replay sees it.
pub(super) fn cylinder_digest(
    p: V3,
    d: V3,
    r: f64,
    contacts: &[u32],
    cert: Option<&Digest>,
    id: &Identity<'_>,
) -> Digest {
    let mut b = Vec::with_capacity(160 + 4 * contacts.len() + 80);
    b.extend_from_slice(b"fid.gdt-drf-cylinder-fit/2\n");
    let seed = id.seed.to_string();
    let outcome = id.cross_check.map_or("none", |(o, _)| o);
    for t in [id.alg, seed.as_str(), id.optimality, id.orientation, outcome] {
        b.extend_from_slice(t.as_bytes());
        b.push(b'\n');
    }
    for x in p.iter().chain(d.iter()).chain([r, id.max_violation].iter()) {
        b.extend_from_slice(&x.to_bits().to_le_bytes());
    }
    let work = id.cross_check.map_or([0; 3], |(_, w)| w);
    for w in work {
        b.extend_from_slice(&w.to_le_bytes());
    }
    b.extend_from_slice(&(contacts.len() as u32).to_le_bytes());
    for c in contacts {
        b.extend_from_slice(&c.to_le_bytes());
    }
    b.extend_from_slice(cert.map_or("none", |c| c.as_str()).as_bytes());
    Digest::from_bytes(fid_canon::digest_bytes(&b).0)
}

/// The fit parameters of an envelope: free, or along the fixed direction `fixed`.
pub fn cylinder_params(fixed: Option<V3>) -> FitParams {
    let mut fp = FitParams::new(Method::MinimumCircumscribed);
    if let Some(d) = fixed {
        fp.constraints.push(Constraint::FixedAxisDirection(d));
    }
    fp
}

/// The envelope of one external cylinder, free (`fixed` `None`) or along a fixed direction:
/// [`fit_mcc_cylinder`] with [`cylinder_params`] and [`MCC_SEED`], then [`accept_cylinder`].
/// Its contract result is the `Fit` trait's (`MccCylinderFit::fit` on the same points,
/// parameters and seed; pinned by a test).
pub fn simulate_cylinder(label: &str, xyz: &[f64], fixed: Option<V3>) -> Result<(FitResult, DatumEvidence), SimError> {
    let pts = PointsView::new(xyz, None).map_err(|e| fit_error(label, e))?;
    envelope(label, &pts, fixed)
}

/// One simulated cylinder: the contract result and the evidence.
type Simulated = Result<(FitResult, DatumEvidence), SimError>;

fn envelope(label: &str, pts: &PointsView<'_>, fixed: Option<V3>) -> Simulated {
    let m = fit_mcc_cylinder(pts, &cylinder_params(fixed), Some(MCC_SEED)).map_err(|e| fit_error(label, e))?;
    accept_cylinder(label, &m, fixed.is_some())
}

/// The datum of a cylinder that no other datum holds: the envelope that goes round the feature, found from its nominal
/// axis. For a shaft it is the smallest one of all if that lies along the feature, else the smallest one among the
/// axes that still go through it (`mcc_cyl` rule 14); for a bore the largest one in the trust region about the
/// least-squares axis near the nominal one.
fn free_cylinder(label: &str, pts: &PointsView<'_>, side: CylinderSide, nominal: V3) -> Simulated {
    let refused = |why: &str| SimError::HeldFit { label: label.to_owned(), why: why.to_owned() };
    let told = |e: FitError| match e {
        FitError::FlaggedFit { .. } => refused(&e.to_string()),
        e => fit_error(label, e),
    };
    let made = if side == CylinderSide::Internal {
        let m = fit_bore_near(pts, nominal).map_err(told)?;
        accept_bore(label, &m, false).map_err(|e| {
            match e {
            SimError::FlaggedFit { .. } => refused(
                "the search could not show that no larger cylinder fits into the feature near its axis, so this one is \
                 no datum; measure more points, all around the feature and over its whole length",
            ),
            e => e,
        }
        })?
    } else {
        let (m, proven) = fit_datum_cylinder(pts, &cylinder_params(None), nominal, Some(MCC_SEED)).map_err(told)?;
        if m.suspect_axis {
            return Err(to_fit_result(m).map_or_else(told, |_| refused("the axis is not that of the surface")));
        }
        match proven {
            Some(true) => accept(label, &m, false, "strict_local_cross_checked")?,
            Some(false) => accept(label, &m, false, "global_in_region")?,
            None => {
                return Err(refused(
                    "the search could not show that no smaller cylinder goes round the feature, so this one is no \
                     datum; measure more points, all around the feature and over its whole length",
                ))
            }
        }
    };
    let (_, d) = axis_of(label, &made.0)?;
    along_the_feature(label, d, nominal).map(|()| made)
}

/// An envelope along a direction that the datums before it fix.
fn fixed_cylinder(label: &str, pts: &PointsView<'_>, side: CylinderSide, axis: V3) -> Simulated {
    match side {
        CylinderSide::External => envelope(label, pts, Some(axis)),
        CylinderSide::Internal => bore(label, pts, Some(axis)),
    }
}

fn axis_of(label: &str, made: &FitResult) -> Result<(V3, V3), SimError> {
    match made.feature {
        FittedFeature::Cylinder { p, d, .. } => Ok((p, d)),
        _ => Err(SimError::Fit { label: label.to_owned(), code: "not_a_cylinder" }),
    }
}

/// Simulates every datum in precedence order and builds the DRF (module documentation). `sims`
/// are the simulators of the resolved DMT row's chain and `row` its key; each datum records the
/// simulator of its kind and the row. The evidence of a cylinder is about its size and says nothing about how far
/// its axis can be from another one that is as good; the simulators with an axis bound do
/// ([`super::bore_sim`]). Pure and deterministic; every outcome is a returned
/// `Result`.
pub fn build_measured_drf(
    features: &[MeasuredFeature<'_>],
    sims: &Simulators,
    row: &DmtKey,
) -> Result<MeasuredDrf, SimError> {
    build_until(features, sims, row, &|| false)
}

/// [`build_measured_drf`], which ends with `simulation_failed{label:cancelled}` soon after `cancelled` says yes. It has to
/// go on saying so.
pub fn build_until(
    features: &[MeasuredFeature<'_>],
    sims: &Simulators,
    row: &DmtKey,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<MeasuredDrf, SimError> {
    if features.is_empty() {
        return Err(DrfError::NoDatums.into());
    }
    if features.len() > MAX_DATUMS {
        return Err(DrfError::TooManyDatums { count: features.len() }.into());
    }
    // Before anything is fitted: every nominal unit, every datum type supported, and its
    // simulator named by the chain.
    let none = || SimError::UnsupportedSimulator { alg: "none".to_owned() };
    let mut nominals: Vec<V3> = Vec::with_capacity(features.len());
    for f in features {
        let invalid = || SimError::NominalInvalid { label: f.label.to_owned() };
        let nn = norm(f.nominal).ok_or_else(invalid)?;
        if (nn - 1.0).abs() > UNIT_TOL {
            return Err(invalid());
        }
        nominals.push(unit(f.nominal).ok_or_else(invalid)?);
        match f.kind {
            MeasuredKind::Plane if sims.plane.is_none() => return Err(none()),
            MeasuredKind::Cylinder(CylinderSide::Internal) if sims.bore.is_none() => {
                return Err(SimError::UnsupportedDatumType { label: f.label.to_owned() })
            }
            MeasuredKind::Cylinder(CylinderSide::External) if sims.cylinder.is_none() => return Err(none()),
            _ => {}
        }
    }
    let mut datums: Vec<SimulatedDatum> = Vec::with_capacity(features.len());
    let mut evidence: Vec<DatumEvidence> = Vec::with_capacity(features.len());
    // Deferred planar evidence encodings hashed together via 4-lane SIMD `digest_batch` once all
    // fail-closed datum validations succeed (at most MAX_DATUMS == 3 entries).
    let mut pending_plane_digests: Vec<(usize, Vec<u8>)> = Vec::with_capacity(features.len());
    for (i, f) in features.iter().enumerate() {
        let nominal = nominals[i];
        if cancelled() {
            return Err(fit_error(f.label, FitError::Cancelled));
        }
        let oblique = || SimError::ObliqueDatum { label: f.label.to_owned() };
        let hold = if datums.is_empty() {
            Hold::Free
        } else {
            let prefix = build_drf(&datums)?;
            let [x, y, z] = prefix.axes();
            let nz = nominals[0];
            if prefix.free().contains(Dof::Rz) {
                if parallel(nominal, nz) {
                    Hold::Fixed(z)
                } else if perpendicular(nominal, nz) {
                    Hold::AboutZ(z)
                } else {
                    return Err(oblique());
                }
            } else if parallel(nominal, nz) {
                Hold::Fixed(z)
            } else {
                // Only a secondary plane gives the nominal y (its normal made perpendicular to
                // the primary's nominal); after two parallel axes nothing else is nominal, so no
                // orientation can be held for a datum not parallel to them.
                if datums.get(1).map(|d| d.geometry.kind()) != Some(DatumKind::Plane) {
                    return Err(SimError::OrientationUnsupported { label: f.label.to_owned() });
                }
                let ny = unit(reject(nominals[1], nz)).ok_or_else(oblique)?;
                let nx = cross(ny, nz);
                if parallel(nominal, ny) {
                    Hold::Fixed(y)
                } else if parallel(nominal, nx) {
                    Hold::Fixed(x)
                } else {
                    return Err(oblique());
                }
            }
        };
        let (geometry, ev, alg) = match f.kind {
            MeasuredKind::Plane => {
                let (alg, variant) = sims.plane.as_ref().ok_or_else(none)?;
                let ctx = Ctx { label: f.label, variant: *variant };
                let pts = PointsView::new(f.xyz, None).map_err(|e| ctx.fit_err(e.code()))?.asking(cancelled);
                let (r, ev, encoded) = match hold {
                    Hold::Free => {
                        let r = ctx.fit(&pts, None, nominal)?;
                        let (ev, encoded) = ctx.evidence_encoded(&r, Orientation::Free, ctx.free_optimality(), 1)?;
                        (r, ev, encoded)
                    }
                    Hold::Fixed(axis) => {
                        let r = ctx.fit(&pts, Some(sign_toward(axis, nominal)), nominal)?;
                        let (ev, encoded) = ctx.evidence_encoded(&r, Orientation::Fixed, "closed_form", 1)?;
                        (r, ev, encoded)
                    }
                    Hold::AboutZ(z) => {
                        let (r, tried) = about_z(&ctx, &pts, f.xyz, z, nominal)?;
                        let (ev, encoded) =
                            ctx.evidence_encoded(&r, Orientation::AboutZ, ctx.about_z_optimality(), tried)?;
                        (r, ev, encoded)
                    }
                };
                pending_plane_digests.push((evidence.len(), encoded));
                (plane_of(f.label, &r)?, ev, alg.clone())
            }
            MeasuredKind::Cylinder(side) => {
                let sim = if side == CylinderSide::Internal { &sims.bore } else { &sims.cylinder };
                let alg = sim.as_ref().ok_or_else(none)?;
                let named = |made: (FitResult, DatumEvidence)| {
                    axis_of(f.label, &made.0).map(|(p, d)| (p, d, made.1, alg.clone()))
                };
                let pts = PointsView::new(f.xyz, None).map_err(|e| fit_error(f.label, e))?.asking(cancelled);
                let (point, d, ev, alg) = match hold {
                    Hold::Free => named(free_cylinder(f.label, &pts, side, nominal)?)?,
                    Hold::Fixed(axis) => named(fixed_cylinder(f.label, &pts, side, sign_toward(axis, nominal))?)?,
                    // The held variant of the envelope that the chain names has an ID of its own.
                    Hold::AboutZ(z) => across_z(f.label, side, &pts, z, nominal)?,
                };
                (SimGeometry::Axis { point, direction: sign_toward(d, nominal) }, ev, alg)
            }
        };
        datums.push(SimulatedDatum { label: f.label.to_owned(), geometry, alg, dmt_row: row.clone() });
        evidence.push(ev);
    }
    let drf = build_drf(&datums)?;
    if !pending_plane_digests.is_empty() {
        let mut slices: [&[u8]; MAX_DATUMS] = [&[]; MAX_DATUMS];
        let mut raw = [[0u8; 32]; MAX_DATUMS];
        let count = pending_plane_digests.len().min(MAX_DATUMS);
        for (slot, (_, bytes)) in slices[..count].iter_mut().zip(pending_plane_digests.iter()) {
            *slot = bytes.as_slice();
        }
        fid_canon::digest_batch(&slices[..count], &mut raw[..count]);
        for ((ev_idx, _), digest_bytes) in pending_plane_digests.iter().zip(raw[..count].iter()) {
            if let Some(ev) = evidence.get_mut(*ev_idx) {
                ev.fit_digest = Digest::from_bytes(*digest_bytes);
            }
        }
    }
    Ok(MeasuredDrf { drf, datums, evidence })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn simulators_from_the_chain() {
        assert_eq!(mcc_algorithm_id(), "fit.cylinder.mc@1.0.0");
        let p = AlgId::parse("fit.plane.tan_minimax@1.0.0").unwrap();
        let c = AlgId::parse("fit.cylinder.mc@1.0.0").unwrap();
        let s = Simulators::from_association(&[&p, &c]).unwrap();
        assert_eq!(s.plane(), Some(&p));
        assert_eq!(s.cylinder(), Some(&c));
        let s = Simulators::from_association(&[&c]).unwrap();
        assert!(s.plane().is_none());
        let e = |algs: &[&AlgId]| Simulators::from_association(algs).unwrap_err().to_string();
        assert_eq!(e(&[]), "unsupported_simulator{none}");
        assert_eq!(e(&[&c, &c]), "unsupported_simulator{fit.cylinder.mc@1.0.0}");
        let l1 = AlgId::parse("fit.plane.tan_l1@1.0.0").unwrap();
        assert_eq!(e(&[&p, &l1]), "unsupported_simulator{fit.plane.tan_l1@1.0.0}");
        let ls = AlgId::parse("fit.cylinder.ls@1.0.0").unwrap();
        assert_eq!(e(&[&p, &ls]), "unsupported_simulator{fit.cylinder.ls@1.0.0}");
        assert_eq!(CylinderSide::parse("internal"), Some(CylinderSide::Internal));
        assert_eq!(CylinderSide::parse("bore"), None);
    }
}
