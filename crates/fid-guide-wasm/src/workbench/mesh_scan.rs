//! Wave 2 3D Scan & Mesh Workbench operations backed by pure-Rust kernel crates:
//! - `workbench.mesh_inspect`: STL/OBJ ingestion + `fid-scan-mesh::quality::mesh_quality`
//! - `workbench.section_slice`: `fid-scan-sect` (Single / Parallel / Radial) + KNP-1 triangle cuts + DXF/CSV
//! - `workbench.edge_analyze`: `fid-geo-cad` + `fid-scan-edge` (`projected_silhouette` vs `tangency_break` D-028)
//! - `workbench.cloud_mesh`: `fid-scan-poly::reconstruct_in_memory` (PREP -> Delaunay FAN -> STITCH) + STL/OBJ

use std::collections::BTreeMap;
use std::fmt::Write as _;

use fid_canon::{digest_bytes, CValue};
use fid_geo_cad::{
    Body, BodyBuilder, CurveDef, CurveParams, Frame, Label, Sense, SurfaceDef, SurfaceParams, TopologyId,
};
use fid_geo_frame::FrameId;
use fid_geo_types::{AttributeSet, FrameRef, PointBuffer, PointCloud};
use fid_num::f as num_f;
use fid_scan_edge::est::silh::SLAB_HALF_WIDTH_M;
use fid_scan_edge::est::tang::{PERSISTENCE, TANGENCY_BREAK, THETA_RAD};
use fid_scan_edge::extract::{extract_edge, ActualView, HitStatus, MethodParams};
use fid_scan_edge::nominal::{stations, NominalEdge};
use fid_scan_edge::PROJECTED_SILHOUETTE;
use fid_scan_mesh::quality::{mesh_quality, DEFAULT_DEGENERATE_AREA};
use fid_scan_poly::{reconstruct_in_memory, PrepParams, ReconParams};
use fid_scan_sect::{
    digest as section_digest, expand as expand_section, NoElements, Parallel, ParallelSpan, Plane, Radial, RadialSpan,
    SectionDef, SectionKind,
};

use crate::json_helpers::{
    c_bool, c_f64, c_str, c_u64, c_usize, opt_bool, opt_f64, opt_str, parse_points2d, parse_points3d,
};
use crate::workbench::mesh_io::{
    builtin_mesh, parse_mesh_base64, parse_mesh_bytes, to_ascii_stl_mm, to_dxf_r12_mm, to_obj_mm, ParsedMesh,
};
use crate::workbench::unit_scale_m;
use crate::LabError;

const MAX_SECTION_PLANES: u32 = 24;
const MAX_EDGE_PROFILE_PTS: usize = 300;
const MAX_CLOUD_MESH_PTS: usize = 900;
const MAX_WIRE_EDGES: usize = 2400;

type ProfileSample2d = ([f64; 2], [f64; 2]);
type SynthCloud = (String, Vec<[f64; 3]>, Vec<[f64; 3]>, f64, f64);

fn d0_sin(x: f64) -> Result<f64, LabError> {
    num_f::sin(x).map_err(|e| LabError::new("num_error", e.to_string()))
}

fn d0_cos(x: f64) -> Result<f64, LabError> {
    num_f::cos(x).map_err(|e| LabError::new("num_error", e.to_string()))
}

fn d0_sqrt(x: f64) -> Result<f64, LabError> {
    num_f::sqrt(x).map_err(|e| LabError::new("num_error", e.to_string()))
}

fn vec3_norm(v: [f64; 3]) -> Result<f64, LabError> {
    d0_sqrt(v[0] * v[0] + v[1] * v[1] + v[2] * v[2])
}

fn vec3_unit(v: [f64; 3]) -> Result<[f64; 3], LabError> {
    let l = vec3_norm(v)?;
    if l <= 1e-15 {
        return Err(LabError::new("invalid_param", "zero-length direction vector"));
    }
    Ok([v[0] / l, v[1] / l, v[2] / l])
}

fn vec3_dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2]
}

fn vec3_cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn load_mesh_from_params(params: &BTreeMap<String, CValue>, default_preset: &str) -> Result<ParsedMesh, LabError> {
    let unit = opt_str(params, "unit")?.unwrap_or("mm");
    let title = opt_str(params, "file_name")?.unwrap_or("Uploaded Mesh");
    if title.len() > 128 {
        return Err(LabError::new("param_out_of_range", "`file_name` exceeds 128 bytes"));
    }
    if let Some(b64) = opt_str(params, "mesh_base64")? {
        if !b64.trim().is_empty() {
            return parse_mesh_base64(b64, unit, title);
        }
    }
    if let Some(txt) = opt_str(params, "mesh_text")? {
        if !txt.trim().is_empty() {
            return parse_mesh_bytes(txt.as_bytes(), unit, title);
        }
    }
    let preset = opt_str(params, "preset")?.unwrap_or(default_preset);
    builtin_mesh(preset)
}

fn pts_mm_cvalue(verts_m: &[[f64; 3]]) -> Result<CValue, LabError> {
    let mut arr = Vec::with_capacity(verts_m.len());
    for v in verts_m {
        arr.push(CValue::Arr(vec![c_f64(v[0] * 1e3)?, c_f64(v[1] * 1e3)?, c_f64(v[2] * 1e3)?]));
    }
    Ok(CValue::Arr(arr))
}

fn edges_cvalue(edges: &[[u64; 2]]) -> Result<CValue, LabError> {
    let mut arr = Vec::with_capacity(edges.len());
    for e in edges {
        arr.push(CValue::Arr(vec![c_u64(e[0])?, c_u64(e[1])?]));
    }
    Ok(CValue::Arr(arr))
}

// ============================================================================
// 1. workbench.mesh_inspect
// ============================================================================

