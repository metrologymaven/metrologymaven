//! `workbench.inspect_part`: End-to-end prismatic part inspection running real Metrology Maven
//! crates (`fid-fit`, `fid-gps`, `fid-num`, `fid-kdec`, `fid-canon`, `fid-report-pdf`, `fid-pkg`).
//!
//! Produces in one deterministic `D0` call:
//! - Certified 3-2-1 tangential planar DRF `[A|B|C]` (`fit.plane.tan_minimax@1.0.0`)
//! - Certified Chebyshev minimum-zone Datum A flatness (`fit.plane.mz@1.0.0`) & fail-closed Bore LSQ cylinder (`fit.cylinder.ls@1.0.0`)
//! - Four GD&T / dimensional evaluations formatted with `fmt.length@1`
//! - 5-entry RFC 8785 SHA-256 hash-chained semantic journal
//! - AS9102 Form 3 starter CSV
//! - Deterministic subsetted-font PDF Inspection Report (`fid-report-pdf`)
//! - Verifiable deterministic ZIP Result Package (`fid-pkg`, verified fail-closed before return)

use std::collections::BTreeMap;
use std::fmt::Write as _;

use fid_canon::{digest_bytes, to_canonical_bytes, CValue};
use fid_fit::contract::{Centred, Fit, FitParams, FittedFeature, Method, PointsView};
use fid_fit::ls_cyl::CylinderLs;
use fid_fit::mz_flat::{fit_mz_plane, output_digest as mz_output_digest, MzFlatResult};
use fid_gps::dmt::{AlgId, DmtKey};
use fid_gps::drf::plane_sim::{build_measured_planar_drf, MeasuredPlane};
use fid_gps::zone::shape::{Pose, ZoneInput, ZoneShape, P3};
use fid_kdec::{NotDecidableReason, Outcome, RuleId};
use fid_num::f as num_f;
use fid_num::fmt::{format as fmt_kernel, FormatSpec, FormatterId, Limits, Precision, Reported, SideOutcome, Unit};
use fid_num::kdec::Decimal;
use fid_pkg::reader::PackageReader;
use fid_pkg::{build_package, EvidenceTier, MemberInput, PackageInput, PkgPath};
use fid_report_pdf::layout::{lay_out, Setup};
use fid_report_pdf::text::FontSet;
use fid_report_pdf::write::write as write_pdf;
use fid_types::Digest;

use crate::json_helpers::{
    c_bool, c_f64, c_str, c_u64, c_usize, c_vec_f64, opt_bool, opt_f64, opt_str, parse_points3d,
};
use crate::workbench::{base64_encode, unit_scale_m};
use crate::LabError;

const DATUM_SIM_ALG: &str = "fit.plane.tan_minimax@1.0.0";
const DATUM_DMT_KEY: &str = "dmt:asme/datum_plane/rmb@1";
const DECISION_RULE_ID: &str = "dr:simple-acceptance";
const MAX_CUSTOM_POINTS: usize = 256;
const MAX_META_LEN: usize = 128;

struct PartJob {
    preset_id: String,
    part_number: String,
    revision: String,
    serial_number: String,
    dialect: String,
    datum_a: Vec<f64>,
    datum_b: Vec<f64>,
    datum_c: Vec<f64>,
    bore_points: Vec<f64>,
    /// Nominal bore axis position in DRF coordinates (metres).
    bore_nominal_drf_xy_m: [f64; 2],
    /// Nominal bore axis position in part coordinates (metres), for 3D visualization.
    bore_nominal_part_xy_m: [f64; 2],
    nominal_diameter_m: f64,
    flatness_limit_m: String,
    diameter_lower_m: String,
    diameter_upper_m: String,
    position_limit_m: String,
    perp_limit_m: String,
}

struct CharEval {
    balloon: u32,
    id: String,
    label: String,
    requirement: String,
    algorithm_id: String,
    nominal_display: String,
    value_m: f64,
    formatted_val: String,
    formatted_mm: String,
    formatter_id: String,
    side: String,
    outcome: Outcome,
    rule_id: String,
    driving_index: Option<u32>,
}

struct JournalRow {
    seq: u64,
    command_id: String,
    prev_hash: Option<Digest>,
    result_digest: Digest,
    entry_hash: Digest,
}

fn c_map<const N: usize>(pairs: [(&str, CValue); N]) -> BTreeMap<String, CValue> {
    pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
}
fn c_obj<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    CValue::Obj(c_map(pairs))
}

