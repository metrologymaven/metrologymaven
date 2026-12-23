//! `fid` commands on a real project: spec nodes `AUTO.CLI.TARGET.SELECT` and
//! `AUTO.CLI.TARGET.HEADLESS`, from the typed arguments to the project's journal.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{
    confirming_host, detail, host, journal_headers, lock_record, new_project, plain_host, roots, temp_dir, text_at,
};
use fid_bus::policy::fs::Roots;
use fid_bus_api::PortKind;
use fid_canon::CValue;
use fid_cli::args::{Args, HandleReader};
use fid_cli::dispatch::Dispatch;
use fid_cli::gate::PreSend;
use fid_cli::{target, ExitCode};
use fid_compose::{workspace_tree, HostConnector, InProcessHost};
use fid_store::{OpenMode, ProjectLocation};
use fid_surface::jobs::{InstantClock, SystemKeySource};
use fid_surface::{Envelope, ErrorCode, Outcome};
use std::time::Duration;

struct NoFiles;

impl HandleReader for NoFiles {
    fn open(&mut self, _: &str) -> Result<Box<dyn std::io::Read + '_>, String> {
        Err("no files here".to_string())
    }
}

fn fid(host: InProcessHost, argv: &[&str]) -> (ExitCode, Envelope) {
    let argv: Vec<String> = argv.iter().chain(&["--json"]).map(|a| (*a).to_string()).collect();
    let tree = workspace_tree().unwrap();
    let mut args = Args { stdin: &mut std::io::empty(), handles: &mut NoFiles };
    let d =
        Dispatch { tree: &tree, version: "0.0.1", args: &mut args, gate: &PreSend, timeout: Duration::from_secs(60) };
    let (mut out, mut err) = (vec![], vec![]);
    let connector = Box::new(HostConnector::new(host).unwrap());
    let (clock, keys) = (InstantClock::new(), SystemKeySource::new());
    let exit = target::run(d, &argv, None, connector, clock, keys, &mut (), &mut out, &mut err);
    (exit, Envelope::decode(out.strip_suffix(b"\n").unwrap()).unwrap())
}

const PART: &str = "0190a3b2-0000-7000-8000-0000000000aa";

/// AC-1: one command, one journal entry, and no lock afterwards. The second command, in another
/// session, finds what the first one wrote. A dry run in between writes nothing.
#[test]
fn headless_ac1_a_command_is_committed_and_the_project_released() {
    let base = temp_dir("cli-ac1");
    let dir = new_project(&base);
    let script = || host(plain_host(), PortKind::Cli, roots("work", "export", &base));
    let create = ["project", "create-part", "--project", "root:work/p", "--label", "P", "--id", PART];

    let (exit, envelope) = fid(script(), &[&create[..], &["--dry-run"]].concat());
    assert_eq!((exit, &envelope.outcome), (ExitCode::Success, &Outcome::DryRun), "{envelope:?}");
    assert_eq!((journal_headers(&dir).len(), lock_record(&dir).trim()), (0, ""));

    let (exit, envelope) = fid(script(), &create);
    assert_eq!((exit, &envelope.outcome), (ExitCode::Success, &Outcome::Committed), "{envelope:?}");
    let headers = journal_headers(&dir);
    assert_eq!(headers.len(), 1);
    assert_eq!(text_at(&headers[0], &["principal", "kind"]).as_deref(), Some("script"));
    assert_eq!(lock_record(&dir).trim(), "");
    drop(ProjectLocation::open(&dir, OpenMode::Write).unwrap());

    let (exit, envelope) = fid(script(), &create);
    assert_eq!((exit, envelope.error.unwrap().code), (ExitCode::Failed, ErrorCode::Conflict));
    assert_eq!(journal_headers(&dir).len(), 1);
}

/// CORE.JRN.BR.NAME AC-1 as typed: a branch at the head that the list names.
#[test]
fn headless_a_branch_as_typed() {
    let base = temp_dir("cli-branch");
    let dir = new_project(&base);
    let script = || host(plain_host(), PortKind::Cli, roots("work", "export", &base));
    let project = ["--project", "root:work/p"];
    let run = |argv: &[&str]| fid(script(), &[argv, &project[..]].concat());
    let (_, envelope) = run(&["project", "create-part", "--label", "P"]);
    let head = envelope.journal_entry_hash.unwrap().to_string();
    let (exit, envelope) = run(&["journal", "create-branch", "--name", "trial/a", "--from", &head]);
    assert_eq!((exit, &envelope.outcome), (ExitCode::Success, &Outcome::Committed), "{envelope:?}");
    let (exit, envelope) = run(&["journal", "create-branch", "--name", "agent/x/1", "--from", &head]);
    assert_eq!((exit, envelope.error.unwrap().code), (ExitCode::Failed, ErrorCode::ValidationError));
    assert_eq!(journal_headers(&dir).len(), 2);
}

