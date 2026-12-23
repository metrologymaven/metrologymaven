//! A first project with nothing but the `fid` program (spec nodes `CORE.PRJ.CONT.LIFE` and
//! `AUTO.CLI.TARGET.HEADLESS`): create it, work in it, undo, check the journal, open it again, copy
//! it and close it. Every step is a process of its own, as a user types them.
//!
//! The folders are those of a user (D-131). Only the tests about the settings of an administrator, or with a
//! disk of their own, need a mount namespace and with it Linux. On Windows they have not been run yet.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
mod computer;

use common::{journal_headers, lock_record, text_at};
use computer::*;
use fid_canon::CValue;
use fid_surface::{Envelope, ErrorCode, Outcome};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[test]
fn a_first_project_with_only_the_program() {
    let pc = Computer::new("first");
    let work = pc.base.join("work");
    let create = ["project", "create-project", "--target", "root:work/housing", "--label", "Housing"];

    // This folder is not allowed yet, and the refusal says which ones are.
    for (project, args) in [(None, &create[..]), (Some("root:work/housing"), &["project", "list-elements"])] {
        let (code, message) = pc.refused(project, args);
        assert_eq!(code, ErrorCode::PolicyRefused);
        assert!(message.contains("approved roots: incoming (import), projects (export)"), "{message}");
    }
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
    assert!(code == ErrorCode::PreconditionFailed && message.contains("the project is as it was created"), "{message}");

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

/// The files and folders below `dir`, without those of the program's settings.
fn below(dir: &Path) -> Vec<String> {
    let found = Command::new("find")
        .arg(dir)
        .args(["-mindepth", "1", "-not", "-path", "*/.config*", "-not", "-path", "*/Library*"])
        .output()
        .unwrap();
    let mut found: Vec<String> = String::from_utf8(found.stdout).unwrap().lines().map(str::to_owned).collect();
    found.sort();
    found
}

/// D-131: the first project needs no setting and no administrator.
#[test]
fn a_new_user_needs_no_setup() {
    let pc = Computer::new("no-setup");
    let home = pc.base.join("home");
    let create = ["project", "create-project", "--target", "root:projects/housing", "--label", "Housing"];
    // Looking makes nothing, and says nothing of folders that are not there yet.
    pc.done(None, &[&create[..], &["--dry-run"]].concat());
    let (_, templates) = pc.done(None, &["project", "list-templates"]);
    assert!(items(&templates, "root_errors").is_empty(), "{templates:?}");
    let (_, folders) = pc.done(None, &["settings", "list-folders"]);
    let told: Vec<_> = items(&folders, "folders").iter().map(|f| (text(f, "handle"), text(f, "allowed_by"))).collect();
    assert_eq!(told, [("root:incoming/", "program"), ("root:projects/", "program")].map(|(a, b)| (a.into(), b.into())));
    assert!(below(&home).is_empty() && !home.join(USER_SETTINGS).exists(), "{:?}", below(&home));

    let (_, made) = pc.done(None, &create);
    let ours = home.join("Documents/Metrology Maven");
    assert_eq!(text(&made, "folder"), ours.join("projects/housing").to_str().unwrap());
    assert!(ours.join("projects/housing/format").is_file() && ours.join("incoming").is_dir());
    pc.done(Some("root:projects/housing"), &["project", "create-part", "--label", "Housing"]);
    // A file in the other folder is read.
    std::fs::write(ours.join("incoming/part.json"), r#"{"label":"Lid"}"#).unwrap();
    let from_file = ["project", "create-part", "--params", "root:incoming/part.json"];
    pc.done(Some("root:projects/housing"), &from_file);
}

/// D-131: a user allows a folder, uses it and takes it back, and an administrator can set a limit.
#[cfg(target_os = "linux")]
#[test]
fn a_user_allows_a_folder() {
    let pc = Computer::administered("folders");
    let (work, settings) = (pc.base.join("work"), pc.base.join("home").join(USER_SETTINGS));
    let path = work.join("of 2026");
    let add = |path: &Path, kind: &str| {
        let args = ["settings", "add-folder", "--path", path.to_str().unwrap(), "--kind", kind];
        args.map(str::to_owned)
    };
    fn args(a: &[String]) -> Vec<&str> {
        a.iter().map(String::as_str).collect()
    }
    let adding = add(&path, "export");
    pc.done(None, &[&args(&adding)[..], &["--dry-run"]].concat());
    assert!(!path.exists() && !settings.join("settings.json").exists());
    let (envelope, added) = pc.done(None, &args(&adding));
    assert_eq!(envelope.outcome, Outcome::Committed);
    assert_eq!((text(&added, "handle"), text(&added, "path")), ("root:of-2026/".into(), path.to_str().unwrap().into()));
    // The record is an entry of the user's own journal, and is in the file.
    let entries = journal_headers(&settings.join("catalog-settings"));
    assert_eq!(entries.len(), 1);
    assert_eq!(text_at(&entries[0], &["principal", "kind"]).unwrap(), "script");
    let file = std::fs::read_to_string(settings.join("settings.json")).unwrap();
    assert!(file.contains(r#""added_at":""#) && file.contains(r#""added_by":"script "#), "{file}");

    let create = ["project", "create-project", "--target", "root:of-2026/p", "--label", "P"];
    let (_, made) = pc.done(None, &create);
    assert_eq!(text(&made, "folder"), path.join("p").to_str().unwrap());
    // Those of the program are still there.
    pc.done(None, &["project", "create-project", "--target", "root:projects/q", "--label", "Q"]);

    for (folder, why) in [
        ("/", "whole disk"),
        ("/usr/share/fid", "belongs to the system"),
        (pc.base.join("home").to_str().unwrap(), "home folder"),
        (settings.to_str().unwrap(), "programs keep their settings"),
    ] {
        let (code, message) = pc.refused(None, &args(&add(Path::new(folder), "import")));
        assert!(code == ErrorCode::PolicyRefused && message.contains(why), "{folder}: {message}");
    }

    // Removing deletes nothing.
    let before = below(&path);
    pc.done(None, &["settings", "remove-folder", "--id", "of-2026"]);
    assert_eq!(below(&path), before);
    assert!(pc.refused(Some("root:of-2026/p"), &["project", "list-elements"]).1.contains("not configured"));

    // A list of an administrator's that says nothing of others is a limit.
    pc.approve(&[("team", "export", &work)]);
    let (_, message) = pc.refused(None, &args(&adding));
    for part in ["bus.folder_limit", "/etc/fiducial/settings.json", "only an administrator can change that"] {
        assert!(message.contains(part), "{message}");
    }
    assert!(pc.refused(None, &create).1.contains("approved roots: team (export)"));
    let file = std::fs::read_to_string(pc.settings()).unwrap();
    std::fs::write(pc.settings(), file.replace(r#""values":{"#, r#""values":{"bus.folder_limit":"any","#)).unwrap();
    pc.done(None, &args(&adding));
    // A limit of the administrator's, and a folder outside of it.
    let limit = format!(r#""bus.folder_limit":["{}"]"#, work.display());
    std::fs::write(pc.settings(), file.replace(r#""values":{"#, &format!(r#""values":{{{limit},"#))).unwrap();
    let (code, message) = pc.refused(None, &args(&add(&pc.base.join("in"), "import")));
    assert_eq!(code, ErrorCode::PolicyRefused);
    for part in
        ["only folders in", "bus.folder_limit", "/etc/fiducial/settings.json", "only an administrator can change"]
    {
        assert!(message.contains(part), "{message}");
    }
    pc.done(None, &args(&add(&work.join("in the limit"), "import")));
    // It holds for the folders that were there before too, and those of the program are none of its folders.
    pc.done(Some("root:of-2026/p"), &["project", "list-elements"]);
    pc.refused(Some("root:projects/q"), &["project", "list-elements"]);
    std::fs::write(pc.settings(), file.replace(r#""values":{"#, r#""values":{"bus.folder_limit":"any","#)).unwrap();
    pc.done(Some("root:of-2026/p"), &["project", "list-elements"]);
    pc.done(Some("root:projects/q"), &["project", "list-elements"]);
}

/// What an administrator locks (`PLAT.DEPLOY.MCONF`) holds for the folders of the user too, however it is said and
/// whoever asks, and a mistake in the file opens nothing, also in a session that runs already.
#[cfg(target_os = "linux")]
#[test]
fn no_folder_goes_past_what_an_administrator_locks() {
    let pc = Computer::administered("locked-folders");
    let (work, outside) = (pc.base.join("work"), pc.base.join("in"));
    let user = pc.base.join("home").join(USER_SETTINGS).join("settings.json");
    let rules = |values: &str, locked: &str| {
        let text = format!(r#"{{"format":"fid-settings/2","values":{{{values}}},"locked":{{{locked}}}}}"#);
        pc.administer("settings.json", &text);
    };
    let team = format!(r#""bus.fs_roots":[{{"id":"team","kind":"export","path":"{}"}}]"#, work.display());
    let limit = format!(r#""bus.folder_limit":["{}"]"#, work.display());
    let add = |path: &Path| {
        let args = ["settings", "add-folder", "--path", path.to_str().unwrap(), "--kind", "export"];
        pc.fid(None, &args)
    };
    let not_added = |path: &Path, why: &str| {
        let (_, envelope) = add(path);
        let message = envelope.error.unwrap().message;
        assert!(message.contains(why), "{why}: {message}");
    };
    let create = |place: &str| {
        pc.fid(None, &["project", "create-project", "--target", place, "--label", "P"]).1.error.map(|e| e.message)
    };

    // The user has allowed a folder before the administrator says anything.
    assert_eq!(add(&outside.join("mine")).0, 0);
    assert_eq!(create("root:mine/p"), None);
    let allowed = std::fs::read_to_string(&user).unwrap();

    // The locked list is all there is: nothing is added, and what the user had is not used.
    rules("", &team);
    not_added(&outside, "only an administrator can change");
    not_added(&work.join("more"), "only an administrator can change");
    assert!(create("root:mine/q").is_some());
    assert_eq!(create("root:team/p"), None);

    // A locked limit, whatever the user's own file says about it.
    rules(&team, &limit);
    std::fs::write(&user, allowed.replace(r#""values":{"#, r#""values":{"bus.folder_limit":"any","#)).unwrap();
    not_added(&outside, "only folders in");
    assert!(create("root:mine/q").is_some());
    assert_eq!(add(&work.join("more")).0, 0);
    assert_eq!(create("root:more/p"), None);

    // The user's list itself is locked.
    rules("", r#""bus.own_folders":[]"#);
    not_added(&work, "locked by the administrator");
    let (code, message) = pc.refused(None, &["settings", "remove-folder", "--id", "mine"]);
    assert!(code == ErrorCode::PreconditionFailed && message.contains("locked by the administrator"), "{message}");
    assert!(create("root:mine/q").is_some());

    // A file with a mistake: nothing is opened, by nobody. A session that runs already does not go on with what
    // it had read, and its agent is told no path.
    rules("", &team);
    let mut session = Session::start(&pc, r#"["project.open_project@1","settings.add_folder@1"]"#);
    let open = |session: &mut Session| session.call("project_open_project", r#"{"source":"root:team/p"}"#);
    let opened = open(&mut session);
    assert!(opened.contains(r#""read_only""#), "{opened}");
    for (values, locked, said) in [
        ("", format!(r#"{team},"bus.folder_limt":[]"#), "there is no setting bus.folder_limt"),
        ("", format!(r#"{team},"bus.folder_limit":["work"]"#), "the value of bus.folder_limit in"),
        (r#""bus.folder_limit":["work"]"#, team.clone(), "the value of bus.folder_limit in"),
    ] {
        rules(values, &locked);
        not_added(&work.join("other"), said);
        let why = create("root:team/q").unwrap();
        assert!(why.contains(said) && why.contains("nothing was run"), "{why}");
        for answer in [
            open(&mut session),
            session.call("settings_add_folder", &format!(r#"{{"path":"{}","kind":"export"}}"#, work.display())),
        ] {
            assert!(answer.contains("The machine settings are not used"), "{answer}");
            assert!(!answer.contains(&pc.base.display().to_string()), "{answer}");
        }
    }
    assert!(!work.join("q").exists() && !work.join("other").exists());
}

/// An administrator's limit in the user's own folder: whoever renames that folder and puts a link in its place,
/// or in the place of one above it, does not move the limit.
#[cfg(target_os = "linux")]
#[test]
fn a_link_does_not_move_the_administrators_limit() {
    let pc = Computer::administered("moved-limit");
    let (work, outside) = (pc.base.join("work"), pc.base.join("in"));
    let limit = work.join("team/metrology");
    std::fs::create_dir_all(&limit).unwrap();
    std::fs::create_dir_all(outside.join("metrology")).unwrap();
    let within = |limit: &str| {
        let text = format!(r#"{{"format":"fid-settings/1","values":{{"bus.folder_limit":["{limit}"]}}}}"#);
        std::fs::write(pc.settings(), text).unwrap();
        mode(&pc.settings(), 0o644);
    };
    within(limit.to_str().unwrap());
    let add = |path: &Path| {
        ["settings", "add-folder", "--kind", "export", "--path", path.to_str().unwrap()].map(str::to_owned)
    };
    let refused = |path: &Path| {
        let args = add(path);
        let (code, message) = pc.refused(None, &args.each_ref().map(String::as_str));
        assert_eq!(code, ErrorCode::PolicyRefused, "{message}");
        message
    };
    let added = add(&limit.join("parts"));
    pc.done(None, &added.each_ref().map(String::as_str));
    let project = Some("root:parts/p");
    let create = |name: &str| ["project", "create-project", "--label", "P", "--target", name].map(str::to_owned);
    pc.done(None, &create("root:parts/p").each_ref().map(String::as_str));
    refused(&outside);

    let empty = |folder: &Path| std::fs::read_dir(folder).unwrap().next().is_none();
    for (moved, to) in [(limit.clone(), outside.join("metrology")), (work.join("team"), outside.clone())] {
        let away = moved.with_extension("old");
        std::fs::rename(&moved, &away).unwrap();
        std::os::unix::fs::symlink(&to, &moved).unwrap();
        let link = format!("{} is a link that ", moved.display());
        for path in [&outside, &outside.join("metrology"), &limit, &limit.join("parts"), &limit.join("new")] {
            let message = refused(path);
            assert!(message.contains(&link) && message.contains("bus.folder_limit"), "{message}");
            // Whose doing it can be, and what the administrator writes instead.
            assert!(message.contains(" ID ") || message.contains("everybody"), "{message}");
            assert!(message.contains(&format!("Write the place itself: {}", to.display())), "{message}");
        }
        for args in [&create("root:parts/q"), &create("root:projects/q")] {
            pc.refused(None, &args.each_ref().map(String::as_str));
        }
        pc.refused(project, &["project", "create-part", "--label", "No"]);
        assert!(empty(&outside.join("metrology")));
        std::fs::remove_file(&moved).unwrap();
        std::fs::rename(&away, &moved).unwrap();
        pc.done(project, &["project", "list-elements"]);
    }

    // A link that the system itself has goes on working, where the system shows this user who owns it.
    use std::os::unix::fs::MetadataExt as _;
    let (link, root) = (Path::new("/bin"), std::fs::metadata("/").unwrap());
    if root.uid() == 0 && std::fs::symlink_metadata(link).is_ok_and(|m| m.file_type().is_symlink()) {
        within("/bin");
        let real = std::fs::canonicalize(link).unwrap();
        // In the limit, and then refused for another reason.
        assert!(refused(&real).contains("belongs to the system"));
        assert!(refused(&outside).ends_with("only an administrator can change that"));
    }
}

/// A key that nobody has declared limits nothing. `list-folders` and `doctor` say so.
#[cfg(target_os = "linux")]
#[test]
fn a_misspelled_limit_is_told() {
    let pc = Computer::administered("misspelled");
    let text = r#"{"format":"fid-settings/1","values":{"bus.folder_limits":["/not-there"]}}"#;
    std::fs::write(pc.settings(), text).unwrap();
    mode(&pc.settings(), 0o644);
    let told = "there is no setting bus.folder_limits, so it has no effect; did you mean bus.folder_limit?";
    let notes = |pc: &Computer| format!("{:?}", items(&pc.done(None, &["settings", "list-folders"]).1, "notes"));
    assert!(notes(&pc).contains(told) && notes(&pc).contains("/etc/fiducial/settings.json"), "{}", notes(&pc));
    let doctor = |args: &[&str]| String::from_utf8(pc.program(args).output().unwrap().stderr).unwrap();
    assert!(doctor(&["doctor", "--json"]).contains(told));
    assert!(!doctor(&["doctor", "--help"]).contains(told));
    // An assistant sees it too, and with a slip in the first part of the name.
    std::fs::write(pc.settings(), text.replace("bus.folder_limits", "buss.folder_limit")).unwrap();
    let mut session = Session::start(&pc, r#"["settings.list_folders@1"]"#);
    let list = session.call("settings_list_folders", "{}");
    assert!(list.contains("there is no setting buss.folder_limit") && list.contains("did you mean"), "{list}");
    // The only folder of the limit is not there.
    std::fs::write(pc.settings(), text.replace("bus.folder_limits", "bus.folder_limit")).unwrap();
    let told = "bus.folder_limit names /not-there, and no folder in it is used: it is not there";
    assert!(notes(&pc).contains(told) && doctor(&["doctor", "--json"]).contains(told), "{}", notes(&pc));
    let list = session.call("settings_list_folders", "{}");
    assert!(list.contains("limit is not used") && !list.contains("/not-there"), "{list}");
}

/// A settings file of the user that is damaged: `list-folders` says so and does not show an empty list, and
/// the next folder that is added starts a new one and keeps the damaged file.
#[test]
fn a_damaged_settings_file_has_a_way_out() {
    let pc = Computer::new("damaged");
    let folder = pc.base.join("home").join(USER_SETTINGS);
    let file = folder.join("settings.json");
    std::fs::create_dir_all(&folder).unwrap();
    let path = pc.base.join("work");
    let add = ["settings", "add-folder", "--kind", "export", "--path", path.to_str().unwrap()];
    let whole = r#"{"format":"fid-settings/1","values":{"bus.own_folders":"#;
    let list = r#"{"format":"fid-settings/1","values":{"bus.own_folders":"none","desk.colour":"red"}}"#;
    for damaged in [whole, list] {
        std::fs::write(&file, damaged).unwrap();
        for refused in [&["settings", "list-folders"][..], &["settings", "remove-folder", "--id", "a"]] {
            let (_, message) = pc.refused(None, refused);
            assert!(message.contains("settings.json") && message.contains("fid settings add-folder"), "{message}");
        }
        pc.done(None, &[&add[..], &["--dry-run"]].concat());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), damaged);
        let (_, envelope, messages) = pc.fid_with_messages(None, &add);
        let kept = PathBuf::from(text(&envelope.result.unwrap(), "damaged_settings"));
        assert!(messages.contains("was damaged. It is kept as") && messages.contains("starts anew"), "{messages}");
        assert!(kept.parent() == Some(&folder) && std::fs::read_to_string(&kept).unwrap() == damaged);
        let rows = pc.done(None, &["settings", "list-folders"]).1;
        let ids: Vec<String> = items(&rows, "folders").iter().map(|row| text(row, "id")).collect();
        assert_eq!(ids, ["incoming", "projects", "work"]);
        // What could be read in it stays.
        assert_eq!(std::fs::read_to_string(&file).unwrap().contains("desk.colour"), damaged == list);
        std::fs::remove_file(&file).unwrap();
    }
}

/// The first folder of a user may be a link of their own to a bigger disk. If that is not there, the refusal
/// says it.
#[test]
fn the_first_folder_may_lie_on_another_disk() {
    let pc = Computer::new("bigger-disk");
    let (documents, disk) = (pc.base.join("home/Documents"), pc.base.join("work/disk"));
    std::fs::create_dir_all(&documents).unwrap();
    std::fs::create_dir(&disk).unwrap();
    std::os::unix::fs::symlink(&disk, documents.join("Metrology Maven")).unwrap();
    let create = ["project", "create-project", "--label", "P", "--target", "root:projects/p"];
    let made = pc.done(None, &create).1;
    assert_eq!(text(&made, "folder"), disk.join("projects/p").to_str().unwrap());
    pc.done(Some("root:projects/p"), &["project", "create-part", "--label", "Cover"]);
    std::fs::rename(&disk, pc.base.join("work/away")).unwrap();
    for message in [pc.refused(None, &create).1, pc.refused(Some("root:projects/p"), &["project", "list-elements"]).1] {
        assert!(message.contains("a link to a place that is not there"), "{message}");
    }
}

/// An argument in the encoding of an old program is refused, with its place.
#[cfg(target_os = "linux")]
#[test]
fn an_argument_that_is_no_text_is_refused() {
    use std::os::unix::ffi::OsStrExt as _;
    let pc = Computer::new("no-text");
    let run = |json: bool| {
        let mut command = pc.program(&["project", "create-part", "--label"]);
        command.arg(std::ffi::OsStr::from_bytes(b"Geh\xe4use")).args(json.then_some("--json"));
        command.output().unwrap()
    };
    let (plain, json) = (run(false), run(true));
    assert_eq!((plain.status.code(), json.status.code()), (Some(2), Some(2)));
    let said = String::from_utf8(plain.stderr).unwrap();
    assert!(said.contains("argument 4 is no UTF-8 text") && !said.contains("panicked"), "{said}");
    let error = Envelope::decode(String::from_utf8(json.stdout).unwrap().trim_end().as_bytes()).unwrap().error;
    assert_eq!(error.unwrap().code, ErrorCode::UsageError);
}

/// A session of `fid mcp` that stays open. It ends when it is dropped.
struct Session {
    child: std::process::Child,
    input: Option<std::process::ChildStdin>,
    output: std::io::BufReader<std::process::ChildStdout>,
}

impl Session {
    fn start(pc: &Computer, commands: &str) -> Session {
        Session::start_with(pc, commands, &[])
    }

    fn start_with(pc: &Computer, commands: &str, options: &[&str]) -> Session {
        let mut command = pc.program(&[&["mcp", "--headless", "--agent-name", "claude"], options].concat());
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
        let output = std::io::BufReader::new(child.stdout.take().unwrap());
        let mut session = Session { input: child.stdin.take(), child, output };
        session.ask(HELLO);
        writeln!(session.input.as_mut().unwrap(), "{READY}").unwrap();
        session.call("tools_enable_tools", &format!(r#"{{"commands":{commands}}}"#));
        session
    }

    fn ask(&mut self, line: &str) -> String {
        writeln!(self.input.as_mut().unwrap(), "{line}").unwrap();
        loop {
            let mut answer = String::new();
            assert_ne!(self.output.read_line(&mut answer).unwrap(), 0, "the session has ended");
            if answer.contains(r#""id":"#) {
                return answer;
            }
        }
    }

    fn call(&mut self, tool: &str, args: &str) -> String {
        let params = format!(r#"{{"name":"{tool}","arguments":{args}}}"#);
        self.ask(&format!(r#"{{"id":2,"jsonrpc":"2.0","method":"tools/call","params":{params}}}"#))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        drop(self.input.take());
        let _ = self.child.wait();
    }
}

/// `CORE.PRJ.CONT.LIFE` REQ-014: an assistant that has only `fid` makes a project, and finds and opens it.
#[test]
fn an_assistant_makes_a_project() {
    let pc = Computer::new("assistant");
    let commands = r#"["project.create_project@1","project.list_projects@1","project.open_project@1"]"#;
    let mut session = Session::start(&pc, commands);
    let target = r#"{"target":"root:projects/housing","label":"Housing"}"#;
    let made = session.call("project_create_project", target);
    assert!(made.contains("committed"), "{made}");
    // It is told that its session stays where it is, and the line that starts one in the new project. What to do is
    // a text of the program, and does not count as something that was found in a project.
    let told = |answer: &str| {
        let line = r#"\"args\": [\"mcp\", \"--project\", \"root:projects/housing\"]"#;
        assert!(answer.contains(r#""next":"Your session has not moved"#) && answer.contains(line), "{answer}");
    };
    told(&made);
    let again = session.call("project_create_project", target);
    assert!(again.contains("would_overwrite"), "{again}");
    assert!(session.call("project_list_projects", "{}").contains("Housing"));
    let opened = session.call("project_open_project", r#"{"source":"root:projects/housing"}"#);
    assert!(opened.contains(r#"read_only\":false"#) || opened.contains(r#""read_only":false"#), "{opened}");
    told(&opened);
    // The next program works in it, while the assistant is still there.
    let project = Some("root:projects/housing");
    pc.done(project, &["project", "create-part", "--label", "Cover"]);
    let entries = pc.done(project, &["journal", "list-entries"]).1;
    assert!(format!("{entries:?}").contains("agent"), "the journal names the assistant");
}

/// D-131: a running `fid mcp` uses a folder that it has allowed itself, or another program.
#[test]
fn a_running_session_sees_a_new_folder() {
    let pc = Computer::new("live");
    let commands =
        r#"["settings.add_folder@1","settings.list_folders@1","settings.list_values@1","project.list_templates@1"]"#;
    let mut session = Session::start(&pc, commands);
    let templates =
        |session: &mut Session, root: &str| session.call("project_list_templates", &format!(r#"{{"root":"{root}"}}"#));
    assert!(templates(&mut session, "mine").contains("bad_root"));
    let path = |name: &str| pc.base.join("work").join(name).to_str().unwrap().to_owned();
    let added = session.call("settings_add_folder", &format!(r#"{{"path":"{}","kind":"import"}}"#, path("mine")));
    assert!(added.contains("root:mine/") && added.contains("agent claude of "), "{added}");
    let used = templates(&mut session, "mine");
    assert!(used.contains("unnamed_folders") && !used.contains("bad_root"), "{used}");

    // Another program adds one meanwhile, and takes the first one away.
    pc.done(None, &["settings", "add-folder", "--path", &path("theirs"), "--kind", "import"]);
    let used = templates(&mut session, "theirs");
    assert!(used.contains("unnamed_folders") && !used.contains("bad_root"), "{used}");
    pc.done(None, &["settings", "remove-folder", "--id", "mine"]);
    assert!(templates(&mut session, "mine").contains("bad_root"));
    let list = session.call("settings_list_folders", "{}");
    assert!(list.contains("theirs") && list.contains("script ") && !list.contains("root:mine/"), "{list}");
    // It works with the handles, and is told no path (D-101).
    assert!(!list.contains(&pc.base.display().to_string()) && list.contains("not shown to an agent"), "{list}");
    let settings = session.call("settings_list_values", "{}");
    assert!(settings.contains("theirs") && !settings.contains(&pc.base.display().to_string()), "{settings}");
}

/// A second session can only read the project that the first one has open. The user's folders are none of the
/// project, so it still allows one and takes it back.
#[test]
fn a_session_that_only_reads_still_allows_folders() {
    let pc = Computer::new("second-session");
    pc.done(None, &["project", "create-project", "--target", "root:projects/p", "--label", "P"]);
    let commands = r#"["settings.add_folder@1","settings.remove_folder@1","project.create_part@1","project.create_project@1","project.open_project@1"]"#;
    let project = ["--project", "root:projects/p"];
    let _first = Session::start_with(&pc, commands, &project);
    let mut second = Session::start_with(&pc, commands, &project);
    assert!(second.call("project_create_part", r#"{"label":"No"}"#).contains("project_locked"));
    let args = format!(r#"{{"path":"{}","kind":"import"}}"#, pc.base.join("in").display());
    let added = second.call("settings_add_folder", &args);
    assert!(added.contains("committed") && added.contains("root:in/"), "{added}");
    let removed = second.call("settings_remove_folder", r#"{"id":"in"}"#);
    assert!(removed.contains("committed"), "{removed}");
    // Nor is another project.
    let made = second.call("project_create_project", r#"{"target":"root:projects/q","label":"Q"}"#);
    assert!(made.contains("root:projects/q") && !made.contains("read-only"), "{made}");
    let opened = second.call("project_open_project", r#"{"source":"root:projects/q"}"#);
    assert!(opened.contains("branches"), "{opened}");
    assert!(second.call("project_create_part", r#"{"label":"No"}"#).contains("project_locked"));
}

/// A session that has changed the user's settings does not keep them from the others, and no change is lost:
/// neither one after the other nor of several programs at once.
#[test]
fn an_open_session_leaves_the_settings_to_others() {
    let pc = Computer::new("shared-settings");
    let settings = pc.base.join("home").join(USER_SETTINGS);
    let mut session = Session::start(&pc, r#"["settings.add_folder@1"]"#);
    let path = |name: &str| pc.base.join("work").join(name).to_str().unwrap().to_owned();
    let session_adds = |session: &mut Session, name: &str| {
        let args = format!(r#"{{"path":"{}","kind":"import"}}"#, path(name));
        let answer = session.call("settings_add_folder", &args);
        assert!(answer.contains("committed"), "{answer}");
    };
    let other_adds = |name: &str| {
        pc.done(None, &["settings", "add-folder", "--kind", "import", "--path", &path(name)]);
    };
    let stored = || std::fs::read_to_string(settings.join("settings.json")).unwrap();
    let has = |names: &[&str]| {
        let stored = stored();
        assert!(names.iter().all(|n| stored.contains(&format!(r#""id":"{n}""#))), "{names:?}: {stored}");
    };
    session_adds(&mut session, "a");
    other_adds("b");
    has(&["a", "b"]);
    session_adds(&mut session, "c");
    other_adds("d");
    has(&["a", "b", "c", "d"]);
    let entries = journal_headers(&settings.join("catalog-settings"));
    let who: Vec<String> = entries.iter().map(|e| text_at(e, &["principal", "kind"]).unwrap()).collect();
    assert_eq!(who.iter().filter(|w| *w == "agent").count(), 2, "{who:?}");
    assert_eq!(who.iter().filter(|w| *w == "script").count(), 2, "{who:?}");

    // At once: each adds to the same list.
    std::thread::scope(|scope| {
        for n in 0..4 {
            let pc = &pc;
            scope.spawn(move || {
                let path = pc.base.join("work").join(format!("f{n}"));
                pc.done(None, &["settings", "add-folder", "--kind", "import", "--path", path.to_str().unwrap()]);
            });
        }
        session_adds(&mut session, "e");
    });
    has(&["a", "b", "c", "d", "e", "f0", "f1", "f2", "f3"]);
}

/// `CORE.PRJ.TPL.PKG` AC-3: the templates of the approved import folders, each with its verdict.
#[test]
fn the_templates_of_the_approved_folders_are_listed() {
    let pc = Computer::new("templates");
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/core/prj/tpl/pkg");
    let list = ["project", "list-templates"];
    assert!(items(&pc.done(None, &list).1, "templates").is_empty(), "no folder is there");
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
#[cfg(target_os = "linux")]
#[test]
fn a_creation_without_room_leaves_nothing() {
    let pc = Computer::administered("full");
    let work = pc.base.join("work");
    pc.approve(&[("work", "export", &work)]);
    // `tmpfs` as the source: without one, `mount` repeats the options the folder has, and the `uid=` among
    // them is refused to a user who is not root. For the same reason nothing is mounted again.
    let script = r#"
        mount --bind "$1/etc" /etc || exit 90
        create() { "$2" project create-project --target root:work/p --label P --json; echo "exit $?"; }
        mount -t tmpfs -o ro tmpfs "$1/work" && create "$@" && umount "$1/work" || exit 91
        mount -t tmpfs -o size=64m tmpfs "$1/work" && head -c 65412k /dev/zero > "$1/work/filler" || exit 92
        create "$@"
        ls -A "$1/work"
        rm "$1/work/filler"
        create "$@"
        ls -A "$1/work"
        "$2" journal verify-chain --project root:work/p --json; echo "exit $?"
        cat /dev/zero > "$1/work/filler" 2> /dev/null
        "$2" project create-part --label No --project root:work/p --json; echo "exit $?"
        rm "$1/work/filler"
        "$2" project create-part --label Yes --project root:work/p --json; echo "exit $?"
    "#;
    let out = Command::new("unshare")
        .args(pc.unshare.unwrap())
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
    let [read_only, four, full, one, filler, made, zero, p, checked, zero_too, no_part, not_zero, part, zero_again] =
        lines[..]
    else {
        panic!("{text}\n{}", String::from_utf8_lossy(&out.stderr))
    };
    assert_eq!((code(read_only), four), (Some(ErrorCode::PreconditionFailed), "exit 4"));
    assert_eq!((code(full), one, filler), (Some(ErrorCode::InternalError), "exit 1", "filler"));
    assert_eq!((code(made), zero, p), (None, "exit 0", "p"));
    assert_eq!((code(checked), zero_too), (None, "exit 0"));
    let said = |line: &str| Envelope::decode(line.as_bytes()).unwrap().error.unwrap().message;
    // Each says what to do, and whether something is there now.
    assert!(said(full).contains("make room on it") && said(full).contains("Nothing was saved"), "{}", said(full));
    assert_ne!(not_zero, "exit 0", "{no_part}");
    assert!(said(no_part).contains("make room on it") && said(no_part).contains(" saved"), "{}", said(no_part));
    assert_eq!((code(part), zero_again), (None, "exit 0"));
}

/// The machine settings count only if nobody else can change them, and the refusal says that, not that
/// a folder is missing from them (D-101).
#[cfg(target_os = "linux")]
#[test]
fn machine_settings_that_others_can_change_approve_nothing() {
    let pc = Computer::administered("others");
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
    told(&["--project", "root:work/part"], 3, &["root:work is no allowed folder", "fid settings list-folders"]);
    told(&["--project", "root:projects/part"], 4, &["root:projects/, ", "is not there", CREATE]);
    let work = pc.base.join("work");
    pc.approve(&[("work", "export", &work)]);
    told(&["--project", "root:wrok/part"], 3, &["root:wrok is no allowed folder", "fid settings list-folders"]);
    told(&["--project", "root:work/part"], 4, &["root:work/part is no project", CREATE]);
    std::fs::create_dir(work.join("notes")).unwrap();
    told(&["--project", "root:work/notes"], 4, &["root:work/notes is no project", CREATE]);
    pc.approve(&[("work", "export", &work), ("usb", "export", &pc.base.join("unplugged"))]);
    told(
        &["--project", "root:usb/part"],
        4,
        &["root_missing", "the folder of root:usb/", "cannot be reached", "its drive"],
    );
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
#[cfg(target_os = "linux")]
#[test]
fn an_invalid_setting_of_what_to_do_without_an_app_is_told() {
    let pc = Computer::administered("first-setting");
    let write = |path: &Path, value: &str| {
        let values = format!(r#"{{"mcp.app_closed_action":"{value}","view.other":1}}"#);
        std::fs::write(path, format!(r#"{{"format":"fid-settings/1","values":{values}}}"#)).unwrap();
        mode(path, 0o644);
    };
    let user = pc.base.join("home").join(USER_SETTINGS);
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
#[cfg(target_os = "linux")]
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
#[cfg(target_os = "linux")]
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
    // The change to a copy of the project, and the cause.
    let cases = [
        ("rm -r $p/tmp $p/kernels", String::new()),
        ("rm -r $p/blobs", "part_missing: the folder `blobs`".to_owned()),
        ("rm $p/project.db", "part_missing: the file `project.db`".to_owned()),
        ("rm $p/format", "part_missing: the file `format`".to_owned()),
        (": > $p/project.db", "part_missing: the file `project.db` of the project is empty".to_owned()),
        ("truncate -s -1 $p/project.db", "schema_invalid: ".to_owned()),
        ("truncate -s 8192 $p/project.db; rm -r $p/kernels", "schema_invalid: ".to_owned()),
        ("echo x > $p/format", "format_invalid: ".to_owned()),
        ("sed -i s/layout@2/layout@3/ $p/format", "layout_too_new: ".to_owned()),
        ("rm -r $p/*", "not_a_project: ".to_owned()),
        ("echo x > $p/project.db-journal", "leftover_journal: the file project.db-journal".to_owned()),
        ("chmod 0 $p/format", format!("{may_not} read the file `format`")),
        ("chmod 0 $p/blobs", format!("{may_not} read the folder `blobs`")),
        ("chmod 0 $p/project.db", format!("{may_not} write the file `project.db`")),
        ("chmod 555 $p", format!("{may_not} write the project folder")),
        ("chmod 0 $p", format!("{may_not} read the project folder")),
    ];
    if std::os::unix::fs::MetadataExt::uid(&std::fs::metadata("/proc/self").unwrap()) == 0 {
        // Root may open everything.
        pc.start = "exec setpriv --reuid 65534 --regid 65534 --clear-groups";
    }
    for (i, (change, cause)) in cases.iter().enumerate() {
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
        ("root:in/none.json", "there is no file root:in/none.json"),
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

    let recent = c.base.join("home").join(USER_SETTINGS).join("recent-projects.json");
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
            "project.show_uses" => &["--ids", &points],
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
    assert_eq!(reads, 7);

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
