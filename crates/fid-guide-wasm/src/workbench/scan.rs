//! `workbench.scan_compare`: Real 3D Scan-to-CAD signed deviation field (`fid-scan-cmp`)
//! paired with real SE(3) Iterative Closest Point best-fit alignment (`fid-align-solve`).
//!
//! Runs 100% pure KNP-1 Rust (`fid-geo-types`, `fid-geo-index`, `fid-geo-dist`,
//! `fid-geo-frame`, `fid-align-solve`, `fid-scan-cmp`, `fid-stats`) single-threaded (`threads: 1`)
//! for byte-exact `D0` parity between native CLI and `wasm32-wasip1`.

use std::collections::BTreeMap;
use std::sync::atomic::AtomicBool;

use fid_align_solve::{
    bestfit, validate, BestfitParams, Dof, DofLocks, FitStatus, FrameContext, LockFrameRef, Metric, Reference, Scope,
    StopCriteria, Threshold, WeightSpec,
};
use fid_canon::digest_bytes;
use fid_canon::CValue;
use fid_geo_dist::{BatchConfig, MeshTarget, SignTarget};
use fid_geo_frame::{FrameId, FrameTree, Rigid, Transform};
use fid_geo_index::PrimitiveBvh;
use fid_geo_types::{ElementKind, FrameRef, Mesh, PointSet};
use fid_kci::AlgorithmId;
use fid_num::{f as num_f, red};
use fid_scan_cmp::{deviation_field, DevStatus, DeviationField, FieldProvenance, Method as DevMethod, NominalRef};
use fid_stats::{histogram, BinRule};
use fid_types::Digest;

use crate::json_helpers::{
    c_bool, c_f64, c_str, c_u64, c_usize, c_vec_f64, opt_bool, opt_f64, opt_str, parse_points3d,
};
use crate::workbench::mesh_io::{parse_mesh_base64, parse_mesh_bytes, ParsedMesh};
use crate::workbench::unit_scale_m;
use crate::LabError;

const MAX_SCAN_POINTS: usize = 5000;

struct CadScene {
    id: String,
    title: String,
    /// Vertices in SI metres.
    verts_m: Vec<[f64; 3]>,
    /// Consistently outward-oriented closed manifold triangles.
    tris: Vec<[u64; 3]>,
    /// Wireframe edge index pairs for clean 3D rendering.
    edges: Vec<[u64; 2]>,
    /// Default realistic measured scan points on nominal surface + machining error (metres).
    surface_pts_m: Vec<[f64; 3]>,
    /// Default initial fixture misalignment `(tx_mm, ty_mm, tz_mm, rx_deg, ry_deg, rz_deg)`.
    default_misalign: [f64; 6],
    /// Default bilateral profile tolerance band `±tol_um`.
    default_tol_um: f64,
}

