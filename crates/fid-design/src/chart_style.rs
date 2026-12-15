//! Offline validation of the five printed chart styles (UX.REPORT.CHART).
//! Compare the resolved cues, including aliases inside a composite token. Two
//! different token names alone do not distinguish marks in a greyscale print.

use crate::finding::{read_text, Finding};
use crate::palettes::{parse_ref, CATALOGUE_FILE, CATALOGUE_FORMAT};
use crate::print::{CheckReport, Tokens};
use crate::report_style::{valid_points, valid_typography};
use crate::review::{self, guard, Kind};
use crate::tokens::wcag::parse_hex;
use fid_canon::CValue;
use fid_design_pkg::tokens::parse_alias;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

pub const REPORT_FORMAT: &str = "fid-design-chart-style-check@1";
pub const SCHEMA: &str = "CHART-SCHEMA";
pub const LITERAL: &str = "CHART-LITERAL";
pub const MISSING: &str = "CHART-ELEMENT-MISSING";
pub const LINE_CUE: &str = "CHART-LINE-CUE";
pub const PALETTE: &str = "CHART-PALETTE-UNKNOWN";
pub const VALUES: &str = "CHART-VALUES-FROM";

const KINDS: [&str; 5] = ["control", "run", "histogram", "capability", "cmap-snapshot"];
const ELEMENTS: [&str; 10] = [
    "axis",
    "tick",
    "label",
    "grid",
    "data_line",
    "point_marker",
    "out_of_limit_marker",
    "control_limit",
    "specification_limit",
    "nominal",
];
const LEGEND: [(&str, &str); 6] = [
    ("palette_id", "palette.id"),
    ("palette_version", "palette.version"),
    ("unit", "rpt.unit"),
    ("bin_edges", "rpt.bin_edges"),
    ("under_swatch", "palette.under"),
    ("over_swatch", "palette.over"),
];
const MAX_BYTES: usize = 256 * 1024;
type Fields = BTreeMap<String, CValue>;

fn read(root: &Path, path: &str, findings: &mut Vec<Finding>) -> Result<Option<Fields>, String> {
    match review::kind(root, path)? {
        Kind::Missing => {
            findings.push(Finding::new(MISSING, path, "missing required file"));
            return Ok(None);
        }
        Kind::File => {}
        Kind::Dir | Kind::Other => return Err(format!("{path} is not a regular file")),
    }
    let input = read_text(&root.join(path), MAX_BYTES as u64)?;
    match fid_canon::parse_with_limits(input.as_bytes(), MAX_BYTES, 16) {
        Ok(value) => {
            if let Some(reason) = guard::value_defect(&value) {
                findings.push(Finding::new(SCHEMA, path, format!("text refused at {reason}")));
            } else if let CValue::Obj(fields) = value {
                return Ok(Some(fields));
            } else {
                findings.push(Finding::new(SCHEMA, path, "expected a JSON object"));
            }
        }
        Err(e) => findings.push(Finding::new(SCHEMA, path, format!("invalid JSON ({})", e.code()))),
    }
    Ok(None)
}

fn string(value: &CValue) -> Option<&str> {
    if let CValue::Str(s) = value {
        Some(s)
    } else {
        None
    }
}

fn catalogue(root: &Path, findings: &mut Vec<Finding>) -> Result<BTreeSet<String>, String> {
    let mut refs = BTreeSet::new();
    let Some(fields) = read(root, CATALOGUE_FILE, findings)? else { return Ok(refs) };
    if fields.get("format").and_then(string) == Some(CATALOGUE_FORMAT) {
        if let Some(CValue::Arr(items)) = fields.get("palettes") {
            for id in items.iter().filter_map(string).filter(|s| parse_ref(s).is_some()) {
                refs.insert(id.to_owned());
            }
            if !refs.is_empty() && refs.len() == items.len() {
                return Ok(refs);
            }
        }
    }
    findings.push(Finding::new(SCHEMA, CATALOGUE_FILE, "expected a catalogue of distinct versioned palette IDs"));
    Ok(refs)
}

/// One resolved element. Its component fields may themselves be whole aliases.
struct Element<'a> {
    fields: &'a Fields,
    tokens: &'a Tokens,
}

