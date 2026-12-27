//! Clean-room glTF 2.0 JSON (`.gltf`) and Binary GLB 2.0 (`.glb`) reader and writer
//! (Khronos glTF 2.0 / ISO/IEC 12113:2022; decisions `D-068`, `D-071`).
//!
//! - Zero external crates, zero `unsafe`, zero panics, zero filesystem or network access.
//! - Linear distance unit is normatively SI metres (`LengthUnit::M`, glTF 2.0 §3.4),
//!   resolved through [`fid_io_reg::prov::resolve_unit`] with explicit `override_unit`.
//! - Embedded `data:application/octet-stream;base64,...` and
//!   `data:application/gltf-buffer;base64,...` URIs plus GLB `BIN\0` buffers only; all
//!   external URIs fail closed (`external_uri_forbidden`).
//! - Bounded JSON pre-scan + [`fid_canon::parse_with_budget`], `O(V + E)` strict scene
//!   tree validation (killing cycles and DAG exponential bombs), and iterative DFS depth
//!   enforcement against [`fid_io_reg::Budget`].
//! - Preserves exact vertex and face order via [`crate::MeshBuilder`] and computes
//!   bit-identical `D0` canonical digests across `.gltf` and `.glb`.
//! - Registers separate `mesh-glb` (magic `b"glTF"`, priority `95`, ext `.glb`) and
//!   `mesh-gltf` (empty signatures — zero `{` JSON magic poisoning, ext `.gltf`)
//!   descriptors in [`fid_io_reg::detect::Registry`].

mod base64;
mod codec;
mod glb;
mod json;
mod math;

use crate::builder::{BuiltGeometry, BuiltMesh};
use crate::digest::{canonical_geometry_digest, encode_staged_point_set_payload, register_atomic};
use crate::error::MeshBuildError;
use crate::ply::PLY_POINT_SET_ELEMENT_TYPE;
use crate::precision::PrecisionReport;
use crate::stl::{encode_staged_mesh_payload, STL_ELEMENT_TYPE};
use fid_canon::{CValue, Digest};
use fid_geo_frame::LengthUnit;
use fid_geo_types::{FrameRef, Mesh};
use fid_io_reg::detect::{FormatDescriptor, Matcher, Origin, Phase, Registry, Signature, VersionRange};
use fid_io_reg::env::export::{self, ByteSink, ExportCommand, ExportError, Writer};
use fid_io_reg::env::import::{self, ImportCommand, ImportError, Reader, StageSink};
use fid_io_reg::prov::{resolve_unit, ReaderId, ReaderInfo, UnitResolution, VersionToken};
use fid_io_reg::report::{Code, FormatId, ReportBuilder, ReportPos, TypeName};
use fid_io_reg::roots::Direction;
use fid_io_reg::{Budget, IoError, LimitKind, Position, UntrustedText};
use fid_registry::CommandDef;
use std::collections::BTreeMap;

/// Registered format ID for binary GLB 2.0 (`import.mesh_glb@1` / `export.mesh_glb@1`).
pub const GLB_FORMAT_ID: &str = "mesh-glb";
/// Registered format ID for JSON glTF 2.0 (`import.mesh_gltf@1` / `export.mesh_gltf@1`).
pub const GLTF_FORMAT_ID: &str = "mesh-gltf";
/// Domain tag shared identically by `.gltf` and `.glb` canonical digests (`D0`).
const GLTF_DIGEST_DOMAIN: &[u8] = b"FIDMESH-GLTF-V1\0";

/// Options for direct glTF 2.0 / GLB decoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GltfReadOptions {
    /// Optional caller unit; glTF 2.0 declares SI metres (`LengthUnit::M`).
    pub unit: Option<LengthUnit>,
    /// When `true`, replaces the spec-declared SI metre unit with `unit`.
    pub override_unit: bool,
}