/// Runs `workbench.scan_compare` (BEFORE deviation field -> SE(3) ICP -> AFTER deviation field).
pub fn scan_compare(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let scene = if let Some(b64) = opt_str(params, "cad_mesh_base64")?.filter(|s| !s.trim().is_empty()) {
        let unit = opt_str(params, "cad_unit")?.unwrap_or("mm");
        let name = opt_str(params, "cad_file_name")?.unwrap_or("Uploaded CAD Mesh");
        if name.len() > 128 {
            return Err(LabError::new("param_out_of_range", "`cad_file_name` exceeds 128 bytes"));
        }
        scene_from_parsed(parse_mesh_base64(b64, unit, name)?)?
    } else if let Some(txt) = opt_str(params, "cad_mesh_text")?.filter(|s| !s.trim().is_empty()) {
        let unit = opt_str(params, "cad_unit")?.unwrap_or("mm");
        let name = opt_str(params, "cad_file_name")?.unwrap_or("Uploaded CAD Mesh");
        if name.len() > 128 {
            return Err(LabError::new("param_out_of_range", "`cad_file_name` exceeds 128 bytes"));
        }
        scene_from_parsed(parse_mesh_bytes(txt.as_bytes(), unit, name)?)?
    } else {
        let preset = opt_str(params, "preset")?.unwrap_or("stepped_block");
        build_scene(preset)?
    };

    let metric_str = opt_str(params, "metric")?.unwrap_or("point_to_plane");
    let metric = match metric_str {
        "point_to_plane" => Metric::PointToPlane,
        "point_to_point" => Metric::PointToPoint,
        other => {
            return Err(LabError::new(
                "invalid_param",
                format!("unsupported ICP metric `{other}` (use point_to_plane or point_to_point)"),
            ));
        }
    };
    let lock_z = opt_bool(params, "lock_z", false)?;
    let tol_um = opt_f64(params, "tol_um")?.unwrap_or(scene.default_tol_um);
    if tol_um <= 0.0 || tol_um > 5000.0 {
        return Err(LabError::new("invalid_param", "tol_um must be in (0, 5000]"));
    }

    let tx_mm = opt_f64(params, "tx_mm")?.unwrap_or(scene.default_misalign[0]);
    let ty_mm = opt_f64(params, "ty_mm")?.unwrap_or(scene.default_misalign[1]);
    let tz_mm = opt_f64(params, "tz_mm")?.unwrap_or(scene.default_misalign[2]);
    let rx_deg = opt_f64(params, "rx_deg")?.unwrap_or(scene.default_misalign[3]);
    let ry_deg = opt_f64(params, "ry_deg")?.unwrap_or(scene.default_misalign[4]);
    let rz_deg = opt_f64(params, "rz_deg")?.unwrap_or(scene.default_misalign[5]);
    for (name, val, lim) in [
        ("tx_mm", tx_mm, 10.0),
        ("ty_mm", ty_mm, 10.0),
        ("tz_mm", tz_mm, 10.0),
        ("rx_deg", rx_deg, 15.0),
        ("ry_deg", ry_deg, 15.0),
        ("rz_deg", rz_deg, 15.0),
    ] {
        if val.abs() > lim {
            return Err(LabError::new("param_out_of_range", format!("`{name}` magnitude exceeds {lim}")));
        }
    }

    let frame = FrameRef::from_bytes([7; 16]);
    let mesh = Mesh::from_points(frame, &scene.verts_m, &scene.tris)
        .map_err(|e| LabError::new("mesh_error", format!("{e:?}")))?;
    let mut tri_corners: Vec<[[f64; 3]; 3]> = Vec::with_capacity(scene.tris.len());
    let mut tri_ids: Vec<u64> = Vec::with_capacity(scene.tris.len());
    for (idx, tr) in scene.tris.iter().enumerate() {
        let (Some(&a), Some(&b), Some(&c)) =
            (scene.verts_m.get(tr[0] as usize), scene.verts_m.get(tr[1] as usize), scene.verts_m.get(tr[2] as usize))
        else {
            return Err(LabError::new("mesh_error", "triangle index out of bounds"));
        };
        tri_corners.push([a, b, c]);
        tri_ids.push(idx as u64);
    }
    let bvh = PrimitiveBvh::build_triangles(frame, &tri_corners, &tri_ids, 1)
        .map_err(|e| LabError::new("bvh_error", format!("{e:?}")))?;
    let mesh_target = MeshTarget::new(&mesh, &bvh).map_err(|e| LabError::new("target_error", format!("{e:?}")))?;
    let sign_target = SignTarget::new(mesh_target).map_err(|e| {
        LabError::new(
            "sign_error",
            format!("CAD mesh must be a closed watertight manifold for signed deviation ({e:?}); inspect defects in the Mesh Quality tab"),
        )
    })?;

    // Build unaligned measured cloud: either user-supplied XYZ points or preset surface transformed
    // by the requested initial fixture misalignment.
    let measured_pts_m: Vec<[f64; 3]> = if params.contains_key("scan_points") {
        let unit = opt_str(params, "unit")?.unwrap_or("mm");
        let scale = unit_scale_m(unit)?;
        let pts = parse_points3d(params, "scan_points", MAX_SCAN_POINTS)?;
        if pts.len() < 12 {
            return Err(LabError::new("too_few_points", "custom scan_points requires at least 12 3D points"));
        }
        pts.into_iter().map(|p| [p[0] * scale, p[1] * scale, p[2] * scale]).collect()
    } else {
        let misalign = euler_rigid(
            [rx_deg.to_radians(), ry_deg.to_radians(), rz_deg.to_radians()],
            [tx_mm * 1e-3, ty_mm * 1e-3, tz_mm * 1e-3],
        )?;
        let xf = Transform::Rigid(misalign);
        let mut pts = Vec::with_capacity(scene.surface_pts_m.len());
        for p in &scene.surface_pts_m {
            pts.push(xf.apply_point(p).map_err(|e| LabError::new("xform_error", format!("{e:?}")))?);
        }
        pts
    };

    let raw_set =
        PointSet::from_points(frame, &measured_pts_m).map_err(|e| LabError::new("pointset_error", format!("{e:?}")))?;

    let nominal_digest = hash_f64_triples(&scene.verts_m)?;
    let actual_digest = hash_f64_triples(&measured_pts_m)?;
    let cancel = AtomicBool::new(false);
    let batch_cfg = BatchConfig { threads: 1, block: 64 };

    // 1. BEFORE-alignment signed deviation field (real fid-scan-cmp).
    let before_field = compute_dev_field(
        &raw_set,
        &sign_target,
        "unaligned",
        Digest::TOMBSTONE,
        actual_digest,
        nominal_digest,
        &batch_cfg,
        &cancel,
    )?;

    // 2. Real SE(3) ICP Best-Fit Alignment (fid-align-solve).
    let tree = FrameTree::new();
    let ctx = FrameContext { tree: &tree, parent: FrameId::WORLD };
    let locks = if lock_z { DofLocks::NONE.with(Dof::Tz) } else { DofLocks::NONE };
    let start_pose = Rigid::IDENTITY;
    let weights = WeightSpec::default();
    let cs = validate(locks, LockFrameRef::Parent, &ctx, &start_pose, &weights, measured_pts_m.len())
        .map_err(|e| LabError::new("icp_constraints", format!("{e:?}")))?;
    let stop =
        StopCriteria { max_iterations: 40, translation_tol: 1e-9, rotation_tol: 1e-9, ..StopCriteria::default() };
    let bf_params = BestfitParams {
        frame,
        scope: Scope::GLOBAL,
        metric,
        constraints: &cs,
        outlier: None,
        stop,
        max_corr_distance: Some(0.050),
        threads: 1,
        cond_threshold: Threshold::DEFAULT,
    };
    let bf_out = bestfit(&raw_set, Reference::Mesh(&sign_target), &bf_params, &cancel)
        .map_err(|e| LabError::new("icp_failed", format!("{e:?}")))?;

    let recovered_pose = bf_out
        .final_pose()
        .or_else(|| bf_out.not_converged_pose())
        .ok_or_else(|| LabError::new("icp_no_pose", "ICP produced no pose"))?
        .pose();
    let aligned_xf = Transform::Rigid(recovered_pose);
    let mut aligned_pts_m = Vec::with_capacity(measured_pts_m.len());
    for p in &measured_pts_m {
        aligned_pts_m.push(aligned_xf.apply_point(p).map_err(|e| LabError::new("xform_error", format!("{e:?}")))?);
    }
    let aligned_set =
        PointSet::from_points(frame, &aligned_pts_m).map_err(|e| LabError::new("pointset_error", format!("{e:?}")))?;
    let aligned_digest = hash_f64_triples(&aligned_pts_m)?;

    // 3. AFTER-alignment signed deviation field (real fid-scan-cmp).
    let after_field = compute_dev_field(
        &aligned_set,
        &sign_target,
        "icp_bestfit",
        bf_out.history().digest(),
        aligned_digest,
        nominal_digest,
        &batch_cfg,
        &cancel,
    )?;

    let before_summary = summarize_field(&before_field, tol_um)?;
    let after_summary = summarize_field(&after_field, tol_um)?;

    // 4. Histogram of aligned deviations in um via real fid-stats::histogram (sturges@1).
    let after_valid_um: Vec<f64> =
        after_field.valid_indexes().filter_map(|i| after_field.value(i).map(|v| v * 1e6)).collect();
    let hist_obj = if !after_valid_um.is_empty() {
        let bins =
            histogram(&after_valid_um, &BinRule::Sturges).map_err(|e| LabError::new("hist_error", e.to_string()))?;
        let mut ho = BTreeMap::new();
        ho.insert("rule".to_string(), c_str(bins.rule.to_string()));
        ho.insert("edges_um".to_string(), c_vec_f64(&bins.edges)?);
        let counts: Result<Vec<CValue>, LabError> = bins.counts.iter().map(|&c| c_u64(c)).collect();
        ho.insert("counts".to_string(), CValue::Arr(counts?));
        CValue::Obj(ho)
    } else {
        CValue::Null
    };

    // 5. Convergence history & conditioning diagnostics from fid-align-solve.
    let hist = bf_out.history();
    let mut conv_rows = Vec::with_capacity(hist.len());
    for i in 0..hist.len() {
        if let Some(row) = hist.row(i) {
            let mut ro = BTreeMap::new();
            ro.insert("iteration".to_string(), c_u64(row.iteration)?);
            let rms_um = if row.n_used > 0 {
                num_f::sqrt(row.objective / (row.n_used as f64))
                    .map_err(|e| LabError::new("num_error", e.to_string()))?
                    * 1e6
            } else {
                0.0
            };
            ro.insert("rms_um".to_string(), c_f64(rms_um)?);
            ro.insert("dt_um".to_string(), c_f64(row.d_translation * 1e6)?);
            ro.insert("dr_mrad".to_string(), c_f64(row.d_rotation * 1e3)?);
            ro.insert("n_used".to_string(), c_u64(row.n_used)?);
            conv_rows.push(CValue::Obj(ro));
        }
    }

    let diag = bf_out.diagnostics();
    let r = recovered_pose.r();
    let t = recovered_pose.t();
    let euler_deg = rot_to_euler_deg(&r)?;
    let t_norm_mm = red::norm2(&t).map_err(|e| LabError::new("num_error", e.to_string()))? * 1e3;

    let mut icp_obj = BTreeMap::new();
    icp_obj.insert("algorithm_id".to_string(), c_str(bf_out.algorithm_id()));
    icp_obj.insert("metric".to_string(), c_str(metric_str));
    icp_obj.insert("lock_z".to_string(), c_bool(lock_z));
    icp_obj.insert("converged".to_string(), c_bool(bf_out.status() == FitStatus::Ok));
    icp_obj.insert(
        "status".to_string(),
        c_str(if bf_out.status() == FitStatus::Ok { "converged" } else { "not_converged" }),
    );
    icp_obj.insert("stopped_by".to_string(), c_str(hist.stopped_by().criterion()));
    icp_obj.insert("iterations".to_string(), c_u64(bf_out.last_iteration())?);
    icp_obj.insert("translation_mm".to_string(), c_vec_f64(&[t[0] * 1e3, t[1] * 1e3, t[2] * 1e3])?);
    icp_obj.insert("translation_norm_mm".to_string(), c_f64(t_norm_mm)?);
    icp_obj.insert("rotation_deg".to_string(), c_vec_f64(&euler_deg)?);
    if let Some(cond) = diag.condition_number() {
        icp_obj.insert("condition_number".to_string(), c_f64(cond)?);
    }
    icp_obj.insert("weakest_dof".to_string(), c_str(diag.weakest_dof().name()));
    icp_obj.insert("history_digest".to_string(), c_str(hist.digest().to_string()));
    icp_obj.insert("convergence".to_string(), CValue::Arr(conv_rows));

    // Nominal wireframe + before/after clouds in mm and signed deviations in um.
    let mut cad_verts_mm = Vec::with_capacity(scene.verts_m.len());
    for v in &scene.verts_m {
        cad_verts_mm.push(c_vec_f64(&[v[0] * 1e3, v[1] * 1e3, v[2] * 1e3])?);
    }
    let mut cad_edges = Vec::with_capacity(scene.edges.len());
    for e in &scene.edges {
        cad_edges.push(CValue::Arr(vec![c_u64(e[0])?, c_u64(e[1])?]));
    }
    let mut cad_tris = Vec::with_capacity(scene.tris.len());
    for tr in &scene.tris {
        cad_tris.push(CValue::Arr(vec![c_u64(tr[0])?, c_u64(tr[1])?, c_u64(tr[2])?]));
    }
    let mut cad_obj = BTreeMap::new();
    cad_obj.insert("vertices_mm".to_string(), CValue::Arr(cad_verts_mm));
    cad_obj.insert("edges".to_string(), CValue::Arr(cad_edges));
    cad_obj.insert("triangles".to_string(), CValue::Arr(cad_tris));
    cad_obj.insert("nominal_digest".to_string(), c_str(nominal_digest.to_string()));

    let mut out = BTreeMap::new();
    out.insert("preset".to_string(), c_str(scene.id));
    out.insert("title".to_string(), c_str(scene.title));
    out.insert("tol_um".to_string(), c_f64(tol_um)?);
    out.insert("point_count".to_string(), c_usize(measured_pts_m.len())?);
    out.insert("cad".to_string(), CValue::Obj(cad_obj));
    out.insert("icp".to_string(), CValue::Obj(icp_obj));
    out.insert("before_stats".to_string(), before_summary);
    out.insert("after_stats".to_string(), after_summary);
    out.insert("before_points_mm".to_string(), points_m_to_mm(&measured_pts_m)?);
    out.insert("after_points_mm".to_string(), points_m_to_mm(&aligned_pts_m)?);
    out.insert("before_dev_um".to_string(), field_devs_um(&before_field)?);
    out.insert("after_dev_um".to_string(), field_devs_um(&after_field)?);
    out.insert("histogram".to_string(), hist_obj);
    out.insert("before_field_digest".to_string(), c_str(before_field.digest().to_string()));
    out.insert("after_field_digest".to_string(), c_str(after_field.digest().to_string()));
    out.insert("deviation_algorithm_id".to_string(), c_str(DevMethod::Shortest.algorithm()));
    Ok(CValue::Obj(out))
}

