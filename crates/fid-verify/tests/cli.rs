//! The program `fid-verify` on real packages (spec node `TRUST.VERIFY.CLI`).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_pkg::reader::{FileOpener, HandleTable, PackageOpener, PackageSource, ReadError};
use fid_verify::cli::{run, Output, FID_PROGRAM, PROGRAM};
use fid_verify::command::{invoke_mcp, MCP_TOOL};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures").join(rel)
}

fn f(rel: &str) -> String {
    fixture(rel).to_str().unwrap().to_owned()
}

/// Runs the real program.
fn program(args: &[&str]) -> Output {
    let out = Command::new(env!("CARGO_BIN_EXE_fid-verify")).args(args).output().unwrap();
    Output { code: u8::try_from(out.status.code().unwrap()).unwrap(), stdout: out.stdout, stderr: out.stderr }
}

fn obj(v: &CValue) -> &BTreeMap<String, CValue> {
    match v {
        CValue::Obj(o) => o,
        other => panic!("not an object: {other:?}"),
    }
}

fn at<'a>(v: &'a CValue, path: &str) -> &'a CValue {
    path.split('.').fold(v, |v, k| obj(v).get(k).unwrap_or_else(|| panic!("no {k} of {path}")))
}

fn s<'a>(v: &'a CValue, path: &str) -> &'a str {
    match at(v, path) {
        CValue::Str(s) => s,
        other => panic!("{path}: {other:?}"),
    }
}

fn canon(v: &CValue) -> String {
    String::from_utf8(to_canonical_bytes(v).unwrap()).unwrap()
}

fn text(b: &[u8]) -> &str {
    std::str::from_utf8(b).unwrap()
}

fn read(rel: &str) -> CValue {
    parse(&std::fs::read(fixture(rel)).unwrap()).unwrap()
}

#[test]
fn ac1_a_signed_package_passes_and_holds_what_each_check_says() {
    let (package, root) = (f("pkg/golden/two-signatures.zip"), f("troot/roots/both.json"));
    let out = program(&[&package, "--trust-root", &root, "--json"]);
    assert_eq!((out.code, text(&out.stderr)), (0, ""), "{}", text(&out.stdout));
    let report = parse(&out.stdout).unwrap();
    assert_eq!((s(&report, "verdict"), s(&report, "replay.status")), ("PASS", "not_requested"));

    // The sections are the results of the three commands, each tested on its own.
    let inventory = fid_pkg::reader::invoke_cli(&FileOpener, &["inspect-package", &package, "--json"]).stdout;
    assert_eq!(canon(at(&report, "package")), text(&inventory).trim_end());
    let args = ["check-signature", &package, "--trust-root", &root, "--json"];
    let signatures = fid_sign_core::troot::invoke_cli(&FileOpener, &args).stdout;
    assert_eq!(canon(at(&report, "signatures.report")), text(&signatures).trim_end());
    let args = ["check-chain", &package, "--trust-root", &root, "--json"];
    let chain = fid_chain::links::invoke_cli(&FileOpener, &args).stdout;
    assert_eq!(canon(at(&report, "chain.report")), text(&chain).trim_end());

    let out = program(&[&package, "--trust-root", &root]);
    assert_eq!(out.code, 0);
    assert!(text(&out.stdout).contains("\nPASS (exit code 0)\n"), "{}", text(&out.stdout));
}