/// Parses an STL/OBJ mesh (or preset), runs `fid-scan-mesh::quality::mesh_quality`,
/// computes exact surface area, signed volume, Euler characteristic, and classifies
/// boundary / non-manifold edges for 3D highlighting.
pub fn mesh_inspect(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let parsed = load_mesh_from_params(params, "stepped_housing")?;
    let frame = FrameRef::from_bytes([0x4d; 16]);
    let geo_mesh = parsed.to_geo_mesh(frame)?;
    let deg_area = opt_f64(params, "degenerate_area_m2")?.unwrap_or(DEFAULT_DEGENERATE_AREA);
    let report = mesh_quality(&geo_mesh, deg_area).map_err(|e| LabError::new(e.code(), e.to_string()))?;
    let qual_json = report.canonical_json().map_err(|e| LabError::new(e.code(), e.to_string()))?;
    let qual_digest = digest_bytes(&qual_json).to_string();

    let (lo, hi) = parsed.bounds_m();
    let (area_m2, signed_vol_m3) = parsed.area_and_signed_volume()?;
    let (wire_edges, boundary_edges, nonmanifold_edges) = parsed.classify_edges(MAX_WIRE_EDGES);

    let watertight = report.edges > 0
        && report.components > 0
        && report.triangles > report.degenerate
        && report.boundary_edges == 0
        && report.nonmanifold_edges == 0
        && report.nonmanifold_vertices == 0;
    let euler_chi: Option<i64> = if report.edges > 0 && report.components > 0 {
        Some((report.vertices as i64) - (report.edges as i64) + (report.triangles as i64))
    } else {
        None
    };
    let rad_to_deg = 180.0 / core::f64::consts::PI;

    let mut qa = BTreeMap::new();
    qa.insert("triangles".to_string(), c_u64(report.triangles)?);
    qa.insert("vertices".to_string(), c_u64(report.vertices)?);
    qa.insert("edges".to_string(), c_u64(report.edges)?);
    qa.insert("boundary_edges".to_string(), c_u64(report.boundary_edges)?);
    qa.insert("boundary_loops".to_string(), c_u64(report.boundary_loops)?);
    qa.insert("nonmanifold_edges".to_string(), c_u64(report.nonmanifold_edges)?);
    qa.insert("nonmanifold_vertices".to_string(), c_u64(report.nonmanifold_vertices)?);
    qa.insert("components".to_string(), c_u64(report.components)?);
    qa.insert("degenerate".to_string(), c_u64(report.degenerate)?);
    qa.insert(
        "euler_characteristic".to_string(),
        match euler_chi {
            Some(chi) => c_f64(chi as f64)?,
            None => CValue::Null,
        },
    );
    qa.insert("watertight".to_string(), c_bool(watertight));
    qa.insert(
        "min_angle_deg".to_string(),
        match report.min_angle.min {
            Some(r) => c_f64(r * rad_to_deg)?,
            None => CValue::Null,
        },
    );
    qa.insert(
        "p5_angle_deg".to_string(),
        match report.min_angle.p5 {
            Some(r) => c_f64(r * rad_to_deg)?,
            None => CValue::Null,
        },
    );
    qa.insert(
        "median_angle_deg".to_string(),
        match report.min_angle.median {
            Some(r) => c_f64(r * rad_to_deg)?,
            None => CValue::Null,
        },
    );

    let mut out = BTreeMap::new();
    out.insert("title".to_string(), c_str(&parsed.title));
    out.insert("format".to_string(), c_str(parsed.format));
    out.insert("quality".to_string(), CValue::Obj(qa));
    out.insert("quality_digest".to_string(), c_str(qual_digest));
    out.insert("quality_canonical_json".to_string(), c_str(String::from_utf8_lossy(&qual_json).into_owned()));
    out.insert("surface_area_mm2".to_string(), c_f64(area_m2 * 1e6)?);
    out.insert("signed_volume_mm3".to_string(), c_f64(signed_vol_m3 * 1e9)?);
    out.insert(
        "bbox_min_mm".to_string(),
        CValue::Arr(vec![c_f64(lo[0] * 1e3)?, c_f64(lo[1] * 1e3)?, c_f64(lo[2] * 1e3)?]),
    );
    out.insert(
        "bbox_max_mm".to_string(),
        CValue::Arr(vec![c_f64(hi[0] * 1e3)?, c_f64(hi[1] * 1e3)?, c_f64(hi[2] * 1e3)?]),
    );
    out.insert(
        "extent_mm".to_string(),
        CValue::Arr(vec![c_f64((hi[0] - lo[0]) * 1e3)?, c_f64((hi[1] - lo[1]) * 1e3)?, c_f64((hi[2] - lo[2]) * 1e3)?]),
    );

    // Geometry preview for 3D OrbitCanvas (cap defect arrays to keep payload responsive).
    let mut geom = BTreeMap::new();
    geom.insert("verts_mm".to_string(), pts_mm_cvalue(&parsed.verts_m)?);
    geom.insert("edges".to_string(), edges_cvalue(&wire_edges)?);
    geom.insert("boundary_edges".to_string(), edges_cvalue(&boundary_edges[..boundary_edges.len().min(600)])?);
    geom.insert("nonmanifold_edges".to_string(), edges_cvalue(&nonmanifold_edges[..nonmanifold_edges.len().min(600)])?);
    out.insert("geometry".to_string(), CValue::Obj(geom));

    if opt_bool(params, "include_stl", false)? && parsed.tris.len() <= 2000 {
        out.insert("ascii_stl".to_string(), c_str(to_ascii_stl_mm("inspected_mesh", &parsed.verts_m, &parsed.tris)?));
    }

    Ok(CValue::Obj(out))
}

// ============================================================================
// 2. workbench.section_slice
// ============================================================================