impl Element<'_> {
    fn get(&self, key: &str) -> Option<&CValue> {
        match self.fields.get(key)? {
            CValue::Str(s) if s.contains(['{', '}']) => {
                let ty = match key {
                    "ink" => "color",
                    "width" | "size" => "dimension",
                    "face" => "typography",
                    _ => "string",
                };
                self.tokens.resolve_typed(s, ty)
            }
            other => Some(other),
        }
    }

    fn text(&self, key: &str) -> Option<&str> {
        self.get(key).and_then(string)
    }

    fn points(&self, key: &str) -> bool {
        self.text(key).is_some_and(|s| valid_points(s, 0))
    }

    fn label(&self) -> bool {
        self.points("size") && self.get("face").is_some_and(|font| valid_typography(self.tokens, font))
    }
}

fn visible(text: &str) -> bool {
    !text.trim().is_empty() && guard::defects(text).is_empty()
}

#[derive(Default)]
struct Cues {
    dashes: BTreeSet<String>,
    labels: BTreeSet<String>,
    shapes: BTreeSet<String>,
}

impl Cues {
    fn inspect(&mut self, subject: &str, key: &str, e: &Element<'_>, findings: &mut Vec<Finding>) {
        if key == "legend" {
            for (field, expected) in LEGEND {
                if e.text(field) != Some(expected) {
                    findings.push(Finding::new(MISSING, format!("{subject}.{field}"), format!("expected {expected}")));
                }
            }
            if e.fields.keys().any(|k| !LEGEND.iter().any(|(field, _)| k == field)) {
                findings.push(Finding::new(SCHEMA, subject, "unknown legend field"));
            }
            return;
        }
        if e.text("ink").and_then(parse_hex).is_none() {
            findings.push(Finding::new(SCHEMA, subject, "missing or invalid ink"));
        }
        let keys: &[&str] = match key {
            "label" => {
                if !e.label() {
                    findings.push(Finding::new(
                        SCHEMA,
                        subject,
                        "label needs a font family, weight and positive point size",
                    ));
                }
                &["ink", "face", "size"]
            }
            "point_marker" | "out_of_limit_marker" => {
                let shape = e.text("shape").unwrap_or_default();
                if !matches!(shape, "circle" | "square" | "triangle" | "diamond" | "cross")
                    || !self.shapes.insert(shape.into())
                {
                    findings.push(Finding::new(LINE_CUE, subject, "normal and out-of-limit marker shapes must differ"));
                }
                if !e.points("size") {
                    findings.push(Finding::new(SCHEMA, subject, "marker needs a positive point size"));
                }
                &["ink", "shape", "size"]
            }
            _ => {
                if !e.points("width") {
                    findings.push(Finding::new(SCHEMA, subject, "stroke needs a positive point width"));
                }
                let dash = e.text("dash").unwrap_or_default();
                let valid = matches!(dash, "solid" | "dashed" | "dash-dot" | "dotted");
                if matches!(key, "control_limit" | "specification_limit" | "nominal") {
                    if !valid || !self.dashes.insert(dash.into()) {
                        findings.push(Finding::new(
                            LINE_CUE,
                            subject,
                            "each reference line needs a distinct dash pattern",
                        ));
                    }
                    let label = e.text("label").unwrap_or_default();
                    let normalized = label.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
                    if !visible(label) || !self.labels.insert(normalized) {
                        findings.push(Finding::new(
                            LINE_CUE,
                            subject,
                            "each reference line needs a distinct visible label",
                        ));
                    }
                    &["ink", "width", "dash", "label"]
                } else {
                    if !valid {
                        findings.push(Finding::new(SCHEMA, subject, "missing or invalid dash pattern"));
                    }
                    &["ink", "width", "dash"]
                }
            }
        };
        if let Some(field) = e.fields.keys().find(|k| !keys.contains(&k.as_str())) {
            findings.push(Finding::new(SCHEMA, subject, format!("unexpected token field {field}")));
        }
    }
}