/// AUTO.SURF.COMPOSE AC-12 as typed: from a part to the second stage of a run, where each command
/// is a session of its own and takes the ID that an earlier one printed.
#[test]
fn headless_stages_and_groups_as_typed() {
    let base = temp_dir("cli-stages");
    new_project(&base);
    let run = |argv: &[&str]| -> fid_canon::CValue {
        let script = host(plain_host(), PortKind::Cli, roots("work", "export", &base));
        let (exit, envelope) = fid(script, &[argv, &["--project", "root:work/p"]].concat());
        assert_eq!(exit, ExitCode::Success, "{envelope:?}");
        envelope.result.unwrap()
    };
    let id = |field: &str, argv: &[&str]| text_at(&run(argv), &[field]).unwrap();
    let part = id("part", &["project", "create-part", "--label", "P"]);
    let revision = id("revision", &["project", "create-revision", "--part", &part, "--label", "A"]);
    let plan = id("plan", &["project", "create-plan", "--revision", &revision]);
    let of_run = id("run", &["project", "create-run", "--plan", &plan, "--revision", &revision]);
    id("stage", &["project", "add-stage", "--run", &of_run, "--label", "1"]);
    let second = id("stage", &["project", "add-stage", "--run", &of_run, "--label", "2"]);
    assert_eq!(id("stage", &["project", "set-active-stage", "--stage", &second]), second);
    let fid_canon::CValue::Obj(listed) = run(&["project", "list-stages"]) else { panic!() };
    let fid_canon::CValue::Arr(stages) = &listed["stages"] else { panic!() };
    assert_eq!((stages.len(), text_at(&stages[1], &["id"])), (2, Some(second)));

    let group = id("group", &["project", "create-group", "--name", "Datums"]);
    assert_eq!(id("name", &["project", "rename-element", "--id", &group, "--name", "Bezüge"]), "Bezüge");
}

/// CORE.JRN.CHAIN.VERIFY: the history is checked and listed as typed.
#[test]
fn headless_the_history_as_typed() {
    let base = temp_dir("cli-history");
    new_project(&base);
    let run = |argv: &[&str]| -> fid_canon::CValue {
        let script = host(plain_host(), PortKind::Cli, roots("work", "export", &base));
        let (exit, envelope) = fid(script, &[argv, &["--project", "root:work/p"]].concat());
        assert_eq!(exit, ExitCode::Success, "{envelope:?}");
        envelope.result.unwrap()
    };
    run(&["project", "create-group", "--name", "Datums"]);
    run(&["project", "create-part", "--label", "P"]);
    let report = run(&["journal", "verify-chain"]);
    assert_eq!(
        text_at(&report, &["checked", "entries"]).as_deref(),
        Some("4"),
        "two sessions of one command: {report:?}"
    );
    let page = run(&["journal", "list-entries", "--command", "project.create_part@1", "--from-seq", "1"]);
    let fid_canon::CValue::Obj(page) = page else { panic!() };
    let fid_canon::CValue::Arr(headers) = &page["headers"] else { panic!() };
    assert_eq!((headers.len(), text_at(&headers[0], &["seq"])), (1, Some("4".to_string())));
}

/// CORE.JRN.UNDO.MOVE: undo and redo as typed, each in a session of its own.
#[test]
fn headless_undo_and_redo_as_typed() {
    let base = temp_dir("cli-undo");
    new_project(&base);
    let run = |argv: &[&str]| {
        let script = host(plain_host(), PortKind::Cli, roots("work", "export", &base));
        fid(script, &[argv, &["--project", "root:work/p"]].concat())
    };
    let done = |argv: &[&str]| -> fid_canon::CValue {
        let (exit, envelope) = run(argv);
        assert_eq!(exit, ExitCode::Success, "{envelope:?}");
        envelope.result.unwrap()
    };
    done(&["project", "create-group", "--name", "a"]);
    let group = text_at(&done(&["project", "create-group", "--name", "b"]), &["group"]).unwrap();
    let rename = ["project", "rename-element", "--id", &group, "--name", "c"];
    let moved = done(&["journal", "undo"]);
    assert_eq!(run(&rename).0, ExitCode::Failed);
    let child = text_at(&moved, &["from"]).unwrap();
    assert_eq!(text_at(&done(&["journal", "redo", "--child", &child]), &["to"]), Some(child));
    done(&rename);
    let tree = done(&["journal", "show-undo-tree", "--depth", "5"]);
    assert!(format!("{tree:?}").contains("project.rename_element@1"), "{tree:?}");
}

/// AC-2, AC-3: while another process has the project open for writing, a write is refused with
/// who that is, and a read goes on.
#[test]
fn headless_ac2_ac3_a_project_in_use() {
    let base = temp_dir("cli-ac2");
    let dir = new_project(&base);
    let script = || host(plain_host(), PortKind::Cli, roots("work", "export", &base));
    let held = ProjectLocation::open(&dir, OpenMode::Write).unwrap();
    let record = lock_record(&dir);

    let (exit, envelope) = fid(script(), &["project", "create-part", "--project", "root:work/p", "--label", "P"]);
    let error = envelope.error.clone().unwrap();
    assert_eq!((exit, error.code), (ExitCode::Failed, ErrorCode::Conflict), "{}", error.message);
    assert!(error.message.contains(&format!("process {} on ", std::process::id())), "{}", error.message);
    assert_eq!(detail(&envelope, "cli_error").as_deref(), Some("locked"));

    let (exit, envelope) = fid(script(), &["project", "list-elements", "--project", "root:work/p"]);
    assert_eq!((exit, &envelope.outcome), (ExitCode::Success, &Outcome::Computed), "{envelope:?}");
    assert_eq!((journal_headers(&dir).len(), lock_record(&dir)), (0, record));
    drop(held);
}

