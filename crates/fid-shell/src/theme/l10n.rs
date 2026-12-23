//! Shell UI text localization hook (`UiText`), locale-formatted UI-only numbers (`LocaleRules`),
//! verbatim kernel values of record (`KernelFormattedValue`), C6-sanitized untrusted content
//! (`UntrustedText`), and per-language script font fallback chains (`ScriptFontTable`)
//! (`VIZ.SHELL.THEME.L10N`, `REQ-001`..`REQ-005`).
//!
//! # Architecture & Isolation
//!
//! - `fid-shell` has **zero** code edge to `I18N.CATALOG` or `I18N.SCRIPT` (`NODE.md` Design):
//!   apps wire any catalog lookup service through [`UiText`], and script font fallback chains are
//!   loaded from bounded JSON artifacts (`fid-i18n-script-fonts@1`).
//! - Values of record ([`KernelFormattedValue`]) come exclusively from [`fid_num::fmt::Reported`]
//!   or validated canonical kernel strings and are displayed **verbatim** (`REQ-002`, `AC-2`),
//!   while UI-only numbers ([`UiNumber`]) are formatted via [`LocaleRules`].
//! - Zero literal colors (`Rgb8 {`, `Rgba {`, `#rrggbb`) and zero `Duration::from_*` calls appear
//!   anywhere in production code (`tests/theme_no_literal_styles.rs`).

use crate::error::L10nError;
use crate::panel::{sanitize_untrusted_text, MessageId};
use fid_canon::CValue;
use fid_num::fmt::Reported;
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, File};
use std::io::Read as _;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

/// Pinned locale data release identifier matching `crates/fid-report/src/bind/gen.rs`.
pub const DEFAULT_LOCALE_RELEASE: &str = "i18n-locale@1";
/// Localization catalog JSON format identifier (`I18N.CATALOG` consumer contract).
pub const CATALOG_FORMAT_ID: &str = "fid-i18n-catalog@1";
/// Per-language font fallback chain JSON format identifier (`I18N.SCRIPT` consumer contract).
pub const SCRIPT_FONTS_FORMAT_ID: &str = "fid-i18n-script-fonts@1";
/// Registered `CORE.STO.SET` setting key for active shell UI language (`REQ-004`).
pub const LANGUAGE_SETTING_KEY: &str = "viz.shell.language";
/// Diagnostic code recorded when a requested message ID is missing in the active locale (`AC-4`).
pub const DIAG_MISSING_MESSAGE: &str = "locale.missing_message";
/// Diagnostic code recorded when script font lookup falls back to bundled Latin defaults.
pub const DIAG_SCRIPT_FONTS_FALLBACK: &str = "locale.script_fonts_fallback";

/// Maximum catalog JSON byte size (`4 MiB`).
pub const MAX_CATALOG_BYTES: usize = 4 * 1024 * 1024;
/// Maximum JSON nesting depth for catalogs and script-font tables.
pub const MAX_CATALOG_DEPTH: usize = 16;
/// Maximum message entries permitted in a single catalog file.
pub const MAX_MESSAGES: usize = 32_768;
/// Maximum script-fonts JSON byte size (`512 KiB`).
pub const MAX_SCRIPT_FONTS_BYTES: usize = 512 * 1024;
/// Maximum retained localization diagnostics per [`CatalogUiText`] instance.
pub const MAX_DIAGNOSTICS: usize = 4_096;
/// Maximum locale ID / release ID byte length (matches `fid-report::fmt::locale`).
pub const MAX_LOCALE_ID_BYTES: usize = 64;
/// Maximum Unicode scalar values permitted in a locale minus sign.
pub const MAX_MINUS_CHARS: usize = 4;
/// Maximum byte length of a validated BCP 47 language tag (`viz.shell.language` schema).
pub const MAX_LANGUAGE_TAG_BYTES: usize = 35;
/// Minimum byte length of a validated BCP 47 language tag (`viz.shell.language` schema).
pub const MIN_LANGUAGE_TAG_BYTES: usize = 2;
/// Maximum byte length of a validated kernel value-of-record string.
pub const MAX_KERNEL_VALUE_BYTES: usize = 128;
/// Maximum byte length of a normalized canonical decimal literal (parity with `CORE.BUS.UNIT`).
pub const MAX_DECIMAL_LITERAL_BYTES: usize = 1024;
/// Maximum significant digits in a normalized canonical decimal literal (`CORE.BUS.UNIT` REQ-004).
pub const MAX_DECIMAL_SIG_DIGITS: usize = 64;
/// Smallest accepted decimal exponent (`CORE.BUS.UNIT` REQ-004).
pub const MIN_DECIMAL_EXPONENT: i64 = -400;
/// Largest accepted decimal exponent (`CORE.BUS.UNIT` REQ-004).
pub const MAX_DECIMAL_EXPONENT: i64 = 400;

// ------------------------------------------------------------------ TextDirection & LanguageTag

/// Inline script reading direction (`I18N.SCRIPT`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TextDirection {
    #[default]
    Ltr,
    Rtl,
}

impl TextDirection {
    /// Canonical lowercase wire string (`"ltr"` or `"rtl"`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ltr => "ltr",
            Self::Rtl => "rtl",
        }
    }

    /// Parses `"ltr"` or `"rtl"`.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "ltr" => Some(Self::Ltr),
            "rtl" => Some(Self::Rtl),
            _ => None,
        }
    }
}

impl fmt::Display for TextDirection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Validated, canonically cased BCP 47 language tag (`2..=35` ASCII bytes).
///
/// Canonical casing follows RFC 5646:
/// - primary language: lowercase (`en`, `de`, `ja`, `zh`, `ar`, `qps`)
/// - 4-letter script: Titlecase (`Hans`, `Hant`, `Latn`)
/// - 2-letter / 3-digit region: UPPERCASE (`US`, `DE`, `IN`, `JP`, `419`)
/// - variants and private-use subtags (`-x-...` / `x-...`): lowercase (`qps-ploc`, `en-x-pseudo`)
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LanguageTag(String);

impl LanguageTag {
    /// Default English tag string.
    pub const EN: &'static str = "en";
    /// Standard BCP 47 pseudo-locale tag string.
    pub const PSEUDO: &'static str = "qps-ploc";

    /// Constructs the canonical English (`"en"`) tag without fallible parsing.
    pub fn english() -> Self {
        Self(Self::EN.to_string())
    }

    /// Constructs the canonical pseudo-locale (`"qps-ploc"`) tag without fallible parsing.
    pub fn pseudo() -> Self {
        Self(Self::PSEUDO.to_string())
    }

    /// Strictly parses and canonicalizes a BCP 47 language tag.
    pub fn parse(raw: &str) -> Result<Self, L10nError> {
        if raw.len() < MIN_LANGUAGE_TAG_BYTES || raw.len() > MAX_LANGUAGE_TAG_BYTES || !raw.is_ascii() {
            return Err(L10nError::InvalidLocaleTag(format!(
                "language tag {raw:?} must be {MIN_LANGUAGE_TAG_BYTES}..={MAX_LANGUAGE_TAG_BYTES} ASCII bytes"
            )));
        }
        if raw.starts_with('-') || raw.ends_with('-') || raw.contains("--") {
            return Err(L10nError::InvalidLocaleTag(format!("language tag {raw:?} has empty subtag")));
        }

        let parts: Vec<&str> = raw.split('-').collect();
        let Some(&first) = parts.first() else {
            return Err(L10nError::InvalidLocaleTag("empty language tag".to_string()));
        };

        // RFC 5646 standalone private-use tag: `x-subtag(-subtag)*` (e.g. `x-pseudo`, `x-pseudo-rtl`).
        if first.eq_ignore_ascii_case("x") {
            if parts.len() < 2 {
                return Err(L10nError::InvalidLocaleTag(format!(
                    "private-use tag {raw:?} requires at least one subtag after 'x'"
                )));
            }
            let mut canonical = Vec::with_capacity(parts.len());
            canonical.push("x".to_string());
            for &sub in &parts[1..] {
                if !(1..=8).contains(&sub.len()) || !sub.bytes().all(|b| b.is_ascii_alphanumeric()) {
                    return Err(L10nError::InvalidLocaleTag(format!("invalid private-use subtag {sub:?} in {raw:?}")));
                }
                canonical.push(sub.to_ascii_lowercase());
            }
            return Ok(Self(canonical.join("-")));
        }

        // Primary language subtag: 2..=3 ASCII letters.
        if !(2..=3).contains(&first.len()) || !first.bytes().all(|b| b.is_ascii_alphabetic()) {
            return Err(L10nError::InvalidLocaleTag(format!(
                "primary language subtag {first:?} in {raw:?} must be 2..=3 ASCII letters"
            )));
        }
        let primary = first.to_ascii_lowercase();
        let mut canonical = Vec::with_capacity(parts.len());
        canonical.push(primary.clone());

        let mut idx = 1usize;
        // Optional script subtag: 4 ASCII letters -> Titlecase (excluding `qps-ploc` pseudo-locale tag).
        if let Some(&sub) = parts.get(idx) {
            let is_qps_ploc = primary == "qps" && sub.eq_ignore_ascii_case("ploc");
            if !is_qps_ploc && sub.len() == 4 && sub.bytes().all(|b| b.is_ascii_alphabetic()) {
                let mut chars = sub.chars();
                if let Some(c0) = chars.next() {
                    let mut title = String::with_capacity(4);
                    title.push(c0.to_ascii_uppercase());
                    for c in chars {
                        title.push(c.to_ascii_lowercase());
                    }
                    canonical.push(title);
                    idx += 1;
                }
            }
        }

        // Optional region subtag: 2 ASCII letters (UPPERCASE) or 3 ASCII digits.
        if let Some(&sub) = parts.get(idx) {
            let is_alpha2 = sub.len() == 2 && sub.bytes().all(|b| b.is_ascii_alphabetic());
            let is_digit3 = sub.len() == 3 && sub.bytes().all(|b| b.is_ascii_digit());
            if is_alpha2 || is_digit3 {
                canonical.push(sub.to_ascii_uppercase());
                idx += 1;
            }
        }

        // Optional variants and optional trailing `-x-...` private-use sequence.
        let mut seen_variants = std::collections::BTreeSet::new();
        while let Some(&sub) = parts.get(idx) {
            if sub.eq_ignore_ascii_case("x") {
                if idx + 1 >= parts.len() {
                    return Err(L10nError::InvalidLocaleTag(format!(
                        "private-use marker '-x' in {raw:?} requires at least one following subtag"
                    )));
                }
                canonical.push("x".to_string());
                for &priv_sub in &parts[idx + 1..] {
                    if !(1..=8).contains(&priv_sub.len()) || !priv_sub.bytes().all(|b| b.is_ascii_alphanumeric()) {
                        return Err(L10nError::InvalidLocaleTag(format!(
                            "invalid private-use subtag {priv_sub:?} in {raw:?}"
                        )));
                    }
                    canonical.push(priv_sub.to_ascii_lowercase());
                }
                idx = parts.len();
                break;
            }

            let lower = sub.to_ascii_lowercase();
            let is_rfc_variant = ((5..=8).contains(&sub.len()) && sub.bytes().all(|b| b.is_ascii_alphanumeric()))
                || (sub.len() == 4
                    && sub.as_bytes()[0].is_ascii_digit()
                    && sub.bytes().all(|b| b.is_ascii_alphanumeric()));
            // Standard pseudo-locale subtags (`qps-ploc`, `qps-plocm`).
            let is_qps_pseudo = primary == "qps" && matches!(lower.as_str(), "ploc" | "plocm");

            if !(is_rfc_variant || is_qps_pseudo) {
                return Err(L10nError::InvalidLocaleTag(format!("invalid BCP 47 subtag {sub:?} in {raw:?}")));
            }
            if !seen_variants.insert(lower.clone()) {
                return Err(L10nError::InvalidLocaleTag(format!("duplicate variant subtag {sub:?} in {raw:?}")));
            }
            canonical.push(lower);
            idx += 1;
        }

        if idx != parts.len() {
            return Err(L10nError::InvalidLocaleTag(format!("unexpected trailing subtags in {raw:?}")));
        }

        Ok(Self(canonical.join("-")))
    }

    /// Borrowed canonical BCP 47 tag string.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Primary language subtag (e.g. `"zh"` in `"zh-Hans-CN"`, `"qps"` in `"qps-ploc"`).
    pub fn primary_language(&self) -> &str {
        self.0.split('-').next().unwrap_or(self.0.as_str())
    }

    /// Optional 4-letter Titlecase script subtag (e.g. `Some("Hans")` in `"zh-Hans-CN"`).
    pub fn script(&self) -> Option<&str> {
        let mut it = self.0.split('-');
        let first = it.next()?;
        if first == "x" {
            return None;
        }
        let second = it.next()?;
        let bytes = second.as_bytes();
        if bytes.len() == 4 && bytes[0].is_ascii_uppercase() && bytes[1..].iter().all(u8::is_ascii_lowercase) {
            Some(second)
        } else {
            None
        }
    }

    /// Optional 2-letter or 3-digit region subtag (e.g. `Some("IN")` in `"en-IN"`).
    pub fn region(&self) -> Option<&str> {
        let parts: Vec<&str> = self.0.split('-').collect();
        if parts.first().copied() == Some("x") {
            return None;
        }
        let region_idx = if self.script().is_some() { 2 } else { 1 };
        let candidate = parts.get(region_idx).copied()?;
        let is_alpha2 = candidate.len() == 2 && candidate.bytes().all(|b| b.is_ascii_uppercase());
        let is_digit3 = candidate.len() == 3 && candidate.bytes().all(|b| b.is_ascii_digit());
        if is_alpha2 || is_digit3 {
            Some(candidate)
        } else {
            None
        }
    }

