//! Clean-room Princeton / Geomview ASCII OFF (`.off`) reader and writer
//! (decisions `D-068`, `D-071`).
//!
//! - Supports 3D ASCII variants `OFF`, `COFF`, `NOFF`, `CNOFF`, `STOFF`, `STCOFF`,
//!   `STNOFF`, `STCNOFF`, with both two-line (`OFF\n8 6 0\n`) and single-line
//!   (`OFF 8 6 0\n`) headers and `#` comments.
//! - Fails closed on unsupported `*BINARY`, `4OFF`/`*4OFF`, and `nOFF`/`*nOFF` headers.
//! - Unitless format (`D-068` Rule 3): NEVER silently defaults to any length unit;
//!   converts coordinates to SI metres via exact single-rounding
//!   [`fid_io_reg::prov::to_metres`] (`<= 0.01 pm`).
//! - Physical-line budget charging (`MAX_OFF_LINE_BYTES = 65_536`), two-stage zero-OOM
//!   pre-allocation guard (Budget check first, physical byte-feasibility second), and
//!   bounded fan triangulation (`MAX_FACE_VERTICES = 1_024`).
//! - Deterministic `D0` canonical digest (`b"FIDMESH-OFF-V1\0"`) and bit-identical
//!   shortest round-trip `f64` writer in `LengthUnit::M`.
//! - Registered in `fid-io-reg` as `mesh-off` (priority `94`, 8 line-terminated magics,
//!   ext `.off`, zero text-file poisoning).

use crate::attrs::ScalarColumn;
use crate::builder::{BuiltGeometry, BuiltMesh, MeshBuilder, SourcePrecision};
use crate::digest::{
    bounded_untrusted, canonical_geometry_digest, encode_staged_point_set_payload, register_atomic,
    MAX_UNTRUSTED_TEXT_BYTES,
};
use crate::error::MeshBuildError;
use crate::ply::PLY_POINT_SET_ELEMENT_TYPE;
use crate::stl::{encode_staged_mesh_payload, STL_ELEMENT_TYPE};
use fid_canon::{CValue, Digest};
use fid_geo_frame::LengthUnit;
use fid_geo_types::{FrameRef, Mesh};
use fid_io_reg::detect::{FormatDescriptor, Matcher, Origin, Phase, Registry, Signature, VersionRange};
use fid_io_reg::env::export::{self, ByteSink, ExportCommand, ExportError, Writer};
use fid_io_reg::env::import::{self, ImportCommand, ImportError, Reader, StageSink};
use fid_io_reg::prov::{resolve_unit, to_metres, ReaderId, ReaderInfo, UnitResolution, VersionToken};
use fid_io_reg::report::{Code, FormatId, ReportBuilder, ReportPos, TypeName};
use fid_io_reg::roots::Direction;
use fid_io_reg::{Budget, IoError, LimitKind, Position, UntrustedText};
use fid_registry::CommandDef;
use std::collections::BTreeMap;
use std::fmt::Write as _;

/// Registered format ID (`mesh-off` -> commands `import.mesh_off@1` and `export.mesh_off@1`).
pub const OFF_FORMAT_ID: &str = "mesh-off";
/// Maximum physical OFF line length in bytes before UTF-8 decoding or token splitting.
pub const MAX_OFF_LINE_BYTES: usize = 65_536;
/// Maximum vertices in a single polygonal OFF face (matching `obj.rs`).
pub const MAX_FACE_VERTICES: usize = 1_024;
/// Maximum `#` comments retained in [`OffImportResult::comments`].
pub const MAX_OFF_COMMENTS: usize = 64;
/// Domain tag for `D0` canonical OFF digests.
const OFF_DIGEST_DOMAIN: &[u8] = b"FIDMESH-OFF-V1\0";

/// Supported 3D ASCII Geomview / Princeton OFF header variants.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum OffVariant {
    Off,
    Coff,
    Noff,
    Cnoff,
    Stoff,
    Stcoff,
    Stnoff,
    Stcnoff,
}

impl OffVariant {
    /// Canonical uppercase OFF header keyword.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "OFF",
            Self::Coff => "COFF",
            Self::Noff => "NOFF",
            Self::Cnoff => "CNOFF",
            Self::Stoff => "STOFF",
            Self::Stcoff => "STCOFF",
            Self::Stnoff => "STNOFF",
            Self::Stcnoff => "STCNOFF",
        }
    }

    /// True if vertex lines include per-vertex RGB/RGBA colours (`C`).
    pub const fn has_colours(self) -> bool {
        matches!(self, Self::Coff | Self::Cnoff | Self::Stcoff | Self::Stcnoff)
    }

    /// True if vertex lines include per-vertex normals (`N`).
    pub const fn has_normals(self) -> bool {
        matches!(self, Self::Noff | Self::Cnoff | Self::Stnoff | Self::Stcnoff)
    }

    /// True if vertex lines include per-vertex 2D texture coordinates (`ST`).
    pub const fn has_texcoords(self) -> bool {
        matches!(self, Self::Stoff | Self::Stcoff | Self::Stnoff | Self::Stcnoff)
    }

    fn from_keyword(token: &str, at: Position) -> Result<Self, IoError> {
        if token.ends_with("BINARY") {
            return Err(IoError::Malformed { at, reason: "unsupported_off_binary" });
        }
        if is_unsupported_dimension_header(token) {
            return Err(IoError::Malformed { at, reason: "unsupported_off_dimension" });
        }
        match token {
            "OFF" => Ok(Self::Off),
            "COFF" => Ok(Self::Coff),
            "NOFF" => Ok(Self::Noff),
            "CNOFF" => Ok(Self::Cnoff),
            "STOFF" => Ok(Self::Stoff),
            "STCOFF" => Ok(Self::Stcoff),
            "STNOFF" => Ok(Self::Stnoff),
            "STCNOFF" => Ok(Self::Stcnoff),
            _ => Err(IoError::Malformed { at, reason: "invalid_off_header" }),
        }
    }
}

fn is_unsupported_dimension_header(token: &str) -> bool {
    let Some(prefix) = token.strip_suffix("OFF") else {
        return false;
    };
    let Some(rest) =
        prefix.strip_suffix("4n").or_else(|| prefix.strip_suffix('4')).or_else(|| prefix.strip_suffix('n'))
    else {
        return false;
    };
    matches!(rest, "" | "C" | "N" | "CN" | "ST" | "STC" | "STN" | "STCN")
}