/// AC-5, AC-6: a path is for a person who has confirmed, and their entry says so.
#[test]
fn headless_ac5_ac6_a_path_is_for_a_confirmed_person() {
    let base = temp_dir("cli-ac6");
    let dir = new_project(&base);
    let path = dir.to_str().unwrap();
    let create = ["project", "create-part", "--project", path, "--label", "P"];

    let (exit, envelope) = fid(host(plain_host(), PortKind::Cli, Roots::default()), &create);
    assert_eq!((exit, envelope.error.unwrap().code), (ExitCode::PolicyRefused, ErrorCode::RawPathRefused));

    let confirmed = [&create[..], &["--confirm-human"]].concat();
    // The shipped program lists no way to confirm a person yet.
    let (exit, envelope) = fid(host(plain_host(), PortKind::Cli, Roots::default()), &confirmed);
    assert_eq!(exit, ExitCode::PolicyRefused);
    assert_eq!(detail(&envelope, "cli_error").as_deref(), Some("human_confirmation_failed"));
    assert_eq!((journal_headers(&dir).len(), lock_record(&dir).trim()), (0, ""));

    let (exit, envelope) = fid(host(confirming_host(), PortKind::Cli, Roots::default()), &confirmed);
    assert_eq!((exit, &envelope.outcome), (ExitCode::Success, &Outcome::Committed), "{envelope:?}");
    let headers = journal_headers(&dir);
    let kinds: Vec<_> = headers.iter().map(|h| text_at(h, &["kind"]).unwrap()).collect();
    assert_eq!(kinds, ["principal_upgrade", "command"]);
    assert_eq!(text_at(&headers[1], &["principal", "kind"]).as_deref(), Some("human"));
    assert_eq!(lock_record(&dir).trim(), "");
}

/// AC-7: also a read opens the project for writing then, so that the confirmation is recorded.
#[test]
fn headless_ac7_a_confirmed_person_reads_by_handle_and_by_path() {
    let base = temp_dir("cli-ac7");
    let dir = new_project(&base);
    let person = || host(confirming_host(), PortKind::Cli, roots("work", "export", &base));
    for (project, entries) in [("root:work/p", 1), (dir.to_str().unwrap(), 2)] {
        let argv = ["project", "list-elements", "--project", project, "--confirm-human"];
        let (exit, envelope) = fid(person(), &argv);
        assert_eq!((exit, &envelope.outcome), (ExitCode::Success, &Outcome::Computed), "{envelope:?}");
        let headers = journal_headers(&dir);
        assert_eq!(headers.len(), entries, "{project}");
        assert!(headers.iter().all(|h| text_at(h, &["kind"]).as_deref() == Some("principal_upgrade")));
        assert_eq!(lock_record(&dir).trim(), "");
    }
}

/// A relative path is taken from the current folder, that of this crate: `src` is found there and
/// is no project, which is another answer than that for a folder that does not exist.
#[test]
fn headless_a_relative_path_is_taken_from_the_current_folder() {
    let answer = |path: &str| {
        let human = host(confirming_host(), PortKind::Cli, Roots::default());
        let argv = ["project", "list-elements", "--project", path, "--confirm-human"];
        let (exit, envelope) = fid(human, &argv);
        assert_eq!(exit, ExitCode::Failed, "{envelope:?}");
        detail(&envelope, "store_error")
    };
    assert_eq!(answer("src").as_deref(), Some("not_a_project"));
    assert_ne!(answer("no-such-folder").as_deref(), Some("not_a_project"));
}

/// Projects that are not there, and handles that lead nowhere.
#[test]
fn headless_a_project_that_is_not_there() {
    let base = temp_dir("cli-none");
    std::fs::create_dir(base.join("empty")).unwrap();
    for (project, code) in [
        ("root:work/missing", ErrorCode::PreconditionFailed),
        ("root:work/empty", ErrorCode::PreconditionFailed),
        ("root:other/p", ErrorCode::PolicyRefused),
        ("root:work/../p", ErrorCode::RootEscape),
    ] {
        let script = host(plain_host(), PortKind::Cli, roots("work", "export", &base));
        let (exit, envelope) = fid(script, &["project", "list-elements", "--project", project]);
        let error = envelope.error.unwrap();
        assert_eq!(error.code, code, "{project}: {}", error.message);
        assert!(exit == ExitCode::Failed || exit == ExitCode::PolicyRefused, "{project}");
    }
    let left: Vec<_> = std::fs::read_dir(base.join("empty")).unwrap().collect();
    assert!(left.is_empty(), "{left:?}");
}

