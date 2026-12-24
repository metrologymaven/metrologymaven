//! What `--help` says of the parameters of a command (`AUTO.CLI.TREE`, REQ-004): every word of it is from
//! the command's parameter schema in the registry. A parameter without a description there says so;
//! `cargo xtask help-gaps` lists them for the owners of the commands.

use std::collections::BTreeMap;

use fid_canon::{to_canonical_bytes, CValue};

use crate::dispatch::{flag_of, has_flag};
use crate::tree::{CliCommand, CliMajor, CliParam};
use fid_types::text::is_forbidden_char;

type Obj = BTreeMap<String, CValue>;

/// Width of a line.
const WIDTH: usize = 100;
/// Fields of fields are shown down to here; the schema itself is in `registry describe-command`.
const DEPTH: usize = 3;
const NO_TEXT: &str = "(no description yet)";

/// The usage line, the parameters and the examples of a command.
pub(crate) fn params(cmd: &CliCommand, major: &CliMajor, schema: &CValue) -> String {
    let empty = Obj::new();
    let root = object(schema).unwrap_or(&empty);
    let of = |p: &CliParam| root.get("properties").and_then(object)?.get(&p.name).and_then(object);
    let mut out = String::from("\nUsage:\n");
    let mut usage = cmd.path.join(" ");
    let mut only_params = false;
    // What has to be given first.
    let (required, optional): (Vec<_>, Vec<_>) = major.params.iter().partition(|p| p.required);
    for p in &required {
        if has_flag(&p.name) {
            let value = of(p).map_or_else(|| "<value>".to_string(), |s| placeholder(resolve(s, root)));
            usage.push_str(&format!(" {} {value}", flag_of(&p.name)));
        } else {
            only_params = true;
        }
    }
    if only_params {
        usage.push_str(" --params <JSON>");
    }
    if !optional.is_empty() {
        usage.push_str(" [options]");
    }
    wrap_after(&mut out, 4, 8, &usage);
    out.push_str("\nParameters:\n");
    if major.params.is_empty() {
        out.push_str("    (none)\n");
    }
    for p in required.iter().chain(&optional) {
        out.push_str(&heading(p));
        let schema = of(p).map(|s| resolve(s, root));
        // What the parameter says of itself comes before what the shared schema says.
        let own = of(p).and_then(|s| text(s, "description"));
        wrap(&mut out, 8, own.or_else(|| schema.and_then(|s| meaning(s, root))).unwrap_or(NO_TEXT));
        if let Some(s) = schema {
            details(&mut out, 8, s, root, 0);
        }
    }
    out.push_str(unit_note(major, Some(root)));
    for sets in alternatives(root) {
        let sets: Vec<String> = sets
            .iter()
            .filter_map(|s| {
                object(s)?.get("required").map(|r| texts(r).iter().map(|n| flag_of(n)).collect::<Vec<_>>().join(" "))
            })
            .collect();
        if !sets.is_empty() {
            out.push_str("\nGive one of these:\n");
            sets.iter().for_each(|s| wrap_after(&mut out, 4, 8, s));
        }
    }
    if let Some(CValue::Arr(examples)) = root.get("examples") {
        for e in examples.iter().filter_map(object) {
            out.push_str(&example(cmd, e));
        }
    }
    out.push_str("\nFor every command:\n");
    for line in OPTIONS.lines().filter(|l| major.dry_run || !l.contains("--dry-run ")) {
        out.push_str(line);
        out.push('\n');
    }
    // What the registry says is shown to a person; it cannot steer the terminal.
    out.chars().map(|c| if c != '\n' && is_forbidden_char(c) { '\u{fffd}' } else { c }).collect()
}

