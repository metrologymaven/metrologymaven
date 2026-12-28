//! `workbench.inspect_part`: End-to-end prismatic part inspection running real Metrology Maven
//! crates (`fid-fit`, `fid-gps`, `fid-num`, `fid-kdec`, `fid-canon`, `fid-report-pdf`, `fid-pkg`).
//!
//! Produces in one deterministic `D0` call:
//! - Certified 3-2-1 tangential planar DRF `[A|B|C]` (`fit.plane.tan_minimax@1.0.0`)
//! - Least-squares Datum A plane & Bore cylinder fits + per-point radial residuals
//! - Four GD&T / dimensional evaluations formatted with `fmt.length@1`
//! - 5-entry RFC 8785 SHA-256 hash-chained semantic journal
//! - AS9102 Form 3 starter CSV
//! - Deterministic subsetted-font PDF Inspection Report (`fid-report-pdf`)
//! - Verifiable deterministic ZIP Result Package (`fid-pkg`, verified fail-closed before return)

use std::collections::BTreeMap;
use std::fmt::Write as _;

use fid_canon::{digest_bytes, to_canonical_bytes, CValue};
use fid_fit::contract::{Fit, FitParams, FittedFeature, Method, PointsView};
use fid_fit::ls_cyl::{fit_cylinder, CylinderFit};
use fid_fit::ls_lin::PlaneLs;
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

    // Step 3: Fit Datum A LSQ plane & Bore LSQ cylinder (fid-fit).
    let ls_params = FitParams::new(Method::LeastSquares);
    let datum_a_view = PointsView::new(&job.datum_a, None).map_err(|e| LabError::new("fit_error", e.to_string()))?;
    let plane_a_fit =
        PlaneLs.fit(&datum_a_view, &ls_params, None).map_err(|e| LabError::new("fit_error", e.to_string()))?;
    let (plane_a_point, plane_a_normal) = match &plane_a_fit.feature {
        FittedFeature::Plane { p, n } => (*p, *n),
        _ => return Err(LabError::new("fit_error", "expected fitted plane")),
    };

    let bore_view = PointsView::new(&job.bore_points, None).map_err(|e| LabError::new("fit_error", e.to_string()))?;
    let cyl_fit: CylinderFit =
        fit_cylinder(&bore_view, &ls_params, Some(0)).map_err(|e| LabError::new("fit_error", e.to_string()))?;
    let (bore_p, bore_d, bore_r) = match &cyl_fit.result.feature {
        FittedFeature::Cylinder { p, d, r } => (*p, *d, *r),
        _ => return Err(LabError::new("fit_error", "expected fitted cylinder")),
    };
    let mut cyl_obj = BTreeMap::new();
    cyl_obj.insert("axis".to_string(), c_vec_f64(&bore_d)?);
    cyl_obj.insert("diameter_m".to_string(), c_f64(2.0 * bore_r)?);
    cyl_obj.insert("point".to_string(), c_vec_f64(&bore_p)?);
    cyl_obj.insert("rms_m".to_string(), c_f64(cyl_fit.result.stats.rms)?);
    let cyl_bytes = canon_bytes(&CValue::Obj(cyl_obj))?;
    append_journal(&mut journal, "fit.ls_cylinder@1", sha256_digest(&cyl_bytes)?)?;

    // Step 4: Evaluate 4 GD&T characteristics with closed-form ZoneShape & fmt.length@1.
    let rule_id = RuleId::parse(DECISION_RULE_ID).map_err(|e| LabError::new("rule_error", e.to_string()))?;
    let rule_id_str = rule_id.to_string();

    let datum_a_pts = triples_to_p3(&job.datum_a);
    let flat_pose = Pose::new(plane_a_point, plane_a_normal);
    let flat_usage = ZoneShape::TwoPlanes
        .usage(&flat_pose, ZoneInput::Points(&datum_a_pts))
        .map_err(|e| LabError::new("zone_error", e.to_string()))?;
    let (flat_lim, flat_lbl) = parse_limit_and_mm(&job.flatness_limit_m)?;
    let ch1 = eval_char(
        1,
        "CHAR-001",
        "Datum A Flatness",
        format!("Flatness <= {flat_lbl} mm"),
        "gdt.zone.two_planes@1.0.0",
        "0.0000",
        flat_usage.size_m,
        None,
        Some(flat_lim),
        &rule_id_str,
        Some(flat_usage.driving_index),
    )?;

    let bore_dia_m = 2.0 * bore_r;
    let (dia_lo, dia_lo_lbl) = parse_limit_and_mm(&job.diameter_lower_m)?;
    let (dia_hi, dia_hi_lbl) = parse_limit_and_mm(&job.diameter_upper_m)?;
    let nom_dia_fmt = fmt_mm_4(job.nominal_diameter_m)?;
    let ch2 = eval_char(
        2,
        "CHAR-002",
        "Bore Diameter",
        format!("Dia {dia_lo_lbl}..{dia_hi_lbl} mm"),
        &cyl_fit.result.algorithm.to_string(),
        &nom_dia_fmt,
        bore_dia_m,
        Some(dia_lo),
        Some(dia_hi),
        &rule_id_str,
        None,
    )?;

    let (axis_lo, axis_hi) = bore_axis_endpoints(&job.bore_points, bore_p, bore_d)?;
    let nom_x = job.bore_nominal_drf_xy_m[0];
    let nom_y = job.bore_nominal_drf_xy_m[1];
    let nom_origin = [
        drf_origin[0] + nom_x * drf_axes[0][0] + nom_y * drf_axes[1][0],
        drf_origin[1] + nom_x * drf_axes[0][1] + nom_y * drf_axes[1][1],
        drf_origin[2] + nom_x * drf_axes[0][2] + nom_y * drf_axes[1][2],
    ];
    let axis_pair = [axis_lo, axis_hi];

    let pos_pose = Pose::new(nom_origin, drf_axes[2]);
    let pos_usage = ZoneShape::Cylinder
        .usage(&pos_pose, ZoneInput::Points(&axis_pair))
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

    let axis_mid = [0.5 * (axis_lo[0] + axis_hi[0]), 0.5 * (axis_lo[1] + axis_hi[1]), 0.5 * (axis_lo[2] + axis_hi[2])];
    let perp_pose = Pose::new(axis_mid, drf_axes[2]);
    let perp_usage = ZoneShape::Cylinder
        .usage(&perp_pose, ZoneInput::Points(&axis_pair))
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
    let kernel_bytes = canon_bytes(&kernel_to_cvalue())?;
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
    let overall_verdict = if all_conforms { "CONFORMS" } else { "NONCONFORMS" };

    // Build structured response including 3D geometry (in mm) + residuals (in um) + deliverables.
    let mut out = BTreeMap::new();
    out.insert("preset".to_string(), c_str(&job.preset_id));
    out.insert("part_number".to_string(), c_str(&job.part_number));
    out.insert("revision".to_string(), c_str(&job.revision));
    out.insert("serial_number".to_string(), c_str(&job.serial_number));
    out.insert("dialect".to_string(), c_str(&job.dialect));
    out.insert("interpretation_status".to_string(), c_str("provisional"));
    out.insert("standards_ref".to_string(), c_str("ASME Y14.5-2018; SAE AS9102; ISO 14253-1:2017"));
    out.insert("overall_verdict".to_string(), c_str(overall_verdict));
    out.insert("all_conforms".to_string(), c_bool(all_conforms));
    out.insert("verified_members".to_string(), c_usize(verified_members)?);
    out.insert("journal_head".to_string(), c_str(journal_head.to_string()));
    out.insert("form3_csv_digest".to_string(), c_str(csv_digest.to_string()));
    out.insert("pdf_digest".to_string(), c_str(pdf_digest.to_string()));
    out.insert("pdf_bytes".to_string(), c_usize(pdf_bytes.len())?);
    out.insert("package_digest".to_string(), c_str(pkg_digest.to_string()));
    out.insert("package_bytes".to_string(), c_usize(pkg_bytes.len())?);

    // Characteristics array.
    let mut char_arr = Vec::with_capacity(chars.len());
    for c in &chars {
        let mut co = BTreeMap::new();
        co.insert("balloon".to_string(), c_u64(u64::from(c.balloon))?);
        co.insert("id".to_string(), c_str(&c.id));
        co.insert("label".to_string(), c_str(&c.label));
        co.insert("requirement".to_string(), c_str(&c.requirement));
        co.insert("algorithm_id".to_string(), c_str(&c.algorithm_id));
        co.insert("value_mm".to_string(), c_f64(c.value_m * 1e3)?);
        co.insert("formatted_mm".to_string(), c_str(&c.formatted_mm));
        co.insert("formatter_id".to_string(), c_str(&c.formatter_id));
        co.insert("side".to_string(), c_str(&c.side));
        co.insert("outcome".to_string(), c_str(outcome_label(&c.outcome)));
        co.insert("rule_id".to_string(), c_str(&c.rule_id));
        co.insert("uec".to_string(), c_str("UEC-0"));
        if let Some(di) = c.driving_index {
            co.insert("driving_index".to_string(), c_u64(u64::from(di))?);
        }
        char_arr.push(CValue::Obj(co));
    }
    out.insert("characteristics".to_string(), CValue::Arr(char_arr));
    out.insert("journal".to_string(), journal_to_cvalue(&journal)?);

    // 3D Geometry payload (mm, residuals in um) for interactive viewport.
    let mut geom = BTreeMap::new();
    geom.insert("datum_a_mm".to_string(), flat_m_to_mm_arr(&job.datum_a)?);
    geom.insert("datum_b_mm".to_string(), flat_m_to_mm_arr(&job.datum_b)?);
    geom.insert("datum_c_mm".to_string(), flat_m_to_mm_arr(&job.datum_c)?);
    geom.insert("bore_points_mm".to_string(), flat_m_to_mm_arr(&job.bore_points)?);
    let bore_res_um: Vec<f64> = cyl_fit.result.residuals.iter().map(|r| *r * 1e6).collect();
    geom.insert("bore_residuals_um".to_string(), c_vec_f64(&bore_res_um)?);
    geom.insert("bore_rms_um".to_string(), c_f64(cyl_fit.result.stats.rms * 1e6)?);
    geom.insert("bore_radius_mm".to_string(), c_f64(bore_r * 1e3)?);
    geom.insert(
        "bore_nominal_xy_mm".to_string(),
        c_vec_f64(&[job.bore_nominal_part_xy_m[0] * 1e3, job.bore_nominal_part_xy_m[1] * 1e3])?,
    );
    geom.insert("bore_axis_lo_mm".to_string(), c_vec_f64(&[axis_lo[0] * 1e3, axis_lo[1] * 1e3, axis_lo[2] * 1e3])?);
    geom.insert("bore_axis_hi_mm".to_string(), c_vec_f64(&[axis_hi[0] * 1e3, axis_hi[1] * 1e3, axis_hi[2] * 1e3])?);
    geom.insert(
        "drf_origin_mm".to_string(),
        c_vec_f64(&[drf_origin[0] * 1e3, drf_origin[1] * 1e3, drf_origin[2] * 1e3])?,
    );
    geom.insert(
        "drf_axes".to_string(),
        CValue::Arr(vec![c_vec_f64(&drf_axes[0])?, c_vec_f64(&drf_axes[1])?, c_vec_f64(&drf_axes[2])?]),
    );
    geom.insert("position_driving_end".to_string(), c_u64(u64::from(pos_usage.driving_index))?);
    out.insert("geometry".to_string(), CValue::Obj(geom));

    if include_artifacts {
        out.insert("form3_csv".to_string(), c_str(form3_csv));
        out.insert("pdf_base64".to_string(), c_str(base64_encode(&pdf_bytes)));
        out.insert("package_zip_base64".to_string(), c_str(base64_encode(&pkg_bytes)));
    }

    Ok(CValue::Obj(out))
}

