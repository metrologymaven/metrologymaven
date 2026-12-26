//! `workbench.form_fit` and `workbench.spc_analyze`:
//! - `workbench.form_fit`: Side-by-side Gaussian LSQ vs certified Exact Minimum-Zone (`fid-fit`:
//!   `mz_circ`, `mz_flat`, `mz_cyl`, `tan_plane`, `mcc_cyl`) on user-pasted 2D/3D points in
//!   `mm` or `in`, paired with ISO 14253-1 / JCGM 106 decision verdicts (`fid-kdec`).
//! - `workbench.spc_analyze`: Real process capability (`Cp`, `Cpk`, `Pp`, `Ppk` via `fid-stats::capability`),
//!   Sturges histogram (`fid-stats::histogram`), and Western Electric / Nelson run-rule violation
//!   detection (`fid-stats::evaluate_rules`).

use std::collections::BTreeMap;

use fid_canon::CValue;
use fid_fit::contract::{Fit, FitParams, FittedFeature, Method, PointsView};
use fid_fit::ls_cyl;
use fid_fit::ls_lin::PlaneLs;
use fid_fit::ls_rnd::{self, Circle2Ls};
use fid_fit::mcc_cyl;
use fid_fit::mz_circ::{fit_mz_circle2, MzCircle2Params};
use fid_fit::mz_cyl::fit_mz_cylinder;
use fid_fit::mz_flat::fit_mz_plane;
use fid_fit::tan_plane::{self, TanPlaneParams};
use fid_fit::tan_rock::{MaterialSide, TanVariant};
use fid_kdec::eval::{evaluate as kdec_evaluate, EvalInput, Tolerance, DEFAULT_WARN_RATIO};
use fid_kdec::rule::{Catalog, Outcome, RuleRef};
use fid_kunc::statement::{
    EvidenceClass, Expanded, Method as UncMethod, ModelRef, Provenance, SourceKind, SourceRef, StatementParts,
    Uec0Reason, UncertaintyStatement,
};
use fid_num::kdec::Decimal;
use fid_num::{f as num_f, red};
use fid_stats::{
    capability, constants, evaluate_rules, histogram, shipped_rule_set, BinRule, EstimatorId, Family, IndexValue, Lines,
};
use fid_types::Digest;

use crate::json_helpers::{
    c_bool, c_f64, c_str, c_u64, c_usize, c_vec_f64, c_vec_u32, opt_f64, opt_str, parse_points2d, parse_points3d,
    req_arr, req_f64,
};
use crate::workbench::unit_scale_m;
use crate::LabError;

const MAX_FORM_POINTS: usize = 400;
const MAX_SPC_VALUES: usize = 500;

/// Runs `workbench.form_fit` comparing LSQ vs Certified Minimum-Zone (+ Tangential/MCC) and
/// optional ISO 14253-1 / JCGM 106 conformance verdict.
pub fn form_fit(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let feature = opt_str(params, "feature")?.unwrap_or("circle2d");
    let unit = opt_str(params, "unit")?.unwrap_or("mm");
    let scale_to_m = unit_scale_m(unit)?;
    let form_tol_unit = opt_f64(params, "tolerance")?;
    let u_expanded_unit = opt_f64(params, "expanded_u")?;
    let rule_ref = opt_str(params, "rule_ref")?.unwrap_or("dr:guard-band(r=1)@1");

    match feature {
        "circle2d" => run_circle_compare(params, unit, scale_to_m, form_tol_unit, u_expanded_unit, rule_ref),
        "plane" => run_plane_compare(params, unit, scale_to_m, form_tol_unit, u_expanded_unit, rule_ref),
        "cylinder" => run_cylinder_compare(params, unit, scale_to_m, form_tol_unit, u_expanded_unit, rule_ref),
        other => Err(LabError::new(
            "invalid_param",
            format!("unsupported feature `{other}` (use circle2d, plane, or cylinder)"),
        )),
    }
}

