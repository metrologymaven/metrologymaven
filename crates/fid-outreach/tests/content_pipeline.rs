//! Public content acceptance tests run the same binary used by authors and CI.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
};
use tempfile::tempdir;
const RULES: &str = "../../crates/fid-brand-lint/rules/claim-rules.toml";
const FIX: &str = "../../fixtures/outr";
fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}
fn dir() -> PathBuf {
    Path::new(FIX).canonicalize().unwrap()
}
fn file(name: &str) -> String {
    fs::read_to_string(dir().join(name)).unwrap().replace("\r\n", "\n")
}
fn run(cwd: &Path, args: &[&str], expected: i32) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_fid-outreach"))
        .current_dir(cwd)
        .args(args)
        .env("INHERITANCE_SENTINEL", "private")
        .output()
        .unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(expected), "{args:?} {stderr} {stdout}");
    if stdout.is_empty() {
        stderr.to_string()
    } else {
        stdout
    }
}
fn cli(args: &[&str], code: i32) -> String {
    run(&dir(), args, code)
}
fn fid() -> &'static str {
    static STUB: OnceLock<(tempfile::TempDir, PathBuf)> = OnceLock::new();
    s(&STUB
        .get_or_init(|| {
            let temp = tempdir().unwrap();
            let dest = temp.path().join(format!("fid{}", std::env::consts::EXE_SUFFIX));
            assert!(Command::new("rustc")
                .arg("--edition=2021")
                .arg(dir().join("repro/fid-stub.rs"))
                .arg("-o")
                .arg(&dest)
                .status()
                .unwrap()
                .success());
            (temp, dest)
        })
        .1)
}
#[test]
fn validate_manifests_and_claims() {
    let check = |name: &str, code| cli(&["content-check", "--root", name, "--rules", RULES, "--json"], code);
    assert_eq!(check("content/ok", 0), check("content/ok", 0));
    for (dir, code) in [
        ("missing-field", "missing_field"),
        ("no-journal", "journal_missing"),
        ("bad-digest", "journal_digest_mismatch"),
        ("lint-fail", "CL001"),
    ] {
        let out = check(&format!("content/{dir}"), 1);
        assert_eq!(out.matches("\"code\":").count(), 1, "{out}");
        assert!(out.contains(code), "{out}");
        if code == "missing_field" {
            assert!(out.contains("verified_release"))
        }
    }
    check("content/missing", 2);
    let temp = tempdir().unwrap();
    let source = temp.path().join("nested.md");
    for path in ["../x", "x/../../y", "/etc/config", "C:/bad", "sub\\bad"] {
        fs::write(&source, file("content/ok/tutorial.md").replace("journal.txt", path)).unwrap();
        assert!(check(s(temp.path()), 1).contains("path_escape"))
    }
    fs::write(&source, "# no manifest").unwrap();
    assert!(check(s(temp.path()), 1).contains("no_manifest"));
}
#[test]
fn replay_outcomes_timeout_and_normalisation() {
    let temp = tempdir().unwrap();
    let check = |name: &str, code| {
        cli(
            &[
                "content-replay",
                "--root",
                &format!("repro/{name}"),
                "--fid",
                fid(),
                "--examples",
                "repro/ex",
                "--release",
                "v0.3.0",
                "--out",
                s(temp.path()),
                "--timeout",
                "1",
                "--json",
            ],
            code,
        )
    };
    let result = check("ok", 0);
    assert_eq!(result.matches("IDENTICAL").count(), 2);
    assert_eq!(result, check("ok", 0));
    assert_eq!(result, fs::read_to_string(temp.path().join("repro-v0.3.0.json")).unwrap());
    assert!(temp.path().join("repro-v0.3.0.md").exists());
    for (name, code) in [("divergent", "DIVERGENT"), ("crash", "replay_failed"), ("sleep", "timeout")] {
        let report = check(name, 1);
        assert!(report.contains(code), "{report}")
    }
    assert_eq!(fid_outreach::normalise::normalise(&file("repro/normalise.txt")), file("repro/normalise.expected.txt"));
}
#[test]
fn preflight_entire_report_before_writing_anything() {
    let temp = tempdir().unwrap();
    let out = temp.path().join("published");
    for entry in fs::read_dir(dir().join("content/ok")).unwrap().flatten() {
        fs::copy(entry.path(), temp.path().join(entry.file_name())).unwrap();
    }
    let original = file("content/ok/tutorial.md").replace("\n", "\r\n");
    let source = temp.path().join("tutorial.md");
    fs::write(&source, &original).unwrap();
    let check = |report, code| {
        cli(
            &[
                "content-status",
                "--report",
                report,
                "--root",
                s(temp.path()),
                "--out",
                s(&out),
                "--update-manifests",
                "--json",
            ],
            code,
        )
    };
    assert!(check("repro/mark/unknown.json", 1).contains("file_outside_root"));
    assert!(!out.exists());
    assert_eq!(fs::read_to_string(&source).unwrap(), original);
    let journal = temp.path().join("journal.txt");
    fs::write(&journal, "modified after replay").unwrap();
    assert!(check("repro/mark/mixed.json", 1).contains("stale_report"));
    assert!(!out.exists());
    assert_eq!(fs::read_to_string(&source).unwrap(), original);
    fs::copy(dir().join("content/ok/journal.txt"), journal).unwrap();
    let data = check("repro/mark/mixed.json", 0);
    assert_eq!(data.matches("outdated").count(), 2);
    assert_eq!(data.matches("current").count(), 1);
    assert_eq!(data, check("repro/mark/mixed.json", 0));
    assert_eq!(fs::read_to_string(source).unwrap(), original.replace("v0.2.0", "v0.3.0"));
    assert_eq!(fs::read_to_string(temp.path().join("video.md")).unwrap(), file("content/ok/video.md"));
}
#[test]
fn tutorial_coverage_examples_and_isolation() {
    for (name, code) in [
        ("ok", ""),
        ("no-app-tut", "app_without_tutorial"),
        ("no-core", "core_walkthrough_missing"),
        ("mismatch", "output_mismatch"),
        ("timestamps", ""),
    ] {
        let root = dir().join("tut").join(name);
        let report = run(
            &root,
            &[
                "tut-check",
                "--root",
                "content",
                "--apps",
                "apps.toml",
                "--app-status",
                "apps-status.json",
                "--examples",
                "../../repro/ex",
                "--fid",
                fid(),
                "--run",
                "--json",
            ],
            i32::from(!code.is_empty()),
        );
        assert!(report.contains(code), "{report}");
        assert_eq!(file("repro/ex/demo/input.txt"), "original\n")
    }
    cli(&["tut-check", "--root", "tut/ok/content", "--apps", "missing", "--app-status", "tut/ok/apps-status.json"], 2);
}
#[test]
fn book_claims_coverage_and_live_capabilities() {
    let rules = dir().join(RULES);
    for (name, code) in [
        ("ok", ""),
        ("no-inspect", "app_without_chapter"),
        ("no-units", "concept_chapter_missing"),
        ("mismatch", "output_mismatch"),
        ("not-live", "not_live"),
        ("planned", ""),
        ("unlabelled", "planned_label_missing"),
        ("lint", "CL001"),
    ] {
        let root = dir().join("docs/book").join(name);
        let report = run(
            &root,
            &[
                "book-check",
                "--src",
                "book",
                "--apps",
                "../apps.toml",
                "--parity",
                "parity.json",
                "--rules",
                s(&rules),
                "--examples",
                "../../../repro/ex",
                "--fid",
                fid(),
                "--run",
                "--json",
            ],
            i32::from(!code.is_empty()),
        );
        assert!(report.contains(code), "{report}")
    }
}
#[test]
fn registered_guides_only_sorted_escaped_and_reproducible() {
    let temp = tempdir().unwrap();
    let refs = temp.path().join("ref");
    fs::create_dir(&refs).unwrap();
    let build = |name: &str, config: &str, code| {
        cli(
            &[
                "docs-build",
                "--src",
                "docs/slot/ok",
                "--ref",
                s(&refs),
                "--guides",
                &format!("docs/slot/{config}/guides.toml"),
                "--release",
                "v0.3.0",
                "--content-status",
                "docs/slot/ok/status.json",
                "--out",
                s(&temp.path().join(name)),
            ],
            code,
        )
    };
    assert!(build("bad", "kind-mismatch", 1).contains("Migrate"));
    assert!(build("bad", "missing", 1).contains("Missing"));
    assert!(!temp.path().join("bad").exists());
    build("first", "ok", 0);
    build("second", "ok", 0);
    let first = temp.path().join("first/v0.3.0");
    for page in [
        "guides/Alpha.html",
        "guides/Zeta.html",
        "guides/Migrate.html",
        "index.html",
        "repro-v0.3.0.html",
        "search-index.js",
    ] {
        let html = fs::read_to_string(first.join(page)).unwrap();
        assert_eq!(html, fs::read_to_string(temp.path().join("second/v0.3.0").join(page)).unwrap());
        assert!(!html.contains("Draft"));
        if page.ends_with(".html") {
            assert_eq!(html.contains("class=\"outdated\""), page == "guides/Alpha.html");
            if page == "guides/Alpha.html" {
                assert!(html.contains("Verify &lt;again&gt; &amp; review."));
                assert!(html.contains("../repro-v0.3.0.html"))
            }
        }
        if page == "index.html" {
            assert!(html.find("Alpha").unwrap() < html.find("Zeta").unwrap())
        }
    }
    assert!(!first.join("guides/Draft.html").exists())
}
#[test]
fn discussion_guard_and_private_routing() {
    let root = dir().join("gdtc/guard");
    for (name, code) in [
        ("quote_fail.md", "GS001"),
        ("quote_short.md", "GS001"),
        ("quote_pass.md", ""),
        ("long_field.toml", "GS002"),
        ("product.md", "GS003"),
        ("suppression.md", "suppression_not_allowed"),
    ] {
        let output = run(&root, &["gdt-text-lint", name, "--json"], i32::from(!code.is_empty()));
        assert!(output.contains(code), "{output}");
        if name == "suppression.md" {
            assert!(output.contains("GS003"))
        }
    }
    for name in ["template_no_box.md", "template_no_link.md"] {
        run(&root, &["gdt-template-check", name], 1);
    }
    cli(&["gdt-template-check", "../../community/gdt/discussion-template.md"], 0);
    let overdue = |name| {
        run(
            &root,
            &["gdt-overdue", "--status", "status.json", "--governance", name, "--as-of", "2027-01-12", "--json"],
            1,
        )
    };
    let report = overdue("governance.toml");
    assert_eq!(report, overdue("governance.toml"));
    assert!(report.contains("\"days\":2") && report.contains("\"days\":11") && !report.contains("R2"));
    assert!(overdue("extended_twice.toml").contains("escalated"));
    let temp = tempdir().unwrap();
    let reply = run(
        temp.path(),
        &["gdt-route", "--kind", "case", "--id", "C-0042", "--channel", "forum", "--date", "2027-01-12"],
        0,
    );
    assert_eq!(reply.replace("\r\n", "\n"), file("../../community/gdt/routing-reply.md"));
    assert_eq!(
        fs::read_to_string(temp.path().join("community/gdt/routing.csv")).unwrap(),
        "date,channel,id\n2027-01-12,forum,C-0042\n"
    )
}