/// That a length, an area or an angle is typed with its unit, for a command that takes one (`AUTO.CLI.ARGS`).
pub(crate) fn unit_note(major: &CliMajor, schema: Option<&Obj>) -> &'static str {
    let typed = major.params.iter().filter(|p| has_flag(&p.name)).any(|p| {
        let kind = p.items.as_ref().map_or(&p.quantity_kind, |items| &items.quantity_kind);
        matches!(kind.as_deref(), Some("angle" | "area" | "length"))
    });
    let typed = typed || schema.is_some_and(|root| root.values().any(|v| takes_length(v, 0)));
    if major.command_id.as_str() == "align.set_matrix@1" {
        "\nA translation needs --length-unit, such as mm or in, unless it is zero.\n"
    } else if typed || crate::written::takes(major.command_id.as_str()) {
        "\nA length, area or angle needs its unit, such as 0.1mm or 0.1in, 0.1m2, 0.1deg or 0.1rad; only 0\nmay stand alone, also in JSON that you type. In a file, as for --params, it is in SI: m, m2 or rad.\n"
    } else {
        ""
    }
}

/// Whether a schema has a length, an area or an angle anywhere.
fn takes_length(v: &CValue, depth: usize) -> bool {
    match v {
        _ if depth > fid_canon::MAX_DEPTH => false,
        CValue::Arr(all) => all.iter().any(|x| takes_length(x, depth + 1)),
        CValue::Obj(o) => {
            matches!(o.get("x-quantity"), Some(CValue::Str(q)) if ["angle", "area", "length"].contains(&q.as_str()))
                || o.values().any(|x| takes_length(x, depth + 1))
        }
        _ => false,
    }
}

/// The flags that every command takes.
const OPTIONS: &str =
    "    --project <handle>  the project, such as root:projects/housing; else the variable FID_PROJECT names it
    --json              print the whole answer as one line of JSON
    --dry-run           show what the command would do, and write nothing
    --confirm-human     ask the person at this computer to confirm the command, for what only a person may do
    --damaged           read what is left of a damaged project; a warning says what is missing
    --params <file>     read parameters from a JSON file, such as root:incoming/params.json, or from standard input: -
A list is given by its flag once for each entry. An object goes best into a file for --params.
A file or folder is named by an approved folder and the path in it, such as root:incoming/parts/a.csv
(docs/cli/first-project.md).
";

/// The line of a parameter: its flag, type, unit, whether it is needed, and its default.
pub(crate) fn heading(p: &CliParam) -> String {
    let mut meta = vec![p.ty.clone()];
    // Of a list, what its elements are.
    let kind = p.items.as_ref().map_or(&p.quantity_kind, |items| &items.quantity_kind);
    meta.extend(kind.iter().map(|q| format!("quantity={q}")));
    meta.extend(p.unit.iter().map(|u| format!("unit={u}")));
    if p.required {
        meta.push("required".to_string());
    }
    meta.extend(p.default.as_ref().and_then(json).map(|d| format!("default={d}")));
    let meta = meta.join(", ");
    if has_flag(&p.name) {
        format!("    {} ({meta})\n", flag_of(&p.name))
    } else {
        format!("    {} ({meta}; only through --params)\n", p.name)
    }
}

