//! Acceptance criteria of spec node AUTO.CLI.OUT (AC-1 .. AC-5), driven through a
//! scripted fake bus. Expected exit codes come from `fixtures/auto/cli/out/cases.json`,
//! hand-labelled from REQ-AUTO.CLI.OUT-002 by `make_cases.py`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_cli::{exit_codes_markdown, invoke, render_human, Bus, ExitCode, Output, EXIT_CODES_DOC};
use fid_surface::{Envelope, ErrorCode, Outcome};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

struct Case {
    name: String,
    emit: Vec<(String, String)>,
    reply: Envelope,
    exit: u8,
    stdout_lines: usize,
    human: Vec<String>,
}

fn obj(v: &CValue) -> &BTreeMap<String, CValue> {
    match v {
        CValue::Obj(o) => o,
        other => panic!("expected object, got {other:?}"),
    }
}

fn arr(v: &CValue) -> &Vec<CValue> {
    match v {
        CValue::Arr(a) => a,
        other => panic!("expected array, got {other:?}"),
    }
}

fn st(v: &CValue) -> String {
    match v {
        CValue::Str(s) => s.clone(),
        other => panic!("expected string, got {other:?}"),
    }
}

fn num(v: &CValue) -> f64 {
    match v {
        CValue::Num(n) => *n,
        other => panic!("expected number, got {other:?}"),
    }
}

fn cases() -> Vec<Case> {
    let bytes = std::fs::read(root().join("fixtures/auto/cli/out/cases.json")).unwrap();
    let doc = parse(&bytes).unwrap();
    arr(&obj(&doc)["cases"])
        .iter()
        .map(|c| {
            let c = obj(c);
            let expect = obj(&c["expect"]);
            let reply = Envelope::decode(&to_canonical_bytes(&c["reply"]).unwrap()).unwrap();
            Case {
                name: st(&c["name"]),
                emit: arr(&c["emit"])
                    .iter()
                    .map(|e| {
                        let e = arr(e);
                        (st(&e[0]), st(&e[1]))
                    })
                    .collect(),
                reply,
                exit: num(&expect["exit"]) as u8,
                stdout_lines: num(&expect["stdout_lines"]) as usize,
                human: arr(&expect["human"]).iter().map(st).collect(),
            }
        })
        .collect()
}

/// The scripted fake bus: knows `demo show-thing` and replays one case.
struct FakeBus<'c> {
    case: &'c Case,
}

impl Bus for FakeBus<'_> {
    fn resolve(&self, domain: &str, verb_object: &str) -> Option<String> {
        (domain == "demo" && verb_object == "show-thing").then(|| "demo.show_thing@1".to_string())
    }

    fn call(&mut self, command_id: &str, out: &mut Output<'_>) -> Envelope {
        assert_eq!(command_id, "demo.show_thing@1");
        for (kind, msg) in &self.case.emit {
            match kind.as_str() {
                "warn" => out.warn(msg),
                "progress" => out.progress(msg),
                "log" => out.log(msg),
                other => panic!("unknown emit kind {other}"),
            }
        }
        self.case.reply.clone()
    }
}

struct Run {
    exit: ExitCode,
    stdout: String,
    stderr: String,
}

fn run(case: &Case, args: &[&str]) -> Run {
    let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let (mut so, mut se) = (Vec::new(), Vec::new());
    let exit = invoke(&args, &mut FakeBus { case }, &mut so, &mut se);
    Run { exit, stdout: String::from_utf8(so).unwrap(), stderr: String::from_utf8(se).unwrap() }
}

fn case(name: &str) -> Case {
    cases().into_iter().find(|c| c.name == name).unwrap_or_else(|| panic!("no case {name}"))
}

/// Stdout under `--json` is exactly one line of RFC 8785 JSON that decodes as a valid envelope.
fn one_envelope_line(stdout: &str) -> Envelope {
    assert!(stdout.ends_with('\n'), "stdout must end with a newline: {stdout:?}");
    let line = &stdout[..stdout.len() - 1];
    assert!(!line.contains('\n'), "stdout must be exactly one line: {stdout:?}");
    let canonical = to_canonical_bytes(&parse(line.as_bytes()).unwrap()).unwrap();
    assert_eq!(canonical, line.as_bytes(), "stdout is not RFC 8785 canonical");
    let env = Envelope::decode(line.as_bytes()).unwrap();
    env.validate().unwrap();
    env
}

/// AC-1: the R0 fixture command prints one computed envelope line and exits 0.
#[test]
fn ac1_json_computed_one_line_exit_0() {
    let r = run(&case("computed"), &["demo", "show-thing", "--json"]);
    let env = one_envelope_line(&r.stdout);
    assert_eq!(env.outcome, Outcome::Computed);
    assert_eq!(env.command_id, "demo.show_thing@1");
    assert_eq!(r.exit, ExitCode::Success);
    assert_eq!(r.exit.code(), 0);
    assert_eq!(r.stderr, "");
}

