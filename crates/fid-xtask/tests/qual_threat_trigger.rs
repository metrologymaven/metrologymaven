//! Acceptance criteria of spec node QUAL.THREAT.TRIGGER. The fixtures and what the check prints for
//! them are written by `fixtures/qual/threat/trigger/make_fixtures.py`, not by this crate.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::CValue;
use fid_xtask::qual::threat::trigger::{
    body, calls, linked, parse_apis, parse_listeners, product_crate, visible, APIS_FILE, BOUNDARIES_FILE,
    LISTENERS_FILE,
};
use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn fixture(name: &str) -> PathBuf {
    root().join("fixtures/qual/threat/trigger").join(name)
}

const FILES: [(&str, &str); 6] = [
    ("--base", "base-manifest.json"),
    ("--head", "head-manifest.json"),
    ("--changed", "changed.txt"),
    ("--event", "event.json"),
    ("--issues", "issues.json"),
    ("--root", "tree"),
];

/// The check of a case, with `swap` in place of the file of that option.
fn trigger(case: &str, swap: Option<(&str, &Path)>) -> (i32, String) {
    let mut run = Command::new(env!("CARGO_BIN_EXE_fid-xtask"));
    run.args(["qual", "threat", "trigger"]);
    for (option, file) in FILES {
        let path = match swap {
            Some((o, p)) if o == option => p.to_path_buf(),
            _ => fixture(case).join(file),
        };
        run.arg(option).arg(path);
    }
    let out = run.output().unwrap();
    (out.status.code().unwrap(), String::from_utf8(out.stdout).unwrap())
}

/// AC-1 to AC-5, and what else the fixtures have: an issue with another label, commands that change
/// their class, and a change to the lists.
#[test]
fn every_case_prints_what_it_should() {
    let mut cases = 0;
    for entry in
        std::fs::read_dir(fixture("")).unwrap().map(Result::unwrap).filter(|e| e.path().join("expected.json").is_file())
    {
        let name = entry.file_name().into_string().unwrap();
        let expected = fid_canon::parse(&std::fs::read(entry.path().join("expected.json")).unwrap()).unwrap();
        let CValue::Obj(expected) = expected else { panic!("{name}") };
        let (CValue::Num(exit), CValue::Str(printed)) = (&expected["exit"], &expected["printed"]) else {
            panic!("{name}")
        };
        let (code, out) = trigger(&name, None);
        assert_eq!((f64::from(code), &out), (*exit, printed), "{name}");
        cases += 1;
    }
    assert_eq!(cases, 10);
}