#[allow(clippy::too_many_arguments)]
fn compute_dev_field(
    pts: &PointSet,
    target: &SignTarget<'_>,
    alignment_id: &str,
    alignment_digest: Digest,
    actual_digest: Digest,
    nominal_digest: Digest,
    cfg: &BatchConfig,
    cancel: &AtomicBool,
) -> Result<DeviationField, LabError> {
    let alg = AlgorithmId::parse(DevMethod::Shortest.algorithm())
        .map_err(|e| LabError::new("alg_error", format!("{e:?}")))?;
    let prov = FieldProvenance {
        method: DevMethod::Shortest,
        max_distance_m: 0.050,
        max_angle_rad: core::f64::consts::PI,
        alignment_id: alignment_id.to_string(),
        alignment_digest,
        actual_digest,
        nominal_digest,
        nominal_kind: ElementKind::Mesh,
        actual_selection: None,
        nominal_selection: None,
        algorithm_id: alg,
        kernel_version: env!("CARGO_PKG_VERSION").to_string(),
    };
    deviation_field(pts, NominalRef::Mesh(target), prov, cfg, cancel)
        .map_err(|e| LabError::new("dev_field_error", format!("{e:?}")))
}

fn summarize_field(field: &DeviationField, tol_um: f64) -> Result<CValue, LabError> {
    let stats = field.stats().map_err(|e| LabError::new("stats_error", format!("{e:?}")))?;
    let mut vals_um: Vec<f64> = Vec::with_capacity(stats.valid as usize);
    let mut in_tol: usize = 0;
    for i in field.valid_indexes() {
        if let Some(v_m) = field.value(i) {
            let v_um = v_m * 1e6;
            vals_um.push(v_um);
            if v_um.abs() <= tol_um {
                in_tol += 1;
            }
        }
    }
    let rms_um = if !vals_um.is_empty() {
        let sum_sq = red::sum_sq(&vals_um).map_err(|e| LabError::new("num_error", e.to_string()))?;
        num_f::sqrt(sum_sq / (vals_um.len() as f64)).map_err(|e| LabError::new("num_error", e.to_string()))?
    } else {
        0.0
    };
    vals_um.sort_by(f64::total_cmp);
    let p5 = percentile(&vals_um, 0.05);
    let p95 = percentile(&vals_um, 0.95);
    let pct_in_tol = if !vals_um.is_empty() { (in_tol as f64) * 100.0 / (vals_um.len() as f64) } else { 0.0 };

    let mut o = BTreeMap::new();
    o.insert("valid".to_string(), c_u64(stats.valid)?);
    o.insert("no_match".to_string(), c_u64(stats.no_match)?);
    o.insert("min_um".to_string(), c_f64(stats.min.unwrap_or(0.0) * 1e6)?);
    o.insert("max_um".to_string(), c_f64(stats.max.unwrap_or(0.0) * 1e6)?);
    o.insert("mean_um".to_string(), c_f64(stats.mean.unwrap_or(0.0) * 1e6)?);
    o.insert("rms_um".to_string(), c_f64(rms_um)?);
    o.insert("p5_um".to_string(), c_f64(p5)?);
    o.insert("p95_um".to_string(), c_f64(p95)?);
    o.insert("in_tol_count".to_string(), c_usize(in_tol)?);
    o.insert("in_tol_pct".to_string(), c_f64(pct_in_tol)?);
    Ok(CValue::Obj(o))
}

