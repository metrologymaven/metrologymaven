//! Canonical domain types, exact positive decimal representation, and closed ISO 1101 /
//! ASME Y14.5 GD&T vocabulary for `fid-fcf-verify`.

use std::cmp::Ordering;

use fid_gps::dmt::{Dialect, RowStatus};
use fid_io_reg::UntrustedText;
use fid_types::Digest;
use fid_uuid::Uuid;

/// Maximum length of an authored tolerance decimal lexeme (chars).
pub const MAX_DECIMAL_LEN: usize = 32;
/// Maximum length of untrusted drawing text fields (balloon ID, feature label, raw OCR).
pub const MAX_TEXT_CHARS: usize = 256;
/// Maximum FCF proposals in a single drawing verification envelope (matches `fid-agent`).
pub const MAX_PROPOSALS: usize = 500;
/// Maximum raw JSON envelope payload size (1 MiB).
pub const MAX_PAYLOAD_BYTES: usize = 1024 * 1024;
/// Maximum JSON nesting depth.
pub const MAX_JSON_DEPTH: usize = 12;

/// Exact authored positive decimal number (e.g. `"0.050"`), preserved verbatim without `f64`
/// rounding and comparable exactly across SI and inch length units.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExactPositiveDecimal {
    raw: String,
    /// Significant integer digits without decimal point (leading/trailing zeros retained in `raw`).
    int_part: String,
    frac_part: String,
}

impl ExactPositiveDecimal {
    /// Parses a strict positive decimal lexeme (`^\d+(\.\d+)?$` with at least one non-zero digit).
    /// Rejects signs, whitespace, scientific notation, NaN/Inf, zero, or lengths > `MAX_DECIMAL_LEN`.
    /// Inch callouts omitting a leading zero (e.g. `".005"` per ASME Y14.5-2018 §4.6.1) must be
    /// normalized with an explicit leading `"0"` (`"0.005"`) before verification.
    pub fn parse(s: &str) -> Option<Self> {
        let b = s.as_bytes();
        if b.is_empty() || b.len() > MAX_DECIMAL_LEN {
            return None;
        }
        let (int_s, frac_s) = match s.split_once('.') {
            Some((i, f)) => {
                if i.is_empty() || f.is_empty() {
                    return None;
                }
                (i, f)
            }
            None => (s, ""),
        };
        if !int_s.bytes().all(|c| c.is_ascii_digit()) || !frac_s.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        let any_nonzero = int_s.bytes().any(|c| c != b'0') || frac_s.bytes().any(|c| c != b'0');
        if !any_nonzero {
            return None;
        }
        Some(Self { raw: s.to_owned(), int_part: int_s.to_owned(), frac_part: frac_s.to_owned() })
    }

    /// Exact authored decimal text (preserving trailing significant zeros like `"0.050"`).
    pub fn as_str(&self) -> &str {
        &self.raw
    }

    /// Multiplies this exact decimal by `factor` (a positive integer) and returns canonical
    /// `(int_digits_no_leading_zeros, frac_digits_no_trailing_zeros)` for overflow-free exact
    /// comparison across units.
    fn scaled_decimal_parts(&self, factor: u64) -> (String, String) {
        let frac_len = self.frac_part.len();
        let mut digits: Vec<u8> = Vec::with_capacity(self.int_part.len() + frac_len);
        for b in self.int_part.bytes().chain(self.frac_part.bytes()) {
            digits.push(b - b'0');
        }
        // Multiply big decimal integer `digits` (MSB first) by `factor`.
        let mut prod_rev: Vec<u8> = Vec::with_capacity(digits.len() + 20);
        let mut carry: u128 = 0;
        for &d in digits.iter().rev() {
            let v = u128::from(d) * u128::from(factor) + carry;
            prod_rev.push((v % 10) as u8);
            carry = v / 10;
        }
        while carry > 0 {
            prod_rev.push((carry % 10) as u8);
            carry /= 10;
        }
        while prod_rev.len() <= frac_len {
            prod_rev.push(0);
        }
        prod_rev.reverse();
        let split = prod_rev.len() - frac_len;
        let int_slice = &prod_rev[..split];
        let frac_slice = &prod_rev[split..];

        let first_nz = int_slice.iter().position(|&d| d != 0).unwrap_or(int_slice.len());
        let int_norm: String = if first_nz == int_slice.len() {
            "0".to_owned()
        } else {
            int_slice[first_nz..].iter().map(|&d| char::from(b'0' + d)).collect()
        };
        let last_nz = frac_slice.iter().rposition(|&d| d != 0).map_or(0, |idx| idx + 1);
        let frac_norm: String = frac_slice[..last_nz].iter().map(|&d| char::from(b'0' + d)).collect();
        (int_norm, frac_norm)
    }
}