fn run_circle_compare(
    params: &BTreeMap<String, CValue>,
    unit: &str,
    scale_to_m: f64,
    tol_unit: Option<f64>,
    u_unit: Option<f64>,
    rule_ref: &str,
) -> Result<CValue, LabError> {
    let pts2 = parse_points2d(params, "points", MAX_FORM_POINTS)?;
    if pts2.len() < 4 {
        return Err(LabError::new("too_few_points", "roundness comparison requires at least 4 2D points"));
    }
    let mut flat = Vec::with_capacity(pts2.len() * 3);
    for p in &pts2 {
        flat.push(p[0] * scale_to_m);
        flat.push(p[1] * scale_to_m);
        flat.push(0.0);
    }
    let view = PointsView::new(&flat, None).map_err(|e| LabError::new("fit_input_error", e.to_string()))?;
    let ls_res = Circle2Ls
        .fit(&view, &ls_rnd::default_params(), None)
        .map_err(|e| LabError::new("ls_circle_failed", e.to_string()))?;
    let FittedFeature::Circle2 { c: ls_c, r: ls_r } = ls_res.feature else {
        return Err(LabError::new("internal_mismatch", "expected Circle2"));
    };
    let ls_width_m = ls_res.stats.max - ls_res.stats.min;

    let mz_res = fit_mz_circle2(&view, &FitParams::new(Method::MinimumZone), &MzCircle2Params::default(), Some(0))
        .map_err(|e| LabError::new("mz_circle_failed", e.to_string()))?;
    let FittedFeature::Circle2 { c: mz_c, r: mz_r } = mz_res.feature else {
        return Err(LabError::new("internal_mismatch", "expected MZ Circle2"));
    };

    let crit_idx: Vec<u32> = mz_res.critical_points.iter().map(|cp| cp.point).collect();
    let crit_sides: Vec<u32> = mz_res.critical_points.iter().map(|cp| u32::from(cp.side)).collect();
    let ls_res_u: Vec<f64> = ls_res.residuals.iter().map(|r| *r / scale_to_m).collect();
    let mz_res_u: Vec<f64> = mz_res.residuals.iter().map(|r| *r / scale_to_m).collect();
    let reduction_pct = if ls_width_m > 1e-15 { (ls_width_m - mz_res.width) * 100.0 / ls_width_m } else { 0.0 };

    let mut out = BTreeMap::new();
    out.insert("feature".to_string(), c_str("circle2d"));
    out.insert("unit".to_string(), c_str(unit));
    out.insert("point_count".to_string(), c_usize(pts2.len())?);
    out.insert("interpretation_status".to_string(), c_str("provisional"));
    out.insert("standards_ref".to_string(), c_str("ISO 12181-1:2011; ASME Y14.5-2018; ISO 14253-1:2017"));
    out.insert("lsq_algorithm_id".to_string(), c_str(ls_res.algorithm.to_string()));
    out.insert("mz_algorithm_id".to_string(), c_str(mz_res.algorithm.to_string()));
    out.insert("lsq_center".to_string(), c_vec_f64(&[ls_c[0] / scale_to_m, ls_c[1] / scale_to_m])?);
    out.insert("mz_center".to_string(), c_vec_f64(&[mz_c[0] / scale_to_m, mz_c[1] / scale_to_m])?);
    out.insert("lsq_diameter".to_string(), c_f64((2.0 * ls_r) / scale_to_m)?);
    out.insert("mz_diameter".to_string(), c_f64((2.0 * mz_r) / scale_to_m)?);
    out.insert("mz_r_inner".to_string(), c_f64(mz_res.r_inner / scale_to_m)?);
    out.insert("mz_r_outer".to_string(), c_f64(mz_res.r_outer / scale_to_m)?);
    out.insert("lsq_form_width".to_string(), c_f64(ls_width_m / scale_to_m)?);
    out.insert("mz_form_width".to_string(), c_f64(mz_res.width / scale_to_m)?);
    out.insert("form_savings".to_string(), c_f64((ls_width_m - mz_res.width) / scale_to_m)?);
    out.insert("form_savings_pct".to_string(), c_f64(reduction_pct)?);
    out.insert("mz_certified".to_string(), c_bool(!mz_res.local_optimum_only));
    out.insert("critical_points".to_string(), c_vec_u32(&crit_idx)?);
    out.insert("critical_sides".to_string(), c_vec_u32(&crit_sides)?);
    out.insert("lsq_residuals".to_string(), c_vec_f64(&ls_res_u)?);
    out.insert("mz_residuals".to_string(), c_vec_f64(&mz_res_u)?);
    if let Some(tol) = tol_unit {
        out.insert(
            "decision_lsq".to_string(),
            eval_form_decision(ls_width_m, tol * scale_to_m, u_unit.map(|u| u * scale_to_m), rule_ref)?,
        );
        out.insert(
            "decision_mz".to_string(),
            eval_form_decision(mz_res.width, tol * scale_to_m, u_unit.map(|u| u * scale_to_m), rule_ref)?,
        );
    }
    Ok(CValue::Obj(out))
}

