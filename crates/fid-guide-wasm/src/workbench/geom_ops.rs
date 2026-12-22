//! Wave 4 8-Primitive Fitting, Outlier Filtering & Impact Disclosure,
//! Geometric Constructions, Multi-Method Alignment, and NURBS Freeform Profile ops:
//! - `workbench.primitive_fit`: 8 exact `fid-fit` primitives (LSQ + MZ/MIC/MCC) + residual CSV
//! - `workbench.filter_points`: `fid-filter` N-Sigma vs Robust MAD vs Robust Qn + `ExclusionRecord`
//! - `workbench.construct_geom`: `fid-construct` intersections, mid-plane, projection & relations
//! - `workbench.align_methods`: `fid-align-solve` 3-2-1 vs Kabsch Point-Pairs vs RPS Vector Points
//! - `workbench.nurbs_eval`: `fid-geo-nurbs` B-spline/NURBS evaluation, curvature comb & `invert_curve`

use std::collections::BTreeMap;
use std::fmt::Write as _;

use fid_align_solve::pairs::{point_pairs_rigid, PAIRS_ALGORITHM_ID};
use fid_align_solve::rps321::{solve_321_three_points, Rps321Tolerances, SignedAxis, RPS321_ALGORITHM_ID};
use fid_align_solve::rps_vector::{
    solve_vector_points, HitProvider, SourceRef as RpsSourceRef, VectorParams, VectorPoint,
};
use fid_canon::CValue;
use fid_construct::contract::{
    run as construct_run, ConstructParams, Construction, ElementGeom, ElementId, Inputs as ConstructInputs,
};
use fid_construct::ops_intlin::{IntersectLinePlane, IntersectPlane3, IntersectPlanePlane};
use fid_construct::ops_mid::SymmetryPlanes;
use fid_construct::ops_proj::ProjectPointPlane;
use fid_construct::rel::{toward_params, Relate, RelationRow};
use fid_filter::disclose::{ExclusionRecord, FitSnapshot};
use fid_filter::policy::{apply as filter_apply, OutlierPolicy, PolicyMethod, PolicySpec, ScaleEstimator, Side};
use fid_filter::stat::{NSigma, RobustScale};
use fid_fit::contract::{Fit, FitParams, FitResult, FittedFeature, Method, PointsView, Primitive};
use fid_fit::ls_cone::{fit_cone, ConeOptions};
use fid_fit::ls_cyl::fit_cylinder;
use fid_fit::ls_ell::{fit_ellipse, EllipseOptions};
use fid_fit::ls_lin::{Line3Ls, PlaneLs};
use fid_fit::ls_rnd::{self, Circle2Ls, Circle3Ls, SphereLs};
use fid_fit::mcc_cyl::fit_mcc_cylinder;
use fid_fit::mic_cirsph::{fit_mic_circle2d, fit_mic_sphere, MicParams};
use fid_fit::mz_circ::{fit_mz_circle2, MzCircle2Params};
use fid_fit::mz_cyl::fit_mz_cylinder;
use fid_fit::mz_flat::fit_mz_plane;
use fid_fit::mz_line3::{fit_mz_line3, MzLine3Params};
use fid_geo_frame::{Matrix3, Rigid};
use fid_geo_nurbs::{invert_curve, Curve, NurbsCurve, NurbsCurveParts};
use fid_num::{f as num_f, red};

use crate::json_helpers::{c_bool, c_f64, c_str, c_usize, opt_f64, opt_str, opt_u64};
use crate::LabError;

const MAX_PRIMITIVE_PTS: usize = 512;

fn d0_sin(x: f64) -> Result<f64, LabError> {
    num_f::sin(x).map_err(|e| LabError::new("num_error", e.to_string()))
}
fn d0_cos(x: f64) -> Result<f64, LabError> {
    num_f::cos(x).map_err(|e| LabError::new("num_error", e.to_string()))
}
fn d0_sqrt(x: f64) -> Result<f64, LabError> {
    num_f::sqrt(x).map_err(|e| LabError::new("num_error", e.to_string()))
}
fn d0_acos(x: f64) -> Result<f64, LabError> {
    let clamped = num_f::total_clamp(x, -1.0, 1.0).map_err(|e| LabError::new("num_error", e.to_string()))?;
    num_f::acos(clamped).map_err(|e| LabError::new("num_error", e.to_string()))
}
fn d0_max(a: f64, b: f64) -> Result<f64, LabError> {
    num_f::total_max(a, b).map_err(|e| LabError::new("num_error", e.to_string()))
}
fn d0_min(a: f64, b: f64) -> Result<f64, LabError> {
    num_f::total_min(a, b).map_err(|e| LabError::new("num_error", e.to_string()))
}

fn c_pt3(p: [f64; 3]) -> Result<CValue, LabError> {
    Ok(CValue::Arr(vec![c_f64(p[0])?, c_f64(p[1])?, c_f64(p[2])?]))
}

fn c_pt2(p: [f64; 2]) -> Result<CValue, LabError> {
    Ok(CValue::Arr(vec![c_f64(p[0])?, c_f64(p[1])?]))
}

fn elem_id(n: u8) -> Result<ElementId, LabError> {
    ElementId::parse(&format!("00000000-0000-7000-8000-0000000000{n:02}"))
        .map_err(|e| LabError::new("id_error", e.to_string()))
}

fn unit3(v: [f64; 3]) -> Result<[f64; 3], LabError> {
    let n = red::norm2(&v).map_err(|e| LabError::new("num_error", e.to_string()))?;
    if n <= 1e-12 {
        return Err(LabError::new("degenerate_vector", "cannot normalize near-zero vector"));
    }
    Ok([v[0] / n, v[1] / n, v[2] / n])
}

fn cross3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn ortho_basis(n: [f64; 3]) -> Result<([f64; 3], [f64; 3]), LabError> {
    let ref_v = if n[2].abs() < 0.9 { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] };
    let u = unit3(cross3(ref_v, n))?;
    let v = unit3(cross3(n, u))?;
    Ok((u, v))
}

fn rigid_identity() -> Result<Rigid, LabError> {
    Rigid::new([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], [0.0, 0.0, 0.0])
        .map_err(|e| LabError::new("rigid_error", e.to_string()))
}

fn rigid_apply(r: &Rigid, p: [f64; 3]) -> [f64; 3] {
    let m = r.r();
    let t = r.t();
    [
        m[0][0] * p[0] + m[0][1] * p[1] + m[0][2] * p[2] + t[0],
        m[1][0] * p[0] + m[1][1] * p[1] + m[1][2] * p[2] + t[1],
        m[2][0] * p[0] + m[2][1] * p[1] + m[2][2] * p[2] + t[2],
    ]
}

fn rot_xyz_deg(rx_deg: f64, ry_deg: f64, rz_deg: f64) -> Result<Matrix3, LabError> {
    let k = core::f64::consts::PI / 180.0;
    let (cx, sx) = (d0_cos(rx_deg * k)?, d0_sin(rx_deg * k)?);
    let (cy, sy) = (d0_cos(ry_deg * k)?, d0_sin(ry_deg * k)?);
    let (cz, sz) = (d0_cos(rz_deg * k)?, d0_sin(rz_deg * k)?);
    Ok([
        [cz * cy, cz * sy * sx - sz * cx, cz * sy * cx + sz * sx],
        [sz * cy, sz * sy * sx + cz * cx, sz * sy * cx - cz * sx],
        [-sy, cy * sx, cy * cx],
    ])
}

fn rot_angle_deg(m: Matrix3) -> Result<f64, LabError> {
    let tr = m[0][0] + m[1][1] + m[2][2];
    let rad = d0_acos(0.5 * (tr - 1.0))?;
    Ok(rad * (180.0 / core::f64::consts::PI))
}

// ============================================================================
// 1. workbench.primitive_fit (8 Exact Primitives: LSQ + MZ / MIC / MCC)
// ============================================================================

/// Parses optional user `points` (2D or 3D in mm) into flat 3D XYZ metres (`z = 0.0` for 2D).
fn parse_custom_pts_xyz_m(params: &BTreeMap<String, CValue>, dim: usize) -> Result<Option<Vec<f64>>, LabError> {
    let Some(val) = params.get("points") else {
        return Ok(None);
    };
    let CValue::Arr(arr) = val else {
        return Err(LabError::new("invalid_param", "`points` must be an array of coordinate arrays"));
    };
    if arr.len() < 4 || arr.len() > MAX_PRIMITIVE_PTS {
        return Err(LabError::new("invalid_param", format!("`points` must contain 4..={MAX_PRIMITIVE_PTS} points")));
    }
    let mut flat = Vec::with_capacity(arr.len() * 3);
    for item in arr {
        let CValue::Arr(row) = item else {
            return Err(LabError::new("invalid_param", "each point must be a numeric array"));
        };
        if row.len() != dim {
            return Err(LabError::new("invalid_param", format!("each point must have exactly {dim} coordinates")));
        }
        for c in row {
            match c {
                CValue::Num(v) if v.is_finite() && v.abs() <= 1e5 => flat.push(*v * 1e-3),
                _ => {
                    return Err(LabError::new("invalid_param", "coordinates must be finite numbers in [-1e5, 1e5] mm"))
                }
            }
        }
        if dim == 2 {
            flat.push(0.0);
        }
    }
    Ok(Some(flat))
}

