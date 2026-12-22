//! Wave 9 Advanced 3D Registration, Selection Algebra, CAD Export Planning,
//! Deterministic NLLS/Multi-Start Optimization, and Vendor-Neutral Device HAL ops:
//! - `workbench.cloud_register`: Multi-Scan Overlap Graph & Global SE(3) Registration (`fid-scan-cloud`)
//! - `workbench.cloud_select`: 3D Point-Cloud Selection Boolean Algebra & Radius Growth (`fid-geo-sel`)
//! - `workbench.cad_export_plan`: Bounded CAD Export Planner & Frame Transform + R12 DXF (`fid-io-cad-export`)
//! - `workbench.solver_bench`: Deterministic NLLS (LM vs GN) + Seeded Multi-Start (`fid-solv`)
//! - `workbench.hal_encode`: HAL SI Encoding, FrameGraph Validation, Health FSM & Capability Negotiation (`fid-hal-idl`)

use std::collections::BTreeMap;
use std::fmt::Write as _;

use fid_canon::CValue;
use fid_geo_frame::{Frame as GeoFrame, FrameId as GeoFrameId, FrameKind as GeoFrameKind, FrameTree, Rigid, Transform};
use fid_geo_index::PointIndex;
use fid_geo_nurbs::{Circle, Cone, Cylinder, Line, Placement, Plane, Sphere};
use fid_geo_sel::{
    apply as apply_selection, difference, grow_points, intersection, invert, sym_difference, union, Domain, EntityId,
    IndexSet, Selection, SelectionBody,
};
use fid_geo_types::{
    digest_point_cloud, AttributeSet, ElementDigest, FrameRef, GeometryElement, PointBuffer, PointCloud,
};
use fid_hal_idl::base::health::{acquisition_allowed_default, check as check_health_transition, Actor, HealthState};
use fid_hal_idl::negotiate::{
    negotiate, CapabilityDeclaration, CapabilityOffer, FirmwareRange, MajorSupport, Outcome, RuntimeSupport,
    VersionRange,
};
use fid_hal_idl::{
    DeviceInstance, DeviceText, DriverId, EncodingDescriptor, Frame as HalFrame, FrameEdge as HalFrameEdge,
    FrameGraph as HalFrameGraph, FrameId as HalFrameId, FrameKind as HalFrameKind, NumericType, Quantity as HalQty,
    RawValue, SiUnit, TimeSource,
};
use fid_io_cad_export::bound::{
    plan as plan_cad_export, Bounds, ElementInput, Extent, ExtentSource, Geometry as ExportGeom,
};
use fid_num::{f as num_f, NumError};
use fid_scan_cloud::reg::global::{register_global, Gauge, Params as GlobalRegParams};
use fid_scan_cloud::{pair_graph, Bitmask, RegError, ScanInput};
use fid_solv::mstart::{run as mstart_run, MultiStartError, StartSpec, StartSummary};
use fid_solv::nlls::{solve as nlls_solve, Method as NllsMethod, NllsConfig, NllsProblem};
use fid_types::Digest;
use fid_uuid::{uuid_v5, Uuid};

use crate::json_helpers::{c_bool, c_f64, c_str, c_u64, c_usize, opt_bool, opt_f64, opt_str, opt_u64};
use crate::LabError;

fn d0_sin(x: f64) -> Result<f64, LabError> {
    num_f::sin(x).map_err(|e| LabError::new("num_error", e.to_string()))
}

fn d0_cos(x: f64) -> Result<f64, LabError> {
    num_f::cos(x).map_err(|e| LabError::new("num_error", e.to_string()))
}

fn d0_tan(x: f64) -> Result<f64, LabError> {
    num_f::tan(x).map_err(|e| LabError::new("num_error", e.to_string()))
}

fn d0_sqrt(x: f64) -> Result<f64, LabError> {
    num_f::sqrt(x).map_err(|e| LabError::new("num_error", e.to_string()))
}

fn d0_max(a: f64, b: f64) -> Result<f64, LabError> {
    num_f::total_max(a, b).map_err(|e| LabError::new("num_error", e.to_string()))
}

fn rot_xyz(rx_rad: f64, ry_rad: f64, rz_rad: f64) -> Result<[[f64; 3]; 3], LabError> {
    let (sx, cx) = (d0_sin(rx_rad)?, d0_cos(rx_rad)?);
    let (sy, cy) = (d0_sin(ry_rad)?, d0_cos(ry_rad)?);
    let (sz, cz) = (d0_sin(rz_rad)?, d0_cos(rz_rad)?);
    Ok([
        [cz * cy, cz * sy * sx - sz * cx, cz * sy * cx + sz * sx],
        [sz * cy, sz * sy * sx + cz * cx, sz * sy * cx - cz * sx],
        [-sy, cy * sx, cy * cx],
    ])
}