/// Output of direct glTF 2.0 / GLB decoding into canonical SI geometry.
#[derive(Debug, Clone, PartialEq)]
pub struct GltfImportResult {
    /// Validated GEO triangle mesh or point set in exact input order.
    pub built: BuiltGeometry,
    /// Effective length unit resolution (`Declared` metres unless overridden).
    pub unit: UnitResolution,
    /// `asset.generator`, wrapped as untrusted text (`CONSTITUTION §1 C6`).
    pub generator: Option<UntrustedText>,
    /// `asset.copyright`, wrapped as untrusted text (`CONSTITUTION §1 C6`).
    pub copyright: Option<UntrustedText>,
    /// Optional `extensionsUsed` entries wrapped as untrusted text (bounded).
    pub extensions_used: Vec<UntrustedText>,
    /// Count of mesh-bearing nodes with negative-determinant world transforms whose
    /// triangle winding was reversed per glTF 2.0 §3.7.4.
    pub negative_determinant_transforms: u64,
    /// Number of unknown GLB chunks validated and skipped per glTF 2.0 §4.4.4.
    pub unknown_glb_chunks: u64,
    /// Non-geometry or partially uniform items dropped with explicit counts.
    pub dropped_items: BTreeMap<&'static str, u64>,
}

impl GltfImportResult {
    /// Returns the decoded [`BuiltMesh`] when geometry contains faces.
    pub fn mesh(&self) -> Option<&BuiltMesh> {
        match &self.built {
            BuiltGeometry::Mesh(m) => Some(m),
            BuiltGeometry::PointSet(_) => None,
        }
    }

    /// Computes the deterministic `D0` canonical SHA-256 digest of the decoded geometry.
    ///
    /// Uses domain tag `b"FIDMESH-GLTF-V1\0"` identically for `.gltf` and `.glb` so
    /// equivalent JSON and binary inputs produce bit-identical digests.
    pub fn canonical_digest(&self) -> Digest {
        canonical_geometry_digest(GLTF_DIGEST_DOMAIN, &self.built)
    }
}

/// Export options for [`write_glb`] and [`write_gltf`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GltfExportOptions {
    /// Emit `NORMAL` accessors when per-vertex normals are present on the mesh.
    pub include_normals: bool,
    /// Emit `COLOR_0` accessors when per-vertex colours are present on the mesh.
    pub include_colours: bool,
}

impl Default for GltfExportOptions {
    fn default() -> Self {
        Self { include_normals: true, include_colours: true }
    }
}

/// Summary returned by [`write_glb`] and [`write_gltf`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GltfExportSummary {
    /// Vertices written.
    pub vertices: u64,
    /// Triangle faces written.
    pub faces: u64,
    /// Bytes written to the sink.
    pub bytes_written: u64,
    /// Maximum absolute single-precision (`f32`) rounding error in metres (`REQ-IO.MESH-009`).
    pub precision: PrecisionReport,
}

/// Decodes a binary GLB 2.0 buffer into canonical SI geometry.
pub fn read_glb_bytes(
    bytes: &[u8],
    opts: &GltfReadOptions,
    frame: FrameRef,
    budget: &mut Budget,
) -> Result<GltfImportResult, MeshBuildError> {
    budget.charge_bytes(u64::try_from(bytes.len()).unwrap_or(u64::MAX))?;
    codec::read_glb_slice_charged(bytes, opts, frame, budget)
}

/// Decodes a standalone JSON glTF 2.0 buffer (`.gltf`) into canonical SI geometry.
pub fn read_gltf_json_bytes(
    bytes: &[u8],
    opts: &GltfReadOptions,
    frame: FrameRef,
    budget: &mut Budget,
) -> Result<GltfImportResult, MeshBuildError> {
    budget.charge_bytes(u64::try_from(bytes.len()).unwrap_or(u64::MAX))?;
    codec::read_gltf_json_slice_charged(bytes, opts, frame, budget)
}

/// Decodes either a binary GLB 2.0 buffer (auto-dispatched when starting with `b"glTF"`)
/// or a JSON glTF 2.0 buffer into canonical SI geometry.
pub fn read_gltf_bytes(
    bytes: &[u8],
    opts: &GltfReadOptions,
    frame: FrameRef,
    budget: &mut Budget,
) -> Result<GltfImportResult, MeshBuildError> {
    budget.charge_bytes(u64::try_from(bytes.len()).unwrap_or(u64::MAX))?;
    if bytes.starts_with(b"glTF") {
        codec::read_glb_slice_charged(bytes, opts, frame, budget)
    } else {
        codec::read_gltf_json_slice_charged(bytes, opts, frame, budget)
    }
}

/// Writes `mesh` as a deterministic binary GLB 2.0 stream into `sink`.
pub fn write_glb(mesh: &Mesh, opts: &GltfExportOptions, sink: &mut dyn ByteSink) -> Result<GltfExportSummary, IoError> {
    codec::write_glb_inner(mesh, opts, sink)
}