fn synth_primitive_xyz_m(prim: &str, form_um: f64, noise_um: f64) -> Result<Vec<f64>, LabError> {
    let f_m = form_um * 1e-6;
    let n_m = noise_um * 1e-6;
    let mut out = Vec::new();
    match prim {
        "line3" => {
            let dir = unit3([0.85, 0.42, 0.31])?;
            let (u, v) = ortho_basis(dir)?;
            for i in 0..32 {
                let s = -0.040 + (i as f64) * (0.080 / 31.0);
                let phase = (i as f64) * 0.65;
                let bow = f_m * d0_sin(core::f64::consts::PI * (s + 0.040) / 0.080)?;
                let jit = n_m * d0_cos(phase * 3.1 + 0.4)?;
                out.push(0.010 + s * dir[0] + bow * u[0] + jit * v[0]);
                out.push(-0.005 + s * dir[1] + bow * u[1] + jit * v[1]);
                out.push(0.015 + s * dir[2] + bow * u[2] + jit * v[2]);
            }
        }
        "plane" => {
            let n = unit3([0.08, -0.05, 0.995])?;
            let (u, v) = ortho_basis(n)?;
            for ix in 0..6 {
                for iy in 0..6 {
                    let x = -0.030 + (ix as f64) * 0.012;
                    let y = -0.030 + (iy as f64) * 0.012;
                    let warp = f_m * ((x / 0.030) * (x / 0.030) - (y / 0.030) * (y / 0.030));
                    let jit = n_m * d0_sin((ix * 7 + iy * 13) as f64 * 1.1)?;
                    let h = warp + jit;
                    out.push(x * u[0] + y * v[0] + h * n[0]);
                    out.push(x * u[1] + y * v[1] + h * n[1]);
                    out.push(0.012 + x * u[2] + y * v[2] + h * n[2]);
                }
            }
        }
        "circle2" => {
            let r0 = 0.0125;
            for i in 0..36 {
                let a = (i as f64) * (core::f64::consts::TAU / 36.0);
                let r = r0 + f_m * d0_cos(3.0 * a + 0.3)? + n_m * d0_sin(7.0 * a)?;
                out.push(0.004 + r * d0_cos(a)?);
                out.push(-0.003 + r * d0_sin(a)?);
                out.push(0.0);
            }
        }
        "circle3" => {
            let n = unit3([0.25, -0.35, 0.90])?;
            let (u, v) = ortho_basis(n)?;
            let r0 = 0.018;
            for i in 0..36 {
                let a = (i as f64) * (core::f64::consts::TAU / 36.0);
                let r = r0 + f_m * d0_cos(2.0 * a)? + n_m * d0_sin(5.0 * a)?;
                let z = 0.35 * f_m * d0_sin(3.0 * a)?;
                let (ca, sa) = (d0_cos(a)?, d0_sin(a)?);
                out.push(0.005 + r * (ca * u[0] + sa * v[0]) + z * n[0]);
                out.push(-0.004 + r * (ca * u[1] + sa * v[1]) + z * n[1]);
                out.push(0.010 + r * (ca * u[2] + sa * v[2]) + z * n[2]);
            }
        }
        "sphere" => {
            let r0 = 0.010;
            for lat in 0..6 {
                let phi = -0.95 + (lat as f64) * (1.90 / 5.0);
                let (cp, sp) = (d0_cos(phi)?, d0_sin(phi)?);
                for lon in 0..7 {
                    let th = (lon as f64) * (core::f64::consts::TAU / 7.0) + (lat as f64) * 0.25;
                    let r = r0 + f_m * d0_cos(2.0 * phi)? * d0_sin(3.0 * th)? + n_m * d0_cos(5.0 * th + phi)?;
                    out.push(0.002 + r * cp * d0_cos(th)?);
                    out.push(-0.001 + r * cp * d0_sin(th)?);
                    out.push(0.012 + r * sp);
                }
            }
        }
        "cylinder" => {
            let axis = unit3([0.04, -0.03, 0.998])?;
            let (u, v) = ortho_basis(axis)?;
            let r0 = 0.012;
            for ring in 0..4 {
                let z = -0.020 + (ring as f64) * (0.040 / 3.0);
                for k in 0..12 {
                    let a = (k as f64) * (core::f64::consts::TAU / 12.0);
                    let lobe = f_m * d0_cos(3.0 * a)? + 0.5 * f_m * d0_cos(core::f64::consts::PI * z / 0.040)?;
                    let r = r0 + lobe + n_m * d0_sin((ring * 11 + k * 5) as f64)?;
                    let (ca, sa) = (d0_cos(a)?, d0_sin(a)?);
                    out.push(z * axis[0] + r * (ca * u[0] + sa * v[0]));
                    out.push(z * axis[1] + r * (ca * u[1] + sa * v[1]));
                    out.push(0.020 + z * axis[2] + r * (ca * u[2] + sa * v[2]));
                }
            }
        }
        "cone" => {
            let axis = unit3([0.05, 0.03, 0.998])?;
            let (u, v) = ortho_basis(axis)?;
            let half_angle = 18.0 * (core::f64::consts::PI / 180.0);
            let tan_a = d0_sin(half_angle)? / d0_cos(half_angle)?;
            for ring in 0..4 {
                let s = 0.028 + (ring as f64) * 0.012;
                let r_nom = s * tan_a;
                for k in 0..12 {
                    let a = (k as f64) * (core::f64::consts::TAU / 12.0);
                    let r = r_nom + f_m * d0_cos(2.0 * a)? + n_m * d0_sin((ring * 9 + k * 7) as f64)?;
                    let (ca, sa) = (d0_cos(a)?, d0_sin(a)?);
                    out.push(s * axis[0] + r * (ca * u[0] + sa * v[0]));
                    out.push(s * axis[1] + r * (ca * u[1] + sa * v[1]));
                    out.push(s * axis[2] + r * (ca * u[2] + sa * v[2]));
                }
            }
        }
        "ellipse" => {
            let a0 = 0.016;
            let b0 = 0.011;
            let phi = 28.0 * (core::f64::consts::PI / 180.0);
            let (cp, sp) = (d0_cos(phi)?, d0_sin(phi)?);
            for i in 0..36 {
                let t = (i as f64) * (core::f64::consts::TAU / 36.0);
                let dr = f_m * d0_cos(3.0 * t)? + n_m * d0_sin(7.0 * t)?;
                let xl = (a0 + dr) * d0_cos(t)?;
                let yl = (b0 + dr) * d0_sin(t)?;
                out.push(0.003 + xl * cp - yl * sp);
                out.push(-0.002 + xl * sp + yl * cp);
                out.push(0.0);
            }
        }
        other => {
            return Err(LabError::new(
                "invalid_param",
                format!("unknown primitive `{other}` (use line3, plane, circle2, circle3, sphere, cylinder, cone, or ellipse)"),
            ));
        }
    }
    Ok(out)
}