#[test]
fn replay_to_verified_edition_uses_the_selected_binary_and_rejects_escaping_steps() {
    let scratch = tempdir().unwrap();
    let cwd = scratch.path();
    let stub = format!("demo-fid{}", std::env::consts::EXE_SUFFIX);
    fs::copy(fid(), cwd.join(&stub)).unwrap();
    let examples = dir().join("repro/ex");
    let src = cwd.join("src");
    fs::create_dir_all(src.join("guides")).unwrap();
    fs::create_dir(cwd.join("ref")).unwrap();
    for name in ["nav.toml", "index.md", "guides.toml", "guides/Alpha.md", "guides/Zeta.md", "guides/Migrate.md"] {
        fs::copy(dir().join("docs/slot/ok").join(name), src.join(name)).unwrap();
    }
    // A content collection can be separate from book and reference sources.
    let root = cwd.join("collection");
    fs::create_dir_all(root.join("guides")).unwrap();
    for name in ["Alpha", "Zeta", "Migrate"] {
        let f = format!("guides/{name}.md");
        let mut guide = fs::read_to_string(src.join(&f)).unwrap();
        if name == "Zeta" {
            guide = guide.replace("journal.txt", "divergent.txt")
        }
        fs::write(root.join(f), guide).unwrap();
    }
    for name in ["journal.txt", "divergent.txt"] {
        fs::copy(dir().join("content/ok/journal.txt"), root.join(name)).unwrap();
    }
    fs::copy(src.join("guides.toml"), root.join("guides.toml")).unwrap();
    fs::create_dir(cwd.join("book")).unwrap();
    for name in ["nav.toml", "index.md"] {
        fs::copy(src.join(name), cwd.join("book").join(name)).unwrap();
    }
    run(
        cwd,
        &[
            "content-replay",
            "--root",
            "collection",
            "--fid",
            &stub,
            "--release",
            "v0.3.0",
            "--out",
            "reports",
            "--examples",
            s(&examples),
        ],
        1,
    );
    run(
        cwd,
        &[
            "content-status",
            "--root",
            "collection",
            "--report",
            "reports/repro-v0.3.0.json",
            "--out",
            "reports",
            "--update-manifests",
        ],
        0,
    );
    run(
        &root,
        &[
            "docs-build",
            "--src",
            "../book",
            "--guides",
            "guides.toml",
            "--content-status",
            "../reports/content-status-v0.3.0.json",
            "--release",
            "v0.3.0",
            "--ref",
            "../ref",
            "--out",
            "../edition",
        ],
        0,
    );
    let read = |n: &str| fs::read_to_string(cwd.join(n)).unwrap();
    assert!(read("collection/guides/Alpha.md").contains("verified_release: v0.3.0"));
    assert!(read("collection/guides/Zeta.md").contains("verified_release: v0.2.0"));
    assert!(read("edition/v0.3.0/guides/Zeta.html").contains("DIVERGENT"));
    assert!(!read("edition/v0.3.0/guides/Alpha.html").contains("class=\"outdated\""));

    fs::create_dir(cwd.join("tut")).unwrap();
    fs::write(
        cwd.join("tut/report.md"),
        file("tut/ok/content/report.md").replace("fid demo", "fid demo --out=/outside"),
    )
    .unwrap();
    fs::write(cwd.join("tut/core.md"), file("tut/ok/content/core.md")).unwrap();
    let tut = dir().join("tut/ok");
    let report = run(
        cwd,
        &[
            "tut-check",
            "--root",
            "tut",
            "--apps",
            s(&tut.join("apps.toml")),
            "--app-status",
            s(&tut.join("apps-status.json")),
            "--fid",
            &stub,
            "--examples",
            s(&examples),
            "--run",
            "--json",
        ],
        1,
    );
    assert!(report.contains("step_failed"))
}