    /// Whether this tag identifies a pseudo-locale (`qps-ploc`, `qps-plocm`, `x-pseudo`,
    /// `x-pseudo-*`, `*-x-pseudo`, or `*-x-pseudo-*`).
    pub fn is_pseudo(&self) -> bool {
        self.0 == Self::PSEUDO
            || self.0 == "qps-plocm"
            || self.0 == "x-pseudo"
            || self.0.starts_with("x-pseudo-")
            || self.0.ends_with("-x-pseudo")
            || self.0.contains("-x-pseudo-")
    }

    /// Inline reading direction (`Rtl` for Arabic/Hebrew/Persian/Urdu/mirrored pseudo-locale).
    pub fn direction(&self) -> TextDirection {
        if self.0 == "qps-plocm" || self.0.ends_with("-rtl") {
            return TextDirection::Rtl;
        }
        match self.primary_language() {
            "ar" | "he" | "fa" | "ur" => TextDirection::Rtl,
            _ => TextDirection::Ltr,
        }
    }

    /// Deterministic fallback chain from most specific to primary language
    /// (e.g. `"zh-Hans-CN"` -> `["zh-Hans-CN", "zh-Hans", "zh"]`).
    pub fn parent_chain(&self) -> Vec<String> {
        if self.0.starts_with("x-") || self.0 == "qps-ploc" || self.0 == "qps-plocm" {
            return vec![self.0.clone()];
        }
        let parts: Vec<&str> = self.0.split('-').collect();
        let mut chain = Vec::with_capacity(parts.len());
        let mut len = parts.len();
        while len > 0 {
            // Never truncate to a lone trailing `-x` private-use marker.
            if parts[len - 1] != "x" {
                chain.push(parts[..len].join("-"));
            }
            len -= 1;
        }
        chain
    }
}

impl fmt::Display for LanguageTag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Active `viz.shell.language` setting (`REQ-VIZ.SHELL.THEME.L10N-004`).
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LanguageSetting {
    /// Resolve dynamically from the injected OS language preference.
    #[default]
    System,
    /// Explicit validated BCP 47 language tag (or `"qps-ploc"` via `"pseudo"` alias).
    Tag(LanguageTag),
}

impl LanguageSetting {
    /// Registered `CORE.STO.SET` setting key (`"viz.shell.language"`).
    pub const KEY: &'static str = LANGUAGE_SETTING_KEY;

    /// Parses `"system"`, alias `"pseudo"` (`qps-ploc`), or a valid BCP 47 [`LanguageTag`].
    pub fn parse(raw: &str) -> Result<Self, L10nError> {
        if raw == "system" {
            return Ok(Self::System);
        }
        if raw == "pseudo" {
            return Ok(Self::Tag(LanguageTag::pseudo()));
        }
        LanguageTag::parse(raw).map(Self::Tag)
    }

    /// Canonical wire string for `settings.set_value@1`.
    pub fn as_str(&self) -> &str {
        match self {
            Self::System => "system",
            Self::Tag(tag) => tag.as_str(),
        }
    }

    /// Wire-form [`CValue`] (`CValue::Str`).
    pub fn to_cvalue(&self) -> CValue {
        CValue::Str(self.as_str().to_string())
    }

    /// Parses a wire-form [`CValue`] returned by `settings.list_values@1`.
    pub fn from_cvalue(value: &CValue) -> Result<Self, L10nError> {
        let CValue::Str(raw) = value else {
            return Err(L10nError::SettingError(format!("setting {} value must be a JSON string", Self::KEY)));
        };
        Self::parse(raw).map_err(|e| L10nError::SettingError(e.to_string()))
    }

    /// Deterministically resolves this setting against an injected OS language tag (`D0`).
    pub fn resolve(&self, os_language: &LanguageTag) -> LanguageTag {
        match self {
            Self::System => os_language.clone(),
            Self::Tag(tag) => tag.clone(),
        }
    }
}

impl fmt::Display for LanguageSetting {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

// ------------------------------------------------------------------ LocaleRules & UiNumber

fn is_reserved_locale_char(c: char) -> bool {
    c.is_ascii_digit() || c == ':' || c.is_control()
}

fn locale_id_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= MAX_LOCALE_ID_BYTES && s.bytes().all(|b| b.is_ascii_graphic())
}

fn ascii_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn canonical_well_formed(int_part: &str, frac: Option<&str>, dms: bool) -> bool {
    if frac.is_some_and(|f| !ascii_digits(f)) {
        return false;
    }
    if dms {
        let mut parts = int_part.split(':');
        return matches!(
            (parts.next(), parts.next(), parts.next(), parts.next()),
            (Some(d), Some(m), Some(s), None)
                if ascii_digits(d) && m.len() == 2 && ascii_digits(m) && s.len() == 2 && ascii_digits(s)
        );
    }
    ascii_digits(int_part)
}

/// Pure, injective locale number presentation rules matching `I18N.LOCALE` release
/// `"i18n-locale@1"` (`crates/fid-report/src/fmt/locale.rs` parity).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocaleRules {
    id: String,
    release: String,
    decimal: char,
    group: Option<char>,
    primary: u8,
    secondary: u8,
    minus: String,
}

impl LocaleRules {
    /// Validates injectivity and builds [`LocaleRules`].
    pub fn new(
        id: &str,
        release: &str,
        decimal: char,
        group: Option<char>,
        primary: u8,
        secondary: u8,
        minus: &str,
    ) -> Result<Self, L10nError> {
        let bad = L10nError::InvalidLocaleRules;
        if !locale_id_ok(id) {
            return Err(bad("id"));
        }
        if !locale_id_ok(release) {
            return Err(bad("release"));
        }
        if is_reserved_locale_char(decimal) || decimal == '-' {
            return Err(bad("decimal"));
        }
        if let Some(g) = group {
            if is_reserved_locale_char(g) || g == '-' || g == decimal {
                return Err(bad("group"));
            }
        }
        if !(1..=9).contains(&primary) || !(1..=9).contains(&secondary) {
            return Err(bad("grouping"));
        }
        let minus_chars = minus.chars().count();
        if minus_chars == 0 || minus_chars > MAX_MINUS_CHARS {
            return Err(bad("minus"));
        }
        if minus.chars().any(|c| is_reserved_locale_char(c) || c == decimal || Some(c) == group || c.is_whitespace()) {
            return Err(bad("minus"));
        }
        Ok(Self {
            id: id.to_string(),
            release: release.to_string(),
            decimal,
            group,
            primary,
            secondary,
            minus: minus.to_string(),
        })
    }

    /// Resolves pinned `i18n-locale@1` UI number formatting rules for `tag`.
    ///
    /// Note (`CONSTITUTION C6`): Arabic (`ar`) uses ASCII `"-"` for `AxNode`/UI display strings so
    /// forbidden `U+061C` never enters accessible text; callers shaping RTL runs apply
    /// [`bidi_isolate_for_shaping`] strictly at the shaping boundary.
    pub fn for_language(tag: &LanguageTag) -> Self {
        for cand in tag.parent_chain() {
            let matched = match cand.as_str() {
                "en-IN" => Some((cand.as_str(), '.', Some(','), 3u8, 2u8, "-")),
                "de" => Some(("de", ',', Some('.'), 3, 3, "-")),
                "fr" => Some(("fr", ',', Some('\u{202f}'), 3, 3, "-")),
                "ar" => Some(("ar", '\u{066b}', Some('\u{066c}'), 3, 3, "-")),
                "en" | "ja" | "zh" | "zh-Hans" | "zh-Hant" | "ko" | "qps-ploc" | "qps-plocm" => {
                    Some((cand.as_str(), '.', Some(','), 3, 3, "-"))
                }
                _ => None,
            };
            if let Some((id, decimal, group, primary, secondary, minus)) = matched {
                return Self {
                    id: id.to_string(),
                    release: DEFAULT_LOCALE_RELEASE.to_string(),
                    decimal,
                    group,
                    primary,
                    secondary,
                    minus: minus.to_string(),
                };
            }
        }
        Self {
            id: LanguageTag::EN.to_string(),
            release: DEFAULT_LOCALE_RELEASE.to_string(),
            decimal: '.',
            group: Some(','),
            primary: 3,
            secondary: 3,
            minus: "-".to_string(),
        }
    }

    /// Locale ID of these rules.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Pinned locale release ID (`"i18n-locale@1"`).
    pub fn release(&self) -> &str {
        &self.release
    }

    /// Decimal separator character.
    pub const fn decimal(&self) -> char {
        self.decimal
    }

    /// Optional integer grouping separator character.
    pub const fn group(&self) -> Option<char> {
        self.group
    }

    /// Minus sign prefix string.
    pub fn minus(&self) -> &str {
        &self.minus
    }

    /// Renders a canonical ASCII decimal or DMS string using these rules without re-rounding or
    /// dropping digits (exact parity with `fid-report::fmt::locale::LocaleRules::render`).
    pub fn render_canonical(&self, canonical: &str) -> Result<String, L10nError> {
        let (neg, body) = match canonical.strip_prefix('-') {
            Some(b) => (true, b),
            None => (false, canonical),
        };
        let (int_part, frac) = match body.split_once('.') {
            Some((i, f)) => (i, Some(f)),
            None => (body, None),
        };
        let dms = int_part.contains(':');
        if !canonical_well_formed(int_part, frac, dms) {
            return Err(L10nError::NotCanonical(format!("{canonical:?} is not a canonical numeric string")));
        }
        let mut out = String::with_capacity(canonical.len() + canonical.len() / 2 + self.minus.len());
        if neg {
            out.push_str(&self.minus);
        }
        match (self.group, dms) {
            (Some(g), false) => self.push_grouped(&mut out, int_part, g),
            _ => out.push_str(int_part),
        }
        if let Some(f) = frac {
            out.push(self.decimal);
            out.push_str(f);
        }
        Ok(out)
    }