/// Evaluates any of 8 exact `fid-fit` primitives (`line3`, `plane`, `circle2`, `circle3`,
/// `sphere`, `cylinder`, `cone`, `ellipse`) with Gaussian LSQ + exact Minimum-Zone / Envelope
/// companion solvers where defined, returning fitted parameters, signed residuals, 3D wireframe
/// geometry, and downloadable CSV.
pub fn primitive_fit(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let prim = opt_str(params, "primitive")?.unwrap_or("cone");
    let form_um = opt_f64(params, "form_error_um")?.unwrap_or(18.0);
    let noise_um = opt_f64(params, "noise_um")?.unwrap_or(3.0);

    if !(0.0..=500.0).contains(&form_um) || !(0.0..=200.0).contains(&noise_um) {
        return Err(LabError::new("param_out_of_range", "form_error_um in [0, 500], noise_um in [0, 200]"));
    }

    let dim = match prim {
        "circle2" | "ellipse" => 2usize,
        "line3" | "plane" | "circle3" | "sphere" | "cylinder" | "cone" => 3usize,
        other => {
            return Err(LabError::new(
                "invalid_param",
                format!("unknown primitive `{other}` (use line3, plane, circle2, circle3, sphere, cylinder, cone, or ellipse)"),
            ));
        }
    };

    let xyz_m = match parse_custom_pts_xyz_m(params, dim)? {
        Some(v) => v,
        None => synth_primitive_xyz_m(prim, form_um, noise_um)?,
    };
    let n_pts = xyz_m.len() / 3;
    let pv = PointsView::new(&xyz_m, None).map_err(|e| LabError::new("points_error", e.to_string()))?;
    let fp_lsq = FitParams::new(Method::LeastSquares);
    let fp_mz = FitParams::new(Method::MinimumZone);
    let fp_mic = FitParams::new(Method::MaximumInscribed);
    let fp_mcc = FitParams::new(Method::MinimumCircumscribed);

    let mut summary_kv: Vec<(String, String)> = Vec::new();
    let mut alt_method: Option<(&str, f64, &str, String)> = None;
    let mut wire_edges: Vec<[[f64; 3]; 2]> = Vec::new();

    let lsq_res: FitResult = match prim {
        "line3" => {
            let r = Line3Ls.fit(&pv, &fp_lsq, None).map_err(|e| LabError::new("fit_error", e.to_string()))?;
            if let Ok(mz) = fit_mz_line3(&pv, &fp_mz, &MzLine3Params::default()) {
                alt_method = Some((
                    "Minimum-Zone 3D Straightness (fit_mz_line3)",
                    mz.diameter * 1e6,
                    "\u{00b5}m",
                    format!("exact lower bound {:.3} \u{00b5}m", mz.lower_bound * 1e6),
                ));
            }
            if let FittedFeature::Line3 { p, d } = r.feature {
                summary_kv
                    .push(("Origin (mm)".into(), format!("({:.3}, {:.3}, {:.3})", p[0] * 1e3, p[1] * 1e3, p[2] * 1e3)));
                summary_kv.push(("Axis Direction".into(), format!("({:.4}, {:.4}, {:.4})", d[0], d[1], d[2])));
                let a = [(p[0] - 0.045 * d[0]) * 1e3, (p[1] - 0.045 * d[1]) * 1e3, (p[2] - 0.045 * d[2]) * 1e3];
                let b = [(p[0] + 0.045 * d[0]) * 1e3, (p[1] + 0.045 * d[1]) * 1e3, (p[2] + 0.045 * d[2]) * 1e3];
                wire_edges.push([a, b]);
            }
            r
        }
        "plane" => {
            let r = PlaneLs.fit(&pv, &fp_lsq, None).map_err(|e| LabError::new("fit_error", e.to_string()))?;
            if let Ok(mz) = fit_mz_plane(&pv, &fp_mz, None) {
                alt_method = Some((
                    "Minimum-Zone Flatness (fit_mz_plane)",
                    mz.width * 1e6,
                    "\u{00b5}m",
                    "exact Chebyshev flatness".into(),
                ));
            }
            if let FittedFeature::Plane { p, n } = r.feature {
                summary_kv.push((
                    "Plane Point (mm)".into(),
                    format!("({:.3}, {:.3}, {:.3})", p[0] * 1e3, p[1] * 1e3, p[2] * 1e3),
                ));
                summary_kv.push(("Unit Normal".into(), format!("({:.4}, {:.4}, {:.4})", n[0], n[1], n[2])));
                let (u, v) = ortho_basis(n)?;
                let s = 0.034;
                let c = [
                    [
                        (p[0] - s * u[0] - s * v[0]) * 1e3,
                        (p[1] - s * u[1] - s * v[1]) * 1e3,
                        (p[2] - s * u[2] - s * v[2]) * 1e3,
                    ],
                    [
                        (p[0] + s * u[0] - s * v[0]) * 1e3,
                        (p[1] + s * u[1] - s * v[1]) * 1e3,
                        (p[2] + s * u[2] - s * v[2]) * 1e3,
                    ],
                    [
                        (p[0] + s * u[0] + s * v[0]) * 1e3,
                        (p[1] + s * u[1] + s * v[1]) * 1e3,
                        (p[2] + s * u[2] + s * v[2]) * 1e3,
                    ],
                    [
                        (p[0] - s * u[0] + s * v[0]) * 1e3,
                        (p[1] - s * u[1] + s * v[1]) * 1e3,
                        (p[2] - s * u[2] + s * v[2]) * 1e3,
                    ],
                ];
                for i in 0..4 {
                    wire_edges.push([c[i], c[(i + 1) % 4]]);
                }
            }
            r
        }
        "circle2" => {
            let r = Circle2Ls
                .fit(&pv, &ls_rnd::default_params(), None)
                .map_err(|e| LabError::new("fit_error", e.to_string()))?;
            let mz_opt = fit_mz_circle2(&pv, &fp_mz, &MzCircle2Params::default(), Some(0)).ok();
            let mic_opt = fit_mic_circle2d(&pv, &fp_mic, &MicParams::new(0.25, 1e-10), Some(0)).ok();
            if let Some(mz) = mz_opt {
                let detail = match mic_opt {
                    Some(m) => {
                        if let FittedFeature::Circle2 { r: rm, .. } = m.feature {
                            format!("MIC \u{2300}{:.4} mm (exact)", rm * 2.0 * 1e3)
                        } else {
                            "exact Voronoi/MZ roundness".into()
                        }
                    }
                    None => "exact Voronoi/MZ roundness".into(),
                };
                alt_method = Some(("Minimum-Zone Roundness (fit_mz_circle2)", mz.width * 1e6, "\u{00b5}m", detail));
            }
            if let FittedFeature::Circle2 { c, r: rad } = r.feature {
                summary_kv.push(("Center XY (mm)".into(), format!("({:.4}, {:.4})", c[0] * 1e3, c[1] * 1e3)));
                summary_kv.push(("Diameter (LSQ)".into(), format!("\u{2300}{:.4} mm", rad * 2.0 * 1e3)));
                let segs = 36usize;
                for i in 0..segs {
                    let a0 = (i as f64) * (core::f64::consts::TAU / segs as f64);
                    let a1 = ((i + 1) as f64) * (core::f64::consts::TAU / segs as f64);
                    wire_edges.push([
                        [(c[0] + rad * d0_cos(a0)?) * 1e3, (c[1] + rad * d0_sin(a0)?) * 1e3, 0.0],
                        [(c[0] + rad * d0_cos(a1)?) * 1e3, (c[1] + rad * d0_sin(a1)?) * 1e3, 0.0],
                    ]);
                }
            }
            r
        }
        "circle3" => {
            let r = Circle3Ls
                .fit(&pv, &ls_rnd::default_params(), None)
                .map_err(|e| LabError::new("fit_error", e.to_string()))?;
            if let FittedFeature::Circle3 { c, n, r: rad } = r.feature {
                summary_kv
                    .push(("Center (mm)".into(), format!("({:.3}, {:.3}, {:.3})", c[0] * 1e3, c[1] * 1e3, c[2] * 1e3)));
                summary_kv.push(("Plane Normal".into(), format!("({:.4}, {:.4}, {:.4})", n[0], n[1], n[2])));
                summary_kv.push(("Diameter (LSQ)".into(), format!("\u{2300}{:.4} mm", rad * 2.0 * 1e3)));
                let (u, v) = ortho_basis(n)?;
                let segs = 36usize;
                for i in 0..segs {
                    let a0 = (i as f64) * (core::f64::consts::TAU / segs as f64);
                    let a1 = ((i + 1) as f64) * (core::f64::consts::TAU / segs as f64);
                    let (c0, s0, c1, s1) = (d0_cos(a0)?, d0_sin(a0)?, d0_cos(a1)?, d0_sin(a1)?);
                    wire_edges.push([
                        [
                            (c[0] + rad * (c0 * u[0] + s0 * v[0])) * 1e3,
                            (c[1] + rad * (c0 * u[1] + s0 * v[1])) * 1e3,
                            (c[2] + rad * (c0 * u[2] + s0 * v[2])) * 1e3,
                        ],
                        [
                            (c[0] + rad * (c1 * u[0] + s1 * v[0])) * 1e3,
                            (c[1] + rad * (c1 * u[1] + s1 * v[1])) * 1e3,
                            (c[2] + rad * (c1 * u[2] + s1 * v[2])) * 1e3,
                        ],
                    ]);
                }
            }
            r
        }
        "sphere" => {
            let r = SphereLs
                .fit(&pv, &ls_rnd::default_params(), None)
                .map_err(|e| LabError::new("fit_error", e.to_string()))?;
            if let Ok(mic) = fit_mic_sphere(&pv, &fp_mic, &MicParams::new(0.25, 1e-10), Some(0)) {
                if let FittedFeature::Sphere { r: rm, .. } = mic.feature {
                    alt_method = Some((
                        "Max Inscribed Sphere (fit_mic_sphere)",
                        rm * 2.0 * 1e3,
                        "mm",
                        "exact inscribed diameter".into(),
                    ));
                }
            }
            if let FittedFeature::Sphere { c, r: rad } = r.feature {
                summary_kv
                    .push(("Center (mm)".into(), format!("({:.4}, {:.4}, {:.4})", c[0] * 1e3, c[1] * 1e3, c[2] * 1e3)));
                summary_kv.push(("Diameter (LSQ)".into(), format!("\u{2300}{:.4} mm", rad * 2.0 * 1e3)));
                let segs = 24usize;
                for plane in 0..3 {
                    for i in 0..segs {
                        let a0 = (i as f64) * (core::f64::consts::TAU / segs as f64);
                        let a1 = ((i + 1) as f64) * (core::f64::consts::TAU / segs as f64);
                        let (c0, s0, c1, s1) = (d0_cos(a0)?, d0_sin(a0)?, d0_cos(a1)?, d0_sin(a1)?);
                        let (p0, p1) = match plane {
                            0 => ([c[0] + rad * c0, c[1] + rad * s0, c[2]], [c[0] + rad * c1, c[1] + rad * s1, c[2]]),
                            1 => ([c[0] + rad * c0, c[1], c[2] + rad * s0], [c[0] + rad * c1, c[1], c[2] + rad * s1]),
                            _ => ([c[0], c[1] + rad * c0, c[2] + rad * s0], [c[0], c[1] + rad * c1, c[2] + rad * s1]),
                        };
                        wire_edges
                            .push([[p0[0] * 1e3, p0[1] * 1e3, p0[2] * 1e3], [p1[0] * 1e3, p1[1] * 1e3, p1[2] * 1e3]]);
                    }
                }
            }
            r
        }
        "cylinder" => {
            let r =
                fit_cylinder(&pv, &fp_lsq, Some(2026)).map_err(|e| LabError::new("fit_error", e.to_string()))?.result;
            let mz_opt = fit_mz_cylinder(&pv, &fp_mz, Some(2026), None).ok();
            let mcc_opt = fit_mcc_cylinder(&pv, &fp_mcc, Some(2026)).ok();
            if let Some(mz) = mz_opt {
                let detail = match mcc_opt {
                    Some(m) => {
                        if let FittedFeature::Cylinder { r: rm, .. } = m.feature {
                            format!("MCC \u{2300}{:.4} mm (exact)", rm * 2.0 * 1e3)
                        } else {
                            "exact MZ cylindricity".into()
                        }
                    }
                    None => "exact MZ cylindricity".into(),
                };
                alt_method = Some(("Minimum-Zone Cylindricity (fit_mz_cylinder)", mz.width * 1e6, "\u{00b5}m", detail));
            }
            if let FittedFeature::Cylinder { p, d, r: rad } = r.feature {
                summary_kv.push((
                    "Axis Point (mm)".into(),
                    format!("({:.3}, {:.3}, {:.3})", p[0] * 1e3, p[1] * 1e3, p[2] * 1e3),
                ));
                summary_kv.push(("Axis Vector".into(), format!("({:.4}, {:.4}, {:.4})", d[0], d[1], d[2])));
                summary_kv.push(("Diameter (LSQ)".into(), format!("\u{2300}{:.4} mm", rad * 2.0 * 1e3)));
                let (u, v) = ortho_basis(d)?;
                let segs = 24usize;
                for &z_off in &[-0.020, 0.020] {
                    for i in 0..segs {
                        let a0 = (i as f64) * (core::f64::consts::TAU / segs as f64);
                        let a1 = ((i + 1) as f64) * (core::f64::consts::TAU / segs as f64);
                        let (c0, s0, c1, s1) = (d0_cos(a0)?, d0_sin(a0)?, d0_cos(a1)?, d0_sin(a1)?);
                        let pt = |ca: f64, sa: f64| {
                            [
                                (p[0] + z_off * d[0] + rad * (ca * u[0] + sa * v[0])) * 1e3,
                                (p[1] + z_off * d[1] + rad * (ca * u[1] + sa * v[1])) * 1e3,
                                (p[2] + z_off * d[2] + rad * (ca * u[2] + sa * v[2])) * 1e3,
                            ]
                        };
                        wire_edges.push([pt(c0, s0), pt(c1, s1)]);
                    }
                }
            }
            r
        }
        "cone" => {
            let cf = fit_cone(&pv, &fp_lsq, &ConeOptions::default(), Some(2026))
                .map_err(|e| LabError::new("fit_error", e.to_string()))?;
            let r = cf.result;
            if let FittedFeature::Cone { apex, d, half_angle } = r.feature {
                let deg = half_angle * (180.0 / core::f64::consts::PI);
                summary_kv.push((
                    "Apex (mm)".into(),
                    format!("({:.3}, {:.3}, {:.3})", apex[0] * 1e3, apex[1] * 1e3, apex[2] * 1e3),
                ));
                summary_kv.push(("Axis Vector".into(), format!("({:.4}, {:.4}, {:.4})", d[0], d[1], d[2])));
                summary_kv
                    .push(("Included Angle".into(), format!("{:.4}\u{00b0} (half {:.4}\u{00b0})", deg * 2.0, deg)));
                let (u, v) = ortho_basis(d)?;
                let tan_a = d0_sin(half_angle)? / d0_cos(half_angle)?;
                let segs = 24usize;
                for &s in &[0.026, 0.066] {
                    let rad = s * tan_a;
                    for i in 0..segs {
                        let a0 = (i as f64) * (core::f64::consts::TAU / segs as f64);
                        let a1 = ((i + 1) as f64) * (core::f64::consts::TAU / segs as f64);
                        let (c0, s0, c1, s1) = (d0_cos(a0)?, d0_sin(a0)?, d0_cos(a1)?, d0_sin(a1)?);
                        let pt = |ca: f64, sa: f64| {
                            [
                                (apex[0] + s * d[0] + rad * (ca * u[0] + sa * v[0])) * 1e3,
                                (apex[1] + s * d[1] + rad * (ca * u[1] + sa * v[1])) * 1e3,
                                (apex[2] + s * d[2] + rad * (ca * u[2] + sa * v[2])) * 1e3,
                            ]
                        };
                        wire_edges.push([pt(c0, s0), pt(c1, s1)]);
                    }
                }
            }
            r
        }
        "ellipse" => {
            let ef = fit_ellipse(&pv, &fp_lsq, &EllipseOptions::default())
                .map_err(|e| LabError::new("fit_error", e.to_string()))?;
            let ell = ef.ellipse();
            let c = ell.centre();
            let a = ell.a();
            let b = ell.b();
            let ang = ell.angle();
            summary_kv.push(("Center XY (mm)".into(), format!("({:.4}, {:.4})", c[0] * 1e3, c[1] * 1e3)));
            summary_kv.push(("Semi-Axes a / b".into(), format!("{:.4} / {:.4} mm", a * 1e3, b * 1e3)));
            summary_kv
                .push(("Major Axis Angle".into(), format!("{:.3}\u{00b0}", ang * (180.0 / core::f64::consts::PI))));
            let (cp, sp) = (d0_cos(ang)?, d0_sin(ang)?);
            let segs = 36usize;
            for i in 0..segs {
                let t0 = (i as f64) * (core::f64::consts::TAU / segs as f64);
                let t1 = ((i + 1) as f64) * (core::f64::consts::TAU / segs as f64);
                let pt = |t: f64| -> Result<[f64; 3], LabError> {
                    let xl = a * d0_cos(t)?;
                    let yl = b * d0_sin(t)?;
                    Ok([(c[0] + xl * cp - yl * sp) * 1e3, (c[1] + xl * sp + yl * cp) * 1e3, 0.0])
                };
                wire_edges.push([pt(t0)?, pt(t1)?]);
            }
            ef.into_result()
        }
        _ => return Err(LabError::new("invalid_param", "unsupported primitive")),
    };

    let lsq_form_um =
        if prim == "line3" { lsq_res.stats.max * 2.0 * 1e6 } else { (lsq_res.stats.max - lsq_res.stats.min) * 1e6 };
    let lsq_rms_um = lsq_res.stats.rms * 1e6;

    let mut pts3_json = Vec::with_capacity(n_pts);
    let mut res_um_json = Vec::with_capacity(n_pts);
    let mut csv = String::from("index,x_mm,y_mm,z_mm,residual_um\n");
    for i in 0..n_pts {
        let (x, y, z) = (xyz_m[3 * i] * 1e3, xyz_m[3 * i + 1] * 1e3, xyz_m[3 * i + 2] * 1e3);
        let r_um = lsq_res.residuals.get(i).copied().unwrap_or(0.0) * 1e6;
        pts3_json.push(c_pt3([x, y, z])?);
        res_um_json.push(c_f64(r_um)?);
        let _ = writeln!(csv, "{},{:.5},{:.5},{:.5},{:.4}", i + 1, x, y, z, r_um);
    }

    let mut wire_json = Vec::with_capacity(wire_edges.len());
    for [a, b] in wire_edges {
        wire_json.push(CValue::Arr(vec![c_pt3(a)?, c_pt3(b)?]));
    }
    let mut kv_json = Vec::with_capacity(summary_kv.len());
    for (k, v) in summary_kv {
        let mut o = BTreeMap::new();
        o.insert("k".to_string(), c_str(k));
        o.insert("v".to_string(), c_str(v));
        kv_json.push(CValue::Obj(o));
    }

    let mut out = BTreeMap::new();
    out.insert("primitive".to_string(), c_str(prim));
    out.insert("point_count".to_string(), c_usize(n_pts)?);
    out.insert("lsq_algorithm".to_string(), c_str(lsq_res.algorithm.to_string()));
    out.insert("lsq_rms_um".to_string(), c_f64(lsq_rms_um)?);
    out.insert("lsq_form_um".to_string(), c_f64(lsq_form_um)?);
    out.insert("lsq_min_um".to_string(), c_f64(lsq_res.stats.min * 1e6)?);
    out.insert("lsq_max_um".to_string(), c_f64(lsq_res.stats.max * 1e6)?);
    if let Some((name, val, unit, detail)) = alt_method {
        let mut ao = BTreeMap::new();
        ao.insert("label".to_string(), c_str(name));
        ao.insert("value".to_string(), c_f64(val)?);
        ao.insert("unit".to_string(), c_str(unit));
        ao.insert("detail".to_string(), c_str(detail));
        out.insert("companion_solver".to_string(), CValue::Obj(ao));
    }
    out.insert("summary".to_string(), CValue::Arr(kv_json));
    out.insert("points_mm".to_string(), CValue::Arr(pts3_json));
    out.insert("residuals_um".to_string(), CValue::Arr(res_um_json));
    out.insert("wire_edges_mm".to_string(), CValue::Arr(wire_json));
    out.insert("csv".to_string(), c_str(csv));
    Ok(CValue::Obj(out))
}

