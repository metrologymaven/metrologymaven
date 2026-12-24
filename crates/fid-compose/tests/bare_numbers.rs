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
        "area" => format!("Say the unit: {value}mm2 or {value}m2"),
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
        if kind == "planes" {
            for bare in [
                "single:z=10",
                "parallel:x0=0,step=5,count=3",
                "parallel:x0=0mm,step=5mm,extent=1",
                "single:point=0/1/0,normal=0/0/1",
            ] {
                assert!(run(bare).unwrap_or_default().contains("has no unit. Say the unit: "), "{id} {bare}");
            }
            let turn = "radial:point=0/0/0,axis=0/0/1,ref=1/0/0,step=30,count=6";
            assert!(run(turn).unwrap().contains("30deg or 30rad"), "{id}");
            for good in
                ["single:z=10mm", "single:z=0", "parallel:x0=0mm,step=5mm,count=10", &turn.replace("30", "30deg")]
            {
                assert!(!run(good).unwrap_or_default().contains("unit"), "{id} {good}: {:?}", run(good));
            }
            continue;
        }
        let kind = if ["value", "metres"].contains(&kind) { "length" } else { kind };
        let why = run("0.1").unwrap_or_default();
        assert!(why.contains(&advice(kind, "0.1").unwrap()), "{id} {name}: {why}");
        assert!(!run("0").unwrap_or_default().contains("unit"), "{id} {name}");
        let why = run(".5").unwrap_or_default();
        assert!(why.contains(".5") && why.contains("such as"), "{id} {name}: {why}");
    }
    // Names that mean a length, an area or an angle, and what these are here instead.
    const OTHER: [(&str, &str, &str); 33] = [
        ("check.decide_result@1", "point_error_basis", "where it comes from, in words"),
        ("check.record_decision@1", "point_error_basis", "where it comes from, in words"),
        ("check.eval_angularity@1", "points", "an element"),
        ("check.eval_caliper@1", "points", "an element"),
        ("check.eval_cylindricity@1", "points", "an element"),
        ("check.eval_deviation@1", "points", "an element"),
        ("check.eval_flatness@1", "points", "an element"),
        ("check.eval_parallelism@1", "points", "an element"),
        ("check.eval_perpendicularity@1", "points", "an element"),
        ("check.eval_position@1", "points", "an element"),
        ("check.eval_roundness@1", "points", "an element"),
        ("check.eval_straightness@1", "points", "an element"),
        ("check.eval_deviation@1", "nominal", "an element"),
        ("check.eval_deviation@1", "nominals", "an element"),
        ("check.eval_minmax@1", "values", "the name of a set of values"),
        ("construct.extract_edge@1", "nominal", "an element"),
        ("construct.sample_surface_points@1", "nominal", "an element"),
        ("fit.mz_curve2d@1", "nominal", "an element"),
        ("capture.render_animation@1", "angle", "how far the camera of a film turns, in degrees; it measures nothing"),
        (
            "report.enter_reading@1",
            "value",
            "the kind is that of the characteristic; the command refuses a bare number",
        ),
        ("settings.set_admin_value@1", "value", "JSON"),
        ("settings.set_value@1", "value", "JSON"),
        ("unc.derive_instrument_model@1", "values", "a file"),
        ("report.enter_series_reading@1", "values", "as in report.enter_reading"),
        ("compare.edge_trim@1", "nominal", "an element"),
        ("compare.section_create@1", "nominal", "an element"),
        ("compare.point_create@1", "nominal", "an element"),
        ("compare.point_evaluate@1", "points", "elements"),
        ("compare.surface_cad@1", "nominal", "an element"),
        ("compare.surface_cad@1", "nominal_selection", "a selection"),
        ("compare.surface_preview@1", "nominal", "an element"),
        ("report.set_break_block_layout@1", "repeat_header_rows", "a count"),
        ("report.set_header_ppap@1", "header", "a document"),
    ];
    let words = ["radius", "toler", "distance", "area", "width", "height", "margin", "length", "gap", "spacing"];
    let more = [
        "deviation",
        "nominal",
        "transl",
        "point",
        "centre",
        "half",
        "depth",
        "thick",
        "header",
        "footer",
        "offset",
        "matrix",
        "merge_",
    ];
    let short = ["x", "y", "z", "w", "h", "dx", "dy", "dw", "dh", "angle", "value", "values"];
    let mut unknown = Vec::new();
    for (_, major) in majors() {
        let id = major.command_id.as_str();
        for p in &major.params {
            let declared = p.quantity_kind.is_some() || p.items.as_ref().is_some_and(|i| i.quantity_kind.is_some());
            let plain = p.accepts.without_null().names();
            let named = words.iter().chain(&more).any(|w| p.name.contains(w)) || short.contains(&p.name.as_str());
            let unit_or_count = p.name.ends_with("_unit") || matches!(plain.as_slice(), ["integer"] | ["boolean"]);
            // What is inside of these has a schema, or is on the lists of `fid_cli::written`. The places on a
            // drawing (`report.*_balloon`) are counts of hundredths of a millimetre, and no command of these is
            // in the program yet.
            let inside = p.items.as_ref().map_or(p.accepts, |i| i.accepts);
            let nested = inside.names().iter().any(|n| ["array", "object"].contains(n));
            if named && !nested && !declared && !unit_or_count {
                let known = |all: &[(&str, &str, &str)]| all.iter().any(|(c, n, _)| *c == id && *n == p.name);
                if !known(&WRITTEN) && !known(&OTHER) {
                    unknown.push(format!("{id} {}", p.name));
                }
            }
        }
    }
    assert!(unknown.is_empty(), "lengths? Then they belong in WRITTEN: {unknown:?}");
}

