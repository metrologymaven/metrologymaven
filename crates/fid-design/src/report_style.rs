//! Validate `report/style.json` (UX.REPORT.STYLE). The format tag is metadata.
//! Every style field is a whole token reference. A screen typography token supplies
//! the face and weight, while its pixel size is superseded by the print size in pt.
//! Outcome text is a localisable status key paired with the corresponding state icon.

mod balloon;

use crate::finding::{read_text, Finding};
use crate::print::{CheckReport, Tokens};
use crate::review::{self, guard::value_defect, Kind};
use crate::status::{glyph_id, text_id};
use crate::tokens::wcag::{parse_hex, relative_luminance};
use fid_canon::CValue;
use fid_design_pkg::tokens::parse_alias;
use std::collections::BTreeMap;
use std::path::Path;

pub const REPORT_FORMAT: &str = "fid-design-report-style-check@1";
pub const STYLE_FILE: &str = "report/style.json";
const MAX_BYTES: usize = 1024 * 1024;
const SCHEMA: &str = "RSTYLE-SCHEMA";
const LITERAL: &str = "RSTYLE-LITERAL";
const TOKEN: &str = "RSTYLE-TOKEN";
const ROLE: &str = "RSTYLE-ROLE";
const SIZE: &str = "RSTYLE-SIZE";
const GREYSCALE: &str = "RSTYLE-GREYSCALE";
const ROLES: [&str; 8] =
    ["title", "heading", "body", "table.header", "table.body", "footnote", "balloon.number", "characteristic.id"];
const OUTCOMES: [&str; 4] = ["CONFORMS", "NONCONFORMS", "INDETERMINATE", "NOT_DECIDABLE"];
type Object = BTreeMap<String, CValue>;

/// An unreadable input is a tool error. Malformed or incomplete styles are findings.
pub fn check(root: &Path) -> Result<CheckReport, String> {
    let tokens = Tokens::load(root)?;
    let path = root.join(STYLE_FILE);
    if review::kind(root, STYLE_FILE)? != Kind::File {
        return Err(format!("{} must be a regular file", path.display()));
    }
    let text = read_text(&path, MAX_BYTES as u64)?;
    let mut findings = validate(&text, &tokens);
    balloon::check(root, &tokens, &mut findings)?;
    Ok(CheckReport::new(REPORT_FORMAT, findings))
}

fn validate(text: &str, tokens: &Tokens) -> Vec<Finding> {
    let mut check = Check { tokens, findings: Vec::new() };
    match fid_canon::parse_with_limits(text.as_bytes(), MAX_BYTES, 16) {
        Err(_) => check.findings.push(Finding::new(SCHEMA, STYLE_FILE, "invalid JSON or excessive nesting")),
        Ok(style) => {
            if let Some(defect) = value_defect(&style) {
                check.findings.push(Finding::new(SCHEMA, STYLE_FILE, format!("refused text at {defect}")));
            } else {
                check.style(&style);
            }
        }
    }
    check.findings
}

struct Check<'a> {
    tokens: &'a Tokens,
    findings: Vec<Finding>,
}

impl<'a> Check<'a> {
    fn style(&mut self, value: &CValue) {
        let Some(top) = self.object(Some(value), STYLE_FILE, &["format", "roles", "table", "outcomes"]) else {
            return;
        };
        if !matches!(top.get("format"), Some(CValue::Str(s)) if s == "report-style@1") {
            self.findings.push(Finding::new(SCHEMA, "format", "expected report-style@1"));
        }
        if let Some(roles) = self.object(top.get("roles"), "roles", &ROLES) {
            for role in ROLES {
                if let Some(value) = roles.get(role) {
                    self.role(role, value);
                } else {
                    self.findings.push(Finding::new(ROLE, role, "required text role missing"));
                }
            }
        }
        let fields = ["rule", "header_rule", "rule_colour", "header_fill", "zebra"];
        if let Some(table) = self.object(top.get("table"), "table", &fields) {
            for key in ["rule", "header_rule"] {
                self.points(table, "table", key, 0);
            }
            for key in ["rule_colour", "header_fill", "zebra"] {
                self.colour(table, "table", key);
            }
        }
        if let Some(outcomes) = self.object(top.get("outcomes"), "outcomes", &OUTCOMES) {
            self.outcomes(outcomes);
        }
    }

