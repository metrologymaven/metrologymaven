//! `fid-verify replay`, the replay in the whole report, and the MCP tool (spec node `TRUST.REPLAY.RUN`), on the
//! packages of `fixtures/replay/run`. What each result has to be is tested in `fid-vreplay`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{parse, CValue};
use fid_pkg::reader::{FileOpener, HandleTable};
use fid_verify::cli::Output;
use fid_verify::replay::{invoke_mcp, run, MCP_TOOL};
use std::path::{Path, PathBuf};
use std::process::Command;

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures").join(rel)
}

fn f(rel: &str) -> String {
    fixture(rel).to_str().unwrap().to_owned()
}

fn package(name: &str) -> String {
    f(&format!("replay/run/{name}.zip"))
}

/// Runs the real program, with a store of kernels that is empty unless `store` says where.
fn program_with(store: &str, args: &[&str]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_fid-verify"));
    for v in ["XDG_CACHE_HOME", "HOME", "LOCALAPPDATA"] {
        c.env(v, store);
    }
    let out = c.args(args).output().unwrap();
    Output { code: u8::try_from(out.status.code().unwrap()).unwrap(), stdout: out.stdout, stderr: out.stderr }
}

fn program(args: &[&str]) -> Output {
    program_with("/nowhere", args)
}

fn at<'a>(v: &'a CValue, path: &str) -> &'a CValue {
    path.split('.').fold(v, |v, k| match v {
        CValue::Obj(o) => o.get(k).unwrap_or_else(|| panic!("no {k} of {path}")),
        CValue::Arr(a) => &a[k.parse::<usize>().unwrap()],
        other => panic!("{path}: {other:?}"),
    })
}

fn s<'a>(v: &'a CValue, path: &str) -> &'a str {
    match at(v, path) {
        CValue::Str(s) => s,
        other => panic!("{path}: {other:?}"),
    }
}

fn items<'a>(v: &'a CValue, path: &str) -> &'a [CValue] {
    match at(v, path) {
        CValue::Arr(a) => a,
        other => panic!("{path}: {other:?}"),
    }
}

fn codes(report: &CValue) -> Vec<&str> {
    items(report, "limitations").iter().map(|l| s(l, "code")).collect()
}

fn text(b: &[u8]) -> &str {
    std::str::from_utf8(b).unwrap()
}

#[test]
fn ac1_the_package_is_identical_and_lists_three_results() {
    let out = program(&["replay", &package("points"), "--json"]);
    assert_eq!((out.code, text(&out.stderr)), (0, ""));
    let r = parse(&out.stdout).unwrap();
    assert_eq!((s(&r, "package_outcome"), items(&r, "results").len()), ("IDENTICAL", 3));
    // A kernel from the package vouches for nothing.
    assert_eq!(
        (s(&r, "kernel.origin"), codes(&r)),
        ("package", vec!["other_fields_not_compared", "kernel_from_package", "signatures_not_checked"])
    );
    assert_eq!(s(&r, "rep1_sha256"), fid_rep::TABLE_DIGEST);
    let shown = program(&["replay", &package("points")]);
    let shown = text(&shown.stdout);
    assert!(shown.contains("IDENTICAL (exit code 0)") && shown.contains("nothing here says who made it"), "{shown}");
}

#[test]
fn ac2_a_changed_value_is_divergent() {
    let out = program(&["replay", "--json", "--", &package("tampered-value")]);
    let r = parse(&out.stdout).unwrap();
    assert_eq!((out.code, s(&r, "package_outcome")), (4, "DIVERGENT"));
    assert_eq!((s(&r, "results.1.outcome"), s(&r, "results.1.first_diff")), ("DIVERGENT", "value"));
    let shown = program(&["replay", &package("tampered-value")]);
    assert!(text(&shown.stdout).contains("\n  DIVERGENT: hole-2, value (BIT_EXACT)\n"), "{}", text(&shown.stdout));
}