fn style(kind: &str, fields: &Fields, tokens: &Tokens, palettes: &BTreeSet<String>, findings: &mut Vec<Finding>) {
    let snapshot = kind == "cmap-snapshot";
    if fields.get("format").and_then(string) != Some("chart-style@1")
        || fields.get("kind").and_then(string) != Some(kind)
    {
        findings.push(Finding::new(SCHEMA, kind, "expected chart-style@1 with a kind matching the file"));
    }
    if fields.get("values_from").and_then(string) != Some("rpt") {
        findings.push(Finding::new(VALUES, kind, "values_from must be rpt"));
    }
    for key in fields.keys() {
        if !(matches!(key.as_str(), "format" | "kind" | "values_from" | "elements") || snapshot && key == "palette") {
            findings.push(Finding::new(SCHEMA, format!("{kind}.{key}"), "unexpected field"));
        }
    }
    if snapshot {
        let id = fields.get("palette").and_then(string).unwrap_or_default();
        if parse_ref(id).is_none() || !palettes.contains(id) {
            findings.push(Finding::new(PALETTE, format!("{kind}.palette"), format!("unknown palette {id:?}")));
        }
    }
    let Some(CValue::Obj(elements)) = fields.get("elements") else {
        findings.push(Finding::new(MISSING, format!("{kind}.elements"), "expected an object of element references"));
        return;
    };
    for key in elements.keys() {
        if !(ELEMENTS.contains(&key.as_str()) || snapshot && key == "legend") {
            findings.push(Finding::new(SCHEMA, format!("{kind}.{key}"), "unexpected element"));
        }
    }
    let mut cues = Cues::default();
    for key in ELEMENTS.into_iter().chain(snapshot.then_some("legend")) {
        let subject = format!("{kind}.{key}");
        let Some(value) = elements.get(key) else {
            findings.push(Finding::new(MISSING, subject, "missing required element"));
            continue;
        };
        let Some(reference) = string(value).filter(|s| parse_alias(s).is_some_and(fid_design_pkg::is_valid_name))
        else {
            findings.push(Finding::new(LITERAL, subject, "expected a token reference"));
            continue;
        };
        let ty = match key {
            "label" => "typography",
            "point_marker" | "out_of_limit_marker" => "chartMarker",
            "legend" => "chartLegend",
            _ => "strokeStyle",
        };
        let Some(CValue::Obj(fields)) = tokens.resolve_typed(reference, ty) else {
            findings.push(Finding::new(SCHEMA, subject, format!("{reference} must resolve to a {ty} object")));
            continue;
        };
        cues.inspect(&subject, key, &Element { fields, tokens }, findings);
    }
}