/// Runs `workbench.inspect_part` over a named preset (with optional interactive overrides
/// or custom CMM XYZ bore points).
pub fn inspect_part(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let preset = opt_str(params, "preset")?.unwrap_or("manifold_pass");
    let include_artifacts = opt_bool(params, "include_artifacts", true)?;
    let job = build_job(preset, params)?;

    let mut journal: Vec<JournalRow> = Vec::with_capacity(5);

    // Step 1: Canonical job input digest.
    let job_cval = job_to_cvalue(&job)?;
    let job_bytes = canon_bytes(&job_cval)?;
    let points_digest = sha256_digest(&job_bytes)?;
    append_journal(&mut journal, "import.measured_points@1", points_digest)?;

    // Step 2: 3-2-1 Datum Reference Frame via certified tangential planes (fid-gps + fid-fit).
    let sim_alg = AlgId::parse(DATUM_SIM_ALG).map_err(|e| LabError::new("drf_error", e.to_string()))?;
    let dmt_key = DmtKey::parse(DATUM_DMT_KEY).map_err(|e| LabError::new("drf_error", e.to_string()))?;
    let planes = [
        MeasuredPlane { label: "A", xyz: &job.datum_a, nominal_outward: [0.0, 0.0, 1.0] },
        MeasuredPlane { label: "B", xyz: &job.datum_b, nominal_outward: [0.0, -1.0, 0.0] },
        MeasuredPlane { label: "C", xyz: &job.datum_c, nominal_outward: [-1.0, 0.0, 0.0] },
    ];
    let measured_drf = build_measured_planar_drf(&planes, &sim_alg, &dmt_key)
        .map_err(|e| LabError::new("drf_error", e.to_string()))?;
    let drf = measured_drf.drf();
    let drf_origin = drf.origin();
    let drf_axes = drf.axes();
    let drf_bytes = canon_bytes(&drf_cvalue(drf_origin, drf_axes)?)?;
    append_journal(&mut journal, "gdt.build_drf@1", sha256_digest(&drf_bytes)?)?;

    // Step 3: Fit Datum A Chebyshev MZ plane & fail-closed Bore LSQ cylinder (fid-fit).
    let ls_params = FitParams::new(Method::LeastSquares);
    let datum_a_view = PointsView::new(&job.datum_a, None).map_err(|e| LabError::new("fit_error", e.to_string()))?;
    let plane_a_mz = fit_mz_plane(&datum_a_view, &FitParams::new(Method::MinimumZone), None)
        .map_err(|e| LabError::new("fit_error", e.to_string()))?;
    let mz_global_certified = !plane_a_mz.local_optimum_only;
    let mz_width_bound_m = mz_width_error_bound_m(&job.datum_a, &plane_a_mz)?;
    let mz_flat_digest = mz_output_digest(&plane_a_mz).map_err(|e| LabError::new("fit_error", e.to_string()))?;
    let mz_cert_labels: Vec<String> =
        plane_a_mz.critical_points.iter().map(|l| format!("{}:{}", l.point, l.side)).collect();
    // Orient displayed physical high/low sides along Datum A's nominal outward normal (+Z),
    // independent of solver-local RowLabel polarity or sign-normalization flip on near-zero X/Y.
    let datum_a_sign = match plane_a_mz.feature {
        FittedFeature::Plane { n, .. } if n[2] < 0.0 => -1.0,
        _ => 1.0,
    };
    let mz_support_labels: Vec<String> = plane_a_mz
        .critical_points
        .iter()
        .map(|l| {
            let res = datum_a_sign * plane_a_mz.residuals.get(l.point as usize).copied().unwrap_or(0.0);
            format!("{}:{}", l.point, if res >= 0.0 { "hi" } else { "lo" })
        })
        .collect();
    let mz_driving_index = max_abs_residual_index(&plane_a_mz.residuals, plane_a_mz.width);

    // Fail closed on flagged cylinder fits (`suspect_axis || local_optimum_only`) via `CylinderLs`.
    let bore_view = PointsView::new(&job.bore_points, None).map_err(|e| LabError::new("fit_error", e.to_string()))?;
    let cyl_fit =
        CylinderLs.fit(&bore_view, &ls_params, Some(0)).map_err(|e| LabError::new("fit_error", e.to_string()))?;
    let FittedFeature::Cylinder { p: bore_p, d: bore_d, r: bore_r } = cyl_fit.feature else {
        return Err(LabError::new("fit_error", "expected fitted cylinder"));
    };
    let cyl_bytes = canon_bytes(&c_obj([
        ("axis", c_vec_f64(&bore_d)?),
        ("diameter_m", c_f64(2.0 * bore_r)?),
        ("mz_flatness_digest", c_str(mz_flat_digest.to_string())),
        ("point", c_vec_f64(&bore_p)?),
        ("rms_m", c_f64(cyl_fit.stats.rms)?),
    ]))?;
    append_journal(&mut journal, "fit.ls_cylinder@1", sha256_digest(&cyl_bytes)?)?;

    // Step 4: Evaluate 4 GD&T characteristics with certified MZ flatness, ZoneShape, and fmt.length@1.
    let rule_id_str =
        RuleId::parse(DECISION_RULE_ID).map_err(|e| LabError::new("rule_error", e.to_string()))?.to_string();

    let (flat_lim, flat_lbl) = parse_limit_and_mm(&job.flatness_limit_m)?;
    let mut ch1 = eval_char(
        1,
        "CHAR-001",
        "Datum A Flatness",
        format!("Flatness <= {flat_lbl} mm"),
        &plane_a_mz.algorithm.to_string(),
        "0.0000",
        plane_a_mz.width,
        None,
        Some(flat_lim),
        &rule_id_str,
        mz_driving_index,
    )?;
    // Fail closed to Indeterminate when global optimality is unproven OR when the certified
    // numerical enclosure [width - bound, width + bound] straddles the exact decimal limit.
    let w_lo = (plane_a_mz.width - mz_width_bound_m).max(0.0);
    let w_hi = plane_a_mz.width + mz_width_bound_m;
    let flat_spec = FormatSpec {
        formatter: FormatterId::LENGTH_V1,
        unit: Unit::Mm,
        precision: Precision::Decimals(4),
        limits: Some(Limits { lower: None, upper: Some(flat_lim) }),
    };
    let side_lo = fmt_kernel(w_lo, &flat_spec).map_err(|e| LabError::new("format_error", e.to_string()))?.side;
    let side_hi = fmt_kernel(w_hi, &flat_spec).map_err(|e| LabError::new("format_error", e.to_string()))?.side;
    if !mz_global_certified || side_lo != side_hi {
        ch1.outcome = Outcome::Indeterminate;
        ch1.side = "indeterminate".to_string();
    }

    let (dia_lo, dia_lo_lbl) = parse_limit_and_mm(&job.diameter_lower_m)?;
    let (dia_hi, dia_hi_lbl) = parse_limit_and_mm(&job.diameter_upper_m)?;
    let ch2 = eval_char(
        2,
        "CHAR-002",
        "Bore Diameter",
        format!("Dia {dia_lo_lbl}..{dia_hi_lbl} mm"),
        &cyl_fit.algorithm.to_string(),
        &fmt_mm_4(job.nominal_diameter_m)?,
        2.0 * bore_r,
        Some(dia_lo),
        Some(dia_hi),
        &rule_id_str,
        None,
    )?;

    let (axis_lo, axis_hi) = bore_axis_endpoints(&job.bore_points, bore_p, bore_d)?;
    let (nom_x, nom_y) = (job.bore_nominal_drf_xy_m[0], job.bore_nominal_drf_xy_m[1]);
    let nom_origin = std::array::from_fn(|k| drf_origin[k] + nom_x * drf_axes[0][k] + nom_y * drf_axes[1][k]);
    let axis_pair = [axis_lo, axis_hi];

    let pos_usage = ZoneShape::Cylinder
        .usage(&Pose::new(nom_origin, drf_axes[2]), ZoneInput::Points(&axis_pair))
        .map_err(|e| LabError::new("zone_error", e.to_string()))?;
    let (pos_lim, pos_lbl) = parse_limit_and_mm(&job.position_limit_m)?;
    let ch3 = eval_char(
        3,
        "CHAR-003",
        "Bore True Position [A|B|C]",
        format!("Pos Dia {pos_lbl} | A | B | C"),
        "gdt.zone.cylinder@1.0.0",
        "0.0000",
        pos_usage.size_m,
        None,
        Some(pos_lim),
        &rule_id_str,
        Some(pos_usage.driving_index),
    )?;

    let axis_mid = std::array::from_fn(|k| 0.5 * (axis_lo[k] + axis_hi[k]));
    let perp_usage = ZoneShape::Cylinder
        .usage(&Pose::new(axis_mid, drf_axes[2]), ZoneInput::Points(&axis_pair))
        .map_err(|e| LabError::new("zone_error", e.to_string()))?;
    let (perp_lim, perp_lbl) = parse_limit_and_mm(&job.perp_limit_m)?;
    let ch4 = eval_char(
        4,
        "CHAR-004",
        "Bore Perpendicularity [A]",
        format!("Perp Dia {perp_lbl} | A"),
        "gdt.zone.cylinder@1.0.0",
        "0.0000",
        perp_usage.size_m,
        None,
        Some(perp_lim),
        &rule_id_str,
        Some(perp_usage.driving_index),
    )?;

    let chars = vec![ch1, ch2, ch3, ch4];
    let records_cval = records_to_cvalue(&job, &chars)?;
    let records_bytes = canon_bytes(&records_cval)?;
    let records_digest = sha256_digest(&records_bytes)?;
    append_journal(&mut journal, "gdt.evaluate_characteristics@1", records_digest)?;

    // Step 5: Render AS9102 Form 3 CSV + Deterministic PDF Inspection Report (`fid-report-pdf`).
    let form3_csv = render_form3_csv(&job, &chars);
    let csv_digest = sha256_digest(form3_csv.as_bytes())?;

    let pdf_bytes = render_inspection_pdf(&job, &chars, &records_digest)?;
    let pdf_digest = sha256_digest(&pdf_bytes)?;
    append_journal(&mut journal, "report.export_artifacts@1", csv_digest)?;

    let journal_head =
        journal.last().map(|r| r.entry_hash).ok_or_else(|| LabError::new("internal_error", "empty journal"))?;

    // Step 6: Assemble deterministic ZIP Result Package via `fid-pkg` and verify fail-closed!
    let journal_bytes = canon_bytes(&journal_to_cvalue(&journal)?)?;
    let profile_bytes = canon_bytes(&profile_to_cvalue(&job))?;
    let kernel_bytes = canon_bytes(&kernel_to_cvalue(&chars))?;
    let profile_digest = sha256_digest(&profile_bytes)?;
    let kernel_manifest_digest = sha256_digest(&kernel_bytes)?;

    let pkg_input = PackageInput {
        created_by: format!("fid-guide-wasm/{}", env!("CARGO_PKG_VERSION")),
        evidence_tier: EvidenceTier::Points,
        profile_digest,
        kernel_manifest_digest,
        result_count: chars.len() as u64,
        members: vec![
            pkg_member("journal/events.json", "application/json", journal_bytes)?,
            pkg_member("kernel/algorithms.json", "application/json", kernel_bytes)?,
            pkg_member("points/measured.json", "application/json", job_bytes)?,
            pkg_member("profile/spec.json", "application/json", profile_bytes)?,
            pkg_member("results/form3.csv", "text/csv", form3_csv.as_bytes().to_vec())?,
            pkg_member("results/inspection.pdf", "application/pdf", pdf_bytes.clone())?,
            pkg_member("results/records.json", "application/json", records_bytes)?,
        ],
    };
    let built_pkg = build_package(&pkg_input).map_err(|e| LabError::new("pkg_build_error", e.to_string()))?;
    let pkg_bytes = built_pkg.container;
    let pkg_digest = sha256_digest(&pkg_bytes)?;
    let verified_members =
        PackageReader::verify_bytes(&pkg_bytes).map_err(|e| LabError::new("pkg_verify_error", e.to_string()))?;

    let all_conforms = chars.iter().all(|c| matches!(c.outcome, Outcome::Conforms));
    let char_arr: Vec<CValue> = chars.iter().map(|c| char_to_cvalue(c, false)).collect::<Result<_, _>>()?;
    let bore_res_um: Vec<f64> = cyl_fit.residuals.iter().map(|r| *r * 1e6).collect();
    let p3_mm = |p: [f64; 3]| c_vec_f64(&[p[0] * 1e3, p[1] * 1e3, p[2] * 1e3]);
    let geom = c_obj([
        ("datum_a_mm", flat_m_to_mm_arr(&job.datum_a)?),
        ("datum_b_mm", flat_m_to_mm_arr(&job.datum_b)?),
        ("datum_c_mm", flat_m_to_mm_arr(&job.datum_c)?),
        ("bore_points_mm", flat_m_to_mm_arr(&job.bore_points)?),
        ("bore_residuals_um", c_vec_f64(&bore_res_um)?),
        ("bore_rms_um", c_f64(cyl_fit.stats.rms * 1e6)?),
        ("bore_radius_mm", c_f64(bore_r * 1e3)?),
        ("bore_nominal_xy_mm", c_vec_f64(&[job.bore_nominal_part_xy_m[0] * 1e3, job.bore_nominal_part_xy_m[1] * 1e3])?),
        ("bore_axis_lo_mm", p3_mm(axis_lo)?),
        ("bore_axis_hi_mm", p3_mm(axis_hi)?),
        ("drf_origin_mm", p3_mm(drf_origin)?),
        ("drf_axes", CValue::Arr(vec![c_vec_f64(&drf_axes[0])?, c_vec_f64(&drf_axes[1])?, c_vec_f64(&drf_axes[2])?])),
        ("position_driving_end", c_u64(u64::from(pos_usage.driving_index))?),
    ]);
    let mut out = c_map([
        ("preset", c_str(&job.preset_id)),
        ("part_number", c_str(&job.part_number)),
        ("revision", c_str(&job.revision)),
        ("serial_number", c_str(&job.serial_number)),
        ("dialect", c_str(&job.dialect)),
        ("interpretation_status", c_str("provisional")),
        ("standards_ref", c_str("ASME Y14.5-2018; SAE AS9102; ISO 14253-1:2017")),
        ("overall_verdict", c_str(aggregate_verdict(&chars))),
        ("all_conforms", c_bool(all_conforms)),
        ("mz_global_certified", c_bool(mz_global_certified)),
        ("mz_local_optimum_only", c_bool(!mz_global_certified)),
        ("mz_width_bound_m", c_f64(mz_width_bound_m)?),
        ("mz_output_digest", c_str(mz_flat_digest.to_string())),
        ("mz_certificate_points", CValue::Arr(mz_cert_labels.into_iter().map(c_str).collect())),
        ("mz_critical_points", CValue::Arr(mz_support_labels.into_iter().map(c_str).collect())),
        ("verified_members", c_usize(verified_members)?),
        ("journal_head", c_str(journal_head.to_string())),
        ("form3_csv_digest", c_str(csv_digest.to_string())),
        ("pdf_digest", c_str(pdf_digest.to_string())),
        ("pdf_bytes", c_usize(pdf_bytes.len())?),
        ("package_digest", c_str(pkg_digest.to_string())),
        ("package_bytes", c_usize(pkg_bytes.len())?),
        ("characteristics", CValue::Arr(char_arr)),
        ("journal", journal_to_cvalue(&journal)?),
        ("geometry", geom),
    ]);
    if include_artifacts {
        out.extend(c_map([
            ("form3_csv", c_str(form3_csv)),
            ("pdf_base64", c_str(base64_encode(&pdf_bytes))),
            ("package_zip_base64", c_str(base64_encode(&pkg_bytes))),
        ]));
    }
    Ok(CValue::Obj(out))
}