    /// Parses a locale-formatted decimal string into a canonical locale-invariant ASCII decimal
    /// string matching `CORE.BUS.UNIT` with **zero** binary floating-point conversion
    /// (`REQ-VIZ.SHELL.PALETTE.FORMS-002`, `REQ-004`, `I18N.LOCALE` `REQ-002`/`005`/`006`).
    ///
    /// Guarantees:
    /// - Full-width digits/signs/decimal/comma/exponent (`U+FF10..=U+FF19`, `U+FF0B`, `U+FF0D`,
    ///   `U+FF0E`, `U+FF0C`, `U+FF25`, `U+FF45`) and Unicode minus (`U+2212`) normalize to ASCII.
    /// - Exact round-trip bijection for every [`Self::render_canonical`] output across all locales, for
    ///   canonical input without redundant leading zeros (a grouped leading zero is rejected).
    /// - Preserves every written digit including trailing zeros (`"12,3450"` in `de` -> `"12.3450"`).
    /// - Rejects ambiguous/foreign separators or malformed grouping with
    ///   [`L10nError::AmbiguousNumber`] (`"locale.ambiguous_number"`) — never guesses.
    /// - Enforces `CORE.BUS.UNIT` byte (`<= 1024`), significant-digit (`<= 64`), and exponent
    ///   (`-400..=400`) bounds.
    pub fn parse_decimal(&self, raw: &str) -> Result<String, L10nError> {
        if raw.is_empty() {
            return Err(L10nError::InvalidNumber("empty decimal input".to_string()));
        }
        // Bound input bytes before walking UTF-8 (a valid grouped Unicode string is well under 4x).
        if raw.len() > MAX_DECIMAL_LITERAL_BYTES.saturating_mul(4) {
            return Err(L10nError::NumberOutOfRange(format!(
                "numeric input exceeds {} byte bound",
                MAX_DECIMAL_LITERAL_BYTES
            )));
        }

        // Check locale-specific multi-character/non-ASCII minus prefix before character folding.
        let (explicit_locale_minus, after_locale_minus) = if !self.minus.is_empty() && self.minus != "-" {
            match raw.strip_prefix(self.minus.as_str()) {
                Some(rest) => (true, rest),
                None => (false, raw),
            }
        } else {
            (false, raw)
        };

        // Normalize full-width digits/signs/decimal/comma/exponent and Unicode minus to ASCII.
        // Narrow NBSP (`U+202F`) and NBSP (`U+00A0`) are grouping separators in locales like `fr`,
        // so let mantissa scanning classify them as `AmbiguousNumber` (`REQ-I18N.LOCALE-005`) while
        // exponent scanning still rejects them as `InvalidNumber`.
        let mut normalized = String::with_capacity(after_locale_minus.len());
        for ch in after_locale_minus.chars() {
            let mapped = normalize_locale_numeric_char(ch);
            if mapped.is_whitespace() && Some(mapped) != self.group && !matches!(mapped, '\u{202f}' | '\u{00a0}') {
                return Err(L10nError::InvalidNumber("whitespace is not allowed in decimal input".to_string()));
            }
            normalized.push(mapped);
        }

        let (sign, rest) = if explicit_locale_minus {
            (Some('-'), normalized.as_str())
        } else if let Some(r) = normalized.strip_prefix('-') {
            (Some('-'), r)
        } else if let Some(r) = normalized.strip_prefix('+') {
            (Some('+'), r)
        } else {
            (None, normalized.as_str())
        };

        if rest.is_empty() {
            return Err(L10nError::InvalidNumber("sign without digits".to_string()));
        }

        // Optional scientific exponent (`e` / `E`).
        let mut exp_split: Option<(&str, char, &str)> = None;
        for (idx, ch) in rest.char_indices() {
            if ch == 'e' || ch == 'E' {
                if exp_split.is_some() {
                    return Err(L10nError::InvalidNumber("multiple exponent markers".to_string()));
                }
                exp_split = Some((&rest[..idx], ch, &rest[idx + ch.len_utf8()..]));
            }
        }

        let (mantissa, exp_opt) = match exp_split {
            Some((m, marker, e)) => (m, Some((marker, e))),
            None => (rest, None),
        };

        // Parse and validate exponent if present.
        let mut written_exp: i64 = 0;
        let mut exp_canonical: Option<(char, Option<char>, &str)> = None;
        if let Some((marker, raw_exp)) = exp_opt {
            let (exp_sign, exp_digits) = if let Some(d) = raw_exp.strip_prefix('-') {
                (Some('-'), d)
            } else if let Some(d) = raw_exp.strip_prefix('+') {
                (Some('+'), d)
            } else {
                (None, raw_exp)
            };
            if exp_digits.is_empty() || !exp_digits.bytes().all(|b| b.is_ascii_digit()) {
                return Err(L10nError::InvalidNumber("invalid exponent digits".to_string()));
            }
            let mut v: i64 = 0;
            for b in exp_digits.bytes() {
                v = (v.saturating_mul(10).saturating_add(i64::from(b - b'0'))).min(1_000_000_000);
            }
            written_exp = if exp_sign == Some('-') { -v } else { v };
            exp_canonical = Some((marker, exp_sign, exp_digits));
        }

        // Reject any foreign separator or unexpected character in mantissa before splitting.
        let mut decimal_count = 0usize;
        let mut group_count = 0usize;
        for ch in mantissa.chars() {
            if ch.is_ascii_digit() {
                continue;
            }
            if ch == self.decimal {
                decimal_count = decimal_count.saturating_add(1);
                continue;
            }
            if Some(ch) == self.group {
                group_count = group_count.saturating_add(1);
                continue;
            }
            if is_separator_like_char(ch) {
                return Err(L10nError::AmbiguousNumber(format!(
                    "separator {:?} is ambiguous or invalid for locale {}",
                    ch, self.id
                )));
            }
            return Err(L10nError::InvalidNumber("non-decimal character in numeric input".to_string()));
        }

        if decimal_count > 1 {
            return Err(L10nError::AmbiguousNumber("multiple decimal separators".to_string()));
        }
        if group_count > 0 && exp_canonical.is_some() {
            return Err(L10nError::AmbiguousNumber(
                "grouping separators cannot be combined with scientific exponent notation".to_string(),
            ));
        }

        let (raw_int, raw_frac_opt) = if decimal_count == 1 {
            match mantissa.split_once(self.decimal) {
                Some((i, f)) => (i, Some(f)),
                None => return Err(L10nError::InvalidNumber("malformed decimal separator".to_string())),
            }
        } else {
            (mantissa, None)
        };

        if raw_int.is_empty() {
            return Err(L10nError::InvalidNumber("missing integer digits before decimal separator".to_string()));
        }

        if let Some(raw_frac) = raw_frac_opt {
            if raw_frac.is_empty() {
                return Err(L10nError::InvalidNumber("missing fractional digits after decimal separator".to_string()));
            }
            if self.group.is_some_and(|g| raw_frac.contains(g)) {
                return Err(L10nError::AmbiguousNumber(
                    "grouping separator is not permitted after decimal separator".to_string(),
                ));
            }
            if !raw_frac.bytes().all(|b| b.is_ascii_digit()) {
                return Err(L10nError::InvalidNumber("non-digit in fractional part".to_string()));
            }
        }

        // Validate integer grouping widths (bijective with `LocaleRules::push_grouped`).
        let mut int_digits = String::with_capacity(raw_int.len());
        if let Some(g) = self.group {
            if raw_int.contains(g) {
                let parts: Vec<&str> = raw_int.split(g).collect();
                // `render_canonical` never puts a leading zero ahead of a grouping separator for a value of
                // record, so `0,005` / `00,123` is a mistyped decimal, never a grouped integer
                // (`REQ-I18N.LOCALE-005`).
                if parts.first().is_some_and(|first| first.starts_with('0')) {
                    return Err(L10nError::AmbiguousNumber("leading zero before a grouping separator".to_string()));
                }
                let last_idx = parts.len().saturating_sub(1);
                let primary_len = usize::from(self.primary);
                let secondary_len = usize::from(self.secondary);
                for (idx, part) in parts.iter().enumerate() {
                    if part.is_empty() {
                        return Err(L10nError::AmbiguousNumber("empty digit group".to_string()));
                    }
                    if !part.bytes().all(|b| b.is_ascii_digit()) {
                        return Err(L10nError::InvalidNumber("non-digit in integer group".to_string()));
                    }
                    if idx == last_idx {
                        if part.len() != primary_len {
                            return Err(L10nError::AmbiguousNumber(format!(
                                "final group width {} does not match locale {} grouping ({})",
                                part.len(),
                                self.id,
                                primary_len
                            )));
                        }
                    } else if idx == 0 {
                        if part.is_empty() || part.len() > secondary_len {
                            return Err(L10nError::AmbiguousNumber(format!(
                                "leading group width {} exceeds locale {} secondary grouping ({})",
                                part.len(),
                                self.id,
                                secondary_len
                            )));
                        }
                    } else if part.len() != secondary_len {
                        return Err(L10nError::AmbiguousNumber(format!(
                            "interior group width {} does not match locale {} grouping ({})",
                            part.len(),
                            self.id,
                            secondary_len
                        )));
                    }
                    int_digits.push_str(part);
                }
            } else {
                if !raw_int.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(L10nError::InvalidNumber("non-digit in integer part".to_string()));
                }
                int_digits.push_str(raw_int);
            }
        } else {
            if !raw_int.bytes().all(|b| b.is_ascii_digit()) {
                return Err(L10nError::InvalidNumber("non-digit in integer part".to_string()));
            }
            int_digits.push_str(raw_int);
        }

        // Assemble canonical ASCII decimal string preserving all written digits and trailing zeros.
        let frac_digits = raw_frac_opt.unwrap_or("");
        let mut canonical = String::with_capacity(
            usize::from(sign.is_some())
                + int_digits.len()
                + usize::from(raw_frac_opt.is_some())
                + frac_digits.len()
                + exp_canonical.map_or(0, |(_, s, d)| 1 + usize::from(s.is_some()) + d.len()),
        );
        if let Some(s) = sign {
            canonical.push(s);
        }
        canonical.push_str(&int_digits);
        if raw_frac_opt.is_some() {
            canonical.push('.');
            canonical.push_str(frac_digits);
        }
        if let Some((marker, exp_sign, exp_digits)) = exp_canonical {
            canonical.push(marker);
            if let Some(es) = exp_sign {
                canonical.push(es);
            }
            canonical.push_str(exp_digits);
        }

        // Enforce exact `CORE.BUS.UNIT` bounds (`fid-bus::unit::DecimalString::new`).
        if canonical.len() > MAX_DECIMAL_LITERAL_BYTES {
            return Err(L10nError::NumberOutOfRange(format!(
                "decimal literal exceeds {} byte limit",
                MAX_DECIMAL_LITERAL_BYTES
            )));
        }
        let leading_zeros = int_digits.bytes().chain(frac_digits.bytes()).take_while(|&b| b == b'0').count();
        let total_digits = int_digits.len().saturating_add(frac_digits.len());
        let sig_digits = total_digits.saturating_sub(leading_zeros);
        if sig_digits > MAX_DECIMAL_SIG_DIGITS {
            return Err(L10nError::NumberOutOfRange(format!(
                "decimal literal has {sig_digits} significant digits, exceeding limit {MAX_DECIMAL_SIG_DIGITS}"
            )));
        }
        let exp10 = written_exp - (frac_digits.len() as i64);
        let lead = if sig_digits == 0 { written_exp } else { exp10 + (sig_digits as i64) - 1 };
        if !(MIN_DECIMAL_EXPONENT..=MAX_DECIMAL_EXPONENT).contains(&lead) {
            return Err(L10nError::NumberOutOfRange(format!(
                "decimal exponent {lead} outside {MIN_DECIMAL_EXPONENT}..={MAX_DECIMAL_EXPONENT}"
            )));
        }

        Ok(canonical)
    }

    /// Parses text a person typed into a canonical ASCII decimal string: [`Self::parse_decimal`] plus
    /// one extra refusal, because typed input must never be guessed (`REQ-I18N.LOCALE-005`).
    ///
    /// When the locale groups with `.` or `,`, an input holding exactly one grouping separator and no
    /// decimal separator (`1,234` in `en`, `1.234` in `de`) reads as a decimal to anyone used to the
    /// other convention, so it returns [`L10nError::AmbiguousNumber`] instead of silently becoming
    /// `1234`. Inputs such as `1,234.5` and `1,234,567` are unaffected, and so are locales whose
    /// grouping separator is space-like or an apostrophe, which cannot be mistaken for a decimal point.
    ///
    /// This applies to every typed numeric field, integers included: type `1000`, not `1,000`.
    /// [`Self::parse_decimal`] itself stays the exact inverse of [`Self::render_canonical`].
    pub fn parse_typed_decimal(&self, raw: &str) -> Result<String, L10nError> {
        let canonical = self.parse_decimal(raw)?;
        let Some(group) = self.group.filter(|&g| matches!(g, '.' | ',')) else {
            return Ok(canonical);
        };
        let groups = raw.chars().map(normalize_locale_numeric_char).filter(|&ch| ch == group).count();
        let has_decimal = raw.chars().map(normalize_locale_numeric_char).any(|ch| ch == self.decimal);
        if groups == 1 && !has_decimal {
            return Err(L10nError::AmbiguousNumber("lone grouping separator may be a decimal separator".to_string()));
        }
        Ok(canonical)
    }

    /// Formats a UI-only [`UiNumber`] (counts, pixel counts, percentages, UI decimals) under these
    /// locale rules (`REQ-VIZ.SHELL.THEME.L10N-002`, `AC-2`).
    ///
    /// Example (`de`): `UiNumber::Count(1_234_567)` -> `"1.234.567"`.
    pub fn format_ui_number(&self, number: UiNumber) -> String {
        match number {
            UiNumber::Count(n) => {
                let raw = n.to_string();
                self.render_canonical(&raw).unwrap_or(raw)
            }
            UiNumber::Pixels(px) => {
                let raw = px.to_string();
                self.render_canonical(&raw).unwrap_or(raw)
            }
            UiNumber::Percent(pct) => {
                let raw = pct.to_string();
                let rendered = self.render_canonical(&raw).unwrap_or(raw);
                format!("{rendered}%")
            }
            UiNumber::Decimal { value, decimals } => {
                let prec = usize::from(decimals.min(6));
                let clean = if value.is_finite() {
                    if value == 0.0 {
                        0.0
                    } else {
                        value
                    }
                } else {
                    0.0
                };
                let mut raw = format!("{clean:.prec$}");
                // Avoid canonical `-0` / `-0.00` when tiny negatives round to zero.
                if raw.starts_with('-') && raw[1..].bytes().all(|b| b == b'0' || b == b'.') {
                    raw.remove(0);
                }
                self.render_canonical(&raw).unwrap_or(raw)
            }
        }
    }

    fn push_grouped(&self, out: &mut String, digits: &str, g: char) {
        let len = digits.len();
        let mut cuts = Vec::new();
        let mut at = len;
        let mut size = usize::from(self.primary);
        while at > size {
            at -= size;
            cuts.push(at);
            size = usize::from(self.secondary);
        }
        for (i, c) in digits.chars().enumerate() {
            if i > 0 && cuts.contains(&i) {
                out.push(g);
            }
            out.push(c);
        }
    }
}

/// Folds full-width ASCII numeric characters (`REQ-I18N.LOCALE-006`) and Unicode minus (`U+2212`)
/// into their ASCII counterparts before locale decimal parsing.
fn normalize_locale_numeric_char(ch: char) -> char {
    match ch {
        '\u{FF10}'..='\u{FF19}' => {
            let offset = (u32::from(ch) - 0xFF10) as u8;
            char::from(b'0' + offset)
        }
        '\u{FF0B}' => '+',
        '\u{FF0D}' | '\u{2212}' => '-',
        '\u{FF0E}' => '.',
        '\u{FF0C}' => ',',
        '\u{FF25}' => 'E',
        '\u{FF45}' => 'e',
        other => other,
    }
}

/// Returns `true` for characters commonly used as decimal or grouping separators across locales,
/// used to emit `L10nError::AmbiguousNumber` (`locale.ambiguous_number`) instead of guessing.
fn is_separator_like_char(ch: char) -> bool {
    matches!(ch, '.' | ',' | '\u{202f}' | '\u{00a0}' | '\u{066b}' | '\u{066c}' | '\'' | '_')
}

/// Wraps a formatted numeric or identifier span in Unicode bidi isolate controls (`LRI`/`RLI`..`PDI`)
/// strictly at the text-shaping boundary.
///
/// **Never** store the returned string inside `AxNode.name`, `AxNode.value`, or `UiNode.label`
/// because `fid_types::text::is_forbidden_char` rejects `U+2066..U+2069` under `CONSTITUTION C6`.
pub fn bidi_isolate_for_shaping(text: &str, dir: TextDirection) -> String {
    let open = match dir {
        TextDirection::Ltr => '\u{2066}',
        TextDirection::Rtl => '\u{2067}',
    };
    let mut out = String::with_capacity(text.len() + 6);
    out.push(open);
    out.push_str(text);
    out.push('\u{2069}');
    out
}

/// Typed UI-only number (counts, pixel metrics, zoom percentages, non-record UI decimals).
///
/// Values of record MUST NEVER pass through [`UiNumber`]; use [`KernelFormattedValue`] instead
/// (`CONSTITUTION C1`, `REQ-VIZ.SHELL.THEME.L10N-002`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum UiNumber {
    /// Point count, element count, row count, or other signed integer UI counter.
    Count(i64),
    /// Pixel dimension or count.
    Pixels(u32),
    /// Percentage value (e.g. `150` -> `"150%"`).
    Percent(u16),
    /// UI-only decimal (e.g. FPS, zoom factor); non-finite values sanitize to `0`, decimals clamp to `0..=6`.
    Decimal { value: f64, decimals: u8 },
}

