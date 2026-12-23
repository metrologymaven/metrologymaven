//! Schema-generated command argument forms (`VIZ.SHELL.PALETTE.FORMS`, `REQ-001`..`REQ-005`).
//!
//! # Architecture & Isolation (`lint-allowlist.toml`, `CONSTITUTION` §4, §8, `C6`)
//!
//! - **Core-free `[surfaces]` crate:** `fid-shell` never links `fid-registry`, `fid-bus`, or
//!   `fid-store`. Quantity kinds and unit symbols are validated via core-free [`QuantityCatalog`]
//!   (shipping exact `GEO.FRAME.UNITS` rational factors and `fid-quantity-catalogue/1` /
//!   `fid-quantity-kinds/1` parsers); live `params.*` FPL evaluation plugs in via
//!   [`FormPreconditionEvaluator`] (implemented in `fid-view-cmd::palette`); viewport entity picks
//!   plug in via [`SelectionSource`].
//! - **Exact decimal preservation (`REQ-002`, `AC-2`):** Authored `x-quantity` inputs are stored
//!   strictly as [`FieldValue::Decimal`] (`{ text, unit }`), normalized purely by character/digit
//!   transforms through [`UiText::parse_locale_decimal`] (`REQ-004`, `AC-3`), checked against SI
//!   schema bounds via exact big-integer rational arithmetic (zero binary `f64` conversion of the
//!   user's decimal text), and submitted verbatim as `{"unit": "<symbol>", "value": "<decimal>"}`
//!   so `CORE.BUS.UNIT` performs the single journaled SI conversion.
//! - **Integer wire contract (`CORE.BUS.PIPE.VALID`):** `type: "integer"` fields parse exact
//!   signed integers within `-(2^53)..=(2^53)` and emit `CValue::Num(i as f64)` (never
//!   `CValue::I64`/`U64`, which `fid-bus` prescan rejects).
//! - **Accessible widget IDs & collision immunity (`REQ-005`, `AC-5`):** Each field exposes
//!   `field_id() == "<command id>/<parameter path>"` and renders through nested `PanelUi::with_scope`
//!   calls (one segment per scope, never embedding `'/'` in one key) producing
//!   `<panel_id>/<command id>/<parameter path>`. Auxiliary controls (unit comboboxes, inline errors,
//!   array add/remove, selection pickers, submit/cancel) live under non-`@` top scopes (`unit/`,
//!   `error/`, `ctrl/`, `action/`), making `DuplicateWidgetId` collisions mathematically impossible
//!   even if a command declares parameters literally named `"unit"` or `"error"`.
//! - **Reusable generator:** [`FormSpec::from_field_schema`] and [`CommandForm::render_ui`] power
//!   both the Command Palette form panel (`viz.palette.form`) and `VIZ.SHELL.TREE.INSPECT` editors.

mod help;
pub use help::{FormChoice, FormHelp};

use crate::a11y::{CheckedState, LiveRegion, ReasonCode, MAX_KEY_SEGMENT_BYTES, MAX_WIDGET_ID_SEGMENTS};
use crate::bus::ShellBus;
use crate::error::{DockError, FormError, L10nError, PaletteError};
use crate::palette::search::{
    CommandPalette, PaletteCommandDef, PaletteExecution, PreconditionError, PreconditionFailure, MAX_MANIFEST_BYTES,
    MAX_MANIFEST_COMMANDS, MAX_MANIFEST_DEPTH,
};
use crate::panel::{sanitize_untrusted_text, DockArea, MessageId, PanelDecl, PanelId, PanelUi, UiStyleToken};
use crate::theme::l10n::{
    Args, Catalog, CatalogEntry, LanguageTag, LocaleRules, LocalizedText, UiNumber, UiText, MAX_DECIMAL_EXPONENT,
    MAX_DECIMAL_LITERAL_BYTES, MAX_DECIMAL_SIG_DIGITS, MIN_DECIMAL_EXPONENT,
};
use core::cmp::Ordering;
use fid_canon::{format_number, parse_with_limits, to_canonical_bytes, CValue};
use fid_surface::{Envelope, Outcome};
use fid_types::{CommandId, Digest};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

/// Default opt-in panel ID for the command argument form panel (`VIZ.SHELL.PALETTE.FORMS`).
pub const PALETTE_FORM_PANEL_ID: &str = "viz.palette.form";
/// Maximum parameter schema byte size (`1 MiB`, parity with `CORE.REG.DEF.SCHEMA`).
pub const MAX_SCHEMA_BYTES: usize = 1024 * 1024;
/// Maximum schema nesting depth (`64`, parity with `CORE.REG.DEF.SCHEMA`).
pub const MAX_SCHEMA_DEPTH: usize = 64;
/// Maximum compiled form fields permitted in a single [`FormSpec`] (bounded resource guard).
pub const MAX_FORM_FIELDS: usize = 4_096;
/// Maximum repeatable array items managed in one interactive form.
pub const MAX_ARRAY_ITEMS_UI: usize = 1_024;
/// Maximum text input length accepted by a single text field (`64 KiB`).
pub const MAX_TEXT_INPUT_BYTES: usize = 64 * 1024;
/// Maximum entity ID UTF-8 byte length (parity with `fid-bus::handler::EntityId`).
pub const MAX_ENTITY_ID_BYTES: usize = 256;
/// Maximum exact JSON integer magnitude (`2^53`, parity with `CORE.BUS.PIPE.VALID`).
pub const MAX_SAFE_JSON_INT: i64 = 9_007_199_254_740_992;
/// Maximum catalogue document bytes (`1 MiB`, parity with `fid-registry::catalogue`).
pub const MAX_QUANTITY_CATALOGUE_BYTES: usize = 1024 * 1024;
/// Maximum kinds in one [`QuantityCatalog`].
pub const MAX_QUANTITY_KINDS: usize = 64;
/// Maximum units per quantity kind.
pub const MAX_UNITS_PER_KIND: usize = 64;

/// Canonical format string for full quantity catalogue documents (`fid-registry::catalogue`).
pub const QUANTITY_CATALOGUE_FORMAT: &str = "fid-quantity-catalogue/1";
/// Canonical format string for quantity kind fragments (`fid-registry-build`).
pub const QUANTITY_KINDS_FORMAT: &str = "fid-quantity-kinds/1";
/// Pinned `GEO.FRAME.UNITS` 256-bit Π hex constant (`c90fdaa2...3b139b22`).
pub const GEO_FRAME_PI_HEX: &str = "c90fdaa22168c234c4c6628b80dc1cd129024e088a67cc74020bbea63b139b22";
/// Little-endian 32-bit limbs of `GEO_FRAME_PI_HEX` (`Π = PI_256 / 2^254`).
const GEO_FRAME_PI_256: [u32; 8] =
    [0x3b13_9b22, 0x020b_bea6, 0x8a67_cc74, 0x2902_4e08, 0x80dc_1cd1, 0xc4c6_628b, 0x2168_c234, 0xc90f_daa2];
const GEO_FRAME_PI_SHIFT: i64 = 254;
const MAX_BIG_SHIFT: u64 = 4_096;

/// Maximum depth allowed for nested `PanelUi::with_scope` segments so auxiliary controls
/// (`<panel>/ctrl/remove/<cmd>/<path...>`) always stay within `MAX_WIDGET_ID_SEGMENTS` (`32`).
const MAX_RENDER_PATH_SEGMENTS: usize = MAX_WIDGET_ID_SEGMENTS - 5;

// Bundled English / l10n message IDs for form chrome (`crates/fid-shell/src/theme/l10n.rs`).
const MSG_FORM_TITLE: &str = "panel.viz.palette.form.title";
const MSG_FORM_SUBMIT: &str = "form.action.submit";
const MSG_FORM_CANCEL: &str = "form.action.cancel";
const MSG_FORM_ADD_ITEM: &str = "form.action.add_item";
const MSG_FORM_REMOVE_ITEM: &str = "form.action.remove_item";
const MSG_FORM_PICK_SELECTION: &str = "form.action.pick_selection";
const MSG_FORM_STATUS_READY: &str = "form.status.ready";
const MSG_FORM_STATUS_CAUTION: &str = "form.status.caution";
const MSG_FORM_STATUS_INVALID: &str = "form.status.invalid";
const MSG_FORM_UNIT_LABEL: &str = "form.field.unit_label";
const MSG_FORM_SI_UNIT_HINT: &str = "form.field.si_unit_hint";
const MSG_FORM_UNIT_ONLY_HINT: &str = "form.field.unit_only_hint";
const MSG_FORM_ITEM_LABEL: &str = "form.field.item_label";
const MSG_FORM_KEY_LABEL: &str = "form.field.key_label";
const MSG_FORM_NULL_TOGGLE: &str = "form.field.null_toggle";
const MSG_FORM_VARIANT_LABEL: &str = "form.field.variant_label";
const MSG_FORM_READONLY_BADGE: &str = "form.field.readonly_badge";

const MSG_FORM_MORE: &str = "form.more.open";
const MSG_FORM_LESS: &str = "form.more.close";
const MSG_FORM_DEFAULT: &str = "form.field.default";
const MSG_FORM_MISSING: &str = "form.field.missing";
const MSG_FORM_CLEAR: &str = "form.field.clear";
const MSG_FORM_NO_CHOICE: &str = "form.field.no_choice";
const MSG_FORM_WRONG: &str = "form.field.wrong";
const MSG_ERR_REQUIRED: &str = "form.error.required";
const MSG_ERR_UNIT_MISMATCH: &str = "form.error.unit_kind_mismatch";
const MSG_ERR_AMBIGUOUS_NUM: &str = "form.error.ambiguous_number";
const MSG_ERR_INVALID_DEC: &str = "form.error.invalid_decimal";
const MSG_ERR_DEC_RANGE: &str = "form.error.decimal_out_of_range";
const MSG_ERR_INVALID_INT: &str = "form.error.invalid_integer";
const MSG_ERR_BOUNDS: &str = "form.error.out_of_bounds";
const MSG_ERR_ENUM: &str = "form.error.invalid_enum";
const MSG_ERR_LEN: &str = "form.error.string_length";
const MSG_ERR_FORMAT: &str = "form.error.invalid_format";
const MSG_ERR_ENTITY_REF: &str = "form.error.bad_entity_ref";
const MSG_ERR_FILE_HANDLE: &str = "form.error.bad_file_handle";
const MSG_ERR_FILE_ENDING: &str = "form.error.bad_file_ending";
const MSG_ERR_JSON: &str = "form.error.invalid_json";
const MSG_ERR_PRECOND: &str = "form.error.precondition";
const MSG_ERR_BUS: &str = "form.error.bus_rejected";
const MSG_ERR_UNSUPPORTED: &str = "form.error.unsupported";

// ------------------------------------------------------------------ Closed 67-Keyword Registry Dialect

/// Sorted closed 67-keyword JSON Schema 2020-12 + project keyword table (`CORE.REG.DEF.SCHEMA` v3).
const REGISTRY_KEYWORDS_V3: [&str; 67] = [
    "$anchor",
    "$comment",
    "$defs",
    "$dynamicAnchor",
    "$dynamicRef",
    "$id",
    "$ref",
    "$schema",
    "$vocabulary",
    "additionalProperties",
    "allOf",
    "anyOf",
    "const",
    "contains",
    "contentEncoding",
    "contentMediaType",
    "contentSchema",
    "default",
    "dependentRequired",
    "dependentSchemas",
    "deprecated",
    "description",
    "else",
    "enum",
    "examples",
    "exclusiveMaximum",
    "exclusiveMinimum",
    "format",
    "if",
    "items",
    "maxContains",
    "maxItems",
    "maxLength",
    "maxProperties",
    "maximum",
    "minContains",
    "minItems",
    "minLength",
    "minProperties",
    "minimum",
    "multipleOf",
    "not",
    "oneOf",
    "path_like",
    "pattern",
    "patternProperties",
    "prefixItems",
    "properties",
    "propertyNames",
    "readOnly",
    "required",
    "then",
    "title",
    "type",
    "unevaluatedItems",
    "unevaluatedProperties",
    "uniqueItems",
    "value_of_record",
    "writeOnly",
    "x-extensions",
    "x-quantity",
    "x-ref",
    "x-selector",
    "x-standards-ref",
    "x-ui",
    "x-unit",
    "x-untrusted",
];

fn is_known_registry_keyword(name: &str) -> bool {
    REGISTRY_KEYWORDS_V3.binary_search(&name).is_ok()
}

// ------------------------------------------------------------------ Core-Free Quantity Catalog

fn gcd_u64(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    a
}

fn is_kind_name(s: &str) -> bool {
    let mut b = s.bytes();
    !s.is_empty()
        && s.len() <= 32
        && b.next().is_some_and(|c| c.is_ascii_lowercase())
        && b.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
}

fn is_unit_symbol(s: &str) -> bool {
    !s.is_empty() && s.len() <= 16 && s.bytes().all(|b| (b'!'..=b'~').contains(&b))
}

/// Exact rational conversion factor `num / den` (optionally times `GEO_FRAME_PI_256 / 2^254`)
/// from a unit to its kind's canonical SI unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct UnitFactor {
    pub num: u64,
    pub den: u64,
    pub times_pi: bool,
}

impl UnitFactor {
    /// Constructs a validated lowest-terms factor (`num > 0`, `den > 0`, `gcd(num, den) == 1`).
    pub fn new(num: u64, den: u64, times_pi: bool) -> Result<Self, FormError> {
        if num == 0 || den == 0 || gcd_u64(num, den) != 1 {
            return Err(FormError::InvalidCatalogue(format!(
                "unit factor {num}/{den} must be positive and in lowest terms"
            )));
        }
        Ok(Self { num, den, times_pi })
    }

    /// Returns `true` when this factor equals `1` (the canonical SI unit).
    pub const fn is_one(self) -> bool {
        self.num == 1 && self.den == 1 && !self.times_pi
    }
}

/// One accepted authoring unit in a [`QuantityKindSpec`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuantityUnitSpec {
    pub symbol: String,
    pub factor: UnitFactor,
}

/// One quantity kind with its canonical SI unit and all accepted units (sorted by symbol).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuantityKindSpec {
    pub name: String,
    pub canonical_unit: String,
    pub units: Vec<QuantityUnitSpec>,
}

/// Core-free quantity unit catalogue (`fid-quantity-catalogue/1` & `fid-quantity-kinds/1` parity).
///
/// Ships exact `GEO.FRAME.UNITS` (`length` + `angle`) tables and supports loading additional kinds
/// (`time`, `dimensionless`, domain units) via [`Self::from_catalogue_json`] or
/// [`Self::with_fragment_json`] while keeping exact RFC 8785 digest parity with
/// `fid_registry::Catalogue::digest()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuantityCatalog {
    kinds: BTreeMap<String, QuantityKindSpec>,
    factors: BTreeMap<String, UnitFactor>,
    pi_hex: String,
    digest: Digest,
}

impl QuantityCatalog {
    /// Built-in `GEO.FRAME.UNITS` catalogue (`length` and `angle`), byte-identical to
    /// `fixtures/core/reg/def/schema/catalogue/geo_frame_units.json` and
    /// `fid_registry::Catalogue::geo_frame()`.
    pub fn geo_frame() -> Self {
        let angle = QuantityKindSpec {
            name: "angle".to_string(),
            canonical_unit: "rad".to_string(),
            units: vec![
                QuantityUnitSpec {
                    symbol: "arcmin".to_string(),
                    factor: UnitFactor { num: 1, den: 10_800, times_pi: true },
                },
                QuantityUnitSpec {
                    symbol: "arcsec".to_string(),
                    factor: UnitFactor { num: 1, den: 648_000, times_pi: true },
                },
                QuantityUnitSpec { symbol: "deg".to_string(), factor: UnitFactor { num: 1, den: 180, times_pi: true } },
                QuantityUnitSpec { symbol: "gon".to_string(), factor: UnitFactor { num: 1, den: 200, times_pi: true } },
                QuantityUnitSpec { symbol: "rad".to_string(), factor: UnitFactor { num: 1, den: 1, times_pi: false } },
            ],
        };
        let length = QuantityKindSpec {
            name: "length".to_string(),
            canonical_unit: "m".to_string(),
            units: vec![
                QuantityUnitSpec { symbol: "cm".to_string(), factor: UnitFactor { num: 1, den: 100, times_pi: false } },
                QuantityUnitSpec {
                    symbol: "ft".to_string(),
                    factor: UnitFactor { num: 381, den: 1_250, times_pi: false },
                },
                QuantityUnitSpec {
                    symbol: "in".to_string(),
                    factor: UnitFactor { num: 127, den: 5_000, times_pi: false },
                },
                QuantityUnitSpec { symbol: "m".to_string(), factor: UnitFactor { num: 1, den: 1, times_pi: false } },
                QuantityUnitSpec {
                    symbol: "mm".to_string(),
                    factor: UnitFactor { num: 1, den: 1_000, times_pi: false },
                },
                QuantityUnitSpec {
                    symbol: "nm".to_string(),
                    factor: UnitFactor { num: 1, den: 1_000_000_000, times_pi: false },
                },
                QuantityUnitSpec {
                    symbol: "thou".to_string(),
                    factor: UnitFactor { num: 127, den: 5_000_000, times_pi: false },
                },
                QuantityUnitSpec {
                    symbol: "um".to_string(),
                    factor: UnitFactor { num: 1, den: 1_000_000, times_pi: false },
                },
            ],
        };
        let mut kinds = BTreeMap::new();
        kinds.insert(angle.name.clone(), angle);
        kinds.insert(length.name.clone(), length);
        Self::finalize(kinds, GEO_FRAME_PI_HEX.to_string()).unwrap_or_else(|_| Self {
            kinds: BTreeMap::new(),
            factors: BTreeMap::new(),
            pi_hex: GEO_FRAME_PI_HEX.to_string(),
            digest: Digest::from_bytes([0u8; 32]),
        })
    }

    /// Parses a full `fid-quantity-catalogue/1` JSON document (verifying `GEO.FRAME.UNITS`
    /// invariants, `pi_hex`, strict sorting, and canonical digest).
    pub fn from_catalogue_json(bytes: &[u8]) -> Result<Self, FormError> {
        if bytes.len() > MAX_QUANTITY_CATALOGUE_BYTES {
            return Err(FormError::InvalidCatalogue(format!(
                "catalogue exceeds {} byte limit",
                MAX_QUANTITY_CATALOGUE_BYTES
            )));
        }
        let val = parse_with_limits(bytes, MAX_QUANTITY_CATALOGUE_BYTES, 8)
            .map_err(|e| FormError::InvalidCatalogue(format!("invalid catalogue JSON: {e}")))?;
        let CValue::Obj(root) = val else {
            return Err(FormError::InvalidCatalogue("catalogue root must be a JSON object".to_string()));
        };
        if root.get("format") != Some(&CValue::Str(QUANTITY_CATALOGUE_FORMAT.to_string())) {
            return Err(FormError::InvalidCatalogue(format!("expected format {QUANTITY_CATALOGUE_FORMAT:?}")));
        }
        let Some(CValue::Str(pi_hex)) = root.get("pi_hex") else {
            return Err(FormError::InvalidCatalogue("missing string `pi_hex`".to_string()));
        };
        if pi_hex != GEO_FRAME_PI_HEX {
            return Err(FormError::InvalidCatalogue("pi_hex does not match GEO.FRAME.UNITS".to_string()));
        }
        let Some(CValue::Arr(kinds_arr)) = root.get("kinds") else {
            return Err(FormError::InvalidCatalogue("missing `kinds` array".to_string()));
        };
        let parsed_kinds = parse_kinds_array(kinds_arr)?;
        let cat = Self::finalize(parsed_kinds, pi_hex.clone())?;
        // Verify GEO.FRAME.UNITS kinds are unaltered.
        let geo = Self::geo_frame();
        for (kname, gkind) in &geo.kinds {
            match cat.kinds.get(kname) {
                Some(found) if found == gkind => {}
                Some(_) => {
                    return Err(FormError::InvalidCatalogue(format!("GEO.FRAME.UNITS kind {kname:?} was altered")));
                }
                None => {
                    return Err(FormError::InvalidCatalogue(format!("GEO.FRAME.UNITS kind {kname:?} is missing")));
                }
            }
        }
        Ok(cat)
    }

    /// Merges a `fid-quantity-kinds/1` fragment document (e.g. `fid-jobs`'s `time` &
    /// `dimensionless`) add-only on top of `self` and recomputes the canonical SHA-256 digest.
    pub fn with_fragment_json(&self, bytes: &[u8]) -> Result<Self, FormError> {
        if bytes.len() > MAX_QUANTITY_CATALOGUE_BYTES {
            return Err(FormError::InvalidCatalogue(format!(
                "quantity fragment exceeds {} byte limit",
                MAX_QUANTITY_CATALOGUE_BYTES
            )));
        }
        let val = parse_with_limits(bytes, MAX_QUANTITY_CATALOGUE_BYTES, 8)
            .map_err(|e| FormError::InvalidCatalogue(format!("invalid fragment JSON: {e}")))?;
        let CValue::Obj(root) = val else {
            return Err(FormError::InvalidCatalogue("fragment root must be a JSON object".to_string()));
        };
        if root.get("format") != Some(&CValue::Str(QUANTITY_KINDS_FORMAT.to_string())) {
            return Err(FormError::InvalidCatalogue(format!("expected format {QUANTITY_KINDS_FORMAT:?}")));
        }
        let Some(CValue::Arr(kinds_arr)) = root.get("kinds") else {
            return Err(FormError::InvalidCatalogue("fragment missing `kinds` array".to_string()));
        };
        let extra = parse_kinds_array(kinds_arr)?;
        let mut merged = self.kinds.clone();
        for (name, spec) in extra {
            if let Some(existing) = merged.get(&name) {
                if existing != &spec {
                    return Err(FormError::InvalidCatalogue(format!(
                        "conflicting quantity kind definition for {name:?}"
                    )));
                }
            } else {
                merged.insert(name, spec);
            }
        }
        Self::finalize(merged, self.pi_hex.clone())
    }

    /// Adds a validated [`QuantityKindSpec`] (idempotent if identical) and returns a new catalogue.
    pub fn with_kind(&self, spec: QuantityKindSpec) -> Result<Self, FormError> {
        validate_kind_spec(&spec)?;
        let mut merged = self.kinds.clone();
        if let Some(existing) = merged.get(&spec.name) {
            if existing != &spec {
                return Err(FormError::InvalidCatalogue(format!(
                    "conflicting quantity kind definition for {:?}",
                    spec.name
                )));
            }
        } else {
            merged.insert(spec.name.clone(), spec);
        }
        Self::finalize(merged, self.pi_hex.clone())
    }

    fn finalize(mut kinds: BTreeMap<String, QuantityKindSpec>, pi_hex: String) -> Result<Self, FormError> {
        if kinds.len() > MAX_QUANTITY_KINDS {
            return Err(FormError::InvalidCatalogue(format!(
                "catalogue has {} kinds, exceeding limit {MAX_QUANTITY_KINDS}",
                kinds.len()
            )));
        }
        let mut factors = BTreeMap::new();
        for spec in kinds.values_mut() {
            spec.units.sort_by(|a, b| a.symbol.cmp(&b.symbol));
            validate_kind_spec(spec)?;
            for u in &spec.units {
                if factors.insert(u.symbol.clone(), u.factor).is_some() {
                    return Err(FormError::InvalidCatalogue(format!(
                        "duplicate unit symbol {:?} across quantity catalogue",
                        u.symbol
                    )));
                }
            }
        }
        let mut cat = Self { kinds, factors, pi_hex, digest: Digest::from_bytes([0u8; 32]) };
        let canonical = cat.to_canonical_json()?;
        let hash = fid_canon::digest_bytes(&canonical);
        cat.digest = Digest::from_bytes(hash.0);
        Ok(cat)
    }

    /// Canonical RFC 8785 JSON representation (`fid-quantity-catalogue/1`).
    pub fn to_canonical_json(&self) -> Result<Vec<u8>, FormError> {
        let mut kinds_arr = Vec::with_capacity(self.kinds.len());
        for kind in self.kinds.values() {
            let mut units_arr = Vec::with_capacity(kind.units.len());
            for u in &kind.units {
                let mut uo = BTreeMap::new();
                uo.insert("den".to_string(), CValue::Str(u.factor.den.to_string()));
                uo.insert("num".to_string(), CValue::Str(u.factor.num.to_string()));
                uo.insert("pi".to_string(), CValue::Bool(u.factor.times_pi));
                uo.insert("symbol".to_string(), CValue::Str(u.symbol.clone()));
                units_arr.push(CValue::Obj(uo));
            }
            let mut ko = BTreeMap::new();
            ko.insert("canonical".to_string(), CValue::Str(kind.canonical_unit.clone()));
            ko.insert("kind".to_string(), CValue::Str(kind.name.clone()));
            ko.insert("units".to_string(), CValue::Arr(units_arr));
            kinds_arr.push(CValue::Obj(ko));
        }
        let mut root = BTreeMap::new();
        root.insert("format".to_string(), CValue::Str(QUANTITY_CATALOGUE_FORMAT.to_string()));
        root.insert("kinds".to_string(), CValue::Arr(kinds_arr));
        root.insert("pi_hex".to_string(), CValue::Str(self.pi_hex.clone()));
        to_canonical_bytes(&CValue::Obj(root)).map_err(|e| FormError::Serialization(e.to_string()))
    }

    /// SHA-256 digest of the canonical `fid-quantity-catalogue/1` JSON.
    pub const fn digest(&self) -> Digest {
        self.digest
    }

    /// Returns `true` if `kind` is declared in this catalogue.
    pub fn has_kind(&self, kind: &str) -> bool {
        self.kinds.contains_key(kind)
    }

    /// Returns the canonical SI unit symbol of `kind`.
    pub fn canonical_si_unit(&self, kind: &str) -> Option<&str> {
        self.kinds.get(kind).map(|k| k.canonical_unit.as_str())
    }

    /// Returns all accepted unit symbols of `kind` in deterministic sorted order.
    pub fn accepted_units(&self, kind: &str) -> Vec<&str> {
        self.kinds.get(kind).map(|k| k.units.iter().map(|u| u.symbol.as_str()).collect()).unwrap_or_default()
    }

    /// Returns `true` iff `unit` is an accepted authoring unit of `kind`.
    pub fn accepts(&self, kind: &str, unit: &str) -> bool {
        self.kinds.get(kind).is_some_and(|k| k.units.iter().any(|u| u.symbol == unit))
    }

    /// Looks up the exact conversion factor for `unit`.
    pub fn factor(&self, unit: &str) -> Option<UnitFactor> {
        self.factors.get(unit).copied()
    }

    /// Returns all kind names in sorted order.
    pub fn kind_names(&self) -> Vec<&str> {
        self.kinds.keys().map(String::as_str).collect()
    }
}

fn validate_kind_spec(spec: &QuantityKindSpec) -> Result<(), FormError> {
    if !is_kind_name(&spec.name) {
        return Err(FormError::InvalidCatalogue(format!("invalid quantity kind name {:?}", spec.name)));
    }
    if !is_unit_symbol(&spec.canonical_unit) {
        return Err(FormError::InvalidCatalogue(format!("invalid canonical unit symbol {:?}", spec.canonical_unit)));
    }
    if spec.units.is_empty() || spec.units.len() > MAX_UNITS_PER_KIND {
        return Err(FormError::InvalidCatalogue(format!(
            "kind {:?} unit count {} out of bounds",
            spec.name,
            spec.units.len()
        )));
    }
    let mut seen = BTreeSet::new();
    let mut found_canonical = false;
    for u in &spec.units {
        if !is_unit_symbol(&u.symbol) {
            return Err(FormError::InvalidCatalogue(format!("invalid unit symbol {:?}", u.symbol)));
        }
        if !seen.insert(u.symbol.as_str()) {
            return Err(FormError::InvalidCatalogue(format!("duplicate unit symbol {:?}", u.symbol)));
        }
        let _ = UnitFactor::new(u.factor.num, u.factor.den, u.factor.times_pi)?;
        if u.symbol == spec.canonical_unit {
            if !u.factor.is_one() {
                return Err(FormError::InvalidCatalogue(format!("canonical unit {:?} must have factor 1/1", u.symbol)));
            }
            found_canonical = true;
        }
    }
    if !found_canonical {
        return Err(FormError::InvalidCatalogue(format!(
            "canonical unit {:?} missing from kind {:?}",
            spec.canonical_unit, spec.name
        )));
    }
    Ok(())
}

fn parse_kinds_array(items: &[CValue]) -> Result<BTreeMap<String, QuantityKindSpec>, FormError> {
    if items.len() > MAX_QUANTITY_KINDS {
        return Err(FormError::InvalidCatalogue(format!(
            "kinds count {} exceeds limit {MAX_QUANTITY_KINDS}",
            items.len()
        )));
    }
    let mut out = BTreeMap::new();
    for item in items {
        let CValue::Obj(ko) = item else {
            return Err(FormError::InvalidCatalogue("kind entry must be a JSON object".to_string()));
        };
        let Some(CValue::Str(name)) = ko.get("kind") else {
            return Err(FormError::InvalidCatalogue("kind entry missing string `kind`".to_string()));
        };
        let Some(CValue::Str(canonical)) = ko.get("canonical") else {
            return Err(FormError::InvalidCatalogue("kind entry missing string `canonical`".to_string()));
        };
        let Some(CValue::Arr(units_arr)) = ko.get("units") else {
            return Err(FormError::InvalidCatalogue("kind entry missing `units` array".to_string()));
        };
        let mut units = Vec::with_capacity(units_arr.len());
        for u_val in units_arr {
            let CValue::Obj(uo) = u_val else {
                return Err(FormError::InvalidCatalogue("unit entry must be a JSON object".to_string()));
            };
            let Some(CValue::Str(symbol)) = uo.get("symbol") else {
                return Err(FormError::InvalidCatalogue("unit entry missing string `symbol`".to_string()));
            };
            let Some(CValue::Str(num_s)) = uo.get("num") else {
                return Err(FormError::InvalidCatalogue("unit entry missing string `num`".to_string()));
            };
            let Some(CValue::Str(den_s)) = uo.get("den") else {
                return Err(FormError::InvalidCatalogue("unit entry missing string `den`".to_string()));
            };
            let Some(CValue::Bool(pi)) = uo.get("pi") else {
                return Err(FormError::InvalidCatalogue("unit entry missing boolean `pi`".to_string()));
            };
            let num: u64 =
                num_s.parse().map_err(|_| FormError::InvalidCatalogue(format!("invalid unit numerator {num_s:?}")))?;
            let den: u64 = den_s
                .parse()
                .map_err(|_| FormError::InvalidCatalogue(format!("invalid unit denominator {den_s:?}")))?;
            let factor = UnitFactor::new(num, den, *pi)?;
            units.push(QuantityUnitSpec { symbol: symbol.clone(), factor });
        }
        let spec = QuantityKindSpec { name: name.clone(), canonical_unit: canonical.clone(), units };
        validate_kind_spec(&spec)?;
        if out.insert(name.clone(), spec).is_some() {
            return Err(FormError::InvalidCatalogue(format!("duplicate kind {name:?}")));
        }
    }
    Ok(out)
}

/// Optional display-unit preferences mapping quantity kind name -> preferred authoring unit symbol
/// (hooks into future `I18N.UNITS` without coupling to it).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DisplayUnitPrefs {
    preferred: BTreeMap<String, String>,
}

impl DisplayUnitPrefs {
    /// Creates an empty preference set (fields default to schema `x-unit` or SI canonical unit).
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the preferred display/authoring unit for `kind` (ignored if not accepted by catalogue).
    pub fn with_unit(mut self, kind: impl Into<String>, unit: impl Into<String>) -> Self {
        self.preferred.insert(kind.into(), unit.into());
        self
    }

    /// Looks up the preferred unit for `kind`.
    pub fn get(&self, kind: &str) -> Option<&str> {
        self.preferred.get(kind).map(String::as_str)
    }
}

// ------------------------------------------------------------------ Exact Rational SI Bounds Engine (Zero f64 on Input)

/// Little-endian unsigned big integer (`u32` limbs) for exact SI-space range checks without ever
/// converting user decimal strings into binary floats (`REQ-002`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct BigUint {
    limbs: Vec<u32>,
}

impl BigUint {
    fn zero() -> Self {
        Self { limbs: Vec::new() }
    }

    fn from_u64(v: u64) -> Self {
        let mut b = Self { limbs: vec![v as u32, (v >> 32) as u32] };
        b.trim();
        b
    }

    fn from_limbs(src: &[u32]) -> Self {
        let mut b = Self { limbs: src.to_vec() };
        b.trim();
        b
    }

    fn from_decimal(digits: &[u8]) -> Option<Self> {
        let mut b = Self::zero();
        for chunk in digits.chunks(9) {
            let mut v: u32 = 0;
            let mut scale: u32 = 1;
            for &c in chunk {
                if !c.is_ascii_digit() {
                    return None;
                }
                v = v * 10 + u32::from(c - b'0');
                scale *= 10;
            }
            b.mul_small_add(scale, v);
        }
        Some(b)
    }

    fn trim(&mut self) {
        while self.limbs.last() == Some(&0) {
            self.limbs.pop();
        }
    }

    fn is_zero(&self) -> bool {
        self.limbs.is_empty()
    }

    fn bit_len(&self) -> u64 {
        match self.limbs.last() {
            Some(top) => (self.limbs.len() as u64 - 1) * 32 + u64::from(32 - top.leading_zeros()),
            None => 0,
        }
    }

    fn mul_small_add(&mut self, f: u32, a: u32) {
        let mut carry = u64::from(a);
        for l in &mut self.limbs {
            let t = u64::from(*l) * u64::from(f) + carry;
            *l = t as u32;
            carry = t >> 32;
        }
        if carry != 0 {
            self.limbs.push(carry as u32);
        }
        self.trim();
    }

    fn mul_pow5(&mut self, mut n: u64) {
        while n >= 13 {
            self.mul_small_add(1_220_703_125, 0);
            n -= 13;
        }
        let mut f: u32 = 1;
        for _ in 0..n {
            f *= 5;
        }
        self.mul_small_add(f, 0);
    }

    fn mul(&self, other: &Self) -> Self {
        let mut out = vec![0u32; self.limbs.len() + other.limbs.len()];
        for (i, &a) in self.limbs.iter().enumerate() {
            let mut carry: u64 = 0;
            for (o, &b) in out.iter_mut().skip(i).zip(other.limbs.iter()) {
                let t = u64::from(a) * u64::from(b) + u64::from(*o) + carry;
                *o = t as u32;
                carry = t >> 32;
            }
            if let Some(o) = out.get_mut(i + other.limbs.len()) {
                *o = carry as u32;
            }
        }
        let mut b = Self { limbs: out };
        b.trim();
        b
    }

    fn shl(&self, n: u64) -> Option<Self> {
        if self.is_zero() {
            return Some(Self::zero());
        }
        if n > MAX_BIG_SHIFT {
            return None;
        }
        let words = (n / 32) as usize;
        let bits = (n % 32) as u32;
        let mut out = vec![0u32; words];
        out.reserve(self.limbs.len() + 1);
        if bits == 0 {
            out.extend_from_slice(&self.limbs);
        } else {
            let mut carry: u32 = 0;
            for &l in &self.limbs {
                out.push((l << bits) | carry);
                carry = l >> (32 - bits);
            }
            out.push(carry);
        }
        let mut b = Self { limbs: out };
        b.trim();
        Some(b)
    }