fn build_job(preset: &str, params: &BTreeMap<String, CValue>) -> Result<PartJob, LabError> {
    #[rustfmt::skip]
    let (def_pn, def_rev, def_sn, def_dx_um, def_dy_um, def_dr_um, def_tilt_mrad, def_ripple_um, def_saddle_um, def_flat_m, def_dlo_m, def_dhi_m, def_pos_m, def_perp_m) = match preset {
        "manifold_pass" => ("MM-BRKT-001", "A", "SN-2026-0001", 6.0, 3.0, 2.0, 0.05, 1.0, 2.0, "0.000025", "0.019980", "0.020020", "0.000050", "0.000030"),
        "housing_fail_pos" => ("BH-4402-B", "C", "SN-2026-0142", 32.0, -14.0, 7.0, 2.40, 3.5, 4.0, "0.000025", "0.019980", "0.020020", "0.000050", "0.000030"),
        "valve_tight" => ("HV-910-C", "B", "SN-2026-0088", 8.0, 4.0, -5.0, 0.45, 2.0, 9.0, "0.000015", "0.019992", "0.020008", "0.000025", "0.000015"),
        other => {
            return Err(LabError::new(
                "invalid_preset",
                format!("unknown inspect preset `{other}` (use manifold_pass, housing_fail_pos, or valve_tight)"),
            ));
        }
    };

    let part_number = opt_bounded_str(params, "part_number", def_pn)?;
    let revision = opt_bounded_str(params, "revision", def_rev)?;
    let serial_number = opt_bounded_str(params, "serial_number", def_sn)?;
    let dialect = opt_bounded_str(params, "dialect", "ASME Y14.5-2018")?;

    let dx_um = opt_f64(params, "bore_dx_um")?.unwrap_or(def_dx_um);
    let dy_um = opt_f64(params, "bore_dy_um")?.unwrap_or(def_dy_um);
    let dr_um = opt_f64(params, "bore_dr_um")?.unwrap_or(def_dr_um);
    let tilt_mrad = opt_f64(params, "bore_tilt_mrad")?.unwrap_or(def_tilt_mrad);
    let ripple_um = opt_f64(params, "bore_ripple_um")?.unwrap_or(def_ripple_um);
    let saddle_um = opt_f64(params, "datum_a_saddle_um")?.unwrap_or(def_saddle_um);

    for (name, val, lim) in [
        ("bore_dx_um", dx_um, 500.0),
        ("bore_dy_um", dy_um, 500.0),
        ("bore_dr_um", dr_um, 500.0),
        ("bore_tilt_mrad", tilt_mrad, 50.0),
        ("bore_ripple_um", ripple_um, 200.0),
        ("datum_a_saddle_um", saddle_um, 200.0),
    ] {
        if val.abs() > lim {
            return Err(LabError::new("param_out_of_range", format!("`{name}` magnitude exceeds {lim}")));
        }
    }

    // Smooth symmetric bilinear saddle on Datum A (non-degenerate 2-2 corner supports, zero rocking,
    // natively globally certified by `fit.plane.mz@1.0.0` with exact Z-span = 2 * |saddle_um|).
    const SADDLE_U: [f64; 4] = [-1.0, -0.25, 0.25, 1.0];
    let datum_a: Vec<f64> = (0..4)
        .flat_map(|ix| {
            (0..4).flat_map(move |iy| {
                [
                    0.010 + (ix as f64) * 0.025,
                    0.010 + (iy as f64) * 0.020,
                    -(saddle_um * 1e-6) * (1.0 - SADDLE_U[ix] * SADDLE_U[iy]),
                ]
            })
        })
        .collect();
    let datum_b: Vec<f64> = (0..3)
        .flat_map(|ix| {
            (0..3).flat_map(move |iz| {
                [0.015 + (ix as f64) * 0.035, 0.000_001 * (((ix + iz) % 3) as f64), -0.005 - (iz as f64) * 0.010]
            })
        })
        .collect();
    let datum_c: Vec<f64> = (0..3)
        .flat_map(|iy| {
            (0..3).flat_map(move |iz| {
                [0.000_001 * (((iy + iz) % 2) as f64), 0.015 + (iy as f64) * 0.025, -0.005 - (iz as f64) * 0.010]
            })
        })
        .collect();

    let bore_points = if params.contains_key("bore_points") {
        let scale = unit_scale_m(opt_str(params, "unit")?.unwrap_or("mm"))?;
        let pts = parse_points3d(params, "bore_points", MAX_CUSTOM_POINTS)?;
        if pts.len() < 6 {
            return Err(LabError::new("too_few_points", "custom bore_points requires at least 6 3D points"));
        }
        pts.into_iter().flat_map(|p| [p[0] * scale, p[1] * scale, p[2] * scale]).collect()
    } else {
        synth_bore_points(
            [0.050 + dx_um * 1e-6, 0.040 + dy_um * 1e-6],
            0.010 + dr_um * 1e-6,
            tilt_mrad * 1e-3,
            ripple_um * 1e-6,
        )?
    };

    let flatness_limit_m = opt_limit_m(params, "flatness_limit_mm", def_flat_m)?;
    let position_limit_m = opt_limit_m(params, "position_limit_mm", def_pos_m)?;
    let perp_limit_m = opt_limit_m(params, "perp_limit_mm", def_perp_m)?;
    let (diameter_lower_m, diameter_upper_m) = if let Some(tol_mm) = opt_decimal_mm(params, "diameter_tol_mm", 2)? {
        exact_mm_plus_minus_to_m(20, tol_mm)?
    } else {
        (def_dlo_m.to_string(), def_dhi_m.to_string())
    };

    Ok(PartJob {
        preset_id: preset.to_string(),
        part_number,
        revision,
        serial_number,
        dialect,
        datum_a,
        datum_b,
        datum_c,
        bore_points,
        // Outward normals A=+Z, B=-Y, C=-X give DRF x=-X, y=-Y, z=+Z, so (+50,+40)mm -> (-50,-40)mm.
        bore_nominal_drf_xy_m: [-0.050, -0.040],
        bore_nominal_part_xy_m: [0.050, 0.040],
        nominal_diameter_m: 0.020,
        flatness_limit_m,
        diameter_lower_m,
        diameter_upper_m,
        position_limit_m,
        perp_limit_m,
    })
}

