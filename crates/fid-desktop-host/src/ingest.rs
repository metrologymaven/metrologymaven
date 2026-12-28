//! Multi-format bounded geometry ingest (STL, OBJ, PLY, LAS, E57, STEP AP242 PMI, glTF/GLB, OFF)
//! plus built-in deterministic aerospace inspection assembly (`D-070`, zero `unsafe`, bounded reads).

#![forbid(unsafe_code)]

use crate::error::DesktopError;
use fid_canon::digest_bytes;
use fid_geo_frame::LengthUnit;
use fid_geo_nurbs::{AnalyticSurface, Curve as _};
use fid_geo_types::{FrameRef, Mesh};
use fid_io_e57::cvec::{CvecOptions, CvecReader, FieldColumn};
use fid_io_e57::xml::{read_section, Pose as E57Pose};
use fid_io_e57::{LogicalReader, ReaderOptions as E57Options};
use fid_io_las::quant::{Axis as LasAxis, QuantPlan};
use fid_io_las::{read_slice as read_las_slice, ReaderOptions as LasOptions};
use fid_io_mesh::builder::{BuiltGeometry, BuiltPointSet};
use fid_io_mesh::gltf::{read_gltf_bytes, GltfReadOptions};
use fid_io_mesh::obj::read_obj_bytes;
use fid_io_mesh::off::read_off_bytes;
use fid_io_mesh::ply::read_ply_bytes;
use fid_io_mesh::stl::read_stl_bytes;
use fid_io_pmi::{read_pmi_with, PmiOptions};
use fid_io_reg::prov::to_metres;
use fid_io_reg::{Budget, LimitRequest, Principal};
use fid_io_step::geom::{CurveRef, GeomMap, GeomOptions, SurfaceRef};
use fid_io_step::{map_geometry, parse_with, resolve_header, HeaderOptions, ParseOptions};
use fid_pmi_plan::{compile_pmi_graph, emit_fid_program, emit_qif3, PmiPlanBundle};
use fid_types::Digest;
use std::f64::consts::{FRAC_PI_2, TAU};
use std::fs::{self, File};
use std::io::{Cursor, Read as _};
use std::path::Path;

fn sha256_digest(bytes: &[u8]) -> Digest {
    Digest::from_bytes(digest_bytes(bytes).0)
}

/// Hard upper bound on a single desktop geometry import file (64 MiB).
pub const MAX_IMPORT_BYTES: usize = 64 * 1024 * 1024;
/// Hard upper bound on points retained in desktop session memory.
pub const MAX_IMPORT_POINTS: usize = 2_000_000;

/// Supported native open metrology geometry formats in `fid-desktop-host`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GeometryFormat {
    Stl,
    Obj,
    Ply,
    Las,
    E57,
    Step,
    Gltf,
    Off,
    DemoAssembly,
}

impl GeometryFormat {
    /// Stable lowercase identifier.
    pub const fn as_str(self) -> &'static str {
        match self {
            GeometryFormat::Stl => "stl",
            GeometryFormat::Obj => "obj",
            GeometryFormat::Ply => "ply",
            GeometryFormat::Las => "las",
            GeometryFormat::E57 => "e57",
            GeometryFormat::Step => "step",
            GeometryFormat::Gltf => "gltf",
            GeometryFormat::Off => "off",
            GeometryFormat::DemoAssembly => "demo-aerospace-bracket",
        }
    }

    /// Detect format from magic bytes first, then file extension.
    pub fn detect(path: &Path, bytes: &[u8]) -> Option<Self> {
        if bytes.starts_with(b"ISO-10303-21;") {
            return Some(GeometryFormat::Step);
        }
        if bytes.starts_with(b"glTF") {
            return Some(GeometryFormat::Gltf);
        }
        if bytes.starts_with(b"ASTM-E57") {
            return Some(GeometryFormat::E57);
        }
        if bytes.starts_with(b"LASF") {
            return Some(GeometryFormat::Las);
        }
        if bytes.starts_with(b"ply\n") || bytes.starts_with(b"ply\r\n") {
            return Some(GeometryFormat::Ply);
        }
        let ext = path.extension().and_then(|s| s.to_str()).map(str::to_ascii_lowercase);
        match ext.as_deref() {
            Some("stl") => Some(GeometryFormat::Stl),
            Some("obj") => Some(GeometryFormat::Obj),
            Some("ply") => Some(GeometryFormat::Ply),
            Some("las") => Some(GeometryFormat::Las),
            Some("e57") => Some(GeometryFormat::E57),
            Some("stp" | "step") => Some(GeometryFormat::Step),
            Some("glb" | "gltf") => Some(GeometryFormat::Gltf),
            Some("off") => Some(GeometryFormat::Off),
            _ => None,
        }
    }
}