/// The same bytes from `fid verify package`, the MCP tool and the program (REQ-005).
#[test]
fn ac4_every_surface_gives_the_same_report() {
    let root = f("troot/roots/both.json");
    for name in
        ["pkg/golden/two-signatures", "pkg/golden/points", "pkg/golden/uec0", "pkg/malformed/digest_mismatch/package"]
    {
        let package = f(&format!("{name}.zip"));
        let args = [package.as_str(), "--trust-root", &root, "--json"];
        let want = program(&args);
        assert!(!want.stdout.is_empty(), "{name}");
        assert_eq!(run(&FileOpener, FID_PROGRAM, &args), want, "{name}");
        let mut handles = HandleTable::new();
        handles.insert("p", &package);
        handles.insert("t", &root);
        let got = invoke_mcp(&handles, MCP_TOOL, br#"{"package":"p","trust_root":"t"}"#).unwrap();
        assert_eq!(text(&got), text(&want.stdout).trim_end(), "{name}");
    }
}

#[test]
fn ac1_a_replay_that_was_not_possible_does_not_pass() {
    let (package, root) = (f("pkg/golden/two-signatures.zip"), f("troot/roots/both.json"));
    let out = program(&[&package, "--trust-root", &root, "--replay", "--json"]);
    let report = parse(&out.stdout).unwrap();
    assert_eq!((out.code, s(&report, "replay.status")), (8, "NOT_REPLAYABLE"));
}

fn each_case(dir: &str) -> Vec<PathBuf> {
    let mut v: Vec<_> = std::fs::read_dir(fixture(dir)).unwrap().map(|e| e.unwrap().path()).collect();
    v.sort();
    v.into_iter().filter(|p| p.join("package.zip").is_file()).collect()
}

/// A package that cannot be read gives its typed error; one with a damaged file gives a report
/// that names the file. Exit code 64 for both.
#[test]
fn ac3_malformed_packages_exit_64() {
    let root = f("troot/roots/both.json");
    let (mut errors, mut reports) = (0, 0);
    for dir in each_case("pkg/malformed") {
        let name = dir.display().to_string();
        let package = dir.join("package.zip").to_str().unwrap().to_owned();
        let expect = parse(&std::fs::read(dir.join("expect.json")).unwrap()).unwrap();
        for extra in [&["--json"][..], &["--json", "--fail-fast"], &["--json", "--replay"]] {
            let args = [&[package.as_str(), "--trust-root", &root], extra].concat();
            let out = run(&FileOpener, PROGRAM, &args);
            assert_eq!(out.code, 64, "{name}");
            if let Ok(want) = std::fs::read(dir.join("inspect.json")) {
                let report = parse(&out.stdout).unwrap();
                assert_eq!((s(&report, "verdict"), text(&out.stderr)), ("ERROR", ""), "{name}");
                assert_eq!(canon(at(&report, "package")), canon(&parse(&want).unwrap()), "{name}");
                reports += 1;
            } else {
                let error = parse(&out.stderr).unwrap();
                assert!(out.stdout.is_empty(), "{name}");
                assert_eq!(s(&error, "error.code"), s(&expect, "error_code"), "{name}");
                assert_eq!(s(&error, "error.reason"), s(&expect, "reason"), "{name}");
                errors += 1;
            }
        }
    }
    assert!(errors > 250 && reports >= 3, "{errors} {reports}");
}

/// Every case of the signature check: its report is the signatures section, unchanged, and only
/// a package whose signatures are all trusted gets past it.
#[test]
fn signature_cases_carry_over() {
    let CValue::Arr(cases) = read("troot/cases.json") else { panic!("cases") };
    let (mut trusted, mut refused) = (0, 0);
    for c in &cases {
        let name = s(c, "name");
        let file = |k: &str| obj(c).get(k).map(|_| f(&format!("troot/{}", s(c, k))));
        let mut args = vec![file("package").unwrap(), "--json".into(), "--fail-fast".into()];
        for (flag, key) in [("--trust-root", "trust_root"), ("--revoked", "revoked"), ("--keys", "keys")] {
            if let Some(p) = file(key) {
                args.extend([flag.to_owned(), p]);
            }
        }
        if obj(c).contains_key("as_of") {
            args.extend(["--as-of".to_owned(), s(c, "as_of").to_owned()]);
        }
        let out = run(&FileOpener, PROGRAM, &args.iter().map(String::as_str).collect::<Vec<_>>());
        if let Some(error) = obj(c).get("error") {
            let got = parse(&out.stderr).unwrap();
            assert_eq!((out.code, s(&got, "error.code")), (64, s(error, "code")), "{name}");
            assert_eq!(obj(at(&got, "error")).get("reason"), obj(error).get("reason"), "{name}");
            continue;
        }
        let want = read(&format!("troot/{}", s(c, "expect")));
        let CValue::Arr(sigs) = at(&want, "signatures") else { panic!("signatures") };
        if !sigs.is_empty() && sigs.iter().all(|x| s(x, "status") == "VALID_TRUSTED") {
            // The next check runs, and finds that the records of these packages are stubs.
            let error = parse(&out.stderr).unwrap();
            assert_eq!((out.code, s(&error, "error.reason")), (64, "missing_or_bad_field"), "{name}");
            trusted += 1;
        } else {
            let report = parse(&out.stdout).unwrap();
            assert_eq!(canon(at(&report, "signatures.report")), canon(&want), "{name}");
            assert_eq!((out.code, s(&report, "chain.status")), (1, "skipped"), "{name}");
            refused += 1;
        }
    }
    assert!(trusted >= 3 && refused >= 15, "{trusted} {refused}");
}

/// Every package of the chain check: its report is the chain section, unchanged, also for the
/// signatures of checkpoints.
#[test]
fn chain_cases_carry_over() {
    let root = f("troot/roots/both.json");
    let (mut trusted, mut other) = (0, 0);
    for dir in ["chain/ckpt", "chain/reslink", "chain/tamper"] {
        for e in std::fs::read_dir(fixture(dir)).unwrap() {
            let package = e.unwrap().path().to_str().unwrap().to_owned();
            if !package.ends_with(".zip") {
                continue;
            }
            let args = [package.as_str(), "--trust-root", &root, "--json"];
            let out = run(&FileOpener, PROGRAM, &args);
            let want = fid_chain::links::invoke_cli(&FileOpener, &[&["check-chain"], &args[..]].concat());
            if out.stdout.is_empty() {
                assert_eq!((out.code, text(&out.stderr)), (64, text(&want.stdout)), "{package}");
                continue;
            }
            let chain = canon(at(&parse(&out.stdout).unwrap(), "chain.report"));
            assert_eq!(chain, text(&want.stdout).trim_end(), "{package}");
            assert_eq!(out.code & 1, 1, "{package}: none of them has a signature of its own");
            *if chain.contains("VALID_TRUSTED") { &mut trusted } else { &mut other } += 1;
        }
    }
    assert!(trusted >= 5 && other >= 5, "{trusted} {other}");
}

#[test]
fn contents_changed_after_signing_fail() {
    let out = program(&[&f("troot/packages/swapped.zip"), "--trust-root", &f("troot/roots/both.json"), "--fail-fast"]);
    assert_eq!(out.code, 1);
    assert!(text(&out.stdout).contains("0 of 2 valid and trusted"), "{}", text(&out.stdout));
}

#[test]
fn wrong_arguments_exit_65_and_say_why() {
    let (p, t) = (f("pkg/golden/points.zip"), f("troot/roots/both.json"));
    for (args, why) in [
        (&[][..], "no package given"),
        (&["--json"], "no package given"),
        (&[&p, &p], "more than one package"),
        (&[&p, "--repaly"], "unknown option --repaly"),
        (&[&p, "-x"], "unknown option -x"),
        (&[&p, "--rep1", "t.json"], "unknown option --rep1"),
        (&[&p, "--trust-root"], "--trust-root needs a value"),
        (&[&p, "--trust-root", "--json"], "--trust-root needs a value"),
        (&[&p, "--trust-root", &t, "--trust-root", &t], "--trust-root is there twice"),
        (&[&p, "--json", "--json"], "--json is there twice"),
        (&[&p, "--replay", "--replay"], "--replay is there twice"),
        (&[&p, "--as-of", "yesterday"], "as_of must be an RFC 3339 UTC time"),
        (&[&p, "--version"], "--version goes with --json only"),
        (&["--help", "--trust-root", &t], "--help goes alone"),
        (&["-h", &p, "--trust-root", &t], "--help goes alone"),
        (&[&p, "--trust-root", "-h"], "--help goes alone"),
        (&[&p, "--trust-root", "-x"], "--trust-root needs a value"),
        (&["--", "--help"], "pkg.io (open): package: cannot open"),
        (&[&f("pkg/golden")], "pkg.io (open): package: "),
        (&[&p, "--trust-root", &f("pkg/golden")], "pkg.io (open): trust root: "),
        (&["--", "--version"], "pkg.io"),
        (&["no such file.zip"], "pkg.io (open): package: cannot open"),
        (&["\u{202e}\n.zip", "--no\u{1b}[2J"], "unknown option --no\\u{1b}[2J"),
        (&[&p, "--trust-root", "no such file.json"], "pkg.io (open): trust root: cannot open"),
        (&[""], "the package handle must be 1 to 4096 bytes"),
    ] {
        let out = program(args);
        let stderr = text(&out.stderr);
        assert_eq!(out.code, 65, "{args:?}");
        assert!(out.stdout.is_empty() && stderr.contains(why), "{args:?}: {stderr}");
        assert!(stderr.chars().all(|c| matches!(c, ' '..='~' | '\n')), "{args:?}: {stderr:?}");
    }
    // With --json the error is JSON, whichever argument is wrong.
    for args in
        [&["--json", "-x"][..], &["-x", "--json"], &["no such file.zip", "--json"], &["--json", "--x\u{202e}\u{9b}"]]
    {
        let out = program(args);
        assert_eq!(out.code, 65);
        assert!(text(&out.stderr).chars().all(|c| matches!(c, ' '..='~' | '\n')), "{args:?}");
        assert!(obj(&parse(&out.stderr).unwrap()).contains_key("error"), "{}", text(&out.stderr));
    }
}

/// A package that can be opened, but whose reads fail after `left` of them.
struct Failing {
    data: std::io::Cursor<Vec<u8>>,
    left: usize,
}

impl std::io::Read for Failing {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.left = self.left.checked_sub(1).ok_or_else(|| std::io::Error::other("disk gone"))?;
        self.data.read(buf)
    }
}