fn opt_bounded_str(params: &BTreeMap<String, CValue>, key: &str, default: &str) -> Result<String, LabError> {
    let val = opt_str(params, key)?.unwrap_or(default);
    if val.len() > MAX_META_LEN {
        return Err(LabError::new("param_out_of_range", format!("`{key}` exceeds {MAX_META_LEN} bytes")));
    }
    Ok(val.to_string())
}

fn opt_decimal_mm(params: &BTreeMap<String, CValue>, key: &str, max_mm: u128) -> Result<Option<Decimal>, LabError> {
    let dec = match params.get(key) {
        None | Some(CValue::Null) => return Ok(None),
        Some(CValue::Str(s)) => Decimal::parse(s.trim()).map_err(|e| LabError::new("invalid_param", e.to_string()))?,
        _ => {
            return Err(LabError::new(
                "invalid_param",
                format!("`{key}` must be an exact decimal string in mm to preserve authored precision"),
            ));
        }
    };
    let hi = Decimal::new(false, max_mm, 0).map_err(|e| LabError::new("limit_error", e.to_string()))?;
    if dec <= Decimal::ZERO || dec > hi {
        return Err(LabError::new("invalid_param", format!("`{key}` must be in (0, {max_mm}] mm")));
    }
    Ok(Some(dec))
}

