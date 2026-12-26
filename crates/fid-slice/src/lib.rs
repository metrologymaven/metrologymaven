//! Vertical Slice 0 (`fid-slice`): a runnable, deterministic end-to-end dimensional
//! metrology pipeline wired directly over the real Metrology Maven crates:
//!
//! 1. **KNP-1 Kernel Fitting (`fid-fit`)**: certified tangential datum planes (`A|B|C`),
//!    least-squares plane (`PlaneLs`) and least-squares cylinder (`fit_cylinder`).
//! 2. **DRF & GD&T Evaluation (`fid-gps`)**: 3-2-1 Datum Reference Frame construction
//!    (`build_measured_planar_drf`) and closed-form tolerance-zone evaluation (`ZoneShape`).
//! 3. **Side-Preserving Kernel Formatting & Decision Rules (`fid-num`, `fid-kdec`)**:
//!    `fmt.length@1` with exact decimal limits and typed 4-valued conformance outcomes.
//! 4. **Canonical Hash-Chained Journal (`fid-canon`, `fid-types`)**: RFC 8785 canonical JSON
//!    events chained by SHA-256 digests.
//! 5. **Verifiable Result Package (`fid-pkg`)**: deterministic ZIP archive (`manifest.json`,
//!    sorted members under reserved folders, in-toto `statement.json`) verified fail-closed
//!    through `PackageReader`.
//!
//! Pure Rust, `#![forbid(unsafe_code)]`, zero `unwrap`/`expect`/`panic`, `BTreeMap` only.

pub mod balloon;

use std::collections::BTreeMap;
use std::fmt::{self, Write as _};

use fid_canon::{digest_batch, digest_bytes, write_canonical_f64, write_canonical_str, write_u64_digits, CValue};
use fid_fit::contract::{Fit, FitParams, FittedFeature, Method, PointsView};
use fid_fit::ls_cyl::{fit_cylinder, CylinderFit};
use fid_fit::ls_lin::PlaneLs;
use fid_gps::dmt::{AlgId, DmtKey};
use fid_gps::drf::plane_sim::{build_measured_planar_drf, MeasuredPlane};
use fid_gps::zone::shape::{Pose, ZoneInput, ZoneShape, P3};
use fid_kdec::{NotDecidableReason, Outcome, RuleId};
use fid_num::fmt::{format as fmt_kernel, FormatSpec, FormatterId, Limits, Precision, Reported, SideOutcome, Unit};
use fid_num::kdec::Decimal;
use fid_pkg::reader::PackageReader;
use fid_pkg::{build_package, EvidenceTier, MemberInput, PackageInput, PkgPath};
use fid_types::Digest;

/// Algorithm ID used for certified tangential datum plane simulation.
pub const DATUM_SIM_ALG: &str = "fit.plane.tan_minimax@1.0.0";
/// DMT row key recorded on simulated planar datums in Vertical Slice 0.
pub const DATUM_DMT_KEY: &str = "dmt:asme/datum_plane/rmb@1";
/// Built-in decision rule ID recorded on slice conformance outcomes.
pub const DECISION_RULE_ID: &str = "dr:simple-acceptance";
/// Maximum accepted input JSON size (4 MiB).
pub const MAX_INPUT_BYTES: usize = 4 * 1024 * 1024;

/// A typed Vertical Slice 0 error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SliceError {
    pub code: &'static str,
    pub message: String,
}

impl SliceError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self { code, message: message.into() }
    }
}

impl fmt::Display for SliceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for SliceError {}

/// A complete inspection job specification for Vertical Slice 0 (all coordinates in SI metres).
#[derive(Debug, Clone, PartialEq)]
pub struct JobSpec {
    pub part_number: String,
    pub revision: String,
    pub serial_number: String,
    pub dialect: String,
    /// Measured points on primary Datum A (top face, nominal outward +Z), flat `[x, y, z, ...]`.
    pub datum_a: Vec<f64>,
    /// Measured points on secondary Datum B (side face, nominal outward -Y).
    pub datum_b: Vec<f64>,
    /// Measured points on tertiary Datum C (end face, nominal outward -X).
    pub datum_c: Vec<f64>,
    /// Measured points on the inspected bore cylinder.
    pub bore_points: Vec<f64>,
    /// Nominal bore axis position in DRF coordinates `(x, y)` in metres.
    pub bore_nominal_xy_m: [f64; 2],
    /// Tolerance limits in exact decimal SI metres.
    pub flatness_limit_m: String,
    pub diameter_lower_m: String,
    pub diameter_upper_m: String,
    pub position_limit_m: String,
    pub perp_limit_m: String,
}

impl JobSpec {
    /// Parses a bounded canonical/standard JSON job specification.
    pub fn from_json(bytes: &[u8]) -> Result<Self, SliceError> {
        if bytes.len() > MAX_INPUT_BYTES {
            return Err(SliceError::new("slice.limit_exceeded", "input JSON exceeds 4 MiB"));
        }
        let val = fid_canon::parse(bytes).map_err(|e| SliceError::new("slice.invalid_json", e.to_string()))?;
        let CValue::Obj(map) = val else {
            return Err(SliceError::new("slice.invalid_schema", "root must be a JSON object"));
        };
        let get_str = |k: &str| -> Result<String, SliceError> {
            match map.get(k) {
                Some(CValue::Str(s)) if !s.is_empty() && s.len() <= 128 => Ok(s.clone()),
                _ => Err(SliceError::new("slice.invalid_schema", format!("missing or invalid string `{k}`"))),
            }
        };
        let get_f64_vec = |k: &str| -> Result<Vec<f64>, SliceError> {
            let Some(CValue::Arr(arr)) = map.get(k) else {
                return Err(SliceError::new("slice.invalid_schema", format!("missing array `{k}`")));
            };
            if arr.len() < 9 || arr.len() % 3 != 0 {
                return Err(SliceError::new("slice.invalid_schema", format!("`{k}` must hold at least 3 xyz triples")));
            }
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                let CValue::Num(v) = item else {
                    return Err(SliceError::new("slice.invalid_schema", format!("non-numeric entry in `{k}`")));
                };
                if !v.is_finite() {
                    return Err(SliceError::new("slice.invalid_schema", format!("non-finite entry in `{k}`")));
                }
                out.push(*v);
            }
            Ok(out)
        };
        let bore_xy = match map.get("bore_nominal_xy_m") {
            Some(CValue::Arr(a)) if a.len() == 2 => {
                let (CValue::Num(x), CValue::Num(y)) = (&a[0], &a[1]) else {
                    return Err(SliceError::new("slice.invalid_schema", "bore_nominal_xy_m must hold 2 numbers"));
                };
                [*x, *y]
            }
            _ => return Err(SliceError::new("slice.invalid_schema", "missing bore_nominal_xy_m [x, y]")),
        };
        Ok(Self {
            part_number: get_str("part_number")?,
            revision: get_str("revision")?,
            serial_number: get_str("serial_number")?,
            dialect: get_str("dialect")?,
            datum_a: get_f64_vec("datum_a")?,
            datum_b: get_f64_vec("datum_b")?,
            datum_c: get_f64_vec("datum_c")?,
            bore_points: get_f64_vec("bore_points")?,
            bore_nominal_xy_m: bore_xy,
            flatness_limit_m: get_str("flatness_limit_m")?,
            diameter_lower_m: get_str("diameter_lower_m")?,
            diameter_upper_m: get_str("diameter_upper_m")?,
            position_limit_m: get_str("position_limit_m")?,
            perp_limit_m: get_str("perp_limit_m")?,
        })
    }

    /// Serialises this job specification to deterministic canonical JSON.
    pub fn to_cvalue(&self) -> Result<CValue, SliceError> {
        let mut obj = BTreeMap::new();
        obj.insert("part_number".into(), CValue::Str(self.part_number.clone()));
        obj.insert("revision".into(), CValue::Str(self.revision.clone()));
        obj.insert("serial_number".into(), CValue::Str(self.serial_number.clone()));
        obj.insert("dialect".into(), CValue::Str(self.dialect.clone()));
        obj.insert("datum_a".into(), f64_slice_to_cvalue(&self.datum_a)?);
        obj.insert("datum_b".into(), f64_slice_to_cvalue(&self.datum_b)?);
        obj.insert("datum_c".into(), f64_slice_to_cvalue(&self.datum_c)?);
        obj.insert("bore_points".into(), f64_slice_to_cvalue(&self.bore_points)?);
        obj.insert("bore_nominal_xy_m".into(), f64_slice_to_cvalue(&self.bore_nominal_xy_m)?);
        obj.insert("flatness_limit_m".into(), CValue::Str(self.flatness_limit_m.clone()));
        obj.insert("diameter_lower_m".into(), CValue::Str(self.diameter_lower_m.clone()));
        obj.insert("diameter_upper_m".into(), CValue::Str(self.diameter_upper_m.clone()));
        obj.insert("position_limit_m".into(), CValue::Str(self.position_limit_m.clone()));
        obj.insert("perp_limit_m".into(), CValue::Str(self.perp_limit_m.clone()));
        Ok(CValue::Obj(obj))
    }
}