impl std::io::Seek for Failing {
    fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
        self.data.seek(to)
    }
}

struct FailingOpener(usize);

impl PackageOpener for FailingOpener {
    fn open_package(&self, handle: &str) -> Result<Box<dyn PackageSource>, ReadError> {
        if handle != "p" {
            return FileOpener.open_package(handle);
        }
        let data = std::fs::read(fixture("pkg/golden/two-signatures.zip")).unwrap();
        Ok(Box::new(Failing { data: std::io::Cursor::new(data), left: self.0 }))
    }
}

/// Wherever reading fails, the exit code is 65 before the package is open and 70 after it.
#[test]
fn a_read_that_fails_is_never_a_verdict() {
    let root = f("troot/roots/both.json");
    let mut codes = Vec::new();
    for left in 0.. {
        let out = run(&FailingOpener(left), PROGRAM, &["p", "--trust-root", &root, "--json"]);
        codes.push(out.code);
        if out.code == 0 {
            break;
        }
        assert!(matches!(out.code, 65 | 70), "{left}: {}", text(&out.stderr));
    }
    assert!(codes.is_sorted_by(|a, b| a <= b || *b == 0), "{codes:?}");
    assert!(codes.contains(&65) && codes.contains(&70), "{codes:?}");
}

#[test]
fn a_report_nobody_can_read_exits_70() {
    let (package, root) = (f("pkg/golden/two-signatures.zip"), f("troot/roots/both.json"));
    for extra in [&[][..], &["--json"]] {
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let mut c = Command::new(env!("CARGO_BIN_EXE_fid-verify"));
        let out = c.args([&package, "--trust-root", &root]).args(extra).stdout(writer).output().unwrap();
        assert_eq!(out.status.code(), Some(70));
        assert!(text(&out.stderr).contains("report.io"), "{}", text(&out.stderr));
        assert_eq!(parse(&out.stderr).is_ok(), !extra.is_empty());
    }
}