fn decimal_to_plain(d: Decimal) -> String {
    if d.is_zero() {
        return "0".to_string();
    }
    let sign = if d.is_negative() { "-" } else { "" };
    let t = d.coeff().to_string();
    let pos = (t.len() as i32) + d.exp10();
    let out = if pos <= 0 {
        format!("{sign}0.{}{t}", "0".repeat((-pos) as usize))
    } else if (pos as usize) >= t.len() {
        format!("{sign}{t}{}", "0".repeat((pos as usize) - t.len()))
    } else {
        format!("{sign}{}.{}", &t[..pos as usize], &t[pos as usize..])
    };
    if out.contains('.') {
        out.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        out
    }
}

fn opt_limit_m(params: &BTreeMap<String, CValue>, key_mm: &str, default_m: &str) -> Result<String, LabError> {
    if let Some(mm) = opt_decimal_mm(params, key_mm, 5)? {
        let m = mm.shift10(-3).map_err(|e| LabError::new("invalid_param", e.to_string()))?;
        Ok(decimal_to_plain(m))
    } else {
        Ok(default_m.to_string())
    }
}

fn exact_mm_plus_minus_to_m(nom_mm: u128, tol_mm: Decimal) -> Result<(String, String), LabError> {
    let (lo_mm, hi_mm) = if tol_mm.exp10() >= 0 {
        let e = u32::try_from(tol_mm.exp10()).map_err(|_| LabError::new("invalid_param", "tol exponent"))?;
        let tol_i = 10_u128
            .checked_pow(e)
            .and_then(|s| tol_mm.coeff().checked_mul(s))
            .ok_or_else(|| LabError::new("invalid_param", "diameter_tol_mm overflow"))?;
        let lo_c = nom_mm.checked_sub(tol_i).ok_or_else(|| LabError::new("invalid_param", "diameter underflow"))?;
        let hi_c = nom_mm.checked_add(tol_i).ok_or_else(|| LabError::new("invalid_param", "diameter overflow"))?;
        (
            Decimal::new(false, lo_c, 0).map_err(|e| LabError::new("limit_error", e.to_string()))?,
            Decimal::new(false, hi_c, 0).map_err(|e| LabError::new("limit_error", e.to_string()))?,
        )
    } else {
        let k = (-tol_mm.exp10()) as u32;
        if k > 36 {
            return Err(LabError::new("invalid_param", "diameter_tol_mm exceeds 36-decimal precision limit"));
        }
        let scale = 10_u128.pow(k);
        let nom_scaled = nom_mm * scale;
        let lo_c = nom_scaled
            .checked_sub(tol_mm.coeff())
            .ok_or_else(|| LabError::new("invalid_param", "diameter underflow"))?;
        let hi_c = nom_scaled
            .checked_add(tol_mm.coeff())
            .ok_or_else(|| LabError::new("invalid_param", "diameter overflow"))?;
        (
            Decimal::new(false, lo_c, -(k as i32)).map_err(|e| LabError::new("limit_error", e.to_string()))?,
            Decimal::new(false, hi_c, -(k as i32)).map_err(|e| LabError::new("limit_error", e.to_string()))?,
        )
    };
    let lo_m = lo_mm.shift10(-3).map_err(|e| LabError::new("limit_error", e.to_string()))?;
    let hi_m = hi_mm.shift10(-3).map_err(|e| LabError::new("limit_error", e.to_string()))?;
    Ok((decimal_to_plain(lo_m), decimal_to_plain(hi_m)))
}

fn synth_bore_points(
    center_xy_m: [f64; 2],
    radius_m: f64,
    tilt_x_rad: f64,
    radial_ripple_m: f64,
) -> Result<Vec<f64>, LabError> {
    let mut pts = Vec::with_capacity(36 * 3);
    for (rz_idx, &z) in [-0.005, -0.015, -0.025].iter().enumerate() {
        for k in 0..12 {
            let theta = (k as f64) * (core::f64::consts::TAU / 12.0);
            let r = radius_m + if (k + rz_idx) % 2 == 0 { radial_ripple_m } else { -radial_ripple_m };
            let ct = num_f::cos(theta).map_err(|e| LabError::new("num_error", e.to_string()))?;
            let st = num_f::sin(theta).map_err(|e| LabError::new("num_error", e.to_string()))?;
            pts.extend_from_slice(&[center_xy_m[0] + tilt_x_rad * (z + 0.015) + r * ct, center_xy_m[1] + r * st, z]);
        }
    }
    Ok(pts)
}