/// Options for [`read_off_bytes_with_options`].
///
/// Defaults to `unit: None`, which fails closed with [`IoError::UnitRequired`] because
/// OFF declares no length unit (`D-068` Rule 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OffReadOptions {
    /// Caller-supplied length unit of coordinates in the OFF file.
    pub unit: Option<LengthUnit>,
}

/// Output of direct ASCII OFF decoding into canonical SI geometry.
#[derive(Debug, Clone, PartialEq)]
pub struct OffImportResult {
    /// Validated GEO triangle mesh (`n_faces > 0`) or point set (`n_faces == 0`).
    pub built: BuiltGeometry,
    /// Parsed OFF header variant (`OFF`, `COFF`, `NOFF`, `CNOFF`, `ST*`).
    pub variant: OffVariant,
    /// Caller-resolved length unit provenance (`UnitSource::Caller`).
    pub unit: UnitResolution,
    /// Number of input faces with `k > 3` vertices fan-triangulated as `(v[0], v[i], v[i+1])`.
    pub triangulated_faces: u64,
    /// Number of face lines carrying trailing face colour tokens (validated and dropped).
    pub dropped_face_colours: u64,
    /// Bounded `#` comments wrapped in [`UntrustedText`] (`CONSTITUTION §1 C6`).
    pub comments: Vec<UntrustedText>,
}

impl OffImportResult {
    /// Returns the decoded [`BuiltMesh`] when faces are present.
    pub fn mesh(&self) -> Option<&BuiltMesh> {
        match &self.built {
            BuiltGeometry::Mesh(m) => Some(m),
            BuiltGeometry::PointSet(_) => None,
        }
    }

    /// Computes the deterministic `D0` canonical SHA-256 digest of the decoded geometry.
    pub fn canonical_digest(&self) -> Digest {
        canonical_geometry_digest(OFF_DIGEST_DOMAIN, &self.built)
    }
}

/// Export options for [`write_off`] and [`write_off_bytes`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OffExportOptions {
    /// Coordinate length unit written into the OFF file (default: metres).
    pub unit: LengthUnit,
    /// Emit per-vertex normals (`NOFF` / `CNOFF`) when present on the mesh.
    pub include_normals: bool,
    /// Emit per-vertex RGB colours (`COFF` / `CNOFF`) when present on the mesh.
    pub include_colours: bool,
}

impl Default for OffExportOptions {
    fn default() -> Self {
        Self { unit: LengthUnit::M, include_normals: true, include_colours: true }
    }
}

/// Summary returned by [`write_off`] and [`write_off_bytes`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OffExportSummary {
    /// Header variant written (`OFF`, `COFF`, `NOFF`, or `CNOFF`).
    pub variant: OffVariant,
    /// Coordinate unit written.
    pub unit: LengthUnit,
    /// Vertices written.
    pub vertices: u64,
    /// Triangle faces written.
    pub faces: u64,
    /// Bytes written to the sink.
    pub bytes_written: u64,
}

/// Decodes an ASCII OFF buffer with an explicit caller-supplied [`LengthUnit`].
pub fn read_off_bytes(
    bytes: &[u8],
    unit: LengthUnit,
    frame: FrameRef,
    budget: &mut Budget,
) -> Result<OffImportResult, MeshBuildError> {
    budget.charge_bytes(u64::try_from(bytes.len()).unwrap_or(u64::MAX))?;
    read_off_slice_charged(bytes, unit, frame, budget)
}

/// Decodes an ASCII OFF buffer using [`OffReadOptions`], failing closed with
/// [`IoError::UnitRequired`] when `opts.unit` is `None`.
pub fn read_off_bytes_with_options(
    bytes: &[u8],
    opts: &OffReadOptions,
    frame: FrameRef,
    budget: &mut Budget,
) -> Result<OffImportResult, MeshBuildError> {
    let resolved = resolve_unit(None, opts.unit, false)?;
    budget.charge_bytes(u64::try_from(bytes.len()).unwrap_or(u64::MAX))?;
    read_off_slice_charged(bytes, resolved.unit(), frame, budget)
}

// ------------------------------------------------------------------ scanner & parser

struct LineScanner<'a> {
    bytes: &'a [u8],
    cursor: usize,
    line_num: u32,
}

impl<'a> LineScanner<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, cursor: 0, line_num: 0 }
    }

    fn remaining_bytes(&self) -> u64 {
        u64::try_from(self.bytes.len().saturating_sub(self.cursor)).unwrap_or(u64::MAX)
    }

    fn eof_pos(&self) -> Position {
        Position::byte(u64::try_from(self.bytes.len()).unwrap_or(u64::MAX))
    }

    /// Reads the next physical line, enforcing [`MAX_OFF_LINE_BYTES`] BEFORE UTF-8
    /// validation and charging `budget.charge_elements(1, at)?` on EVERY physical line
    /// (including blank and `#` comment lines).
    fn next_physical_line(&mut self, budget: &mut Budget) -> Result<Option<(&'a str, Position)>, IoError> {
        if self.cursor >= self.bytes.len() {
            return Ok(None);
        }
        let start = self.cursor;
        self.line_num = self.line_num.saturating_add(1);
        let at = Position::line_col(u64::try_from(start).unwrap_or(u64::MAX), self.line_num, 1);

        let rest = self.bytes.get(start..).ok_or(IoError::TruncatedFile { at })?;
        let scan_cap = MAX_OFF_LINE_BYTES.saturating_add(2).min(rest.len());
        let scan_window = rest.get(..scan_cap).ok_or(IoError::TruncatedFile { at })?;
        let (raw_line, advance) = match scan_window.iter().position(|&b| b == b'\n') {
            Some(rel_nl) => {
                let slice = rest.get(..rel_nl).ok_or(IoError::TruncatedFile { at })?;
                let trimmed = slice.strip_suffix(b"\r").unwrap_or(slice);
                (trimmed, rel_nl + 1)
            }
            None => {
                if scan_cap < rest.len() {
                    return Err(IoError::Malformed { at, reason: "line_too_long" });
                }
                let trimmed = rest.strip_suffix(b"\r").unwrap_or(rest);
                (trimmed, rest.len())
            }
        };
        if raw_line.len() > MAX_OFF_LINE_BYTES {
            return Err(IoError::Malformed { at, reason: "line_too_long" });
        }
        budget.charge_elements(1, at)?;
        self.cursor = start.saturating_add(advance);

        let text = std::str::from_utf8(raw_line).map_err(|_| IoError::Malformed { at, reason: "invalid_utf8" })?;
        Ok(Some((text, at)))
    }

    /// Reads the next non-blank, non-comment logical line while recording up to
    /// [`MAX_OFF_COMMENTS`] comments into `comments`.
    fn next_content_line(
        &mut self,
        comments: &mut Vec<UntrustedText>,
        budget: &mut Budget,
    ) -> Result<Option<(&'a str, Position)>, IoError> {
        while let Some((line, at)) = self.next_physical_line(budget)? {
            let (code, comment_opt) = match line.split_once('#') {
                Some((before, after)) => (before, Some(after.trim())),
                None => (line, None),
            };
            if let Some(c) = comment_opt {
                if !c.is_empty() && comments.len() < MAX_OFF_COMMENTS {
                    let alloc_bytes =
                        u64::try_from(c.len().min(MAX_UNTRUSTED_TEXT_BYTES)).unwrap_or(u64::MAX).saturating_add(32);
                    budget.charge_alloc(alloc_bytes, at)?;
                    let wrapped = bounded_untrusted(c, MAX_UNTRUSTED_TEXT_BYTES);
                    comments.push(wrapped);
                }
            }
            let trimmed = code.trim();
            if !trimmed.is_empty() {
                return Ok(Some((trimmed, at)));
            }
        }
        Ok(None)
    }
}