// ------------------------------------------------------------------ KernelFormattedValue & UiLabel

fn is_valid_kernel_numeric(raw: &str) -> bool {
    if raw.is_empty() || raw.len() > MAX_KERNEL_VALUE_BYTES || !raw.is_ascii() {
        return false;
    }
    // `fmt.hexbits@1`: `0x` + 16 lowercase hex digits.
    if let Some(hex) = raw.strip_prefix("0x") {
        return hex.len() == 16 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    }
    let body = raw.strip_prefix('-').unwrap_or(raw);
    let (int_part, frac) = match body.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (body, None),
    };
    let dms = int_part.contains(':');
    canonical_well_formed(int_part, frac, dms)
}

fn is_valid_kernel_unit_symbol(unit: &str) -> bool {
    matches!(unit, "m" | "mm" | "um" | "in" | "1" | "rad" | "deg" | "dms")
}

/// Opaque value-of-record display string produced by the deterministic CPU kernel (`KRN.NUM.FMT`)
/// and displayed **verbatim** without locale decimal replacement or re-rounding
/// (`REQ-VIZ.SHELL.THEME.L10N-002`, `AC-2`).
///
/// Intentionally implements **NO** `From<&str>` or `From<String>`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct KernelFormattedValue(String);

impl KernelFormattedValue {
    /// Constructs a verbatim display value directly from a [`fid_num::fmt::Reported`] kernel record.
    pub fn from_reported(reported: &Reported) -> Self {
        Self(sanitize_untrusted_text(&reported.value))
    }

    /// Constructs a verbatim display value with its ASCII unit symbol (omitting `"1"` for scalars).
    pub fn from_reported_with_unit(reported: &Reported) -> Self {
        let val = sanitize_untrusted_text(&reported.value);
        if reported.unit.symbol() == "1" {
            Self(val)
        } else {
            Self(format!("{val} {}", reported.unit.symbol()))
        }
    }

    /// Validates and wraps a canonical kernel-formatted numeric string (or `<canonical> <unit>`).
    pub fn from_kernel_string(raw: &str) -> Result<Self, L10nError> {
        if raw.is_empty() || raw.len() > MAX_KERNEL_VALUE_BYTES {
            return Err(L10nError::InvalidKernelValue(format!(
                "kernel value {raw:?} must be 1..={MAX_KERNEL_VALUE_BYTES} bytes"
            )));
        }
        if raw.chars().any(fid_types::text::is_forbidden_char) {
            return Err(L10nError::InvalidKernelValue(
                "kernel value contains C6-forbidden control or bidi characters".to_string(),
            ));
        }
        let valid = match raw.split_once(' ') {
            Some((num, unit)) => is_valid_kernel_numeric(num) && is_valid_kernel_unit_symbol(unit),
            None => is_valid_kernel_numeric(raw),
        };
        if !valid {
            return Err(L10nError::InvalidKernelValue(format!(
                "kernel value {raw:?} is not a canonical KRN.NUM.FMT string"
            )));
        }
        Ok(Self(raw.to_string()))
    }

    /// Borrowed verbatim kernel string.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Consumes the wrapper and returns the inner string.
    pub fn into_string(self) -> String {
        self.0
    }
}

impl From<&Reported> for KernelFormattedValue {
    fn from(value: &Reported) -> Self {
        Self::from_reported(value)
    }
}

impl fmt::Display for KernelFormattedValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Untrusted content string (model element names, characteristic labels, user input) sanitized on
/// construction under `CONSTITUTION C6` (`fid_types::text::is_forbidden_char`).
///
/// Intentionally implements **NO** `From<&str>` or `From<String>`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct UntrustedText(String);

impl UntrustedText {
    /// Sanitizes untrusted document/model/user content under `CONSTITUTION C6`.
    pub fn from_content(raw: impl AsRef<str>) -> Self {
        Self(sanitize_untrusted_text(raw.as_ref()))
    }

    /// Borrowed C6-sanitized content string.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Consumes the wrapper and returns the sanitized string.
    pub fn into_string(self) -> String {
        self.0
    }
}

impl fmt::Display for UntrustedText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Trusted localized UI text resolved through [`UiText::message`] carrying its originating
/// [`MessageId`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LocalizedText {
    message_id: MessageId,
    text: String,
}

impl LocalizedText {
    /// Creates a [`LocalizedText`] bound to `message_id` (sanitized under C6 for defense in depth).
    pub fn new(message_id: MessageId, text: impl AsRef<str>) -> Self {
        Self { message_id, text: sanitize_untrusted_text(text.as_ref()) }
    }

    /// Originating catalog [`MessageId`].
    pub fn message_id(&self) -> &MessageId {
        &self.message_id
    }

    /// Borrowed rendered UI text.
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// Splits into `(rendered_text, message_id)`.
    pub fn into_parts(self) -> (String, MessageId) {
        (self.text, self.message_id)
    }
}

impl fmt::Display for LocalizedText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

/// Closed typed label accepted by [`crate::panel::PanelUi`] text helpers (`REQ-VIZ.SHELL.THEME.L10N-001`).
///
/// **Intentionally implements NO `From<&str>` and NO `From<String>`**: raw literal UI text cannot
/// compile against [`crate::panel::PanelUi`] text helpers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiLabel {
    /// UI copy resolved on render via [`UiText::message`] with empty args.
    Message(MessageId),
    /// Pre-formatted localized UI copy resolved via [`UiText::message`] with args.
    Localized(LocalizedText),
    /// Untrusted document/model/user content sanitized under `CONSTITUTION C6`.
    Untrusted(UntrustedText),
    /// Verbatim kernel-formatted value of record (`KRN.NUM.FMT`).
    KernelValue(KernelFormattedValue),
}

impl From<MessageId> for UiLabel {
    fn from(value: MessageId) -> Self {
        Self::Message(value)
    }
}

impl From<LocalizedText> for UiLabel {
    fn from(value: LocalizedText) -> Self {
        Self::Localized(value)
    }
}

impl From<UntrustedText> for UiLabel {
    fn from(value: UntrustedText) -> Self {
        Self::Untrusted(value)
    }
}

impl From<KernelFormattedValue> for UiLabel {
    fn from(value: KernelFormattedValue) -> Self {
        Self::KernelValue(value)
    }
}

impl From<&Reported> for UiLabel {
    fn from(value: &Reported) -> Self {
        Self::KernelValue(KernelFormattedValue::from_reported(value))
    }
}

// ------------------------------------------------------------------ Args & MsgArg

/// One named template argument passed to [`UiText::message`].
#[derive(Debug, Clone, PartialEq)]
pub enum MsgArg {
    /// Untrusted string argument sanitized under C6 before interpolation.
    Text(String),
    /// UI-only number formatted using the active locale's [`LocaleRules`].
    UiNumber(UiNumber),
    /// Verbatim kernel-formatted value of record interpolated without alteration.
    KernelValue(KernelFormattedValue),
}

/// Named arguments map passed to [`UiText::message`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Args {
    entries: BTreeMap<String, MsgArg>,
}

impl Args {
    /// Empty argument map (zero allocations).
    pub const fn empty() -> Self {
        Self { entries: BTreeMap::new() }
    }

    /// Creates a new empty argument builder.
    pub fn new() -> Self {
        Self::default()
    }

    /// Inserts a named text argument (C6-sanitized on interpolation).
    pub fn with_text(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.entries.insert(name.into(), MsgArg::Text(value.into()));
        self
    }

    /// Inserts a named UI-only number argument (formatted with active [`LocaleRules`]).
    pub fn with_ui_number(mut self, name: impl Into<String>, value: UiNumber) -> Self {
        self.entries.insert(name.into(), MsgArg::UiNumber(value));
        self
    }

    /// Inserts a named verbatim kernel value-of-record argument.
    pub fn with_kernel_value(mut self, name: impl Into<String>, value: KernelFormattedValue) -> Self {
        self.entries.insert(name.into(), MsgArg::KernelValue(value));
        self
    }

    /// Looks up a named argument.
    pub fn get(&self, name: &str) -> Option<&MsgArg> {
        self.entries.get(name)
    }

    /// Returns `true` if no arguments are present.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Iterates over named arguments in deterministic ascending key order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &MsgArg)> {
        self.entries.iter().map(|(k, v)| (k.as_str(), v))
    }
}

// ------------------------------------------------------------------ Diagnostics

/// Non-fatal localization diagnostic recorded by [`UiText`] (`REQ-005`, `AC-4`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct L10nDiagnostic {
    pub code: String,
    pub locale: String,
    pub message_id: Option<String>,
    pub detail: String,
}

impl L10nDiagnostic {
    /// Constructs a missing-message diagnostic with code `"locale.missing_message"` (`AC-4`).
    pub fn missing_message(locale: &LanguageTag, message_id: &MessageId, detail: impl Into<String>) -> Self {
        Self {
            code: DIAG_MISSING_MESSAGE.to_string(),
            locale: locale.as_str().to_string(),
            message_id: Some(message_id.as_str().to_string()),
            detail: detail.into(),
        }
    }

    /// Constructs a script-font fallback diagnostic.
    pub fn script_fonts_fallback(locale: &LanguageTag, detail: impl Into<String>) -> Self {
        Self {
            code: DIAG_SCRIPT_FONTS_FALLBACK.to_string(),
            locale: locale.as_str().to_string(),
            message_id: None,
            detail: detail.into(),
        }
    }

    /// Canonical RFC 8785 JSON representation for structured diagnostic logs.
    pub fn to_cvalue(&self) -> CValue {
        let mut m = BTreeMap::new();
        m.insert("code".to_string(), CValue::Str(self.code.clone()));
        m.insert("detail".to_string(), CValue::Str(self.detail.clone()));
        m.insert("locale".to_string(), CValue::Str(self.locale.clone()));
        if let Some(mid) = &self.message_id {
            m.insert("message_id".to_string(), CValue::Str(mid.clone()));
        }
        CValue::Obj(m)
    }
}

impl fmt::Display for L10nDiagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.message_id {
            Some(mid) => write!(f, "{} [locale={}, id={}]: {}", self.code, self.locale, mid, self.detail),
            None => write!(f, "{} [locale={}]: {}", self.code, self.locale, self.detail),
        }
    }
}

// ------------------------------------------------------------------ ScriptFontTable & FontFallbackChain

/// Resolved per-language UI sans and monospace font fallback chain (`REQ-004`, `AC-5`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontFallbackChain {
    pub locale: String,
    pub direction: TextDirection,
    pub ui_sans: Vec<String>,
    pub mono: Vec<String>,
}

/// Bounded per-language script font fallback table (`fid-i18n-script-fonts@1`, `I18N.SCRIPT`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptFontTable {
    default_sans: Vec<String>,
    default_mono: Vec<String>,
    locales: BTreeMap<String, FontFallbackChain>,
}

impl ScriptFontTable {
    /// Bundled clean-room font fallback table covering Latin, Japanese (`ja`), Simplified Chinese
    /// (`zh-Hans`), Traditional Chinese (`zh-Hant`), Korean (`ko`), and Arabic (`ar`).
    pub fn bundled() -> Self {
        let default_sans = vec!["IBM Plex Sans".to_string(), "Inter".to_string(), "sans-serif".to_string()];
        let default_mono = vec!["IBM Plex Mono".to_string(), "monospace".to_string()];
        let mut locales = BTreeMap::new();

        let entries: [(&str, TextDirection, &[&str], &[&str]); 9] = [
            ("en", TextDirection::Ltr, &["IBM Plex Sans", "Inter", "sans-serif"], &["IBM Plex Mono", "monospace"]),
            ("de", TextDirection::Ltr, &["IBM Plex Sans", "Inter", "sans-serif"], &["IBM Plex Mono", "monospace"]),
            ("fr", TextDirection::Ltr, &["IBM Plex Sans", "Inter", "sans-serif"], &["IBM Plex Mono", "monospace"]),
            (
                "qps-ploc",
                TextDirection::Ltr,
                &["IBM Plex Sans", "Inter", "sans-serif"],
                &["IBM Plex Mono", "monospace"],
            ),
            (
                "ja",
                TextDirection::Ltr,
                &["IBM Plex Sans", "Noto Sans JP", "Hiragino Sans", "Yu Gothic UI", "sans-serif"],
                &["IBM Plex Mono", "Noto Sans Mono CJK JP", "monospace"],
            ),
            (
                "zh-Hans",
                TextDirection::Ltr,
                &["IBM Plex Sans", "Noto Sans SC", "PingFang SC", "Microsoft YaHei", "sans-serif"],
                &["IBM Plex Mono", "Noto Sans Mono CJK SC", "monospace"],
            ),
            (
                "zh-Hant",
                TextDirection::Ltr,
                &["IBM Plex Sans", "Noto Sans TC", "PingFang TC", "Microsoft JhengHei", "sans-serif"],
                &["IBM Plex Mono", "Noto Sans Mono CJK TC", "monospace"],
            ),
            (
                "ko",
                TextDirection::Ltr,
                &["IBM Plex Sans", "Noto Sans KR", "Apple SD Gothic Neo", "Malgun Gothic", "sans-serif"],
                &["IBM Plex Mono", "Noto Sans Mono CJK KR", "monospace"],
            ),
            (
                "ar",
                TextDirection::Rtl,
                &["IBM Plex Sans", "Noto Sans Arabic", "sans-serif"],
                &["IBM Plex Mono", "Noto Sans Arabic", "monospace"],
            ),
        ];

        for (loc, dir, sans, mono) in entries {
            locales.insert(
                loc.to_string(),
                FontFallbackChain {
                    locale: loc.to_string(),
                    direction: dir,
                    ui_sans: sans.iter().map(|s| (*s).to_string()).collect(),
                    mono: mono.iter().map(|s| (*s).to_string()).collect(),
                },
            );
        }

        Self { default_sans, default_mono, locales }
    }

