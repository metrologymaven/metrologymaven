//! Accuracy recipe validation and Markdown result fragments (OUTR.BENCH.ACC.FMT).
//!
//! The recipe checker resolves the dataset licence. The fragment hook consumes a validated
//! recipe and a bench-result@1 record. It never evaluates a measurement or derives a UEC level, and
//! it refuses a deviation that is not the computed value minus the reference value.

use super::recipe::{self, Code, Finding, KindValidator, RecipeContext};
use fid_canon::CValue;
use std::collections::{BTreeMap, BTreeSet};

mod cli;
mod decimal;
pub use cli::run;

/// Accuracy validator installed in [`recipe::default_registry`].
pub struct Validator;

impl KindValidator for Validator {
    fn kind(&self) -> &str {
        "accuracy"
    }

    fn validate(&self, section: &toml::Table, ctx: &RecipeContext<'_>) -> Vec<Finding> {
        parse_section(section, ctx).err().into_iter().collect()
    }
}

struct Accuracy<'a> {
    source: &'a str,
    edition: &'a str,
    dataset: &'a str,
    magnitude: bool,
    outputs: Vec<Output<'a>>,
}

struct Output<'a> {
    name: &'a str,
    unit: &'a str,
    computed: &'a str,
    reference: &'a str,
    deviation: &'a str,
    uec: &'a str,
}

const KEYS: &[&str] =
    &["reference_source", "reference_edition", "reference_dataset", "licence", "licence_use", "deviation", "outputs"];
const OUTPUT_KEYS: &[&str] = &["name", "unit", "computed_field", "reference_field", "deviation_field", "uec_field"];

fn check_keys(ctx: &RecipeContext<'_>, table: &toml::Table, prefix: &str, keys: &[&str]) -> Result<(), Finding> {
    if let Some(key) = table.keys().find(|k| !keys.contains(&k.as_str())) {
        return Err(Finding::new(ctx, Code::UnknownKey, Some(&format!("{prefix}.{key}")), "unknown accuracy key"));
    }
    Ok(())
}

fn text<'a>(ctx: &RecipeContext<'_>, table: &'a toml::Table, prefix: &str, key: &str) -> Result<&'a str, Finding> {
    let fail = |code, reason| Finding::new(ctx, code, Some(&format!("{prefix}.{key}")), reason);
    let Some(value) = table.get(key) else {
        let code = if key.ends_with("_field") { Code::OutputFieldMissing } else { Code::FieldMissing };
        return Err(fail(code, "required"));
    };
    let Some(s) = value.as_str().filter(|s| !s.trim().is_empty()) else {
        return Err(fail(Code::FieldMalformed, "must be a non-empty string"));
    };
    if key.starts_with("reference_") && prefix == "accuracy" && s.chars().count() > 200 {
        return Err(fail(Code::CitationTooLong, "citation fields are limited to 200 characters"));
    }
    if s.chars().any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')) {
        return Err(fail(Code::FieldMalformed, "must be a single line of text"));
    }
    Ok(s)
}

