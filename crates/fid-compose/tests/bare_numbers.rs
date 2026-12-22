//! A length, an area or an angle on the command line has its unit, in every command of the program
//! (`AUTO.CLI.ARGS` REQ-002, REQ-008): the same script must mean the same for everyone, so a number
//! alone is taken neither as metres nor as the unit that the user has set.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_cli::args::{Args, HandleReader};
use fid_cli::dispatch::{has_flag, prepare, Prepared};
use fid_cli::gate::PreSend;
use fid_cli::tree::{CliCommand, CliMajor, CliTree};
use fid_compose::workspace_tree;
use fid_surface::roots::PrincipalKind;

struct NoFiles;

impl HandleReader for NoFiles {
    fn open(&mut self, _: &str) -> Result<Box<dyn std::io::Read + '_>, String> {
        Err("no files here".to_string())
    }
}

/// What `fid` says to the arguments before anything is sent; `None`: it would send them.
fn said(tree: &CliTree, argv: &[&str]) -> Option<String> {
    let argv: Vec<String> = argv.iter().map(|a| (*a).to_string()).collect();
    let mut args = Args { stdin: &mut std::io::empty(), handles: &mut NoFiles };
    match prepare(tree, PrincipalKind::Script, &argv, &mut args, &PreSend) {
        Prepared::Send { .. } => None,
        Prepared::Refused { envelope, .. } => Some(envelope.error.unwrap().message),
        other => panic!("{argv:?}: {other:?}"),
    }
}

/// The help as `fid` prints it: with the parameter schema of the command.
fn help_of(tree: &CliTree, command: &CliCommand, major: &CliMajor) -> String {
    let defs = fid_compose::workspace_defs().unwrap();
    let def = defs.iter().find(|d| format!("{}@{}", d.id, d.major) == major.command_id.as_str()).unwrap();
    tree.render_command_help(command, major, Some(&def.params_schema))
}

/// What to type instead of `value` alone.
fn advice(kind: &str, value: &str) -> Option<String> {
    Some(match kind {
        "length" => format!("Say the unit: {value}mm or {value}in"),
        "area" => format!("Say the unit: {value}m2"),
        "angle" => format!("Say the unit: {value}deg or {value}rad"),
        _ => return None,
    })
}

#[test]
fn no_command_guesses_the_unit_of_a_number() {
    let tree = workspace_tree().unwrap();
    let mut seen = 0;
    for command in tree.domains.values().flatten() {
        for major in &command.majors {
            for param in &major.params {
                let kind = param.items.as_ref().map_or(&param.quantity_kind, |i| &i.quantity_kind);
                let Some(kind) = kind.as_deref().filter(|k| advice(k, "").is_some()) else { continue };
                let (flag, number) = (format!("--{}", param.name.replace('_', "-")), major.major.to_string());
                let run = |raw: &str| {
                    let mut argv: Vec<&str> = command.path.iter().skip(1).map(String::as_str).collect();
                    let value = format!("{flag}={raw}");
                    argv.extend(["--major", &number, &value]);
                    said(&tree, &argv)
                };
                for raw in ["0.1", "-0.1", "1e-3"] {
                    let why = run(raw).unwrap_or_default();
                    assert!(why.contains(&advice(kind, raw).unwrap()), "{:?} {flag} {raw}: {why}", command.path);
                }
                // Nothing is nothing in every unit. What is still missing is another flag.
                for raw in ["0", "0.000", "-0"] {
                    let why = run(raw).unwrap_or_default();
                    assert!(why.is_empty() || why.contains("missing"), "{:?} {flag} {raw}: {why}", command.path);
                }
                seen += 1;
            }
        }
    }
    assert!(seen > 90, "{seen}");
}