    /// Loads a `fid-i18n-script-fonts@1` JSON file with symlink refusal and strict byte/depth caps.
    pub fn load_from_file(path: &Path) -> Result<Self, L10nError> {
        let source = path.display().to_string();
        let bytes = read_regular_file_bounded(path, MAX_SCRIPT_FONTS_BYTES)
            .map_err(|detail| L10nError::InvalidScriptFonts { source: source.clone(), detail })?;
        Self::parse_json(&bytes, &source)
    }

    /// Parses a `fid-i18n-script-fonts@1` JSON payload.
    pub fn parse_json(bytes: &[u8], source: &str) -> Result<Self, L10nError> {
        if bytes.len() > MAX_SCRIPT_FONTS_BYTES {
            return Err(L10nError::InvalidScriptFonts {
                source: source.to_string(),
                detail: format!("script-fonts JSON exceeds {MAX_SCRIPT_FONTS_BYTES} byte limit"),
            });
        }
        let val = fid_canon::parse_with_limits(bytes, MAX_SCRIPT_FONTS_BYTES, MAX_CATALOG_DEPTH).map_err(|e| {
            L10nError::InvalidScriptFonts { source: source.to_string(), detail: format!("invalid JSON: {e}") }
        })?;
        let CValue::Obj(root) = val else {
            return Err(L10nError::InvalidScriptFonts {
                source: source.to_string(),
                detail: "root must be a JSON object".to_string(),
            });
        };

        if root.get("format") != Some(&CValue::Str(SCRIPT_FONTS_FORMAT_ID.to_string())) {
            return Err(L10nError::InvalidScriptFonts {
                source: source.to_string(),
                detail: format!("expected format {SCRIPT_FONTS_FORMAT_ID:?}"),
            });
        }
        if !cvalue_is_version_1(root.get("version")) {
            return Err(L10nError::InvalidScriptFonts {
                source: source.to_string(),
                detail: "expected integer version 1".to_string(),
            });
        }

        let default_sans = parse_font_list(root.get("default_sans"), "default_sans", source)?;
        let default_mono = parse_font_list(root.get("default_mono"), "default_mono", source)?;

        let Some(CValue::Obj(loc_map)) = root.get("locales") else {
            return Err(L10nError::InvalidScriptFonts {
                source: source.to_string(),
                detail: "missing `locales` object".to_string(),
            });
        };

        let mut locales = BTreeMap::new();
        for (raw_tag, entry) in loc_map {
            let tag = LanguageTag::parse(raw_tag).map_err(|e| L10nError::InvalidScriptFonts {
                source: source.to_string(),
                detail: format!("invalid locale key {raw_tag:?}: {e}"),
            })?;
            let CValue::Obj(obj) = entry else {
                return Err(L10nError::InvalidScriptFonts {
                    source: source.to_string(),
                    detail: format!("locale {raw_tag:?} entry must be an object"),
                });
            };
            let dir = match obj.get("direction") {
                Some(CValue::Str(d)) => TextDirection::parse(d).ok_or_else(|| L10nError::InvalidScriptFonts {
                    source: source.to_string(),
                    detail: format!("locale {raw_tag:?} invalid direction {d:?}"),
                })?,
                _ => tag.direction(),
            };
            let ui_sans = parse_font_list(obj.get("ui_sans"), "ui_sans", source)?;
            let mono = parse_font_list(obj.get("mono"), "mono", source)?;
            locales.insert(
                tag.as_str().to_string(),
                FontFallbackChain { locale: tag.as_str().to_string(), direction: dir, ui_sans, mono },
            );
        }

        Ok(Self { default_sans, default_mono, locales })
    }

    /// Resolves the active [`FontFallbackChain`] for `locale` by walking `locale.parent_chain()`.
    ///
    /// Fails closed to the table's default Latin chain (and emits a diagnostic if `locale` has no
    /// explicit table match).
    pub fn resolve(&self, locale: &LanguageTag) -> (FontFallbackChain, Option<L10nDiagnostic>) {
        for cand in locale.parent_chain() {
            if let Some(chain) = self.locales.get(&cand) {
                return (chain.clone(), None);
            }
        }
        let fallback = FontFallbackChain {
            locale: locale.as_str().to_string(),
            direction: locale.direction(),
            ui_sans: self.default_sans.clone(),
            mono: self.default_mono.clone(),
        };
        let diag = L10nDiagnostic::script_fonts_fallback(
            locale,
            format!("no explicit script font chain for {}; using default Latin fallback", locale.as_str()),
        );
        (fallback, Some(diag))
    }
}

fn parse_font_list(val: Option<&CValue>, field: &str, source: &str) -> Result<Vec<String>, L10nError> {
    let Some(CValue::Arr(items)) = val else {
        return Err(L10nError::InvalidScriptFonts {
            source: source.to_string(),
            detail: format!("missing non-empty `{field}` array"),
        });
    };
    if items.is_empty() || items.len() > 32 {
        return Err(L10nError::InvalidScriptFonts {
            source: source.to_string(),
            detail: format!("`{field}` must have 1..=32 font names"),
        });
    }
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let CValue::Str(name) = item else {
            return Err(L10nError::InvalidScriptFonts {
                source: source.to_string(),
                detail: format!("`{field}` entries must be strings"),
            });
        };
        let trimmed = name.trim();
        if trimmed.is_empty() || trimmed.len() > 128 || trimmed.chars().any(fid_types::text::is_forbidden_char) {
            return Err(L10nError::InvalidScriptFonts {
                source: source.to_string(),
                detail: format!("invalid font family name {name:?} in `{field}`"),
            });
        }
        out.push(trimmed.to_string());
    }
    Ok(out)
}

// ------------------------------------------------------------------ Catalog & CatalogSet

/// One message entry in a `fid-i18n-catalog@1` catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogEntry {
    pub text: String,
    pub plural: BTreeMap<String, String>,
    pub source_sha256: Option<String>,
}

/// Validated message catalog for a single [`LanguageTag`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Catalog {
    pub locale: LanguageTag,
    pub messages: BTreeMap<String, CatalogEntry>,
}