/// Supported linear tolerance units with exact integer nanometre factors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LengthUnit {
    Millimetre,
    Inch,
    Micrometre,
    Metre,
}

impl LengthUnit {
    /// Parses canonical or common drawing unit tokens (case-insensitive).
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "mm" | "millimetre" | "millimeter" => Some(Self::Millimetre),
            "in" | "inch" | "inches" => Some(Self::Inch),
            "um" | "µm" | "μm" | "micrometre" | "micrometer" => Some(Self::Micrometre),
            "m" | "metre" | "meter" => Some(Self::Metre),
            _ => None,
        }
    }

    /// Canonical wire spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Millimetre => "mm",
            Self::Inch => "in",
            Self::Micrometre => "um",
            Self::Metre => "m",
        }
    }

    /// Exact integer nanometres per unit (`1 in == 25.4 mm == 25_400_000 nm`).
    pub const fn nanometres_factor(self) -> u64 {
        match self {
            Self::Metre => 1_000_000_000,
            Self::Inch => 25_400_000,
            Self::Millimetre => 1_000_000,
            Self::Micrometre => 1_000,
        }
    }
}

/// Exact overflow-free comparison of `(val_a, unit_a)` vs `(val_b, unit_b)` without floating-point.
pub fn cmp_exact_length(
    a: &ExactPositiveDecimal,
    unit_a: LengthUnit,
    b: &ExactPositiveDecimal,
    unit_b: LengthUnit,
) -> Ordering {
    let (ai, af) = a.scaled_decimal_parts(unit_a.nanometres_factor());
    let (bi, bf) = b.scaled_decimal_parts(unit_b.nanometres_factor());
    ai.len()
        .cmp(&bi.len())
        .then_with(|| ai.as_bytes().cmp(bi.as_bytes()))
        .then_with(|| af.as_bytes().cmp(bf.as_bytes()))
}

/// All 15 geometric tolerance characteristics across ISO 1101 and ASME Y14.5.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Characteristic {
    Flatness,
    Straightness,
    Circularity,
    Cylindricity,
    ProfileOfALine,
    ProfileOfASurface,
    Perpendicularity,
    Parallelism,
    Angularity,
    Position,
    Concentricity,
    Coaxiality,
    Symmetry,
    CircularRunout,
    TotalRunout,
}

impl Characteristic {
    /// Parses a characteristic symbol or name (Unicode GD&T glyph, canonical snake_case, or
    /// standard English name/abbreviation). Anything outside the closed table returns `None`.
    pub fn parse(raw: &str) -> Option<Self> {
        let t = raw.trim();
        // Check exact Unicode ISO 1101 / ASME Y14.5 glyphs first.
        match t {
            "⏥" => return Some(Self::Flatness),
            "⏤" => return Some(Self::Straightness),
            "○" => return Some(Self::Circularity),
            "⌭" => return Some(Self::Cylindricity),
            "⌒" => return Some(Self::ProfileOfALine),
            "⌓" => return Some(Self::ProfileOfASurface),
            "⊥" => return Some(Self::Perpendicularity),
            "∥" => return Some(Self::Parallelism),
            "∠" => return Some(Self::Angularity),
            "⌖" => return Some(Self::Position),
            "◎" => return Some(Self::Concentricity),
            "⌯" => return Some(Self::Symmetry),
            "↗" => return Some(Self::CircularRunout),
            "⌰" => return Some(Self::TotalRunout),
            _ => {}
        }
        match t.to_ascii_lowercase().as_str() {
            "flatness" | "flat" => Some(Self::Flatness),
            "straightness" | "straight" => Some(Self::Straightness),
            "circularity" | "roundness" | "circ" => Some(Self::Circularity),
            "cylindricity" | "cyl" => Some(Self::Cylindricity),
            "profile_of_a_line" | "line_profile" | "lineprofile" | "profile of a line" => Some(Self::ProfileOfALine),
            "profile_of_a_surface" | "surface_profile" | "surfaceprofile" | "profile of a surface" => {
                Some(Self::ProfileOfASurface)
            }
            "perpendicularity" | "perp" => Some(Self::Perpendicularity),
            "parallelism" | "para" | "par" => Some(Self::Parallelism),
            "angularity" | "ang" => Some(Self::Angularity),
            "position" | "pos" | "true_position" => Some(Self::Position),
            "concentricity" | "conc" => Some(Self::Concentricity),
            "coaxiality" | "coax" => Some(Self::Coaxiality),
            "symmetry" | "sym" => Some(Self::Symmetry),
            "circular_runout" | "circularrunout" | "runout" => Some(Self::CircularRunout),
            "total_runout" | "totalrunout" => Some(Self::TotalRunout),
            _ => None,
        }
    }

