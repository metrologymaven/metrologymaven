//! `cargo xtask page-run`, with a `fid` that is a shell script. The package smoke tests run the real page
//! with the real program.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_xtask::page_run::{check_answer, fill, matches, parse, settings_path, Step};
use std::collections::BTreeMap;

const A: &str = "01a29d28-4995-7d59-b08f-bb7b80472102";
const B: &str = "01a29d28-50c5-7955-be76-22d59ac54e32";

fn page() -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/cli/first-report.md");
    std::fs::read_to_string(path).unwrap().replace("\r\n", "\n")
}

#[test]
fn the_page_for_the_first_report_can_be_run() {
    let page = page();
    let steps = parse(&page).unwrap();
    let runs = steps.iter().filter(|s| matches!(s, Step::Run { .. })).count();
    assert!(runs >= 19, "{runs}");
    assert!(steps.iter().any(|s| matches!(s, Step::File { windows: Some(w), .. } if w.contains("crlf"))));
    for system in ["Windows", "Linux", "macOS"] {
        assert!(settings_path(&page, system).unwrap().ends_with("settings.json"), "{system}");
    }
    // An answer that is left out as a whole says nothing about the program.
    for s in steps {
        if let Step::Run { line, answer, .. } = s {
            assert!(answer.lines().all(|l| l.chars().filter(|c| c.is_alphanumeric()).count() > 2), "line {line}");
        }
    }
}

#[test]
fn a_page_that_cannot_be_followed_is_refused() {
    let ok = "```sh\nfid a\n```\n```text\nx\n```\n";
    assert_eq!(parse(ok).unwrap(), [Step::Run { line: 1, command: "fid a".into(), answer: "x\n".into() }]);
    let bad = [
        ("", "no command"),
        ("```sh\nfid a\n```\n", "no answer"),
        ("```sh\nfid a\nfid b\n```\n```text\nx\n```\n", "one command"),
        ("```sh\nfid a\n", "no end"),
        ("```\nfid a\n```\n", "no meaning"),
        ("```bash\nfid a\n```\n", "no meaning"),
        ("```text\nx\n```\n", "no meaning"),
        ("```json ../x.json\n{}\n```\n", "no meaning"),
        ("```sh\nexport A=b\n```\n", "powershell"),
        ("```sh\nexport A=b\n```\n```powershell\n$env:A = \"c\"\n```\n", "powershell"),
        ("On Windows, write `a` in place of `b`.\n", "does not follow a file"),
        ("```csv x.csv\nc\n```\nOn Windows, write `a` in place of `b`.\n", "once"),
        ("```csv x.csv\nb\n```\nOn Windows, write `a`.\n", "not a change"),
    ];
    for (text, why) in bad {
        let e = parse(&if text.contains("fid a") { text.to_string() } else { format!("{text}{ok}") });
        let e = if text.is_empty() { parse(text) } else { e };
        assert!(e.as_ref().is_err_and(|e| e.contains(why)), "{text}: {e:?}");
    }
}

#[test]
fn an_answer_is_compared_with_names_and_gaps() {
    let mut ids = BTreeMap::new();
    let line = format!(r#"result: {{"digest":"x","element":"{A}","points":4}}"#);
    assert!(matches(r#"result: {…"element":"<top>","points":4}"#, &line, &mut ids));
    assert_eq!(ids["top"], A);
    // A known name has to be the same ID again; a failed comparison learns nothing.
    assert!(!matches("<top>", B, &mut ids));
    assert!(!matches("<new> x", B, &mut ids));
    assert_eq!(ids.len(), 1);
    for (pattern, line, want) in [
        ("a…c", "abc", true),
        ("a…c", "ac", true),
        ("a…c", "abd", false),
        ("a…b…c", "a1b2bc", true),
        ("abc", "abcd", false),
        ("fid …", "fid 1.0", true),
        ("fid …", "fix 1.0", false),
        ("<id>", "not-an-id", false),
        ("x … ü", "x é ü", true),
    ] {
        assert_eq!(matches(pattern, line, &mut ids), want, "{pattern} {line}");
    }
    assert_eq!(fill("fid x --id <top> < 3", &ids).unwrap(), format!("fid x --id {A} < 3"));
    assert!(fill("fid x <unknown>", &ids).is_err());
}

#[test]
fn an_answer_may_say_more_than_the_page_but_not_less() {
    let check = |page, answer| check_answer(page, answer, &mut BTreeMap::new());
    assert_eq!(check("a\nc", "a\nc").unwrap(), [""; 0]);
    assert_eq!(check("a\nc", "x\na\nb\nc\nd").unwrap(), ["x", "b", "d"]);
    for (page, answer, why) in [
        ("a\nc", "a\nb", "the page says\n  c\nbut the answer is\n  b"),
        ("a\nc", "a", "(nothing)"),
        ("a\nc", "c\na", "the page says\n  c"),
        ("a\na", "a", "(nothing)"),
        ("a", "a\nwarning: old", "not on the page:\n  warning: old"),
        ("a", "  Error x\na", "not on the page"),
    ] {
        let e = check(page, answer).unwrap_err();
        assert!(e.contains(why), "{page} {answer}: {e}");
    }
    assert!(check("a\nwarning: old", "a\nwarning: old").is_ok());
}

#[cfg(unix)]
#[test]
fn a_wrong_answer_or_a_failure_is_found() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("fid-page-run-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let fid = dir.join("fid");
    std::fs::write(
        &fid,
        format!("#!/bin/sh\ncase $1 in\nnew) echo \"id {A}\" ;;\nshow) echo \"$2 $V\"; cat incoming/t.csv ;;\n*) echo no >&2; exit 4 ;;\nesac\n"),
    )
    .unwrap();
    std::fs::set_permissions(&fid, std::fs::Permissions::from_mode(0o755)).unwrap();
    let run = |page: &str| {
        let file = dir.join("page.md");
        std::fs::write(&file, page).unwrap();
        let path = format!("{}:{}", dir.display(), std::env::var("PATH").unwrap());
        let o = std::process::Command::new(env!("CARGO_BIN_EXE_fid-xtask"))
            .args(["page-run", "--page", file.to_str().unwrap(), "--folder", dir.to_str().unwrap()])
            .env("PATH", path)
            .output()
            .unwrap();
        (o.status.code().unwrap(), String::from_utf8(o.stderr).unwrap())
    };
    let start = "```csv t.csv\n1,2\n```\n```sh\nexport V=v\n```\n```powershell\n$env:V = \"v\"\n```\n```sh\nfid new\n```\n```text\nid <one>\n```\n";
    let show = |answer: &str| format!("{start}```sh\nfid show <one>\n```\n```text\n{answer}\n```\n");
    assert_eq!(run(&show("<one> v\n1,2")), (0, String::new()));
    assert_eq!(run(&show("<one> v")), (0, String::new()));
    for (page, why) in [
        (show("<one> w\n1,2"), "the page says"),
        (show("<one> v\n1,2\n3"), "(nothing)"),
        (format!("{start}```sh\nfid gone\n```\n```text\nx\n```\n"), "exit status: 4"),
    ] {
        let (code, err) = run(&page);
        assert_eq!(code, 1, "{err}");
        assert!(err.contains(why), "{err}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