/// Builds a deterministic, realistic synthetic aerospace bracket inspection job.
///
/// Geometry (SI metres):
/// - Datum A (`z ≈ 0`, outward `+Z`): 16 points over `0.100 × 0.080 m` with 4 µm peak-to-valley form.
/// - Datum B (`y ≈ 0`, outward `-Y`): 9 points over `0.100 × 0.030 m` with 3 µm form.
/// - Datum C (`x ≈ 0`, outward `-X`): 9 points over `0.080 × 0.030 m` with 2 µm form.
/// - Inspected Bore: nominal `Ø 20.000 ± 0.020 mm` at `(x = 50.000 mm, y = 40.000 mm)` in `[A|B|C]`,
///   measured with 36 points across 3 axial rings, actual diameter `20.004 mm` and `+6 µm` X offset.
pub fn demo_job() -> JobSpec {
    let mut datum_a = Vec::with_capacity(16 * 3);
    for ix in 0..4 {
        for iy in 0..4 {
            let x = 0.010 + (ix as f64) * 0.025;
            let y = 0.010 + (iy as f64) * 0.020;
            // Subtle deterministic 4 um saddle form below z = 0.
            let z = -0.000_002 * (((ix + iy) % 3) as f64);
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

    let bore_points = synth_bore_points([0.050_006, 0.040_003], 0.010_002, 0.000_05, 0.000_001);

    // In the 3-2-1 DRF built from outward normals A=+Z, B=-Y, C=-X:
    // z = +Z, y = -Y, x = y × z = -X, so part point (+50, +40) mm is (-50, -40) mm in DRF.
    JobSpec {
        part_number: "MM-BRKT-001".into(),
        revision: "A".into(),
        serial_number: "SN-2026-0001".into(),
        dialect: "ASME".into(),
        datum_a,
        datum_b,
        datum_c,
        bore_points,
        bore_nominal_xy_m: [-0.050, -0.040],
        flatness_limit_m: "0.000025".into(),
        diameter_lower_m: "0.019980".into(),
        diameter_upper_m: "0.020020".into(),
        position_limit_m: "0.000050".into(),
        perp_limit_m: "0.000030".into(),
    }
}

/// Deterministic bore point generator used by [`demo_job`] and tests (36 points across 3 rings).
pub fn synth_bore_points(center_xy_m: [f64; 2], radius_m: f64, tilt_x_rad: f64, radial_ripple_m: f64) -> Vec<f64> {
    let mut pts = Vec::with_capacity(36 * 3);
    let ring_z = [-0.005, -0.015, -0.025];
    for (rz_idx, &z) in ring_z.iter().enumerate() {
        for k in 0..12 {
            let theta = (k as f64) * (core::f64::consts::TAU / 12.0);
            let ripple = if (k + rz_idx) % 2 == 0 { radial_ripple_m } else { -radial_ripple_m };
            let r = radius_m + ripple;
            let cx = center_xy_m[0] + tilt_x_rad * (z + 0.015);
            let cy = center_xy_m[1];
            let x = cx + r * theta.cos();
            let y = cy + r * theta.sin();
            pts.extend_from_slice(&[x, y, z]);
        }
    }
    pts
}

/// One evaluated characteristic record in the slice output.
#[derive(Debug, Clone, PartialEq)]
pub struct CharacteristicResult {
    pub balloon: u32,
    pub id: String,
    pub label: String,
    pub requirement: String,
    pub algorithm_id: String,
    pub value_m: f64,
    pub formatted_mm: String,
    pub formatter_id: String,
    pub side: String,
    pub outcome: Outcome,
    pub rule_id: String,
    pub uec: String,
    pub evaluation_basis: String,
    pub driving_index: Option<u32>,
}

/// One entry in the hash-chained semantic journal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalEntry {
    pub seq: u64,
    pub command_id: String,
    pub prev_hash: Option<Digest>,
    pub result_digest: Digest,
    pub entry_hash: Digest,
}

/// Complete verified output of one Vertical Slice 0 run.
#[derive(Debug, Clone)]
pub struct SliceOutput {
    pub part_number: String,
    pub revision: String,
    pub serial_number: String,
    pub drf_origin_m: [f64; 3],
    pub drf_axes: [[f64; 3]; 3],
    pub characteristics: Vec<CharacteristicResult>,
    pub journal: Vec<JournalEntry>,
    pub journal_head: Digest,
    pub form3_csv: String,
    pub records_json: Vec<u8>,
    pub package_bytes: Vec<u8>,
    pub package_digest: Digest,
    pub verified_members: usize,
}

/// Executes the full Vertical Slice 0 pipeline end-to-end and verifies the generated Result Package.
pub fn run_slice(job: &JobSpec) -> Result<SliceOutput, SliceError> {
    // Step 1: Canonicalise imported points up front (validates finiteness before fitting).
    let job_bytes = stream_job_json(job)?;

    // Step 2: Build 3-2-1 Datum Reference Frame via certified tangential planes (fid-gps + fid-fit).
    let sim_alg = AlgId::parse(DATUM_SIM_ALG).map_err(|e| SliceError::new("slice.drf", e.to_string()))?;
    let dmt_key = DmtKey::parse(DATUM_DMT_KEY).map_err(|e| SliceError::new("slice.drf", e.to_string()))?;
    let planes = [
        MeasuredPlane { label: "A", xyz: &job.datum_a, nominal_outward: [0.0, 0.0, 1.0] },
        MeasuredPlane { label: "B", xyz: &job.datum_b, nominal_outward: [0.0, -1.0, 0.0] },
        MeasuredPlane { label: "C", xyz: &job.datum_c, nominal_outward: [-1.0, 0.0, 0.0] },
    ];
    let measured_drf = build_measured_planar_drf(&planes, &sim_alg, &dmt_key)
        .map_err(|e| SliceError::new("slice.drf", e.to_string()))?;
    let drf = measured_drf.drf();
    let drf_origin = drf.origin();
    let drf_axes = drf.axes();
    let drf_bytes = stream_drf_json(drf_origin, drf_axes)?;

    // Step 3: Fit Datum A least-squares plane (fid-fit::ls_lin) and Bore cylinder (fid-fit::ls_cyl).
    let ls_params = FitParams::new(Method::LeastSquares);
    let datum_a_view = PointsView::new(&job.datum_a, None).map_err(|e| SliceError::new("slice.fit", e.to_string()))?;
    let plane_a_fit =
        PlaneLs.fit(&datum_a_view, &ls_params, None).map_err(|e| SliceError::new("slice.fit", e.to_string()))?;
    let (plane_a_point, plane_a_normal) = match &plane_a_fit.feature {
        FittedFeature::Plane { p, n } => (*p, *n),
        _ => return Err(SliceError::new("slice.fit", "expected fitted plane")),
    };

    let bore_view = PointsView::new(&job.bore_points, None).map_err(|e| SliceError::new("slice.fit", e.to_string()))?;
    let cyl_fit: CylinderFit =
        fit_cylinder(&bore_view, &ls_params, Some(0)).map_err(|e| SliceError::new("slice.fit", e.to_string()))?;
    let (bore_p, bore_d, bore_r) = match &cyl_fit.result.feature {
        FittedFeature::Cylinder { p, d, r } => (*p, *d, *r),
        _ => return Err(SliceError::new("slice.fit", "expected fitted cylinder")),
    };
    let cyl_bytes = stream_cyl_fit_json(bore_p, bore_d, bore_r, cyl_fit.result.stats.rms)?;

    // Step 4: Evaluate 4 GD&T / dimensional characteristics with closed-form ZoneShape & fmt.length@1.
    let rule_id = RuleId::parse(DECISION_RULE_ID).map_err(|e| SliceError::new("slice.rule", e.to_string()))?;
    let rule_id_str = rule_id.to_string();

    // Balloon 1: Flatness of Datum A (TwoPlanes zone centred on LS plane).
    let flat_pose = Pose::new(plane_a_point, plane_a_normal);
    let flat_usage = if job.datum_a.len() <= 64 * 3 {
        let mut stack_pts = [[0.0f64; 3]; 64];
        let count = job.datum_a.len() / 3;
        for (dst, c) in stack_pts[..count].iter_mut().zip(job.datum_a.chunks_exact(3)) {
            *dst = [c[0], c[1], c[2]];
        }
        ZoneShape::TwoPlanes
            .usage(&flat_pose, ZoneInput::Points(&stack_pts[..count]))
            .map_err(|e| SliceError::new("slice.zone", e.to_string()))?
    } else {
        let datum_a_pts = triples_to_p3(&job.datum_a);
        ZoneShape::TwoPlanes
            .usage(&flat_pose, ZoneInput::Points(&datum_a_pts))
            .map_err(|e| SliceError::new("slice.zone", e.to_string()))?
    };
    let (flat_lim, flat_lbl) = parse_limit_and_mm_label(&job.flatness_limit_m)?;
    let ch1 = build_char_result(
        1,
        "CHAR-001",
        "Datum A Flatness",
        format!("Flatness <= {flat_lbl} mm"),
        "gdt.zone.two_planes@1.0.0",
        flat_usage.size_m,
        None,
        Some(flat_lim),
        &rule_id_str,
        Some(flat_usage.driving_index),
    )?;

    // Balloon 2: Bore Diameter (2 * radius from KNP-1 least-squares cylinder).
    let bore_dia_m = 2.0 * bore_r;
    let (dia_lo, dia_lo_lbl) = parse_limit_and_mm_label(&job.diameter_lower_m)?;
    let (dia_hi, dia_hi_lbl) = parse_limit_and_mm_label(&job.diameter_upper_m)?;
    let ch2 = build_char_result(
        2,
        "CHAR-002",
        "Bore Diameter",
        format!("Dia {dia_lo_lbl}..{dia_hi_lbl} mm"),
        &cyl_fit.result.algorithm.to_string(),
        bore_dia_m,
        Some(dia_lo),
        Some(dia_hi),
        &rule_id_str,
        None,
    )?;

    // Build two axis endpoints spanning the measured bore depth along the fitted axis.
    let (axis_end_lo, axis_end_hi) = bore_axis_endpoints(&job.bore_points, bore_p, bore_d)?;

    // Balloon 3: True Position of Bore axis to [A|B|C] (Cylinder zone along DRF z at nominal XY).
    let nom_x = job.bore_nominal_xy_m[0];
    let nom_y = job.bore_nominal_xy_m[1];
    let nom_origin = [
        drf_origin[0] + nom_x * drf_axes[0][0] + nom_y * drf_axes[1][0],
        drf_origin[1] + nom_x * drf_axes[0][1] + nom_y * drf_axes[1][1],
        drf_origin[2] + nom_x * drf_axes[0][2] + nom_y * drf_axes[1][2],
    ];
    let pos_pose = Pose::new(nom_origin, drf_axes[2]);
    let axis_pair = [axis_end_lo, axis_end_hi];
    let pos_usage = ZoneShape::Cylinder
        .usage(&pos_pose, ZoneInput::Points(&axis_pair))
        .map_err(|e| SliceError::new("slice.zone", e.to_string()))?;
    let (pos_lim, pos_lbl) = parse_limit_and_mm_label(&job.position_limit_m)?;
    let ch3 = build_char_result(
        3,
        "CHAR-003",
        "Bore True Position [A|B|C]",
        format!("Pos Dia {pos_lbl} | A | B | C"),
        "gdt.zone.cylinder@1.0.0",
        pos_usage.size_m,
        None,
        Some(pos_lim),
        &rule_id_str,
        Some(pos_usage.driving_index),
    )?;

    // Balloon 4: Perpendicularity of Bore axis to [A] (Cylinder zone along DRF z at bore midpoint).
    let perp_pose = Pose::new(bore_p, drf_axes[2]);
    let perp_usage = ZoneShape::Cylinder
        .usage(&perp_pose, ZoneInput::Points(&axis_pair))
        .map_err(|e| SliceError::new("slice.zone", e.to_string()))?;
    let (perp_lim, perp_lbl) = parse_limit_and_mm_label(&job.perp_limit_m)?;
    let ch4 = build_char_result(
        4,
        "CHAR-004",
        "Bore Perpendicularity [A]",
        format!("Perp Dia {perp_lbl} | A"),
        "gdt.zone.cylinder@1.0.0",
        perp_usage.size_m,
        None,
        Some(perp_lim),
        &rule_id_str,
        Some(perp_usage.driving_index),
    )?;

    let characteristics = vec![ch1, ch2, ch3, ch4];
    let records_json = stream_records_json(job, &characteristics)?;

    // Step 5: Generate AS9102 Form 3 starter CSV and batch-hash all 7 independent artifacts.
    let form3_csv = render_form3_csv(job, &characteristics);
    let profile_bytes = stream_profile_json(job);
    let kernel_bytes = stream_kernel_json();
    let mut batch_raw = [[0u8; 32]; 7];
    digest_batch(
        &[&job_bytes, &records_json, form3_csv.as_bytes(), &drf_bytes, &cyl_bytes, &profile_bytes, &kernel_bytes],
        &mut batch_raw,
    );
    let points_digest = Digest::from_bytes(batch_raw[0]);
    let records_digest = Digest::from_bytes(batch_raw[1]);
    let csv_digest = Digest::from_bytes(batch_raw[2]);
    let drf_digest = Digest::from_bytes(batch_raw[3]);
    let bore_fit_digest = Digest::from_bytes(batch_raw[4]);
    let profile_digest = Digest::from_bytes(batch_raw[5]);
    let kernel_manifest_digest = Digest::from_bytes(batch_raw[6]);

    let mut journal = Vec::with_capacity(5);
    append_journal(&mut journal, "import.measured_points@1", points_digest)?;
    append_journal(&mut journal, "gdt.build_drf@1", drf_digest)?;
    append_journal(&mut journal, "fit.ls_cylinder@1", bore_fit_digest)?;
    append_journal(&mut journal, "gdt.evaluate_characteristics@1", records_digest)?;
    append_journal(&mut journal, "report.export_form3_csv@1", csv_digest)?;

    let journal_head =
        journal.last().map(|e| e.entry_hash).ok_or_else(|| SliceError::new("slice.internal", "journal is empty"))?;

    let journal_bytes = stream_journal_json(&journal)?;

    // Step 6: Build deterministic ZIP Result Package via fid-pkg and verify it fail-closed.
    let pkg_input = PackageInput {
        created_by: format!("fid-slice/{}", env!("CARGO_PKG_VERSION")),
        evidence_tier: EvidenceTier::Points,
        profile_digest,
        kernel_manifest_digest,
        result_count: characteristics.len() as u64,
        members: vec![
            member("journal/events.json", "application/json", journal_bytes)?,
            member("kernel/algorithms.json", "application/json", kernel_bytes)?,
            member("points/measured.json", "application/json", job_bytes)?,
            member("profile/spec.json", "application/json", profile_bytes)?,
            member("results/form3.csv", "text/csv", form3_csv.as_bytes().to_vec())?,
            member("results/records.json", "application/json", records_json.clone())?,
        ],
    };
    let built = build_package(&pkg_input).map_err(|e| SliceError::new("slice.pkg", e.to_string()))?;
    let package_bytes = built.container;
    let package_digest = to_fid_digest(&package_bytes)?;

    let verified_members = verify_package_bytes(&package_bytes)?;

    Ok(SliceOutput {
        part_number: job.part_number.clone(),
        revision: job.revision.clone(),
        serial_number: job.serial_number.clone(),
        drf_origin_m: drf_origin,
        drf_axes,
        characteristics,
        journal,
        journal_head,
        form3_csv,
        records_json,
        package_bytes,
        package_digest,
        verified_members,
    })
}

/// Opens and fail-closed verifies a `.zip` Result Package via `fid_pkg::reader::PackageReader`.
pub fn verify_package_bytes(bytes: &[u8]) -> Result<usize, SliceError> {
    PackageReader::verify_bytes(bytes).map_err(|e| SliceError::new("slice.verify", format!("verification failed: {e}")))
}

#[allow(clippy::too_many_arguments)]
fn build_char_result(
    balloon: u32,
    id: &str,
    label: &str,
    requirement: String,
    algorithm_id: &str,
    value_m: f64,
    lower: Option<Decimal>,
    upper: Option<Decimal>,
    rule_id_str: &str,
    driving_index: Option<u32>,
) -> Result<CharacteristicResult, SliceError> {
    let spec = FormatSpec {
        formatter: FormatterId::LENGTH_V1,
        unit: Unit::Mm,
        precision: Precision::Decimals(4),
        limits: Some(Limits { lower, upper }),
    };
    let reported: Reported = fmt_kernel(value_m, &spec).map_err(|e| SliceError::new("slice.format", e.to_string()))?;

    let (outcome, side_str) = match reported.side {
        SideOutcome::Within | SideOutcome::NoLimits => (Outcome::Conforms, "within"),
        SideOutcome::AboveUpper => (Outcome::Nonconforms, "above"),
        SideOutcome::BelowLower => (Outcome::Nonconforms, "below"),
        SideOutcome::Undecidable => (Outcome::NotDecidable(NotDecidableReason::RuleMissing), "undecidable"),
    };

    let mut formatted_mm = reported.value;
    formatted_mm.push_str(" mm");
    let formatter_id = if reported.formatter == FormatterId::LENGTH_V1 {
        "fmt.length@1".to_owned()
    } else {
        reported.formatter.to_string()
    };

    Ok(CharacteristicResult {
        balloon,
        id: id.to_owned(),
        label: label.to_owned(),
        requirement,
        algorithm_id: algorithm_id.to_owned(),
        value_m,
        formatted_mm,
        formatter_id,
        side: side_str.to_owned(),
        outcome,
        rule_id: rule_id_str.to_owned(),
        uec: "UEC-0".to_owned(),
        evaluation_basis: "POINTS".to_owned(),
        driving_index,
    })
}

fn bore_axis_endpoints(flat_xyz: &[f64], p0: P3, d: P3) -> Result<(P3, P3), SliceError> {
    let mut t_min = f64::INFINITY;
    let mut t_max = f64::NEG_INFINITY;
    for p in flat_xyz.chunks_exact(3) {
        let rx = p[0] - p0[0];
        let ry = p[1] - p0[1];
        let rz = p[2] - p0[2];
        let t = (rx * d[0] + ry * d[1]) + rz * d[2];
        if !t.is_finite() {
            return Err(SliceError::new("slice.zone", "non-finite axial projection"));
        }
        if t < t_min {
            t_min = t;
        }
        if t > t_max {
            t_max = t;
        }
    }
    if !t_min.is_finite() || !t_max.is_finite() {
        return Err(SliceError::new("slice.zone", "empty bore point set"));
    }
    let lo = [p0[0] + t_min * d[0], p0[1] + t_min * d[1], p0[2] + t_min * d[2]];
    let hi = [p0[0] + t_max * d[0], p0[1] + t_max * d[1], p0[2] + t_max * d[2]];
    Ok((lo, hi))
}

fn triples_to_p3(flat: &[f64]) -> Vec<P3> {
    let mut out = Vec::with_capacity(flat.len() / 3);
    for c in flat.chunks_exact(3) {
        out.push([c[0], c[1], c[2]]);
    }
    out
}

/// Validates and parses an exact decimal SI metre limit once, returning both the exact `Decimal`
/// and its 3-decimal millimetre display label.
fn parse_limit_and_mm_label(metres: &str) -> Result<(Decimal, String), SliceError> {
    let dec = Decimal::parse(metres).map_err(|e| SliceError::new("slice.limit", e.to_string()))?;
    let val_m = metres.parse::<f64>().map_err(|e| SliceError::new("slice.limit", e.to_string()))?;
    let spec = FormatSpec {
        formatter: FormatterId::LENGTH_V1,
        unit: Unit::Mm,
        precision: Precision::Decimals(3),
        limits: None,
    };
    let r = fmt_kernel(val_m, &spec).map_err(|e| SliceError::new("slice.format", e.to_string()))?;
    Ok((dec, r.value))
}

fn member(path: &str, media_type: &str, body: Vec<u8>) -> Result<MemberInput, SliceError> {
    let p = PkgPath::parse(path).map_err(|e| SliceError::new("slice.pkg", e.to_string()))?;
    Ok(MemberInput { path: p, media_type: media_type.to_owned(), body })
}

fn append_journal(journal: &mut Vec<JournalEntry>, command_id: &str, result_digest: Digest) -> Result<(), SliceError> {
    let seq = (journal.len() as u64) + 1;
    let prev_hash = journal.last().map(|e| e.entry_hash);
    let entry_hash = hash_journal_entry(seq, command_id, prev_hash, result_digest)?;
    journal.push(JournalEntry { seq, command_id: command_id.to_owned(), prev_hash, result_digest, entry_hash });
    Ok(())
}

fn hash_journal_entry(
    seq: u64,
    command_id: &str,
    prev_hash: Option<Digest>,
    result_digest: Digest,
) -> Result<Digest, SliceError> {
    let plain_cmd = command_id.len() <= 64 && command_id.bytes().all(|b| b >= 0x20 && b != b'"' && b != b'\\');
    if plain_cmd && seq <= (1u64 << 53) {
        // Max bytes: 15 + 64 + 15 + 71 + 19 + 71 + 8 + 16 + 1 = 280 <= 320.
        let mut buf = [0u8; 320];
        let mut pos = 0usize;
        let push = |buf: &mut [u8; 320], pos: &mut usize, s: &[u8]| {
            let end = *pos + s.len();
            if let Some(dst) = buf.get_mut(*pos..end) {
                dst.copy_from_slice(s);
                *pos = end;
            }
        };
        push(&mut buf, &mut pos, b"{\"command_id\":\"");
        push(&mut buf, &mut pos, command_id.as_bytes());
        match &prev_hash {
            Some(h) => {
                push(&mut buf, &mut pos, b"\",\"prev_hash\":\"");
                push(&mut buf, &mut pos, h.as_str().as_bytes());
                push(&mut buf, &mut pos, b"\",\"result_digest\":\"");
            }
            None => {
                push(&mut buf, &mut pos, b"\",\"prev_hash\":null,\"result_digest\":\"");
            }
        }
        push(&mut buf, &mut pos, result_digest.as_str().as_bytes());
        push(&mut buf, &mut pos, b"\",\"seq\":");
        let mut num_buf = [0u8; 20];
        let mut npos = 20usize;
        let mut v = seq;
        loop {
            npos -= 1;
            num_buf[npos] = b'0' + ((v % 10) as u8);
            v /= 10;
            if v == 0 {
                break;
            }
        }
        push(&mut buf, &mut pos, &num_buf[npos..]);
        push(&mut buf, &mut pos, b"}");
        return to_fid_digest(&buf[..pos]);
    }
    let bytes = stream_journal_entry_bytes(seq, command_id, prev_hash, result_digest)?;
    to_fid_digest(&bytes)
}

fn stream_journal_entry_bytes(
    seq: u64,
    command_id: &str,
    prev_hash: Option<Digest>,
    result_digest: Digest,
) -> Result<Vec<u8>, SliceError> {
    let mut out = Vec::with_capacity(224 + command_id.len());
    out.extend_from_slice(b"{\"command_id\":");
    write_canonical_str(&mut out, command_id);
    match &prev_hash {
        Some(h) => {
            out.extend_from_slice(b",\"prev_hash\":\"");
            out.extend_from_slice(h.as_str().as_bytes());
            out.extend_from_slice(b"\",\"result_digest\":\"");
        }
        None => {
            out.extend_from_slice(b",\"prev_hash\":null,\"result_digest\":\"");
        }
    }
    out.extend_from_slice(result_digest.as_str().as_bytes());
    out.extend_from_slice(b"\",\"seq\":");
    write_seq_num(&mut out, seq)?;
    out.push(b'}');
    Ok(out)
}

fn render_form3_csv(job: &JobSpec, chars: &[CharacteristicResult]) -> String {
    const HEADER: &str = "balloon,char_id,part_number,revision,serial_number,label,requirement,result,outcome,rule_id,uec,evaluation_basis,algorithm_id,formatter_id\n";
    let mut out = String::with_capacity(HEADER.len() + chars.len().saturating_mul(192));
    out.push_str(HEADER);
    for c in chars {
        let _ = write!(out, "{}", c.balloon);
        let fields = [
            c.id.as_str(),
            job.part_number.as_str(),
            job.revision.as_str(),
            job.serial_number.as_str(),
            c.label.as_str(),
            c.requirement.as_str(),
            c.formatted_mm.as_str(),
            outcome_str(c.outcome),
            c.rule_id.as_str(),
            c.uec.as_str(),
            c.evaluation_basis.as_str(),
            c.algorithm_id.as_str(),
            c.formatter_id.as_str(),
        ];
        for field in fields {
            out.push(',');
            push_csv_field(&mut out, field);
        }
        out.push('\n');
    }
    out
}

/// Neutralises spreadsheet formula-injection prefixes on untrusted free text and RFC-4180 quotes
/// directly into `out` without intermediate allocations.
fn push_csv_field(out: &mut String, s: &str) {
    let prefix = matches!(s.as_bytes().first(), Some(b'=' | b'@' | b'\t' | b'\r'));
    let quote = s.bytes().any(|b| b == b',' || b == b'"' || b == b'\n');
    if !prefix && !quote {
        out.push_str(s);
        return;
    }
    if quote {
        out.push('"');
    }
    if prefix {
        out.push('\'');
    }
    if quote {
        let mut start = 0usize;
        for (i, &b) in s.as_bytes().iter().enumerate() {
            if b == b'"' {
                out.push_str(&s[start..=i]);
                out.push('"');
                start = i + 1;
            }
        }
        if start < s.len() {
            out.push_str(&s[start..]);
        }
        out.push('"');
    } else {
        out.push_str(s);
    }
}

pub fn outcome_str(o: Outcome) -> &'static str {
    o.wire()
}