#[allow(clippy::too_many_arguments)]
fn eval_char(
    balloon: u32,
    id: &str,
    label: &str,
    requirement: String,
    algorithm_id: &str,
    nominal_display: &str,
    value_m: f64,
    lower: Option<Decimal>,
    upper: Option<Decimal>,
    rule_id_str: &str,
    driving_index: Option<u32>,
) -> Result<CharEval, LabError> {
    let spec = FormatSpec {
        formatter: FormatterId::LENGTH_V1,
        unit: Unit::Mm,
        precision: Precision::Decimals(4),
        limits: Some(Limits { lower, upper }),
    };
    let reported: Reported = fmt_kernel(value_m, &spec).map_err(|e| LabError::new("format_error", e.to_string()))?;
    let (outcome, side) = match reported.side {
        SideOutcome::Within => (Outcome::Conforms, "within"),
        SideOutcome::NoLimits => (Outcome::Indeterminate, "no_limits"),
        SideOutcome::AboveUpper => (Outcome::Nonconforms, "above"),
        SideOutcome::BelowLower => (Outcome::Nonconforms, "below"),
        SideOutcome::Undecidable => (Outcome::NotDecidable(NotDecidableReason::RuleMissing), "undecidable"),
    };
    let formatted_val = reported.value;
    let formatted_mm = format!("{formatted_val} mm");
    Ok(CharEval {
        balloon,
        id: id.to_string(),
        label: label.to_string(),
        requirement,
        algorithm_id: algorithm_id.to_string(),
        nominal_display: nominal_display.to_string(),
        value_m,
        formatted_val,
        formatted_mm,
        formatter_id: "fmt.length@1".to_string(),
        side: side.to_string(),
        outcome,
        rule_id: rule_id_str.to_string(),
        driving_index,
    })
}

fn render_inspection_pdf(job: &PartJob, chars: &[CharEval], records_digest: &Digest) -> Result<Vec<u8>, LabError> {
    let report_cval = build_resolved_report(job, chars, records_digest);
    let report_bytes = canon_bytes(&report_cval)?;
    let report_digest = sha256_digest(&report_bytes)?;
    let fonts = FontSet::bundled().map_err(|e| LabError::new("pdf_font_error", e.to_string()))?;
    let layout = lay_out(&report_cval, &Setup::default(), &fonts)
        .map_err(|e| LabError::new("pdf_layout_error", e.to_string()))?;

    let meta_bytes = canon_bytes(&c_obj([
        ("format", c_str("metrologymaven.workbench.pdf/1")),
        ("part_number", c_str(&job.part_number)),
        ("records_digest", c_str(records_digest.to_string())),
        ("renderer", c_str("fid-report-pdf")),
        ("revision", c_str(&job.revision)),
        ("serial_number", c_str(&job.serial_number)),
    ]))?;
    let meta_str = std::str::from_utf8(&meta_bytes).map_err(|e| LabError::new("pdf_meta_error", e.to_string()))?;

    write_pdf(&layout, &fonts, &report_digest, meta_str).map_err(|e| LabError::new("pdf_write_error", e.to_string()))
}

fn build_resolved_report(job: &PartJob, chars: &[CharEval], records_digest: &Digest) -> CValue {
    let blk = |id: &str, kind: &str, payload: CValue| {
        c_obj([
            ("frame", CValue::Null),
            ("id", c_str(id)),
            ("kind", c_str(kind)),
            ("kind_version", c_str("1")),
            ("payload", payload),
        ])
    };
    let text_blk = |id: &str, key: &str, text: &str| {
        blk(id, "text", c_obj([("key", c_str(key)), ("schema", c_str("resolved_text@1")), ("text", c_str(text))]))
    };
    let cell_t = |s: &str| c_obj([("kind", c_str("text")), ("text", c_str(s))]);
    let arr = |xs: &[&str]| CValue::Arr(xs.iter().map(|s| c_str(*s)).collect());
    let rows: Vec<CValue> = chars
        .iter()
        .map(|c| {
            let val = c_obj([
                ("canonical", c_str(&c.formatted_val)),
                ("display", c_str(&c.formatted_val)),
                ("formatter", c_str("fmt.length@1")),
                ("labels", arr(&["UEC-0", "interpretation: provisional"])),
                ("markers", CValue::Arr(vec![])),
                ("side", c_str(&c.side)),
                ("unit", c_str("mm")),
            ]);
            let out_c = c_obj([
                ("labels", arr(&["interpretation: provisional"])),
                ("rule", c_str(&c.rule_id)),
                ("text", c_str(outcome_label(&c.outcome))),
            ]);
            CValue::Arr(vec![
                cell_t(&format!("{} ({})", c.balloon, c.id)),
                cell_t(&c.label),
                cell_t(&c.requirement),
                c_obj([("kind", c_str("value")), ("value", val)]),
                c_obj([("kind", c_str("outcome")), ("outcome", out_c)]),
            ])
        })
        .collect();
    let table_blk = blk(
        "blk-table-form3",
        "table",
        c_obj([
            ("header", arr(&["Balloon", "Characteristic", "Requirement", "Measured", "Outcome"])),
            ("rows", CValue::Arr(rows)),
            ("schema", c_str("resolved_table@1")),
        ]),
    );
    let hdr = format!(
        "Part: {}  Rev: {}  Serial: {}  Dialect: {}  Overall: {}",
        job.part_number,
        job.revision,
        job.serial_number,
        job.dialect,
        aggregate_verdict(chars)
    );
    let prov = format!("Deterministic PDF rendered by fid-report-pdf (bundled subsetted fonts, zero timestamps). Datum frame [A|B|C] simulated via {DATUM_SIM_ALG} (D-045 provisional interpretation). Records SHA-256: {records_digest}");
    let blocks = vec![
        text_blk("blk-title", "rpt.workbench.heading", "Metrology Maven First-Article Inspection Report"),
        text_blk("blk-part", "rpt.workbench.part", &hdr),
        table_blk,
        text_blk("blk-prov", "rpt.workbench.provenance", &prov),
    ];
    let page = c_obj([("blocks", CValue::Arr(blocks)), ("id", c_str("page-1"))]);
    c_obj([
        ("digest", c_str(records_digest.to_string())),
        ("pages", CValue::Arr(vec![page])),
        ("schema", c_str("resolved_report@1")),
        ("schema_version", c_str("1")),
    ])
}