    // Only declared fields can reach the style consumer. The field readers below
    // distinguish missing roles from missing properties and bad references.
    fn object<'v>(&mut self, value: Option<&'v CValue>, name: &str, allowed: &[&str]) -> Option<&'v Object> {
        let Some(CValue::Obj(obj)) = value else {
            self.findings.push(Finding::new(SCHEMA, name, "expected an object"));
            return None;
        };
        if obj.keys().any(|k| !allowed.contains(&k.as_str())) {
            self.findings.push(Finding::new(SCHEMA, name, "unexpected field"));
        }
        Some(obj)
    }

    fn field(&mut self, obj: &Object, name: &str, key: &str) -> Option<&'a CValue> {
        let path = format!("{name}.{key}");
        let Some(value) = obj.get(key) else {
            self.findings.push(Finding::new(SCHEMA, path, "required field missing"));
            return None;
        };
        let reference = match value {
            CValue::Str(s) if parse_alias(s).is_some() => s,
            _ => {
                self.findings.push(Finding::new(LITERAL, path, "expected a whole token reference"));
                return None;
            }
        };
        let expected = match key {
            "font" => "typography",
            "size" | "rule" | "header_rule" => "dimension",
            "glyph" | "text" | "pattern" => "string",
            _ => "color",
        };
        if ["{print.", "{type.", "{sem."].iter().any(|&prefix| reference.starts_with(prefix)) {
            if let Some(token) = self.tokens.resolve_typed(reference, expected) {
                return Some(token);
            }
        }
        self.findings.push(Finding::new(TOKEN, path, format!("expected a resolved {expected} token")));
        None
    }

    fn role(&mut self, role: &str, value: &CValue) {
        let Some(obj) = self.object(Some(value), role, &["font", "size", "colour"]) else { return };
        if let Some(font) = self.field(obj, role, "font") {
            if !valid_typography(self.tokens, font) {
                self.findings.push(Finding::new(TOKEN, format!("{role}.font"), "expected a typography token"));
            }
        }
        let minimum = match role {
            "body" | "balloon.number" => 8,
            "table.header" | "table.body" => 7,
            _ => 0,
        };
        self.points(obj, role, "size", minimum);
        self.colour(obj, role, "colour");
    }

    fn points(&mut self, obj: &Object, name: &str, key: &str, minimum: u32) {
        let Some(value) = self.field(obj, name, key) else { return };
        let subject = if key == "size" { name.to_owned() } else { format!("{name}.{key}") };
        if !matches!(value, CValue::Str(s) if valid_points(s, minimum)) {
            let required = if minimum == 0 { "positive pt value".into() } else { format!("at least {minimum} pt") };
            self.findings.push(Finding::new(SIZE, subject, required));
        }
    }

    fn colour(&mut self, obj: &Object, name: &str, key: &str) -> Option<f64> {
        let value = self.field(obj, name, key)?;
        if let CValue::Str(s) = value {
            if let Some(rgb) = parse_hex(s) {
                return Some(relative_luminance(rgb));
            }
        }
        self.findings.push(Finding::new(TOKEN, format!("{name}.{key}"), "expected opaque sRGB"));
        None
    }

    fn outcomes(&mut self, outcomes: &Object) {
        let mut fills: Vec<(&str, &CValue, f64)> = Vec::new();
        for outcome in OUTCOMES {
            let fields = ["glyph", "text", "pattern", "fill", "ink"];
            let Some(obj) = self.object(outcomes.get(outcome), outcome, &fields) else { continue };
            let state = outcome.to_ascii_lowercase().replace('_', "-");
            for (key, cue) in [("glyph", glyph_id(&state)), ("text", text_id(&state))] {
                if let Some(actual) = self.field(obj, outcome, key) {
                    if !matches!(actual, CValue::Str(s) if *s == cue) {
                        self.findings.push(Finding::new(TOKEN, format!("{outcome}.{key}"), format!("expected {cue}")));
                    }
                }
            }
            self.colour(obj, outcome, "ink");
            let fill = self.colour(obj, outcome, "fill");
            let Some(pattern) = self.field(obj, outcome, "pattern") else { continue };
            if !matches!(pattern, CValue::Str(s) if s.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
                && s.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-'))
            {
                self.findings.push(Finding::new(
                    TOKEN,
                    format!("{outcome}.pattern"),
                    "expected a fill pattern identifier",
                ));
                continue;
            }
            if let Some(luminance) = fill {
                for &(other, other_pattern, other_luminance) in &fills {
                    if pattern == other_pattern && too_close(luminance, other_luminance) {
                        self.findings.push(Finding::new(
                            GREYSCALE,
                            format!("{other}/{outcome}"),
                            "same pattern and luminance difference below 20%",
                        ));
                    }
                }
                fills.push((outcome, pattern, luminance));
            }
        }
    }
}