/// Deterministic normalized geometry loaded into the desktop workspace (metres).
#[derive(Debug, Clone)]
pub struct ImportedGeometry {
    pub label: String,
    pub format: GeometryFormat,
    /// Input SHA-256 digest (`sha256:...`).
    pub input_digest: Digest,
    /// Measured/vertex points in metres.
    pub points_m: Vec<[f64; 3]>,
    /// Shaded triangle primitives `[p0, p1, p2]` in metres.
    pub triangles_m: Vec<[[f64; 3]; 3]>,
    /// Optional structured datum & bore inspection clouds (present on the demo assembly).
    pub structured: Option<StructuredInspectionCloud>,
    /// Optional compiled AP242 semantic PMI plan, XSD-verified QIF 3.0 XML, and `fid-program` v1.
    pub pmi: Option<PmiPlanBundle>,
    pub bbox_min: [f64; 3],
    pub bbox_max: [f64; 3],
}

/// Datum planes + precision bore hit clouds used for full 3-2-1 + GD&T demonstration.
#[derive(Debug, Clone)]
pub struct StructuredInspectionCloud {
    pub datum_a_pts: Vec<[f64; 3]>,
    pub datum_b_pts: Vec<[f64; 3]>,
    pub datum_c_pts: Vec<[f64; 3]>,
    pub bore_pts: Vec<[f64; 3]>,
    pub nominal_bore_center: [f64; 3],
    pub nominal_bore_radius_m: f64,
    pub position_tol_m: f64,
    pub flatness_tol_m: f64,
    pub diameter_tol_m: f64,
}

/// Reads a regular file (refusing symlinks) up to `max_bytes`.
pub fn read_regular_bounded(path: &Path, max_bytes: usize) -> Result<Vec<u8>, DesktopError> {
    let meta =
        fs::symlink_metadata(path).map_err(|e| DesktopError::Io(format!("cannot stat {}: {e}", path.display())))?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(DesktopError::Io(format!("refusing non-regular or symlink input {}", path.display())));
    }
    if meta.len() > max_bytes as u64 {
        return Err(DesktopError::Io(format!(
            "{} ({} bytes) exceeds {max_bytes}-byte desktop limit",
            path.display(),
            meta.len()
        )));
    }
    let f = File::open(path).map_err(|e| DesktopError::Io(format!("cannot open {}: {e}", path.display())))?;
    let mut out = Vec::with_capacity(usize::try_from(meta.len()).unwrap_or(0).min(max_bytes));
    let mut lim = f.take((max_bytes as u64).saturating_add(1));
    lim.read_to_end(&mut out).map_err(|e| DesktopError::Io(format!("cannot read {}: {e}", path.display())))?;
    if out.len() > max_bytes {
        return Err(DesktopError::Io(format!("{} exceeded {max_bytes}-byte limit", path.display())));
    }
    Ok(out)
}

/// Loads geometry from disk by detecting STL, OBJ, PLY, LAS, E57, STEP, glTF/GLB, or OFF.
pub fn import_geometry_file(path: &Path, unit: LengthUnit) -> Result<ImportedGeometry, DesktopError> {
    let bytes = read_regular_bounded(path, MAX_IMPORT_BYTES)?;
    let label = path.file_name().and_then(|s| s.to_str()).unwrap_or("geometry").to_string();
    import_geometry_bytes(&label, path, &bytes, unit)
}