/// Builds a `fid-scan-sect::SectionDef` (Single, Parallel, or Radial), expands exact cutting
/// planes via `fid-scan-sect::expand`, intersects every triangle of the mesh deterministically,
/// and returns 2D contours, 3D cut segments, perimeter/bbox stats, and ASCII DXF R12 + CSV.
pub fn section_slice(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let parsed = load_mesh_from_params(params, "stepped_housing")?;
    let (lo, hi) = parsed.bounds_m();
    let mid = [0.5 * (lo[0] + hi[0]), 0.5 * (lo[1] + hi[1]), 0.5 * (lo[2] + hi[2])];
    let mode = opt_str(params, "mode")?.unwrap_or("parallel");
    let axis = opt_str(params, "axis")?.unwrap_or("y");
    let normal = match axis {
        "x" => [1.0, 0.0, 0.0],
        "y" => [0.0, 1.0, 0.0],
        "z" => [0.0, 0.0, 1.0],
        other => {
            return Err(LabError::new("invalid_param", format!("unknown section axis `{other}` (use x, y, or z)")));
        }
    };
    let axis_idx = match axis {
        "x" => 0usize,
        "y" => 1usize,
        _ => 2usize,
    };

    let def = match mode {
        "single" => {
            let offset_mm = opt_f64(params, "offset_mm")?.unwrap_or(mid[axis_idx] * 1e3);
            let mut pt = mid;
            pt[axis_idx] = offset_mm * 1e-3;
            let p = Plane::new(pt, normal).map_err(|e| LabError::new(e.code(), e.to_string()))?;
            SectionDef::new(FrameId::WORLD, SectionKind::Single(p))
                .map_err(|e| LabError::new(e.code(), e.to_string()))?
        }
        "parallel" => {
            let count_f = opt_f64(params, "count")?.unwrap_or(5.0);
            let count = count_f.round() as i64;
            if !(1..=i64::from(MAX_SECTION_PLANES)).contains(&count) {
                return Err(LabError::new("invalid_param", format!("`count` must be in 1..={MAX_SECTION_PLANES}")));
            }
            let count_u = count as u32;
            let span_m = (hi[axis_idx] - lo[axis_idx]).max(1e-3);
            let default_spacing_mm = if count_u > 1 { (span_m * 0.80 / f64::from(count_u - 1)) * 1e3 } else { 5.0 };
            let spacing_mm = opt_f64(params, "spacing_mm")?.unwrap_or(default_spacing_mm);
            if spacing_mm <= 0.0 || spacing_mm > 500.0 {
                return Err(LabError::new("invalid_param", "`spacing_mm` must be in (0, 500]"));
            }
            let total_span_m = f64::from(count_u.saturating_sub(1)) * spacing_mm * 1e-3;
            let default_start_mm = (mid[axis_idx] - 0.5 * total_span_m) * 1e3;
            let start_mm = opt_f64(params, "start_mm")?.unwrap_or(default_start_mm);
            let mut pt = mid;
            pt[axis_idx] = start_mm * 1e-3;
            let base = Plane::new(pt, normal).map_err(|e| LabError::new(e.code(), e.to_string()))?;
            let par = Parallel::new(base, spacing_mm * 1e-3, ParallelSpan::Count(count_u))
                .map_err(|e| LabError::new(e.code(), e.to_string()))?;
            SectionDef::new(FrameId::WORLD, SectionKind::Parallel(par))
                .map_err(|e| LabError::new(e.code(), e.to_string()))?
        }
        "radial" => {
            let count_f = opt_f64(params, "count")?.unwrap_or(6.0);
            let count = count_f.round() as i64;
            if !(2..=i64::from(MAX_SECTION_PLANES)).contains(&count) {
                return Err(LabError::new(
                    "invalid_param",
                    format!("radial `count` must be in 2..={MAX_SECTION_PLANES}"),
                ));
            }
            let count_u = count as u32;
            let step_deg = opt_f64(params, "step_deg")?.unwrap_or(180.0 / f64::from(count_u));
            if step_deg <= 0.5 || step_deg * f64::from(count_u - 1) >= 359.5 {
                return Err(LabError::new("invalid_param", "radial `step_deg` must span less than 360 degrees"));
            }
            let ref_dir = match axis {
                "x" => [0.0, 1.0, 0.0],
                "y" => [0.0, 0.0, 1.0],
                _ => [1.0, 0.0, 0.0],
            };
            let rad = Radial::new(
                mid,
                normal,
                ref_dir,
                step_deg * (core::f64::consts::PI / 180.0),
                RadialSpan::Count(count_u),
            )
            .map_err(|e| LabError::new(e.code(), e.to_string()))?;
            SectionDef::new(FrameId::WORLD, SectionKind::Radial(rad))
                .map_err(|e| LabError::new(e.code(), e.to_string()))?
        }
        other => {
            return Err(LabError::new(
                "invalid_param",
                format!("unknown section mode `{other}` (use single, parallel, or radial)"),
            ));
        }
    };

    let planes = expand_section(&def, &NoElements).map_err(|e| LabError::new(e.code(), e.to_string()))?;
    let def_digest = section_digest(&def).to_string();

    let mut dxf_input: Vec<(usize, Vec<[[f64; 2]; 2]>)> = Vec::with_capacity(planes.len());
    let mut plane_records = Vec::with_capacity(planes.len());
    let mut csv = String::from("plane_index,seg_index,u0_mm,v0_mm,u1_mm,v1_mm,x0_mm,y0_mm,z0_mm,x1_mm,y1_mm,z1_mm\n");
    let mut total_segments = 0usize;

    for (pi, plane) in planes.iter().enumerate() {
        let p0 = plane.point();
        let n = plane.normal();
        // Deterministic orthonormal in-plane basis (u_axis, v_axis) right-handed with n.
        let ref_v = if n[2].abs() < 0.9 { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] };
        let u_axis = vec3_unit(vec3_cross(ref_v, n))?;
        let v_axis = vec3_unit(vec3_cross(n, u_axis))?;

        let segs_3d = slice_mesh_with_plane(&parsed, p0, n)?;
        let mut segs_2d_mm = Vec::with_capacity(segs_3d.len());
        let mut segs_3d_cval = Vec::with_capacity(segs_3d.len());
        let mut segs_2d_cval = Vec::with_capacity(segs_3d.len());
        let mut perim_mm = 0.0_f64;

        for (si, &[a, b]) in segs_3d.iter().enumerate() {
            let da = [a[0] - p0[0], a[1] - p0[1], a[2] - p0[2]];
            let db = [b[0] - p0[0], b[1] - p0[1], b[2] - p0[2]];
            let u0 = vec3_dot(da, u_axis) * 1e3;
            let v0 = vec3_dot(da, v_axis) * 1e3;
            let u1 = vec3_dot(db, u_axis) * 1e3;
            let v1 = vec3_dot(db, v_axis) * 1e3;
            let du = u1 - u0;
            let dv = v1 - v0;
            perim_mm += d0_sqrt(du * du + dv * dv)?;
            segs_2d_mm.push([[u0, v0], [u1, v1]]);
            segs_2d_cval.push(CValue::Arr(vec![
                CValue::Arr(vec![c_f64(u0)?, c_f64(v0)?]),
                CValue::Arr(vec![c_f64(u1)?, c_f64(v1)?]),
            ]));
            segs_3d_cval.push(CValue::Arr(vec![
                CValue::Arr(vec![c_f64(a[0] * 1e3)?, c_f64(a[1] * 1e3)?, c_f64(a[2] * 1e3)?]),
                CValue::Arr(vec![c_f64(b[0] * 1e3)?, c_f64(b[1] * 1e3)?, c_f64(b[2] * 1e3)?]),
            ]));
            let _ = writeln!(
                csv,
                "{pi},{si},{u0:.4},{v0:.4},{u1:.4},{v1:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4}",
                a[0] * 1e3,
                a[1] * 1e3,
                a[2] * 1e3,
                b[0] * 1e3,
                b[1] * 1e3,
                b[2] * 1e3
            );
        }
        total_segments += segs_3d.len();
        dxf_input.push((pi, segs_2d_mm));

        let mut po = BTreeMap::new();
        po.insert("index".to_string(), c_usize(pi)?);
        po.insert(
            "point_mm".to_string(),
            CValue::Arr(vec![c_f64(p0[0] * 1e3)?, c_f64(p0[1] * 1e3)?, c_f64(p0[2] * 1e3)?]),
        );
        po.insert("normal".to_string(), CValue::Arr(vec![c_f64(n[0])?, c_f64(n[1])?, c_f64(n[2])?]));
        po.insert("segment_count".to_string(), c_usize(segs_3d.len())?);
        po.insert("perimeter_mm".to_string(), c_f64(perim_mm)?);
        po.insert("segments_2d_mm".to_string(), CValue::Arr(segs_2d_cval));
        po.insert("segments_3d_mm".to_string(), CValue::Arr(segs_3d_cval));
        plane_records.push(CValue::Obj(po));
    }

    let dxf = to_dxf_r12_mm(&dxf_input);
    let (wire_edges, _, _) = parsed.classify_edges(MAX_WIRE_EDGES);

    let mut geom = BTreeMap::new();
    geom.insert("verts_mm".to_string(), pts_mm_cvalue(&parsed.verts_m)?);
    geom.insert("edges".to_string(), edges_cvalue(&wire_edges)?);

    let mut out = BTreeMap::new();
    out.insert("title".to_string(), c_str(&parsed.title));
    out.insert("mode".to_string(), c_str(mode));
    out.insert("axis".to_string(), c_str(axis));
    out.insert("section_def_digest".to_string(), c_str(def_digest));
    out.insert("plane_count".to_string(), c_usize(planes.len())?);
    out.insert("total_segments".to_string(), c_usize(total_segments)?);
    out.insert("planes".to_string(), CValue::Arr(plane_records));
    out.insert("geometry".to_string(), CValue::Obj(geom));
    out.insert("dxf_r12".to_string(), c_str(dxf));
    out.insert("csv".to_string(), c_str(csv));
    Ok(CValue::Obj(out))
}