fn too_close(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.20
}

/// Typography composites may use whole aliases for either component. Check
/// declared types before interpreting their values, then use the same family
/// and weight constraints as the screen typography checker.
pub(crate) fn valid_typography(tokens: &Tokens, font: &CValue) -> bool {
    let CValue::Obj(style) = font else { return false };
    let component = |field: &str, scalar: &str| match style.get(field)? {
        CValue::Str(s) if s.contains(['{', '}']) => {
            tokens.resolve_typed(s, field).or_else(|| tokens.resolve_typed(s, scalar))
        }
        literal => Some(literal),
    };
    let Some(CValue::Str(family)) = component("fontFamily", "string") else { return false };
    let Some(CValue::Num(weight)) = component("fontWeight", "number") else { return false };
    !family.is_empty()
        && family.len() <= 128
        && family == family.trim()
        && !family.contains(['{', '}'])
        && review::guard::defects(family).is_empty()
        && weight.fract() == 0.0
        && (100.0..=900.0).contains(weight)
}

// Point floors are whole numbers. Compare the whole part exactly, so an
// arbitrarily long fraction just below a boundary cannot round up to pass.
pub(crate) fn valid_points(s: &str, minimum: u32) -> bool {
    let Some(amount) = s.strip_suffix("pt") else { return false };
    let whole = match amount.split_once('.') {
        Some((whole, frac)) if !frac.is_empty() && frac.bytes().all(|c| c.is_ascii_digit()) => whole,
        Some(_) => return false,
        None => amount,
    };
    (whole.len() == 1 || !whole.starts_with('0'))
        && whole.bytes().all(|c| c.is_ascii_digit())
        && whole.parse::<u32>().is_ok_and(|n| n >= minimum)
        && amount.bytes().any(|c| matches!(c, b'1'..=b'9'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn root(rel: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(rel)
    }

    #[test]
    fn shipped_style_and_icon_cues_agree() -> Result<(), String> {
        let design = root("design");
        let report = check(&design)?;
        assert!(report.findings.is_empty(), "{:?}", report.findings);
        for outcome in OUTCOMES {
            let id = glyph_id(&outcome.to_ascii_lowercase().replace('_', "-"));
            assert!(design.join(format!("icons/svg/{id}.16.svg")).is_file(), "{id}");
        }
        Ok(())
    }

    #[test]
    fn negative_roots_isolate_the_expected_finding() -> Result<(), String> {
        for (case, code, subject) in [
            ("literal", LITERAL, "CONFORMS.fill"),
            ("tiny-table", SIZE, "table.body"),
            ("grey-clash", GREYSCALE, "INDETERMINATE/NOT_DECIDABLE"),
        ] {
            let report = check(&root("fixtures/ux/report/style").join(case))?;
            assert_eq!(report.exit_code(), 1);
            let findings: Vec<_> = report.findings.iter().map(|f| (f.code, f.subject.as_str())).collect();
            assert_eq!(findings, [(code, subject)], "{case}");
        }
        Ok(())
    }

    #[test]
    fn missing_roles_bad_tokens_and_swapped_status_icons_are_refused() -> Result<(), String> {
        let fixture = root("fixtures/ux/report/style/literal");
        let tokens = Tokens::load(&fixture)?;
        let valid = read_text(&fixture.join(STYLE_FILE), MAX_BYTES as u64)?.replace("#000000", "{sem.status.conforms}");
        assert!(validate(&valid, &tokens).is_empty());
        for (needle, replacement, code) in [
            ("report-style@1", "report-style@2", SCHEMA),
            ("\"footnote\"", "\"unknown\"", ROLE),
            ("{sem.shade}", "{sem.missing}", TOKEN),
            ("{type.body.light}", "{sem.paper}", TOKEN),
            ("{print.glyph.conforms}", "{print.glyph.nonconforms}", TOKEN),
            ("{print.text.indeterminate}", "Indeterminate", LITERAL),
            ("{print.pattern.conforms}", "{print.pattern.nonconforms}", GREYSCALE),
        ] {
            let findings = validate(&valid.replace(needle, replacement), &tokens);
            assert!(findings.iter().any(|f| f.code == code), "{needle}: {findings:?}");
        }
        // A common pattern is valid when fill luminances are far enough apart.
        let distinct = valid
            .replace("{print.pattern.conforms}", "{print.pattern.nonconforms}")
            .replace("{sem.status.conforms}", "{sem.paper}");
        assert!(validate(&distinct, &tokens).is_empty());
        Ok(())
    }

    #[test]
    fn typography_components_resolve_by_type_and_reject_malformed_aliases() -> Result<(), Box<dyn std::error::Error>> {
        use fid_design_pkg::{tokens::collect, Package};

        let source = r##"{
            "type": {
                "face": {"$type":"typography","$value":{"fontFamily":"FACE","fontWeight":WEIGHT}},
                "family": {"$type":"fontFamily","$value":"IBM Plex Sans"},
                "medium": {"$type":"fontWeight","$value":500},
                "regular": {"$type":"number","$value":400},
                "wrong": {"$type":"string","$value":400}
            },
            "print": {"size":{"body":{"$type":"dimension","$value":"10pt"}}},
            "sem": {"ink":{"$type":"color","$value":"#101010"}}
        }"##;
        let role = fid_canon::parse(br#"{"font":"{type.face}","size":"{print.size.body}","colour":"{sem.ink}"}"#)?;
        for (family, weight, valid) in [
            ("IBM Plex Sans", "400", true),
            ("{type.family}", r#""{type.medium}""#, true),
            ("{type.family}", r#""{type.regular}""#, true),
            ("{print.size.body}", "400", false),
            ("{type.missing} extra", "400", false),
            ("IBM Plex Sans ", "400", false),
            ("IBM Plex Sans", r#""{type.wrong}""#, false),
            ("IBM Plex Sans", r#""{type.medium} extra""#, false),
            ("IBM Plex Sans", "400.5", false),
            ("IBM Plex Sans", "901", false),
        ] {
            let json = source.replace("FACE", family).replace("WEIGHT", weight);
            let mut pkg = Package::default();
            let mut entries = Vec::new();
            collect("test.tokens.json", &fid_canon::parse(json.as_bytes())?, &mut entries, &mut pkg.findings);
            pkg.tokens = entries.into_iter().map(|token| (token.name.clone(), token)).collect();
            let tokens = Tokens::from_package(pkg);
            let mut check = Check { tokens: &tokens, findings: Vec::new() };
            check.role("body", &role);
            let errors: Vec<_> = check.findings.iter().map(|f| (f.code, f.subject.as_str())).collect();
            let expected = if valid { vec![] } else { vec![(TOKEN, "body.font")] };
            assert_eq!(errors, expected, "{family} {weight}");
        }
        Ok(())
    }

    #[test]
    fn exact_size_and_luminance_boundaries() {
        assert!(valid_points("8.0pt", 8));
        assert!(valid_points("7pt", 7));
        assert!(valid_points("0.5pt", 0));
        assert!(!valid_points("7.999999999999999999pt", 8));
        for invalid in ["0pt", "00.3pt", "-1pt", "8px", "8", "1e2pt", "8.pt", " 8pt"] {
            assert!(!valid_points(invalid, 0), "{invalid}");
        }
        assert!(too_close(0.19999, 0.0));
        assert!(!too_close(0.0, 0.2));
    }
}