fn parse_strict_u64(tok: &str, at: Position, reason: &'static str) -> Result<u64, IoError> {
    if tok.is_empty() || !tok.bytes().all(|b| b.is_ascii_digit()) {
        return Err(IoError::Malformed { at, reason });
    }
    tok.parse::<u64>().map_err(|_| IoError::Malformed { at, reason })
}

fn parse_colour_components(
    tokens: &[&str],
    at: Position,
    reason: &'static str,
) -> Result<([u8; 3], Option<u8>), IoError> {
    let has_float = tokens.iter().any(|t| t.contains('.') || t.contains('e') || t.contains('E'));
    let mut vals = [0u8; 4];
    for (slot, &tok) in vals.iter_mut().zip(tokens.iter()) {
        if has_float {
            let f = tok.parse::<f64>().map_err(|_| IoError::Malformed { at, reason })?;
            if !f.is_finite() || !(0.0..=1.0).contains(&f) {
                return Err(IoError::Malformed { at, reason });
            }
            *slot = (f * 255.0 + 0.5).floor() as u8;
        } else {
            let n = parse_strict_u64(tok, at, reason)?;
            let b = u8::try_from(n).map_err(|_| IoError::Malformed { at, reason })?;
            *slot = b;
        }
    }
    let [r, g, b, a] = vals;
    let alpha = if tokens.len() == 4 { Some(a) } else { None };
    Ok(([r, g, b], alpha))
}

fn validate_face_colour_tokens(tokens: &[&str], at: Position) -> Result<bool, IoError> {
    match tokens.len() {
        0 => Ok(false),
        1 => {
            let tok = tokens.first().copied().ok_or(IoError::Malformed { at, reason: "invalid_face_colour" })?;
            let _ = parse_strict_u64(tok, at, "invalid_face_colour")?;
            Ok(true)
        }
        3 | 4 => {
            let _ = parse_colour_components(tokens, at, "invalid_face_colour")?;
            Ok(true)
        }
        _ => Err(IoError::Malformed { at, reason: "invalid_face_colour" }),
    }
}