fn slice_mesh_with_plane(mesh: &ParsedMesh, p0: [f64; 3], n: [f64; 3]) -> Result<Vec<[[f64; 3]; 2]>, LabError> {
    let eps = 1e-12_f64;
    let mut segs = Vec::new();
    let mut seen: std::collections::BTreeSet<([i64; 3], [i64; 3])> = std::collections::BTreeSet::new();
    for t in &mesh.tris {
        let (Ok(ia), Ok(ib), Ok(ic)) = (usize::try_from(t[0]), usize::try_from(t[1]), usize::try_from(t[2])) else {
            return Err(LabError::new("mesh_error", "invalid triangle index"));
        };
        let (Some(&a), Some(&b), Some(&c)) = (mesh.verts_m.get(ia), mesh.verts_m.get(ib), mesh.verts_m.get(ic)) else {
            return Err(LabError::new("mesh_error", "invalid triangle index"));
        };
        let pts = [a, b, c];
        let d = [
            vec3_dot([a[0] - p0[0], a[1] - p0[1], a[2] - p0[2]], n),
            vec3_dot([b[0] - p0[0], b[1] - p0[1], b[2] - p0[2]], n),
            vec3_dot([c[0] - p0[0], c[1] - p0[1], c[2] - p0[2]], n),
        ];
        // Skip coplanar triangles so boundary segments come strictly from crossing faces.
        if d[0].abs() <= eps && d[1].abs() <= eps && d[2].abs() <= eps {
            continue;
        }
        let mut hits: Vec<[f64; 3]> = Vec::with_capacity(3);
        for (i, j) in [(0usize, 1usize), (1, 2), (2, 0)] {
            let di = d[i];
            let dj = d[j];
            if di.abs() <= eps {
                push_unique_pt(&mut hits, pts[i], 1e-9);
            } else if (di > eps && dj < -eps) || (di < -eps && dj > eps) {
                let lam = di.abs() / (di.abs() + dj.abs());
                let q = [
                    pts[i][0] + lam * (pts[j][0] - pts[i][0]),
                    pts[i][1] + lam * (pts[j][1] - pts[i][1]),
                    pts[i][2] + lam * (pts[j][2] - pts[i][2]),
                ];
                push_unique_pt(&mut hits, q, 1e-9);
            }
        }
        if hits.len() == 2 {
            // Canonical undirected segment key (1 nm quantization) eliminates duplicate emissions
            // when a cutting plane passes directly through a shared mesh edge between two triangles.
            let k0 = [
                (hits[0][0] * 1e9).round() as i64,
                (hits[0][1] * 1e9).round() as i64,
                (hits[0][2] * 1e9).round() as i64,
            ];
            let k1 = [
                (hits[1][0] * 1e9).round() as i64,
                (hits[1][1] * 1e9).round() as i64,
                (hits[1][2] * 1e9).round() as i64,
            ];
            if k0 != k1 {
                let key = if k0 < k1 { (k0, k1) } else { (k1, k0) };
                if seen.insert(key) {
                    segs.push([hits[0], hits[1]]);
                }
            }
        }
    }
    Ok(segs)
}

fn push_unique_pt(hits: &mut Vec<[f64; 3]>, p: [f64; 3], tol: f64) {
    for &h in hits.iter() {
        let dx = h[0] - p[0];
        let dy = h[1] - p[1];
        let dz = h[2] - p[2];
        if dx * dx + dy * dy + dz * dz <= tol * tol {
            return;
        }
    }
    hits.push(p);
}

// ============================================================================
// 3. workbench.edge_analyze (D-028: Projected Silhouette vs Tangency Break)
// ============================================================================