fn f64_to_cvalue(v: f64) -> Result<CValue, SliceError> {
    if !v.is_finite() {
        return Err(SliceError::new("slice.canon", "non-finite float"));
    }
    Ok(CValue::Num(v))
}

fn f64_slice_to_cvalue(xs: &[f64]) -> Result<CValue, SliceError> {
    let mut arr = Vec::with_capacity(xs.len());
    for &x in xs {
        arr.push(f64_to_cvalue(x)?);
    }
    Ok(CValue::Arr(arr))
}

#[inline]
fn write_f64_checked(out: &mut Vec<u8>, v: f64) -> Result<(), SliceError> {
    write_canonical_f64(out, v).map_err(|_| SliceError::new("slice.canon", "non-finite float"))
}

fn write_f64_array(out: &mut Vec<u8>, xs: &[f64]) -> Result<(), SliceError> {
    out.push(b'[');
    for (i, &x) in xs.iter().enumerate() {
        if i > 0 {
            out.push(b',');
        }
        write_f64_checked(out, x)?;
    }
    out.push(b']');
    Ok(())
}

#[inline]
fn write_seq_num(out: &mut Vec<u8>, seq: u64) -> Result<(), SliceError> {
    if seq <= (1u64 << 53) {
        write_u64_digits(out, seq);
        Ok(())
    } else {
        write_f64_checked(out, seq as f64)
    }
}

