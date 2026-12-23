//! `cargo xtask lint-gate` (spec node ECO.CI.LINT, AC-1 to AC-7) and the gate on this repository.
//!
//! What needs clippy or the formatter is checked only where that is installed, and the test says so
//! otherwise. CI has clippy on Linux.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_xtask::fmt::{unformatted, DEFAULT_MAX_BATCH_BYTES};
use fid_xtask::lint_gate::scan::scan;
use fid_xtask::lint_gate::{crate_of, read_exceptions, render, run, Code, Options, Report, DENIED};
use fid_xtask::parse_layer_map;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Whether `cargo <tool>` is installed: `clippy` or `fmt`.
fn has(tool: &str) -> bool {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    Command::new(cargo).args([tool, "--version"]).output().is_ok_and(|o| o.status.success())
}

fn gate(fixture: &str, scan_only: bool) -> Report {
    let target = Path::new(env!("CARGO_TARGET_TMPDIR")).join("lint-gate").join(fixture);
    let workspace = repo().join("fixtures/lint").join(fixture);
    run(&Options { workspace, scan_only, target_dir: Some(target) }).unwrap()
}

/// The findings as printed, without those about a tool that this machine does not have.
fn found(fixture: &str) -> Vec<String> {
    let r = gate(fixture, false);
    let missing = ["clippy", "fmt"].iter().filter(|t| !has(t)).count();
    if missing > 0 {
        eprintln!("{fixture}: {missing} tool(s) not installed, their findings are not checked");
    }
    // A tool that is missing is a finding itself, and so is one that stops without a reason.
    assert_eq!(r.findings.iter().filter(|f| f.code == Code::Tool).count(), missing, "{:?}", r.findings);
    r.findings.iter().filter(|f| f.code != Code::Tool).map(|f| f.to_string()).collect()
}

#[test]
fn clean_and_test_only_workspaces_pass() {
    assert_eq!(found("clean"), Vec::<String>::new()); // AC-1
    assert_eq!(found("test-only"), Vec::<String>::new()); // AC-3
    assert_eq!(gate("clean", true).crates, 2);
    // tests/next.rs is not read. src/more.rs and src/more/deep.rs are, and then left out.
    let r = gate("test-only", true);
    assert!(r.files == 3 && r.findings.is_empty(), "{r:?}");
}

#[test]
fn unwrap_in_shipped_code_is_named_with_file_and_line() {
    // AC-2. Only clippy sees a method call for what it is.
    let found = found("unwrap");
    if has("clippy") {
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].starts_with("lint-a/src/lib.rs:3: LINT-DENIED clippy::unwrap_used: "), "{found:?}");
    }
}

#[test]
fn a_local_allow_is_a_finding() {
    // AC-4
    assert_eq!(
        found("local-allow"),
        ["lint-a/src/lib.rs:1: LINT-LOCAL-ALLOW clippy::panic: `allow` on clippy::panic in shipped code"]
    );
}

#[test]
fn a_kernel_crate_may_not_be_excepted() {
    // AC-5
    assert_eq!(
        found("kernel-exception"),
        ["lint-exceptions.toml: LINT-KERNEL-EXCEPTION: entry 1 (lint-a): the crate is in the layer `kernel`, \
          where no exception is allowed"]
    );
}

#[test]
fn an_exception_is_printed_as_a_notice() {
    // AC-6
    assert_eq!(found("excepted"), Vec::<String>::new());
    let r = gate("excepted", true);
    assert_eq!(
        render(&r, true),
        "notice: lint-a/src/lib.rs:4: LINT-DENIED unsafe_code: `unsafe` in shipped code \
         (allowed: fixture: a call of an unsafe function)\n\
         notice: --scan-only: the formatter and clippy did not run\n\
         lint-gate: ok (1 crates, 1 files of shipped code)\n"
    );
}