// ============================================================================
// 2. workbench.filter_points (fid-filter N-Sigma vs MAD vs Qn + ExclusionRecord)
// ============================================================================

/// Runs `fid-filter::stat::{NSigma, RobustScale(Mad), RobustScale(Qn)}` side by side on a
/// contaminated CMM circle or plane, refits the kept points, and produces real canonical
/// `fid-filter::disclose::ExclusionRecord` impact disclosures with SHA-256 mask digests.
pub fn filter_points(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let feature = opt_str(params, "feature")?.unwrap_or("circle2");
    let spike_count_u64 = opt_u64(params, "spike_count")?.unwrap_or(4);
    let spike_um = opt_f64(params, "spike_um")?.unwrap_or(140.0);
    let k_factor = opt_f64(params, "k")?.unwrap_or(2.5);

    if spike_count_u64 > 8 {
        return Err(LabError::new("param_out_of_range", "`spike_count` must be in 0..=8"));
    }
    let spike_count = spike_count_u64 as usize;
    if !(5.0..=500.0).contains(&spike_um) {
        return Err(LabError::new("param_out_of_range", "`spike_um` must be in [5, 500]"));
    }
    if !(1.5..=5.0).contains(&k_factor) {
        return Err(LabError::new("param_out_of_range", "`k` must be in [1.5, 5.0]"));
    }

    let n_pts = 36usize;
    let spike_indices: [usize; 8] = [3, 11, 17, 24, 29, 7, 21, 33];
    let planted: Vec<usize> = spike_indices.iter().take(spike_count).copied().collect();
    let fp = FitParams::new(Method::LeastSquares);

    let (prim_enum, xyz_m): (Primitive, Vec<f64>) = match feature {
        "circle2" => {
            let mut v = Vec::with_capacity(n_pts * 3);
            for i in 0..n_pts {
                let a = (i as f64) * (core::f64::consts::TAU / n_pts as f64);
                let base_err = 3.0e-6 * d0_cos(3.0 * a)? + 1.2e-6 * d0_sin(5.0 * a)?;
                let sp = if planted.contains(&i) {
                    let sign = if i % 2 == 0 { 1.0 } else { -1.0 };
                    sign * spike_um * 1e-6
                } else {
                    0.0
                };
                let r = 0.015 + base_err + sp;
                v.push(r * d0_cos(a)?);
                v.push(r * d0_sin(a)?);
                v.push(0.0);
            }
            (Primitive::Circle2, v)
        }
        "plane" => {
            let mut v = Vec::with_capacity(n_pts * 3);
            for i in 0..n_pts {
                let ix = i % 6;
                let iy = i / 6;
                let x = -0.025 + (ix as f64) * 0.010;
                let y = -0.025 + (iy as f64) * 0.010;
                let base_z = 2.5e-6 * d0_sin((ix * 3 + iy * 5) as f64)?;
                let sp = if planted.contains(&i) {
                    let sign = if i % 2 == 0 { 1.0 } else { -1.0 };
                    sign * spike_um * 1e-6
                } else {
                    0.0
                };
                v.push(x);
                v.push(y);
                v.push(base_z + sp);
            }
            (Primitive::Plane, v)
        }
        other => {
            return Err(LabError::new("invalid_param", format!("unknown feature `{other}` (use circle2 or plane)")));
        }
    };

    let pv_all = PointsView::new(&xyz_m, None).map_err(|e| LabError::new("points_error", e.to_string()))?;
    let fit_before = if feature == "circle2" {
        Circle2Ls
            .fit(&pv_all, &ls_rnd::default_params(), None)
            .map_err(|e| LabError::new("fit_error", e.to_string()))?
    } else {
        PlaneLs.fit(&pv_all, &fp, None).map_err(|e| LabError::new("fit_error", e.to_string()))?
    };
    let form_before_um = (fit_before.stats.max - fit_before.stats.min) * 1e6;
    let rms_before_um = fit_before.stats.rms * 1e6;

    let methods: [(&str, OutlierPolicy, Box<dyn PolicyMethod>); 3] = [
        (
            "Classical N-Sigma",
            OutlierPolicy::NSigma { k: k_factor, side: Side::Both },
            Box::new(NSigma::new(k_factor, Side::Both).map_err(|e| LabError::new("policy_error", e.to_string()))?),
        ),
        (
            "Robust MAD (1.4826 \u{00d7} med|d|)",
            OutlierPolicy::RobustScale { k: k_factor, scale: ScaleEstimator::Mad, side: Side::Both },
            Box::new(
                RobustScale::new(k_factor, ScaleEstimator::Mad, Side::Both)
                    .map_err(|e| LabError::new("policy_error", e.to_string()))?,
            ),
        ),
        (
            "Robust Qn (Rousseeuw-Croux)",
            OutlierPolicy::RobustScale { k: k_factor, scale: ScaleEstimator::Qn, side: Side::Both },
            Box::new(
                RobustScale::new(k_factor, ScaleEstimator::Qn, Side::Both)
                    .map_err(|e| LabError::new("policy_error", e.to_string()))?,
            ),
        ),
    ];

    let mut policy_rows = Vec::with_capacity(3);
    for (label, policy, method_box) in &methods {
        let spec = PolicySpec { policy: *policy, max_excluded_fraction: 0.40, target: prim_enum };
        let reduced =
            filter_apply(&spec, method_box.as_ref(), &pv_all, &fit_before.feature, &fit_before.residuals, None)
                .map_err(|e| LabError::new("filter_error", e.to_string()))?;

        let kept_pv = reduced.view().map_err(|e| LabError::new("filter_error", e.to_string()))?;
        let fit_after = if feature == "circle2" {
            Circle2Ls
                .fit(&kept_pv, &ls_rnd::default_params(), None)
                .map_err(|e| LabError::new("fit_error", e.to_string()))?
        } else {
            PlaneLs.fit(&kept_pv, &fp, None).map_err(|e| LabError::new("fit_error", e.to_string()))?
        };

        let impact: Option<(FitSnapshot, FitSnapshot)> = if reduced.is_reduced() {
            Some(((fit_before.feature.clone(), fit_before.stats), (fit_after.feature.clone(), fit_after.stats)))
        } else {
            None
        };
        let record = ExclusionRecord::from_exclusion(reduced.exclusion(), impact)
            .map_err(|e| LabError::new("disclose_error", e.to_string()))?;

        let excl_indices = record.excluded();
        let caught_planted = planted.iter().filter(|&&idx| excl_indices.contains(&(idx as u32))).count();
        let false_pos = excl_indices.iter().filter(|&&idx| !planted.contains(&(idx as usize))).count();
        let form_after_um = (fit_after.stats.max - fit_after.stats.min) * 1e6;
        let rms_after_um = fit_after.stats.rms * 1e6;

        let mut ro = BTreeMap::new();
        ro.insert("label".to_string(), c_str(*label));
        ro.insert("algorithm".to_string(), c_str(record.algorithm().to_string()));
        ro.insert("excluded_count".to_string(), c_usize(excl_indices.len())?);
        ro.insert("caught_planted".to_string(), c_usize(caught_planted)?);
        ro.insert("false_positives".to_string(), c_usize(false_pos)?);
        ro.insert("rms_after_um".to_string(), c_f64(rms_after_um)?);
        ro.insert("form_after_um".to_string(), c_f64(form_after_um)?);
        ro.insert("rms_delta_um".to_string(), c_f64(rms_after_um - rms_before_um)?);
        ro.insert("mask_digest".to_string(), c_str(record.digest().to_string()));
        ro.insert(
            "excluded_indices".to_string(),
            CValue::Arr(excl_indices.iter().map(|&u| c_usize(u as usize)).collect::<Result<Vec<_>, _>>()?),
        );
        policy_rows.push(CValue::Obj(ro));
    }

    let mut pt_rows = Vec::with_capacity(n_pts);
    for (i, &res_m) in fit_before.residuals.iter().enumerate().take(n_pts) {
        let mut po = BTreeMap::new();
        po.insert("index".to_string(), c_usize(i)?);
        po.insert("residual_before_um".to_string(), c_f64(res_m * 1e6)?);
        po.insert("is_planted_spike".to_string(), c_bool(planted.contains(&i)));
        pt_rows.push(CValue::Obj(po));
    }

    let mut out = BTreeMap::new();
    out.insert("feature".to_string(), c_str(feature));
    out.insert("point_count".to_string(), c_usize(n_pts)?);
    out.insert("planted_spikes".to_string(), c_usize(spike_count)?);
    out.insert("k".to_string(), c_f64(k_factor)?);
    out.insert("rms_before_um".to_string(), c_f64(rms_before_um)?);
    out.insert("form_before_um".to_string(), c_f64(form_before_um)?);
    out.insert("policies".to_string(), CValue::Arr(policy_rows));
    out.insert("points".to_string(), CValue::Arr(pt_rows));
    Ok(CValue::Obj(out))
}