/// Streams `JobSpec` directly as RFC 8785 canonical JSON (keys in strict UTF-16/ASCII order).
fn stream_job_json(job: &JobSpec) -> Result<Vec<u8>, SliceError> {
    let n_floats = job.datum_a.len() + job.datum_b.len() + job.datum_c.len() + job.bore_points.len() + 2;
    let mut out = Vec::with_capacity(384 + n_floats.saturating_mul(14));
    out.extend_from_slice(b"{\"bore_nominal_xy_m\":");
    write_f64_array(&mut out, &job.bore_nominal_xy_m)?;
    out.extend_from_slice(b",\"bore_points\":");
    write_f64_array(&mut out, &job.bore_points)?;
    out.extend_from_slice(b",\"datum_a\":");
    write_f64_array(&mut out, &job.datum_a)?;
    out.extend_from_slice(b",\"datum_b\":");
    write_f64_array(&mut out, &job.datum_b)?;
    out.extend_from_slice(b",\"datum_c\":");
    write_f64_array(&mut out, &job.datum_c)?;
    out.extend_from_slice(b",\"dialect\":");
    write_canonical_str(&mut out, &job.dialect);
    out.extend_from_slice(b",\"diameter_lower_m\":");
    write_canonical_str(&mut out, &job.diameter_lower_m);
    out.extend_from_slice(b",\"diameter_upper_m\":");
    write_canonical_str(&mut out, &job.diameter_upper_m);
    out.extend_from_slice(b",\"flatness_limit_m\":");
    write_canonical_str(&mut out, &job.flatness_limit_m);
    out.extend_from_slice(b",\"part_number\":");
    write_canonical_str(&mut out, &job.part_number);
    out.extend_from_slice(b",\"perp_limit_m\":");
    write_canonical_str(&mut out, &job.perp_limit_m);
    out.extend_from_slice(b",\"position_limit_m\":");
    write_canonical_str(&mut out, &job.position_limit_m);
    out.extend_from_slice(b",\"revision\":");
    write_canonical_str(&mut out, &job.revision);
    out.extend_from_slice(b",\"serial_number\":");
    write_canonical_str(&mut out, &job.serial_number);
    out.push(b'}');
    Ok(out)
}