    fn cmp_mag(&self, other: &Self) -> Ordering {
        match self.limbs.len().cmp(&other.limbs.len()) {
            Ordering::Equal => {}
            o => return o,
        }
        for (a, b) in self.limbs.iter().rev().zip(other.limbs.iter().rev()) {
            match a.cmp(b) {
                Ordering::Equal => {}
                o => return o,
            }
        }
        Ordering::Equal
    }

    fn shr(&self, n: u64) -> Self {
        let words = usize::try_from(n / 32).unwrap_or(usize::MAX);
        let bits = (n % 32) as u32;
        let src = self.limbs.get(words..).unwrap_or(&[]);
        let mut out = Vec::with_capacity(src.len());
        for (i, &l) in src.iter().enumerate() {
            let hi = if bits == 0 { 0 } else { src.get(i + 1).map_or(0, |&h| h << (32 - bits)) };
            out.push((l >> bits) | hi);
        }
        let mut b = Self { limbs: out };
        b.trim();
        b
    }

    fn bit(&self, n: u64) -> bool {
        let word = usize::try_from(n / 32).unwrap_or(usize::MAX);
        self.limbs.get(word).is_some_and(|l| (l >> (n % 32)) & 1 == 1)
    }

    fn checked_sub(&self, other: &Self) -> Option<Self> {
        if self.cmp_mag(other) == Ordering::Less {
            return None;
        }
        let mut out = Vec::with_capacity(self.limbs.len());
        let mut borrow = false;
        let mut rhs = other.limbs.iter();
        for &a in &self.limbs {
            let b = rhs.next().copied().unwrap_or(0);
            let (d1, o1) = a.overflowing_sub(b);
            let (d2, o2) = d1.overflowing_sub(u32::from(borrow));
            out.push(d2);
            borrow = o1 || o2;
        }
        let mut b = Self { limbs: out };
        b.trim();
        Some(b)
    }
}

#[derive(Debug, Clone)]
struct ParsedDecimal {
    negative: bool,
    digits: String,
    exp10: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DecimalParseFailure {
    Syntax,
    OutOfRange,
}

/// Validates a canonical ASCII decimal string against exact `CORE.BUS.UNIT` grammar and bounds.
fn parse_canonical_decimal(text: &str) -> Result<ParsedDecimal, DecimalParseFailure> {
    if text.len() > MAX_DECIMAL_LITERAL_BYTES {
        return Err(DecimalParseFailure::OutOfRange);
    }
    let (negative, rest) = match text.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    let (mantissa, exponent) = match rest.split_once(['e', 'E']) {
        Some((m, e)) => (m, Some(e)),
        None => (rest, None),
    };
    let (int_part, frac_part) = match mantissa.split_once('.') {
        Some((i, f)) => (i, f),
        None => (mantissa, ""),
    };
    let all_digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !all_digits(int_part) || (mantissa.contains('.') && !all_digits(frac_part)) {
        return Err(DecimalParseFailure::Syntax);
    }
    let written = match exponent {
        None => 0i64,
        Some(e) => {
            let (neg, digits) = match e.strip_prefix('-') {
                Some(d) => (true, d),
                None => (false, e.strip_prefix('+').unwrap_or(e)),
            };
            if !all_digits(digits) {
                return Err(DecimalParseFailure::Syntax);
            }
            let mut v: i64 = 0;
            for b in digits.bytes() {
                v = (v.saturating_mul(10).saturating_add(i64::from(b - b'0'))).min(1_000_000_000);
            }
            if neg {
                -v
            } else {
                v
            }
        }
    };
    let leading = int_part.bytes().chain(frac_part.bytes()).take_while(|&b| b == b'0').count();
    let digits: String = int_part.chars().chain(frac_part.chars()).skip(leading).collect();
    if digits.len() > MAX_DECIMAL_SIG_DIGITS {
        return Err(DecimalParseFailure::OutOfRange);
    }
    let exp10 = written - (frac_part.len() as i64);
    let lead = if digits.is_empty() { written } else { exp10 + (digits.len() as i64) - 1 };
    if !(MIN_DECIMAL_EXPONENT..=MAX_DECIMAL_EXPONENT).contains(&lead) {
        return Err(DecimalParseFailure::OutOfRange);
    }
    Ok(ParsedDecimal { negative, digits, exp10 })
}

/// Returns `true` when `text` is a syntactically valid, in-range canonical ASCII decimal literal
/// under `CORE.BUS.UNIT` rules (`<= 1024` bytes, `<= 64` significant digits, exponent `-400..=400`).
pub(crate) fn is_valid_canonical_decimal(text: &str) -> bool {
    parse_canonical_decimal(text).is_ok()
}

/// Exact positive rational `num / den * 2^b2` representing `|decimal * factor|`.
struct ExactSiMag {
    num: BigUint,
    den: BigUint,
    b2: i64,
}

impl ExactSiMag {
    fn from_decimal(dec: &ParsedDecimal, factor: UnitFactor) -> Option<Self> {
        if dec.digits.is_empty() {
            return Some(Self { num: BigUint::zero(), den: BigUint::from_u64(1), b2: 0 });
        }
        let coeff = BigUint::from_decimal(dec.digits.as_bytes())?;
        let mut n = coeff.mul(&BigUint::from_u64(factor.num));
        let mut d = BigUint::from_u64(factor.den);
        let mut b2: i64 = 0;
        if factor.times_pi {
            n = n.mul(&BigUint::from_limbs(&GEO_FRAME_PI_256));
            b2 -= GEO_FRAME_PI_SHIFT;
        }
        if dec.exp10 >= 0 {
            n.mul_pow5(dec.exp10.unsigned_abs());
        } else {
            d.mul_pow5(dec.exp10.unsigned_abs());
        }
        b2 += dec.exp10;
        Some(Self { num: n, den: d, b2 })
    }

    /// Compares `self` against exact positive dyadic rational `m * 2^e2` (`m > 0`).
    fn cmp_dyadic(&self, m: u64, e2: i64) -> Option<Ordering> {
        if self.num.is_zero() {
            return Some(if m == 0 { Ordering::Equal } else { Ordering::Less });
        }
        if m == 0 {
            return Some(Ordering::Greater);
        }
        // Compare (self.num / self.den) * 2^self.b2 vs m * 2^e2:
        // Equivalently compare self.num * 2^(self.b2 - e2) vs self.den * m.
        let rhs = self.den.mul(&BigUint::from_u64(m));
        let diff = self.b2 - e2;
        // Fast bit-length bound check avoids shifting when exponents are far apart!
        let lhs_bits_hi = (self.num.bit_len() as i64) + diff;
        let rhs_bits = rhs.bit_len() as i64;
        if lhs_bits_hi < rhs_bits - 1 {
            return Some(Ordering::Less);
        }
        if lhs_bits_hi > rhs_bits + 1 {
            return Some(Ordering::Greater);
        }
        if diff >= 0 {
            let shifted = self.num.shl(diff.unsigned_abs())?;
            Some(shifted.cmp_mag(&rhs))
        } else {
            let shifted = rhs.shl(diff.unsigned_abs())?;
            Some(self.num.cmp_mag(&shifted))
        }
    }

    /// Checks whether `|self|` overflows largest finite `f64` (`>= 2^1024 - 2^970`) or
    /// underflows non-zero to `0.0` (`<= 2^-1075`, ties-to-even at `0.0`).
    fn check_finite_si_range(&self) -> Result<(), DecimalBoundError> {
        if self.num.is_zero() {
            return Ok(());
        }
        // Overflow threshold: (2^54 - 1) * 2^970 = 2^1024 - 2^970 (exact midpoint above f64::MAX).
        let max_mid_m: u64 = (1u64 << 54) - 1;
        if self.cmp_dyadic(max_mid_m, 970) != Some(Ordering::Less) {
            return Err(DecimalBoundError::SiRangeOverflow);
        }
        // Underflow threshold: 1 * 2^-1075 (half smallest subnormal; exact tie rounds to even 0).
        if self.cmp_dyadic(1, -1075) != Some(Ordering::Greater) {
            return Err(DecimalBoundError::SiRangeUnderflow);
        }
        Ok(())
    }

    /// Computes the exact single-rounded IEEE-754 `f64` bit pattern of `signed_si_value` purely
    /// via integer `BigUint` arithmetic (bit-for-bit mirror of `fid-bus::unit::to_bits`, zero
    /// floating-point arithmetic, never mutating the authored wire string, `REQ-002`).
    fn to_rounded_f64_bits(&self, negative: bool) -> Result<u64, DecimalBoundError> {
        let sign: u64 = if negative { 1u64 << 63 } else { 0 };
        if self.num.is_zero() {
            return Ok(sign);
        }
        if self.den.is_zero() {
            return Err(DecimalBoundError::SiRangeOverflow);
        }
        // e = floor(log2(n / d)): 2^e <= n / d < 2^(e + 1).
        let mut e = (self.num.bit_len() as i64) - (self.den.bit_len() as i64);
        let below = if e >= 0 {
            let shifted = self.den.shl(e.unsigned_abs()).ok_or(DecimalBoundError::SiRangeOverflow)?;
            self.num.cmp_mag(&shifted) == Ordering::Less
        } else {
            let shifted = self.num.shl(e.unsigned_abs()).ok_or(DecimalBoundError::SiRangeUnderflow)?;
            shifted.cmp_mag(&self.den) == Ordering::Less
        };
        if below {
            e -= 1;
        }
        let e2 = e + self.b2;
        if e2 > 1023 {
            return Err(DecimalBoundError::SiRangeOverflow);
        }
        if e2 < -1075 {
            return Err(DecimalBoundError::SiRangeUnderflow);
        }
        let normal = e2 >= -1022;
        let shift = if normal { 52 - e2 } else { 1074 };
        let t = self.b2 + shift;
        if t.unsigned_abs() > MAX_BIG_SHIFT {
            return Err(DecimalBoundError::SiRangeOverflow);
        }
        let (num, den) = if t >= 0 {
            (self.num.shl(t.unsigned_abs()).ok_or(DecimalBoundError::SiRangeOverflow)?, self.den.clone())
        } else {
            (self.num.clone(), self.den.shl(t.unsigned_abs()).ok_or(DecimalBoundError::SiRangeOverflow)?)
        };
        let (mut q, rem) = div_small_quotient(&num, &den).ok_or(DecimalBoundError::SiRangeOverflow)?;
        let rem2 = rem.shl(1).ok_or(DecimalBoundError::SiRangeOverflow)?;
        match rem2.cmp_mag(&den) {
            Ordering::Greater => q += 1,
            Ordering::Equal if (q & 1) == 1 => q += 1,
            _ => {}
        }
        let bits = if normal {
            let (q, e2) = if q == (1u64 << 53) { (1u64 << 52, e2 + 1) } else { (q, e2) };
            if e2 > 1023 || !((1u64 << 52)..(1u64 << 53)).contains(&q) {
                return Err(DecimalBoundError::SiRangeOverflow);
            }
            (((e2 + 1023) as u64) << 52) | (q - (1u64 << 52))
        } else {
            if q == 0 {
                return Err(DecimalBoundError::SiRangeUnderflow);
            }
            if q > (1u64 << 52) {
                return Err(DecimalBoundError::SiRangeOverflow);
            }
            q
        };
        Ok(sign | bits)
    }
}

/// `(num / den, num % den)` for a quotient below `2^54`, mirroring `fid-bus::unit::div_small_quotient`.
fn div_small_quotient(num: &BigUint, den: &BigUint) -> Option<(u64, BigUint)> {
    let top = den.shl(54)?;
    if num.cmp_mag(&top) != Ordering::Less {
        return None;
    }
    let mut rem = num.shr(54);
    let mut q: u64 = 0;
    for i in (0..54u64).rev() {
        rem = rem.shl(1)?;
        if num.bit(i) {
            rem.mul_small_add(1, 1);
        }
        if let Some(r) = rem.checked_sub(den) {
            rem = r;
            q |= 1 << i;
        }
    }
    Some((q, rem))
}

/// Exact dyadic representation of `lo_mid(|b|)` and `hi_mid(|b|)` for positive finite `|b|`.
///
/// For any positive finite `f64` `y`, every exact real strictly inside `(lo_mid, hi_mid)` rounds
/// to `y` under IEEE-754 ties-to-even, and endpoints round to `y` iff `y.to_bits() & 1 == 0`.
fn positive_f64_rounding_midpoints(y: f64) -> ((u64, i64), (u64, i64), bool) {
    let bits = y.to_bits() & !(1u64 << 63);
    let even = (bits & 1) == 0;
    let exp_bits = (bits >> 52) & 0x7ff;
    let frac = bits & ((1u64 << 52) - 1);
    if exp_bits == 0 {
        // Subnormal `y = frac * 2^-1074` (`frac >= 1`):
        // lo_mid = (2*frac - 1) * 2^-1075, hi_mid = (2*frac + 1) * 2^-1075.
        let lo = (2 * frac - 1, -1075);
        let hi = (2 * frac + 1, -1075);
        (lo, hi, even)
    } else {
        // Normal `y = (2^52 + frac) * 2^(exp_bits - 1075)`:
        let sig = (1u64 << 52) | frac;
        let e2 = (exp_bits as i64) - 1075;
        let hi = (2 * sig + 1, e2 - 1);
        // If `frac == 0` and `exp_bits > 1`, spacing below is half the spacing above!
        let lo = if frac == 0 && exp_bits > 1 { (4 * sig - 1, e2 - 2) } else { (2 * sig - 1, e2 - 1) };
        (lo, hi, even)
    }
}

/// Compares `round_to_f64(signed_si_value)` against finite `f64` bound `b` using purely exact
/// `BigUint` arithmetic (ZERO binary floating-point conversion of the user's decimal string!).
fn cmp_rounded_si_to_f64_bound(negative: bool, mag: &ExactSiMag, bound: f64) -> Option<Ordering> {
    if !bound.is_finite() {
        return None;
    }
    let val_is_zero = mag.num.is_zero();
    let bound_is_zero = bound == 0.0;
    if val_is_zero {
        return if bound_is_zero {
            Some(Ordering::Equal)
        } else if bound > 0.0 {
            Some(Ordering::Less)
        } else {
            Some(Ordering::Greater)
        };
    }
    if bound_is_zero {
        return Some(if negative { Ordering::Less } else { Ordering::Greater });
    }
    let bound_neg = bound < 0.0;
    if negative != bound_neg {
        return Some(if negative { Ordering::Less } else { Ordering::Greater });
    }
    // Same sign, both non-zero: compare magnitudes relative to `|bound|`'s rounding interval.
    let ((lo_m, lo_e), (hi_m, hi_e), even) = positive_f64_rounding_midpoints(bound.abs());
    let cmp_lo = mag.cmp_dyadic(lo_m, lo_e)?;
    let cmp_hi = mag.cmp_dyadic(hi_m, hi_e)?;
    let mag_ord = match (cmp_lo, cmp_hi) {
        (Ordering::Less, _) => Ordering::Less,
        (Ordering::Equal, _) => {
            if even {
                Ordering::Equal
            } else {
                Ordering::Less
            }
        }
        (_, Ordering::Greater) => Ordering::Greater,
        (_, Ordering::Equal) => {
            if even {
                Ordering::Equal
            } else {
                Ordering::Greater
            }
        }
        (Ordering::Greater, Ordering::Less) => Ordering::Equal,
    };
    Some(if negative { mag_ord.reverse() } else { mag_ord })
}

/// Parses a finite `f64`'s shortest round-trip decimal `(coeff, exp10)` (with `(0, 0)` for zero),
/// exact bit-for-bit mirror of `fid-bus::validate::schema::Dec::of`.
fn f64_to_dec(x: f64) -> Option<(u64, i64)> {
    let s = format_number(x).ok()?;
    let s = s.strip_prefix('-').unwrap_or(&s);
    let (mant, exp) = match s.split_once('e') {
        Some((m_part, e_part)) => (m_part, e_part.strip_prefix('+').unwrap_or(e_part).parse::<i64>().ok()?),
        None => (s, 0),
    };
    let (int_p, frac_p) = mant.split_once('.').unwrap_or((mant, ""));
    let digits: String = int_p.chars().chain(frac_p.chars()).collect();
    let trimmed = digits.trim_end_matches('0');
    let exp10 = exp - (frac_p.len() as i64) + ((digits.len() - trimmed.len()) as i64);
    let sig = trimmed.trim_start_matches('0');
    if sig.is_empty() {
        return Some((0, 0));
    }
    Some((sig.parse::<u64>().ok()?, exp10))
}

/// Exact decimal divisibility check matching `fid-bus::validate::schema::Dec::is_multiple_of`.
fn dec_is_multiple_of(val: (u64, i64), m: (u64, i64)) -> bool {
    let (v_coeff, v_exp) = val;
    let (m_coeff, m_exp) = m;
    if v_coeff == 0 {
        return true;
    }
    if m_coeff == 0 || v_exp < m_exp {
        return false;
    }
    let modulus = u128::from(m_coeff);
    let mut r = u128::from(v_coeff) % modulus;
    let mut k = v_exp - m_exp;
    while k > 0 && r != 0 {
        r = r * 10 % modulus;
        k -= 1;
    }
    r == 0
}

/// Checks whether finite `x` is a multiple of positive finite `multiple_of` under exact
/// `fid-bus::validate::schema::Dec::is_multiple_of` semantics.
fn f64_is_multiple_of(x: f64, multiple_of: f64) -> bool {
    if !x.is_finite() || !multiple_of.is_finite() || multiple_of <= 0.0 {
        return false;
    }
    let Some(val_dec) = f64_to_dec(x) else {
        return false;
    };
    let Some(m_dec) = f64_to_dec(multiple_of) else {
        return false;
    };
    if m_dec.0 == 0 {
        return false;
    }
    dec_is_multiple_of(val_dec, m_dec)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DecimalBoundError {
    SiRangeOverflow,
    SiRangeUnderflow,
    OutOfBounds,
}

fn check_numeric_bounds_exact(
    dec: &ParsedDecimal,
    factor: UnitFactor,
    bounds: &NumericBounds,
) -> Result<(), DecimalBoundError> {
    let mag = ExactSiMag::from_decimal(dec, factor).ok_or(DecimalBoundError::SiRangeOverflow)?;
    mag.check_finite_si_range()?;
    if let Some(min) = bounds.minimum {
        if cmp_rounded_si_to_f64_bound(dec.negative, &mag, min) == Some(Ordering::Less) {
            return Err(DecimalBoundError::OutOfBounds);
        }
    }
    if let Some(emin) = bounds.exclusive_minimum {
        if !matches!(cmp_rounded_si_to_f64_bound(dec.negative, &mag, emin), Some(Ordering::Greater)) {
            return Err(DecimalBoundError::OutOfBounds);
        }
    }
    if let Some(max) = bounds.maximum {
        if cmp_rounded_si_to_f64_bound(dec.negative, &mag, max) == Some(Ordering::Greater) {
            return Err(DecimalBoundError::OutOfBounds);
        }
    }
    if let Some(emax) = bounds.exclusive_maximum {
        if !matches!(cmp_rounded_si_to_f64_bound(dec.negative, &mag, emax), Some(Ordering::Less)) {
            return Err(DecimalBoundError::OutOfBounds);
        }
    }
    if !bounds.multiple_of.is_empty() {
        let bits = mag.to_rounded_f64_bits(dec.negative)?;
        let rounded = f64::from_bits(bits);
        for &m in &bounds.multiple_of {
            if !f64_is_multiple_of(rounded, m) {
                return Err(DecimalBoundError::OutOfBounds);
            }
        }
    }
    Ok(())
}

// ------------------------------------------------------------------ SelectionSource & Entity Types

/// All 12 closed entity types from `CORE.REG.DEF.SCHEMA` (`x-ref`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EntityType {
    Alignment,
    Characteristic,
    Datum,
    Element,
    /// Any kind (D-123).
    Entity,
    Feature,
    Frame,
    Part,
    Plan,
    Result,
    Revision,
    Run,
}

impl EntityType {
    /// Parses an exact `x-ref` entity type keyword.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "alignment" => Some(Self::Alignment),
            "characteristic" => Some(Self::Characteristic),
            "datum" => Some(Self::Datum),
            "element" => Some(Self::Element),
            "entity" => Some(Self::Entity),
            "feature" => Some(Self::Feature),
            "frame" => Some(Self::Frame),
            "part" => Some(Self::Part),
            "plan" => Some(Self::Plan),
            "result" => Some(Self::Result),
            "revision" => Some(Self::Revision),
            "run" => Some(Self::Run),
            _ => None,
        }
    }

    /// Canonical wire string matching `CORE.REG.DEF.SCHEMA`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Alignment => "alignment",
            Self::Characteristic => "characteristic",
            Self::Datum => "datum",
            Self::Element => "element",
            Self::Entity => "entity",
            Self::Feature => "feature",
            Self::Frame => "frame",
            Self::Part => "part",
            Self::Plan => "plan",
            Self::Result => "result",
            Self::Revision => "revision",
            Self::Run => "run",
        }
    }

    /// Matches an entity kind string using exact `fid-bus::validate::schema` prefix rules:
    /// `kind == target || kind.starts_with("{target}.")` (e.g. `"feature.bore"` matches `Feature`,
    /// `"featurex"` does NOT). `Entity` matches every kind.
    pub fn matches_kind(self, kind: &str) -> bool {
        let want = self.as_str();
        self == Self::Entity || kind == want || kind.strip_prefix(want).is_some_and(|rest| rest.starts_with('.'))
    }
}

impl fmt::Display for EntityType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Validates an entity ID matching `fid-bus::handler::EntityId` (`1..=256` bytes, no control chars).
pub fn is_valid_entity_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_ENTITY_ID_BYTES && !id.chars().any(char::is_control)
}

/// One selected metrology entity supplied by viewport/tree selection (`VIZ.SHELL.PALETTE.FORMS`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityRef {
    pub id: String,
    pub kind: String,
    pub label: Option<String>,
}

impl EntityRef {
    /// Creates an [`EntityRef`] with `id` and `kind`.
    pub fn new(id: impl Into<String>, kind: impl Into<String>) -> Self {
        Self { id: id.into(), kind: kind.into(), label: None }
    }

    /// Attaches an optional human-readable display label.
    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }
}

/// Core-free selection data source feeding entity-reference pickers (`spec/viz/shell/palette/forms/NODE.md`).
pub trait SelectionSource {
    /// Returns the currently selected entities in deterministic selection order.
    fn current(&self) -> Vec<EntityRef>;
}

/// Empty [`SelectionSource`] returning zero selected entities.
#[derive(Debug, Clone, Copy, Default)]
pub struct EmptySelectionSource;

impl SelectionSource for EmptySelectionSource {
    fn current(&self) -> Vec<EntityRef> {
        Vec::new()
    }
}

/// Static list-backed [`SelectionSource`] for viewports, tests, and dialogs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StaticSelectionSource {
    entities: Vec<EntityRef>,
}

impl StaticSelectionSource {
    /// Creates an empty [`StaticSelectionSource`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends one selected entity.
    pub fn with_entity(mut self, entity: EntityRef) -> Self {
        self.entities.push(entity);
        self
    }

    /// Replaces the selection list.
    pub fn set_entities(&mut self, entities: Vec<EntityRef>) {
        self.entities = entities;
    }
}

impl SelectionSource for StaticSelectionSource {
    fn current(&self) -> Vec<EntityRef> {
        self.entities.clone()
    }
}

// ------------------------------------------------------------------ Form-Time Precondition Seam

/// Core-free form-time precondition evaluation hook (`[surfaces]` boundary).
///
/// Production builds inject `fid_view_cmd::palette::BoundPreconditionEvaluator`, which runs live
/// `fid_bus::unit::normalise_value` + `fid_registry::pred::evaluate` against full `params.*` FPL
/// expressions and compiled `fid-bus` parameter schemas.
pub trait FormPreconditionEvaluator {
    /// Evaluates `command`'s full preconditions (including `params.*`) against `params`.
    fn evaluate_with_params(&self, command: &PaletteCommandDef, params: &CValue) -> Result<(), PreconditionFailure>;
}

/// Fail-closed evaluator allowing commands without preconditions and refusing commands that
/// declare preconditions when no live evaluator is attached.
#[derive(Debug, Clone, Copy, Default)]
pub struct AlwaysEnabledFormEvaluator;

impl FormPreconditionEvaluator for AlwaysEnabledFormEvaluator {
    fn evaluate_with_params(&self, command: &PaletteCommandDef, _params: &CValue) -> Result<(), PreconditionFailure> {
        if command.preconditions.is_empty() {
            Ok(())
        } else {
            Err(PreconditionFailure::Error(PreconditionError::EvaluatorMissing))
        }
    }
}

/// Principal policy recorded on [`CommandForm`] for `path_like` file handles (`REQ-UX.COMP.CMD-002`).
///
/// Both `Human` and `NonHuman` principals fail closed on raw OS filesystem paths in the
/// schema-generated argument form (`is_valid_root_handle` strictly requires
/// `root:<root_id>/<rel_path>` so raw filesystem paths are never accepted as free-form text
/// inputs in GUI or non-human sessions). Host shells inspect [`CommandForm::principal_policy`] to
/// choose interactive root-handle pickers (`Human`) vs headless/agent binding (`NonHuman`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FormPrincipalPolicy {
    /// Human interactive session (approved-root handle picker, fail-closed on raw OS paths).
    #[default]
    Human,
    /// Non-human principal (headless/agent session, fail-closed on raw OS paths).
    NonHuman,
}

// ------------------------------------------------------------------ Closed Bus String Formats (10)

/// All 10 string `format` assertions supported by `CORE.BUS.PIPE.VALID` (`fid-bus::validate::Format`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StringFormat {
    Date,
    Time,
    DateTime,
    Duration,
    Uuid,
    Ipv4,
    Ipv6,
    Hostname,
    JsonPointer,
    Regex,
}

impl StringFormat {
    /// Parses a closed `fid-bus` format name. Any other format name returns `None` (fail closed!).
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "date" => Some(Self::Date),
            "time" => Some(Self::Time),
            "date-time" => Some(Self::DateTime),
            "duration" => Some(Self::Duration),
            "uuid" => Some(Self::Uuid),
            "ipv4" => Some(Self::Ipv4),
            "ipv6" => Some(Self::Ipv6),
            "hostname" => Some(Self::Hostname),
            "json-pointer" => Some(Self::JsonPointer),
            "regex" => Some(Self::Regex),
            _ => None,
        }
    }

    /// Canonical JSON Schema format name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Date => "date",
            Self::Time => "time",
            Self::DateTime => "date-time",
            Self::Duration => "duration",
            Self::Uuid => "uuid",
            Self::Ipv4 => "ipv4",
            Self::Ipv6 => "ipv6",
            Self::Hostname => "hostname",
            Self::JsonPointer => "json-pointer",
            Self::Regex => "regex",
        }
    }

    /// Validates `s` in pure stdlib Rust (exact parity with `fid-bus::validate::format`).
    pub fn check(self, s: &str) -> bool {
        match self {
            Self::Date => fmt_date(s.as_bytes()),
            Self::Time => fmt_full_time(s.as_bytes()),
            Self::DateTime => fmt_date_time(s),
            Self::Duration => fmt_duration(s.as_bytes()),
            Self::Uuid => fmt_uuid(s.as_bytes()),
            Self::Ipv4 => fmt_ipv4(s),
            Self::Ipv6 => fmt_ipv6(s),
            Self::Hostname => fmt_hostname(s),
            Self::JsonPointer => fmt_json_pointer(s),
            Self::Regex => {
                !s.is_empty() && s.len() <= 1024 && !s.contains("(?=") && !s.contains("(?!") && !s.contains("(?<")
            }
        }
    }
}

fn fmt_num(b: &[u8]) -> Option<u32> {
    if b.is_empty() || !b.iter().all(u8::is_ascii_digit) {
        return None;
    }
    b.iter().try_fold(0u32, |acc, d| acc.checked_mul(10)?.checked_add(u32::from(d - b'0')))
}

fn fmt_is_leap(y: u32) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn fmt_date(b: &[u8]) -> bool {
    if b.len() != 10 || b.get(4) != Some(&b'-') || b.get(7) != Some(&b'-') {
        return false;
    }
    let (Some(y), Some(m), Some(d)) = (fmt_num(&b[0..4]), fmt_num(&b[5..7]), fmt_num(&b[8..10])) else {
        return false;
    };
    let days = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if fmt_is_leap(y) => 29,
        2 => 28,
        _ => return false,
    };
    (1..=days).contains(&d)
}

fn fmt_full_time(b: &[u8]) -> bool {
    if b.len() < 9 || b.get(2) != Some(&b':') || b.get(5) != Some(&b':') {
        return false;
    }
    let (Some(h), Some(mi), Some(s)) = (fmt_num(&b[0..2]), fmt_num(&b[3..5]), fmt_num(&b[6..8])) else {
        return false;
    };
    if h > 23 || mi > 59 || s > 60 {
        return false;
    }
    let mut i = 8;
    if b.get(i) == Some(&b'.') {
        let start = i + 1;
        i = start;
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        if i == start {
            return false;
        }
    }
    let Some(rest) = b.get(i..) else {
        return false;
    };
    let offset_minutes: i64 = match rest {
        [b'Z' | b'z'] => 0,
        [sign @ (b'+' | b'-'), oh1, oh2, b':', om1, om2] => {
            let (Some(oh), Some(om)) = (fmt_num(&[*oh1, *oh2]), fmt_num(&[*om1, *om2])) else {
                return false;
            };
            if oh > 23 || om > 59 {
                return false;
            }
            let m = i64::from(oh * 60 + om);
            if *sign == b'-' {
                -m
            } else {
                m
            }
        }
        _ => return false,
    };
    if s == 60 {
        let utc = (i64::from(h * 60 + mi) - offset_minutes).rem_euclid(1440);
        return utc == 23 * 60 + 59;
    }
    true
}

fn fmt_date_time(s: &str) -> bool {
    let b = s.as_bytes();
    match (b.get(..10), b.get(10), b.get(11..)) {
        (Some(d), Some(b'T' | b't'), Some(t)) => fmt_date(d) && fmt_full_time(t),
        _ => false,
    }
}

fn fmt_duration(b: &[u8]) -> bool {
    if b.len() < 3 || b[0] != b'P' {
        return false;
    }
    let rest = &b[1..];
    // Week form: `P[0-9]+W`
    if let Some(w) = rest.strip_suffix(b"W") {
        return !w.is_empty() && w.iter().all(u8::is_ascii_digit);
    }
    let (date_part, time_part) = match rest.iter().position(|&c| c == b'T') {
        Some(pos) => (&rest[..pos], Some(&rest[pos + 1..])),
        None => (rest, None),
    };
    if date_part.is_empty() && time_part.is_none() {
        return false;
    }
    if !date_part.is_empty() && !parse_dur_components(date_part, b"YMD") {
        return false;
    }
    if let Some(tp) = time_part {
        if tp.is_empty() || !parse_dur_components(tp, b"HMS") {
            return false;
        }
    }
    true
}

fn parse_dur_components(mut s: &[u8], allowed_order: &[u8]) -> bool {
    if s.is_empty() {
        return false;
    }
    let mut min_order_idx = 0usize;
    let mut prev_unit: Option<u8> = None;
    while !s.is_empty() {
        let digits_len = s.iter().take_while(|c| c.is_ascii_digit()).count();
        if digits_len == 0 {
            return false;
        }
        let Some(&unit) = s.get(digits_len) else {
            return false;
        };
        let Some(pos) = allowed_order.iter().position(|&u| u == unit) else {
            return false;
        };
        if pos < min_order_idx {
            return false;
        }
        // RFC 3339 Appendix A requires `M` between `Y` and `D` (rejects `P1Y2D`), matching `fid-bus`.
        if allowed_order == b"YMD" && prev_unit == Some(b'Y') && unit == b'D' {
            return false;
        }
        if allowed_order == b"HMS" && prev_unit == Some(b'H') && unit == b'S' {
            return false;
        }
        prev_unit = Some(unit);
        min_order_idx = pos + 1;
        s = &s[digits_len + 1..];
    }
    true
}

fn fmt_uuid(b: &[u8]) -> bool {
    b.len() == 36
        && b.iter().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => *c == b'-',
            _ => c.is_ascii_hexdigit(),
        })
}

fn fmt_ipv4(s: &str) -> bool {
    let parts: Vec<&str> = s.split('.').collect();
    parts.len() == 4
        && parts.iter().all(|p| {
            let b = p.as_bytes();
            (1..=3).contains(&b.len())
                && !(b.len() > 1 && b.first() == Some(&b'0'))
                && fmt_num(b).is_some_and(|v| v <= 255)
        })
}

fn fmt_ipv6_groups(run: &str, last: bool) -> Option<usize> {
    if run.is_empty() {
        return Some(0);
    }
    let groups: Vec<&str> = run.split(':').collect();
    let mut n = 0;
    for (i, g) in groups.iter().enumerate() {
        let is_last = i + 1 == groups.len();
        if last && is_last && g.contains('.') {
            if !fmt_ipv4(g) {
                return None;
            }
            n += 2;
        } else if (1..=4).contains(&g.len()) && g.bytes().all(|c| c.is_ascii_hexdigit()) {
            n += 1;
        } else {
            return None;
        }
    }
    Some(n)
}

fn fmt_ipv6(s: &str) -> bool {
    match s.split_once("::") {
        Some((head, tail)) => {
            if tail.contains("::") {
                return false;
            }
            match (fmt_ipv6_groups(head, false), fmt_ipv6_groups(tail, true)) {
                (Some(a), Some(b)) => a + b <= 7,
                _ => false,
            }
        }
        None => fmt_ipv6_groups(s, true) == Some(8),
    }
}

fn fmt_hostname(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 253
        && s.split('.').all(|l| {
            let b = l.as_bytes();
            (1..=63).contains(&b.len())
                && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'-')
                && b.first() != Some(&b'-')
                && b.last() != Some(&b'-')
        })
}

fn fmt_json_pointer(s: &str) -> bool {
    if s.is_empty() {
        return true;
    }
    if !s.starts_with('/') {
        return false;
    }
    let b = s.as_bytes();
    b.iter().enumerate().all(|(i, c)| *c != b'~' || matches!(b.get(i + 1), Some(b'0' | b'1')))
}

/// Validates an approved-root file handle `root:<root_id>/<relative_path>` (`AUTO.SURF.ROOTS`,
/// `REQ-UX.COMP.CMD-002`) and optional allowed extensions (`x-extensions`).
pub fn is_valid_root_handle(raw: &str, allowed_extensions: &[String]) -> bool {
    let Some(rest) = raw.strip_prefix("root:") else {
        return false;
    };
    let Some((root_id, rel_path)) = rest.split_once('/') else {
        return false;
    };
    if root_id.is_empty()
        || root_id.len() > 64
        || !root_id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
    {
        return false;
    }
    if rel_path.is_empty() || rel_path.starts_with('/') || rel_path.contains('\\') || rel_path.contains('\0') {
        return false;
    }
    for seg in rel_path.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." || seg.chars().any(char::is_control) {
            return false;
        }
    }
    if !allowed_extensions.is_empty() {
        let Some(ext) = rel_path.rsplit('.').next() else {
            return false;
        };
        if !rel_path.contains('.') {
            return false;
        }
        let lower = ext.to_ascii_lowercase();
        if !allowed_extensions.iter().any(|allowed| allowed == &lower) {
            return false;
        }
    }
    true
}

// ------------------------------------------------------------------ Schema-to-Form AST (`FormSpec`)

/// Numeric schema bounds (evaluated in SI canonical units for `x-quantity` parameters!).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NumericBounds {
    pub minimum: Option<f64>,
    pub maximum: Option<f64>,
    pub exclusive_minimum: Option<f64>,
    pub exclusive_maximum: Option<f64>,
    pub multiple_of: Vec<f64>,
}