#[test]
fn what_else_was_taken_without_a_unit() {
    let tree = workspace_tree().unwrap();
    let id = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let noise = |area: &str| said(&tree, &["mesh", "remove-noise", "--mesh", id, "--min-area", area]);
    assert!(noise("2").unwrap().contains("Say the unit: 2mm2 or 2m2"));
    assert!(noise("2 acres").unwrap().contains("such as 100mm2"));
    for area in ["0.0001m2", "100mm2", "1cm2", "0.2 in2"] {
        assert_eq!(noise(area), None, "{area}");
    }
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
    // `unit` is for the numbers in a document; the command looks at one that contradicts a typed length.
    let nested = |more: &[&str]| {
        let start = ["align", "create-frame", "--name", "a", "--mode", "nested", "--translate", "10mm"];
        said(&tree, &[&start[..], &["--translate", "0", "--translate", "0"], more].concat())
    };
    assert_eq!(nested(&[]), None);
    assert_eq!(nested(&["--unit", "mm"]), None);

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

/// `AUTO.CLI.ARGS` REQ-012: a length in JSON that is typed as a flag has its unit too, and one from a file is in
/// metres.
#[test]
fn a_length_in_typed_json_has_its_unit() {
    let tree = workspace_tree().unwrap();
    let sent = |argv: &[&str]| {
        let argv: Vec<String> = argv.iter().map(|a| (*a).to_string()).collect();
        let mut args = Args { stdin: &mut std::io::empty(), handles: &mut NoFiles };
        match prepare(&tree, PrincipalKind::Human, &argv, &mut args, &PreSend) {
            Prepared::Send { invocation, .. } => {
                Ok(String::from_utf8(fid_canon::to_canonical_bytes(&invocation.params).unwrap()).unwrap())
            }
            Prepared::Refused { envelope, .. } => Err(envelope.error.unwrap().message),
            other => panic!("{argv:?}: {other:?}"),
        }
    };
    let id = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let pair = |x: &str| format!(r#"{{"measured":[0,0,0],"reference":[{x},0,0]}}"#);
    let mm = r#"{"unit":"mm","value":"1"}"#;
    type Case<'a> = (&'a [&'a str], &'a dyn Fn(&str) -> String);
    let cases: [Case; 6] = [
        (&["align", "run-point-pairs", "--pairs"], &pair),
        (&["align", "run-pick-pairs", "--pairs"], &pair),
        (&["align", "run-rps", "--points"], &|x| {
            format!(r#"{{"locks":["X"],"measured":[{x},0,0],"name":"A","nominal":[0,0,0]}}"#)
        }),
        (&["align", "run-321", "--mode", "three_points", "--points"], &|x| format!("[{x},0,0]")),
        (&["geo", "query-knn", id, "--k", "1", "--points"], &|x| format!("[{x},0,0]")),
        (&["geo", "project-points", "--target", id, "--points"], &|x| format!("[[{x},0,0]]")),
    ];
    for (argv, json) in cases {
        let run = |x: &str| sent(&[argv, &[json(x).as_str()]].concat());
        let why = run("1").unwrap_err();
        assert!(
            why.contains(r#"Say the unit: "1mm" or "1in""#) && why.contains("in a file for --params"),
            "{argv:?}: {why}"
        );
        assert!(run("\"1mm\"").unwrap().contains(mm), "{argv:?}");
        assert!(run(mm).unwrap().contains(mm), "{argv:?}");
        assert!(run("0").is_ok(), "{argv:?}");
        assert!(run("\"one\"").unwrap_err().contains("such as 0.1mm"), "{argv:?}");
    }
    // A query, whose lengths and angles are written as `{"text", "unit"}`.
    let query = |lengths: &str, angle: &str| {
        let near = format!(r#"{{"in_box":{{"max":[{lengths},{lengths},{lengths}],"min":[0,0,0]}}}}"#);
        let cone = format!(r#"{{"normal_cone":{{"axis":[0,0,1],"half_angle":{angle}}}}}"#);
        let query = format!(r#"{{"domain":"points","v":1,"where":{{"and":[{near},{cone}]}}}}"#);
        sent(&["geo", "query-selection", "--target", id, "--query", &query])
    };
    let right = query("\"10mm\"", "\"5deg\"").unwrap();
    assert!(right.contains(r#""max":[{"text":"10","unit":"mm"}"#), "{right}");
    assert!(right.contains(r#""min":[{"text":"0","unit":"mm"}"#), "{right}");
    assert!(right.contains(r#""half_angle":{"text":"5","unit":"deg"}"#), "{right}");
    assert_eq!(query(r#"{"text":"10","unit":"mm"}"#, r#"{"unit":"deg","value":5}"#).unwrap(), right);
    let why = query("10", "\"5deg\"").unwrap_err();
    // A file takes no plain number there either.
    assert!(why.contains("\"10mm\" or \"10in\"") && why.contains("in a file too"), "{why}");
    assert!(!why.contains("metres"), "{why}");
    assert!(query("\"10\"", "\"5deg\"").unwrap_err().contains("has no unit"));
    assert!(query("\"10mm\"", "5").unwrap_err().contains("\"5deg\" or \"5rad\""));
    // A step of a program, where the command says what a number is, or the name of the argument.
    let digest = format!("sha256:{}", "a".repeat(64));
    let edit = |verb: &str, flag: &str, json: &str| {
        sent(&["program", verb, "--program", id, "--expected-digest", &digest, "--at", "main:0", flag, json])
    };
    let step = |x: &str| {
        let args = format!(r#""args":{{"k":{{"literal":3}},"x":{{"literal":{x}}}}}"#);
        format!(r#"{{{args},"command":"construct.build_point","kind":"invoke","major":1}}"#)
    };
    assert!(edit("edit-insert-steps", "--steps", &step("25.4")).unwrap_err().contains("25.4mm"));
    assert!(edit("edit-insert-steps", "--steps", &step("\"25.4mm\"")).unwrap().contains(r#""value":"25.4""#));
    // The rules of a flag hold for the step of its command, whatever says that a number is a length.
    let one = |command: &str, args: &str| {
        let json = format!(r#"{{"args":{{{args}}},"command":"{command}","kind":"invoke","major":1}}"#);
        edit("edit-insert-steps", "--steps", &json)
    };
    let literal = |name: &str, v: &str| format!(r#""{name}":{{"literal":{v}}}"#);
    for (command, name, kind) in fid_cli::written::WRITTEN {
        let id = command.trim_end_matches("@1");
        if ["align.set_matrix@1", "geo.create_frame@1", "geo.set_transform@1"].contains(&command) {
            continue;
        }
        for bare in ["5", "\"5\""] {
            let bare = if kind == "planes" { "\"single:z=5\"" } else { bare };
            let why = one(id, &literal(name, bare)).unwrap_err();
            assert!(why.contains("Say the unit") && why.contains(&format!("in the step of {command}")), "{why}");
        }
    }
    // One text as an expression is that text.
    let expr = |name: &str, v: &str| format!(r#""{name}":{{"expr":{v}}}"#);
    for two in [r#""\"2\"""#, r#""(\"2\")""#, r#"" \"\\u{32}\" ""#] {
        let why = one("mesh.remove_noise", &expr("min_area", two)).unwrap_err();
        assert!(why.contains("2mm2 or 2m2"), "{two}: {why}");
    }
    assert!(one("compare.section_create", &expr("definition", r#""\"single:z=5\"""#)).is_err());
    assert!(one("compare.section_create", &literal("definition", r#""single:Z=5""#)).is_err());
    let area = one("mesh.remove_noise", &expr("min_area", r#""\"2mm2\"""#)).unwrap();
    assert!(area.contains(r#""min_area":{"literal":"2mm2"}"#), "{area}");
    for other in [r#""a""#, r#""\"2\" + a""#, r#""\"a\" + \"b\"""#] {
        let sent = one("mesh.remove_noise", &expr("min_area", other)).unwrap();
        assert!(sent.contains(&expr("min_area", other)), "{sent}");
    }
    // Only the run knows what this relation measures.
    for zero in ["\"0\"", "0", "\"5\"", "5"] {
        let args = format!(r#""variant":{{"expr":"v"}},{}"#, literal("nominal", zero));
        let why = one("construct.relate_elements", &args).unwrap_err();
        assert!(why.contains("mm or ") && why.contains("deg"), "{zero}: {why}");
    }
    let args = format!(r#""variant":{{"expr":"v"}},{}"#, literal("nominal", "\"5deg\""));
    assert!(one("construct.relate_elements", &args).unwrap().contains(r#""literal":"5deg""#));
    // A call has no command, only names.
    let call = |args: &str| {
        let json = format!(r#"{{"args":{{{args}}},"kind":"call","subroutine":"clean"}}"#);
        edit("edit-insert-steps", "--steps", &json)
    };
    assert!(call(&literal("min_area", "\"2\"")).unwrap_err().contains("2mm2 or 2m2"));
    assert!(call(&expr("min_area", r#""\"2\"""#)).unwrap_err().contains("2mm2 or 2m2"));
    assert!(call(&literal("min_area", "\"2mm2\"")).unwrap().contains(r#""literal":"2mm2""#));
    assert!(call(&literal("mesh", "\"5\"")).unwrap().contains(r#""literal":"5""#));
    let point = r#"[{"measured":[0,0,6],"name":"a","nominal":[0,0,5],"normal":[0,0,1]}]"#;
    let why = one("align.run_rps_vector", &literal("points", point)).unwrap_err();
    assert!(why.contains(r#"Say the unit: "unit": {"literal": "mm"} beside it"#), "{why}");
    let with = format!("{},{}", literal("points", point), literal("unit", "\"mm\""));
    assert!(one("align.run_rps_vector", &with).is_ok());
    // One with its own unit stands beside plain ones.
    let both = with.replace("[0,0,5]", r#"[0,"1in",5]"#);
    let both = one("align.run_rps_vector", &both).unwrap();
    assert!(both.contains(r#"[0,{"unit":"in","value":"1"},5]"#), "{both}");
    let later = format!(r#"{},"unit":{{"expr":"u"}}"#, literal("points", point));
    assert!(one("align.run_rps_vector", &later).is_ok_and(|sent| sent.contains(r#""unit":{"expr":"u"}"#)));
    let plane = r#"{"placement":{"axis":[0,0,1],"origin":[0,0,1]},"type":"plane"}"#;
    assert!(one("geo.invert_point", &literal("def", plane)).unwrap_err().contains("in metres and radians"));
    let turn = r#"[1,0,0,10,0,1,0,0,0,0,1,0,0,0,0,1]"#;
    let why = one("align.set_matrix", &literal("matrix", turn)).unwrap_err();
    assert!(why.contains(r#""length_unit": {"literal": "mm"}"#), "{why}");
    let mixed = one("align.create_frame", &literal("translate", r#"["10mm",0,0]"#)).unwrap();
    assert!(mixed.contains(r#"{"unit":"mm","value":"10"}"#), "{mixed}");
    // As people write a number beside its unit.
    let build = r#"{"unit":"mm","value":25.4}"#;
    assert!(edit("edit-insert-steps", "--steps", &step(build)).unwrap().contains(r#""value":"25.4""#));
    // What the schema does not describe.
    let rps = |more: &[&str]| {
        let point = r#"{"measured":[1,0,0],"nominal":[0,0,0],"normal":[0,0,1]}"#;
        sent(&[&["align", "run-rps-vector", "--points", point][..], more].concat())
    };
    assert!(rps(&[]).unwrap_err().contains("Say the unit: --unit mm"));
    assert!(rps(&["--unit", "mm"]).is_ok());
    let plane = |at: &str| {
        let def = format!(r#"{{"placement":{{"axis":[0,0,1],"origin":[0,0,{at}]}},"type":"plane"}}"#);
        sent(&["geo", "invert-point", "--def", &def, "--points", "[0,0,0]"])
    };
    let why = plane("1").unwrap_err();
    assert!(why.contains("fid geo invert-point --params - < value.json"), "{why}");
    // What it proposes works.
    let document = r#"{"def":{"placement":{"axis":[0,0,1],"origin":[0,0,1]},"type":"plane"}}"#;
    let argv = ["geo", "invert-point", "--points", "[0,0,0]", "--params", "-"].map(String::from);
    let mut stdin = document.as_bytes();
    let mut args = Args { stdin: &mut stdin, handles: &mut NoFiles };
    let sent_too = prepare(&tree, PrincipalKind::Human, &argv, &mut args, &PreSend);
    assert!(matches!(sent_too, Prepared::Send { .. }), "{sent_too:?}");
    assert!(plane("0").is_ok(), "{:?}", plane("0"));
    // The plane that cuts the picture.
    let clip = |at: &str| {
        sent(&[
            "view",
            "set-clip",
            "--viewport",
            "v",
            "--op",
            "add",
            "--shape",
            "plane",
            "--normal",
            "0,0,1",
            "--point",
            at,
        ])
    };
    assert!(clip("0,0,5").unwrap_err().contains("5mm or 5in"));
    assert!(clip("0,0,5mm").unwrap().contains(r#""point":"0,0,5e-3""#), "{:?}", clip("0,0,5mm"));
    assert!(clip("1in,0,-2.5cm").unwrap().contains(r#""point":"254e-4,0,-25e-3""#), "{:?}", clip("1in,0,-2.5cm"));
}

/// A caller that sends JSON reads the description of a parameter, and there it learns what a plain number is.
/// The help says so for a file, and that what is typed needs its unit.
#[test]
fn a_list_of_lengths_says_what_a_plain_number_is() {
    use fid_canon::CValue;
    fn has(v: &CValue) -> bool {
        match v {
            CValue::Obj(o) => {
                let kind = matches!(o.get("x-quantity"), Some(CValue::Str(q)) if ["angle", "area", "length"].contains(&q.as_str()));
                kind || o.values().any(has)
            }
            CValue::Arr(all) => all.iter().any(has),
            _ => false,
        }
    }
    let member = |v: &CValue, key: &str| if let CValue::Obj(o) = v { o.get(key).cloned() } else { None };
    let mut seen = 0;
    for def in fid_compose::workspace_defs().unwrap() {
        let Some(CValue::Obj(params)) = member(&def.params_schema, "properties") else { continue };
        for (name, schema) in params {
            let plain = member(&schema, "x-quantity").is_some();
            let inside = ["align.run_321_iterative", "align.run_rps_vector"].contains(&def.id.as_str())
                && ["points", "primary", "secondary", "tertiary"].contains(&name.as_str());
            if plain || !(has(&schema) || inside) {
                continue;
            }
            let Some(CValue::Str(says)) = member(&schema, "description") else {
                panic!("{} {name} has no description", def.id)
            };
            // Where a plain number is refused in every form, that is what it says.
            let refused = member(&def.params_schema, "dependentSchemas").is_some_and(|d| member(&d, &name).is_some());
            let said = says.contains("metre") || says.contains("radian");
            assert!(said || (refused && says.contains("never a plain number")), "{} {name}: {says}", def.id);
            seen += 1;
        }
    }
    assert!(seen > 30, "{seen}");
    let tree = workspace_tree().unwrap();
    let command = tree.domains.values().flatten().find(|c| c.path.join(" ") == "fid align run-pick-pairs").unwrap();
    let help = help_of(&tree, command, &command.majors[0]);
    assert!(help.contains("From a file or a program, plain numbers") && help.contains("needs its unit"), "{help}");
}

/// Every quantity of every command, when a program takes it from a parameter: what `program run --binding` gives it
/// follows the rule of the flag (REQ-014), whether the schema says that it is a quantity or the list does.
#[test]
fn a_number_without_a_unit_gets_to_no_command_through_a_program() {
    use fid_canon::CValue;
    use std::collections::{BTreeMap, BTreeSet};
    let tree = workspace_tree().unwrap();
    let parse = |s: &str| fid_canon::parse(s.as_bytes()).unwrap();
    let send = |command: &str, name: &str, value: &str| -> Result<String, String> {
        let rows = parse(&format!(r#"[{{"command":"{command}","args":[{{"name":"{name}","expr":"p"}}]}}]"#));
        let CValue::Arr(rows) = rows else { panic!() };
        let mut params = parse(&format!(r#"{{"binding":{{"p":{value}}},"program":"P"}}"#));
        let typed = BTreeSet::from(["binding".to_string()]);
        fid_cli::bindings::check("program.run@1", &typed, &rows, false, &tree.params, &mut params)?;
        Ok(String::from_utf8(fid_canon::to_canonical_bytes(&params).unwrap()).unwrap())
    };
    let mut all: BTreeMap<(String, String), String> = BTreeMap::new();
    for (command, schema) in tree.params.iter() {
        let CValue::Obj(schema) = schema else { panic!() };
        let Some(CValue::Obj(params)) = schema.get("properties") else { continue };
        for (name, param) in params {
            let CValue::Obj(param) = param else { panic!() };
            if let Some(CValue::Str(kind)) = param.get("x-quantity") {
                all.insert((command.clone(), name.clone()), kind.clone());
            }
        }
    }
    for (command, name, kind) in fid_cli::written::WRITTEN {
        let kind = if kind == "area" || kind == "angle" || kind == "planes" { kind } else { "length" };
        all.insert((command.to_string(), name.to_string()), kind.to_string());
    }
    let mut seen = 0;
    for ((command, name), kind) in &all {
        // The matrix of a motion has its unit beside it, and a number in it is a list.
        if command == "align.set_matrix@1" {
            continue;
        }
        let (bare, right) = match kind.as_str() {
            "length" => ("5", "5mm"),
            "area" => ("5", "5mm2"),
            "angle" => ("5", "5deg"),
            "planes" => ("single:z=5", "single:z=5mm"),
            _ => continue,
        };
        let listed = ["geo.create_frame@1", "geo.set_transform@1"].contains(&command.as_str());
        for bare in [format!("\"{bare}\""), if kind == "planes" { continue } else { bare.to_string() }] {
            let bare = if listed { format!("[{bare},0,0]") } else { bare };
            let sent = send(command, name, &bare);
            assert!(sent.as_ref().is_err_and(|why| why.contains("unit")), "{command} {name} {bare}: {sent:?}");
        }
        let right = if listed { format!("[\"{right}\",0,0]") } else { format!("\"{right}\"") };
        assert!(send(command, name, &right).is_ok(), "{command} {name}: {:?}", send(command, name, &right));
        seen += 1;
    }
    assert!(seen > 150, "{seen}");
}