fn stream_drf_json(origin: [f64; 3], axes: [[f64; 3]; 3]) -> Result<Vec<u8>, SliceError> {
    let mut out = Vec::with_capacity(256);
    out.extend_from_slice(b"{\"origin_m\":");
    write_f64_array(&mut out, &origin)?;
    out.extend_from_slice(b",\"x\":");
    write_f64_array(&mut out, &axes[0])?;
    out.extend_from_slice(b",\"y\":");
    write_f64_array(&mut out, &axes[1])?;
    out.extend_from_slice(b",\"z\":");
    write_f64_array(&mut out, &axes[2])?;
    out.push(b'}');
    Ok(out)
}

fn stream_cyl_fit_json(p: [f64; 3], d: [f64; 3], r: f64, rms: f64) -> Result<Vec<u8>, SliceError> {
    let mut out = Vec::with_capacity(256);
    out.extend_from_slice(b"{\"direction\":");
    write_f64_array(&mut out, &d)?;
    out.extend_from_slice(b",\"point_m\":");
    write_f64_array(&mut out, &p)?;
    out.extend_from_slice(b",\"radius_m\":");
    write_f64_checked(&mut out, r)?;
    out.extend_from_slice(b",\"rms_m\":");
    write_f64_checked(&mut out, rms)?;
    out.push(b'}');
    Ok(out)
}