/// String constraint metadata.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StringConstraints {
    pub min_length: Option<u64>,
    pub max_length: Option<u64>,
    pub pattern: Option<String>,
    pub format: Option<StringFormat>,
}

/// Combinator discriminator (`oneOf` vs `anyOf`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnionKind {
    OneOf,
    AnyOf,
}

/// One selectable variant in a [`FieldKind::Union`].
#[derive(Debug, Clone, PartialEq)]
pub struct UnionVariantSpec {
    pub label: String,
    pub field: FormFieldSpec,
}

/// Conditional `if`/`then`/`else` rule attached to an object schema.
#[derive(Debug, Clone, PartialEq)]
pub struct ConditionalConstraint {
    pub if_schema: CValue,
    pub then_required: Vec<String>,
    pub else_required: Vec<String>,
}

/// One unsupported construct diagnostic recorded during schema compilation (`REQ-003`, `AC-1`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsupportedConstruct {
    pub pointer: String,
    pub construct: String,
    pub reason: String,
}

/// Typed field widget kind generated from the registry JSON Schema 2020-12 + project keyword dialect.
#[derive(Debug, Clone, PartialEq)]
pub enum FieldKind {
    /// Physical quantity (`type: "number"` + `x-quantity` + optional `x-unit`), submitted as exact
    /// `{"unit", "value"}` string literal (`REQ-001`, `REQ-002`).
    Quantity {
        quantity_kind: String,
        default_unit: String,
        si_unit: String,
        allowed_units: Vec<String>,
        bounds: NumericBounds,
    },
    /// Dimensionless bare number (`type: "number"` without `x-quantity`).
    Number { bounds: NumericBounds },
    /// Exact integer (`type: "integer"`, emitted as `CValue::Num(i as f64)` in `±2^53`).
    Integer { bounds: NumericBounds },
    /// Boolean toggle (`type: "boolean"`).
    Boolean,
    /// Closed enumeration choice (`enum`).
    Enum { options: Vec<CValue>, labels: Vec<String> },
    /// Fixed constant (`const`, read-only).
    Const { value: CValue },
    /// Single entity picker (`x-ref` + `x-selector: single`).
    EntityRef { target: Option<EntityType> },
    /// Multi-entity picker (`array` + `x-selector: list` or `items.x-ref`).
    EntityRefList { target: Option<EntityType>, min_items: Option<u64>, max_items: Option<u64>, unique_items: bool },
    /// Approved-root file handle picker (`path_like: true` + optional `x-extensions`, never raw path).
    FileHandle { extensions: Vec<String>, min_length: Option<u64>, max_length: Option<u64> },
    /// Text input (`string`, with `x-untrusted`, `minLength`/`maxLength`, `pattern`, `format`).
    Text { untrusted: bool, constraints: StringConstraints },
    /// Structured nested object fieldset (`properties`, `required`, `dependentRequired`, etc.).
    Object {
        fields: Vec<FormFieldSpec>,
        required: BTreeSet<String>,
        dependent_required: BTreeMap<String, Vec<String>>,
        min_properties: Option<u64>,
        max_properties: Option<u64>,
        additional_properties: Option<Box<FormFieldSpec>>,
        pattern_properties: Vec<(String, FormFieldSpec)>,
        property_names: Option<StringConstraints>,
        any_of_required: Vec<Vec<String>>,
        one_of_required: Vec<Vec<String>>,
        conditional: Option<Box<ConditionalConstraint>>,
    },
    /// Open key-value map (`additionalProperties: <schema>` or `patternProperties` without fixed properties).
    Map {
        value_spec: Box<FormFieldSpec>,
        min_properties: Option<u64>,
        max_properties: Option<u64>,
        key_constraints: Option<StringConstraints>,
    },
    /// Repeatable or tuple array (`items`, `prefixItems`, `minItems`, `maxItems`, `uniqueItems`).
    Array {
        item_spec: Option<Box<FormFieldSpec>>,
        prefix_items: Vec<FormFieldSpec>,
        min_items: Option<u64>,
        max_items: Option<u64>,
        unique_items: bool,
    },
    /// Explicit nullable wrapper (`type: [T, "null"]` or `anyOf: [T, {"type": "null"}]`).
    Nullable { inner: Box<FormFieldSpec> },
    /// Discriminated or multi-branch union (`oneOf` / `anyOf`).
    Union { union_kind: UnionKind, variants: Vec<UnionVariantSpec> },
    /// Explicit JSON `null` (`type: "null"`).
    Null,
    /// Open JSON value (`{}` or boolean `true` schema).
    JsonValue,
    /// Explicitly unsupported schema construct — causes `check_manifest_forms` CI failure (`REQ-003`).
    Unsupported { pointer: String, construct: String, reason: String },
}

/// Compiled schema metadata for one field (or nested group/item) in a [`FormSpec`].
#[derive(Debug, Clone, PartialEq)]
pub struct FormFieldSpec {
    /// Property name (empty string for root or unnamed array item).
    pub name: String,
    /// Slash-delimited parameter path from root (e.g. `"tolerance"`, `"points/0/limit"`).
    pub path: String,
    /// Command-qualified widget field ID (`"<command_id>/<path>"`, `REQ-005`, `AC-5`).
    pub field_id: String,
    /// Path segments (e.g. `["points", "limit"]` for template, or `["tolerance"]`).
    pub path_segments: Vec<String>,
    /// Catalog [`MessageId`] for accessible field name (`cmd.<name>.param.<dot_path>.label`).
    pub label_id: MessageId,
    /// Sanitized fallback label (from schema `title` or humanized property name).
    pub fallback_label: String,
    /// Optional sanitized description from schema `description`.
    pub description: Option<String>,
    /// Whether the parent object marks this property `required`.
    pub required: bool,
    /// Whether `readOnly: true` or `value_of_record: true` or `const`.
    pub read_only: bool,
    /// Whether `value_of_record: true` (`CONSTITUTION C1`).
    pub value_of_record: bool,
    /// Whether `writeOnly: true` (e.g. secret/token inputs).
    pub secret: bool,
    /// Optional schema `default` value.
    pub default_value: Option<CValue>,
    /// Optional non-prose standards citation (`x-standards-ref`).
    pub standards_ref: Option<String>,
    /// Typed field kind.
    pub kind: FieldKind,
}

impl FormFieldSpec {
    /// Returns `<command id>/<parameter path>` (`REQ-VIZ.SHELL.PALETTE.FORMS-005`, `AC-5`).
    pub fn field_id(&self) -> &str {
        &self.field_id
    }
}

/// Compiled argument form specification generated from a command's `params_schema`.
#[derive(Debug, Clone, PartialEq)]
pub struct FormSpec {
    pub command: CommandId,
    pub command_title_id: MessageId,
    pub command_fallback_title: String,
    pub root: FormFieldSpec,
    pub unsupported: Vec<UnsupportedConstruct>,
    pub total_fields: usize,
    pub command_def: Option<PaletteCommandDef>,
}

impl FormSpec {
    /// Compiles a command's `params_schema` into a deterministic [`FormSpec`].
    pub fn from_schema(command: CommandId, schema: &CValue, catalogue: &QuantityCatalog) -> Result<Self, FormError> {
        let title_id = MessageId::parse(&format!("cmd.{}.title", command.name()))
            .map_err(|e| FormError::InvalidSchema(format!("invalid command title message ID: {e}")))?;
        let fallback_title = humanize_segment(command.name());
        Self::compile_inner(command, title_id, fallback_title, schema, catalogue, None)
    }

    /// Compiles a [`FormSpec`] directly from a verified [`PaletteCommandDef`].
    pub fn from_command_def(def: &PaletteCommandDef, catalogue: &QuantityCatalog) -> Result<Self, FormError> {
        Self::compile_inner(
            def.command.clone(),
            def.title_id.clone(),
            def.fallback_title.clone(),
            &def.params_schema,
            catalogue,
            Some(def.clone()),
        )
    }

    /// Compiles a single-property [`FormSpec`] for inspector or inline editor reuse
    /// (`VIZ.SHELL.PALETTE.FORMS` Purpose, `VIZ.SHELL.TREE.INSPECT`).
    pub fn from_field_schema(
        command: CommandId,
        param_name: &str,
        field_schema: &CValue,
        required: bool,
        catalogue: &QuantityCatalog,
    ) -> Result<Self, FormError> {
        if param_name.is_empty() || param_name.contains('/') {
            return Err(FormError::InvalidSchema(format!(
                "single-field parameter name {param_name:?} must be non-empty and contain no '/'"
            )));
        }
        let mut props = BTreeMap::new();
        props.insert(param_name.to_string(), field_schema.clone());
        let mut root_obj = BTreeMap::new();
        root_obj.insert("type".to_string(), CValue::Str("object".to_string()));
        root_obj.insert("additionalProperties".to_string(), CValue::Bool(false));
        root_obj.insert("properties".to_string(), CValue::Obj(props));
        if required {
            root_obj.insert("required".to_string(), CValue::Arr(vec![CValue::Str(param_name.to_string())]));
        }
        Self::from_schema(command, &CValue::Obj(root_obj), catalogue)
    }

    fn compile_inner(
        command: CommandId,
        command_title_id: MessageId,
        command_fallback_title: String,
        schema: &CValue,
        catalogue: &QuantityCatalog,
        command_def: Option<PaletteCommandDef>,
    ) -> Result<Self, FormError> {
        // Bound schema size and JSON nesting depth iteratively before compiling (CONSTITUTION §8).
        prescan_schema_depth(schema, MAX_SCHEMA_DEPTH)?;
        let canonical = to_canonical_bytes(schema).map_err(|e| FormError::Serialization(e.to_string()))?;
        if canonical.len() > MAX_SCHEMA_BYTES {
            return Err(FormError::SchemaTooLarge { bytes: canonical.len(), limit: MAX_SCHEMA_BYTES });
        }
        let mut compiler = SchemaCompiler {
            command: &command,
            root_schema: schema,
            catalogue,
            unsupported: Vec::new(),
            field_count: 0,
            inlined: Vec::new(),
            inlined_count: 0,
            self_containing: BTreeMap::new(),
            walk_budget: MAX_REF_WALK,
        };
        // Audit EVERY JSON Schema 2020-12 sub-schema position (including unevaluatedProperties,
        // unevaluatedItems, propertyNames, x-selector:list items, non-object not/if/then/else,
        // contentSchema, and unreferenced $defs) so REQ-003 has zero blind spots!
        let root_site =
            Site { name: "", path: "", path_segments: &[], required: true, pointer: "", depth: 0, level: 0 };
        let mut audit_path = Vec::new();
        compiler.audit_schema_tree(schema, &mut audit_path, false, 1)?;
        let mut refs = ActiveRefs::new();
        if compiler.contains_itself("#") {
            refs.insert("#".to_string(), root_site.level);
        }
        let root = *compiler.compile_node(schema, root_site, &mut refs)?;
        // Root `false` schema is explicitly unsupported.
        if matches!(root.kind, FieldKind::Unsupported { .. }) && compiler.unsupported.is_empty() {
            if let FieldKind::Unsupported { pointer, construct, reason } = &root.kind {
                compiler.unsupported.push(UnsupportedConstruct {
                    pointer: pointer.clone(),
                    construct: construct.clone(),
                    reason: reason.clone(),
                });
            }
        }
        let unsupported = compiler.unsupported;
        let total_fields = compiler.field_count;
        Ok(Self { command, command_title_id, command_fallback_title, root, unsupported, total_fields, command_def })
    }

    /// Returns every unsupported-construct placeholder encountered during compilation (`REQ-003`).
    pub fn unsupported_constructs(&self) -> &[UnsupportedConstruct] {
        &self.unsupported
    }

    /// Returns `true` iff this command's form has zero unsupported constructs (`AC-1`).
    pub fn is_fully_supported(&self) -> bool {
        self.unsupported.is_empty()
    }

    /// Returns top-level object fields (empty for no-param commands).
    pub fn top_level_fields(&self) -> &[FormFieldSpec] {
        match &self.root.kind {
            FieldKind::Object { fields, .. } => fields,
            _ => &[],
        }
    }

    /// Looks up a field specification by slash-delimited parameter path (supports numeric array
    /// indices such as `"points/0/limit"`).
    pub fn field_at(&self, path: &str) -> Option<&FormFieldSpec> {
        if path.is_empty() {
            return Some(&self.root);
        }
        let mut cur = &self.root;
        for seg in path.split('/') {
            cur = step_field_spec(cur, seg)?;
        }
        Some(cur)
    }

    /// Builds an English fallback [`Catalog`] containing every parameter label [`MessageId`] in
    /// this form (useful for headless tests and preview catalogs).
    pub fn english_param_catalog(&self) -> Catalog {
        let mut messages = BTreeMap::new();
        messages.insert(
            self.command_title_id.as_str().to_string(),
            CatalogEntry { text: self.command_fallback_title.clone(), plural: BTreeMap::new(), source_sha256: None },
        );
        collect_field_catalog_entries(&self.root, &mut messages);
        Catalog { locale: LanguageTag::english(), messages }
    }
}

