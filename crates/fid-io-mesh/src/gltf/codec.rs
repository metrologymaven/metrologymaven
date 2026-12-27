//! glTF 2.0 / GLB scene-graph decoding and deterministic encoding.

use crate::attrs::ScalarColumn;
use crate::builder::{MeshBuilder, SourcePrecision};
use crate::digest::{bounded_untrusted, MAX_UNTRUSTED_TEXT_BYTES};
use crate::error::MeshBuildError;
use crate::gltf::base64::{decode_gltf_data_uri, encode_base64};
use crate::gltf::glb::{encode_glb, parse_glb, slice_glb_bin};
use crate::gltf::json::{as_arr, as_bool, as_f64_array, as_obj, as_str, as_u64_exact, as_usize_exact, parse_gltf_json};
use crate::gltf::math::{
    mul_mat4, transform_normal, transform_point, trs_to_mat4, upper3x3_det_sign, validate_affine_matrix, Mat4, IDENTITY,
};
use crate::gltf::{GltfExportOptions, GltfExportSummary, GltfImportResult, GltfReadOptions};
use crate::precision::f32_rounding_report;
use core::mem::size_of;
use fid_canon::CValue;
use fid_geo_frame::LengthUnit;
use fid_geo_types::{FrameRef, Mesh};
use fid_io_reg::env::export::ByteSink;
use fid_io_reg::prov::{resolve_unit, to_metres, UnitResolution};
use fid_io_reg::{Budget, IoError, LimitKind, Position};
use std::collections::BTreeMap;

/// Clean generator tag with zero sibling `Contains` trigger tokens.
const GLTF_GENERATOR: &str = "metrology-maven fid-io-mesh";
const MAX_EXTENSIONS_USED: usize = 64;
const MAX_META_LEN: usize = MAX_UNTRUSTED_TEXT_BYTES;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ComponentType {
    Byte,
    UnsignedByte,
    Short,
    UnsignedShort,
    UnsignedInt,
    Float,
}

impl ComponentType {
    fn from_code(code: u64, at: Position) -> Result<Self, IoError> {
        match code {
            5120 => Ok(Self::Byte),
            5121 => Ok(Self::UnsignedByte),
            5122 => Ok(Self::Short),
            5123 => Ok(Self::UnsignedShort),
            5125 => Ok(Self::UnsignedInt),
            5126 => Ok(Self::Float),
            _ => Err(IoError::Malformed { at, reason: "invalid_component_type" }),
        }
    }

    const fn byte_size(self) -> u64 {
        match self {
            Self::Byte | Self::UnsignedByte => 1,
            Self::Short | Self::UnsignedShort => 2,
            Self::UnsignedInt | Self::Float => 4,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AccessorType {
    Scalar,
    Vec2,
    Vec3,
    Vec4,
    Mat2,
    Mat3,
    Mat4,
}

impl AccessorType {
    fn from_name(name: &str, at: Position) -> Result<Self, IoError> {
        match name {
            "SCALAR" => Ok(Self::Scalar),
            "VEC2" => Ok(Self::Vec2),
            "VEC3" => Ok(Self::Vec3),
            "VEC4" => Ok(Self::Vec4),
            "MAT2" => Ok(Self::Mat2),
            "MAT3" => Ok(Self::Mat3),
            "MAT4" => Ok(Self::Mat4),
            _ => Err(IoError::Malformed { at, reason: "invalid_accessor_type" }),
        }
    }

    const fn elem_bytes(self, comp_size: u64) -> u64 {
        match self {
            Self::Scalar => comp_size,
            Self::Vec2 => 2 * comp_size,
            Self::Vec3 => 3 * comp_size,
            Self::Vec4 => 4 * comp_size,
            Self::Mat2 => {
                let col_stride = (2 * comp_size + 3) & !3;
                col_stride + 2 * comp_size
            }
            Self::Mat3 => {
                let col_stride = (3 * comp_size + 3) & !3;
                2 * col_stride + 3 * comp_size
            }
            Self::Mat4 => 16 * comp_size,
        }
    }

    /// Tightly-packed inter-element byte stride per glTF 2.0 / ISO/IEC 12113:2022 §3.6.2.4
    /// (pads `MAT2`/`MAT3` column groups to 4-byte boundaries).
    const fn packed_stride(self, comp_size: u64) -> u64 {
        match self {
            Self::Mat2 => {
                let col_stride = (2 * comp_size + 3) & !3;
                2 * col_stride
            }
            Self::Mat3 => {
                let col_stride = (3 * comp_size + 3) & !3;
                3 * col_stride
            }
            _ => self.elem_bytes(comp_size),
        }
    }
}

enum BufferBacking<'a> {
    Borrowed(&'a [u8]),
    Owned(Vec<u8>),
}

impl BufferBacking<'_> {
    fn as_slice(&self) -> &[u8] {
        match self {
            Self::Borrowed(s) => s,
            Self::Owned(v) => v.as_slice(),
        }
    }
}

struct BufferView {
    buffer: usize,
    byte_offset: u64,
    byte_length: u64,
    byte_stride: Option<u64>,
}

struct Accessor {
    buffer_view: usize,
    component_type: ComponentType,
    accessor_type: AccessorType,
    count: u64,
    normalized: bool,
    stride: u64,
    abs_offset: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PrimMode {
    Points,
    Triangles,
    TriangleStrip,
    TriangleFan,
}

impl PrimMode {
    fn from_code(code: u64, at: Position) -> Result<Self, IoError> {
        match code {
            0 => Ok(Self::Points),
            4 => Ok(Self::Triangles),
            5 => Ok(Self::TriangleStrip),
            6 => Ok(Self::TriangleFan),
            _ => Err(IoError::Malformed { at, reason: "unsupported_primitive_mode" }),
        }
    }

    const fn is_points(self) -> bool {
        matches!(self, Self::Points)
    }
}

struct Primitive {
    mode: PrimMode,
    position: usize,
    normal: Option<usize>,
    color: Option<usize>,
    indices: Option<usize>,
}

struct ParsedMesh {
    primitives: Vec<Primitive>,
}

struct ParsedNode {
    children: Vec<usize>,
    mesh: Option<usize>,
    local_mat: Mat4,
}

struct MeshInstance {
    mesh_idx: usize,
    world_mat: Mat4,
    neg_det: bool,
    singular: bool,
}

struct DocSource<'a> {
    json_bytes: &'a [u8],
    json_base: u64,
    bin_chunk: Option<(&'a [u8], u64)>,
    unknown_glb_chunks: u64,
    is_glb: bool,
}

struct EmitCtx<'a> {
    buffers: &'a [BufferBacking<'a>],
    buffer_views: &'a [BufferView],
    accessors: &'a [Accessor],
    unit: UnitResolution,
    emit_normals: bool,
    emit_colours: bool,
    emit_alpha: bool,
    at: Position,
}

struct EmitState<'a> {
    builder: &'a mut MeshBuilder,
    alpha_col: &'a mut Vec<u8>,
    global_face_idx: &'a mut u64,
    budget: &'a mut Budget,
}

struct PrimBuffers<'a> {
    pos_acc: &'a Accessor,
    pos_buf: &'a [u8],
    norm_ctx: Option<(&'a Accessor, &'a [u8])>,
    color_ctx: Option<(&'a Accessor, &'a [u8])>,
}

fn alloc_vec<T>(len: usize, budget: &mut Budget, at: Position) -> Result<Vec<T>, IoError> {
    let bytes =
        u64::try_from(len).unwrap_or(u64::MAX).saturating_mul(u64::try_from(size_of::<T>()).unwrap_or(u64::MAX));
    budget.charge_alloc(bytes, at)?;
    let mut v = Vec::new();
    v.try_reserve_exact(len).map_err(|_| IoError::LimitExceeded {
        limit: LimitKind::Alloc,
        value: budget.limits().alloc(),
        at,
    })?;
    Ok(v)
}

fn push_budgeted<T>(vec: &mut Vec<T>, val: T, budget: &mut Budget, at: Position) -> Result<(), IoError> {
    if vec.len() == vec.capacity() {
        let grow_by = if vec.capacity() == 0 { 16 } else { vec.capacity() };
        let bytes = u64::try_from(grow_by)
            .unwrap_or(u64::MAX)
            .saturating_mul(u64::try_from(size_of::<T>()).unwrap_or(u64::MAX));
        budget.charge_alloc(bytes, at)?;
        vec.try_reserve(grow_by).map_err(|_| IoError::LimitExceeded {
            limit: LimitKind::Alloc,
            value: budget.limits().alloc(),
            at,
        })?;
    }
    vec.push(val);
    Ok(())
}

fn parse_version_pair(s: &str) -> Option<(u32, u32)> {
    let (maj, min) = s.split_once('.')?;
    if maj.is_empty()
        || min.is_empty()
        || !maj.bytes().all(|b| b.is_ascii_digit())
        || !min.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    Some((maj.parse::<u32>().ok()?, min.parse::<u32>().ok()?))
}

fn inc_dropped(dropped: &mut BTreeMap<&'static str, u64>, key: &'static str, delta: u64) {
    if delta == 0 {
        return;
    }
    let entry = dropped.entry(key).or_insert(0);
    *entry = entry.saturating_add(delta);
}

fn read_f32_le(buf: &[u8], off: u64, at: Position) -> Result<f32, IoError> {
    let start = usize::try_from(off).map_err(|_| IoError::Malformed { at, reason: "accessor_out_of_bounds" })?;
    let end = start.checked_add(4).ok_or(IoError::Malformed { at, reason: "accessor_out_of_bounds" })?;
    let raw: [u8; 4] = buf
        .get(start..end)
        .and_then(|s| s.try_into().ok())
        .ok_or(IoError::Malformed { at, reason: "accessor_out_of_bounds" })?;
    Ok(f32::from_le_bytes(raw))
}