/// Writes `mesh` as a deterministic binary GLB 2.0 byte vector.
pub fn write_glb_bytes(mesh: &Mesh, opts: &GltfExportOptions) -> Result<(Vec<u8>, GltfExportSummary), IoError> {
    let mut sink = VecByteSink::default();
    let summary = write_glb(mesh, opts, &mut sink)?;
    Ok((sink.buf, summary))
}

/// Writes `mesh` as a self-contained canonical JSON glTF 2.0 stream with an embedded
/// RFC 4648 base64 buffer `data:` URI.
pub fn write_gltf(
    mesh: &Mesh,
    opts: &GltfExportOptions,
    sink: &mut dyn ByteSink,
) -> Result<GltfExportSummary, IoError> {
    codec::write_gltf_inner(mesh, opts, sink)
}

/// Writes `mesh` as a self-contained canonical JSON glTF 2.0 byte vector.
pub fn write_gltf_bytes(mesh: &Mesh, opts: &GltfExportOptions) -> Result<(Vec<u8>, GltfExportSummary), IoError> {
    let mut sink = VecByteSink::default();
    let summary = write_gltf(mesh, opts, &mut sink)?;
    Ok((sink.buf, summary))
}

#[derive(Default)]
struct VecByteSink {
    buf: Vec<u8>,
}

impl ByteSink for VecByteSink {
    fn write_bytes(&mut self, buf: &[u8]) -> Result<(), IoError> {
        self.buf.extend_from_slice(buf);
        Ok(())
    }

    fn bytes_written(&self) -> u64 {
        u64::try_from(self.buf.len()).unwrap_or(u64::MAX)
    }
}

// ------------------------------------------------------------------ fid-io-reg integration

/// Returns the registered `FormatId` (`"mesh-glb"`).
pub fn glb_format_id() -> Result<FormatId, fid_io_reg::report::ReportError> {
    FormatId::new(GLB_FORMAT_ID)
}

/// Returns the registered `FormatId` (`"mesh-gltf"`).
pub fn gltf_format_id() -> Result<FormatId, fid_io_reg::report::ReportError> {
    FormatId::new(GLTF_FORMAT_ID)
}

fn import_opts_schema() -> CValue {
    let mut props = BTreeMap::new();
    props.insert(
        "override_unit".to_string(),
        CValue::Obj(BTreeMap::from([
            ("default".to_string(), CValue::Bool(false)),
            ("type".to_string(), CValue::Str("boolean".to_string())),
        ])),
    );
    CValue::Obj(BTreeMap::from([
        ("additionalProperties".to_string(), CValue::Bool(false)),
        ("properties".to_string(), CValue::Obj(props)),
        ("type".to_string(), CValue::Str("object".to_string())),
    ]))
}

fn export_opts_schema() -> CValue {
    let mut props = BTreeMap::new();
    props.insert(
        "colours".to_string(),
        CValue::Obj(BTreeMap::from([
            ("default".to_string(), CValue::Bool(true)),
            ("type".to_string(), CValue::Str("boolean".to_string())),
        ])),
    );
    props.insert(
        "normals".to_string(),
        CValue::Obj(BTreeMap::from([
            ("default".to_string(), CValue::Bool(true)),
            ("type".to_string(), CValue::Str("boolean".to_string())),
        ])),
    );
    CValue::Obj(BTreeMap::from([
        ("additionalProperties".to_string(), CValue::Bool(false)),
        ("properties".to_string(), CValue::Obj(props)),
        ("type".to_string(), CValue::Str("object".to_string())),
    ]))
}

/// Format descriptor for binary GLB 2.0 import (magic `b"glTF"` @ priority 95, ext `.glb`).
pub fn glb_import_descriptor() -> Result<FormatDescriptor, fid_io_reg::DetectError> {
    let format =
        glb_format_id().map_err(|_| fid_io_reg::DetectError::Invalid { field: "format", reason: "bad format id" })?;
    let sigs = vec![Signature::new(0, Matcher::Bytes(b"glTF".to_vec()), 95)?];
    FormatDescriptor::new(
        format,
        VersionRange::new("2.0", "2.0")?,
        sigs,
        vec!["glb".to_string()],
        import_opts_schema(),
        Phase::new(2).ok_or(fid_io_reg::DetectError::Invalid { field: "phase", reason: "bad phase" })?,
        Origin::FirstParty,
        Direction::Import,
    )
}