fn step_field_spec<'a>(spec: &'a FormFieldSpec, seg: &str) -> Option<&'a FormFieldSpec> {
    match &spec.kind {
        FieldKind::Object { fields, additional_properties, pattern_properties, .. } => {
            if let Some(f) = fields.iter().find(|f| f.name == seg) {
                return Some(f);
            }
            if let Some(add) = additional_properties.as_deref() {
                return Some(add);
            }
            pattern_properties.first().map(|(_, s)| s)
        }
        FieldKind::Map { value_spec, .. } => Some(value_spec.as_ref()),
        FieldKind::Array { item_spec, prefix_items, .. } => {
            if let Ok(idx) = seg.parse::<usize>() {
                if let Some(pf) = prefix_items.get(idx) {
                    return Some(pf);
                }
            }
            item_spec.as_deref()
        }
        FieldKind::Nullable { inner } => step_field_spec(inner, seg),
        FieldKind::Union { variants, .. } => {
            for v in variants {
                if let Some(found) = step_field_spec(&v.field, seg) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

fn collect_field_catalog_entries(spec: &FormFieldSpec, out: &mut BTreeMap<String, CatalogEntry>) {
    if !spec.path.is_empty() {
        out.insert(
            spec.label_id.as_str().to_string(),
            CatalogEntry { text: spec.fallback_label.clone(), plural: BTreeMap::new(), source_sha256: None },
        );
    }
    match &spec.kind {
        FieldKind::Object { fields, additional_properties, pattern_properties, .. } => {
            for f in fields {
                collect_field_catalog_entries(f, out);
            }
            if let Some(add) = additional_properties.as_deref() {
                collect_field_catalog_entries(add, out);
            }
            for (_, ps) in pattern_properties {
                collect_field_catalog_entries(ps, out);
            }
        }
        FieldKind::Map { value_spec, .. } => collect_field_catalog_entries(value_spec, out),
        FieldKind::Array { item_spec, prefix_items, .. } => {
            for pf in prefix_items {
                collect_field_catalog_entries(pf, out);
            }
            if let Some(it) = item_spec.as_deref() {
                collect_field_catalog_entries(it, out);
            }
        }
        FieldKind::Nullable { inner } => collect_field_catalog_entries(inner, out),
        FieldKind::Union { variants, .. } => {
            for v in variants {
                collect_field_catalog_entries(&v.field, out);
            }
        }
        _ => {}
    }
}

/// Derives the canonical parameter label [`MessageId`] `cmd.<name>.param.<dot_path>.label`
/// (stripping numeric array indices and normalizing non-identifier characters so it is always a
/// valid dotted lowercase [`MessageId`]).
pub fn param_label_message_id(command: &CommandId, path_segments: &[String]) -> Result<MessageId, FormError> {
    let mut parts = Vec::with_capacity(path_segments.len());
    for seg in path_segments {
        if seg.is_empty() || seg.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        parts.push(sanitize_message_segment(seg));
    }
    let raw = if parts.is_empty() {
        format!("cmd.{}.title", command.name())
    } else {
        let joined = format!("cmd.{}.param.{}.label", command.name(), parts.join("."));
        if joined.len() <= MessageId::MAX_BYTES {
            joined
        } else {
            // Bounded deterministic fallback for exceptionally deep parameter paths.
            let leaf = parts.last().map(String::as_str).unwrap_or("value");
            let short = format!("cmd.{}.param.{leaf}.label", command.name());
            if short.len() <= MessageId::MAX_BYTES {
                short
            } else {
                MSG_FORM_TITLE.to_string()
            }
        }
    };
    MessageId::parse(&raw).map_err(|e| FormError::InvalidSchema(format!("invalid param label message ID {raw:?}: {e}")))
}

fn sanitize_message_segment(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 2);
    for ch in raw.chars() {
        let lc = ch.to_ascii_lowercase();
        if lc.is_ascii_lowercase() || lc.is_ascii_digit() || lc == '_' {
            out.push(lc);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() || !out.as_bytes()[0].is_ascii_lowercase() {
        format!("p_{out}")
    } else {
        out
    }
}

fn humanize_segment(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut cap_next = true;
    for ch in raw.chars() {
        if matches!(ch, '_' | '-' | '.') {
            if !out.ends_with(' ') && !out.is_empty() {
                out.push(' ');
            }
            cap_next = true;
        } else if cap_next {
            for up in ch.to_uppercase() {
                out.push(up);
            }
            cap_next = false;
        } else {
            out.push(ch);
        }
    }
    let cleaned = sanitize_untrusted_text(out.trim());
    if cleaned.is_empty() {
        "Value".to_string()
    } else {
        cleaned
    }
}

/// Iterative JSON nesting-depth prescan (`O(1)` call stack) so hostile deeply-nested schemas
/// fail closed with [`FormError::DepthExceeded`] before recursive schema compilation starts.
fn prescan_schema_depth(root: &CValue, max_depth: usize) -> Result<(), FormError> {
    let mut stack: Vec<(&CValue, usize)> = vec![(root, 1)];
    while let Some((node, depth)) = stack.pop() {
        if depth > max_depth {
            return Err(FormError::DepthExceeded { limit: max_depth });
        }
        match node {
            CValue::Obj(m) => {
                for v in m.values() {
                    if matches!(v, CValue::Obj(_) | CValue::Arr(_)) {
                        stack.push((v, depth.saturating_add(1)));
                    }
                }
            }
            CValue::Arr(items) => {
                for v in items {
                    if matches!(v, CValue::Obj(_) | CValue::Arr(_)) {
                        stack.push((v, depth.saturating_add(1)));
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

type SchemaMap = BTreeMap<String, CValue>;

/// Most schemas that `allOf` merges in one form.
const MAX_INLINED: usize = 4 * MAX_FORM_FIELDS;

/// Most schema nodes that one form looks at to find the types that contain themselves.
const MAX_REF_WALK: usize = 1 << 20;

/// The fields of `patternProperties`, each with its pattern.
type PatternFields = Vec<(String, Box<FormFieldSpec>)>;

/// The `$ref` targets that contain themselves and are being compiled, with the [`Site::level`] each was
/// entered at.
type ActiveRefs = BTreeMap<String, usize>;

/// Where a schema node stands.
#[derive(Clone, Copy)]
struct Site<'a> {
    name: &'a str,
    path: &'a str,
    path_segments: &'a [String],
    required: bool,
    /// JSON pointer of the node in the schema.
    pointer: &'a str,
    /// Nodes above this one, followed references included.
    depth: usize,
    /// Values around this one: a member or an item is one level below its object or array.
    level: usize,
}

impl<'a> Site<'a> {
    /// Another schema of the same value.
    fn optional(self, pointer: &'a str) -> Self {
        Site { required: false, pointer, depth: self.depth + 1, ..self }
    }

    /// A value inside of this one.
    fn inside(self, pointer: &'a str) -> Self {
        Site { level: self.level + 1, ..self.optional(pointer) }
    }
}

/// A node after its own keywords are read.
enum Opened<'s> {
    /// The field, complete but for the kind if there is more below it.
    Field(Box<FormFieldSpec>, Shape<'s>),
    /// A reference, and the schema it stands for. `target` is its name if that contains itself.
    Ref { target: Option<String>, merged: CValue },
}

/// What is below a node.
enum Shape<'s> {
    Leaf,
    Nullable {
        schema: CValue,
        pointer: String,
    },
    Union {
        union_kind: UnionKind,
        branches: Vec<UnionBranch>,
    },
    /// One branch for each name in `type`.
    Types(Cow<'s, SchemaMap>),
    Array(Cow<'s, SchemaMap>),
    Object(Cow<'s, SchemaMap>),
}

struct UnionBranch {
    label: String,
    pointer: String,
    schema: CValue,
}

struct SchemaCompiler<'a> {
    command: &'a CommandId,
    root_schema: &'a CValue,
    catalogue: &'a QuantityCatalog,
    unsupported: Vec<UnsupportedConstruct>,
    field_count: usize,
    /// Targets that [`Self::open_node`] merged into the node by `allOf` and that contain themselves.
    inlined: Vec<String>,
    /// Schemas merged by `allOf` so far.
    inlined_count: usize,
    self_containing: BTreeMap<String, bool>,
    walk_budget: usize,
}

impl<'a> SchemaCompiler<'a> {
    fn record_unsupported(&mut self, pointer: &str, construct: &str, reason: impl Into<String>) -> FieldKind {
        let reason_s = reason.into();
        if !self.unsupported.iter().any(|u| u.pointer == pointer && u.construct == construct) {
            self.unsupported.push(UnsupportedConstruct {
                pointer: pointer.to_string(),
                construct: construct.to_string(),
                reason: reason_s.clone(),
            });
        }
        FieldKind::Unsupported { pointer: pointer.to_string(), construct: construct.to_string(), reason: reason_s }
    }

    /// Exhaustively audits EVERY JSON Schema 2020-12 sub-schema position in the document
    /// (`$defs`, `properties`, `patternProperties`, `additionalProperties`,
    /// `unevaluatedProperties`, `propertyNames`, `dependentSchemas`, `items`, `prefixItems`,
    /// `unevaluatedItems`, `contains`, `allOf`, `anyOf`, `oneOf`, `not`, `if`, `then`, `else`,
    /// `contentSchema`) so `REQ-VIZ.SHELL.PALETTE.FORMS-003` and `forms-check` have zero blind
    /// spots across both reachable and unreferenced schema positions.
    fn audit_schema_tree(
        &mut self,
        schema: &CValue,
        path: &mut Vec<String>,
        allow_bool_false: bool,
        depth: usize,
    ) -> Result<(), FormError> {
        if depth > MAX_SCHEMA_DEPTH {
            return Err(FormError::DepthExceeded { limit: MAX_SCHEMA_DEPTH });
        }
        match schema {
            CValue::Bool(true) => return Ok(()),
            CValue::Bool(false) => {
                if !allow_bool_false {
                    let ptr = format_schema_pointer(path);
                    let _ = self.record_unsupported(&ptr, "false", "boolean `false` schema accepts no value");
                }
                return Ok(());
            }
            CValue::Obj(_) => {}
            _ => {
                let ptr = format_schema_pointer(path);
                let _ = self.record_unsupported(&ptr, "schema", "schema node must be an object or boolean");
                return Ok(());
            }
        }
        let CValue::Obj(obj) = schema else {
            return Ok(());
        };

        // 1. Enforce closed 67-keyword vocabulary and reject `$dynamicRef`.
        for key in obj.keys() {
            if !is_known_registry_keyword(key) {
                let ptr = format_schema_pointer(path);
                let _ = self.record_unsupported(
                    &ptr,
                    key,
                    format!("keyword {key:?} is outside the closed CORE.REG.DEF.SCHEMA v3 vocabulary"),
                );
            } else if key == "$dynamicRef" {
                let ptr = format_schema_pointer(path);
                let _ = self.record_unsupported(&ptr, "$dynamicRef", "$dynamicRef is refused by CORE.REG.DEF.SCHEMA");
            }
        }

        // 2. Validate `$ref` syntax and local resolution (external or dangling `$ref` fails closed).
        if let Some(ref_val) = obj.get("$ref") {
            match ref_val.as_str_opt() {
                None => {
                    let ptr = format_schema_pointer(path);
                    let _ = self.record_unsupported(&ptr, "$ref", "$ref must be a string");
                }
                Some(ref_str) if !(ref_str == "#" || ref_str.starts_with("#/")) => {
                    let ptr = format_schema_pointer(path);
                    let _ = self.record_unsupported(&ptr, "$ref", format!("external $ref {ref_str:?} is unsupported"));
                }
                Some(ref_str) => {
                    if resolve_json_pointer(self.root_schema, ref_str).is_none() {
                        let ptr = format_schema_pointer(path);
                        let _ = self.record_unsupported(&ptr, "$ref", format!("unresolved local $ref {ref_str:?}"));
                    }
                }
            }
        }

        // 3. Validate `type`, `multipleOf`, and project/format annotations on this schema object.
        if let Some(tval) = obj.get("type") {
            let valid = match tval {
                CValue::Str(s) => is_valid_json_schema_type(s),
                CValue::Arr(arr) => {
                    !arr.is_empty() && arr.iter().all(|v| v.as_str_opt().is_some_and(is_valid_json_schema_type))
                }
                _ => false,
            };
            if !valid {
                let ptr = format_schema_pointer(path);
                let _ = self.record_unsupported(&ptr, "type", "unsupported or malformed JSON Schema `type`");
            }
        }
        if let Some(mval) = obj.get("multipleOf") {
            if !extract_f64(Some(mval)).is_some_and(|m| m > 0.0) {
                let ptr = format_schema_pointer(path);
                let _ = self.record_unsupported(&ptr, "multipleOf", "multipleOf must be a positive finite number");
            }
        }
        self.audit_project_annotations(obj, path);

        // 4. Recurse into every single-subschema keyword.
        for kw in [
            "additionalProperties",
            "unevaluatedProperties",
            "unevaluatedItems",
            "propertyNames",
            "items",
            "contains",
            "not",
            "if",
            "then",
            "else",
            "contentSchema",
        ] {
            if let Some(sub) = obj.get(kw) {
                if kw == "items" && matches!(sub, CValue::Arr(_)) {
                    let ptr = format_schema_pointer(path);
                    let _ = self.record_unsupported(&ptr, "items", "the array form of items is not 2020-12");
                    continue;
                }
                path.push(kw.to_string());
                self.audit_schema_tree(sub, path, true, depth + 1)?;
                path.pop();
            }
        }

        // 5. Recurse into every array-of-subschemas keyword.
        for kw in ["prefixItems", "allOf", "anyOf", "oneOf"] {
            if let Some(val) = obj.get(kw) {
                match val {
                    CValue::Arr(items) if !items.is_empty() => {
                        path.push(kw.to_string());
                        for (idx, sub) in items.iter().enumerate() {
                            path.push(idx.to_string());
                            self.audit_schema_tree(sub, path, true, depth + 1)?;
                            path.pop();
                        }
                        path.pop();
                    }
                    _ => {
                        let ptr = format_schema_pointer(path);
                        let _ = self.record_unsupported(&ptr, kw, format!("{kw} must be a non-empty array of schemas"));
                    }
                }
            }
        }

        // 6. Recurse into every map-of-subschemas keyword (including unreferenced `$defs`).
        for kw in ["$defs", "properties", "patternProperties", "dependentSchemas"] {
            if let Some(val) = obj.get(kw) {
                match val {
                    CValue::Obj(map) => {
                        path.push(kw.to_string());
                        for (k, sub) in map {
                            path.push(k.clone());
                            self.audit_schema_tree(sub, path, true, depth + 1)?;
                            path.pop();
                        }
                        path.pop();
                    }
                    _ => {
                        let ptr = format_schema_pointer(path);
                        let _ = self.record_unsupported(&ptr, kw, format!("{kw} must be an object of schemas"));
                    }
                }
            }
        }
        Ok(())
    }

    fn audit_project_annotations(&mut self, obj: &BTreeMap<String, CValue>, path: &[String]) {
        if let Some(qval) = obj.get("x-quantity") {
            match qval.as_str_opt() {
                None => {
                    let ptr = format_schema_pointer(path);
                    let _ = self.record_unsupported(&ptr, "x-quantity", "x-quantity must be a string");
                }
                Some(qkind) if !self.catalogue.has_kind(qkind) => {
                    let ptr = format_schema_pointer(path);
                    let _ = self.record_unsupported(
                        &ptr,
                        "x-quantity",
                        format!("quantity kind {qkind:?} is not present in the loaded QuantityCatalog"),
                    );
                }
                Some(qkind) => {
                    if let Some(uval) = obj.get("x-unit") {
                        match uval.as_str_opt() {
                            None => {
                                let ptr = format_schema_pointer(path);
                                let _ = self.record_unsupported(&ptr, "x-unit", "x-unit must be a string");
                            }
                            Some(usym) if !self.catalogue.accepts(qkind, usym) => {
                                let ptr = format_schema_pointer(path);
                                let _ = self.record_unsupported(
                                    &ptr,
                                    "x-unit",
                                    format!("unit {usym:?} is not accepted by quantity kind {qkind:?}"),
                                );
                            }
                            Some(_) => {}
                        }
                    }
                }
            }
        } else if obj.contains_key("x-unit") {
            let ptr = format_schema_pointer(path);
            let _ = self.record_unsupported(&ptr, "x-unit", "x-unit requires a companion x-quantity keyword");
        }

        if let Some(rval) = obj.get("x-ref") {
            match rval.as_str_opt() {
                None => {
                    let ptr = format_schema_pointer(path);
                    let _ = self.record_unsupported(&ptr, "x-ref", "x-ref must be a string");
                }
                Some(rkind) if EntityType::parse(rkind).is_none() => {
                    let ptr = format_schema_pointer(path);
                    let _ = self.record_unsupported(&ptr, "x-ref", format!("unknown x-ref entity type {rkind:?}"));
                }
                Some(_) => {}
            }
        }

        if let Some(sval) = obj.get("x-selector") {
            match sval.as_str_opt() {
                None => {
                    let ptr = format_schema_pointer(path);
                    let _ = self.record_unsupported(&ptr, "x-selector", "x-selector must be a string");
                }
                Some(sel) if !matches!(sel, "single" | "list") => {
                    let ptr = format_schema_pointer(path);
                    let _ = self.record_unsupported(&ptr, "x-selector", format!("unknown x-selector form {sel:?}"));
                }
                Some(_) => {}
            }
        }

        if let Some(fval) = obj.get("format") {
            match fval.as_str_opt() {
                None => {
                    let ptr = format_schema_pointer(path);
                    let _ = self.record_unsupported(&ptr, "format", "format must be a string");
                }
                Some(fname) if StringFormat::parse(fname).is_none() => {
                    let ptr = format_schema_pointer(path);
                    let _ = self.record_unsupported(
                        &ptr,
                        "format",
                        format!("format {fname:?} is outside the 10 closed CORE.BUS formats"),
                    );
                }
                Some(_) => {}
            }
        }

        if let Some(eval) = obj.get("x-extensions") {
            match eval {
                CValue::Arr(arr) if !arr.is_empty() && arr.len() <= 64 => {
                    for item in arr {
                        match item.as_str_opt() {
                            Some(ext)
                                if !ext.is_empty()
                                    && ext.len() <= 16
                                    && ext.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()) => {}
                            Some(ext) => {
                                let ptr = format_schema_pointer(path);
                                let _ =
                                    self.record_unsupported(&ptr, "x-extensions", format!("invalid extension {ext:?}"));
                                break;
                            }
                            None => {
                                let ptr = format_schema_pointer(path);
                                let _ = self.record_unsupported(&ptr, "x-extensions", "extension must be a string");
                                break;
                            }
                        }
                    }
                }
                CValue::Arr(_) => {
                    let ptr = format_schema_pointer(path);
                    let _ = self.record_unsupported(&ptr, "x-extensions", "x-extensions count must be 1..=64");
                }
                _ => {
                    let ptr = format_schema_pointer(path);
                    let _ = self.record_unsupported(&ptr, "x-extensions", "x-extensions must be an array");
                }
            }
        }
    }

    /// Compiles one schema node and everything below it.
    ///
    /// A schema may be [`MAX_SCHEMA_DEPTH`] levels deep, so the functions that call each other here keep
    /// little on the stack. What needs more, such as a node's own keywords, is read by functions that
    /// return before the next level starts.
    fn compile_node(
        &mut self,
        schema: &CValue,
        site: Site<'_>,
        refs: &mut ActiveRefs,
    ) -> Result<Box<FormFieldSpec>, FormError> {
        self.count_node(site.depth)?;
        let opened = self.open_node(schema, site, refs)?;
        self.compile_below(opened, site, refs)
    }

    fn count_node(&mut self, depth: usize) -> Result<(), FormError> {
        if depth > MAX_SCHEMA_DEPTH {
            return Err(FormError::DepthExceeded { limit: MAX_SCHEMA_DEPTH });
        }
        self.field_count = self.field_count.saturating_add(1);
        if self.field_count > MAX_FORM_FIELDS {
            return Err(FormError::MaxFieldsExceeded { limit: MAX_FORM_FIELDS });
        }
        Ok(())
    }

    fn compile_below(
        &mut self,
        opened: Opened<'_>,
        site: Site<'_>,
        refs: &mut ActiveRefs,
    ) -> Result<Box<FormFieldSpec>, FormError> {
        let (mut field, shape) = match opened {
            Opened::Field(field, shape) => (field, shape),
            Opened::Ref { target, merged } => {
                let below = Site { depth: site.depth + 1, ..site };
                let Some(target) = target else { return self.compile_node(&merged, below, refs) };
                refs.insert(target.clone(), site.level);
                let result = self.compile_node(&merged, below, refs);
                refs.remove(&target);
                return result;
            }
        };
        // What the node took over by `allOf` is being compiled too, until its members are done.
        let inlined = std::mem::take(&mut self.inlined);
        for target in &inlined {
            refs.insert(target.clone(), site.level);
        }
        match shape {
            Shape::Leaf => {}
            Shape::Nullable { schema, pointer } => {
                let inner = self.compile_node(&schema, site.optional(&pointer), refs)?;
                set_nullable(&mut field, inner);
            }
            Shape::Union { union_kind, branches } => {
                self.compile_union(union_kind, branches, site, refs, &mut field)?;
            }
            Shape::Types(obj) => self.compile_types(&obj, site, refs, &mut field)?,
            Shape::Array(obj) => self.compile_array(&obj, site, refs, &mut field)?,
            Shape::Object(obj) => self.compile_object(&obj, site, refs, &mut field)?,
        }
        for target in &inlined {
            refs.remove(target);
        }
        if matches!(field.kind, FieldKind::Unsupported { .. }) {
            field.read_only = true;
        }
        Ok(field)
    }

    fn compile_union(
        &mut self,
        union_kind: UnionKind,
        branches: Vec<UnionBranch>,
        site: Site<'_>,
        refs: &mut ActiveRefs,
        field: &mut FormFieldSpec,
    ) -> Result<(), FormError> {
        let mut variants = Vec::with_capacity(branches.len());
        for branch in branches {
            let at = Site { required: site.required, ..site.optional(&branch.pointer) };
            push_variant(&mut variants, branch.label, self.compile_node(&branch.schema, at, refs)?);
        }
        field.kind = FieldKind::Union { union_kind, variants };
        Ok(())
    }

    /// The schema once for each of its types. One copy exists at a time, because each is as large as
    /// the schema.
    fn compile_types(
        &mut self,
        obj: &SchemaMap,
        site: Site<'_>,
        refs: &mut ActiveRefs,
        field: &mut FormFieldSpec,
    ) -> Result<(), FormError> {
        let mut variants = Vec::new();
        for (i, name) in type_names(obj).into_iter().enumerate() {
            let pointer = format!("{}/type/{i}", site.pointer);
            let at = Site { required: site.required, ..site.optional(&pointer) };
            let compiled = self.compile_node(&of_type(obj, name), at, refs)?;
            push_variant(&mut variants, humanize_segment(name), compiled);
        }
        field.kind = FieldKind::Union { union_kind: UnionKind::AnyOf, variants };
        Ok(())
    }

    fn compile_array(
        &mut self,
        obj: &SchemaMap,
        site: Site<'_>,
        refs: &mut ActiveRefs,
        field: &mut FormFieldSpec,
    ) -> Result<(), FormError> {
        let items_ptr = format!("{}/items", site.pointer);
        if self.is_ref_list(obj, &items_ptr, field) {
            return Ok(());
        }
        let mut prefix_items = Vec::new();
        if let Some(CValue::Arr(prefixes)) = obj.get("prefixItems") {
            for (idx, schema) in prefixes.iter().enumerate() {
                let pointer = format!("{}/prefixItems/{idx}", site.pointer);
                let child = Site { name: &idx.to_string(), required: true, ..site.inside(&pointer) };
                push_field(&mut prefix_items, self.compile_child(schema, child, refs)?);
            }
        }
        let item_spec = match obj.get("items") {
            Some(CValue::Bool(false)) | None => None,
            Some(item_schema) => Some(self.compile_node(item_schema, site.inside(&items_ptr), refs)?),
        };
        if let Some(contains_schema) = obj.get("contains") {
            self.audit_node(contains_schema, site.inside(&format!("{}/contains", site.pointer)), refs)?;
        }
        set_array(field, obj, item_spec, prefix_items);
        Ok(())
    }

    /// Whether an array is complete without a look at its items: a list of entities, or one whose items
    /// have wrong annotations.
    fn is_ref_list(&mut self, obj: &SchemaMap, items_ptr: &str, field: &mut FormFieldSpec) -> bool {
        let selector_is_list = obj.get("x-selector").and_then(CValue::as_str_opt) == Some("list");
        let top_ref = obj.get("x-ref").and_then(CValue::as_str_opt).and_then(EntityType::parse);
        let mut item_ref = None;
        if let Some(CValue::Obj(io)) = obj.get("items") {
            if io.get("type").and_then(CValue::as_str_opt) == Some("string") || !io.contains_key("properties") {
                item_ref = io.get("x-ref").and_then(CValue::as_str_opt).and_then(EntityType::parse);
            }
            if let Some(err_kind) = self.validate_project_annotations(io, items_ptr) {
                field.kind = err_kind;
                return true;
            }
        }
        let is_list = selector_is_list || (top_ref.is_some() && !obj.contains_key("items")) || item_ref.is_some();
        if is_list {
            field.kind = FieldKind::EntityRefList {
                target: top_ref.or(item_ref),
                min_items: extract_u64(obj.get("minItems")),
                max_items: extract_u64(obj.get("maxItems")),
                unique_items: obj.get("uniqueItems") == Some(&CValue::Bool(true)),
            };
        }
        is_list
    }

    /// Compiles a member with a path of its own: `site` has its name and still its parent's path.
    fn compile_child(
        &mut self,
        schema: &CValue,
        site: Site<'_>,
        refs: &mut ActiveRefs,
    ) -> Result<Box<FormFieldSpec>, FormError> {
        let path = join_path(site.path, site.name);
        let mut path_segments = site.path_segments.to_vec();
        path_segments.push(site.name.to_string());
        self.compile_node(schema, Site { path: &path, path_segments: &path_segments, ..site }, refs)
    }

    /// Compiles a schema that has no field of its own, so that nothing unsupported in it is missed.
    fn audit_node(&mut self, schema: &CValue, site: Site<'_>, refs: &mut ActiveRefs) -> Result<(), FormError> {
        if !matches!(schema, CValue::Bool(_)) {
            self.compile_node(schema, site, refs)?;
        }
        Ok(())
    }

    fn compile_object(
        &mut self,
        obj: &SchemaMap,
        site: Site<'_>,
        refs: &mut ActiveRefs,
        field: &mut FormFieldSpec,
    ) -> Result<(), FormError> {
        let fields = self.compile_members(obj, site, refs)?;
        let additional = match obj.get("additionalProperties") {
            Some(schema @ (CValue::Obj(_) | CValue::Bool(true))) => {
                let pointer = format!("{}/additionalProperties", site.pointer);
                Some(self.compile_node(schema, site.inside(&pointer), refs)?)
            }
            _ => None,
        };
        let patterns = self.compile_patterns(obj, site, refs)?;
        for kw in ["if", "then", "else", "not"] {
            if let Some(sub) = obj.get(kw) {
                self.audit_node(sub, site.optional(&format!("{}/{kw}", site.pointer)), refs)?;
            }
        }
        // Pure map object (no fixed properties, explicit additionalProperties/patternProperties schema).
        if fields.is_empty() && !site.path_segments.is_empty() && (additional.is_some() || !patterns.is_empty()) {
            set_map(field, obj, additional, patterns);
            return Ok(());
        }
        self.audit_object_branches(obj, site, refs)?;
        set_object(field, obj, fields, additional, patterns);
        Ok(())
    }

    fn compile_members(
        &mut self,
        obj: &SchemaMap,
        site: Site<'_>,
        refs: &mut ActiveRefs,
    ) -> Result<Vec<FormFieldSpec>, FormError> {
        let required: BTreeSet<String> = extract_string_array(obj.get("required")).into_iter().collect();
        let mut fields = Vec::new();
        for (name, schema) in ordered_members(obj) {
            let pointer = format!("{}/properties/{}", site.pointer, escape_json_pointer_token(name));
            let child = Site { name, required: required.contains(name), ..site.inside(&pointer) };
            push_field(&mut fields, self.compile_child(schema, child, refs)?);
        }
        Ok(fields)
    }

    fn compile_patterns(
        &mut self,
        obj: &SchemaMap,
        site: Site<'_>,
        refs: &mut ActiveRefs,
    ) -> Result<PatternFields, FormError> {
        let mut patterns = Vec::new();
        if let Some(CValue::Obj(pp)) = obj.get("patternProperties") {
            for (pat, schema) in pp {
                let pointer = format!("{}/patternProperties/{}", site.pointer, escape_json_pointer_token(pat));
                patterns.push((pat.clone(), self.compile_node(schema, site.inside(&pointer), refs)?));
            }
        }
        Ok(patterns)
    }

    /// Also walk any non-required-only `oneOf`/`anyOf` sub-branches on an object so
    /// unsupported constructs inside them are never silently missed!
    fn audit_object_branches(
        &mut self,
        obj: &SchemaMap,
        site: Site<'_>,
        refs: &mut ActiveRefs,
    ) -> Result<(), FormError> {
        for kw in ["anyOf", "oneOf"] {
            if let Some(CValue::Arr(branches)) = obj.get(kw) {
                for (idx, branch) in branches.iter().enumerate() {
                    if !is_required_only_object_branch(branch) {
                        self.audit_node(branch, site.optional(&format!("{}/{kw}/{idx}", site.pointer)), refs)?;
                    }
                }
            }
        }
        if let Some(CValue::Obj(dep_schemas)) = obj.get("dependentSchemas") {
            for (key, schema) in dep_schemas {
                let pointer = format!("{}/dependentSchemas/{}", site.pointer, escape_json_pointer_token(key));
                self.audit_node(schema, site.optional(&pointer), refs)?;
            }
        }
        Ok(())
    }

    /// Reads a node's own keywords: its annotations and, if it has nothing below it, its kind.
    fn open_node<'s>(
        &mut self,
        schema: &'s CValue,
        site: Site<'_>,
        refs: &mut ActiveRefs,
    ) -> Result<Opened<'s>, FormError> {
        self.inlined.clear();
        let pointer = site.pointer;
        let title = if site.name.is_empty() { self.command.name() } else { site.name };
        let field_id = if site.path.is_empty() {
            self.command.as_str().to_string()
        } else {
            format!("{}/{}", self.command.as_str(), site.path)
        };
        let mut field = Box::new(FormFieldSpec {
            name: site.name.to_string(),
            path: site.path.to_string(),
            field_id,
            path_segments: site.path_segments.to_vec(),
            label_id: param_label_message_id(self.command, site.path_segments)?,
            fallback_label: humanize_segment(title),
            description: None,
            required: site.required,
            read_only: false,
            value_of_record: false,
            secret: false,
            default_value: None,
            standards_ref: None,
            kind: FieldKind::JsonValue,
        });

        // Boolean schemas (`true` = open JSON value, `false` = unsatisfiable/unsupported).
        let raw_obj = match schema {
            CValue::Obj(raw_obj) => raw_obj,
            CValue::Bool(true) => return Ok(Opened::Field(field, Shape::Leaf)),
            CValue::Bool(false) => {
                field.kind = self.record_unsupported(pointer, "false", "boolean `false` schema accepts no value");
                return Ok(Opened::Field(field, Shape::Leaf));
            }
            _ => {
                field.kind = self.record_unsupported(pointer, "schema", "schema node must be an object or boolean");
                return Ok(Opened::Field(field, Shape::Leaf));
            }
        };

        // 1. Validate closed 67-keyword vocabulary and reject forbidden keywords immediately.
        for key in raw_obj.keys() {
            if !is_known_registry_keyword(key) {
                let reason = format!("keyword {key:?} is outside the closed CORE.REG.DEF.SCHEMA v3 vocabulary");
                field.kind = self.record_unsupported(pointer, key, reason);
                return Ok(Opened::Field(field, Shape::Leaf));
            }
            if key == "$dynamicRef" {
                let reason = "$dynamicRef is refused by CORE.REG.DEF.SCHEMA";
                field.kind = self.record_unsupported(pointer, "$dynamicRef", reason);
                return Ok(Opened::Field(field, Shape::Leaf));
            }
        }

        // 2. Resolve local `$ref` (merging JSON Schema 2020-12 sibling keywords) with cycle guard!
        if let Some(ref_val) = raw_obj.get("$ref") {
            match self.follow_ref(ref_val, pointer, site.level, refs) {
                Ok((target, resolved)) => {
                    let merged = merge_ref_siblings(resolved, raw_obj);
                    return Ok(Opened::Ref { target, merged });
                }
                Err(kind) => self.stand_in(&mut field, *kind, raw_obj),
            }
            return Ok(Opened::Field(field, Shape::Leaf));
        }

        // 3. Flatten `allOf` sub-schemas deterministically (handling local `$ref` inside `allOf` too).
        let obj: Cow<'s, SchemaMap> = match raw_obj.get("allOf") {
            None => Cow::Borrowed(raw_obj),
            Some(CValue::Arr(branches)) => {
                let mut merged = raw_obj.clone();
                merged.remove("allOf");
                for (idx, branch) in branches.iter().enumerate() {
                    let at = format!("{pointer}/allOf/{idx}");
                    match self.resolve_inline_schema(branch, site.optional(&at), refs) {
                        Ok(Some(b_map)) => merge_schema_objects(&mut merged, &b_map),
                        Ok(None) => {}
                        Err(kind) => {
                            self.inlined.clear();
                            self.stand_in(&mut field, *kind, raw_obj);
                            return Ok(Opened::Field(field, Shape::Leaf));
                        }
                    }
                }
                Cow::Owned(merged)
            }
            Some(_) => {
                field.kind = self.record_unsupported(pointer, "allOf", "allOf must be an array of schemas");
                return Ok(Opened::Field(field, Shape::Leaf));
            }
        };

        // 4. Extract common metadata annotations (`title`, `description`, `x-ui`, `value_of_record`, etc.).
        read_annotations(&mut field, &obj);

        // Validate `x-quantity`, `x-unit`, `x-ref`, `x-selector`, `format`, `x-extensions` strictly!
        if let Some(err_kind) = self.validate_project_annotations(&obj, pointer) {
            field.kind = err_kind;
            return Ok(Opened::Field(field, Shape::Leaf));
        }

        // 5. Handle nullable type arrays `type: [T, "null"]` or `type: ["null", T]`.
        if let Some(CValue::Arr(types)) = obj.get("type") {
            let names: Vec<&str> = types.iter().filter_map(CValue::as_str_opt).collect();
            if names.len() != types.len() || names.is_empty() {
                field.kind = self.record_unsupported(pointer, "type", "type array must contain type strings");
                return Ok(Opened::Field(field, Shape::Leaf));
            }
            let non_null: Vec<&str> = names.iter().copied().filter(|&t| t != "null").collect();
            if let ([only], true) = (non_null.as_slice(), names.contains(&"null")) {
                let shape = Shape::Nullable { schema: of_type(&obj, only), pointer: pointer.to_string() };
                return Ok(Opened::Field(field, shape));
            }
            if non_null.len() > 1 {
                return Ok(Opened::Field(field, Shape::Types(obj)));
            }
        }

        // 6. Handle `const`.
        if let Some(const_val) = obj.get("const") {
            field.default_value = Some(const_val.clone());
            field.kind = FieldKind::Const { value: const_val.clone() };
            return Ok(Opened::Field(field, Shape::Leaf));
        }

        // 7. Handle `enum`.
        if let Some(CValue::Arr(opts)) = obj.get("enum") {
            field.kind = if opts.is_empty() {
                self.record_unsupported(pointer, "enum", "enum must have at least one value")
            } else {
                let labels = opts.iter().map(format_cvalue_choice_label).collect();
                FieldKind::Enum { options: opts.clone(), labels }
            };
            return Ok(Opened::Field(field, Shape::Leaf));
        }

        // 8. Handle top-level `oneOf` / `anyOf` when NOT an object with explicit `properties`.
        let has_object_shape = obj.get("type").and_then(CValue::as_str_opt) == Some("object")
            || obj.contains_key("properties")
            || obj.contains_key("additionalProperties")
            || obj.contains_key("patternProperties");
        // Of two ways to write one text the person sees one field: the bus tells what fits neither.
        if !has_object_shape && !is_one_text(&obj) {
            if let Some(CValue::Arr(branches)) = obj.get("anyOf").or_else(|| obj.get("oneOf")) {
                let union_kind = if obj.contains_key("oneOf") { UnionKind::OneOf } else { UnionKind::AnyOf };
                let kw = if union_kind == UnionKind::OneOf { "oneOf" } else { "anyOf" };
                let branch_ptr = |i: usize| format!("{pointer}/{kw}/{i}");
                let shape = match branches.as_slice() {
                    [] => {
                        field.kind = self.record_unsupported(pointer, kw, "combinator must have at least one branch");
                        Shape::Leaf
                    }
                    // Detect 2-branch nullable `[T, {"type": "null"}]`!
                    [a, b] if is_null_only_schema(a) != is_null_only_schema(b) => {
                        let (i, branch) = if is_null_only_schema(a) { (1, b) } else { (0, a) };
                        Shape::Nullable { schema: branch.clone(), pointer: branch_ptr(i) }
                    }
                    all => {
                        let branch = |(i, schema): (usize, &CValue)| UnionBranch {
                            label: derive_variant_label(schema, i),
                            pointer: branch_ptr(i),
                            schema: schema.clone(),
                        };
                        Shape::Union { union_kind, branches: all.iter().enumerate().map(branch).collect() }
                    }
                };
                return Ok(Opened::Field(field, shape));
            }
        }

        // 9. Determine effective JSON Schema type.
        field.kind = match infer_schema_type(&obj) {
            Some("number") => self.number_kind(&obj),
            Some("integer") => FieldKind::Integer { bounds: extract_numeric_bounds(&obj) },
            Some("boolean") => FieldKind::Boolean,
            Some("null") => FieldKind::Null,
            Some("string") => string_kind(&obj),
            Some("array") => return Ok(Opened::Field(field, Shape::Array(obj))),
            Some("object") => return Ok(Opened::Field(field, Shape::Object(obj))),
            None => FieldKind::JsonValue,
            Some(unknown_type) => {
                let reason = format!("unsupported JSON Schema type {unknown_type:?}");
                self.record_unsupported(pointer, "type", reason)
            }
        };
        Ok(Opened::Field(field, Shape::Leaf))
    }

    fn number_kind(&self, obj: &SchemaMap) -> FieldKind {
        let bounds = extract_numeric_bounds(obj);
        let Some(qkind) = obj.get("x-quantity").and_then(CValue::as_str_opt) else {
            return FieldKind::Number { bounds };
        };
        let si_unit = self.catalogue.canonical_si_unit(qkind).unwrap_or("").to_string();
        let default_unit =
            obj.get("x-unit").and_then(CValue::as_str_opt).map(String::from).unwrap_or_else(|| si_unit.clone());
        let allowed_units = self.catalogue.accepted_units(qkind).into_iter().map(String::from).collect();
        FieldKind::Quantity { quantity_kind: qkind.to_string(), default_unit, si_unit, allowed_units, bounds }
    }

    /// The schema that a local `$ref` names, with that name if it contains itself; or the kind of the
    /// field that stands in its place.
    ///
    /// A reference back to a schema that is being compiled has no end. Where it stands inside of a
    /// value of that schema (a group in the list of a group), the inner value is entered as JSON and
    /// the bus checks it. With no value in between, the schema says nothing and is unsupported.
    fn follow_ref(
        &mut self,
        ref_val: &CValue,
        pointer: &str,
        level: usize,
        refs: &ActiveRefs,
    ) -> Result<(Option<String>, &'a CValue), Box<FieldKind>> {
        let reason = match ref_val.as_str_opt() {
            None => "$ref must be a string".to_string(),
            Some(target) if !(target == "#" || target.starts_with("#/")) => {
                format!("external $ref {target:?} is unsupported")
            }
            Some(target) => match (refs.get(target), resolve_json_pointer(self.root_schema, target)) {
                (Some(&outer), _) if outer < level => return Err(Box::new(FieldKind::JsonValue)),
                (Some(_), _) => format!("cyclic local $ref {target:?}"),
                (None, Some(resolved)) => {
                    return Ok((self.contains_itself(target).then(|| target.to_string()), resolved));
                }
                (None, None) => format!("unresolved local $ref {target:?}"),
            },
        };
        Err(Box::new(self.record_unsupported(pointer, "$ref", reason)))
    }

    /// Whether the schema that `target` names has `target` in it, directly or through other references.
    /// Only such a schema has no end. After [`MAX_REF_WALK`] nodes the answer is yes, with which a form
    /// always ends: a type that is no recursive one may then get a JSON field or be refused as cyclic.
    fn contains_itself(&mut self, target: &str) -> bool {
        if let Some(&known) = self.self_containing.get(target) {
            return known;
        }
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        let mut todo: Vec<&CValue> = resolve_json_pointer(self.root_schema, target).into_iter().collect();
        let mut found = false;
        while let Some(node) = todo.pop() {
            let below = match node {
                CValue::Arr(items) => items.len(),
                CValue::Obj(map) => map.len(),
                _ => 0,
            };
            let Some(left) = self.walk_budget.checked_sub(below + 1) else {
                self.walk_budget = 0;
                found = true;
                break;
            };
            self.walk_budget = left;
            match node {
                CValue::Arr(items) => todo.extend(items),
                CValue::Obj(map) => {
                    if let Some(name) = map.get("$ref").and_then(CValue::as_str_opt) {
                        if name == target {
                            found = true;
                            break;
                        }
                        if seen.insert(name) {
                            todo.extend(resolve_json_pointer(self.root_schema, name));
                        }
                    }
                    todo.extend(map.values());
                }
                _ => {}
            }
        }
        self.self_containing.insert(target.to_string(), found);
        found
    }

    /// Completes a field whose schema `obj` is not compiled. A JSON field keeps what the schema says
    /// about the field, such as its title and whether it may be edited.
    fn stand_in(&self, field: &mut FormFieldSpec, kind: FieldKind, obj: &SchemaMap) {
        if matches!(kind, FieldKind::JsonValue) {
            read_annotations(field, &self.annotations(obj, &mut BTreeSet::new(), 0));
        }
        field.kind = kind;
    }

    /// The annotations of a schema and of those it refers to, with the same precedence as in
    /// [`merge_ref_siblings`] and [`Self::resolve_inline_schema`]: the last target of `$ref`, then each
    /// schema that refers to it, then the `allOf` of all of them in the same order. Each target is
    /// looked at once.
    fn annotations(&self, obj: &SchemaMap, seen: &mut BTreeSet<String>, depth: usize) -> SchemaMap {
        let mut out = SchemaMap::new();
        if depth > MAX_SCHEMA_DEPTH {
            return out;
        }
        let mut chain = vec![obj];
        while let Some(target) = chain.last().and_then(|map| map.get("$ref")).and_then(CValue::as_str_opt) {
            match resolve_json_pointer(self.root_schema, target) {
                Some(CValue::Obj(map)) if seen.insert(target.to_string()) => chain.push(map),
                _ => break,
            }
        }
        chain.reverse();
        for map in &chain {
            for key in ANNOTATIONS {
                if let Some(value) = map.get(key) {
                    out.insert(key.to_string(), value.clone());
                }
            }
        }
        for map in chain {
            if let Some(CValue::Arr(branches)) = map.get("allOf") {
                for branch in branches {
                    if let CValue::Obj(map) = branch {
                        out.extend(self.annotations(map, seen, depth + 1));
                    }
                }
            }
        }
        out
    }

    fn resolve_inline_schema(
        &mut self,
        schema: &CValue,
        site: Site<'_>,
        refs: &mut ActiveRefs,
    ) -> Result<Option<SchemaMap>, Box<FieldKind>> {
        let pointer = site.pointer;
        if site.depth > MAX_SCHEMA_DEPTH {
            return Err(Box::new(self.record_unsupported(pointer, "allOf", "schema nesting exceeded depth limit")));
        }
        // Each level may name the next one more than once. A reference and its target count once.
        if matches!(schema, CValue::Obj(map) if !map.contains_key("$ref")) {
            self.inlined_count = self.inlined_count.saturating_add(1);
        }
        if self.inlined_count > MAX_INLINED {
            return Err(Box::new(self.record_unsupported(pointer, "allOf", "too many schemas merged by allOf")));
        }
        match schema {
            CValue::Bool(true) => Ok(None),
            CValue::Bool(false) => Err(Box::new(self.record_unsupported(pointer, "false", "false branch in allOf"))),
            CValue::Obj(map) => {
                for key in map.keys() {
                    if !is_known_registry_keyword(key) {
                        return Err(Box::new(self.record_unsupported(
                            pointer,
                            key,
                            format!("keyword {key:?} is outside CORE.REG.DEF.SCHEMA v3"),
                        )));
                    }
                    if key == "$dynamicRef" {
                        return Err(Box::new(self.record_unsupported(
                            pointer,
                            "$dynamicRef",
                            "$dynamicRef is unsupported",
                        )));
                    }
                }
                if let Some(ref_val) = map.get("$ref") {
                    let (target, resolved) = self.follow_ref(ref_val, pointer, site.level, refs)?;
                    let merged = merge_ref_siblings(resolved, map);
                    let Some(target) = target else {
                        return self.resolve_inline_schema(&merged, site.optional(pointer), refs);
                    };
                    refs.insert(target.clone(), site.level);
                    let result = self.resolve_inline_schema(&merged, site.optional(pointer), refs);
                    refs.remove(&target);
                    self.inlined.push(target);
                    result
                } else if let Some(all_of_val) = map.get("allOf") {
                    let CValue::Arr(branches) = all_of_val else {
                        return Err(Box::new(self.record_unsupported(
                            pointer,
                            "allOf",
                            "allOf must be an array of schemas",
                        )));
                    };
                    let mut merged = map.clone();
                    merged.remove("allOf");
                    for (idx, branch) in branches.iter().enumerate() {
                        let b_ptr = format!("{pointer}/allOf/{idx}");
                        if let Some(b_map) = self.resolve_inline_schema(branch, site.optional(&b_ptr), refs)? {
                            merge_schema_objects(&mut merged, &b_map);
                        }
                    }
                    Ok(Some(merged))
                } else {
                    Ok(Some(map.clone()))
                }
            }
            _ => Err(Box::new(self.record_unsupported(pointer, "allOf", "allOf branch must be object or boolean"))),
        }
    }

    fn validate_project_annotations(&mut self, obj: &BTreeMap<String, CValue>, pointer: &str) -> Option<FieldKind> {
        if let Some(qval) = obj.get("x-quantity") {
            let Some(qkind) = qval.as_str_opt() else {
                return Some(self.record_unsupported(pointer, "x-quantity", "x-quantity must be a string"));
            };
            if !self.catalogue.has_kind(qkind) {
                return Some(self.record_unsupported(
                    pointer,
                    "x-quantity",
                    format!("quantity kind {qkind:?} is not present in the loaded QuantityCatalog"),
                ));
            }
            if let Some(uval) = obj.get("x-unit") {
                let Some(usym) = uval.as_str_opt() else {
                    return Some(self.record_unsupported(pointer, "x-unit", "x-unit must be a string"));
                };
                if !self.catalogue.accepts(qkind, usym) {
                    return Some(self.record_unsupported(
                        pointer,
                        "x-unit",
                        format!("unit {usym:?} is not accepted by quantity kind {qkind:?}"),
                    ));
                }
            }
        } else if obj.contains_key("x-unit") {
            return Some(self.record_unsupported(pointer, "x-unit", "x-unit requires a companion x-quantity keyword"));
        }

        if let Some(rval) = obj.get("x-ref") {
            let Some(rkind) = rval.as_str_opt() else {
                return Some(self.record_unsupported(pointer, "x-ref", "x-ref must be a string"));
            };
            if EntityType::parse(rkind).is_none() {
                return Some(self.record_unsupported(pointer, "x-ref", format!("unknown x-ref entity type {rkind:?}")));
            }
        }

        if let Some(sval) = obj.get("x-selector") {
            let Some(sel) = sval.as_str_opt() else {
                return Some(self.record_unsupported(pointer, "x-selector", "x-selector must be a string"));
            };
            if !matches!(sel, "single" | "list") {
                return Some(self.record_unsupported(
                    pointer,
                    "x-selector",
                    format!("unknown x-selector form {sel:?}"),
                ));
            }
        }

        if let Some(fval) = obj.get("format") {
            let Some(fname) = fval.as_str_opt() else {
                return Some(self.record_unsupported(pointer, "format", "format must be a string"));
            };
            if StringFormat::parse(fname).is_none() {
                return Some(self.record_unsupported(
                    pointer,
                    "format",
                    format!("format {fname:?} is outside the 10 closed CORE.BUS formats"),
                ));
            }
        }

        if let Some(eval) = obj.get("x-extensions") {
            let Some(CValue::Arr(arr)) = Some(eval) else {
                return Some(self.record_unsupported(pointer, "x-extensions", "x-extensions must be an array"));
            };
            if arr.is_empty() || arr.len() > 64 {
                return Some(self.record_unsupported(pointer, "x-extensions", "x-extensions count must be 1..=64"));
            }
            for item in arr {
                let Some(ext) = item.as_str_opt() else {
                    return Some(self.record_unsupported(pointer, "x-extensions", "extension must be a string"));
                };
                if ext.is_empty()
                    || ext.len() > 16
                    || !ext.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
                {
                    return Some(self.record_unsupported(
                        pointer,
                        "x-extensions",
                        format!("invalid extension {ext:?}"),
                    ));
                }
            }
        }
        None
    }
}

/// The keywords that [`read_annotations`] reads, but for `const`: a field that stands in for a schema
/// has no constant value.
const ANNOTATIONS: [&str; 8] =
    ["title", "description", "x-ui", "value_of_record", "readOnly", "writeOnly", "default", "x-standards-ref"];

fn read_annotations(field: &mut FormFieldSpec, obj: &SchemaMap) {
    let shown_text = |key: &str| {
        obj.get(key).and_then(CValue::as_str_opt).map(sanitize_untrusted_text).filter(|s| !s.trim().is_empty())
    };
    if let Some(id) = extract_x_ui_label_id(obj) {
        field.label_id = id;
    }
    if let Some(title) = shown_text("title") {
        field.fallback_label = title;
    }
    field.description = shown_text("description");
    field.value_of_record = obj.get("value_of_record") == Some(&CValue::Bool(true));
    field.read_only =
        field.value_of_record || obj.get("readOnly") == Some(&CValue::Bool(true)) || obj.contains_key("const");
    field.secret = obj.get("writeOnly") == Some(&CValue::Bool(true));
    field.default_value = obj.get("default").cloned();
    field.standards_ref = extract_standards_ref(obj);
}

fn type_names(obj: &SchemaMap) -> Vec<&str> {
    match obj.get("type") {
        Some(CValue::Arr(types)) => types.iter().filter_map(CValue::as_str_opt).collect(),
        _ => Vec::new(),
    }
}

/// The schema with one `type`.
fn of_type(obj: &SchemaMap, name: &str) -> CValue {
    let mut one = obj.clone();
    one.insert("type".to_string(), CValue::Str(name.to_string()));
    CValue::Obj(one)
}

/// The members of an object in the order of the form.
fn ordered_members(obj: &SchemaMap) -> Vec<(&String, &CValue)> {
    let Some(CValue::Obj(props)) = obj.get("properties") else { return Vec::new() };
    let mut ordered: Vec<(&String, &CValue)> = props.iter().collect();
    // Stable, so members of the same order stay in the order of their names.
    ordered.sort_by_key(|(_, schema)| extract_x_ui_order(schema).unwrap_or(i64::MAX));
    ordered
}

fn set_nullable(field: &mut FormFieldSpec, mut inner: Box<FormFieldSpec>) {
    if inner.default_value.is_none() {
        inner.default_value = field.default_value.clone().filter(|dv| !matches!(dv, CValue::Null));
    }
    field.kind = FieldKind::Nullable { inner };
}

fn push_variant(variants: &mut Vec<UnionVariantSpec>, label: String, field: Box<FormFieldSpec>) {
    variants.push(UnionVariantSpec { label, field: *field });
}

/// `fields.push(*field)` in a function of its own: a field is large, and without optimisation it would
/// take that room in every level of a recursion.
fn push_field(fields: &mut Vec<FormFieldSpec>, field: Box<FormFieldSpec>) {
    fields.push(*field);
}

fn set_array(
    field: &mut FormFieldSpec,
    obj: &SchemaMap,
    item_spec: Option<Box<FormFieldSpec>>,
    prefix_items: Vec<FormFieldSpec>,
) {
    field.kind = FieldKind::Array {
        item_spec,
        prefix_items,
        min_items: extract_u64(obj.get("minItems")),
        max_items: extract_u64(obj.get("maxItems")),
        unique_items: obj.get("uniqueItems") == Some(&CValue::Bool(true)),
    };
}

fn extract_property_names(obj: &SchemaMap) -> Option<StringConstraints> {
    match obj.get("propertyNames") {
        Some(CValue::Obj(po)) => Some(extract_string_constraints(po)),
        _ => None,
    }
}

fn set_map(
    field: &mut FormFieldSpec,
    obj: &SchemaMap,
    additional: Option<Box<FormFieldSpec>>,
    patterns: PatternFields,
) {
    if let Some(value_spec) = additional.or_else(|| patterns.into_iter().next().map(|(_, spec)| spec)) {
        field.kind = FieldKind::Map {
            value_spec,
            min_properties: extract_u64(obj.get("minProperties")),
            max_properties: extract_u64(obj.get("maxProperties")),
            key_constraints: extract_property_names(obj),
        };
    }
}

fn set_object(
    field: &mut FormFieldSpec,
    obj: &SchemaMap,
    fields: Vec<FormFieldSpec>,
    additional_properties: Option<Box<FormFieldSpec>>,
    patterns: PatternFields,
) {
    let dependent_required = match obj.get("dependentRequired") {
        Some(CValue::Obj(dr)) => dr.iter().map(|(k, v)| (k.clone(), extract_string_array(Some(v)))).collect(),
        _ => BTreeMap::new(),
    };
    field.kind = FieldKind::Object {
        fields,
        required: extract_string_array(obj.get("required")).into_iter().collect(),
        dependent_required,
        min_properties: extract_u64(obj.get("minProperties")),
        max_properties: extract_u64(obj.get("maxProperties")),
        additional_properties,
        pattern_properties: patterns.into_iter().map(|(pattern, spec)| (pattern, *spec)).collect(),
        property_names: extract_property_names(obj),
        any_of_required: extract_combinator_required(obj.get("anyOf")),
        one_of_required: extract_combinator_required(obj.get("oneOf")),
        conditional: extract_conditional(obj),
    };
}

/// Whether a schema is a text whose alternatives differ in their patterns only.
fn is_one_text(obj: &SchemaMap) -> bool {
    let is_text = |o: &SchemaMap| o.get("type").and_then(CValue::as_str_opt) == Some("string");
    let only_pattern =
        |v: &CValue| matches!(v, CValue::Obj(o) if is_text(o) && o.keys().all(|k| k == "type" || k == "pattern"));
    is_text(obj) && matches!(obj.get("oneOf"), Some(CValue::Arr(all)) if all.iter().all(only_pattern))
}

fn string_kind(obj: &SchemaMap) -> FieldKind {
    let x_ref = obj.get("x-ref").and_then(CValue::as_str_opt).and_then(EntityType::parse);
    if x_ref.is_some() || obj.get("x-selector").and_then(CValue::as_str_opt) == Some("single") {
        return FieldKind::EntityRef { target: x_ref };
    }
    if obj.get("path_like") == Some(&CValue::Bool(true)) {
        return FieldKind::FileHandle {
            extensions: extract_string_array(obj.get("x-extensions")),
            min_length: extract_u64(obj.get("minLength")),
            max_length: extract_u64(obj.get("maxLength")),
        };
    }
    // Per CORE.REG.DEF.SCHEMA REQ-006, strings default to untrusted unless explicitly `false`.
    let untrusted = obj.get("x-untrusted") != Some(&CValue::Bool(false));
    FieldKind::Text { untrusted, constraints: extract_string_constraints(obj) }
}

fn extract_conditional(obj: &SchemaMap) -> Option<Box<ConditionalConstraint>> {
    let required_of = |kw: &str| match obj.get(kw) {
        Some(CValue::Obj(o)) => extract_string_array(o.get("required")),
        _ => Vec::new(),
    };
    Some(Box::new(ConditionalConstraint {
        if_schema: obj.get("if")?.clone(),
        then_required: required_of("then"),
        else_required: required_of("else"),
    }))
}

trait CValueExt {
    fn as_str_opt(&self) -> Option<&str>;
}

impl CValueExt for CValue {
    fn as_str_opt(&self) -> Option<&str> {
        match self {
            CValue::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }
}

fn join_path(parent: &str, child: &str) -> String {
    if parent.is_empty() {
        child.to_string()
    } else {
        format!("{parent}/{child}")
    }
}

fn format_schema_pointer(path: &[String]) -> String {
    let mut out = String::new();
    for seg in path {
        out.push('/');
        out.push_str(&escape_json_pointer_token(seg));
    }
    out
}

fn is_valid_json_schema_type(s: &str) -> bool {
    matches!(s, "null" | "boolean" | "object" | "array" | "number" | "integer" | "string")
}

fn escape_json_pointer_token(tok: &str) -> String {
    tok.replace('~', "~0").replace('/', "~1")
}

fn unescape_json_pointer_token(tok: &str) -> String {
    tok.replace("~1", "/").replace("~0", "~")
}

fn resolve_json_pointer<'a>(root: &'a CValue, pointer: &str) -> Option<&'a CValue> {
    if pointer == "#" {
        return Some(root);
    }
    let rest = pointer.strip_prefix("#/")?;
    let mut cur = root;
    for raw_tok in rest.split('/') {
        let tok = unescape_json_pointer_token(raw_tok);
        match cur {
            CValue::Obj(m) => cur = m.get(&tok)?,
            CValue::Arr(a) => {
                let idx: usize = tok.parse().ok()?;
                cur = a.get(idx)?;
            }
            _ => return None,
        }
    }
    Some(cur)
}

fn merge_ref_siblings(target: &CValue, referrer: &BTreeMap<String, CValue>) -> CValue {
    let CValue::Obj(target_map) = target else {
        return target.clone();
    };
    let mut merged = target_map.clone();
    let mut siblings = referrer.clone();
    siblings.remove("$ref");
    merge_schema_objects(&mut merged, &siblings);
    CValue::Obj(merged)
}

fn merge_schema_objects(dst: &mut BTreeMap<String, CValue>, src: &BTreeMap<String, CValue>) {
    merge_schema_objects_bounded(dst, src, 0);
}

fn merge_schema_objects_bounded(dst: &mut BTreeMap<String, CValue>, src: &BTreeMap<String, CValue>, depth: usize) {
    if depth > MAX_SCHEMA_DEPTH {
        return;
    }
    for (k, v) in src {
        match (k.as_str(), dst.get_mut(k), v) {
            ("properties", Some(CValue::Obj(dp)), CValue::Obj(sp)) => {
                for (pk, pv) in sp {
                    match (dp.get_mut(pk), pv) {
                        (Some(CValue::Obj(d_prop)), CValue::Obj(s_prop)) => {
                            merge_schema_objects_bounded(d_prop, s_prop, depth + 1);
                        }
                        _ => {
                            dp.insert(pk.clone(), pv.clone());
                        }
                    }
                }
            }
            ("required", Some(CValue::Arr(dr)), CValue::Arr(sr)) => {
                for item in sr {
                    if !dr.contains(item) {
                        dr.push(item.clone());
                    }
                }
            }
            ("dependentRequired", Some(CValue::Obj(dd)), CValue::Obj(sd)) => {
                for (dk, dv) in sd {
                    match (dd.get_mut(dk), dv) {
                        (Some(CValue::Arr(d_arr)), CValue::Arr(s_arr)) => {
                            for item in s_arr {
                                if !d_arr.contains(item) {
                                    d_arr.push(item.clone());
                                }
                            }
                        }
                        _ => {
                            dd.insert(dk.clone(), dv.clone());
                        }
                    }
                }
            }
            ("allOf", Some(CValue::Arr(da)), CValue::Arr(sa)) => {
                da.extend(sa.iter().cloned());
            }
            ("minimum" | "exclusiveMinimum", Some(existing), incoming) => {
                if let (Some(a), Some(b)) = (extract_f64(Some(existing)), extract_f64(Some(incoming))) {
                    if b.total_cmp(&a) == Ordering::Greater {
                        *existing = incoming.clone();
                    }
                } else {
                    *existing = incoming.clone();
                }
            }
            ("maximum" | "exclusiveMaximum", Some(existing), incoming) => {
                if let (Some(a), Some(b)) = (extract_f64(Some(existing)), extract_f64(Some(incoming))) {
                    if b.total_cmp(&a) == Ordering::Less {
                        *existing = incoming.clone();
                    }
                } else {
                    *existing = incoming.clone();
                }
            }
            ("minLength" | "minItems" | "minProperties" | "minContains", Some(existing), incoming) => {
                if let (Some(a), Some(b)) = (extract_u64(Some(existing)), extract_u64(Some(incoming))) {
                    if b > a {
                        *existing = incoming.clone();
                    }
                } else {
                    *existing = incoming.clone();
                }
            }
            ("maxLength" | "maxItems" | "maxProperties" | "maxContains", Some(existing), incoming) => {
                if let (Some(a), Some(b)) = (extract_u64(Some(existing)), extract_u64(Some(incoming))) {
                    if b < a {
                        *existing = incoming.clone();
                    }
                } else {
                    *existing = incoming.clone();
                }
            }
            ("uniqueItems", Some(CValue::Bool(db)), CValue::Bool(sb)) => {
                *db = *db || *sb;
            }
            ("multipleOf", Some(existing), incoming) => {
                let mut vals: Vec<CValue> = match &*existing {
                    CValue::Arr(arr) => arr.clone(),
                    other => vec![other.clone()],
                };
                match incoming {
                    CValue::Arr(arr) => {
                        for item in arr {
                            if !vals.contains(item) {
                                vals.push(item.clone());
                            }
                        }
                    }
                    other => {
                        if !vals.contains(other) {
                            vals.push(other.clone());
                        }
                    }
                }
                *existing = CValue::Arr(vals);
            }
            _ => {
                dst.insert(k.clone(), v.clone());
            }
        }
    }
}

fn infer_schema_type(obj: &BTreeMap<String, CValue>) -> Option<&str> {
    if let Some(t) = obj.get("type").and_then(CValue::as_str_opt) {
        return Some(t);
    }
    if obj.contains_key("x-quantity") {
        return Some("number");
    }
    if obj.contains_key("properties")
        || obj.contains_key("required")
        || obj.contains_key("additionalProperties")
        || obj.contains_key("patternProperties")
        || obj.contains_key("minProperties")
        || obj.contains_key("maxProperties")
        || obj.contains_key("dependentRequired")
    {
        return Some("object");
    }
    if obj.contains_key("items")
        || obj.contains_key("prefixItems")
        || obj.contains_key("minItems")
        || obj.contains_key("maxItems")
        || obj.get("x-selector").and_then(CValue::as_str_opt) == Some("list")
    {
        return Some("array");
    }
    if obj.contains_key("minLength")
        || obj.contains_key("maxLength")
        || obj.contains_key("pattern")
        || obj.contains_key("format")
        || obj.contains_key("path_like")
        || obj.contains_key("x-ref")
        || obj.contains_key("x-untrusted")
    {
        return Some("string");
    }
    if obj.contains_key("minimum")
        || obj.contains_key("maximum")
        || obj.contains_key("exclusiveMinimum")
        || obj.contains_key("exclusiveMaximum")
        || obj.contains_key("multipleOf")
    {
        return Some("number");
    }
    None
}

fn is_null_only_schema(v: &CValue) -> bool {
    matches!(v, CValue::Obj(m) if m.get("type").and_then(CValue::as_str_opt) == Some("null"))
}

fn is_required_only_object_branch(v: &CValue) -> bool {
    let CValue::Obj(m) = v else {
        return false;
    };
    !m.is_empty() && m.keys().all(|k| matches!(k.as_str(), "required" | "title" | "description" | "$comment"))
}

fn extract_combinator_required(val: Option<&CValue>) -> Vec<Vec<String>> {
    let Some(CValue::Arr(branches)) = val else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for br in branches {
        if is_required_only_object_branch(br) {
            if let CValue::Obj(m) = br {
                let req = extract_string_array(m.get("required"));
                if !req.is_empty() {
                    out.push(req);
                }
            }
        }
    }
    out
}

fn extract_f64(val: Option<&CValue>) -> Option<f64> {
    match val? {
        CValue::Num(x) if x.is_finite() => Some(*x),
        CValue::I64(i) => Some(*i as f64),
        CValue::U64(u) => Some(*u as f64),
        _ => None,
    }
}

fn extract_u64(val: Option<&CValue>) -> Option<u64> {
    match val? {
        CValue::U64(u) => Some(*u),
        CValue::I64(i) if *i >= 0 => Some(*i as u64),
        CValue::Num(x) if x.is_finite() && *x >= 0.0 && x.fract() == 0.0 && *x <= (MAX_SAFE_JSON_INT as f64) => {
            Some(*x as u64)
        }
        _ => None,
    }
}

fn extract_numeric_bounds(obj: &BTreeMap<String, CValue>) -> NumericBounds {
    let multiple_of = match obj.get("multipleOf") {
        Some(CValue::Arr(arr)) => arr.iter().filter_map(|v| extract_f64(Some(v)).filter(|&m| m > 0.0)).collect(),
        Some(v) => extract_f64(Some(v)).filter(|&m| m > 0.0).into_iter().collect(),
        None => Vec::new(),
    };
    NumericBounds {
        minimum: extract_f64(obj.get("minimum")),
        maximum: extract_f64(obj.get("maximum")),
        exclusive_minimum: extract_f64(obj.get("exclusiveMinimum")),
        exclusive_maximum: extract_f64(obj.get("exclusiveMaximum")),
        multiple_of,
    }
}

fn extract_string_constraints(obj: &BTreeMap<String, CValue>) -> StringConstraints {
    StringConstraints {
        min_length: extract_u64(obj.get("minLength")),
        max_length: extract_u64(obj.get("maxLength")),
        pattern: obj.get("pattern").and_then(CValue::as_str_opt).map(String::from),
        format: obj.get("format").and_then(CValue::as_str_opt).and_then(StringFormat::parse),
    }
}

fn extract_string_array(val: Option<&CValue>) -> Vec<String> {
    let Some(CValue::Arr(arr)) = val else {
        return Vec::new();
    };
    arr.iter().filter_map(CValue::as_str_opt).map(String::from).collect()
}

fn extract_x_ui_order(v: &CValue) -> Option<i64> {
    let CValue::Obj(o) = v else {
        return None;
    };
    let CValue::Obj(ui) = o.get("x-ui")? else {
        return None;
    };
    match ui.get("order")? {
        CValue::I64(i) => Some(*i),
        CValue::U64(u) => i64::try_from(*u).ok(),
        CValue::Num(x) if x.is_finite() && x.fract() == 0.0 => Some(*x as i64),
        _ => None,
    }
}

fn extract_x_ui_label_id(obj: &BTreeMap<String, CValue>) -> Option<MessageId> {
    let CValue::Obj(ui) = obj.get("x-ui")? else {
        return None;
    };
    let raw = ui.get("label_message_id")?.as_str_opt()?;
    MessageId::parse(raw).ok()
}

fn extract_standards_ref(obj: &BTreeMap<String, CValue>) -> Option<String> {
    match obj.get("x-standards-ref")? {
        CValue::Str(s) => Some(sanitize_untrusted_text(s)),
        CValue::Arr(a) => {
            let joined: Vec<String> = a.iter().filter_map(CValue::as_str_opt).map(sanitize_untrusted_text).collect();
            if joined.is_empty() {
                None
            } else {
                Some(joined.join("; "))
            }
        }
        _ => None,
    }
}

fn format_cvalue_choice_label(v: &CValue) -> String {
    match v {
        CValue::Str(s) => sanitize_untrusted_text(s),
        other => to_canonical_bytes(other)
            .ok()
            .and_then(|b| String::from_utf8(b).ok())
            .unwrap_or_else(|| "value".to_string()),
    }
}

fn derive_variant_label(branch: &CValue, idx: usize) -> String {
    if let CValue::Obj(m) = branch {
        if let Some(t) = m.get("title").and_then(CValue::as_str_opt) {
            let clean = sanitize_untrusted_text(t);
            if !clean.trim().is_empty() {
                return clean;
            }
        }
        if let Some(req) = m.get("required").and_then(|r| {
            if let CValue::Arr(a) = r {
                a.first().and_then(CValue::as_str_opt)
            } else {
                None
            }
        }) {
            return humanize_segment(req);
        }
        if let Some(t) = m.get("type").and_then(CValue::as_str_opt) {
            return humanize_segment(t);
        }
    }
    format!("Option {}", idx.saturating_add(1))
}

// ------------------------------------------------------------------ Manifest-Wide CI Audit (`REQ-003`, `AC-1`)

/// One unsupported construct finding inside a Registry Manifest (`fid-shell-ci forms-check`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestFormFinding {
    pub command_id: String,
    pub pointer: String,
    pub construct: String,
    pub reason: String,
}

/// Result of checking EVERY command in a canonical `CORE.REG.MAN` manifest (`REQ-003`, `AC-1`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestFormAudit {
    pub commands_checked: usize,
    pub fields_checked: usize,
    pub passed: bool,
    pub findings: Vec<ManifestFormFinding>,
}

impl ManifestFormAudit {
    /// Deterministic RFC 8785 canonical JSON summary (`format: "fid.forms.check"`, `version: 1`).
    pub fn to_canonical_json(&self) -> Result<String, FormError> {
        let mut findings_arr = Vec::with_capacity(self.findings.len());
        for f in &self.findings {
            let mut fo = BTreeMap::new();
            fo.insert("command_id".to_string(), CValue::Str(f.command_id.clone()));
            fo.insert("construct".to_string(), CValue::Str(f.construct.clone()));
            fo.insert("pointer".to_string(), CValue::Str(f.pointer.clone()));
            fo.insert("reason".to_string(), CValue::Str(f.reason.clone()));
            findings_arr.push(CValue::Obj(fo));
        }
        let mut root = BTreeMap::new();
        root.insert("commands_checked".to_string(), CValue::Num(self.commands_checked as f64));
        root.insert("fields_checked".to_string(), CValue::Num(self.fields_checked as f64));
        root.insert("findings".to_string(), CValue::Arr(findings_arr));
        root.insert("format".to_string(), CValue::Str("fid.forms.check".to_string()));
        root.insert("passed".to_string(), CValue::Bool(self.passed));
        root.insert("version".to_string(), CValue::Num(1.0));
        let bytes = to_canonical_bytes(&CValue::Obj(root)).map_err(|e| FormError::Serialization(e.to_string()))?;
        String::from_utf8(bytes).map_err(|e| FormError::Serialization(e.to_string()))
    }

    /// Human-readable diagnostic summary for CLI / CI logs.
    pub fn format_human(&self) -> String {
        let mut out = format!(
            "forms-check: {} (commands={}, fields={}, findings={})\n",
            if self.passed { "PASS" } else { "FAIL" },
            self.commands_checked,
            self.fields_checked,
            self.findings.len()
        );
        for f in &self.findings {
            out.push_str(&format!("  - {} at {:?} [{}]: {}\n", f.command_id, f.pointer, f.construct, f.reason));
        }
        out
    }
}

/// Audits EVERY command in canonical `CORE.REG.MAN` `manifest_bytes` against `catalogue`
/// (`REQ-VIZ.SHELL.PALETTE.FORMS-003`, `AC-1`).
///
/// Fails closed with `Err(FormError::ManifestInvalid)` on malformed/non-canonical/corrupt manifests,
/// and returns `Ok(ManifestFormAudit { passed: false, findings, .. })` if ANY command produces an
/// unsupported-construct placeholder.
pub fn check_manifest_forms(
    manifest_bytes: &[u8],
    catalogue: &QuantityCatalog,
) -> Result<ManifestFormAudit, FormError> {
    if manifest_bytes.len() > MAX_MANIFEST_BYTES {
        return Err(FormError::ManifestInvalid(format!(
            "manifest {} bytes exceeds limit {MAX_MANIFEST_BYTES}",
            manifest_bytes.len()
        )));
    }
    let val = parse_with_limits(manifest_bytes, MAX_MANIFEST_BYTES, MAX_MANIFEST_DEPTH)
        .map_err(|e| FormError::ManifestInvalid(format!("invalid manifest JSON: {e}")))?;
    let canonical = to_canonical_bytes(&val)
        .map_err(|e| FormError::ManifestInvalid(format!("manifest canonicalization failed: {e}")))?;
    if canonical.as_slice() != manifest_bytes {
        return Err(FormError::ManifestInvalid("manifest is not canonical RFC 8785 JSON".to_string()));
    }
    let CValue::Obj(root) = val else {
        return Err(FormError::ManifestInvalid("manifest root must be a JSON object".to_string()));
    };
    let version_ok = matches!(root.get("format"), Some(CValue::Num(n)) if *n == 1.0)
        || matches!(root.get("format"), Some(CValue::U64(1) | CValue::I64(1)));
    if !version_ok {
        return Err(FormError::ManifestInvalid("manifest format must be 1".to_string()));
    }
    let Some(CValue::Str(cat_digest_raw)) = root.get("quantity_catalogue_digest") else {
        return Err(FormError::ManifestInvalid("manifest missing quantity_catalogue_digest".to_string()));
    };
    let manifest_cat_digest = Digest::parse(cat_digest_raw)
        .map_err(|e| FormError::ManifestInvalid(format!("invalid quantity_catalogue_digest: {e}")))?;
    if manifest_cat_digest != catalogue.digest() {
        return Err(FormError::ManifestInvalid(format!(
            "quantity_catalogue_digest mismatch: manifest has {}, loaded catalogue has {}",
            manifest_cat_digest,
            catalogue.digest()
        )));
    }

    let Some(CValue::Arr(cmds)) = root.get("commands") else {
        return Err(FormError::ManifestInvalid("manifest missing commands array".to_string()));
    };
    if cmds.len() > MAX_MANIFEST_COMMANDS {
        return Err(FormError::ManifestInvalid(format!(
            "manifest has {} commands, exceeding limit {MAX_MANIFEST_COMMANDS}",
            cmds.len()
        )));
    }

    let mut commands_checked = 0usize;
    let mut fields_checked = 0usize;
    let mut findings = Vec::new();
    let mut seen_ids = BTreeSet::new();

    for (idx, item) in cmds.iter().enumerate() {
        let CValue::Obj(obj) = item else {
            return Err(FormError::ManifestInvalid(format!("commands[{idx}] must be a JSON object")));
        };
        let Some(CValue::Str(id_name)) = obj.get("id") else {
            return Err(FormError::ManifestInvalid(format!("commands[{idx}] missing string `id`")));
        };
        let major = extract_u64(obj.get("major"))
            .and_then(|v| u32::try_from(v).ok())
            .ok_or_else(|| FormError::ManifestInvalid(format!("commands[{idx}] invalid `major`")))?;
        let cmd_id = CommandId::parse(&format!("{id_name}@{major}"))
            .map_err(|e| FormError::ManifestInvalid(format!("commands[{idx}] invalid command id: {e}")))?;
        if !seen_ids.insert(cmd_id.clone()) {
            return Err(FormError::ManifestInvalid(format!("duplicate command {cmd_id}")));
        }
        let Some(params_schema) = obj.get("params_schema") else {
            return Err(FormError::ManifestInvalid(format!("commands[{idx}] ({cmd_id}) missing params_schema")));
        };
        commands_checked = commands_checked.saturating_add(1);
        match FormSpec::from_schema(cmd_id.clone(), params_schema, catalogue) {
            Ok(spec) => {
                fields_checked = fields_checked.saturating_add(spec.total_fields);
                for u in spec.unsupported_constructs() {
                    findings.push(ManifestFormFinding {
                        command_id: cmd_id.as_str().to_string(),
                        pointer: u.pointer.clone(),
                        construct: u.construct.clone(),
                        reason: u.reason.clone(),
                    });
                }
            }
            Err(e) => {
                findings.push(ManifestFormFinding {
                    command_id: cmd_id.as_str().to_string(),
                    pointer: String::new(),
                    construct: e.code().to_string(),
                    reason: e.to_string(),
                });
            }
        }
    }

    Ok(ManifestFormAudit { commands_checked, fields_checked, passed: findings.is_empty(), findings })
}

// ------------------------------------------------------------------ Form Runtime Values & Validation

/// Typed form field value (`spec/viz/shell/palette/forms/NODE.md` Design).
///
/// Notice `Decimal { text, unit }` stores the exact user-typed string and unit symbol — NEVER a
/// binary `f64` (`REQ-VIZ.SHELL.PALETTE.FORMS-002`).
#[derive(Debug, Clone, PartialEq)]
pub enum FieldValue {
    /// Authored physical quantity (`{"unit", "value"}`), zero binary-float conversion.
    Decimal { text: String, unit: String },
    /// Bare numeric text (for dimensionless `number` without `x-quantity`).
    Number(String),
    /// Exact integer text (parsed to `i64` in `±2^53` and emitted as `CValue::Num(i as f64)`).
    Integer(String),
    /// Boolean value (`None` when optional and untouched).
    Bool(Option<bool>),
    /// Selected index into `FieldKind::Enum::options`.
    Enum(Option<usize>),
    /// Fixed constant (`const`).
    Const(CValue),
    /// Single entity reference ID plus optional recorded kind (verified against `x-ref`).
    EntityRef { id: Option<String>, kind: Option<String> },
    /// Multi-entity reference list `(id, optional_kind)`.
    EntityRefList(Vec<(String, Option<String>)>),
    /// Approved-root file handle text (`root:<root_id>/<rel_path>`).
    FileHandle(String),
    /// Plain or untrusted text value.
    Text(String),
    /// Nested object properties (keys absent or untouched optional fields are omitted on submit).
    Object(BTreeMap<String, FieldValue>),
    /// Open key-value map entries in deterministic display order.
    Map(Vec<(String, FieldValue)>),
    /// Array items (repeatable or tuple).
    Array(Vec<FieldValue>),
    /// Nullable wrapper (`None` = explicit `null` when present, `Some` = inner value).
    Nullable { explicit_null: bool, inner: Box<FieldValue> },
    /// Active union variant index and value.
    Union { active: usize, value: Box<FieldValue> },
    /// Explicit JSON `null`.
    Null,
    /// Open JSON value edited as canonical/raw JSON text.
    JsonText(String),
    /// Unsupported construct placeholder.
    Unsupported,
}

impl FieldValue {
    fn initial_for(spec: &FormFieldSpec, prefs: &DisplayUnitPrefs, catalogue: &QuantityCatalog) -> Self {
        match &spec.kind {
            FieldKind::Quantity { quantity_kind, default_unit, si_unit, .. } => {
                let preferred_unit = prefs
                    .get(quantity_kind)
                    .filter(|u| catalogue.accepts(quantity_kind, u))
                    .map(String::from)
                    .unwrap_or_else(|| default_unit.clone());
                let si_fallback = if !si_unit.is_empty() && catalogue.accepts(quantity_kind, si_unit) {
                    si_unit.clone()
                } else {
                    preferred_unit.clone()
                };
                let schema_unit = if !default_unit.is_empty() && catalogue.accepts(quantity_kind, default_unit) {
                    default_unit.clone()
                } else {
                    si_fallback.clone()
                };
                let (text, unit) = match &spec.default_value {
                    Some(CValue::Obj(o)) => {
                        let t = match o.get("value") {
                            Some(CValue::Str(s)) => s.clone(),
                            Some(CValue::Num(x)) if x.is_finite() => format_default_f64(*x),
                            Some(CValue::I64(i)) => i.to_string(),
                            Some(CValue::U64(u)) => u.to_string(),
                            _ => String::new(),
                        };
                        let u = o
                            .get("unit")
                            .and_then(CValue::as_str_opt)
                            .filter(|u| catalogue.accepts(quantity_kind, u))
                            .map(String::from)
                            .unwrap_or_else(|| {
                                let is_zero_or_empty =
                                    t.is_empty() || parse_canonical_decimal(&t).is_ok_and(|p| p.digits.is_empty());
                                if is_zero_or_empty {
                                    preferred_unit
                                } else {
                                    schema_unit
                                }
                            });
                        (t, u)
                    }
                    // Bare numeric JSON Schema defaults on `x-quantity` are expressed in canonical SI units;
                    // zero is physically invariant across multiplicative units, whereas non-zero defaults
                    // MUST stay paired with `si_unit` so DisplayUnitPrefs/x-unit never rescale the value.
                    Some(CValue::Num(x)) if x.is_finite() => {
                        let u = if *x == 0.0 { preferred_unit } else { si_fallback };
                        (format_default_f64(*x), u)
                    }
                    Some(CValue::I64(i)) => {
                        let u = if *i == 0 { preferred_unit } else { si_fallback };
                        (i.to_string(), u)
                    }
                    Some(CValue::U64(u_val)) => {
                        let u = if *u_val == 0 { preferred_unit } else { si_fallback };
                        (u_val.to_string(), u)
                    }
                    // Bare string defaults on `x-quantity` stay paired with the schema's declared `x-unit`
                    // (or SI canonical unit when `x-unit` is absent) for any non-zero value so user
                    // `DisplayUnitPrefs` never silently rescale the authored physical magnitude.
                    Some(CValue::Str(s)) => {
                        let is_zero = parse_canonical_decimal(s).is_ok_and(|p| p.digits.is_empty());
                        let u = if is_zero { preferred_unit } else { schema_unit };
                        (s.clone(), u)
                    }
                    _ => (String::new(), preferred_unit),
                };
                Self::Decimal { text, unit }
            }
            FieldKind::Number { .. } => {
                let text = match &spec.default_value {
                    Some(CValue::Num(x)) if x.is_finite() => format_default_f64(*x),
                    Some(CValue::I64(i)) => i.to_string(),
                    Some(CValue::U64(u)) => u.to_string(),
                    _ => String::new(),
                };
                Self::Number(text)
            }
            FieldKind::Integer { .. } => {
                let text = match &spec.default_value {
                    Some(CValue::I64(i)) => i.to_string(),
                    Some(CValue::U64(u)) => u.to_string(),
                    Some(CValue::Num(x)) if x.is_finite() && x.fract() == 0.0 => (*x as i64).to_string(),
                    _ => String::new(),
                };
                Self::Integer(text)
            }
            FieldKind::Boolean => {
                let default_b = match &spec.default_value {
                    Some(CValue::Bool(b)) => Some(*b),
                    _ => {
                        if spec.required {
                            Some(false)
                        } else {
                            None
                        }
                    }
                };
                Self::Bool(default_b)
            }
            FieldKind::Enum { options, .. } => {
                let default_idx = spec.default_value.as_ref().and_then(|dv| options.iter().position(|o| o == dv));
                Self::Enum(default_idx)
            }
            FieldKind::Const { value } => Self::Const(value.clone()),
            FieldKind::EntityRef { .. } => {
                let id = spec.default_value.as_ref().and_then(CValue::as_str_opt).map(String::from);
                Self::EntityRef { id, kind: None }
            }
            FieldKind::EntityRefList { .. } => Self::EntityRefList(Vec::new()),
            FieldKind::FileHandle { .. } => {
                let s = spec.default_value.as_ref().and_then(CValue::as_str_opt).unwrap_or("").to_string();
                Self::FileHandle(s)
            }
            FieldKind::Text { .. } => {
                let s = spec.default_value.as_ref().and_then(CValue::as_str_opt).unwrap_or("").to_string();
                Self::Text(s)
            }
            FieldKind::Object { fields, .. } => {
                let mut map = BTreeMap::new();
                for child in fields {
                    map.insert(child.name.clone(), Self::initial_for(child, prefs, catalogue));
                }
                Self::Object(map)
            }
            FieldKind::Map { .. } => Self::Map(Vec::new()),
            FieldKind::Array { prefix_items, .. } => {
                let items = prefix_items.iter().map(|pf| Self::initial_for(pf, prefs, catalogue)).collect();
                Self::Array(items)
            }
            FieldKind::Nullable { inner } => {
                let explicit_null = matches!(spec.default_value, Some(CValue::Null));
                let inner_val = if !explicit_null && inner.default_value.is_none() && spec.default_value.is_some() {
                    let mut eff_inner = inner.as_ref().clone();
                    eff_inner.default_value = spec.default_value.clone();
                    Self::initial_for(&eff_inner, prefs, catalogue)
                } else {
                    Self::initial_for(inner, prefs, catalogue)
                };
                Self::Nullable { explicit_null, inner: Box::new(inner_val) }
            }
            FieldKind::Union { variants, .. } => {
                let val = variants.first().map(|v| Self::initial_for(&v.field, prefs, catalogue)).unwrap_or(Self::Null);
                Self::Union { active: 0, value: Box::new(val) }
            }
            FieldKind::Null => Self::Null,
            FieldKind::JsonValue => {
                let text = spec
                    .default_value
                    .as_ref()
                    .and_then(|v| to_canonical_bytes(v).ok())
                    .and_then(|b| String::from_utf8(b).ok())
                    .unwrap_or_default();
                Self::JsonText(text)
            }
            FieldKind::Unsupported { .. } => Self::Unsupported,
        }
    }

    fn is_unset_optional(&self) -> bool {
        match self {
            Self::Decimal { text, .. } => text.is_empty(),
            Self::Number(s) | Self::Integer(s) | Self::FileHandle(s) | Self::Text(s) | Self::JsonText(s) => {
                s.is_empty()
            }
            Self::Bool(None) | Self::Enum(None) | Self::EntityRef { id: None, .. } => true,
            Self::EntityRef { id: Some(s), .. } => s.is_empty(),
            Self::EntityRefList(v) => v.is_empty(),
            Self::Array(v) => v.is_empty(),
            Self::Map(v) => v.is_empty(),
            Self::Object(m) => m.values().all(Self::is_unset_optional),
            Self::Nullable { explicit_null, inner } => !explicit_null && inner.is_unset_optional(),
            Self::Bool(Some(_))
            | Self::Enum(Some(_))
            | Self::Const(_)
            | Self::Union { .. }
            | Self::Null
            | Self::Unsupported => false,
        }
    }
}

pub(crate) fn format_default_f64(x: f64) -> String {
    if x == 0.0 {
        "0".to_string()
    } else if x.fract() == 0.0 && x.abs() <= (MAX_SAFE_JSON_INT as f64) {
        (x as i64).to_string()
    } else {
        to_canonical_bytes(&CValue::Num(x))
            .ok()
            .and_then(|b| String::from_utf8(b).ok())
            .unwrap_or_else(|| "0".to_string())
    }
}

/// Machine-readable category of a form validation or bus rejection error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormValidationKind {
    Required,
    UnitKindMismatch {
        quantity_kind: String,
        unit: String,
        allowed_units: Vec<String>,
    },
    AmbiguousNumber,
    InvalidDecimal,
    DecimalOutOfRange,
    InvalidInteger,
    OutOfBounds,
    InvalidEnum,
    StringLength,
    InvalidFormat {
        format: String,
    },
    BadEntityRef {
        expected_kind: String,
    },
    BadFileHandle,
    /// A file handle whose file has another ending than those that the command reads.
    BadFileEnding {
        allowed: String,
    },
    InvalidJson,
    Precondition {
        message_key: String,
        detail: Option<String>,
    },
    BusRejected {
        code: String,
        detail: String,
    },
    UnsupportedConstruct {
        construct: String,
    },
}

/// One inline validation error attached to a field path (or `""` for form-level errors).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormValidationError {
    pub path: String,
    pub kind: FormValidationKind,
    pub message_id: MessageId,
    pub message: String,
    pub reason_code: Option<ReasonCode>,
}

/// Result of attempting to submit a [`CommandForm`].
#[derive(Debug, Clone, PartialEq)]
pub enum FormSubmitOutcome {
    /// Validation succeeded and `ShellBus` accepted/processed the command.
    Submitted(Envelope),
    /// Local schema, unit, locale, or precondition validation failed — **0 calls reached `ShellBus`**.
    ValidationFailed(Vec<FormValidationError>),
    /// Command was disabled by the palette's precondition state — **0 calls reached `ShellBus`**.
    Disabled(String),
    /// `ShellBus` returned `Outcome::Failed`; form stays open with sanitized inline bus error.
    BusFailed { envelope: Envelope, error: FormValidationError },
}

/// Stateful, toolkit-neutral command argument form controller (`VIZ.SHELL.PALETTE.FORMS`).
#[derive(Debug, Clone)]
pub struct CommandForm {
    spec: FormSpec,
    catalogue: QuantityCatalog,
    display_prefs: DisplayUnitPrefs,
    principal_policy: FormPrincipalPolicy,
    values: FieldValue,
    explicitly_set: BTreeSet<String>,
    /// Parameter paths whose numeric text holds an untouched canonical ASCII schema `default` or
    /// programmatic canonical prefill (`set_canonical_numeric_text`) so non-dot locales (`de`,
    /// `fr`, `ar`) never re-parse canonical ASCII values as grouped integers
    /// (`REQ-VIZ.SHELL.PALETTE.FORMS-004`). Cleared immediately on any user `set_text` edit.
    canonical_default_paths: BTreeSet<String>,
    field_errors: BTreeMap<String, FormValidationError>,
    form_errors: Vec<FormValidationError>,
    last_validated_valid: bool,
    last_envelope: Option<Envelope>,
    shown: help::Shown,
}

/// What [`CommandForm::validate_node`] hands on to every value.
struct Validation<'c> {
    ui_text: &'c dyn UiText,
    selection_kinds: &'c BTreeMap<String, String>,
    errors: &'c mut Vec<FormValidationError>,
}