fn read_u16_le(buf: &[u8], off: u64, at: Position) -> Result<u16, IoError> {
    let start = usize::try_from(off).map_err(|_| IoError::Malformed { at, reason: "accessor_out_of_bounds" })?;
    let end = start.checked_add(2).ok_or(IoError::Malformed { at, reason: "accessor_out_of_bounds" })?;
    let raw: [u8; 2] = buf
        .get(start..end)
        .and_then(|s| s.try_into().ok())
        .ok_or(IoError::Malformed { at, reason: "accessor_out_of_bounds" })?;
    Ok(u16::from_le_bytes(raw))
}

fn read_u32_le_at(buf: &[u8], off: u64, at: Position) -> Result<u32, IoError> {
    let start = usize::try_from(off).map_err(|_| IoError::Malformed { at, reason: "accessor_out_of_bounds" })?;
    let end = start.checked_add(4).ok_or(IoError::Malformed { at, reason: "accessor_out_of_bounds" })?;
    let raw: [u8; 4] = buf
        .get(start..end)
        .and_then(|s| s.try_into().ok())
        .ok_or(IoError::Malformed { at, reason: "accessor_out_of_bounds" })?;
    Ok(u32::from_le_bytes(raw))
}

fn read_u8_at(buf: &[u8], off: u64, at: Position) -> Result<u8, IoError> {
    let start = usize::try_from(off).map_err(|_| IoError::Malformed { at, reason: "accessor_out_of_bounds" })?;
    buf.get(start).copied().ok_or(IoError::Malformed { at, reason: "accessor_out_of_bounds" })
}

fn read_index(acc: &Accessor, buf: &[u8], elem_idx: u64, at: Position) -> Result<u64, IoError> {
    let off = elem_idx
        .checked_mul(acc.stride)
        .and_then(|d| acc.abs_offset.checked_add(d))
        .ok_or(IoError::Malformed { at, reason: "accessor_out_of_bounds" })?;
    match acc.component_type {
        ComponentType::UnsignedByte => {
            let v = read_u8_at(buf, off, at)?;
            if v == u8::MAX {
                return Err(IoError::Malformed { at, reason: "primitive_restart_index" });
            }
            Ok(u64::from(v))
        }
        ComponentType::UnsignedShort => {
            let v = read_u16_le(buf, off, at)?;
            if v == u16::MAX {
                return Err(IoError::Malformed { at, reason: "primitive_restart_index" });
            }
            Ok(u64::from(v))
        }
        ComponentType::UnsignedInt => {
            let v = read_u32_le_at(buf, off, at)?;
            if v == u32::MAX {
                return Err(IoError::Malformed { at, reason: "primitive_restart_index" });
            }
            Ok(u64::from(v))
        }
        _ => Err(IoError::Malformed { at, reason: "invalid_indices_accessor" }),
    }
}

fn f32_colour_to_u8(v: f32, at: Position) -> Result<u8, IoError> {
    if !v.is_finite() {
        return Err(IoError::Malformed { at, reason: "invalid_color_accessor" });
    }
    let clamped = f64::from(v).clamp(0.0, 1.0);
    Ok((clamped * 255.0 + 0.5).floor() as u8)
}

fn u16_colour_to_u8(v: u16) -> u8 {
    ((u32::from(v) * 255 + 32_767) / 65_535) as u8
}

fn read_color_rgba(acc: &Accessor, buf: &[u8], elem_idx: u64, at: Position) -> Result<([u8; 3], Option<u8>), IoError> {
    let off = elem_idx
        .checked_mul(acc.stride)
        .and_then(|d| acc.abs_offset.checked_add(d))
        .ok_or(IoError::Malformed { at, reason: "accessor_out_of_bounds" })?;
    let has_alpha = acc.accessor_type == AccessorType::Vec4;
    match acc.component_type {
        ComponentType::Float => {
            let r = f32_colour_to_u8(read_f32_le(buf, off, at)?, at)?;
            let g = f32_colour_to_u8(read_f32_le(buf, off + 4, at)?, at)?;
            let b = f32_colour_to_u8(read_f32_le(buf, off + 8, at)?, at)?;
            let a = if has_alpha { Some(f32_colour_to_u8(read_f32_le(buf, off + 12, at)?, at)?) } else { None };
            Ok(([r, g, b], a))
        }
        ComponentType::UnsignedByte => {
            let r = read_u8_at(buf, off, at)?;
            let g = read_u8_at(buf, off + 1, at)?;
            let b = read_u8_at(buf, off + 2, at)?;
            let a = if has_alpha { Some(read_u8_at(buf, off + 3, at)?) } else { None };
            Ok(([r, g, b], a))
        }
        ComponentType::UnsignedShort => {
            let r = u16_colour_to_u8(read_u16_le(buf, off, at)?);
            let g = u16_colour_to_u8(read_u16_le(buf, off + 2, at)?);
            let b = u16_colour_to_u8(read_u16_le(buf, off + 4, at)?);
            let a = if has_alpha { Some(u16_colour_to_u8(read_u16_le(buf, off + 6, at)?)) } else { None };
            Ok(([r, g, b], a))
        }
        _ => Err(IoError::Malformed { at, reason: "invalid_color_accessor" }),
    }
}

/// Decodes a GLB 2.0 byte slice assuming input bytes were already charged to `budget`.
pub(crate) fn read_glb_slice_charged(
    bytes: &[u8],
    opts: &GltfReadOptions,
    frame: FrameRef,
    budget: &mut Budget,
) -> Result<GltfImportResult, MeshBuildError> {
    let chunks = parse_glb(bytes, budget)?;
    let src = DocSource {
        json_bytes: chunks.json,
        json_base: chunks.json_offset,
        bin_chunk: chunks.bin,
        unknown_glb_chunks: chunks.unknown_chunks,
        is_glb: true,
    };
    decode_gltf_document(&src, opts, frame, budget)
}

/// Decodes a JSON `.gltf` byte slice assuming input bytes were already charged to `budget`.
pub(crate) fn read_gltf_json_slice_charged(
    bytes: &[u8],
    opts: &GltfReadOptions,
    frame: FrameRef,
    budget: &mut Budget,
) -> Result<GltfImportResult, MeshBuildError> {
    let src = DocSource { json_bytes: bytes, json_base: 0, bin_chunk: None, unknown_glb_chunks: 0, is_glb: false };
    decode_gltf_document(&src, opts, frame, budget)
}