/// Decodes STL, OBJ, PLY, LAS, E57, STEP (AP242 PMI), glTF/GLB, or OFF bytes into canonical metres.
pub fn import_geometry_bytes(
    label: &str,
    path_hint: &Path,
    bytes: &[u8],
    unit: LengthUnit,
) -> Result<ImportedGeometry, DesktopError> {
    if bytes.len() > MAX_IMPORT_BYTES {
        return Err(DesktopError::Io(format!(
            "input '{label}' ({} bytes) exceeds {MAX_IMPORT_BYTES}-byte desktop limit",
            bytes.len()
        )));
    }
    let fmt = GeometryFormat::detect(path_hint, bytes).ok_or_else(|| {
        DesktopError::Import(format!(
            "unsupported geometry format for '{}' (supported: .stl, .obj, .ply, .las, .e57, .stp/.step, .glb/.gltf, .off)",
            path_hint.display()
        ))
    })?;
    let input_digest = sha256_digest(bytes);
    let mut budget = Budget::new(Principal::Human, &LimitRequest::default())
        .map_err(|e| DesktopError::Import(format!("budget init failed: {e}")))?;
    let frame = FrameRef::from_bytes([0u8; 16]);
    let mut pmi: Option<PmiPlanBundle> = None;

    let (points_m, triangles_m) = match fmt {
        GeometryFormat::Stl => {
            let res = read_stl_bytes(bytes, unit, frame, &mut budget)
                .map_err(|e| DesktopError::Import(format!("STL import failed: {e}")))?;
            extract_mesh(&res.built.mesh)
        }
        GeometryFormat::Obj => {
            let res = read_obj_bytes(bytes, unit, frame, &mut budget)
                .map_err(|e| DesktopError::Import(format!("OBJ import failed: {e}")))?;
            extract_mesh(&res.built.mesh)
        }
        GeometryFormat::Ply => {
            let res = read_ply_bytes(bytes, unit, frame, &mut budget)
                .map_err(|e| DesktopError::Import(format!("PLY import failed: {e}")))?;
            extract_built_geometry(&res.geometry)
        }
        GeometryFormat::Gltf => {
            let opts = if unit == LengthUnit::M {
                GltfReadOptions::default()
            } else {
                GltfReadOptions { unit: Some(unit), override_unit: true }
            };
            let res = read_gltf_bytes(bytes, &opts, frame, &mut budget)
                .map_err(|e| DesktopError::Import(format!("glTF import failed: {e}")))?;
            extract_built_geometry(&res.built)
        }
        GeometryFormat::Off => {
            let res = read_off_bytes(bytes, unit, frame, &mut budget)
                .map_err(|e| DesktopError::Import(format!("OFF import failed: {e}")))?;
            extract_built_geometry(&res.built)
        }
        GeometryFormat::Step => {
            let file = parse_with(bytes, &mut budget, &ParseOptions::default())
                .map_err(|e| DesktopError::Import(format!("STEP Part-21 parse failed: {e}")))?;
            let header = resolve_header(&file, &HeaderOptions::default())
                .map_err(|e| DesktopError::Import(format!("STEP header resolution failed: {e}")))?;
            let geom_map = map_geometry(&file, &header, &GeomOptions::default())
                .map_err(|e| DesktopError::Import(format!("STEP geometry mapping failed: {}", e.code())))?;
            let (pts, tris) = tessellate_step_geom(&geom_map);
            let graph = read_pmi_with(&file, &header, &PmiOptions::default())
                .map_err(|e| DesktopError::Import(format!("AP242 PMI read failed: {e}")))?;
            let plan = compile_pmi_graph(input_digest, &file, &header, &graph)
                .map_err(|e| DesktopError::Import(format!("AP242 PMI compilation failed: {e}")))?;
            let has_pmi = plan.characteristic_count() > 0
                || !plan.datums.is_empty()
                || !plan.drfs.is_empty()
                || !plan.basic_dimensions.is_empty()
                || plan.proposed_context.is_some()
                || !plan.graphic_only_entities.is_empty()
                || !plan.unsupported.is_empty();
            if has_pmi {
                let qif3 = emit_qif3(&plan)
                    .map_err(|e| DesktopError::Import(format!("AP242 QIF 3.0 emission failed: {e}")))?;
                let program = emit_fid_program(&plan)
                    .map_err(|e| DesktopError::Import(format!("AP242 fid-program emission failed: {e}")))?;
                pmi = Some(PmiPlanBundle { plan, qif3, program });
            }
            (pts, tris)
        }
        GeometryFormat::Las => {
            let las = read_las_slice(bytes, LasOptions::default())
                .map_err(|e| DesktopError::Import(format!("LAS import failed: {e}")))?;
            // Fail closed on NaN/Inf/non-positive scales and decode with single rounding (REQ-IO.CLOUD.LAS.QUANT-001).
            let plan = QuantPlan::from_header(&las.header)
                .map_err(|e| DesktopError::Import(format!("LAS quantization header invalid: {e}")))?;
            let n = las.points.xi.len().min(MAX_IMPORT_POINTS);
            let mut pts = Vec::with_capacity(n);
            for i in 0..n {
                let x_raw = plan.decode(LasAxis::X, las.points.xi[i]);
                let y_raw = plan.decode(LasAxis::Y, las.points.yi[i]);
                let z_raw = plan.decode(LasAxis::Z, las.points.zi[i]);
                let x = to_metres(x_raw, unit)
                    .map_err(|e| DesktopError::Import(format!("LAS point {i} X non-finite: {e}")))?;
                let y = to_metres(y_raw, unit)
                    .map_err(|e| DesktopError::Import(format!("LAS point {i} Y non-finite: {e}")))?;
                let z = to_metres(z_raw, unit)
                    .map_err(|e| DesktopError::Import(format!("LAS point {i} Z non-finite: {e}")))?;
                pts.push([x, y, z]);
            }
            (pts, Vec::new())
        }
        GeometryFormat::E57 => {
            let mut reader = LogicalReader::open_with(Cursor::new(bytes), E57Options::default())
                .map_err(|e| DesktopError::Import(format!("E57 physical header failed: {e}")))?;
            let xml = read_section(&mut reader, budget)
                .map_err(|e| DesktopError::Import(format!("E57 XML section failed: {e}")))?;
            let mut pts = Vec::new();
            'scans: for scan in xml.scans() {
                let pose = scan.pose.map(ValidatedPose::try_from_e57).transpose()?;
                let mut cvec = CvecReader::open_scan(&mut reader, scan, CvecOptions::default())
                    .map_err(|e| DesktopError::Import(format!("E57 CVEC open failed: {e}")))?;
                let (mut ix, mut iy, mut iz, mut i_invalid) = (None, None, None, None);
                for (idx, field) in scan.prototype.iter().enumerate() {
                    if field.name.prefix.is_some() {
                        continue;
                    }
                    match field.name.local.as_str() {
                        "cartesianX" => ix = Some(idx),
                        "cartesianY" => iy = Some(idx),
                        "cartesianZ" => iz = Some(idx),
                        "cartesianInvalidState" => i_invalid = Some(idx),
                        _ => {}
                    }
                }
                let (Some(cx), Some(cy), Some(cz)) = (ix, iy, iz) else {
                    continue;
                };
                while let Some(batch) =
                    cvec.next_batch().map_err(|e| DesktopError::Import(format!("E57 batch decode failed: {e}")))?
                {
                    let len = batch.len();
                    for r in 0..len {
                        if pts.len() >= MAX_IMPORT_POINTS {
                            break 'scans;
                        }
                        if i_invalid.and_then(|ci| batch.fields.get(ci)).and_then(|c| col_i64(c, r)).unwrap_or(0) != 0 {
                            continue;
                        }
                        let coords = match (
                            batch.fields.get(cx).and_then(|c| col_f64(c, r)),
                            batch.fields.get(cy).and_then(|c| col_f64(c, r)),
                            batch.fields.get(cz).and_then(|c| col_f64(c, r)),
                        ) {
                            (Some(x), Some(y), Some(z)) if x.is_finite() && y.is_finite() && z.is_finite() => {
                                Some([x, y, z])
                            }
                            _ => None,
                        };
                        if let Some(p_local) = coords {
                            let p_world = match pose {
                                Some(vp) => vp.apply(p_local),
                                None => p_local,
                            };
                            let pm = [
                                to_metres(p_world[0], unit)
                                    .map_err(|e| DesktopError::Import(format!("E57 X non-finite: {e}")))?,
                                to_metres(p_world[1], unit)
                                    .map_err(|e| DesktopError::Import(format!("E57 Y non-finite: {e}")))?,
                                to_metres(p_world[2], unit)
                                    .map_err(|e| DesktopError::Import(format!("E57 Z non-finite: {e}")))?,
                            ];
                            pts.push(pm);
                        }
                    }
                }
            }
            (pts, Vec::new())
        }
        GeometryFormat::DemoAssembly => return Ok(demo_aerospace_bracket()),
    };

    if points_m.is_empty() && triangles_m.is_empty() && pmi.is_none() {
        return Err(DesktopError::Import(format!("input '{label}' contained zero geometry")));
    }
    let (bbox_min, bbox_max) = compute_bbox(&points_m, &triangles_m)?;
    Ok(ImportedGeometry {
        label: label.to_string(),
        format: fmt,
        input_digest,
        points_m,
        triangles_m,
        structured: None,
        pmi,
        bbox_min,
        bbox_max,
    })
}