impl Validation<'_> {
    /// Records an error. The value has no payload then.
    fn refuse(&mut self, path: &str, kind: FormValidationKind) -> Option<CValue> {
        self.errors.push(make_validation_error(path, kind, self.ui_text));
        None
    }
}

/// The rules of an object that are about its members together.
fn check_object(kind: &FieldKind, out: &BTreeMap<String, CValue>, path: &str, cx: &mut Validation<'_>) {
    let FieldKind::Object {
        dependent_required,
        min_properties,
        max_properties,
        any_of_required,
        one_of_required,
        conditional,
        ..
    } = kind
    else {
        return;
    };
    let mut missing: Vec<&String> = dependent_required
        .iter()
        .filter(|(trigger, _)| out.contains_key(*trigger))
        .flat_map(|(_, deps)| deps)
        .collect();
    if let Some(cond) = conditional.as_deref() {
        if let Some(matches_if) = simple_if_matches(&cond.if_schema, out) {
            missing.extend(if matches_if { &cond.then_required } else { &cond.else_required });
        }
    }
    for dep in missing {
        if !out.contains_key(dep) {
            cx.refuse(&join_path(path, dep), FormValidationKind::Required);
        }
    }
    let complete = |group: &&Vec<String>| group.iter().all(|k| out.contains_key(k));
    if !any_of_required.is_empty() && !any_of_required.iter().any(|group| complete(&group)) {
        cx.refuse(path, FormValidationKind::Required);
    }
    if !one_of_required.is_empty() && one_of_required.iter().filter(complete).count() != 1 {
        cx.refuse(path, FormValidationKind::Required);
    }
    let n = out.len() as u64;
    if min_properties.is_some_and(|m| n < m) || max_properties.is_some_and(|m| n > m) {
        cx.refuse(path, FormValidationKind::OutOfBounds);
    }
}

impl CommandForm {
    /// Creates a new [`CommandForm`] from a compiled [`FormSpec`] and [`QuantityCatalog`].
    pub fn new(spec: FormSpec, catalogue: QuantityCatalog) -> Self {
        Self::with_options(spec, catalogue, DisplayUnitPrefs::new(), FormPrincipalPolicy::Human)
    }

    /// Creates a new [`CommandForm`] with explicit display-unit preferences and principal policy.
    pub fn with_options(
        spec: FormSpec,
        catalogue: QuantityCatalog,
        display_prefs: DisplayUnitPrefs,
        principal_policy: FormPrincipalPolicy,
    ) -> Self {
        let values = FieldValue::initial_for(&spec.root, &display_prefs, &catalogue);
        let mut canonical_default_paths = BTreeSet::new();
        collect_canonical_default_paths(&spec.root, &values, "", &mut canonical_default_paths);
        let mut form = Self {
            spec,
            catalogue,
            display_prefs,
            principal_policy,
            values,
            explicitly_set: BTreeSet::new(),
            canonical_default_paths,
            field_errors: BTreeMap::new(),
            form_errors: Vec::new(),
            last_validated_valid: false,
            last_envelope: None,
            shown: help::Shown::default(),
        };
        // Pre-populate validation errors if schema had unsupported constructs.
        if !form.spec.unsupported.is_empty() {
            let ui_en = crate::theme::CatalogUiText::bundled_english();
            for u in &form.spec.unsupported {
                form.form_errors.push(make_validation_error(
                    "",
                    FormValidationKind::UnsupportedConstruct { construct: u.construct.clone() },
                    &ui_en,
                ));
            }
        }
        form
    }