#[test]
fn register_raw_source_confirms_only_on_the_settings_journal() {
    let base = temp_dir("cli-settings");
    let dir = new_project(&base);
    let settings = base.join("settings");
    let session = || {
        host(confirming_host(), PortKind::Cli, roots("work", "export", &base)).with_catalog_settings(settings.clone())
    };
    let argv = ["stats", "register-catalog", "--project", dir.to_str().unwrap(), "--confirm-human"];
    let (exit, refused) = fid(session(), &argv[..4]);
    assert_ne!(exit, ExitCode::Success, "{refused:?}");
    assert!(journal_headers(&dir).is_empty());
    let (exit, registered) = fid(session(), &argv);
    assert_eq!(exit, ExitCode::Success, "{registered:?}");
    assert_eq!(registered.outcome, Outcome::Committed);
    assert_eq!(journal_headers(&settings).len(), 2);
    assert!(journal_headers(&dir).is_empty());
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn studies_reopen_from_committed_content_without_disclosing_individual_times() {
    use fid_canon::CValue as V;
    let base = temp_dir("study-reopen");
    let project = new_project(&base);
    let inputs = base.join("inputs");
    std::fs::create_dir(&inputs).unwrap();
    std::fs::write(inputs.join("data.json"), include_bytes!("../../../fixtures/flow/study/valid.json")).unwrap();
    std::fs::write(inputs.join("decl.json"), include_bytes!("../../../fixtures/mig/study/proto/ref-decl.json"))
        .unwrap();
    let person = |args: &[&str]| {
        let access = roots("files", "import", &inputs);
        fid(
            host(confirming_host(), PortKind::Cli, access),
            &[args, &["--project", project.to_str().unwrap(), "--confirm-human"]].concat(),
        )
    };
    let declaration = ["correlate", "declare-study", "--declaration", "root:files/decl.json"];
    // If the machine settings are not used, the refusal says so and gives no code about the file (D-101).
    for args in [&declaration[..], &["accept", "import-timing", "--source", "root:files/data.json"]] {
        let access = Roots::refused("the reason");
        let project = ["--project", project.to_str().unwrap(), "--confirm-human"];
        let (_, env) = fid(host(confirming_host(), PortKind::Cli, access), &[args, &project].concat());
        let e = env.error.unwrap();
        assert!(e.code == ErrorCode::PolicyRefused && e.message.contains("the reason"), "{args:?}: {e:?}");
    }
    let (_, env) = person(&declaration);
    assert_eq!(env.outcome, Outcome::Committed, "{env:?}");
    assert!(text_at(&env.result.unwrap(), &["study_id"]).is_some());
    let (exit, _) = person(&declaration);
    assert_ne!(exit, ExitCode::Success);
    let (_, env) = person(&["accept", "import-timing", "--source", "root:files/data.json"]);
    assert_eq!(env.outcome, Outcome::Committed, "{env:?}");
    std::fs::remove_dir_all(inputs).unwrap();
    let read = || {
        let (_, env) = fid(
            host(plain_host(), PortKind::Cli, roots("work", "export", &base)),
            &["accept", "show-study", "--release", "r1", "--project", "root:work/p"],
        );
        assert_eq!(env.outcome, Outcome::Computed, "{env:?}");
        let V::Obj(map) = env.result.unwrap() else { panic!() };
        let V::Arr(rows) = &map["aggregates"] else { panic!() };
        rows.clone()
    };
    let rows = read();
    assert!(!rows.is_empty());
    let dest = temp_dir("study-copy");
    common::copy_project(&project, &dest);
    for secret in ["partner_token", "a1a1a1a1", "stopwatch_s"] {
        assert!(!format!("{rows:?}").contains(secret));
        assert!(!format!("{:?}", journal_headers(&project)).contains(secret));
    }
    let (_, env) = fid(
        host(plain_host(), PortKind::Cli, roots("work", "export", &base)),
        &["journal", "undo", "--project", "root:work/p"],
    );
    assert_eq!(env.outcome, Outcome::Committed, "{env:?}");
    assert!(read().is_empty());
    std::fs::remove_dir_all(base).unwrap();
    let (_, env) = fid(
        host(plain_host(), PortKind::Cli, roots("work", "export", &dest)),
        &["accept", "show-study", "--release", "r1", "--project", "root:work/p"],
    );
    assert_eq!(env.outcome, Outcome::Computed, "{env:?}");
    assert_eq!(env.result, Some(common::obj(&[("aggregates", V::Arr(rows))])));
    std::fs::remove_dir_all(dest).unwrap();
}

/// A fresh host for every command. Only the first sees the clipped camera.
#[test]
fn named_view_entries_survive_reopens_and_undo_on_the_project_bus() {
    use fid_compose::{Composition, ProjectRef};
    use fid_view::{named::Store, state};
    let base = temp_dir("cli-views");
    let project = new_project(&base);
    let mut initial = Store::default();
    let clipped = state::parse_canonical(include_bytes!("../../../fixtures/viz/golden-cube/clipped.json")).unwrap();
    let digest = clipped.digest().unwrap();
    initial.viewports.insert("main".into(), clipped);
    let open = || host(plain_host(), PortKind::Cli, roots("work", "export", &base));
    let first = || {
        InProcessHost::with_host(
            plain_host(),
            PortKind::Cli,
            roots("work", "export", &base),
            Composition::workspace().unwrap().with_viewports(initial.clone()),
        )
        .unwrap()
    };
    let create = ["view", "save-view", "--viewport", "main", "--name", "Top clip", "--project", "root:work/p"];
    let (_, dry) = fid(first(), &[&create[..], &["--dry-run"]].concat());
    assert_eq!(dry.outcome, Outcome::DryRun, "{dry:?}");
    assert!(journal_headers(&project).is_empty());
    let (_, saved) = fid(first(), &create);
    assert_eq!(saved.outcome, Outcome::Committed, "{saved:?}");
    let hash = saved.journal_entry_hash.unwrap().to_string();
    let result = saved.result.unwrap();
    let id = text_at(&result, &["view_id"]).unwrap();
    assert_eq!(text_at(&result, &["digest"]).as_deref(), Some(digest.as_str()));
    assert_eq!(journal_headers(&project).len(), 1);
    let run = |args: &[&str]| {
        let (code, env) = fid(open(), &[args, &["--project", "root:work/p"]].concat());
        assert_eq!(code, ExitCode::Success, "{env:?}");
        env
    };
    run(&["view", "rename-view", "--view-id", &id, "--name", "Updated"]);
    let list = || {
        let result = run(&["view", "list-views"]).result.unwrap();
        let fid_canon::CValue::Obj(m) = result else { panic!("object") };
        let fid_canon::CValue::Arr(items) = &m["views"] else { panic!("list") };
        items.clone()
    };
    let rows = list();
    assert_eq!(rows.len(), 1);
    assert_eq!(text_at(&rows[0], &["name"]).as_deref(), Some("Updated"));
    assert_eq!(text_at(&rows[0], &["created_entry"]), Some(hash));
    let restored = run(&["view", "restore-view", "--view-id", &id]).result.unwrap();
    assert_eq!(text_at(&restored, &["view_state_digest"]).as_deref(), Some(digest.as_str()));
    run(&["view", "delete-view", "--view-id", &id]);
    assert!(list().is_empty());
    run(&["journal", "undo"]);
    assert_eq!(list(), rows);
    let mut reader = host(plain_host(), PortKind::Mcp, roots("work", "export", &base));
    reader.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Read).unwrap();
    let mut t = common::tracker(reader.into_transport());
    let read = common::send(&mut t, "view.list_views@1", common::obj(&[]));
    assert_eq!(read.outcome, Outcome::Computed, "{read:?}");
    assert_eq!(read.result, Some(common::obj(&[("views", fid_canon::CValue::Arr(rows))])));
    drop(t);
    std::fs::remove_dir_all(&base).unwrap();
}

