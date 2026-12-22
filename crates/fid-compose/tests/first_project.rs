//! A first project with nothing but the `fid` program (spec nodes `CORE.PRJ.CONT.LIFE` and
//! `AUTO.CLI.TARGET.HEADLESS`): create it, work in it, undo, check the journal, open it again, copy
//! it and close it. Every step is a process of its own, as a user types them.
//!
//! The approved folders are a machine setting, which no variable or flag can move (that would let
//! any caller approve a folder). So the program runs in a mount namespace of its own, in which
//! `/etc` is a temporary folder: the machine's `/etc` is neither read nor written.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{lock_record, temp_dir, text_at};
use fid_canon::CValue;
use fid_surface::{Envelope, ErrorCode, Outcome};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// A computer of its own: `etc`, a home and the folder to be approved.
struct Computer {
    base: PathBuf,
    unshare: &'static [&'static str],
}

/// The options with which this user gets a mount namespace.
fn namespace() -> &'static [&'static str] {
    let options: [&[&str]; 2] = [&["-m"], &["-r", "-m"]];
    let works = |o: &&&[&str]| {
        let mount = ["sh", "-c", "mount --bind /tmp /mnt"];
        let ran = Command::new("unshare").args(**o).args(mount).stderr(Stdio::null()).status();
        ran.is_ok_and(|s| s.success())
    };
    options.iter().find(works).copied().expect(
        "this test needs a mount namespace (`unshare -rm`) to show the program approved folders without \
         touching /etc; on a kernel that restricts them, allow unprivileged user namespaces",
    )
}

impl Computer {
    fn new(name: &str) -> Computer {
        let base = temp_dir(name);
        for folder in ["etc/fiducial", "home", "work", "in"] {
            std::fs::create_dir_all(base.join(folder)).unwrap();
        }
        Computer { base, unshare: namespace() }
    }