fn percentile(sorted: &[f64], q: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx_f = q * ((sorted.len() - 1) as f64);
    let lo = (idx_f.floor() as usize).min(sorted.len() - 1);
    let hi = (lo + 1).min(sorted.len() - 1);
    let frac = idx_f - (lo as f64);
    sorted[lo] + frac * (sorted[hi] - sorted[lo])
}

fn field_devs_um(field: &DeviationField) -> Result<CValue, LabError> {
    let mut arr = Vec::with_capacity(field.len());
    for i in 0..field.len() {
        match (field.status(i), field.value(i)) {
            (Some(DevStatus::Valid), Some(v)) => arr.push(c_f64(v * 1e6)?),
            _ => arr.push(CValue::Null),
        }
    }
    Ok(CValue::Arr(arr))
}

fn points_m_to_mm(pts: &[[f64; 3]]) -> Result<CValue, LabError> {
    let mut arr = Vec::with_capacity(pts.len());
    for p in pts {
        arr.push(c_vec_f64(&[p[0] * 1e3, p[1] * 1e3, p[2] * 1e3])?);
    }
    Ok(CValue::Arr(arr))
}

fn hash_f64_triples(pts: &[[f64; 3]]) -> Result<Digest, LabError> {
    let mut buf = Vec::with_capacity(pts.len() * 24);
    for p in pts {
        for &c in p {
            buf.extend_from_slice(&c.to_le_bytes());
        }
    }
    Digest::parse(&digest_bytes(&buf).to_string()).map_err(|e| LabError::new("digest_error", e.to_string()))
}