fn stream_records_json(job: &JobSpec, chars: &[CharacteristicResult]) -> Result<Vec<u8>, SliceError> {
    let mut out = Vec::with_capacity(160 + chars.len().saturating_mul(420));
    out.extend_from_slice(b"{\"dialect\":");
    write_canonical_str(&mut out, &job.dialect);
    out.extend_from_slice(b",\"part_number\":");
    write_canonical_str(&mut out, &job.part_number);
    out.extend_from_slice(b",\"records\":[");
    for (i, c) in chars.iter().enumerate() {
        if i > 0 {
            out.push(b',');
        }
        out.extend_from_slice(b"{\"algorithm_id\":");
        write_canonical_str(&mut out, &c.algorithm_id);
        out.extend_from_slice(b",\"balloon\":");
        write_u64_digits(&mut out, u64::from(c.balloon));
        out.extend_from_slice(b",\"characteristic_id\":");
        write_canonical_str(&mut out, &c.id);
        if let Some(idx) = c.driving_index {
            out.extend_from_slice(b",\"driving_index\":");
            write_u64_digits(&mut out, u64::from(idx));
        }
        out.extend_from_slice(b",\"evaluation_basis\":");
        write_canonical_str(&mut out, &c.evaluation_basis);
        out.extend_from_slice(b",\"formatted_value\":");
        write_canonical_str(&mut out, &c.formatted_mm);
        out.extend_from_slice(b",\"formatter_id\":");
        write_canonical_str(&mut out, &c.formatter_id);
        out.extend_from_slice(b",\"label\":");
        write_canonical_str(&mut out, &c.label);
        out.extend_from_slice(b",\"outcome\":");
        write_canonical_str(&mut out, outcome_str(c.outcome));
        out.extend_from_slice(b",\"requirement\":");
        write_canonical_str(&mut out, &c.requirement);
        out.extend_from_slice(b",\"rule_id\":");
        write_canonical_str(&mut out, &c.rule_id);
        out.extend_from_slice(b",\"side\":");
        write_canonical_str(&mut out, &c.side);
        out.extend_from_slice(b",\"uec\":");
        write_canonical_str(&mut out, &c.uec);
        out.extend_from_slice(b",\"value_m\":");
        write_f64_checked(&mut out, c.value_m)?;
        out.push(b'}');
    }
    out.extend_from_slice(b"],\"revision\":");
    write_canonical_str(&mut out, &job.revision);
    out.extend_from_slice(b",\"serial_number\":");
    write_canonical_str(&mut out, &job.serial_number);
    out.push(b'}');
    Ok(out)
}