fn decode_gltf_document(
    src: &DocSource<'_>,
    opts: &GltfReadOptions,
    frame: FrameRef,
    budget: &mut Budget,
) -> Result<GltfImportResult, MeshBuildError> {
    let unit = resolve_unit(Some(LengthUnit::M), opts.unit, opts.override_unit)?;
    let at0 = Position::byte(src.json_base);
    let root = parse_gltf_json(src.json_bytes, src.json_base, budget)?;

    // 1. Validate `asset` (Khronos glTF 2.0 §3.12).
    let asset = root
        .get("asset")
        .ok_or(IoError::Malformed { at: at0, reason: "missing_asset" })
        .and_then(|v| as_obj(v, at0, "missing_asset"))?;
    let ver_str = asset
        .get("version")
        .ok_or(IoError::Malformed { at: at0, reason: "unsupported_gltf_version" })
        .and_then(|v| as_str(v, at0, "unsupported_gltf_version"))?;
    let Some((maj, _min)) = parse_version_pair(ver_str) else {
        return Err(IoError::Malformed { at: at0, reason: "unsupported_gltf_version" }.into());
    };
    if maj != 2 {
        return Err(IoError::Malformed { at: at0, reason: "unsupported_gltf_version" }.into());
    }
    if let Some(min_v) = asset.get("minVersion") {
        let min_s = as_str(min_v, at0, "unsupported_gltf_version")?;
        let Some((mmaj, mmin)) = parse_version_pair(min_s) else {
            return Err(IoError::Malformed { at: at0, reason: "unsupported_gltf_version" }.into());
        };
        if mmaj > 2 || (mmaj == 2 && mmin > 0) {
            return Err(IoError::Malformed { at: at0, reason: "unsupported_gltf_version" }.into());
        }
    }

    let generator = match asset.get("generator") {
        Some(v) => Some(bounded_untrusted(as_str(v, at0, "invalid_asset_field")?, MAX_META_LEN)),
        None => None,
    };
    let copyright = match asset.get("copyright") {
        Some(v) => Some(bounded_untrusted(as_str(v, at0, "invalid_asset_field")?, MAX_META_LEN)),
        None => None,
    };

    // 2. Extensions (glTF 2.0 §3.13): fail closed on any `extensionsRequired`.
    if let Some(req) = root.get("extensionsRequired") {
        let arr = as_arr(req, at0, "invalid_extensions_required")?;
        if !arr.is_empty() {
            return Err(IoError::Malformed { at: at0, reason: "unsupported_required_extension" }.into());
        }
    }
    let mut extensions_used = Vec::new();
    if let Some(used) = root.get("extensionsUsed") {
        let arr = as_arr(used, at0, "invalid_extensions_used")?;
        for (i, item) in arr.iter().enumerate() {
            let s = as_str(item, at0, "invalid_extensions_used")?;
            if i < MAX_EXTENSIONS_USED {
                extensions_used.push(bounded_untrusted(s, MAX_META_LEN));
            }
        }
    }

    let mut dropped_items: BTreeMap<&'static str, u64> = BTreeMap::new();
    for (field, label) in [
        ("images", "images"),
        ("textures", "textures"),
        ("samplers", "samplers"),
        ("materials", "materials"),
        ("cameras", "cameras"),
        ("animations", "animations"),
        ("skins", "skins"),
    ] {
        if let Some(val) = root.get(field) {
            let arr = as_arr(val, at0, "invalid_top_level_array")?;
            inc_dropped(&mut dropped_items, label, u64::try_from(arr.len()).unwrap_or(u64::MAX));
        }
    }

    // 3. Parse and materialize buffers (GLB BIN or embedded base64 data URI only; 0 FS/net).
    let buffers = parse_buffers(&root, src.bin_chunk, src.is_glb, budget, at0)?;

    // 4. Parse `bufferViews` and `accessors`.
    let buffer_views = parse_buffer_views(&root, &buffers, budget, at0)?;
    let accessors = parse_accessors(&root, &buffer_views, budget, at0)?;

    // 5. Parse `meshes` and their primitives.
    let meshes = parse_meshes(&root, &accessors, &buffer_views, &mut dropped_items, budget, at0)?;

    // 6. Parse `nodes` & `scenes`, enforce strict O(V + E) tree + cycle-free invariant.
    let nodes = parse_nodes(&root, meshes.len(), budget, at0)?;
    let instances = build_scene_instances(&root, &nodes, meshes.len(), budget, at0)?;

    // 7. Validate primitive mode consistency and attribute uniformity across instances.
    let mut has_points = false;
    let mut has_triangles = false;
    let mut total_prim_instances = 0u64;
    let mut all_normals = true;
    let mut any_normals = false;
    let mut all_colours = true;
    let mut any_colours = false;
    let mut all_alpha = true;
    let mut any_alpha = false;
    let mut neg_det_count = 0u64;

    for inst in &instances {
        if inst.neg_det {
            neg_det_count = neg_det_count.saturating_add(1);
        }
        let Some(mesh_def) = meshes.get(inst.mesh_idx) else {
            return Err(IoError::Malformed { at: at0, reason: "invalid_mesh_index" }.into());
        };
        for prim in &mesh_def.primitives {
            total_prim_instances = total_prim_instances.saturating_add(1);
            if prim.mode.is_points() {
                has_points = true;
            } else {
                has_triangles = true;
            }
            if prim.normal.is_some() {
                any_normals = true;
            } else {
                all_normals = false;
            }
            if let Some(c_idx) = prim.color {
                any_colours = true;
                let has_a = accessors.get(c_idx).is_some_and(|a| a.accessor_type == AccessorType::Vec4);
                if has_a {
                    any_alpha = true;
                } else {
                    all_alpha = false;
                }
            } else {
                all_colours = false;
                all_alpha = false;
            }
        }
    }
    if has_points && has_triangles {
        return Err(IoError::Malformed { at: at0, reason: "mixed_primitive_modes" }.into());
    }

    let emit_normals = total_prim_instances > 0 && all_normals;
    let emit_colours = total_prim_instances > 0 && all_colours;
    let emit_alpha = emit_colours && all_alpha;
    if any_normals && !emit_normals {
        inc_dropped(&mut dropped_items, "partial_normals", 1);
    }
    if any_colours && !emit_colours {
        inc_dropped(&mut dropped_items, "partial_colours", 1);
    }
    if any_alpha && !emit_alpha {
        inc_dropped(&mut dropped_items, "color_alpha", 1);
    }

    // 8. Emit geometry in exact deterministic order into `MeshBuilder`.
    let mut builder = MeshBuilder::new(SourcePrecision::F32);
    let mut alpha_col: Vec<u8> = Vec::new();
    let mut global_face_idx = 0u64;
    let ctx = EmitCtx {
        buffers: &buffers,
        buffer_views: &buffer_views,
        accessors: &accessors,
        unit,
        emit_normals,
        emit_colours,
        emit_alpha,
        at: at0,
    };

    for inst in &instances {
        let Some(mesh_def) = meshes.get(inst.mesh_idx) else {
            return Err(IoError::Malformed { at: at0, reason: "invalid_mesh_index" }.into());
        };
        for prim in &mesh_def.primitives {
            let mut state = EmitState {
                builder: &mut builder,
                alpha_col: &mut alpha_col,
                global_face_idx: &mut global_face_idx,
                budget,
            };
            emit_primitive(prim, inst, &ctx, &mut state)?;
        }
    }

    if emit_alpha && !alpha_col.is_empty() {
        builder.attrs_mut().custom.insert("alpha".to_string(), ScalarColumn::U8(alpha_col));
    }

    let built = builder.build(frame, budget, at0)?;
    Ok(GltfImportResult {
        built,
        unit,
        generator,
        copyright,
        extensions_used,
        negative_determinant_transforms: neg_det_count,
        unknown_glb_chunks: src.unknown_glb_chunks,
        dropped_items,
    })
}

fn parse_buffers<'a>(
    root: &BTreeMap<String, CValue>,
    bin_chunk: Option<(&'a [u8], u64)>,
    is_glb: bool,
    budget: &mut Budget,
    at: Position,
) -> Result<Vec<BufferBacking<'a>>, IoError> {
    let Some(buf_val) = root.get("buffers") else {
        return Ok(Vec::new());
    };
    let arr = as_arr(buf_val, at, "invalid_buffers")?;
    let mut out = alloc_vec(arr.len(), budget, at)?;
    for (idx, item) in arr.iter().enumerate() {
        budget.charge_elements(1, at)?;
        let obj = as_obj(item, at, "invalid_buffers")?;
        let byte_length = obj
            .get("byteLength")
            .ok_or(IoError::Malformed { at, reason: "invalid_buffer_byte_length" })
            .and_then(|v| as_u64_exact(v, at, "invalid_buffer_byte_length"))?;
        if byte_length == 0 {
            return Err(IoError::Malformed { at, reason: "invalid_buffer_byte_length" });
        }
        match obj.get("uri") {
            None => {
                if !is_glb || idx != 0 {
                    return Err(IoError::Malformed { at, reason: "missing_buffer_uri" });
                }
                let slice = slice_glb_bin(bin_chunk, byte_length, at)?;
                out.push(BufferBacking::Borrowed(slice));
            }
            Some(uri_val) => {
                let uri = as_str(uri_val, at, "invalid_buffer_uri")?;
                let decoded = decode_gltf_data_uri(uri, byte_length, budget, at)?;
                out.push(BufferBacking::Owned(decoded));
            }
        }
    }
    Ok(out)
}