    /// Canonical snake_case name used in `fid-gps` DMT keys for `dialect`.
    pub const fn dmt_name(self, dialect: Dialect) -> &'static str {
        match (self, dialect) {
            (Self::Flatness, _) => "flatness",
            (Self::Straightness, _) => "straightness",
            (Self::Circularity, Dialect::Iso) => "roundness",
            (Self::Circularity, Dialect::Asme) => "circularity",
            (Self::Cylindricity, _) => "cylindricity",
            (Self::ProfileOfALine, _) => "profile_of_a_line",
            (Self::ProfileOfASurface, _) => "profile_of_a_surface",
            (Self::Perpendicularity, _) => "perpendicularity",
            (Self::Parallelism, _) => "parallelism",
            (Self::Angularity, _) => "angularity",
            (Self::Position, _) => "position",
            (Self::Concentricity, _) => "concentricity",
            (Self::Coaxiality, _) => "coaxiality",
            (Self::Symmetry, _) => "symmetry",
            (Self::CircularRunout, _) => "circular_runout",
            (Self::TotalRunout, _) => "total_runout",
        }
    }

    /// Canonical dialect-independent slug.
    pub const fn as_str(self) -> &'static str {
        self.dmt_name(Dialect::Asme)
    }

    /// True for form tolerances (ISO 1101 §17.1–17.4 / ASME Y14.5 §5): DRF is strictly forbidden.
    pub const fn is_form(self) -> bool {
        matches!(self, Self::Flatness | Self::Straightness | Self::Circularity | Self::Cylindricity)
    }

    /// True for profile tolerances: DRF is optional (form-only or oriented/located).
    pub const fn is_profile(self) -> bool {
        matches!(self, Self::ProfileOfALine | Self::ProfileOfASurface)
    }

    /// True for orientation, location, and runout tolerances: DRF is mandatory.
    pub const fn requires_drf(self) -> bool {
        !self.is_form() && !self.is_profile()
    }
}

/// Tolerance zone shape prefix in an FCF compartment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ZoneShape {
    /// Default two parallel planes/lines or non-diametrical zone.
    Planar,
    /// Cylindrical / circular diameter zone (`Ø`).
    Diametrical,
    /// Spherical diameter zone (`SØ`).
    Spherical,
    /// Explicit non-diametrical / width zone.
    NonDiametrical,
}

impl ZoneShape {
    pub fn parse(s: &str) -> Option<Self> {
        let trimmed = s.trim();
        match trimmed {
            "Ø" | "ø" | "⌀" => return Some(Self::Diametrical),
            "SØ" | "sØ" | "sø" | "Sø" | "S⌀" | "s⌀" => return Some(Self::Spherical),
            _ => {}
        }
        match trimmed.to_ascii_lowercase().as_str() {
            "" | "planar" | "none" | "default" => Some(Self::Planar),
            "diametrical" | "diameter" | "cylindrical" | "dia" => Some(Self::Diametrical),
            "spherical" | "sdia" | "sphere" => Some(Self::Spherical),
            "non_diametrical" | "nondiametrical" | "width" => Some(Self::NonDiametrical),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Planar => "planar",
            Self::Diametrical => "diametrical",
            Self::Spherical => "spherical",
            Self::NonDiametrical => "non_diametrical",
        }
    }
}

/// Material-condition modifier applied to the tolerance value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MaterialModifier {
    None,
    /// Maximum Material Condition (`Ⓜ` / `M`).
    Mmc,
    /// Least Material Condition (`Ⓛ` / `L`).
    Lmc,
    /// Regardless of Feature Size (`Ⓢ` / `S`, legacy ASME Y14.5M-1982 only).
    Rfs,
}