/// An exception is for the crate and the lint that it names, and for no other.
#[test]
fn an_exception_is_no_wider_than_it_says() {
    assert_eq!(
        found("excepted-other"),
        [
            "lint-a/src/lib.rs:9: LINT-DENIED clippy::todo: `todo!` in shipped code",
            "lint-b/src/lib.rs:4: LINT-DENIED unsafe_code: `unsafe` in shipped code"
        ]
    );
    assert_eq!(gate("excepted-other", true).notices.len(), 1);
}

/// An exception helps against what clippy finds too, and one that helps against nothing is said.
#[test]
fn an_exception_for_clippy_and_an_unused_one() {
    assert_eq!(found("excepted-unwrap"), Vec::<String>::new());
    let unused = vec![("lint-a".to_string(), "clippy::unwrap_used".to_string())];
    let r = gate("excepted-unwrap", false);
    let expected = if has("clippy") { (1, vec![]) } else { (0, unused) };
    assert_eq!((r.notices.len(), r.unused), expected);
    // The scan cannot tell, so it does not say so.
    assert_eq!(gate("excepted-unwrap", true).unused, []);
    let r = Report { unused: vec![("a".into(), "unsafe_code".into())], ..Report::default() };
    let line = "notice: lint-exceptions.toml: the exception for a and unsafe_code excuses nothing\n";
    assert!(render(&r, false).starts_with(line), "{}", render(&r, false));
}

/// A file that the library has for its tests and the program ships is shipped.
#[test]
fn a_file_that_one_target_ships_is_checked() {
    let found: Vec<String> = gate("shared-file", true).findings.iter().map(|f| f.to_string()).collect();
    assert_eq!(
        found,
        [
            "lint-a/src/linked.rs:2: LINT-DENIED clippy::todo: `todo!` in shipped code",
            "lint-a/src/main.rs:7: LINT-UNSCANNED: a module behind `#[path]`: the scan does not follow it",
            "lint-a/src/util.rs:2: LINT-DENIED clippy::panic: `panic!` in shipped code"
        ]
    );
}

/// A build script can take a module from another member. Its file is checked there, once, and a file that no member has
/// is still a finding.
#[test]
fn a_module_of_another_member_is_checked_there() {
    let found: Vec<String> = gate("shared-between", true).findings.iter().map(|f| f.to_string()).collect();
    assert_eq!(
        found,
        [
            "lint-a/build.rs:4: LINT-UNSCANNED: a module behind `#[path]`: the scan does not follow it",
            "lint-b/build/part.rs:2: LINT-DENIED clippy::todo: `todo!` in shipped code"
        ]
    );
}

#[test]
fn a_manifest_may_not_allow_a_denied_lint() {
    let found: Vec<String> = gate("manifest-allow", true).findings.iter().map(|f| f.to_string()).collect();
    assert_eq!(
        found,
        [
            "Cargo.toml: LINT-LOCAL-ALLOW clippy::panic: `clippy::panic = \"allow\"` in a manifest",
            "lint-a/Cargo.toml: LINT-LOCAL-ALLOW clippy::unwrap_used: \
             `clippy::result_unwrap_used = \"allow\"` in a manifest",
            "lint-a/Cargo.toml: LINT-NOT-DENIED unsafe_code: \
             the workspace denies it; set `[lints] workspace = true`, or deny it here",
        ]
    );
}

/// AC-12: what the workspace denies, each member has to inherit or to deny itself.
#[test]
fn a_member_may_not_leave_the_lints_of_the_workspace_out() {
    let report = gate("not-inherited", true);
    let found: Vec<String> = report
        .findings
        .iter()
        .map(|f| {
            assert!(f.text.starts_with("the workspace denies it"), "{f}");
            format!("{} {} {}", f.file.display(), f.code.as_str(), f.lint).replace('\\', "/")
        })
        .collect();
    assert_eq!(
        found,
        [
            // No table at all, and an exception for `unwrap_used`.
            "lint-none/Cargo.toml LINT-NOT-DENIED clippy::expect_used",
            "lint-none/Cargo.toml LINT-NOT-DENIED unsafe_code",
            // One of the lints denied, one only a warning.
            "lint-some/Cargo.toml LINT-NOT-DENIED clippy::expect_used",
            "lint-some/Cargo.toml LINT-NOT-DENIED unsafe_code",
            // `warnings = "deny"` switches no lint on.
            "lint-warnings/Cargo.toml LINT-NOT-DENIED clippy::expect_used",
            "lint-warnings/Cargo.toml LINT-NOT-DENIED clippy::unwrap_used",
            "lint-warnings/Cargo.toml LINT-NOT-DENIED unsafe_code",
        ]
    );
    let [(excepted, reason)] = report.notices.as_slice() else { panic!("{:?}", report.notices) };
    assert_eq!((excepted.code, excepted.lint.as_str()), (Code::NotDenied, "clippy::unwrap_used"));
    assert_eq!(reason, "fixture: this crate may leave it out");
}