/// Complete bundled English UI catalog covering every built-in `fid-shell` UI chrome string.
const BUNDLED_ENGLISH_ENTRIES: &[(&str, &str)] = &[
    ("action.shell.dep_lens.toggle", "Toggle Dependency Graph Lens"),
    ("action.shell.dock.focus_next_panel", "Focus Next Panel"),
    ("action.shell.dock.focus_prev_panel", "Focus Previous Panel"),
    ("action.shell.focus_mode.toggle", "Toggle Focus Mode"),
    ("action.shell.palette.open", "Open Command Palette"),
    ("action.shell.panel.focus_results", "Focus Results Table"),
    ("action.shell.panel.focus_tree", "Focus Element Tree"),
    ("action.shell.panel.focus_viewport", "Focus 3D Viewport"),
    ("action.shell.viewport.focus_mode_toggle", "Toggle Viewport Focus Mode"),
    ("action.view.nav.fit_all", "Fit to View"),
    ("action.view.nav.orbit_down", "Orbit Down"),
    ("action.view.nav.orbit_left", "Orbit Left"),
    ("action.view.nav.orbit_right", "Orbit Right"),
    ("action.view.nav.orbit_up", "Orbit Up"),
    ("action.view.nav.pan_down", "Pan Down"),
    ("action.view.nav.pan_left", "Pan Left"),
    ("action.view.nav.pan_right", "Pan Right"),
    ("action.view.nav.pan_up", "Pan Up"),
    ("action.view.nav.roll_left", "Roll Left"),
    ("action.view.nav.roll_right", "Roll Right"),
    ("action.view.nav.std_back", "Back View"),
    ("action.view.nav.std_bottom", "Bottom View"),
    ("action.view.nav.std_front", "Front View"),
    ("action.view.nav.std_isometric", "Isometric View"),
    ("action.view.nav.std_left", "Left View"),
    ("action.view.nav.std_right", "Right View"),
    ("action.view.nav.std_top", "Top View"),
    ("action.view.nav.toggle_projection", "Toggle Ortho / Perspective"),
    ("action.view.nav.zoom_in", "Zoom In"),
    ("action.view.nav.zoom_out", "Zoom Out"),
    ("action.view.nav.zoom_selection", "Zoom to Selection"),
    ("dialog.confirm.title", "Confirm"),
    ("fix.decide.rule_missing.bind_rule", "Bind Decision Rule"),
    ("fix.decide.rule_missing.set_default_rule", "Set Default Decision Rule"),
    ("fix.gdt.no_rule_bound.bind_rule", "Bind Decision Rule"),
    ("fix.gdt.no_rule_bound.set_default_rule", "Set Default Decision Rule"),
    ("fix.gdt.unc_no_decision.propagate_auto", "Propagate Uncertainty"),
    ("fix.unc.instrument_missing.bind_instrument_model", "Bind Instrument Model"),
    ("fix.unc.instrument_missing.list_profile", "List Instrument Profiles"),
    ("fix.unc.model_missing.bind_model", "Bind Uncertainty Model"),
    ("fix.unc.u_missing.declare_uncertainty", "Declare Uncertainty"),
    ("fix.unc.u_missing.propagate_auto", "Propagate Uncertainty"),
    ("form.action.add_item", "Add item"),
    ("form.action.cancel", "Cancel"),
    ("form.action.clear", "Clear"),
    ("form.action.pick_selection", "Use Current Selection"),
    ("form.action.remove_item", "Remove item"),
    ("form.action.submit", "Run"),
    ("form.error.ambiguous_number", "Number format is ambiguous for the active locale"),
    ("form.error.bad_entity_ref", "Selected entity does not match required kind ({kind})"),
    ("form.error.bad_file_ending", "Only a file with this ending can be read here: {allowed}"),
    ("form.error.bad_file_handle", "Use an approved root file handle (root:<id>/<path>)"),
    ("form.error.bus_rejected", "Command rejected ({code}): {detail}"),
    ("form.error.decimal_out_of_range", "Decimal exceeds numeric precision or exponent limits"),
    ("form.error.invalid_decimal", "Enter a valid decimal number"),
    ("form.error.invalid_enum", "Choose one of the allowed values"),
    ("form.error.invalid_format", "Value does not match format {format}"),
    ("form.error.invalid_integer", "Enter an exact integer"),
    ("form.error.invalid_json", "Enter valid JSON"),
    ("form.error.out_of_bounds", "Value is outside the allowed range"),
    ("form.error.precondition", "Precondition not satisfied: {reason}"),
    ("form.error.required", "This field is required"),
    ("form.error.string_length", "Text length is outside allowed bounds"),
    ("form.error.unit_kind_mismatch", "Unit \"{unit}\" is not valid for {kind} (allowed: {allowed})"),
    ("form.error.unsupported", "Unsupported schema construct: {construct}"),
    ("form.field.clear", "No entry"),
    ("form.field.default", "Without an entry: {value}"),
    ("form.field.item_label", "Item {index}"),
    ("form.field.key_label", "Key"),
    ("form.field.missing", "{field} is missing"),
    ("form.field.no_choice", "The project has nothing that fits here"),
    ("form.field.null_toggle", "Include optional value"),
    ("form.field.readonly_badge", "Read-only"),
    ("form.field.si_unit_hint", "Unit: {unit} (SI: {si})"),
    ("form.field.unit_label", "Unit ({kind})"),
    ("form.field.unit_only_hint", "Unit: {unit}"),
    ("form.field.variant_label", "Variant"),
    ("form.field.wrong", "{field}: {problem}"),
    ("form.more.close", "Fewer settings"),
    ("form.more.open", "More settings: {count}"),
    ("form.status.caution", "It can run. {caution}"),
    ("form.status.invalid", "Missing or wrong entries: {count}"),
    ("form.status.ready", "Ready to run"),
    ("menu.file.save", "Save"),
    ("menu.group.admin", "Admin"),
    ("menu.group.align", "Align"),
    ("menu.group.cmm", "CMM"),
    ("menu.group.datum", "Datum"),
    ("menu.group.edit", "Edit"),
    ("menu.group.feature", "Feature"),
    ("menu.group.file", "File"),
    ("menu.group.help", "Help"),
    ("menu.group.measure", "Measure"),
    ("menu.group.navigate", "Navigate"),
    ("menu.group.project", "Project"),
    ("menu.group.report", "Report"),
    ("menu.group.scan", "Scan"),
    ("menu.group.standard_views", "Standard Views"),
    ("menu.group.view", "View"),
    ("menu.group.window", "Window"),
    ("palette.error.precondition", "Precondition check failed ({code})"),
    ("palette.status.disabled", "Disabled: {reason}"),
    ("palette.status.matches", "{count} matching commands"),
    ("panel.viz.palette.commands", "Commands"),
    ("panel.viz.palette.form.title", "Command Arguments"),
    ("panel.viz.palette.no_matches", "No matching commands"),
    ("panel.viz.palette.search_label", "Search commands"),
    ("panel.viz.palette.title", "Command Palette"),
    ("panel.viz.problems.empty", "No problems"),
    ("panel.viz.problems.list", "Problems List"),
    ("panel.viz.problems.title", "Problems"),
    ("panel.viz.results.characteristics", "Characteristic Results"),
    ("panel.viz.results.col_actual_mm", "Actual (mm)"),
    ("panel.viz.results.col_characteristic", "Characteristic"),
    ("panel.viz.results.title", "Results Table"),
    ("panel.viz.status_bar.title", "Status Bar"),
    ("panel.viz.rail.title", "Workflow"),
    ("panel.viz.tree.elements", "Inspection Elements"),
    ("panel.viz.tree.title", "Element Tree"),
    ("panel.viz.why.title", "Why?"),
    ("panel.viz.viewport.canvas", "Metrology 3D Viewport"),
    ("panel.viz.viewport.fit_view", "Fit View"),
    ("panel.viz.viewport.title", "3D Viewport"),
    ("problems.catalogue.load_error", "Fix catalogue failed to load ({code}): {detail}"),
    ("problems.fix.none_available", "No fix available"),
    ("problems.fix.run_command", "Run fix command"),
    ("problems.msg.bus_error", "Command {command} failed ({code}): {detail}"),
    ("problems.msg.catalogued_state", "Action required ({reason})"),
    ("problems.msg.diagnostic", "Diagnostic ({code}): {detail}"),
    ("problems.msg.kernel_error", "Kernel evaluation error ({code})"),
    ("problems.msg.stale_entity", "Result is stale for {entity}"),
    ("problems.msg.stale_summary", "{count} stale results"),
    ("problems.row.entity", "Entity: {entity}"),
    ("problems.severity.error", "Error"),
    ("problems.severity.info", "Info"),
    ("problems.severity.stale", "Stale"),
    ("problems.severity.warning", "Warning"),
    ("problems.status.summary", "Problems: {count}"),
    ("rail.state.done", "Done"),
    ("rail.state.done_again", "Done, an earlier one failed"),
    ("rail.state.failed", "Failed"),
    ("rail.state.outdated", "Out of date"),
    ("rail.state.partly", "Partly done"),
    ("rail.state.todo", "To do"),
    ("rail.state.unavailable", "Unavailable"),
    ("rail.step", "{number}. {title}"),
    ("rail.step.align", "Align"),
    ("rail.step.compare", "Compare"),
    ("rail.step.import", "Import"),
    ("rail.step.inspect", "Inspect"),
    ("rail.step.report", "Report"),
    ("rail.step.surface", "Surface"),
    ("results.action.clear_filters", "Clear Filters"),
    ("results.action.copy_tsv", "Copy TSV"),
    ("results.action.fly_to", "Fly To"),
    ("results.action.why", "Why?"),
    ("results.badge.claimed", "Claimed"),
    ("results.badge.declared_input", "Declared input"),
    ("results.badge.provisional", "interpretation: provisional"),
    ("results.badge.uncharacterized_input", "Uncharacterized input"),
    ("results.basis.direct_reading", "DIRECT_READING"),
    ("results.basis.features", "FEATURES"),
    ("results.basis.points", "POINTS"),
    ("results.basis.results_only", "RESULTS_ONLY"),
    ("results.col.actual", "Actual"),
    ("results.col.balloon", "Balloon"),
    ("results.col.basis", "Basis"),
    ("results.col.characteristic", "Characteristic"),
    ("results.col.deviation", "Deviation"),
    ("results.col.lsl", "LSL"),
    ("results.col.nominal", "Nominal"),
    ("results.col.sparkbar", "Tolerance & U"),
    ("results.col.status", "Status"),
    ("results.col.u_expanded", "U (k=2)"),
    ("results.col.uec", "UEC"),
    ("results.col.usl", "USL"),
    ("results.empty", "No results match the current filter"),
    ("results.filter.all", "All ({count})"),
    ("results.filter.conforms", "CONFORMS ({count})"),
    ("results.filter.group", "Outcome Filters"),
    ("results.filter.indeterminate", "INDETERMINATE ({count})"),
    ("results.filter.nonconforms", "NONCONFORMS ({count})"),
    ("results.filter.not_decidable", "NOT_DECIDABLE ({count})"),
    ("results.filter.not_evaluated", "NOT_EVALUATED ({count})"),
    ("results.filter.stale", "STALE ({count})"),
    ("results.none", "No results yet"),
    ("results.outcome.conforms", "CONFORMS"),
    ("results.outcome.indeterminate", "INDETERMINATE"),
    ("results.outcome.nonconforms", "NONCONFORMS"),
    ("results.outcome.not_decidable", "NOT_DECIDABLE"),
    ("results.outcome.not_evaluated", "NOT_EVALUATED"),
    ("results.outcome.stale", "STALE"),
    ("results.row.summary", "#{balloon} {name}"),
    ("results.sparkbar.unavailable", "--"),
    ("results.status.summary", "{visible} of {total} results"),
    ("results.uec.not_evaluated", "Not evaluated"),
    ("results.uec.uec0", "UEC-0"),
    ("results.uec.uec1", "UEC-1"),
    ("results.uec.uec2", "UEC-2"),
    ("results.uec.uec3", "UEC-3"),
    ("results.value.missing", "--"),
    ("shell.action.datum", "[3] Datum"),
    ("shell.action.fit", "[1] Fit"),
    ("shell.action.pick", "[2] Pick"),
    ("shell.action.plan", "[5] Plan"),
    ("shell.action.position", "[4] Pos"),
    ("shell.hud.drf", "DRF: A|B|C"),
    ("shell.l10n.fallback_probe", "Fallback Probe Ready"),
    ("shell.menu_bar.title", "Menu Bar"),
    ("shell.status.conforms", "[OK] CONFORMS"),
    ("shell.status.nonconforms", "[X] NONCONFORMS"),
    ("shell.status.stale", "[~] STALE"),
    ("shell.status_bar.counts_pts", "Pts: {displayed}/{total}"),
    ("shell.status_bar.counts_pts_reduced", "[!] Pts: {displayed}/{total} (Reduced)"),
    ("shell.status_bar.counts_pts_unavailable", "Pts: unavailable"),
    ("shell.status_bar.counts_tris", "Tris: {displayed}/{total}"),
    ("shell.status_bar.counts_tris_reduced", "[!] Tris: {displayed}/{total} (Reduced)"),
    ("shell.status_bar.counts_tris_unavailable", "Tris: unavailable"),
    ("shell.status_bar.deviation", "Deviation: {value}"),
    ("shell.status_bar.head", "Head: {prefix}"),
    ("shell.status_bar.head_desc", "Journal head: {digest}"),
    ("shell.status_bar.head_unavailable", "Head: unavailable"),
    ("shell.status_bar.kernel", "Kernel: {prefix}"),
    ("shell.status_bar.kernel_desc", "Kernel manifest digest: {digest}"),
    ("shell.status_bar.kernel_unavailable", "Kernel: unavailable"),
    ("shell.status_bar.manifest", "Registry: {prefix}"),
    ("shell.status_bar.manifest_desc", "Registry manifest digest: {digest}"),
    ("shell.status_bar.manifest_unavailable", "Registry: unavailable"),
    ("shell.status_bar.no_project", "No project open"),
    ("shell.status_bar.points", "Points: {count}"),
    ("shell.status_bar.recording_active", "[REC] Recording {elapsed}"),
    ("shell.status_bar.recording_desc", "Recording session {id} ({elapsed})"),
    ("shell.status_bar.recording_idle", "Rec: Idle"),
    ("shell.status_bar.recording_started", "Recording started"),
    ("shell.status_bar.recording_stopped", "Recording stopped"),
    ("shell.status_bar.tier", "Tier: {tier}"),
    ("shell.status_bar.tier_degraded", "[!] Tier: {tier} ({backend})"),
    ("shell.status_bar.tier_desc", "Renderer tier {tier}: {backend} / {adapter} ({driver})"),
    ("shell.status_bar.tier_unavailable", "Tier: unavailable"),
    ("shell.status_bar.title", "Status Bar"),
    ("shell.status_bar.units", "Units: {units}"),
    ("shell.status_bar.units_unavailable", "Units: unavailable"),
    ("shell.toolbar.dep_lens", "Dep Lens"),
    ("shell.toolbar.focus", "Focus [F11]"),
    ("shell.toolbar.save", "Save"),
    ("shell.toolbar.title", "Shell Toolbar"),
    ("shell.window.title", "Metrology Maven Shell"),
    ("tree.action.hide", "Hide"),
    ("tree.action.show", "Show"),
    ("tree.badge.read_only", "Read-only: made by {command} ({principal}), journal entry {entry}"),
    ("tree.badge.read_only_short", "Read-only"),
    ("tree.children", "({count})"),
    ("tree.empty", "The project has no elements"),
    ("tree.filter", "Filter by name or type"),
    ("tree.no_match", "No element matches the filter"),
    ("tree.rename", "New name"),
    ("tree.state.failed", "Failed"),
    ("tree.state.not_computed", "Not computed"),
    ("why.action.replay", "Replay this result"),
    ("why.citation", "Reference: {citation}"),
    ("why.decision.no_rule", "No decision rule is recorded"),
    ("why.decision.no_spec_context", "No specification context is recorded"),
    ("why.decision.reason", "Reason code: {reason}"),
    ("why.decision.rule", "Decision rule: {rule}"),
    ("why.decision.spec_context", "Specification context: {dialect}, {citation}"),
    ("why.empty", "Select a result and choose Why? to see where its value comes from"),
    ("why.no_explanation", "No explanation available"),
    ("why.provenance.algorithm", "Algorithm: {id}, version {version}"),
    ("why.provenance.basis", "Evaluation basis: {basis}"),
    ("why.provenance.input", "Input: {digest}"),
    ("why.provenance.journal", "Journal entry: {hash}"),
    ("why.provenance.kernel", "Kernel version: {version}"),
    ("why.provenance.no_inputs", "No input digests are recorded"),
    ("why.provenance.no_journal", "No journal entry is recorded"),
    ("why.provenance.none", "No provenance is recorded"),
    ("why.section.actions", "Actions"),
    ("why.section.decision", "Decision"),
    ("why.section.provenance", "Provenance"),
    ("why.section.uncertainty", "Uncertainty"),
    ("why.subject", "{name} ({id}, balloon {balloon})"),
    ("why.uncertainty.expanded", "Expanded uncertainty U: {u} {unit}"),
    ("why.uncertainty.level", "Evidence level: {level}"),
    ("why.uncertainty.no_value", "No uncertainty value is recorded"),
    ("why.uncertainty.not_evaluated", "not evaluated"),
];

impl Catalog {
    /// Returns the complete bundled English (`"en"`) catalog covering all built-in `fid-shell` UI copy.
    pub fn bundled_english() -> Self {
        let mut messages = BTreeMap::new();
        for &(id, text) in BUNDLED_ENGLISH_ENTRIES {
            messages.insert(
                id.to_string(),
                CatalogEntry { text: text.to_string(), plural: BTreeMap::new(), source_sha256: None },
            );
        }
        Self { locale: LanguageTag::english(), messages }
    }

    /// Loads a `fid-i18n-catalog@1` JSON file with symlink refusal and strict byte/depth/entry caps.
    pub fn load_from_file(path: &Path) -> Result<Self, L10nError> {
        let source = path.display().to_string();
        let bytes = read_regular_file_bounded(path, MAX_CATALOG_BYTES)
            .map_err(|detail| L10nError::InvalidCatalog { source: source.clone(), detail })?;
        Self::parse_json(&bytes, &source)
    }

    /// Parses a `fid-i18n-catalog@1` JSON payload.
    pub fn parse_json(bytes: &[u8], source: &str) -> Result<Self, L10nError> {
        if bytes.len() > MAX_CATALOG_BYTES {
            return Err(L10nError::InvalidCatalog {
                source: source.to_string(),
                detail: format!("catalog exceeds {MAX_CATALOG_BYTES} byte limit"),
            });
        }
        let val = fid_canon::parse_with_limits(bytes, MAX_CATALOG_BYTES, MAX_CATALOG_DEPTH).map_err(|e| {
            L10nError::InvalidCatalog { source: source.to_string(), detail: format!("invalid JSON: {e}") }
        })?;
        let CValue::Obj(root) = val else {
            return Err(L10nError::InvalidCatalog {
                source: source.to_string(),
                detail: "catalog root must be a JSON object".to_string(),
            });
        };

        if root.get("format") != Some(&CValue::Str(CATALOG_FORMAT_ID.to_string())) {
            return Err(L10nError::InvalidCatalog {
                source: source.to_string(),
                detail: format!("expected format {CATALOG_FORMAT_ID:?}"),
            });
        }
        if !cvalue_is_version_1(root.get("version")) {
            return Err(L10nError::InvalidCatalog {
                source: source.to_string(),
                detail: "expected integer version 1".to_string(),
            });
        }

        let Some(CValue::Str(raw_locale)) = root.get("locale") else {
            return Err(L10nError::InvalidCatalog {
                source: source.to_string(),
                detail: "missing string `locale` field".to_string(),
            });
        };
        let locale = LanguageTag::parse(raw_locale).map_err(|e| L10nError::InvalidCatalog {
            source: source.to_string(),
            detail: format!("invalid catalog locale {raw_locale:?}: {e}"),
        })?;

        let Some(CValue::Obj(msg_map)) = root.get("messages") else {
            return Err(L10nError::InvalidCatalog {
                source: source.to_string(),
                detail: "missing `messages` object".to_string(),
            });
        };
        if msg_map.len() > MAX_MESSAGES {
            return Err(L10nError::InvalidCatalog {
                source: source.to_string(),
                detail: format!("catalog has {} messages, exceeding limit {MAX_MESSAGES}", msg_map.len()),
            });
        }

        let mut messages = BTreeMap::new();
        for (raw_id, entry_val) in msg_map {
            let id = MessageId::parse(raw_id).map_err(|e| L10nError::InvalidCatalog {
                source: source.to_string(),
                detail: format!("invalid message ID {raw_id:?}: {e}"),
            })?;
            let entry = match entry_val {
                CValue::Str(s) => {
                    CatalogEntry { text: sanitize_untrusted_text(s), plural: BTreeMap::new(), source_sha256: None }
                }
                CValue::Obj(obj) => {
                    let Some(CValue::Str(text)) = obj.get("text") else {
                        return Err(L10nError::InvalidCatalog {
                            source: source.to_string(),
                            detail: format!("message {raw_id:?} object missing string `text`"),
                        });
                    };
                    let mut plural = BTreeMap::new();
                    if let Some(p_val) = obj.get("plural") {
                        let CValue::Obj(p_map) = p_val else {
                            return Err(L10nError::InvalidCatalog {
                                source: source.to_string(),
                                detail: format!("message {raw_id:?} `plural` must be an object"),
                            });
                        };
                        for (cat, p_str_val) in p_map {
                            let CValue::Str(p_str) = p_str_val else {
                                return Err(L10nError::InvalidCatalog {
                                    source: source.to_string(),
                                    detail: format!("message {raw_id:?} plural.{cat} must be a string"),
                                });
                            };
                            plural.insert(cat.clone(), sanitize_untrusted_text(p_str));
                        }
                    }
                    let source_sha256 = match obj.get("source_sha256") {
                        None => None,
                        Some(CValue::Str(h)) => Some(h.clone()),
                        Some(_) => {
                            return Err(L10nError::InvalidCatalog {
                                source: source.to_string(),
                                detail: format!("message {raw_id:?} `source_sha256` must be a string"),
                            });
                        }
                    };
                    CatalogEntry { text: sanitize_untrusted_text(text), plural, source_sha256 }
                }
                _ => {
                    return Err(L10nError::InvalidCatalog {
                        source: source.to_string(),
                        detail: format!("message {raw_id:?} must be a string or object"),
                    });
                }
            };
            messages.insert(id.as_str().to_string(), entry);
        }

        Ok(Self { locale, messages })
    }
}