// ============================================================================
// 3. workbench.construct_geom (fid-construct Intersections, Mid-Plane, Projection)
// ============================================================================

/// Evaluates real `fid-construct` operations (`plane_plane_int`, `line_plane_pierce`,
/// `three_planes_corner`, `mid_plane`, `project_point_plane`) with exact `DependencyDecl`,
/// canonical output SHA-256 digest, `Relate` angle/distance companion metric, and 3D wireframe
/// primitives for `OrbitCanvas`.
pub fn construct_geom(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let op_kind = opt_str(params, "kind")?.unwrap_or("plane_plane_int");
    let angle_deg = opt_f64(params, "angle_deg")?.unwrap_or(60.0);
    let offset_mm = opt_f64(params, "offset_mm")?.unwrap_or(18.0);

    if !(0.0..=179.0).contains(&angle_deg) {
        return Err(LabError::new("param_out_of_range", "`angle_deg` must be in [0, 179]"));
    }
    if !(-100.0..=100.0).contains(&offset_mm) {
        return Err(LabError::new("param_out_of_range", "`offset_mm` must be in [-100, 100]"));
    }

    let cparams = ConstructParams::new(1e-6, 1e-6).map_err(|e| LabError::new("construct_error", e.to_string()))?;
    let id1 = elem_id(1)?;
    let id2 = elem_id(2)?;
    let id3 = elem_id(3)?;

    let rad = angle_deg * (core::f64::consts::PI / 180.0);
    let (ca, sa) = (d0_cos(rad)?, d0_sin(rad)?);
    let off_m = offset_mm * 1e-3;

    let mut inputs_wire: Vec<[[f64; 3]; 2]> = Vec::new();
    let mut result_wire: Vec<[[f64; 3]; 2]> = Vec::new();
    let mut result_pts: Vec<[f64; 3]> = Vec::new();
    let mut kv: Vec<(String, String)> = Vec::new();
    let mut companion_metric = String::new();

    let add_plane_quad = |wires: &mut Vec<[[f64; 3]; 2]>, p: [f64; 3], n: [f64; 3]| -> Result<(), LabError> {
        let (u, v) = ortho_basis(n)?;
        let s = 0.032;
        let q = [
            [
                (p[0] - s * u[0] - s * v[0]) * 1e3,
                (p[1] - s * u[1] - s * v[1]) * 1e3,
                (p[2] - s * u[2] - s * v[2]) * 1e3,
            ],
            [
                (p[0] + s * u[0] - s * v[0]) * 1e3,
                (p[1] + s * u[1] - s * v[1]) * 1e3,
                (p[2] + s * u[2] - s * v[2]) * 1e3,
            ],
            [
                (p[0] + s * u[0] + s * v[0]) * 1e3,
                (p[1] + s * u[1] + s * v[1]) * 1e3,
                (p[2] + s * u[2] + s * v[2]) * 1e3,
            ],
            [
                (p[0] - s * u[0] + s * v[0]) * 1e3,
                (p[1] - s * u[1] + s * v[1]) * 1e3,
                (p[2] - s * u[2] + s * v[2]) * 1e3,
            ],
        ];
        for i in 0..4 {
            wires.push([q[i], q[(i + 1) % 4]]);
        }
        Ok(())
    };

    let eval_relate_scalar = |variant: &str, geoms: &[ElementGeom], rp: &ConstructParams| -> Option<f64> {
        let row = RelationRow::find(variant)?;
        let rel = Relate::new(row, id1, id2).ok()?;
        let rdecl = rel.declare(rp);
        let rinp = ConstructInputs::bind(&rdecl, geoms).ok()?;
        let (elem, _) = rel.evaluate_with_diagnostics(&rinp, rp).ok()?;
        elem.as_value().map(|s| s.value())
    };

    let (title, eval_res) = match op_kind {
        "plane_plane_int" => {
            let p1 = FittedFeature::Plane { p: [0.0, 0.0, 0.0], n: [0.0, 0.0, 1.0] };
            let n2 = unit3([sa, 0.0, ca])?;
            let p2 = FittedFeature::Plane { p: [off_m, 0.0, 0.0], n: n2 };
            add_plane_quad(&mut inputs_wire, [0.0, 0.0, 0.0], [0.0, 0.0, 1.0])?;
            add_plane_quad(&mut inputs_wire, [off_m, 0.0, 0.0], n2)?;

            let op = IntersectPlanePlane::new(id1, id2).map_err(|e| LabError::new("construct_error", e.to_string()))?;
            let geoms = [ElementGeom::Feature(p1), ElementGeom::Feature(p2)];
            let ev = construct_run(&op, &geoms, &cparams);
            if let Some(ang_rad) = eval_relate_scalar("plane_plane_angle", &geoms, &cparams) {
                companion_metric = format!("Dihedral angle: {:.4}\u{00b0}", ang_rad * (180.0 / core::f64::consts::PI));
            }
            ("Plane \u{2229} Plane \u{2192} Intersection Line", ev)
        }
        "line_plane_pierce" => {
            let dir = unit3([ca, 0.0, sa])?;
            let ln = FittedFeature::Line3 { p: [-0.025, off_m * 0.5, -0.015], d: dir };
            let pl = FittedFeature::Plane { p: [0.0, 0.0, 0.005], n: [0.0, 0.0, 1.0] };
            inputs_wire.push([
                [(-0.025 - 0.030 * dir[0]) * 1e3, (off_m * 0.5) * 1e3, (-0.015 - 0.030 * dir[2]) * 1e3],
                [(-0.025 + 0.075 * dir[0]) * 1e3, (off_m * 0.5) * 1e3, (-0.015 + 0.075 * dir[2]) * 1e3],
            ]);
            add_plane_quad(&mut inputs_wire, [0.0, 0.0, 0.005], [0.0, 0.0, 1.0])?;

            let op = IntersectLinePlane::new(id1, id2).map_err(|e| LabError::new("construct_error", e.to_string()))?;
            let geoms = [ElementGeom::Feature(ln), ElementGeom::Feature(pl)];
            let ev = construct_run(&op, &geoms, &cparams);
            if let Some(ang_rad) = eval_relate_scalar("line_plane_angle", &geoms, &cparams) {
                companion_metric = format!("Grazing angle: {:.4}\u{00b0}", ang_rad * (180.0 / core::f64::consts::PI));
            }
            ("Line \u{2229} Plane \u{2192} Pierce Point", ev)
        }
        "three_planes_corner" => {
            let p1 = FittedFeature::Plane { p: [0.0, 0.0, 0.0], n: [0.0, 0.0, 1.0] };
            let p2 = FittedFeature::Plane { p: [off_m, 0.0, 0.0], n: [1.0, 0.0, 0.0] };
            let n3 = unit3([ca, sa, 0.0])?;
            let p3 = FittedFeature::Plane { p: [0.0, 0.015, 0.0], n: n3 };
            add_plane_quad(&mut inputs_wire, [0.0, 0.0, 0.0], [0.0, 0.0, 1.0])?;
            add_plane_quad(&mut inputs_wire, [off_m, 0.0, 0.0], [1.0, 0.0, 0.0])?;
            add_plane_quad(&mut inputs_wire, [0.0, 0.015, 0.0], n3)?;

            let op =
                IntersectPlane3::new(id1, id2, id3).map_err(|e| LabError::new("construct_error", e.to_string()))?;
            let geoms = [ElementGeom::Feature(p1), ElementGeom::Feature(p2), ElementGeom::Feature(p3)];
            let ev = construct_run(&op, &geoms, &cparams);
            companion_metric = format!("Trihedral plane 2-3 angle: {:.2}\u{00b0}", angle_deg);
            ("3-Plane Corner \u{2192} Datum Origin Point", ev)
        }
        "mid_plane" => {
            let p1 = FittedFeature::Plane { p: [0.0, 0.0, -off_m * 0.5], n: [0.0, 0.0, 1.0] };
            let p2 = FittedFeature::Plane { p: [0.0, 0.0, off_m * 0.5], n: [0.0, 0.0, 1.0] };
            add_plane_quad(&mut inputs_wire, [0.0, 0.0, -off_m * 0.5], [0.0, 0.0, 1.0])?;
            add_plane_quad(&mut inputs_wire, [0.0, 0.0, off_m * 0.5], [0.0, 0.0, 1.0])?;

            let op = SymmetryPlanes::new(id1, id2).map_err(|e| LabError::new("construct_error", e.to_string()))?;
            let geoms = [ElementGeom::Feature(p1), ElementGeom::Feature(p2)];
            let ev = construct_run(&op, &geoms, &cparams);
            if let Some(dist_m) = eval_relate_scalar("plane_plane_distance", &geoms, &cparams) {
                companion_metric = format!("Slot width: {:.4} mm", dist_m * 1e3);
            }
            ("Parallel Planes \u{2192} Symmetry Mid-Plane", ev)
        }
        "project_point_plane" => {
            let pt = FittedFeature::Point { c: [0.014, -0.008, off_m] };
            let n_u = unit3([0.0, sa * 0.5, d0_max(ca.abs(), 0.1)?])?;
            let pl = FittedFeature::Plane { p: [0.0, 0.0, 0.0], n: n_u };
            result_pts.push([14.0, -8.0, offset_mm]);
            add_plane_quad(&mut inputs_wire, [0.0, 0.0, 0.0], n_u)?;

            let op = ProjectPointPlane::new(id1, id2).map_err(|e| LabError::new("construct_error", e.to_string()))?;
            let geoms = [ElementGeom::Feature(pt), ElementGeom::Feature(pl)];
            let ev = construct_run(&op, &geoms, &cparams);
            let tp =
                toward_params(cparams.clone(), n_u).map_err(|e| LabError::new("construct_error", e.to_string()))?;
            if let Some(dist_m) = eval_relate_scalar("point_plane", &geoms, &tp) {
                companion_metric = format!("Signed drop distance: {:.4} mm", dist_m * 1e3);
            }
            ("Point \u{2192} Plane Orthogonal Projection", ev)
        }
        other => {
            return Err(LabError::new(
                "invalid_param",
                format!("unknown construction kind `{other}` (use plane_plane_int, line_plane_pierce, three_planes_corner, mid_plane, or project_point_plane)"),
            ));
        }
    };

    let mut out = BTreeMap::new();
    out.insert("kind".to_string(), c_str(op_kind));
    out.insert("title".to_string(), c_str(title));
    out.insert("companion_metric".to_string(), c_str(companion_metric));

    match eval_res {
        Ok(ev) => {
            out.insert("status".to_string(), c_str("defined"));
            out.insert("algorithm".to_string(), c_str(ev.decl().algorithm().to_string()));
            out.insert("output_digest".to_string(), c_str(ev.output_digest().to_string()));
            if let Some(feat) = ev.output().as_feature() {
                match *feat {
                    FittedFeature::Line3 { p, d } => {
                        kv.push(("Constructed Type".into(), "Line3".into()));
                        kv.push((
                            "Point on Line (mm)".into(),
                            format!("({:.4}, {:.4}, {:.4})", p[0] * 1e3, p[1] * 1e3, p[2] * 1e3),
                        ));
                        kv.push(("Direction Vector".into(), format!("({:.5}, {:.5}, {:.5})", d[0], d[1], d[2])));
                        result_wire.push([
                            [(p[0] - 0.042 * d[0]) * 1e3, (p[1] - 0.042 * d[1]) * 1e3, (p[2] - 0.042 * d[2]) * 1e3],
                            [(p[0] + 0.042 * d[0]) * 1e3, (p[1] + 0.042 * d[1]) * 1e3, (p[2] + 0.042 * d[2]) * 1e3],
                        ]);
                    }
                    FittedFeature::Point { c } => {
                        kv.push(("Constructed Type".into(), "Point3".into()));
                        kv.push((
                            "Position XYZ (mm)".into(),
                            format!("({:.4}, {:.4}, {:.4})", c[0] * 1e3, c[1] * 1e3, c[2] * 1e3),
                        ));
                        let p_mm = [c[0] * 1e3, c[1] * 1e3, c[2] * 1e3];
                        if let Some(&src) = result_pts.first() {
                            result_wire.push([src, p_mm]);
                        }
                        result_pts.push(p_mm);
                    }
                    FittedFeature::Plane { p, n } => {
                        kv.push(("Constructed Type".into(), "Plane".into()));
                        kv.push((
                            "Mid-Plane Origin (mm)".into(),
                            format!("({:.4}, {:.4}, {:.4})", p[0] * 1e3, p[1] * 1e3, p[2] * 1e3),
                        ));
                        kv.push(("Mid-Plane Normal".into(), format!("({:.5}, {:.5}, {:.5})", n[0], n[1], n[2])));
                        add_plane_quad(&mut result_wire, p, n)?;
                    }
                    _ => {}
                }
            }
        }
        Err(err) => {
            out.insert("status".to_string(), c_str("refused_singular"));
            out.insert("refusal_reason".to_string(), c_str(err.to_string()));
            kv.push(("Kernel Refusal".into(), err.to_string()));
        }
    }

    let encode_edges = |edges: &[[[f64; 3]; 2]]| -> Result<CValue, LabError> {
        let mut arr = Vec::with_capacity(edges.len());
        for &[a, b] in edges {
            arr.push(CValue::Arr(vec![c_pt3(a)?, c_pt3(b)?]));
        }
        Ok(CValue::Arr(arr))
    };
    let mut kv_json = Vec::with_capacity(kv.len());
    for (k, v) in kv {
        let mut o = BTreeMap::new();
        o.insert("k".to_string(), c_str(k));
        o.insert("v".to_string(), c_str(v));
        kv_json.push(CValue::Obj(o));
    }
    out.insert("summary".to_string(), CValue::Arr(kv_json));
    out.insert("input_edges_mm".to_string(), encode_edges(&inputs_wire)?);
    out.insert("result_edges_mm".to_string(), encode_edges(&result_wire)?);
    out.insert(
        "result_points_mm".to_string(),
        CValue::Arr(result_pts.iter().map(|&p| c_pt3(p)).collect::<Result<Vec<_>, _>>()?),
    );
    Ok(CValue::Obj(out))
}