fn parse_buffer_views(
    root: &BTreeMap<String, CValue>,
    buffers: &[BufferBacking<'_>],
    budget: &mut Budget,
    at: Position,
) -> Result<Vec<BufferView>, IoError> {
    let Some(bv_val) = root.get("bufferViews") else {
        return Ok(Vec::new());
    };
    let arr = as_arr(bv_val, at, "invalid_buffer_view")?;
    let mut out = alloc_vec(arr.len(), budget, at)?;
    for item in arr {
        budget.charge_elements(1, at)?;
        let obj = as_obj(item, at, "invalid_buffer_view")?;
        let buffer = obj
            .get("buffer")
            .ok_or(IoError::Malformed { at, reason: "invalid_buffer_index" })
            .and_then(|v| as_usize_exact(v, at, "invalid_buffer_index"))?;
        let Some(backing) = buffers.get(buffer) else {
            return Err(IoError::Malformed { at, reason: "invalid_buffer_index" });
        };
        let byte_offset = match obj.get("byteOffset") {
            Some(v) => as_u64_exact(v, at, "invalid_buffer_view")?,
            None => 0,
        };
        let byte_length = obj
            .get("byteLength")
            .ok_or(IoError::Malformed { at, reason: "invalid_buffer_view" })
            .and_then(|v| as_u64_exact(v, at, "invalid_buffer_view"))?;
        if byte_length == 0 {
            return Err(IoError::Malformed { at, reason: "invalid_buffer_view" });
        }
        let buf_len = u64::try_from(backing.as_slice().len()).unwrap_or(u64::MAX);
        let end = byte_offset
            .checked_add(byte_length)
            .ok_or(IoError::Malformed { at, reason: "buffer_view_out_of_bounds" })?;
        if end > buf_len {
            return Err(IoError::Malformed { at, reason: "buffer_view_out_of_bounds" });
        }
        let target = match obj.get("target") {
            Some(v) => {
                let code = as_u64_exact(v, at, "invalid_buffer_view_target")?;
                if code != 34_962 && code != 34_963 {
                    return Err(IoError::Malformed { at, reason: "invalid_buffer_view_target" });
                }
                Some(code)
            }
            None => None,
        };
        let byte_stride = match obj.get("byteStride") {
            Some(v) => {
                let s = as_u64_exact(v, at, "invalid_byte_stride")?;
                if !(4..=252).contains(&s) || s % 4 != 0 || target == Some(34_963) {
                    return Err(IoError::Malformed { at, reason: "invalid_byte_stride" });
                }
                Some(s)
            }
            None => None,
        };
        out.push(BufferView { buffer, byte_offset, byte_length, byte_stride });
    }
    Ok(out)
}

fn parse_accessors(
    root: &BTreeMap<String, CValue>,
    buffer_views: &[BufferView],
    budget: &mut Budget,
    at: Position,
) -> Result<Vec<Accessor>, IoError> {
    let Some(acc_val) = root.get("accessors") else {
        return Ok(Vec::new());
    };
    let arr = as_arr(acc_val, at, "invalid_accessor")?;
    let mut out = alloc_vec(arr.len(), budget, at)?;
    for item in arr {
        budget.charge_elements(1, at)?;
        let obj = as_obj(item, at, "invalid_accessor")?;
        if let Some(sparse) = obj.get("sparse") {
            if matches!(sparse, CValue::Null) {
                return Err(IoError::Malformed { at, reason: "invalid_accessor" });
            }
            return Err(IoError::Malformed { at, reason: "unsupported_sparse_accessor" });
        }
        let buffer_view = obj
            .get("bufferView")
            .ok_or(IoError::Malformed { at, reason: "missing_buffer_view" })
            .and_then(|v| as_usize_exact(v, at, "invalid_buffer_view_index"))?;
        let Some(bv) = buffer_views.get(buffer_view) else {
            return Err(IoError::Malformed { at, reason: "invalid_buffer_view_index" });
        };
        let byte_offset = match obj.get("byteOffset") {
            Some(v) => as_u64_exact(v, at, "invalid_accessor")?,
            None => 0,
        };
        let comp_code = obj
            .get("componentType")
            .ok_or(IoError::Malformed { at, reason: "invalid_component_type" })
            .and_then(|v| as_u64_exact(v, at, "invalid_component_type"))?;
        let component_type = ComponentType::from_code(comp_code, at)?;
        let type_str = obj
            .get("type")
            .ok_or(IoError::Malformed { at, reason: "invalid_accessor_type" })
            .and_then(|v| as_str(v, at, "invalid_accessor_type"))?;
        let accessor_type = AccessorType::from_name(type_str, at)?;
        let count = obj
            .get("count")
            .ok_or(IoError::Malformed { at, reason: "invalid_accessor_count" })
            .and_then(|v| as_u64_exact(v, at, "invalid_accessor_count"))?;
        if count == 0 {
            return Err(IoError::Malformed { at, reason: "invalid_accessor_count" });
        }
        let normalized = match obj.get("normalized") {
            Some(v) => as_bool(v, at, "invalid_accessor")?,
            None => false,
        };

        let comp_size = component_type.byte_size();
        let elem_size = accessor_type.elem_bytes(comp_size);
        let packed_stride = accessor_type.packed_stride(comp_size);
        let abs_offset = bv
            .byte_offset
            .checked_add(byte_offset)
            .ok_or(IoError::Malformed { at, reason: "accessor_out_of_bounds" })?;
        if byte_offset % comp_size != 0 || abs_offset % comp_size != 0 {
            return Err(IoError::Malformed { at, reason: "misaligned_accessor" });
        }
        let stride = bv.byte_stride.unwrap_or(packed_stride);
        if stride < packed_stride || stride % comp_size != 0 {
            return Err(IoError::Malformed { at, reason: "invalid_byte_stride" });
        }
        let span = (count - 1)
            .checked_mul(stride)
            .and_then(|s| s.checked_add(elem_size))
            .ok_or(IoError::Malformed { at, reason: "accessor_out_of_bounds" })?;
        let end = byte_offset.checked_add(span).ok_or(IoError::Malformed { at, reason: "accessor_out_of_bounds" })?;
        if end > bv.byte_length {
            return Err(IoError::Malformed { at, reason: "accessor_out_of_bounds" });
        }

        out.push(Accessor { buffer_view, component_type, accessor_type, count, normalized, stride, abs_offset });
    }
    Ok(out)
}

fn parse_meshes(
    root: &BTreeMap<String, CValue>,
    accessors: &[Accessor],
    buffer_views: &[BufferView],
    dropped_items: &mut BTreeMap<&'static str, u64>,
    budget: &mut Budget,
    at: Position,
) -> Result<Vec<ParsedMesh>, IoError> {
    let Some(mesh_val) = root.get("meshes") else {
        return Ok(Vec::new());
    };
    let arr = as_arr(mesh_val, at, "invalid_meshes")?;
    let mut out = alloc_vec(arr.len(), budget, at)?;
    for item in arr {
        budget.charge_elements(1, at)?;
        let obj = as_obj(item, at, "invalid_meshes")?;
        let prims_arr = obj
            .get("primitives")
            .ok_or(IoError::Malformed { at, reason: "missing_primitives" })
            .and_then(|v| as_arr(v, at, "missing_primitives"))?;
        let mut primitives = alloc_vec(prims_arr.len(), budget, at)?;
        for prim_val in prims_arr {
            budget.charge_elements(1, at)?;
            let prim_obj = as_obj(prim_val, at, "invalid_primitive")?;
            if let Some(targets) = prim_obj.get("targets") {
                let t_arr = as_arr(targets, at, "invalid_primitive")?;
                if !t_arr.is_empty() {
                    return Err(IoError::Malformed { at, reason: "unsupported_morph_targets" });
                }
            }
            let mode = match prim_obj.get("mode") {
                Some(v) => PrimMode::from_code(as_u64_exact(v, at, "unsupported_primitive_mode")?, at)?,
                None => PrimMode::Triangles,
            };
            let attrs = prim_obj
                .get("attributes")
                .ok_or(IoError::Malformed { at, reason: "missing_position" })
                .and_then(|v| as_obj(v, at, "missing_position"))?;

            let pos_idx = attrs
                .get("POSITION")
                .ok_or(IoError::Malformed { at, reason: "missing_position" })
                .and_then(|v| as_usize_exact(v, at, "invalid_position_accessor"))?;
            let Some(pos_acc) = accessors.get(pos_idx) else {
                return Err(IoError::Malformed { at, reason: "invalid_position_accessor" });
            };
            if pos_acc.accessor_type != AccessorType::Vec3
                || pos_acc.component_type != ComponentType::Float
                || pos_acc.normalized
            {
                return Err(IoError::Malformed { at, reason: "invalid_position_accessor" });
            }

            let normal = match attrs.get("NORMAL") {
                Some(v) => {
                    let n_idx = as_usize_exact(v, at, "invalid_normal_accessor")?;
                    let Some(n_acc) = accessors.get(n_idx) else {
                        return Err(IoError::Malformed { at, reason: "invalid_normal_accessor" });
                    };
                    if n_acc.accessor_type != AccessorType::Vec3
                        || n_acc.component_type != ComponentType::Float
                        || n_acc.normalized
                        || n_acc.count != pos_acc.count
                    {
                        return Err(IoError::Malformed { at, reason: "invalid_normal_accessor" });
                    }
                    Some(n_idx)
                }
                None => None,
            };

            let color = match attrs.get("COLOR_0") {
                Some(v) => {
                    let c_idx = as_usize_exact(v, at, "invalid_color_accessor")?;
                    let Some(c_acc) = accessors.get(c_idx) else {
                        return Err(IoError::Malformed { at, reason: "invalid_color_accessor" });
                    };
                    let type_ok = matches!(c_acc.accessor_type, AccessorType::Vec3 | AccessorType::Vec4);
                    let comp_ok = match c_acc.component_type {
                        ComponentType::Float => !c_acc.normalized,
                        ComponentType::UnsignedByte | ComponentType::UnsignedShort => c_acc.normalized,
                        _ => false,
                    };
                    if !type_ok || !comp_ok || c_acc.count != pos_acc.count {
                        return Err(IoError::Malformed { at, reason: "invalid_color_accessor" });
                    }
                    Some(c_idx)
                }
                None => None,
            };

            for key in attrs.keys() {
                match key.as_str() {
                    "POSITION" | "NORMAL" | "COLOR_0" => {}
                    k if k.starts_with("TEXCOORD_") => inc_dropped(dropped_items, "texcoord", 1),
                    "TANGENT" => inc_dropped(dropped_items, "tangent", 1),
                    _ => inc_dropped(dropped_items, "other_attributes", 1),
                }
            }

            let indices = match prim_obj.get("indices") {
                Some(v) => {
                    let i_idx = as_usize_exact(v, at, "invalid_indices_accessor")?;
                    let Some(i_acc) = accessors.get(i_idx) else {
                        return Err(IoError::Malformed { at, reason: "invalid_indices_accessor" });
                    };
                    let comp_ok = matches!(
                        i_acc.component_type,
                        ComponentType::UnsignedByte | ComponentType::UnsignedShort | ComponentType::UnsignedInt
                    );
                    let bv_has_stride = buffer_views.get(i_acc.buffer_view).is_some_and(|bv| bv.byte_stride.is_some());
                    if i_acc.accessor_type != AccessorType::Scalar || !comp_ok || i_acc.normalized || bv_has_stride {
                        return Err(IoError::Malformed { at, reason: "invalid_indices_accessor" });
                    }
                    Some(i_idx)
                }
                None => None,
            };

            primitives.push(Primitive { mode, position: pos_idx, normal, color, indices });
        }
        out.push(ParsedMesh { primitives });
    }
    Ok(out)
}

fn parse_nodes(
    root: &BTreeMap<String, CValue>,
    mesh_count: usize,
    budget: &mut Budget,
    at: Position,
) -> Result<Vec<ParsedNode>, IoError> {
    let Some(nodes_val) = root.get("nodes") else {
        return Ok(Vec::new());
    };
    let arr = as_arr(nodes_val, at, "invalid_nodes")?;
    let mut out = alloc_vec(arr.len(), budget, at)?;
    for item in arr {
        budget.charge_elements(1, at)?;
        let obj = as_obj(item, at, "invalid_nodes")?;
        if let Some(skin) = obj.get("skin") {
            if matches!(skin, CValue::Null) {
                return Err(IoError::Malformed { at, reason: "invalid_nodes" });
            }
            return Err(IoError::Malformed { at, reason: "unsupported_skin" });
        }
        let has_mat = obj.contains_key("matrix");
        let has_trs = obj.contains_key("translation") || obj.contains_key("rotation") || obj.contains_key("scale");
        if has_mat && has_trs {
            return Err(IoError::Malformed { at, reason: "node_matrix_and_trs" });
        }
        let local_mat = if let Some(mv) = obj.get("matrix") {
            let m = as_f64_array::<16>(mv, at, "invalid_node_matrix")?;
            validate_affine_matrix(m, at)?
        } else if has_trs {
            let t = match obj.get("translation") {
                Some(v) => as_f64_array::<3>(v, at, "invalid_node_transform")?,
                None => [0.0, 0.0, 0.0],
            };
            let r = match obj.get("rotation") {
                Some(v) => as_f64_array::<4>(v, at, "invalid_node_rotation")?,
                None => [0.0, 0.0, 0.0, 1.0],
            };
            let s = match obj.get("scale") {
                Some(v) => as_f64_array::<3>(v, at, "invalid_node_transform")?,
                None => [1.0, 1.0, 1.0],
            };
            trs_to_mat4(t, r, s, at)?
        } else {
            IDENTITY
        };

        let mesh = match obj.get("mesh") {
            Some(v) => {
                let m = as_usize_exact(v, at, "invalid_mesh_index")?;
                if m >= mesh_count {
                    return Err(IoError::Malformed { at, reason: "invalid_mesh_index" });
                }
                Some(m)
            }
            None => None,
        };

        let children = match obj.get("children") {
            Some(v) => {
                let c_arr = as_arr(v, at, "invalid_node_children")?;
                let mut kids = alloc_vec(c_arr.len(), budget, at)?;
                for kv in c_arr {
                    budget.charge_elements(1, at)?;
                    let c = as_usize_exact(kv, at, "invalid_node_children")?;
                    if c >= arr.len() {
                        return Err(IoError::Malformed { at, reason: "invalid_node_children" });
                    }
                    kids.push(c);
                }
                kids
            }
            None => Vec::new(),
        };

        out.push(ParsedNode { children, mesh, local_mat });
    }
    Ok(out)
}

/// Validates glTF 2.0 §3.7.3.1 strict tree invariant (rejects shared children,
/// duplicate children, DAG exponential bombs, and cycles in `O(V + E)`), then runs an
/// iterative DFS pre-order traversal enforcing `budget.limits().depth()`.
fn build_scene_instances(
    root: &BTreeMap<String, CValue>,
    nodes: &[ParsedNode],
    mesh_count: usize,
    budget: &mut Budget,
    at: Position,
) -> Result<Vec<MeshInstance>, IoError> {
    let n_nodes = nodes.len();
    let mut parent_count = alloc_vec::<u32>(n_nodes, budget, at)?;
    parent_count.resize(n_nodes, 0);

    for node in nodes {
        for &child in &node.children {
            let Some(pc) = parent_count.get_mut(child) else {
                return Err(IoError::Malformed { at, reason: "invalid_node_children" });
            };
            *pc = pc.saturating_add(1);
            if *pc > 1 {
                return Err(IoError::Malformed { at, reason: "node_graph_cycle" });
            }
        }
    }

    // Validate all `scenes[*].nodes` indices in `O(V + sum |scenes[i].nodes|)` using a single
    // generation-stamped array and collect only the active scene's roots.
    let active_roots: Option<Vec<usize>> = if let Some(scenes_val) = root.get("scenes") {
        let scenes = as_arr(scenes_val, at, "invalid_scenes")?;
        let target_scene = if scenes.is_empty() {
            None
        } else {
            match root.get("scene") {
                Some(sv) => as_usize_exact(sv, at, "invalid_scene_index").ok().filter(|&i| i < scenes.len()),
                None => Some(0),
            }
        };
        let mut seen_scene: Option<Vec<u32>> = None;
        let mut selected_roots: Vec<usize> = Vec::new();
        for (scene_idx, scene_val) in scenes.iter().enumerate() {
            budget.charge_elements(1, at)?;
            let s_obj = as_obj(scene_val, at, "invalid_scenes")?;
            if let Some(nv) = s_obj.get("nodes") {
                let narr = as_arr(nv, at, "invalid_scenes")?;
                if !narr.is_empty() {
                    let stamp = scene_idx
                        .checked_add(1)
                        .and_then(|n| u32::try_from(n).ok())
                        .ok_or(IoError::LimitExceeded { limit: LimitKind::Elements, value: u64::from(u32::MAX), at })?;
                    let seen = match seen_scene.as_mut() {
                        Some(v) => v,
                        None => {
                            let mut v = alloc_vec::<u32>(n_nodes, budget, at)?;
                            v.resize(n_nodes, 0);
                            seen_scene.insert(v)
                        }
                    };
                    let keep = target_scene == Some(scene_idx);
                    if keep {
                        selected_roots = alloc_vec::<usize>(narr.len(), budget, at)?;
                    }
                    for rv in narr {
                        budget.charge_elements(1, at)?;
                        let idx = as_usize_exact(rv, at, "invalid_node_index")?;
                        let Some(slot) = seen.get_mut(idx) else {
                            return Err(IoError::Malformed { at, reason: "invalid_node_index" });
                        };
                        if *slot == stamp {
                            return Err(IoError::Malformed { at, reason: "node_graph_cycle" });
                        }
                        *slot = stamp;
                        if parent_count.get(idx).copied().unwrap_or(0) > 0 {
                            return Err(IoError::Malformed { at, reason: "node_graph_cycle" });
                        }
                        if keep {
                            selected_roots.push(idx);
                        }
                    }
                }
            }
        }
        if scenes.is_empty() {
            if root.contains_key("scene") {
                return Err(IoError::Malformed { at, reason: "invalid_scene_index" });
            }
            None
        } else {
            let scene_idx = match root.get("scene") {
                Some(sv) => as_usize_exact(sv, at, "invalid_scene_index")?,
                None => 0,
            };
            if scene_idx >= scenes.len() {
                return Err(IoError::Malformed { at, reason: "invalid_scene_index" });
            }
            Some(selected_roots)
        }
    } else {
        if root.contains_key("scene") {
            return Err(IoError::Malformed { at, reason: "invalid_scene_index" });
        }
        None
    };

    // Detect disjoint pure cycles (`0 -> 1 -> 0`) across ALL nodes in `O(V + E)` via
    // iterative reachability from all zero-in-degree roots.
    if n_nodes > 0 {
        let mut reachable = alloc_vec::<bool>(n_nodes, budget, at)?;
        reachable.resize(n_nodes, false);
        let mut queue = alloc_vec::<usize>(n_nodes, budget, at)?;
        for (idx, &pc) in parent_count.iter().enumerate() {
            if pc == 0 {
                push_budgeted(&mut queue, idx, budget, at)?;
            }
        }
        let mut visited_total = 0usize;
        while let Some(u) = queue.pop() {
            let Some(slot) = reachable.get_mut(u) else {
                return Err(IoError::Malformed { at, reason: "node_graph_cycle" });
            };
            if *slot {
                return Err(IoError::Malformed { at, reason: "node_graph_cycle" });
            }
            *slot = true;
            visited_total += 1;
            if let Some(node) = nodes.get(u) {
                for &c in &node.children {
                    push_budgeted(&mut queue, c, budget, at)?;
                }
            }
        }
        if visited_total != n_nodes {
            return Err(IoError::Malformed { at, reason: "node_graph_cycle" });
        }
    }

    let roots = match active_roots {
        Some(r) => r,
        None if !nodes.is_empty() => {
            let root_count = parent_count.iter().filter(|&&pc| pc == 0).count();
            let mut r = alloc_vec::<usize>(root_count, budget, at)?;
            for (idx, &pc) in parent_count.iter().enumerate() {
                if pc == 0 {
                    r.push(idx);
                }
            }
            r
        }
        None => {
            let mut instances = alloc_vec::<MeshInstance>(mesh_count, budget, at)?;
            for mesh_idx in 0..mesh_count {
                instances.push(MeshInstance { mesh_idx, world_mat: IDENTITY, neg_det: false, singular: false });
            }
            return Ok(instances);
        }
    };

    // Iterative DFS pre-order enforcing `budget.limits().depth()` and exact child order
    // with `O(depth)` ancestor stack memory (all buffer growth strictly budget-charged).
    struct DfsFrame {
        node_idx: usize,
        next_child: usize,
        world_mat: Mat4,
        chain_det_sign: i8,
    }

    let max_depth = budget.limits().depth();
    let mut visited = alloc_vec::<bool>(n_nodes, budget, at)?;
    visited.resize(n_nodes, false);
    let mut dfs_stack: Vec<DfsFrame> = Vec::new();
    let mut instances: Vec<MeshInstance> = Vec::new();

    for &root_idx in &roots {
        if 1u32 > max_depth {
            return Err(IoError::LimitExceeded { limit: LimitKind::Depth, value: u64::from(max_depth), at });
        }
        budget.charge_elements(1, at)?;
        let Some(vis) = visited.get_mut(root_idx) else {
            return Err(IoError::Malformed { at, reason: "invalid_node_index" });
        };
        if *vis {
            return Err(IoError::Malformed { at, reason: "node_graph_cycle" });
        }
        *vis = true;

        let Some(root_node) = nodes.get(root_idx) else {
            return Err(IoError::Malformed { at, reason: "invalid_node_index" });
        };
        let root_world = mul_mat4(&IDENTITY, &root_node.local_mat, at)?;
        let chain_det_sign = upper3x3_det_sign(&root_world);
        if let Some(mesh_idx) = root_node.mesh {
            let singular = chain_det_sign == 0;
            let neg_det = chain_det_sign < 0;
            push_budgeted(
                &mut instances,
                MeshInstance { mesh_idx, world_mat: root_world, neg_det, singular },
                budget,
                at,
            )?;
        }
        if !root_node.children.is_empty() {
            push_budgeted(
                &mut dfs_stack,
                DfsFrame { node_idx: root_idx, next_child: 0, world_mat: root_world, chain_det_sign },
                budget,
                at,
            )?;
        }

        while let Some(top) = dfs_stack.last_mut() {
            let Some(parent_node) = nodes.get(top.node_idx) else {
                return Err(IoError::Malformed { at, reason: "invalid_node_index" });
            };
            let Some(&child_idx) = parent_node.children.get(top.next_child) else {
                dfs_stack.pop();
                continue;
            };
            top.next_child = top.next_child.saturating_add(1);
            let parent_mat = top.world_mat;
            let parent_det_sign = top.chain_det_sign;
            let child_depth = u32::try_from(dfs_stack.len()).unwrap_or(u32::MAX).saturating_add(1);
            if child_depth > max_depth {
                return Err(IoError::LimitExceeded { limit: LimitKind::Depth, value: u64::from(max_depth), at });
            }
            budget.charge_elements(1, at)?;
            let Some(vis) = visited.get_mut(child_idx) else {
                return Err(IoError::Malformed { at, reason: "invalid_node_index" });
            };
            if *vis {
                return Err(IoError::Malformed { at, reason: "node_graph_cycle" });
            }
            *vis = true;

            let Some(child_node) = nodes.get(child_idx) else {
                return Err(IoError::Malformed { at, reason: "invalid_node_index" });
            };
            let world_mat = mul_mat4(&parent_mat, &child_node.local_mat, at)?;
            // Multiplicative identity `det(A * B) = det(A) * det(B)` prevents FP-noise
            // amplification on singular ancestors or underflowed intermediate transforms.
            let expected_sign = if parent_det_sign == 0 {
                0
            } else {
                let local_sign = upper3x3_det_sign(&child_node.local_mat);
                if local_sign == 0 {
                    0
                } else {
                    parent_det_sign * local_sign
                }
            };
            let chain_det_sign = if expected_sign == 0 {
                0
            } else {
                let ws = upper3x3_det_sign(&world_mat);
                if ws == expected_sign {
                    ws
                } else {
                    0
                }
            };
            if let Some(mesh_idx) = child_node.mesh {
                let singular = chain_det_sign == 0;
                let neg_det = chain_det_sign < 0;
                push_budgeted(&mut instances, MeshInstance { mesh_idx, world_mat, neg_det, singular }, budget, at)?;
            }
            if !child_node.children.is_empty() {
                push_budgeted(
                    &mut dfs_stack,
                    DfsFrame { node_idx: child_idx, next_child: 0, world_mat, chain_det_sign },
                    budget,
                    at,
                )?;
            }
        }
    }

    Ok(instances)
}

fn resolve_accessor_slice<'a>(
    ctx: &'a EmitCtx<'a>,
    acc_idx: usize,
    reason: &'static str,
) -> Result<(&'a Accessor, &'a [u8]), IoError> {
    let acc = ctx.accessors.get(acc_idx).ok_or(IoError::Malformed { at: ctx.at, reason })?;
    let bv = ctx
        .buffer_views
        .get(acc.buffer_view)
        .ok_or(IoError::Malformed { at: ctx.at, reason: "invalid_buffer_view_index" })?;
    let buf = ctx
        .buffers
        .get(bv.buffer)
        .map(BufferBacking::as_slice)
        .ok_or(IoError::Malformed { at: ctx.at, reason: "invalid_buffer_index" })?;
    Ok((acc, buf))
}