fn d0_sin(x: f64) -> Result<f64, LabError> {
    num_f::sin(x).map_err(|e| LabError::new("num_error", e.to_string()))
}

fn d0_cos(x: f64) -> Result<f64, LabError> {
    num_f::cos(x).map_err(|e| LabError::new("num_error", e.to_string()))
}

fn d0_sqrt(x: f64) -> Result<f64, LabError> {
    num_f::sqrt(x).map_err(|e| LabError::new("num_error", e.to_string()))
}

fn euler_rigid(ang_rad: [f64; 3], t: [f64; 3]) -> Result<Rigid, LabError> {
    let (sa, ca) = (d0_sin(ang_rad[0])?, d0_cos(ang_rad[0])?);
    let (sb, cb) = (d0_sin(ang_rad[1])?, d0_cos(ang_rad[1])?);
    let (sc, cc) = (d0_sin(ang_rad[2])?, d0_cos(ang_rad[2])?);
    // R = Rz(c) * Ry(b) * Rx(a)
    let r = [
        [cc * cb, cc * sb * sa - sc * ca, cc * sb * ca + sc * sa],
        [sc * cb, sc * sb * sa + cc * ca, sc * sb * ca - cc * sa],
        [-sb, cb * sa, cb * ca],
    ];
    Rigid::new(r, t).map_err(|e| LabError::new("rigid_error", format!("{e:?}")))
}

fn rot_to_euler_deg(r: &[[f64; 3]; 3]) -> Result<[f64; 3], LabError> {
    let sy = num_f::hypot(r[0][0], r[1][0]).map_err(|e| LabError::new("num_error", e.to_string()))?;
    let rx = num_f::atan2(r[2][1], r[2][2]).map_err(|e| LabError::new("num_error", e.to_string()))?;
    let ry = num_f::atan2(-r[2][0], sy).map_err(|e| LabError::new("num_error", e.to_string()))?;
    let rz = num_f::atan2(r[1][0], r[0][0]).map_err(|e| LabError::new("num_error", e.to_string()))?;
    let k = 180.0 / core::f64::consts::PI;
    Ok([rx * k, ry * k, rz * k])
}

/// Builds a strictly watertight, outward-oriented closed manifold CAD mesh + realistic scan cloud.
fn build_scene(preset: &str) -> Result<CadScene, LabError> {
    match preset {
        "stepped_block" => build_stepped_block(),
        "tapered_rib" => build_tapered_rib(),
        other => Err(LabError::new(
            "invalid_preset",
            format!("unknown scan preset `{other}` (use stepped_block or tapered_rib)"),
        )),
    }
}