fn render_form3_csv(job: &PartJob, chars: &[CharEval]) -> String {
    let mut out = String::from("balloon,char_id,part_number,revision,serial_number,characteristic,requirement,result,formatter,side,outcome,rule_id,uec,evaluation_basis,algorithm_id,interpretation\n");
    for c in chars {
        let cells = [
            c.id.as_str(),
            &job.part_number,
            &job.revision,
            &job.serial_number,
            &c.label,
            &c.requirement,
            &c.formatted_mm,
            &c.formatter_id,
            &c.side,
            outcome_label(&c.outcome),
            &c.rule_id,
            "UEC-0",
            "POINTS",
            &c.algorithm_id,
            "provisional",
        ];
        let _ = writeln!(out, "{},{}", c.balloon, cells.map(csv_cell).join(","));
    }
    out
}

fn aggregate_verdict(chars: &[CharEval]) -> &'static str {
    if !chars.is_empty() && chars.iter().all(|c| matches!(c.outcome, Outcome::Conforms)) {
        "CONFORMS"
    } else if chars.iter().any(|c| matches!(c.outcome, Outcome::Nonconforms)) {
        "NONCONFORMS"
    } else {
        "INDETERMINATE"
    }
}

fn csv_cell(s: &str) -> String {
    let mut cleaned: String =
        s.chars().map(|c| if c.is_control() || fid_types::text::is_forbidden_char(c) { ' ' } else { c }).collect();
    if matches!(cleaned.trim_start().as_bytes().first(), Some(b'=' | b'+' | b'-' | b'@')) {
        cleaned.insert(0, '\'');
    }
    if cleaned.contains([',', '"']) {
        format!("\"{}\"", cleaned.replace('"', "\"\""))
    } else {
        cleaned
    }
}

fn outcome_label(o: &Outcome) -> &'static str {
    match o {
        Outcome::Conforms => "conforms",
        Outcome::Nonconforms => "nonconforms",
        Outcome::Indeterminate => "indeterminate",
        Outcome::NotDecidable(_) => "not_decidable",
    }
}

fn bore_axis_endpoints(flat_xyz: &[f64], p0: P3, d: P3) -> Result<(P3, P3), LabError> {
    let (mut t_min, mut t_max) = (f64::INFINITY, f64::NEG_INFINITY);
    for p in flat_xyz.as_chunks::<3>().0 {
        let t = ((p[0] - p0[0]) * d[0] + (p[1] - p0[1]) * d[1]) + (p[2] - p0[2]) * d[2];
        if !t.is_finite() {
            return Err(LabError::new("zone_error", "non-finite axial projection"));
        }
        t_min = t_min.min(t);
        t_max = t_max.max(t);
    }
    if !t_min.is_finite() || !t_max.is_finite() {
        return Err(LabError::new("zone_error", "empty bore point set"));
    }
    let at = |t: f64| [p0[0] + t * d[0], p0[1] + t * d[1], p0[2] + t * d[2]];
    Ok((at(t_min), at(t_max)))
}

fn flat_m_to_mm_arr(flat: &[f64]) -> Result<CValue, LabError> {
    let out: Vec<CValue> = flat
        .as_chunks::<3>()
        .0
        .iter()
        .map(|c| c_vec_f64(&[c[0] * 1e3, c[1] * 1e3, c[2] * 1e3]))
        .collect::<Result<_, _>>()?;
    Ok(CValue::Arr(out))
}

fn fmt_mm_4(val_m: f64) -> Result<String, LabError> {
    let spec = FormatSpec {
        formatter: FormatterId::LENGTH_V1,
        unit: Unit::Mm,
        precision: Precision::Decimals(4),
        limits: None,
    };
    Ok(fmt_kernel(val_m, &spec).map_err(|e| LabError::new("format_error", e.to_string()))?.value)
}

fn parse_limit_and_mm(metres: &str) -> Result<(Decimal, String), LabError> {
    let dec = Decimal::parse(metres).map_err(|e| LabError::new("limit_error", e.to_string()))?;
    let mut mm = decimal_to_plain(dec.shift10(3).map_err(|e| LabError::new("limit_error", e.to_string()))?);
    match mm.split_once('.') {
        Some((_, f)) if f.len() < 3 => mm.push_str(&"0".repeat(3 - f.len())),
        None => mm.push_str(".000"),
        _ => {}
    }
    Ok((dec, mm))
}

fn pkg_member(path: &str, media_type: &str, body: Vec<u8>) -> Result<MemberInput, LabError> {
    let p = PkgPath::parse(path).map_err(|e| LabError::new("pkg_path_error", e.to_string()))?;
    Ok(MemberInput { path: p, media_type: media_type.to_string(), body })
}

fn canon_bytes(v: &CValue) -> Result<Vec<u8>, LabError> {
    to_canonical_bytes(v).map_err(|e| LabError::new("canonical_error", e.to_string()))
}

fn sha256_digest(bytes: &[u8]) -> Result<Digest, LabError> {
    Digest::parse(&digest_bytes(bytes).to_string()).map_err(|e| LabError::new("digest_error", e.to_string()))
}

fn append_journal(journal: &mut Vec<JournalRow>, cmd: &str, result_digest: Digest) -> Result<(), LabError> {
    let seq = (journal.len() as u64) + 1;
    let prev_hash = journal.last().map(|r| r.entry_hash);
    let prev_val = prev_hash.map_or(CValue::Null, |h| c_str(h.to_string()));
    let payload = c_obj([
        ("command_id", c_str(cmd)),
        ("prev_hash", prev_val),
        ("result_digest", c_str(result_digest.to_string())),
        ("seq", c_u64(seq)?),
    ]);
    let entry_hash = sha256_digest(&canon_bytes(&payload)?)?;
    journal.push(JournalRow { seq, command_id: cmd.to_string(), prev_hash, result_digest, entry_hash });
    Ok(())
}

fn journal_to_cvalue(journal: &[JournalRow]) -> Result<CValue, LabError> {
    let mut arr = Vec::with_capacity(journal.len());
    for e in journal {
        arr.push(c_obj([
            ("command_id", c_str(&e.command_id)),
            ("entry_hash", c_str(e.entry_hash.to_string())),
            ("prev_hash", e.prev_hash.map_or(CValue::Null, |h| c_str(h.to_string()))),
            ("result_digest", c_str(e.result_digest.to_string())),
            ("seq", c_u64(e.seq)?),
        ]));
    }
    Ok(CValue::Arr(arr))
}