#[test]
fn an_input_that_cannot_be_read_is_exit_2() {
    let wrong = fixture("w2-only/expected.json");
    for (option, _) in FILES {
        for path in [Path::new("no-such-file"), &wrong] {
            if (option, path) == ("--changed", wrong.as_path()) {
                continue; // one line of text is a path as well
            }
            let (code, out) = trigger("w2-only", Some((option, path)));
            assert!(code == 2 && out.starts_with("TRIGGER-PARSE: "), "{option} {}: {out}", path.display());
        }
    }
    // A manifest of no command would hide every command.
    let none = Path::new(env!("CARGO_TARGET_TMPDIR")).join("trigger-no-command.json");
    let digest = format!("sha256:{}", "ab".repeat(32));
    let text = format!(r#"{{"commands":[],"format":1,"quantity_catalogue_digest":"{digest}"}}"#);
    std::fs::write(&none, text).unwrap();
    for option in ["--base", "--head"] {
        let (code, out) = trigger("w2-only", Some((option, &none)));
        assert!(code == 2 && out.contains("has no command"), "{option}: {out}");
    }
    let usage = |args: &[&str]| {
        let run = Command::new(env!("CARGO_BIN_EXE_fid-xtask")).args(["qual", "threat", "trigger"]).args(args).output();
        run.unwrap().status.code().unwrap()
    };
    assert_eq!(usage(&[]), 2);
    assert_eq!(usage(&["--base"]), 2);
    assert_eq!(usage(&["--other", "x"]), 2);
}

#[test]
fn only_issues_of_this_repository_are_linked() {
    let here = "https://github.com/metrologymaven/metrologymaven/issues/";
    let numbers = |text: &str| linked(text).into_iter().collect::<Vec<_>>();
    assert_eq!(numbers(&format!("Fixes #12, see ({here}7) and #12; also #3.")), [3, 7, 12]);
    assert_eq!(numbers("#5"), [5]);
    for other in [
        "other/repo#5",
        "docs/#5",
        "repo-#5",
        "a#5",
        "repo.#5",
        "a_#5",
        "&#5;",
        "# 5",
        "#x",
        "#",
        "",
        "#99999999999999999999999",
    ] {
        assert_eq!(numbers(other), [0; 0], "{other}");
    }
    assert_eq!(numbers("https://github.com/other/repo/issues/5"), [0; 0]);
    assert_eq!(numbers("é#5 ü #6"), [6]);
}

#[test]
fn a_number_that_nobody_sees_is_no_link() {
    let numbers = |text: &str| linked(&visible(text)).into_iter().collect::<Vec<_>>();
    for hidden in [
        "<!-- #5 -->",
        "a <!-- b\n#5\n--> c",
        "<!-- #5",
        "#<!-- -->5",
        "`#5`",
        "```\n#5\n```",
        "~~~ text\n#5\n```\n#5\n~~~",
        "````\n```\n#5\n````",
        "```\n#5",
        "> #5",
        "  > #5",
    ] {
        assert_eq!(numbers(hidden), [0; 0], "{hidden}");
    }
    assert_eq!(numbers("`a` #1 `b`\n```\n#5\n```\n#2 <!-- #5 --> #3\n> #5\n- #4"), [1, 2, 3, 4]);
}

#[test]
fn the_text_comes_from_the_event() {
    let of = |s: &str| body(s.as_bytes());
    assert_eq!(of(r##"{"pull_request":{"body":"see #1"}}"##).unwrap(), "see #1");
    assert_eq!(of(r#"{"pull_request":{"body":null}}"#).unwrap(), "");
    // An event of GitHub has objects in objects, and more than the text.
    let deep = format!("{}1{}", "{\"a\": [".repeat(10), "]}".repeat(10));
    assert_eq!(of(&format!("{{\r\n  \"b\": {deep},\r\n  \"pull_request\": {{\"body\": \"x\"}}\r\n}}")).unwrap(), "x");
    for wrong in
        ["", "[]", "{}", r#"{"pull_request":{}}"#, r#"{"pull_request":{"body":1}}"#, r#"{"issue":{"body":""}}"#]
    {
        assert!(of(wrong).is_err(), "{wrong}");
    }
}

#[test]
fn product_files_are_told_from_tests() {
    assert_eq!(product_crate("crates/fid-a/src/lib.rs"), Some("fid-a"));
    assert_eq!(product_crate("crates/fid-a/build.rs"), Some("fid-a"));
    assert_eq!(product_crate("apps/desk/src/main.rs"), Some("desk"));
    assert_eq!(product_crate("vendor/fid-b/src/lib.rs"), Some("fid-b"));
    for other in [
        "crates/fid-a/tests/t.rs",
        "crates/fid-a/benches/b.rs",
        "crates/fid-a/examples/e.rs",
        "crates/fid-a/src/a.txt",
        "fixtures/crates/a/src/lib.rs",
        "crates/lib.rs",
    ] {
        assert_eq!(product_crate(other), None, "{other}");
    }
}

#[test]
fn the_lists_have_their_form() {
    let listeners = |s: &str| parse_listeners(format!("schema = \"qual-listeners/1\"\n{s}").as_bytes());
    assert!(listeners("").unwrap().is_empty());
    assert_eq!(listeners("[[listener]]\ncrate = \"a\"\nwhy = \"b\"").unwrap().len(), 1);
    for wrong in [
        "[[listener]]\ncrate = \"a\"",
        "[[listener]]\nwhy = \"b\"",
        "[[listener]]\ncrate = \"\"\nwhy = \"b\"",
        "[[listener]]\ncrate = \"a\"\nwhy = \" \"",
        "listener = 1",
        "listener = [1]",
        "x =",
    ] {
        assert!(listeners(wrong).is_err(), "{wrong}");
    }
    assert!(parse_listeners(b"").is_err());
    assert_eq!(parse_apis(b"# a\n\n  B::c \n").unwrap(), ["B::c"]);
    assert!(parse_apis(b"# a\n").is_err());
}

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().map(Result::unwrap) {
        if entry.file_type().unwrap().is_dir() {
            sources(&entry.path(), out);
        } else {
            out.push(entry.path());
        }
    }
}

/// The check finds what is new only if what is there is in the list.
#[test]
fn every_listener_of_the_repository_is_listed() {
    let read = |name: &str| std::fs::read(root().join(name)).unwrap();
    let (listed, apis) = (parse_listeners(&read(LISTENERS_FILE)).unwrap(), parse_apis(&read(APIS_FILE)).unwrap());
    let (mut files, mut found) = (Vec::new(), std::collections::BTreeSet::new());
    for dir in ["crates", "vendor"] {
        sources(&root().join(dir), &mut files);
    }
    for file in files {
        let path = file.strip_prefix(root()).unwrap().to_str().unwrap().replace('\\', "/");
        let Some(name) = product_crate(&path) else { continue };
        if !calls(&std::fs::read_to_string(&file).unwrap(), &apis).is_empty() {
            found.insert(name.to_string());
        }
    }
    assert_eq!(found, listed);

    let boundaries: toml::Table = String::from_utf8(read(BOUNDARIES_FILE)).unwrap().parse().unwrap();
    assert_eq!(boundaries["schema"].as_str(), Some("qual-boundaries/1"));
    let mut ids = std::collections::BTreeSet::new();
    for b in boundaries["boundary"].as_array().unwrap() {
        let [id, from, to] = ["id", "from", "to"].map(|k| b[k].as_str().unwrap().trim());
        assert!(!from.is_empty() && !to.is_empty() && !id.is_empty() && ids.insert(id), "{b:?}");
    }
}