    /// Convenience constructor compiling `def` directly into a stateful [`CommandForm`].
    pub fn from_command_def(def: &PaletteCommandDef, catalogue: QuantityCatalog) -> Result<Self, FormError> {
        let spec = FormSpec::from_command_def(def, &catalogue)?;
        Ok(Self::new(spec, catalogue))
    }

    /// Compiled [`FormSpec`].
    pub fn spec(&self) -> &FormSpec {
        &self.spec
    }

    /// Command identifier targeted by this form.
    pub fn command(&self) -> &CommandId {
        &self.spec.command
    }

    /// Active [`QuantityCatalog`].
    pub fn catalogue(&self) -> &QuantityCatalog {
        &self.catalogue
    }

    /// Active display-unit preferences.
    pub fn display_prefs(&self) -> &DisplayUnitPrefs {
        &self.display_prefs
    }

    /// Active principal policy governing `path_like` file handles.
    pub const fn principal_policy(&self) -> FormPrincipalPolicy {
        self.principal_policy
    }

    /// Returns the concrete `<command id>/<parameter path>` field widget ID (`REQ-005`, `AC-5`)
    /// for any valid parameter path in this form (including indexed array paths such as
    /// `"points/0/limit"` -> `"align.run_rps@1/points/0/limit"`).
    pub fn field_id_at(&self, path: &str) -> Result<String, FormError> {
        if path.is_empty() || self.spec.field_at(path).is_none() {
            return Err(FormError::UnknownField(path.to_string()));
        }
        Ok(format!("{}/{}", self.spec.command.as_str(), path))
    }

    /// Returns `true` when the last validation pass succeeded with zero field or form errors.
    pub fn can_submit(&self) -> bool {
        self.last_validated_valid
            && self.field_errors.is_empty()
            && self.form_errors.is_empty()
            && self.spec.unsupported.is_empty()
    }

    /// Inline validation errors keyed by parameter path.
    pub fn field_errors(&self) -> &BTreeMap<String, FormValidationError> {
        &self.field_errors
    }

    /// Form-level validation or bus errors.
    pub fn form_errors(&self) -> &[FormValidationError] {
        &self.form_errors
    }

    /// Most recent `ShellBus` [`Envelope`] returned by submit, if any.
    pub fn last_envelope(&self) -> Option<&Envelope> {
        self.last_envelope.as_ref()
    }

    /// Looks up the current [`FieldValue`] at slash-delimited parameter `path`.
    pub fn value_at(&self, path: &str) -> Option<&FieldValue> {
        lookup_value(&self.values, path)
    }

    /// Sets the text input for a `Decimal`, `Number`, `Integer`, `Text`, `FileHandle`, or `JsonText`
    /// field at `path` (bounded to `MAX_TEXT_INPUT_BYTES`).
    pub fn set_text(&mut self, path: &str, text: impl Into<String>) -> Result<(), FormError> {
        let raw = text.into();
        if raw.len() > MAX_TEXT_INPUT_BYTES {
            return Err(FormError::InvalidOperation(format!(
                "input for {path:?} exceeds {MAX_TEXT_INPUT_BYTES} byte limit"
            )));
        }
        let target =
            lookup_value_mut(&mut self.values, path).ok_or_else(|| FormError::UnknownField(path.to_string()))?;
        let target = unwrap_nullable_and_union_mut(target);
        match target {
            FieldValue::Decimal { text: t, .. } => *t = raw,
            FieldValue::Number(t)
            | FieldValue::Integer(t)
            | FieldValue::Text(t)
            | FieldValue::FileHandle(t)
            | FieldValue::JsonText(t) => *t = raw,
            FieldValue::EntityRef { id, kind } => {
                *id = if raw.is_empty() { None } else { Some(raw) };
                *kind = None;
            }
            _ => {
                return Err(FormError::InvalidOperation(format!("field {path:?} does not accept text input")));
            }
        }
        self.canonical_default_paths.remove(path);
        self.explicitly_set.insert(path.to_string());
        self.invalidate_validation_state();
        Ok(())
    }

    /// Sets canonical locale-invariant ASCII numeric text (e.g. from deterministic fix-action
    /// prefill) for a `Decimal`, `Number`, or `Integer` field at `path`, preserving canonical
    /// semantics across all UI locales until the user edits the field via [`Self::set_text`].
    pub fn set_canonical_numeric_text(&mut self, path: &str, text: impl Into<String>) -> Result<(), FormError> {
        let raw = text.into();
        if raw.len() > MAX_TEXT_INPUT_BYTES {
            return Err(FormError::InvalidOperation(format!(
                "input for {path:?} exceeds {MAX_TEXT_INPUT_BYTES} byte limit"
            )));
        }
        let current = lookup_value(&self.values, path).ok_or_else(|| FormError::UnknownField(path.to_string()))?;
        let current = unwrap_nullable_and_union(current);
        if !matches!(current, FieldValue::Decimal { .. } | FieldValue::Number(_) | FieldValue::Integer(_)) {
            return Err(FormError::InvalidOperation(format!("field {path:?} is not a numeric field")));
        }
        let is_non_empty = !raw.is_empty();
        self.set_text(path, raw)?;
        if !path.is_empty() && is_non_empty {
            self.canonical_default_paths.insert(path.to_string());
        }
        Ok(())
    }

    /// Sets the selected unit symbol for a `Quantity` field at `path` (validation enforces kind
    /// membership so invalid units like `"deg"` on length produce inline `UnitKindMismatch` errors).
    pub fn set_unit(&mut self, path: &str, unit: impl Into<String>) -> Result<(), FormError> {
        let target =
            lookup_value_mut(&mut self.values, path).ok_or_else(|| FormError::UnknownField(path.to_string()))?;
        let target = unwrap_nullable_and_union_mut(target);
        match target {
            FieldValue::Decimal { unit: u, .. } => *u = unit.into(),
            _ => {
                return Err(FormError::InvalidOperation(format!("field {path:?} is not a quantity field")));
            }
        }
        self.invalidate_validation_state();
        Ok(())
    }

    /// Sets a boolean field at `path`.
    pub fn set_bool(&mut self, path: &str, value: bool) -> Result<(), FormError> {
        let target =
            lookup_value_mut(&mut self.values, path).ok_or_else(|| FormError::UnknownField(path.to_string()))?;
        let target = unwrap_nullable_and_union_mut(target);
        match target {
            FieldValue::Bool(b) => *b = Some(value),
            _ => return Err(FormError::InvalidOperation(format!("field {path:?} is not a boolean field"))),
        }
        self.explicitly_set.insert(path.to_string());
        self.invalidate_validation_state();
        Ok(())
    }

    /// Sets the selected option index for an `Enum` field at `path`.
    pub fn set_enum_index(&mut self, path: &str, index: usize) -> Result<(), FormError> {
        let spec = self.spec.field_at(path).ok_or_else(|| FormError::UnknownField(path.to_string()))?;
        let cur_val = lookup_value(&self.values, path).ok_or_else(|| FormError::UnknownField(path.to_string()))?;
        let opt_count = match unwrap_active_spec(spec, cur_val).kind {
            FieldKind::Enum { ref options, .. } => options.len(),
            _ => return Err(FormError::InvalidOperation(format!("field {path:?} is not an enum field"))),
        };
        if index >= opt_count {
            return Err(FormError::InvalidOperation(format!(
                "enum index {index} out of bounds for {path:?} (len {opt_count})"
            )));
        }
        let target =
            lookup_value_mut(&mut self.values, path).ok_or_else(|| FormError::UnknownField(path.to_string()))?;
        let target = unwrap_nullable_and_union_mut(target);
        if let FieldValue::Enum(slot) = target {
            *slot = Some(index);
        }
        self.explicitly_set.insert(path.to_string());
        self.invalidate_validation_state();
        Ok(())
    }

    /// Sets a single entity reference field (`x-ref` / `x-selector: single`) at `path`.
    pub fn set_entity_ref(
        &mut self,
        path: &str,
        entity_id: impl Into<String>,
        entity_kind: Option<&str>,
    ) -> Result<(), FormError> {
        let target =
            lookup_value_mut(&mut self.values, path).ok_or_else(|| FormError::UnknownField(path.to_string()))?;
        let target = unwrap_nullable_and_union_mut(target);
        match target {
            FieldValue::EntityRef { id, kind } => {
                let raw_id = entity_id.into();
                *id = if raw_id.is_empty() { None } else { Some(raw_id) };
                *kind = entity_kind.map(String::from);
            }
            _ => {
                return Err(FormError::InvalidOperation(format!(
                    "field {path:?} is not a single entity reference picker"
                )));
            }
        }
        self.explicitly_set.insert(path.to_string());
        self.invalidate_validation_state();
        Ok(())
    }

    /// Sets all entries of an `EntityRefList` field (`x-selector: list`) at `path`.
    pub fn set_entity_ref_list(&mut self, path: &str, entities: Vec<EntityRef>) -> Result<(), FormError> {
        if entities.len() > MAX_ARRAY_ITEMS_UI {
            return Err(FormError::InvalidOperation(format!("entity list exceeds {MAX_ARRAY_ITEMS_UI} item limit")));
        }
        let target =
            lookup_value_mut(&mut self.values, path).ok_or_else(|| FormError::UnknownField(path.to_string()))?;
        let target = unwrap_nullable_and_union_mut(target);
        match target {
            FieldValue::EntityRefList(list) => {
                *list = entities.into_iter().map(|e| (e.id, Some(e.kind))).collect();
            }
            _ => {
                return Err(FormError::InvalidOperation(format!(
                    "field {path:?} is not a multi-entity reference picker"
                )));
            }
        }
        self.explicitly_set.insert(path.to_string());
        self.invalidate_validation_state();
        Ok(())
    }

    /// Filters `source.current()` by the field's declared `x-ref` [`EntityType`] using exact bus
    /// kind-prefix rules (`kind == target || kind.starts_with("{target}.")`).
    pub fn matching_selection(&self, path: &str, source: &dyn SelectionSource) -> Result<Vec<EntityRef>, FormError> {
        let spec = self.spec.field_at(path).ok_or_else(|| FormError::UnknownField(path.to_string()))?;
        let cur_val = lookup_value(&self.values, path).ok_or_else(|| FormError::UnknownField(path.to_string()))?;
        let target_kind = match &unwrap_active_spec(spec, cur_val).kind {
            FieldKind::EntityRef { target } | FieldKind::EntityRefList { target, .. } => *target,
            _ => {
                return Err(FormError::InvalidOperation(format!("field {path:?} is not an entity-reference field")));
            }
        };
        let filtered =
            source.current().into_iter().filter(|e| target_kind.is_none_or(|t| t.matches_kind(&e.kind))).collect();
        Ok(filtered)
    }

    /// Applies matching entities from `source` ("Use Current Selection") into a single or list
    /// entity picker at `path`, returning how many entities were applied.
    pub fn apply_selection(&mut self, path: &str, source: &dyn SelectionSource) -> Result<usize, FormError> {
        let matched = self.matching_selection(path, source)?;
        let target =
            lookup_value_mut(&mut self.values, path).ok_or_else(|| FormError::UnknownField(path.to_string()))?;
        let target = unwrap_nullable_and_union_mut(target);
        let applied = match target {
            FieldValue::EntityRef { id, kind } => {
                if let Some(first) = matched.into_iter().next() {
                    *id = Some(first.id);
                    *kind = Some(first.kind);
                    1
                } else {
                    0
                }
            }
            FieldValue::EntityRefList(list) => {
                let take = matched.into_iter().take(MAX_ARRAY_ITEMS_UI).collect::<Vec<_>>();
                let count = take.len();
                *list = take.into_iter().map(|e| (e.id, Some(e.kind))).collect();
                count
            }
            _ => {
                return Err(FormError::InvalidOperation(format!("field {path:?} is not an entity-reference field")));
            }
        };
        if applied > 0 {
            self.explicitly_set.insert(path.to_string());
        }
        self.invalidate_validation_state();
        Ok(applied)
    }

    /// Appends a new default item to a repeatable `Array` field at `path`, returning its new index.
    pub fn add_array_item(&mut self, path: &str) -> Result<usize, FormError> {
        let spec = self.spec.field_at(path).ok_or_else(|| FormError::UnknownField(path.to_string()))?.clone();
        let cur_val = lookup_value(&self.values, path).ok_or_else(|| FormError::UnknownField(path.to_string()))?;
        let item_spec = match &unwrap_active_spec(&spec, cur_val).kind {
            FieldKind::Array { item_spec: Some(it), .. } => it.as_ref().clone(),
            _ => {
                return Err(FormError::InvalidOperation(format!("field {path:?} is not a repeatable array field")));
            }
        };
        let initial = FieldValue::initial_for(&item_spec, &self.display_prefs, &self.catalogue);
        let target =
            lookup_value_mut(&mut self.values, path).ok_or_else(|| FormError::UnknownField(path.to_string()))?;
        let target = unwrap_nullable_and_union_mut(target);
        let FieldValue::Array(items) = target else {
            return Err(FormError::InvalidOperation(format!("field {path:?} is not an array value")));
        };
        if items.len() >= MAX_ARRAY_ITEMS_UI {
            return Err(FormError::InvalidOperation(format!(
                "array {path:?} reached max UI item limit {MAX_ARRAY_ITEMS_UI}"
            )));
        }
        let new_idx = items.len();
        let item_path = join_path(path, &new_idx.to_string());
        collect_canonical_default_paths(&item_spec, &initial, &item_path, &mut self.canonical_default_paths);
        items.push(initial);
        self.explicitly_set.insert(path.to_string());
        self.invalidate_validation_state();
        Ok(new_idx)
    }

    /// Removes item `index` from a repeatable `Array` field at `path`.
    pub fn remove_array_item(&mut self, path: &str, index: usize) -> Result<(), FormError> {
        let target =
            lookup_value_mut(&mut self.values, path).ok_or_else(|| FormError::UnknownField(path.to_string()))?;
        let target = unwrap_nullable_and_union_mut(target);
        let FieldValue::Array(items) = target else {
            return Err(FormError::InvalidOperation(format!("field {path:?} is not an array value")));
        };
        if index >= items.len() {
            return Err(FormError::InvalidOperation(format!("index {index} out of bounds for array {path:?}")));
        }
        items.remove(index);
        shift_paths_after_array_remove(&mut self.canonical_default_paths, path, index);
        shift_paths_after_array_remove(&mut self.explicitly_set, path, index);
        self.invalidate_validation_state();
        Ok(())
    }

    /// Toggles explicit `null` state on a `Nullable` field at `path`.
    pub fn set_nullable_explicit_null(&mut self, path: &str, explicit_null: bool) -> Result<(), FormError> {
        let target =
            lookup_value_mut(&mut self.values, path).ok_or_else(|| FormError::UnknownField(path.to_string()))?;
        match target {
            FieldValue::Nullable { explicit_null: flag, .. } => *flag = explicit_null,
            _ => return Err(FormError::InvalidOperation(format!("field {path:?} is not nullable"))),
        }
        self.explicitly_set.insert(path.to_string());
        self.invalidate_validation_state();
        Ok(())
    }

    /// Switches the active branch of a `Union` (`oneOf`/`anyOf`) field at `path`.
    pub fn set_union_variant(&mut self, path: &str, variant: usize) -> Result<(), FormError> {
        let spec = self.spec.field_at(path).ok_or_else(|| FormError::UnknownField(path.to_string()))?.clone();
        let chosen_spec = match &unwrap_nullable_spec(&spec).kind {
            FieldKind::Union { variants, .. } => variants.get(variant).map(|v| v.field.clone()),
            _ => return Err(FormError::InvalidOperation(format!("field {path:?} is not a union field"))),
        }
        .ok_or_else(|| FormError::InvalidOperation(format!("variant index {variant} out of range for {path:?}")))?;
        let new_val = FieldValue::initial_for(&chosen_spec, &self.display_prefs, &self.catalogue);
        remove_path_subtree(&mut self.canonical_default_paths, path);
        collect_canonical_default_paths(&chosen_spec, &new_val, path, &mut self.canonical_default_paths);
        let target =
            lookup_value_mut(&mut self.values, path).ok_or_else(|| FormError::UnknownField(path.to_string()))?;
        let target = unwrap_nullable_mut(target);
        if let FieldValue::Union { active, value } = target {
            *active = variant;
            **value = new_val;
        }
        self.explicitly_set.insert(path.to_string());
        self.invalidate_validation_state();
        Ok(())
    }

    /// Inserts or updates a key-value entry in a `Map` field at `path`.
    pub fn set_map_entry(&mut self, path: &str, key: impl Into<String>, value: FieldValue) -> Result<(), FormError> {
        let k = key.into();
        let entry_path = join_path(path, &k);
        let target =
            lookup_value_mut(&mut self.values, path).ok_or_else(|| FormError::UnknownField(path.to_string()))?;
        let target = unwrap_nullable_and_union_mut(target);
        let FieldValue::Map(entries) = target else {
            return Err(FormError::InvalidOperation(format!("field {path:?} is not a map field")));
        };
        if let Some((_, slot)) = entries.iter_mut().find(|(ek, _)| ek == &k) {
            *slot = value;
        } else {
            if entries.len() >= MAX_ARRAY_ITEMS_UI {
                return Err(FormError::InvalidOperation(format!("map {path:?} reached max entries")));
            }
            entries.push((k, value));
        }
        remove_path_subtree(&mut self.canonical_default_paths, &entry_path);
        self.explicitly_set.insert(path.to_string());
        self.invalidate_validation_state();
        Ok(())
    }

    /// Removes an entry from a `Map` field at `path`.
    pub fn remove_map_entry(&mut self, path: &str, key: &str) -> Result<(), FormError> {
        let entry_path = join_path(path, key);
        let target =
            lookup_value_mut(&mut self.values, path).ok_or_else(|| FormError::UnknownField(path.to_string()))?;
        let target = unwrap_nullable_and_union_mut(target);
        let FieldValue::Map(entries) = target else {
            return Err(FormError::InvalidOperation(format!("field {path:?} is not a map field")));
        };
        entries.retain(|(ek, _)| ek != key);
        remove_path_subtree(&mut self.canonical_default_paths, &entry_path);
        self.invalidate_validation_state();
        Ok(())
    }

    /// Resets an optional field at `path` back to unset so it is omitted from the submitted object.
    pub fn clear_optional(&mut self, path: &str) -> Result<(), FormError> {
        let spec = self.spec.field_at(path).ok_or_else(|| FormError::UnknownField(path.to_string()))?.clone();
        let mut initial = FieldValue::initial_for(&spec, &self.display_prefs, &self.catalogue);
        if let FieldValue::Bool(ref mut b) = initial {
            *b = None;
        }
        remove_path_subtree(&mut self.canonical_default_paths, path);
        collect_canonical_default_paths(&spec, &initial, path, &mut self.canonical_default_paths);
        let target =
            lookup_value_mut(&mut self.values, path).ok_or_else(|| FormError::UnknownField(path.to_string()))?;
        *target = initial;
        self.explicitly_set.remove(path);
        self.invalidate_validation_state();
        Ok(())
    }

    fn invalidate_validation_state(&mut self) {
        self.last_validated_valid = false;
    }

    /// Validates every field locally (locale decimal normalization via `ui_text.parse_locale_decimal`,
    /// quantity unit kind check, exact rational SI-space bounds, integer `±2^53`, enum, string length,
    /// 10 closed formats, `x-ref` kind, `path_like` root handle, object/array bounds, and optional
    /// live `FormPreconditionEvaluator`) and returns the exact canonical `CValue` payload on success.
    pub fn validate(
        &mut self,
        ui_text: &dyn UiText,
        selection: Option<&dyn SelectionSource>,
        precond_eval: Option<&dyn FormPreconditionEvaluator>,
    ) -> Result<CValue, Vec<FormValidationError>> {
        self.field_errors.clear();
        self.form_errors.clear();
        self.last_validated_valid = false;

        let mut errors = Vec::new();
        if !self.spec.unsupported.is_empty() {
            for u in &self.spec.unsupported {
                let err = make_validation_error(
                    "",
                    FormValidationKind::UnsupportedConstruct { construct: u.construct.clone() },
                    ui_text,
                );
                errors.push(err);
            }
            self.form_errors = errors.clone();
            return Err(errors);
        }

        let selection_kinds: BTreeMap<String, String> =
            selection.map(|src| src.current().into_iter().map(|e| (e.id, e.kind)).collect()).unwrap_or_default();

        let mut cx = Validation { ui_text, selection_kinds: &selection_kinds, errors: &mut errors };
        let payload = self.validate_node(&self.spec.root, &self.values, "", true, &mut cx);

        for err in &errors {
            if err.path.is_empty() {
                self.form_errors.push(err.clone());
            } else {
                self.field_errors.entry(err.path.clone()).or_insert_with(|| err.clone());
            }
        }

        if !errors.is_empty() {
            return Err(errors);
        }

        let final_payload = payload.unwrap_or_else(|| CValue::Obj(BTreeMap::new()));

        // Run optional live form-time FPL precondition evaluator (e.g. `params.tolerance > 0`).
        if let (Some(eval), Some(def)) = (precond_eval, self.spec.command_def.as_ref()) {
            if let Err(failure) = eval.evaluate_with_params(def, &final_payload) {
                let err = match failure {
                    PreconditionFailure::Unsatisfied { message_key } => {
                        let resolved = resolve_precondition_text(&message_key, ui_text);
                        make_precondition_error(message_key, resolved, ui_text)
                    }
                    PreconditionFailure::Error(pe) => {
                        let detail = sanitize_untrusted_text(&pe.to_string());
                        make_precondition_error(pe.code().to_string(), detail, ui_text)
                    }
                };
                self.form_errors.push(err.clone());
                return Err(vec![err]);
            }
        }

        self.last_validated_valid = true;
        Ok(final_payload)
    }

    /// Validates locally and submits exclusively through [`ShellBus::submit`].
    ///
    /// Guarantees **0 `ShellBus` calls** on any local validation, unit-kind, locale, or precondition
    /// error (`REQ-001`, `AC-4`).
    pub fn submit(
        &mut self,
        bus: &mut ShellBus,
        ui_text: &dyn UiText,
        selection: Option<&dyn SelectionSource>,
        precond_eval: Option<&dyn FormPreconditionEvaluator>,
    ) -> FormSubmitOutcome {
        let params = match self.validate(ui_text, selection, precond_eval) {
            Ok(p) => p,
            Err(errs) => return FormSubmitOutcome::ValidationFailed(errs),
        };
        let envelope = bus.submit(self.spec.command.clone(), params);
        self.record_bus_envelope(envelope, ui_text)
    }

    /// Validates locally and submits through [`CommandPalette::execute_with_params`], updating
    /// palette recency on non-refused outcomes and respecting disabled state.
    pub fn submit_via_palette(
        &mut self,
        palette: &mut CommandPalette,
        bus: &mut ShellBus,
        ui_text: &dyn UiText,
        selection: Option<&dyn SelectionSource>,
        precond_eval: Option<&dyn FormPreconditionEvaluator>,
    ) -> Result<FormSubmitOutcome, PaletteError> {
        let params = match self.validate(ui_text, selection, precond_eval) {
            Ok(p) => p,
            Err(errs) => return Ok(FormSubmitOutcome::ValidationFailed(errs)),
        };
        match palette.execute_with_params(&self.spec.command, params, bus)? {
            PaletteExecution::Submitted(envelope) => Ok(self.record_bus_envelope(envelope, ui_text)),
            PaletteExecution::Disabled { reason, .. } => {
                let err = make_precondition_error(reason.message_key.clone(), reason.text.clone(), ui_text);
                self.form_errors.push(err);
                self.last_validated_valid = false;
                Ok(FormSubmitOutcome::Disabled(reason.text))
            }
            PaletteExecution::NeedsForm { .. } => Ok(FormSubmitOutcome::ValidationFailed(Vec::new())),
        }
    }

    /// Applies a `ShellBus` [`Envelope`] returned by an external caller onto this form without
    /// parsing untrusted error `detail` text for machine control flow (`REQ-CORE.BUS.PIPE.ERR-004`, `C6`).
    pub fn apply_bus_envelope(&mut self, envelope: &Envelope, ui_text: &dyn UiText) -> Option<FormValidationError> {
        self.last_envelope = Some(envelope.clone());
        if envelope.outcome != Outcome::Failed {
            return None;
        }
        let (code, detail, structured_field) = match &envelope.error {
            Some(body) => {
                let code_s = sanitize_untrusted_text(body.code.as_str());
                let clean_msg = sanitize_untrusted_text(&body.message);
                let mut field_ptr: Option<String> = None;
                if let Some(CValue::Obj(details)) = &body.details {
                    if let Some(CValue::Str(ptr)) = details.get("pointer") {
                        let stripped = ptr.trim_start_matches('/').to_string();
                        if !stripped.is_empty() && self.spec.field_at(&stripped).is_some() {
                            field_ptr = Some(stripped);
                        }
                    }
                }
                (code_s, clean_msg, field_ptr)
            }
            None => ("Failed".to_string(), String::new(), None),
        };
        let target_path = structured_field.unwrap_or_default();
        let err = make_validation_error(&target_path, FormValidationKind::BusRejected { code, detail }, ui_text);
        if target_path.is_empty() {
            self.form_errors.push(err.clone());
        } else {
            self.field_errors.insert(target_path, err.clone());
        }
        self.last_validated_valid = false;
        Some(err)
    }

    fn record_bus_envelope(&mut self, envelope: Envelope, ui_text: &dyn UiText) -> FormSubmitOutcome {
        if let Some(err) = self.apply_bus_envelope(&envelope, ui_text) {
            FormSubmitOutcome::BusFailed { envelope, error: err }
        } else {
            FormSubmitOutcome::Submitted(envelope)
        }
    }

    /// Validates a value and everything in it. As in the compiler, the functions that call each other
    /// here keep little on the stack.
    fn validate_node(
        &self,
        spec: &FormFieldSpec,
        value: &FieldValue,
        path: &str,
        required: bool,
        cx: &mut Validation<'_>,
    ) -> Option<CValue> {
        let unset = !required && !self.explicitly_set.contains(path);
        match (&spec.kind, value) {
            (FieldKind::Nullable { inner }, FieldValue::Nullable { explicit_null, inner: iv }) => {
                if *explicit_null {
                    Some(CValue::Null)
                } else if unset && iv.is_unset_optional() {
                    None
                } else {
                    self.validate_node(inner, iv, path, required, cx)
                }
            }
            (FieldKind::Union { variants, .. }, FieldValue::Union { active, value }) => match variants.get(*active) {
                Some(variant) => self.validate_node(&variant.field, value, path, required, cx),
                None => cx.refuse(path, FormValidationKind::InvalidEnum),
            },
            (FieldKind::Object { .. }, FieldValue::Object(map)) => {
                if unset && !path.is_empty() && value.is_unset_optional() {
                    return None;
                }
                self.validate_object(&spec.kind, map, path, cx)
            }
            (FieldKind::Map { .. }, FieldValue::Map(entries)) => {
                if unset && entries.is_empty() {
                    return None;
                }
                self.validate_map(&spec.kind, entries, path, cx)
            }
            (FieldKind::Array { .. }, FieldValue::Array(items)) => {
                if unset && items.is_empty() {
                    return None;
                }
                self.validate_array(&spec.kind, items, path, cx)
            }
            _ => self.validate_leaf(spec, value, path, required, cx),
        }
    }

    fn validate_object(
        &self,
        kind: &FieldKind,
        map: &BTreeMap<String, FieldValue>,
        path: &str,
        cx: &mut Validation<'_>,
    ) -> Option<CValue> {
        let FieldKind::Object { fields, required, .. } = kind else { return None };
        let mut out = BTreeMap::new();
        for child in fields {
            let child_path = join_path(path, &child.name);
            let is_req = required.contains(&child.name);
            if let Some(child_val) = map.get(&child.name) {
                if let Some(emitted) = self.validate_node(child, child_val, &child_path, is_req, cx) {
                    out.insert(child.name.clone(), emitted);
                }
            } else if is_req {
                cx.refuse(&child_path, FormValidationKind::Required);
            }
        }
        check_object(kind, &out, path, cx);
        Some(CValue::Obj(out))
    }

    fn validate_map(
        &self,
        kind: &FieldKind,
        entries: &[(String, FieldValue)],
        path: &str,
        cx: &mut Validation<'_>,
    ) -> Option<CValue> {
        let FieldKind::Map { value_spec, min_properties, max_properties, key_constraints } = kind else {
            return None;
        };
        let n = entries.len() as u64;
        if min_properties.is_some_and(|m| n < m) || max_properties.is_some_and(|m| n > m) {
            return cx.refuse(path, FormValidationKind::OutOfBounds);
        }
        let mut out = BTreeMap::new();
        for (k, v) in entries {
            if let Some(kc) = key_constraints {
                let klen = k.chars().count() as u64;
                if kc.min_length.is_some_and(|m| klen < m) || kc.max_length.is_some_and(|m| klen > m) {
                    cx.refuse(path, FormValidationKind::StringLength);
                    continue;
                }
            }
            if let Some(emitted) = self.validate_node(value_spec, v, &join_path(path, k), true, cx) {
                out.insert(k.clone(), emitted);
            }
        }
        Some(CValue::Obj(out))
    }

    fn validate_array(
        &self,
        kind: &FieldKind,
        items: &[FieldValue],
        path: &str,
        cx: &mut Validation<'_>,
    ) -> Option<CValue> {
        let FieldKind::Array { item_spec, prefix_items, min_items, max_items, unique_items } = kind else {
            return None;
        };
        let n = items.len() as u64;
        if min_items.is_some_and(|m| n < m) || max_items.is_some_and(|m| n > m) {
            cx.refuse(path, FormValidationKind::OutOfBounds);
        }
        let mut out = Vec::with_capacity(items.len());
        for (idx, item) in items.iter().enumerate() {
            if let Some(spec) = prefix_items.get(idx).or(item_spec.as_deref()) {
                out.extend(self.validate_node(spec, item, &join_path(path, &idx.to_string()), true, cx));
            }
        }
        if *unique_items {
            let mut seen = BTreeSet::new();
            if !out.iter().filter_map(|v| to_canonical_bytes(v).ok()).all(|bytes| seen.insert(bytes)) {
                cx.refuse(path, FormValidationKind::OutOfBounds);
            }
        }
        Some(CValue::Arr(out))
    }