/// Check a complete design root. Findings are sorted by the shared print report.
pub fn check(root: &Path) -> Result<CheckReport, String> {
    let tokens = Tokens::load(root)?;
    let mut findings = Vec::new();
    let palettes = catalogue(root, &mut findings)?;
    for kind in KINDS {
        if let Some(fields) = read(root, &format!("report/charts/{kind}.json"), &mut findings)? {
            style(kind, &fields, &tokens, &palettes, &mut findings);
        }
    }
    Ok(CheckReport::new(REPORT_FORMAT, findings))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn root(path: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(path)
    }

    #[test]
    fn ac1_all_five_styles_resolve_against_the_design_tree() -> Result<(), String> {
        let report = check(&root("design"))?;
        assert_eq!(report.exit_code(), 0, "{}", report.to_text());
        assert_eq!(report.format, REPORT_FORMAT);
        Ok(())
    }

    #[test]
    fn ac2_to_ac4_each_standalone_root_fails_only_for_its_declared_reason() -> Result<(), String> {
        for (fixture, code, subject) in [
            ("unknown-pal", PALETTE, "cmap-snapshot.palette"),
            ("same-dash", LINE_CUE, "control.specification_limit"),
            ("no-values-from", VALUES, "control"),
        ] {
            let path = root("fixtures/ux/report/chart").join(fixture);
            // An untyped literal makes the package reader stop before collecting
            // its nested references, which would weaken these negative cases.
            let file = "tokens/example.tokens.json";
            let source = read_text(&path.join(file), MAX_BYTES as u64)?;
            let value = fid_canon::parse(source.as_bytes()).map_err(|e| e.to_string())?;
            let (mut tokens, mut errors) = (Vec::new(), Vec::new());
            fid_design_pkg::tokens::collect(file, &value, &mut tokens, &mut errors);
            assert!(errors.is_empty(), "{fixture}: {errors:?}");
            assert!(tokens.iter().any(|t| t.name == "label" && t.nested_refs.iter().any(|r| r == "font")));
            let report = check(&path)?;
            assert_eq!(report.exit_code(), 1, "{fixture}");
            assert!(report.findings.iter().all(|f| f.code == code && f.subject == subject), "{}", report.to_text());
            if fixture == "same-dash" {
                assert!(report.findings.iter().any(|f| f.detail.contains("dash")));
                assert!(report.findings.iter().any(|f| f.detail.contains("label")));
            }
            if fixture == "unknown-pal" {
                assert!(report.to_text().contains("pal.cont.jet@1"));
            }
            assert_eq!(report, check(&path)?);
        }
        Ok(())
    }

    #[test]
    fn typed_composites_and_their_nested_ink_must_match_even_when_values_look_valid() -> Result<(), String> {
        let path = root("fixtures/ux/report/chart/unknown-pal");
        let mut baseline = Vec::new();
        let mut fields = read(&path, "report/charts/cmap-snapshot.json", &mut baseline)?.ok_or("snapshot")?;
        fields.insert("palette".into(), CValue::Str(crate::palettes::DEFAULT.into()));
        let palettes = BTreeSet::from([crate::palettes::DEFAULT.into()]);
        let original = fid_design_pkg::Package::load(&path).map_err(|e| e.to_string())?;
        style("cmap-snapshot", &fields, &Tokens::from_package(original.clone()), &palettes, &mut baseline);
        assert!(baseline.is_empty(), "{baseline:?}");
        for (name, subject) in [
            ("line", "axis"),
            ("label", "label"),
            ("point", "point_marker"),
            ("legend", "legend"),
            ("ink", "grid"),
            ("font", "label"),
        ] {
            let mut package = original.clone();
            package.tokens.get_mut(name).ok_or("fixture token")?.ty = Some("string".into());
            let tokens = Tokens::from_package(package);
            let mut findings = Vec::new();
            style("cmap-snapshot", &fields, &tokens, &palettes, &mut findings);
            assert!(
                findings.iter().any(|f| f.code == SCHEMA && f.subject == format!("cmap-snapshot.{subject}")),
                "{name}"
            );
        }
        Ok(())
    }

    #[test]
    fn rejects_literals_unknown_tokens_missing_elements_and_the_same_shape() -> Result<(), String> {
        let path = root("fixtures/ux/report/chart/unknown-pal");
        let tokens = Tokens::load(&path)?;
        let mut findings = Vec::new();
        let mut fields = read(&path, "report/charts/run.json", &mut findings)?.ok_or("run chart")?;
        let Some(CValue::Obj(elements)) = fields.get_mut("elements") else { return Err("elements".into()) };
        elements.remove("grid");
        elements.insert("axis".into(), CValue::Str("solid".into()));
        elements.insert("tick".into(), CValue::Str("{no.such.token}".into()));
        elements.insert("label".into(), CValue::Str("{point}".into()));
        elements.insert("out_of_limit_marker".into(), CValue::Str("{point}".into()));
        style("run", &fields, &tokens, &BTreeSet::new(), &mut findings);
        for (code, subject) in [
            (MISSING, "run.grid"),
            (LITERAL, "run.axis"),
            (SCHEMA, "run.tick"),
            (SCHEMA, "run.label"),
            (LINE_CUE, "run.out_of_limit_marker"),
        ] {
            assert!(findings.iter().any(|f| f.code == code && f.subject == subject), "{subject}");
        }
        Ok(())
    }

    #[test]
    fn each_legend_binding_and_each_reference_label_has_its_own_meaning() -> Result<(), String> {
        let tokens = Tokens::load(&root("fixtures/ux/report/chart/unknown-pal"))?;
        let Some(CValue::Obj(legend)) = tokens.resolve("{legend}") else { return Err("legend".into()) };
        for (field, _) in LEGEND {
            let mut bad = legend.clone();
            bad.insert(field.into(), CValue::Str("substitute".into()));
            let mut findings = Vec::new();
            Cues::default().inspect("legend", "legend", &Element { fields: &bad, tokens: &tokens }, &mut findings);
            assert!(findings.iter().any(|f| f.code == MISSING && f.subject == format!("legend.{field}")));
        }
        let Some(CValue::Obj(control)) = tokens.resolve("{control}") else { return Err("control".into()) };
        let Some(CValue::Obj(spec)) = tokens.resolve("{spec}") else { return Err("spec".into()) };
        let mut spec = spec.clone();
        spec.insert("label".into(), CValue::Str("  CONTROL  ".into()));
        let mut cues = Cues::default();
        let mut findings = Vec::new();
        cues.inspect("control", "control_limit", &Element { fields: control, tokens: &tokens }, &mut findings);
        cues.inspect("spec", "specification_limit", &Element { fields: &spec, tokens: &tokens }, &mut findings);
        assert_eq!(findings.len(), 1);
        assert!(findings.iter().any(|f| f.code == LINE_CUE && f.detail.contains("label")));
        Ok(())
    }
}