/// Builds a nominal sheet-metal trim edge on `z = 0`, `x = 0`, running along `+y` (`fid-geo-cad`),
/// extracts exact nominal stations via `fid-scan-edge::nominal::stations`, and runs BOTH
/// `projected_silhouette` (D-028 option C) and `tangency_break` (D-028 option A) on a realistic
/// scanned trim edge profile (`rounded_fillet`, `chamfer_45`, `machined_burr`, `sharp_trim`, or
/// user-pasted 2D `(x, z)` profile points in mm).
pub fn edge_analyze(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let profile_kind = opt_str(params, "profile")?.unwrap_or("machined_burr");
    let radius_mm = opt_f64(params, "radius_mm")?.unwrap_or(0.45);
    let burr_mm = opt_f64(params, "burr_mm")?.unwrap_or(0.18);
    let theta_deg = opt_f64(params, "theta_deg")?.unwrap_or(30.0);
    let persistence_f = opt_f64(params, "persistence")?.unwrap_or(2.0);
    let edge_tol_mm = opt_f64(params, "edge_tol_mm")?.unwrap_or(0.25);

    if !(0.05..=2.5).contains(&radius_mm) {
        return Err(LabError::new("param_out_of_range", "`radius_mm` must be in [0.05, 2.5]"));
    }
    if !(0.0..=1.5).contains(&burr_mm) {
        return Err(LabError::new("param_out_of_range", "`burr_mm` must be in [0.0, 1.5]"));
    }
    if !(2.0..=85.0).contains(&theta_deg) {
        return Err(LabError::new("param_out_of_range", "`theta_deg` must be in [2, 85]"));
    }
    let persistence = persistence_f.round() as i64;
    if !(1..=8).contains(&persistence) {
        return Err(LabError::new("param_out_of_range", "`persistence` must be in 1..=8"));
    }
    if !(0.01..=5.0).contains(&edge_tol_mm) {
        return Err(LabError::new("param_out_of_range", "`edge_tol_mm` must be in [0.01, 5.0]"));
    }

    // Build nominal B-rep rectangular sheet in z = 0, x in [-3 mm, 0], y in [0, 4 mm]; edge e2 at x = 0.
    let body = build_sheet_edge_body(-3e-3, 0.0, 4e-3)?;
    let nom_edge = NominalEdge::CadEdges {
        face: TopologyId::Imported(Label::new("top").ok_or_else(|| LabError::new("cad_error", "invalid face label"))?),
        edges: vec![TopologyId::Imported(
            Label::new("e2").ok_or_else(|| LabError::new("cad_error", "invalid edge label"))?,
        )],
    };
    let nom_stations = stations(&nom_edge, 1e-3, &body).map_err(|e| LabError::new(e.code(), e.to_string()))?;
    let st_slice = nom_stations.stations();

    // Generate or ingest 2D (x, z) profile curve in metres + unit normals (nx, nz), replicated across the 5 stations.
    let profile_2d: Vec<([f64; 2], [f64; 2])> = if params.contains_key("profile_points") {
        let unit = opt_str(params, "unit")?.unwrap_or("mm");
        let scale = unit_scale_m(unit)?;
        let raw = parse_points2d(params, "profile_points", MAX_EDGE_PROFILE_PTS)?;
        if raw.len() < 8 {
            return Err(LabError::new("too_few_points", "custom `profile_points` requires at least 8 (x, z) points"));
        }
        let mut pts_m: Vec<[f64; 2]> = raw.into_iter().map(|p| [p[0] * scale, p[1] * scale]).collect();
        // Keep user order along the profile curve and estimate outward normals via central finite differences.
        estimate_profile_normals(&mut pts_m)?
    } else {
        synth_edge_profile(profile_kind, radius_mm * 1e-3, burr_mm * 1e-3)?
    };

    // Build oriented 3D PointCloud covering all stations (with slight deterministic station variation).
    let mut pts_3d = Vec::with_capacity(st_slice.len() * profile_2d.len());
    let mut nx_col = Vec::with_capacity(st_slice.len() * profile_2d.len());
    let mut ny_col = Vec::with_capacity(st_slice.len() * profile_2d.len());
    let mut nz_col = Vec::with_capacity(st_slice.len() * profile_2d.len());
    for (si, st) in st_slice.iter().enumerate() {
        let y = st.point()[1];
        let drift_m = ((si as f64) - 2.0) * 6e-6;
        for &([x, z], [nx, nz]) in &profile_2d {
            pts_3d.push([x + drift_m, y, z]);
            nx_col.push(nx);
            ny_col.push(0.0);
            nz_col.push(nz);
        }
    }
    let frame = FrameRef::from_bytes([0x45; 16]);
    let buf = PointBuffer::from_points(&pts_3d);
    let attrs = AttributeSet { normal: Some([nx_col, ny_col, nz_col]), ..AttributeSet::default() };
    let cloud = PointCloud::new(frame, buf, attrs).map_err(|e| LabError::new("cloud_error", e.to_string()))?;
    let view = ActualView::Cloud(&cloud);

    let search_m = 4.0e-3;
    let slab_w = 0.25e-3;
    let silh_params = MethodParams::new(search_m)
        .and_then(|p| p.with_param(SLAB_HALF_WIDTH_M, slab_w))
        .map_err(|e| LabError::new(e.code(), e.to_string()))?;
    let tang_params = MethodParams::new(search_m)
        .and_then(|p| p.with_param(SLAB_HALF_WIDTH_M, slab_w))
        .and_then(|p| p.with_param(THETA_RAD, theta_deg * (core::f64::consts::PI / 180.0)))
        .and_then(|p| p.with_param(PERSISTENCE, persistence as f64))
        .map_err(|e| LabError::new(e.code(), e.to_string()))?;

    let silh_hits = extract_edge(&view, st_slice, PROJECTED_SILHOUETTE, &silh_params)
        .map_err(|e| LabError::new(e.code(), e.to_string()))?;
    let tang_hits = extract_edge(&view, st_slice, TANGENCY_BREAK, &tang_params)
        .map_err(|e| LabError::new(e.code(), e.to_string()))?;

    let mut station_rows = Vec::with_capacity(st_slice.len());
    let mut silh_xs_mm = Vec::new();
    let mut tang_xs_mm = Vec::new();
    for (idx, st) in st_slice.iter().enumerate() {
        let sh = &silh_hits[idx];
        let th = &tang_hits[idx];
        let mut row = BTreeMap::new();
        row.insert("station".to_string(), c_usize(idx)?);
        row.insert("y_mm".to_string(), c_f64(st.point()[1] * 1e3)?);
        row.insert("silhouette_status".to_string(), c_str(sh.status().as_str()));
        row.insert("tangency_status".to_string(), c_str(th.status().as_str()));
        if let Some(p) = sh.point() {
            silh_xs_mm.push(p[0] * 1e3);
            row.insert("silhouette_x_mm".to_string(), c_f64(p[0] * 1e3)?);
            row.insert("silhouette_z_mm".to_string(), c_f64(p[2] * 1e3)?);
        }
        if let Some(p) = th.point() {
            tang_xs_mm.push(p[0] * 1e3);
            row.insert("tangency_x_mm".to_string(), c_f64(p[0] * 1e3)?);
            row.insert("tangency_z_mm".to_string(), c_f64(p[2] * 1e3)?);
        }
        if let (Some(sp), Some(tp)) = (sh.point(), th.point()) {
            row.insert("method_gap_mm".to_string(), c_f64((sp[0] - tp[0]) * 1e3)?);
        }
        station_rows.push(CValue::Obj(row));
    }

    let mean_silh_mm = mean_opt(&silh_xs_mm);
    let mean_tang_mm = mean_opt(&tang_xs_mm);
    let gap_mm = match (mean_silh_mm, mean_tang_mm) {
        (Some(s), Some(t)) => Some(s - t),
        _ => None,
    };

    // Representative station-2 cross section (x_mm, z_mm, normal_angle_deg) for interactive 2D SVG.
    let mut prof_cval = Vec::with_capacity(profile_2d.len());
    for &([x, z], [nx, nz]) in &profile_2d {
        let ang_rad = num_f::atan2(nx.abs(), nz).map_err(|e| LabError::new("num_error", e.to_string()))?;
        let ang_deg = ang_rad * (180.0 / core::f64::consts::PI);
        prof_cval.push(CValue::Arr(vec![c_f64(x * 1e3)?, c_f64(z * 1e3)?, c_f64(ang_deg)?]));
    }

    let silh_conforms = mean_silh_mm.map(|v| v.abs() <= edge_tol_mm);
    let tang_conforms = mean_tang_mm.map(|v| v.abs() <= edge_tol_mm);

    let mut out = BTreeMap::new();
    out.insert("profile".to_string(), c_str(profile_kind));
    out.insert("station_count".to_string(), c_usize(st_slice.len())?);
    out.insert("theta_deg".to_string(), c_f64(theta_deg)?);
    out.insert("persistence".to_string(), c_u64(persistence as u64)?);
    out.insert("edge_tol_mm".to_string(), c_f64(edge_tol_mm)?);
    out.insert("mean_silhouette_x_mm".to_string(), opt_f64_cval(mean_silh_mm)?);
    out.insert("mean_tangency_x_mm".to_string(), opt_f64_cval(mean_tang_mm)?);
    out.insert("method_gap_mm".to_string(), opt_f64_cval(gap_mm)?);
    out.insert(
        "silhouette_valid_count".to_string(),
        c_usize(silh_hits.iter().filter(|h| h.status() == HitStatus::Valid).count())?,
    );
    out.insert(
        "tangency_valid_count".to_string(),
        c_usize(tang_hits.iter().filter(|h| h.status() == HitStatus::Valid).count())?,
    );
    out.insert(
        "silhouette_conforms".to_string(),
        match silh_conforms {
            Some(b) => c_bool(b),
            None => CValue::Null,
        },
    );
    out.insert(
        "tangency_conforms".to_string(),
        match tang_conforms {
            Some(b) => c_bool(b),
            None => CValue::Null,
        },
    );
    out.insert("stations".to_string(), CValue::Arr(station_rows));
    out.insert("profile_2d_mm".to_string(), CValue::Arr(prof_cval));
    Ok(CValue::Obj(out))
}