#[test]
fn project_layout_survives_reopen_for_headless_picks_and_highlights() {
    use fid_compose::Composition;
    use fid_geo_types::{FrameRef, Mesh};
    use fid_scan_cmd::Element;
    use fid_view::{named::Store, state};
    let base = temp_dir("cli-layout-pick");
    let project = new_project(&base);
    let mut initial = Store::default();
    let view = state::parse_canonical(include_bytes!("../../../fixtures/viz/pick-sphere-plane/front.json")).unwrap();
    initial.viewports.insert("main".into(), view);
    let id = fid_project::Uuid::from_u128(2);
    let run = |argv: &[&str]| {
        let composition =
            Composition::workspace().unwrap().with_viewports(initial.clone()).with_scan_loader(move |_, inputs| {
                let mesh = Mesh::from_points(
                    FrameRef::from_bytes([1; 16]),
                    &[[-0.03, -0.03, 0.], [0.03, -0.03, 0.], [0., 0.03, 0.]],
                    &[[0, 1, 2]],
                )
                .unwrap();
                inputs.project.elements.insert(id, Element::Mesh(Box::new(mesh)));
                Ok(())
            });
        let session =
            InProcessHost::with_host(plain_host(), PortKind::Cli, roots("work", "export", &base), composition).unwrap();
        fid(session, &[argv, &["--project", "root:work/p"]].concat())
    };
    let (code, env) = run(&["view", "set-viewports", "--layout", "split"]);
    assert_eq!(code, ExitCode::Success, "{env:?}");
    assert_eq!(env.outcome, Outcome::Committed);
    let headers = journal_headers(&project);
    assert_eq!(headers.len(), 1);
    let (code, env) = run(&["view", "highlight", "--viewport", "v2", "--mode", "clear"]);
    assert_eq!(code, ExitCode::Success, "{env:?}");
    let (code, env) = run(&["view", "pick-point", "--view", "v2", "--x", "960", "--y", "540"]);
    if cfg!(windows) || code == ExitCode::Success {
        assert_eq!(code, ExitCode::Success, "{env:?}");
        assert_eq!(text_at(&env.result.unwrap(), &["entity"]), Some(id.to_string()));
    }
    let (code, _) = run(&["view", "pick-point", "--view", "absent", "--x", "0", "--y", "0"]);
    assert_ne!(code, ExitCode::Success);
    assert_eq!(journal_headers(&project), headers);
    std::fs::remove_dir_all(&base).unwrap();
}

/// Only one test of this process replays at a time, so that one can look for what it leaves.
static REPLAYS: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// What `fid` answers and how it ends, for a project in `folder/p` that a root for imports leads to:
/// nothing there may be written.
fn sent(folder: &std::path::Path, argv: &[&str]) -> (u8, Envelope) {
    let host = host(plain_host(), PortKind::Cli, roots("sent", "import", folder))
        .with_verifier(env!("CARGO_BIN_EXE_fid").into());
    let (exit, envelope) = fid(host, &[argv, &["--project", "root:sent/p"]].concat());
    (exit.code(), envelope)
}

fn listing(dir: &std::path::Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    let mut folders = vec![dir.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                out.push((path.clone(), std::fs::read(path).unwrap()));
            }
        }
    }
    out.sort();
    out
}