fn stream_journal_json(entries: &[JournalEntry]) -> Result<Vec<u8>, SliceError> {
    let mut out = Vec::with_capacity(16 + entries.len().saturating_mul(320));
    out.push(b'[');
    for (i, e) in entries.iter().enumerate() {
        if i > 0 {
            out.push(b',');
        }
        out.extend_from_slice(b"{\"command_id\":");
        write_canonical_str(&mut out, &e.command_id);
        out.extend_from_slice(b",\"entry_hash\":\"");
        out.extend_from_slice(e.entry_hash.as_str().as_bytes());
        match &e.prev_hash {
            Some(h) => {
                out.extend_from_slice(b"\",\"prev_hash\":\"");
                out.extend_from_slice(h.as_str().as_bytes());
                out.extend_from_slice(b"\",\"result_digest\":\"");
            }
            None => {
                out.extend_from_slice(b"\",\"prev_hash\":null,\"result_digest\":\"");
            }
        }
        out.extend_from_slice(e.result_digest.as_str().as_bytes());
        out.extend_from_slice(b"\",\"seq\":");
        write_seq_num(&mut out, e.seq)?;
        out.push(b'}');
    }
    out.push(b']');
    Ok(out)
}

fn stream_profile_json(job: &JobSpec) -> Vec<u8> {
    let mut out = Vec::with_capacity(128 + job.dialect.len());
    out.extend_from_slice(b"{\"decision_rule\":");
    write_canonical_str(&mut out, DECISION_RULE_ID);
    out.extend_from_slice(b",\"dialect\":");
    write_canonical_str(&mut out, &job.dialect);
    out.extend_from_slice(b",\"governance_profile\":\"lean\",\"slice\":\"vertical-slice-0\"}");
    out
}

fn stream_kernel_json() -> Vec<u8> {
    let mut out = Vec::with_capacity(192);
    out.extend_from_slice(b"{\"datum_dmt_key\":");
    write_canonical_str(&mut out, DATUM_DMT_KEY);
    out.extend_from_slice(b",\"datum_sim_alg\":");
    write_canonical_str(&mut out, DATUM_SIM_ALG);
    out.extend_from_slice(b",\"formatter\":\"fmt.length@1\",\"numeric_profile\":\"KNP-1\",\"slice_version\":");
    write_canonical_str(&mut out, env!("CARGO_PKG_VERSION"));
    out.push(b'}');
    out
}