fn run_plane_compare(
    params: &BTreeMap<String, CValue>,
    unit: &str,
    scale_to_m: f64,
    tol_unit: Option<f64>,
    u_unit: Option<f64>,
    rule_ref: &str,
) -> Result<CValue, LabError> {
    let pts3 = parse_points3d(params, "points", MAX_FORM_POINTS)?;
    if pts3.len() < 4 {
        return Err(LabError::new("too_few_points", "flatness comparison requires at least 4 3D points"));
    }
    let mut flat = Vec::with_capacity(pts3.len() * 3);
    for p in &pts3 {
        flat.push(p[0] * scale_to_m);
        flat.push(p[1] * scale_to_m);
        flat.push(p[2] * scale_to_m);
    }
    let view = PointsView::new(&flat, None).map_err(|e| LabError::new("fit_input_error", e.to_string()))?;

    let ls_res = PlaneLs
        .fit(&view, &FitParams::new(Method::LeastSquares), None)
        .map_err(|e| LabError::new("ls_plane_failed", e.to_string()))?;
    let ls_width_m = ls_res.stats.max - ls_res.stats.min;

    let mz_res = fit_mz_plane(&view, &FitParams::new(Method::MinimumZone), None)
        .map_err(|e| LabError::new("mz_plane_failed", e.to_string()))?;

    let tp = TanPlaneParams::new(Some(TanVariant::ExternalMinimax), MaterialSide::Outward([0.0, 0.0, 1.0]), 1e-9, 0.05);
    let tan_res = tan_plane::fit_tan_plane(&view, &FitParams::new(Method::Tangential), &tp, Some(7))
        .map_err(|e| LabError::new("tan_plane_failed", e.to_string()))?;

    let crit_idx: Vec<u32> = mz_res.critical_points.iter().map(|cp| cp.point).collect();
    let crit_sides: Vec<u32> = mz_res.critical_points.iter().map(|cp| u32::from(cp.side)).collect();
    let ls_res_u: Vec<f64> = ls_res.residuals.iter().map(|r| *r / scale_to_m).collect();
    let mz_res_u: Vec<f64> = mz_res.residuals.iter().map(|r| *r / scale_to_m).collect();
    let reduction_pct = if ls_width_m > 1e-15 { (ls_width_m - mz_res.width) * 100.0 / ls_width_m } else { 0.0 };

    let mut out = BTreeMap::new();
    out.insert("feature".to_string(), c_str("plane"));
    out.insert("unit".to_string(), c_str(unit));
    out.insert("point_count".to_string(), c_usize(pts3.len())?);
    out.insert("interpretation_status".to_string(), c_str("provisional"));
    out.insert("standards_ref".to_string(), c_str("ISO 12781-1:2011; ISO 5459:2011; ASME Y14.5-2018"));
    out.insert("lsq_algorithm_id".to_string(), c_str(ls_res.algorithm.to_string()));
    out.insert("mz_algorithm_id".to_string(), c_str(mz_res.algorithm.to_string()));
    out.insert("tan_algorithm_id".to_string(), c_str(tan_res.algorithm.to_string()));
    out.insert("lsq_form_width".to_string(), c_f64(ls_width_m / scale_to_m)?);
    out.insert("mz_form_width".to_string(), c_f64(mz_res.width / scale_to_m)?);
    out.insert("tan_max_depth".to_string(), c_f64(tan_res.stats.max / scale_to_m)?);
    out.insert("tan_contacts".to_string(), c_vec_u32(&tan_res.contacts)?);
    out.insert("tan_rocking".to_string(), c_bool(tan_res.rock.rocking));
    out.insert("form_savings".to_string(), c_f64((ls_width_m - mz_res.width) / scale_to_m)?);
    out.insert("form_savings_pct".to_string(), c_f64(reduction_pct)?);
    out.insert("mz_certified".to_string(), c_bool(!mz_res.local_optimum_only));
    out.insert("critical_points".to_string(), c_vec_u32(&crit_idx)?);
    out.insert("critical_sides".to_string(), c_vec_u32(&crit_sides)?);
    out.insert("lsq_residuals".to_string(), c_vec_f64(&ls_res_u)?);
    out.insert("mz_residuals".to_string(), c_vec_f64(&mz_res_u)?);
    if let Some(tol) = tol_unit {
        out.insert(
            "decision_lsq".to_string(),
            eval_form_decision(ls_width_m, tol * scale_to_m, u_unit.map(|u| u * scale_to_m), rule_ref)?,
        );
        out.insert(
            "decision_mz".to_string(),
            eval_form_decision(mz_res.width, tol * scale_to_m, u_unit.map(|u| u * scale_to_m), rule_ref)?,
        );
    }
    Ok(CValue::Obj(out))
}