// ============================================================================
// 4. workbench.align_methods (3-2-1 vs Kabsch Point-Pairs vs RPS Vector Points)
// ============================================================================

/// Runs 3 real `fid-align-solve` alignment methods side by side on a 6-pad aerospace datum
/// fixture (`solve_321_three_points`, `point_pairs_rigid`, and iterative `solve_vector_points`),
/// comparing pose recovery, RMS/max residual, report digest, and before/after 3D point clouds.
pub fn align_methods(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let shift_mm = opt_f64(params, "shift_mm")?.unwrap_or(14.0);
    let rot_deg = opt_f64(params, "rot_deg")?.unwrap_or(8.5);
    let pad_wear_um = opt_f64(params, "pad_wear_um")?.unwrap_or(35.0);

    if !(-60.0..=60.0).contains(&shift_mm)
        || !(-35.0..=35.0).contains(&rot_deg)
        || !(0.0..=300.0).contains(&pad_wear_um)
    {
        return Err(LabError::new(
            "param_out_of_range",
            "shift_mm in [-60,60], rot_deg in [-35,35], pad_wear_um in [0,300]",
        ));
    }

    let noms: [[f64; 3]; 6] = [
        [0.000, 0.000, 0.000],
        [0.100, 0.000, 0.000],
        [0.000, 0.070, 0.000],
        [0.025, 0.000, 0.020],
        [0.085, 0.000, 0.020],
        [0.000, 0.035, 0.020],
    ];
    let vecs: [[f64; 3]; 6] =
        [[0.0, 0.0, 1.0], [0.0, 0.0, 1.0], [0.0, 0.0, 1.0], [0.0, 1.0, 0.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]];
    let names = ["A1 (Z-pad)", "A2 (Z-pad)", "A3 (Z-pad)", "B1 (Y-stop)", "B2 (Y-stop)", "C1 (X-stop)"];

    let r_true = rot_xyz_deg(rot_deg * 0.35, -rot_deg * 0.45, rot_deg)?;
    let t_true = [shift_mm * 1e-3, -shift_mm * 0.65e-3, shift_mm * 0.40e-3];
    let rigid_true = Rigid::new(r_true, t_true).map_err(|e| LabError::new("rigid_error", e.to_string()))?;
    let wear_m = pad_wear_um * 1e-6;

    let mut meas = [[0.0_f64; 3]; 6];
    for i in 0..6 {
        let mut p = noms[i];
        if i == 2 {
            p[2] += wear_m;
        } else if i == 4 {
            p[1] -= 0.7 * wear_m;
        } else if i == 5 {
            p[0] += 0.5 * wear_m;
        }
        meas[i] = rigid_apply(&rigid_true, p);
    }

    let eval_pose_stats = |pose: &Rigid| -> Result<(f64, f64, Vec<[f64; 3]>), LabError> {
        let mut sq = Vec::with_capacity(6);
        let mut max_e = 0.0_f64;
        let mut aligned = Vec::with_capacity(6);
        for i in 0..6 {
            let q = rigid_apply(pose, meas[i]);
            let d = [q[0] - noms[i][0], q[1] - noms[i][1], q[2] - noms[i][2]];
            let len = red::norm2(&d).map_err(|e| LabError::new("num_error", e.to_string()))?;
            sq.push(len);
            max_e = d0_max(max_e, len)?;
            aligned.push([q[0] * 1e3, q[1] * 1e3, q[2] * 1e3]);
        }
        let rms = red::norm2(&sq).map_err(|e| LabError::new("num_error", e.to_string()))? / d0_sqrt(6.0)?;
        Ok((rms * 1e6, max_e * 1e6, aligned))
    };

    let id_pose = rigid_identity()?;
    let (rms_before_um, max_before_um, meas_mm) = eval_pose_stats(&id_pose)?;

    // Method 1: Classic 3-2-1 Datum Frame via `solve_321_three_points` (p0->p1 = +X, p0->p2 = +Y).
    let sol_321 = solve_321_three_points(
        [meas[0], meas[1], meas[2]],
        SignedAxis::PosX,
        SignedAxis::PosY,
        Rps321Tolerances::default(),
    )
    .map_err(|e| LabError::new("align_321_error", e.to_string()))?;
    let pose_321 = sol_321.transform;
    let (rms_321_um, max_321_um, pts_321_mm) = eval_pose_stats(&pose_321)?;

    // Method 2: Kabsch / Umeyama Rigid Point-Pairs via `point_pairs_rigid`
    let sol_pairs =
        point_pairs_rigid(&meas, &noms, None, None).map_err(|e| LabError::new("pairs_error", e.to_string()))?;
    let (rms_pairs_um, max_pairs_um, pts_pairs_mm) = eval_pose_stats(&sol_pairs.transform)?;

    // Method 3: Iterative RPS Vector-Point Locked-Direction Solver via `solve_vector_points`
    let rps_pts: Vec<VectorPoint> = (0..6)
        .map(|i| VectorPoint {
            name: names[i].to_string(),
            nominal: noms[i],
            vector: vecs[i],
            locked: true,
            source: RpsSourceRef::Hit(i as u64),
        })
        .collect();
    let hit_prov = HitProvider::new(&rps_pts, &meas).map_err(|e| LabError::new("rps_error", e.to_string()))?;
    let rps_params = VectorParams::new(1e-9, 40).map_err(|e| LabError::new("rps_error", e.to_string()))?;
    let sol_rps = solve_vector_points(&rps_pts, &hit_prov, &rps_params, &pose_321)
        .map_err(|e| LabError::new("rps_error", e.to_string()))?;
    let pose_rps = sol_rps
        .final_pose()
        .or_else(|| sol_rps.not_converged_pose())
        .map(|cp| cp.pose())
        .ok_or_else(|| LabError::new("rps_error", "RPS solver produced no pose"))?;
    let (rms_rps_um, max_rps_um, pts_rps_mm) = eval_pose_stats(&pose_rps)?;

    let locked_rms = |pose: &Rigid| -> Result<f64, LabError> {
        let mut errs = Vec::with_capacity(6);
        for i in 0..6 {
            let q = rigid_apply(pose, meas[i]);
            let d = [q[0] - noms[i][0], q[1] - noms[i][1], q[2] - noms[i][2]];
            errs.push(dot3(d, vecs[i]).abs());
        }
        Ok((red::norm2(&errs).map_err(|e| LabError::new("num_error", e.to_string()))? / d0_sqrt(6.0)?) * 1e6)
    };

    let build_row = |id: &str,
                     label: &str,
                     algo: &str,
                     pose: &Rigid,
                     rms_um: f64,
                     max_um: f64,
                     lock_um: f64,
                     iters: usize,
                     digest: String,
                     pts: &[[f64; 3]]|
     -> Result<CValue, LabError> {
        let mut o = BTreeMap::new();
        o.insert("id".to_string(), c_str(id));
        o.insert("label".to_string(), c_str(label));
        o.insert("algorithm".to_string(), c_str(algo));
        o.insert("rms_3d_um".to_string(), c_f64(rms_um)?);
        o.insert("max_3d_um".to_string(), c_f64(max_um)?);
        o.insert("locked_dir_rms_um".to_string(), c_f64(lock_um)?);
        o.insert("rot_deg".to_string(), c_f64(rot_angle_deg(pose.r())?)?);
        let t = pose.t();
        let t_mag = red::norm2(&t).map_err(|e| LabError::new("num_error", e.to_string()))? * 1e3;
        o.insert("translation_mm".to_string(), c_f64(t_mag)?);
        o.insert("iterations".to_string(), c_usize(iters)?);
        o.insert("report_digest".to_string(), c_str(digest));
        o.insert("aligned_mm".to_string(), CValue::Arr(pts.iter().map(|&p| c_pt3(p)).collect::<Result<Vec<_>, _>>()?));
        Ok(CValue::Obj(o))
    };

    let methods_arr = vec![
        build_row(
            "rps321",
            "Classic 3-2-1 Datum Frame",
            RPS321_ALGORITHM_ID,
            &pose_321,
            rms_321_um,
            max_321_um,
            locked_rms(&pose_321)?,
            1,
            sol_321.report.digest().to_string(),
            &pts_321_mm,
        )?,
        build_row(
            "pairs",
            "Kabsch Rigid Point-Pairs",
            PAIRS_ALGORITHM_ID,
            &sol_pairs.transform,
            rms_pairs_um,
            max_pairs_um,
            locked_rms(&sol_pairs.transform)?,
            sol_pairs.iterations,
            sol_pairs.report.digest().to_string(),
            &pts_pairs_mm,
        )?,
        build_row(
            "rps_vec",
            "Iterative RPS Vector-Points",
            sol_rps.algorithm_id(),
            &pose_rps,
            rms_rps_um,
            max_rps_um,
            locked_rms(&pose_rps)?,
            sol_rps.last_iteration() as usize,
            sol_rps.report().digest().to_string(),
            &pts_rps_mm,
        )?,
    ];

    let mut out = BTreeMap::new();
    out.insert("rms_before_um".to_string(), c_f64(rms_before_um)?);
    out.insert("max_before_um".to_string(), c_f64(max_before_um)?);
    out.insert("pad_names".to_string(), CValue::Arr(names.iter().map(|&s| c_str(s)).collect()));
    out.insert(
        "nominal_mm".to_string(),
        CValue::Arr(noms.iter().map(|p| c_pt3([p[0] * 1e3, p[1] * 1e3, p[2] * 1e3])).collect::<Result<Vec<_>, _>>()?),
    );
    out.insert(
        "measured_mm".to_string(),
        CValue::Arr(meas_mm.iter().map(|&p| c_pt3(p)).collect::<Result<Vec<_>, _>>()?),
    );
    out.insert("methods".to_string(), CValue::Arr(methods_arr));
    Ok(CValue::Obj(out))
}