fn emit_primitive(
    prim: &Primitive,
    inst: &MeshInstance,
    ctx: &EmitCtx<'_>,
    state: &mut EmitState<'_>,
) -> Result<(), MeshBuildError> {
    let at = ctx.at;
    let (pos_acc, pos_buf) = resolve_accessor_slice(ctx, prim.position, "invalid_position_accessor")?;
    let norm_ctx = match prim.normal {
        Some(n_idx) => Some(resolve_accessor_slice(ctx, n_idx, "invalid_normal_accessor")?),
        None => None,
    };
    let color_ctx = match prim.color {
        Some(c_idx) => Some(resolve_accessor_slice(ctx, c_idx, "invalid_color_accessor")?),
        None => None,
    };
    let pbufs = PrimBuffers { pos_acc, pos_buf, norm_ctx, color_ctx };

    let base_vertex = state.builder.vertex_count();
    let pos_count = pos_acc.count;

    if prim.mode == PrimMode::Points {
        if let Some(i_idx) = prim.indices {
            let (i_acc, i_buf) = resolve_accessor_slice(ctx, i_idx, "invalid_indices_accessor")?;
            state.builder.reserve_vertices(i_acc.count, state.budget, at)?;
            if ctx.emit_alpha {
                state.budget.charge_alloc(i_acc.count, at)?;
                let add = usize::try_from(i_acc.count)
                    .map_err(|_| MeshBuildError::AllocationFailed { needed: i_acc.count })?;
                state
                    .alpha_col
                    .try_reserve(add)
                    .map_err(|_| MeshBuildError::AllocationFailed { needed: i_acc.count })?;
            }
            for k in 0..i_acc.count {
                let vi = read_index(i_acc, i_buf, k, at)?;
                if vi >= pos_count {
                    return Err(MeshBuildError::MalformedFace { face: k, vertex_index: vi, vertex_count: pos_count });
                }
                emit_one_vertex(vi, &pbufs, inst, ctx, state)?;
            }
            return Ok(());
        }
    }

    state.builder.reserve_vertices(pos_count, state.budget, at)?;
    if ctx.emit_alpha {
        state.budget.charge_alloc(pos_count, at)?;
        let add = usize::try_from(pos_count).map_err(|_| MeshBuildError::AllocationFailed { needed: pos_count })?;
        state.alpha_col.try_reserve(add).map_err(|_| MeshBuildError::AllocationFailed { needed: pos_count })?;
    }

    for vi in 0..pos_count {
        emit_one_vertex(vi, &pbufs, inst, ctx, state)?;
    }

    if prim.mode == PrimMode::Points {
        return Ok(());
    }

    let idx_ctx = match prim.indices {
        Some(i_idx) => Some(resolve_accessor_slice(ctx, i_idx, "invalid_indices_accessor")?),
        None => None,
    };

    let idx_count = idx_ctx.map_or(pos_count, |(a, _)| a.count);
    let tri_count = match prim.mode {
        PrimMode::Triangles => {
            if idx_count % 3 != 0 {
                return Err(IoError::Malformed { at, reason: "incomplete_triangle" }.into());
            }
            idx_count / 3
        }
        PrimMode::TriangleStrip | PrimMode::TriangleFan => {
            if idx_count < 3 {
                return Err(IoError::Malformed { at, reason: "incomplete_triangle" }.into());
            }
            idx_count - 2
        }
        PrimMode::Points => 0,
    };

    state.builder.reserve_faces(tri_count, state.budget, at)?;

    let fetch_local_index = |k: u64, face_for_err: u64| -> Result<u64, MeshBuildError> {
        let local = match idx_ctx {
            Some((i_acc, i_buf)) => read_index(i_acc, i_buf, k, at)?,
            None => k,
        };
        if local >= pos_count {
            return Err(MeshBuildError::MalformedFace {
                face: face_for_err,
                vertex_index: local,
                vertex_count: pos_count,
            });
        }
        base_vertex.checked_add(local).ok_or_else(|| IoError::Malformed { at, reason: "vertex_index_overflow" }.into())
    };

    match prim.mode {
        PrimMode::Triangles => {
            for t in 0..tri_count {
                let f_id = *state.global_face_idx;
                let a = fetch_local_index(t * 3, f_id)?;
                let b = fetch_local_index(t * 3 + 1, f_id)?;
                let c = fetch_local_index(t * 3 + 2, f_id)?;
                let tri = if inst.neg_det { [a, c, b] } else { [a, b, c] };
                state.builder.push_face_u64(tri, state.budget, at)?;
                *state.global_face_idx = state.global_face_idx.saturating_add(1);
            }
        }
        PrimMode::TriangleStrip => {
            for t in 0..tri_count {
                let f_id = *state.global_face_idx;
                let a = fetch_local_index(t, f_id)?;
                let b = fetch_local_index(t + 1, f_id)?;
                let c = fetch_local_index(t + 2, f_id)?;
                let flip = (t % 2 == 1) ^ inst.neg_det;
                let tri = if flip { [a, c, b] } else { [a, b, c] };
                state.builder.push_face_u64(tri, state.budget, at)?;
                *state.global_face_idx = state.global_face_idx.saturating_add(1);
            }
        }
        PrimMode::TriangleFan => {
            let v0 = fetch_local_index(0, *state.global_face_idx)?;
            for t in 0..tri_count {
                let f_id = *state.global_face_idx;
                let b = fetch_local_index(t + 1, f_id)?;
                let c = fetch_local_index(t + 2, f_id)?;
                let tri = if inst.neg_det { [v0, c, b] } else { [v0, b, c] };
                state.builder.push_face_u64(tri, state.budget, at)?;
                *state.global_face_idx = state.global_face_idx.saturating_add(1);
            }
        }
        PrimMode::Points => {}
    }

    Ok(())
}