/// Collection of loaded per-locale [`Catalog`]s always seeded with bundled English fallback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogSet {
    catalogs: BTreeMap<String, Catalog>,
}

impl CatalogSet {
    /// Creates a [`CatalogSet`] seeded with [`Catalog::bundled_english`].
    pub fn bundled_english() -> Self {
        let mut catalogs = BTreeMap::new();
        catalogs.insert(LanguageTag::EN.to_string(), Catalog::bundled_english());
        Self { catalogs }
    }

    /// Inserts or merges a [`Catalog`] for its canonical locale tag.
    pub fn insert(&mut self, catalog: Catalog) {
        let key = catalog.locale.as_str().to_string();
        if let Some(existing) = self.catalogs.get_mut(&key) {
            for (mid, entry) in catalog.messages {
                existing.messages.insert(mid, entry);
            }
        } else {
            self.catalogs.insert(key, catalog);
        }
    }

    /// Loads all `catalog-*.json` files in `dir` (refusing symlinks on both directory and files)
    /// layered over bundled English.
    pub fn load_dir(dir: &Path) -> Result<Self, L10nError> {
        let source = dir.display().to_string();
        let meta = fs::symlink_metadata(dir).map_err(|e| L10nError::InvalidCatalog {
            source: source.clone(),
            detail: format!("cannot inspect catalog dir: {e}"),
        })?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(L10nError::InvalidCatalog {
                source,
                detail: "catalog directory must be a real directory (not a symlink)".to_string(),
            });
        }

        let mut paths = Vec::new();
        let entries = fs::read_dir(dir).map_err(|e| L10nError::InvalidCatalog {
            source: dir.display().to_string(),
            detail: format!("cannot read catalog dir: {e}"),
        })?;
        for entry_res in entries {
            let entry = entry_res.map_err(|e| L10nError::InvalidCatalog {
                source: dir.display().to_string(),
                detail: format!("cannot read dir entry: {e}"),
            })?;
            let path = entry.path();
            if let Some(name) = path.file_name().and_then(|s| s.to_str()) {
                if name.starts_with("catalog-") && name.ends_with(".json") {
                    paths.push(path);
                }
            }
        }
        paths.sort();

        let mut set = Self::bundled_english();
        for path in paths {
            let cat = Catalog::load_from_file(&path)?;
            set.insert(cat);
        }
        Ok(set)
    }

    /// Returns the catalog registered for canonical tag `locale`, if any.
    pub fn get(&self, locale: &str) -> Option<&Catalog> {
        self.catalogs.get(locale)
    }

    /// Lists all loaded canonical locale tags in deterministic sorted order.
    pub fn locales(&self) -> Vec<&str> {
        self.catalogs.keys().map(String::as_str).collect()
    }
}

// ------------------------------------------------------------------ UiText trait & CatalogUiText

/// Shell UI text lookup hook (`spec/viz/shell/theme/l10n/NODE.md` Design).
///
/// The application wires this trait to `I18N.CATALOG` (or [`CatalogUiText`]) so `fid-shell` has
/// **zero** code dependency on `I18N.CATALOG`. Every method is infallible during frame rendering
/// (`REQ-VIZ.SHELL.THEME.L10N-005`).
pub trait UiText: Send + Sync {
    /// Looks up `id` in the active locale with deterministic fallback and interpolates `args`.
    /// Never fails a frame or command (`REQ-005`, `AC-4`).
    fn message<'a>(&'a self, id: &MessageId, args: &Args) -> Cow<'a, str>;

    /// Active resolved BCP 47 language tag.
    fn locale(&self) -> &LanguageTag;

    /// Formats a UI-only number using the active locale's rules (`REQ-002`, `AC-2`).
    fn format_ui_number(&self, number: UiNumber) -> String;

    /// Normalizes a locale-formatted decimal input string into a canonical locale-invariant ASCII
    /// decimal string matching `CORE.BUS.UNIT`, with **zero** binary floating-point conversion
    /// (`REQ-VIZ.SHELL.PALETTE.FORMS-004`, `I18N.LOCALE` `REQ-002`/`005`/`006`).
    ///
    /// `raw` is text a person typed, so this goes through [`LocaleRules::parse_typed_decimal`]: a
    /// lone `.` / `,` grouping separator with no decimal separator is refused, never guessed.
    fn parse_locale_decimal(&self, raw: &str) -> Result<String, L10nError> {
        LocaleRules::for_language(self.locale()).parse_typed_decimal(raw)
    }

    /// Active per-language script font fallback chain (`REQ-004`, `AC-5`).
    fn font_fallback_chain(&self) -> FontFallbackChain;

    /// Inline reading direction for the active locale.
    fn text_direction(&self) -> TextDirection {
        self.locale().direction()
    }

    /// Snapshot of recorded localization diagnostics (e.g. `locale.missing_message`).
    fn diagnostics(&self) -> Vec<L10nDiagnostic>;

    /// Drains and returns recorded localization diagnostics.
    fn drain_diagnostics(&self) -> Vec<L10nDiagnostic>;
}

#[derive(Debug, Clone)]
struct CachedEntry {
    text: String,
    plural: BTreeMap<String, String>,
    missing_in_active: bool,
}

struct BundledEnglishShared {
    catalogs: Arc<CatalogSet>,
    locale: LanguageTag,
    rules: LocaleRules,
    fonts: Arc<ScriptFontTable>,
    active_font_chain: Arc<FontFallbackChain>,
    resolved: Arc<BTreeMap<String, CachedEntry>>,
}

fn bundled_english_shared() -> &'static BundledEnglishShared {
    static CACHE: OnceLock<BundledEnglishShared> = OnceLock::new();
    CACHE.get_or_init(|| {
        let catalogs = Arc::new(CatalogSet::bundled_english());
        let locale = LanguageTag::english();
        let rules = LocaleRules::for_language(&locale);
        let fonts = Arc::new(ScriptFontTable::bundled());
        let (active_font_chain, _font_diag) = fonts.resolve(&locale);
        let resolved = Arc::new(build_resolved_cache(&catalogs, &locale));
        BundledEnglishShared {
            catalogs,
            locale,
            rules,
            fonts,
            active_font_chain: Arc::new(active_font_chain),
            resolved,
        }
    })
}

/// High-speed cached [`UiText`] implementation backed by [`CatalogSet`], [`LocaleRules`], and
/// [`ScriptFontTable`].
///
/// Pre-resolves the active locale's fallback chain (`locale -> parent_chain -> en`) into an
/// immutable per-locale lookup table so cache hits with empty [`Args`] perform a lock-free
/// `BTreeMap::get` returning `Cow::Borrowed` in `< 1 µs` (`NODE.md` Performance budget).
pub struct CatalogUiText {
    catalogs: Arc<CatalogSet>,
    locale: LanguageTag,
    rules: LocaleRules,
    fonts: Arc<ScriptFontTable>,
    active_font_chain: Arc<FontFallbackChain>,
    resolved: Arc<BTreeMap<String, CachedEntry>>,
    diagnostics: Mutex<Vec<L10nDiagnostic>>,
}

impl fmt::Debug for CatalogUiText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CatalogUiText")
            .field("locale", &self.locale)
            .field("cached_messages", &self.resolved.len())
            .field("active_font_chain", &self.active_font_chain)
            .finish()
    }
}

impl CatalogUiText {
    fn from_arcs(catalogs: Arc<CatalogSet>, locale: LanguageTag, fonts: Arc<ScriptFontTable>) -> Self {
        let rules = LocaleRules::for_language(&locale);
        let (active_font_chain, font_diag) = fonts.resolve(&locale);
        let resolved = Arc::new(build_resolved_cache(&catalogs, &locale));
        let mut initial_diags = Vec::new();
        if let Some(d) = font_diag {
            initial_diags.push(d);
        }
        Self {
            catalogs,
            locale,
            rules,
            fonts,
            active_font_chain: Arc::new(active_font_chain),
            resolved,
            diagnostics: Mutex::new(initial_diags),
        }
    }

    /// Builds a [`CatalogUiText`] for `locale` with pre-resolved fallback cache.
    pub fn new(catalogs: Arc<CatalogSet>, locale: LanguageTag, fonts: ScriptFontTable) -> Self {
        Self::from_arcs(catalogs, locale, Arc::new(fonts))
    }

    /// Returns a bundled English [`CatalogUiText`] sharing immutable bundled English tables with
    /// an isolated diagnostic buffer.
    pub fn bundled_english() -> Self {
        let shared = bundled_english_shared();
        Self {
            catalogs: Arc::clone(&shared.catalogs),
            locale: shared.locale.clone(),
            rules: shared.rules.clone(),
            fonts: Arc::clone(&shared.fonts),
            active_font_chain: Arc::clone(&shared.active_font_chain),
            resolved: Arc::clone(&shared.resolved),
            diagnostics: Mutex::new(Vec::new()),
        }
    }

    /// Returns a lightweight `Arc<dyn UiText>` for bundled English sharing immutable catalog,
    /// resolved-table, and font data while giving each handle its own isolated diagnostic buffer.
    pub fn bundled_english_arc() -> Arc<dyn UiText> {
        Arc::new(Self::bundled_english())
    }

    /// Rebuilds a fresh [`CatalogUiText`] for `new_locale` (invalidating the lookup cache and
    /// reloading the script font fallback chain within 1 frame, `REQ-004`, `AC-5`).
    pub fn with_locale(&self, new_locale: LanguageTag) -> Self {
        Self::from_arcs(Arc::clone(&self.catalogs), new_locale, Arc::clone(&self.fonts))
    }

    /// Active [`LocaleRules`] used for UI-only numbers.
    pub fn locale_rules(&self) -> &LocaleRules {
        &self.rules
    }

    /// Underlying [`CatalogSet`].
    pub fn catalogs(&self) -> &Arc<CatalogSet> {
        &self.catalogs
    }

    /// Underlying [`ScriptFontTable`].
    pub fn script_fonts(&self) -> &ScriptFontTable {
        &self.fonts
    }

    /// Helper returning a [`LocalizedText`] bound to `id`.
    pub fn message_localized(&self, id: &MessageId, args: &Args) -> LocalizedText {
        let rendered = self.message(id, args);
        LocalizedText::new(id.clone(), rendered.as_ref())
    }

    fn record_diagnostic(&self, diag: L10nDiagnostic) {
        let mut guard = self.diagnostics.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.len() < MAX_DIAGNOSTICS {
            guard.push(diag);
        }
    }

    fn interpolate(&self, template: &str, args: &Args) -> String {
        let mut out = String::with_capacity(template.len() + 16);
        let bytes = template.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            if bytes[i] == b'{' {
                let mut j = i + 1;
                while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                    j += 1;
                }
                if j > i + 1 && bytes.get(j) == Some(&b'}') {
                    let key = &template[i + 1..j];
                    if let Some(arg) = args.get(key) {
                        match arg {
                            MsgArg::Text(s) => out.push_str(&sanitize_untrusted_text(s)),
                            MsgArg::UiNumber(n) => out.push_str(&self.rules.format_ui_number(*n)),
                            MsgArg::KernelValue(kv) => out.push_str(kv.as_str()),
                        }
                        i = j + 1;
                        continue;
                    }
                    out.push_str(&template[i..=j]);
                    i = j + 1;
                    continue;
                }
                out.push_str(&template[i..j]);
                i = j;
                continue;
            }
            let start = i;
            while i < bytes.len() && bytes[i] != b'{' {
                i += 1;
            }
            out.push_str(&template[start..i]);
        }
        out
    }
}