/// Closed L-stepped aerospace housing block:
/// `x in [0, 60] mm`, `y in [0, 44] mm`, step up on `x in [0, 28] mm` to `z = 22 mm`,
/// lower deck on `x in [28, 60] mm` at `z = 12 mm`.
/// 12 vertices, 20 triangles, V - E + F = 12 - 30 + 20 = 2, strictly outward-oriented.
fn build_stepped_block() -> Result<CadScene, LabError> {
    // 6-vertex L profile in XZ extruded from y = 0 (front, indices 0..6) to y = 0.044 (back, indices 6..12).
    let prof: [[f64; 2]; 6] = [
        [0.000, 0.000], // 0: bottom-left
        [0.060, 0.000], // 1: bottom-right
        [0.060, 0.012], // 2: lower-deck right
        [0.028, 0.012], // 3: inner step corner
        [0.028, 0.022], // 4: upper-step right
        [0.000, 0.022], // 5: upper-step left
    ];
    let y0 = 0.0;
    let y1 = 0.044;
    let mut verts_m = Vec::with_capacity(12);
    for p in &prof {
        verts_m.push([p[0], y0, p[1]]);
    }
    for p in &prof {
        verts_m.push([p[0], y1, p[1]]);
    }
    // Check orientation: front cap at y=0 has outward normal (0, -1, 0).
    // (1-0)x(2-0) = (+x)x(+x,+z) = (0, -x*z, 0) -> points -Y! So CCW in XZ is outward on front y=0.
    // Back cap at y=y1 needs +Y, so reversed winding.
    let tris: Vec<[u64; 3]> = vec![
        // Front cap (y = 0, normal -Y): split L into lower rectangle (0,1,2,3) + upper left (0,3,4,5)
        [0, 1, 2],
        [0, 2, 3],
        [0, 3, 4],
        [0, 4, 5],
        // Back cap (y = 44 mm, normal +Y)
        [6, 8, 7],
        [6, 9, 8],
        [6, 10, 9],
        [6, 11, 10],
        // Side quads connecting prof[i] -> prof[(i+1)%6]:
        // Bottom (0->1, z=0, normal -Z): (1-0)x(6-0) = (+x)x(+y) = +z -> reverse to [0, 6, 7], [0, 7, 1]
        [0, 6, 7],
        [0, 7, 1],
        // Right lower wall (1->2, x=60, normal +X)
        [1, 7, 8],
        [1, 8, 2],
        // Lower deck top (2->3, z=12, normal +Z)
        [2, 8, 9],
        [2, 9, 3],
        // Step riser wall (3->4, x=28, normal +X)
        [3, 9, 10],
        [3, 10, 4],
        // Upper deck top (4->5, z=22, normal +Z)
        [4, 10, 11],
        [4, 11, 5],
        // Left wall (5->0, x=0, normal -X)
        [5, 11, 6],
        [5, 6, 0],
    ];
    let edges: Vec<[u64; 2]> = vec![
        [0, 1],
        [1, 2],
        [2, 3],
        [3, 4],
        [4, 5],
        [5, 0],
        [6, 7],
        [7, 8],
        [8, 9],
        [9, 10],
        [10, 11],
        [11, 6],
        [0, 6],
        [1, 7],
        [2, 8],
        [3, 9],
        [4, 10],
        [5, 11],
    ];

    // Sample 196 realistic scan points across top decks, step riser, left/right/front/back faces
    // with localized machining errors (+42 um thermal bow on upper deck, -28 um pocket undercut on lower deck).
    let mut pts = Vec::with_capacity(196);
    // Upper deck (z = 22 mm, +Z): 6x6 = 36 pts with +42 um crown at center
    for ix in 0..6 {
        for iy in 0..6 {
            let u = (ix as f64 + 0.5) / 6.0;
            let v = (iy as f64 + 0.5) / 6.0;
            let x = 0.002 + u * 0.024;
            let y = 0.003 + v * 0.038;
            let du = u - 0.5;
            let dv = v - 0.5;
            let dome = (1.0 - 4.0 * du * du) * (1.0 - 4.0 * dv * dv);
            let err_m = 42e-6 * dome + 3e-6 * d0_sin((ix as f64) - (iy as f64))?;
            pts.push([x, y, 0.022 + err_m]);
        }
    }
    // Lower deck (z = 12 mm, +Z): 6x6 = 36 pts with -28 um undercut trough
    for ix in 0..6 {
        for iy in 0..6 {
            let u = (ix as f64 + 0.5) / 6.0;
            let v = (iy as f64 + 0.5) / 6.0;
            let x = 0.030 + u * 0.028;
            let y = 0.003 + v * 0.038;
            let du = u - 0.5;
            let dv = v - 0.5;
            let trough = (1.0 - 4.0 * du * du) * (1.0 - 4.0 * dv * dv);
            let err_m = -28e-6 * trough + 2.5e-6 * d0_cos((ix + 2 * iy) as f64)?;
            pts.push([x, y, 0.012 + err_m]);
        }
    }
    // Step riser (x = 28 mm, +X): 4x6 = 24 pts with +16 um taper error
    for iz in 0..4 {
        for iy in 0..6 {
            let w = (iz as f64 + 0.5) / 4.0;
            let v = (iy as f64 + 0.5) / 6.0;
            let err_m = 16e-6 * (w - 0.3) + 2e-6 * d0_sin((iz + iy) as f64)?;
            pts.push([0.028 + err_m, 0.004 + v * 0.036, 0.0135 + w * 0.007]);
        }
    }
    // Front face (y = 0, -Y): 6x3 lower + 3x2 upper = 24 pts
    for ix in 0..6 {
        for iz in 0..3 {
            let x = 0.004 + ((ix as f64 + 0.5) / 6.0) * 0.052;
            let z = 0.002 + ((iz as f64 + 0.5) / 3.0) * 0.008;
            let err_m = -6e-6 * d0_sin((ix + iz) as f64)?;
            pts.push([x, -err_m, z]);
        }
    }
    for ix in 0..3 {
        for iz in 0..2 {
            let x = 0.004 + ((ix as f64 + 0.5) / 3.0) * 0.020;
            let z = 0.014 + ((iz as f64 + 0.5) / 2.0) * 0.006;
            pts.push([x, 4e-6, z]);
        }
    }
    // Back face (y = 44 mm, +Y): 6x3 lower + 3x2 upper = 24 pts
    for ix in 0..6 {
        for iz in 0..3 {
            let x = 0.004 + ((ix as f64 + 0.5) / 6.0) * 0.052;
            let z = 0.002 + ((iz as f64 + 0.5) / 3.0) * 0.008;
            let err_m = 7e-6 * d0_cos((ix * 2 + iz) as f64)?;
            pts.push([x, 0.044 + err_m, z]);
        }
    }
    for ix in 0..3 {
        for iz in 0..2 {
            let x = 0.004 + ((ix as f64 + 0.5) / 3.0) * 0.020;
            let z = 0.014 + ((iz as f64 + 0.5) / 2.0) * 0.006;
            pts.push([x, 0.044 - 5e-6, z]);
        }
    }
    // Left wall (x = 0, -X): 5x4 = 20 pts
    for iy in 0..5 {
        for iz in 0..4 {
            let y = 0.004 + ((iy as f64 + 0.5) / 5.0) * 0.036;
            let z = 0.003 + ((iz as f64 + 0.5) / 4.0) * 0.016;
            let err_m = 5e-6 * d0_sin((iy + iz) as f64)?;
            pts.push([-err_m, y, z]);
        }
    }
    // Right wall (x = 60 mm, +X): 5x3 = 15 pts
    for iy in 0..5 {
        for iz in 0..3 {
            let y = 0.004 + ((iy as f64 + 0.5) / 5.0) * 0.036;
            let z = 0.002 + ((iz as f64 + 0.5) / 3.0) * 0.008;
            let err_m = -9e-6 * ((iy as f64 - 2.0) / 2.0);
            pts.push([0.060 + err_m, y, z]);
        }
    }
    // Bottom face (z = 0, -Z): 4x4 = 16 pts
    for ix in 0..4 {
        for iy in 0..4 {
            let x = 0.006 + ((ix as f64 + 0.5) / 4.0) * 0.048;
            let y = 0.006 + ((iy as f64 + 0.5) / 4.0) * 0.032;
            pts.push([x, y, -3e-6 * d0_cos((ix + iy) as f64)?]);
        }
    }

    Ok(CadScene {
        id: "stepped_block".to_string(),
        title: "Stepped Aerospace Housing (60 × 44 × 22 mm)".to_string(),
        verts_m,
        tris,
        edges,
        surface_pts_m: pts,
        default_misalign: [0.85, -0.60, 0.45, 1.6, -1.2, 2.8],
        default_tol_um: 25.0,
    })
}

