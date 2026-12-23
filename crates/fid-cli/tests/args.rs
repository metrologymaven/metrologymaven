//! Acceptance tests of spec node `AUTO.CLI.ARGS`, through `dispatch::prepare`: the step that
//! makes the invocation, or a refusal, from the argv. `tests/dispatch.rs` runs the same parser
//! against the fake bus and shows that a refusal sends nothing. The expected documents are
//! written by hand. Input: `fixtures/manifest/cli-args.json`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_cli::args::{raw_paths, Args, HandleReader, RawPath, UNITS};
use fid_cli::dispatch::{prepare, Gate, Prepared};
use fid_cli::gate::PreSend;
use fid_cli::tree::{emit, parse_tree, CliMajor, CliTree};
use fid_surface::roots::PrincipalKind;
use fid_surface::{project, Envelope, ErrorCode, JsonTypes};
use fid_types::CommandId;
use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

const COMMAND: &str = "demo.set_offset@1";

fn tree() -> CliTree {
    tree_with(&[])
}

/// The tree of the fixture, with each text of its JSON replaced that stands there once.
fn tree_with(changes: &[(&str, &str)]) -> CliTree {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/manifest/cli-args.json");
    let projection = project(&std::fs::read(file).unwrap()).unwrap();
    let mut text = String::from_utf8(emit(&projection).unwrap().bytes).unwrap();
    for (from, to) in changes {
        assert_eq!(text.matches(from).count(), 1, "{from} in {text}");
        text = text.replace(from, to);
    }
    parse_tree(text.as_bytes()).unwrap()
}

/// Opens one handle.
struct OneFile(&'static str, Vec<u8>);

impl HandleReader for OneFile {
    fn open(&mut self, handle: &str) -> Result<Box<dyn Read + '_>, String> {
        if handle == self.0 {
            Ok(Box::new(self.1.as_slice()))
        } else {
            Err("no such file\u{1b}[31m\n".to_string())
        }
    }
}

struct OpenGate;

impl Gate for OpenGate {
    fn class_and_dry_run(&self, _: &CliMajor, _: bool) -> Result<(), Box<Envelope>> {
        Ok(())
    }

    fn raw_paths(&self, _: PrincipalKind, _: &CliMajor, _: &CValue) -> Result<(), Box<Envelope>> {
        Ok(())
    }
}

/// The parameters sent for `args` and `stdin`, as canonical JSON, or the refusal's message.
fn sent(args: &[&str], stdin: &[u8]) -> Result<String, String> {
    sent_by(&tree(), args, stdin)
}