fn read_off_slice_charged(
    bytes: &[u8],
    unit: LengthUnit,
    frame: FrameRef,
    budget: &mut Budget,
) -> Result<OffImportResult, MeshBuildError> {
    let at0 = Position::byte(0);
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return Err(IoError::Malformed { at: at0, reason: "invalid_off_header" }.into());
    }
    let unit_res = resolve_unit(None, Some(unit), false)?;
    let mut scanner = LineScanner::new(bytes);
    let mut comments = Vec::new();

    // 1. Header line (`[ST][C][N]OFF` or `[ST][C][N]OFF nv nf ne`).
    let Some((header_line, header_at)) = scanner.next_content_line(&mut comments, budget)? else {
        return Err(IoError::TruncatedFile { at: scanner.eof_pos() }.into());
    };
    let mut header_tokens: Vec<&str> = Vec::new();
    for tok in header_line.split_ascii_whitespace() {
        if header_tokens.len() >= 5 {
            return Err(IoError::Malformed { at: header_at, reason: "invalid_off_header" }.into());
        }
        header_tokens.push(tok);
    }
    let first_tok =
        header_tokens.first().copied().ok_or(IoError::Malformed { at: header_at, reason: "invalid_off_header" })?;
    if header_tokens.get(1).copied() == Some("BINARY") {
        return Err(IoError::Malformed { at: header_at, reason: "unsupported_off_binary" }.into());
    }
    let variant = OffVariant::from_keyword(first_tok, header_at)?;

    // 2. Counts (`n_vertices n_faces n_edges`).
    let (n_vertices, n_faces, counts_at) = match header_tokens.len() {
        1 => {
            let Some((counts_line, c_at)) = scanner.next_content_line(&mut comments, budget)? else {
                return Err(IoError::TruncatedFile { at: scanner.eof_pos() }.into());
            };
            let mut c_toks: Vec<&str> = Vec::new();
            for tok in counts_line.split_ascii_whitespace() {
                if c_toks.len() >= 4 {
                    return Err(IoError::Malformed { at: c_at, reason: "invalid_off_counts" }.into());
                }
                c_toks.push(tok);
            }
            let [t0, t1, t2] = match c_toks.as_slice() {
                [a, b, c] => [*a, *b, *c],
                _ => return Err(IoError::Malformed { at: c_at, reason: "invalid_off_counts" }.into()),
            };
            let nv = parse_strict_u64(t0, c_at, "invalid_off_counts")?;
            let nf = parse_strict_u64(t1, c_at, "invalid_off_counts")?;
            let _ne = parse_strict_u64(t2, c_at, "invalid_off_counts")?;
            (nv, nf, c_at)
        }
        4 => {
            let [_, t0, t1, t2] = match header_tokens.as_slice() {
                [h, a, b, c] => [*h, *a, *b, *c],
                _ => return Err(IoError::Malformed { at: header_at, reason: "invalid_off_header" }.into()),
            };
            let nv = parse_strict_u64(t0, header_at, "invalid_off_counts")?;
            let nf = parse_strict_u64(t1, header_at, "invalid_off_counts")?;
            let _ne = parse_strict_u64(t2, header_at, "invalid_off_counts")?;
            (nv, nf, header_at)
        }
        _ => return Err(IoError::Malformed { at: header_at, reason: "invalid_off_header" }.into()),
    };

    // 3. Two-Stage Pre-Allocation Guard (0 bytes allocated before BOTH stages pass!).
    // Stage 1: Budget check FIRST (elements + minimum alloc).
    let total_decl = n_vertices.checked_add(n_faces).ok_or(IoError::LimitExceeded {
        limit: LimitKind::Elements,
        value: budget.limits().elements(),
        at: counts_at,
    })?;
    if budget.elements_used().saturating_add(total_decl) > budget.limits().elements() {
        return Err(IoError::LimitExceeded {
            limit: LimitKind::Elements,
            value: budget.limits().elements(),
            at: counts_at,
        }
        .into());
    }
    let min_alloc = n_vertices.saturating_mul(24).saturating_add(n_faces.saturating_mul(24));
    if budget.alloc_used().saturating_add(min_alloc) > budget.limits().alloc() {
        return Err(
            IoError::LimitExceeded { limit: LimitKind::Alloc, value: budget.limits().alloc(), at: counts_at }.into()
        );
    }

    // Stage 2: Sound physical lower bound for ANY complete file (valid or malformed):
    // every declared body line needs >= 1 byte plus >= 1 newline separator between lines.
    let min_lines_bytes = total_decl.saturating_mul(2).saturating_sub(1);
    let remaining = scanner.remaining_bytes();
    if remaining < min_lines_bytes {
        return Err(IoError::TruncatedFile { at: scanner.eof_pos() }.into());
    }

    // Stage 3: Safe bounded reservation (capped to valid-row physical capacity so short
    // malformed or truncated files never over-reserve).
    let mut builder = MeshBuilder::new(SourcePrecision::F64);
    builder.reserve_vertices(n_vertices.min(remaining / 5), budget, counts_at)?;
    builder.reserve_faces(n_faces.min(remaining / 7), budget, counts_at)?;

    let base_cols = 3usize
        + if variant.has_normals() { 3 } else { 0 }
        + if variant.has_colours() { 3 } else { 0 }
        + if variant.has_texcoords() { 2 } else { 0 };
    let max_cols = base_cols + if variant.has_colours() { 1 } else { 0 };

    let mut row_tokens: Vec<&str> = Vec::with_capacity(max_cols + 1);
    let mut alpha_presence: Option<bool> = None;
    let mut alpha_col: Vec<u8> = Vec::new();

    // 4. Parse vertices (`SourcePrecision::F64`, single-rounding `to_metres`).
    for v_idx in 0..n_vertices {
        let Some((line, v_at)) = scanner.next_content_line(&mut comments, budget)? else {
            return Err(IoError::TruncatedFile { at: scanner.eof_pos() }.into());
        };
        row_tokens.clear();
        for tok in line.split_ascii_whitespace() {
            if row_tokens.len() > max_cols {
                return Err(IoError::Malformed { at: v_at, reason: "invalid_vertex_columns" }.into());
            }
            row_tokens.push(tok);
        }

        let has_alpha = if variant.has_colours() {
            if row_tokens.len() == base_cols {
                false
            } else if row_tokens.len() == base_cols + 1 {
                true
            } else {
                return Err(IoError::Malformed { at: v_at, reason: "invalid_vertex_columns" }.into());
            }
        } else {
            if row_tokens.len() != base_cols {
                return Err(IoError::Malformed { at: v_at, reason: "invalid_vertex_columns" }.into());
            }
            false
        };

        if variant.has_colours() {
            match alpha_presence {
                None => {
                    alpha_presence = Some(has_alpha);
                    if has_alpha {
                        budget.charge_alloc(n_vertices, v_at)?;
                        let cap = usize::try_from(n_vertices)
                            .map_err(|_| MeshBuildError::AllocationFailed { needed: n_vertices })?;
                        alpha_col
                            .try_reserve_exact(cap)
                            .map_err(|_| MeshBuildError::AllocationFailed { needed: n_vertices })?;
                    }
                }
                Some(prev) if prev != has_alpha => {
                    return Err(IoError::Malformed { at: v_at, reason: "inconsistent_vertex_colour_channels" }.into());
                }
                Some(_) => {}
            }
        }

        let mut cursor = 0usize;
        let mut coords = [0.0f64; 3];
        for slot in &mut coords {
            let tok = row_tokens
                .get(cursor)
                .copied()
                .ok_or(IoError::Malformed { at: v_at, reason: "invalid_vertex_columns" })?;
            cursor += 1;
            let raw_v = tok.parse::<f64>().map_err(|_| IoError::Malformed { at: v_at, reason: "invalid_float" })?;
            if !raw_v.is_finite() {
                return Err(MeshBuildError::NonFiniteVertex { vertex: v_idx });
            }
            let m = to_metres(raw_v, unit).map_err(|_| MeshBuildError::NonFiniteVertex { vertex: v_idx })?;
            if !m.is_finite() {
                return Err(MeshBuildError::NonFiniteVertex { vertex: v_idx });
            }
            *slot = m;
        }
        builder.push_vertex(coords, budget, v_at)?;

        // Geomview `off.5` vertex row order: x y z [nx ny nz] [r g b [a]] [u v].
        if variant.has_normals() {
            let mut n = [0.0f64; 3];
            for slot in &mut n {
                let tok =
                    row_tokens.get(cursor).copied().ok_or(IoError::Malformed { at: v_at, reason: "invalid_normal" })?;
                cursor += 1;
                let nv = tok.parse::<f64>().map_err(|_| IoError::Malformed { at: v_at, reason: "invalid_normal" })?;
                if !nv.is_finite() {
                    return Err(IoError::Malformed { at: v_at, reason: "invalid_normal" }.into());
                }
                *slot = nv;
            }
            let [nx, ny, nz] = n;
            let len_sq = nx * nx + ny * ny + nz * nz;
            if !len_sq.is_finite() || len_sq <= 1e-24 {
                return Err(IoError::Malformed { at: v_at, reason: "invalid_normal" }.into());
            }
            let len = len_sq.sqrt();
            let unit_n = [nx / len, ny / len, nz / len];
            if !unit_n.iter().all(|c| c.is_finite()) {
                return Err(IoError::Malformed { at: v_at, reason: "invalid_normal" }.into());
            }
            builder.attrs_mut().push_normal(unit_n, budget, v_at)?;
        }

        if variant.has_colours() {
            let c_len = if has_alpha { 4 } else { 3 };
            let c_slice = row_tokens
                .get(cursor..cursor + c_len)
                .ok_or(IoError::Malformed { at: v_at, reason: "invalid_colour" })?;
            cursor += c_len;
            let (rgb, alpha) = parse_colour_components(c_slice, v_at, "invalid_colour")?;
            builder.attrs_mut().push_colour(rgb, budget, v_at)?;
            if let Some(a) = alpha {
                alpha_col.push(a);
            }
        }

        if variant.has_texcoords() {
            let u_tok =
                row_tokens.get(cursor).copied().ok_or(IoError::Malformed { at: v_at, reason: "invalid_texcoord" })?;
            let v_tok = row_tokens
                .get(cursor + 1)
                .copied()
                .ok_or(IoError::Malformed { at: v_at, reason: "invalid_texcoord" })?;
            let u = u_tok.parse::<f64>().map_err(|_| IoError::Malformed { at: v_at, reason: "invalid_texcoord" })?;
            let v = v_tok.parse::<f64>().map_err(|_| IoError::Malformed { at: v_at, reason: "invalid_texcoord" })?;
            if !(u.is_finite() && v.is_finite()) {
                return Err(IoError::Malformed { at: v_at, reason: "invalid_texcoord" }.into());
            }
            builder.attrs_mut().push_custom_f64("u", u, budget, v_at)?;
            builder.attrs_mut().push_custom_f64("v", v, budget, v_at)?;
        }
    }

    if alpha_presence == Some(true) {
        builder.attrs_mut().custom.insert("alpha".to_string(), ScalarColumn::U8(alpha_col));
    }

    // 5. Parse faces with bounded fan triangulation `(v[0], v[i], v[i+1])`.
    let mut triangulated_faces = 0u64;
    let mut dropped_face_colours = 0u64;
    let mut face_indices: Vec<u64> = Vec::new();
    let mut face_colour_toks: Vec<&str> = Vec::with_capacity(5);

    for f_idx in 0..n_faces {
        let Some((line, f_at)) = scanner.next_content_line(&mut comments, budget)? else {
            return Err(IoError::TruncatedFile { at: scanner.eof_pos() }.into());
        };
        let mut iter = line.split_ascii_whitespace();
        let Some(k_tok) = iter.next() else {
            return Err(IoError::Malformed { at: f_at, reason: "invalid_face" }.into());
        };
        let k_u64 = parse_strict_u64(k_tok, f_at, "invalid_face")?;
        if k_u64 < 3 {
            return Err(IoError::Malformed { at: f_at, reason: "face_too_few_vertices" }.into());
        }
        if k_u64 > u64::try_from(MAX_FACE_VERTICES).unwrap_or(u64::MAX) {
            return Err(IoError::Malformed { at: f_at, reason: "face_too_many_vertices" }.into());
        }
        let k =
            usize::try_from(k_u64).map_err(|_| IoError::Malformed { at: f_at, reason: "face_too_many_vertices" })?;

        face_indices.clear();
        for _ in 0..k {
            let Some(i_tok) = iter.next() else {
                return Err(IoError::Malformed { at: f_at, reason: "face_missing_indices" }.into());
            };
            let idx = parse_strict_u64(i_tok, f_at, "invalid_index")?;
            if idx >= n_vertices {
                return Err(MeshBuildError::MalformedFace { face: f_idx, vertex_index: idx, vertex_count: n_vertices });
            }
            face_indices.push(idx);
        }

        face_colour_toks.clear();
        for extra in iter {
            if face_colour_toks.len() >= 5 {
                return Err(IoError::Malformed { at: f_at, reason: "invalid_face_colour" }.into());
            }
            face_colour_toks.push(extra);
        }
        if validate_face_colour_tokens(&face_colour_toks, f_at)? {
            dropped_face_colours = dropped_face_colours.saturating_add(1);
        }

        let Some(&v0) = face_indices.first() else {
            return Err(IoError::Malformed { at: f_at, reason: "face_too_few_vertices" }.into());
        };
        if k > 3 {
            triangulated_faces = triangulated_faces.saturating_add(1);
        }
        for i in 1..(k - 1) {
            let vi =
                face_indices.get(i).copied().ok_or(IoError::Malformed { at: f_at, reason: "face_missing_indices" })?;
            let vi1 = face_indices
                .get(i + 1)
                .copied()
                .ok_or(IoError::Malformed { at: f_at, reason: "face_missing_indices" })?;
            builder.push_face_u64([v0, vi, vi1], budget, f_at)?;
        }
    }

    // 6. Reject any non-comment trailing lines after declared faces.
    if let Some((_trailing, t_at)) = scanner.next_content_line(&mut comments, budget)? {
        return Err(IoError::Malformed { at: t_at, reason: "trailing_data" }.into());
    }

    let built = builder.build(frame, budget, scanner.eof_pos())?;
    Ok(OffImportResult { built, variant, unit: unit_res, triangulated_faces, dropped_face_colours, comments })
}