/// Format descriptor for binary GLB 2.0 export (ext `.glb`).
pub fn glb_export_descriptor() -> Result<FormatDescriptor, fid_io_reg::DetectError> {
    let format =
        glb_format_id().map_err(|_| fid_io_reg::DetectError::Invalid { field: "format", reason: "bad format id" })?;
    FormatDescriptor::new(
        format,
        VersionRange::new("2.0", "2.0")?,
        Vec::new(),
        vec!["glb".to_string()],
        export_opts_schema(),
        Phase::new(2).ok_or(fid_io_reg::DetectError::Invalid { field: "phase", reason: "bad phase" })?,
        Origin::FirstParty,
        Direction::Export,
    )
}

/// Format descriptor for JSON glTF 2.0 import (empty signatures — zero `{` JSON magic
/// poisoning; ext `.gltf`).
pub fn gltf_import_descriptor() -> Result<FormatDescriptor, fid_io_reg::DetectError> {
    let format =
        gltf_format_id().map_err(|_| fid_io_reg::DetectError::Invalid { field: "format", reason: "bad format id" })?;
    FormatDescriptor::new(
        format,
        VersionRange::new("2.0", "2.0")?,
        Vec::new(),
        vec!["gltf".to_string()],
        import_opts_schema(),
        Phase::new(2).ok_or(fid_io_reg::DetectError::Invalid { field: "phase", reason: "bad phase" })?,
        Origin::FirstParty,
        Direction::Import,
    )
}

/// Format descriptor for JSON glTF 2.0 export (ext `.gltf`).
pub fn gltf_export_descriptor() -> Result<FormatDescriptor, fid_io_reg::DetectError> {
    let format =
        gltf_format_id().map_err(|_| fid_io_reg::DetectError::Invalid { field: "format", reason: "bad format id" })?;
    FormatDescriptor::new(
        format,
        VersionRange::new("2.0", "2.0")?,
        Vec::new(),
        vec!["gltf".to_string()],
        export_opts_schema(),
        Phase::new(2).ok_or(fid_io_reg::DetectError::Invalid { field: "phase", reason: "bad phase" })?,
        Origin::FirstParty,
        Direction::Export,
    )
}

/// Atomically registers both import and export descriptors for `mesh-glb` in `reg`.
pub fn register_glb(reg: &mut Registry) -> Result<(), IoError> {
    let imp =
        glb_import_descriptor().map_err(|_| IoError::Malformed { at: Position::byte(0), reason: "descriptor" })?;
    let exp =
        glb_export_descriptor().map_err(|_| IoError::Malformed { at: Position::byte(0), reason: "descriptor" })?;
    register_atomic(reg, vec![imp, exp])
}

/// Atomically registers both import and export descriptors for `mesh-gltf` in `reg`.
pub fn register_gltf(reg: &mut Registry) -> Result<(), IoError> {
    let imp =
        gltf_import_descriptor().map_err(|_| IoError::Malformed { at: Position::byte(0), reason: "descriptor" })?;
    let exp =
        gltf_export_descriptor().map_err(|_| IoError::Malformed { at: Position::byte(0), reason: "descriptor" })?;
    register_atomic(reg, vec![imp, exp])
}

/// Atomically registers import and export descriptors for both `mesh-glb` and `mesh-gltf`.
pub fn register_gltf_and_glb(reg: &mut Registry) -> Result<(), IoError> {
    let descs = vec![
        glb_import_descriptor().map_err(|_| IoError::Malformed { at: Position::byte(0), reason: "descriptor" })?,
        glb_export_descriptor().map_err(|_| IoError::Malformed { at: Position::byte(0), reason: "descriptor" })?,
        gltf_import_descriptor().map_err(|_| IoError::Malformed { at: Position::byte(0), reason: "descriptor" })?,
        gltf_export_descriptor().map_err(|_| IoError::Malformed { at: Position::byte(0), reason: "descriptor" })?,
    ];
    register_atomic(reg, descs)
}