fn opt_f64_cval(v: Option<f64>) -> Result<CValue, LabError> {
    match v {
        Some(x) => c_f64(x),
        None => Ok(CValue::Null),
    }
}

fn mean_opt(xs: &[f64]) -> Option<f64> {
    if xs.is_empty() {
        None
    } else {
        Some(xs.iter().sum::<f64>() / (xs.len() as f64))
    }
}

fn build_sheet_edge_body(x0: f64, y0: f64, y1: f64) -> Result<Body, LabError> {
    let mut b = BodyBuilder::new([9; 16]);
    let v1 = b.add_vertex([x0, y0, 0.0], Some("v1"));
    let v2 = b.add_vertex([0.0, y0, 0.0], Some("v2"));
    let v3 = b.add_vertex([0.0, y1, 0.0], Some("v3"));
    let v4 = b.add_vertex([x0, y1, 0.0], Some("v4"));
    let add_line = |bb: &mut BodyBuilder,
                    name: &str,
                    sv: usize,
                    ev: usize,
                    origin: [f64; 3],
                    dir: [f64; 3],
                    len: f64|
     -> Result<(), LabError> {
        let frame = Frame { origin, axis: [0.0, 0.0, 1.0], ref_dir: dir };
        let curve =
            CurveDef::analytic(CurveParams::Line { frame }).map_err(|e| LabError::new("cad_error", e.to_string()))?;
        bb.add_edge(Some(curve), sv, ev, [0.0, len], Some(name));
        Ok(())
    };
    add_line(&mut b, "e1", v1, v2, [x0, y0, 0.0], [1.0, 0.0, 0.0], -x0)?;
    add_line(&mut b, "e2", v2, v3, [0.0, y0, 0.0], [0.0, 1.0, 0.0], y1 - y0)?;
    add_line(&mut b, "e3", v3, v4, [0.0, y1, 0.0], [-1.0, 0.0, 0.0], -x0)?;
    add_line(&mut b, "e4", v4, v1, [x0, y1, 0.0], [0.0, -1.0, 0.0], y1 - y0)?;
    let cs: Vec<usize> = (0..4).map(|e| b.add_coedge(e, Sense::Same, None, None)).collect();
    let l = b.add_loop(cs, true, Some("l1"));
    let frame = Frame { origin: [0.0; 3], axis: [0.0, 0.0, 1.0], ref_dir: [1.0, 0.0, 0.0] };
    let surf =
        SurfaceDef::analytic(SurfaceParams::Plane { frame }).map_err(|e| LabError::new("cad_error", e.to_string()))?;
    let f = b.add_face(surf, Sense::Same, vec![l], Some("top"));
    b.add_shell(vec![f], false);
    b.build().map_err(|e| LabError::new("cad_error", e.to_string()))
}

fn synth_edge_profile(kind: &str, r_m: f64, burr_m: f64) -> Result<Vec<ProfileSample2d>, LabError> {
    let mut pts: Vec<ProfileSample2d> = Vec::with_capacity(80);
    match kind {
        "rounded_fillet" => {
            // Flat top from x = -2.5 mm to x = -r_m, then quarter-circle arc of radius r_m to x = 0, then vertical wall down.
            for i in 0..24 {
                let x = -2.5e-3 + (i as f64) * ((2.5e-3 - r_m) / 24.0);
                pts.push(([x, 0.0], [0.0, 1.0]));
            }
            for i in 0..=24 {
                let a = (i as f64) * (core::f64::consts::FRAC_PI_2 / 24.0);
                let sa = d0_sin(a)?;
                let ca = d0_cos(a)?;
                pts.push(([-r_m + r_m * sa, -r_m + r_m * ca], [sa, ca]));
            }
            for i in 1..=12 {
                let z = -r_m - (i as f64) * (1.0e-3 / 12.0);
                pts.push(([0.0, z], [1.0, 0.0]));
            }
        }
        "chamfer_45" => {
            // Flat top to x = -r_m, then 45-degree bevel down to (0, -r_m), then vertical wall down.
            let inv_s2 = 1.0 / d0_sqrt(2.0)?;
            for i in 0..24 {
                let x = -2.5e-3 + (i as f64) * ((2.5e-3 - r_m) / 24.0);
                pts.push(([x, 0.0], [0.0, 1.0]));
            }
            for i in 1..=20 {
                let t = (i as f64) / 20.0;
                pts.push(([-r_m * (1.0 - t), -r_m * t], [inv_s2, inv_s2]));
            }
            for i in 1..=12 {
                let z = -r_m - (i as f64) * (1.0e-3 / 12.0);
                pts.push(([0.0, z], [1.0, 0.0]));
            }
        }
        "machined_burr" => {
            // Flat top to x = -0.35 mm, rounded edge break with protruding stamped/milled burr +burr_m beyond x = 0!
            let b_start = -0.35e-3;
            for i in 0..22 {
                let x = -2.5e-3 + (i as f64) * ((2.5e-3 + b_start) / 22.0);
                pts.push(([x, 0.0], [0.0, 1.0]));
            }
            // Curved burr tip rolling outward to x = +burr_m, z = +0.4*burr_m, then dropping to x = 0 wall.
            let mut raw = Vec::with_capacity(28);
            for i in 0..=14 {
                let t = (i as f64) / 14.0;
                let a = t * core::f64::consts::PI;
                let x = b_start + t * (-b_start + burr_m);
                let z = 0.55 * burr_m * d0_sin(a)?;
                raw.push([x, z]);
            }
            for i in 1..=12 {
                let t = (i as f64) / 12.0;
                let x = burr_m * (1.0 - t);
                let z = -t * 0.45e-3;
                raw.push([x, z]);
            }
            for i in 1..=10 {
                let z = -0.45e-3 - (i as f64) * (0.8e-3 / 10.0);
                raw.push([0.0, z]);
            }
            let est = estimate_profile_normals(&mut raw)?;
            pts.extend(est);
        }
        "sharp_trim" => {
            // Crisp sheared edge with tiny 0.04 mm roll-over near x = 0.
            let rr = 0.04e-3;
            for i in 0..26 {
                let x = -2.5e-3 + (i as f64) * ((2.5e-3 - rr) / 26.0);
                pts.push(([x, 0.0], [0.0, 1.0]));
            }
            for i in 0..=12 {
                let a = (i as f64) * (core::f64::consts::FRAC_PI_2 / 12.0);
                let sa = d0_sin(a)?;
                let ca = d0_cos(a)?;
                pts.push(([-rr + rr * sa, -rr + rr * ca], [sa, ca]));
            }
            for i in 1..=12 {
                let z = -rr - (i as f64) * (1.0e-3 / 12.0);
                pts.push(([0.0, z], [1.0, 0.0]));
            }
        }
        other => {
            return Err(LabError::new(
                "invalid_preset",
                format!(
                    "unknown edge profile `{other}` (use rounded_fillet, chamfer_45, machined_burr, or sharp_trim)"
                ),
            ));
        }
    }
    Ok(pts)
}