#[test]
fn a_file_belongs_to_the_innermost_member() {
    let dirs = [(PathBuf::from("a"), "a"), (PathBuf::from("a/fuzz"), "fuzz"), (PathBuf::from("ab"), "ab")];
    let of = |file: &str| crate_of(&dirs, Path::new(file));
    assert_eq!((of("a/src/lib.rs"), of("a/fuzz/src/lib.rs")), (Some("a"), Some("fuzz")));
    assert_eq!((of("ab/x.rs"), of("Cargo.toml")), (Some("ab"), None));
}

#[test]
fn an_unformatted_file_is_named() {
    // AC-7
    let found = found("unformatted");
    if has("fmt") {
        assert_eq!(found, ["lint-a/src/lib.rs: LINT-FMT: not formatted; run `cargo xtask fmt`"]);
    }
    assert_eq!(gate("unformatted", true).findings, []);
}

/// A file that the formatter cannot read is an error, not a file without fault.
#[test]
fn the_formatter_refuses_a_broken_file() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("lint-gate-broken");
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("Cargo.toml"), "[package]\nname = \"broken\"\nversion = \"0.0.0\"\n[workspace]\n").unwrap();
    let check = |text: &str| {
        std::fs::write(dir.join("src/lib.rs"), text).unwrap();
        unformatted(&dir, DEFAULT_MAX_BATCH_BYTES)
    };
    if has("fmt") {
        assert_eq!(check("fn f() {}\n"), Ok(Vec::new()));
        assert!(check("fn f( {\n").is_err());
        // The fault is named also when another file is only not formatted.
        std::fs::write(dir.join("src/main.rs"), "fn  main() {}\n").unwrap();
        let e = check("fn f( {\n");
        std::fs::remove_file(dir.join("src/main.rs")).unwrap();
        assert!(e.as_ref().is_err_and(|e| e.starts_with("error")), "{e:?}");
    }
}

#[test]
fn the_command_exits_with_0_1_or_2() {
    let xtask = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_fid-xtask")).current_dir(repo()).args(args).output().unwrap();
        (out.status.code(), String::from_utf8(out.stdout).unwrap())
    };
    let gate = |dir: &str| xtask(&["lint-gate", "--workspace", dir, "--scan-only"]);
    assert_eq!(gate("fixtures/lint/clean").0, Some(0));
    let (code, out) = gate("fixtures/lint/local-allow");
    assert_eq!(code, Some(1));
    assert!(out.ends_with("lint-gate: 1 finding(s) (1 crates, 1 files of shipped code)\n"), "{out}");
    assert_eq!(gate("fixtures/lint/none").0, Some(2));
    assert_eq!(xtask(&["lint-gate", "--workspace"]).0, Some(2));
    assert_eq!(xtask(&["lint-gate", "--scan"]).0, Some(2));
}

/// The shipped code of this repository triggers no denied macro, holds no `unsafe` and lowers no
/// denied lint, but for the named exceptions. Format and clippy are jobs of their own in CI.
#[test]
fn this_repository_passes_the_scan() {
    let r = run(&Options { workspace: repo(), scan_only: true, target_dir: None }).unwrap();
    assert!(r.crates > 50 && r.files > 1000, "too few files: {} crates, {} files", r.crates, r.files);
    assert!(r.findings.is_empty(), "{}", render(&r, true));
    for (f, _) in &r.notices {
        assert_eq!(f.lint, "unsafe_code", "{f}");
        assert!(f.file.starts_with("crates/fid-ctrl-acl"), "{f}");
    }
}