#[derive(Debug, Clone, Copy)]
struct ValidatedPose {
    q: [f64; 4],
    t: [f64; 3],
}

impl ValidatedPose {
    fn try_from_e57(p: E57Pose) -> Result<Self, DesktopError> {
        if !p.q.iter().all(|v| v.is_finite()) || !p.t.iter().all(|v| v.is_finite()) {
            return Err(DesktopError::Import(
                "E57 scan pose contains non-finite quaternion or translation".to_string(),
            ));
        }
        let norm = p.quaternion_norm();
        if !norm.is_finite() || norm <= 1e-12 {
            return Err(DesktopError::Import("E57 scan pose quaternion has zero norm".to_string()));
        }
        Ok(Self { q: [p.q[0] / norm, p.q[1] / norm, p.q[2] / norm, p.q[3] / norm], t: p.t })
    }

    fn apply(&self, v: [f64; 3]) -> [f64; 3] {
        let [w, qx, qy, qz] = self.q;
        // Standard Hamilton unit quaternion rotation: v' = v + 2 * q_v x (q_v x v + w * v) + t
        let t0 = [qy * v[2] - qz * v[1] + w * v[0], qz * v[0] - qx * v[2] + w * v[1], qx * v[1] - qy * v[0] + w * v[2]];
        let cross = [qy * t0[2] - qz * t0[1], qz * t0[0] - qx * t0[2], qx * t0[1] - qy * t0[0]];
        [v[0] + 2.0 * cross[0] + self.t[0], v[1] + 2.0 * cross[1] + self.t[1], v[2] + 2.0 * cross[2] + self.t[2]]
    }
}