fn estimate_profile_normals(pts: &mut [[f64; 2]]) -> Result<Vec<ProfileSample2d>, LabError> {
    let n = pts.len();
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let p_prev = pts[i.saturating_sub(1)];
        let p_next = pts[(i + 1).min(n - 1)];
        let tx = p_next[0] - p_prev[0];
        let tz = p_next[1] - p_prev[1];
        // Outward normal for left-to-right (top -> wall) curve: rotate tangent (+tx, +tz) CCW by 90 deg -> (-tz, +tx).
        let len = d0_sqrt(tx * tx + tz * tz)?;
        let (nx, nz) = if len > 1e-15 { (-tz / len, tx / len) } else { (0.0, 1.0) };
        out.push((pts[i], [nx, nz]));
    }
    Ok(out)
}

// ============================================================================
// 4. workbench.cloud_mesh (fid-scan-poly::reconstruct_in_memory)
// ============================================================================

/// Triangulates a 3D point cloud into a stitched surface mesh via `fid-scan-poly::reconstruct_in_memory`
/// (`PREP` -> tangent-plane Delaunay `FAN` -> `STITCH`), runs `fid-scan-mesh::quality::mesh_quality`,
/// and exports deterministic ASCII STL & Wavefront OBJ.
pub fn cloud_mesh(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let preset = opt_str(params, "preset")?.unwrap_or("curved_dome");
    let smoothing = opt_bool(params, "smoothing", true)?;
    let sharp_edges = opt_bool(params, "sharp_edges", false)?;

    let (title, pts_m, normals, default_h_mm, default_g_mm): SynthCloud = if params.contains_key("points") {
        let unit = opt_str(params, "unit")?.unwrap_or("mm");
        let scale = unit_scale_m(unit)?;
        let raw = parse_points3d(params, "points", MAX_CLOUD_MESH_PTS)?;
        if raw.len() < 12 {
            return Err(LabError::new("too_few_points", "custom `points` requires at least 12 3D points"));
        }
        let pts: Vec<[f64; 3]> = raw.into_iter().map(|p| [p[0] * scale, p[1] * scale, p[2] * scale]).collect();
        let norms = estimate_cloud_normals_z_up(&pts)?;
        let spacing_mm = estimate_nn_spacing_mm(&pts)?;
        (
            "Custom Point Cloud".to_string(),
            pts,
            norms,
            (spacing_mm * 0.65).clamp(0.5, 20.0),
            (spacing_mm * 2.4).clamp(2.0, 60.0),
        )
    } else {
        synth_poly_cloud(preset)?
    };

    let h_mm = opt_f64(params, "grid_h_mm")?.unwrap_or(default_h_mm);
    let g_mm = opt_f64(params, "max_gap_mm")?.unwrap_or(default_g_mm);
    if !(0.2..=50.0).contains(&h_mm) {
        return Err(LabError::new("param_out_of_range", "`grid_h_mm` must be in [0.2, 50]"));
    }
    if !(0.5..=150.0).contains(&g_mm) || g_mm < h_mm {
        return Err(LabError::new("param_out_of_range", "`max_gap_mm` must be in [0.5, 150] and >= grid_h_mm"));
    }

    let mut nx_col = Vec::with_capacity(normals.len());
    let mut ny_col = Vec::with_capacity(normals.len());
    let mut nz_col = Vec::with_capacity(normals.len());
    for n in &normals {
        nx_col.push(n[0]);
        ny_col.push(n[1]);
        nz_col.push(n[2]);
    }
    let frame = FrameRef::from_bytes([0x50; 16]);
    let buf = PointBuffer::from_points(&pts_m);
    let attrs = AttributeSet { normal: Some([nx_col, ny_col, nz_col]), ..AttributeSet::default() };
    let cloud = PointCloud::new(frame, buf, attrs).map_err(|e| LabError::new("cloud_error", e.to_string()))?;
    let valid = vec![true; pts_m.len()];

    let mut prep = PrepParams::new(h_mm * 1e-3);
    prep.smoothing = smoothing;
    prep.sharp_edges = sharp_edges;
    prep.threads = 1;
    let recon_params = ReconParams { prep, g: g_mm * 1e-3 };

    let stitched =
        reconstruct_in_memory(&cloud, &valid, &recon_params).map_err(|e| LabError::new(e.code(), e.to_string()))?;
    let qual =
        mesh_quality(&stitched.mesh, DEFAULT_DEGENERATE_AREA).map_err(|e| LabError::new(e.code(), e.to_string()))?;
    let qual_json = qual.canonical_json().map_err(|e| LabError::new(e.code(), e.to_string()))?;
    let qual_digest = digest_bytes(&qual_json).to_string();

    // Extract vertices and triangles from stitched.mesh for 3D OrbitCanvas & STL/OBJ export.
    let v_count = usize::try_from(stitched.mesh.vertex_count()).unwrap_or(0);
    let mut out_verts = Vec::with_capacity(v_count);
    let vbuf = stitched.mesh.vertices();
    for i in 0..v_count {
        out_verts.push([vbuf.x[i], vbuf.y[i], vbuf.z[i]]);
    }
    let out_tris: Vec<[u64; 3]> = stitched.mesh.triangles().collect();
    let parsed_out = ParsedMesh { title: title.clone(), format: "reconstructed", verts_m: out_verts, tris: out_tris };
    let (wire_edges, boundary_edges, nonmanifold_edges) = parsed_out.classify_edges(MAX_WIRE_EDGES);
    let (area_m2, _) = parsed_out.area_and_signed_volume()?;

    let ascii_stl = to_ascii_stl_mm("polygonized_cloud", &parsed_out.verts_m, &parsed_out.tris)?;
    let obj_text = to_obj_mm("polygonized_cloud", &parsed_out.verts_m, &parsed_out.tris);

    let mut rep = BTreeMap::new();
    rep.insert("input_points".to_string(), c_usize(pts_m.len())?);
    rep.insert("output_vertices".to_string(), c_u64(qual.vertices)?);
    rep.insert("output_triangles".to_string(), c_u64(qual.triangles)?);
    rep.insert("kept_three_vote".to_string(), c_u64(stitched.report.kept_three_vote)?);
    rep.insert("kept_two_vote".to_string(), c_u64(stitched.report.kept_two_vote)?);
    rep.insert("candidates".to_string(), c_u64(stitched.report.candidates)?);
    rep.insert("rejected_count".to_string(), c_usize(stitched.report.rejected.len())?);
    rep.insert("unused_vertices".to_string(), c_usize(stitched.report.unused.len())?);
    rep.insert("moved_vertices".to_string(), c_u64(stitched.report.moved_vertices)?);
    rep.insert("nonmanifold_edges".to_string(), c_u64(qual.nonmanifold_edges)?);
    rep.insert("boundary_loops".to_string(), c_u64(qual.boundary_loops)?);
    rep.insert("components".to_string(), c_u64(qual.components)?);
    rep.insert("surface_area_mm2".to_string(), c_f64(area_m2 * 1e6)?);

    let mut geom = BTreeMap::new();
    geom.insert("verts_mm".to_string(), pts_mm_cvalue(&parsed_out.verts_m)?);
    geom.insert("edges".to_string(), edges_cvalue(&wire_edges)?);
    geom.insert("boundary_edges".to_string(), edges_cvalue(&boundary_edges[..boundary_edges.len().min(600)])?);
    geom.insert("nonmanifold_edges".to_string(), edges_cvalue(&nonmanifold_edges[..nonmanifold_edges.len().min(600)])?);

    let mut out = BTreeMap::new();
    out.insert("title".to_string(), c_str(title));
    out.insert("preset".to_string(), c_str(preset));
    out.insert("grid_h_mm".to_string(), c_f64(h_mm)?);
    out.insert("max_gap_mm".to_string(), c_f64(g_mm)?);
    out.insert("smoothing".to_string(), c_bool(smoothing));
    out.insert("sharp_edges".to_string(), c_bool(sharp_edges));
    out.insert("report".to_string(), CValue::Obj(rep));
    out.insert("quality_digest".to_string(), c_str(qual_digest));
    out.insert("geometry".to_string(), CValue::Obj(geom));
    out.insert("ascii_stl".to_string(), c_str(ascii_stl));
    out.insert("obj".to_string(), c_str(obj_text));
    Ok(CValue::Obj(out))
}