// ------------------------------------------------------------------ writer

fn scale_from_metres_finite(p: [f64; 3], unit: LengthUnit, at: Position) -> Result<[f64; 3], IoError> {
    if unit == LengthUnit::M {
        if p.iter().all(|c| c.is_finite()) {
            return Ok(p);
        }
        return Err(IoError::Malformed { at, reason: "non_finite_coordinate" });
    }
    let (num, den) = unit.ratio();
    let num_f = f64::from(num);
    let den_f = f64::from(den);
    let [x, y, z] = p;
    let out = [(x * den_f) / num_f, (y * den_f) / num_f, (z * den_f) / num_f];
    if out.iter().all(|c| c.is_finite()) {
        Ok(out)
    } else {
        Err(IoError::Malformed { at, reason: "non_finite_coordinate" })
    }
}

/// Writes `mesh` as a canonical two-line ASCII OFF stream into `sink`.
///
/// Validates all vertex coordinates, normals, and face indices before emitting any byte
/// (atomic failure). In `LengthUnit::M`, shortest round-trip `f64` formatting preserves
/// bit-identical coordinates (including `-0.0`).
pub fn write_off(mesh: &Mesh, opts: &OffExportOptions, sink: &mut dyn ByteSink) -> Result<OffExportSummary, IoError> {
    let at0 = Position::byte(0);
    let start_bytes = sink.bytes_written();
    let v_count = mesh.vertex_count();
    let f_count = mesh.triangle_count();

    let normals_src = if opts.include_normals { mesh.vertex_attrs().normal.as_ref() } else { None };
    let colours_src = if opts.include_colours { mesh.vertex_attrs().colour.as_ref() } else { None };
    let variant = match (colours_src.is_some(), normals_src.is_some()) {
        (false, false) => OffVariant::Off,
        (true, false) => OffVariant::Coff,
        (false, true) => OffVariant::Noff,
        (true, true) => OffVariant::Cnoff,
    };

    // Atomic pre-validation before writing 1 byte.
    for i in 0..v_count {
        let p = mesh.vertex(i).ok_or(IoError::Malformed { at: at0, reason: "vertex_missing" })?;
        let _ = scale_from_metres_finite(p, opts.unit, at0)?;
        if let Some([nx_col, ny_col, nz_col]) = normals_src {
            let idx = usize::try_from(i).map_err(|_| IoError::Malformed { at: at0, reason: "normal_missing" })?;
            let nx = nx_col.get(idx).copied().ok_or(IoError::Malformed { at: at0, reason: "normal_missing" })?;
            let ny = ny_col.get(idx).copied().ok_or(IoError::Malformed { at: at0, reason: "normal_missing" })?;
            let nz = nz_col.get(idx).copied().ok_or(IoError::Malformed { at: at0, reason: "normal_missing" })?;
            if !(nx.is_finite() && ny.is_finite() && nz.is_finite()) {
                return Err(IoError::Malformed { at: at0, reason: "invalid_normal" });
            }
        }
        if let Some(col_vec) = colours_src {
            let idx = usize::try_from(i).map_err(|_| IoError::Malformed { at: at0, reason: "colour_missing" })?;
            if col_vec.get(idx).is_none() {
                return Err(IoError::Malformed { at: at0, reason: "colour_missing" });
            }
        }
    }
    for [a, b, c] in mesh.triangles() {
        if a >= v_count || b >= v_count || c >= v_count {
            return Err(IoError::Malformed { at: at0, reason: "face_index_out_of_range" });
        }
    }

    let mut out = String::with_capacity(64 * 1024);
    let _ = writeln!(out, "{}", variant.as_str());
    let _ = writeln!(out, "{v_count} {f_count} 0");

    for i in 0..v_count {
        let p = mesh.vertex(i).ok_or(IoError::Malformed { at: at0, reason: "vertex_missing" })?;
        let [sx, sy, sz] = scale_from_metres_finite(p, opts.unit, at0)?;
        let _ = write!(out, "{sx} {sy} {sz}");
        if let Some([nx_col, ny_col, nz_col]) = normals_src {
            let idx = usize::try_from(i).map_err(|_| IoError::Malformed { at: at0, reason: "normal_missing" })?;
            let nx = nx_col.get(idx).copied().ok_or(IoError::Malformed { at: at0, reason: "normal_missing" })?;
            let ny = ny_col.get(idx).copied().ok_or(IoError::Malformed { at: at0, reason: "normal_missing" })?;
            let nz = nz_col.get(idx).copied().ok_or(IoError::Malformed { at: at0, reason: "normal_missing" })?;
            let _ = write!(out, " {nx} {ny} {nz}");
        }
        if let Some(col_vec) = colours_src {
            let idx = usize::try_from(i).map_err(|_| IoError::Malformed { at: at0, reason: "colour_missing" })?;
            let [r, g, b] =
                col_vec.get(idx).copied().ok_or(IoError::Malformed { at: at0, reason: "colour_missing" })?;
            let _ = write!(out, " {r} {g} {b}");
        }
        out.push('\n');
        if out.len() >= 60 * 1024 {
            sink.write_bytes(out.as_bytes())?;
            out.clear();
        }
    }

    for [a, b, c] in mesh.triangles() {
        let _ = writeln!(out, "3 {a} {b} {c}");
        if out.len() >= 60 * 1024 {
            sink.write_bytes(out.as_bytes())?;
            out.clear();
        }
    }

    if !out.is_empty() {
        sink.write_bytes(out.as_bytes())?;
    }

    Ok(OffExportSummary {
        variant,
        unit: opts.unit,
        vertices: v_count,
        faces: f_count,
        bytes_written: sink.bytes_written().saturating_sub(start_bytes),
    })
}