#[test]
fn version_and_help() {
    let out = program(&["--version"]);
    let version = env!("CARGO_PKG_VERSION");
    assert_eq!(
        (out.code, text(&out.stdout)),
        (0, &*format!("fid-verify {version}, report 1.2.0, package format 1.0.0\n"))
    );
    let v = parse(&program(&["--version", "--json"]).stdout).unwrap();
    assert_eq!(canon(at(&v, "package_format_versions")), "[\"1.0.0\"]");
    for flag in ["--help", "-h"] {
        let out = program(&[flag]);
        assert_eq!(out.code, 0);
        assert!(text(&out.stdout).starts_with("usage: fid-verify <package>"));
    }
}

#[test]
fn mcp_parameters_are_checked() {
    let mut handles = HandleTable::new();
    handles.insert("p", fixture("pkg/golden/two-signatures.zip"));
    handles.insert("t", fixture("troot/roots/both.json"));
    let code = |params: &str| {
        let e = invoke_mcp(&handles, MCP_TOOL, params.as_bytes()).unwrap_err();
        s(&parse(&e).unwrap(), "error.code").to_owned()
    };
    for bad in [
        "",
        "[]",
        "{}",
        r#"{"package":3}"#,
        r#"{"package":""}"#,
        r#"{"package":"p","path":"x"}"#,
        r#"{"package":"p","replay":"true"}"#,
        r#"{"package":"p","package":"p"}"#,
        r#"{"package":"p","as_of":"now"}"#,
    ] {
        assert_eq!(code(bad), "params.invalid", "{bad}");
    }
    // A handle the host did not issue is not a path.
    let path = f("pkg/golden/two-signatures.zip").replace('\\', "/");
    assert_eq!(code(&format!(r#"{{"package":"{path}"}}"#)), "pkg.io");
    assert!(invoke_mcp(&handles, "verify_everything", br#"{"package":"p"}"#).is_err());
    let ok = invoke_mcp(&handles, MCP_TOOL, br#"{"package":"p","trust_root":"t","replay":true,"fail_fast":true}"#);
    assert_eq!(s(&parse(&ok.unwrap()).unwrap(), "replay.status"), "NOT_REPLAYABLE");
}