fn validate_import_opts(given: &CValue) -> Result<CValue, &'static str> {
    let CValue::Obj(o) = given else {
        return Err("options must be an object");
    };
    if o.keys().any(|k| k != "override_unit") {
        return Err("unknown gltf import option");
    }
    let override_unit = match o.get("override_unit") {
        None => false,
        Some(CValue::Bool(b)) => *b,
        Some(_) => return Err("override_unit must be a boolean"),
    };
    Ok(CValue::Obj(BTreeMap::from([("override_unit".to_string(), CValue::Bool(override_unit))])))
}

fn is_override_unit(opts: &CValue) -> bool {
    matches!(opts, CValue::Obj(o) if o.get("override_unit") == Some(&CValue::Bool(true)))
}

fn parse_export_opts(v: &CValue) -> Result<GltfExportOptions, &'static str> {
    let CValue::Obj(o) = v else {
        return Err("options must be an object");
    };
    if o.keys().any(|k| !matches!(k.as_str(), "normals" | "colours")) {
        return Err("unknown gltf export option");
    }
    let include_normals = match o.get("normals") {
        None => true,
        Some(CValue::Bool(b)) => *b,
        Some(_) => return Err("normals must be a boolean"),
    };
    let include_colours = match o.get("colours") {
        None => true,
        Some(CValue::Bool(b)) => *b,
        Some(_) => return Err("colours must be a boolean"),
    };
    Ok(GltfExportOptions { include_normals, include_colours })
}

fn read_all_bounded(sink: &mut StageSink<'_, '_>) -> Result<Vec<u8>, IoError> {
    let mut raw = Vec::new();
    let mut scratch = vec![0u8; 64 * 1024];
    loop {
        let k = sink.source().read_bounded(&mut scratch)?;
        if k == 0 {
            break;
        }
        let at = Position::byte(u64::try_from(raw.len()).unwrap_or(u64::MAX));
        sink.source().budget_mut().charge_alloc(u64::try_from(k).unwrap_or(u64::MAX), at)?;
        raw.try_reserve(k).map_err(|_| IoError::LimitExceeded {
            limit: LimitKind::Alloc,
            value: sink.source().budget_mut().limits().alloc(),
            at,
        })?;
        let chunk = scratch.get(..k).ok_or(IoError::Malformed { at, reason: "read_slice_bounds" })?;
        raw.extend_from_slice(chunk);
    }
    Ok(raw)
}