fn col_i64(col: &FieldColumn, row: usize) -> Option<i64> {
    match col {
        FieldColumn::I64(v) => v.get(row).copied(),
        FieldColumn::F64(v) => v.get(row).copied().map(|x| x as i64),
        FieldColumn::F32(v) => v.get(row).copied().map(|x| x as i64),
        FieldColumn::Scaled(s) => s.raw().get(row).copied(),
    }
}

fn col_f64(col: &FieldColumn, row: usize) -> Option<f64> {
    match col {
        FieldColumn::F64(v) => v.get(row).copied(),
        FieldColumn::F32(v) => v.get(row).copied().map(f64::from),
        FieldColumn::I64(v) => v.get(row).copied().map(|n| n as f64),
        FieldColumn::Scaled(s) => s.values().get(row).copied(),
    }
}

fn extract_built_geometry(geom: &BuiltGeometry) -> (Vec<[f64; 3]>, Vec<[[f64; 3]; 3]>) {
    match geom {
        BuiltGeometry::Mesh(bm) => extract_mesh(&bm.mesh),
        BuiltGeometry::PointSet(bp) => extract_point_set(bp),
    }
}

fn extract_point_set(bp: &BuiltPointSet) -> (Vec<[f64; 3]>, Vec<[[f64; 3]; 3]>) {
    let xs = bp.points.x();
    let ys = bp.points.y();
    let zs = bp.points.z();
    let n = xs.len().min(MAX_IMPORT_POINTS);
    let mut pts = Vec::with_capacity(n);
    for i in 0..n {
        pts.push([xs[i], ys[i], zs[i]]);
    }
    (pts, Vec::new())
}

fn extract_mesh(mesh: &Mesh) -> (Vec<[f64; 3]>, Vec<[[f64; 3]; 3]>) {
    let verts = mesh.vertices();
    let xs = &verts.x;
    let ys = &verts.y;
    let zs = &verts.z;
    let n = xs.len().min(MAX_IMPORT_POINTS);
    let mut pts = Vec::with_capacity(n);
    for i in 0..n {
        pts.push([xs[i], ys[i], zs[i]]);
    }
    let tri_n = usize::try_from(mesh.triangle_count()).unwrap_or(0).min(MAX_IMPORT_POINTS);
    let mut tris = Vec::with_capacity(tri_n);
    for [a, b, c] in mesh.triangles().take(tri_n) {
        if let (Some(pa), Some(pb), Some(pc)) = (mesh.vertex(a), mesh.vertex(b), mesh.vertex(c)) {
            tris.push([pa, pb, pc]);
        }
    }
    (pts, tris)
}

const STEP_MIN_HALF_M: f64 = 0.020;
const STEP_MAX_HALF_M: f64 = 1.0e6;

fn half_span_max_from_points(points: &[[f64; 3]]) -> Option<f64> {
    if points.is_empty() {
        return None;
    }
    let mut mn = [f64::INFINITY; 3];
    let mut mx = [f64::NEG_INFINITY; 3];
    for p in points {
        if !p.iter().all(|v| v.is_finite()) {
            continue;
        }
        for k in 0..3 {
            if p[k] < mn[k] {
                mn[k] = p[k];
            }
            if p[k] > mx[k] {
                mx[k] = p[k];
            }
        }
    }
    if mn.iter().chain(&mx).all(|v| v.is_finite()) {
        let half = (0.5 * mx[0] - 0.5 * mn[0]).max(0.5 * mx[1] - 0.5 * mn[1]).max(0.5 * mx[2] - 0.5 * mn[2]);
        half.is_finite().then_some(half)
    } else {
        None
    }
}