fn parse_section<'a>(section: &'a toml::Table, ctx: &RecipeContext<'_>) -> Result<Accuracy<'a>, Finding> {
    check_keys(ctx, section, "accuracy", KEYS)?;
    let get = |key| text(ctx, section, "accuracy", key);
    let source = get("reference_source")?;
    let edition = get("reference_edition")?;
    let dataset = get("reference_dataset")?;
    let licence = get("licence")?;
    let usage = get("licence_use")?;
    let fail = |code, field, reason| Finding::new(ctx, code, Some(field), reason);
    if !matches!(usage, "reference" | "redistribute") {
        return Err(fail(Code::FieldMalformed, "accuracy.licence_use", "must be reference or redistribute"));
    }
    if let Some(entry) = ctx.dataset {
        if entry.licence.as_deref() != Some(licence) {
            return Err(fail(Code::LicenceMismatch, "accuracy.licence", "must match the dataset licence"));
        }
        if usage == "redistribute" && !entry.mirrored {
            return Err(fail(Code::LicenceMismatch, "accuracy.licence_use", "dataset does not permit mirroring"));
        }
    }
    let magnitude = match get("deviation")? {
        "signed" => false,
        "magnitude" => true,
        _ => return Err(fail(Code::FieldMalformed, "accuracy.deviation", "must be signed or magnitude")),
    };

    let mut fields = BTreeMap::new();
    if let Some(list) = ctx.recipe.get("fields").and_then(toml::Value::as_array) {
        for f in list {
            if let Some(name) = f.get("name").and_then(toml::Value::as_str) {
                let unit = f.get("unit").and_then(toml::Value::as_str);
                if fields.insert(name, unit).is_some() {
                    return Err(fail(Code::FieldMalformed, "fields", "ambiguous result field"));
                }
            }
        }
    }

    let Some(list) = section.get("outputs").and_then(toml::Value::as_array).filter(|v| !v.is_empty()) else {
        return Err(fail(Code::FieldMissing, "accuracy.outputs", "at least one [[accuracy.outputs]] is required"));
    };
    let mut names = BTreeSet::new();
    let mut outputs = Vec::new();
    for (index, item) in list.iter().enumerate() {
        let prefix = format!("accuracy.outputs.#{}", index + 1);
        let Some(row) = item.as_table() else {
            return Err(Finding::new(ctx, Code::FieldMalformed, Some(&prefix), "expected an output table"));
        };
        check_keys(ctx, row, &prefix, OUTPUT_KEYS)?;
        let get = |key| text(ctx, row, &prefix, key);
        let name = get("name")?;
        let unit = get("unit")?;
        if !names.insert(name) {
            return Err(Finding::new(ctx, Code::FieldMalformed, Some(&format!("{prefix}.name")), "duplicate output"));
        }
        if !recipe::UNITS.contains(&unit) {
            return Err(Finding::new(ctx, Code::FieldMalformed, Some(&format!("{prefix}.unit")), "unknown unit"));
        }
        let mapping = |key, expected| {
            let field = get(key)?;
            let error = |code, reason| Finding::new(ctx, code, Some(&format!("{prefix}.{key}")), reason);
            match fields.get(field) {
                None => Err(error(Code::OutputFieldMissing, "must name a declared result field")),
                Some(u) if *u != Some(expected) => Err(error(Code::FieldMalformed, "declared unit does not match")),
                _ => Ok(field),
            }
        };
        outputs.push(Output {
            name,
            unit,
            computed: mapping("computed_field", unit)?,
            reference: mapping("reference_field", unit)?,
            deviation: mapping("deviation_field", unit)?,
            uec: mapping("uec_field", "1")?,
        });
    }
    Ok(Accuracy { source, edition, dataset, magnitude, outputs })
}

type Object = BTreeMap<String, CValue>;

fn string(value: &CValue) -> Option<&str> {
    match value {
        CValue::Str(s) => Some(s),
        _ => None,
    }
}

/// Resolve by name, independently of the order of the result's fields array.
struct Fields<'a>(BTreeMap<&'a str, &'a Object>);

impl<'a> Fields<'a> {
    fn parse(result: &'a Object) -> Result<Self, String> {
        let Some(CValue::Arr(list)) = result.get("fields") else {
            return Err("output_field_missing: expected result fields array".into());
        };
        let mut fields = BTreeMap::new();
        for item in list {
            let CValue::Obj(field) = item else {
                return Err("field_malformed: expected a result field object".into());
            };
            let Some(name) = field.get("name").and_then(string).filter(|s| !s.is_empty()) else {
                return Err("output_field_missing: unnamed result field".into());
            };
            if fields.insert(name, field).is_some() {
                return Err(format!("field_malformed: duplicate result field {name:?}"));
            }
        }
        Ok(Self(fields))
    }

    fn value(&self, name: &str, unit: &str) -> Result<Option<&str>, String> {
        let Some(field) = self.0.get(name) else { return Ok(None) };
        if field.get("unit").and_then(string) != Some(unit) {
            return Err(format!("field_malformed: expected unit {unit:?} for {name:?}"));
        }
        match field.get("value") {
            Some(CValue::Str(s)) => Ok(Some(s)),
            None | Some(CValue::Null) => Ok(None),
            _ => Err(format!("field_malformed: expected a decimal string for {name:?}")),
        }
    }

    fn measurement(&self, name: &str, unit: &str) -> Result<&str, String> {
        let s = self.value(name, unit)?.ok_or_else(|| format!("output_field_missing: {name:?}"))?;
        if !recipe::decimal_ok(s.strip_prefix(['+', '-']).unwrap_or(s)) {
            return Err(format!("field_malformed: expected a decimal string for {name:?}"));
        }
        Ok(s)
    }