fn stage_gltf_result(
    decoded: &GltfImportResult,
    entity_default_name: &str,
    sink: &mut StageSink<'_, '_>,
    report: &mut ReportBuilder,
) -> Result<(), IoError> {
    sink.declare_unit(LengthUnit::M);
    if let Ok(ver) = VersionToken::new("2.0") {
        sink.declare_format_version(ver);
    }
    sink.declare("source_precision", UntrustedText::new(decoded.built.source_precision().as_str()));
    if let Some(gen) = &decoded.generator {
        sink.declare("generator", gen.clone());
    }
    if let Some(copy) = &decoded.copyright {
        sink.declare("copyright", copy.clone());
    }

    let counts = decoded.built.counts();
    if let Ok(tn) = TypeName::new("mesh.vertex") {
        report.count(&tn, counts.vertices);
    }
    if counts.faces > 0 {
        if let Ok(tn) = TypeName::new("mesh.face") {
            report.count(&tn, counts.faces);
        }
    }
    if decoded.negative_determinant_transforms > 0 {
        if let Ok(code) = Code::new("negative_determinant_transform") {
            report.warn(&code, None, &UntrustedText::new(&decoded.negative_determinant_transforms.to_string()));
        }
    }
    if decoded.unknown_glb_chunks > 0 {
        if let (Ok(tn), Ok(pos), Ok(code)) =
            (TypeName::new("gltf.unknown_chunk"), ReportPos::new(Position::byte(0)), Code::new("unknown_glb_chunk"))
        {
            report.drop_item(&tn, pos, &code, &UntrustedText::new(&decoded.unknown_glb_chunks.to_string()));
        }
    }
    for (kind, count) in &decoded.dropped_items {
        if let (Ok(tn), Ok(pos), Ok(code)) =
            (TypeName::new(&format!("gltf.{kind}")), ReportPos::new(Position::byte(0)), Code::new("element_dropped"))
        {
            report.drop_item(&tn, pos, &code, &UntrustedText::new(&format!("{kind}:{count}")));
        }
    }
    if counts.degenerate_faces > 0 {
        if let Ok(code) = Code::new("degenerate_faces") {
            report.warn(&code, None, &UntrustedText::new(&counts.degenerate_faces.to_string()));
        }
    }
    if counts.non_manifold_edges > 0 {
        if let Ok(code) = Code::new("non_manifold_edges") {
            report.warn(&code, None, &UntrustedText::new(&counts.non_manifold_edges.to_string()));
        }
    }

    // Staged CAS payloads carry coordinates (and faces) only; report every parsed vertex
    // attribute channel explicitly rather than dropping it silently (`REQ-IO.REG.ENV-006`).
    let (attrs, custom_attrs) = match &decoded.built {
        BuiltGeometry::Mesh(bm) => (bm.mesh.vertex_attrs(), &bm.custom_attrs),
        BuiltGeometry::PointSet(bp) => (bp.points.attributes(), &bp.custom_attrs),
    };
    if attrs.normal.is_some() {
        if let (Ok(tn), Ok(pos), Ok(code)) =
            (TypeName::new("gltf.vertex_normal"), ReportPos::new(Position::byte(0)), Code::new("property_not_staged"))
        {
            report.drop_item(&tn, pos, &code, &UntrustedText::new(&format!("normal:{}", counts.vertices)));
        }
    }
    if attrs.colour.is_some() {
        if let (Ok(tn), Ok(pos), Ok(code)) =
            (TypeName::new("gltf.vertex_colour"), ReportPos::new(Position::byte(0)), Code::new("property_not_staged"))
        {
            report.drop_item(&tn, pos, &code, &UntrustedText::new(&format!("colour:{}", counts.vertices)));
        }
    }
    for (col_name, col) in custom_attrs {
        if let (Ok(tn), Ok(pos), Ok(code)) =
            (TypeName::new("gltf.vertex_property"), ReportPos::new(Position::byte(0)), Code::new("property_not_staged"))
        {
            report.drop_item(
                &tn,
                pos,
                &code,
                &UntrustedText::new(&format!("{col_name}:{}", col.scalar_type().as_str())),
            );
        }
    }

    let (type_id, payload) = match &decoded.built {
        BuiltGeometry::Mesh(bm) => (STL_ELEMENT_TYPE, encode_staged_mesh_payload(&bm.mesh)),
        BuiltGeometry::PointSet(bp) => (PLY_POINT_SET_ELEMENT_TYPE, encode_staged_point_set_payload(&bp.points)),
    };
    sink.add_entity(type_id, &UntrustedText::new(entity_default_name), &payload, Position::byte(0), report)?;
    Ok(())
}

fn run_gltf_reader(
    is_glb: bool,
    opts: &CValue,
    sink: &mut StageSink<'_, '_>,
    report: &mut ReportBuilder,
) -> Result<(), IoError> {
    let raw = read_all_bounded(sink)?;
    let override_unit = is_override_unit(opts);
    let caller_unit = sink.caller_unit();
    let unit_ok = resolve_unit(Some(LengthUnit::M), caller_unit, override_unit).is_ok();
    let decode_opts =
        if unit_ok { GltfReadOptions { unit: caller_unit, override_unit } } else { GltfReadOptions::default() };

    let frame = FrameRef::from_bytes([0u8; 16]);
    let res = if is_glb {
        codec::read_glb_slice_charged(&raw, &decode_opts, frame, sink.source().budget_mut())
    } else {
        codec::read_gltf_json_slice_charged(&raw, &decode_opts, frame, sink.source().budget_mut())
    };
    let decoded = res.map_err(|e| e.to_io_error(Position::byte(0)))?;
    drop(raw);

    if !unit_ok {
        // File validated cleanly; declare SI metres so the import skeleton raises the
        // exact canonical `ImportError::Io(UnitConflict | UnitRequired)` without staging.
        sink.declare_unit(LengthUnit::M);
        return Ok(());
    }

    let default_name = if is_glb { "glb-mesh" } else { "gltf-mesh" };
    stage_gltf_result(&decoded, default_name, sink, report)
}

/// `fid-io-reg` import reader for `mesh-glb` (`import.mesh_glb@1`).
#[derive(Debug, Clone)]
pub struct GlbReader {
    format: FormatId,
    info: ReaderInfo,
}