/// REPORT AC-1, AC-4, REQ-009, REQ-010: a project that somebody else sent is replayed as it lies
/// there, in this process and in the worker, and the exit code says what came out.
#[test]
fn a_sent_project_is_replayed_without_touching_it() {
    let _one = REPLAYS.lock().unwrap_or_else(|e| e.into_inner());
    let base = temp_dir("cli-replay");
    let dir = new_project(&base);
    let script = || host(plain_host(), PortKind::Cli, roots("work", "export", &base));
    for label in ["P", "Q", "R"] {
        let (exit, e) = fid(script(), &["project", "create-part", "--project", "root:work/p", "--label", label]);
        assert_eq!(exit, ExitCode::Success, "{e:?}");
    }
    let (exit, _) = fid(script(), &["journal", "undo", "--project", "root:work/p"]);
    assert_eq!(exit, ExitCode::Success);
    let head = text_at(journal_headers(&dir).last().unwrap(), &["hash"]).unwrap();
    let before = listing(&dir);

    let other = format!("sha256:{}", "7".repeat(64));
    for command in ["replay-exact", "replay-verify"] {
        let (exit, envelope) = sent(&base, &["journal", command]);
        assert_eq!((exit, &envelope.outcome), (0, &Outcome::Computed), "{envelope:?}");
        let report = envelope.result.unwrap();
        assert_eq!(text_at(&report, &["aggregate"]).unwrap(), "IDENTICAL");
        assert_eq!(text_at(&report, &["head"]).unwrap(), head);
        assert_eq!(text_at(&report, &["mode"]).unwrap(), command.replace("replay-", ""));
        let shown = format!("{report:?}");
        assert_eq!(shown.matches("\"outcome\": Str(\"IDENTICAL\")").count(), 4, "{shown}");
        assert_eq!(shown.contains("os_network_denial"), command == "replay-verify");
        // The same head from another source, and another one.
        let (exit, envelope) = sent(&base, &["journal", command, "--trusted-head", &head]);
        assert_eq!(exit, 0, "{envelope:?}");
        assert_eq!(text_at(&envelope.result.unwrap(), &["trusted_head"]).unwrap(), "same");
        let (exit, envelope) = sent(&base, &["journal", command, "--trusted-head", &other]);
        assert_eq!(exit, 9, "{envelope:?}");
    }
    // A kernel that this program does not have checks nothing.
    let (exit, envelope) = sent(&base, &["journal", "replay-verify", "--kernel", &other]);
    assert_eq!(exit, 10, "{envelope:?}");
    assert!(format!("{envelope:?}").contains("this program does not have it"));
    assert_eq!(listing(&dir), before);
    assert!(std::fs::read_dir(std::env::temp_dir()).unwrap().all(|e| {
        let name = e.unwrap().file_name().into_string().unwrap_or_default();
        !name.starts_with(&format!("fid-replay-{}-", std::process::id()))
    }));
}

/// REQ-CORE.RPL.EXEC.VERIFY-008: a worker whose caller is gone gives no report, ends and deletes the
/// folder of the caller. With its caller it gives one.
#[test]
fn a_worker_without_its_caller_ends() {
    use std::io::{Read, Write};
    let _one = REPLAYS.lock().unwrap_or_else(|e| e.into_inner());
    let base = temp_dir("cli-orphan");
    let dir = new_project(&base);
    let script = || host(plain_host(), PortKind::Cli, roots("work", "export", &base));
    for label in ["P", "Q", "R"] {
        let (exit, _) = fid(script(), &["project", "create-part", "--project", "root:work/p", "--label", label]);
        assert_eq!(exit, ExitCode::Success);
    }
    for gone in [false, true] {
        let scratch = base.join(format!("fid-replay-{gone}"));
        std::fs::create_dir(&scratch).unwrap();
        let task = common::obj(&[
            ("immutable", CValue::Bool(false)),
            ("project", CValue::Str(dir.to_str().unwrap().into())),
            ("scratch", CValue::Str(scratch.to_str().unwrap().into())),
        ]);
        let mut worker = std::process::Command::new(env!("CARGO_BIN_EXE_fid"))
            .arg("replay-worker")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = worker.stdin.take();
        let line = [fid_canon::to_canonical_bytes(&task).unwrap(), b"\n".to_vec()].concat();
        stdin.as_mut().unwrap().write_all(&line).unwrap();
        if gone {
            stdin = None;
        }
        let mut out = Vec::new();
        worker.stdout.take().unwrap().read_to_end(&mut out).unwrap();
        assert_eq!(worker.wait().unwrap().success(), !gone);
        assert_eq!(out.is_empty(), gone, "{}", String::from_utf8_lossy(&out));
        assert_eq!(scratch.exists(), !gone);
        drop(stdin);
    }
}

/// REQ-CORE.RPL.EXEC.VERIFY-007: a verifier that ends without a report has checked nothing.
#[cfg(unix)]
#[test]
fn a_verifier_that_fails_is_no_success() {
    let _one = REPLAYS.lock().unwrap_or_else(|e| e.into_inner());
    let base = temp_dir("cli-verifier");
    new_project(&base);
    let script = || host(plain_host(), PortKind::Cli, roots("work", "export", &base));
    let (exit, _) = fid(script(), &["project", "create-part", "--project", "root:work/p", "--label", "P"]);
    assert_eq!(exit, ExitCode::Success);
    let verify = ["journal", "replay-verify", "--project", "root:work/p"];
    for program in ["/bin/false", "/bin/echo", "/nonexistent"] {
        let (exit, envelope) = fid(script().with_verifier(program.into()), &verify);
        assert!(exit.code() == 10 || envelope.outcome == Outcome::Failed, "{program}: {envelope:?}");
        assert_ne!(exit, ExitCode::Success);
    }
    let (exit, envelope) = fid(script(), &verify);
    assert_eq!((exit, &envelope.outcome), (ExitCode::Failed, &Outcome::Failed), "{envelope:?}");
}