/// AC-2: a policy refusal is exit 3 with one failed / policy_refused envelope.
#[test]
fn ac2_policy_refused_exit_3() {
    let r = run(&case("policy refused"), &["demo", "show-thing", "--json"]);
    let env = one_envelope_line(&r.stdout);
    assert_eq!(env.outcome, Outcome::Failed);
    assert_eq!(env.error.unwrap().code, ErrorCode::PolicyRefused);
    assert_eq!(r.exit.code(), 3);
}

/// AC-3: every scripted outcome maps to the exit code of REQ-AUTO.CLI.OUT-002, in both modes.
#[test]
fn ac3_exit_code_per_outcome() {
    let all = cases();
    assert!(all.len() >= 9);
    for c in &all {
        let r = run(c, &["demo", "show-thing", "--json"]);
        assert_eq!(r.exit.code(), c.exit, "{}: --json exit code", c.name);
        assert_eq!(r.stdout.lines().count(), c.stdout_lines, "{}: stdout {:?}", c.name, r.stdout);
        if c.stdout_lines == 1 {
            assert_eq!(one_envelope_line(&r.stdout), c.reply, "{}", c.name);
            // For encodable envelopes the table mapping alone gives the code.
            assert_eq!(ExitCode::from_envelope(&c.reply).code(), c.exit, "{}: from_envelope", c.name);
        }

        let h = run(c, &["demo", "show-thing"]);
        assert_eq!(h.exit.code(), c.exit, "{}: human exit code", c.name);
        for want in &c.human {
            assert!(h.stdout.contains(want.as_str()), "{}: human output lacks {want:?}: {:?}", c.name, h.stdout);
        }
    }
    // Every code in the table is reached by at least one fixture.
    for code in ExitCode::ALL {
        assert!(all.iter().any(|c| c.exit == code.code()), "no fixture reaches exit {}", code.code());
    }
}

/// AC-4: warnings, progress and logs go to stderr; stdout still holds exactly one line.
#[test]
fn ac4_diagnostics_never_reach_stdout() {
    for name in ["computed with warnings and progress", "command failed"] {
        let c = case(name);
        let r = run(&c, &["demo", "show-thing", "--json"]);
        one_envelope_line(&r.stdout);
        for (_, msg) in &c.emit {
            assert!(r.stderr.contains(msg.as_str()), "{name}: stderr lacks {msg:?}");
            assert!(!r.stdout.contains(msg.as_str()), "{name}: stdout holds {msg:?}");
        }
        let h = run(&c, &["demo", "show-thing"]);
        for (_, msg) in &c.emit {
            assert!(!h.stdout.contains(msg.as_str()), "{name}: human stdout holds {msg:?}");
        }
    }
}

/// AC-5: `docs/cli/exit-codes.md` is generated from the enum and equals the table in code.
/// Set `FID_BLESS=1` to rewrite the page.
#[test]
fn ac5_exit_codes_doc_is_generated() {
    let want = exit_codes_markdown();
    let path = root().join(EXIT_CODES_DOC);
    if std::env::var_os("FID_BLESS").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &want).unwrap();
    }
    let have = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(have == want, "{EXIT_CODES_DOC} is out of date. Replace its contents with:\n{want}");
    for c in ExitCode::ALL {
        assert!(have.contains(&format!("| {} | `{}` |", c.code(), c.name())), "{} missing", c.name());
    }
}

/// REQ-AUTO.CLI.OUT-002 / -003: the table is 0..=8, once each, in order.
#[test]
fn exit_table_is_dense_and_unique() {
    for (i, c) in ExitCode::ALL.iter().enumerate() {
        assert_eq!(usize::from(c.code()), i);
    }
    let mut names: Vec<&str> = ExitCode::ALL.iter().map(|c| c.name()).collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), ExitCode::ALL.len());
}

/// Design, Errors: an unencodable envelope is exit 1, nothing on stdout and an
/// `internal_error` envelope on stderr.
#[test]
fn unencodable_envelope_is_internal_error_on_stderr() {
    let r = run(&case("unencodable envelope"), &["demo", "show-thing", "--json"]);
    assert_eq!(r.exit, ExitCode::Internal);
    assert_eq!(r.stdout, "");
    let env = one_envelope_line(&r.stderr);
    assert_eq!(env.error.unwrap().code, ErrorCode::InternalError);

    let h = run(&case("unencodable envelope"), &["demo", "show-thing"]);
    assert_eq!(h.exit, ExitCode::Internal);
    assert_eq!(h.stdout, "");
    let (first, rest) = h.stderr.split_once('\n').unwrap();
    assert!(first.starts_with("error[internal_error]: "), "{:?}", h.stderr);
    assert_eq!(one_envelope_line(rest).error.unwrap().code, ErrorCode::InternalError);
}