fn sample_curve<C: fid_geo_nurbs::Curve>(c: &C, range: (f64, f64), steps: usize, out: &mut Vec<[f64; 3]>) {
    let (lo, hi) = range;
    if !lo.is_finite() || !hi.is_finite() || steps < 2 {
        return;
    }
    let denom = (steps - 1) as f64;
    for i in 0..steps {
        if out.len() >= MAX_IMPORT_POINTS {
            break;
        }
        let a = (i as f64) / denom;
        let t = lo * (1.0 - a) + hi * a;
        if !t.is_finite() {
            continue;
        }
        if let Some(p) = c.eval(t, 0).ok().map(|d| d.p).filter(|p| p.iter().all(|v| v.is_finite())) {
            out.push(p);
        }
    }
}

fn tessellate_surface_grid<S: fid_geo_nurbs::Surface>(
    surf: &S,
    u_range: (f64, f64),
    v_range: (f64, f64),
    nu: usize,
    nv: usize,
    tris: &mut Vec<[[f64; 3]; 3]>,
) {
    let (u0, u1) = u_range;
    let (v0, v1) = v_range;
    if !u0.is_finite() || !u1.is_finite() || !v0.is_finite() || !v1.is_finite() || nu == 0 || nv == 0 {
        return;
    }
    let cols = nv + 1;
    let mut grid = vec![None; (nu + 1) * cols];
    for iu in 0..=nu {
        let au = (iu as f64) / (nu as f64);
        let u = u0 * (1.0 - au) + u1 * au;
        if !u.is_finite() {
            continue;
        }
        for iv in 0..=nv {
            let av = (iv as f64) / (nv as f64);
            let v = v0 * (1.0 - av) + v1 * av;
            if !v.is_finite() {
                continue;
            }
            grid[iu * cols + iv] = surf.eval(u, v, 0).ok().map(|d| d.p).filter(|p| p.iter().all(|c| c.is_finite()));
        }
    }
    for iu in 0..nu {
        for iv in 0..nv {
            if tris.len() >= MAX_IMPORT_POINTS {
                return;
            }
            let p00 = grid[iu * cols + iv];
            let p10 = grid[(iu + 1) * cols + iv];
            let p11 = grid[(iu + 1) * cols + iv + 1];
            let p01 = grid[iu * cols + iv + 1];
            if let (Some(a), Some(b), Some(c), Some(d)) = (p00, p10, p11, p01) {
                tris.push([a, b, c]);
                if tris.len() < MAX_IMPORT_POINTS {
                    tris.push([a, c, d]);
                }
            }
        }
    }
}