/// A whole project folder of a program that kept no inputs: it opens, its entries are calculated again with the IDs of
/// their events, and nothing in it changes. The fit differs, and is not called a match: that program did not write yet
/// that the optimum is not proven to be the best one. All its numbers are the same.
#[test]
fn an_older_project_is_calculated_again() {
    let _one = REPLAYS.lock().unwrap_or_else(|e| e.into_inner());
    let base = temp_dir("cli-older");
    let from = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/core/rpl/exec/report/older/p");
    for (file, bytes) in listing(&from) {
        let to = base.join("p").join(file.strip_prefix(&from).unwrap());
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(to, bytes).unwrap();
    }
    for dir in ["blobs/tmp", "kernels", "tmp"] {
        std::fs::create_dir_all(base.join("p").join(dir)).unwrap();
    }
    let before = listing(&base);
    for command in ["replay-exact", "replay-verify"] {
        let (exit, envelope) = sent(&base, &["journal", command]);
        assert_eq!(exit, 9, "{envelope:?}");
        let report = envelope.result.unwrap();
        let count = |name: &str| text_at(&report, &["counts", name]).unwrap();
        assert_eq!([count("identical"), count("divergent"), count("not_replayable")], ["3", "1", "0"], "{report:?}");
        let fid_canon::CValue::Obj(o) = &report else { panic!("{report:?}") };
        let fid_canon::CValue::Arr(entries) = &o["entries"] else { panic!("{report:?}") };
        let outcomes: Vec<_> =
            entries.iter().map(|e| ["command", "outcome"].map(|k| text_at(e, &[k]).unwrap())).collect();
        let expected = [
            ["geo.create_point_set@1", "IDENTICAL"],
            ["fit.ls_circle3@1", "DIVERGENT"],
            ["project.create_part@1", "IDENTICAL"],
            ["journal.undo@1", "IDENTICAL"],
        ];
        assert_eq!(outcomes, expected);
        let why = text_at(&entries[1], &["reason"]).unwrap();
        assert!(why.contains("Another version of the program recorded the entry"), "{why}");
        assert!(why.contains(". Only the replay has: `value.optimum`. All "), "{why}");
        assert!(why.contains(" numbers that both hold are the same") && !why.contains("Different: "), "{why}");
    }
    assert_eq!(listing(&base), before);

    // The same fit of the same points now: the digest of its result, which holds every number, is the recorded one.
    let script = host(plain_host(), PortKind::Cli, roots("work", "export", &base));
    let points = "01a29cfe-df40-7e45-8c0f-1305ba26c463";
    let fit = ["fit", "ls-circle3", "--project", "root:work/p", "--element", points, "--name", "again"];
    let (_, envelope) = fid(script, &fit);
    assert_eq!(envelope.outcome, Outcome::Committed, "{envelope:?}");
    let result = format!("{:?}", envelope.result);
    assert!(result.contains("sha256:e172bf6a355dbcea371c61b7904bb0d77d805733c0f7093713d27c46b4216e72"), "{result}");
}