/// A panicking command is exit 1 (internal), never 101, with one envelope under `--json`.
#[test]
fn panic_in_bus_is_internal_error() {
    struct PanicBus;
    impl Bus for PanicBus {
        fn resolve(&self, _: &str, _: &str) -> Option<String> {
            Some("demo.show_thing@1".to_string())
        }
        fn call(&mut self, _: &str, out: &mut Output<'_>) -> Envelope {
            out.warn("about to fail");
            panic!("scripted panic");
        }
    }
    let args: Vec<String> = ["demo", "show-thing", "--json"].iter().map(|s| s.to_string()).collect();
    let (mut so, mut se) = (Vec::new(), Vec::new());
    let exit = invoke(&args, &mut PanicBus, &mut so, &mut se);
    assert_eq!(exit, ExitCode::Internal);
    let env = one_envelope_line(&String::from_utf8(so).unwrap());
    assert_eq!(env.error.unwrap().code, ErrorCode::InternalError);
    assert!(String::from_utf8(se).unwrap().contains("about to fail"));
}

/// Usage errors are exit 2 and still one envelope under `--json`.
#[test]
fn usage_errors_exit_2() {
    let c = case("computed");
    for args in [
        &["demo", "--json"][..],
        &["demo", "nope", "--json"][..],
        &["demo", "show-thing", "--frobnicate", "--json"][..],
        &["demo", "show-thing", "extra", "--json"][..],
    ] {
        let r = run(&c, args);
        assert_eq!(r.exit, ExitCode::Usage, "{args:?}");
        let env = one_envelope_line(&r.stdout);
        assert_eq!(env.error.unwrap().code, ErrorCode::UsageError, "{args:?}");
    }
}

/// A failing stdout is exit 1 with the reason on stderr.
#[test]
fn stdout_write_failure_is_internal() {
    struct Broken;
    impl Write for Broken {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::new(std::io::ErrorKind::BrokenPipe, "closed"))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut se = Vec::new();
    let env = Envelope::computed("demo.show_thing@1", CValue::Null);
    let code = Output::new(true, &mut Broken, &mut se).finish(&env);
    assert_eq!(code, ExitCode::Internal);
    assert!(String::from_utf8(se).unwrap().contains("internal_error"));
}

/// REQ-AUTO.CLI.OUT-004: human output names the outcome, the journal hash and the error,
/// and text from the bus cannot forge extra lines.
#[test]
fn human_rendering() {
    let hash = format!("sha256:{}", "cd".repeat(32));
    let mut env = Envelope::bare("demo.show_thing@1", Outcome::Committed);
    env.journal_entry_hash = Some(hash.clone());
    assert_eq!(render_human(&env), format!("demo.show_thing@1: committed\njournal entry: {hash}\n"));

    let env = Envelope::failed("demo.show_thing@1", ErrorCode::NotFound, "no such\nfeature\u{1b}[31m", None);
    let text = render_human(&env);
    assert_eq!(text.lines().count(), 2, "{text:?}");
    assert!(text.contains("error[not_found]: no such"));
    assert!(!text.contains('\u{1b}'));
}

/// What an import left out or doubts is not hidden in one long line, and cannot forge a line.
#[test]
fn a_report_has_a_line_for_each_thing() {
    let s = |t: &str| CValue::Str(t.into());
    let obj = |f: Vec<(&str, CValue)>| CValue::Obj(f.into_iter().map(|(k, v)| (k.to_string(), v)).collect());
    let detail = |t: &str| obj(vec![("text", s(t)), ("truncated", CValue::Bool(false))]);
    let new = |kind: &str, name: &str| obj(vec![("id", s("the-id")), ("name", s(name)), ("type", s(kind))]);
    let pos = obj(vec![("byte", s("90")), ("col", CValue::Null), ("line", CValue::Num(7.0))]);
    let mut env = Envelope::bare("import.cloud_las@1", Outcome::Computed);
    env.result = Some(obj(vec![
        ("entity_counts", obj(vec![("cloud.point", s("997"))])),
        ("created", CValue::Arr(vec![new("geo.point_set", "scan\n1"), new("other.kind", "b")])),
        (
            "dropped",
            CValue::Arr(vec![obj(vec![
                ("detail", detail("")),
                ("kind", s("mesh.face")),
                ("pos", pos),
                ("reason", s("degenerate")),
            ])]),
        ),
        ("dropped_total", s("5")),
        (
            "warnings",
            CValue::Arr(vec![obj(vec![
                ("code", s("withheld_points_skipped")),
                ("detail", detail("3\nerror[x]: no")),
                ("pos", CValue::Null),
            ])]),
        ),
        ("warnings_total", s("1")),
    ]));
    let text = render_human(&env);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines[..8],
        [
            "import.cloud_las@1: computed",
            "created point cloud \"scan\\u{a}1\" (ID the-id)",
            "created other.kind \"b\" (ID the-id)",
            "next: fid compare surface-cad --actual the-id --nominal NOMINAL --alignment ALIGNMENT --method shortest \
             --max-distance \"1 mm\" --max-angle \"45 deg\"",
            "cloud.point: 997",
            "left out[degenerate]: mesh.face, line 7",
            "left out: 4 more",
            "warning[withheld_points_skipped]: 3\\u{a}error[x]: no",
        ]
    );
    assert!(lines.len() == 9 && lines[8].starts_with("result: {"), "{text}");
}