fn run_cylinder_compare(
    params: &BTreeMap<String, CValue>,
    unit: &str,
    scale_to_m: f64,
    tol_unit: Option<f64>,
    u_unit: Option<f64>,
    rule_ref: &str,
) -> Result<CValue, LabError> {
    let pts3 = parse_points3d(params, "points", MAX_FORM_POINTS)?;
    if pts3.len() < 8 {
        return Err(LabError::new("too_few_points", "cylindricity comparison requires at least 8 3D points"));
    }
    let mut flat = Vec::with_capacity(pts3.len() * 3);
    for p in &pts3 {
        flat.push(p[0] * scale_to_m);
        flat.push(p[1] * scale_to_m);
        flat.push(p[2] * scale_to_m);
    }
    let view = PointsView::new(&flat, None).map_err(|e| LabError::new("fit_input_error", e.to_string()))?;

    let ls_fit = ls_cyl::fit_cylinder(&view, &FitParams::new(Method::LeastSquares), Some(0))
        .map_err(|e| LabError::new("ls_cyl_failed", e.to_string()))?;
    let FittedFeature::Cylinder { r: ls_r, .. } = ls_fit.result.feature else {
        return Err(LabError::new("internal_mismatch", "expected Cylinder"));
    };
    let ls_width_m = ls_fit.result.stats.max - ls_fit.result.stats.min;

    let mcc_opt = mcc_cyl::fit_mcc_cylinder(&view, &FitParams::new(Method::MinimumCircumscribed), Some(0));

    let mz_fit = fit_mz_cylinder(&view, &FitParams::new(Method::MinimumZone), Some(0), None)
        .map_err(|e| LabError::new("mz_cyl_failed", e.to_string()))?;
    let FittedFeature::Cylinder { r: mz_r, .. } = mz_fit.feature else {
        return Err(LabError::new("internal_mismatch", "expected MZ Cylinder"));
    };

    let crit_idx: Vec<u32> = mz_fit.critical_points.iter().map(|cp| cp.point).collect();
    let crit_sides: Vec<u32> = mz_fit.critical_points.iter().map(|cp| u32::from(cp.side)).collect();
    let ls_res_u: Vec<f64> = ls_fit.result.residuals.iter().map(|r| *r / scale_to_m).collect();
    let mz_res_u: Vec<f64> = mz_fit.residuals.iter().map(|r| *r / scale_to_m).collect();
    let reduction_pct = if ls_width_m > 1e-15 { (ls_width_m - mz_fit.width) * 100.0 / ls_width_m } else { 0.0 };

    let mut out = BTreeMap::new();
    out.insert("feature".to_string(), c_str("cylinder"));
    out.insert("unit".to_string(), c_str(unit));
    out.insert("point_count".to_string(), c_usize(pts3.len())?);
    out.insert("interpretation_status".to_string(), c_str("provisional"));
    out.insert("standards_ref".to_string(), c_str("ISO 12180-1:2011; ASME Y14.5-2018; ISO 14253-1:2017"));
    out.insert("lsq_algorithm_id".to_string(), c_str(ls_fit.result.algorithm.to_string()));
    out.insert("mz_algorithm_id".to_string(), c_str(mz_fit.algorithm.to_string()));
    out.insert("lsq_diameter".to_string(), c_f64((2.0 * ls_r) / scale_to_m)?);
    match mcc_opt {
        Ok(mcc_fit) => {
            if let FittedFeature::Cylinder { r: mcc_r, .. } = mcc_fit.feature {
                out.insert("mcc_algorithm_id".to_string(), c_str(mcc_fit.algorithm.to_string()));
                out.insert("mcc_diameter".to_string(), c_f64((2.0 * mcc_r) / scale_to_m)?);
            }
        }
        Err(e) => {
            out.insert("mcc_note".to_string(), c_str(e.to_string()));
        }
    }
    out.insert("mz_diameter".to_string(), c_f64((2.0 * mz_r) / scale_to_m)?);
    out.insert("lsq_form_width".to_string(), c_f64(ls_width_m / scale_to_m)?);
    out.insert("mz_form_width".to_string(), c_f64(mz_fit.width / scale_to_m)?);
    out.insert("mz_lower_bound".to_string(), c_f64(mz_fit.lower_bound / scale_to_m)?);
    out.insert("form_savings".to_string(), c_f64((ls_width_m - mz_fit.width) / scale_to_m)?);
    out.insert("form_savings_pct".to_string(), c_f64(reduction_pct)?);
    out.insert("mz_certified".to_string(), c_bool(!mz_fit.local_optimum_only));
    out.insert("critical_points".to_string(), c_vec_u32(&crit_idx)?);
    out.insert("critical_sides".to_string(), c_vec_u32(&crit_sides)?);
    out.insert("lsq_residuals".to_string(), c_vec_f64(&ls_res_u)?);
    out.insert("mz_residuals".to_string(), c_vec_f64(&mz_res_u)?);
    if let Some(tol) = tol_unit {
        out.insert(
            "decision_lsq".to_string(),
            eval_form_decision(ls_width_m, tol * scale_to_m, u_unit.map(|u| u * scale_to_m), rule_ref)?,
        );
        out.insert(
            "decision_mz".to_string(),
            eval_form_decision(mz_fit.width, tol * scale_to_m, u_unit.map(|u| u * scale_to_m), rule_ref)?,
        );
    }
    Ok(CValue::Obj(out))
}