fn tessellate_step_geom(geom_map: &GeomMap) -> (Vec<[f64; 3]>, Vec<[[f64; 3]; 3]>) {
    let mut points_m: Vec<[f64; 3]> = Vec::new();
    for p in geom_map.points.values() {
        if points_m.len() >= MAX_IMPORT_POINTS {
            break;
        }
        if p.iter().all(|v| v.is_finite()) {
            points_m.push(*p);
        }
    }

    let prelim_half =
        half_span_max_from_points(&points_m).map_or(STEP_MIN_HALF_M, |h| h.clamp(STEP_MIN_HALF_M, STEP_MAX_HALF_M));
    for curve in geom_map.curves.values() {
        if points_m.len() >= MAX_IMPORT_POINTS {
            break;
        }
        match curve {
            CurveRef::Line { line, .. } => sample_curve(line, (-prelim_half, prelim_half), 8, &mut points_m),
            CurveRef::Circle(c) => sample_curve(c, c.domain(), 24, &mut points_m),
            CurveRef::Ellipse(e) => sample_curve(e, e.domain(), 24, &mut points_m),
            CurveRef::Nurbs(n) | CurveRef::Polyline(n) => sample_curve(n, n.domain(), 16, &mut points_m),
            CurveRef::Trimmed(tc) => {
                for opt_pt in [tc.trim_1.point, tc.trim_2.point] {
                    if points_m.len() >= MAX_IMPORT_POINTS {
                        break;
                    }
                    if let Some(p) = opt_pt.filter(|p| p.iter().all(|v| v.is_finite())) {
                        points_m.push(p);
                    }
                }
            }
            CurveRef::Surface { .. } => {}
        }
    }

    let half_m =
        half_span_max_from_points(&points_m).map_or(STEP_MIN_HALF_M, |h| h.clamp(STEP_MIN_HALF_M, STEP_MAX_HALF_M));
    let mut triangles_m: Vec<[[f64; 3]; 3]> = Vec::new();
    for surface in geom_map.surfaces.values() {
        if triangles_m.len() >= MAX_IMPORT_POINTS {
            break;
        }
        match surface {
            SurfaceRef::Analytic(s) => match s {
                AnalyticSurface::Plane(_) => {
                    tessellate_surface_grid(s, (-half_m, half_m), (-half_m, half_m), 4, 4, &mut triangles_m);
                }
                AnalyticSurface::Cylinder(_) | AnalyticSurface::Cone(_) => {
                    tessellate_surface_grid(s, (0.0, TAU), (-half_m, half_m), 24, 4, &mut triangles_m);
                }
                AnalyticSurface::Sphere(_) => {
                    tessellate_surface_grid(s, (0.0, TAU), (-FRAC_PI_2, FRAC_PI_2), 24, 12, &mut triangles_m);
                }
                AnalyticSurface::Torus(_) => {
                    tessellate_surface_grid(s, (0.0, TAU), (0.0, TAU), 24, 12, &mut triangles_m);
                }
            },
            SurfaceRef::Nurbs(n)
            | SurfaceRef::Extrusion { nurbs: n, .. }
            | SurfaceRef::Revolution { nurbs: n, .. }
            | SurfaceRef::Approximated(n) => {
                let (ur, vr) = n.domain();
                tessellate_surface_grid(n, ur, vr, 12, 12, &mut triangles_m);
            }
        }
    }

    (points_m, triangles_m)
}

fn compute_bbox(points: &[[f64; 3]], tris: &[[[f64; 3]; 3]]) -> Result<([f64; 3], [f64; 3]), DesktopError> {
    let mut mn = [f64::INFINITY; 3];
    let mut mx = [f64::NEG_INFINITY; 3];
    for p in points.iter().copied().chain(tris.iter().flatten().copied()) {
        if !p.iter().all(|v| v.is_finite()) {
            return Err(DesktopError::Import("geometry contains non-finite coordinate".to_string()));
        }
        for k in 0..3 {
            if p[k] < mn[k] {
                mn[k] = p[k];
            }
            if p[k] > mx[k] {
                mx[k] = p[k];
            }
        }
    }
    if !mn.iter().chain(&mx).all(|v| v.is_finite()) {
        return Ok(([0.0; 3], [0.0; 3]));
    }
    Ok((mn, mx))
}