/// The choices, fields and alternatives of a schema, below its description.
fn details(out: &mut String, indent: usize, schema: &Obj, root: &Obj, depth: usize) {
    let items = schema.get("items").and_then(object).map(|i| resolve(i, root));
    if let (Some(CValue::Arr(_)), _) | (_, Some(Some(CValue::Arr(_)))) =
        (schema.get("enum"), items.map(|i| i.get("enum")))
    {
        let of = if schema.contains_key("enum") { Some(schema) } else { items };
        let values: Vec<String> = of.and_then(|s| s.get("enum")).map(texts).unwrap_or_default();
        wrap(out, indent, &format!("One of: {}.", values.join(", ")));
    }
    if depth == DEPTH {
        return;
    }
    // A list of objects has their fields.
    let of_list = items.filter(|i| i.contains_key("properties") || !alternatives(i).is_empty());
    if let Some(items) = of_list.filter(|_| depth + 1 < DEPTH) {
        wrap(out, indent, "Each entry:");
        if let Some(text) = text(items, "description") {
            wrap(out, indent + 4, text);
        }
        return details(out, indent + 4, items, root, depth + 1);
    }
    if let Some(fields) = schema.get("properties").and_then(object) {
        let required = schema.get("required").map(texts).unwrap_or_default();
        for (name, field) in fields {
            let Some(field) = object(field).map(|f| resolve(f, root)) else { continue };
            let must = if required.contains(name) { ", required" } else { "" };
            let what = meaning(field, root).map(|t| format!(": {t}")).unwrap_or_default();
            wrap(out, indent, &format!("{name} ({}{must}){what}", kind(field, root)));
            details(out, indent + 4, field, root, depth + 1);
        }
    }
    let ways = ways(schema, root);
    let named = ways.iter().any(|w| ["type", "enum", "const", "properties"].iter().any(|k| w.contains_key(*k)));
    if let ([only], true) = (ways.as_slice(), named) {
        details(out, indent, only, root, depth + 1);
    } else if named {
        wrap(out, indent, "One of these:");
        for way in ways {
            let what = text(way, "description").map(|t| format!(": {t}")).unwrap_or_default();
            wrap(out, indent + 2, &format!("- {}{what}", kind(way, root)));
            details(out, indent + 6, way, root, depth + 1);
        }
    }
}

/// The alternatives of a schema without `null`, which stands for leaving it out.
fn ways<'a>(schema: &'a Obj, root: &'a Obj) -> Vec<&'a Obj> {
    let all = alternatives(schema).into_iter().flatten().filter_map(object).map(|w| resolve(w, root));
    all.filter(|w| text(w, "type") != Some("null")).collect()
}

/// The description of a schema, or of its only alternative to `null`.
fn meaning<'a>(schema: &'a Obj, root: &'a Obj) -> Option<&'a str> {
    text(schema, "description").or_else(|| match ways(schema, root).as_slice() {
        [only] => text(only, "description"),
        _ => None,
    })
}

/// What a value is, in a few words.
fn kind(schema: &Obj, root: &Obj) -> String {
    if let Some(value) = schema.get("const").and_then(json) {
        return format!("always {value}");
    }
    let quantity = text(schema, "x-quantity").map(|q| match text(schema, "x-unit") {
        Some(unit) => format!("{q} in {unit}"),
        None => q.to_string(),
    });
    let name = match schema.get("type") {
        _ if is_id(schema) => "ID".to_string(),
        Some(CValue::Str(t)) if t == "array" => {
            let of = schema.get("items").and_then(object).map(|i| kind(resolve(i, root), root));
            format!("list of {}", of.unwrap_or_else(|| "any value".into()))
        }
        Some(CValue::Str(t)) => t.clone(),
        Some(types @ CValue::Arr(_)) => {
            texts(types).into_iter().filter(|t| t != "null").collect::<Vec<_>>().join(" or ")
        }
        _ => "value".to_string(),
    };
    quantity.map_or(name.clone(), |q| format!("{name}, {q}"))
}

/// What stands for the value in the usage line.
fn placeholder(schema: &Obj) -> String {
    let first = match schema.get("type") {
        Some(CValue::Arr(types)) => types.first().and_then(string).unwrap_or(""),
        other => other.and_then(string).unwrap_or(""),
    };
    if let Some(quantity) = text(schema, "x-quantity").filter(|q| *q != "dimensionless") {
        return format!("<{quantity} with unit>");
    }
    match first {
        _ if is_id(schema) => "<ID>".into(),
        _ if schema.contains_key("enum") => "<choice>".into(),
        _ if schema.get("path_like") == Some(&CValue::Bool(true)) => "<root:folder/file>".into(),
        "array" => match schema.get("items").and_then(object) {
            Some(items) if is_id(items) => "<ID>...".into(),
            _ => "<list>".into(),
        },
        "string" => "<text>".into(),
        "number" | "integer" => "<number>".into(),
        "boolean" => "<true|false>".into(),
        "object" => "<JSON>".into(),
        _ => "<value>".into(),
    }
}