    fn approve(&self, roots: &[(&str, &str, &Path)]) {
        let roots: Vec<String> = roots
            .iter()
            .map(|(id, kind, path)| format!(r#"{{"id":"{id}","kind":"{kind}","path":"{}"}}"#, path.display()))
            .collect();
        let text = format!(r#"{{"format":"fid-settings/1","values":{{"bus.fs_roots":[{}]}}}}"#, roots.join(","));
        std::fs::write(self.base.join("etc/fiducial/settings.json"), text).unwrap();
    }

    /// One `fid` process; `project` is what `FID_PROJECT` names.
    fn fid(&self, project: Option<&str>, args: &[&str]) -> (i32, Envelope) {
        let out = Command::new("unshare")
            .args(self.unshare)
            .args(["sh", "-c", r#"mount --bind "$0" /etc && exec "$@""#])
            .arg(self.base.join("etc"))
            .arg(env!("CARGO_BIN_EXE_fid"))
            .args(args)
            .arg("--json")
            .env_remove("FID_PROJECT")
            .env_remove("XDG_CONFIG_HOME")
            .env("HOME", self.base.join("home"))
            .envs(project.map(|p| ("FID_PROJECT", p)))
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        let envelope = Envelope::decode(text.trim_end().as_bytes())
            .unwrap_or_else(|e| panic!("{args:?}: {e:?}\n{text}\n{}", String::from_utf8_lossy(&out.stderr)));
        (out.status.code().unwrap(), envelope)
    }

    fn done(&self, project: Option<&str>, args: &[&str]) -> (Envelope, CValue) {
        let (code, envelope) = self.fid(project, args);
        assert_eq!(code, 0, "{args:?}: {:?}", envelope.error);
        let result = envelope.result.clone().unwrap_or(CValue::Null);
        (envelope, result)
    }

    fn refused(&self, project: Option<&str>, args: &[&str]) -> (ErrorCode, String) {
        let (code, envelope) = self.fid(project, args);
        assert_ne!(code, 0, "{args:?}");
        let e = envelope.error.unwrap();
        (e.code, e.message)
    }
}

impl Drop for Computer {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

fn items<'a>(v: &'a CValue, key: &str) -> &'a [CValue] {
    let CValue::Obj(o) = v else { panic!("{v:?}") };
    let Some(CValue::Arr(items)) = o.get(key) else { panic!("{key}: {v:?}") };
    items
}

fn text(v: &CValue, key: &str) -> String {
    text_at(v, &[key]).unwrap_or_else(|| panic!("{key}: {v:?}"))
}

#[test]
fn a_first_project_with_only_the_program() {
    let pc = Computer::new("first");
    let work = pc.base.join("work");
    let create = ["project", "create-project", "--target", "root:work/housing", "--label", "Housing"];

    // Nothing is approved yet, and the refusal says who can change that, and where.
    let (code, message) = pc.refused(None, &create);
    assert_eq!(code, ErrorCode::PolicyRefused);
    assert!(message.contains("bus.fs_roots") && message.contains("/etc/fiducial/settings.json"), "{message}");
    let (code, message) = pc.refused(Some("root:work/housing"), &["project", "list-elements"]);
    assert!(code == ErrorCode::PolicyRefused && message.contains("bus.fs_roots"), "{message}");
    pc.approve(&[("work", "export", &work), ("in", "import", &pc.base.join("in"))]);

    // Create. A dry run writes nothing, and no project is replaced.
    assert!(items(&pc.done(None, &["project", "list-projects"]).1, "projects").is_empty());
    let (envelope, _) = pc.done(None, &[&create[..], &["--dry-run"]].concat());
    assert_eq!(envelope.outcome, Outcome::DryRun);
    assert_eq!(std::fs::read_dir(&work).unwrap().count(), 0);
    let (envelope, made) = pc.done(None, &create);
    assert_eq!(envelope.outcome, Outcome::Committed);
    assert_eq!(envelope.journal_entry_hash.unwrap().to_string(), text(&made, "head"));
    assert_eq!(pc.refused(None, &create).0, ErrorCode::PolicyRefused);
    let (mut args, inside) = (create, "root:in/housing");
    args[3] = inside;
    assert_eq!(pc.refused(None, &args).0, ErrorCode::PolicyRefused, "an import root is not written");

    // Work in it.
    let project = Some("root:work/housing");
    let id = |field: &str, args: &[&str]| text(&pc.done(project, args).1, field);
    let part = id("part", &["project", "create-part", "--label", "Housing"]);
    let revision = id("revision", &["project", "create-revision", "--part", &part, "--label", "A"]);
    let plan = id("plan", &["project", "create-plan", "--revision", &revision]);
    let run = id("run", &["project", "create-run", "--plan", &plan, "--revision", &revision]);
    id("stage", &["project", "add-stage", "--run", &run, "--label", "1"]);
    let corners = "0 0 0; 100 0 0; 0 50 0";
    let points = ["geo", "create-point-set", "--name", "Top", "--unit", "mm", "--coordinates", corners];
    pc.done(project, &points);
    let elements = || items(&pc.done(project, &["project", "list-elements"]).1, "elements").len();
    assert_eq!(elements(), 1);

    // Undo, but not the project itself.
    pc.done(project, &["journal", "undo"]);
    assert_eq!(elements(), 0);
    pc.done(project, &["journal", "redo"]);
    assert_eq!(elements(), 1);
    let (code, message) = pc.refused(project, &["journal", "undo", "--steps", "7"]);
    assert!(code == ErrorCode::PreconditionFailed && message.contains("project.create_project"), "{message}");

    // The session header, the genesis, five containers and stages, the points, undo and redo.
    let checked = || text_at(&pc.done(project, &["journal", "verify-chain"]).1, &["checked", "entries"]).unwrap();
    assert_eq!(checked(), "10");

    // Open it again: the same project, with one more session on its journal.
    let (_, opened) = pc.done(None, &["project", "open-project", "--source", "root:work/housing"]);
    assert_eq!(text(&opened, "project"), text(&made, "project"));
    assert_eq!((checked().as_str(), elements()), ("11", 1));

    // A copy has an identity of its own, the source goes on, and both verify.
    let copy = ["project", "save-project-as", "--target", "root:work/copy", "--label", "Copy"];
    let (envelope, saved) = pc.done(project, &copy);
    assert_eq!(envelope.outcome, Outcome::Committed);
    assert_eq!(text(&saved, "source_project"), text(&made, "project"));
    assert_ne!(text(&saved, "project"), text(&made, "project"));
    assert_eq!(pc.refused(project, &copy).0, ErrorCode::PolicyRefused);
    pc.done(project, &["project", "create-group", "--name", "Datums"]);
    assert_eq!(checked(), "13");
    let there = Some("root:work/copy");
    assert_eq!(items(&pc.done(there, &["project", "list-elements"]).1, "elements").len(), 1);
    pc.done(there, &["project", "create-group", "--name", "Datums"]);
    pc.done(there, &["journal", "verify-chain"]);

    // The recent projects, newest first, with the labels of the projects.
    let listed = pc.done(None, &["project", "list-projects"]).1;
    let labels: Vec<String> = items(&listed, "projects").iter().map(|p| text(p, "label")).collect();
    assert_eq!(labels, ["Copy", "Housing"]);

    let (_, closed) = pc.done(project, &["project", "close-project"]);
    assert_eq!(closed, CValue::Obj([("checkpointed".to_string(), CValue::Bool(true))].into()));
    assert_eq!(checked(), "13", "closing adds no entry");
    assert_eq!(lock_record(&work.join("housing")).trim(), "");
    let close = ["project", "close-project"];
    assert_eq!(pc.refused(None, &close).0, ErrorCode::UsageError, "nothing to close");
}

/// `CORE.PRJ.TPL.PKG` AC-3: the templates of the approved import folders, each with its verdict.
#[test]
fn the_templates_of_the_approved_folders_are_listed() {
    let pc = Computer::new("templates");
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/core/prj/tpl/pkg");
    let list = ["project", "list-templates"];
    assert!(items(&pc.done(None, &list).1, "templates").is_empty(), "no folder is approved");
    for package in ["good", "bad_blob"] {
        let to = pc.base.join("in").join(package);
        std::fs::create_dir(&to).unwrap();
        for file in std::fs::read_dir(fixtures.join(package)).unwrap() {
            let file = file.unwrap();
            std::fs::copy(file.path(), to.join(file.file_name())).unwrap();
        }
    }
    pc.approve(&[("in", "import", &pc.base.join("in"))]);
    let listed = pc.done(None, &list).1;
    let mut found: Vec<(String, String)> =
        items(&listed, "templates").iter().map(|t| (text(t, "handle"), text(t, "status"))).collect();
    found.sort();
    let expected = [("root:in/bad_blob", "invalid"), ("root:in/good", "valid")];
    assert_eq!(found, expected.map(|(handle, status)| (handle.to_string(), status.to_string())));
    let good = items(&listed, "templates").iter().find(|t| text(t, "status") == "valid").unwrap();
    let id = std::fs::read_to_string(fixtures.join("expected_id.txt")).unwrap();
    assert_eq!(text(good, "id"), id.trim());
}

/// On a disk that is full, and in a folder that cannot be written, a creation says so and leaves
/// nothing, and works under the same name as soon as there is room. The file systems are mounted in
/// one namespace for all steps.
#[test]
fn a_creation_without_room_leaves_nothing() {
    let pc = Computer::new("full");
    let work = pc.base.join("work");
    pc.approve(&[("work", "export", &work)]);
    let script = r#"
        mount --bind "$1/etc" /etc && mount -t tmpfs -o size=1m tmpfs "$1/work" || exit 90
        create() { "$2" project create-project --target root:work/p --label P --json; echo "exit $?"; }
        head -c 900k /dev/zero > "$1/work/filler"
        create "$@"
        ls -A "$1/work"
        rm "$1/work/filler"
        mount -o remount,ro "$1/work" && create "$@"
        mount -o remount,rw,size=64m "$1/work"
        ls -A "$1/work"
        create "$@"
        ls -A "$1/work"
        "$2" journal verify-chain --project root:work/p --json; echo "exit $?"
    "#;
    let out = Command::new("unshare")
        .args(pc.unshare)
        .args(["sh", "-c", script, "sh"])
        .arg(&pc.base)
        .arg(env!("CARGO_BIN_EXE_fid"))
        .env("HOME", pc.base.join("home"))
        .env_remove("FID_PROJECT")
        .env_remove("XDG_CONFIG_HOME")
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    let code = |line: &str| Envelope::decode(line.as_bytes()).unwrap().error.map(|e| e.code);
    let [full, one, filler, read_only, four, made, zero, p, checked, zero_too] = lines[..] else {
        panic!("{text}\n{}", String::from_utf8_lossy(&out.stderr))
    };
    assert_eq!((code(full), one, filler), (Some(ErrorCode::InternalError), "exit 1", "filler"));
    assert_eq!((code(read_only), four), (Some(ErrorCode::PreconditionFailed), "exit 4"));
    assert_eq!((code(made), zero, p), (None, "exit 0", "p"));
    assert_eq!((code(checked), zero_too), (None, "exit 0"));
}

/// A document in an approved folder, as people save one: `--params root:in/<name>.json`.
#[test]
fn a_params_document_is_read_from_an_approved_folder_only() {
    let c = Computer::new("params-file");
    c.approve(&[("work", "export", &c.base.join("work")), ("in", "import", &c.base.join("in"))]);
    let put = |name: &str, bytes: &[u8]| std::fs::write(c.base.join(name), bytes).unwrap();
    let create = ["project", "create-project", "--target", "root:work/p", "--params"];
    let document = r#"{"label":"Gehäuse Ø 5"}"#;

    // Nothing is made while a document is refused.
    put("in/latin.json", b"{\"label\":\"Geh\xe4use\"}");
    let units = |swap: bool| -> Vec<u8> {
        let pair = |u: u16| if swap { u.to_be_bytes() } else { u.to_le_bytes() };
        std::iter::once(0xfeff).chain(document.encode_utf16()).flat_map(pair).collect()
    };
    put("in/utf16.json", &units(false));
    put("in/utf16be.json", &units(true));
    put("in/params.txt", document.as_bytes());
    put("work/params.json", document.as_bytes());
    put("home/params.json", document.as_bytes());
    std::os::unix::fs::symlink(c.base.join("home/params.json"), c.base.join("in/outside.json")).unwrap();
    std::os::unix::fs::symlink(c.base.join("home"), c.base.join("in/folder")).unwrap();
    let folder = "a .json file in an approved import folder";
    for (file, why) in [
        // `>` in Windows PowerShell 5.1 writes this.
        ("root:in/utf16.json", "is UTF-16; save it as UTF-8"),
        ("root:in/utf16be.json", "is UTF-16; save it as UTF-8"),
        ("root:in/latin.json", "is not valid JSON"),
        ("root:in/params.txt", folder),
        ("root:in/none.json", folder),
        // A folder for writing, one that nobody approved, and ways out of the approved one.
        ("root:work/params.json", folder),
        ("root:home/params.json", folder),
        ("root:in/outside.json", folder),
        ("root:in/folder/params.json", folder),
        ("root:in/../home/params.json", ""),
    ] {
        let (_, message) = c.refused(None, &[&create[..], &[file]].concat());
        assert!(message.contains(why), "{file}: {message}");
        assert!(!message.contains(c.base.to_str().unwrap()), "{message}");
        assert!(!c.base.join("work/p").exists(), "{file}");
    }

    // With the byte order mark that Notepad and `Set-Content -Encoding utf8` write; and umlauts arrive.
    put("in/notepad.json", format!("\u{feff}{}\r\n", document).as_bytes());
    c.done(None, &[&create[..], &["root:in/notepad.json"]].concat());
    let projects = c.done(None, &["project", "list-projects"]).1;
    assert_eq!(text(&items(&projects, "projects")[0], "label"), "Gehäuse Ø 5");
    // A link that stays in the approved folder leads to an approved file.
    put("in/plain.json", br#"{"label":"Teil"}"#);
    std::os::unix::fs::symlink("plain.json", c.base.join("in/link.json")).unwrap();
    c.done(Some("root:work/p"), &["project", "create-part", "--params", "root:in/link.json"]);
}
