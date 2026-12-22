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
        // As the system has them, whatever the umask of this user.
        for folder in ["etc", "etc/fiducial"] {
            mode(&base.join(folder), 0o755);
        }
        Computer { base, unshare: namespace() }
    }

    fn approve(&self, roots: &[(&str, &str, &Path)]) {
        let roots: Vec<String> = roots
            .iter()
            .map(|(id, kind, path)| format!(r#"{{"id":"{id}","kind":"{kind}","path":"{}"}}"#, path.display()))
            .collect();
        let text = format!(r#"{{"format":"fid-settings/1","values":{{"bus.fs_roots":[{}]}}}}"#, roots.join(","));
        std::fs::write(self.settings(), text).unwrap();
        mode(&self.settings(), 0o644);
    }

    fn settings(&self) -> PathBuf {
        self.base.join("etc/fiducial/settings.json")
    }

    /// One `fid` process; `project` is what `FID_PROJECT` names.
    fn fid(&self, project: Option<&str>, args: &[&str]) -> (i32, Envelope) {
        let (code, envelope, _) = self.fid_with_messages(project, args);
        (code, envelope)
    }

    /// Also with what the process wrote to stderr.
    fn fid_with_messages(&self, project: Option<&str>, args: &[&str]) -> (i32, Envelope, String) {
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
        let (text, messages) = (String::from_utf8(out.stdout).unwrap(), String::from_utf8(out.stderr).unwrap());
        let envelope = Envelope::decode(text.trim_end().as_bytes())
            .unwrap_or_else(|e| panic!("{args:?}: {e:?}\n{text}\n{messages}"));
        (out.status.code().unwrap(), envelope, messages)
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

fn mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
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
    for (key, expected) in
        [("project", text(&made, "project").as_str()), ("handle", "root:work/housing"), ("label", "Housing")]
    {
        assert_eq!((text(&opened, key).as_str(), text(&made, key).as_str()), (expected, expected));
    }
    assert_eq!((checked().as_str(), elements()), ("11", 1));

    // A copy has an identity of its own, the source goes on, and both verify.
    let copy = ["project", "save-project-as", "--target", "root:work/copy", "--label", "Copy"];
    let (envelope, saved) = pc.done(project, &copy);
    assert_eq!(envelope.outcome, Outcome::Committed);
    assert_eq!(text(&saved, "source_project"), text(&made, "project"));
    assert_ne!(text(&saved, "project"), text(&made, "project"));
    assert_eq!((text(&saved, "handle"), text(&saved, "label")), ("root:work/copy".into(), "Copy".into()));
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

/// `CORE.STO.LAYOUT`, "Manual recovery": a lock that another computer left, or that cannot be read, is
/// kept, and the refusal says who left it, since when, and what a person can do, without claiming that the
/// project is open. What it says to do works.
#[test]
fn a_lock_left_by_another_computer_is_explained() {
    let pc = Computer::new("locked");
    pc.approve(&[("work", "export", &pc.base.join("work"))]);
    let (p, project) = ("root:work/p", Some("root:work/p"));
    pc.done(None, &["project", "create-project", "--target", p, "--label", "P"]);
    let lock = pc.base.join("work/p/lock");
    let record = |host: &str| format!("fid-lock@1\npid=4242\nhost={host}\nstarted=1760000000\n");
    let attempts: [(Option<&str>, &[&str], ErrorCode); 3] = [
        (project, &["project", "create-part", "--label", "No"], ErrorCode::Conflict),
        (project, &["project", "close-project"], ErrorCode::Conflict),
        (None, &["project", "open-project", "--source", p], ErrorCode::PreconditionFailed),
    ];
    let elsewhere = &["4242 on the computer lab-pc", "at 2025-10-09T08:53:20Z", "close-project"][..];
    let nameless = &["4242 opened", "without a name of its own (`localhost`)"][..];
    let locks =
        [(record("lab-pc"), elsewhere), (record("localhost"), nameless), ("garbled".to_owned(), &["cannot be read"])];
    for (left, expected) in locks {
        std::fs::write(&lock, &left).unwrap();
        for (project, args, code) in attempts.clone() {
            let (refused, message) = pc.refused(project, args);
            assert_eq!(refused, code, "{message}");
            for part in expected.iter().chain(&["the project is locked", "deletes the file `lock`"]) {
                assert!(message.contains(part), "{part}: {message}");
            }
            assert!(!message.contains("is open for writing"), "{message}");
            assert_eq!(std::fs::read_to_string(&lock).unwrap(), left);
        }
        // Reading needs no lock.
        pc.done(project, &["project", "list-elements"]);
    }
    std::fs::remove_file(&lock).unwrap();
    pc.done(project, &["project", "create-part", "--label", "Yes"]);

    // On the computer that left it, the next command that writes takes the lock over and says so, once.
    let here = String::from_utf8(Command::new("uname").arg("-n").output().unwrap().stdout).unwrap();
    for (project, args) in [(project, &["project", "close-project"][..]), (None, attempts[2].1)] {
        std::fs::write(&lock, record(here.trim()).replace("4242", "4294967294")).unwrap();
        for warnings in [1, 0] {
            let (code, envelope, messages) = pc.fid_with_messages(project, args);
            assert_eq!(code, 0, "{:?}", envelope.error);
            let shown =
                messages.lines().filter(|l| l.contains("process 4294967294 on") && l.contains("seems to have ended"));
            assert_eq!(shown.count(), warnings, "{args:?}: {messages}");
        }
    }
    pc.done(project, &["journal", "verify-chain"]);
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

/// The machine settings count only if nobody else can change them, and the refusal says that, not that
/// a folder is missing from them (D-101).
#[test]
fn machine_settings_that_others_can_change_approve_nothing() {
    let pc = Computer::new("others");
    let work = pc.base.join("work");
    pc.approve(&[("work", "export", &work)]);
    let create = ["project", "create-project", "--target", "root:work/housing", "--label", "Housing"];
    let refused = |reason: &str| {
        let on_a_project: [&[&str]; 2] = [&["project", "list-elements"], &["project", "create-part", "--label", "No"]];
        let mut answers = vec![pc.refused(None, &create), pc.refused(None, &["project", "list-templates"])];
        answers.extend(on_a_project.map(|args| pc.refused(Some("root:work/other"), args)));
        for (code, message) in answers {
            assert_eq!(code, ErrorCode::PolicyRefused, "{message}");
            assert!(message.contains("no folder is approved") && message.contains(reason), "{reason}: {message}");
        }
        // A parameter that comes from a file says it too.
        let (code, message) = pc.refused(None, &["view", "resolve-lasso", "--polygon", "root:work/outline.json"]);
        assert_eq!(code, ErrorCode::UsageError);
        assert!(message.contains(reason), "{reason}: {message}");
        // What needs no approved folder goes on.
        pc.done(None, &["registry", "list-commands"]);
    };
    for (path, bad, good) in [("etc/fiducial/settings.json", 0o664, 0o644), ("etc/fiducial", 0o757, 0o755)] {
        mode(&pc.base.join(path), bad);
        refused(&format!(
            "/{path} is not used: users who are not administrators can change it. See docs/cli/first-project.md."
        ));
        mode(&pc.base.join(path), good);
    }
    // A link, to a file that is in order.
    let real = pc.base.join("etc/real.json");
    std::fs::rename(pc.settings(), &real).unwrap();
    std::os::unix::fs::symlink("../real.json", pc.settings()).unwrap();
    refused("/etc/fiducial/settings.json is not used: it is a link to ../real.json. The administrator has to put");
    std::fs::remove_file(pc.settings()).unwrap();
    // Not JSON, and a value that is none.
    std::fs::write(pc.settings(), "{").unwrap();
    refused("/etc/fiducial/settings.json is not used: it is not a settings file");
    std::fs::write(pc.settings(), r#"{"format":"fid-settings/1","values":{"bus.fs_roots":[{"id":"work"}]}}"#).unwrap();
    refused("/etc/fiducial/settings.json is not used: ");

    std::fs::rename(&real, pc.settings()).unwrap();
    assert_eq!(std::fs::read_dir(&work).unwrap().count(), 0);
    pc.done(None, &create);
}
