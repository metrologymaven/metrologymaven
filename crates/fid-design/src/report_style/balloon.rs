//! Balloon section of report-style-check (UX.REPORT.BALLOON).
//! Geometry is expressed in whole percentages of the printed digit height.

use super::{valid_points, Object};
use crate::finding::{read_text, Finding};
use crate::print::Tokens;
use crate::review::{self, guard::value_defect, Kind};
use fid_canon::CValue;
use std::collections::BTreeSet;
use std::path::Path;

const FILE: &str = "report/balloon.json";
const MAX_BYTES: usize = 64 * 1024;
const SCHEMA: &str = "BALLOON-SCHEMA";
const SIZE: &str = "BALLOON-SIZE";
const CLEARANCE: &str = "BALLOON-CLEARANCE";
const STATE_CUE: &str = "BALLOON-STATE-CUE";
const STATES: [&str; 3] = ["normal", "nonconforming", "not_measured"];

pub(super) fn check(root: &Path, tokens: &Tokens, findings: &mut Vec<Finding>) -> Result<(), String> {
    match review::kind(root, FILE)? {
        Kind::Missing => findings.push(Finding::new(SCHEMA, FILE, "missing balloon style")),
        Kind::File => validate(&read_text(&root.join(FILE), MAX_BYTES as u64)?, tokens, findings),
        Kind::Dir | Kind::Other => return Err(format!("{FILE} must be a regular file")),
    }
    Ok(())
}

fn object<'a>(value: Option<&'a CValue>, keys: &[&str]) -> Option<&'a Object> {
    let CValue::Obj(fields) = value? else { return None };
    (fields.len() == keys.len() && keys.iter().all(|key| fields.contains_key(*key))).then_some(fields)
}

fn text<'a>(fields: &'a Object, key: &str) -> Option<&'a str> {
    match fields.get(key)? {
        CValue::Str(value) => Some(value),
        _ => None,
    }
}

fn weight(tokens: &Tokens, value: Option<&str>) -> bool {
    value.is_some_and(|reference| {
        reference.starts_with("{print.rule.")
            && matches!(tokens.resolve_typed(reference, "dimension"), Some(CValue::Str(s)) if valid_points(s, 0))
    })
}