    /// Validates a value that has no other value in it.
    fn validate_leaf(
        &self,
        spec: &FormFieldSpec,
        value: &FieldValue,
        path: &str,
        required: bool,
        cx: &mut Validation<'_>,
    ) -> Option<CValue> {
        let Validation { ui_text, selection_kinds, errors } = cx;
        let (ui_text, selection_kinds) = (*ui_text, *selection_kinds);
        match (&spec.kind, value) {
            (FieldKind::Unsupported { construct, .. }, _) => {
                errors.push(make_validation_error(
                    path,
                    FormValidationKind::UnsupportedConstruct { construct: construct.clone() },
                    ui_text,
                ));
                None
            }
            (FieldKind::Const { value: c }, _) => Some(c.clone()),
            (FieldKind::Null, _) => Some(CValue::Null),
            (FieldKind::Quantity { quantity_kind, allowed_units, bounds, .. }, FieldValue::Decimal { text, unit }) => {
                if text.is_empty() {
                    if required {
                        errors.push(make_validation_error(path, FormValidationKind::Required, ui_text));
                    }
                    return None;
                }
                // 1. Validate unit kind membership strictly (`REQ-001`, `AC-4`).
                if !self.catalogue.accepts(quantity_kind, unit) {
                    errors.push(make_validation_error(
                        path,
                        FormValidationKind::UnitKindMismatch {
                            quantity_kind: quantity_kind.clone(),
                            unit: sanitize_untrusted_text(unit),
                            allowed_units: allowed_units.clone(),
                        },
                        ui_text,
                    ));
                    return None;
                }
                // 2. Normalize locale decimal string purely via character/digit transform (`REQ-004`, `AC-3`).
                //    Untouched canonical ASCII schema defaults bypass locale re-parsing so `"0.5"` / `"1.234"`
                //    submit identically under every UI locale (never corrupted by `de` thousands `.`).
                let canonical = if self.canonical_default_paths.contains(path) {
                    text.clone()
                } else {
                    match ui_text.parse_locale_decimal(text) {
                        Ok(c) => c,
                        Err(L10nError::AmbiguousNumber(_)) => {
                            errors.push(make_validation_error(path, FormValidationKind::AmbiguousNumber, ui_text));
                            return None;
                        }
                        Err(L10nError::NumberOutOfRange(_)) => {
                            errors.push(make_validation_error(path, FormValidationKind::DecimalOutOfRange, ui_text));
                            return None;
                        }
                        Err(_) => {
                            errors.push(make_validation_error(path, FormValidationKind::InvalidDecimal, ui_text));
                            return None;
                        }
                    }
                };
                // 3. Parse exact decimal structure & validate SI-space bounds WITHOUT float conversion (`REQ-002`).
                let parsed = match parse_canonical_decimal(&canonical) {
                    Ok(p) => p,
                    Err(DecimalParseFailure::Syntax) => {
                        errors.push(make_validation_error(path, FormValidationKind::InvalidDecimal, ui_text));
                        return None;
                    }
                    Err(DecimalParseFailure::OutOfRange) => {
                        errors.push(make_validation_error(path, FormValidationKind::DecimalOutOfRange, ui_text));
                        return None;
                    }
                };
                let Some(factor) = self.catalogue.factor(unit) else {
                    errors.push(make_validation_error(
                        path,
                        FormValidationKind::UnitKindMismatch {
                            quantity_kind: quantity_kind.clone(),
                            unit: sanitize_untrusted_text(unit),
                            allowed_units: allowed_units.clone(),
                        },
                        ui_text,
                    ));
                    return None;
                };
                match check_numeric_bounds_exact(&parsed, factor, bounds) {
                    Ok(()) => {}
                    Err(DecimalBoundError::SiRangeOverflow | DecimalBoundError::SiRangeUnderflow) => {
                        errors.push(make_validation_error(path, FormValidationKind::DecimalOutOfRange, ui_text));
                        return None;
                    }
                    Err(DecimalBoundError::OutOfBounds) => {
                        errors.push(make_validation_error(path, FormValidationKind::OutOfBounds, ui_text));
                        return None;
                    }
                }
                // 4. Emit exact authored literal `{"unit": unit, "value": canonical}` verbatim (`AC-2`).
                let mut lit = BTreeMap::new();
                lit.insert("unit".to_string(), CValue::Str(unit.clone()));
                lit.insert("value".to_string(), CValue::Str(canonical));
                Some(CValue::Obj(lit))
            }
            (FieldKind::Number { bounds }, FieldValue::Number(text)) => {
                if text.is_empty() {
                    if required {
                        errors.push(make_validation_error(path, FormValidationKind::Required, ui_text));
                    }
                    return None;
                }
                let canonical = if self.canonical_default_paths.contains(path) {
                    text.clone()
                } else {
                    match ui_text.parse_locale_decimal(text) {
                        Ok(c) => c,
                        Err(L10nError::AmbiguousNumber(_)) => {
                            errors.push(make_validation_error(path, FormValidationKind::AmbiguousNumber, ui_text));
                            return None;
                        }
                        Err(L10nError::NumberOutOfRange(_)) => {
                            errors.push(make_validation_error(path, FormValidationKind::DecimalOutOfRange, ui_text));
                            return None;
                        }
                        Err(_) => {
                            errors.push(make_validation_error(path, FormValidationKind::InvalidDecimal, ui_text));
                            return None;
                        }
                    }
                };
                let parsed = match parse_canonical_decimal(&canonical) {
                    Ok(p) => p,
                    Err(DecimalParseFailure::Syntax) => {
                        errors.push(make_validation_error(path, FormValidationKind::InvalidDecimal, ui_text));
                        return None;
                    }
                    Err(DecimalParseFailure::OutOfRange) => {
                        errors.push(make_validation_error(path, FormValidationKind::DecimalOutOfRange, ui_text));
                        return None;
                    }
                };
                let unity = UnitFactor { num: 1, den: 1, times_pi: false };
                if let Err(be) = check_numeric_bounds_exact(&parsed, unity, bounds) {
                    let kind = match be {
                        DecimalBoundError::OutOfBounds => FormValidationKind::OutOfBounds,
                        _ => FormValidationKind::DecimalOutOfRange,
                    };
                    errors.push(make_validation_error(path, kind, ui_text));
                    return None;
                }
                let Ok(val_f64) = canonical.parse::<f64>() else {
                    errors.push(make_validation_error(path, FormValidationKind::InvalidDecimal, ui_text));
                    return None;
                };
                if !val_f64.is_finite() {
                    errors.push(make_validation_error(path, FormValidationKind::DecimalOutOfRange, ui_text));
                    return None;
                }
                Some(CValue::Num(val_f64))
            }
            (FieldKind::Integer { bounds }, FieldValue::Integer(text)) => {
                if text.is_empty() {
                    if required {
                        errors.push(make_validation_error(path, FormValidationKind::Required, ui_text));
                    }
                    return None;
                }
                let canonical = if self.canonical_default_paths.contains(path) {
                    text.clone()
                } else {
                    match ui_text.parse_locale_decimal(text) {
                        Ok(c) => c,
                        Err(L10nError::AmbiguousNumber(_)) => {
                            errors.push(make_validation_error(path, FormValidationKind::AmbiguousNumber, ui_text));
                            return None;
                        }
                        Err(L10nError::NumberOutOfRange(_)) => {
                            errors.push(make_validation_error(path, FormValidationKind::DecimalOutOfRange, ui_text));
                            return None;
                        }
                        Err(_) => {
                            errors.push(make_validation_error(path, FormValidationKind::InvalidInteger, ui_text));
                            return None;
                        }
                    }
                };
                // Must be an exact integer (no decimal point or exponent) within `-(2^53)..=(2^53)`.
                if canonical.contains('.') || canonical.contains('e') || canonical.contains('E') {
                    errors.push(make_validation_error(path, FormValidationKind::InvalidInteger, ui_text));
                    return None;
                }
                let Ok(int_val) = canonical.parse::<i64>() else {
                    errors.push(make_validation_error(path, FormValidationKind::InvalidInteger, ui_text));
                    return None;
                };
                if int_val.unsigned_abs() > (MAX_SAFE_JSON_INT as u64) {
                    errors.push(make_validation_error(path, FormValidationKind::DecimalOutOfRange, ui_text));
                    return None;
                }
                let f = int_val as f64;
                if bounds.minimum.is_some_and(|m| f < m)
                    || bounds.exclusive_minimum.is_some_and(|m| f <= m)
                    || bounds.maximum.is_some_and(|m| f > m)
                    || bounds.exclusive_maximum.is_some_and(|m| f >= m)
                {
                    errors.push(make_validation_error(path, FormValidationKind::OutOfBounds, ui_text));
                    return None;
                }
                for &m in &bounds.multiple_of {
                    if !f64_is_multiple_of(f, m) {
                        errors.push(make_validation_error(path, FormValidationKind::OutOfBounds, ui_text));
                        return None;
                    }
                }
                // CRITICAL: emit `CValue::Num(i as f64)` so `fid-bus::validate::prescan` accepts it!
                Some(CValue::Num(f))
            }
            (FieldKind::Boolean, FieldValue::Bool(opt_b)) => match opt_b {
                Some(b) => Some(CValue::Bool(*b)),
                None => {
                    if required {
                        errors.push(make_validation_error(path, FormValidationKind::Required, ui_text));
                    }
                    None
                }
            },
            (FieldKind::Enum { options, .. }, FieldValue::Enum(opt_idx)) => match opt_idx {
                Some(idx) => match options.get(*idx) {
                    Some(v) => Some(v.clone()),
                    None => {
                        errors.push(make_validation_error(path, FormValidationKind::InvalidEnum, ui_text));
                        None
                    }
                },
                None => {
                    if required {
                        errors.push(make_validation_error(path, FormValidationKind::Required, ui_text));
                    }
                    None
                }
            },
            (FieldKind::EntityRef { target }, FieldValue::EntityRef { id, kind }) => {
                let Some(entity_id) = id.as_deref().filter(|s| !s.is_empty()) else {
                    if required {
                        errors.push(make_validation_error(path, FormValidationKind::Required, ui_text));
                    }
                    return None;
                };
                let expected = target.map_or("entity", EntityType::as_str).to_string();
                if !is_valid_entity_id(entity_id) {
                    errors.push(make_validation_error(
                        path,
                        FormValidationKind::BadEntityRef { expected_kind: expected },
                        ui_text,
                    ));
                    return None;
                }
                let known_kind = kind.as_deref().or_else(|| selection_kinds.get(entity_id).map(String::as_str));
                if let (Some(want), Some(actual)) = (*target, known_kind) {
                    if !want.matches_kind(actual) {
                        errors.push(make_validation_error(
                            path,
                            FormValidationKind::BadEntityRef { expected_kind: want.as_str().to_string() },
                            ui_text,
                        ));
                        return None;
                    }
                }
                Some(CValue::Str(entity_id.to_string()))
            }
            (
                FieldKind::EntityRefList { target, min_items, max_items, unique_items },
                FieldValue::EntityRefList(items),
            ) => {
                if items.is_empty() && !required && !self.explicitly_set.contains(path) {
                    return None;
                }
                let n = items.len() as u64;
                if min_items.is_some_and(|m| n < m) || max_items.is_some_and(|m| n > m) {
                    errors.push(make_validation_error(path, FormValidationKind::OutOfBounds, ui_text));
                    return None;
                }
                let expected = target.map_or("entity", EntityType::as_str).to_string();
                let mut seen = BTreeSet::new();
                let mut arr = Vec::with_capacity(items.len());
                for (eid, ekind) in items {
                    if !is_valid_entity_id(eid) {
                        errors.push(make_validation_error(
                            path,
                            FormValidationKind::BadEntityRef { expected_kind: expected },
                            ui_text,
                        ));
                        return None;
                    }
                    let known_kind = ekind.as_deref().or_else(|| selection_kinds.get(eid).map(String::as_str));
                    if let (Some(want), Some(actual)) = (*target, known_kind) {
                        if !want.matches_kind(actual) {
                            errors.push(make_validation_error(
                                path,
                                FormValidationKind::BadEntityRef { expected_kind: want.as_str().to_string() },
                                ui_text,
                            ));
                            return None;
                        }
                    }
                    if *unique_items && !seen.insert(eid.as_str()) {
                        errors.push(make_validation_error(path, FormValidationKind::OutOfBounds, ui_text));
                        return None;
                    }
                    arr.push(CValue::Str(eid.clone()));
                }
                Some(CValue::Arr(arr))
            }
            (FieldKind::FileHandle { extensions, min_length, max_length }, FieldValue::FileHandle(s)) => {
                if s.is_empty() {
                    if required {
                        errors.push(make_validation_error(path, FormValidationKind::Required, ui_text));
                    }
                    return None;
                }
                let chars = s.chars().count() as u64;
                if min_length.is_some_and(|m| chars < m) || max_length.is_some_and(|m| chars > m) {
                    errors.push(make_validation_error(path, FormValidationKind::StringLength, ui_text));
                    return None;
                }
                // Approved-root handle (`root:<root_id>/<rel_path>`) required fail-closed for both
                // `Human` and `NonHuman` principals (`REQ-UX.COMP.CMD-002`).
                // What the caller offers to choose, such as a whole folder, is checked by the bus alone.
                let is_offered = self.shown.help.choices.get(path).is_some_and(|all| all.iter().any(|c| c.value == *s));
                if !is_offered && !is_valid_root_handle(s, extensions) {
                    let kind = if is_valid_root_handle(s, &[]) {
                        let allowed = extensions.iter().map(|e| format!(".{e}")).collect::<Vec<_>>().join(", ");
                        FormValidationKind::BadFileEnding { allowed }
                    } else {
                        FormValidationKind::BadFileHandle
                    };
                    errors.push(make_validation_error(path, kind, ui_text));
                    return None;
                }
                Some(CValue::Str(s.clone()))
            }
            (FieldKind::Text { constraints, .. }, FieldValue::Text(s)) => {
                if s.is_empty() && !required && !self.explicitly_set.contains(path) {
                    return None;
                }
                if s.is_empty() && required && constraints.min_length.unwrap_or(1) > 0 {
                    errors.push(make_validation_error(path, FormValidationKind::Required, ui_text));
                    return None;
                }
                let chars = s.chars().count() as u64;
                if constraints.min_length.is_some_and(|m| chars < m)
                    || constraints.max_length.is_some_and(|m| chars > m)
                {
                    errors.push(make_validation_error(path, FormValidationKind::StringLength, ui_text));
                    return None;
                }
                if let Some(fmt) = constraints.format {
                    if !fmt.check(s) {
                        errors.push(make_validation_error(
                            path,
                            FormValidationKind::InvalidFormat { format: fmt.as_str().to_string() },
                            ui_text,
                        ));
                        return None;
                    }
                }
                Some(CValue::Str(s.clone()))
            }
            (FieldKind::JsonValue, FieldValue::JsonText(raw)) => {
                if raw.trim().is_empty() {
                    if required {
                        errors.push(make_validation_error(path, FormValidationKind::Required, ui_text));
                    }
                    return None;
                }
                match parse_with_limits(raw.as_bytes(), MAX_TEXT_INPUT_BYTES, MAX_SCHEMA_DEPTH) {
                    Ok(v) => Some(v),
                    Err(_) => {
                        errors.push(make_validation_error(path, FormValidationKind::InvalidJson, ui_text));
                        None
                    }
                }
            }
            _ => None,
        }
    }

    // ------------------------------------------------------------------ Accessible `PanelUi` Renderer

    /// Renders this form through [`PanelUi`] (`REQ-001`, `REQ-005`, `AC-5`, `THEME.L10N` zero-literal).
    ///
    /// - Parameter field widgets emit under nested `ui.with_scope(command, ...)` ->
    ///   `<panel_id>/<command id>/<parameter path>` (matching `REQ-005` & `AXTREE`).
    /// - Auxiliary controls (unit comboboxes, inline errors, union variant selectors, map entry
    ///   key labels, array add/remove, selection pickers, submit/cancel buttons) emit under
    ///   non-`@` top scopes (`unit/`, `error/`, `ctrl/`, `action/`) so zero `DuplicateWidgetId`
    ///   collisions can ever occur.
    pub fn render_ui(&self, ui: &mut PanelUi) {
        let title_label = resolve_label_or_fallback(ui, &self.spec.command_title_id, &self.spec.command_fallback_title);
        ui.with_scope("ctrl", |ui| {
            ui.heading("title", title_label, None);
        });

        // Form-level error banners under `error/form_<idx>`.
        if !self.form_errors.is_empty() {
            ui.with_scope("error", |ui| {
                for (idx, err) in self.form_errors.iter().enumerate() {
                    let key = format!("form_{idx}");
                    let loc = LocalizedText::new(err.message_id.clone(), err.message.as_str());
                    ui.ax_live_status(&key, loc, LiveRegion::Polite);
                }
            });
        }

        // Render all field widgets under `<panel_id>/<command_id>/<seg1>/<seg2>...`.
        let cmd_scope = self.spec.command.as_str();
        let mut aux = FormAuxControls::default();

        ui.with_scope(cmd_scope, |ui| {
            self.render_node_fields(ui, &self.spec.root, &self.values, &[], "", &mut aux);
        });
        if !self.shown.folded.is_empty() {
            self.render_more(ui, &mut aux);
        }

        // Render auxiliary unit selectors under `<panel_id>/unit/<command_id>/<path...>` (non-`@` top scope).
        if !aux.units.is_empty() {
            ui.with_scope("unit", |ui| {
                ui.with_scope(cmd_scope, |ui| {
                    let mut seen_units: BTreeSet<Vec<String>> = BTreeSet::new();
                    for (segs, qkind, cur_unit, allowed) in &aux.units {
                        if !seen_units.insert(sanitized_clamped_segs(segs)) {
                            continue;
                        }
                        let unit_label = if let Ok(mid) = MessageId::parse(MSG_FORM_UNIT_LABEL) {
                            ui.message(&mid, &Args::new().with_text("kind", qkind))
                        } else {
                            LocalizedText::new(self.spec.command_title_id.clone(), qkind.as_str())
                        };
                        let allowed_desc = allowed.join(", ");
                        with_nested_scopes(ui, segs, |ui, leaf| {
                            ui.ax_combobox_described(
                                leaf,
                                unit_label,
                                cur_unit,
                                false,
                                false,
                                false,
                                Some(&allowed_desc),
                                None,
                                None,
                            );
                        });
                    }
                });
            });
        }

        // What is wrong with a value that is not in a parameter.
        self.render_errors(ui, &aux.errors);

        // Render selection pick, union variant, map key label & repeatable array controls under `<panel_id>/ctrl/...`.
        if !aux.picks.is_empty()
            || !aux.adds.is_empty()
            || !aux.removes.is_empty()
            || !aux.variants.is_empty()
            || !aux.map_keys.is_empty()
        {
            ui.with_scope("ctrl", |ui| {
                if !aux.picks.is_empty() {
                    if let Ok(pick_msg) = MessageId::parse(MSG_FORM_PICK_SELECTION) {
                        ui.with_scope("pick", |ui| {
                            ui.with_scope(cmd_scope, |ui| {
                                let mut seen_picks: BTreeSet<Vec<String>> = BTreeSet::new();
                                for segs in &aux.picks {
                                    if !seen_picks.insert(sanitized_clamped_segs(segs)) {
                                        continue;
                                    }
                                    with_nested_scopes(ui, segs, |ui, leaf| {
                                        ui.ax_action(leaf, pick_msg.clone(), self.spec.command.clone(), "pick");
                                    });
                                }
                            });
                        });
                    }
                }
                if !aux.variants.is_empty() {
                    ui.with_scope("variant", |ui| {
                        ui.with_scope(cmd_scope, |ui| {
                            let mut seen_variants: BTreeSet<Vec<String>> = BTreeSet::new();
                            for (v_idx, v) in aux.variants.iter().enumerate() {
                                let mut full = v.segs.clone();
                                if !seen_variants.insert(sanitized_clamped_segs(&full)) {
                                    full.push(format!("nested_{v_idx}"));
                                    if !seen_variants.insert(sanitized_clamped_segs(&full)) {
                                        continue;
                                    }
                                }
                                let variant_lbl = if let Ok(mid) = MessageId::parse(MSG_FORM_VARIANT_LABEL) {
                                    ui.message(&mid, &Args::empty())
                                } else {
                                    LocalizedText::new(v.label_id.clone(), v.active_label.as_str())
                                };
                                with_nested_scopes(ui, &full, |ui, leaf| {
                                    ui.ax_combobox_described(
                                        leaf,
                                        variant_lbl,
                                        &v.active_label,
                                        false,
                                        v.required,
                                        v.read_only,
                                        v.error_msg.as_deref(),
                                        None,
                                        Some(v.label_id.clone()),
                                    );
                                });
                            }
                        });
                    });
                }
                if !aux.map_keys.is_empty() {
                    if let Ok(kmid) = MessageId::parse(MSG_FORM_KEY_LABEL) {
                        ui.with_scope("map_key", |ui| {
                            ui.with_scope(cmd_scope, |ui| {
                                let mut seen_map_keys: BTreeSet<Vec<String>> = BTreeSet::new();
                                for (segs, idx) in &aux.map_keys {
                                    let mut full = segs.clone();
                                    full.push(idx.to_string());
                                    if !seen_map_keys.insert(sanitized_clamped_segs(&full)) {
                                        continue;
                                    }
                                    let k_lbl = ui.message(&kmid, &Args::empty());
                                    with_nested_scopes(ui, &full, |ui, leaf| {
                                        ui.text(leaf, k_lbl, UiStyleToken::TextPrimary, UiStyleToken::SurfaceRaised);
                                    });
                                }
                            });
                        });
                    }
                }
                if !aux.adds.is_empty() {
                    if let Ok(add_msg) = MessageId::parse(MSG_FORM_ADD_ITEM) {
                        ui.with_scope("add", |ui| {
                            ui.with_scope(cmd_scope, |ui| {
                                let mut seen_adds: BTreeSet<Vec<String>> = BTreeSet::new();
                                for segs in &aux.adds {
                                    if !seen_adds.insert(sanitized_clamped_segs(segs)) {
                                        continue;
                                    }
                                    with_nested_scopes(ui, segs, |ui, leaf| {
                                        ui.ax_action(leaf, add_msg.clone(), self.spec.command.clone(), "add");
                                    });
                                }
                            });
                        });
                    }
                }
                if !aux.removes.is_empty() {
                    if let Ok(rm_msg) = MessageId::parse(MSG_FORM_REMOVE_ITEM) {
                        ui.with_scope("remove", |ui| {
                            ui.with_scope(cmd_scope, |ui| {
                                let mut seen_removes: BTreeSet<Vec<String>> = BTreeSet::new();
                                for (segs, idx) in &aux.removes {
                                    let mut full = segs.clone();
                                    full.push(idx.to_string());
                                    if !seen_removes.insert(sanitized_clamped_segs(&full)) {
                                        continue;
                                    }
                                    with_nested_scopes(ui, &full, |ui, leaf| {
                                        ui.ax_action(leaf, rm_msg.clone(), self.spec.command.clone(), "remove");
                                    });
                                }
                            });
                        });
                    }
                }
            });
        }

        // Render Submit & Cancel actions under `<panel_id>/action/...`.
        ui.with_scope("action", |ui| {
            if let Ok(submit_msg) = MessageId::parse(MSG_FORM_SUBMIT) {
                if self.can_submit() {
                    ui.ax_action("submit", submit_msg, self.spec.command.clone(), "ready");
                } else {
                    ui.ax_action_disabled("submit", submit_msg, self.spec.command.clone(), "invalid");
                }
            }
            if let Ok(cancel_msg) = MessageId::parse(MSG_FORM_CANCEL) {
                ui.ax_action("cancel", cancel_msg, self.spec.command.clone(), "cancel");
            }
        });

        // Below the buttons, which stay where they are when it changes.
        ui.with_scope("ctrl", |ui| {
            if !self.form_errors.is_empty() || !self.field_errors.is_empty() {
                let count = self.form_errors.len().saturating_add(self.field_errors.len());
                if let Ok(msg_id) = MessageId::parse(MSG_FORM_STATUS_INVALID) {
                    let count_i64 = i64::try_from(count).unwrap_or(i64::MAX);
                    let loc = ui.message(&msg_id, &Args::new().with_ui_number("count", UiNumber::Count(count_i64)));
                    ui.ax_live_status("status", loc, LiveRegion::Polite);
                }
            } else if self.can_submit() {
                if let Some(caution) = &self.shown.help.caution {
                    if let Ok(msg_id) = MessageId::parse(MSG_FORM_STATUS_CAUTION) {
                        let said = ui.message(&msg_id, &Args::new().with_text("caution", caution.as_str()));
                        ui.ax_live_status("status", said, LiveRegion::Polite);
                    }
                } else if let Ok(msg_id) = MessageId::parse(MSG_FORM_STATUS_READY) {
                    ui.ax_live_status("status", msg_id, LiveRegion::Polite);
                }
            }
        });
    }

    /// The optional parameters behind their control, and all of them when it is open.
    fn render_more<'s>(&'s self, ui: &mut PanelUi, aux: &mut FormAuxControls<'s>) {
        let open = self.shows_more();
        let id = if open { MSG_FORM_LESS } else { MSG_FORM_MORE };
        if let Ok(id) = MessageId::parse(id) {
            let count = i64::try_from(self.shown.folded.len()).unwrap_or(i64::MAX);
            let label = ui.message(&id, &Args::new().with_ui_number("count", UiNumber::Count(count)));
            let state = if open { "expanded" } else { "collapsed" };
            ui.with_scope("ctrl", |ui| ui.ax_action("more", label, self.spec.command.clone(), state));
        }
        let (true, FieldKind::Object { fields, .. }, FieldValue::Object(map)) =
            (open, &self.spec.root.kind, &self.values)
        else {
            return;
        };
        ui.with_scope(self.spec.command.as_str(), |ui| {
            for (child, scope) in fields.iter().zip(object_child_render_scopes(fields)) {
                if let (true, Some(value)) = (self.shown.folded.contains(&child.name), map.get(&child.name)) {
                    self.render_parameter(ui, child, value, scope, aux);
                }
            }
        });
    }

    /// A parameter with everything that belongs to it directly below: its values while they are listed,
    /// what it is for, and what is wrong with it.
    fn render_parameter<'s>(
        &'s self,
        ui: &mut PanelUi,
        spec: &FormFieldSpec,
        value: &FieldValue,
        scope: String,
        aux: &mut FormAuxControls<'s>,
    ) {
        let (path, segs) = (spec.name.as_str(), [scope]);
        self.render_node_fields(ui, spec, value, &segs, path, aux);
        let command = self.spec.command.as_str();
        ui.at_top(|ui| {
            if let Some((segs, path)) = aux.choosing.take().zip(self.shown.choosing.as_deref()) {
                let (all, chosen) = (self.choices(path), self.chosen(path));
                let clear = self.can_clear(path);
                let of = self.spec.field_at(path).unwrap_or(spec);
                let name = resolve_label_or_fallback(ui, &of.label_id, &of.fallback_label);
                ui.with_scope("ctrl", |ui| {
                    ui.with_scope("choose", |ui| {
                        ui.with_scope(command, |ui| render_choices(ui, name, &segs, &all, chosen, clear))
                    });
                });
            }
            let used = self.shown.help.defaults.get(path).and_then(|used| {
                let id = MessageId::parse(MSG_FORM_DEFAULT).ok()?;
                Some(ui.message(&id, &Args::new().with_text("value", used)).as_str().to_string())
            });
            // What must be chosen by name needs no word about IDs.
            let chosen = spec.required && self.shown.help.choices.contains_key(path);
            let purpose = spec.description.as_deref().filter(|_| !chosen && !self.shown.folded.is_empty());
            let purpose = self.shown.help.hints.get(path).map(String::as_str).or(purpose);
            if let Some(hint) = combine_descriptions(purpose, used.as_deref()) {
                let hint = LocalizedText::new(spec.label_id.clone(), hint.as_str());
                ui.with_scope("hint", |ui| {
                    ui.with_scope(command, |ui| {
                        with_nested_scopes(ui, &segs, |ui, leaf| {
                            ui.text(leaf, hint, UiStyleToken::TextSecondary, UiStyleToken::SurfaceRaised);
                        });
                    });
                });
            }
            let wrong = std::mem::take(&mut aux.errors);
            self.render_errors(ui, &wrong);
        });
    }

    /// What is wrong, each with the name of its field, as `<panel_id>/error/<command_id>/<path...>`.
    /// A field in a wrapper has one line only.
    fn render_errors(&self, ui: &mut PanelUi, wrong: &[(Vec<String>, &FormValidationError)]) {
        if wrong.is_empty() {
            return;
        }
        ui.with_scope("error", |ui| {
            ui.with_scope(self.spec.command.as_str(), |ui| {
                let mut seen: BTreeSet<Vec<String>> = BTreeSet::new();
                for (segs, err) in wrong {
                    if !seen.insert(sanitized_clamped_segs(segs)) {
                        continue;
                    }
                    let name = self.spec.field_at(&err.path);
                    let name = name.map(|f| resolve_label_or_fallback(ui, &f.label_id, &f.fallback_label));
                    let missing = err.kind == FormValidationKind::Required;
                    let id = MessageId::parse(if missing { MSG_FORM_MISSING } else { MSG_FORM_WRONG });
                    let said = match (name, id) {
                        (Some(name), Ok(id)) => {
                            let args = Args::new().with_text("field", name.as_str());
                            ui.message(&id, &args.with_text("problem", err.message.as_str()))
                        }
                        _ => LocalizedText::new(err.message_id.clone(), err.message.as_str()),
                    };
                    with_nested_scopes(ui, segs, |ui, leaf| ui.ax_live_status(leaf, said, LiveRegion::Polite));
                }
            });
        });
    }

    fn render_node_fields<'s>(
        &'s self,
        ui: &mut PanelUi,
        spec: &FormFieldSpec,
        value: &FieldValue,
        segs: &[String],
        err_path: &str,
        aux: &mut FormAuxControls<'s>,
    ) {
        let field_err = if err_path.is_empty() { None } else { self.field_errors.get(err_path) };
        let will_recurse_same_scope = matches!(
            (&spec.kind, value),
            (FieldKind::Nullable { .. }, FieldValue::Nullable { explicit_null: false, .. })
        ) || matches!(
            (&spec.kind, value),
            (FieldKind::Union { variants, .. }, FieldValue::Union { active, .. }) if variants.get(*active).is_some()
        );
        if let Some(err) = field_err {
            if !segs.is_empty() && !will_recurse_same_scope {
                aux.errors.push((segs.to_vec(), err));
            }
        }

        // Top-level root object (or root union) renders its children directly under `<panel>/<cmd>/<prop>`!
        if segs.is_empty() {
            match (&spec.kind, value) {
                (FieldKind::Object { fields, .. }, FieldValue::Object(map)) => {
                    let child_scopes = object_child_render_scopes(fields);
                    let (first, others): (Vec<_>, Vec<_>) = fields
                        .iter()
                        .zip(child_scopes)
                        .filter(|(child, _)| !self.shown.folded.contains(&child.name))
                        .partition(|(child, _)| self.shown.help.choices.contains_key(&child.name));
                    // What a command is for comes before how it does it.
                    let mut all: Vec<_> = first.into_iter().chain(others).collect();
                    let order = &self.shown.help.order;
                    all.sort_by_key(|(child, _)| order.iter().position(|n| *n == child.name).unwrap_or(order.len()));
                    for (child, scope) in all {
                        if let Some(cv) = map.get(&child.name) {
                            self.render_parameter(ui, child, cv, scope, aux);
                        }
                    }
                    return;
                }
                (FieldKind::Union { variants, .. }, FieldValue::Union { active, value: inner_val }) => {
                    let active_label = variants.get(*active).map(|v| v.label.as_str()).unwrap_or("");
                    aux.variants.push(AuxVariantSelector {
                        segs: vec!["root".to_string()],
                        active_label: active_label.to_string(),
                        required: spec.required,
                        read_only: spec.read_only,
                        label_id: spec.label_id.clone(),
                        error_msg: field_err.map(|e| e.message.clone()),
                    });
                    if let Some(variant) = variants.get(*active) {
                        self.render_node_fields(ui, &variant.field, inner_val, segs, err_path, aux);
                    }
                    return;
                }
                _ => {}
            }
        }

        let Some(leaf_key) = segs.last() else {
            return;
        };
        let label = resolve_label_or_fallback(ui, &spec.label_id, &spec.fallback_label);
        let err_reason = field_err.and_then(|e| e.reason_code.clone());
        let choosing = self.shown.choosing.as_deref() == Some(err_path);
        if choosing {
            aux.choosing = Some(segs.to_vec());
        }

        if let Some(all) = self.shown.help.choices.get(err_path) {
            // What is not among them is shown as it is.
            let known = self.chosen(err_path).and_then(|at| all.get(at)).map(|c| c.label.clone());
            let shown = known.unwrap_or_else(|| match value {
                FieldValue::Text(t) => t.clone(),
                FieldValue::EntityRef { id, .. } => id.clone().unwrap_or_default(),
                _ => String::new(),
            });
            let desc = combine_descriptions(spec.description.as_deref(), field_err.map(|e| e.message.as_str()));
            let (required, read_only) = (spec.required, spec.read_only);
            let id = Some(spec.label_id.clone());
            ui.ax_combobox_described(leaf_key, label, &shown, choosing, required, read_only, desc.as_deref(), None, id);
            return;
        }

        match (&spec.kind, value) {
            (FieldKind::Nullable { inner }, FieldValue::Nullable { explicit_null, inner: iv }) => {
                if *explicit_null {
                    let toggle_lbl = if let Ok(mid) = MessageId::parse(MSG_FORM_NULL_TOGGLE) {
                        ui.message(&mid, &Args::empty())
                    } else {
                        label
                    };
                    ui.ax_checkbox_described(
                        leaf_key,
                        toggle_lbl,
                        CheckedState::False,
                        spec.required,
                        spec.read_only,
                        field_err.map(|e| e.message.as_str()),
                        None,
                        Some(spec.label_id.clone()),
                    );
                } else {
                    self.render_node_fields(ui, inner, iv, segs, err_path, aux);
                }
            }
            (FieldKind::Quantity { quantity_kind, si_unit, allowed_units, .. }, FieldValue::Decimal { text, unit }) => {
                let display_text = self.display_numeric_text(ui, err_path, text);
                let unit_hint = format_unit_hint(ui, unit, si_unit);
                let combined_desc =
                    combine_descriptions(Some(unit_hint.as_str()), field_err.map(|e| e.message.as_str()));
                ui.ax_text_field_described(
                    leaf_key,
                    label,
                    display_text.as_ref(),
                    spec.secret,
                    spec.read_only,
                    spec.required,
                    combined_desc.as_deref(),
                    err_reason,
                    Some(spec.label_id.clone()),
                );
                // A plain number has nothing to choose.
                if allowed_units.len() > 1 || unit != "1" {
                    aux.units.push((segs.to_vec(), quantity_kind.clone(), unit.clone(), allowed_units.clone()));
                }
            }
            (FieldKind::Number { .. }, FieldValue::Number(text))
            | (FieldKind::Integer { .. }, FieldValue::Integer(text)) => {
                let display_text = self.display_numeric_text(ui, err_path, text);
                let desc = combine_descriptions(spec.description.as_deref(), field_err.map(|e| e.message.as_str()));
                ui.ax_text_field_described(
                    leaf_key,
                    label,
                    display_text.as_ref(),
                    spec.secret,
                    spec.read_only,
                    spec.required,
                    desc.as_deref(),
                    err_reason,
                    Some(spec.label_id.clone()),
                );
            }
            (FieldKind::Text { .. }, FieldValue::Text(text))
            | (FieldKind::FileHandle { .. }, FieldValue::FileHandle(text))
            | (FieldKind::JsonValue, FieldValue::JsonText(text)) => {
                let desc = combine_descriptions(spec.description.as_deref(), field_err.map(|e| e.message.as_str()));
                ui.ax_text_field_described(
                    leaf_key,
                    label,
                    text,
                    spec.secret,
                    spec.read_only,
                    spec.required,
                    desc.as_deref(),
                    err_reason,
                    Some(spec.label_id.clone()),
                );
            }
            (FieldKind::Const { value: cv }, _) => {
                let display = format_cvalue_choice_label(cv);
                let ro_hint = MessageId::parse(MSG_FORM_READONLY_BADGE)
                    .ok()
                    .map(|mid| ui.message(&mid, &Args::empty()).as_str().to_string());
                ui.ax_text_field_described(
                    leaf_key,
                    label,
                    &display,
                    false,
                    true,
                    spec.required,
                    ro_hint.as_deref(),
                    None,
                    Some(spec.label_id.clone()),
                );
            }
            (FieldKind::Boolean, FieldValue::Bool(opt_b)) => {
                let state = match opt_b {
                    Some(true) => CheckedState::True,
                    Some(false) => CheckedState::False,
                    None => CheckedState::Mixed,
                };
                ui.ax_checkbox_described(
                    leaf_key,
                    label,
                    state,
                    spec.required,
                    spec.read_only,
                    field_err.map(|e| e.message.as_str()),
                    None,
                    Some(spec.label_id.clone()),
                );
            }
            (FieldKind::Enum { labels, .. }, FieldValue::Enum(opt_idx)) => {
                let val_str = opt_idx.and_then(|i| labels.get(i)).map(String::as_str).unwrap_or("");
                ui.ax_combobox_described(
                    leaf_key,
                    label,
                    val_str,
                    choosing,
                    spec.required,
                    spec.read_only,
                    field_err.map(|e| e.message.as_str()),
                    None,
                    Some(spec.label_id.clone()),
                );
            }
            (FieldKind::EntityRef { .. }, FieldValue::EntityRef { id, .. }) => {
                let val_str = id.as_deref().unwrap_or("");
                ui.ax_combobox_described(
                    leaf_key,
                    label,
                    val_str,
                    false,
                    spec.required,
                    spec.read_only,
                    field_err.map(|e| e.message.as_str()),
                    None,
                    Some(spec.label_id.clone()),
                );
                aux.picks.push(segs.to_vec());
            }
            (FieldKind::EntityRefList { .. }, FieldValue::EntityRefList(items)) => {
                let summary: Vec<&str> = items.iter().map(|(id, _)| id.as_str()).collect();
                let joined = summary.join(", ");
                ui.ax_combobox_described(
                    leaf_key,
                    label,
                    &joined,
                    false,
                    spec.required,
                    spec.read_only,
                    field_err.map(|e| e.message.as_str()),
                    None,
                    Some(spec.label_id.clone()),
                );
                aux.picks.push(segs.to_vec());
            }
            (FieldKind::Object { fields, .. }, FieldValue::Object(map)) => {
                let child_scopes = object_child_render_scopes(fields);
                ui.ax_group(leaf_key, label, "fieldset", |ui| {
                    ui.with_scope(leaf_key, |ui| {
                        for (child, scope) in fields.iter().zip(child_scopes) {
                            if let Some(cv) = map.get(&child.name) {
                                let mut child_segs = segs.to_vec();
                                child_segs.push(scope);
                                let child_err = join_path(err_path, &child.name);
                                self.render_node_fields(ui, child, cv, &child_segs, &child_err, aux);
                            }
                        }
                    });
                });
            }
            (FieldKind::Array { item_spec, prefix_items, .. }, FieldValue::Array(items)) => {
                let state = format!("items={}", items.len());
                ui.ax_group(leaf_key, label, &state, |ui| {
                    ui.with_scope(leaf_key, |ui| {
                        for (idx, item_val) in items.iter().enumerate() {
                            let Some(elem_spec) = prefix_items.get(idx).or(item_spec.as_deref()) else {
                                continue;
                            };
                            let idx_s = idx.to_string();
                            let mut item_segs = segs.to_vec();
                            item_segs.push(idx_s.clone());
                            let item_err = join_path(err_path, &idx_s);
                            let item_label = if let Ok(mid) = MessageId::parse(MSG_FORM_ITEM_LABEL) {
                                let n = i64::try_from(idx.saturating_add(1)).unwrap_or(i64::MAX);
                                ui.message(&mid, &Args::new().with_ui_number("index", UiNumber::Count(n)))
                            } else {
                                LocalizedText::new(spec.label_id.clone(), spec.fallback_label.as_str())
                            };
                            if matches!(&elem_spec.kind, FieldKind::Object { .. }) {
                                if let Some(err) = self.field_errors.get(&item_err) {
                                    aux.errors.push((item_segs.clone(), err));
                                }
                                ui.ax_group(&idx_s, item_label, "item", |ui| {
                                    ui.with_scope(&idx_s, |ui| {
                                        if let (FieldKind::Object { fields, .. }, FieldValue::Object(map)) =
                                            (&elem_spec.kind, item_val)
                                        {
                                            let child_scopes = object_child_render_scopes(fields);
                                            for (child, scope) in fields.iter().zip(child_scopes) {
                                                if let Some(cv) = map.get(&child.name) {
                                                    let mut child_segs = item_segs.clone();
                                                    child_segs.push(scope);
                                                    let child_err = join_path(&item_err, &child.name);
                                                    self.render_node_fields(
                                                        ui,
                                                        child,
                                                        cv,
                                                        &child_segs,
                                                        &child_err,
                                                        aux,
                                                    );
                                                }
                                            }
                                        }
                                    });
                                });
                            } else {
                                self.render_node_fields(ui, elem_spec, item_val, &item_segs, &item_err, aux);
                            }
                            if item_spec.is_some() {
                                aux.removes.push((segs.to_vec(), idx));
                            }
                        }
                    });
                });
                if item_spec.is_some() {
                    aux.adds.push(segs.to_vec());
                }
            }
            (FieldKind::Map { value_spec, .. }, FieldValue::Map(entries)) => {
                let state = format!("entries={}", entries.len());
                ui.ax_group(leaf_key, label, &state, |ui| {
                    ui.with_scope(leaf_key, |ui| {
                        for (idx, (k, v)) in entries.iter().enumerate() {
                            aux.map_keys.push((segs.to_vec(), idx));
                            let entry_scope = map_entry_scope(idx, k);
                            let mut entry_segs = segs.to_vec();
                            entry_segs.push(entry_scope);
                            let entry_err = join_path(err_path, k);
                            self.render_node_fields(ui, value_spec, v, &entry_segs, &entry_err, aux);
                        }
                    });
                });
            }
            (FieldKind::Union { variants, .. }, FieldValue::Union { active, value: inner_val }) => {
                let active_label = variants.get(*active).map(|v| v.label.as_str()).unwrap_or("");
                aux.variants.push(AuxVariantSelector {
                    segs: segs.to_vec(),
                    active_label: active_label.to_string(),
                    required: spec.required,
                    read_only: spec.read_only,
                    label_id: spec.label_id.clone(),
                    error_msg: field_err.map(|e| e.message.clone()),
                });
                if let Some(variant) = variants.get(*active) {
                    // Render the active union variant directly at `segs` (NO synthetic `"value"`
                    // segment!) so `AxTree` widget IDs match `<panel_id>/<command id>/<path>` 1:1
                    // and inline validation errors on union leaves or nested object children show cleanly.
                    self.render_node_fields(ui, &variant.field, inner_val, segs, err_path, aux);
                }
            }
            (FieldKind::Null, _) => {
                ui.text(leaf_key, label, UiStyleToken::TextPrimary, UiStyleToken::SurfaceRaised);
            }
            (FieldKind::Unsupported { .. }, _) => {
                ui.ax_live_status(leaf_key, label, LiveRegion::Polite);
            }
            _ => {}
        }
    }

    fn display_numeric_text<'a>(&self, ui: &PanelUi, err_path: &str, text: &'a str) -> std::borrow::Cow<'a, str> {
        if !text.is_empty() && self.canonical_default_paths.contains(err_path) {
            let rules = LocaleRules::for_language(ui.ui_text().locale());
            if let Some(formatted) = render_canonical_numeric_for_display(&rules, text) {
                return std::borrow::Cow::Owned(formatted);
            }
        }
        std::borrow::Cow::Borrowed(text)
    }

    /// Creates a registerable [`PanelDecl`] (`viz.palette.form`) backed by a shared [`CommandForm`]
    /// without altering [`crate::dock::DockHost::register_demo_panels`].
    pub fn panel_decl(form: Arc<Mutex<CommandForm>>) -> Result<PanelDecl, DockError> {
        Self::panel_decl_with_id(PanelId::parse(PALETTE_FORM_PANEL_ID)?, MessageId::parse(MSG_FORM_TITLE)?, form)
    }

    /// Creates a registerable [`PanelDecl`] under any valid [`PanelId`] (enabling seamless reuse in
    /// both Command Palette forms and `VIZ.SHELL.TREE.INSPECT` property editors).
    pub fn panel_decl_with_id(
        panel_id: PanelId,
        title: MessageId,
        form: Arc<Mutex<CommandForm>>,
    ) -> Result<PanelDecl, DockError> {
        Ok(PanelDecl {
            id: panel_id,
            owning_crate: "fid-shell".to_string(),
            title,
            default_area: DockArea::Right,
            is_viewport: false,
            redact_in_capture: false,
            render: Box::new(move |ui| {
                let guard = form.lock().unwrap_or_else(PoisonError::into_inner);
                guard.render_ui(ui);
            }),
        })
    }
}