fn synth_poly_cloud(preset: &str) -> Result<SynthCloud, LabError> {
    let mut pts = Vec::new();
    let mut norms = Vec::new();
    let (title, h_mm, g_mm) = match preset {
        "curved_dome" => {
            // 13x13 spherical cap / optical reflector dome (60 x 60 mm, +9 mm height, 169 pts).
            for ix in 0..13 {
                for iy in 0..13 {
                    let x = ((ix as f64) - 6.0) * 5.0e-3;
                    let y = ((iy as f64) - 6.0) * 5.0e-3;
                    let r2 = x * x + y * y;
                    let k = 8.0_f64; // curvature factor
                    let z = 0.010 - k * r2 + 0.00012 * d0_sin((ix + iy) as f64)?;
                    let dz_dx = -2.0 * k * x;
                    let dz_dy = -2.0 * k * y;
                    let n = vec3_unit([-dz_dx, -dz_dy, 1.0])?;
                    pts.push([x + 0.030, y + 0.030, z]);
                    norms.push(n);
                }
            }
            ("Optical Reflector Dome (169 scan pts)".to_string(), 3.0, 10.0)
        }
        "machined_saddle" => {
            // 13x13 hyperbolic paraboloid saddle surface (60 x 60 mm, 169 pts).
            for ix in 0..13 {
                for iy in 0..13 {
                    let x = ((ix as f64) - 6.0) * 5.0e-3;
                    let y = ((iy as f64) - 6.0) * 5.0e-3;
                    let c = 10.0_f64;
                    let z = 0.012 + c * (x * x - y * y);
                    let n = vec3_unit([-2.0 * c * x, 2.0 * c * y, 1.0])?;
                    pts.push([x + 0.030, y + 0.030, z]);
                    norms.push(n);
                }
            }
            ("Hyperbolic Saddle Surface (169 scan pts)".to_string(), 3.0, 10.0)
        }
        "wing_panel" => {
            // 15x11 cambered airfoil skin panel with a cutout hole in the middle!
            for ix in 0..15 {
                for iy in 0..11 {
                    let u = (ix as f64) / 14.0;
                    let v = (iy as f64) / 10.0;
                    let x = u * 0.070;
                    let y = v * 0.050;
                    let dx = x - 0.035;
                    let dy = y - 0.025;
                    // Circular inspection cutout of radius 9 mm.
                    if dx * dx + dy * dy < 0.009 * 0.009 {
                        continue;
                    }
                    let z = 0.008 * d0_sin(u * core::f64::consts::PI)? + 0.002 * d0_cos(v * core::f64::consts::PI)?;
                    let dz_dx = 0.008 * (core::f64::consts::PI / 0.070) * d0_cos(u * core::f64::consts::PI)?;
                    let dz_dy = -0.002 * (core::f64::consts::PI / 0.050) * d0_sin(v * core::f64::consts::PI)?;
                    let n = vec3_unit([-dz_dx, -dz_dy, 1.0])?;
                    pts.push([x, y, z + 0.005]);
                    norms.push(n);
                }
            }
            ("Cambered Aero Skin Panel with Cutout".to_string(), 3.0, 11.0)
        }
        other => {
            return Err(LabError::new(
                "invalid_preset",
                format!("unknown cloud preset `{other}` (use curved_dome, machined_saddle, or wing_panel)"),
            ));
        }
    };
    Ok((title, pts, norms, h_mm, g_mm))
}

/// Deterministic K-nearest-neighbour plane normal estimator oriented consistently (+Z hemisphere)
/// for user-pasted raw XYZ clouds that do not carry scanner normals.
fn estimate_cloud_normals_z_up(pts: &[[f64; 3]]) -> Result<Vec<[f64; 3]>, LabError> {
    let n = pts.len();
    let mut norms = Vec::with_capacity(n);
    for i in 0..n {
        let p = pts[i];
        // Collect up to 8 nearest distinct neighbours in deterministic ascending distance/index order.
        let mut dists: Vec<(f64, usize)> = Vec::with_capacity(n);
        for (j, q) in pts.iter().enumerate() {
            if j == i {
                continue;
            }
            let dx = q[0] - p[0];
            let dy = q[1] - p[1];
            let dz = q[2] - p[2];
            dists.push((dx * dx + dy * dy + dz * dz, j));
        }
        dists.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        let k = dists.len().min(8);
        // Compute centroid and 3x3 covariance; accumulate cross products of neighbour pairs oriented +Z.
        let mut acc = [0.0_f64; 3];
        for a in 0..k {
            let va = [pts[dists[a].1][0] - p[0], pts[dists[a].1][1] - p[1], pts[dists[a].1][2] - p[2]];
            for b in (a + 1)..k {
                let vb = [pts[dists[b].1][0] - p[0], pts[dists[b].1][1] - p[1], pts[dists[b].1][2] - p[2]];
                let mut cr = vec3_cross(va, vb);
                if cr[2] < 0.0 {
                    cr = [-cr[0], -cr[1], -cr[2]];
                }
                acc[0] += cr[0];
                acc[1] += cr[1];
                acc[2] += cr[2];
            }
        }
        let len = vec3_norm(acc)?;
        if len > 1e-18 {
            norms.push([acc[0] / len, acc[1] / len, acc[2] / len]);
        } else {
            norms.push([0.0, 0.0, 1.0]);
        }
    }
    Ok(norms)
}

fn estimate_nn_spacing_mm(pts: &[[f64; 3]]) -> Result<f64, LabError> {
    let mut sum = 0.0_f64;
    for (i, p) in pts.iter().enumerate() {
        let mut best = f64::INFINITY;
        for (j, q) in pts.iter().enumerate() {
            if i == j {
                continue;
            }
            let d2 = (q[0] - p[0]) * (q[0] - p[0]) + (q[1] - p[1]) * (q[1] - p[1]) + (q[2] - p[2]) * (q[2] - p[2]);
            if d2 > 1e-18 && d2 < best {
                best = d2;
            }
        }
        if best.is_finite() {
            sum += d0_sqrt(best)?;
        }
    }
    Ok((sum / (pts.len().max(1) as f64)) * 1e3)
}