// ============================================================================
// 5. workbench.nurbs_eval (fid-geo-nurbs Evaluation, Curvature & invert_curve)
// ============================================================================

fn build_nurbs_preset(preset: &str) -> Result<(&'static str, NurbsCurve), LabError> {
    let (title, parts) = match preset {
        "airfoil_suction" => (
            "Turbine Blade Suction-Side B-Spline (Degree 3)",
            NurbsCurveParts {
                degree: 3,
                knots: vec![0.0, 0.0, 0.0, 0.0, 0.25, 0.5, 0.75, 1.0, 1.0, 1.0, 1.0],
                ctrl: vec![
                    [0.000, 0.000, 0.0],
                    [0.003, 0.009, 0.0],
                    [0.014, 0.015, 0.0],
                    [0.030, 0.014, 0.0],
                    [0.046, 0.010, 0.0],
                    [0.058, 0.005, 0.0],
                    [0.065, 0.001, 0.0],
                ],
                weights: None,
                periodic: false,
            },
        ),
        "cam_lobe" => (
            "Rational NURBS Cam Lobe Flank (Degree 3)",
            NurbsCurveParts {
                degree: 3,
                knots: vec![0.0, 0.0, 0.0, 0.0, 0.35, 0.65, 1.0, 1.0, 1.0, 1.0],
                ctrl: vec![
                    [-0.030, 0.000, 0.0],
                    [-0.024, 0.014, 0.0],
                    [-0.008, 0.028, 0.0],
                    [0.008, 0.028, 0.0],
                    [0.024, 0.014, 0.0],
                    [0.030, 0.000, 0.0],
                ],
                weights: Some(vec![1.0, 1.15, 1.80, 1.80, 1.15, 1.0]),
                periodic: false,
            },
        ),
        "s_duct_flange" => (
            "S-Duct Inflection Profile B-Spline (Degree 3)",
            NurbsCurveParts {
                degree: 3,
                knots: vec![0.0, 0.0, 0.0, 0.0, 0.33, 0.67, 1.0, 1.0, 1.0, 1.0],
                ctrl: vec![
                    [0.000, 0.000, 0.0],
                    [0.014, 0.000, 0.0],
                    [0.022, 0.016, 0.0],
                    [0.038, 0.016, 0.0],
                    [0.048, 0.004, 0.0],
                    [0.062, 0.004, 0.0],
                ],
                weights: None,
                periodic: false,
            },
        ),
        other => {
            return Err(LabError::new(
                "invalid_preset",
                format!("unknown NURBS preset `{other}` (use airfoil_suction, cam_lobe, or s_duct_flange)"),
            ));
        }
    };
    let curve = NurbsCurve::new(parts).map_err(|e| LabError::new("nurbs_error", e.to_string()))?;
    Ok((title, curve))
}