/// The flags whose value is a text or several numbers.
#[test]
fn the_written_forms_need_the_unit_too() {
    let tree = workspace_tree().unwrap();
    let id = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let near = ["geo", "query-radius", id, "--points", "[0,0,0]", "--radius"];
    let frame = ["geo", "create-frame", "--name", "a", "--parent", "world", "--translation"];
    let bands = ["compare", "surface-bin", "--field", id, "--bands"];
    let onto = ["geo", "project-points", "--target", id, "--points", "[[0,0,0]]", "--max-distance"];
    for (start, wrong, right) in [
        (&near[..], "2", ["2mm", "0"]),
        (&frame[..], "0,2,0", ["0,2mm,0", "0,0,0"]),
        (&bands[..], "0mm,2", ["-0.3mm,0,0.3 mm", "0,1in"]),
        (&onto[..], "2", ["2 mm", "0"]),
    ] {
        let why = said(&tree, &[start, &[wrong]].concat()).unwrap_or_default();
        assert!(why.contains("Say the unit: 2mm or 2in"), "{start:?}: {why}");
        for raw in right {
            assert_eq!(said(&tree, &[start, &[raw]].concat()), None, "{start:?} {raw}");
        }
    }
    // A JSON document is in the units of the schema.
    let params = format!(r#"{{"bands":[0,0.0001],"field":"{id}"}}"#);
    let mut stdin = params.as_bytes();
    let mut args = Args { stdin: &mut stdin, handles: &mut NoFiles };
    let argv = ["compare", "surface-bin", "--params", "-"].map(String::from);
    let sent = prepare(&tree, PrincipalKind::Script, &argv, &mut args, &PreSend);
    assert!(matches!(sent, Prepared::Send { .. }), "{sent:?}");
}

/// The help says so where such a value is taken, and what a list is made of.
#[test]
fn the_help_says_that_the_unit_is_needed() {
    let tree = workspace_tree().unwrap();
    let help = |id: &str| {
        let command = tree.domains.values().flatten().find(|c| c.command_id == id).unwrap();
        help_of(&tree, command, command.default_major().unwrap())
    };
    let bins = help("compare.surface_bin");
    assert!(bins.contains("--bands (array, quantity=length, required)"), "{bins}");
    assert!(bins.contains("0.1mm or 0.1in") && bins.contains("--params"), "{bins}");
    assert!(!help("project.create_part").contains("0.1mm"));
}

/// The parameters whose length, area or angle is a text, or beside its unit. Their schema does not say what
/// they are, so the second half finds those that nobody has put on the list.
#[test]
fn what_is_written_as_a_text_needs_the_unit_too() {
    use fid_cli::written::WRITTEN;
    let tree = workspace_tree().unwrap();
    let majors = || tree.domains.values().flatten().flat_map(|c| c.majors.iter().map(move |m| (c, m)));
    for (id, name, kind) in WRITTEN {
        let (command, major) = majors().find(|(_, m)| m.command_id.as_str() == id).unwrap();
        assert!(major.params.iter().any(|p| p.name == name), "{id} {name}");
        let help = help_of(&tree, command, major);
        if id == "align.set_matrix@1" {
            assert!(help.contains("needs --length-unit"), "{help}");
            continue;
        }
        assert!(help.contains("0.1mm or 0.1in"), "{id}");
        let run = |raw: &str| {
            let mut argv: Vec<String> = command.path.iter().skip(1).cloned().collect();
            argv.push(format!("--{}={raw}", name.replace('_', "-")));
            said(&tree, &argv.iter().map(String::as_str).collect::<Vec<_>>())
        };
        let kind = if kind == "value" { "length" } else { kind };
        let why = run("0.1").unwrap_or_default();
        assert!(why.contains(&advice(kind, "0.1").unwrap()), "{id} {name}: {why}");
        assert!(!run("0").unwrap_or_default().contains("unit"), "{id} {name}");
        let why = run(".5").unwrap_or_default();
        assert!(why.contains(".5") && why.contains("such as"), "{id} {name}: {why}");
    }
    // Names that mean a length, an area or an angle, and what these are here instead.
    const OTHER: [(&str, &str, &str); 10] = [
        (
            "report.enter_reading@1",
            "value",
            "the kind is that of the characteristic; the command refuses a bare number",
        ),
        ("settings.set_admin_value@1", "value", "JSON"),
        ("settings.set_value@1", "value", "JSON"),
        ("unc.derive_instrument_model@1", "values", "a file"),
        ("report.enter_series_reading@1", "values", "as in report.enter_reading"),
        ("compare.surface_cad@1", "nominal", "an element"),
        ("compare.surface_cad@1", "nominal_selection", "a selection"),
        ("compare.surface_preview@1", "nominal", "an element"),
        ("report.set_break_block_layout@1", "repeat_header_rows", "a count"),
        ("report.set_header_ppap@1", "header", "a document"),
    ];
    let words = ["radius", "toler", "distance", "area", "width", "height", "margin", "length", "gap", "spacing"];
    let more = ["deviation", "nominal", "transl", "depth", "thick", "header", "footer", "offset", "matrix", "merge_"];
    let short = ["x", "y", "z", "w", "h", "dx", "dy", "dw", "dh", "angle", "value", "values"];
    for (_, major) in majors() {
        let id = major.command_id.as_str();
        for p in &major.params {
            let declared = p.quantity_kind.is_some() || p.items.as_ref().is_some_and(|i| i.quantity_kind.is_some());
            let plain = p.accepts.without_null().names();
            let named = words.iter().chain(&more).any(|w| p.name.contains(w)) || short.contains(&p.name.as_str());
            let unit_or_count = p.name.ends_with("_unit") || matches!(plain.as_slice(), ["integer"] | ["boolean"]);
            if named && !declared && !unit_or_count {
                let known = |all: &[(&str, &str, &str)]| all.iter().any(|(c, n, _)| *c == id && *n == p.name);
                assert!(known(&WRITTEN) || known(&OTHER), "{id} {}: a length? Then it belongs in WRITTEN", p.name);
            }
        }
    }
}

#[test]
fn what_else_was_taken_without_a_unit() {
    let tree = workspace_tree().unwrap();
    let id = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let noise = |area: &str| said(&tree, &["mesh", "remove-noise", "--mesh", id, "--min-area", area]);
    assert!(noise("0.0001").unwrap().contains("Say the unit: 0.0001m2"));
    assert!(noise("100mm2").unwrap().contains("0.0001m2"));
    assert_eq!(noise("0.0001m2"), None);
    let shift = |x: &str| format!("1,0,0,{x},0,1,0,0,0,0,1,0,0,0,0,1");
    let start =
        ["align", "set-matrix", "--form", "matrix4", "--direction", "data_to_reference", "--order", "row_major"];
    let matrix = |x: &str, unit: &[&str]| said(&tree, &[&start[..], &["--matrix", &shift(x)], unit].concat());
    assert!(matrix("10", &[]).unwrap().contains("Say the unit: --length-unit mm"));
    assert_eq!(matrix("10", &["--length-unit", "mm"]), None);
    assert_eq!(matrix("0", &[]), None);
    let relate = |variant: &str, nominal: &str| {
        let two = ["construct", "relate-elements", "--name", "a", "--inputs", id, "--inputs", id];
        said(&tree, &[&two[..], &["--variant", variant, "--nominal", nominal]].concat())
    };
    assert!(relate("plane_plane_angle", "90").unwrap().contains("Say the unit: 90deg or 90rad"));
    assert!(relate("point_point", "9").unwrap().contains("Say the unit: 9mm or 9in"));
    assert_eq!(relate("point_point", "0"), None);
    assert!(relate("point_point", "1e1").unwrap().contains("Write it as 0.1mm"));
    let motion = ["align", "set-matrix", "--form", "trs", "--direction", "data_to_reference"];
    let turn = r#"{"kind":"quaternion","w":1,"x":0,"y":0,"z":0}"#;
    let trs = |by: &str| said(&tree, &[&motion[..], &["--rotation", turn, "--translation", by]].concat());
    assert_eq!(trs("0,0,0"), None);
    assert!(trs("0,5,0").unwrap().contains("Say the unit: --length-unit mm"));
    // A length with a unit of its own would be read a second time in the unit beside it.
    let nested = |more: &[&str]| {
        let start = ["align", "create-frame", "--name", "a", "--mode", "nested", "--translate", "10mm"];
        said(&tree, &[&start[..], &["--translate", "0", "--translate", "0"], more].concat())
    };
    assert_eq!(nested(&[]), None);
    assert!(nested(&["--unit", "mm"]).unwrap().contains("has its own unit"));

    // What goes with a typed value may stand in the document.
    let with = |document: &str, argv: &[&str]| {
        let argv: Vec<String> = argv.iter().chain(&["--params", "-"]).map(|a| (*a).to_string()).collect();
        let mut stdin = document.as_bytes();
        let mut args = Args { stdin: &mut stdin, handles: &mut NoFiles };
        match prepare(&tree, PrincipalKind::Script, &argv, &mut args, &PreSend) {
            Prepared::Send { invocation, .. } => {
                let bytes = fid_canon::to_canonical_bytes(&invocation.params).unwrap();
                Ok(String::from_utf8(bytes).unwrap())
            }
            Prepared::Refused { envelope, .. } => Err(envelope.error.unwrap().message),
            other => panic!("{other:?}"),
        }
    };
    let ten = shift("10");
    let typed = [&start[..], &["--matrix", &ten]].concat();
    assert!(with(r#"{"length_unit":"mm"}"#, &typed).unwrap().contains(r#""length_unit":"mm""#));
    let two = ["construct", "relate-elements", "--name", "a", "--inputs", id, "--inputs", id, "--nominal"];
    let angle = r#"{"variant":"plane_plane_angle"}"#;
    assert!(with(angle, &[&two[..], &["0"]].concat()).unwrap().contains(r#""nominal":"0deg""#));
    assert!(with(angle, &[&two[..], &["90"]].concat()).unwrap_err().contains("90deg or 90rad"));
}

/// `AUTO.CLI.ARGS` REQ-011: every list of numbers is written with commas or with the flag once for each value,
/// and both say the same. A value without its unit is refused in both.
#[test]
fn every_list_of_numbers_takes_commas() {
    let tree = workspace_tree().unwrap();
    let params = |argv: &[&str]| {
        let argv: Vec<String> = argv.iter().map(|a| (*a).to_string()).collect();
        let mut args = Args { stdin: &mut std::io::empty(), handles: &mut NoFiles };
        match prepare(&tree, PrincipalKind::Human, &argv, &mut args, &PreSend) {
            Prepared::Send { invocation, .. } => Ok(invocation.params),
            Prepared::Refused { envelope, .. } => Err(envelope.error.unwrap().message),
            other => panic!("{argv:?}: {other:?}"),
        }
    };
    let (mut seen, mut lengths, mut hinted) = (0, 0, 0);
    for command in tree.domains.values().flatten() {
        for major in &command.majors {
            for param in &major.params {
                let Some(items) = param.items.as_ref().filter(|_| has_flag(&param.name)) else { continue };
                let whole = items.accepts.names() == ["integer"];
                if !whole && items.accepts.names() != ["number"] {
                    continue;
                }
                let unit = match items.quantity_kind.as_deref() {
                    Some("length") => "mm",
                    Some("angle") => "deg",
                    Some("area") => "mm2",
                    _ => "",
                };
                let (flag, number) = (format!("--{}", param.name.replace('_', "-")), major.major.to_string());
                let base: Vec<&str> =
                    command.path.iter().skip(1).map(String::as_str).chain(["--major", &number]).collect();
                let of = |more: &[&str]| params(&[&base[..], more].concat());
                let [a, b, c] = ["30", "20", "10"].map(|n| format!("{n}{unit}"));
                let one = of(&[&flag, &a, &flag, &b, &flag, &c]);
                let list = of(&[&flag, &format!("{a},{b}, {c}")]);
                assert_eq!(one, list, "{} {flag}", major.command_id);
                seen += 1;
                if unit == "mm" {
                    let why = of(&[&flag, "30mm,20,10mm"]).unwrap_err();
                    assert!(why.contains("20mm or 20in"), "{why}");
                    lengths += 1;
                    let why = of(&[&flag, "30mm 20mm 10mm"]).unwrap_err();
                    hinted += usize::from(why.contains("a list is written with commas"));
                }
            }
        }
    }
    assert!(seen > 20 && lengths > 5 && hinted > 5, "{seen} {lengths} {hinted}");
}