/// The example as it is typed. The line of the command is not wrapped, so that it can be copied.
///
/// A value that is an object, or a list of anything but texts, goes into a file: Windows PowerShell 5.1 takes
/// the quotes out of a JSON text on the command line. The file is named without the `@` that `--params` also
/// takes, which PowerShell would read as its own.
fn example(cmd: &CliCommand, values: &Obj) -> String {
    let mut out = String::from("\nExample:\n");
    let command = cmd.path.join(" ");
    match typed(values) {
        Some(flags) => out.push_str(&format!("    {command}{flags}\n")),
        None => {
            out.push_str(&format!("    {command} --params root:incoming/params.json\n"));
            wrap(&mut out, 4, "with this in the file params.json of the approved import folder `incoming`:");
            out.push_str(&format!("    {}\n", json(&CValue::Obj(values.clone())).unwrap_or_default()));
        }
    }
    let mut all = Vec::new();
    values.values().for_each(|v| words(v, &mut all));
    // Such as DATASET_ID.
    let stands = |w: &str| w.len() > 1 && w.chars().all(|c| c.is_ascii_uppercase() || c == '_') && w.contains('_');
    if all.iter().any(|w| stands(w)) {
        wrap(&mut out, 4, "Words in capitals stand for your own values.");
    }
    out
}

/// The texts in a value.
fn words<'a>(v: &'a CValue, out: &mut Vec<&'a str>) {
    match v {
        CValue::Str(s) => out.push(s),
        CValue::Arr(items) => items.iter().for_each(|i| words(i, out)),
        CValue::Obj(o) => o.values().for_each(|i| words(i, out)),
        _ => {}
    }
}

/// `{"unit": "mm", "value": "2"}` as a person types it: `2mm`.
fn quantity(v: &CValue) -> Option<String> {
    let q = object(v).filter(|o| o.len() == 2)?;
    Some(format!("{}{}", string(q.get("value")?)?, string(q.get("unit")?)?))
}

/// The values as flags. `None` when one has no flag or cannot be typed in every shell.
fn typed(values: &Obj) -> Option<String> {
    let mut line = String::new();
    for (name, value) in values {
        let list = match value {
            // One flag for each ID or name.
            CValue::Arr(items)
                if !items.is_empty() && items.iter().all(|i| string(i).is_some() || quantity(i).is_some()) =>
            {
                items.as_slice()
            }
            CValue::Arr(_) | CValue::Null => return None,
            CValue::Obj(_) if quantity(value).is_none() => return None,
            other => std::slice::from_ref(other),
        };
        for value in list {
            if !has_flag(name) {
                return None;
            }
            let word = match value {
                CValue::Str(s) => s.clone(),
                other => quantity(other).map_or_else(|| json(other), Some)?,
            };
            line.push_str(&format!(" {} {}", flag_of(name), quoted(&word)?));
        }
    }
    Some(line)
}

/// A word for `sh`, PowerShell and `cmd` alike, or `None`.
pub(crate) fn quoted(word: &str) -> Option<String> {
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_.:/".contains(c);
    if !word.is_empty() && word.chars().all(plain) {
        return Some(word.to_string());
    }
    // Each of these means something between double quotes in one of them.
    let special = |c: char| "\"$`\\!%".contains(c) || c.is_control();
    (!word.contains(special)).then(|| format!("\"{word}\""))
}

fn alternatives(schema: &Obj) -> Vec<&[CValue]> {
    let get = |key: &str| match schema.get(key) {
        Some(CValue::Arr(ways)) => Some(ways.as_slice()),
        _ => None,
    };
    ["oneOf", "anyOf"].into_iter().filter_map(get).collect()
}

/// `schema`, or what its `$ref` into `$defs` names.
fn resolve<'a>(schema: &'a Obj, root: &'a Obj) -> &'a Obj {
    let named = || {
        let name = text(schema, "$ref")?.strip_prefix("#/$defs/")?;
        root.get("$defs").and_then(object)?.get(name).and_then(object)
    };
    named().unwrap_or(schema)
}