fn emit_one_vertex(
    vi: u64,
    pbufs: &PrimBuffers<'_>,
    inst: &MeshInstance,
    ctx: &EmitCtx<'_>,
    state: &mut EmitState<'_>,
) -> Result<(), MeshBuildError> {
    let at = ctx.at;
    let global_v = state.builder.vertex_count();
    let off = vi
        .checked_mul(pbufs.pos_acc.stride)
        .and_then(|d| pbufs.pos_acc.abs_offset.checked_add(d))
        .ok_or(IoError::Malformed { at, reason: "accessor_out_of_bounds" })?;
    let x = f64::from(read_f32_le(pbufs.pos_buf, off, at)?);
    let y = f64::from(read_f32_le(pbufs.pos_buf, off + 4, at)?);
    let z = f64::from(read_f32_le(pbufs.pos_buf, off + 8, at)?);
    if !(x.is_finite() && y.is_finite() && z.is_finite()) {
        return Err(MeshBuildError::NonFiniteVertex { vertex: global_v });
    }
    let [tx, ty, tz] = transform_point(&inst.world_mat, [x, y, z]);
    if !(tx.is_finite() && ty.is_finite() && tz.is_finite()) {
        return Err(MeshBuildError::NonFiniteVertex { vertex: global_v });
    }
    let mx = to_metres(tx, ctx.unit.unit()).map_err(|_| MeshBuildError::NonFiniteVertex { vertex: global_v })?;
    let my = to_metres(ty, ctx.unit.unit()).map_err(|_| MeshBuildError::NonFiniteVertex { vertex: global_v })?;
    let mz = to_metres(tz, ctx.unit.unit()).map_err(|_| MeshBuildError::NonFiniteVertex { vertex: global_v })?;
    state.builder.push_vertex([mx, my, mz], state.budget, at)?;

    if let Some((n_acc, n_buf)) = pbufs.norm_ctx {
        let noff = vi
            .checked_mul(n_acc.stride)
            .and_then(|d| n_acc.abs_offset.checked_add(d))
            .ok_or(IoError::Malformed { at, reason: "accessor_out_of_bounds" })?;
        let nx = f64::from(read_f32_le(n_buf, noff, at)?);
        let ny = f64::from(read_f32_le(n_buf, noff + 4, at)?);
        let nz = f64::from(read_f32_le(n_buf, noff + 8, at)?);
        if !nx.is_finite() || !ny.is_finite() || !nz.is_finite() {
            return Err(IoError::Malformed { at, reason: "invalid_normal" }.into());
        }
        let in_len_sq = nx * nx + ny * ny + nz * nz;
        if !in_len_sq.is_finite() || in_len_sq <= 1e-24 {
            return Err(IoError::Malformed { at, reason: "invalid_normal" }.into());
        }
        if inst.singular {
            return Err(IoError::Malformed { at, reason: "degenerate_normal_transform" }.into());
        }
        let unit_n = transform_normal(&inst.world_mat, [nx, ny, nz], at)?;
        if ctx.emit_normals {
            state.builder.attrs_mut().push_normal(unit_n, state.budget, at)?;
        }
    }

    if let Some((c_acc, c_buf)) = pbufs.color_ctx {
        let (rgb, alpha) = read_color_rgba(c_acc, c_buf, vi, at)?;
        if ctx.emit_colours {
            state.builder.attrs_mut().push_colour(rgb, state.budget, at)?;
        }
        if ctx.emit_alpha {
            state.alpha_col.push(alpha.unwrap_or(255));
        }
    }

    Ok(())
}