impl MaterialModifier {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "" | "none" => Some(Self::None),
            "m" | "mmc" | "Ⓜ" | "maximum" => Some(Self::Mmc),
            "l" | "lmc" | "Ⓛ" | "least" => Some(Self::Lmc),
            "s" | "rfs" | "Ⓢ" | "regardless" => Some(Self::Rfs),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Mmc => "mmc",
            Self::Lmc => "lmc",
            Self::Rfs => "rfs",
        }
    }

    pub const fn dmt_token(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::Mmc => Some("mmc"),
            Self::Lmc => Some("lmc"),
            Self::Rfs => Some("rfs"),
        }
    }
}

/// Additional ISO 1101 / ASME Y14.5 tolerance-zone modifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ExtraModifier {
    CommonZone,
    FreeState,
    ProjectedZone,
    TangentPlane,
    UnequallyDisposed,
    Statistical,
    Independency,
    Envelope,
}

impl ExtraModifier {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "cz" | "common_zone" | "combined_zone" => Some(Self::CommonZone),
            "f" | "free_state" | "Ⓕ" => Some(Self::FreeState),
            "p" | "projected_zone" | "Ⓟ" => Some(Self::ProjectedZone),
            "t" | "tangent_plane" | "Ⓣ" => Some(Self::TangentPlane),
            "u" | "unequally_disposed" | "Ⓤ" | "uz" => Some(Self::UnequallyDisposed),
            "st" | "statistical" => Some(Self::Statistical),
            "i" | "independency" | "Ⓘ" => Some(Self::Independency),
            "e" | "envelope" | "Ⓔ" => Some(Self::Envelope),
            _ => None,
        }
    }

    pub const fn dmt_token(self) -> &'static str {
        match self {
            Self::CommonZone => "cz",
            Self::FreeState => "free_state",
            Self::ProjectedZone => "projected",
            Self::TangentPlane => "tangent_plane",
            Self::UnequallyDisposed => "unequal",
            Self::Statistical => "statistical",
            Self::Independency => "independency",
            Self::Envelope => "envelope",
        }
    }
}

/// Material-boundary / mobility modifier attached to a datum reference compartment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DatumModifier {
    None,
    /// Maximum Material Boundary (`Ⓜ` / `M`).
    Mmb,
    /// Least Material Boundary (`Ⓛ` / `L`).
    Lmb,
    /// Regardless of Material Boundary (`Ⓢ` / `S`, legacy explicit symbol).
    Rmb,
    /// Translation modifier (`▷` / `TRANSLATION`, ASME Y14.5).
    Translation,
}

impl DatumModifier {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "" | "none" => Some(Self::None),
            "m" | "mmb" | "mmc" | "Ⓜ" => Some(Self::Mmb),
            "l" | "lmb" | "lmc" | "Ⓛ" => Some(Self::Lmb),
            "s" | "rmb" | "rfs" | "Ⓢ" => Some(Self::Rmb),
            "translation" | "▷" | "trans" => Some(Self::Translation),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Mmb => "mmb",
            Self::Lmb => "lmb",
            Self::Rmb => "rmb",
            Self::Translation => "translation",
        }
    }
}

/// Normalized 2D bounding box of a callout on a drawing sheet (`[0, 1] × [0, 1]`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DrawingBBox {
    pub page: u32,
    pub x_min: f64,
    pub y_min: f64,
    pub x_max: f64,
    pub y_max: f64,
}

/// Proposed datum compartment (single `"A"` or compound `"A-B"`) inside an FCF segment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatumRefProposal {
    /// Datum label text (single `"A"` or compound `"A-B"`).
    pub label: String,
    /// Raw modifier token (parsed via [`DatumModifier::parse`]).
    pub modifier_raw: String,
    /// Whether the referenced datum feature is a feature of size (required for `MMB`/`LMB`).
    pub is_feature_of_size: bool,
}

/// One proposed tier/segment of a Feature Control Frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FcfSegmentProposal {
    /// Authored decimal tolerance text (e.g. `"0.050"`).
    pub tolerance_text: String,
    /// Unit token (e.g. `"mm"`, `"in"`).
    pub unit_raw: String,
    /// Zone shape token (e.g. `"planar"`, `"diametrical"`, `"Ø"`, `"SØ"`).
    pub zone_shape_raw: String,
    /// Material modifier token (`""`, `"M"`, `"L"`, `"S"`).
    pub material_modifier_raw: String,
    /// Additional tolerance-zone modifier tokens (e.g. `["CZ"]`).
    pub extra_modifiers_raw: Vec<String>,
    /// Ordered DRF compartments (Primary, Secondary, Tertiary).
    pub datums: Vec<DatumRefProposal>,
}