    fn level(&self, name: &str) -> Result<&'static str, String> {
        match self.value(name, "1")? {
            None | Some("0") => Ok("not evaluated"),
            Some("1") => Ok("UEC-1"),
            Some("2") => Ok("UEC-2"),
            Some("3") => Ok("UEC-3"),
            _ => Err(format!("field_malformed: {name:?} must be a UEC level from 0 to 3")),
        }
    }
}

/// Keep a name in one Markdown cell and prevent embedded links or raw HTML.
fn literal(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            '\\' | '|' | '*' | '_' | '[' | ']' | '~' | '`' => {
                out.push('\\');
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

/// Bind the result to this recipe and its data before presenting any measured values.
fn check_evidence(recipe: &toml::Table, id: &str, record: &Object, original: Option<&[u8]>) -> Result<(), String> {
    for (key, expected) in [("schema", "bench-result@1"), ("recipe_id", id), ("status", "ok")] {
        if record.get(key).and_then(string) != Some(expected) {
            return Err(format!("field_malformed: expected result {key} = {expected:?}"));
        }
    }
    let digest = record
        .get("recipe_sha256")
        .and_then(string)
        .and_then(recipe::parse_digest)
        .ok_or("field_malformed: invalid recipe_sha256")?;
    if let Some(bytes) = original {
        if digest.as_str() != fid_canon::digest_bytes(bytes).to_string() {
            return Err("field_malformed: recipe_sha256 does not match the recipe file".into());
        }
    }
    let expected =
        recipe.get("dataset").and_then(toml::Value::as_table).ok_or("field_malformed: missing recipe dataset")?;
    let Some(CValue::Obj(actual)) = record.get("dataset") else {
        return Err("field_malformed: missing result dataset".into());
    };
    let dataset_id = expected
        .get("id")
        .and_then(toml::Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or("field_malformed: missing recipe dataset.id")?;
    if actual.get("id").and_then(string) != Some(dataset_id) {
        return Err("field_malformed: dataset.id does not match the recipe".into());
    }
    let sha = expected
        .get("sha256")
        .and_then(toml::Value::as_str)
        .and_then(recipe::parse_digest)
        .ok_or("field_malformed: invalid recipe dataset.sha256")?;
    if actual.get("sha256").and_then(string).and_then(recipe::parse_digest) != Some(sha) {
        return Err("field_malformed: dataset.sha256 does not match the recipe".into());
    }
    Ok(())
}

/// Harness hook. Pass a checked bench-recipe@1 table and a bench-result@1 record.
/// Values come from the named fields as written, including sign and trailing zeros.
/// The licence comparison belongs to [`recipe::check`], which has the catalogue.
/// The harness must bind `recipe_sha256` to the original file before parsing the table.
/// This hook checks its syntax, since the table cannot reproduce the original bytes.
pub fn fragment(recipe: &toml::Table, result: &CValue) -> Result<String, String> {
    render(recipe, result, None)
}

fn render(recipe: &toml::Table, result: &CValue, original: Option<&[u8]>) -> Result<String, String> {
    if recipe.get("schema").and_then(toml::Value::as_str) != Some(recipe::SCHEMA)
        || recipe.get("kind").and_then(toml::Value::as_str) != Some("accuracy")
    {
        return Err("field_malformed: expected a bench-recipe@1 accuracy recipe".into());
    }
    let Some(section) = recipe.get("accuracy").and_then(toml::Value::as_table) else {
        return Err("kind_section_missing: expected [accuracy]".into());
    };
    let id = recipe
        .get("id")
        .and_then(toml::Value::as_str)
        .filter(|x| recipe::id_ok(x))
        .ok_or("id_malformed: expected an accuracy recipe ID")?;
    let ctx = RecipeContext { file: "recipe", id: Some(id), kind: "accuracy", recipe, dataset: None };
    let acc = parse_section(section, &ctx).map_err(|e| e.to_string())?;

    let CValue::Obj(record) = result else {
        return Err("field_malformed: expected a result object".into());
    };
    check_evidence(recipe, id, record, original)?;
    let fields = Fields::parse(record)?;
    let header = if acc.magnitude { r"\|deviation\|" } else { "deviation" };
    let citation =
        format!("\nReference: {}, {}, dataset {}\n", literal(acc.source), literal(acc.edition), literal(acc.dataset));
    let mut md =
        format!("| output | computed | reference | {header} | unit | UEC |\n| --- | --- | --- | --- | --- | --- |\n");
    for output in acc.outputs {
        let name = literal(output.name);
        let unit = output.unit;
        let computed = fields.measurement(output.computed, unit)?;
        let reference = fields.measurement(output.reference, unit)?;
        let deviation = fields.measurement(output.deviation, unit)?;
        if acc.magnitude && deviation.starts_with('-') && deviation.bytes().any(|b| matches!(b, b'1'..=b'9')) {
            return Err("field_malformed: negative deviation for a magnitude output".into());
        }
        if !decimal::is_difference(computed, reference, deviation, acc.magnitude) {
            return Err(format!(
                "field_malformed: the deviation {deviation} of {:?} is not {computed} minus {reference}",
                output.name
            ));
        }
        let level = fields.level(output.uec)?;
        md.push_str(&format!("| {name} | {computed} | {reference} | {deviation} | {unit} | {level} |\n"));
        // Many outputs can reuse the same large value. Bound the expansion too.
        if md.len() + citation.len() > recipe::MAX_BYTES {
            return Err("field_malformed: accuracy fragment exceeds 1 MiB".into());
        }
    }
    md.push_str(&citation);
    Ok(md)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_names_are_literal_text() {
        assert_eq!(literal("A|B <C> [D] & E"), r"A\|B &lt;C&gt; \[D\] &amp; E");
    }

    #[test]
    fn evidence_checks_raw_recipe_bytes_and_accepts_equivalent_dataset_digests(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let hex = "a".repeat(64);
        let source = format!("dataset = {{ id = 'fixture', sha256 = '{hex}' }}\n");
        let recipe = source.parse::<toml::Table>()?;
        let digest = fid_canon::digest_bytes(source.as_bytes()).to_string();
        let CValue::Obj(mut record) = fid_canon::parse(br#"{
            "schema":"bench-result@1","recipe_id":"fixture.demo","status":"ok",
            "dataset":{"id":"fixture","sha256":"sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}
        }"#)? else {
            return Err("expected test record".into());
        };
        let check = |r: &Object, bytes| check_evidence(&recipe, "fixture.demo", r, bytes);
        assert!(check(&record, None).is_err());
        record.insert("recipe_sha256".into(), CValue::Str("invalid".into()));
        assert!(check(&record, None).is_err());
        record.insert("recipe_sha256".into(), CValue::Str(digest));
        check(&record, None)?;
        check(&record, Some(source.as_bytes()))?;
        let edited = format!("{source}# edit\n");
        assert!(check(&record, Some(edited.as_bytes())).is_err());
        Ok(())
    }

    #[test]
    fn fields_preserve_sign_and_precision_and_refuse_wrong_units_or_types() -> Result<(), Box<dyn std::error::Error>> {
        let CValue::Obj(record) = fid_canon::parse(
            br#"{"fields":[
            {"name":"a","unit":"mm","value":"+0001.0000"},
            {"name":"b","unit":"mm","value":"-0.000"},
            {"name":"c","unit":"mm","value":1},
            {"name":"d","unit":"mm","value":"--1"},
            {"name":"e","unit":"1","value":null}
        ]}"#,
        )?
        else {
            return Err("expected test record".into());
        };
        let fields = Fields::parse(&record)?;
        assert_eq!(fields.measurement("a", "mm")?, "+0001.0000");
        assert_eq!(fields.measurement("b", "mm")?, "-0.000");
        assert!(fields.measurement("a", "m").is_err());
        assert!(fields.measurement("c", "mm").is_err());
        assert!(fields.measurement("d", "mm").is_err());
        assert_eq!(fields.level("e")?, "not evaluated");
        Ok(())
    }

    #[test]
    fn duplicate_result_names_are_ambiguous() -> Result<(), Box<dyn std::error::Error>> {
        let CValue::Obj(record) = fid_canon::parse(br#"{"fields":[{"name":"a"},{"name":"a"}]}"#)? else {
            return Err("expected test record".into());
        };
        assert!(Fields::parse(&record).is_err());
        Ok(())
    }
}