// ------------------------------------------------------------------ writers

fn normalize_f32(v: f64, at: Position) -> Result<f32, IoError> {
    if !v.is_finite() {
        return Err(IoError::Malformed { at, reason: "non_finite_coordinate" });
    }
    let f = v as f32;
    if !f.is_finite() {
        return Err(IoError::Malformed { at, reason: "non_finite_coordinate" });
    }
    Ok(if f == 0.0 { 0.0f32 } else { f })
}

struct EncodedGltfParts {
    json_map: BTreeMap<String, CValue>,
    bin: Vec<u8>,
    vertices: u64,
    faces: u64,
}

fn encode_mesh_parts(mesh: &Mesh, opts: &GltfExportOptions) -> Result<EncodedGltfParts, IoError> {
    let at0 = Position::byte(0);
    let v_count = mesh.vertex_count();
    let f_count = mesh.triangle_count();
    if v_count >= u64::from(u32::MAX) {
        return Err(IoError::LimitExceeded { limit: LimitKind::Elements, value: u64::from(u32::MAX - 1), at: at0 });
    }

    let normals_src = if opts.include_normals { mesh.vertex_attrs().normal.as_ref() } else { None };
    let colours_src = if opts.include_colours { mesh.vertex_attrs().colour.as_ref() } else { None };

    // Atomic pre-validation before allocating or emitting any bytes.
    for i in 0..v_count {
        let [x, y, z] = mesh.vertex(i).ok_or(IoError::Malformed { at: at0, reason: "vertex_missing" })?;
        let _ = normalize_f32(x, at0)?;
        let _ = normalize_f32(y, at0)?;
        let _ = normalize_f32(z, at0)?;
        if let Some([nx_col, ny_col, nz_col]) = normals_src {
            let idx = usize::try_from(i).map_err(|_| IoError::Malformed { at: at0, reason: "vertex_missing" })?;
            let nx = nx_col.get(idx).copied().ok_or(IoError::Malformed { at: at0, reason: "normal_missing" })?;
            let ny = ny_col.get(idx).copied().ok_or(IoError::Malformed { at: at0, reason: "normal_missing" })?;
            let nz = nz_col.get(idx).copied().ok_or(IoError::Malformed { at: at0, reason: "normal_missing" })?;
            let _ = normalize_f32(nx, at0)?;
            let _ = normalize_f32(ny, at0)?;
            let _ = normalize_f32(nz, at0)?;
        }
    }
    for [a, b, c] in mesh.triangles() {
        if a >= v_count || b >= v_count || c >= v_count {
            return Err(IoError::Malformed { at: at0, reason: "face_index_out_of_range" });
        }
    }

    let asset = CValue::Obj(BTreeMap::from([
        ("generator".to_string(), CValue::Str(GLTF_GENERATOR.to_string())),
        ("version".to_string(), CValue::Str("2.0".to_string())),
    ]));

    if v_count == 0 {
        let json_map = BTreeMap::from([
            ("asset".to_string(), asset),
            ("scene".to_string(), CValue::Num(0.0)),
            (
                "scenes".to_string(),
                CValue::Arr(vec![CValue::Obj(BTreeMap::from([("nodes".to_string(), CValue::Arr(Vec::new()))]))]),
            ),
        ]);
        return Ok(EncodedGltfParts { json_map, bin: Vec::new(), vertices: 0, faces: 0 });
    }

    let mut bin: Vec<u8> = Vec::new();
    let mut buffer_views: Vec<CValue> = Vec::new();
    let mut accessors: Vec<CValue> = Vec::new();
    let mut attributes: BTreeMap<String, CValue> = BTreeMap::new();

    // 1. POSITION (f32 VEC3, exact min/max over written f32 values).
    let pos_offset = bin.len();
    let mut min_p = [f32::INFINITY; 3];
    let mut max_p = [f32::NEG_INFINITY; 3];
    for i in 0..v_count {
        let [x, y, z] = mesh.vertex(i).ok_or(IoError::Malformed { at: at0, reason: "vertex_missing" })?;
        let coords = [normalize_f32(x, at0)?, normalize_f32(y, at0)?, normalize_f32(z, at0)?];
        for (k, &c) in coords.iter().enumerate() {
            if let Some(m) = min_p.get_mut(k) {
                if c < *m {
                    *m = c;
                }
            }
            if let Some(m) = max_p.get_mut(k) {
                if c > *m {
                    *m = c;
                }
            }
            bin.extend_from_slice(&c.to_le_bytes());
        }
    }
    let pos_len = bin.len() - pos_offset;
    let pos_bv_idx = buffer_views.len();
    buffer_views.push(CValue::Obj(BTreeMap::from([
        ("buffer".to_string(), CValue::Num(0.0)),
        ("byteLength".to_string(), CValue::Num(pos_len as f64)),
        ("byteOffset".to_string(), CValue::Num(pos_offset as f64)),
        ("target".to_string(), CValue::Num(34_962.0)),
    ])));
    let pos_acc_idx = accessors.len();
    let [min_x, min_y, min_z] = min_p;
    let [max_x, max_y, max_z] = max_p;
    accessors.push(CValue::Obj(BTreeMap::from([
        ("bufferView".to_string(), CValue::Num(pos_bv_idx as f64)),
        ("componentType".to_string(), CValue::Num(5126.0)),
        ("count".to_string(), CValue::Num(v_count as f64)),
        (
            "max".to_string(),
            CValue::Arr(vec![
                CValue::Num(f64::from(max_x)),
                CValue::Num(f64::from(max_y)),
                CValue::Num(f64::from(max_z)),
            ]),
        ),
        (
            "min".to_string(),
            CValue::Arr(vec![
                CValue::Num(f64::from(min_x)),
                CValue::Num(f64::from(min_y)),
                CValue::Num(f64::from(min_z)),
            ]),
        ),
        ("type".to_string(), CValue::Str("VEC3".to_string())),
    ])));
    attributes.insert("POSITION".to_string(), CValue::Num(pos_acc_idx as f64));

    // 2. NORMAL (optional f32 VEC3).
    if let Some([nx_col, ny_col, nz_col]) = normals_src {
        pad_to_4(&mut bin);
        let norm_offset = bin.len();
        for i in 0..v_count {
            let idx = usize::try_from(i).map_err(|_| IoError::Malformed { at: at0, reason: "normal_missing" })?;
            let fx = normalize_f32(
                nx_col.get(idx).copied().ok_or(IoError::Malformed { at: at0, reason: "normal_missing" })?,
                at0,
            )?;
            let fy = normalize_f32(
                ny_col.get(idx).copied().ok_or(IoError::Malformed { at: at0, reason: "normal_missing" })?,
                at0,
            )?;
            let fz = normalize_f32(
                nz_col.get(idx).copied().ok_or(IoError::Malformed { at: at0, reason: "normal_missing" })?,
                at0,
            )?;
            bin.extend_from_slice(&fx.to_le_bytes());
            bin.extend_from_slice(&fy.to_le_bytes());
            bin.extend_from_slice(&fz.to_le_bytes());
        }
        let norm_len = bin.len() - norm_offset;
        let bv_idx = buffer_views.len();
        buffer_views.push(CValue::Obj(BTreeMap::from([
            ("buffer".to_string(), CValue::Num(0.0)),
            ("byteLength".to_string(), CValue::Num(norm_len as f64)),
            ("byteOffset".to_string(), CValue::Num(norm_offset as f64)),
            ("target".to_string(), CValue::Num(34_962.0)),
        ])));
        let acc_idx = accessors.len();
        accessors.push(CValue::Obj(BTreeMap::from([
            ("bufferView".to_string(), CValue::Num(bv_idx as f64)),
            ("componentType".to_string(), CValue::Num(5126.0)),
            ("count".to_string(), CValue::Num(v_count as f64)),
            ("type".to_string(), CValue::Str("VEC3".to_string())),
        ])));
        attributes.insert("NORMAL".to_string(), CValue::Num(acc_idx as f64));
    }

    // 3. COLOR_0 (optional normalized u8 VEC3, 4-byte aligned per glTF 2.0 §3.6.2.4).
    if let Some(col_vec) = colours_src {
        pad_to_4(&mut bin);
        let col_offset = bin.len();
        for i in 0..v_count {
            let idx = usize::try_from(i).map_err(|_| IoError::Malformed { at: at0, reason: "colour_missing" })?;
            let rgb = col_vec.get(idx).copied().ok_or(IoError::Malformed { at: at0, reason: "colour_missing" })?;
            bin.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 0u8]);
        }
        let col_len = bin.len() - col_offset;
        let bv_idx = buffer_views.len();
        buffer_views.push(CValue::Obj(BTreeMap::from([
            ("buffer".to_string(), CValue::Num(0.0)),
            ("byteLength".to_string(), CValue::Num(col_len as f64)),
            ("byteOffset".to_string(), CValue::Num(col_offset as f64)),
            ("byteStride".to_string(), CValue::Num(4.0)),
            ("target".to_string(), CValue::Num(34_962.0)),
        ])));
        let acc_idx = accessors.len();
        accessors.push(CValue::Obj(BTreeMap::from([
            ("bufferView".to_string(), CValue::Num(bv_idx as f64)),
            ("componentType".to_string(), CValue::Num(5121.0)),
            ("count".to_string(), CValue::Num(v_count as f64)),
            ("normalized".to_string(), CValue::Bool(true)),
            ("type".to_string(), CValue::Str("VEC3".to_string())),
        ])));
        attributes.insert("COLOR_0".to_string(), CValue::Num(acc_idx as f64));
    }

    // 4. indices (optional when f_count > 0): u16 iff v_count <= 65_535 (max index 65_534 < 0xFFFF).
    let mut prim_map = BTreeMap::from([("attributes".to_string(), CValue::Obj(attributes))]);
    if f_count > 0 {
        pad_to_4(&mut bin);
        let idx_offset = bin.len();
        let use_u16 = v_count <= 65_535;
        let idx_count = f_count.checked_mul(3).ok_or(IoError::LimitExceeded {
            limit: LimitKind::Elements,
            value: u64::MAX,
            at: at0,
        })?;
        if use_u16 {
            for [a, b, c] in mesh.triangles() {
                for v in [a, b, c] {
                    let u = u16::try_from(v)
                        .map_err(|_| IoError::Malformed { at: at0, reason: "face_index_out_of_range" })?;
                    bin.extend_from_slice(&u.to_le_bytes());
                }
            }
        } else {
            for [a, b, c] in mesh.triangles() {
                for v in [a, b, c] {
                    let u = u32::try_from(v)
                        .map_err(|_| IoError::Malformed { at: at0, reason: "face_index_out_of_range" })?;
                    bin.extend_from_slice(&u.to_le_bytes());
                }
            }
        }
        let idx_len = bin.len() - idx_offset;
        let bv_idx = buffer_views.len();
        buffer_views.push(CValue::Obj(BTreeMap::from([
            ("buffer".to_string(), CValue::Num(0.0)),
            ("byteLength".to_string(), CValue::Num(idx_len as f64)),
            ("byteOffset".to_string(), CValue::Num(idx_offset as f64)),
            ("target".to_string(), CValue::Num(34_963.0)),
        ])));
        let acc_idx = accessors.len();
        accessors.push(CValue::Obj(BTreeMap::from([
            ("bufferView".to_string(), CValue::Num(bv_idx as f64)),
            ("componentType".to_string(), CValue::Num(if use_u16 { 5123.0 } else { 5125.0 })),
            ("count".to_string(), CValue::Num(idx_count as f64)),
            ("type".to_string(), CValue::Str("SCALAR".to_string())),
        ])));
        prim_map.insert("indices".to_string(), CValue::Num(acc_idx as f64));
        prim_map.insert("mode".to_string(), CValue::Num(4.0));
    } else {
        prim_map.insert("mode".to_string(), CValue::Num(0.0));
    }

    let json_map = BTreeMap::from([
        ("accessors".to_string(), CValue::Arr(accessors)),
        ("asset".to_string(), asset),
        ("bufferViews".to_string(), CValue::Arr(buffer_views)),
        (
            "meshes".to_string(),
            CValue::Arr(vec![CValue::Obj(BTreeMap::from([(
                "primitives".to_string(),
                CValue::Arr(vec![CValue::Obj(prim_map)]),
            )]))]),
        ),
        ("nodes".to_string(), CValue::Arr(vec![CValue::Obj(BTreeMap::from([("mesh".to_string(), CValue::Num(0.0))]))])),
        ("scene".to_string(), CValue::Num(0.0)),
        (
            "scenes".to_string(),
            CValue::Arr(vec![CValue::Obj(BTreeMap::from([(
                "nodes".to_string(),
                CValue::Arr(vec![CValue::Num(0.0)]),
            )]))]),
        ),
    ]);

    Ok(EncodedGltfParts { json_map, bin, vertices: v_count, faces: f_count })
}