fn sent_by(tree: &CliTree, args: &[&str], stdin: &[u8]) -> Result<String, String> {
    let argv: Vec<String> = ["demo", "set-offset"].iter().chain(args).map(|a| (*a).to_string()).collect();
    let mut stdin = stdin;
    let mut files = OneFile("root:in/params.json", br#"{"count":7}"#.to_vec());
    let mut parser = Args { stdin: &mut stdin, handles: &mut files };
    match prepare(tree, PrincipalKind::Script, &argv, &mut parser, &OpenGate) {
        Prepared::Send { invocation, .. } => {
            Ok(String::from_utf8(to_canonical_bytes(&invocation.params).unwrap()).unwrap())
        }
        Prepared::Refused { envelope, .. } => {
            assert_eq!(envelope.command_id, COMMAND);
            let error = envelope.error.unwrap();
            assert_eq!(error.code, ErrorCode::UsageError, "{}", error.message);
            Err(error.message)
        }
        other => panic!("{other:?}"),
    }
}

/// The refusal of `--<flag> <raw>`, which names the parameter.
fn refused(flag: &str, raw: &str) -> String {
    let message = sent(&[flag, raw], b"").unwrap_err();
    let name = flag.trim_start_matches('-').replace('-', "_");
    assert!(message.contains(&format!("parameter `{name}`")), "{message}");
    message
}

/// AC-1, AC-2, REQ-003: the digits and the unit arrive as typed, with or without a space.
#[test]
fn a_quantity_is_sent_as_typed() {
    for (raw, value, unit) in [
        ("12.700mm", "12.700", "mm"),
        ("12.700 mm", "12.700", "mm"),
        ("1.2700e1 mm", "1.2700e1", "mm"),
        ("-0.50in", "-0.50", "in"),
        ("+007.10E-03\t um", "+007.10E-03", "um"),
        ("007mm", "007", "mm"),
        ("12\"", "12", r#"\""#),
        // An `e` that no exponent follows belongs to the unit.
        ("3ell", "3", "ell"),
        ("3e-x", "3", "e-x"),
        ("1234567890.12345678901234567890mm", "1234567890.12345678901234567890", "mm"),
        // The unit of a pure number.
        ("0.50 1", "0.50", "1"),
        // The bus knows the units; here they are not checked.
        ("1 furlong", "1", "furlong"),
    ] {
        let want = format!(r#"{{"offset":{{"unit":"{unit}","value":"{value}"}}}}"#);
        assert_eq!(sent(&["--offset", raw], b""), Ok(want.clone()), "{raw}");
        assert_eq!(sent(&[&format!("--offset={raw}")], b""), Ok(want), "{raw}");
    }
    // The bus reads no sign beyond ASCII, so the two that look like the one for micro are written as it is there.
    for micro in ["3 \u{b5}m", "3\u{3bc}m"] {
        let want = r#"{"offset":{"unit":"um","value":"3"}}"#;
        assert_eq!(sent(&["--offset", micro], b""), Ok(want.to_string()), "{micro}");
    }
}

/// How the tree declares the quantity of `--load`.
const MASS: &str = r#""quantity_kind":"mass""#;

/// AC-7, REQ-007: a pure number may leave out its unit `1`, alone and in an array. The digits stay as
/// typed, and a unit that is there is sent as it is, for the bus to judge.
#[test]
fn a_pure_number_needs_no_unit() {
    let load = |kind: &str| [MASS, &format!(r#""quantity_kind":"{kind}""#)].map(str::to_string);
    let [mass, pure] = load("dimensionless");
    let tree = tree_with(&[
        (&mass, &pure),
        (r#""unit":"kg""#, r#""unit":"1""#),
        (
            r#""items":{"accepts":["number"],"quantity_kind":"length"}"#,
            r#""items":{"accepts":["number"],"quantity_kind":"dimensionless"}"#,
        ),
    ]);
    for (raw, value, unit) in [
        ("0.50", "0.50", "1"),
        ("-1", "-1", "1"),
        ("+007.10E-03 ", "+007.10E-03", "1"),
        ("0.50 1", "0.50", "1"),
        ("5%", "5", "%"),
        ("3mm", "3", "mm"),
    ] {
        let want = format!(r#"{{"load":{{"unit":"{unit}","value":"{value}"}}}}"#);
        assert_eq!(sent_by(&tree, &["--load", raw], b""), Ok(want.clone()), "{raw}");
        assert_eq!(sent_by(&tree, &[&format!("--load={raw}")], b""), Ok(want), "{raw}");
    }
    let normal = ["--corner", "0", "--corner", "-1.0", "--corner", "0 1"];
    let each = |value: &str| format!(r#"{{"unit":"1","value":"{value}"}}"#);
    let want = format!(r#"{{"corner":[{},{},{}]}}"#, each("0"), each("-1.0"), each("0"));
    assert_eq!(sent_by(&tree, &normal, b""), Ok(want));
    for raw in ["", ".5", "5.", "1,5", "1 2", "x"] {
        let message = sent_by(&tree, &["--load", raw], b"").unwrap_err();
        assert!(message.contains("parameter `load`"), "{message}");
        assert!(message.contains("is not a decimal number (dimensionless; accepted units: 1)"), "{message}");
    }
    // Every other quantity still needs its unit, and so does this one with another unit declared.
    assert!(sent_by(&tree, &["--offset", "1"], b"").unwrap_err().contains("has no unit"));
    for kind in ["angle", "time", "mass", "ratio", "dimensionless"] {
        let [mass, other] = load(kind);
        let tree = tree_with(&[(&mass, &other)]);
        let message = sent_by(&tree, &["--load", "2"], b"").unwrap_err();
        assert!(message.contains("has no unit"), "{kind}: {message}");
    }
}

/// REQ-008: zero is the same length in every unit. It arrives with its digits, in SI. The zero of a kind
/// for which that is not said still needs its unit.
#[test]
fn a_length_of_zero_needs_no_unit() {
    for raw in ["0", "0.000", "-0", "0e5"] {
        assert_eq!(sent(&["--offset", raw], b""), Ok(format!(r#"{{"offset":{{"unit":"m","value":"{raw}"}}}}"#)));
    }
    assert!(refused("--load", "0").contains("has no unit (mass"));
    for raw in ["0.0001", "1e-300", "1e-9999999999"] {
        assert!(refused("--offset", raw).contains("Say the unit"), "{raw}");
    }
}

/// AC-3, REQ-002.
#[test]
fn a_quantity_without_a_unit_is_refused_with_the_accepted_ones() {
    for raw in ["12.7", "12.7 ", "1e3", "-4"] {
        let message = refused("--offset", raw);
        assert!(message.contains("has no unit"), "{message}");
        assert!(message.contains("length; accepted units: cm, ft, in, m, mm, nm, thou, um"), "{message}");
        let raw = raw.trim();
        assert!(message.contains(&format!(" has no unit. Say the unit: {raw}mm or {raw}in (")), "{message}");
    }
    // What a message would cut is not proposed.
    let long = refused("--offset", &format!("1{}", "0".repeat(80)));
    assert!(long.contains("Say the unit: 0.1mm or 0.1in ("), "{long}");
    // The catalogue has no unit of mass: the declared one is named.
    assert!(refused("--load", "30").contains("(mass; declared unit: kg)"));
    for raw in [
        "",
        "mm",
        "12,7mm",
        "1.2.3mm",
        "12 7mm",
        "12 11",
        "--12mm",
        ".mm",
        "-",
        "e3mm",
        "\u{663}mm",
        // Not numbers of the bus.
        ".5mm",
        "5.mm",
        "5.",
        "5.e3mm",
        "\u{2212}5mm",
        // The number goes on, or the unit is not one word that can be seen.
        "12-3mm",
        "12+3mm",
        "12\u{663}mm",
        "12.7 mm ",
        "12 mm\n",
        "12 m m",
        "12mm\u{202e}x",
        "12\u{1b}[2Jmm",
        "1e 1",
    ] {
        let message = refused("--offset", raw);
        assert!(message.contains("is not a decimal number with a unit"), "{raw}: {message}");
    }
}

#[test]
fn the_units_in_messages_are_those_of_the_catalogue() {
    let CValue::Obj(catalogue) = fid_registry_build::workspace_catalogue().unwrap().to_value() else { panic!() };
    let CValue::Arr(kinds) = &catalogue["kinds"] else { panic!("{catalogue:?}") };
    // REQ-007 rests on this: no other kind has the unit `1`, and pure numbers have no other unit.
    let pure: Vec<_> = UNITS.iter().filter(|(_, units)| units.contains(&"1")).collect();
    assert_eq!(pure, [&("dimensionless", &["1"][..])]);
    let text = |v: &CValue| if let CValue::Str(s) = v { s.clone() } else { panic!("{v:?}") };
    let mut published = BTreeMap::new();
    for kind in kinds {
        let CValue::Obj(kind) = kind else { panic!() };
        let CValue::Arr(units) = &kind["units"] else { panic!() };
        let symbol = |u: &CValue| if let CValue::Obj(u) = u { text(&u["symbol"]) } else { panic!() };
        let mut symbols: Vec<String> = units.iter().map(symbol).collect();
        symbols.sort();
        published.insert(text(&kind["kind"]), symbols);
    }
    let ours: BTreeMap<String, Vec<String>> =
        UNITS.iter().map(|(k, us)| ((*k).to_string(), us.iter().map(|u| (*u).to_string()).collect())).collect();
    assert_eq!(ours, published);
}

/// The declaration decides what a text means, not its looks.
#[test]
fn each_declaration_reads_its_own_way() {
    for (flag, raw, want) in [
        ("--label", "true", r#"{"label":"true"}"#),
        ("--label", "12.70", r#"{"label":"12.70"}"#),
        ("--label", "", r#"{"label":""}"#),
        ("--mode", "fast", r#"{"mode":"fast"}"#),
        ("--note", "null", r#"{"note":"null"}"#),
        ("--frame", "0012", r#"{"frame":"0012"}"#),
        ("--file", "root:in/a.stl", r#"{"file":"root:in/a.stl"}"#),
        ("--deep", "false", r#"{"deep":false}"#),
        ("--count", "-12", r#"{"count":-12}"#),
        ("--count", "9007199254740992", r#"{"count":9007199254740992}"#),
        ("--ratio", "0.25", r#"{"ratio":0.25}"#),
        ("--ratio", "-1.50e-3", r#"{"ratio":-0.0015}"#),
        ("--ratio", "0.30000000000000004", r#"{"ratio":0.30000000000000004}"#),
        ("--ratio", "-0.0", r#"{"ratio":0}"#),
        // Only fractions are allowed, which is still a number.
        ("--share", "0.5", r#"{"share":0.5}"#),
        ("--anchor", r#"{"x":[1,"a"]}"#, r#"{"anchor":{"x":[1,"a"]}}"#),
        ("--place", r#""mm""#, r#"{"place":"mm"}"#),
        ("--payload", "[1, null]", r#"{"payload":[1,null]}"#),
        ("--payload", "12", r#"{"payload":12}"#),
    ] {
        assert_eq!(sent(&[flag, raw], b""), Ok(want.to_string()), "{flag} {raw}");
    }
    for (flag, raw, why) in [
        ("--deep", "True", "neither `true` nor `false`"),
        ("--deep", "1", "neither"),
        ("--count", "1.5", "not a whole number"),
        ("--count", "12mm", "not a decimal number without a unit"),
        ("--count", "NaN", "not a decimal number"),
        ("--ratio", "inf", "not a decimal number"),
        ("--ratio", "0x10", "not a decimal number"),
        ("--ratio", "1 2", "not a decimal number"),
        ("--place", "mm", "in which a text has quotes"),
        ("--payload", "", "not valid JSON"),
    ] {
        let message = refused(flag, raw);
        assert!(message.contains(why), "{flag} {raw}: {message}");
    }
}

/// REQ-006: a number that JSON cannot carry is refused, not rounded, wherever it stands.
#[test]
fn a_number_is_never_rounded() {
    for (flag, raw) in [
        ("--count", "9007199254740993"),
        ("--ratio", "0.1234567890123456789"),
        ("--ratio", "1e400"),
        ("--ratio", "1e-400"),
        ("--ratio", "1e99999999999999999999"),
        ("--payload", r#"{"a":["\"1.5",{"b":9007199254740993}]}"#),
    ] {
        let message = refused(flag, raw);
        assert!(message.contains("without changing its value") || message.contains("decimal"), "{raw}: {message}");
    }
    let anchor = sent(&["--anchor", r#"{"x":0.1234567890123456789}"#], b"").unwrap_err();
    assert!(anchor.starts_with("params_parse: ") && anchor.contains("`0.1234567890123456789`"), "{anchor}");
    let document = sent(&["--params", "-"], br#"{"ratio":0.1234567890123456789}"#).unwrap_err();
    assert!(document.contains("without changing its value"), "{document}");
    // Digits in a text are no numbers, and a text ends at its own quote.
    let text = r#"{"payload":{"a\\":"9007199254740993","b\"9007199254740993":1.0}}"#;
    let want = r#"{"payload":{"a\\":"9007199254740993","b\"9007199254740993":1}}"#;
    assert_eq!(sent(&["--params", "-"], text.as_bytes()), Ok(want.to_string()));
}

#[test]
fn an_array_takes_one_element_per_flag() {
    for (args, want) in [
        (&["--tags", "a,b", "--tags", "1"][..], r#"{"tags":["a,b","1"]}"#),
        (&["--steps=3", "--steps", "4"], r#"{"steps":[3,4]}"#),
        (
            &["--corner", "1.0mm", "--corner", "2in"],
            r#"{"corner":[{"unit":"mm","value":"1.0"},{"unit":"in","value":"2"}]}"#,
        ),
        (&["--points", "[1,2]", "--points", "[3,4]"], r#"{"points":[[1,2],[3,4]]}"#),
        // What an element is cannot be told here, so it is JSON and a text has its quotes.
        (&["--pair", r#""a""#, "--pair", "1"], r#"{"pair":["a",1]}"#),
        (&["--names", r#""7""#, "--names", "7"], r#"{"names":["7",7]}"#),
    ] {
        assert_eq!(sent(args, b""), Ok(want.to_string()), "{args:?}");
    }
    assert!(refused("--corner", "1.0").contains("has no unit"));
    assert!(refused("--steps", "x").contains("not a decimal number"));
    refused("--pair", "a");
    refused("--names", "a");
}

/// AC-4: flags win over the document, name by name.
#[test]
fn flags_go_over_the_params_document() {
    let stdin = br#"{"offset":{"value":"3","unit":"in"},"label":"a"}"#;
    let want = r#"{"label":"b","offset":{"unit":"in","value":"3"}}"#;
    assert_eq!(sent(&["--params", "-", "--label", "b"], stdin), Ok(want.to_string()));
    assert_eq!(sent(&["--label", "b", "--params=-"], stdin), Ok(want.to_string()));
    for source in ["@root:in/params.json", "root:in/params.json"] {
        assert_eq!(sent(&["--params", source], b""), Ok(r#"{"count":7}"#.to_string()));
    }
}

/// AC-5 and the other refusals of a document.
#[test]
fn a_bad_params_document_is_refused() {
    let nested = |n: usize| format!(r#"{{"payload":{}{}}}"#, "[".repeat(n), "]".repeat(n)).into_bytes();
    let filled = |n: usize| format!(r#"{{"label":"{}"}}"#, "a".repeat(n - 12)).into_bytes();
    assert!(sent(&["--params", "-"], &nested(31)).is_ok());
    assert_eq!(filled(1 << 20).len(), 1 << 20);
    assert!(sent(&["--params", "-"], &filled(1 << 20)).is_ok());
    for (stdin, start) in [
        (filled((1 << 20) + 1), "params_too_large: "),
        (vec![b' '; 2 << 20], "params_too_large: "),
        (nested(32), "params_too_large: the value of `--params` is nested deeper than 32 levels"),
        (b"".to_vec(), "params_parse: "),
        (b"[1]".to_vec(), "params_parse: the value of `--params` must be a JSON object"),
        (br#"{"a":1,"a":2}"#.to_vec(), "params_parse: "),
        (b"{\"a\":\"\xff\"}".to_vec(), "params_parse: "),
    ] {
        let message = sent(&["--params", "-"], &stdin).unwrap_err();
        assert!(message.starts_with(start), "{message}");
    }
    for (source, why) in [
        ("params.json", "takes `-` for standard input or a file handle"),
        ("@C:\\params.json", "takes `-` for standard input or a file handle"),
        ("@root:in/other.json", "cannot read `@root:in/other.json` for `--params`: no such file\\u{1b}[31m\\n"),
    ] {
        let message = sent(&["--params", source], b"").unwrap_err();
        assert!(message.contains(why), "{message}");
    }
}

/// Messages repeat a typed text escaped and cut.
#[test]
fn a_message_shows_a_text_safely() {
    let message = refused("--offset", &format!("\u{1b}[2J\u{202e}{}", "x".repeat(5000)));
    assert!(message.contains(r"\u{1b}[2J\u{202e}xxx") && message.contains('…'), "{message}");
    assert!(message.len() < 300 && !message.contains(['\u{1b}', '\u{202e}']), "{message}");
}

/// REQ-005: raw paths are found in what will be sent, whether a flag or the document gave them.
#[test]
fn raw_paths_are_marked() {
    let tree = tree();
    let major = tree.find("demo", "set-offset").unwrap().major(1).unwrap();
    assert_eq!(major.command_id, CommandId::parse(COMMAND).unwrap());
    let marked = |params: &str| {
        let params = parse(params.as_bytes()).unwrap();
        let found = raw_paths(major, &params);
        found.iter().map(|RawPath { param, value }| format!("{param}={value}")).collect::<Vec<_>>()
    };
    assert_eq!(
        marked(r#"{"file":"a.stl","label":"b.stl","other_file":"ROOT:in/c"}"#),
        ["file=a.stl", "other_file=ROOT:in/c"]
    );
    assert_eq!(marked(r#"{"file":"root:in/a.stl","other_file":null}"#), [""; 0]);
    assert_eq!(marked(r#"{"file":""}"#), ["file="]);
}

fn workspace_tree() -> CliTree {
    let catalogue = fid_registry_build::workspace_catalogue().unwrap();
    let manifest = fid_registry_build::build_workspace(&catalogue).unwrap();
    parse_tree(&emit(&project(&manifest.bytes).unwrap()).unwrap().bytes).unwrap()
}

/// Exercise the generated flag table and the same pre-send checks used by fid.
fn geo(tree: &CliTree, args: &[&str], mut stdin: &[u8]) -> Prepared {
    let argv: Vec<String> = std::iter::once("geo").chain(args.iter().copied()).map(str::to_owned).collect();
    let mut files = OneFile("root:in/params.json", vec![]);
    let mut parser = Args { stdin: &mut stdin, handles: &mut files };
    prepare(tree, PrincipalKind::Script, &argv, &mut parser, &PreSend)
}

#[test]
fn project_points_takes_one_json_value_for_either_source() {
    let tree = workspace_tree();
    let target = "00112233-4455-6677-8899-aabbccddeeff";
    let id = "0190a0b0-0000-7000-8000-000000000001";
    let quoted = format!(r#""{id}""#);
    // An ID needs no quotes: the parameter takes a text or a list, and this is no list.
    for (points, sent) in
        [("[[0,1,2],[3,4,5]]", "[[0,1,2],[3,4,5]]"), (quoted.as_str(), quoted.as_str()), (id, quoted.as_str())]
    {
        let call = geo(&tree, &["project-points", "--target", target, "--points", points], b"");
        let Prepared::Send { invocation, .. } = call else { panic!("{call:?}") };
        assert_eq!(invocation.command_id.as_str(), "geo.project_points@1");
        let expected = format!(r#"{{"target":"{target}","points":{sent}}}"#);
        assert_eq!(invocation.params, parse(expected.as_bytes()).unwrap());
    }
    let call = geo(&tree, &["project-points", "--target", target, "--points", "[[0,1,2]"], b"");
    let Prepared::Refused { envelope, .. } = call else { panic!("{call:?}") };
    assert_eq!(envelope.error.unwrap().code, ErrorCode::UsageError);
}

#[test]
fn geometry_wire_names_are_available_through_the_params_document() {
    let tree = workspace_tree();
    for (verb, tag, queries) in
        [("evaluate-curve", "line", "[0.25,0.5]"), ("evaluate-surface", "plane", "[[0.25,0.5]]")]
    {
        let def = format!(r#"{{"type":"{tag}","origin":[0,0,0],"axis":[0,0,1],"ref_dir":[1,0,0]}}"#);
        let args = [verb, "--def", &def, "--order", "1", "--params", "-"];
        let document = format!(r#"{{"params":{queries},"order":2}}"#);
        let call = geo(&tree, &args, document.as_bytes());
        let Prepared::Send { invocation, .. } = call else { panic!("{call:?}") };
        assert_eq!(invocation.command_id.as_str(), format!("geo.{}@1", verb.replace('-', "_")));
        let expected = format!(r#"{{"def":{def},"params":{queries},"order":1}}"#);
        assert_eq!(invocation.params, parse(expected.as_bytes()).unwrap());
        let missing = geo(&tree, &args, b"{}");
        let Prepared::Refused { envelope, .. } = missing else { panic!("{missing:?}") };
        assert!(envelope.error.unwrap().message.contains("given through `--params`"));
    }

    // The bus preview switch and the optional property are independent.
    let body = "00112233-4455-6677-8899-aabbccddeeff";
    let args = ["extract-nominal", "--body", body, "--vertices", "#1", "--dry-run", "--params", "-"];
    for document in [r#"{"dry_run":true}"#, "{}"] {
        let call = geo(&tree, &args, document.as_bytes());
        let Prepared::Send { invocation, .. } = call else { panic!("{call:?}") };
        assert_eq!(invocation.command_id.as_str(), "geo.extract_nominal@1");
        assert!(invocation.dry_run);
        let CValue::Obj(mut expected) = parse(document.as_bytes()).unwrap() else { panic!() };
        expected.insert("body".into(), CValue::Str(body.into()));
        expected.insert("vertices".into(), CValue::Arr(vec![CValue::Str("#1".into())]));
        assert_eq!(invocation.params, CValue::Obj(expected));
    }
}

/// Every parameter of the program's own commands can be read: none accepts nothing, and each
/// path is a single text.
#[test]
fn every_parameter_of_the_workspace_can_be_read() {
    let tree = workspace_tree();
    let (mut params, mut as_json) = (0, Vec::new());
    for major in tree.domains.values().flatten().flat_map(|c| &c.majors) {
        for p in &major.params {
            params += 1;
            assert_ne!(p.accepts, JsonTypes::NONE, "{} {}", major.command_id, p.name);
            let types = p.accepts.without_null().names();
            assert!(!p.path_like || types == ["string"], "{} {}", major.command_id, p.name);
            if types.len() > 1 && p.quantity_kind.is_none() {
                as_json.push(format!("{} {}", major.command_id, p.name));
            }
        }
    }
    assert!(params > 300, "{params}");
    // Unions take JSON. Only explicitly enumerated preset names also work unquoted.
    assert_eq!(
        as_json,
        [
            "export.mesh_3mf@1 meshes",
            "geo.project_points@1 points",
            "report.add_block@1 payload",
            "settings.set_admin_value@1 value",
            "settings.set_value@1 value",
            "stats.compute_dataset@1 dataset",
            "view.set_viewports@1 layout",
            "view.set_viewports@1 sync"
        ]
    );
}

#[test]
fn structured_unions_accept_only_declared_text_presets_without_quotes() {
    let tree = workspace_tree();
    let mut files = OneFile("root:in/params.json", vec![]);
    let mut parser = Args { stdin: &mut std::io::empty(), handles: &mut files };
    let mut attempt = |layout: &str| {
        let argv = ["view", "set-viewports", "--layout", layout, "--sync", "full", "--json"].map(str::to_owned);
        prepare(&tree, PrincipalKind::Script, &argv, &mut parser, &PreSend)
    };
    for choice in ["quad", r#""quad""#] {
        let Prepared::Send { invocation, .. } = attempt(choice) else { panic!("preset {choice} was refused") };
        assert_eq!(invocation.params, parse(br#"{"layout":"quad","sync":"full"}"#).unwrap());
    }
    assert!(matches!(attempt("madeup"), Prepared::Refused { .. }));
    assert!(matches!(attempt(r#"{"dir":"H","a":"single","b":"single","ratio":"0.25"}"#), Prepared::Send { .. }));
}

fn viewer_call(tree: &CliTree, args: &[&str], input: &[u8]) -> Prepared {
    let mut files = OneFile("root:input/shape.json", input.to_vec());
    let mut parser = Args { stdin: &mut std::io::empty(), handles: &mut files };
    let argv: Vec<_> = std::iter::once("view").chain(args.iter().copied()).map(str::to_owned).collect();
    prepare(tree, PrincipalKind::Script, &argv, &mut parser, &PreSend)
}

#[test]
fn generated_array_shortcuts_keep_typed_parameters() {
    let tree = workspace_tree();
    let a = "00112233-4455-6677-8899-aabbccddeeff";
    let b = "11112233-4455-6677-8899-aabbccddeeff";
    let both = format!("{a},{b}");
    let highlight =
        |entities: &str| viewer_call(&tree, &["highlight", "--viewport", "main", "--entities", entities], b"");
    let Prepared::Send { invocation, .. } = highlight(&both) else { panic!("expected a pair of references") };
    let CValue::Obj(params) = invocation.params else { panic!() };
    let refs = CValue::Arr([a, b].map(|id| CValue::Str(id.to_owned())).to_vec());
    assert_eq!(params["entities"], refs);
    assert!(matches!(highlight(&format!("{a},,{b}")), Prepared::Refused { .. }));

    let polygon = include_bytes!("../../../fixtures/viz/pick/lasso-cloud/polygon.json");
    let lasso = |path: &str, content: &[u8]| {
        viewer_call(
            &tree,
            &["resolve-lasso", "--view", "main", "--polygon", path, "--mode", "through", "--targets", &both, "--json"],
            content,
        )
    };
    for handle in ["root:input/shape.json", "@root:input/shape.json"] {
        let Prepared::Send { invocation, .. } = lasso(handle, polygon) else { panic!("expected approved polygon") };
        let CValue::Obj(params) = invocation.params else { panic!() };
        assert_eq!(params["polygon"], parse(polygon).unwrap());
        assert_eq!(params["targets"], refs);
    }
    let repeated = viewer_call(
        &tree,
        &[
            "resolve-lasso",
            "--view",
            "main",
            "--polygon",
            "[1,1]",
            "--polygon",
            "[3,5]",
            "--polygon",
            "[2,9]",
            "--mode",
            "visible",
        ],
        b"",
    );
    let Prepared::Send { invocation, .. } = repeated else { panic!("repeated positions") };
    let CValue::Obj(params) = invocation.params else { panic!() };
    assert_eq!(params["polygon"], parse(b"[[1,1],[3,5],[2,9]]").unwrap());
    for path in ["/tmp/shape.json", "root:missing/shape.json", "@../shape.json"] {
        assert!(matches!(lasso(path, polygon), Prepared::Refused { .. }));
    }
    for bad in [b"{}".as_slice(), b"[1,2]", b"[]", b"[[1,2],", &vec![b' '; 1_048_577]] {
        assert!(matches!(lasso("root:input/shape.json", bad), Prepared::Refused { .. }));
    }
}

#[test]
fn catalog_registration_reads_its_source_without_selecting_a_writable_project() {
    let tree = workspace_tree();
    let mut files = OneFile("root:in/params.json", vec![]);
    let mut stdin = &b""[..];
    let mut parser = Args { stdin: &mut stdin, handles: &mut files };
    let argv = ["stats", "register-catalog", "--project", "root://projects/p1", "--json"].map(String::from);
    let call = prepare(&tree, PrincipalKind::Script, &argv, &mut parser, &PreSend);
    let Prepared::Send { invocation, reserved, .. } = call else { panic!("{call:?}") };
    assert!(reserved.project.is_none());
    let CValue::Obj(values) = invocation.params else { panic!() };
    assert_eq!(values["project"], CValue::Str("root://projects/p1".into()));
}

/// `--flag` alone is `true` for every boolean parameter of the program, at the end of the line and before
/// another flag. A value may still follow, and one that is not a boolean is refused.
#[test]
fn a_boolean_flag_alone_is_true() {
    let tree = workspace_tree();
    let given = |args: &[&str]| -> Result<CValue, String> {
        let args: Vec<String> = args.iter().map(|a| (*a).to_string()).collect();
        let mut parser = Args { stdin: &mut std::io::empty(), handles: &mut OneFile("", Vec::new()) };
        match prepare(&tree, PrincipalKind::Script, &args, &mut parser, &PreSend) {
            Prepared::Send { invocation, .. } => {
                let CValue::Obj(params) = invocation.params else { panic!() };
                Ok(params["scale"].clone())
            }
            Prepared::Refused { envelope, .. } => Err(envelope.error.unwrap().message),
            other => panic!("{other:?}"),
        }
    };
    let pairs = ["--pairs", "{}"];
    let run = ["align", "run-point-pairs"];
    for (args, expected) in [
        ([&run[..], &pairs, &["--scale"]].concat(), Ok(CValue::Bool(true))),
        ([&run[..], &["--scale"], &pairs].concat(), Ok(CValue::Bool(true))),
        ([&run[..], &["--scale", "false"], &pairs].concat(), Ok(CValue::Bool(false))),
        ([&run[..], &["--scale=false"], &pairs].concat(), Ok(CValue::Bool(false))),
    ] {
        assert_eq!(given(&args), expected, "{args:?}");
    }
    assert!(given(&[&run[..], &["--scale", "yes"], &pairs].concat()).unwrap_err().contains("neither `true` nor"));
    // The rule is that of the declaration, so it holds for every one of them.
    let booleans = tree.domains.values().flatten().flat_map(|c| &c.majors).flat_map(|m| &m.params);
    assert!(booleans.filter(|p| p.accepts.without_null().names() == ["boolean"]).count() > 10);
}