/// One untrusted FCF callout proposed by a local VLM/OCR drawing extractor.
#[derive(Debug, Clone, PartialEq)]
pub struct FcfProposal {
    /// Drawing balloon / item identifier (C6 untrusted text).
    pub balloon_id: UntrustedText,
    /// Human-readable target feature label from drawing (C6 untrusted text).
    pub feature_label: UntrustedText,
    /// Raw OCR / VLM transcription for audit traceability (C6 untrusted text).
    pub raw_ocr_text: UntrustedText,
    /// Optional 2D sheet bounding box.
    pub bbox: Option<DrawingBBox>,
    /// Raw characteristic symbol/name proposed by extractor.
    pub characteristic_raw: String,
    /// Whether the controlled feature is a feature of size (bore, pin, slot, sphere, width).
    pub is_feature_of_size: bool,
    /// 1 segment for standard FCF; 2 segments (upper + lower) for composite FCF.
    pub segments: Vec<FcfSegmentProposal>,
    /// Advisory local extractor score in `[0.0, 1.0]` (never bypasses deterministic rules!).
    pub ocr_confidence: Option<f64>,
}

/// Top-level untrusted VLM/OCR drawing extraction envelope (`fid.fcf-proposal/1`).
#[derive(Debug, Clone, PartialEq)]
pub struct ProposalEnvelope {
    /// Local VLM/OCR model identifier (C6 untrusted text).
    pub source_model: UntrustedText,
    /// Client/extractor tool identifier (C6 untrusted text).
    pub source_client: UntrustedText,
    /// SHA-256 digest of the source 2D drawing file bytes.
    pub source_drawing_digest: Digest,
    /// Target GD&T dialect (`asme` or `iso`).
    pub dialect: Dialect,
    /// Governing standard editions for `fid-gps` DMT lookup (e.g. `["y14.5-2018"]`).
    pub editions: Vec<String>,
    /// Extracted candidate FCFs.
    pub proposals: Vec<FcfProposal>,
}

/// Certified datum compartment after ISO 5459 / ASME Y14.5 validation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CertifiedDatumRef {
    /// Validated uppercase datum letters (`["A"]` or `["A", "B"]` for compound).
    pub letters: Vec<String>,
    /// Canonical hyphen-joined label (`"A"` or `"A-B"`).
    pub canonical_label: String,
    /// Validated datum modifier.
    pub modifier: DatumModifier,
}

/// Certified FCF segment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CertifiedFcfSegment {
    pub tolerance: ExactPositiveDecimal,
    pub unit: LengthUnit,
    pub zone_shape: ZoneShape,
    pub material_modifier: MaterialModifier,
    pub extra_modifiers: Vec<ExtraModifier>,
    pub datums: Vec<CertifiedDatumRef>,
    /// Resolved DMT row key from `fid-gps::resolve::resolve`.
    pub dmt_row: String,
    pub dmt_row_status: RowStatus,
    pub dmt_variant: String,
    pub dmt_chain_digest: Digest,
    pub dmt_limitations: Vec<String>,
}

/// A single drawing FCF that passed ALL ISO 1101 / ASME Y14.5 rules AND `fid-gps` DMT resolution.
///
/// Strictly obeys `D-031`: `governance_status` is unconditionally `"proposed"` until a human
/// explicitly adopts it into an inspection plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CertifiedFcf {
    /// Deterministic RFC 9562 UUIDv5 bound to `(source_drawing_digest, balloon_id, canonical_fcf)`.
    pub characteristic_id: Uuid,
    /// Original 0-based index in `ProposalEnvelope::proposals`.
    pub proposal_index: usize,
    /// Drawing balloon identifier (C6 untrusted text).
    pub balloon_id: UntrustedText,
    /// Drawing feature label (C6 untrusted text).
    pub feature_label: UntrustedText,
    /// Certified geometric characteristic.
    pub characteristic: Characteristic,
    /// Certified dialect.
    pub dialect: Dialect,
    /// Certified FCF segments (1 for standard, 2 for composite).
    pub segments: Vec<CertifiedFcfSegment>,
    /// Governing DMT table digest verified against.
    pub dmt_digest: Digest,
    /// Always `"proposed"` (`D-031` non-adoption guarantee).
    pub governance_status: &'static str,
}