fn eval_form_decision(
    value_m: f64,
    usl_m: f64,
    expanded_u_m: Option<f64>,
    rule_ref_str: &str,
) -> Result<CValue, LabError> {
    if !usl_m.is_finite() || usl_m <= 0.0 {
        return Err(LabError::new("invalid_param", "tolerance must be finite and > 0"));
    }
    let usl_dec = Decimal::parse(&format!("{usl_m:.12}")).map_err(|e| LabError::new("limit_error", e.to_string()))?;
    let catalog = Catalog::builtin().map_err(|e| LabError::new("catalog_error", e.to_string()))?;
    let rule_ref = RuleRef::parse(rule_ref_str).map_err(|e| LabError::new("invalid_rule", e.to_string()))?;
    let rule = catalog.resolve(&rule_ref).map_err(|e| LabError::new("unknown_rule", e.to_string()))?;

    let (stmt, eclass) = if let Some(u_exp) = expanded_u_m.filter(|u| u.is_finite() && *u > 0.0) {
        let u_std = u_exp / 2.0;
        let zero_digest = Digest::parse("sha256:0000000000000000000000000000000000000000000000000000000000000000")
            .map_err(|e| LabError::new("digest_error", e.to_string()))?;
        let mut sp = StatementParts::new(EvidenceClass::Uec1);
        sp.method = Some(UncMethod::Lpu);
        sp.unit = Some("si:m".to_string());
        sp.u_std = Some(u_std);
        sp.expanded = Some(Expanded { value: u_exp, k: 2.0 });
        sp.model = Some(ModelRef {
            id: "um:workbench.form_fit".to_string(),
            semver: "1.0.0".to_string(),
            digest: zero_digest,
        });
        sp.sources = vec![SourceRef {
            id: "workbench-declared-u".to_string(),
            kind: SourceKind::Declared,
            digest: zero_digest,
            unverified: true,
        }];
        sp.lpu_validated_by_mc = None;
        sp.provenance = Provenance::default();
        (UncertaintyStatement::new(sp).map_err(|e| LabError::new("unc_error", e.to_string()))?, "UEC-1")
    } else {
        let mut sp = StatementParts::new(EvidenceClass::Uec0);
        sp.uec0_reason = Some(Uec0Reason::UMissing);
        (UncertaintyStatement::new(sp).map_err(|e| LabError::new("unc_error", e.to_string()))?, "UEC-0")
    };

    let tol = Tolerance { lsl: None, usl: Some(usl_dec), unit: "si:m".to_string() };
    let warn_ratio = Decimal::parse(DEFAULT_WARN_RATIO).map_err(|e| LabError::new("internal_error", e.to_string()))?;
    let ev = kdec_evaluate(&EvalInput { value: value_m, statement: &stmt, tolerance: &tol, rule: &rule, warn_ratio })
        .map_err(|e| LabError::new("dec_error", e.to_string()))?;

    let outcome_s = match ev.outcome() {
        Outcome::Conforms => "CONFORMS".to_string(),
        Outcome::Nonconforms => "NONCONFORMS".to_string(),
        Outcome::Indeterminate => "INDETERMINATE".to_string(),
        Outcome::NotDecidable(r) => format!("NOT_DECIDABLE({})", r.wire()),
    };
    let mut o = BTreeMap::new();
    o.insert("outcome".to_string(), c_str(outcome_s));
    o.insert("rule_ref".to_string(), c_str(rule.rule_ref().to_string()));
    o.insert("evidence_class".to_string(), c_str(eclass));
    Ok(CValue::Obj(o))
}