/// Writes `mesh` as a canonical two-line ASCII OFF byte vector.
pub fn write_off_bytes(mesh: &Mesh, opts: &OffExportOptions) -> Result<(Vec<u8>, OffExportSummary), IoError> {
    let mut sink = VecByteSink::default();
    let summary = write_off(mesh, opts, &mut sink)?;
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

fn parse_unit_symbol(s: &str) -> Option<LengthUnit> {
    LengthUnit::ALL.iter().copied().find(|u| u.symbol() == s)
}

/// Returns the registered `FormatId` (`"mesh-off"`).
pub fn off_format_id() -> Result<FormatId, fid_io_reg::report::ReportError> {
    FormatId::new(OFF_FORMAT_ID)
}

/// Format descriptor for ASCII OFF import (8 line-terminated magics @ priority 94, ext `.off`).
///
/// Because `fid-io-reg` caps format descriptors at `MAX_SIGNATURES = 8`, the 8 slots cover
/// `OFF`, `COFF`, `NOFF`, and `STOFF` with `\n` and `\r\n` terminators. Compound OFF
/// variants (`CNOFF`, `STCOFF`, `STNOFF`, `STCNOFF`) and single-line headers use the named
/// `import.mesh_off@1` command.
pub fn off_import_descriptor() -> Result<FormatDescriptor, fid_io_reg::DetectError> {
    let format =
        off_format_id().map_err(|_| fid_io_reg::DetectError::Invalid { field: "format", reason: "bad format id" })?;
    let sigs = vec![
        Signature::new(0, Matcher::Bytes(b"OFF\n".to_vec()), 94)?,
        Signature::new(0, Matcher::Bytes(b"OFF\r\n".to_vec()), 94)?,
        Signature::new(0, Matcher::Bytes(b"COFF\n".to_vec()), 94)?,
        Signature::new(0, Matcher::Bytes(b"COFF\r\n".to_vec()), 94)?,
        Signature::new(0, Matcher::Bytes(b"NOFF\n".to_vec()), 94)?,
        Signature::new(0, Matcher::Bytes(b"NOFF\r\n".to_vec()), 94)?,
        Signature::new(0, Matcher::Bytes(b"STOFF\n".to_vec()), 94)?,
        Signature::new(0, Matcher::Bytes(b"STOFF\r\n".to_vec()), 94)?,
    ];
    let opts_schema = CValue::Obj(BTreeMap::from([
        ("additionalProperties".to_string(), CValue::Bool(false)),
        ("properties".to_string(), CValue::Obj(BTreeMap::new())),
        ("type".to_string(), CValue::Str("object".to_string())),
    ]));
    FormatDescriptor::new(
        format,
        VersionRange::new("1.0", "1.0")?,
        sigs,
        vec!["off".to_string()],
        opts_schema,
        Phase::new(2).ok_or(fid_io_reg::DetectError::Invalid { field: "phase", reason: "bad phase" })?,
        Origin::FirstParty,
        Direction::Import,
    )
}

/// Format descriptor for ASCII OFF export (`colours`, `normals`, `unit`).
pub fn off_export_descriptor() -> Result<FormatDescriptor, fid_io_reg::DetectError> {
    let format =
        off_format_id().map_err(|_| fid_io_reg::DetectError::Invalid { field: "format", reason: "bad format id" })?;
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
    props.insert(
        "unit".to_string(),
        CValue::Obj(BTreeMap::from([
            ("default".to_string(), CValue::Str("m".to_string())),
            (
                "enum".to_string(),
                CValue::Arr(LengthUnit::ALL.iter().map(|u| CValue::Str(u.symbol().to_string())).collect()),
            ),
            ("type".to_string(), CValue::Str("string".to_string())),
        ])),
    );
    let opts_schema = CValue::Obj(BTreeMap::from([
        ("additionalProperties".to_string(), CValue::Bool(false)),
        ("properties".to_string(), CValue::Obj(props)),
        ("type".to_string(), CValue::Str("object".to_string())),
    ]));
    FormatDescriptor::new(
        format,
        VersionRange::new("1.0", "1.0")?,
        Vec::new(),
        vec!["off".to_string()],
        opts_schema,
        Phase::new(2).ok_or(fid_io_reg::DetectError::Invalid { field: "phase", reason: "bad phase" })?,
        Origin::FirstParty,
        Direction::Export,
    )
}

/// Atomically registers both import and export descriptors for `mesh-off` in `reg`.
pub fn register_off(reg: &mut Registry) -> Result<(), IoError> {
    let imp =
        off_import_descriptor().map_err(|_| IoError::Malformed { at: Position::byte(0), reason: "descriptor" })?;
    let exp =
        off_export_descriptor().map_err(|_| IoError::Malformed { at: Position::byte(0), reason: "descriptor" })?;
    register_atomic(reg, vec![imp, exp])
}

/// `fid-io-reg` import reader for `mesh-off` (`import.mesh_off@1`).
///
/// Never calls `sink.declare_unit(...)` so callers omitting `unit` fail closed with
/// [`IoError::UnitRequired`].
#[derive(Debug, Clone)]
pub struct OffReader {
    format: FormatId,
    info: ReaderInfo,
}

impl OffReader {
    /// Constructs the first-party OFF reader (`fid-io-mesh-off` v1.0.0).
    pub fn new() -> Result<Self, ImportError> {
        let format = off_format_id().map_err(|_| ImportError::Internal("invalid mesh-off format id"))?;
        let id = ReaderId::new("fid-io-mesh-off").map_err(|_| ImportError::Internal("invalid off reader id"))?;
        let version = VersionToken::new("1.0.0").map_err(|_| ImportError::Internal("invalid off reader version"))?;
        Ok(Self { format, info: ReaderInfo { id, version } })
    }
}

impl Reader for OffReader {
    fn format(&self) -> &FormatId {
        &self.format
    }

    fn info(&self) -> &ReaderInfo {
        &self.info
    }

    fn options(&self, given: &CValue) -> Result<CValue, &'static str> {
        let CValue::Obj(o) = given else {
            return Err("options must be an object");
        };
        if !o.is_empty() {
            return Err("mesh-off import takes no format options");
        }
        Ok(CValue::Obj(BTreeMap::new()))
    }

    fn read(&self, _opts: &CValue, sink: &mut StageSink<'_, '_>, report: &mut ReportBuilder) -> Result<(), IoError> {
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

        // Decode unscaled (`LengthUnit::M`); do NOT call `sink.declare_unit(...)` so the
        // import skeleton enforces `UnitRequired` and records caller unit in provenance.
        let frame = FrameRef::from_bytes([0u8; 16]);
        let decoded = read_off_slice_charged(&raw, LengthUnit::M, frame, sink.source().budget_mut())
            .map_err(|e| e.to_io_error(Position::byte(0)))?;
        drop(raw);

        if let Ok(ver) = VersionToken::new("1.0") {
            sink.declare_format_version(ver);
        }
        sink.declare("variant", UntrustedText::new(decoded.variant.as_str()));
        sink.declare("source_precision", UntrustedText::new(decoded.built.source_precision().as_str()));

        let counts = decoded.built.counts();
        if let Ok(tn) = TypeName::new("mesh.vertex") {
            report.count(&tn, counts.vertices);
        }
        if counts.faces > 0 {
            if let Ok(tn) = TypeName::new("mesh.face") {
                report.count(&tn, counts.faces);
            }
        }
        if decoded.triangulated_faces > 0 {
            if let Ok(tn) = TypeName::new("mesh.triangulated_face") {
                report.count(&tn, decoded.triangulated_faces);
            }
        }
        if decoded.dropped_face_colours > 0 {
            if let (Ok(tn), Ok(pos), Ok(code)) =
                (TypeName::new("off.face_colour"), ReportPos::new(Position::byte(0)), Code::new("property_not_staged"))
            {
                report.drop_item(&tn, pos, &code, &UntrustedText::new(&decoded.dropped_face_colours.to_string()));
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
            if let (Ok(tn), Ok(pos), Ok(code)) = (
                TypeName::new("off.vertex_normal"),
                ReportPos::new(Position::byte(0)),
                Code::new("property_not_staged"),
            ) {
                report.drop_item(&tn, pos, &code, &UntrustedText::new(&format!("normal:{}", counts.vertices)));
            }
        }
        if attrs.colour.is_some() {
            if let (Ok(tn), Ok(pos), Ok(code)) = (
                TypeName::new("off.vertex_colour"),
                ReportPos::new(Position::byte(0)),
                Code::new("property_not_staged"),
            ) {
                report.drop_item(&tn, pos, &code, &UntrustedText::new(&format!("colour:{}", counts.vertices)));
            }
        }
        for (col_name, col) in custom_attrs {
            if let (Ok(tn), Ok(pos), Ok(code)) = (
                TypeName::new("off.vertex_property"),
                ReportPos::new(Position::byte(0)),
                Code::new("property_not_staged"),
            ) {
                report.drop_item(
                    &tn,
                    pos,
                    &code,
                    &UntrustedText::new(&format!("{col_name}:{}", col.scalar_type().as_str())),
                );
            }
        }

        let (type_id, name, payload) = match &decoded.built {
            BuiltGeometry::Mesh(bm) => (STL_ELEMENT_TYPE, "off-mesh", encode_staged_mesh_payload(&bm.mesh)),
            BuiltGeometry::PointSet(bp) => {
                (PLY_POINT_SET_ELEMENT_TYPE, "off-point-set", encode_staged_point_set_payload(&bp.points))
            }
        };
        sink.add_entity(type_id, &UntrustedText::new(name), &payload, Position::byte(0), report)?;
        Ok(())
    }
}

/// `fid-io-reg` export writer for `mesh-off` (`export.mesh_off@1`).
#[derive(Debug, Clone)]
pub struct OffWriter {
    format: FormatId,
    version: VersionToken,
}

impl OffWriter {
    /// Constructs the first-party OFF writer (`1.0.0`).
    pub fn new() -> Result<Self, ExportError> {
        let format = off_format_id().map_err(|_| ExportError::Internal("invalid mesh-off format id"))?;
        let version = VersionToken::new("1.0.0").map_err(|_| ExportError::Internal("invalid off writer version"))?;
        Ok(Self { format, version })
    }
}

fn parse_off_export_opts(v: &CValue) -> Result<OffExportOptions, &'static str> {
    let CValue::Obj(o) = v else {
        return Err("options must be an object");
    };
    if o.keys().any(|k| !matches!(k.as_str(), "colours" | "normals" | "unit")) {
        return Err("unknown mesh-off export option");
    }
    let include_colours = match o.get("colours") {
        None => true,
        Some(CValue::Bool(b)) => *b,
        Some(_) => return Err("colours must be a boolean"),
    };
    let include_normals = match o.get("normals") {
        None => true,
        Some(CValue::Bool(b)) => *b,
        Some(_) => return Err("normals must be a boolean"),
    };
    let unit = match o.get("unit") {
        None => LengthUnit::M,
        Some(CValue::Str(s)) => parse_unit_symbol(s).ok_or("unknown length unit")?,
        Some(_) => return Err("unit must be a string"),
    };
    Ok(OffExportOptions { unit, include_normals, include_colours })
}