/// The findings of one source as `line lint`, with a star for a lowered lint.
fn lints(text: &str) -> Vec<String> {
    let s = scan(Path::new("a/src/lib.rs"), text);
    s.findings
        .iter()
        .map(|f| match f.code {
            Code::Denied => format!("{} {}", f.line, f.lint),
            Code::LocalAllow => format!("{} *{}", f.line, f.lint),
            c => format!("{} {}", f.line, c.as_str()),
        })
        .collect()
}

#[test]
fn the_scan_finds_every_form() {
    let cases: &[(&str, &[&str])] = &[
        ("fn f() { panic!() }", &["1 clippy::panic"]),
        ("fn f() {\n    core::unreachable!(\"x\")\n}", &["2 clippy::unreachable"]),
        ("fn f() { todo! {} }\nfn g() { unimplemented![] }", &["1 clippy::todo", "2 clippy::unimplemented"]),
        ("macro_rules! m { () => { panic!() } }", &["1 clippy::panic"]),
        ("unsafe fn f() {}\nfn g() { unsafe { f() } }", &["1 unsafe_code", "2 unsafe_code"]),
        ("#[allow(clippy::unwrap_used)]\nfn f() {}", &["1 *clippy::unwrap_used"]),
        ("#![expect(clippy::todo, reason = \"x\")]", &["1 *clippy::todo"]),
        ("#[\n  warn(dead_code,\n clippy::expect_used)]\nfn f() {}", &["1 *clippy::expect_used"]),
        ("#[allow(r#unsafe_code)]\nfn f() {}", &["1 *unsafe_code"]),
        ("#[cfg_attr(windows, allow(clippy::panic))]\nfn f() {}", &["1 *clippy::panic"]),
        ("#[cfg_attr(not(test), allow(clippy::panic))]\nfn f() {}", &["1 *clippy::panic"]),
        ("fn f() { let x = { #[allow(clippy::panic)] 1 }; }", &["1 *clippy::panic"]),
        ("macro_rules! m { ($a:ident) => { #[$a(clippy::panic)] fn f() {} } }", &["1 *clippy::panic"]),
        ("m!(allow, clippy::panic);", &["1 *clippy::panic"]),
        ("m!(allow, unsafe_code);", &["1 *unsafe_code"]),
        // The former names, which clippy still takes.
        ("#[allow(clippy::result_unwrap_used)]\nfn f() {}", &["1 *clippy::unwrap_used"]),
        ("#[allow(clippy::option_expect_used)]\nfn f() {}", &["1 *clippy::expect_used"]),
        // Each attribute of a `cfg_attr` for itself, and only its condition decides.
        ("#[cfg_attr(windows, test, allow(clippy::panic))]\nfn f() {}", &["1 *clippy::panic"]),
        ("#[cfg_attr(windows, deny(clippy::todo), allow(clippy::panic))]\nfn f() {}", &["1 *clippy::panic"]),
        ("#[cfg_attr(windows, cfg_attr(unix, allow(clippy::panic)))]\nfn f() {}", &["1 *clippy::panic"]),
        // The attribute of the file stays when the next one is of a test.
        ("#![allow(clippy::panic)]\n#[cfg(test)]\nmod t {}", &["1 *clippy::panic"]),
        // Another name for a macro.
        ("use core::panic as boom;", &["1 clippy::panic"]),
        ("pub use std::{fmt, todo as later};", &["1 clippy::todo"]),
        // What `unsafe_code` is about besides the word.
        ("#[no_mangle]\npub fn f() {}", &["1 unsafe_code"]),
        ("#[unsafe(no_mangle)]\npub fn f() {}", &["1 unsafe_code"]),
        ("#[cfg_attr(windows, export_name = \"x\")]\npub fn f() {}", &["1 unsafe_code"]),
        ("#[link_section = \".x\"]\nstatic A: u8 = 1;", &["1 unsafe_code"]),
        ("core::arch::global_asm!(\"nop\");", &["1 unsafe_code"]),
        // Code in a file that the scan does not know.
        ("include!(\"x.in\");", &["1 LINT-UNSCANNED"]),
        ("#[path = r\"x.rs\"]\npub(crate) mod a;", &["2 LINT-UNSCANNED"]),
        ("#[path = \"b\\\\x.rs\"]\nmod a;", &["2 LINT-UNSCANNED"]),
        ("mod b { #[path = \"x.rs\"] mod a; }", &["1 LINT-UNSCANNED"]),
        ("#[path = \"x\"]\nmod a { mod b; }", &["2 LINT-UNSCANNED"]),
        // An inner attribute in a macro call may belong to one item of several.
        ("keep! { #![cfg(test)] fn f() { panic!() } }", &["1 clippy::panic"]),
        ("fn a() {}\nkeep! { #![cfg(test)] } fn f() { panic!() }", &["2 clippy::panic"]),
        ("fn f() { \"open }", &["1 LINT-TOOL"]),
        // Only `test` itself is a test.
        ("#[cfg(any(test, feature = \"x\"))]\nfn f() { panic!() }", &["2 clippy::panic"]),
        ("#[cfg(not(test))]\nfn f() { panic!() }", &["2 clippy::panic"]),
        ("#[cfg(all(windows, debug_assertions))]\nfn f() { panic!() }", &["2 clippy::panic"]),
        ("#[cfg(feature = \"test\")]\nfn f() { panic!() }", &["2 clippy::panic"]),
        // What follows a test item is checked again.
        ("#[cfg(test)]\nuse a::{b, c};\nfn f() { panic!() }", &["3 clippy::panic"]),
        ("#[cfg(test)]\nconst A: S = S { a: 1 };\nfn f() { panic!() }", &["3 clippy::panic"]),
        ("#[cfg(test)]\nconst fn a() {}\nfn f() { panic!() }", &["3 clippy::panic"]),
        ("#[cfg(test)]\npub(crate) struct A(u8);\nfn f() { panic!() }", &["3 clippy::panic"]),
        ("#[cfg(test)]\nextern \"C\" fn a() {}\nfn f() { panic!() }", &["3 clippy::panic"]),
        ("#[cfg(test)]\nextern crate a;\nfn f() { panic!() }", &["3 clippy::panic"]),
        ("#[cfg(test)]\nunion A { a: u8 }\nfn f() { panic!() }", &["3 clippy::panic"]),
        ("#[cfg(test)]\nmacro_rules! a { () => {} }\nfn f() { panic!() }", &["3 clippy::panic"]),
        ("fn f() -> S { S { #[cfg(test)] union: 1, default: { panic!() } } }", &["1 clippy::panic"]),
        ("fn f() -> S { S { #[cfg(test)] default: 1, b: { panic!() } } }", &["1 clippy::panic"]),
        ("fn f() -> S { S { #[cfg(test)] r#type: 1, b: { panic!() } } }", &["1 clippy::panic"]),
        ("fn f() { match x { #[cfg(test)] 1 => a(), _ => panic!() } }", &["1 clippy::panic"]),
        ("fn f() { #[cfg(test)] a(); panic!() }", &["1 clippy::panic"]),
        ("fn f() { #[cfg(test)] { a() } panic!() }", &["1 clippy::panic"]),
        ("fn f() { #[cfg(test)] unsafe { a() } panic!() }", &["1 clippy::panic"]),
        ("mod a { #![cfg(test)] fn f() { panic!() } }\nfn g() { panic!() }", &["2 clippy::panic"]),
    ];
    for (text, want) in cases {
        assert_eq!(lints(text), *want, "{text}");
    }
    let group = lints("#![allow(clippy::restriction)]");
    let all: Vec<String> = DENIED.iter().filter(|l| l.contains("::")).map(|l| format!("1 *{l}")).collect();
    assert_eq!(group, all);
    for text in ["#![allow(warnings)]", "m!(allow, warnings);"] {
        assert_eq!(lints(text), DENIED.map(|l| format!("1 *{l}")), "{text}");
    }
}

