//! Multi-format bounded geometry ingest (STL, OBJ, PLY, LAS, E57) plus built-in
//! deterministic aerospace inspection assembly (`D-070`, zero `unsafe`, bounded reads).

#![forbid(unsafe_code)]

use crate::error::DesktopError;
use fid_canon::digest_bytes;
use fid_geo_frame::LengthUnit;
use fid_geo_types::{FrameRef, Mesh};
use fid_io_e57::cvec::{CvecOptions, CvecReader, FieldColumn};
use fid_io_e57::xml::{read_section, Pose as E57Pose};
use fid_io_e57::{LogicalReader, ReaderOptions as E57Options};
use fid_io_las::quant::{Axis as LasAxis, QuantPlan};
use fid_io_las::{read_slice as read_las_slice, ReaderOptions as LasOptions};
use fid_io_mesh::builder::BuiltGeometry;
use fid_io_mesh::obj::read_obj_bytes;
use fid_io_mesh::ply::read_ply_bytes;
use fid_io_mesh::stl::read_stl_bytes;
use fid_io_reg::prov::to_metres;
use fid_io_reg::{Budget, LimitRequest, Principal};
use fid_types::Digest;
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
            GeometryFormat::DemoAssembly => "demo-aerospace-bracket",
        }
    }

    /// Detect format from file extension or magic bytes.
    pub fn detect(path: &Path, bytes: &[u8]) -> Option<Self> {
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

/// Loads geometry from disk by detecting STL, OBJ, PLY, LAS, or E57.
pub fn import_geometry_file(path: &Path, unit: LengthUnit) -> Result<ImportedGeometry, DesktopError> {
    let bytes = read_regular_bounded(path, MAX_IMPORT_BYTES)?;
    let label = path.file_name().and_then(|s| s.to_str()).unwrap_or("geometry").to_string();
    import_geometry_bytes(&label, path, &bytes, unit)
}

/// Decodes STL, OBJ, PLY, LAS, or E57 bytes into canonical metres (`ImportedGeometry`).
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
            "unsupported geometry format for '{}' (supported: .stl, .obj, .ply, .las, .e57)",
            path_hint.display()
        ))
    })?;
    let input_digest = sha256_digest(bytes);
    let mut budget = Budget::new(Principal::Human, &LimitRequest::default())
        .map_err(|e| DesktopError::Import(format!("budget init failed: {e}")))?;
    let frame = FrameRef::from_bytes([0u8; 16]);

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
            match res.geometry {
                BuiltGeometry::Mesh(bm) => extract_mesh(&bm.mesh),
                BuiltGeometry::PointSet(bp) => {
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
            }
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
                        if let Some(ci) = i_invalid {
                            if batch.fields.get(ci).and_then(|c| col_i64(c, r)).unwrap_or(0) != 0 {
                                continue;
                            }
                        }
                        if let (Some(x), Some(y), Some(z)) = (
                            batch.fields.get(cx).and_then(|c| col_f64(c, r)),
                            batch.fields.get(cy).and_then(|c| col_f64(c, r)),
                            batch.fields.get(cz).and_then(|c| col_f64(c, r)),
                        ) {
                            if x.is_finite() && y.is_finite() && z.is_finite() {
                                let p_local = [x, y, z];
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
            }
            (pts, Vec::new())
        }
        GeometryFormat::DemoAssembly => return Ok(demo_aerospace_bracket()),
    };

    if points_m.is_empty() && triangles_m.is_empty() {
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
        bbox_min,
        bbox_max,
    }
}