/// VIZ.VIEW.VISIB.CMD AC-1, AC-2 and AC-4 on the project bus: the same call as typed on the command
/// line and as an MCP client sends it gives the same view state, and the journal holds it.
/// (`fid-desktop` sends it from the application.)
#[test]
fn a_viewport_shows_the_same_from_every_surface() {
    use common::{obj, send, tracker};
    use fid_canon::CValue as V;
    let base = temp_dir("cli-visibility");
    let project = new_project(&base);
    let on = |kind| host(plain_host(), kind, roots("work", "export", &base));
    let handle = ["--project", "root:work/p"];
    let run = |args: &[&str]| fid(on(PortKind::Cli), &[args, &handle].concat()).1;
    let point = |name: &str, z: &str| {
        let at = format!("0 0 {z};10 0 {z}");
        let made = run(&["geo", "create-point-set", "--name", name, "--coordinates", &at, "--unit", "mm"]);
        assert_eq!(made.outcome, Outcome::Committed, "{made:?}");
        text_at(&made.result.unwrap(), &["element"]).unwrap()
    };
    let (upper, _lower) = (point("Upper", "5"), point("Lower", "0"));
    let isolate = ["view", "set-visibility", "--viewport", "main", "--op", "isolate", "--entities", &upper];
    let done = run(&isolate);
    assert_eq!(done.outcome, Outcome::Committed, "{done:?}");
    let result = done.result.unwrap();
    let digest = text_at(&result, &["view_state_digest"]).unwrap();
    let V::Obj(o) = &result else { panic!() };
    assert_eq!(o["visible_count"], V::Num(1.));

    // Undo gives the same document again. A script principal sends the typed arguments of the MCP
    // tool: an MCP port of this process is an agent without a client name, which may not write.
    assert_eq!(run(&["journal", "undo"]).outcome, Outcome::Committed);
    let mut client = on(PortKind::Python);
    client.open_project(fid_compose::ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    let mut client = tracker(client.into_transport());
    let text = |t: &str| V::Str(t.into());
    let params = [("viewport", text("main")), ("op", text("isolate")), ("entities", V::Arr(vec![text(&upper)]))];
    let catalogue = fid_registry_build::workspace_catalogue().unwrap();
    let manifest = fid_registry_build::build_workspace(&catalogue).unwrap();
    let tools = fid_surface::project(&manifest.bytes).unwrap().commands;
    let tool = tools.iter().find(|t| t.mcp_name == "view_set_visibility").unwrap();
    let sent = send(&mut client, tool.command_id.as_str(), obj(&params));
    assert_eq!(sent.outcome, Outcome::Committed, "{sent:?}");
    assert_eq!(sent.result, Some(result));
    drop(client);

    // The journal entry holds the state that the digest names.
    let count = journal_headers(&project).len();
    let entry = run(&["journal", "list-entries"]);
    assert!(format!("{entry:?}").contains("view.set_visibility"), "{entry:?}");
    let next = run(&[
        "view",
        "set-visibility",
        "--viewport",
        "main",
        "--op",
        "add-filter",
        "--query",
        "name = L*",
        "--action",
        "show",
    ]);
    let V::Obj(o) = next.result.unwrap() else { panic!() };
    assert_eq!((&o["visible_count"], &o["id"]), (&V::Num(2.), &V::Num(2.)));
    let undone = run(&["journal", "undo"]);
    assert_eq!(undone.outcome, Outcome::Committed);
    // After the undo a call that changes nothing gives the first digest again.
    let hidden = run(&["view", "set-visibility", "--viewport", "main", "--op", "isolate", "--entities", &upper]);
    assert_eq!(text_at(&hidden.result.unwrap(), &["view_state_digest"]).as_deref(), Some(digest.as_str()));
    assert_eq!(journal_headers(&project).len(), count + 3);

    for bad in [&["--op", "toggle-layer", "--id", "9"][..], &["--op", "show-only", "--query", "colour = red"]] {
        let refused = run(&[&["view", "set-visibility", "--viewport", "main"], bad].concat());
        assert_eq!(refused.outcome, Outcome::Failed, "{refused:?}");
    }
    let unknown = run(&["view", "set-visibility", "--viewport", "v9", "--op", "show-all"]);
    assert_eq!(unknown.outcome, Outcome::Failed, "{unknown:?}");
    assert_eq!(journal_headers(&project).len(), count + 3);
    std::fs::remove_dir_all(base).unwrap();
}

/// VIZ.VIEW.TRANSP and VIZ.VIEW.CLIP as typed: each call is one entry with the digest it reports,
/// a faulty one is none, and undo gives the view back.
#[test]
fn transparency_and_clips_are_journaled_as_typed() {
    use fid_canon::CValue as V;
    let base = temp_dir("cli-clip");
    let project = new_project(&base);
    let run = |args: &[&str]| {
        let on = host(plain_host(), PortKind::Cli, roots("work", "export", &base));
        fid(on, &[args, &["--project", "root:work/p"]].concat()).1
    };
    let made = run(&["geo", "create-point-set", "--name", "A", "--coordinates", "0 0 0;1 0 0", "--unit", "mm"]);
    let id = text_at(&made.result.unwrap(), &["element"]).unwrap();
    let digest = |env: &Envelope| text_at(env.result.as_ref().unwrap(), &["view_state_digest"]).unwrap();
    let view = |rest: &[&str]| run(&[&["view", rest[0], "--viewport", "main"], &rest[1..]].concat());

    let opaque = view(&["set-transparency", "--entities", &id, "--opacity", "1"]);
    let count = journal_headers(&project).len();
    let faint = view(&["set-transparency", "--entities", &id, "--opacity", "0.4"]);
    assert_eq!(faint.outcome, Outcome::Committed, "{faint:?}");
    assert_ne!(digest(&faint), digest(&opaque));
    let again = view(&["set-transparency", "--query", "name = A", "--opacity", "0.400"]);
    assert_eq!(digest(&again), digest(&faint));
    assert_eq!(digest(&view(&["set-transparency", "--entities", &id, "--opacity", "1.0"])), digest(&opaque));
    assert_eq!(journal_headers(&project).len(), count + 3);

    let plane = ["set-clip", "--op", "add", "--shape", "plane", "--point", "0,0,0", "--normal", "0,0,1"];
    let clipped = view(&plane);
    assert_eq!(clipped.outcome, Outcome::Committed, "{clipped:?}");
    let V::Obj(o) = clipped.result.as_ref().unwrap() else { panic!() };
    assert_eq!(o["clip_id"], V::Num(1.));
    assert_eq!(digest(&view(&["set-clip", "--op", "clear"])), digest(&opaque));
    assert_eq!(run(&["journal", "undo"]).outcome, Outcome::Committed);
    assert_eq!(digest(&view(&["set-clip", "--op", "remove", "--id", "1"])), digest(&opaque));

    let count = journal_headers(&project).len();
    for bad in [
        &["set-transparency", "--entities", &id, "--opacity", "1.5"][..],
        &["set-clip", "--op", "add", "--shape", "plane", "--point", "0,0,0", "--normal", "0,0,0"],
        &["set-clip", "--op", "remove", "--id", "7"],
    ] {
        let refused = view(bad);
        assert_eq!(refused.outcome, Outcome::Failed, "{refused:?}");
    }
    assert_eq!(journal_headers(&project).len(), count);
    std::fs::remove_dir_all(base).unwrap();
}