#[test]
fn the_scan_leaves_test_code_and_other_words_alone() {
    for text in [
        "// panic!() unsafe\n/* #![allow(clippy::panic)] */\n/// unsafe\nfn f() { let _ = \"todo!()\"; }",
        "#![forbid(unsafe_code)]\n#![deny(clippy::panic)]",
        "fn panic() {}\nfn f() { panic(); a.unreachable(); std::panic::catch_unwind(panic) }",
        "fn f() { if todo != 1 {} }",
        "fn r#unsafe() { let warnings = allow(todo as u8); }",
        "use std::panic;\nuse std::panic::catch_unwind as c;\nfn f() { let x = todo as u8; }",
        "fn f() -> impl Sized + use<'_> { todo as u8 }",
        "#![deny(warnings)]\n#[cfg_attr(windows, deny(clippy::panic), allow(dead_code))]\nfn f() {}",
        "fn f() { m!(warnings); n!(allow, dead_code); }",
        "//! Tests.\n#![cfg(test)]\nfn f() { panic!() }",
        "#[allow(dead_code)]\nfn f() {}",
        "#[should_panic]\nfn f() {}",
        "#[expect(dead_code, reason = \"clippy::panic\")]\nfn f() {}",
        "#[cfg(test)]\nmod t { fn f() { panic!() } unsafe fn g() {} }",
        "#[cfg(test)]\n#[allow(clippy::panic)]\nmod t {}",
        "#[allow(clippy::panic)]\n#[cfg(test)]\nmod t { fn f() { panic!() } }",
        "#[cfg(all(test, windows))]\nmod t { fn f() { panic!() } }",
        "#[test]\nfn f() { panic!() }",
        "#![cfg(test)]\nfn f() { panic!() }",
        "#[cfg_attr(test, allow(clippy::panic))]\nfn f() {}",
        "#[cfg(test)]\nconst A: S = S { a: 1 }.b(|| panic!());",
        "#[cfg(test)]\npub(crate) const fn a() { panic!() }",
        "#[cfg(test)]\nimpl A { fn f() { panic!() } }",
        "fn f() { #[cfg(test)] let a = { 1 } + panic!(); }",
    ] {
        assert_eq!(lints(text), Vec::<String>::new(), "{text}");
    }
}