fn apply_rot(r: &[[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
    [
        r[0][0] * v[0] + r[0][1] * v[1] + r[0][2] * v[2],
        r[1][0] * v[0] + r[1][1] * v[1] + r[1][2] * v[2],
        r[2][0] * v[0] + r[2][1] * v[1] + r[2][2] * v[2],
    ]
}

fn rot_angle_deg(r: &[[f64; 3]; 3]) -> Result<f64, LabError> {
    let trace = r[0][0] + r[1][1] + r[2][2];
    let c =
        num_f::total_clamp((trace - 1.0) * 0.5, -1.0, 1.0).map_err(|e| LabError::new("num_error", e.to_string()))?;
    let rad = num_f::acos(c).map_err(|e| LabError::new("num_error", e.to_string()))?;
    Ok(rad * (180.0 / core::f64::consts::PI))
}

fn vec3_norm(v: [f64; 3]) -> Result<f64, LabError> {
    d0_sqrt(v[0] * v[0] + v[1] * v[1] + v[2] * v[2])
}

// ============================================================================
// 1. workbench.cloud_register (`fid-scan-cloud`)
// ============================================================================

type PointNormal = ([f64; 3], [f64; 3]);
type OrientedPatch = (Vec<[f64; 3]>, Vec<[f64; 3]>);

/// Evaluates one shared physical 3-facet planar calibration artifact (three non-coplanar
/// machined datum faces locking all 6 rigid DOFs with zero curvature sagitta).
fn gage_surface_point_normal(x: f64, y: f64) -> Result<Option<PointNormal>, LabError> {
    // Keep a 3 mm chamfer gap around the facet ridges so nearest-neighbor correspondences
    // never jump across a facet crease.
    let (z, dzdx, dzdy) = if x <= -0.003 {
        (0.020 + 0.42 * x + 0.10 * y, 0.42, 0.10)
    } else if x >= 0.003 && y <= -0.003 {
        (0.020 - 0.38 * x + 0.40 * y, -0.38, 0.40)
    } else if x >= 0.003 && y >= 0.003 {
        (0.020 - 0.34 * x - 0.44 * y, -0.34, -0.44)
    } else {
        return Ok(None);
    };
    let inv = 1.0 / d0_sqrt(dzdx * dzdx + dzdy * dzdy + 1.0)?;
    Ok(Some(([x, y, z], [-dzdx * inv, -dzdy * inv, inv])))
}

fn sample_gage_surface_patch(
    x_min: f64,
    x_max: f64,
    y_min: f64,
    y_max: f64,
    nx: usize,
    ny: usize,
) -> Result<OrientedPatch, LabError> {
    let mut pts = Vec::with_capacity(nx * ny);
    let mut nrm = Vec::with_capacity(nx * ny);
    for ix in 0..nx {
        let fx = (ix as f64) / (nx.saturating_sub(1).max(1) as f64);
        let x = x_min + fx * (x_max - x_min);
        for iy in 0..ny {
            let fy = (iy as f64) / (ny.saturating_sub(1).max(1) as f64);
            let y = y_min + fy * (y_max - y_min);
            if let Some((p, n)) = gage_surface_point_normal(x, y)? {
                pts.push(p);
                nrm.push(n);
            }
        }
    }
    Ok((pts, nrm))
}

fn make_oriented_cloud(frame: FrameRef, pts: &[[f64; 3]], nrms: &[[f64; 3]]) -> Result<PointCloud, LabError> {
    let mut attrs = AttributeSet::default();
    let nx: Vec<f64> = nrms.iter().map(|n| n[0]).collect();
    let ny: Vec<f64> = nrms.iter().map(|n| n[1]).collect();
    let nz: Vec<f64> = nrms.iter().map(|n| n[2]).collect();
    attrs.normal = Some([nx, ny, nz]);
    PointCloud::new(frame, PointBuffer::from_points(pts), attrs)
        .map_err(|e| LabError::new("cloud_error", e.to_string()))
}

/// Runs real `fid-scan-cloud::pair_graph` + `fid-scan-cloud::reg::global::register_global`
/// on 3 or 4 overlapping 3D partial scans of a stepped precision block (or refuses a disconnected graph).
pub fn cloud_register(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let preset = opt_str(params, "preset")?.unwrap_or("three_view_connected");
    let (default_mm, default_deg, n_scans): (f64, f64, usize) = match preset {
        "three_view_connected" => (1.8, 2.4, 3),
        "four_view_loop" => (2.2, 2.8, 4),
        "disconnected_scan" => (1.5, 1.5, 3),
        other => {
            return Err(LabError::new(
                "invalid_preset",
                format!("unknown cloud_register preset `{other}` (use three_view_connected, four_view_loop, or disconnected_scan)"),
            ));
        }
    };
    let misalign_mm = opt_f64(params, "misalign_mm")?.unwrap_or(default_mm);
    let misalign_deg = opt_f64(params, "misalign_deg")?.unwrap_or(default_deg);
    let min_overlap = opt_f64(params, "min_overlap")?.unwrap_or(0.15);

    if !(0.0..=6.0).contains(&misalign_mm) {
        return Err(LabError::new("param_out_of_range", "misalign_mm must be in [0, 6]"));
    }
    if !(0.0..=8.0).contains(&misalign_deg) {
        return Err(LabError::new("param_out_of_range", "misalign_deg must be in [0, 8]"));
    }
    if !(0.05..=0.80).contains(&min_overlap) {
        return Err(LabError::new("param_out_of_range", "min_overlap must be in [0.05, 0.80]"));
    }

    let disconnect = preset == "disconnected_scan" || opt_bool(params, "disconnect_scan", false)?;

    let mut patch_bounds: Vec<(f64, f64, f64, f64)> = if n_scans == 4 {
        vec![
            (-0.040, 0.025, -0.040, 0.025),
            (-0.025, 0.040, -0.040, 0.025),
            (-0.025, 0.040, -0.025, 0.040),
            (-0.040, 0.025, -0.025, 0.040),
        ]
    } else {
        vec![(-0.040, 0.025, -0.040, 0.035), (-0.020, 0.040, -0.040, 0.035), (-0.030, 0.035, -0.020, 0.040)]
    };
    if disconnect {
        if let Some(last) = patch_bounds.last_mut() {
            *last = (0.110, 0.160, -0.040, 0.040); // Disconnected 70 mm away!
        }
    }

    let frame = FrameRef::from_bytes([0x11; 16]);
    let mut clouds: Vec<PointCloud> = Vec::with_capacity(n_scans);
    let mut masks: Vec<Bitmask> = Vec::with_capacity(n_scans);
    let mut initial_pts_mm: Vec<Vec<[f64; 3]>> = Vec::with_capacity(n_scans);
    let mut applied_offsets: Vec<(f64, f64)> = Vec::with_capacity(n_scans);

    for (si, &(x0, x1, y0, y1)) in patch_bounds.iter().enumerate() {
        let (base_pts, base_nrms) = sample_gage_surface_patch(x0, x1, y0, y1, 13, 13)?;
        let (pts, nrms, t_mm, a_deg) = if si == 0 {
            (base_pts, base_nrms, 0.0, 0.0)
        } else {
            let sign = if si % 2 == 1 { 1.0 } else { -1.0 };
            let scale = 0.65 + 0.25 * (si as f64);
            let deg = misalign_deg * scale;
            let rad = deg * (core::f64::consts::PI / 180.0);
            let r = rot_xyz(sign * 0.45 * rad, -sign * 0.35 * rad, sign * 0.80 * rad)?;
            let tx = sign * misalign_mm * 1e-3 * 0.70 * scale;
            let ty = -sign * misalign_mm * 1e-3 * 0.55 * scale;
            let tz = sign * misalign_mm * 1e-3 * 0.40 * scale;
            let mut tp = Vec::with_capacity(base_pts.len());
            let mut tn = Vec::with_capacity(base_nrms.len());
            for (&p, &n) in base_pts.iter().zip(&base_nrms) {
                let rp = apply_rot(&r, p);
                tp.push([rp[0] + tx, rp[1] + ty, rp[2] + tz]);
                tn.push(apply_rot(&r, n));
            }
            let t_norm_mm = vec3_norm([tx, ty, tz])? * 1e3;
            (tp, tn, t_norm_mm, rot_angle_deg(&r)?)
        };
        initial_pts_mm.push(pts.iter().map(|p| [p[0] * 1e3, p[1] * 1e3, p[2] * 1e3]).collect());
        applied_offsets.push((t_mm, a_deg));
        let mask = Bitmask::filled(u64::try_from(pts.len()).unwrap_or(0), true)
            .map_err(|e| LabError::new("mask_error", e.to_string()))?;
        let cloud = make_oriented_cloud(frame, &pts, &nrms)?;
        clouds.push(cloud);
        masks.push(mask);
    }

    let scan_inputs: Vec<ScanInput<'_>> =
        clouds.iter().zip(&masks).map(|(cloud, valid)| ScanInput { cloud, valid }).collect();
    let id_poses = vec![Rigid::IDENTITY; n_scans];
    let overlap_dist_m = 0.015; // 15 mm overlap gate

    let graph_res = pair_graph(&scan_inputs, &id_poses, overlap_dist_m, min_overlap, 2000);
    let (graph_obj, disconnected_code, components) = match graph_res {
        Ok(g) => {
            let comps = g.components().to_vec();
            (g, None, comps)
        }
        Err(err) => {
            let code = err.code();
            match err {
                RegError::Disconnected { components, graph } => (*graph, Some(code), components),
                other => return Err(LabError::new("reg_graph_error", other.to_string())),
            }
        }
    };
    let is_connected = disconnected_code.is_none();

    // Serialize N x N overlap matrix & edges
    let mat = graph_obj.overlap_matrix();
    let mut matrix_rows = Vec::with_capacity(n_scans);
    for i in 0..n_scans {
        let mut row = Vec::with_capacity(n_scans);
        for j in 0..n_scans {
            row.push(c_f64(mat[i * n_scans + j] * 100.0)?);
        }
        matrix_rows.push(CValue::Arr(row));
    }
    let mut edge_rows = Vec::new();
    for &(a, b) in graph_obj.edges() {
        let mut eo = BTreeMap::new();
        eo.insert("a".to_string(), c_u64(u64::from(a))?);
        eo.insert("b".to_string(), c_u64(u64::from(b))?);
        let f_ab = mat[(a as usize) * n_scans + (b as usize)] * 100.0;
        let f_ba = mat[(b as usize) * n_scans + (a as usize)] * 100.0;
        eo.insert("overlap_ab_pct".to_string(), c_f64(f_ab)?);
        eo.insert("overlap_ba_pct".to_string(), c_f64(f_ba)?);
        edge_rows.push(CValue::Obj(eo));
    }
    let comp_arr: Vec<CValue> = components
        .iter()
        .map(|c| {
            let items: Result<Vec<CValue>, LabError> = c.iter().map(|&idx| c_u64(u64::from(idx))).collect();
            items.map(CValue::Arr)
        })
        .collect::<Result<Vec<_>, _>>()?;

    let mut out = BTreeMap::new();
    out.insert("preset".to_string(), c_str(preset));
    out.insert("scan_count".to_string(), c_usize(n_scans)?);
    out.insert("min_overlap_pct".to_string(), c_f64(min_overlap * 100.0)?);
    out.insert("connected".to_string(), c_bool(is_connected));
    out.insert("components".to_string(), CValue::Arr(comp_arr));
    out.insert("overlap_matrix_pct".to_string(), CValue::Arr(matrix_rows));
    out.insert("edges".to_string(), CValue::Arr(edge_rows));

    if let Some(code) = disconnected_code {
        out.insert("status".to_string(), c_str("DISCONNECTED"));
        out.insert("error_code".to_string(), c_str(code));
        out.insert("global_rms_um".to_string(), CValue::Null);
        out.insert("report_digest".to_string(), CValue::Null);
        out.insert("group_id".to_string(), CValue::Null);
        out.insert("poses".to_string(), CValue::Arr(Vec::new()));
        // Still return initial 3D points so OrbitCanvas shows the disconnected scan clearly!
        let mut pts_3d = Vec::new();
        for (si, scan_pts) in initial_pts_mm.iter().enumerate() {
            for p in scan_pts.iter().step_by(2) {
                pts_3d.push(CValue::Arr(vec![c_f64(p[0])?, c_f64(p[1])?, c_f64(p[2])?, c_usize(si)?]));
            }
        }
        out.insert("points_after_mm".to_string(), CValue::Arr(pts_3d.clone()));
        out.insert("points_before_mm".to_string(), CValue::Arr(pts_3d));
        return Ok(CValue::Obj(out));
    }

    let reg_params = GlobalRegParams {
        gauge: Gauge::Fixed(0),
        overlap_distance: overlap_dist_m,
        min_overlap,
        max_samples_per_edge: 2000,
        max_corr_distance: 0.015,
        accept_not_converged: true,
        ..Default::default()
    };
    let registered =
        register_global(&scan_inputs, &reg_params).map_err(|e| LabError::new("global_reg_error", format!("{e:?}")))?;

    let mut pose_rows = Vec::with_capacity(n_scans);
    let mut after_pts_3d = Vec::new();
    let mut before_pts_3d = Vec::new();
    for (si, ver) in registered.versions.iter().enumerate() {
        let marker = ver.marker();
        let pose = marker.pose();
        let pt = pose.t();
        let pr = pose.r();
        let recovered_t_mm = vec3_norm(pt)? * 1e3;
        let recovered_deg = rot_angle_deg(&pr)?;
        let (init_t, init_deg) = applied_offsets[si];
        let mut po = BTreeMap::new();
        po.insert("scan_index".to_string(), c_usize(si)?);
        po.insert("point_count".to_string(), c_u64(ver.cloud().len())?);
        po.insert("initial_shift_mm".to_string(), c_f64(init_t)?);
        po.insert("initial_rot_deg".to_string(), c_f64(init_deg)?);
        po.insert("solved_shift_mm".to_string(), c_f64(recovered_t_mm)?);
        po.insert("solved_rot_deg".to_string(), c_f64(recovered_deg)?);
        po.insert("tx_mm".to_string(), c_f64(pt[0] * 1e3)?);
        po.insert("ty_mm".to_string(), c_f64(pt[1] * 1e3)?);
        po.insert("tz_mm".to_string(), c_f64(pt[2] * 1e3)?);
        pose_rows.push(CValue::Obj(po));

        let reg_cloud = ver.cloud();
        for idx in (0..reg_cloud.len()).step_by(2) {
            if let Some(p) = reg_cloud.point(idx) {
                after_pts_3d.push(CValue::Arr(vec![
                    c_f64(p[0] * 1e3)?,
                    c_f64(p[1] * 1e3)?,
                    c_f64(p[2] * 1e3)?,
                    c_usize(si)?,
                ]));
            }
        }
        for p in initial_pts_mm[si].iter().step_by(2) {
            before_pts_3d.push(CValue::Arr(vec![c_f64(p[0])?, c_f64(p[1])?, c_f64(p[2])?, c_usize(si)?]));
        }
    }

    let report = &registered.report;
    out.insert("status".to_string(), c_str(format!("{:?}", report.status())));
    out.insert("stop_reason".to_string(), c_str(format!("{:?}", report.stop_reason())));
    out.insert("error_code".to_string(), CValue::Null);
    out.insert("global_rms_um".to_string(), c_f64(report.global_rms_m() * 1e6)?);
    out.insert("report_digest".to_string(), c_str(report.digest().to_string()));
    out.insert("group_id".to_string(), c_str(report.group_id_string()));
    out.insert("poses".to_string(), CValue::Arr(pose_rows));
    out.insert("points_before_mm".to_string(), CValue::Arr(before_pts_3d));
    out.insert("points_after_mm".to_string(), CValue::Arr(after_pts_3d));
    Ok(CValue::Obj(out))
}

// ============================================================================
// 2. workbench.cloud_select (`fid-geo-sel`)
// ============================================================================

/// Builds a 480-point 3D machined dome-on-flange cloud, constructs canonical `IndexSet`s for
/// spatial predicate A and normal-cone predicate B, evaluates `fid-geo-sel` boolean algebra
/// + optional 3D radius growth via `fid-geo-index::PointIndex`, and verifies `Selection` digest.
pub fn cloud_select(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let op_name = opt_str(params, "operation")?.unwrap_or("intersection");
    let box_half_mm = opt_f64(params, "box_half_mm")?.unwrap_or(28.0);
    let normal_cone_deg = opt_f64(params, "normal_cone_deg")?.unwrap_or(35.0);
    let grow_radius_mm = opt_f64(params, "grow_radius_mm")?.unwrap_or(0.0);

    if !(5.0..=60.0).contains(&box_half_mm) {
        return Err(LabError::new("param_out_of_range", "box_half_mm must be in [5, 60]"));
    }
    if !(5.0..=89.0).contains(&normal_cone_deg) {
        return Err(LabError::new("param_out_of_range", "normal_cone_deg must be in [5, 89]"));
    }
    if !(0.0..=20.0).contains(&grow_radius_mm) {
        return Err(LabError::new("param_out_of_range", "grow_radius_mm must be in [0, 20]"));
    }

    // Build deterministic 480-point dome-on-flange 3D cloud (metres)
    let mut pts: Vec<[f64; 3]> = Vec::with_capacity(480);
    let mut nrms: Vec<[f64; 3]> = Vec::with_capacity(480);
    // 16 x 16 = 256 flange points in [-40, 40] mm, z = 0, normal +Z
    for ix in 0..16usize {
        let x = -0.040 + (ix as f64 / 15.0) * 0.080;
        for iy in 0..16usize {
            let y = -0.040 + (iy as f64 / 15.0) * 0.080;
            let r2 = x * x + y * y;
            if r2 < 0.022 * 0.022 {
                // Spherical dome cap (R = 24 mm)
                let z = d0_sqrt(d0_max(0.024 * 0.024 - r2, 1e-8)?)? - 0.008;
                let inv = 1.0 / d0_sqrt(x * x + y * y + (z + 0.008) * (z + 0.008))?;
                pts.push([x, y, z]);
                nrms.push([x * inv, y * inv, (z + 0.008) * inv]);
            } else {
                pts.push([x, y, 0.0]);
                nrms.push([0.0, 0.0, 1.0]);
            }
        }
    }
    // 224 cylindrical boss rim points (r = 38 mm, z in [-14, 0] mm, radial outward normals)
    for ia in 0..32usize {
        let th = 2.0 * core::f64::consts::PI * (ia as f64 / 32.0);
        let (ct, st) = (d0_cos(th)?, d0_sin(th)?);
        for iz in 0..7usize {
            let z = -0.014 * ((iz + 1) as f64 / 7.0);
            pts.push([0.038 * ct, 0.038 * st, z]);
            nrms.push([ct, st, 0.0]);
        }
    }

    let n_pts = pts.len() as u64;
    let frame = FrameRef::from_bytes([0x22; 16]);
    let cloud = make_oriented_cloud(frame, &pts, &nrms)?;
    let elem_digest: ElementDigest = digest_point_cloud(&cloud);
    let elem = GeometryElement::PointCloud(cloud.clone());

    let box_m = box_half_mm * 1e-3;
    let cos_cone = d0_cos(normal_cone_deg * (core::f64::consts::PI / 180.0))?;

    let mut idx_a: Vec<u64> = Vec::new();
    let mut idx_b: Vec<u64> = Vec::new();
    for (i, (&p, &n)) in pts.iter().zip(&nrms).enumerate() {
        let iu = i as u64;
        if p[0].abs() <= box_m && p[1].abs() <= box_m {
            idx_a.push(iu);
        }
        if n[2] >= cos_cone {
            idx_b.push(iu);
        }
    }

    let set_a =
        IndexSet::from_indices(Domain::Points, &idx_a, n_pts).map_err(|e| LabError::new("sel_error", e.to_string()))?;
    let set_b =
        IndexSet::from_indices(Domain::Points, &idx_b, n_pts).map_err(|e| LabError::new("sel_error", e.to_string()))?;

    let base_res = match op_name {
        "union" => union(&set_a, &set_b),
        "intersection" => intersection(&set_a, &set_b),
        "difference" => difference(&set_a, &set_b),
        "sym_difference" => sym_difference(&set_a, &set_b),
        "invert_a" => invert(&set_a, n_pts),
        other => {
            return Err(LabError::new(
                "invalid_param",
                format!("unknown selection operation `{other}` (use union, intersection, difference, sym_difference, or invert_a)"),
            ));
        }
    }
    .map_err(|e| LabError::new("sel_error", e.to_string()))?;

    let final_set = if grow_radius_mm > 0.0 && !base_res.is_empty() {
        let pindex = PointIndex::build(cloud.buffer(), 1).map_err(|e| LabError::new("index_error", e.to_string()))?;
        grow_points(cloud.buffer(), &pindex, &base_res, grow_radius_mm * 1e-3)
            .map_err(|e| LabError::new("sel_error", e.to_string()))?
    } else {
        base_res.clone()
    };

    // Bind into a real `fid_geo_sel::Selection` and verify with `apply` (stale-selection check)
    let entity = EntityId::from_bytes([0x44; 16]);
    let selection = Selection::new(entity, elem_digest, SelectionBody::IndexSet(final_set.clone()));
    let verified_ref =
        apply_selection(&selection, &elem).map_err(|e| LabError::new("sel_apply_error", e.to_string()))?;
    let sel_digest = final_set.digest(elem_digest);

    // Format coalesced ranges
    let mut range_arr = Vec::new();
    for &(lo, hi) in verified_ref.ranges().iter().take(24) {
        range_arr.push(CValue::Arr(vec![c_u64(lo)?, c_u64(hi)?]));
    }

    // Tag every 3D point for OrbitCanvas: 3 = final selected, 2 = A only, 1 = B only, 0 = unselected
    let mut pts_out = Vec::with_capacity(pts.len());
    for (i, p) in pts.iter().enumerate() {
        let iu = i as u64;
        let cls: usize = if verified_ref.contains(iu) {
            3
        } else if set_a.contains(iu) {
            2
        } else if set_b.contains(iu) {
            1
        } else {
            0
        };
        pts_out.push(CValue::Arr(vec![c_f64(p[0] * 1e3)?, c_f64(p[1] * 1e3)?, c_f64(p[2] * 1e3)?, c_usize(cls)?]));
    }

    let raw_bytes = (verified_ref.len() as usize).saturating_mul(8);
    // Use architecture-independent canonical wire bytes (16 B per (u64, u64) range) so x86-64
    // and wasm32 produce bit-identical D0 digests (avoids pointer-width Vec header delta).
    let stored_bytes = verified_ref.ranges().len().saturating_mul(16);

    let mut out = BTreeMap::new();
    out.insert("operation".to_string(), c_str(op_name));
    out.insert("total_points".to_string(), c_u64(n_pts)?);
    out.insert("set_a_count".to_string(), c_u64(set_a.len())?);
    out.insert("set_b_count".to_string(), c_u64(set_b.len())?);
    out.insert("base_result_count".to_string(), c_u64(base_res.len())?);
    out.insert("selected_count".to_string(), c_u64(verified_ref.len())?);
    out.insert("grow_radius_mm".to_string(), c_f64(grow_radius_mm)?);
    out.insert("coalesced_range_count".to_string(), c_usize(verified_ref.ranges().len())?);
    out.insert("stored_bytes".to_string(), c_usize(stored_bytes)?);
    out.insert("raw_index_bytes".to_string(), c_usize(raw_bytes)?);
    out.insert("ranges_preview".to_string(), CValue::Arr(range_arr));
    let fmt_sha = |s: String| if s.starts_with("sha256:") { s } else { format!("sha256:{s}") };
    out.insert("element_digest".to_string(), c_str(fmt_sha(elem_digest.to_string())));
    out.insert("selection_digest".to_string(), c_str(fmt_sha(sel_digest.to_string())));
    out.insert("stale_check_passed".to_string(), c_bool(true));
    out.insert("points_mm".to_string(), CValue::Arr(pts_out));
    Ok(CValue::Obj(out))
}

// ============================================================================
// 3. workbench.cad_export_plan (`fid-io-cad-export::bound::plan`)
// ============================================================================

fn geom_origin_m(g: &ExportGeom) -> Option<[f64; 3]> {
    match g {
        ExportGeom::Point(p) => Some(*p),
        ExportGeom::Line(l) => Some(l.placement().origin()),
        ExportGeom::Circle(c) => Some(c.placement().origin()),
        ExportGeom::Ellipse(e) => Some(e.placement().origin()),
        ExportGeom::Plane(p) => Some(p.placement().origin()),
        ExportGeom::Sphere(s) => Some(s.placement().origin()),
        ExportGeom::Cylinder(c) => Some(c.placement().origin()),
        ExportGeom::Cone(c) => Some(c.placement().origin()),
        ExportGeom::Torus(t) => Some(t.placement().origin()),
        _ => None,
    }
}

fn build_r12_dxf_from_plan(plan: &fid_io_cad_export::bound::ExportPlan) -> Result<String, LabError> {
    let mut dxf = String::from("0\nSECTION\n2\nENTITIES\n");
    for item in plan.items() {
        let layer = item.name().as_untrusted_str().replace(['\n', '\r'], "_");
        match (item.geom(), item.bounds()) {
            (ExportGeom::Point(p), _) => {
                let _ = write!(
                    dxf,
                    "0\nPOINT\n8\n{layer}\n10\n{:.6}\n20\n{:.6}\n30\n{:.6}\n",
                    p[0] * 1e3,
                    p[1] * 1e3,
                    p[2] * 1e3
                );
            }
            (ExportGeom::Circle(c), _) => {
                let o = c.placement().origin();
                let _ = write!(
                    dxf,
                    "0\nCIRCLE\n8\n{layer}\n10\n{:.6}\n20\n{:.6}\n30\n{:.6}\n40\n{:.6}\n",
                    o[0] * 1e3,
                    o[1] * 1e3,
                    o[2] * 1e3,
                    c.radius() * 1e3
                );
            }
            (ExportGeom::Sphere(sph), _) => {
                let o = sph.placement().origin();
                let _ = write!(
                    dxf,
                    "0\nPOINT\n8\n{layer}\n10\n{:.6}\n20\n{:.6}\n30\n{:.6}\n0\nCIRCLE\n8\n{layer}\n10\n{:.6}\n20\n{:.6}\n30\n{:.6}\n40\n{:.6}\n",
                    o[0] * 1e3,
                    o[1] * 1e3,
                    o[2] * 1e3,
                    o[0] * 1e3,
                    o[1] * 1e3,
                    o[2] * 1e3,
                    sph.radius() * 1e3
                );
            }
            (ExportGeom::Line(l), Bounds::Extent { extent: Extent::Line(t0, t1), .. }) => {
                let pl = l.placement();
                let (o, x) = (pl.origin(), pl.ref_dir());
                let p0 = [o[0] + t0 * x[0], o[1] + t0 * x[1], o[2] + t0 * x[2]];
                let p1 = [o[0] + t1 * x[0], o[1] + t1 * x[1], o[2] + t1 * x[2]];
                let _ = write!(
                    dxf,
                    "0\nLINE\n8\n{layer}\n10\n{:.6}\n20\n{:.6}\n30\n{:.6}\n11\n{:.6}\n21\n{:.6}\n31\n{:.6}\n",
                    p0[0] * 1e3,
                    p0[1] * 1e3,
                    p0[2] * 1e3,
                    p1[0] * 1e3,
                    p1[1] * 1e3,
                    p1[2] * 1e3
                );
            }
            (ExportGeom::Plane(pl_g), Bounds::Extent { extent: Extent::Rect(u0, u1, v0, v1), .. }) => {
                let pl = pl_g.placement();
                let (o, x, y) = (pl.origin(), pl.ref_dir(), pl.y_dir());
                let corners = [(u0, v0), (u1, v0), (u1, v1), (u0, v1)];
                for i in 0..4usize {
                    let (ua, va) = corners[i];
                    let (ub, vb) = corners[(i + 1) % 4];
                    let a = [o[0] + ua * x[0] + va * y[0], o[1] + ua * x[1] + va * y[1], o[2] + ua * x[2] + va * y[2]];
                    let b = [o[0] + ub * x[0] + vb * y[0], o[1] + ub * x[1] + vb * y[1], o[2] + ub * x[2] + vb * y[2]];
                    let _ = write!(
                        dxf,
                        "0\nLINE\n8\n{layer}\n10\n{:.6}\n20\n{:.6}\n30\n{:.6}\n11\n{:.6}\n21\n{:.6}\n31\n{:.6}\n",
                        a[0] * 1e3,
                        a[1] * 1e3,
                        a[2] * 1e3,
                        b[0] * 1e3,
                        b[1] * 1e3,
                        b[2] * 1e3
                    );
                }
            }
            (ExportGeom::Cylinder(cyl), Bounds::Extent { extent: Extent::Axial(h0, h1), .. }) => {
                let pl = cyl.placement();
                let (o, z) = (pl.origin(), pl.axis());
                for h in [h0, h1] {
                    let c = [o[0] + h * z[0], o[1] + h * z[1], o[2] + h * z[2]];
                    let _ = write!(
                        dxf,
                        "0\nCIRCLE\n8\n{layer}\n10\n{:.6}\n20\n{:.6}\n30\n{:.6}\n40\n{:.6}\n",
                        c[0] * 1e3,
                        c[1] * 1e3,
                        c[2] * 1e3,
                        cyl.radius() * 1e3
                    );
                }
            }
            (ExportGeom::Cone(cone), Bounds::Extent { extent: Extent::Axial(h0, h1), .. }) => {
                let pl = cone.placement();
                let (o, z) = (pl.origin(), pl.axis());
                let tan_a = d0_tan(cone.half_angle())?;
                for h in [h0, h1] {
                    let c = [o[0] + h * z[0], o[1] + h * z[1], o[2] + h * z[2]];
                    let r = (cone.radius() + h * tan_a).abs();
                    if r > 1e-9 {
                        let _ = write!(
                            dxf,
                            "0\nCIRCLE\n8\n{layer}\n10\n{:.6}\n20\n{:.6}\n30\n{:.6}\n40\n{:.6}\n",
                            c[0] * 1e3,
                            c[1] * 1e3,
                            c[2] * 1e3,
                            r * 1e3
                        );
                    } else {
                        let _ = write!(
                            dxf,
                            "0\nPOINT\n8\n{layer}\n10\n{:.6}\n20\n{:.6}\n30\n{:.6}\n",
                            c[0] * 1e3,
                            c[1] * 1e3,
                            c[2] * 1e3
                        );
                    }
                }
            }
            _ => {}
        }
    }
    dxf.push_str("0\nENDSEC\n0\nEOF\n");
    Ok(dxf)
}

/// Runs real `fid-io-cad-export::bound::plan` over a multi-frame assembly (Machine -> Fixture -> Datum A|B|C),
/// transforming and bounding analytic geometry (or demonstrating fail-closed PlanError refusals) + R12 DXF export.
pub fn cad_export_plan(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let preset = opt_str(params, "preset")?.unwrap_or("datum_frame_assembly");
    let margin_mm = opt_f64(params, "margin_mm")?.unwrap_or(2.5);
    let rot_z_deg = opt_f64(params, "frame_rot_deg")?.unwrap_or(30.0);

    if !(0.0..=50.0).contains(&margin_mm) {
        return Err(LabError::new("param_out_of_range", "margin_mm must be in [0, 50]"));
    }
    if !(-180.0..=180.0).contains(&rot_z_deg) {
        return Err(LabError::new("param_out_of_range", "frame_rot_deg must be in [-180, 180]"));
    }

    // Build 3-frame tree: World -> Fixture (rotated) -> Datum_ABC (target)
    let mut tree = FrameTree::new();
    let world_id = tree.world();
    let fixture_id = GeoFrameId::from_bytes([0xA1; 16]);
    let datum_id = GeoFrameId::from_bytes([0xB2; 16]);
    let rad = rot_z_deg * (core::f64::consts::PI / 180.0);
    let r_fix = rot_xyz(0.0, 0.0, rad)?;
    let fix_tf = Transform::Rigid(
        Rigid::new(r_fix, [0.120, -0.045, 0.025]).map_err(|e| LabError::new("xform_error", e.to_string()))?,
    );
    let dat_tf = Transform::Rigid(
        Rigid::new([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], [0.015, 0.020, 0.0])
            .map_err(|e| LabError::new("xform_error", e.to_string()))?,
    );
    tree.insert(GeoFrame {
        id: fixture_id,
        name: "Fixture_Plate".to_string(),
        kind: GeoFrameKind::Alignment,
        parent: Some(world_id),
        to_parent: fix_tf,
    })
    .map_err(|e| LabError::new("frame_error", e.to_string()))?;
    tree.insert(GeoFrame {
        id: datum_id,
        name: "Datum_ABC".to_string(),
        kind: GeoFrameKind::Part,
        parent: Some(fixture_id),
        to_parent: dat_tf,
    })
    .map_err(|e| LabError::new("frame_error", e.to_string()))?;

    let ns = Uuid::parse("6ba7b810-9dad-11d1-80b4-00c04fd430c8").map_err(|_| LabError::new("uuid_error", "ns"))?;
    let pl_z = Placement::new([0.0, 0.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0])
        .map_err(|e| LabError::new("geom_error", e.to_string()))?;
    let pl_bore = Placement::new([0.040, 0.020, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0])
        .map_err(|e| LabError::new("geom_error", e.to_string()))?;
    let pl_edge = Placement::new([0.0, -0.030, 0.005], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0])
        .map_err(|e| LabError::new("geom_error", e.to_string()))?;

    let g_plane = ExportGeom::Plane(Plane::new(pl_z));
    let g_cyl =
        ExportGeom::Cylinder(Cylinder::new(pl_bore, 0.0125).map_err(|e| LabError::new("geom_error", e.to_string()))?);
    let g_circle =
        ExportGeom::Circle(Circle::new(pl_bore, 0.0125).map_err(|e| LabError::new("geom_error", e.to_string()))?);
    let g_sphere =
        ExportGeom::Sphere(Sphere::new(pl_z, 0.005).map_err(|e| LabError::new("geom_error", e.to_string()))?);
    let g_line = ExportGeom::Line(Line::new(pl_edge));
    let g_cone =
        ExportGeom::Cone(Cone::new(pl_z, 0.010, 0.45).map_err(|e| LabError::new("geom_error", e.to_string()))?);

    let plane_pts = [[-0.050, -0.040, 0.0], [0.060, -0.040, 0.0], [0.060, 0.050, 0.0], [-0.050, 0.050, 0.0]];
    let cyl_pts = [[0.0525, 0.020, -0.020], [0.0275, 0.020, 0.025]];
    let line_pts = [[-0.045, -0.030, 0.005], [0.055, -0.030, 0.005]];

    let (title, inputs): (&str, Vec<ElementInput<'_>>) = match preset {
        "datum_frame_assembly" => (
            "Multi-Frame Assembly Transformed to Datum_ABC (Fitted-Point Bounds + Margin)",
            vec![
                ElementInput {
                    element: uuid_v5(&ns, b"el:datum_a"),
                    name: "Datum_A_Plane",
                    frame: fixture_id,
                    geom: &g_plane,
                    points: Some(&plane_pts),
                    extent: None,
                },
                ElementInput {
                    element: uuid_v5(&ns, b"el:main_bore"),
                    name: "Main_Bore_Cyl",
                    frame: fixture_id,
                    geom: &g_cyl,
                    points: Some(&cyl_pts),
                    extent: None,
                },
                ElementInput {
                    element: uuid_v5(&ns, b"el:top_circle"),
                    name: "Bore_Top_Circle",
                    frame: fixture_id,
                    geom: &g_circle,
                    points: None,
                    extent: None,
                },
                ElementInput {
                    element: uuid_v5(&ns, b"el:probe_ball"),
                    name: "Tooling_Ball_Sph",
                    frame: world_id,
                    geom: &g_sphere,
                    points: None,
                    extent: None,
                },
                ElementInput {
                    element: uuid_v5(&ns, b"el:edge_line"),
                    name: "Slot_Datum_Line",
                    frame: fixture_id,
                    geom: &g_line,
                    points: Some(&line_pts),
                    extent: None,
                },
            ],
        ),
        "caller_extents_explicit" => (
            "Explicit Caller-Bounded Unbounded Elements (Rigid Bit-Exact Extents)",
            vec![
                ElementInput {
                    element: uuid_v5(&ns, b"el:plane_c"),
                    name: "Datum_A_Explicit",
                    frame: fixture_id,
                    geom: &g_plane,
                    points: None,
                    extent: Some(Extent::Rect(-0.060, 0.060, -0.045, 0.045)),
                },
                ElementInput {
                    element: uuid_v5(&ns, b"el:cyl_c"),
                    name: "Bore_Explicit",
                    frame: fixture_id,
                    geom: &g_cyl,
                    points: None,
                    extent: Some(Extent::Axial(-0.015, 0.030)),
                },
                ElementInput {
                    element: uuid_v5(&ns, b"el:cone_c"),
                    name: "Chamfer_Cone_Safe",
                    frame: fixture_id,
                    geom: &g_cone,
                    points: None,
                    extent: Some(Extent::Axial(0.0, 0.015)),
                },
            ],
        ),
        "refusal_cone_apex" => (
            "Fail-Closed Refusal: Cone Extent Crosses Apex (Both Nappes Joined)",
            vec![ElementInput {
                element: uuid_v5(&ns, b"el:bad_cone"),
                name: "Self_Intersecting_Cone",
                frame: fixture_id,
                geom: &g_cone,
                points: None,
                extent: Some(Extent::Axial(-0.040, 0.020)), // radius changes sign strictly inside!
            }],
        ),
        "refusal_bidi_name" => (
            "Fail-Closed Refusal: Forbidden Unicode BiDi Override in Element Name",
            vec![ElementInput {
                element: uuid_v5(&ns, b"el:bidi_el"),
                name: "Bore_\u{202E}spoof",
                frame: fixture_id,
                geom: &g_circle,
                points: None,
                extent: None,
            }],
        ),
        "refusal_missing_extent" => (
            "Fail-Closed Refusal: Unbounded Plane Without Caller Extent or Fitted Points",
            vec![ElementInput {
                element: uuid_v5(&ns, b"el:unbounded_pl"),
                name: "Constructed_Plane_No_Bounds",
                frame: fixture_id,
                geom: &g_plane,
                points: None,
                extent: None,
            }],
        ),
        other => {
            return Err(LabError::new("invalid_preset", format!("unknown cad_export_plan preset `{other}`")));
        }
    };

    let mut out = BTreeMap::new();
    out.insert("title".to_string(), c_str(title));
    out.insert("preset".to_string(), c_str(preset));
    out.insert("target_frame".to_string(), c_str("Datum_ABC"));
    out.insert("margin_mm".to_string(), c_f64(margin_mm)?);
    out.insert("frame_rot_deg".to_string(), c_f64(rot_z_deg)?);
    out.insert("frame_tree_digest".to_string(), c_str(tree.digest().to_string()));

    match plan_cad_export(&tree, datum_id, &inputs, margin_mm * 1e-3) {
        Ok(plan) => {
            let mut item_rows = Vec::with_capacity(plan.items().len());
            for item in plan.items() {
                let (b_kind, b_src, b_desc) = match item.bounds() {
                    Bounds::Intrinsic => ("intrinsic", "intrinsic", "Bounded by definition".to_string()),
                    Bounds::Extent { extent, source } => {
                        let s = match source {
                            ExtentSource::Caller => "caller",
                            ExtentSource::FittedPoints { .. } => "fitted_points",
                        };
                        let desc = match extent {
                            Extent::Line(a, b) => format!("t in [{:.2}, {:.2}] mm", a * 1e3, b * 1e3),
                            Extent::Axial(a, b) => format!("h in [{:.2}, {:.2}] mm", a * 1e3, b * 1e3),
                            Extent::Rect(u0, u1, v0, v1) => {
                                format!("u:[{:.1},{:.1}], v:[{:.1},{:.1}] mm", u0 * 1e3, u1 * 1e3, v0 * 1e3, v1 * 1e3)
                            }
                        };
                        (extent.kind().as_str(), s, desc)
                    }
                };
                let mut m = BTreeMap::new();
                m.insert("element_id".to_string(), c_str(item.element().to_string()));
                m.insert("name".to_string(), c_str(item.name().as_untrusted_str()));
                m.insert("kind".to_string(), c_str(item.geom().kind().as_str()));
                if let Some(o) = geom_origin_m(item.geom()) {
                    m.insert(
                        "origin_mm".to_string(),
                        CValue::Arr(vec![c_f64(o[0] * 1e3)?, c_f64(o[1] * 1e3)?, c_f64(o[2] * 1e3)?]),
                    );
                } else {
                    m.insert("origin_mm".to_string(), CValue::Null);
                }
                m.insert("bounds_kind".to_string(), c_str(b_kind));
                m.insert("bounds_source".to_string(), c_str(b_src));
                m.insert("bounds_summary".to_string(), c_str(b_desc));
                item_rows.push(CValue::Obj(m));
            }
            let dxf = build_r12_dxf_from_plan(&plan)?;
            out.insert("status".to_string(), c_str("PLANNED"));
            out.insert("error_code".to_string(), CValue::Null);
            out.insert("error_message".to_string(), CValue::Null);
            out.insert("planned_count".to_string(), c_usize(item_rows.len())?);
            out.insert("items".to_string(), CValue::Arr(item_rows));
            out.insert("dxf_r12".to_string(), c_str(dxf));
        }
        Err(e) => {
            out.insert("status".to_string(), c_str("REFUSED"));
            out.insert("error_code".to_string(), c_str(e.code()));
            out.insert("error_message".to_string(), c_str(e.to_string()));
            out.insert("planned_count".to_string(), c_usize(0)?);
            out.insert("items".to_string(), CValue::Arr(Vec::new()));
            out.insert("dxf_r12".to_string(), CValue::Null);
        }
    }
    Ok(CValue::Obj(out))
}

// ============================================================================
// 4. workbench.solver_bench (`fid-solv::{nlls, mstart}`)
// ============================================================================

struct CircleLsProb {
    pts: Vec<[f64; 2]>,
}

impl NllsProblem for CircleLsProb {
    fn n_params(&self) -> usize {
        3
    }
    fn n_resid(&self) -> usize {
        self.pts.len()
    }
    fn eval(&self, p: &[f64], r: &mut [f64], j: &mut [f64]) -> Result<(), NumError> {
        let (cx, cy, rad) = (p[0], p[1], p[2]);
        for (i, &[x, y]) in self.pts.iter().enumerate() {
            let dx = x - cx;
            let dy = y - cy;
            let dist = num_f::sqrt(dx * dx + dy * dy)?;
            r[i] = dist - rad;
            if dist > 1e-12 {
                j[i * 3] = -dx / dist;
                j[i * 3 + 1] = -dy / dist;
            } else {
                j[i * 3] = 0.0;
                j[i * 3 + 1] = 0.0;
            }
            j[i * 3 + 2] = -1.0;
        }
        Ok(())
    }
}

struct RosenbrockProb;
impl NllsProblem for RosenbrockProb {
    fn n_params(&self) -> usize {
        2
    }
    fn n_resid(&self) -> usize {
        2
    }
    fn eval(&self, p: &[f64], r: &mut [f64], j: &mut [f64]) -> Result<(), NumError> {
        let (x, y) = (p[0], p[1]);
        r[0] = 1.0 - x;
        r[1] = 10.0 * (y - x * x);
        j[0] = -1.0;
        j[1] = 0.0;
        j[2] = -20.0 * x;
        j[3] = 10.0;
        Ok(())
    }
}

/// Deliberately multimodal non-convex 2-basin objective with distinct global minimum at (+2, 0)
/// and local minimum at (-2, 0) to demonstrate `fid-solv::mstart` `local_optimum_only` detection.
struct DoubleWellProb;
impl NllsProblem for DoubleWellProb {
    fn n_params(&self) -> usize {
        2
    }
    fn n_resid(&self) -> usize {
        3
    }
    fn eval(&self, p: &[f64], r: &mut [f64], j: &mut [f64]) -> Result<(), NumError> {
        let (x, y) = (p[0], p[1]);
        // r0 = x^2 - 4 (zeros at x = +/-2), r1 = 0.25 * (x - 2) (breaks symmetry slightly), r2 = y
        r[0] = x * x - 4.0;
        r[1] = 0.25 * (x - 2.0);
        r[2] = y;
        j[0] = 2.0 * x;
        j[1] = 0.0;
        j[2] = 0.25;
        j[3] = 0.0;
        j[4] = 0.0;
        j[5] = 1.0;
        Ok(())
    }
}

/// Runs real deterministic `fid-solv::nlls::solve` inside `fid-solv::mstart::run` across seeded
/// starts, comparing Levenberg-Marquardt vs Gauss-Newton and checking multi-start global agreement.
pub fn solver_bench(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let benchmark = opt_str(params, "benchmark")?.unwrap_or("circle_ls_eccentric");
    let method_str = opt_str(params, "method")?.unwrap_or("lm");
    let starts_u64 = opt_u64(params, "starts")?.unwrap_or(8);
    let seed = opt_u64(params, "seed")?.unwrap_or(2026);

    if !(2..=16).contains(&starts_u64) {
        return Err(LabError::new("param_out_of_range", "starts must be in 2..=16"));
    }
    let starts = u32::try_from(starts_u64).map_err(|_| LabError::new("param_out_of_range", "starts overflow"))?;
    let method = match method_str {
        "lm" => NllsMethod::LevenbergMarquardt,
        "gn" => NllsMethod::GaussNewton,
        other => {
            return Err(LabError::new("invalid_param", format!("unknown solver method `{other}` (use lm or gn)")));
        }
    };
    let cfg = NllsConfig { method, max_iter: 120, ..NllsConfig::default() };

    let (title, param_names, spec, prob_box): (&str, Vec<&str>, StartSpec, Box<dyn NllsProblem>) = match benchmark {
        "circle_ls_eccentric" => {
            let mut pts = Vec::with_capacity(24);
            for i in 0..24usize {
                let th = 2.0 * core::f64::consts::PI * (i as f64 / 24.0);
                let ripple = 0.015 * d0_sin(3.0 * th)?;
                let r = 12.500 + ripple;
                pts.push([3.200 + r * d0_cos(th)?, -1.800 + r * d0_sin(th)?]);
            }
            (
                "2D Geometric Circle Fit (Analytical Jacobian, 24 Points)",
                vec!["cx (mm)", "cy (mm)", "R (mm)"],
                StartSpec {
                    primary: vec![2.0, -0.5, 11.0],
                    half_widths: vec![3.5, 3.5, 3.0],
                    count: starts,
                    seed,
                    stream: 1,
                    tolerances: vec![1e-6, 1e-6, 1e-6],
                },
                Box::new(CircleLsProb { pts }),
            )
        }
        "rosenbrock_valley" => (
            "Rosenbrock Banana Valley (Curved Nonlinear Canyon, True Minimum at [1, 1])",
            vec!["x", "y"],
            StartSpec {
                primary: vec![-1.2, 1.0],
                half_widths: vec![2.0, 2.0],
                count: starts,
                seed,
                stream: 2,
                tolerances: vec![1e-5, 1e-5],
            },
            Box::new(RosenbrockProb),
        ),
        "double_well_local_min" => (
            "Multimodal Double-Well Objective (Tests Multi-Start local_optimum_only Detection)",
            vec!["x", "y"],
            StartSpec {
                primary: vec![0.3, 0.5],
                half_widths: vec![3.5, 1.5],
                count: starts,
                seed,
                stream: 3,
                tolerances: vec![1e-4, 1e-4],
            },
            Box::new(DoubleWellProb),
        ),
        other => {
            return Err(LabError::new(
                "invalid_preset",
                format!("unknown solver_bench benchmark `{other}` (use circle_ls_eccentric, rosenbrock_valley, or double_well_local_min)"),
            ));
        }
    };

    let mut out = BTreeMap::new();
    out.insert("title".to_string(), c_str(title));
    out.insert("benchmark".to_string(), c_str(benchmark));
    out.insert("method".to_string(), c_str(method_str));
    out.insert("starts".to_string(), c_u64(starts_u64)?);
    out.insert("seed".to_string(), c_u64(seed)?);
    out.insert("param_names".to_string(), CValue::Arr(param_names.iter().map(|s| c_str(*s)).collect()));

    match mstart_run(&spec, |p0| {
        nlls_solve(prob_box.as_ref(), p0, &cfg).map_err(Box::new).map(|res| {
            let cost = res.cost;
            let p = res.p.clone();
            (res, cost, p)
        })
    }) {
        Ok(outcome) => {
            let mut start_rows = Vec::with_capacity(outcome.per_start.len());
            let mut converged_n = 0usize;
            for (idx, sum) in outcome.per_start.iter().enumerate() {
                let mut m = BTreeMap::new();
                m.insert("start_index".to_string(), c_usize(idx)?);
                m.insert("is_best".to_string(), c_bool(idx == outcome.best_index as usize));
                match sum {
                    StartSummary::Converged { objective, params: fp } => {
                        converged_n += 1;
                        m.insert("status".to_string(), c_str("CONVERGED"));
                        m.insert("objective".to_string(), c_f64(*objective)?);
                        m.insert(
                            "params".to_string(),
                            CValue::Arr(fp.iter().map(|&v| c_f64(v)).collect::<Result<Vec<_>, _>>()?),
                        );
                        m.insert("error".to_string(), CValue::Null);
                    }
                    StartSummary::Failed(err) => {
                        m.insert("status".to_string(), c_str("FAILED"));
                        m.insert("objective".to_string(), CValue::Null);
                        m.insert("params".to_string(), CValue::Arr(Vec::new()));
                        m.insert("error".to_string(), c_str(err.to_string()));
                    }
                }
                start_rows.push(CValue::Obj(m));
            }
            let best_res = &outcome.best;
            out.insert(
                "status".to_string(),
                c_str(if outcome.agreement { "GLOBAL_AGREEMENT" } else { "LOCAL_OPTIMUM_ONLY" }),
            );
            out.insert("agreement".to_string(), c_bool(outcome.agreement));
            out.insert("local_optimum_only".to_string(), c_bool(outcome.local_optimum_only));
            out.insert("best_start".to_string(), c_u64(u64::from(outcome.best_index))?);
            out.insert("best_objective".to_string(), c_f64(best_res.cost)?);
            out.insert(
                "best_params".to_string(),
                CValue::Arr(best_res.p.iter().map(|&v| c_f64(v)).collect::<Result<Vec<_>, _>>()?),
            );
            out.insert("best_iterations".to_string(), c_usize(best_res.iterations)?);
            out.insert("best_evals".to_string(), c_usize(best_res.evaluations)?);
            out.insert("best_grad_norm".to_string(), c_f64(best_res.grad_norm)?);
            out.insert("best_cond".to_string(), c_f64(best_res.cond)?);
            out.insert("best_stop_reason".to_string(), c_str(format!("{:?}", best_res.stop_reason)));
            out.insert("converged_count".to_string(), c_usize(converged_n)?);
            out.insert("start_summaries".to_string(), CValue::Arr(start_rows));
        }
        Err(e) => {
            out.insert("status".to_string(), c_str("ALL_FAILED"));
            out.insert("agreement".to_string(), c_bool(false));
            out.insert("local_optimum_only".to_string(), c_bool(true));
            out.insert("error_message".to_string(), c_str(e.to_string()));
            out.insert("converged_count".to_string(), c_usize(0)?);
            let mut err_rows = Vec::new();
            if let MultiStartError::AllFailed(errs) = &e {
                for (idx, se) in errs.iter().enumerate() {
                    let mut m = BTreeMap::new();
                    m.insert("start_index".to_string(), c_usize(idx)?);
                    m.insert("is_best".to_string(), c_bool(false));
                    m.insert("status".to_string(), c_str("FAILED"));
                    m.insert("objective".to_string(), CValue::Null);
                    m.insert("params".to_string(), CValue::Arr(Vec::new()));
                    m.insert("error".to_string(), c_str(se.to_string()));
                    err_rows.push(CValue::Obj(m));
                }
            }
            out.insert("start_summaries".to_string(), CValue::Arr(err_rows));
        }
    }
    Ok(CValue::Obj(out))
}

// ============================================================================
// 5. workbench.hal_encode (`fid-hal-idl`)
// ============================================================================

/// Exercises real `fid-hal-idl` subsystems:
/// 1) Bit-exact `EncodingDescriptor::decode(RawValue)` -> SI `Quantity`,
/// 2) Fail-closed capability `negotiate(&RuntimeSupport, &CapabilityDeclaration)`,
/// 3) Kinematic `FrameGraph::validate()` (cycle & multi-parent rejection),
/// 4) Device `HealthState` transition & `acquisition_allowed_default` check.
pub fn hal_encode(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let scenario = opt_str(params, "scenario")?.unwrap_or("cmm_full_session");
    let raw_counts_f = opt_f64(params, "raw_counts")?.unwrap_or(250_018.0);
    let scale = opt_f64(params, "scale")?.unwrap_or(1e-7); // 0.1 um / encoder count -> metres
    let offset = opt_f64(params, "offset")?.unwrap_or(0.0);
    let unit_str = opt_str(params, "unit")?.unwrap_or("m");
    let numeric_str = opt_str(params, "numeric")?.unwrap_or("i32");
    let health_from_str = opt_str(params, "health_from")?.unwrap_or("WARMING_UP");
    let health_to_str = opt_str(params, "health_to")?.unwrap_or("READY");
    let actor_str = opt_str(params, "health_actor")?.unwrap_or("Device");

    if !raw_counts_f.is_finite() || raw_counts_f.abs() > 2_000_000_000.0 {
        return Err(LabError::new("param_out_of_range", "raw_counts must be finite and within [-2e9, 2e9]"));
    }
    if !scale.is_finite() || scale.abs() > 1e6 {
        return Err(LabError::new("param_out_of_range", "scale must be finite and within [-1e6, 1e6]"));
    }
    if !offset.is_finite() || offset.abs() > 1e6 {
        return Err(LabError::new("param_out_of_range", "offset must be finite and within [-1e6, 1e6]"));
    }

    // 1. Exact SI EncodingDescriptor decode (fail-closed on invalid scale, unit, or raw integer overflow!)
    let mut enc_obj = BTreeMap::new();
    match (NumericType::parse(numeric_str), SiUnit::parse(unit_str)) {
        (Ok(nt), Ok(unit)) => match EncodingDescriptor::new(nt, scale, offset, unit) {
            Ok(desc) => {
                let rounded = raw_counts_f.round();
                let raw_res: Result<RawValue, String> = match nt {
                    NumericType::I16 => {
                        let lo = f64::from(i16::MIN);
                        let hi = f64::from(i16::MAX);
                        if rounded < lo || rounded > hi {
                            Err(format!("raw_counts {rounded:.0} outside i16 range [{}, {}]", i16::MIN, i16::MAX))
                        } else {
                            Ok(RawValue::I16(rounded as i16))
                        }
                    }
                    NumericType::I32 => {
                        let lo = f64::from(i32::MIN);
                        let hi = f64::from(i32::MAX);
                        if rounded < lo || rounded > hi {
                            Err(format!("raw_counts {rounded:.0} outside i32 range [{}, {}]", i32::MIN, i32::MAX))
                        } else {
                            Ok(RawValue::I32(rounded as i32))
                        }
                    }
                    NumericType::I64 => Ok(RawValue::I64(rounded as i64)),
                    NumericType::U16 => {
                        let hi = f64::from(u16::MAX);
                        if rounded < 0.0 || rounded > hi {
                            Err(format!("raw_counts {rounded:.0} outside u16 range [0, {}]", u16::MAX))
                        } else {
                            Ok(RawValue::U16(rounded as u16))
                        }
                    }
                    NumericType::U32 => {
                        let hi = f64::from(u32::MAX);
                        if rounded < 0.0 || rounded > hi {
                            Err(format!("raw_counts {rounded:.0} outside u32 range [0, {}]", u32::MAX))
                        } else {
                            Ok(RawValue::U32(rounded as u32))
                        }
                    }
                    NumericType::F32 => Ok(RawValue::F32(raw_counts_f as f32)),
                    NumericType::F64 => Ok(RawValue::F64(raw_counts_f)),
                };
                match raw_res {
                    Ok(raw_val) => match desc.decode(raw_val) {
                        Ok(qty) => {
                            enc_obj.insert("status".to_string(), c_str("DECODED"));
                            enc_obj.insert("decoded_value".to_string(), c_f64(qty.value())?);
                            enc_obj
                                .insert("decoded_bits".to_string(), c_str(format!("0x{:016x}", qty.value().to_bits())));
                            enc_obj.insert("unit".to_string(), c_str(qty.unit().as_str()));
                            enc_obj.insert("numeric".to_string(), c_str(nt.as_str()));
                            enc_obj.insert("error_code".to_string(), CValue::Null);
                        }
                        Err(e) => {
                            enc_obj.insert("status".to_string(), c_str("REFUSED"));
                            enc_obj.insert("error_code".to_string(), c_str(e.code()));
                            enc_obj.insert("error_message".to_string(), c_str(e.to_string()));
                        }
                    },
                    Err(msg) => {
                        enc_obj.insert("status".to_string(), c_str("REFUSED"));
                        enc_obj.insert("error_code".to_string(), c_str("raw_out_of_range"));
                        enc_obj.insert("error_message".to_string(), c_str(msg));
                    }
                }
            }
            Err(e) => {
                enc_obj.insert("status".to_string(), c_str("REFUSED"));
                enc_obj.insert("error_code".to_string(), c_str(e.code()));
                enc_obj.insert("error_message".to_string(), c_str(e.to_string()));
            }
        },
        (Err(e), _) | (_, Err(e)) => {
            enc_obj.insert("status".to_string(), c_str("REFUSED"));
            enc_obj.insert("error_code".to_string(), c_str(e.code()));
            enc_obj.insert("error_message".to_string(), c_str(e.to_string()));
        }
    }

    // 2. Runtime Support Table + Capability Negotiation (`fid-hal-idl::negotiate`)
    let mut caps_map: BTreeMap<String, BTreeMap<u32, MajorSupport>> = BTreeMap::new();
    let mut dev_majors = BTreeMap::new();
    dev_majors.insert(
        1,
        MajorSupport {
            highest_minor: 2,
            features: ["calibration_ref", "health_fsm", "thermal_comp"].into_iter().map(String::from).collect(),
            deprecated: false,
        },
    );
    caps_map.insert("Device".to_string(), dev_majors);

    let mut scan_majors = BTreeMap::new();
    scan_majors.insert(
        1,
        MajorSupport {
            highest_minor: 0,
            features: ["columnar_batch"].into_iter().map(String::from).collect(),
            deprecated: true,
        },
    );
    scan_majors.insert(
        2,
        MajorSupport {
            highest_minor: 1,
            features: ["columnar_batch", "pose_sync", "hdr_laser"].into_iter().map(String::from).collect(),
            deprecated: false,
        },
    );
    caps_map.insert("LineScan".to_string(), scan_majors);

    let mut env_majors = BTreeMap::new();
    env_majors.insert(
        1,
        MajorSupport {
            highest_minor: 0,
            features: ["part_temp", "scale_temp"].into_iter().map(String::from).collect(),
            deprecated: false,
        },
    );
    caps_map.insert("Environment".to_string(), env_majors);

    let support = RuntimeSupport::new(caps_map).map_err(|e| LabError::new("hal_support_error", e.to_string()))?;

    let driver_id =
        DriverId::parse("mm.cmm.bridge-sim").map_err(|e| LabError::new("driver_id_error", e.to_string()))?;
    let device =
        DeviceInstance::new("MetrologyMaven", "OpenBridge-7107", Some("SN-2026-0042"), Some("fw-1.4.2"), driver_id);
    let conf_digest = Digest::from_bytes([0x5a; 32]);

    let (title, offers, inject_cycle): (&str, Vec<CapabilityOffer>, bool) = match scenario {
        "cmm_full_session" => (
            "Bridge CMM + Laser Line Scanner Full Session (Device@1 + LineScan@2 + Environment@1)",
            vec![
                CapabilityOffer {
                    name: "Device".to_string(),
                    versions: VersionRange::new(1, 0, 2).ok_or_else(|| LabError::new("range_err", "dev"))?,
                    features: vec!["calibration_ref".to_string(), "health_fsm".to_string()],
                    limits: BTreeMap::new(),
                },
                CapabilityOffer {
                    name: "LineScan".to_string(),
                    versions: VersionRange::new(2, 0, 3).ok_or_else(|| LabError::new("range_err", "ls"))?,
                    features: vec!["columnar_batch".to_string(), "pose_sync".to_string()],
                    limits: BTreeMap::from([(
                        "max_rate".to_string(),
                        HalQty::new(1000.0, SiUnit::One).map_err(|e| LabError::new("qty_err", e.to_string()))?,
                    )]),
                },
                CapabilityOffer {
                    name: "Environment".to_string(),
                    versions: VersionRange::new(1, 0, 2).ok_or_else(|| LabError::new("range_err", "env"))?,
                    features: vec!["part_temp".to_string(), "scale_temp".to_string()],
                    limits: BTreeMap::new(),
                },
            ],
            false,
        ),
        "deprecated_major_compat" => (
            "Backward-Compatible Legacy Scanner (Superseded LineScan@1 + Unknown Vendor Feature Ignored)",
            vec![
                CapabilityOffer {
                    name: "Device".to_string(),
                    versions: VersionRange::new(1, 0, 2).ok_or_else(|| LabError::new("range_err", "dev"))?,
                    features: vec!["calibration_ref".to_string(), "vendor_extra_led".to_string()],
                    limits: BTreeMap::new(),
                },
                CapabilityOffer {
                    name: "LineScan".to_string(),
                    versions: VersionRange::new(1, 0, 2).ok_or_else(|| LabError::new("range_err", "ls"))?,
                    features: vec!["columnar_batch".to_string()],
                    limits: BTreeMap::new(),
                },
            ],
            false,
        ),
        "refusal_no_device_base" => (
            "Fail-Closed Refusal: Incompatible Device@3 Major (Session Refused as UNSUPPORTED)",
            vec![CapabilityOffer {
                name: "Device".to_string(),
                versions: VersionRange::new(3, 0, 4).ok_or_else(|| LabError::new("range_err", "dev"))?,
                features: vec![],
                limits: BTreeMap::new(),
            }],
            false,
        ),
        "refusal_frame_cycle" => (
            "Fail-Closed Refusal: Cyclic Sensor Kinematic FrameGraph Detected",
            vec![CapabilityOffer {
                name: "Device".to_string(),
                versions: VersionRange::new(1, 0, 2).ok_or_else(|| LabError::new("range_err", "dev"))?,
                features: vec!["health_fsm".to_string()],
                limits: BTreeMap::new(),
            }],
            true,
        ),
        other => {
            return Err(LabError::new(
                "invalid_preset",
                format!("unknown hal_encode scenario `{other}` (use cmm_full_session, deprecated_major_compat, refusal_no_device_base, or refusal_frame_cycle)"),
            ));
        }
    };

    let decl = CapabilityDeclaration {
        driver_version: "1.4.2".to_string(),
        device,
        capabilities: offers,
        time_sources: vec![TimeSource::DeviceClock, TimeSource::HostReceive],
        tested_firmware: FirmwareRange { lowest: DeviceText::new("fw-1.0.0"), highest: DeviceText::new("fw-1.9.9") },
        conformance_report: conf_digest,
    };

    let mut neg_obj = BTreeMap::new();
    match negotiate(&support, &decl) {
        Ok(res) => {
            neg_obj.insert("status".to_string(), c_str("NEGOTIATED"));
            neg_obj.insert("error_code".to_string(), CValue::Null);
            let mut cap_rows = Vec::new();
            for (cname, outcome) in &res.per_capability {
                let mut m = BTreeMap::new();
                m.insert("capability".to_string(), c_str(cname));
                match outcome {
                    Outcome::Negotiated(n) => {
                        m.insert("status".to_string(), c_str("negotiated"));
                        m.insert("version".to_string(), c_str(format!("{}.{}", n.major, n.minor)));
                        m.insert("deprecated".to_string(), c_bool(n.deprecated));
                        m.insert("features".to_string(), CValue::Arr(n.features.iter().map(c_str).collect()));
                    }
                    Outcome::Unsupported(reason) => {
                        m.insert("status".to_string(), c_str("UNSUPPORTED"));
                        m.insert("reason".to_string(), c_str(reason.as_str()));
                        m.insert("deprecated".to_string(), c_bool(false));
                        m.insert("features".to_string(), CValue::Arr(Vec::new()));
                    }
                }
                cap_rows.push(CValue::Obj(m));
            }
            let ignored: Vec<CValue> =
                res.ignored_features.iter().map(|ig| c_str(format!("{}.{}", ig.capability, ig.feature))).collect();
            neg_obj.insert("capabilities".to_string(), CValue::Arr(cap_rows));
            neg_obj.insert("ignored_features".to_string(), CValue::Arr(ignored));
        }
        Err(e) => {
            neg_obj.insert("status".to_string(), c_str("REFUSED"));
            neg_obj.insert("error_code".to_string(), c_str(e.code()));
            neg_obj.insert("error_message".to_string(), c_str(e.to_string()));
            neg_obj.insert("capabilities".to_string(), CValue::Arr(Vec::new()));
            neg_obj.insert("ignored_features".to_string(), CValue::Arr(Vec::new()));
        }
    }

    // 3. Kinematic FrameGraph validation (`fid-hal-idl::FrameGraph::validate`)
    let sess_ns = Uuid::parse("6ba7b810-9dad-11d1-80b4-00c04fd430c8").map_err(|_| LabError::new("uuid_error", "ns"))?;
    let f_base = HalFrameId::derive(&sess_ns, "machine_base");
    let f_mount = HalFrameId::derive(&sess_ns, "probe_mount");
    let f_sensor = HalFrameId::derive(&sess_ns, "stylus_sensor");
    let mut edges = vec![
        HalFrameEdge {
            parent: f_base,
            child: f_mount,
            transform: "cmm.xyz_axes".to_string(),
            time_varying: true,
            pose: Some("stream.axes".to_string()),
        },
        HalFrameEdge {
            parent: f_mount,
            child: f_sensor,
            transform: "probe.cal_offset".to_string(),
            time_varying: false,
            pose: None,
        },
    ];
    if inject_cycle {
        edges.push(HalFrameEdge {
            parent: f_sensor,
            child: f_base,
            transform: "illegal.loop_back".to_string(),
            time_varying: false,
            pose: None,
        });
    }
    let fgraph = HalFrameGraph {
        frames: vec![
            HalFrame { id: f_base, kind: HalFrameKind::Machine },
            HalFrame { id: f_mount, kind: HalFrameKind::Mount },
            HalFrame { id: f_sensor, kind: HalFrameKind::Sensor },
        ],
        edges,
    };
    let mut fg_obj = BTreeMap::new();
    fg_obj.insert("frame_count".to_string(), c_usize(fgraph.frames.len())?);
    fg_obj.insert("edge_count".to_string(), c_usize(fgraph.edges.len())?);
    match fgraph.validate() {
        Ok(()) => {
            fg_obj.insert("valid".to_string(), c_bool(true));
            fg_obj.insert("error_code".to_string(), CValue::Null);
            fg_obj.insert("error_message".to_string(), CValue::Null);
        }
        Err(e) => {
            fg_obj.insert("valid".to_string(), c_bool(false));
            fg_obj.insert("error_code".to_string(), c_str(e.code()));
            fg_obj.insert("error_message".to_string(), c_str(e.to_string()));
        }
    }

    // 4. Device Health FSM transition check (`fid-hal-idl::base::health`)
    let parse_health = |s: &str| -> Result<HealthState, LabError> {
        let up = s.to_ascii_uppercase();
        HealthState::parse(&up).ok_or_else(|| {
            LabError::new(
                "invalid_param",
                format!("unknown health state `{s}` (use OFFLINE, CONNECTING, INITIALIZING, WARMING_UP, READY, BUSY, FAULT, SAFETY_STOPPED, MAINTENANCE, or INTERRUPTED)"),
            )
        })
    };
    let actor = match actor_str.to_ascii_lowercase().as_str() {
        "device" => Actor::Device,
        "runtime" => Actor::Runtime,
        other => {
            return Err(LabError::new(
                "invalid_param",
                format!("unknown health_actor `{other}` (use Device or Runtime)"),
            ));
        }
    };
    let h_from = parse_health(health_from_str)?;
    let h_to = parse_health(health_to_str)?;
    let mut health_obj = BTreeMap::new();
    health_obj.insert("from".to_string(), c_str(h_from.as_str()));
    health_obj.insert("to".to_string(), c_str(h_to.as_str()));
    health_obj.insert("actor".to_string(), c_str(actor.as_str()));
    health_obj.insert("acquisition_allowed_at_target".to_string(), c_bool(acquisition_allowed_default(h_to)));
    match check_health_transition(h_from, h_to, actor) {
        Ok(()) => {
            health_obj.insert("transition_allowed".to_string(), c_bool(true));
            health_obj.insert("error_code".to_string(), CValue::Null);
            health_obj.insert("error_message".to_string(), CValue::Null);
        }
        Err(e) => {
            health_obj.insert("transition_allowed".to_string(), c_bool(false));
            health_obj.insert("error_code".to_string(), c_str(e.code()));
            health_obj.insert("error_message".to_string(), c_str(e.to_string()));
        }
    }

    let overall_ok = enc_obj.get("status") == Some(&CValue::Str("DECODED".to_string()))
        && neg_obj.get("status") == Some(&CValue::Str("NEGOTIATED".to_string()))
        && fg_obj.get("valid") == Some(&CValue::Bool(true));

    let mut out = BTreeMap::new();
    out.insert("title".to_string(), c_str(title));
    out.insert("scenario".to_string(), c_str(scenario));
    out.insert("verdict".to_string(), c_str(if overall_ok { "SESSION_READY" } else { "REFUSED" }));
    out.insert("encoding".to_string(), CValue::Obj(enc_obj));
    out.insert("negotiation".to_string(), CValue::Obj(neg_obj));
    out.insert("frame_graph".to_string(), CValue::Obj(fg_obj));
    out.insert("health_fsm".to_string(), CValue::Obj(health_obj));
    Ok(CValue::Obj(out))
}