/// Asymmetric tapered machined rib / wedge bracket (76 × 38 × 24 mm).
/// 8 vertices, 12 triangles, V - E + F = 8 - 18 + 12 = 2, strictly outward-oriented.
fn build_tapered_rib() -> Result<CadScene, LabError> {
    let verts_m: Vec<[f64; 3]> = vec![
        [0.000, 0.000, 0.000], // 0: bottom-front-left
        [0.076, 0.004, 0.000], // 1: bottom-front-right (tapered +4 mm in Y)
        [0.076, 0.032, 0.000], // 2: bottom-back-right  (tapered -6 mm in Y)
        [0.000, 0.038, 0.000], // 3: bottom-back-left
        [0.000, 0.000, 0.024], // 4: top-front-left
        [0.076, 0.004, 0.014], // 5: top-front-right (sloped down 10 mm)
        [0.076, 0.032, 0.014], // 6: top-back-right
        [0.000, 0.038, 0.024], // 7: top-back-left
    ];
    let tris: Vec<[u64; 3]> = vec![
        // Bottom (z=0, normal -Z)
        [0, 3, 2],
        [0, 2, 1],
        // Top sloped face (normal +Z/+X)
        [4, 5, 6],
        [4, 6, 7],
        // Front face (0,1,5,4, normal ~ -Y)
        [0, 1, 5],
        [0, 5, 4],
        // Back face (3,7,6,2, normal ~ +Y)
        [3, 7, 6],
        [3, 6, 2],
        // Left face (x=0, normal -X)
        [0, 4, 7],
        [0, 7, 3],
        // Right face (x=76, normal +X)
        [1, 2, 6],
        [1, 6, 5],
    ];
    let edges: Vec<[u64; 2]> =
        vec![[0, 1], [1, 2], [2, 3], [3, 0], [4, 5], [5, 6], [6, 7], [7, 4], [0, 4], [1, 5], [2, 6], [3, 7]];

    // Sample 180 points across all 6 faces with a torsional +38 um / -34 um twist on the sloped top.
    let mut pts = Vec::with_capacity(180);
    let lerp3 = |a: [f64; 3], b: [f64; 3], t: f64| {
        [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1]), a[2] + t * (b[2] - a[2])]
    };
    let bilinear = |p00: [f64; 3], p10: [f64; 3], p11: [f64; 3], p01: [f64; 3], u: f64, v: f64| {
        lerp3(lerp3(p00, p10, u), lerp3(p01, p11, u), v)
    };
    let face_normal = |a: [f64; 3], b: [f64; 3], c: [f64; 3]| -> Result<[f64; 3], LabError> {
        let e1 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let e2 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let nx = e1[1] * e2[2] - e1[2] * e2[1];
        let ny = e1[2] * e2[0] - e1[0] * e2[2];
        let nz = e1[0] * e2[1] - e1[1] * e2[0];
        let l = d0_sqrt(nx * nx + ny * ny + nz * nz)?.max(1e-18);
        Ok([nx / l, ny / l, nz / l])
    };

    // Sloped top (4, 5, 6, 7): 8x6 = 48 pts with torsional twist
    let nt = face_normal(verts_m[4], verts_m[5], verts_m[6])?;
    for iu in 0..8 {
        for iv in 0..6 {
            let u = 0.08 + ((iu as f64 + 0.5) / 8.0) * 0.84;
            let v = 0.08 + ((iv as f64 + 0.5) / 6.0) * 0.84;
            let p = bilinear(verts_m[4], verts_m[5], verts_m[6], verts_m[7], u, v);
            let twist = 140e-6 * (u - 0.5) * (v - 0.5);
            pts.push([p[0] + nt[0] * twist, p[1] + nt[1] * twist, p[2] + nt[2] * twist]);
        }
    }
    // Front (0,1,5,4): 6x4 = 24 pts
    let nf = face_normal(verts_m[0], verts_m[1], verts_m[5])?;
    for iu in 0..6 {
        for iv in 0..4 {
            let u = 0.1 + ((iu as f64 + 0.5) / 6.0) * 0.8;
            let v = 0.12 + ((iv as f64 + 0.5) / 4.0) * 0.76;
            let p = bilinear(verts_m[0], verts_m[1], verts_m[5], verts_m[4], u, v);
            let err = 18e-6 * (u - 0.5);
            pts.push([p[0] + nf[0] * err, p[1] + nf[1] * err, p[2] + nf[2] * err]);
        }
    }
    // Back (3,2,6,7): 6x4 = 24 pts
    let nb = face_normal(verts_m[3], verts_m[7], verts_m[6])?;
    for iu in 0..6 {
        for iv in 0..4 {
            let u = 0.1 + ((iu as f64 + 0.5) / 6.0) * 0.8;
            let v = 0.12 + ((iv as f64 + 0.5) / 4.0) * 0.76;
            let p = bilinear(verts_m[3], verts_m[2], verts_m[6], verts_m[7], u, v);
            let err = -14e-6 * (u - 0.5);
            pts.push([p[0] + nb[0] * err, p[1] + nb[1] * err, p[2] + nb[2] * err]);
        }
    }
    // Left (0,3,7,4): 5x4 = 20 pts
    for iu in 0..5 {
        for iv in 0..4 {
            let u = 0.12 + ((iu as f64 + 0.5) / 5.0) * 0.76;
            let v = 0.12 + ((iv as f64 + 0.5) / 4.0) * 0.76;
            let p = bilinear(verts_m[0], verts_m[3], verts_m[7], verts_m[4], u, v);
            pts.push([p[0] - 4e-6 * d0_sin((iu + iv) as f64)?, p[1], p[2]]);
        }
    }
    // Right (1,2,6,5): 5x4 = 20 pts
    for iu in 0..5 {
        for iv in 0..4 {
            let u = 0.12 + ((iu as f64 + 0.5) / 5.0) * 0.76;
            let v = 0.12 + ((iv as f64 + 0.5) / 4.0) * 0.76;
            let p = bilinear(verts_m[1], verts_m[2], verts_m[6], verts_m[5], u, v);
            pts.push([p[0] + 6e-6 * d0_cos((iu + iv) as f64)?, p[1], p[2]]);
        }
    }
    // Bottom (0,1,2,3): 6x4 = 24 pts
    for iu in 0..6 {
        for iv in 0..4 {
            let u = 0.1 + ((iu as f64 + 0.5) / 6.0) * 0.8;
            let v = 0.1 + ((iv as f64 + 0.5) / 4.0) * 0.8;
            let p = bilinear(verts_m[0], verts_m[1], verts_m[2], verts_m[3], u, v);
            pts.push([p[0], p[1], -3e-6 * d0_sin((iu + iv) as f64)?]);
        }
    }

    Ok(CadScene {
        id: "tapered_rib".to_string(),
        title: "Tapered Machined Rib (76 × 38 × 24 mm)".to_string(),
        verts_m,
        tris,
        edges,
        surface_pts_m: pts,
        default_misalign: [-0.70, 0.55, -0.35, -1.8, 1.4, -2.2],
        default_tol_um: 30.0,
    })
}