#[test]
fn files_of_test_modules_are_found() {
    let of = |file: &str, text: &str| scan(Path::new(file), text).test_modules;
    let p = |s: &str| vec![PathBuf::from(s)];
    let decl = "#[cfg(test)]\nmod tests;\nmod shipped;";
    assert_eq!(of("a/src/lib.rs", decl), p("a/src/tests"));
    assert_eq!(of("a/src/b/mod.rs", decl), p("a/src/b/tests"));
    assert_eq!(of("a/src/b.rs", decl), p("a/src/b/tests"));
    assert_eq!(of("a/src/b.rs", "mod c { #[cfg(test)] pub(crate) mod tests; }"), p("a/src/b/c/tests"));
    assert_eq!(of("a/build.rs", decl), p("a/tests"));
    assert_eq!(scan(Path::new("a/src/lib.rs"), decl).shipped_modules, p("a/src/shipped"));
    let linked = scan(Path::new("a/src/b/c.rs"), "#[path = \"../x.rs\"]\n#[allow(dead_code)]\npub(crate) mod d;");
    assert_eq!((linked.linked, linked.findings.len()), (vec![(PathBuf::from("a/src/b/../x.rs"), 3)], 0));
    assert_eq!(of("a/src/lib.rs", "fn f() { #[cfg(test)] mod tests; }"), Vec::<PathBuf>::new());
    assert_eq!(of("a/src/lib.rs", "#[path = \"x.rs\"]\n#[cfg(test)]\nmod tests;"), Vec::<PathBuf>::new());
    assert_eq!(of("a/src/lib.rs", "#[cfg(test)]\n#[path = \"x.rs\"]\nmod tests;"), Vec::<PathBuf>::new());
    // The path of a test module is not that of the next module.
    for next in ["mod a;", "#[allow(dead_code)]\nmod a;", "pub mod a;"] {
        let both = scan(Path::new("a/src/lib.rs"), &format!("#[path = \"x.rs\"]\n#[cfg(test)]\nmod tests;\n{next}"));
        assert_eq!((both.shipped_modules, both.linked), (p("a/src/a"), vec![]), "{next}");
    }
}