fn build_job(preset: &str, params: &BTreeMap<String, CValue>) -> Result<PartJob, LabError> {
    let (
        def_pn,
        def_rev,
        def_sn,
        def_dx_um,
        def_dy_um,
        def_dr_um,
        def_tilt_mrad,
        def_ripple_um,
        def_saddle_um,
        def_flat_m,
        def_dlo_m,
        def_dhi_m,
        def_pos_m,
        def_perp_m,
    ) = match preset {
        "manifold_pass" => (
            "MM-BRKT-001",
            "A",
            "SN-2026-0001",
            6.0,
            3.0,
            2.0,
            0.05,
            1.0,
            2.0,
            "0.000025",
            "0.019980",
            "0.020020",
            "0.000050",
            "0.000030",
        ),
        "housing_fail_pos" => (
            "BH-4402-B",
            "C",
            "SN-2026-0142",
            32.0,
            -14.0,
            7.0,
            2.40,
            3.5,
            4.0,
            "0.000025",
            "0.019980",
            "0.020020",
            "0.000050",
            "0.000030",
        ),
        "valve_tight" => (
            "HV-910-C",
            "B",
            "SN-2026-0088",
            8.0,
            4.0,
            -5.0,
            0.45,
            2.0,
            9.0,
            "0.000015",
            "0.019992",
            "0.020008",
            "0.000025",
            "0.000015",
        ),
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

    let mut datum_a = Vec::with_capacity(16 * 3);
    for ix in 0..4 {
        for iy in 0..4 {
            let x = 0.010 + (ix as f64) * 0.025;
            let y = 0.010 + (iy as f64) * 0.020;
            let z = -(saddle_um * 1e-6) * (((ix + iy) % 3) as f64);
            datum_a.extend_from_slice(&[x, y, z]);
        }
    }
    let mut datum_b = Vec::with_capacity(9 * 3);
    for ix in 0..3 {
        for iz in 0..3 {
            let x = 0.015 + (ix as f64) * 0.035;
            let y = 0.000_001 * (((ix + iz) % 3) as f64);
            let z = -0.005 - (iz as f64) * 0.010;
            datum_b.extend_from_slice(&[x, y, z]);
        }
    }
    let mut datum_c = Vec::with_capacity(9 * 3);
    for iy in 0..3 {
        for iz in 0..3 {
            let x = 0.000_001 * (((iy + iz) % 2) as f64);
            let y = 0.015 + (iy as f64) * 0.025;
            let z = -0.005 - (iz as f64) * 0.010;
            datum_c.extend_from_slice(&[x, y, z]);
        }
    }

    let bore_points = if params.contains_key("bore_points") {
        let unit = opt_str(params, "unit")?.unwrap_or("mm");
        let scale = unit_scale_m(unit)?;
        let pts = parse_points3d(params, "bore_points", MAX_CUSTOM_POINTS)?;
        if pts.len() < 6 {
            return Err(LabError::new("too_few_points", "custom bore_points requires at least 6 3D points"));
        }
        let mut flat = Vec::with_capacity(pts.len() * 3);
        for p in pts {
            flat.push(p[0] * scale);
            flat.push(p[1] * scale);
            flat.push(p[2] * scale);
        }
        flat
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
    let (diameter_lower_m, diameter_upper_m) = if let Some(tol_mm) = opt_f64(params, "diameter_tol_mm")? {
        if tol_mm <= 0.0 || tol_mm > 2.0 {
            return Err(LabError::new("invalid_param", "diameter_tol_mm must be in (0, 2.0]"));
        }
        let lo = 0.020 - tol_mm * 1e-3;
        let hi = 0.020 + tol_mm * 1e-3;
        (format!("{lo:.6}"), format!("{hi:.6}"))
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

fn opt_limit_m(params: &BTreeMap<String, CValue>, key_mm: &str, default_m: &str) -> Result<String, LabError> {
    if let Some(mm) = opt_f64(params, key_mm)? {
        if mm <= 0.0 || mm > 5.0 {
            return Err(LabError::new("invalid_param", format!("`{key_mm}` must be in (0, 5.0] mm")));
        }
        Ok(format!("{:.6}", mm * 1e-3))
    } else {
        Ok(default_m.to_string())
    }
}

fn synth_bore_points(
    center_xy_m: [f64; 2],
    radius_m: f64,
    tilt_x_rad: f64,
    radial_ripple_m: f64,
) -> Result<Vec<f64>, LabError> {
    let mut pts = Vec::with_capacity(36 * 3);
    let ring_z = [-0.005, -0.015, -0.025];
    for (rz_idx, &z) in ring_z.iter().enumerate() {
        for k in 0..12 {
            let theta = (k as f64) * (core::f64::consts::TAU / 12.0);
            let ripple = if (k + rz_idx) % 2 == 0 { radial_ripple_m } else { -radial_ripple_m };
            let r = radius_m + ripple;
            let cx = center_xy_m[0] + tilt_x_rad * (z + 0.015);
            let cy = center_xy_m[1];
            let ct = num_f::cos(theta).map_err(|e| LabError::new("num_error", e.to_string()))?;
            let st = num_f::sin(theta).map_err(|e| LabError::new("num_error", e.to_string()))?;
            pts.extend_from_slice(&[cx + r * ct, cy + r * st, z]);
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
        SideOutcome::Within | SideOutcome::NoLimits => (Outcome::Conforms, "within"),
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

    let mut meta = BTreeMap::new();
    meta.insert("format".to_string(), c_str("metrologymaven.workbench.pdf/1"));
    meta.insert("part_number".to_string(), c_str(&job.part_number));
    meta.insert("records_digest".to_string(), c_str(records_digest.to_string()));
    meta.insert("renderer".to_string(), c_str("fid-report-pdf"));
    meta.insert("revision".to_string(), c_str(&job.revision));
    meta.insert("serial_number".to_string(), c_str(&job.serial_number));
    let meta_bytes = canon_bytes(&CValue::Obj(meta))?;
    let meta_str = std::str::from_utf8(&meta_bytes).map_err(|e| LabError::new("pdf_meta_error", e.to_string()))?;

    write_pdf(&layout, &fonts, &report_digest, meta_str).map_err(|e| LabError::new("pdf_write_error", e.to_string()))
}

/// Builds a schema-valid `resolved_report@1` `CValue` consumed directly by `fid-report-pdf::layout::lay_out`.
fn build_resolved_report(job: &PartJob, chars: &[CharEval], records_digest: &Digest) -> CValue {
    let text_block = |id: &str, key: &str, text: &str| -> CValue {
        let mut payload = BTreeMap::new();
        payload.insert("key".to_string(), c_str(key));
        payload.insert("schema".to_string(), c_str("resolved_text@1"));
        payload.insert("text".to_string(), c_str(text));
        let mut blk = BTreeMap::new();
        blk.insert("frame".to_string(), CValue::Null);
        blk.insert("id".to_string(), c_str(id));
        blk.insert("kind".to_string(), c_str("text"));
        blk.insert("kind_version".to_string(), c_str("1"));
        blk.insert("payload".to_string(), CValue::Obj(payload));
        CValue::Obj(blk)
    };

    let cell_text = |s: &str| -> CValue {
        let mut o = BTreeMap::new();
        o.insert("kind".to_string(), c_str("text"));
        o.insert("text".to_string(), c_str(s));
        CValue::Obj(o)
    };

    let cell_value = |display: &str, side: &str, labels: &[&str]| -> CValue {
        let mut val = BTreeMap::new();
        val.insert("canonical".to_string(), c_str(display));
        val.insert("display".to_string(), c_str(display));
        val.insert("formatter".to_string(), c_str("fmt.length@1"));
        val.insert("labels".to_string(), CValue::Arr(labels.iter().map(|s| c_str(*s)).collect()));
        val.insert("markers".to_string(), CValue::Arr(vec![]));
        val.insert("side".to_string(), c_str(side));
        val.insert("unit".to_string(), c_str("mm"));
        let mut o = BTreeMap::new();
        o.insert("kind".to_string(), c_str("value"));
        o.insert("value".to_string(), CValue::Obj(val));
        CValue::Obj(o)
    };

    let cell_outcome = |c: &CharEval| -> CValue {
        let mut out = BTreeMap::new();
        out.insert("labels".to_string(), CValue::Arr(vec![c_str("interpretation: provisional")]));
        out.insert("rule".to_string(), c_str(&c.rule_id));
        out.insert("text".to_string(), c_str(outcome_label(&c.outcome)));
        let mut o = BTreeMap::new();
        o.insert("kind".to_string(), c_str("outcome"));
        o.insert("outcome".to_string(), CValue::Obj(out));
        CValue::Obj(o)
    };

    let mut rows = Vec::with_capacity(chars.len());
    for c in chars {
        rows.push(CValue::Arr(vec![
            cell_text(&format!("{} ({})", c.balloon, c.id)),
            cell_text(&c.label),
            cell_text(&c.requirement),
            cell_value(&c.formatted_val, &c.side, &["UEC-0", "interpretation: provisional"]),
            cell_outcome(c),
        ]));
    }

    let mut table_payload = BTreeMap::new();
    table_payload.insert(
        "header".to_string(),
        CValue::Arr(vec![
            c_str("Balloon"),
            c_str("Characteristic"),
            c_str("Requirement"),
            c_str("Measured"),
            c_str("Outcome"),
        ]),
    );
    table_payload.insert("rows".to_string(), CValue::Arr(rows));
    table_payload.insert("schema".to_string(), c_str("resolved_table@1"));

    let mut table_blk = BTreeMap::new();
    table_blk.insert("frame".to_string(), CValue::Null);
    table_blk.insert("id".to_string(), c_str("blk-table-form3"));
    table_blk.insert("kind".to_string(), c_str("table"));
    table_blk.insert("kind_version".to_string(), c_str("1"));
    table_blk.insert("payload".to_string(), CValue::Obj(table_payload));

    let all_pass = chars.iter().all(|c| matches!(c.outcome, Outcome::Conforms));
    let verdict = if all_pass { "CONFORMS" } else { "NONCONFORMS" };
    let header_summary = format!(
        "Part: {}  Rev: {}  Serial: {}  Dialect: {}  Overall: {}",
        job.part_number, job.revision, job.serial_number, job.dialect, verdict
    );
    let prov_summary = format!(
        "Deterministic PDF rendered by fid-report-pdf (bundled subsetted fonts, zero timestamps). \
         Datum frame [A|B|C] simulated via {} (D-045 provisional interpretation). \
         Records SHA-256: {}",
        DATUM_SIM_ALG, records_digest
    );

    let mut page = BTreeMap::new();
    page.insert(
        "blocks".to_string(),
        CValue::Arr(vec![
            text_block("blk-title", "rpt.workbench.heading", "Metrology Maven First-Article Inspection Report"),
            text_block("blk-part", "rpt.workbench.part", &header_summary),
            CValue::Obj(table_blk),
            text_block("blk-prov", "rpt.workbench.provenance", &prov_summary),
        ]),
    );
    page.insert("id".to_string(), c_str("page-1"));

    let mut root = BTreeMap::new();
    root.insert("digest".to_string(), c_str(records_digest.to_string()));
    root.insert("pages".to_string(), CValue::Arr(vec![CValue::Obj(page)]));
    root.insert("schema".to_string(), c_str("resolved_report@1"));
    root.insert("schema_version".to_string(), c_str("1"));
    CValue::Obj(root)
}

fn render_form3_csv(job: &PartJob, chars: &[CharEval]) -> String {
    let mut out = String::with_capacity(768);
    out.push_str(
        "balloon,char_id,part_number,revision,serial_number,characteristic,requirement,result,formatter,side,outcome,rule_id,uec,evaluation_basis,algorithm_id,interpretation\n",
    );
    for c in chars {
        let _ = writeln!(
            out,
            "{},{},{},{},{},{},{},{},{},{},{},{},UEC-0,POINTS,{},provisional",
            c.balloon,
            csv_cell(&c.id),
            csv_cell(&job.part_number),
            csv_cell(&job.revision),
            csv_cell(&job.serial_number),
            csv_cell(&c.label),
            csv_cell(&c.requirement),
            csv_cell(&c.formatted_mm),
            csv_cell(&c.formatter_id),
            csv_cell(&c.side),
            csv_cell(outcome_label(&c.outcome)),
            csv_cell(&c.rule_id),
            csv_cell(&c.algorithm_id),
        );
    }
    out
}

fn csv_cell(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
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
    let mut t_min = f64::INFINITY;
    let mut t_max = f64::NEG_INFINITY;
    for p in flat_xyz.as_chunks::<3>().0 {
        let t = ((p[0] - p0[0]) * d[0] + (p[1] - p0[1]) * d[1]) + (p[2] - p0[2]) * d[2];
        if !t.is_finite() {
            return Err(LabError::new("zone_error", "non-finite axial projection"));
        }
        if t < t_min {
            t_min = t;
        }
        if t > t_max {
            t_max = t;
        }
    }
    if !t_min.is_finite() || !t_max.is_finite() {
        return Err(LabError::new("zone_error", "empty bore point set"));
    }
    Ok((
        [p0[0] + t_min * d[0], p0[1] + t_min * d[1], p0[2] + t_min * d[2]],
        [p0[0] + t_max * d[0], p0[1] + t_max * d[1], p0[2] + t_max * d[2]],
    ))
}

fn triples_to_p3(flat: &[f64]) -> Vec<P3> {
    flat.as_chunks::<3>().0.iter().map(|c| [c[0], c[1], c[2]]).collect()
}

fn flat_m_to_mm_arr(flat: &[f64]) -> Result<CValue, LabError> {
    let mut out = Vec::with_capacity(flat.len() / 3);
    for c in flat.as_chunks::<3>().0 {
        out.push(c_vec_f64(&[c[0] * 1e3, c[1] * 1e3, c[2] * 1e3])?);
    }
    Ok(CValue::Arr(out))
}

fn fmt_mm_4(val_m: f64) -> Result<String, LabError> {
    let spec = FormatSpec {
        formatter: FormatterId::LENGTH_V1,
        unit: Unit::Mm,
        precision: Precision::Decimals(4),
        limits: None,
    };
    let r = fmt_kernel(val_m, &spec).map_err(|e| LabError::new("format_error", e.to_string()))?;
    Ok(r.value)
}

fn parse_limit_and_mm(metres: &str) -> Result<(Decimal, String), LabError> {
    let dec = Decimal::parse(metres).map_err(|e| LabError::new("limit_error", e.to_string()))?;
    let val_m = metres.parse::<f64>().map_err(|e| LabError::new("limit_error", e.to_string()))?;
    let spec = FormatSpec {
        formatter: FormatterId::LENGTH_V1,
        unit: Unit::Mm,
        precision: Precision::Decimals(3),
        limits: None,
    };
    let r = fmt_kernel(val_m, &spec).map_err(|e| LabError::new("format_error", e.to_string()))?;
    Ok((dec, r.value))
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
    let mut payload = BTreeMap::new();
    payload.insert("command_id".to_string(), c_str(cmd));
    payload.insert(
        "prev_hash".to_string(),
        match prev_hash {
            Some(h) => c_str(h.to_string()),
            None => CValue::Null,
        },
    );
    payload.insert("result_digest".to_string(), c_str(result_digest.to_string()));
    payload.insert("seq".to_string(), c_u64(seq)?);
    let entry_hash = sha256_digest(&canon_bytes(&CValue::Obj(payload))?)?;
    journal.push(JournalRow { seq, command_id: cmd.to_string(), prev_hash, result_digest, entry_hash });
    Ok(())
}

fn journal_to_cvalue(journal: &[JournalRow]) -> Result<CValue, LabError> {
    let mut arr = Vec::with_capacity(journal.len());
    for e in journal {
        let mut o = BTreeMap::new();
        o.insert("command_id".to_string(), c_str(&e.command_id));
        o.insert("entry_hash".to_string(), c_str(e.entry_hash.to_string()));
        o.insert(
            "prev_hash".to_string(),
            match e.prev_hash {
                Some(h) => c_str(h.to_string()),
                None => CValue::Null,
            },
        );
        o.insert("result_digest".to_string(), c_str(e.result_digest.to_string()));
        o.insert("seq".to_string(), c_u64(e.seq)?);
        arr.push(CValue::Obj(o));
    }
    Ok(CValue::Arr(arr))
}

fn job_to_cvalue(job: &PartJob) -> Result<CValue, LabError> {
    let mut o = BTreeMap::new();
    o.insert("bore_nominal_xy_m".to_string(), c_vec_f64(&job.bore_nominal_drf_xy_m)?);
    o.insert("bore_points".to_string(), c_vec_f64(&job.bore_points)?);
    o.insert("datum_a".to_string(), c_vec_f64(&job.datum_a)?);
    o.insert("datum_b".to_string(), c_vec_f64(&job.datum_b)?);
    o.insert("datum_c".to_string(), c_vec_f64(&job.datum_c)?);
    o.insert("dialect".to_string(), c_str(&job.dialect));
    o.insert("diameter_lower_m".to_string(), c_str(&job.diameter_lower_m));
    o.insert("diameter_upper_m".to_string(), c_str(&job.diameter_upper_m));
    o.insert("flatness_limit_m".to_string(), c_str(&job.flatness_limit_m));
    o.insert("part_number".to_string(), c_str(&job.part_number));
    o.insert("perp_limit_m".to_string(), c_str(&job.perp_limit_m));
    o.insert("position_limit_m".to_string(), c_str(&job.position_limit_m));
    o.insert("revision".to_string(), c_str(&job.revision));
    o.insert("serial_number".to_string(), c_str(&job.serial_number));
    Ok(CValue::Obj(o))
}

fn drf_cvalue(origin: [f64; 3], axes: [[f64; 3]; 3]) -> Result<CValue, LabError> {
    let mut o = BTreeMap::new();
    o.insert("axes".to_string(), CValue::Arr(vec![c_vec_f64(&axes[0])?, c_vec_f64(&axes[1])?, c_vec_f64(&axes[2])?]));
    o.insert("origin".to_string(), c_vec_f64(&origin)?);
    Ok(CValue::Obj(o))
}

fn records_to_cvalue(job: &PartJob, chars: &[CharEval]) -> Result<CValue, LabError> {
    let mut rows = Vec::with_capacity(chars.len());
    for c in chars {
        let mut o = BTreeMap::new();
        o.insert("algorithm_id".to_string(), c_str(&c.algorithm_id));
        o.insert("balloon".to_string(), c_u64(u64::from(c.balloon))?);
        o.insert("evaluation_basis".to_string(), c_str("POINTS"));
        o.insert("formatted_mm".to_string(), c_str(&c.formatted_mm));
        o.insert("formatter_id".to_string(), c_str(&c.formatter_id));
        o.insert("id".to_string(), c_str(&c.id));
        o.insert("label".to_string(), c_str(&c.label));
        o.insert("nominal_display".to_string(), c_str(&c.nominal_display));
        o.insert("outcome".to_string(), c_str(outcome_label(&c.outcome)));
        o.insert("requirement".to_string(), c_str(&c.requirement));
        o.insert("rule_id".to_string(), c_str(&c.rule_id));
        o.insert("side".to_string(), c_str(&c.side));
        o.insert("uec".to_string(), c_str("UEC-0"));
        o.insert("value_m".to_string(), c_f64(c.value_m)?);
        rows.push(CValue::Obj(o));
    }
    let mut o = BTreeMap::new();
    o.insert("characteristics".to_string(), CValue::Arr(rows));
    o.insert("dialect".to_string(), c_str(&job.dialect));
    o.insert("part_number".to_string(), c_str(&job.part_number));
    o.insert("revision".to_string(), c_str(&job.revision));
    o.insert("serial_number".to_string(), c_str(&job.serial_number));
    Ok(CValue::Obj(o))
}

fn profile_to_cvalue(job: &PartJob) -> CValue {
    let mut o = BTreeMap::new();
    o.insert("decision_rule".to_string(), c_str(DECISION_RULE_ID));
    o.insert("dialect".to_string(), c_str(&job.dialect));
    o.insert("dmt_key".to_string(), c_str(DATUM_DMT_KEY));
    o.insert("profile".to_string(), c_str("metrologymaven.workbench.inspect/1"));
    CValue::Obj(o)
}

fn kernel_to_cvalue() -> CValue {
    let mut o = BTreeMap::new();
    o.insert(
        "algorithms".to_string(),
        CValue::Arr(vec![
            c_str(DATUM_SIM_ALG),
            c_str("fit.ls.plane@1.0.0"),
            c_str("fit.ls.cylinder@1.0.0"),
            c_str("gdt.zone.two_planes@1.0.0"),
            c_str("gdt.zone.cylinder@1.0.0"),
            c_str("fmt.length@1"),
        ]),
    );
    o.insert("determinism_class".to_string(), c_str("D0"));
    o.insert("kernel".to_string(), c_str("fid-fit+fid-gps+fid-num+fid-report-pdf+fid-pkg"));
    CValue::Obj(o)
}