/// Runs `workbench.spc_analyze`: real `fid-stats` capability (`Cp`, `Cpk`, `Pp`, `Ppk`),
/// Sturges histogram, and `beyond_limits@1` / `western_electric@1` / `nelson@1` run rules.
pub fn spc_analyze(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let unit = opt_str(params, "unit")?.unwrap_or("mm");
    let _ = unit_scale_m(unit)?;
    let lsl = req_f64(params, "lsl")?;
    let usl = req_f64(params, "usl")?;
    if usl <= lsl {
        return Err(LabError::new("invalid_param", "usl must be strictly greater than lsl"));
    }
    let rule_set_name = opt_str(params, "rule_set")?.unwrap_or("nelson");
    let raw_arr = req_arr(params, "values")?;
    if raw_arr.len() < 5 {
        return Err(LabError::new("too_few_points", "SPC analysis requires at least 5 measured readings"));
    }
    if raw_arr.len() > MAX_SPC_VALUES {
        return Err(LabError::new("too_many_points", format!("SPC values exceed {MAX_SPC_VALUES} limit")));
    }
    let mut values = Vec::with_capacity(raw_arr.len());
    for item in raw_arr {
        let CValue::Num(x) = item else {
            return Err(LabError::new("invalid_param", "all SPC readings must be finite numbers"));
        };
        if !x.is_finite() {
            return Err(LabError::new("invalid_param", "all SPC readings must be finite numbers"));
        }
        values.push(*x);
    }

    let n = values.len();
    let mean = red::mean(&values).map_err(|e| LabError::new("num_error", e.to_string()))?;
    let mut devs = Vec::with_capacity(n);
    let mut min_v = values[0];
    let mut max_v = values[0];
    for &x in &values {
        devs.push(x - mean);
        min_v = num_f::total_min(min_v, x).map_err(|e| LabError::new("num_error", e.to_string()))?;
        max_v = num_f::total_max(max_v, x).map_err(|e| LabError::new("num_error", e.to_string()))?;
    }
    let sum_sq = red::sum_sq(&devs).map_err(|e| LabError::new("num_error", e.to_string()))?;
    let sigma_overall =
        num_f::sqrt(sum_sq / ((n - 1) as f64)).map_err(|e| LabError::new("num_error", e.to_string()))?;

    // Moving-range within-subgroup sigma estimator: MR_bar / d2(n=2) using real fid-stats::constants(2).
    let spc_c2 = constants(2).map_err(|e| LabError::new("spc_const_error", e.to_string()))?;
    let d2 = spc_c2.row.d2.value();
    let mut mr = Vec::with_capacity(n - 1);
    for w in values.windows(2) {
        mr.push((w[1] - w[0]).abs());
    }
    let mr_bar = red::mean(&mr).map_err(|e| LabError::new("num_error", e.to_string()))?;
    let sigma_within = mr_bar / d2;

    let min_n = (n as u64).min(5);
    let est_within =
        EstimatorId::new("sigma.mr_bar_d2@1").map_err(|e| LabError::new("spc_est_error", e.to_string()))?;
    let est_overall =
        EstimatorId::new("sigma.sample_std@1").map_err(|e| LabError::new("spc_est_error", e.to_string()))?;
    let c_pair = capability(mean, sigma_within, n as u64, Some(lsl), Some(usl), min_n, Family::C, est_within)
        .map_err(|e| LabError::new("cap_error", e.to_string()))?;
    let p_pair = capability(mean, sigma_overall, n as u64, Some(lsl), Some(usl), min_n, Family::P, est_overall)
        .map_err(|e| LabError::new("cap_error", e.to_string()))?;

    let bins = histogram(&values, &BinRule::Sturges).map_err(|e| LabError::new("hist_error", e.to_string()))?;

    let sigma_chart = if sigma_within > 0.0 { sigma_within } else { sigma_overall };
    let ucl = mean + 3.0 * sigma_chart;
    let lcl = mean - 3.0 * sigma_chart;
    let rset = shipped_rule_set(rule_set_name, 1).map_err(|e| LabError::new("ruleset_error", e.to_string()))?;
    let mut violations_arr = Vec::new();
    let mut rules_review = rset.review().as_str().to_string();
    let mut rules_note = String::new();
    if sigma_chart > 0.0 {
        let lines = Lines { centre: mean, ucl, lcl };
        match evaluate_rules(&values, &lines, &rset) {
            Ok(ev) => {
                rules_review = ev.review.as_str().to_string();
                for v in &ev.violations {
                    let mut vo = BTreeMap::new();
                    vo.insert("index".to_string(), c_u64(u64::from(v.index))?);
                    vo.insert("from".to_string(), c_u64(u64::from(v.from))?);
                    vo.insert("to".to_string(), c_u64(u64::from(v.to))?);
                    vo.insert("rule_id".to_string(), c_str(&v.rule_id));
                    vo.insert("set_id".to_string(), c_str(&v.set_id));
                    vo.insert("review".to_string(), c_str(v.review.as_str()));
                    violations_arr.push(CValue::Obj(vo));
                }
            }
            Err(e) => {
                rules_note = format!("run rules not evaluated: {e}");
            }
        }
    } else {
        rules_note = "zero spread: control limits collapse to centre line".to_string();
    }

    let out_of_spec = values.iter().filter(|&&x| x < lsl || x > usl).count();

    let mut hist_o = BTreeMap::new();
    hist_o.insert("rule".to_string(), c_str(bins.rule.to_string()));
    hist_o.insert("edges".to_string(), c_vec_f64(&bins.edges)?);
    let hcounts: Result<Vec<CValue>, LabError> = bins.counts.iter().map(|&c| c_u64(c)).collect();
    hist_o.insert("counts".to_string(), CValue::Arr(hcounts?));

    let mut out = BTreeMap::new();
    out.insert("unit".to_string(), c_str(unit));
    out.insert("n".to_string(), c_usize(n)?);
    out.insert("lsl".to_string(), c_f64(lsl)?);
    out.insert("usl".to_string(), c_f64(usl)?);
    out.insert("mean".to_string(), c_f64(mean)?);
    out.insert("min".to_string(), c_f64(min_v)?);
    out.insert("max".to_string(), c_f64(max_v)?);
    out.insert("sigma_within".to_string(), c_f64(sigma_within)?);
    out.insert("sigma_overall".to_string(), c_f64(sigma_overall)?);
    out.insert("d2_n2".to_string(), c_f64(d2)?);
    out.insert("ucl".to_string(), c_f64(ucl)?);
    out.insert("cl".to_string(), c_f64(mean)?);
    out.insert("lcl".to_string(), c_f64(lcl)?);
    out.insert("cp".to_string(), index_val_cval(c_pair.potential)?);
    out.insert("cpk".to_string(), index_val_cval(c_pair.centred)?);
    out.insert("pp".to_string(), index_val_cval(p_pair.potential)?);
    out.insert("ppk".to_string(), index_val_cval(p_pair.centred)?);
    out.insert("cap_algorithm_id".to_string(), c_str(c_pair.algorithm));
    out.insert("out_of_spec_count".to_string(), c_usize(out_of_spec)?);
    out.insert("rule_set".to_string(), c_str(format!("{rule_set_name}@1")));
    out.insert("rule_set_review".to_string(), c_str(rules_review));
    out.insert("violation_count".to_string(), c_usize(violations_arr.len())?);
    out.insert("violations".to_string(), CValue::Arr(violations_arr));
    if !rules_note.is_empty() {
        out.insert("rules_note".to_string(), c_str(rules_note));
    }
    out.insert("histogram".to_string(), CValue::Obj(hist_o));
    out.insert("values".to_string(), c_vec_f64(&values)?);
    out.insert("standards_ref".to_string(), c_str("ISO 22514; AIAG SPC"));
    Ok(CValue::Obj(out))
}

fn index_val_cval(v: IndexValue) -> Result<CValue, LabError> {
    match v {
        IndexValue::Value(x) => c_f64(x),
        IndexValue::NotApplicable => Ok(c_str("NOT_APPLICABLE")),
        IndexValue::InsufficientData => Ok(c_str("INSUFFICIENT_DATA")),
        IndexValue::UndefinedZeroSpread => Ok(c_str("UNDEFINED_ZERO_SPREAD")),
    }
}