/// Converts a user-uploaded STL/OBJ `ParsedMesh` into a `CadScene`, deterministically sampling
/// up to 200 synthetic surface points along triangle faces when no custom scan cloud is supplied.
fn scene_from_parsed(parsed: ParsedMesh) -> Result<CadScene, LabError> {
    let (edges, _, _) = parsed.classify_edges(1800);
    let n_tris = parsed.tris.len();
    let mut surface_pts_m = Vec::with_capacity(200);
    let target = 180usize;
    let per_tri = if n_tris > 0 { target.div_ceil(n_tris).clamp(1, 16) } else { 1 };
    let stride = if n_tris > target { n_tris / target } else { 1 };
    let bary: [[f64; 3]; 16] = [
        [1.0 / 3.0, 1.0 / 3.0, 1.0 / 3.0],
        [0.60, 0.20, 0.20],
        [0.20, 0.60, 0.20],
        [0.20, 0.20, 0.60],
        [0.45, 0.45, 0.10],
        [0.45, 0.10, 0.45],
        [0.10, 0.45, 0.45],
        [0.72, 0.14, 0.14],
        [0.14, 0.72, 0.14],
        [0.14, 0.14, 0.72],
        [0.50, 0.30, 0.20],
        [0.30, 0.50, 0.20],
        [0.20, 0.50, 0.30],
        [0.20, 0.30, 0.50],
        [0.30, 0.20, 0.50],
        [0.50, 0.20, 0.30],
    ];
    for (ti, t) in parsed.tris.iter().enumerate().step_by(stride.max(1)) {
        let (Ok(ia), Ok(ib), Ok(ic)) = (usize::try_from(t[0]), usize::try_from(t[1]), usize::try_from(t[2])) else {
            continue;
        };
        let (Some(&a), Some(&b), Some(&c)) = (parsed.verts_m.get(ia), parsed.verts_m.get(ib), parsed.verts_m.get(ic))
        else {
            continue;
        };
        let e1 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let e2 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let nx = e1[1] * e2[2] - e1[2] * e2[1];
        let ny = e1[2] * e2[0] - e1[0] * e2[2];
        let nz = e1[0] * e2[1] - e1[1] * e2[0];
        let nlen = d0_sqrt(nx * nx + ny * ny + nz * nz)?;
        let normal = if nlen > 1e-18 { [nx / nlen, ny / nlen, nz / nlen] } else { [0.0, 0.0, 1.0] };
        for (bi, &[w0, w1, w2]) in bary.iter().take(per_tri).enumerate() {
            if surface_pts_m.len() >= 220 {
                break;
            }
            let err = 18e-6 * d0_sin((ti * 7 + bi * 3) as f64)?;
            surface_pts_m.push([
                w0 * a[0] + w1 * b[0] + w2 * c[0] + normal[0] * err,
                w0 * a[1] + w1 * b[1] + w2 * c[1] + normal[1] * err,
                w0 * a[2] + w1 * b[2] + w2 * c[2] + normal[2] * err,
            ]);
        }
        if surface_pts_m.len() >= 220 {
            break;
        }
    }
    Ok(CadScene {
        id: "uploaded_cad".to_string(),
        title: parsed.title,
        verts_m: parsed.verts_m,
        tris: parsed.tris,
        edges,
        surface_pts_m,
        default_misalign: [0.55, -0.45, 0.30, 1.2, -0.9, 1.8],
        default_tol_um: 30.0,
    })
}