// ------------------------------------------------------------------ Internal Helpers

struct AuxVariantSelector {
    segs: Vec<String>,
    active_label: String,
    required: bool,
    read_only: bool,
    label_id: MessageId,
    error_msg: Option<String>,
}

#[derive(Default)]
struct FormAuxControls<'s> {
    /// Where the field is whose values are listed.
    choosing: Option<Vec<String>>,
    units: Vec<(Vec<String>, String, String, Vec<String>)>,
    errors: Vec<(Vec<String>, &'s FormValidationError)>,
    picks: Vec<Vec<String>>,
    adds: Vec<Vec<String>>,
    removes: Vec<(Vec<String>, usize)>,
    map_keys: Vec<(Vec<String>, usize)>,
    variants: Vec<AuxVariantSelector>,
}

fn sanitize_widget_segment(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':' | '@') { c } else { '_' })
        .take(MAX_KEY_SEGMENT_BYTES)
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        "node".to_string()
    } else {
        cleaned
    }
}

fn sanitized_clamped_segs(segs: &[String]) -> Vec<String> {
    segs.iter().take(MAX_RENDER_PATH_SEGMENTS).map(|s| sanitize_widget_segment(s)).collect()
}

/// Generates a collision-proof, index-disambiguated `WidgetId` scope segment for a `Map` entry so
/// empty `""`, `"0"`, `"a/b"`, `"a_b"`, `"."`, `".."`, `"node"`, or long keys NEVER collide.
fn map_entry_scope(idx: usize, key: &str) -> String {
    let prefix = format!("e{idx}");
    if key.is_empty() {
        return prefix;
    }
    let max_suffix = MAX_KEY_SEGMENT_BYTES.saturating_sub(prefix.len() + 1);
    let suffix: String = key
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':' | '@') { c } else { '_' })
        .take(max_suffix)
        .collect();
    if suffix.is_empty() {
        prefix
    } else {
        format!("{prefix}_{suffix}")
    }
}

/// Computes collision-proof widget scope segments for an `Object`'s sibling properties.
///
/// When all sibling property names already sanitize uniquely under `PanelUi::sanitize_key`,
/// every property preserves its exact `<panel>/<cmd>/<prop>` segment untouched (`REQ-005`).
/// When two or more siblings collide after sanitization (e.g. `"a/b"` and `"a_b"`, or `"."`
/// and `".."`), unique siblings and the first colliding sibling keep their exact sanitized name
/// while subsequent colliding siblings receive a deterministic, unused `_k<n>` suffix bounded
/// to `MAX_KEY_SEGMENT_BYTES`.
fn object_child_render_scopes(fields: &[FormFieldSpec]) -> Vec<String> {
    let bases: Vec<String> = fields.iter().map(|f| sanitize_widget_segment(&f.name)).collect();
    let mut reserved: BTreeSet<String> = BTreeSet::new();
    let mut any_collision = false;
    for b in &bases {
        if !reserved.insert(b.clone()) {
            any_collision = true;
        }
    }
    if !any_collision {
        return bases;
    }
    let mut seen_first: BTreeSet<String> = BTreeSet::new();
    let mut out = Vec::with_capacity(fields.len());
    for (idx, base) in bases.into_iter().enumerate() {
        if seen_first.insert(base.clone()) {
            out.push(base);
            continue;
        }
        let mut nonce = idx;
        loop {
            let suffix = format!("_k{nonce}");
            let max_prefix = MAX_KEY_SEGMENT_BYTES.saturating_sub(suffix.len());
            let prefix: String = base.chars().take(max_prefix).collect();
            let candidate = sanitize_widget_segment(&format!("{prefix}{suffix}"));
            if reserved.insert(candidate.clone()) {
                out.push(candidate);
                break;
            }
            nonce = nonce.saturating_add(1);
        }
    }
    out
}

fn collect_canonical_default_paths(spec: &FormFieldSpec, value: &FieldValue, path: &str, out: &mut BTreeSet<String>) {
    match (&spec.kind, value) {
        (FieldKind::Quantity { .. }, FieldValue::Decimal { text, .. })
        | (FieldKind::Number { .. }, FieldValue::Number(text))
        | (FieldKind::Integer { .. }, FieldValue::Integer(text)) => {
            if !path.is_empty() && !text.is_empty() {
                out.insert(path.to_string());
            }
        }
        (FieldKind::Object { fields, .. }, FieldValue::Object(map)) => {
            for child in fields {
                if let Some(cv) = map.get(&child.name) {
                    let child_path = join_path(path, &child.name);
                    collect_canonical_default_paths(child, cv, &child_path, out);
                }
            }
        }
        (FieldKind::Array { item_spec, prefix_items, .. }, FieldValue::Array(items)) => {
            for (idx, iv) in items.iter().enumerate() {
                if let Some(es) = prefix_items.get(idx).or(item_spec.as_deref()) {
                    let item_path = join_path(path, &idx.to_string());
                    collect_canonical_default_paths(es, iv, &item_path, out);
                }
            }
        }
        (FieldKind::Nullable { inner }, FieldValue::Nullable { inner: iv, .. }) => {
            collect_canonical_default_paths(inner, iv, path, out);
        }
        (FieldKind::Union { variants, .. }, FieldValue::Union { active, value: iv }) => {
            if let Some(v) = variants.get(*active) {
                collect_canonical_default_paths(&v.field, iv, path, out);
            }
        }
        _ => {}
    }
}

fn remove_path_subtree(set: &mut BTreeSet<String>, path: &str) {
    let prefix = format!("{path}/");
    set.retain(|p| p != path && !p.starts_with(&prefix));
}

fn shift_paths_after_array_remove(set: &mut BTreeSet<String>, array_path: &str, removed_idx: usize) {
    let prefix = if array_path.is_empty() { String::new() } else { format!("{array_path}/") };
    let old: Vec<String> = std::mem::take(set).into_iter().collect();
    for entry in old {
        if let Some(rest) = entry.strip_prefix(&prefix) {
            let (idx_tok, tail) = match rest.split_once('/') {
                Some((i, t)) => (i, Some(t)),
                None => (rest, None),
            };
            if let Ok(idx) = idx_tok.parse::<usize>() {
                match idx.cmp(&removed_idx) {
                    Ordering::Equal => continue,
                    Ordering::Greater => {
                        let new_idx = idx.saturating_sub(1);
                        let shifted = match tail {
                            Some(t) => format!("{prefix}{new_idx}/{t}"),
                            None => format!("{prefix}{new_idx}"),
                        };
                        set.insert(shifted);
                        continue;
                    }
                    Ordering::Less => {}
                }
            }
        }
        set.insert(entry);
    }
}

fn lookup_value<'a>(root: &'a FieldValue, path: &str) -> Option<&'a FieldValue> {
    if path.is_empty() {
        return Some(root);
    }
    let mut cur = root;
    for seg in path.split('/') {
        cur = step_value(cur, seg)?;
    }
    Some(cur)
}

fn step_value<'a>(val: &'a FieldValue, seg: &str) -> Option<&'a FieldValue> {
    match val {
        FieldValue::Object(m) => m.get(seg),
        FieldValue::Array(a) => seg.parse::<usize>().ok().and_then(|i| a.get(i)),
        FieldValue::Map(entries) => entries.iter().find(|(k, _)| k == seg).map(|(_, v)| v),
        FieldValue::Nullable { inner, .. } => step_value(inner, seg),
        FieldValue::Union { value, .. } => step_value(value, seg),
        _ => None,
    }
}

fn lookup_value_mut<'a>(root: &'a mut FieldValue, path: &str) -> Option<&'a mut FieldValue> {
    if path.is_empty() {
        return Some(root);
    }
    let mut cur = root;
    for seg in path.split('/') {
        cur = step_value_mut(cur, seg)?;
    }
    Some(cur)
}

fn step_value_mut<'a>(val: &'a mut FieldValue, seg: &str) -> Option<&'a mut FieldValue> {
    match val {
        FieldValue::Object(m) => m.get_mut(seg),
        FieldValue::Array(a) => seg.parse::<usize>().ok().and_then(|i| a.get_mut(i)),
        FieldValue::Map(entries) => entries.iter_mut().find(|(k, _)| k == seg).map(|(_, v)| v),
        FieldValue::Nullable { inner, .. } => step_value_mut(inner, seg),
        FieldValue::Union { value, .. } => step_value_mut(value, seg),
        _ => None,
    }
}

fn unwrap_nullable_mut(val: &mut FieldValue) -> &mut FieldValue {
    let mut cur = val;
    while let FieldValue::Nullable { explicit_null, inner } = cur {
        *explicit_null = false;
        cur = inner.as_mut();
    }
    cur
}

fn unwrap_nullable_and_union_mut(val: &mut FieldValue) -> &mut FieldValue {
    let mut cur = val;
    loop {
        match cur {
            FieldValue::Nullable { explicit_null, inner } => {
                *explicit_null = false;
                cur = inner.as_mut();
            }
            FieldValue::Union { value, .. } => {
                cur = value.as_mut();
            }
            _ => return cur,
        }
    }
}

fn unwrap_nullable_and_union(val: &FieldValue) -> &FieldValue {
    let mut cur = val;
    loop {
        match cur {
            FieldValue::Nullable { inner, .. } => cur = inner.as_ref(),
            FieldValue::Union { value, .. } => cur = value.as_ref(),
            _ => return cur,
        }
    }
}

fn render_canonical_numeric_for_display(rules: &LocaleRules, text: &str) -> Option<String> {
    if let Ok(formatted) = rules.render_canonical(text) {
        return Some(formatted);
    }
    if parse_canonical_decimal(text).is_err() {
        return None;
    }
    if let Some(unsigned) = text.strip_prefix('+') {
        if let Ok(formatted) = rules.render_canonical(unsigned) {
            return Some(format!("+{formatted}"));
        }
    }
    let exp_pos = text.find(['e', 'E'])?;
    let (mantissa, exp_part) = text.split_at(exp_pos);
    let (sign_prefix, unsigned_mantissa) = if let Some(rest) = mantissa.strip_prefix('-') {
        (rules.minus(), rest)
    } else if let Some(rest) = mantissa.strip_prefix('+') {
        ("+", rest)
    } else {
        ("", mantissa)
    };
    let mut out = String::with_capacity(sign_prefix.len() + unsigned_mantissa.len() + exp_part.len() + 4);
    out.push_str(sign_prefix);
    match unsigned_mantissa.split_once('.') {
        Some((int_part, frac_part)) => {
            out.push_str(int_part);
            out.push(rules.decimal());
            out.push_str(frac_part);
        }
        None => out.push_str(unsigned_mantissa),
    }
    out.push_str(exp_part);
    Some(out)
}

fn unwrap_nullable_spec(spec: &FormFieldSpec) -> &FormFieldSpec {
    let mut cur = spec;
    while let FieldKind::Nullable { inner } = &cur.kind {
        cur = inner.as_ref();
    }
    cur
}

fn unwrap_active_spec<'a>(mut spec: &'a FormFieldSpec, mut val: &'a FieldValue) -> &'a FormFieldSpec {
    loop {
        match (&spec.kind, val) {
            (FieldKind::Nullable { inner }, FieldValue::Nullable { inner: iv, .. }) => {
                spec = inner.as_ref();
                val = iv.as_ref();
            }
            (FieldKind::Union { variants, .. }, FieldValue::Union { active, value }) => {
                let Some(v) = variants.get(*active) else {
                    break;
                };
                spec = &v.field;
                val = value.as_ref();
            }
            (FieldKind::Nullable { inner }, _) => {
                spec = inner.as_ref();
            }
            _ => break,
        }
    }
    spec
}

fn is_schema_annotation_keyword(k: &str) -> bool {
    matches!(
        k,
        "$schema"
            | "$id"
            | "$comment"
            | "$anchor"
            | "$dynamicAnchor"
            | "$vocabulary"
            | "$defs"
            | "title"
            | "description"
            | "default"
            | "examples"
            | "deprecated"
            | "readOnly"
            | "writeOnly"
            | "contentEncoding"
            | "contentMediaType"
            | "contentSchema"
            | "x-unit"
            | "x-ui"
            | "x-untrusted"
            | "x-standards-ref"
            | "path_like"
            | "x-extensions"
            | "value_of_record"
    )
}

fn cvalue_canon_eq(a: &CValue, b: &CValue) -> bool {
    match (to_canonical_bytes(a), to_canonical_bytes(b)) {
        (Ok(ba), Ok(bb)) => ba == bb,
        _ => a == b,
    }
}

/// Evaluates simple `if` object schemas (`required`, `properties.*.const`, `properties.*.enum`).
///
/// Returns:
/// - `Some(true)` when all modeled assertions hold and no unmodeled assertion keywords are present;
/// - `Some(false)` when any modeled assertion definitively fails;
/// - `None` when the `if` schema uses unmodeled keywords (deferring to `fid-bus` / live
///   [`FormPreconditionEvaluator`] rather than falsely rejecting locally).
fn simple_if_matches(if_schema: &CValue, obj: &BTreeMap<String, CValue>) -> Option<bool> {
    match if_schema {
        CValue::Bool(b) => return Some(*b),
        CValue::Obj(_) => {}
        _ => return None,
    }
    let CValue::Obj(if_obj) = if_schema else {
        return None;
    };
    let mut has_unmodeled = false;

    for (k, v) in if_obj {
        if is_schema_annotation_keyword(k) {
            continue;
        }
        match k.as_str() {
            "type" => match v {
                CValue::Str(t) if t == "object" => {}
                CValue::Arr(ts) if ts.iter().any(|x| x.as_str_opt() == Some("object")) => {}
                _ => return Some(false),
            },
            "required" => {
                let CValue::Arr(reqs) = v else {
                    has_unmodeled = true;
                    continue;
                };
                for r in reqs {
                    let Some(name) = r.as_str_opt() else {
                        has_unmodeled = true;
                        continue;
                    };
                    if !obj.contains_key(name) {
                        return Some(false);
                    }
                }
            }
            "properties" => {
                let CValue::Obj(props) = v else {
                    has_unmodeled = true;
                    continue;
                };
                for (prop_name, sub) in props {
                    let Some(val) = obj.get(prop_name) else {
                        // Per JSON Schema 2020-12, `properties` only applies to present members.
                        continue;
                    };
                    match sub {
                        CValue::Bool(true) => {}
                        CValue::Bool(false) => return Some(false),
                        CValue::Obj(so) => {
                            if so.contains_key("x-quantity") {
                                return None;
                            }
                            for (sk, sv) in so {
                                if is_schema_annotation_keyword(sk) {
                                    continue;
                                }
                                match sk.as_str() {
                                    "const" => {
                                        if !cvalue_canon_eq(val, sv) {
                                            return Some(false);
                                        }
                                    }
                                    "enum" => {
                                        let CValue::Arr(opts) = sv else {
                                            has_unmodeled = true;
                                            continue;
                                        };
                                        if !opts.iter().any(|o| cvalue_canon_eq(val, o)) {
                                            return Some(false);
                                        }
                                    }
                                    _ => {
                                        has_unmodeled = true;
                                    }
                                }
                            }
                        }
                        _ => has_unmodeled = true,
                    }
                }
            }
            _ => {
                has_unmodeled = true;
            }
        }
    }

    if has_unmodeled {
        None
    } else {
        Some(true)
    }
}

fn resolve_label_or_fallback(ui: &PanelUi, id: &MessageId, fallback: &str) -> LocalizedText {
    let rendered = ui.ui_text().message(id, &Args::empty());
    let missing_sentinel = format!("[{}]", id.as_str());
    let text = if rendered.as_ref() == missing_sentinel.as_str() {
        sanitize_untrusted_text(fallback)
    } else {
        sanitize_untrusted_text(rendered.as_ref())
    };
    LocalizedText::new(id.clone(), text.as_str())
}

fn format_unit_hint(ui: &PanelUi, unit: &str, si_unit: &str) -> String {
    if unit != si_unit && !si_unit.is_empty() {
        if let Ok(mid) = MessageId::parse(MSG_FORM_SI_UNIT_HINT) {
            return ui
                .message(&mid, &Args::new().with_text("unit", unit).with_text("si", si_unit))
                .as_str()
                .to_string();
        }
    }
    if let Ok(mid) = MessageId::parse(MSG_FORM_UNIT_ONLY_HINT) {
        return ui.message(&mid, &Args::new().with_text("unit", unit)).as_str().to_string();
    }
    sanitize_untrusted_text(unit)
}

fn combine_descriptions(a: Option<&str>, b: Option<&str>) -> Option<String> {
    match (a.filter(|s| !s.trim().is_empty()), b.filter(|s| !s.trim().is_empty())) {
        (Some(x), Some(y)) => Some(format!("{x} — {y}")),
        (Some(x), None) => Some(x.to_string()),
        (None, Some(y)) => Some(y.to_string()),
        (None, None) => None,
    }
}

/// The values of a parameter to choose from, one row each.
fn render_choices(
    ui: &mut PanelUi,
    name: LocalizedText,
    segs: &[String],
    all: &[FormChoice],
    chosen: Option<usize>,
    clear: bool,
) {
    let count = |n: usize| u32::try_from(n).ok();
    with_nested_scopes(ui, segs, |ui, leaf| {
        ui.ax_list(leaf, name, "choices", |ui| {
            ui.with_scope(leaf, |ui| {
                if all.is_empty() {
                    if let Ok(none) = MessageId::parse(MSG_FORM_NO_CHOICE) {
                        ui.text("none", none, UiStyleToken::TextSecondary, UiStyleToken::SurfaceRaised);
                    }
                }
                if let (true, Ok(none)) = (clear, MessageId::parse(MSG_FORM_CLEAR)) {
                    let none = ui.message(&none, &Args::empty());
                    ui.ax_list_item_described("clear", none, None, true, Some(false), None, None, None, "choice");
                }
                for (at, choice) in all.iter().enumerate() {
                    let position = Some(crate::AxPositionMeta {
                        position_in_set: count(at + 1),
                        size_of_set: count(all.len()),
                        ..crate::AxPositionMeta::default()
                    });
                    let label = crate::UntrustedText::from_content(&choice.label);
                    let picked = Some(chosen == Some(at));
                    ui.ax_list_item_described(
                        &at.to_string(),
                        label,
                        None,
                        true,
                        picked,
                        None,
                        None,
                        position,
                        "choice",
                    );
                }
            });
        });
    });
}

fn with_nested_scopes(ui: &mut PanelUi, segs: &[String], emit: impl FnOnce(&mut PanelUi, &str)) {
    let clamped_len = segs.len().min(MAX_RENDER_PATH_SEGMENTS);
    if clamped_len == 0 {
        return;
    }
    let parents = &segs[..clamped_len - 1];
    let leaf = &segs[clamped_len - 1];
    for p in parents {
        ui.push_scope(p);
    }
    emit(ui, leaf);
    for _ in parents {
        ui.pop_scope();
    }
}

fn resolve_precondition_text(message_key: &str, ui_text: &dyn UiText) -> String {
    if let Some(id) = crate::palette::search::normalize_precondition_message_id(message_key) {
        let rendered = ui_text.message(&id, &Args::empty());
        let missing = format!("[{}]", id.as_str());
        if rendered.as_ref() != missing.as_str() {
            return sanitize_untrusted_text(rendered.as_ref());
        }
    }
    sanitize_untrusted_text(message_key)
}

fn make_precondition_error(message_key: String, resolved_reason: String, ui_text: &dyn UiText) -> FormValidationError {
    let reason_code = ReasonCode::parse(&message_key).ok();
    let msg_id = MessageId::parse(MSG_ERR_PRECOND)
        .unwrap_or_else(|_| MessageId::parse(MSG_FORM_TITLE).unwrap_or_else(|_| fallback_message_id()));
    let message =
        sanitize_untrusted_text(ui_text.message(&msg_id, &Args::new().with_text("reason", &resolved_reason)).as_ref());
    FormValidationError {
        path: String::new(),
        kind: FormValidationKind::Precondition { message_key, detail: Some(resolved_reason) },
        message_id: msg_id,
        message,
        reason_code,
    }
}

fn make_validation_error(path: &str, kind: FormValidationKind, ui_text: &dyn UiText) -> FormValidationError {
    let (raw_id, args, reason_code): (&str, Args, Option<ReasonCode>) = match &kind {
        FormValidationKind::Required => (MSG_ERR_REQUIRED, Args::empty(), ReasonCode::parse("form.required").ok()),
        FormValidationKind::UnitKindMismatch { quantity_kind, unit, allowed_units } => (
            MSG_ERR_UNIT_MISMATCH,
            Args::new()
                .with_text("unit", unit)
                .with_text("kind", quantity_kind)
                .with_text("allowed", allowed_units.join(", ")),
            ReasonCode::parse("form.unit_mismatch").ok(),
        ),
        FormValidationKind::AmbiguousNumber => {
            (MSG_ERR_AMBIGUOUS_NUM, Args::empty(), ReasonCode::parse("locale.ambiguous_number").ok())
        }
        FormValidationKind::InvalidDecimal => {
            (MSG_ERR_INVALID_DEC, Args::empty(), ReasonCode::parse("form.invalid_decimal").ok())
        }
        FormValidationKind::DecimalOutOfRange => {
            (MSG_ERR_DEC_RANGE, Args::empty(), ReasonCode::parse("form.decimal_range").ok())
        }
        FormValidationKind::InvalidInteger => {
            (MSG_ERR_INVALID_INT, Args::empty(), ReasonCode::parse("form.invalid_integer").ok())
        }
        FormValidationKind::OutOfBounds => {
            (MSG_ERR_BOUNDS, Args::empty(), ReasonCode::parse("form.out_of_bounds").ok())
        }
        FormValidationKind::InvalidEnum => (MSG_ERR_ENUM, Args::empty(), ReasonCode::parse("form.invalid_enum").ok()),
        FormValidationKind::StringLength => (MSG_ERR_LEN, Args::empty(), ReasonCode::parse("form.string_length").ok()),
        FormValidationKind::InvalidFormat { format } => {
            (MSG_ERR_FORMAT, Args::new().with_text("format", format), ReasonCode::parse("form.invalid_format").ok())
        }
        FormValidationKind::BadEntityRef { expected_kind } => (
            MSG_ERR_ENTITY_REF,
            Args::new().with_text("kind", expected_kind),
            ReasonCode::parse("form.bad_entity_ref").ok(),
        ),
        FormValidationKind::BadFileEnding { allowed } => (
            MSG_ERR_FILE_ENDING,
            Args::new().with_text("allowed", allowed.as_str()),
            ReasonCode::parse("form.bad_file_ending").ok(),
        ),
        FormValidationKind::BadFileHandle => {
            (MSG_ERR_FILE_HANDLE, Args::empty(), ReasonCode::parse("form.bad_file_handle").ok())
        }
        FormValidationKind::InvalidJson => (MSG_ERR_JSON, Args::empty(), ReasonCode::parse("form.invalid_json").ok()),
        FormValidationKind::Precondition { message_key, detail } => (
            MSG_ERR_PRECOND,
            Args::new().with_text("reason", detail.as_deref().unwrap_or(message_key.as_str())),
            ReasonCode::parse(message_key).ok(),
        ),
        FormValidationKind::BusRejected { code, detail } => (
            MSG_ERR_BUS,
            Args::new().with_text("code", code).with_text("detail", detail),
            ReasonCode::parse("form.bus_rejected").ok(),
        ),
        FormValidationKind::UnsupportedConstruct { construct } => (
            MSG_ERR_UNSUPPORTED,
            Args::new().with_text("construct", construct),
            ReasonCode::parse("form.unsupported").ok(),
        ),
    };
    let msg_id = MessageId::parse(raw_id).unwrap_or_else(|_| fallback_message_id());
    let message = sanitize_untrusted_text(ui_text.message(&msg_id, &args).as_ref());
    FormValidationError { path: path.to_string(), kind, message_id: msg_id, message, reason_code }
}

fn fallback_message_id() -> MessageId {
    MessageId::fallback_form_error()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{CatalogSet, CatalogUiText, LanguageTag, LocaleRules, ScriptFontTable};
    use fid_types::{Digest, SideEffect};

    fn sample_numeric_form() -> Result<CommandForm, Box<dyn std::error::Error>> {
        let schema = CValue::Obj(BTreeMap::from([
            ("type".to_string(), CValue::Str("object".to_string())),
            (
                "properties".to_string(),
                CValue::Obj(BTreeMap::from([
                    (
                        "q_len".to_string(),
                        CValue::Obj(BTreeMap::from([
                            ("type".to_string(), CValue::Str("number".to_string())),
                            ("x-quantity".to_string(), CValue::Str("length".to_string())),
                            ("x-unit".to_string(), CValue::Str("mm".to_string())),
                        ])),
                    ),
                    (
                        "q_arr".to_string(),
                        CValue::Obj(BTreeMap::from([
                            ("type".to_string(), CValue::Str("array".to_string())),
                            (
                                "items".to_string(),
                                CValue::Obj(BTreeMap::from([
                                    ("type".to_string(), CValue::Str("number".to_string())),
                                    ("x-quantity".to_string(), CValue::Str("length".to_string())),
                                    ("x-unit".to_string(), CValue::Str("mm".to_string())),
                                ])),
                            ),
                        ])),
                    ),
                    (
                        "nullable_txt".to_string(),
                        CValue::Obj(BTreeMap::from([(
                            "type".to_string(),
                            CValue::Arr(vec![CValue::Str("string".to_string()), CValue::Str("null".to_string())]),
                        )])),
                    ),
                ])),
            ),
        ]));
        let def = PaletteCommandDef {
            command: CommandId::parse("decide.num_unit@1")?,
            namespace: "decide".to_string(),
            title_id: MessageId::parse("form.submit")?,
            fallback_title: "Num Unit".to_string(),
            description: "Numeric canonical unit test".to_string(),
            class: SideEffect::W1,
            human_only: false,
            undo: "journal".to_string(),
            exposure: vec!["gui".to_string()],
            lifecycle_state: "active".to_string(),
            replaced_by: None,
            preconditions: Vec::new(),
            params_schema: schema,
            required_params: Vec::new(),
            requires_form: false,
            synonyms: Vec::new(),
            aliases: Vec::new(),
            definition_digest: Digest::from_bytes([0x41; 32]),
        };
        Ok(CommandForm::from_command_def(&def, QuantityCatalog::geo_frame())?)
    }

    #[test]
    fn set_canonical_numeric_text_rejects_non_numeric_and_preserves_array_shift_consistency(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let mut form = sample_numeric_form()?;
        form.set_nullable_explicit_null("nullable_txt", true)?;
        assert!(form.set_canonical_numeric_text("nullable_txt", "12.5").is_err());
        assert!(matches!(form.value_at("nullable_txt"), Some(FieldValue::Nullable { explicit_null: true, .. })));
        assert!(form.set_canonical_numeric_text("missing_field", "12.5").is_err());
        assert!(!form.canonical_default_paths.contains("nullable_txt"));

        // Populate 3 array elements: [0] canonical "0.005", [1] user-edited "12,5", [2] canonical "12.345".
        let i0 = form.add_array_item("q_arr")?;
        let i1 = form.add_array_item("q_arr")?;
        let i2 = form.add_array_item("q_arr")?;
        assert_eq!((i0, i1, i2), (0, 1, 2));
        form.set_canonical_numeric_text("q_arr/0", "0.005")?;
        form.set_text("q_arr/1", "12,5")?;
        form.set_canonical_numeric_text("q_arr/2", "12.345")?;
        assert!(form.canonical_default_paths.contains("q_arr/0"));
        assert!(!form.canonical_default_paths.contains("q_arr/1"));
        assert!(form.canonical_default_paths.contains("q_arr/2"));

        // Removing index 0 must shift canonical index 2 -> 1 while keeping shifted user index 0 non-canonical.
        form.remove_array_item("q_arr", 0)?;
        assert!(!form.canonical_default_paths.contains("q_arr/0"));
        assert!(form.canonical_default_paths.contains("q_arr/1"));
        assert!(!form.canonical_default_paths.contains("q_arr/2"));

        // Under German locale (`de`), index 0 parses user comma "12,5" -> "12.5" and index 1 preserves canonical "12.345".
        let de_tag = LanguageTag::parse("de")?;
        let ui_de = CatalogUiText::new(Arc::new(CatalogSet::bundled_english()), de_tag, ScriptFontTable::bundled());

        let payload = form.validate(&ui_de, None, None).map_err(|e| format!("validate failed: {e:?}"))?;
        let CValue::Obj(obj) = payload else {
            return Err("expected object payload".into());
        };
        let Some(CValue::Arr(arr)) = obj.get("q_arr") else {
            return Err("expected q_arr array".into());
        };
        assert_eq!(arr.len(), 2);
        let expected_0 = CValue::Obj(BTreeMap::from([
            ("unit".to_string(), CValue::Str("mm".to_string())),
            ("value".to_string(), CValue::Str("12.5".to_string())),
        ]));
        let expected_1 = CValue::Obj(BTreeMap::from([
            ("unit".to_string(), CValue::Str("mm".to_string())),
            ("value".to_string(), CValue::Str("12.345".to_string())),
        ]));
        assert_eq!(arr[0], expected_0);
        assert_eq!(arr[1], expected_1);

        // User edit via public `set_text` clears canonical flag so German typing parses under German rules.
        form.set_canonical_numeric_text("q_len", "0.005")?;
        assert!(form.canonical_default_paths.contains("q_len"));
        form.set_text("q_len", "0,005")?;
        assert!(!form.canonical_default_paths.contains("q_len"));
        let payload2 = form.validate(&ui_de, None, None).map_err(|e| format!("validate2 failed: {e:?}"))?;
        let CValue::Obj(obj2) = payload2 else {
            return Err("expected object payload".into());
        };
        assert_eq!(
            obj2.get("q_len"),
            Some(&CValue::Obj(BTreeMap::from([
                ("unit".to_string(), CValue::Str("mm".to_string())),
                ("value".to_string(), CValue::Str("0.005".to_string())),
            ])))
        );
        Ok(())
    }

    #[test]
    fn render_canonical_numeric_for_display_round_trips_scientific_and_signed_across_locales(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let samples = [
            "0",
            "0.005",
            "1.000",
            "12.345",
            "-12.345",
            "+12.345",
            "1234.5",
            "1e-5",
            "1e-7",
            "-1.5e-7",
            "+2.5e+4",
            "1.7976931348623157e+308",
        ];
        for lang in ["en", "de", "ja", "qps-ploc"] {
            let tag = LanguageTag::parse(lang)?;
            let rules = LocaleRules::for_language(&tag);
            for canonical in samples {
                let rendered = render_canonical_numeric_for_display(&rules, canonical)
                    .ok_or_else(|| format!("render failed for {lang}:{canonical}"))?;
                let parsed = rules.parse_decimal(&rendered)?;
                assert_eq!(parsed, canonical, "round-trip mismatch for {lang}:{canonical} via {rendered}");
            }
        }
        let de_rules = LocaleRules::for_language(&LanguageTag::parse("de")?);
        assert_eq!(render_canonical_numeric_for_display(&de_rules, "0.005").as_deref(), Some("0,005"));
        assert_eq!(render_canonical_numeric_for_display(&de_rules, "12.345").as_deref(), Some("12,345"));
        assert_eq!(
            render_canonical_numeric_for_display(&de_rules, "1.7976931348623157e+308").as_deref(),
            Some("1,7976931348623157e+308")
        );
        Ok(())
    }
}