impl Writer for OffWriter {
    type Source = Mesh;

    fn format(&self) -> &FormatId {
        &self.format
    }

    fn version(&self) -> &VersionToken {
        &self.version
    }

    fn options(&self, given: &CValue) -> Result<CValue, &'static str> {
        let parsed = parse_off_export_opts(given)?;
        Ok(CValue::Obj(BTreeMap::from([
            ("colours".to_string(), CValue::Bool(parsed.include_colours)),
            ("normals".to_string(), CValue::Bool(parsed.include_normals)),
            ("unit".to_string(), CValue::Str(parsed.unit.symbol().to_string())),
        ])))
    }

    fn write(
        &self,
        src: &Mesh,
        opts: &CValue,
        sink: &mut dyn ByteSink,
        _report: &mut ReportBuilder,
    ) -> Result<(), IoError> {
        let parsed = parse_off_export_opts(opts)
            .map_err(|_| IoError::Malformed { at: Position::byte(0), reason: "invalid_export_options" })?;
        let _ = write_off(src, &parsed, sink)?;
        Ok(())
    }
}

/// Builds the `import.mesh_off@1` command on the `fid-io-reg` import skeleton.
pub fn import_mesh_off_command() -> Result<ImportCommand<OffReader>, ImportError> {
    ImportCommand::new(OffReader::new()?, &[])
}

/// Builds the `export.mesh_off@1` command on the `fid-io-reg` export skeleton.
pub fn export_mesh_off_command() -> Result<ExportCommand<OffWriter>, ExportError> {
    ExportCommand::new(OffWriter::new()?, &[])
}

/// Builds the registry [`CommandDef`]s for `import.mesh_off@1` and `export.mesh_off@1`.
pub fn off_command_defs(reg: &Registry) -> Result<Vec<CommandDef>, String> {
    let fmt = off_format_id().map_err(|e| e.to_string())?;
    let imp = import::command::format_def(reg, &fmt, &[]).map_err(|e| e.to_string())?;
    let exp = export::command::format_def(reg, &fmt, &[]).map_err(|e| e.to_string())?;
    Ok(vec![imp, exp])
}