/// The ID of a project is needed as a parameter, so a person does not have to look for it in the JSON.
#[test]
fn the_projects_of_a_result_have_a_line_of_their_own() {
    let row = r#"{"handle":"root:work/p","label":"P\nproject\u202e x","project":"01a2"}"#;
    let line = "project 01a2 in root:work/p: P\\u{a}project\\u{202e} x";
    for (result, lines) in [
        (row.to_owned(), 1),
        (format!(r#"{{"projects":[{row},{row}]}}"#), 2),
        (r#"{"projects":[]}"#.to_owned(), 0),
        (r#"{"project":"01a2"}"#.to_owned(), 0),
    ] {
        let env = Envelope::computed("demo.show_thing@1", fid_canon::parse(result.as_bytes()).unwrap());
        let text = render_human(&env);
        assert_eq!(text.lines().filter(|l| *l == line).count(), lines, "{text}");
        assert_eq!(text.lines().count(), 2 + lines, "{text}");
    }
}

#[test]
fn guided_fixes_preserve_diagnostics_and_use_the_check_status() {
    struct CheckBus(&'static str, &'static str);
    impl Bus for CheckBus {
        fn resolve(&self, domain: &str, verb: &str) -> Option<String> {
            (domain == "accept" && verb == "check-fixes").then(|| "accept.check_fixes@1".to_string())
        }
        fn call(&mut self, command: &str, _: &mut Output<'_>) -> Envelope {
            let mut env = Envelope::bare(command, Outcome::Computed);
            env.result = Some(CValue::Obj(BTreeMap::from([
                ("outcome".into(), CValue::Str(self.0.into())),
                ("findings".into(), CValue::Arr(vec![CValue::Str(self.1.into())])),
                ("manifest_digest".into(), CValue::Str("manifest".into())),
                ("catalogue_digest".into(), CValue::Str("catalogue".into())),
            ])));
            env
        }
    }
    let args = ["accept", "check-fixes", "--json"].map(String::from);
    for code in ["FIX-MISSING", "FIX-UNKNOWN-COMMAND", "FIX-BAD-ARG", "FIX-ORPHAN"] {
        let warn = code == "FIX-ORPHAN";
        let mut bus = CheckBus(if warn { "computed" } else { "failed" }, code);
        let (mut out, mut err) = (vec![], vec![]);
        let exit = invoke(&args, &mut bus, &mut out, &mut err);
        assert_eq!(exit.code(), u8::from(!warn));
        let env = one_envelope_line(std::str::from_utf8(&out).unwrap());
        assert_eq!(env.outcome, if warn { Outcome::Computed } else { Outcome::Failed });
        let body = env.result.unwrap();
        assert_eq!(st(&arr(&obj(&body)["findings"])[0]), code);
        assert_eq!(st(&obj(&body)["manifest_digest"]), "manifest");
        assert_eq!(st(&obj(&body)["catalogue_digest"]), "catalogue");
    }
}

fn report(created: Vec<CValue>, warning: &str) -> Envelope {
    let s = |t: &str| CValue::Str(t.into());
    let obj = |f: Vec<(&str, CValue)>| CValue::Obj(f.into_iter().map(|(k, v)| (k.to_string(), v)).collect());
    let warning = obj(vec![("code", s("w")), ("detail", obj(vec![("text", s(warning))])), ("pos", CValue::Null)]);
    let mut env = Envelope::bare("import.cloud_ascii@1", Outcome::Computed);
    env.result = Some(obj(vec![("created", CValue::Arr(created)), ("warnings", CValue::Arr(vec![warning]))]));
    env
}
fn cloud(name: &str, role: Option<&str>) -> CValue {
    let fields = [("id", Some("the-id")), ("name", Some(name)), ("role", role), ("type", Some("geo.point_set"))];
    CValue::Obj(fields.into_iter().filter_map(|(k, v)| Some((k.into(), CValue::Str(v?.into())))).collect())
}

/// A person tells two scans apart by how large they are, and sees a wrong unit.
#[test]
fn a_new_element_has_its_size_and_role() {
    let line = |count: (&str, &str), extent: &str, role: &str| {
        let mut item = cloud("a", Some(role));
        if let CValue::Obj(o) = &mut item {
            o.insert(count.0.into(), CValue::Str(count.1.into()));
            o.insert("extent_text".into(), CValue::Str(extent.into()));
        }
        let text = render_human(&report(vec![item], "x"));
        text.lines().find(|l| l.starts_with("created ")).unwrap().to_string()
    };
    let start = "point cloud \"a\" (ID the-id)";
    let large = line(("points", "1200"), "100.05 x 60 x 0 mm", "actual");
    assert_eq!(large, format!("created measured {start}, 1200 points, 100.05 x 60 x 0 mm"));
    let small = line(("points", "1"), "1 x 2 x 3 m", "not_stated");
    assert_eq!(small, format!("created {start}, 1 point, 1 x 2 x 3 m, role not stated"));
}

/// Reference points are not a measurement, so nothing offers them as one.
#[test]
fn reference_points_are_not_offered_as_a_measurement() {
    let text = render_human(&report(vec![cloud("points", Some("nominal"))], "x"));
    assert!(text.contains("created nominal point cloud \"points\" (ID the-id)\n"), "{text}");
    assert!(!text.contains("next:") && !text.contains("--actual"), "{text}");
    // A CAD body is the design as well, and is what a scan is compared with.
    let mut body = cloud("part", Some("nominal"));
    if let CValue::Obj(o) = &mut body {
        o.insert("type".into(), CValue::Str("geo.cad_body".into()));
    }
    let text = render_human(&report(vec![body], "x"));
    assert!(text.contains("created nominal CAD body \"part\" (ID the-id)\n"), "{text}");
    assert!(text.contains("\nnext: fid compare surface-cad --actual SCAN --nominal the-id "), "{text}");
    // The measured one of two is offered.
    let both = [cloud("points", Some("nominal")), cloud("scan", Some("actual"))];
    let text = render_human(&report(both.into(), "x"));
    assert!(text.contains("\nnext: fid compare surface-cad --actual the-id "), "{text}");
    assert!(render_human(&report(vec![cloud("scan", None)], "x")).contains("\nnext: "));
}

/// A STEP file often has single surfaces beside its part. The part is offered, and when nothing can be compared
/// with it, none of the others is.
#[test]
fn the_part_is_offered_and_not_a_surface_beside_it() {
    let body = |id: &str, faces: &str, comparable: Option<bool>| {
        let mut item = cloud(id, Some("nominal"));
        if let CValue::Obj(o) = &mut item {
            o.insert("id".into(), CValue::Str(id.into()));
            o.insert("type".into(), CValue::Str("geo.cad_body".into()));
            o.insert("faces".into(), CValue::Str(faces.into()));
            o.extend(comparable.map(|yes| ("comparable".to_string(), CValue::Bool(yes))));
        }
        item
    };
    let text =
        render_human(&report(vec![body("fill", "1", None), body("part", "635", None), body("cut", "9", None)], "x"));
    assert!(text.contains("\nnext: fid compare surface-cad --actual SCAN --nominal part "), "{text}");
    let text = render_human(&report(vec![body("fill", "1", None), body("part", "635", Some(false))], "x"));
    assert!(text.contains("(ID part), 635 faces, CANNOT BE COMPARED WITH: the warnings say why\n"), "{text}");
    assert!(!text.contains("next:"), "{text}");
}

/// Of a mesh nobody knows whether it is the scan or the design, unless it is said: both ways are shown then.
#[test]
fn a_mesh_without_a_role_is_offered_both_ways() {
    let mesh = |role: &str| {
        let mut item = cloud("part", Some(role));
        if let CValue::Obj(o) = &mut item {
            o.insert("type".into(), CValue::Str("geo.mesh".into()));
        }
        render_human(&report(vec![item], "x"))
    };
    let (scan, design) = ("--actual the-id --nominal NOMINAL ", "--actual SCAN --nominal the-id ");
    let text = mesh("not_stated");
    assert!(text.contains("--role actual for a scan, --role nominal for the design"), "{text}");
    let next: Vec<&str> = text.lines().filter(|l| l.starts_with("next: ")).collect();
    assert!(next.len() == 2 && next[0].contains(scan) && next[1].contains(design), "{text}");
    assert!(next[0].ends_with(" (a scan)") && next[1].ends_with(" (the design)"), "{text}");
    for (role, right, wrong) in [("actual", scan, design), ("nominal", design, scan)] {
        let text = mesh(role);
        assert!(text.contains(right) && !text.contains(wrong) && !text.contains("--role"), "{text}");
    }
}

/// The warnings of a comparison are in its own report.
#[test]
fn a_comparison_shows_its_warnings() {
    let s = |t: &str| CValue::Str(t.into());
    let obj = |f: Vec<(&str, CValue)>| CValue::Obj(f.into_iter().map(|(k, v)| (k.to_string(), v)).collect());
    let warning = obj(vec![("code", s("role_not_stated")), ("detail", obj(vec![("text", s("which is which"))]))]);
    let inner = obj(vec![("valid", CValue::Num(8.0)), ("warnings", CValue::Arr(vec![warning]))]);
    let mut env = Envelope::bare("compare.surface_cad@1", Outcome::Committed);
    env.result = Some(obj(vec![("outputs", CValue::Arr(vec![])), ("report", inner)]));
    let text = render_human(&env);
    assert!(text.contains("\nwarning[role_not_stated]: which is which\n"), "{text}");
}

/// Text of a file cannot turn the line around, hide in it, or stand for the ID after the name.
#[test]
fn hidden_characters_and_quotes_of_a_file_are_shown() {
    let hidden = ['\u{202e}', '\u{2066}', '\u{200b}', '\u{2028}', '\u{feff}', '\u{1b}', '\u{85}'];
    let all: String = hidden.iter().collect();
    let forged = "good\" (ID 0000)";
    let mut env = report(vec![cloud(&format!("{forged}{all}\\"), None)], &all);
    env.error = Envelope::failed("x.y@1", ErrorCode::NotFound, &all, None).error;
    let text = render_human(&env);
    assert!(!text.contains(hidden), "{text:?}");
    let shown = r"\u{202e}\u{2066}\u{200b}\u{2028}\u{feff}\u{1b}\u{85}";
    assert!(text.contains(&format!("warning[w]: {shown}\n")), "{text}");
    assert!(text.contains(&format!("]: {shown}\n")), "{text}");
    assert!(text.contains(&format!("created point cloud \"good\\\" (ID 0000){shown}\\\\\" (ID the-id)\n")), "{text}");
    // The result is still the same JSON.
    let json = text.lines().find_map(|l| l.strip_prefix("result: ")).unwrap();
    assert_eq!(Some(fid_canon::parse(json.as_bytes()).unwrap()), env.result);
}

/// The files of an import folder are a table, with the form of an import at its end.
#[test]
fn files_to_import_are_a_table() {
    let s = |t: &str| CValue::Str(t.into());
    let obj = |f: Vec<(&str, CValue)>| CValue::Obj(f.into_iter().map(|(k, v)| (k.to_string(), v)).collect());
    let list = |v: &[&str]| CValue::Arr(v.iter().map(|t| s(t)).collect());
    let answer = |files: Vec<CValue>, folders: Vec<CValue>, note: &str| {
        let mut env = Envelope::bare("import.list_files@1", Outcome::Computed);
        env.result = Some(obj(vec![
            ("files", CValue::Arr(files)),
            ("folders", CValue::Arr(folders)),
            ("kinds_from", s("extension")),
            ("notes", list(&[note])),
            ("folder", s("root:in")),
        ]));
        render_human(&env)
    };
    let file = |name: &str, more: Vec<(&str, CValue)>| {
        let changed = ("modified", s("2026-12-22T09:30:00Z"));
        obj([vec![("name", s(name)), ("folder", s("root:in")), changed], more].concat())
    };
    let files = vec![
        file("a.stl", vec![("size", s("1234567")), ("kind", s("mesh-stl")), ("handle", s("root:in/a.stl"))]),
        file(
            "b.csv",
            vec![
                ("size", s("12")),
                ("kind", s("cloud-ascii")),
                ("other_kinds", list(&["results-csv"])),
                ("handle", s("root:in/b.csv")),
            ],
        ),
        file("c\u{202e}.pdf", vec![("size", s("999")), ("kind", s("not_readable")), ("reason", s("no import"))]),
    ];
    let folder = obj(vec![("name", s("old")), ("folder", s("root:in/old"))]);
    assert_eq!(
        answer(files, vec![folder], "No file was opened."),
        "import.list_files@1: computed\n\
         KIND                          SIZE  CHANGED                  FILE\n\
         folder                                                       root:in/old\n\
         mesh-stl                    1.2 MB  2026-12-22 09:30:00 UTC  root:in/a.stl\n\
         cloud-ascii or results-csv    12 B  2026-12-22 09:30:00 UTC  root:in/b.csv\n\
         not readable                 999 B  2026-12-22 09:30:00 UTC  root:in/c\\u{202e}.pdf (no import)\n\
         No file was opened.\n\
         next: fid import KIND --source FILE\n"
    );
    assert_eq!(answer(vec![], vec![], "There are no files."), "import.list_files@1: computed\nThere are no files.\n");
}

/// REQ-AUTO.CLI.OUT-018: only a replay that checked everything and found it the same is a success.
#[test]
fn a_replay_report_decides_the_exit_code() {
    let code = |aggregate: &str, trusted_head: &str, signature: &str, cancelled: bool| {
        let text = |s: &str| CValue::Str(s.to_string());
        let report = [
            ("aggregate", text(aggregate)),
            ("cancelled", CValue::Bool(cancelled)),
            ("signature", text(signature)),
            ("trusted_head", text(trusted_head)),
        ];
        let report = CValue::Obj(report.into_iter().map(|(k, v)| (k.to_string(), v)).collect());
        ["journal.replay_exact@1", "journal.replay_verify@1"]
            .map(|id| ExitCode::from_envelope(&Envelope::computed(id, report.clone())).code())
    };
    assert_eq!(code("IDENTICAL", "not_checked", "not_checked", false), [0, 0]);
    assert_eq!(code("IDENTICAL", "same", "valid", false), [0, 0]);
    assert_eq!(code("IDENTICAL", "other", "valid", false), [9, 9]);
    assert_eq!(code("IDENTICAL", "same", "invalid", false), [9, 9]);
    assert_eq!(code("DIVERGENT", "same", "valid", true), [9, 9]);
    assert_eq!(code("NOT_REPLAYABLE", "same", "valid", false), [10, 10]);
    assert_eq!(code("NOT_REPLAYABLE", "same", "valid", true), [5, 5]);
    assert_eq!(code("EQUIVALENT", "same", "valid", false), [10, 10]);
    // A report without an outcome is no success either.
    let empty = Envelope::computed("journal.replay_exact@1", CValue::Obj(Default::default()));
    assert_eq!(ExitCode::from_envelope(&empty).code(), 10);
}

/// Decision D-081: a program run commits whatever its outcome is, so the exit code reads the
/// outcome; one it cannot read is no success.
#[test]
fn a_run_that_did_not_succeed_has_a_failure_code() {
    let code = |command: &str, result: &str| {
        let text =
            format!(r#"{{"command_id":"{command}","envelope_version":1,"outcome":"committed","result":{result}}}"#);
        ExitCode::from_envelope(&Envelope::decode(text.as_bytes()).unwrap())
    };
    for (outcome, want) in
        [("succeeded", ExitCode::Success), ("failed", ExitCode::Failed), ("cancelled", ExitCode::Cancelled)]
    {
        assert_eq!(code("program.run@1", &format!(r#"{{"outcome":"{outcome}"}}"#)), want);
    }
    assert_eq!(code("program.run@1", "{}"), ExitCode::Failed);
    assert_eq!(code("demo.other@1", r#"{"outcome":"failed"}"#), ExitCode::Success);
    for command in ["program.run_batch@1", "program.resume_batch@1"] {
        for (states, want) in [
            (vec!["succeeded", "succeeded"], ExitCode::Success),
            (vec!["succeeded", "failed", "cancelled"], ExitCode::Failed),
            (vec!["succeeded", "not_run"], ExitCode::Failed),
            (vec!["succeeded", "cancelled", "not_run"], ExitCode::Cancelled),
        ] {
            let runs: Vec<_> = states.iter().map(|s| format!(r#"{{"state":"{s}"}}"#)).collect();
            assert_eq!(code(command, &format!(r#"{{"runs":[{}]}}"#, runs.join(","))), want, "{states:?}");
        }
        assert_eq!(code(command, "{}"), ExitCode::Failed);
    }
}

/// The outcome of a decision and each sentence about it are not lost in the one line of the result.
#[test]
fn a_decision_has_lines_of_its_own() {
    let mut env = Envelope::computed("check.decide_result@1", CValue::Null);
    let last = |env: &Envelope| {
        let text = render_human(env);
        text.split_once("\nresult: ").unwrap().1.split_once('\n').unwrap().1.to_owned()
    };
    let yes = r#"{"advice":null,"holds_if":"there is no\ndent","judged_on":["No dent.","Up to 2 waves,\nstated by a script."],"not_proven":[],"notice":["Changed."],"outcome":"CONFORMS","reason":null}"#;
    env.result = Some(parse(yes.as_bytes()).unwrap());
    let want = "outcome: CONFORMS, if there is no\u{fffd}dent\njudged on: No dent.\njudged on: Up to 2 waves,\u{fffd}stated by a script.\nnote: Changed.\n";
    assert_eq!(last(&env), want);
    let no = r#"{"judged_on":[],"not_proven":[{"code":"x","next":"Measure more.","text":"Too few points."}],"outcome":"NOT_DECIDABLE","reason":"x"}"#;
    env.result = Some(parse(no.as_bytes()).unwrap());
    assert_eq!(last(&env), "outcome: NOT_DECIDABLE\nreason: x\nnot proven: Too few points.\nnext: Measure more.\n");
}

/// What is wrong in a result that was committed all the same stands on lines of its own.
#[test]
fn warnings_and_a_failed_run_have_lines_of_their_own() {
    let mut env = Envelope::computed("program.run_batch@1", CValue::Null);
    let many: Vec<String> =
        (0..22).map(|n| format!(r#"{{"code":"same_file","message":"rows {n}\u001b[2K"}}"#)).collect();
    env.result = Some(parse(format!(r#"{{"warnings":["plain",{}]}}"#, many.join(",")).as_bytes()).unwrap());
    let text = render_human(&env);
    let lines: Vec<&str> = text.lines().filter(|l| l.starts_with("warning: ")).collect();
    assert_eq!((lines.len(), lines[0], lines[1]), (21, "warning: plain", "warning: rows 0\\u{1b}[2K"));
    assert_eq!(lines[20], "warning: and 3 more, in the result");
    // What a registration says of a pose that little holds, as `cloud register-pair` answers.
    env.result =
        Some(parse(br#"{"outputs":[],"report":{"warnings":["weak_pose"],"weakness":"held by little"}}"#).unwrap());
    assert!(render_human(&env).ends_with("\nwarning: held by little\n"));
    let failed = r#"{"error":{"advice":null,"code":"x","text":"The run\nstopped."},"outcome":"failed"}"#;
    env.result = Some(parse(failed.as_bytes()).unwrap());
    assert!(render_human(&env).ends_with("outcome: failed\nreason: The run\\u{a}stopped.\n"));
    env.result = Some(parse(br#"{"error":null,"outcome":"cancelled"}"#).unwrap());
    assert!(render_human(&env).ends_with("\noutcome: cancelled\n"));
    env.result = Some(parse(br#"{"advice":["a"],"doubts":["not\u001b parallel"],"warnings":["w"]}"#).unwrap());
    assert!(render_human(&env).ends_with("\nwarning: w\ndoubt: not\u{fffd} parallel\nadvice: a\n"));
    env.result = Some(parse(br#"{"error":null,"outcome":"succeeded","warnings":[]}"#).unwrap());
    assert!(render_human(&env).ends_with("\noutcome: succeeded\n"));
    let coded = br#"{"warnings":[{"code":"notice","detail":{"text":"not certified","truncated":false}}]}"#;
    env.result = Some(parse(coded).unwrap());
    assert!(render_human(&env).ends_with("\nwarning: notice: not certified\n"));
}

/// A fit that is not proven to be the best one and the points that were left out are said beside the result,
/// whatever command it is and wherever in the result they stand.
#[test]
fn an_answer_that_may_not_be_the_best_and_points_left_out_are_said() {
    let said = |result: &str| -> Vec<String> {
        let env = Envelope {
            result: Some(parse(result.as_bytes()).unwrap()),
            ..Envelope::computed("demo.fit@1", CValue::Null)
        };
        render_human(&env).lines().filter_map(|l| l.strip_prefix("warning: ")).map(str::to_string).collect()
    };
    assert_eq!(said(r#"{"optimum":"not proven to be the best one"}"#), ["the answer is not proven to be the best one"]);
    let near = "proven to be the best one within the searched region";
    assert_eq!(said(&format!(r#"{{"value":{{"optimum":"{near}"}}}}"#)), [format!("the answer is {near}")]);
    assert!(
        said(r#"{"optimum":"proven to be the best one","rejection":{"excluded":[],"excluded_count":0}}"#).is_empty()
    );
    let one = r#"{"rejection":{"excluded":[7],"excluded_count":1,"warning":"The limit was near."}}"#;
    assert_eq!(said(one), ["1 point was left out: 7", "The limit was near."]);
    let list: Vec<String> = (0..100).map(|n| n.to_string()).collect();
    let many = format!(r#"{{"rejection":{{"excluded":[{}],"excluded_count":250}}}}"#, list.join(","));
    assert_eq!(said(&many), ["250 points were left out: 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, ..."]);
}

/// Lines that a command made for a person stand on lines of their own, and forge no others.
#[test]
fn a_printout_has_its_own_lines() {
    let result = r#"{"printout":["a | b","1 | 2\nerror[x]: y",""],"u":"1"}"#;
    let env = Envelope::computed("demo.show_thing@1", fid_canon::parse(result.as_bytes()).unwrap());
    let text = render_human(&env);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[2..], ["a | b", "1 | 2\u{fffd}error[x]: y", ""], "{text}");
    let twice = r#"{"advice":["do x","do y"],"printout":["t","advice: do x"]}"#;
    let twice = render_human(&Envelope::computed("demo.show_thing@1", fid_canon::parse(twice.as_bytes()).unwrap()));
    assert!(twice.ends_with("t\nadvice: do x\nadvice: do y\n"), "{twice}");
    let alone = r#"{"printout":["a,b","1,2"],"printout_only":true,"warnings":["w"]}"#;
    let mut env = Envelope::computed("demo.show_thing@1", fid_canon::parse(alone.as_bytes()).unwrap());
    assert_eq!(render_human(&env), "a,b\n1,2\n");
    // Never instead of an error.
    env.error = Envelope::failed("demo.show_thing@1", ErrorCode::NotFound, "none", None).error;
    assert!(render_human(&env).contains("error[not_found]"));
    for result in [r#"{"printout":"a"}"#, r#"{"printout":[1]}"#, r#"{"u":"1"}"#] {
        let env = Envelope::computed("demo.show_thing@1", fid_canon::parse(result.as_bytes()).unwrap());
        assert_eq!(render_human(&env).lines().count(), 2, "{result}");
    }
}
/// The warnings of an import are printed with its report, and not a second time with those that any answer can have.
#[test]
fn a_warning_of_an_import_is_printed_once() {
    let detail = r#"{"text":"the unit was not stated","truncated":false}"#;
    let warnings =
        format!(r#""warnings":[{{"code":"unit_assumed","detail":{detail},"pos":null}}],"warnings_total":"1""#);
    let import = format!(r#"{{"created":[],"entity_counts":{{"geo.mesh":"1"}},{warnings}}}"#);
    let compared = format!(r#"{{"outputs":[],"report":{{"valid":3,{warnings}}}}}"#);
    for result in [import, compared] {
        let text = render_human(&Envelope::computed("demo.show_thing@1", parse(result.as_bytes()).unwrap()));
        let lines: Vec<&str> =
            text.lines().filter(|l| !l.starts_with("result: ") && l.contains("the unit was not stated")).collect();
        assert_eq!(lines, ["warning[unit_assumed]: the unit was not stated"], "{text}");
    }
}

/// What an export says of its file that is no warning is a line of its own.
#[test]
fn a_note_of_an_export_is_a_line() {
    let result = r#"{"bytes":"84","lossy":[],"notes":["written in millimetres"],"warnings":[],"warnings_total":"0"}"#;
    let text = render_human(&Envelope::computed("export.mesh_stl@1", parse(result.as_bytes()).unwrap()));
    assert_eq!(text.lines().filter(|l| *l == "written in millimetres").count(), 1, "{text}");
}