fn is_id(schema: &Obj) -> bool {
    schema.contains_key("x-ref") || text(schema, "pattern").is_some_and(|p| p.starts_with("^[0-9a-f]{8}-[0-9a-f]{4}-"))
}

fn object(v: &CValue) -> Option<&Obj> {
    match v {
        CValue::Obj(o) => Some(o),
        _ => None,
    }
}

fn string(v: &CValue) -> Option<&str> {
    match v {
        CValue::Str(s) => Some(s),
        _ => None,
    }
}

fn text<'a>(o: &'a Obj, key: &str) -> Option<&'a str> {
    o.get(key).and_then(string).map(str::trim).filter(|s| !s.is_empty())
}

fn json(v: &CValue) -> Option<String> {
    String::from_utf8(to_canonical_bytes(v).ok()?).ok()
}

/// The values of a list, texts without quotes.
fn texts(v: &CValue) -> Vec<String> {
    let CValue::Arr(items) = v else { return Vec::new() };
    items.iter().filter_map(|i| string(i).map(str::to_string).or_else(|| json(i))).collect()
}

/// Adds `text` in lines of at most [`WIDTH`], where words allow it.
fn wrap(out: &mut String, indent: usize, text: &str) {
    wrap_after(out, indent, indent, text);
}

/// The same with another indentation from the second line on.
fn wrap_after(out: &mut String, first: usize, next: usize, text: &str) {
    let (mut used, mut indent) = (0, first);
    for word in text.split_whitespace() {
        let len = word.chars().count();
        if used == 0 || used + 1 + len > WIDTH {
            if used > 0 {
                out.push('\n');
                indent = next;
            }
            out.push_str(&" ".repeat(indent));
            used = indent;
        } else {
            out.push(' ');
            used += 1;
        }
        out.push_str(word);
        used += len;
    }
    if used > 0 {
        out.push('\n');
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use fid_surface::JsonTypes;
    use fid_types::{CommandId, Determinism, SideEffect};

    /// The parameters part of the help of a command with this parameter schema.
    fn help(schema: &str) -> String {
        let schema = fid_canon::parse(schema.as_bytes()).unwrap();
        let root = object(&schema).unwrap();
        let required = texts(&root["required"]);
        let param = |(name, s): (&String, &CValue)| CliParam {
            name: name.clone(),
            ty: object(s).and_then(|s| text(s, "type")).unwrap_or("any").to_string(),
            quantity_kind: None,
            unit: None,
            default: object(s).unwrap().get("default").cloned(),
            required: required.contains(name),
            path_like: false,
            accepts: JsonTypes::from_names(["string"]).unwrap(),
            items: None,
            presets: Vec::new(),
            choices: Vec::new(),
            array_input: None,
        };
        let major = CliMajor {
            major: 1,
            command_id: CommandId::parse("x.y@1").unwrap(),
            params: object(&root["properties"]).unwrap().iter().map(param).collect(),
            summary: String::new(),
            help: String::new(),
            side_effect: SideEffect::R0,
            determinism: Determinism::D0,
            dry_run: false,
            human_only: false,
            lifecycle: None,
            root_config: false,
            nested_path_like: false,
        };
        let path = ["fid", "x", "y"].map(str::to_string).to_vec();
        params(&CliCommand { path, command_id: "x.y".into(), majors: Vec::new() }, &major, &schema)
    }

    #[test]
    fn each_parameter_has_its_meaning_choices_and_fields() {
        let got = help(
            r##"{"type":"object","additionalProperties":false,"required":["b","project"],"$defs":{"D":{"type":"object",
            "required":["x"],"properties":{"x":{"type":"string","description":"The place."},"y":{"type":"integer"}}}},
            "properties":{
            "a":{"type":"string","enum":["one","two"],"default":"one"},
            "b":{"type":"array","items":{"type":"string","x-ref":"feature"},"description":"The features."},
            "c":{"anyOf":[{"$ref":"#/$defs/D","description":"unused"},{"type":"null"}],"description":"Where."},
            "d":{"oneOf":[{"type":"string","enum":["root"],"description":"The top."},{"type":"string","x-ref":"group"}]},
            "project":{"type":"string","description":"The project."}},
            "examples":[{"b":["id-1","id-2"],"a":"one"}]}"##,
        );
        let want = "