/// Evaluates a real `fid-geo-nurbs::NurbsCurve`, computes exact curvature comb `kappa(u)` via
/// `Curve::geometry`, and projects 25 synthetic CMM/scan hits onto the curve using global
/// Bézier branch-and-bound + Newton `invert_curve` to compute bilateral Profile of a Line.
pub fn nurbs_eval(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let preset = opt_str(params, "preset")?.unwrap_or("airfoil_suction");
    let profile_tol_mm = opt_f64(params, "profile_tol_mm")?.unwrap_or(0.12);
    let bump_um = opt_f64(params, "bump_um")?.unwrap_or(42.0);
    let noise_um = opt_f64(params, "noise_um")?.unwrap_or(6.0);

    if !(0.01..=5.0).contains(&profile_tol_mm)
        || !(0.0..=400.0).contains(&bump_um)
        || !(0.0..=100.0).contains(&noise_um)
    {
        return Err(LabError::new(
            "param_out_of_range",
            "profile_tol_mm in [0.01,5], bump_um in [0,400], noise_um in [0,100]",
        ));
    }

    let (title, curve) = build_nurbs_preset(preset)?;
    let (u0, u1) = curve.domain();

    let n_nom = 61usize;
    let mut nom_samples = Vec::with_capacity(n_nom);
    let mut max_kappa_per_m = 0.0_f64;
    for i in 0..n_nom {
        let u = u0 + (i as f64 / (n_nom - 1) as f64) * (u1 - u0);
        let d = curve.eval(u, 2).map_err(|e| LabError::new("nurbs_eval_error", e.to_string()))?;
        let g = curve.geometry(u).map_err(|e| LabError::new("nurbs_geom_error", e.to_string()))?;
        let t = g.tangent.unwrap_or([1.0, 0.0, 0.0]);
        let n2 = [-t[1], t[0]];
        let kappa = g.curvature.unwrap_or(0.0);
        max_kappa_per_m = d0_max(max_kappa_per_m, kappa)?;

        let mut so = BTreeMap::new();
        so.insert("u".to_string(), c_f64(u)?);
        so.insert("xy_mm".to_string(), c_pt2([d.p[0] * 1e3, d.p[1] * 1e3])?);
        so.insert("normal".to_string(), c_pt2(n2)?);
        so.insert("kappa_per_m".to_string(), c_f64(kappa)?);
        nom_samples.push(CValue::Obj(so));
    }

    let n_meas = 25usize;
    let mut meas_rows = Vec::with_capacity(n_meas);
    let mut max_abs_dev_m = 0.0_f64;
    let mut min_signed_m = f64::INFINITY;
    let mut max_signed_m = f64::NEG_INFINITY;
    let mut sq_devs = Vec::with_capacity(n_meas);
    let half_tol_m = 0.5 * profile_tol_mm * 1e-3;
    let mut out_of_tol_count = 0usize;

    for i in 0..n_meas {
        let u_gen = u0 + ((i as f64 + 0.5) / n_meas as f64) * (u1 - u0);
        let d = curve.eval(u_gen, 2).map_err(|e| LabError::new("nurbs_eval_error", e.to_string()))?;
        let g = curve.geometry(u_gen).map_err(|e| LabError::new("nurbs_geom_error", e.to_string()))?;
        let t = g.tangent.unwrap_or([1.0, 0.0, 0.0]);
        let n2 = [-t[1], t[0]];
        let du = (u_gen - 0.42) / 0.14;
        let bump = (bump_um * 1e-6) / (1.0 + du * du * 2.5);
        let wave = (noise_um * 1e-6) * d0_sin((i as f64) * 1.9 + 0.4)?;
        let offset = bump + wave;
        let q = [d.p[0] + offset * n2[0], d.p[1] + offset * n2[1], 0.0];

        let inv = invert_curve(&curve, q).map_err(|e| LabError::new("invert_error", format!("{e:?}")))?;
        let fg = curve.geometry(inv.t).map_err(|e| LabError::new("nurbs_geom_error", e.to_string()))?;
        let ft = fg.tangent.unwrap_or([1.0, 0.0, 0.0]);
        let fn2 = [-ft[1], ft[0]];
        let diff = [q[0] - inv.foot[0], q[1] - inv.foot[1]];
        let sign = if diff[0] * fn2[0] + diff[1] * fn2[1] >= 0.0 { 1.0 } else { -1.0 };
        let signed_m = sign * inv.distance;

        max_abs_dev_m = d0_max(max_abs_dev_m, inv.distance)?;
        min_signed_m = d0_min(min_signed_m, signed_m)?;
        max_signed_m = d0_max(max_signed_m, signed_m)?;
        sq_devs.push(signed_m);
        let in_tol = inv.distance <= half_tol_m + 1e-12;
        if !in_tol {
            out_of_tol_count += 1;
        }

        let mut mo = BTreeMap::new();
        mo.insert("u_foot".to_string(), c_f64(inv.t)?);
        mo.insert("meas_mm".to_string(), c_pt2([q[0] * 1e3, q[1] * 1e3])?);
        mo.insert("foot_mm".to_string(), c_pt2([inv.foot[0] * 1e3, inv.foot[1] * 1e3])?);
        mo.insert("signed_dev_um".to_string(), c_f64(signed_m * 1e6)?);
        mo.insert("in_tol".to_string(), c_bool(in_tol));
        meas_rows.push(CValue::Obj(mo));
    }

    let rms_um =
        (red::norm2(&sq_devs).map_err(|e| LabError::new("num_error", e.to_string()))? / d0_sqrt(n_meas as f64)?) * 1e6;
    let bilateral_profile_mm = 2.0 * max_abs_dev_m * 1e3;
    let conforms = max_abs_dev_m <= half_tol_m + 1e-12;

    let mut out = BTreeMap::new();
    out.insert("preset".to_string(), c_str(preset));
    out.insert("title".to_string(), c_str(title));
    out.insert("degree".to_string(), c_usize(curve.degree())?);
    out.insert("control_points".to_string(), c_usize(curve.ctrl().len())?);
    out.insert("is_rational".to_string(), c_bool(curve.is_rational()));
    out.insert("profile_tol_mm".to_string(), c_f64(profile_tol_mm)?);
    out.insert("bilateral_profile_mm".to_string(), c_f64(bilateral_profile_mm)?);
    out.insert("conforms".to_string(), c_bool(conforms));
    out.insert("out_of_tol_count".to_string(), c_usize(out_of_tol_count)?);
    out.insert("min_dev_um".to_string(), c_f64(min_signed_m * 1e6)?);
    out.insert("max_dev_um".to_string(), c_f64(max_signed_m * 1e6)?);
    out.insert("rms_dev_um".to_string(), c_f64(rms_um)?);
    out.insert("max_kappa_per_m".to_string(), c_f64(max_kappa_per_m)?);
    out.insert("nominal_samples".to_string(), CValue::Arr(nom_samples));
    out.insert("measured_hits".to_string(), CValue::Arr(meas_rows));
    Ok(CValue::Obj(out))
}