/// Deterministic built-in precision aerospace datum bracket & bore scan assembly (metres).
pub fn demo_aerospace_bracket() -> ImportedGeometry {
    // Stepped bracket block: 80 mm x 60 mm x 20 mm (metres: [0..0.08, 0..0.06, 0..0.02])
    // with a machined Ø24.000 mm bore centered at (0.040, 0.030, z).
    let mut triangles_m: Vec<[[f64; 3]; 3]> = Vec::new();
    let push_quad = |tris: &mut Vec<[[f64; 3]; 3]>, a: [f64; 3], b: [f64; 3], c: [f64; 3], d: [f64; 3]| {
        tris.push([a, b, c]);
        tris.push([a, c, d]);
    };
    let (x0, x1) = (0.0, 0.080);
    let (y0, y1) = (0.0, 0.060);
    let (z0, z1) = (0.0, 0.020);
    // Top, bottom, and 4 side faces of the datum bracket
    push_quad(&mut triangles_m, [x0, y0, z1], [x1, y0, z1], [x1, y1, z1], [x0, y1, z1]);
    push_quad(&mut triangles_m, [x0, y1, z0], [x1, y1, z0], [x1, y0, z0], [x0, y0, z0]);
    push_quad(&mut triangles_m, [x0, y0, z0], [x1, y0, z0], [x1, y0, z1], [x0, y0, z1]);
    push_quad(&mut triangles_m, [x1, y0, z0], [x1, y1, z0], [x1, y1, z1], [x1, y0, z1]);
    push_quad(&mut triangles_m, [x1, y1, z0], [x0, y1, z0], [x0, y1, z1], [x1, y1, z1]);
    push_quad(&mut triangles_m, [x0, y1, z0], [x0, y0, z0], [x0, y0, z1], [x0, y1, z1]);
    // Stepped datum boss on the right side [0.056..0.078, 0.012..0.048, 0.020..0.032]
    let (bx0, bx1, by0, by1, bz0, bz1) = (0.056, 0.078, 0.012, 0.048, 0.020, 0.032);
    push_quad(&mut triangles_m, [bx0, by0, bz1], [bx1, by0, bz1], [bx1, by1, bz1], [bx0, by1, bz1]);
    push_quad(&mut triangles_m, [bx0, by0, bz0], [bx1, by0, bz0], [bx1, by0, bz1], [bx0, by0, bz1]);
    push_quad(&mut triangles_m, [bx1, by0, bz0], [bx1, by1, bz0], [bx1, by1, bz1], [bx1, by0, bz1]);
    push_quad(&mut triangles_m, [bx1, by1, bz0], [bx0, by1, bz0], [bx0, by1, bz1], [bx1, by1, bz1]);
    push_quad(&mut triangles_m, [bx0, by1, bz0], [bx0, by0, bz0], [bx0, by0, bz1], [bx0, by1, bz1]);

    // Deterministic CMM datum A (top Z=0.020), datum B (front Y=0), datum C (left X=0)
    let mut datum_a_pts = Vec::with_capacity(25);
    for ix in 0..5 {
        for iy in 0..5 {
            let x = 0.008 + (ix as f64) * 0.010;
            let y = 0.008 + (iy as f64) * 0.011;
            let flat_err = 1.8e-6 * ((ix as f64 - 2.0) * (iy as f64 - 2.0) / 4.0);
            datum_a_pts.push([x, y, z1 + flat_err]);
        }
    }
    let mut datum_b_pts = Vec::with_capacity(12);
    for ix in 0..6 {
        for iz in 0..2 {
            let x = 0.010 + (ix as f64) * 0.012;
            let z = 0.004 + (iz as f64) * 0.012;
            datum_b_pts.push([x, 0.0 + 0.4e-6 * ((ix % 2) as f64 - 0.5), z]);
        }
    }
    let mut datum_c_pts = Vec::with_capacity(9);
    for iy in 0..3 {
        for iz in 0..3 {
            let y = 0.010 + (iy as f64) * 0.020;
            let z = 0.004 + (iz as f64) * 0.006;
            datum_c_pts.push([0.0 + 0.3e-6 * ((iy % 2) as f64 - 0.5), y, z]);
        }
    }

    // Precision Ø24.000 mm bore centered at (0.040006, 0.030003, z), radius 0.012002 m (within 50 µm pos tol)
    let mut bore_pts = Vec::with_capacity(96);
    let cx = 0.040_006;
    let cy = 0.030_003;
    let r_nom = 0.012_002;
    for ring in 0..4 {
        let z = 0.003 + (ring as f64) * 0.0045;
        for k in 0..24 {
            let theta = (k as f64) * std::f64::consts::TAU / 24.0;
            let lobe = 1.2e-6 * (3.0 * theta).cos() + 0.6e-6 * (2.0 * theta).sin();
            let r = r_nom + lobe;
            bore_pts.push([cx + r * theta.cos(), cy + r * theta.sin(), z]);
        }
    }

    let mut points_m = Vec::with_capacity(datum_a_pts.len() + datum_b_pts.len() + datum_c_pts.len() + bore_pts.len());
    points_m.extend_from_slice(&datum_a_pts);
    points_m.extend_from_slice(&datum_b_pts);
    points_m.extend_from_slice(&datum_c_pts);
    points_m.extend_from_slice(&bore_pts);

    let (bbox_min, bbox_max) = compute_bbox(&points_m, &triangles_m).unwrap_or(([0.0; 3], [0.0; 3]));
    let mut raw_sig = Vec::with_capacity(points_m.len() * 24);
    for p in &points_m {
        for c in p {
            raw_sig.extend_from_slice(&c.to_le_bytes());
        }
    }
    ImportedGeometry {
        label: "MM-BRKT-001 (Demo Aerospace Bracket)".to_string(),
        format: GeometryFormat::DemoAssembly,
        input_digest: sha256_digest(&raw_sig),
        points_m,
        triangles_m,
        structured: Some(StructuredInspectionCloud {
            datum_a_pts,
            datum_b_pts,
            datum_c_pts,
            bore_pts,
            nominal_bore_center: [0.040, 0.030, 0.010],
            nominal_bore_radius_m: 0.012,
            position_tol_m: 0.000_050,
            flatness_tol_m: 0.000_025,
            diameter_tol_m: 0.000_020,
        }),
        pmi: None,
        bbox_min,
        bbox_max,
    }
}