impl GlbReader {
    /// Constructs the first-party GLB 2.0 reader (`fid-io-mesh-glb` v1.0.0).
    pub fn new() -> Result<Self, ImportError> {
        let format = glb_format_id().map_err(|_| ImportError::Internal("invalid mesh-glb format id"))?;
        let id = ReaderId::new("fid-io-mesh-glb").map_err(|_| ImportError::Internal("invalid glb reader id"))?;
        let version = VersionToken::new("1.0.0").map_err(|_| ImportError::Internal("invalid glb reader version"))?;
        Ok(Self { format, info: ReaderInfo { id, version } })
    }
}

impl Reader for GlbReader {
    fn format(&self) -> &FormatId {
        &self.format
    }

    fn info(&self) -> &ReaderInfo {
        &self.info
    }

    fn options(&self, given: &CValue) -> Result<CValue, &'static str> {
        validate_import_opts(given)
    }

    fn override_unit(&self, opts: &CValue) -> bool {
        is_override_unit(opts)
    }

    fn read(&self, opts: &CValue, sink: &mut StageSink<'_, '_>, report: &mut ReportBuilder) -> Result<(), IoError> {
        run_gltf_reader(true, opts, sink, report)
    }
}

/// `fid-io-reg` import reader for `mesh-gltf` (`import.mesh_gltf@1`).
#[derive(Debug, Clone)]
pub struct GltfReader {
    format: FormatId,
    info: ReaderInfo,
}

impl GltfReader {
    /// Constructs the first-party glTF 2.0 JSON reader (`fid-io-mesh-gltf` v1.0.0).
    pub fn new() -> Result<Self, ImportError> {
        let format = gltf_format_id().map_err(|_| ImportError::Internal("invalid mesh-gltf format id"))?;
        let id = ReaderId::new("fid-io-mesh-gltf").map_err(|_| ImportError::Internal("invalid gltf reader id"))?;
        let version = VersionToken::new("1.0.0").map_err(|_| ImportError::Internal("invalid gltf reader version"))?;
        Ok(Self { format, info: ReaderInfo { id, version } })
    }
}

impl Reader for GltfReader {
    fn format(&self) -> &FormatId {
        &self.format
    }

    fn info(&self) -> &ReaderInfo {
        &self.info
    }

    fn options(&self, given: &CValue) -> Result<CValue, &'static str> {
        validate_import_opts(given)
    }

    fn override_unit(&self, opts: &CValue) -> bool {
        is_override_unit(opts)
    }

    fn read(&self, opts: &CValue, sink: &mut StageSink<'_, '_>, report: &mut ReportBuilder) -> Result<(), IoError> {
        run_gltf_reader(false, opts, sink, report)
    }
}

/// `fid-io-reg` export writer for `mesh-glb` (`export.mesh_glb@1`).
#[derive(Debug, Clone)]
pub struct GlbWriter {
    format: FormatId,
    version: VersionToken,
}

impl GlbWriter {
    /// Constructs the first-party GLB 2.0 writer (`1.0.0`).
    pub fn new() -> Result<Self, ExportError> {
        let format = glb_format_id().map_err(|_| ExportError::Internal("invalid mesh-glb format id"))?;
        let version = VersionToken::new("1.0.0").map_err(|_| ExportError::Internal("invalid glb writer version"))?;
        Ok(Self { format, version })
    }
}

impl Writer for GlbWriter {
    type Source = Mesh;

    fn format(&self) -> &FormatId {
        &self.format
    }

    fn version(&self) -> &VersionToken {
        &self.version
    }

    fn options(&self, given: &CValue) -> Result<CValue, &'static str> {
        let parsed = parse_export_opts(given)?;
        Ok(CValue::Obj(BTreeMap::from([
            ("colours".to_string(), CValue::Bool(parsed.include_colours)),
            ("normals".to_string(), CValue::Bool(parsed.include_normals)),
        ])))
    }

    fn write(
        &self,
        src: &Mesh,
        opts: &CValue,
        sink: &mut dyn ByteSink,
        report: &mut ReportBuilder,
    ) -> Result<(), IoError> {
        let parsed = parse_export_opts(opts)
            .map_err(|_| IoError::Malformed { at: Position::byte(0), reason: "invalid_export_options" })?;
        let summary = write_glb(src, &parsed, sink)?;
        record_f32_rounding(&summary, report);
        Ok(())
    }
}