fn pad_to_4(buf: &mut Vec<u8>) {
    let rem = buf.len() % 4;
    if rem != 0 {
        buf.resize(buf.len() + (4 - rem), 0u8);
    }
}

pub(crate) fn write_glb_inner(
    mesh: &Mesh,
    opts: &GltfExportOptions,
    sink: &mut dyn ByteSink,
) -> Result<GltfExportSummary, IoError> {
    let start_bytes = sink.bytes_written();
    let precision = f32_rounding_report(mesh);
    let mut parts = encode_mesh_parts(mesh, opts)?;
    if !parts.bin.is_empty() {
        parts.json_map.insert(
            "buffers".to_string(),
            CValue::Arr(vec![CValue::Obj(BTreeMap::from([(
                "byteLength".to_string(),
                CValue::Num(parts.bin.len() as f64),
            )]))]),
        );
    }
    let json_bytes = fid_canon::to_canonical_bytes(&CValue::Obj(parts.json_map))
        .map_err(|_| IoError::Malformed { at: Position::byte(0), reason: "json_encode_failed" })?;
    let bin_opt = if parts.bin.is_empty() { None } else { Some(parts.bin.as_slice()) };
    let glb_bytes = encode_glb(&json_bytes, bin_opt)?;
    sink.write_bytes(&glb_bytes)?;
    Ok(GltfExportSummary {
        vertices: parts.vertices,
        faces: parts.faces,
        bytes_written: sink.bytes_written().saturating_sub(start_bytes),
        precision,
    })
}

pub(crate) fn write_gltf_inner(
    mesh: &Mesh,
    opts: &GltfExportOptions,
    sink: &mut dyn ByteSink,
) -> Result<GltfExportSummary, IoError> {
    let start_bytes = sink.bytes_written();
    let precision = f32_rounding_report(mesh);
    let mut parts = encode_mesh_parts(mesh, opts)?;
    if !parts.bin.is_empty() {
        let b64 = encode_base64(&parts.bin);
        let uri = format!("data:application/octet-stream;base64,{b64}");
        parts.json_map.insert(
            "buffers".to_string(),
            CValue::Arr(vec![CValue::Obj(BTreeMap::from([
                ("byteLength".to_string(), CValue::Num(parts.bin.len() as f64)),
                ("uri".to_string(), CValue::Str(uri)),
            ]))]),
        );
    }
    let json_bytes = fid_canon::to_canonical_bytes(&CValue::Obj(parts.json_map))
        .map_err(|_| IoError::Malformed { at: Position::byte(0), reason: "json_encode_failed" })?;
    sink.write_bytes(&json_bytes)?;
    Ok(GltfExportSummary {
        vertices: parts.vertices,
        faces: parts.faces,
        bytes_written: sink.bytes_written().saturating_sub(start_bytes),
        precision,
    })
}