Usage:
    fid x y --b <ID>... --params <JSON> [options]

Parameters:
    --b (array, required)
        The features.
    project (string, required; only through --params)
        The project.
    --a (string, default=\"one\")
        (no description yet)
        One of: one, two.
    --c (any)
        Where.
        x (string, required): The place.
        y (integer)
    --d (any)
        (no description yet)
        One of these:
          - string: The top.
              One of: root.
          - ID

Example:
    fid x y --a one --b id-1 --b id-2
";
        let (got, every) = got.split_once("\nFor every command:\n").unwrap();
        assert_eq!(got, want, "{got}");
        assert!(every.contains("--confirm-human") && !every.contains("--dry-run"), "{every}");
    }

    #[test]
    fn an_example_is_written_for_both_shells() {
        assert_eq!(quoted("root:work/a.csv").unwrap(), "root:work/a.csv");
        assert_eq!(quoted("0 0 1; 2 3 4").unwrap(), "\"0 0 1; 2 3 4\"");
        assert_eq!(quoted("").unwrap(), "\"\"");
        for c in ["a$b", "a\"b", "a`b", "a%b%", "a\\b", "a\nb"] {
            assert_eq!(quoted(c), None, "{c}");
        }
    }

    #[test]
    fn a_value_that_no_shell_takes_goes_into_a_file() {
        let schema = |example: &str| {
            help(&format!(
                r#"{{"type":"object","required":[],"properties":{{"a":{{"type":"string"}},"p":{{"type":"array"}}}},"examples":[{example}]}}"#
            ))
        };
        let schema = |example: &str| schema(example).split_once("\nFor every command:\n").unwrap().0.to_owned();
        let got = schema(r#"{"a":"DATASET_ID","p":[[0.01,2]]}"#);
        let want = "
Example:
    fid x y --params root:incoming/params.json
    with this in the file params.json of the approved import folder `incoming`:
    {\"a\":\"DATASET_ID\",\"p\":[[0.01,2]]}
    Words in capitals stand for your own values.
";
        assert!(got.ends_with(want), "{got}");
        assert!(schema(r#"{"a":"5 $"}"#).contains("--params root:incoming/params.json"));
        assert!(schema(r#"{"a":"Top","p":["x","y"]}"#).ends_with("\nExample:\n    fid x y --a Top --p x --p y\n"));
        let lengths = r#"{"a":{"unit":"mm","value":"2"},"p":[{"unit":"mm","value":"-0.5"}]}"#;
        assert!(schema(lengths).ends_with("\nExample:\n    fid x y --a 2mm --p -0.5mm\n"));
    }

    #[test]
    fn a_text_cannot_steer_the_terminal() {
        let got = help(
            r#"{"type":"object","required":[],"properties":{"a":{"type":"string","description":"red \u001b[31m and \u202e back","enum":["x\u0007"]}},"examples":[{"a":"\u001b]0;t"}]}"#,
        );
        assert!(!got.chars().any(|c| c != '\n' && is_forbidden_char(c)), "{got:?}");
        assert!(got.contains("red \u{fffd}[31m and"));
    }

    #[test]
    fn lines_are_wrapped_between_words() {
        let mut out = String::new();
        wrap(&mut out, 8, &"word ".repeat(60));
        assert!(out.lines().all(|l| l.len() <= WIDTH && l.starts_with("        word")));
        assert_eq!(out.split_whitespace().count(), 60);
    }
}