impl UiText for CatalogUiText {
    fn message<'a>(&'a self, id: &MessageId, args: &Args) -> Cow<'a, str> {
        let Some(entry) = self.resolved.get(id.as_str()) else {
            self.record_diagnostic(L10nDiagnostic::missing_message(
                &self.locale,
                id,
                format!("message ID {} missing in {} and all fallback catalogs", id.as_str(), self.locale.as_str()),
            ));
            return Cow::Owned(format!("[{}]", id.as_str()));
        };

        if entry.missing_in_active {
            self.record_diagnostic(L10nDiagnostic::missing_message(
                &self.locale,
                id,
                format!("message ID {} missing in {}; using fallback catalog text", id.as_str(), self.locale.as_str()),
            ));
        }

        if args.is_empty() && entry.plural.is_empty() {
            return Cow::Borrowed(entry.text.as_str());
        }

        let template = select_plural_template(entry, args);
        if args.is_empty() {
            Cow::Borrowed(template)
        } else {
            Cow::Owned(self.interpolate(template, args))
        }
    }

    fn locale(&self) -> &LanguageTag {
        &self.locale
    }

    fn format_ui_number(&self, number: UiNumber) -> String {
        self.rules.format_ui_number(number)
    }

    // Typed text: refuse a lone `.` / `,` grouping separator (`LocaleRules::parse_typed_decimal`).
    fn parse_locale_decimal(&self, raw: &str) -> Result<String, L10nError> {
        self.rules.parse_typed_decimal(raw)
    }

    fn font_fallback_chain(&self) -> FontFallbackChain {
        (*self.active_font_chain).clone()
    }

    fn diagnostics(&self) -> Vec<L10nDiagnostic> {
        let guard = self.diagnostics.lock().unwrap_or_else(PoisonError::into_inner);
        guard.clone()
    }

    fn drain_diagnostics(&self) -> Vec<L10nDiagnostic> {
        let mut guard = self.diagnostics.lock().unwrap_or_else(PoisonError::into_inner);
        std::mem::take(&mut *guard)
    }
}

fn select_plural_template<'a>(entry: &'a CachedEntry, args: &Args) -> &'a str {
    if entry.plural.is_empty() {
        return entry.text.as_str();
    }
    if let Some(MsgArg::UiNumber(UiNumber::Count(n))) = args.get("count") {
        let cat = if *n == 1 { "one" } else { "other" };
        if let Some(t) = entry.plural.get(cat).or_else(|| entry.plural.get("other")) {
            return t.as_str();
        }
    }
    entry.text.as_str()
}

fn build_resolved_cache(catalogs: &CatalogSet, locale: &LanguageTag) -> BTreeMap<String, CachedEntry> {
    let mut resolved = BTreeMap::new();

    // 1. Seed from bundled/loaded English fallback (marked missing_in_active unless active == "en").
    let active_is_en = locale.as_str() == LanguageTag::EN;
    if let Some(en) = catalogs.get(LanguageTag::EN) {
        for (id, entry) in &en.messages {
            resolved.insert(
                id.clone(),
                CachedEntry {
                    text: entry.text.clone(),
                    plural: entry.plural.clone(),
                    missing_in_active: !active_is_en,
                },
            );
        }
    }

    // 2. Overlay parent chain from least specific to most specific (e.g. `zh` -> `zh-Hans` -> `zh-Hans-CN`).
    // Any entry present in the active locale or its parent chain clears `missing_in_active`, except
    // for pseudo-locales where only the exact active pseudo-locale catalog clears `missing_in_active`
    // so missing keys still emit `locale.missing_message` (`REQ-005`, `AC-4`) while returning fallback text.
    let is_pseudo = locale.is_pseudo();
    let chain = locale.parent_chain();
    for tag_str in chain.iter().rev() {
        let missing_in_active = is_pseudo && tag_str != locale.as_str();
        if let Some(cat) = catalogs.get(tag_str) {
            for (id, entry) in &cat.messages {
                resolved.insert(
                    id.clone(),
                    CachedEntry { text: entry.text.clone(), plural: entry.plural.clone(), missing_in_active },
                );
            }
        }
    }

    resolved
}

// ------------------------------------------------------------------ Shared bounded I/O helpers

fn read_regular_file_bounded(path: &Path, max_bytes: usize) -> Result<Vec<u8>, String> {
    let meta = fs::symlink_metadata(path).map_err(|e| format!("cannot inspect file: {e}"))?;
    if meta.file_type().is_symlink() {
        return Err("symbolic links are not allowed".to_string());
    }
    if !meta.is_file() {
        return Err("path must be a regular file".to_string());
    }
    let file = File::open(path).map_err(|e| format!("cannot open file: {e}"))?;
    let mut bytes = Vec::new();
    let cap = (max_bytes as u64).saturating_add(1);
    file.take(cap).read_to_end(&mut bytes).map_err(|e| format!("failed reading file: {e}"))?;
    if bytes.len() > max_bytes {
        return Err(format!("file exceeds {max_bytes} byte limit"));
    }
    Ok(bytes)
}

fn cvalue_is_version_1(val: Option<&CValue>) -> bool {
    match val {
        Some(CValue::Num(n)) => (*n - 1.0).abs() == 0.0,
        Some(CValue::U64(1)) | Some(CValue::I64(1)) => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_tag_parsing_and_canonical_casing() {
        assert_eq!(LanguageTag::parse("en").ok().map(|t| t.as_str().to_string()), Some("en".to_string()));
        assert_eq!(LanguageTag::parse("DE-de").ok().map(|t| t.as_str().to_string()), Some("de-DE".to_string()));
        assert_eq!(
            LanguageTag::parse("zh-hans-cn").ok().map(|t| t.as_str().to_string()),
            Some("zh-Hans-CN".to_string())
        );
        assert_eq!(
            LanguageTag::parse("zh-Hans").ok().and_then(|t| t.script().map(str::to_string)),
            Some("Hans".to_string())
        );
        assert_eq!(
            LanguageTag::parse("zh-Hant").ok().and_then(|t| t.script().map(str::to_string)),
            Some("Hant".to_string())
        );
        assert_eq!(LanguageTag::pseudo().script(), None);
        assert_eq!(
            LanguageTag::parse("zh-Hans-CN").ok().map(|t| t.parent_chain()),
            Some(vec!["zh-Hans-CN".to_string(), "zh-Hans".to_string(), "zh".to_string()])
        );
        assert_eq!(
            LanguageTag::parse("qps-ploc").ok().map(|t| (t.as_str().to_string(), t.is_pseudo())),
            Some(("qps-ploc".to_string(), true))
        );
        assert_eq!(
            LanguageTag::parse("en-x-pseudo").ok().map(|t| (t.as_str().to_string(), t.is_pseudo())),
            Some(("en-x-pseudo".to_string(), true))
        );
        assert_eq!(
            LanguageTag::parse("en-x-pseudo-rtl").ok().map(|t| (t.as_str().to_string(), t.is_pseudo())),
            Some(("en-x-pseudo-rtl".to_string(), true))
        );
        assert_eq!(
            LanguageTag::parse("x-pseudo").ok().map(|t| (t.as_str().to_string(), t.is_pseudo())),
            Some(("x-pseudo".to_string(), true))
        );
        assert_eq!(
            LanguageTag::parse("en-x-pseudo1").ok().map(|t| (t.as_str().to_string(), t.is_pseudo())),
            Some(("en-x-pseudo1".to_string(), false))
        );
        assert_eq!(
            LanguageTag::parse("en-x-pseudos").ok().map(|t| (t.as_str().to_string(), t.is_pseudo())),
            Some(("en-x-pseudos".to_string(), false))
        );
        assert_eq!(
            LanguageTag::parse("x-pseudo1").ok().map(|t| (t.as_str().to_string(), t.is_pseudo())),
            Some(("x-pseudo1".to_string(), false))
        );
        assert_eq!(LanguageTag::parse("ar").ok().map(|t| t.direction()), Some(TextDirection::Rtl));
        assert_eq!(LanguageTag::parse("ja").ok().map(|t| t.direction()), Some(TextDirection::Ltr));

        for bad in ["", "e", "en--us", "-en", "en-", "en_US", "123", "en!", "en-x", "toolongprimary", "en-123456789"] {
            assert!(LanguageTag::parse(bad).is_err(), "expected invalid tag for {bad:?}");
        }
    }

    #[test]
    fn language_setting_aliases_and_resolution() {
        assert_eq!(LanguageSetting::parse("system").ok(), Some(LanguageSetting::System));
        assert_eq!(LanguageSetting::parse("pseudo").ok(), Some(LanguageSetting::Tag(LanguageTag::pseudo())));
        assert_eq!(
            LanguageSetting::System
                .resolve(&LanguageTag::parse("de").ok().unwrap_or_else(LanguageTag::english))
                .as_str(),
            "de"
        );
        assert!(LanguageSetting::parse("not a tag").is_err());
    }

    #[test]
    fn german_point_count_and_verbatim_kernel_value() {
        let de = LanguageTag::parse("de").ok().unwrap_or_else(LanguageTag::english);
        let rules = LocaleRules::for_language(&de);
        assert_eq!(rules.format_ui_number(UiNumber::Count(1_234_567)), "1.234.567");
        assert_eq!(rules.format_ui_number(UiNumber::Decimal { value: 1234.5, decimals: 2 }), "1.234,50");
        assert_eq!(rules.format_ui_number(UiNumber::Decimal { value: -0.0001, decimals: 2 }), "0,00");

        let kv = KernelFormattedValue::from_kernel_string("-0.0120");
        assert_eq!(kv.ok().map(|k| k.as_str().to_string()), Some("-0.0120".to_string()));
        assert!(KernelFormattedValue::from_kernel_string("not-a-number").is_err());
        assert!(KernelFormattedValue::from_kernel_string("12,345").is_err());
    }

    #[test]
    fn interpolate_is_linear_time_on_hostile_open_brace_flood_and_preserves_edge_cases() {
        let ui = CatalogUiText::bundled_english();
        let args = Args::new().with_ui_number("count", UiNumber::Count(7)).with_text("a", "{b}").with_text("b", "BAD");

        assert_eq!(ui.interpolate("{{{count}}}", &args), "{{7}}");
        assert_eq!(ui.interpolate("{foo{count}", &args), "{foo7");
        assert_eq!(ui.interpolate("{missing}{}{{}}{a}", &args), "{missing}{}{{}}{b}");
        assert_eq!(ui.interpolate("要素{count}件 {日本語} {x日本語}", &args), "要素7件 {日本語} {x日本語}");

        let flood_len = 65_536usize;
        let mut flood_unmatched = "{".repeat(flood_len);
        flood_unmatched.push('}');
        let start = std::time::Instant::now();
        let out_unmatched = ui.interpolate(&flood_unmatched, &args);
        assert_eq!(out_unmatched, flood_unmatched);

        let mut flood_matched = "{".repeat(flood_len);
        flood_matched.push_str("{count}}");
        let out_matched = ui.interpolate(&flood_matched, &args);
        let expected_matched = format!("{}7}}", "{".repeat(flood_len));
        assert_eq!(out_matched, expected_matched);
        assert!(
            start.elapsed().as_secs() < 2,
            "interpolate took unexpectedly long on 64 KiB brace flood: {:?}",
            start.elapsed()
        );
    }

    #[test]
    fn parse_decimal_classifies_nbsp_separators_and_out_of_range_bounds() {
        let en = LocaleRules::for_language(&LanguageTag::english());
        let de = LocaleRules::for_language(&LanguageTag::parse("de").ok().unwrap_or_else(LanguageTag::english));
        let fr = LocaleRules::for_language(&LanguageTag::parse("fr").ok().unwrap_or_else(LanguageTag::english));

        // French narrow NBSP (`U+202F`) is valid in `fr` and ambiguous (`locale.ambiguous_number`) in `en`/`de`.
        assert_eq!(fr.parse_decimal("1\u{202f}234,5").ok().as_deref(), Some("1234.5"));
        for (name, rules) in [("en", &en), ("de", &de)] {
            let err = rules.parse_decimal("1\u{202f}234,5").err();
            assert!(
                matches!(err, Some(L10nError::AmbiguousNumber(_))),
                "{name} must classify U+202F in mantissa as AmbiguousNumber, got {err:?}"
            );
            assert_eq!(err.as_ref().map(L10nError::code), Some("locale.ambiguous_number"));
        }

        // Regular NBSP (`U+00A0`) in mantissa is ambiguous (`locale.ambiguous_number`) across `fr`/`en`/`de`.
        for (name, rules) in [("fr", &fr), ("en", &en), ("de", &de)] {
            let err = rules.parse_decimal("1\u{00a0}234,5").err();
            assert!(
                matches!(err, Some(L10nError::AmbiguousNumber(_))),
                "{name} must classify U+00A0 in mantissa as AmbiguousNumber, got {err:?}"
            );
            assert_eq!(err.as_ref().map(L10nError::code), Some("locale.ambiguous_number"));
        }

        // NBSP / narrow NBSP inside exponent is syntax-invalid (`InvalidNumber`), never ambiguous.
        for (name, rules) in [("fr", &fr), ("en", &en), ("de", &de)] {
            for bad_exp in ["1e\u{202f}2", "1e\u{00a0}2", "1e+\u{202f}2"] {
                let err = rules.parse_decimal(bad_exp).err();
                assert!(
                    matches!(err, Some(L10nError::InvalidNumber(_))),
                    "{name} must classify {bad_exp:?} as InvalidNumber, got {err:?}"
                );
            }
        }

        // ASCII whitespace remains syntax-invalid (`InvalidNumber`).
        assert!(matches!(en.parse_decimal("1 234.5"), Err(L10nError::InvalidNumber(_))));

        // CORE.BUS.UNIT byte, significant-digit, and exponent limits return `NumberOutOfRange`.
        let sixty_five_digits = format!("1{}", "0".repeat(64));
        let too_many_bytes = format!("0.{}1", "0".repeat(MAX_DECIMAL_LITERAL_BYTES));
        for raw in ["1e401", "1e-401", sixty_five_digits.as_str(), too_many_bytes.as_str()] {
            let err = en.parse_decimal(raw).err();
            assert!(
                matches!(err, Some(L10nError::NumberOutOfRange(_))),
                "expected NumberOutOfRange for {raw:?}, got {err:?}"
            );
            assert_eq!(err.as_ref().map(L10nError::code), Some("locale.number_out_of_range"));
        }
    }
}