fn percentage(value: &str) -> Option<u32> {
    let digits = value.strip_suffix('%')?;
    if digits.starts_with('0') || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

fn validate(input: &str, tokens: &Tokens, findings: &mut Vec<Finding>) {
    let Ok(value) = fid_canon::parse_with_limits(input.as_bytes(), MAX_BYTES, 8) else {
        findings.push(Finding::new(SCHEMA, FILE, "invalid JSON or excessive nesting"));
        return;
    };
    if let Some(defect) = value_defect(&value) {
        findings.push(Finding::new(SCHEMA, FILE, format!("refused text at {defect}")));
        return;
    }
    let keys = ["format", "shape", "number", "outline_weight", "leader", "clearance", "states"];
    let Some(style) = object(Some(&value), &keys) else {
        findings.push(Finding::new(SCHEMA, FILE, "invalid balloon fields"));
        return;
    };
    if text(style, "format") != Some("balloon-style@1") || text(style, "shape") != Some("rounded-rectangle") {
        findings.push(Finding::new(SCHEMA, FILE, "expected balloon-style@1 with a rounded rectangle"));
    }
    if !weight(tokens, text(style, "outline_weight")) {
        findings.push(Finding::new(SCHEMA, "outline_weight", "expected a positive print rule weight"));
    }
    if let Some(number) = object(style.get("number"), &["role", "format", "size"]) {
        if text(number, "role") != Some("balloon.number") || text(number, "format") != Some("decimal") {
            findings.push(Finding::new(SCHEMA, "number", "expected decimal digits in the balloon.number role"));
        }
        let valid = text(number, "size").is_some_and(|size| {
            if size.starts_with("{print.size.") {
                matches!(tokens.resolve_typed(size, "dimension"), Some(CValue::Str(s)) if valid_points(s, 8))
            } else {
                valid_points(size, 8)
            }
        });
        if !valid {
            findings.push(Finding::new(SIZE, "number.size", "expected a print size of at least 8 pt"));
        }
    } else {
        findings.push(Finding::new(SCHEMA, "number", "expected a role, format and size"));
    }
    let leader = object(style.get("leader"), &["weight", "terminator"]);
    if !leader.is_some_and(|fields| {
        weight(tokens, text(fields, "weight")) && matches!(text(fields, "terminator"), Some("dot" | "arrowhead"))
    }) {
        findings.push(Finding::new(SCHEMA, "leader", "expected a positive rule weight and a dot or arrowhead"));
    }
    let gaps = ["outline", "between_balloons", "to_other_leader"];
    if let Some(clearance) = object(style.get("clearance"), &gaps) {
        for gap in gaps {
            let minimum = if gap == "outline" { 25 } else { 1 };
            if text(clearance, gap).and_then(percentage).is_none_or(|n| n < minimum) {
                findings.push(Finding::new(
                    CLEARANCE,
                    format!("clearance.{gap}"),
                    format!("expected at least {minimum}% of digit height in whole percent"),
                ));
            }
        }
    } else {
        findings.push(Finding::new(CLEARANCE, "clearance", "set the outline, inter-balloon and leader gaps"));
    }
    check_states(style.get("states"), findings);
}

fn check_states(value: Option<&CValue>, findings: &mut Vec<Finding>) {
    let Some(states) = object(value, &STATES) else {
        findings.push(Finding::new(STATE_CUE, "states", "expected normal, nonconforming and not_measured"));
        return;
    };
    let mut outlines = BTreeSet::new();
    let mut labels = BTreeSet::new();
    for state in STATES {
        let Some(fields) = object(states.get(state), &["outline", "text"]) else {
            findings.push(Finding::new(STATE_CUE, state, "expected an outline and text"));
            continue;
        };
        let outline = text(fields, "outline");
        if !matches!(outline, Some("solid" | "double" | "dashed" | "dotted")) || !outlines.insert(outline) {
            findings.push(Finding::new(STATE_CUE, state, "each state needs a distinct outline pattern"));
        }
        let label =
            text(fields, "text").unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
        if !label.chars().any(char::is_alphabetic) || label.contains(['#', '{', '}']) || !labels.insert(label) {
            findings.push(Finding::new(STATE_CUE, state, "each state needs distinct, visible text"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STYLE: &str = include_str!("../../../../design/report/balloon.json");
    const SMALL: &str = include_str!("../../../../fixtures/ux/report/balloon/small.json");

    fn root() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../design")
    }

    fn codes(input: &str, tokens: &Tokens) -> Vec<&'static str> {
        let mut findings = Vec::new();
        validate(input, tokens, &mut findings);
        findings.into_iter().map(|f| f.code).collect()
    }

    #[test]
    fn absent_balloon_is_reported_even_after_another_style_error() -> Result<(), String> {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ux/report/balloon");
        let mut findings = vec![Finding::new("RSTYLE-SCHEMA", "report/style.json", "invalid style")];
        check(&dir, &Tokens::load(&dir)?, &mut findings)?;
        assert_eq!(findings.len(), 2);
        assert!(findings.iter().any(|f| f.code == SCHEMA && f.subject == FILE));
        Ok(())
    }

    #[test]
    fn ac1_shipped_style_and_ac2_small_number() -> Result<(), String> {
        let report = super::super::check(&root())?;
        assert_eq!(report.exit_code(), 0, "{:?}", report.findings);
        let tokens = Tokens::load(&root())?;
        assert_eq!(codes(SMALL, &tokens), [SIZE]);
        for size in ["8pt", "{print.size.footnote}"] {
            assert!(codes(&SMALL.replace("7pt", size), &tokens).is_empty());
        }
        for size in ["7.999999999999999999pt", "8px", "-8pt", "8e1pt", "{print.text.conforms}", "{print.size.missing}"]
        {
            assert_eq!(codes(&SMALL.replace("7pt", size), &tokens), [SIZE], "{size}");
        }
        Ok(())
    }

    #[test]
    fn clearances_leaders_and_state_cues_are_independently_required() -> Result<(), String> {
        let tokens = Tokens::load(&root())?;
        for (from, to, code) in [
            ("25%", "24%", CLEARANCE),
            ("25%", "4294967296%", CLEARANCE),
            ("50%", "0%", CLEARANCE),
            ("to_other_leader", "to_own_leader", CLEARANCE),
            ("dot", "none", SCHEMA),
            ("{print.rule.hairline}", "{print.size.body}", SCHEMA),
            ("{print.rule.standard}", "0pt", SCHEMA),
            ("double", "solid", STATE_CUE),
            ("Not measured", " NORMAL ", STATE_CUE),
            ("Not measured", " ", STATE_CUE),
            ("Not measured", "#ff9900", STATE_CUE),
            ("Not measured", "{sem.status.conforms}", STATE_CUE),
            ("nonconforming", "missing", STATE_CUE),
        ] {
            assert_eq!(codes(&STYLE.replacen(from, to, 1), &tokens), [code], "{from} -> {to}");
        }
        Ok(())
    }

    #[test]
    fn rejects_malformed_and_untrusted_style_inputs() -> Result<(), String> {
        let tokens = Tokens::load(&root())?;
        for input in [
            "{".to_string(),
            STYLE.replacen('{', r##"{"colour":"#000000","##, 1),
            STYLE.replace("Normal", "ab\u{202e}cd"),
            format!("{}0{}", "[".repeat(12), "]".repeat(12)),
            " ".repeat(MAX_BYTES + 1),
        ] {
            assert_eq!(codes(&input, &tokens), [SCHEMA]);
        }
        Ok(())
    }
}
