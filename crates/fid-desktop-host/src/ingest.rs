//! Multi-format bounded geometry ingest (STL, OBJ, PLY, LAS, E57, STEP AP242 PMI, glTF/GLB, OFF,
//! XYZ/ASC/PTS/CSV) plus built-in deterministic aerospace inspection assembly (`D-070`, `D-073`,
//! zero `unsafe`, bounded reads).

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
use std::collections::BTreeMap;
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
    Xyz,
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
            GeometryFormat::Xyz => "xyz",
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
            Some("xyz" | "asc" | "pts" | "csv" | "txt") => Some(GeometryFormat::Xyz),
            _ => None,
        }
    }

    /// Whether the file format carries no mandatory unit metadata and requires explicit unit confirmation.
    /// Per `spec/io/cloud/las/cmd/NODE.md`, LAS files without CRS linear-unit metadata are unit-required.
    pub const fn is_unitless_format(self) -> bool {
        matches!(
            self,
            GeometryFormat::Stl
                | GeometryFormat::Obj
                | GeometryFormat::Ply
                | GeometryFormat::Las
                | GeometryFormat::Off
                | GeometryFormat::Xyz
        )
    }
}

/// Preserved closed/indexed triangle mesh topology in metres (`D0` scan-to-CAD nominal input).
#[derive(Debug, Clone)]
pub struct IndexedMesh {
    pub verts_m: Vec<[f64; 3]>,
    pub tris: Vec<[u64; 3]>,
    /// Count of triangles dropped or collapsed during 1 nm vertex welding (must be 0 for comparison).
    pub collapsed_triangles: usize,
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
    /// Preserved indexed triangle topology (with deterministic 1 nm vertex weld for STL soups).
    pub indexed_mesh: Option<IndexedMesh>,
    /// Explicit unit declared inside the source file header (e.g. `X (mm), Y (mm), Z (mm)`), if any.
    pub declared_unit: Option<LengthUnit>,
    /// Exact unit actually applied when converting source coordinates to SI metres (preserved so
    /// magic-byte-detected files under mismatched extensions never rescale by the wrong unit).
    pub applied_unit: LengthUnit,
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

/// Decodes STL, OBJ, PLY, LAS, E57, STEP (AP242 PMI), glTF/GLB, OFF, or XYZ/ASC/PTS/CSV bytes
/// into canonical metres.
pub fn import_geometry_bytes(
    label: &str,
    path_hint: &Path,
    bytes: &[u8],
    unit: LengthUnit,
) -> Result<ImportedGeometry, DesktopError> {
    import_geometry_bytes_with_explicit_unit(label, path_hint, bytes, Some(unit))
}

/// Decodes geometry bytes with optional caller-supplied unit (`None` uses file-declared unit when
/// present or defaults cleanly to `Mm` for unitless formats and `M` for LAS/E57/glTF). When a file
/// header explicitly declares a unit and `supplied_unit` conflicts with it, fails closed.
pub fn import_geometry_bytes_with_explicit_unit(
    label: &str,
    path_hint: &Path,
    bytes: &[u8],
    supplied_unit: Option<LengthUnit>,
) -> Result<ImportedGeometry, DesktopError> {
    if bytes.len() > MAX_IMPORT_BYTES {
        return Err(DesktopError::Io(format!(
            "input '{label}' ({} bytes) exceeds {MAX_IMPORT_BYTES}-byte desktop limit",
            bytes.len()
        )));
    }
    let fmt = GeometryFormat::detect(path_hint, bytes).ok_or_else(|| {
        DesktopError::Import(format!(
            "unsupported geometry format for '{}' (supported: .stl, .obj, .ply, .las, .e57, .stp/.step, .glb/.gltf, .off, .xyz/.asc/.pts/.csv)",
            path_hint.display()
        ))
    })?;
    let unit = supplied_unit.unwrap_or(match fmt {
        GeometryFormat::Las | GeometryFormat::E57 | GeometryFormat::Gltf => LengthUnit::M,
        _ => LengthUnit::Mm,
    });
    let input_digest = sha256_digest(bytes);
    let mut budget = Budget::new(Principal::Human, &LimitRequest::default())
        .map_err(|e| DesktopError::Import(format!("budget init failed: {e}")))?;
    let frame = FrameRef::from_bytes([0u8; 16]);
    let mut pmi: Option<PmiPlanBundle> = None;
    let mut indexed_mesh: Option<IndexedMesh> = None;
    let mut declared_unit: Option<LengthUnit> = None;
    let mut applied_unit: LengthUnit = unit;

    let (points_m, triangles_m) = match fmt {
        GeometryFormat::Stl => {
            let res = read_stl_bytes(bytes, unit, frame, &mut budget)
                .map_err(|e| DesktopError::Import(format!("STL import failed: {e}")))?;
            let (pts, tris, idx) = extract_mesh_welded(label, &res.built.mesh, true)?;
            indexed_mesh = idx;
            (pts, tris)
        }
        GeometryFormat::Obj => {
            let res = read_obj_bytes(bytes, unit, frame, &mut budget)
                .map_err(|e| DesktopError::Import(format!("OBJ import failed: {e}")))?;
            let (pts, tris, idx) = extract_mesh_welded(label, &res.built.mesh, false)?;
            indexed_mesh = idx;
            (pts, tris)
        }
        GeometryFormat::Ply => {
            let res = read_ply_bytes(bytes, unit, frame, &mut budget)
                .map_err(|e| DesktopError::Import(format!("PLY import failed: {e}")))?;
            let (pts, tris, idx) = extract_built_geometry_indexed(label, &res.geometry)?;
            indexed_mesh = idx;
            (pts, tris)
        }
        GeometryFormat::Gltf => {
            let opts = if unit == LengthUnit::M {
                GltfReadOptions::default()
            } else {
                GltfReadOptions { unit: Some(unit), override_unit: true }
            };
            let res = read_gltf_bytes(bytes, &opts, frame, &mut budget)
                .map_err(|e| DesktopError::Import(format!("glTF import failed: {e}")))?;
            let (pts, tris, idx) = extract_built_geometry_indexed(label, &res.built)?;
            indexed_mesh = idx;
            declared_unit = Some(LengthUnit::M);
            (pts, tris)
        }
        GeometryFormat::Off => {
            let res = read_off_bytes(bytes, unit, frame, &mut budget)
                .map_err(|e| DesktopError::Import(format!("OFF import failed: {e}")))?;
            let (pts, tris, idx) = extract_built_geometry_indexed(label, &res.built)?;
            indexed_mesh = idx;
            (pts, tris)
        }
        GeometryFormat::Xyz => {
            let is_pts_ext =
                path_hint.extension().and_then(|s| s.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("pts"));
            let (pts, hdr_unit) = parse_xyz_csv_bytes(label, bytes, supplied_unit, is_pts_ext)?;
            declared_unit = hdr_unit;
            applied_unit = hdr_unit.or(supplied_unit).unwrap_or(LengthUnit::Mm);
            (pts, Vec::new())
        }
        GeometryFormat::Step => {
            applied_unit = LengthUnit::M;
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
            let n = las.points.xi.len();
            if n > MAX_IMPORT_POINTS {
                return Err(DesktopError::Import(format!(
                    "LAS '{label}' has {n} points, exceeding the {MAX_IMPORT_POINTS}-point desktop limit"
                )));
            }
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
            // Per `spec/io/cloud/las/cmd/NODE.md`, LAS carries no mandatory coordinate unit unless
            // a recognized CRS linear-unit VLR/GeoKey is decoded; keep `declared_unit = None` so
            // comparisons require explicit unit confirmation or `--scan-unit`/`--unit` flags.
            (pts, Vec::new())
        }
        GeometryFormat::E57 => {
            let mut reader = LogicalReader::open_with(Cursor::new(bytes), E57Options::default())
                .map_err(|e| DesktopError::Import(format!("E57 physical header failed: {e}")))?;
            let xml = read_section(&mut reader, budget)
                .map_err(|e| DesktopError::Import(format!("E57 XML section failed: {e}")))?;
            let mut pts = Vec::new();
            for scan in xml.scans() {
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
                        if i_invalid.and_then(|ci| batch.fields.get(ci)).and_then(|c| col_i64(c, r)).unwrap_or(0) != 0 {
                            continue;
                        }
                        if pts.len() >= MAX_IMPORT_POINTS {
                            return Err(DesktopError::Import(format!(
                                "E57 '{label}' exceeds the {MAX_IMPORT_POINTS}-point desktop limit"
                            )));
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
            // ASTM E57 Cartesian coordinates are spec-mandated SI metres.
            declared_unit = Some(LengthUnit::M);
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
        indexed_mesh,
        declared_unit,
        applied_unit,
        structured: None,
        pmi,
        bbox_min,
        bbox_max,
    })
}

/// Fail-closed XYZ / ASC / PTS / CSV point-cloud parser matching Browser Studio invariants:
/// - Strict UTF-8 (optional BOM), bounded <= 2,000,000 points (reject excess without truncation).
/// - Consistent delimiter and column count throughout.
/// - Explicit ordered X, Y, Z headers (rejects swapped Y,X,Z, R,G,B, mixed/conflicting units).
/// - Rejects mixed decimal-comma + semicolon, malformed first-row measurements, NaN/Inf,
///   and mismatched PTS declared counts.
fn parse_xyz_csv_bytes(
    label: &str,
    bytes: &[u8],
    supplied_unit: Option<LengthUnit>,
    is_pts_ext: bool,
) -> Result<(Vec<[f64; 3]>, Option<LengthUnit>), DesktopError> {
    let raw_text = std::str::from_utf8(bytes)
        .map_err(|e| DesktopError::Import(format!("XYZ/CSV '{label}' is not valid UTF-8: {e}")))?;
    let text = raw_text.strip_prefix('\u{feff}').unwrap_or(raw_text);

    const MAX_CSV_COLS: usize = 64;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Delim {
        Comma,
        Semicolon,
        Tab,
        Whitespace,
    }

    fn split_line_bounded<'a>(
        label: &str,
        line_no: usize,
        line: &'a str,
        d: Delim,
    ) -> Result<Vec<&'a str>, DesktopError> {
        let mut out: Vec<&'a str> = Vec::with_capacity(8);
        match d {
            Delim::Comma => {
                for tok in line.split(',') {
                    if out.len() >= MAX_CSV_COLS {
                        return Err(DesktopError::Import(format!(
                            "XYZ/CSV '{label}' line {line_no} exceeds {MAX_CSV_COLS}-column desktop limit"
                        )));
                    }
                    out.push(tok.trim());
                }
            }
            Delim::Semicolon => {
                for tok in line.split(';') {
                    if out.len() >= MAX_CSV_COLS {
                        return Err(DesktopError::Import(format!(
                            "XYZ/CSV '{label}' line {line_no} exceeds {MAX_CSV_COLS}-column desktop limit"
                        )));
                    }
                    out.push(tok.trim());
                }
            }
            Delim::Tab => {
                for tok in line.split('\t') {
                    if out.len() >= MAX_CSV_COLS {
                        return Err(DesktopError::Import(format!(
                            "XYZ/CSV '{label}' line {line_no} exceeds {MAX_CSV_COLS}-column desktop limit"
                        )));
                    }
                    out.push(tok.trim());
                }
            }
            Delim::Whitespace => {
                for tok in line.split_whitespace() {
                    if out.len() >= MAX_CSV_COLS {
                        return Err(DesktopError::Import(format!(
                            "XYZ/CSV '{label}' line {line_no} exceeds {MAX_CSV_COLS}-column desktop limit"
                        )));
                    }
                    out.push(tok);
                }
            }
        }
        Ok(out)
    }

    fn detect_delim(line: &str) -> Delim {
        if line.contains(';') {
            Delim::Semicolon
        } else if line.contains(',') {
            Delim::Comma
        } else if line.contains('\t') {
            Delim::Tab
        } else {
            Delim::Whitespace
        }
    }

    fn is_nonfinite_token(tok: &str) -> bool {
        let lo = tok.trim().to_ascii_lowercase();
        matches!(
            lo.as_str(),
            "nan" | "+nan" | "-nan" | "inf" | "+inf" | "-inf" | "infinity" | "+infinity" | "-infinity"
        )
    }

    fn parse_header_col(raw: &str) -> Result<(char, Option<LengthUnit>), DesktopError> {
        let s = raw.trim().trim_matches('"').trim_matches('\'').trim();
        let lo = s.to_ascii_lowercase();
        let mut unit: Option<LengthUnit> = None;
        let mut base = lo.as_str();

        // Allow AT MOST ONE trailing parenthesized or bracketed unit e.g. "x (mm)", "x[in]";
        // reject duplicate or trailing tokens such as "X(mm)[in]" or "X(mm)foo".
        for (open, close) in [('(', ')'), ('[', ']')] {
            if let Some(without_close) = base.strip_suffix(close)
                && let Some(i) = without_close.rfind(open)
            {
                let u_tok = without_close[i + 1..].trim();
                unit = Some(parse_header_unit(u_tok)?);
                base = without_close[..i].trim();
                break;
            }
        }
        if base.contains('(') || base.contains(')') || base.contains('[') || base.contains(']') {
            return Err(DesktopError::Import(format!(
                "ambiguous XYZ/CSV header column '{raw}' (duplicate or misplaced unit markers)"
            )));
        }
        // Also support single underscore suffix e.g. "x_mm", "x_in", "x_m" ONLY if no bracketed unit was given.
        if unit.is_none()
            && let Some((head, tail)) = base.rsplit_once('_')
            && matches!(head, "x" | "y" | "z" | "coord_x" | "coord_y" | "coord_z" | "pt_x" | "pt_y" | "pt_z")
        {
            unit = Some(parse_header_unit(tail)?);
            base = head;
        }
        let axis = match base {
            "x" | "coord_x" | "pt_x" | "pos_x" | "px" => 'x',
            "y" | "coord_y" | "pt_y" | "pos_y" | "py" => 'y',
            "z" | "coord_z" | "pt_z" | "pos_z" | "pz" => 'z',
            _ => {
                return Err(DesktopError::Import(format!(
                    "unsupported XYZ/CSV header column '{raw}' (expected ordered X, Y, Z)"
                )));
            }
        };
        Ok((axis, unit))
    }

    fn parse_header_unit(tok: &str) -> Result<LengthUnit, DesktopError> {
        match tok.trim().to_ascii_lowercase().as_str() {
            "mm" | "millimeter" | "millimeters" | "millimetre" | "millimetres" => Ok(LengthUnit::Mm),
            "in" | "inch" | "inches" => Ok(LengthUnit::In),
            "m" | "meter" | "meters" | "metre" | "metres" => Ok(LengthUnit::M),
            "um" | "µm" | "μm" | "micron" | "microns" | "micrometer" | "micrometers" => Ok(LengthUnit::Um),
            other => Err(DesktopError::Import(format!(
                "unsupported XYZ/CSV header unit '{other}' (supported: mm, in, m, um)"
            ))),
        }
    }

    // Stream non-empty, non-comment lines without pre-allocating a full line table or unbounded tokens.
    let mut lines = text.lines().enumerate().filter_map(|(idx, raw_line)| {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("//") {
            None
        } else {
            Some((idx + 1, trimmed))
        }
    });

    let Some(first_item) = lines.next() else {
        return Err(DesktopError::Import(format!("XYZ/CSV '{label}' contains zero coordinate rows")));
    };
    let mut pending_first: Option<(usize, &str)> = Some(first_item);
    let mut expected_pts_count: Option<usize> = None;

    // Optional PTS single-integer point-count header on line 1.
    let first_tokens = split_line_bounded(label, first_item.0, first_item.1, Delim::Whitespace)?;
    if first_tokens.len() == 1
        && !first_item.1.contains(',')
        && !first_item.1.contains(';')
        && first_tokens[0].chars().all(|c| c.is_ascii_digit())
    {
        let next_opt = lines.next();
        if is_pts_ext || next_opt.is_some() {
            let count = first_tokens[0]
                .parse::<usize>()
                .map_err(|_| DesktopError::Import(format!("invalid PTS point count header '{}'", first_tokens[0])))?;
            if count == 0 || count > MAX_IMPORT_POINTS {
                return Err(DesktopError::Import(format!(
                    "PTS declared count {count} out of range (1..={MAX_IMPORT_POINTS})"
                )));
            }
            expected_pts_count = Some(count);
            pending_first = next_opt;
        }
    }

    let Some((first_line_no, first_active)) = pending_first else {
        return Err(DesktopError::Import(format!("XYZ/CSV '{label}' contains zero coordinate rows")));
    };

    let delim = detect_delim(first_active);
    let first_cols = split_line_bounded(label, first_line_no, first_active, delim)?;
    if first_cols.len() < 3 {
        return Err(DesktopError::Import(format!(
            "XYZ/CSV '{label}' line {first_line_no} has {} columns (expected >= 3)",
            first_cols.len()
        )));
    }

    // Only treat row as header if EVERY column begins with an ASCII letter (or quote + letter)
    // and none of the first 3 columns is NaN/Inf, so malformed numeric first rows (`61,4O,-5`,
    // `NaN,1,2`) fail closed immediately as invalid coordinates.
    let looks_like_header = first_cols.iter().all(|c| {
        let s = c.trim().trim_matches('"').trim_matches('\'').trim();
        s.chars().next().is_some_and(|ch| ch.is_ascii_alphabetic())
    }) && !first_cols.iter().take(3).any(|c| is_nonfinite_token(c));

    let expected_cols = first_cols.len();
    let mut header_unit: Option<LengthUnit> = None;
    let first_data_row: Option<(usize, &str)> = if looks_like_header {
        let (a0, u0) = parse_header_col(first_cols[0])?;
        let (a1, u1) = parse_header_col(first_cols[1])?;
        let (a2, u2) = parse_header_col(first_cols[2])?;
        if (a0, a1, a2) != ('x', 'y', 'z') {
            return Err(DesktopError::Import(format!(
                "XYZ/CSV '{label}' header columns must be ordered X, Y, Z (got {}, {}, {})",
                first_cols[0], first_cols[1], first_cols[2]
            )));
        }
        let units = [u0, u1, u2];
        let any_unit = units.iter().any(Option::is_some);
        if any_unit {
            let (Some(ux), Some(uy), Some(uz)) = (u0, u1, u2) else {
                return Err(DesktopError::Import(format!(
                    "XYZ/CSV '{label}' header declares partial axis units — all three X, Y, Z must specify matching units"
                )));
            };
            if ux != uy || uy != uz {
                return Err(DesktopError::Import(format!(
                    "XYZ/CSV '{label}' header declares conflicting axis units ({ux:?}, {uy:?}, {uz:?})"
                )));
            }
            header_unit = Some(ux);
        }
        None
    } else if matches!(delim, Delim::Comma | Delim::Semicolon) && expected_cols > 3 {
        return Err(DesktopError::Import(format!(
            "XYZ/CSV '{label}' has {expected_cols} delimited columns without an explicit X, Y, Z header"
        )));
    } else {
        Some((first_line_no, first_active))
    };

    if let (Some(h), Some(s)) = (header_unit, supplied_unit)
        && h != s
    {
        return Err(DesktopError::Import(format!(
            "XYZ/CSV '{label}' header declares {:?} which conflicts with selected {:?}",
            h, s
        )));
    }
    let resolved_unit = header_unit.or(supplied_unit).unwrap_or(LengthUnit::Mm);

    let mut pts = Vec::new();
    for (line_no, line) in first_data_row.into_iter().chain(lines) {
        if pts.len() >= MAX_IMPORT_POINTS {
            return Err(DesktopError::Import(format!(
                "XYZ/CSV '{label}' exceeds the {MAX_IMPORT_POINTS}-point desktop limit"
            )));
        }
        // Reject mixed delimiters on data rows when file is comma/semicolon/tab delimited.
        if delim == Delim::Comma && line.contains(';') {
            return Err(DesktopError::Import(format!("XYZ/CSV '{label}' line {line_no} mixes ',' and ';' delimiters")));
        }
        let cols = split_line_bounded(label, line_no, line, delim)?;
        if cols.len() != expected_cols {
            return Err(DesktopError::Import(format!(
                "XYZ/CSV '{label}' line {line_no} has {} columns (expected {expected_cols})",
                cols.len()
            )));
        }
        let mut xyz = [0.0f64; 3];
        for axis in 0..3 {
            let tok = cols[axis];
            if tok.is_empty() || tok.contains(',') || is_nonfinite_token(tok) {
                return Err(DesktopError::Import(format!(
                    "XYZ/CSV '{label}' line {line_no} invalid coordinate '{tok}'"
                )));
            }
            let raw = tok.parse::<f64>().map_err(|_| {
                DesktopError::Import(format!("XYZ/CSV '{label}' line {line_no} invalid coordinate '{tok}'"))
            })?;
            if !raw.is_finite() {
                return Err(DesktopError::Import(format!(
                    "XYZ/CSV '{label}' line {line_no} non-finite coordinate '{tok}'"
                )));
            }
            xyz[axis] = to_metres(raw, resolved_unit)
                .map_err(|e| DesktopError::Import(format!("XYZ/CSV '{label}' line {line_no} unit conversion: {e}")))?;
        }
        pts.push(xyz);
    }

    if pts.is_empty() {
        return Err(DesktopError::Import(format!("XYZ/CSV '{label}' contains zero coordinate rows after header")));
    }
    if let Some(exp) = expected_pts_count
        && pts.len() != exp
    {
        return Err(DesktopError::Import(format!(
            "PTS '{label}' declared {exp} points but contained {} rows",
            pts.len()
        )));
    }
    Ok((pts, header_unit))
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

type ExtractedGeometry = (Vec<[f64; 3]>, Vec<[[f64; 3]; 3]>, Option<IndexedMesh>);
type ExtractedPoints = (Vec<[f64; 3]>, Vec<[[f64; 3]; 3]>);

fn extract_built_geometry_indexed(label: &str, geom: &BuiltGeometry) -> Result<ExtractedGeometry, DesktopError> {
    match geom {
        BuiltGeometry::Mesh(bm) => extract_mesh_welded(label, &bm.mesh, false),
        BuiltGeometry::PointSet(bp) => {
            let (pts, tris) = extract_point_set(label, bp)?;
            Ok((pts, tris, None))
        }
    }
}

fn extract_point_set(label: &str, bp: &BuiltPointSet) -> Result<ExtractedPoints, DesktopError> {
    let xs = bp.points.x();
    let ys = bp.points.y();
    let zs = bp.points.z();
    let n = xs.len();
    if n > MAX_IMPORT_POINTS {
        return Err(DesktopError::Import(format!(
            "point cloud '{label}' has {n} points, exceeding the {MAX_IMPORT_POINTS}-point desktop limit"
        )));
    }
    let mut pts = Vec::with_capacity(n);
    for i in 0..n {
        pts.push([xs[i], ys[i], zs[i]]);
    }
    Ok((pts, Vec::new()))
}

/// Deterministically welds vertices quantized to 1 nm (`1e-9 m`) using a `BTreeMap` so STL
/// triangle soups preserve watertight closed-manifold topology across every host (`D0`).
pub fn weld_triangles_1nm(tris_m: &[[[f64; 3]; 3]]) -> IndexedMesh {
    let mut map: BTreeMap<(i64, i64, i64), u64> = BTreeMap::new();
    let mut verts_m: Vec<[f64; 3]> = Vec::new();
    let mut tris: Vec<[u64; 3]> = Vec::with_capacity(tris_m.len());
    let mut collapsed_triangles = 0usize;

    let mut intern = |p: [f64; 3]| -> Option<u64> {
        if !p.iter().all(|v| v.is_finite()) {
            return None;
        }
        let qx = (p[0] * 1.0e9).round();
        let qy = (p[1] * 1.0e9).round();
        let qz = (p[2] * 1.0e9).round();
        if qx.abs() > (i64::MAX as f64) * 0.5
            || qy.abs() > (i64::MAX as f64) * 0.5
            || qz.abs() > (i64::MAX as f64) * 0.5
        {
            return None;
        }
        let key = (qx as i64, qy as i64, qz as i64);
        if let Some(&idx) = map.get(&key) {
            return Some(idx);
        }
        let idx = u64::try_from(verts_m.len()).ok()?;
        verts_m.push(p);
        map.insert(key, idx);
        Some(idx)
    };

    for tri in tris_m {
        if let (Some(a), Some(b), Some(c)) = (intern(tri[0]), intern(tri[1]), intern(tri[2]))
            && a != b
            && b != c
            && c != a
        {
            tris.push([a, b, c]);
        } else {
            collapsed_triangles += 1;
        }
    }
    IndexedMesh { verts_m, tris, collapsed_triangles }
}

fn extract_mesh_welded(label: &str, mesh: &Mesh, force_weld: bool) -> Result<ExtractedGeometry, DesktopError> {
    let verts = mesh.vertices();
    let xs = &verts.x;
    let ys = &verts.y;
    let zs = &verts.z;
    let n = xs.len();
    if n > MAX_IMPORT_POINTS {
        return Err(DesktopError::Import(format!(
            "mesh '{label}' has {n} vertices, exceeding the {MAX_IMPORT_POINTS}-vertex desktop limit"
        )));
    }
    let tri_count_u64 = mesh.triangle_count();
    let tri_n = usize::try_from(tri_count_u64).unwrap_or(usize::MAX);
    if tri_n > MAX_IMPORT_POINTS {
        return Err(DesktopError::Import(format!(
            "mesh '{label}' has {tri_count_u64} triangles, exceeding the {MAX_IMPORT_POINTS}-triangle desktop limit"
        )));
    }
    let mut pts = Vec::with_capacity(n);
    for i in 0..n {
        pts.push([xs[i], ys[i], zs[i]]);
    }
    let mut tris_m = Vec::with_capacity(tri_n);
    let mut raw_indices = Vec::with_capacity(tri_n);
    for [a, b, c] in mesh.triangles() {
        if let (Some(pa), Some(pb), Some(pc)) = (mesh.vertex(a), mesh.vertex(b), mesh.vertex(c)) {
            tris_m.push([pa, pb, pc]);
            raw_indices.push([a, b, c]);
        }
    }
    let indexed = if tris_m.is_empty() {
        None
    } else if force_weld || (pts.len() >= tris_m.len().saturating_mul(3)) {
        Some(weld_triangles_1nm(&tris_m))
    } else {
        Some(IndexedMesh { verts_m: pts.clone(), tris: raw_indices, collapsed_triangles: 0 })
    };
    Ok((pts, tris_m, indexed))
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
        indexed_mesh: None,
        declared_unit: None,
        applied_unit: LengthUnit::M,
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