fn to_fid_digest(bytes: &[u8]) -> Result<Digest, SliceError> {
    Ok(Digest::from_bytes(digest_bytes(bytes).0))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use fid_canon::to_canonical_bytes;

    fn drf_to_cvalue(origin: [f64; 3], axes: [[f64; 3]; 3]) -> Result<CValue, SliceError> {
        let mut obj = BTreeMap::new();
        obj.insert("origin_m".into(), f64_slice_to_cvalue(&origin)?);
        obj.insert("x".into(), f64_slice_to_cvalue(&axes[0])?);
        obj.insert("y".into(), f64_slice_to_cvalue(&axes[1])?);
        obj.insert("z".into(), f64_slice_to_cvalue(&axes[2])?);
        Ok(CValue::Obj(obj))
    }

    fn cyl_fit_to_cvalue(p: [f64; 3], d: [f64; 3], r: f64, rms: f64) -> Result<CValue, SliceError> {
        let mut obj = BTreeMap::new();
        obj.insert("point_m".into(), f64_slice_to_cvalue(&p)?);
        obj.insert("direction".into(), f64_slice_to_cvalue(&d)?);
        obj.insert("radius_m".into(), f64_to_cvalue(r)?);
        obj.insert("rms_m".into(), f64_to_cvalue(rms)?);
        Ok(CValue::Obj(obj))
    }

    fn records_to_cvalue(job: &JobSpec, chars: &[CharacteristicResult]) -> Result<CValue, SliceError> {
        let mut rows = Vec::with_capacity(chars.len());
        for c in chars {
            let mut r = BTreeMap::new();
            r.insert("algorithm_id".into(), CValue::Str(c.algorithm_id.clone()));
            r.insert("balloon".into(), CValue::Num(f64::from(c.balloon)));
            r.insert("characteristic_id".into(), CValue::Str(c.id.clone()));
            r.insert("evaluation_basis".into(), CValue::Str(c.evaluation_basis.clone()));
            r.insert("formatted_value".into(), CValue::Str(c.formatted_mm.clone()));
            r.insert("formatter_id".into(), CValue::Str(c.formatter_id.clone()));
            r.insert("label".into(), CValue::Str(c.label.clone()));
            r.insert("outcome".into(), CValue::Str(outcome_str(c.outcome).to_owned()));
            r.insert("requirement".into(), CValue::Str(c.requirement.clone()));
            r.insert("rule_id".into(), CValue::Str(c.rule_id.clone()));
            r.insert("side".into(), CValue::Str(c.side.clone()));
            r.insert("uec".into(), CValue::Str(c.uec.clone()));
            r.insert("value_m".into(), f64_to_cvalue(c.value_m)?);
            if let Some(idx) = c.driving_index {
                r.insert("driving_index".into(), CValue::Num(f64::from(idx)));
            }
            rows.push(CValue::Obj(r));
        }
        let mut root = BTreeMap::new();
        root.insert("dialect".into(), CValue::Str(job.dialect.clone()));
        root.insert("part_number".into(), CValue::Str(job.part_number.clone()));
        root.insert("records".into(), CValue::Arr(rows));
        root.insert("revision".into(), CValue::Str(job.revision.clone()));
        root.insert("serial_number".into(), CValue::Str(job.serial_number.clone()));
        Ok(CValue::Obj(root))
    }

    fn journal_entry_to_cvalue(seq: u64, command_id: &str, prev_hash: Option<Digest>, result_digest: Digest) -> CValue {
        let mut obj = BTreeMap::new();
        obj.insert("command_id".into(), CValue::Str(command_id.to_owned()));
        obj.insert(
            "prev_hash".into(),
            match &prev_hash {
                Some(h) => CValue::Str(h.to_string()),
                None => CValue::Null,
            },
        );
        obj.insert("result_digest".into(), CValue::Str(result_digest.to_string()));
        obj.insert("seq".into(), CValue::Num(seq as f64));
        CValue::Obj(obj)
    }

    fn journal_to_cvalue(entries: &[JournalEntry]) -> CValue {
        let arr = entries
            .iter()
            .map(|e| {
                let mut obj = BTreeMap::new();
                obj.insert("command_id".into(), CValue::Str(e.command_id.clone()));
                obj.insert("entry_hash".into(), CValue::Str(e.entry_hash.to_string()));
                obj.insert(
                    "prev_hash".into(),
                    match &e.prev_hash {
                        Some(h) => CValue::Str(h.to_string()),
                        None => CValue::Null,
                    },
                );
                obj.insert("result_digest".into(), CValue::Str(e.result_digest.to_string()));
                obj.insert("seq".into(), CValue::Num(e.seq as f64));
                CValue::Obj(obj)
            })
            .collect();
        CValue::Arr(arr)
    }

    fn profile_to_cvalue(job: &JobSpec) -> CValue {
        let mut obj = BTreeMap::new();
        obj.insert("decision_rule".into(), CValue::Str(DECISION_RULE_ID.to_owned()));
        obj.insert("dialect".into(), CValue::Str(job.dialect.clone()));
        obj.insert("governance_profile".into(), CValue::Str("lean".to_owned()));
        obj.insert("slice".into(), CValue::Str("vertical-slice-0".to_owned()));
        CValue::Obj(obj)
    }

    fn kernel_to_cvalue() -> CValue {
        let mut obj = BTreeMap::new();
        obj.insert("datum_dmt_key".into(), CValue::Str(DATUM_DMT_KEY.to_owned()));
        obj.insert("datum_sim_alg".into(), CValue::Str(DATUM_SIM_ALG.to_owned()));
        obj.insert("formatter".into(), CValue::Str(FormatterId::LENGTH_V1.to_string()));
        obj.insert("numeric_profile".into(), CValue::Str("KNP-1".to_owned()));
        obj.insert("slice_version".into(), CValue::Str(env!("CARGO_PKG_VERSION").to_owned()));
        CValue::Obj(obj)
    }

    #[test]
    fn push_csv_field_matches_rfc4180_and_formula_neutralisation() {
        let esc = |s: &str| {
            let mut out = String::new();
            push_csv_field(&mut out, s);
            out
        };
        assert_eq!(esc("plain-text"), "plain-text");
        assert_eq!(esc("=SUM(A1)"), "'=SUM(A1)");
        assert_eq!(esc("@cmd"), "'@cmd");
        assert_eq!(esc("\ttab"), "'\ttab");
        assert_eq!(esc("\rcr"), "'\rcr");
        assert_eq!(esc("a,b"), "\"a,b\"");
        assert_eq!(esc("a\"b\"c"), "\"a\"\"b\"\"c\"");
        assert_eq!(esc("=1,\"2\"\n3"), "\"'=1,\"\"2\"\"\n3\"");
    }

    #[test]
    fn direct_canonical_streamers_match_cvalue_byte_for_byte_including_adversarial_inputs() {
        let mut job = demo_job();
        assert_eq!(stream_job_json(&job).unwrap(), to_canonical_bytes(&job.to_cvalue().unwrap()).unwrap());

        // Adversarial strings: quotes, backslashes, control chars, non-ASCII UTF-8.
        job.part_number = "PN\"\\/\x00\x08\t\n\x0c\r\x1fcafé日本".into();
        job.revision = "R\"\\1".into();
        job.serial_number = "SN\n\t\"007\\".into();
        job.dialect = "ISO\"\\café".into();
        assert_eq!(stream_job_json(&job).unwrap(), to_canonical_bytes(&job.to_cvalue().unwrap()).unwrap());
        assert_eq!(stream_profile_json(&job), to_canonical_bytes(&profile_to_cvalue(&job)).unwrap());
        assert_eq!(stream_kernel_json(), to_canonical_bytes(&kernel_to_cvalue()).unwrap());

        // DRF and cylinder streamers + non-finite error propagation.
        let origin = [-0.0, 1.25e-6, -42.5];
        let axes = [[1.0, 0.0, -0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        assert_eq!(
            stream_drf_json(origin, axes).unwrap(),
            to_canonical_bytes(&drf_to_cvalue(origin, axes).unwrap()).unwrap()
        );
        assert_eq!(stream_drf_json([f64::NAN, 0.0, 0.0], axes).unwrap_err().code, "slice.canon");

        let p = [0.05, 0.04, -0.015];
        let d = [0.0, 0.0, 1.0];
        assert_eq!(
            stream_cyl_fit_json(p, d, 0.01, 1e-7).unwrap(),
            to_canonical_bytes(&cyl_fit_to_cvalue(p, d, 0.01, 1e-7).unwrap()).unwrap()
        );
        assert_eq!(stream_cyl_fit_json(p, d, f64::INFINITY, 0.0).unwrap_err().code, "slice.canon");

        // Records streamer (both Some and None driving_index + adversarial strings).
        let out = run_slice(&demo_job()).unwrap();
        let mut adv_chars = out.characteristics.clone();
        adv_chars[0].label = "Flat\"\\\x01日本".into();
        adv_chars[1].requirement = "Dia\t\"\\".into();
        assert_eq!(
            stream_records_json(&job, &adv_chars).unwrap(),
            to_canonical_bytes(&records_to_cvalue(&job, &adv_chars).unwrap()).unwrap()
        );
        adv_chars[0].value_m = f64::NEG_INFINITY;
        assert_eq!(stream_records_json(&job, &adv_chars).unwrap_err().code, "slice.canon");

        // Journal entry fast stack path (<= 64 plain) and fallback path (escaped & > 64 bytes).
        let d1 = Digest::from_bytes([0x11; 32]);
        let d2 = Digest::from_bytes([0x22; 32]);
        for (seq, cmd, prev) in [
            (1u64, "short.cmd@1", None),
            (5u64, "gdt.evaluate_characteristics@1", Some(d1)),
            (99u64, "esc\"cmd\\\n\x00日本@1", Some(d1)),
            (
                (1u64 << 53) + 1024,
                "very_long_command_identifier_exceeding_sixty_four_bytes_threshold_12345@1",
                Some(d2),
            ),
        ] {
            let ref_bytes = to_canonical_bytes(&journal_entry_to_cvalue(seq, cmd, prev, d2)).unwrap();
            let got_hash = hash_journal_entry(seq, cmd, prev, d2).unwrap();
            assert_eq!(got_hash, Digest::from_bytes(digest_bytes(&ref_bytes).0), "cmd={cmd}");
            let streamed = stream_journal_entry_bytes(seq, cmd, prev, d2).unwrap();
            assert_eq!(streamed, ref_bytes, "streamed cmd={cmd}");
        }

        // Full journal array streamer (including adversarial command_id).
        let mut entries = out.journal.clone();
        entries[0].command_id = "adv\"\\\n日本@1".into();
        assert_eq!(stream_journal_json(&entries).unwrap(), to_canonical_bytes(&journal_to_cvalue(&entries)).unwrap());

        // Non-finite float in JobSpec rejected cleanly.
        let mut bad_job = demo_job();
        bad_job.datum_a[0] = f64::NAN;
        assert_eq!(stream_job_json(&bad_job).unwrap_err().code, "slice.canon");
    }
}
