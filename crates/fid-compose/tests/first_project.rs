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

use common::{journal_headers, lock_record, temp_dir, text_at};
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
            for part in expected.iter().chain(&["the project is locked", "delete the file `lock`"]) {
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

    // Adopting what an agent did needs a person, and the command line says so.
    pc.done(None, &["project", "create-project", "--target", "root:work/adopt", "--label", "A"]);
    let none = format!("sha256:{}", "0".repeat(64));
    let promote = ["journal", "promote-branch", "--source", "agent/x/1", "--target", "main", "--source-head", &none];
    let promote = [&promote[..], &["--target-head", &none, "--diff", &none]].concat();
    let (code, message) = pc.refused(Some("root:work/adopt"), &promote);
    assert!(code == ErrorCode::PolicyRefused && message.contains("confirmation of a person"), "{message}");
    assert!(message.contains(GUIDE), "{message}");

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
        ("sed -i s/layout@1/layout@2/ $p/format", false, "layout_too_new: ".to_owned()),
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

/// `CORE.STO.SET` AC-1, AC-4 and AC-6 with the settings that the program has, and `CORE.STO.PRIV`.
#[test]
fn a_user_reads_and_changes_settings() {
    let c = Computer::new("settings");
    let work = c.base.join("work");
    c.approve(&[("work", "export", &work)]);
    let file = c.base.join("home/.config/fiducial/settings.json");
    let project = "root:work/p";
    c.done(None, &["project", "create-project", "--target", project, "--label", "P"]);
    let row = |project: Option<&str>, key: &str| {
        let (_, rows) = c.done(project, &["settings", "list-values", "--prefix", key]);
        let CValue::Arr(rows) = rows else { panic!("{rows:?}") };
        assert_eq!(rows.len(), 1, "{rows:?}");
        let CValue::Obj(row) = &rows[0] else { panic!("{rows:?}") };
        (row["value"].clone(), text(&rows[0], "source_scope"))
    };
    let (default, scope) = row(None, "report.grid_pitch");
    assert_eq!(scope, "default");
    assert!(!file.exists(), "a read writes nothing");

    // What the user wrote by hand stays, and is read.
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, r#"{"format":"fid-settings/1","values":{"stats.catalog_path":7}}"#).unwrap();
    let entries = journal_headers(&work.join("p")).len();
    let set = ["settings", "set-value", "--key", "journal.activity_log_keep", "--scope", "user", "--value", "7"];
    let (changed, result) = c.done(Some(project), &set);
    assert_eq!(changed.outcome, Outcome::Committed);
    assert_eq!(text(&result, "scope"), "user");
    for project in [None, Some(project)] {
        assert_eq!(row(project, "journal.activity_log_keep"), (CValue::Num(7.0), "user".to_owned()));
    }
    let stored = std::fs::read_to_string(&file).unwrap();
    assert!(stored.contains(r#""stats.catalog_path":7"#) && stored.contains("activity_log_keep"), "{stored}");
    // The entry is in the user's journal and not in the project's.
    assert_eq!(journal_headers(&work.join("p")).len(), entries);
    assert_eq!(journal_headers(&file.with_file_name("catalog-settings")).len(), 1);

    // AC-3: a value that does not fit is not used, and the user is told.
    let (code, _, messages) = c.fid_with_messages(None, &["settings", "list-values", "--prefix", "stats."]);
    assert_eq!(code, 0);
    assert!(messages.contains("stats.catalog_path") && messages.contains("not used"), "{messages}");
    c.done(None, &["settings", "reset-value", "--key", "stats.catalog_path", "--scope", "user"]);
    c.done(None, &["settings", "reset-value", "--key", "journal.activity_log_keep", "--scope", "user"]);
    assert_eq!(row(None, "report.grid_pitch"), (default, "default".to_owned()));
    assert!(!std::fs::read_to_string(&file).unwrap().contains("activity_log_keep"));

    // What is refused changes nothing.
    let before = std::fs::read(&file).unwrap();
    let journal = journal_headers(&file.with_file_name("catalog-settings")).len();
    let set = |command: &str, key: &str, scope: &str, value: &str| {
        c.refused(None, &["settings", command, "--key", key, "--scope", scope, "--value", value])
    };
    for (command, key, scope, value, expected) in [
        ("set-value", "bus.fs_roots", "machine", "[]", "admin_setting"),
        ("set-value", "journal.activity_log_keep", "machine", "7", "scope_not_writable"),
        ("set-value", "journal.activity_log_keep", "user", "-1", "validation"),
        ("set-value", "report.grid_pitch", "machine", "1", "scope_not_allowed"),
        ("set-value", "no.such_key", "user", "1", "unknown_key"),
        ("set-value", "privacy.telemetry_consent", "user", "true", "settings.set_telemetry_consent@1"),
        ("set-admin-value", "bus.fs_roots", "machine", "[]", "unknown command"),
    ] {
        let (_, message) = set(command, key, scope, value);
        assert!(message.contains(expected), "{command} {key} {scope}: {message}");
    }
    let (_, message) = c.refused(None, &["settings", "set-telemetry-consent", "--consent", "true"]);
    assert!(message.contains("may not invoke"), "{message}");
    assert_eq!(std::fs::read(&file).unwrap(), before);
    assert_eq!(journal_headers(&file.with_file_name("catalog-settings")).len(), journal);
    let (_, privacy) = c.done(None, &["settings", "show-privacy"]);
    let CValue::Obj(privacy) = privacy else { panic!("{privacy:?}") };
    assert_eq!(privacy["consent"], CValue::Bool(false));
}

/// The reads of a project that has something in it, and those that need none.
#[test]
fn a_user_looks_into_a_project() {
    let c = Computer::new("reads");
    let work = c.base.join("work");
    c.approve(&[("work", "export", &work)]);
    let p = "root:work/p";
    c.done(None, &["project", "create-project", "--target", p, "--label", "P"]);
    let project = Some(p);
    let id = |field: &str, args: &[&str]| text(&c.done(project, args).1, field);
    let part = id("part", &["project", "create-part", "--label", "Housing"]);
    let revision = id("revision", &["project", "create-revision", "--part", &part, "--label", "A"]);
    let plan = id("plan", &["project", "create-plan", "--revision", &revision]);
    let run = id("run", &["project", "create-run", "--plan", &plan, "--revision", &revision]);
    id("stage", &["project", "add-stage", "--run", &run, "--label", "1"]);
    let corners = "0 0 0; 100 0 0; 100 50 0.012; 0 50 0";
    let points = ["geo", "create-point-set", "--name", "Top", "--unit", "mm", "--coordinates", corners];
    let points = id("element", &points);
    let plane = id("element", &["fit", "ls-plane", "--element", &points, "--name", "A"]);
    let entries = journal_headers(&work.join("p")).len();

    // What was computed from what.
    let edges = |element: &str| {
        let found = c.done(project, &["project", "show-dependencies", "--element", element]).1;
        let ids = |key: &str| match &found {
            CValue::Obj(o) => o[key].clone(),
            _ => panic!("{found:?}"),
        };
        (ids("dependencies"), ids("dependents"))
    };
    let (none, of) = (CValue::Arr(Vec::new()), |id: &str| CValue::Arr(vec![CValue::Str(id.to_owned())]));
    assert_eq!(edges(&plane), (of(&points), none.clone()));
    assert_eq!(edges(&points), (none, of(&plane)));
    let unknown = "018f3a10-0000-7000-8000-000000000001";
    // The bus knows by the schema that this names an element, and refuses before the command runs.
    let (code, message) = c.refused(project, &["project", "show-dependencies", "--element", unknown]);
    assert!(code == ErrorCode::ValidationError && message.contains("no entity with this ID exists"), "{message}");

    // The points, by what they are and by what is near.
    let described = c.done(project, &["geo", "describe-element", "--element", &points]).1;
    assert_eq!(text(&described, "kind"), "PointSet");
    // Where a frame lies, by its name.
    let moved = ["--translate", "10mm", "--translate", "0mm", "--translate", "0mm"];
    c.done(project, &[&["align", "create-frame", "--mode", "nested", "--name", "Table"][..], &moved].concat());
    let entries = entries + 1;
    let between = |from: &str, to: &str| ["geo", "resolve-transform", "--from", from, "--to", to].map(str::to_owned);
    let ask = |ends: [String; 6]| c.fid(project, &ends.each_ref().map(String::as_str));
    let table = format!("{:?}", ask(between("Table", "world")).1.result.unwrap());
    assert!(table.contains(r#"Str("0.01")"#), "{table}");
    let (code, none) = ask(between("Table", "Chair"));
    assert_eq!((code, none.error.unwrap().code), (4, ErrorCode::NotFound));
    let near = |args: &[&str]| c.done(project, &[&["geo"], args, &["--element", &points]].concat()).1;
    let at = "[0.001,0,0]";
    for found in [
        near(&["query-knn", "--k", "1", "--points", at]),
        near(&["query-radius", "--radius", "5mm", "--points", at]),
        near(&[&["query-box"][..], &["--min", "-1mm"].repeat(3), &["--max", "1mm"].repeat(3)].concat()),
    ] {
        let found = format!("{found:?}");
        assert!(found.contains("Num(0.0)") && !found.contains("Num(2.0)"), "{found}");
    }
    assert_eq!(c.refused(project, &["geo", "describe-element", "--element", unknown]).0, ErrorCode::ValidationError);
    assert_eq!(
        text(
            &c.done(None, &["geo", "convert-units", "--text", "1.5", "--unit", "in", "--to-unit", "mm"]).1,
            "formatted"
        ),
        "38.100000"
    );

    // Nothing is aligned, filed or running yet.
    let found = c.done(project, &["align", "list-alignments"]).1;
    assert_eq!(found, CValue::Arr(Vec::new()));
    assert_eq!(c.refused(project, &["align", "get-alignment", "--id", unknown]).0, ErrorCode::ValidationError);
    assert!(items(&c.done(project, &["request", "list-requests"]).1, "requests").is_empty());
    let (_, listed, messages) = c.fid_with_messages(None, &["job", "list-jobs"]);
    assert!(items(&listed.result.unwrap(), "jobs").is_empty());
    assert!(messages.contains("no command of this version runs in the background yet"), "{messages}");
    // The results catalog takes the handle that all commands take.
    let register = c.done(None, &["stats", "register-catalog", "--project", p]).1;
    assert_eq!(text(&register, "status"), "registered");
    for command in ["show-status", "wait-job"] {
        assert_eq!(c.refused(project, &["job", command, "--job", unknown]).0, ErrorCode::NotFound, "{command}");
    }
    assert_eq!(journal_headers(&work.join("p")).len(), entries, "a read adds no entry");
}

/// The bytes of every file below `folder`, by path.
fn bytes_below(folder: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
    let mut all = std::collections::BTreeMap::new();
    let mut open = vec![folder.to_path_buf()];
    while let Some(folder) = open.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                open.push(path);
            } else {
                all.insert(path.clone(), std::fs::read(path).unwrap());
            }
        }
    }
    all
}

/// A client asks its user by the class of a command (CONSTITUTION, "Truthful tools"): what calls itself a read
/// changes no byte of the project or of the list of recent projects. A new read has to be added here.
#[test]
fn a_read_of_the_project_commands_writes_nothing() {
    let c = Computer::new("read-only");
    let work = c.base.join("work");
    c.approve(&[("work", "export", &work), ("in", "import", &c.base.join("in"))]);
    let p = "root:work/p";
    let project = Some(p);
    c.done(None, &["project", "create-project", "--target", p, "--label", "P"]);
    let id = |field: &str, args: &[&str]| text(&c.done(project, args).1, field);
    let part = id("part", &["project", "create-part", "--label", "Housing"]);
    let revision = id("revision", &["project", "create-revision", "--part", &part, "--label", "A"]);
    let plan = id("plan", &["project", "create-plan", "--revision", &revision]);
    let run = id("run", &["project", "create-run", "--plan", &plan, "--revision", &revision]);
    id("stage", &["project", "add-stage", "--run", &run, "--label", "1"]);
    let points = ["geo", "create-point-set", "--name", "Top", "--unit", "mm", "--coordinates", "0 0 0; 1 0 0"];
    let points = id("element", &points);

    let recent = c.base.join("home/.config/fiducial/recent-projects.json");
    // A reader of a project makes two files of SQLite's own: a log, which stays empty, and an index of the log.
    let state = || {
        let mut files = bytes_below(&work);
        files.retain(|path, bytes| {
            !(path.ends_with("project.db-shm") || path.ends_with("project.db-wal") && bytes.is_empty())
        });
        (files, std::fs::read(&recent).unwrap())
    };
    let mut reads = 0;
    for def in fid_project_cmd::command_defs().unwrap() {
        if def.side_effect != fid_types::SideEffect::R0 {
            continue;
        }
        let args: &[&str] = match def.id.as_str() {
            "project.list_projects" | "project.list_elements" | "project.list_stages" | "project.list_templates" => &[],
            "project.describe_element" => &["--id", &points],
            "project.show_value" => &["--id", &points],
            other => panic!("{other} calls itself a read: add its parameters here"),
        };
        let (domain, verb) = def.id.split_once('.').unwrap();
        let before = state();
        c.done(project, &[&[domain, &verb.replace('_', "-")], args].concat());
        let after = state();
        let changed = after.0.iter().filter(|(path, bytes)| before.0.get(*path) != Some(*bytes)).map(|(path, _)| path);
        let gone = before.0.keys().filter(|path| !after.0.contains_key(*path));
        assert!(before == after, "{} changed {:?}", def.id, changed.chain(gone).collect::<Vec<_>>());
        reads += 1;
    }
    assert_eq!(reads, 6);

    // These two write, and say so. The project that the first one names can be the one in use.
    let of = |id: &str| fid_project_cmd::command_defs().unwrap().into_iter().find(|d| d.id == id).unwrap();
    for (command, args) in [("open-project", &["--source", p][..]), ("close-project", &[])] {
        let before = state();
        let (done, _) = c.done(project, &[&["project", command], args].concat());
        // The journal in use gets no entry, so there is none to name.
        assert_eq!(done.outcome, Outcome::Computed, "{done:?}");
        assert!(before != state(), "{command}");
        assert_eq!(of(&format!("project.{}", command.replace('-', "_"))).side_effect, fid_types::SideEffect::W1);
    }
}