#[test]
fn the_exception_list_is_checked() {
    let map = parse_layer_map(
        "order = [\"num\", \"kernel\", \"tool\"]\n[crates]\n\"n\" = \"num\"\n\"k\" = \"kernel\"\n\"t\" = \"tool\"\n\"gone\" = \"tool\"\n",
    )
    .unwrap();
    let members: BTreeSet<&str> = ["n", "k", "t", "unmapped"].into();
    let good = |krate: &str, lint: &str| {
        format!("[[exception]]\ncrate = \"{krate}\"\nlint = \"{lint}\"\nreason = \"r\"\nowner = \"o\"\n")
    };
    let check = |text: &str| {
        let (list, findings) = read_exceptions(text, &map, &members);
        (list.len(), findings.iter().map(|f| f.to_string()).collect::<Vec<_>>())
    };
    assert_eq!(check(""), (0, vec![]));
    let two = format!("{}{}review_by = \"2028-02-29\"\n", good("t", "unsafe_code"), good("t", "clippy::panic"));
    assert_eq!(check(&two), (2, vec![]));
    for (text, want) in [
        (good("k", "clippy::panic"), "LINT-KERNEL-EXCEPTION: entry 1 (k): the crate is in the layer `kernel`"),
        (good("n", "clippy::panic"), "LINT-KERNEL-EXCEPTION: entry 1 (n): the crate is in the layer `num`"),
        (good("t", "panic"), "LINT-EXCEPTION-SCHEMA: entry 1 (t): `panic` is not one of the denied lints"),
        (good("gone", "clippy::panic"), "LINT-EXCEPTION-SCHEMA: entry 1 (gone): no crate"),
        (good("unmapped", "clippy::panic"), "LINT-EXCEPTION-SCHEMA: entry 1 (unmapped): no crate"),
        (good("t", "clippy::panic").replace("\"r\"", "\" \""), "entry 1 (t): `reason` is missing or empty"),
        (good("t", "clippy::panic").replace("owner = \"o\"\n", ""), "entry 1 (t): `owner` is missing or empty"),
        (good("t", "clippy::panic").replace("crate = \"t\"\n", ""), "entry 1: `crate` is missing or empty"),
        (good("t", "clippy::panic") + "until = 1\n", "entry 1 (t): unknown key `until`"),
        (good("t", "clippy::panic") + "review_by = \"2027-02-29\"\n", "entry 1 (t): `review_by` must be a day"),
        (good("t", "clippy::panic") + "review_by = 2027-02-28\n", "entry 1 (t): `review_by` must be a day"),
        ("a = 1\n".to_string(), "LINT-EXCEPTION-SCHEMA: unknown key `a`"),
        ("exception = 1\n".to_string(), "LINT-EXCEPTION-SCHEMA: `exception` must be written as [[exception]]"),
        ("[[exception]\n".to_string(), "LINT-EXCEPTION-SCHEMA: "),
    ] {
        let (n, findings) = check(&text);
        assert_eq!((n, findings.len()), (0, 1), "{text}{findings:?}");
        assert!(findings[0].starts_with("lint-exceptions.toml: ") && findings[0].contains(want), "{findings:?}");
    }
    let twice = check(&good("t", "clippy::panic").repeat(2));
    assert_eq!(twice.0, 1);
    assert!(twice.1[0].contains("entry 2 (t): a second entry for clippy::panic"), "{:?}", twice.1);
}