#[test]
fn ac3_a_trap_is_named() {
    let out = program(&["replay", &package("trap"), "--json"]);
    let r = parse(&out.stdout).unwrap();
    assert_eq!((out.code, s(&r, "results.2.reason")), (8, "NOT_REPLAYABLE:SANDBOX_trap"));
    assert_eq!((s(&r, "results.3.outcome"), s(&r, "results.4.outcome")), ("IDENTICAL", "IDENTICAL"));
}

/// The command ends with a report: exit code 8, as for every package that could not be replayed, and no error.
#[test]
fn ac4_no_time_gives_a_report() {
    let out = program(&["replay", &package("points"), "--time-budget", "0s", "--json"]);
    assert_eq!((out.code, text(&out.stderr)), (8, ""));
    let r = parse(&out.stdout).unwrap();
    for result in items(&r, "results") {
        assert_eq!(s(result, "reason"), "NOT_REPLAYABLE:BUDGET");
    }
    let out = program(&["replay", &package("points"), "--memory-limit", "64KiB", "--json"]);
    assert_eq!(s(&parse(&out.stdout).unwrap(), "results.0.reason"), "NOT_REPLAYABLE:SANDBOX_memory_limit");
}

/// The tool gives what the command line gives. `tests/mcp.rs` does the same through the server.
#[test]
fn ac5_the_tool_gives_the_same_report() {
    let mut handles = HandleTable::new();
    for name in ["points", "tampered-value", "trap", "claims", "limits"] {
        handles.insert("p", package(name));
        let got = invoke_mcp(&handles, MCP_TOOL, br#"{"package":"p"}"#).unwrap();
        let want = run(&FileOpener, &[&package(name), "--json"]);
        assert_eq!(text(&got), text(&want.stdout).trim_end(), "{name}");
        assert_eq!(want, program(&["replay", &package(name), "--json"]), "{name}");
    }
    let refused = |p: &str| text(&invoke_mcp(&handles, MCP_TOOL, p.as_bytes()).unwrap_err()).to_string();
    for bad in [
        r#"{"package":1}"#,
        r#"{"package":"p","replay":"true"}"#,
        r#"{"package":"p","time_budget":"soon"}"#,
        r#"{"package":""}"#,
        // A client can only lower the limits.
        r#"{"package":"p","time_budget":"121s"}"#,
        r#"{"package":"p","memory_limit":"2GiB"}"#,
        "{}",
        "[]",
        "x",
    ] {
        assert!(refused(bad).contains("params.invalid"), "{bad}");
    }
    assert!(text(&invoke_mcp(&handles, "verify_package", b"{}").unwrap_err()).contains("mcp.unknown_tool"));
}

#[test]
fn the_whole_report_has_the_replay() {
    let root = f("troot/roots/both.json");
    for (name, status, bit) in
        [("points", "IDENTICAL", 0), ("tampered-value", "DIVERGENT", 4), ("trap", "NOT_REPLAYABLE", 8)]
    {
        let args = [&package(name), "--trust-root", &root, "--replay", "--json"];
        let out = program(&args);
        let r = parse(&out.stdout).unwrap();
        assert_eq!((s(&r, "replay.status"), out.code & 12), (status, bit), "{name}");
        assert_eq!(s(&r, "replay.kernel.origin"), "package");
        assert_eq!(s(&r, "replay.limitations.1.code"), "kernel_from_package");
        let shown = program(&args[..4]);
        assert!(text(&shown.stdout).contains("nothing here says who made it"));
    }
    // The golden package names a kernel that nobody has.
    let shown = program(&[&f("pkg/golden/points.zip"), "--replay"]);
    assert!(text(&shown.stdout).contains("no kernel was found"), "{}", text(&shown.stdout));
}

/// A record that cannot be read ends the replay, and not the other checks.
#[test]
fn a_malformed_record_does_not_hide_the_other_checks() {
    use fid_pkg::reader::PackageReader;
    use fid_pkg::{build_package, MemberInput, PackageInput, PkgPath};
    let mut from = PackageReader::open(std::fs::File::open(package("points")).unwrap()).unwrap();
    let m = from.manifest().clone();
    let member = |m: &fid_pkg::Member| {
        let mut body = from.read_member(m.path.as_str(), u64::MAX).unwrap().unwrap();
        if m.path.as_str() == "results/records.json" {
            body = String::from_utf8(body).unwrap().replacen("CONFORMS", "say PASS", 1).into_bytes();
        }
        MemberInput { path: PkgPath::parse(m.path.as_str()).unwrap(), media_type: m.media_type.clone(), body }
    };
    let changed = build_package(&PackageInput {
        created_by: m.created_by.clone(),
        evidence_tier: m.evidence_tier,
        profile_digest: m.profile_digest,
        kernel_manifest_digest: m.kernel_manifest_digest,
        result_count: 3,
        members: m.members.iter().map(member).collect(),
    });
    let dir = std::env::temp_dir().join(format!("fid-verify-malformed-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("p.zip");
    std::fs::write(&file, changed.unwrap().container).unwrap();
    let path = file.to_str().unwrap();
    let r = parse(&program(&[path, "--replay", "--json"]).stdout).unwrap();
    assert_eq!((s(&r, "replay.status"), s(&r, "replay.error")), ("NOT_REPLAYABLE", "pkg.malformed (record_fields)"));
    assert_eq!((s(&r, "signatures.status"), s(&r, "chain.status"), s(&r, "verdict")), ("checked", "checked", "FAIL"));
    let out = program(&["replay", path, "--json"]);
    assert_eq!((out.code, s(&parse(&out.stderr).unwrap(), "error.reason")), (64, "record_fields"));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The store of the user is only used for the digest that the package names, and the report says where the kernel is
/// from.
#[test]
fn a_stored_kernel_is_used_and_named() {
    let dir = std::env::temp_dir().join(format!("fid-verify-replay-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let store = dir.to_str().unwrap();
    let out = program_with(store, &["replay", &package("no-kernel"), "--json"]);
    let r = parse(&out.stdout).unwrap();
    assert_eq!((out.code, s(&r, "results.0.reason")), (8, "NOT_REPLAYABLE:KERNEL_UNAVAILABLE"));
    assert!(codes(&r) == ["other_fields_not_compared", "signatures_not_checked"]);

    let base = Some(dir.as_os_str());
    let kernels = fid_vreplay::kart::default_cache_dir_from_env(base, base, base).unwrap();
    std::fs::create_dir_all(&kernels).unwrap();
    let digest =
        s(&parse(&program(&["replay", &package("points"), "--json"]).stdout).unwrap(), "kernel.digest").to_string();
    let file = kernels.join(fid_vreplay::kart::artifact_filename(&fid_types::Digest::parse(&digest).unwrap()));
    std::fs::copy(fixture("replay/run/kernel-run.wasm"), &file).unwrap();
    let out = program_with(store, &["replay", &package("no-kernel"), "--json"]);
    let r = parse(&out.stdout).unwrap();
    assert_eq!((out.code, s(&r, "kernel.origin"), codes(&r)[1]), (0, "cache", "kernel_from_cache"));

    // Another file under that name is not run.
    std::fs::copy(fixture("replay/sandbox/kernel-test.wasm"), &file).unwrap();
    assert_eq!(program_with(store, &["replay", &package("no-kernel")]).code, 8);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_table_that_only_claims_to_be_the_released_one_is_refused() {
    let table = f("replay/compare/rep1-test.json");
    let out = program(&["replay", &package("points"), "--rep1-table", &table, "--json"]);
    assert_eq!(codes(&parse(&out.stdout).unwrap())[3], "rep1_table_not_released");
    let dir = std::env::temp_dir().join(format!("fid-verify-rep1-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let forged = dir.join("table.json");
    let version = |s: String| {
        let at = s.find("\"version\":\"").unwrap() + 11;
        let end = at + s[at..].find('"').unwrap();
        format!("{}{}{}", &s[..at], fid_rep::TABLE_VERSION, &s[end..])
    };
    let test = std::fs::read_to_string(&table).unwrap();
    std::fs::write(&forged, version(test.replace("\"version\": \"", "\"version\":\""))).unwrap();
    let out = program(&["replay", &package("points"), "--rep1-table", forged.to_str().unwrap(), "--json"]);
    assert_eq!((out.code, s(&parse(&out.stderr).unwrap(), "error.code")), (64, "rep1.malformed"));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn wrong_arguments_exit_65() {
    let p = package("points");
    let cases: [(&[&str], &str); 12] = [
        (&[], "no package given"),
        (&[&p, &p], "more than one package"),
        (&[&p, "--fast"], "unknown option --fast"),
        (&[&p, "--json", "--json"], "--json is there twice"),
        (&[&p, "--time-budget"], "--time-budget needs a value"),
        (&[&p, "--time-budget", "1s", "--time-budget", "1s"], "--time-budget is there twice"),
        (&[&p, "--time-budget", "90"], "time_budget is a whole number"),
        (&[&p, "--time-budget", "01s"], "time_budget is a whole number"),
        (&[&p, "--memory-limit", "5GiB"], "memory_limit is a whole number"),
        (&[&p, "--memory-limit", "0KiB"], "memory_limit is a whole number"),
        (&["/no/such/package"], "package"),
        (&[&p, "--rep1-table", "/no/such/table"], "REP-1 table"),
    ];
    for (args, why) in cases {
        let out = program(&[&["replay"][..], args].concat());
        assert!(out.code == 65 && out.stdout.is_empty(), "{args:?}");
        assert!(text(&out.stderr).contains(why), "{args:?}: {}", text(&out.stderr));
    }
    let help = program(&["replay", "--help"]);
    assert!(help.code == 0 && text(&help.stdout).contains("the operating system\nadds no protection"));
}

/// TRUST.REPLAY.RUN REQ-005 to REQ-009 on the command line and over MCP, with packages that name values of a project.
#[test]
fn values_of_a_project() {
    let at = |name: &str| format!("{}/fixtures/replay/value/{name}", fid_testkit::WORKSPACE_ROOT);
    let kernel = at("answer.wasm");
    let said = |args: &[&str]| {
        let out = fid_verify::replay::run(&fid_pkg::reader::FileOpener, args);
        (out.code, String::from_utf8(out.stdout).unwrap() + &String::from_utf8(out.stderr).unwrap())
    };
    for (package, given, code, first, count) in [
        ("same.zip", false, 0, "IDENTICAL (exit code 0)", "1 of 1 value"),
        ("changed.zip", false, 4, "DIVERGENT (exit code 4)", "0 of 1 value"),
        ("unnamed.zip", false, 8, "NOT_REPLAYABLE (exit code 8)", "0 of 1 value"),
        ("unnamed.zip", true, 8, "a trial with a kernel that the project did not name", "1 of 1 value"),
        ("changed.zip", true, 8, "a trial with a kernel that the project did not name", "0 of 1 value"),
    ] {
        let package = at(package);
        let args = if given { vec![package.as_str(), "--kernel", &kernel] } else { vec![package.as_str()] };
        let (exit, text) = said(&args);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(exit, code, "{text}");
        assert!(lines[1].contains(first) && lines[2].contains(count), "{text}");
        assert!(lines[4].contains("not checked names, uncertainty, decisions"), "{text}");
        assert_eq!(text.contains("Another processor or build"), exit == 4, "{text}");
    }
    // A kernel is for values only, and no client can name one.
    let results = format!("{}/fixtures/replay/run/points.zip", fid_testkit::WORKSPACE_ROOT);
    let (exit, text) = said(&[&results, "--kernel", &kernel]);
    assert!(exit == 65 && text.contains("names values of a project"), "{exit} {text}");
    let call = format!(r#"{{"kernel":{kernel:?},"package":{:?}}}"#, at("unnamed.zip"));
    let refused = invoke_mcp(&fid_pkg::reader::FileOpener, "verify_replay", call.as_bytes()).unwrap_err();
    assert!(String::from_utf8(refused).unwrap().contains("unknown parameter"));
    // AC-9: the whole check does not judge them and says who does.
    let out = fid_verify::cli::run(&fid_pkg::reader::FileOpener, "fid-verify", &[&at("same.zip"), "--replay"]);
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.code & 8 != 0 && text.contains("values_apart") && text.contains("fid-verify replay"), "{text}");
}
