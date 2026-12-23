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
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// A computer of its own: `etc`, a home and the folder to be approved.
struct Computer {
    base: PathBuf,
    unshare: &'static [&'static str],
    /// What the shell in the namespace starts the program with.
    start: &'static str,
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
        Computer { base, unshare: namespace(), start: "exec" }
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

    /// `fid` on this computer.
    fn program(&self, args: &[&str]) -> Command {
        let mut command = Command::new("unshare");
        command
            .args(self.unshare)
            .args(["sh", "-c", &format!(r#"mount --bind "$0" /etc && {} "$@""#, self.start)])
            .arg(self.base.join("etc"))
            .arg(env!("CARGO_BIN_EXE_fid"))
            .args(args)
            .env("HOME", self.base.join("home"));
        for name in ["FID_PROJECT", "XDG_CONFIG_HOME", "FID_CTRL_RUNTIME_DIR", "FID_CTRL_TOKEN_FILE"] {
            command.env_remove(name);
        }
        command
    }

    /// `fid mcp` with the lines that a client sends: how it ends, its answers and what it says to the person.
    fn mcp(&self, args: &[&str], lines: &[&str]) -> (i32, String, String) {
        let mut command = self.program(&[&["mcp"], args].concat());
        command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = command.spawn().unwrap();
        // A program that has refused to start reads nothing.
        let _ = child.stdin.take().unwrap().write_all((lines.join("\n") + "\n").as_bytes());
        let out = child.wait_with_output().unwrap();
        let utf8 = |b: Vec<u8>| String::from_utf8(b).unwrap();
        (out.status.code().unwrap(), utf8(out.stdout), utf8(out.stderr))
    }

    /// One `fid` process; `project` is what `FID_PROJECT` names.
    fn fid(&self, project: Option<&str>, args: &[&str]) -> (i32, Envelope) {
        let (code, envelope, _) = self.fid_with_messages(project, args);
        (code, envelope)
    }

    /// Also with what the process wrote to stderr.
    fn fid_with_messages(&self, project: Option<&str>, args: &[&str]) -> (i32, Envelope, String) {
        let out = self
            .program(args)
            .arg("--json")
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
    let (code, why) = pc.refused(None, &args);
    assert_eq!(code, ErrorCode::PolicyRefused, "an import root is not written");
    assert!(why.contains("root in is an import root") && why.contains("kind export: root:work/..."), "{why}");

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

    // The genesis, five containers and stages, the points, undo and redo, each by a program of its own
    // and so with a session header before it (D-077).
    let checked = || text_at(&pc.done(project, &["journal", "verify-chain"]).1, &["checked", "entries"]).unwrap();
    assert_eq!(checked(), "18");

    // Open it again: the same project, and opening it leaves no entry.
    let (_, opened) = pc.done(None, &["project", "open-project", "--source", "root:work/housing"]);
    for (key, expected) in
        [("project", text(&made, "project").as_str()), ("handle", "root:work/housing"), ("label", "Housing")]
    {
        assert_eq!((text(&opened, key).as_str(), text(&made, key).as_str()), (expected, expected));
    }
    assert_eq!((checked().as_str(), elements()), ("18", 1));

    // A copy has an identity of its own, the source goes on, and both verify.
    let copy = ["project", "save-project-as", "--target", "root:work/copy", "--label", "Copy"];
    let (envelope, saved) = pc.done(project, &copy);
    assert_eq!(envelope.outcome, Outcome::Committed);
    assert_eq!(text(&saved, "source_project"), text(&made, "project"));
    assert_ne!(text(&saved, "project"), text(&made, "project"));
    assert_eq!((text(&saved, "handle"), text(&saved, "label")), ("root:work/copy".into(), "Copy".into()));
    assert_eq!(pc.refused(project, &copy).0, ErrorCode::PolicyRefused);
    pc.done(project, &["project", "create-group", "--name", "Datums"]);
    // The entry of the copy and the group, with a header each.
    assert_eq!(checked(), "22");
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
    assert_eq!(checked(), "22", "closing adds no entry");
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
    // `tmpfs` in the remounts: without a source, `mount` repeats the options the folder has, and the
    // `uid=` among them is refused to a user who is not root.
    let script = r#"
        mount --bind "$1/etc" /etc && mount -t tmpfs -o size=1m tmpfs "$1/work" || exit 90
        create() { "$2" project create-project --target root:work/p --label P --json; echo "exit $?"; }
        head -c 900k /dev/zero > "$1/work/filler"
        create "$@"
        ls -A "$1/work"
        rm "$1/work/filler"
        mount -o remount,ro tmpfs "$1/work" && create "$@"
        mount -o remount,rw,size=64m tmpfs "$1/work"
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
        // Nobody can tell what the file locks, so nothing runs, whether it needs a folder or not (D-112).
        answers.push(pc.refused(None, &["registry", "list-commands"]));
        for (code, message) in answers {
            assert_eq!(code, ErrorCode::PreconditionFailed, "{message}");
            assert!(message.contains(reason), "{reason}: {message}");
        }
        // A parameter that comes from a file says it too.
        let (code, message) = pc.refused(None, &["view", "resolve-lasso", "--polygon", "root:work/outline.json"]);
        assert_eq!(code, ErrorCode::UsageError);
        assert!(message.contains(reason), "{reason}: {message}");
        // What shows a person the reason goes on.
        pc.done(None, &["settings", "list-values"]);
    };
    for (path, bad, good) in [("etc/fiducial/settings.json", 0o664, 0o644), ("etc/fiducial", 0o757, 0o755)] {
        mode(&pc.base.join(path), bad);
        refused(&format!(
            "/{path} is not used: users who are not administrators can change it. An administrator has to"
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

const HELLO: &str = r#"{"id":1,"jsonrpc":"2.0","method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"new","version":"1"}}}"#;
const READY: &str = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
const CREATE: &str = "fid project create-project --target root:<root id>/<new name>";
const GUIDE: &str = "docs/cli/connect-an-agent.md";

/// The first minutes of a person who connects an agent: whatever is missing, the program says what to do next.
#[test]
fn a_person_who_connects_an_agent_is_told_the_next_step() {
    let pc = Computer::new("first-agent");
    assert!(Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(GUIDE).exists());
    let told = |args: &[&str], exit: i32, parts: &[&str]| {
        let (code, out, err) = pc.mcp(args, &[HELLO]);
        assert_eq!((code, out.as_str()), (exit, ""), "{args:?}: {err}");
        for part in parts {
            assert!(err.contains(part), "{args:?} does not say {part:?}: {err}");
        }
    };
    // The client only knows the name of the program.
    told(&[], 6, &["no app is running", "fid mcp --project root:<root id>/<project>", GUIDE]);
    told(&["--bridge"], 6, &["fid mcp --project root:<root id>/<project>", GUIDE]);
    told(&["--projekt"], 2, &["fid mcp --help"]);
    told(&["--project", "/home/ada/part"], 3, &["root:<root id>/<path>", GUIDE]);
    told(
        &["--project", "root:work/part"],
        3,
        &["no folder is approved", "bus.fs_roots", "/etc/fiducial/settings.json"],
    );
    let work = pc.base.join("work");
    pc.approve(&[("work", "export", &work)]);
    told(&["--project", "root:wrok/part"], 3, &["root:wrok is no approved folder", "/etc/fiducial/settings.json"]);
    told(&["--project", "root:work/part"], 4, &["root:work/part is no project", CREATE]);
    std::fs::create_dir(work.join("notes")).unwrap();
    told(&["--project", "root:work/notes"], 4, &["root:work/notes is no project", CREATE]);
    pc.approve(&[("work", "export", &work), ("usb", "export", &pc.base.join("unplugged"))]);
    told(&["--project", "root:usb/part"], 4, &["root_missing", "approved as root:usb cannot be reached", "drive"]);
    told(&["--project", "root:work"], 2, &["root:<root id>/<project>"]);

    // Without a project the client is told at once, and again when it tries.
    let call = |tool: &str, args: &str| {
        format!(r#"{{"id":2,"jsonrpc":"2.0","method":"tools/call","params":{{"name":"{tool}","arguments":{args}}}}}"#)
    };
    let enable = call("tools_enable_tools", r#"{"commands":["project.list_elements@1"]}"#);
    let list = call("project_list_elements", "{}");
    let (code, out, _) = pc.mcp(&["--headless"], &[HELLO, READY, &list, &enable, &list]);
    let answers: Vec<&str> = out.lines().filter(|l| l.contains("\"id\"")).collect();
    assert_eq!((code, answers.len()), (0, 4), "{out}");
    assert!(answers[0].contains("No project is open") && answers[0].contains(GUIDE), "{out}");
    assert!(answers[1].contains("unknown tool: project_list_elements; ") && answers[1].contains("tools_enable_tools"));
    assert!(answers[3].contains("no project open; a person names one with `--project"), "{out}");
    let modern = r#"{"id":1,"jsonrpc":"2.0","method":"server/discover","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}}}"#;
    assert!(pc.mcp(&["--headless"], &[modern]).1.contains("No project is open"));

    // Adopting asks for no person: what is missing is the branch.
    pc.done(None, &["project", "create-project", "--target", "root:work/adopt", "--label", "A"]);
    let none = format!("sha256:{}", "0".repeat(64));
    let promote = ["journal", "promote-branch", "--source", "agent/x/1", "--target", "main", "--source-head", &none];
    let promote = [&promote[..], &["--target-head", &none]].concat();
    let (code, message) = pc.refused(Some("root:work/adopt"), &promote);
    assert!(code == ErrorCode::NotFound && message.contains("no branch named"), "{message}");

    // As the guide says it, it works, and nothing is said of a missing project.
    pc.done(None, &["project", "create-project", "--target", "root:work/part", "--label", "Part"]);
    let (code, out, err) = pc.mcp(&["--project", "root:work/part"], &[HELLO, READY, &enable, &list]);
    assert_eq!(code, 0, "{err}");
    assert!(!out.contains("o project") && out.contains("\"outcome\":\"computed\""), "{out}");

    // Also the brief: the commands for it are there without another option.
    let brief =
        std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/agent/propose/brief-valid.json"));
    let brief = String::from_utf8(fid_canon::to_canonical_bytes(&fid_canon::parse(&brief.unwrap()).unwrap()).unwrap());
    let enable = call("tools_enable_tools", r#"{"commands":["project.create_group@1","agent.attach_brief@1"]}"#);
    let group = call("project_create_group", r#"{"name":"Top"}"#);
    let attach = call("agent_attach_brief", &format!(r#"{{"branch":"agent/fid-mcp/1","brief":{}}}"#, brief.unwrap()));
    let numbered = |call: &str, id: u32| call.replacen(r#""id":2"#, &format!(r#""id":{id}"#), 1);
    let (_, out, _) =
        pc.mcp(&["--project", "root:work/part"], &[HELLO, READY, &enable, &numbered(&group, 3), &numbered(&attach, 4)]);
    assert_eq!(out.matches(r#""outcome":"committed""#).count(), 2, "{out}");

    // A client that shows `brief` as an object only is told its members, in the definition and, all at once, in the
    // refusal.
    let describe = call("tools_describe_tool", r#"{"command":"agent.attach_brief@1"}"#);
    let empty = call("agent_attach_brief", r#"{"branch":"agent/fid-mcp/1","brief":{"goal":"g"}}"#);
    let (_, out, _) = pc
        .mcp(&["--project", "root:work/part"], &[HELLO, READY, &enable, &numbered(&describe, 3), &numbered(&empty, 4)]);
    let members = "assumptions, claimed_characteristics, client, confidence, confidence_reasons, goal, model, rationale, skills_used";
    assert!(out.contains(&format!("an object with all of these members: {members}.")), "{out}");
    let missing = members.replace("goal, ", "").replace(", ", "`, `");
    assert!(out.contains(&format!("required members are missing: `{missing}`")), "{out}");
}

/// D-101, point 3: a value of the setting that is not valid stops the program with the reason, without the value. A
/// setting of another area is no matter of this command.
#[test]
fn an_invalid_setting_of_what_to_do_without_an_app_is_told() {
    let pc = Computer::new("first-setting");
    let write = |path: &Path, value: &str| {
        let values = format!(r#"{{"mcp.app_closed_action":"{value}","view.other":1}}"#);
        std::fs::write(path, format!(r#"{{"format":"fid-settings/1","values":{values}}}"#)).unwrap();
        mode(path, 0o644);
    };
    let user = pc.base.join("home/.config/fiducial");
    std::fs::create_dir_all(&user).unwrap();
    let user = user.join("settings.json");
    write(&user, "headless");
    assert_eq!(pc.mcp(&[], &[HELLO]).0, 0);
    for (path, why) in [(&user, "user: invalid_value"), (&pc.settings(), "machine: scope_not_allowed")] {
        write(&user, "headless");
        write(path, "alwayss");
        let (code, out, err) = pc.mcp(&[], &[HELLO]);
        assert_eq!((code, out.as_str()), (6, ""), "{err}");
        assert!(err.contains(&format!("setting mcp.app_closed_action in scope {why}")), "{err}");
        assert!(!err.contains("alwayss") && !err.contains("view.other"), "{err}");
    }
}

/// LIFE AC-8 as a user meets it: a project that was written, read and closed is copied into an import
/// folder and read there. Nothing in the folder changes, and nothing is written.
#[test]
fn a_used_project_opens_from_an_import_folder() {
    let pc = Computer::new("import");
    let (work, inbox) = (pc.base.join("work"), pc.base.join("in"));
    pc.approve(&[("work", "export", &work), ("in", "import", &inbox)]);
    let project = Some("root:work/p");
    pc.done(None, &["project", "create-project", "--target", "root:work/p", "--label", "P"]);
    pc.done(project, &["project", "create-part", "--label", "Bracket"]);
    let (_, there) = pc.done(project, &["project", "list-elements"]);
    assert!(work.join("p/project.db-wal").exists(), "the case of this test: a read left an empty log");
    let copied = Command::new("cp").arg("-r").arg(work.join("p")).arg(&inbox).status().unwrap();
    assert!(copied.success());
    let files = || {
        let listed = Command::new("sh")
            .args(["-c", r#"cd "$0" && find . -type f -exec sha256sum {} + | sort -k2 && find . -type d | sort"#])
            .arg(inbox.join("p"))
            .output()
            .unwrap();
        String::from_utf8(listed.stdout).unwrap()
    };
    let before = files();
    assert!(before.contains("project.db"));
    let (_, opened) = pc.done(None, &["project", "open-project", "--source", "root:in/p"]);
    let CValue::Obj(opened) = opened else { panic!("{opened:?}") };
    assert_eq!(opened.get("read_only"), Some(&CValue::Bool(true)));
    assert_eq!(pc.done(Some("root:in/p"), &["project", "list-elements"]).1, there);
    pc.refused(Some("root:in/p"), &["project", "create-part", "--label", "No"]);
    assert_eq!(files(), before);
}

/// `CORE.STO.LAYOUT`, "Why a project does not open", as a user meets it: a sound project is not called
/// missing or damaged, each refusal names its cause, and none changes the folder.
#[test]
fn a_project_that_does_not_open_says_why() {
    let mut pc = Computer::new("why");
    let work = pc.base.join("work");
    pc.approve(&[("work", "export", &work)]);
    let sh =
        |script: &str| assert!(Command::new("sh").args(["-c", script]).current_dir(&work).status().unwrap().success());
    let files = |name: &str| {
        let list = r#"find "$0" -exec stat -c '%n %A' {} + | sort; find "$0" -type f -exec sha256sum {} + | sort -k2"#;
        let listed = Command::new("sh").args(["-c", list, name]).current_dir(&work).output().unwrap();
        String::from_utf8(listed.stdout).unwrap()
    };
    pc.done(None, &["project", "create-project", "--target", "root:work/p", "--label", "P"]);
    pc.done(Some("root:work/p"), &["project", "create-part", "--label", "Bracket"]);
    sh("chmod -R a+rwX p ../home");
    let may_not = "not_permitted: the operating system does not permit this user to";
    // The change to a copy of the project, whether it needs a user who is not root, and the cause.
    let mut cases = vec![
        ("rm -r $p/tmp $p/kernels", false, String::new()),
        ("rm -r $p/blobs", false, "part_missing: the folder `blobs`".to_owned()),
        ("rm $p/project.db", false, "part_missing: the file `project.db`".to_owned()),
        ("rm $p/format", false, "part_missing: the file `format`".to_owned()),
        (": > $p/project.db", false, "part_missing: the file `project.db` of the project is empty".to_owned()),
        ("truncate -s -1 $p/project.db", false, "schema_invalid: ".to_owned()),
        ("truncate -s 8192 $p/project.db; rm -r $p/kernels", false, "schema_invalid: ".to_owned()),
        ("echo x > $p/format", false, "format_invalid: ".to_owned()),
        ("sed -i s/layout@2/layout@3/ $p/format", false, "layout_too_new: ".to_owned()),
        ("rm -r $p/*", false, "not_a_project: ".to_owned()),
        ("echo x > $p/project.db-journal", false, "leftover_journal: the file project.db-journal".to_owned()),
        ("chmod 0 $p/format", true, format!("{may_not} read the file `format`")),
        ("chmod 0 $p/blobs", true, format!("{may_not} read the folder `blobs`")),
        ("chmod 0 $p/project.db", true, format!("{may_not} write the file `project.db`")),
        ("chmod 555 $p", true, format!("{may_not} write the project folder")),
        ("chmod 0 $p", true, format!("{may_not} read the project folder")),
    ];
    if std::os::unix::fs::MetadataExt::uid(&std::fs::metadata("/proc/self").unwrap()) == 0 {
        pc.start = "exec setpriv --reuid 65534 --regid 65534 --clear-groups";
    } else {
        // In the namespace this user passes as root, who may open everything of their own.
        cases.retain(|(_, ordinary, _)| !ordinary);
    }
    for (i, (change, _, cause)) in cases.iter().enumerate() {
        let name = format!("c{i}");
        sh(&format!("cp -a p {name} && p={name} && {change}"));
        let handle = format!("root:work/{name}");
        let before = files(&name);
        let open = ["project", "open-project", "--source", &handle];
        if cause.is_empty() {
            pc.done(None, &open);
            pc.done(Some(&handle), &["project", "create-part", "--label", "Plate"]);
            assert!(work.join(&name).join("tmp").is_dir(), "{change}");
            continue;
        }
        let part = (Some(&*handle), &["project", "create-part", "--label", "No"][..]);
        let mut uses = vec![(None, &open[..]), part];
        if cause.contains("project.db` of the project is empty") || cause.starts_with("schema_invalid") {
            uses.push((Some(&*handle), &["project", "list-elements"]));
        }
        for (project, args) in uses {
            let (code, envelope) = pc.fid(project, args);
            let said = envelope.error.unwrap().message;
            assert!(said.contains(cause.as_str()), "{change}, {args:?}: {said}");
            assert_eq!(code, 4, "{change}, {args:?}: {said}");
            // What to do is at the end.
            for (cause, end) in [("leftover_journal", "for it"), ("layout_too_new", "opened it")] {
                assert!(!said.contains(cause) || said.ends_with(end), "{change}, {args:?}: {said}");
            }
        }
        assert_eq!(files(&name), before, "{change}");
    }
    sh("chmod -R u+rwX .");
}

/// AUTO.CLI.TARGET.HEADLESS, AC-9: the program reads what is left of a damaged project if it is asked to, and
/// says on standard error that something is missing.
#[test]
fn a_damaged_project_is_read_with_the_flag_and_a_warning() {
    let pc = Computer::new("damaged");
    let work = pc.base.join("work");
    pc.approve(&[("work", "export", &work)]);
    let p = Some("root:work/p");
    pc.done(None, &["project", "create-project", "--target", "root:work/p", "--label", "P"]);
    let cloud = |name: &str| {
        let at = "0 0 0; 1 0 0; 0 1 0; 1 1 0.5";
        text(
            &pc.done(p, &["geo", "create-point-set", "--name", name, "--coordinates", at, "--unit", "mm"]).1,
            "element",
        )
    };
    let (first, second) = (cloud("first"), cloud("second"));
    let find = r#"grep -l "$0" -r p/blobs/sha256 | xargs truncate -s -1"#;
    let done = Command::new("sh").args(["-c", find, &first]).current_dir(&work).status().unwrap();
    assert!(done.success());

    let list = ["project", "list-elements"];
    let (code, envelope, _) = pc.fid_with_messages(p, &list);
    assert_ne!(code, 0);
    assert!(envelope.error.unwrap().message.contains("with --damaged"));
    let (code, envelope, warned) = pc.fid_with_messages(p, &["project", "list-elements", "--damaged"]);
    assert_eq!(code, 0, "{envelope:?}");
    let listed: Vec<String> =
        items(envelope.result.as_ref().unwrap(), "elements").iter().map(|e| text(e, "id")).collect();
    assert_eq!(listed, [second]);
    assert!(warned.contains("damaged") && warned.contains("fid journal verify-chain"), "{warned}");
    let (_, said) = pc.refused(p, &["project", "describe-element", "--id", &first, "--damaged"]);
    assert!(said.contains("which is left out"), "{said}");
    for more in [&["--damaged"][..], &[]] {
        let write = [&["project", "create-part", "--label", "No"], more].concat();
        assert!(pc.refused(p, &write).1.contains("damaged"));
    }
    let (_, checked) = pc.done(p, &["journal", "verify-chain"]);
    assert!(matches!(&checked, CValue::Obj(o) if o["ok"] == CValue::Bool(false)), "{checked:?}");
}

/// CORE.JRN.CHAIN.VERIFY, REQ-017 and REQ-018: the refusal of a project without its last entry names the
/// command to go on, and that command works as it is written there.
#[test]
fn a_project_that_lost_its_last_entry_says_how_to_go_on() {
    let pc = Computer::new("lost-end");
    let work = pc.base.join("work");
    pc.approve(&[("work", "export", &work)]);
    let p = Some("root:work/p");
    pc.done(None, &["project", "create-project", "--target", "root:work/p", "--label", "P"]);
    pc.done(p, &["project", "create-part", "--label", "One"]);
    pc.done(p, &["project", "create-part", "--label", "Two"]);
    {
        use fid_store::{schema::open_write, OpenMode, ProjectLocation};
        let (location, lock) = ProjectLocation::open(&work.join("p"), OpenMode::Write).unwrap();
        let db = open_write(&location, &lock.unwrap()).unwrap();
        let of = |what: &str| -> String {
            let query = format!("SELECT group_concat({what}, ';') FROM sqlite_master WHERE type = 'trigger'");
            db.connection().query_row(&query, [], |r| r.get(0)).unwrap()
        };
        let (drop, make) = (of("'DROP TRIGGER ' || name"), of("sql"));
        let lose = "DELETE FROM entries WHERE seq = (SELECT max(seq) FROM entries)";
        db.connection().execute_batch(&format!("PRAGMA foreign_keys = OFF; {drop}; {lose}; {make}")).unwrap();
    }
    let (_, said) = pc.refused(p, &["project", "create-part", "--label", "Three"]);
    let (_, way) = said.split_once("`fid journal accept-loss ").unwrap_or_else(|| panic!("{said}"));
    let words: Vec<&str> = way.split('`').next().unwrap().split(' ').collect();
    assert_eq!(words[0], "--last-entry", "{said}");
    pc.done(p, &["project", "list-elements", "--damaged"]);
    let (_, wrong) = pc.refused(p, &["journal", "accept-loss", "--last-entry", "1"]);
    assert!(wrong.contains(&format!("is {}, not 1", words[1])), "{wrong}");
    pc.done(p, &[&["journal", "accept-loss"], &words[..]].concat());
    pc.done(p, &["project", "create-part", "--label", "Three"]);
    let (_, checked) = pc.done(p, &["journal", "verify-chain"]);
    assert!(matches!(&checked, CValue::Obj(o) if o["ok"] == CValue::Bool(false)), "{checked:?}");
}

/// The results of a user are in one store and one catalog beside it, which the first command makes. Commands
/// at the same time wait for each other, and a store that an interruption left half made says what to do.
#[test]
fn the_first_look_at_the_results() {
    let pc = Computer::new("results");
    let work = pc.base.join("work");
    pc.approve(&[("work", "export", &work)]);
    pc.done(None, &["project", "create-project", "--target", "root:work/p", "--label", "P"]);
    let query = ["stats", "query-results"];
    std::thread::scope(|s| {
        let all: Vec<_> = (0..4).map(|_| s.spawn(|| pc.done(Some("root:work/p"), &query))).collect();
        all.into_iter().for_each(|h| drop(h.join().unwrap()));
    });
    let find = |name: &str| {
        let out = Command::new("find").arg(pc.base.join("home")).args(["-name", name]).output().unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    let (db, catalog) = (find("project.db"), find("*.sqlite"));
    std::fs::remove_file(&catalog).unwrap();
    pc.done(Some("root:work/p"), &query);
    std::fs::write(&db, b"").unwrap();
    let (_, said) = pc.refused(Some("root:work/p"), &query);
    let folder = Path::new(&db).parent().unwrap().display().to_string();
    assert!(said.contains(&folder) && said.contains("delete it, and the next command makes it again"), "{said}");
    // Only that is safe to delete. A folder that lost its objects and has its history, or that holds a file of
    // somebody else, is not.
    let folder = Path::new(&folder);
    std::fs::write(folder.join("mine.txt"), b"x").unwrap();
    let keep = |what: &str| {
        let (_, said) = pc.refused(Some("root:work/p"), &query);
        assert!(!said.contains("delete") && said.contains("or rename the folder"), "{what}: {said}");
    };
    keep("a file of somebody else in an unfinished store");
    std::fs::remove_dir_all(folder).unwrap();
    pc.done(Some("root:work/p"), &query);
    let bytes = std::fs::read(&db).unwrap();
    std::fs::write(&db, &bytes[..bytes.len() - 1]).unwrap();
    keep("a store without its last byte");
    std::fs::write(&db, &bytes).unwrap();
    pc.done(Some("root:work/p"), &query);
    std::fs::remove_dir_all(folder.join("blobs")).unwrap();
    keep("a store without its objects");
    std::fs::remove_dir_all(folder).unwrap();
    std::fs::create_dir(folder).unwrap();
    std::fs::write(folder.join("mine.txt"), b"x").unwrap();
    keep("only a file of somebody else");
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

/// AUTO.MCP.MODES.HEADLESS: from the start of the program to its answer to the first `tools/list`, with a small
/// project. The budget is 500 ms; a machine that has other work to do gets twice that, for the best of its starts.
#[test]
#[cfg_attr(debug_assertions, ignore = "the budget is that of an optimised build (cargo test --release)")]
fn a_session_starts_within_twice_its_budget() {
    use std::io::{BufRead, BufReader};
    use std::time::{Duration, Instant};
    fn copy(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let to = to.join(entry.file_name());
            match entry.file_type().unwrap().is_dir() {
                true => copy(&entry.path(), &to),
                false => std::fs::write(to, std::fs::read(entry.path()).unwrap()).unwrap(),
            }
        }
    }
    let pc = Computer::new("start");
    let work = pc.base.join("work");
    copy(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/projects/min.fid"), &work.join("min.fid"));
    pc.approve(&[("work", "export", &work)]);
    let start = || {
        let began = Instant::now();
        let mut command = pc.program(&["mcp", "--headless", "--project", "root:work/min.fid"]);
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
        let mut to = child.stdin.take().unwrap();
        for line in [
            r#"{"id":1,"jsonrpc":"2.0","method":"initialize","params":{"clientInfo":{"name":"t","version":"1"}}}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            r#"{"id":2,"jsonrpc":"2.0","method":"tools/list"}"#,
        ] {
            writeln!(to, "{line}").unwrap();
        }
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines().map(Result::unwrap);
        let answer = lines.find(|l| l.contains(r#""id":2"#)).expect("the session ended without an answer");
        let took = began.elapsed();
        assert!(answer.contains(r#""tools":[{"#), "{answer}");
        drop(to);
        assert!(child.wait().unwrap().success());
        took
    };
    let mut took: Vec<Duration> = (0..7).map(|_| start()).collect();
    took.sort();
    println!("best {:?}, middle {:?}", took[0], took[3]);
    assert!(took[0] < Duration::from_millis(1000), "{took:?}");
}