fn record_f32_rounding(summary: &GltfExportSummary, report: &mut ReportBuilder) {
    if summary.precision.max_abs_m > 0.0 {
        if let Ok(tn) = TypeName::new("f64_precision") {
            report.lossy(&tn);
        }
        if let Ok(code) = Code::new("f32_rounding") {
            report.warn(&code, None, &UntrustedText::new(&format!("max_abs_m={}", summary.precision.max_abs_m)));
        }
    }
}

/// `fid-io-reg` export writer for `mesh-gltf` (`export.mesh_gltf@1`).
#[derive(Debug, Clone)]
pub struct GltfWriter {
    format: FormatId,
    version: VersionToken,
}

impl GltfWriter {
    /// Constructs the first-party glTF 2.0 JSON writer (`1.0.0`).
    pub fn new() -> Result<Self, ExportError> {
        let format = gltf_format_id().map_err(|_| ExportError::Internal("invalid mesh-gltf format id"))?;
        let version = VersionToken::new("1.0.0").map_err(|_| ExportError::Internal("invalid gltf writer version"))?;
        Ok(Self { format, version })
    }
}

impl Writer for GltfWriter {
    type Source = Mesh;

    fn format(&self) -> &FormatId {
        &self.format
    }

    fn version(&self) -> &VersionToken {
        &self.version
    }

    fn options(&self, given: &CValue) -> Result<CValue, &'static str> {
        let parsed = parse_export_opts(given)?;
        Ok(CValue::Obj(BTreeMap::from([
            ("colours".to_string(), CValue::Bool(parsed.include_colours)),
            ("normals".to_string(), CValue::Bool(parsed.include_normals)),
        ])))
    }

    fn write(
        &self,
        src: &Mesh,
        opts: &CValue,
        sink: &mut dyn ByteSink,
        report: &mut ReportBuilder,
    ) -> Result<(), IoError> {
        let parsed = parse_export_opts(opts)
            .map_err(|_| IoError::Malformed { at: Position::byte(0), reason: "invalid_export_options" })?;
        let summary = write_gltf(src, &parsed, sink)?;
        record_f32_rounding(&summary, report);
        Ok(())
    }
}

/// Builds the `import.mesh_glb@1` command on the `fid-io-reg` import skeleton.
pub fn import_mesh_glb_command() -> Result<ImportCommand<GlbReader>, ImportError> {
    ImportCommand::new(GlbReader::new()?, &[])
}

/// Builds the `export.mesh_glb@1` command on the `fid-io-reg` export skeleton.
pub fn export_mesh_glb_command() -> Result<ExportCommand<GlbWriter>, ExportError> {
    ExportCommand::new(GlbWriter::new()?, &[])
}

/// Builds the `import.mesh_gltf@1` command on the `fid-io-reg` import skeleton.
pub fn import_mesh_gltf_command() -> Result<ImportCommand<GltfReader>, ImportError> {
    ImportCommand::new(GltfReader::new()?, &[])
}

/// Builds the `export.mesh_gltf@1` command on the `fid-io-reg` export skeleton.
pub fn export_mesh_gltf_command() -> Result<ExportCommand<GltfWriter>, ExportError> {
    ExportCommand::new(GltfWriter::new()?, &[])
}

/// Builds the registry [`CommandDef`]s for `import.mesh_glb@1` and `export.mesh_glb@1`.
pub fn glb_command_defs(reg: &Registry) -> Result<Vec<CommandDef>, String> {
    let fmt = glb_format_id().map_err(|e| e.to_string())?;
    let imp = import::command::format_def(reg, &fmt, &[]).map_err(|e| e.to_string())?;
    let exp = export::command::format_def(reg, &fmt, &[]).map_err(|e| e.to_string())?;
    Ok(vec![imp, exp])
}

/// Builds the registry [`CommandDef`]s for `import.mesh_gltf@1` and `export.mesh_gltf@1`.
pub fn gltf_command_defs(reg: &Registry) -> Result<Vec<CommandDef>, String> {
    let fmt = gltf_format_id().map_err(|e| e.to_string())?;
    let imp = import::command::format_def(reg, &fmt, &[]).map_err(|e| e.to_string())?;
    let exp = export::command::format_def(reg, &fmt, &[]).map_err(|e| e.to_string())?;
    Ok(vec![imp, exp])
}