fn job_to_cvalue(job: &PartJob) -> Result<CValue, LabError> {
    Ok(c_obj([
        ("bore_nominal_xy_m", c_vec_f64(&job.bore_nominal_drf_xy_m)?),
        ("bore_points", c_vec_f64(&job.bore_points)?),
        ("datum_a", c_vec_f64(&job.datum_a)?),
        ("datum_b", c_vec_f64(&job.datum_b)?),
        ("datum_c", c_vec_f64(&job.datum_c)?),
        ("dialect", c_str(&job.dialect)),
        ("diameter_lower_m", c_str(&job.diameter_lower_m)),
        ("diameter_upper_m", c_str(&job.diameter_upper_m)),
        ("flatness_limit_m", c_str(&job.flatness_limit_m)),
        ("part_number", c_str(&job.part_number)),
        ("perp_limit_m", c_str(&job.perp_limit_m)),
        ("position_limit_m", c_str(&job.position_limit_m)),
        ("revision", c_str(&job.revision)),
        ("serial_number", c_str(&job.serial_number)),
    ]))
}

fn drf_cvalue(origin: [f64; 3], axes: [[f64; 3]; 3]) -> Result<CValue, LabError> {
    Ok(c_obj([
        ("axes", CValue::Arr(vec![c_vec_f64(&axes[0])?, c_vec_f64(&axes[1])?, c_vec_f64(&axes[2])?])),
        ("origin", c_vec_f64(&origin)?),
    ]))
}

fn char_to_cvalue(c: &CharEval, for_records: bool) -> Result<CValue, LabError> {
    let mut m = c_map([
        ("algorithm_id", c_str(&c.algorithm_id)),
        ("balloon", c_u64(u64::from(c.balloon))?),
        ("formatted_mm", c_str(&c.formatted_mm)),
        ("formatter_id", c_str(&c.formatter_id)),
        ("id", c_str(&c.id)),
        ("label", c_str(&c.label)),
        ("outcome", c_str(outcome_label(&c.outcome))),
        ("requirement", c_str(&c.requirement)),
        ("rule_id", c_str(&c.rule_id)),
        ("side", c_str(&c.side)),
        ("uec", c_str("UEC-0")),
    ]);
    if for_records {
        m.extend(c_map([
            ("evaluation_basis", c_str("POINTS")),
            ("nominal_display", c_str(&c.nominal_display)),
            ("value_m", c_f64(c.value_m)?),
        ]));
    } else {
        m.insert("value_mm".to_string(), c_f64(c.value_m * 1e3)?);
        if let Some(di) = c.driving_index {
            m.insert("driving_index".to_string(), c_u64(u64::from(di))?);
        }
    }
    Ok(CValue::Obj(m))
}

fn records_to_cvalue(job: &PartJob, chars: &[CharEval]) -> Result<CValue, LabError> {
    let rows: Vec<CValue> = chars.iter().map(|c| char_to_cvalue(c, true)).collect::<Result<_, _>>()?;
    Ok(c_obj([
        ("characteristics", CValue::Arr(rows)),
        ("dialect", c_str(&job.dialect)),
        ("part_number", c_str(&job.part_number)),
        ("revision", c_str(&job.revision)),
        ("serial_number", c_str(&job.serial_number)),
    ]))
}

fn profile_to_cvalue(job: &PartJob) -> CValue {
    c_obj([
        ("decision_rule", c_str(DECISION_RULE_ID)),
        ("dialect", c_str(&job.dialect)),
        ("dmt_key", c_str(DATUM_DMT_KEY)),
        ("profile", c_str("metrologymaven.workbench.inspect/1")),
    ])
}

fn mz_width_error_bound_m(flat_xyz: &[f64], mz: &MzFlatResult) -> Result<f64, LabError> {
    let mut max_coord = 0.0_f64;
    for &c in flat_xyz {
        max_coord = num_f::total_max(max_coord, c.abs()).map_err(|e| LabError::new("num_error", e.to_string()))?;
    }
    if let Some(cert) = &mz.certificate {
        let view = PointsView::new(flat_xyz, None).map_err(|e| LabError::new("fit_error", e.to_string()))?;
        let centred = Centred::new(&view).map_err(|e| LabError::new("fit_error", e.to_string()))?;
        let cert_gap = centred
            .map()
            .inverse_length(mz.form_scale * cert.value_bound())
            .map_err(|e| LabError::new("fit_error", e.to_string()))?;
        return Ok(cert_gap + 32.0 * f64::EPSILON * max_coord.max(mz.width));
    }
    let FittedFeature::Plane { p, n } = mz.feature else {
        return Ok(16.0 * f64::EPSILON * max_coord.max(1.0));
    };
    let (mut d_min, mut d_max) = (f64::INFINITY, f64::NEG_INFINITY);
    for pt in flat_xyz.as_chunks::<3>().0 {
        let d = ((pt[0] - p[0]) * n[0] + (pt[1] - p[1]) * n[1]) + (pt[2] - p[2]) * n[2];
        d_min = num_f::total_min(d_min, d).map_err(|e| LabError::new("num_error", e.to_string()))?;
        d_max = num_f::total_max(d_max, d).map_err(|e| LabError::new("num_error", e.to_string()))?;
    }
    let raw_span = d_max - d_min;
    Ok(if raw_span == 0.0 { 0.0 } else { raw_span.max(16.0 * f64::EPSILON * max_coord) })
}

fn max_abs_residual_index(residuals: &[f64], width_m: f64) -> Option<u32> {
    if width_m == 0.0 || residuals.is_empty() {
        return None;
    }
    let (mut best_i, mut best_a) = (0usize, -1.0_f64);
    for (i, &r) in residuals.iter().enumerate() {
        if num_f::total_cmp(r.abs(), best_a) == Ok(core::cmp::Ordering::Greater) {
            (best_i, best_a) = (i, r.abs());
        }
    }
    u32::try_from(best_i).ok()
}

fn kernel_to_cvalue(chars: &[CharEval]) -> CValue {
    let mut algs: std::collections::BTreeSet<String> = [DATUM_SIM_ALG.to_string(), "fmt.length@1".to_string()].into();
    algs.extend(chars.iter().map(|c| c.algorithm_id.clone()));
    c_obj([
        ("algorithms", CValue::Arr(algs.into_iter().map(c_str).collect())),
        ("determinism_class", c_str("D0")),
        ("kernel", c_str("fid-fit+fid-gps+fid-num+fid-report-pdf+fid-pkg")),
    ])
}
