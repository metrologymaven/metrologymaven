//! AC-10 of spec node AUTO.SURF.COMPOSE: the reads of what is built into the program, without a
//! project and with one. Expected values come from the files in the repository or are labelled by
//! hand.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus::policy::fs::Roots;
use fid_bus::principal::{ClientId, SessionId};
use fid_bus_api::{ApiReply, BusCall, BusPort, PortKind};
use fid_canon::{digest_bytes, parse, to_canonical_bytes, CValue};
use fid_compose::{Composition, OpenedProject};
use fid_store::OpenMode;
use fid_surface::{Envelope, ErrorCode, Outcome};
use fid_types::{CommandId, PrincipalKind};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The reads that run without a project. None of them writes a file.
/// - `project.list_projects`: whoever starts looks for the project to open.
/// - `project.list_templates`: a template is chosen before its project is made. It reads the import
///   roots only, which an agent may read too.
/// - The others read what is built into the program, or a file in an import root.
const READS: [&str; 32] = [
    "accept.check_fixes@1",
    "device.show_devices@1",
    "doctor.run_check@1",
    "doctor.show_report@1",
    "export.list_formats@1",
    "geo.convert_units@1",
    "import.list_files@1",
    "import.list_formats@1",
    "import.score_fidelity@1",
    "job.list_jobs@1",
    "job.show_status@1",
    "job.wait_job@1",
    "migrate.check_source@1",
    "migrate.list_sources@1",
    "project.list_projects@1",
    "project.list_templates@1",
    "rdl.check_suite@1",
    "rdl.list_dataset@1",
    "rdl.list_suite@1",
    "rdl.run_selftest@1",
    "rdl.run_suite@1",
    "rdl.show_dataset@1",
    "rdl.show_release@1",
    "registry.describe_command@1",
    "registry.diff_manifests@1",
    "registry.list_commands@1",
    "registry.show_manifest@1",
    "settings.list_folders@1",
    "settings.list_values@1",
    "settings.show_privacy@1",
    "unc.list_contributor@1",
    "unc.show_contributor@1",
];

/// The commands that run without a project and write files. A new one here needs a reason and an
/// answer per port in the tests below.
/// - `project.create_project`: there is no project before it. It makes a folder in an export root.
/// - `project.open_project`: it names the project to open. In an export root it takes the lock and
///   writes a session header.
/// - The five of the results catalog, which covers all projects of the user and belongs to none. They
///   run on a journal of the user's own (`catalog-settings`), made at the first call. That holds for
///   `stats.query_results` too, although it changes no result: it reads the registrations from that
///   journal and answers from an index beside it (`catalog.sqlite`), which each call first brings in
///   line with the registrations.
/// - `job.cancel_job`: the jobs are those of the process, with a project or without. It cancels nothing
///   where no entry can be written, and writes no file (`jobs.rs`).
/// - The four that change a setting, and the two for the folders of the user (D-131): those of the user and
///   the computer belong to no project. Their entries are in the user's own journal too. What each port and
///   principal gets is tested in `settings.rs`; an agent changes none of the settings.
///
/// An agent has the two for the folders and the two for projects. `project.save_project_as` copies the open
/// project and `project.close_project` seals it, so neither runs without one.
const WRITES: [&str; 14] = [
    "job.cancel_job@1",
    "project.create_project@1",
    "project.open_project@1",
    "settings.add_folder@1",
    "settings.remove_folder@1",
    "settings.reset_value@1",
    "settings.set_admin_value@1",
    "settings.set_telemetry_consent@1",
    "settings.set_value@1",
    "stats.query_results@1",
    "stats.register_catalog@1",
    "stats.reindex_catalog@1",
    "stats.save_query_catalog@1",
    "stats.unregister_catalog@1",
];

/// A valid call of each command of the results catalog.
const CATALOG: [(&str, &str); 5] = [
    ("stats.query_results@1", "{}"),
    ("stats.register_catalog@1", r#"{"project":"root://work/p"}"#),
    ("stats.reindex_catalog@1", "{}"),
    ("stats.save_query_catalog@1", r#"{"name":"Mine"}"#),
    ("stats.unregister_catalog@1", r#"{"project_id":"018f3a10-0000-7000-8000-000000000001"}"#),
];

fn json(text: &str) -> CValue {
    parse(text.as_bytes()).unwrap()
}

fn at<'a>(v: &'a CValue, key: &str) -> &'a CValue {
    let CValue::Obj(o) = v else { panic!("{v:?}") };
    o.get(key).unwrap_or_else(|| panic!("no {key}"))
}

fn text<'a>(v: &'a CValue, key: &str) -> &'a str {
    let CValue::Str(s) = at(v, key) else { panic!("{key} is no text") };
    s
}

fn rows<'a>(v: &'a CValue, key: &str) -> &'a [CValue] {
    let CValue::Arr(rows) = at(v, key) else { panic!("{key} is no list") };
    rows
}

fn ids(v: &CValue, key: &str) -> Vec<String> {
    rows(v, key).iter().map(|r| text(r, "id").to_string()).collect()
}

/// What `command` answers to a port of `kind` with no project open.
fn ask(kind: PortKind, command: &str, params: &str) -> Envelope {
    send(&mut tracker(host(plain_host(), kind, Roots::default()).into_transport()), command, json(params))
}

fn computed(envelope: Envelope) -> CValue {
    assert_eq!(envelope.outcome, Outcome::Computed, "{envelope:?}");
    assert_eq!(envelope.journal_entry_hash, None);
    envelope.result.unwrap()
}

fn error_of(envelope: Envelope) -> (ErrorCode, String) {
    assert_eq!(envelope.outcome, Outcome::Failed, "{envelope:?}");
    let error = envelope.error.unwrap();
    (error.code, error.message)
}

#[test]
fn ac10_these_and_no_others_run_without_a_project() {
    let mut pinned = [&READS[..], &WRITES].concat();
    pinned.sort_unstable();
    let base = temp_dir("free-list");
    for kind in PortKind::ALL {
        // As in the program, which keeps the catalog in the user's settings folder.
        let host = host(plain_host(), *kind, Roots::default()).with_catalog_settings(base.join("catalog-settings"));
        let free: Vec<String> = host.runs_without_project().unwrap().into_iter().collect();
        assert_eq!(free, pinned, "{kind:?}");
    }
}

/// Everything below `folder`, with the bytes of the files.
fn contents(folder: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(contents(&path));
            found.insert(path, Vec::new());
        } else {
            found.insert(path.clone(), std::fs::read(&path).unwrap());
        }
    }
    found
}

/// The files and folders that differ.
fn changed(before: &BTreeMap<PathBuf, Vec<u8>>, after: &BTreeMap<PathBuf, Vec<u8>>) -> Vec<PathBuf> {
    let all: BTreeSet<_> = before.keys().chain(after.keys()).collect();
    all.into_iter().filter(|p| before.get(*p) != after.get(*p)).cloned().collect()
}

/// What the commands of [`WRITES`] and the other lifecycle commands answer to a port of `kind`: people
/// and scripts work with the approved folders and the user's catalog. An agent makes, opens, closes and
/// lists projects as they do (REQ-014), named in the entries, and has no save-as and no catalog.
fn lifecycle_on(kind: PortKind) {
    let base = temp_dir(&format!("free-{}", kind.as_str()));
    let work = base.join("work");
    std::fs::create_dir(&work).unwrap();
    let recent = base.join("recent-projects.json");
    let settings = base.join("catalog-settings");
    let session = |kind, root: &str, open: Option<OpenMode>| {
        let h = host_of_named(kind, roots("work", root, &work)).with_catalog_settings(settings.clone());
        let mut h = h.with_recent_projects(recent.clone()).unwrap();
        if let Some(mode) = open {
            h.open_project(fid_compose::ProjectRef::Handle("root:work/p".into()), mode).unwrap();
        }
        tracker(h.into_transport())
    };
    let target = |name: &str| format!(r#"{{"target":"root:work/{name}","label":"P"}}"#);
    let call = |t: &mut Track, command: &str, params: &str| send(t, command, json(params));
    let source = r#"{"source":"root:work/p"}"#;
    let copy = r#"{"target":"root:work/copy"}"#;
    let made = call(&mut session(PortKind::Cli, "export", None), "project.create_project@1", &target("p"));
    assert_eq!(made.outcome, Outcome::Committed, "{made:?}");
    let entries = journal_headers(&work.join("p")).len();

    // With the project open.
    let mut inside = session(kind, "export", Some(OpenMode::Write));
    let saved = call(&mut inside, "project.save_project_as@1", copy);
    let closed = call(&mut inside, "project.close_project@1", "{}");
    drop(inside);

    // Without one.
    let mut free = session(kind, "export", None);
    let templates = computed(call(&mut free, "project.list_templates@1", "{}"));
    assert!(rows(&templates, "templates").is_empty());
    let listed = call(&mut free, "project.list_projects@1", "{}");
    let created = call(&mut free, "project.create_project@1", &target("q"));
    let opened = call(&mut free, "project.open_project@1", source);
    let catalog = CATALOG.map(|(command, params)| (command, call(&mut free, command, params)));
    assert_eq!(created.outcome, Outcome::Committed, "{created:?}");
    assert_eq!(at(&computed(opened), "read_only"), &CValue::Bool(false));
    assert_eq!(at(&computed(closed), "checkpointed"), &CValue::Bool(true));
    let listed = computed(listed);
    let who: BTreeSet<_> =
        journal_headers(&work.join("q")).iter().map(|e| text_at(e, &["principal", "kind"]).unwrap()).collect();
    let expected = if kind == PortKind::Mcp { "agent" } else { "script" };
    assert_eq!(who, BTreeSet::from([expected.to_owned()]));
    // What stands there already is never replaced.
    let again = call(&mut free, "project.create_project@1", &target("q"));
    assert_eq!(detail(&again, "bus_reason").as_deref(), Some("would_overwrite"), "{again:?}");
    if kind != PortKind::Mcp {
        let (_, found) = &catalog[0];
        assert_eq!(found.outcome, Outcome::Computed, "{found:?}");
        assert!(settings.is_dir() && base.join("catalog-settings.sqlite").exists());
        // The project and its copy.
        assert_eq!(rows(&listed, "projects").len(), 2);
        assert_eq!(saved.outcome, Outcome::Committed, "{saved:?}");
        assert!(work.join("copy").is_dir());
        return;
    }
    // The same answer as for a command that does not exist (D-035).
    let unknown = error_of(call(&mut free, "project.no_such_command@1", "{}")).1;
    assert_eq!(rows(&listed, "projects").len(), 1);
    let (code, message) = error_of(saved);
    assert_eq!((code, message), (ErrorCode::NotFound, unknown.replace("no_such_command", "save_project_as")));
    for (command, answer) in catalog {
        let (code, message) = error_of(answer);
        let name = command.trim_end_matches("@1");
        assert_eq!((code, message), (ErrorCode::NotFound, unknown.replace("project.no_such_command", name)));
    }
    let before = contents(&base);
    let raw = CValue::Obj([("source".to_string(), CValue::Str(work.join("p").display().to_string()))].into());
    let refused = send(&mut free, "project.open_project@1", raw);
    assert_eq!(detail(&refused, "bus_reason").as_deref(), Some("raw_path_refused"), "{refused:?}");
    let raw = CValue::Obj(
        [("target", work.join("r").display().to_string()), ("label", "R".to_owned())]
            .map(|(k, v)| (k.to_owned(), CValue::Str(v)))
            .into(),
    );
    let refused = send(&mut free, "project.create_project@1", raw);
    assert_eq!(detail(&refused, "bus_reason").as_deref(), Some("raw_path_refused"), "{refused:?}");
    // From an import root the agent reads the project.
    let mut import = session(kind, "import", None);
    let read = computed(call(&mut import, "project.open_project@1", source));
    assert_eq!(at(&read, "read_only"), &CValue::Bool(true));
    let known = ids(&computed(call(&mut free, "registry.list_commands@1", r#"{"domain":"project"}"#)), "commands");
    for name in ["open_project", "list_projects", "create_project", "close_project"] {
        assert!(known.contains(&format!("project.{name}")), "{name}");
    }
    assert!(!known.contains(&"project.save_project_as".to_owned()));
    drop((free, import));
    // The refusals and the reading wrote nothing but the time in the list of projects, and made no catalog.
    let mut changed = changed(&before, &contents(&base));
    changed.retain(|p| *p != recent);
    assert_eq!(changed, Vec::<PathBuf>::new());
    assert!(!work.join("copy").exists());
    // The project that the agent opened twice has the entries of these sessions and no other.
    let kinds: Vec<_> = journal_headers(&work.join("p"))[entries..].iter().map(|e| text_at(e, &["kind"])).collect();
    assert!(kinds.iter().all(|k| k.as_deref() == Some("session_header")), "{kinds:?}");
}

#[test]
fn cli_port_without_a_project() {
    lifecycle_on(PortKind::Cli);
}

#[test]
fn python_port_without_a_project() {
    lifecycle_on(PortKind::Python);
}

/// A client of the control channel is an agent (REQ-AUTO.CTRL-006, REQ-AUTO.CTRL.EXEC-002): the app
/// opens a session of that principal for it, on the bus of its open project. So what decides is the
/// principal and not the port. (A port of kind `control` that no app made so has the default of the
/// bus, a script; nothing opens one.)
#[test]
fn a_session_of_the_control_channel_is_an_agent() {
    let base = temp_dir("free-control");
    let call = |port: &mut dyn BusPort, command: &str, params: &str| {
        let command = CommandId::parse(command).unwrap();
        match port.call(&BusCall { command, params: json(params), dry_run: false }) {
            ApiReply::Failed(e) => format!("{}/{}", e.code(), e.reason()),
            other => panic!("{other:?}"),
        }
    };
    let made = host(plain_host(), PortKind::Cli, roots("work", "export", &base)).into_transport();
    let made = send(&mut tracker(made), "project.create_project@1", json(r#"{"target":"root:work/p","label":"P"}"#));
    assert_eq!(made.outcome, Outcome::Committed, "{made:?}");
    let app = Composition::workspace().unwrap().with_roots(roots("work", "export", &base));
    let (bus, guard) =
        app.compose_project(OpenedProject::open(&base.join("p"), OpenMode::Write).unwrap()).unwrap().into_parts();
    let name = ClientId::new("ctrl").unwrap();
    let mut port = plain_host().open_agent(SessionId::new("ctrl/0").unwrap(), name, bus).unwrap();
    assert_eq!(port.principal_kind(), PrincipalKind::Agent);
    // The first call of any kind brings the journal's cache of the branch heads up to date.
    assert_eq!(call(&mut port, "project.no_such_command@1", "{}"), "not_found/unknown_command");
    let before = contents(&base);
    let copy = call(&mut port, "project.save_project_as@1", r#"{"target":"root:work/copy"}"#);
    assert_eq!(copy, "not_found/unknown_command");
    // The app has it open.
    let open = call(&mut port, "project.open_project@1", r#"{"source":"root:work/p"}"#);
    assert_eq!(open, "precondition/project_locked");
    for (command, params) in CATALOG {
        assert_eq!(call(&mut port, command, params), "not_found/unknown_command", "{command}");
    }
    // The project stays open here, and SQLite notes in its shared memory where a reader is.
    let mut changed = changed(&before, &contents(&base));
    changed.retain(|p| *p != base.join("p/project.db-shm"));
    assert_eq!(changed, Vec::<PathBuf>::new());
    drop((port, guard));
}

#[test]
fn mcp_port_without_a_project() {
    lifecycle_on(PortKind::Mcp);
}

#[test]
fn ac10_the_registry_lists_what_the_caller_may_know() {
    let comp = Composition::workspace().unwrap();
    let all = computed(ask(PortKind::Cli, "registry.list_commands@1", r#"{"include_hidden":true}"#));
    let listed: BTreeSet<String> = rows(&all, "commands")
        .iter()
        .map(|c| match at(c, "major") {
            CValue::Num(major) => format!("{}@{major}", text(c, "id")),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(listed, comp.majors());

    // D-035: to an agent, a command that is `never` on MCP does not exist.
    let secret = "sign.set_profile";
    assert!(listed.contains(&format!("{secret}@1")));
    let known =
        ids(&computed(ask(PortKind::Mcp, "registry.list_commands@1", r#"{"include_hidden":true}"#)), "commands");
    assert!(known.len() > 50 && known.len() < listed.len(), "{}", known.len());
    assert!(!known.iter().any(|id| id == secret));
    let describe = |kind, id: &str| ask(kind, "registry.describe_command@1", &format!(r#"{{"id":"{id}"}}"#));
    let definition = computed(describe(PortKind::Cli, secret));
    assert_eq!(text(at(&definition, "definition"), "id"), secret);
    let (code, message) = error_of(describe(PortKind::Mcp, secret));
    assert_eq!(code, ErrorCode::NotFound);
    assert!(!message.contains(secret), "{message}");
    // A misspelt name gets the names next to it.
    let (code, message) = error_of(describe(PortKind::Cli, "project.create_prt"));
    assert_eq!(code, ErrorCode::NotFound);
    assert!(message.contains("project.create_part"), "{message}");

    let r = computed(ask(PortKind::Cli, "registry.list_commands@1", r#"{"domain":"unc","side_effect":"R0"}"#));
    assert!(ids(&r, "commands").contains(&"unc.list_contributor".to_string()));
    assert!(ids(&r, "commands").iter().all(|id| id.starts_with("unc.")));
}

#[test]
fn ac10_the_manifest_shown_is_that_of_the_bus() {
    let of_bus = Composition::workspace().unwrap().manifests().registry;
    let shown = computed(ask(PortKind::Cli, "registry.show_manifest@1", r#"{"full":true}"#));
    assert_eq!(text(&shown, "digest"), of_bus.to_string());
    assert!(text(&shown, "bytes").contains("sign.set_profile"));
    let agent = computed(ask(PortKind::Mcp, "registry.show_manifest@1", r#"{"full":true}"#));
    assert_eq!(text(&agent, "view"), "agent");
    assert_ne!(text(&agent, "digest"), of_bus.to_string());
    assert!(!text(&agent, "bytes").contains("sign.set_profile"));
    // What is wrong is the manifest handed in, not the shape of the parameters.
    for (params, reason) in [(r#"{"check":"{}"}"#, "bad_artifact"), (r#"{"full":1}"#, "schema")] {
        let refusal = ask(PortKind::Cli, "registry.show_manifest@1", params);
        let details = refusal.error.clone().unwrap().details.unwrap();
        assert_eq!(text(&details, "bus_reason"), reason, "{refusal:?}");
        assert_eq!(error_of(refusal).0, ErrorCode::ValidationError);
    }
}

/// Every file of `crates/fid-unc/contributors/` is in the library.
#[test]
fn ac10_the_contributors_are_the_shipped_files() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../fid-unc/contributors");
    let mut files: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|f| text(&parse(&std::fs::read(f.unwrap().path()).unwrap()).unwrap(), "id").to_string())
        .collect();
    files.sort();
    let all = computed(ask(PortKind::Cli, "unc.list_contributor@1", "{}"));
    assert_eq!(ids(&all, "contributors"), files);
    let none = computed(ask(PortKind::Cli, "unc.list_contributor@1", r#"{"applicability":"no-such-tag"}"#));
    assert!(rows(&none, "contributors").is_empty());

    let one = computed(ask(PortKind::Cli, "unc.show_contributor@1", &format!(r#"{{"id":"{}"}}"#, files[0])));
    assert_eq!(text(&one, "digest"), text(&rows(&all, "contributors")[0], "digest"));
    // The digest is that of the document without its member `digest`.
    let CValue::Obj(mut body) = json(text(&one, "canonical")) else { panic!("no object") };
    assert_eq!(body.remove("digest"), Some(CValue::Str(text(&one, "digest").to_string())));
    let body = to_canonical_bytes(&CValue::Obj(body)).unwrap();
    assert_eq!(text(&one, "digest"), digest_bytes(&body).to_string());
    let (code, message) = error_of(ask(PortKind::Cli, "unc.show_contributor@1", r#"{"id":"uc:no_such@1.0.0"}"#));
    assert_eq!(code, ErrorCode::NotFound);
    assert!(!message.contains("no_such@"), "{message}");
}

#[test]
fn ac10_the_migration_sources_are_the_register() {
    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/mig/sources.json");
    let register = parse(&std::fs::read(file).unwrap()).unwrap();
    let mut want = ids(&register, "entries");
    want.sort();
    let all = computed(ask(PortKind::Cli, "migrate.list_sources@1", "{}"));
    assert_eq!(ids(&all, "entries"), want);
    let (code, _) = error_of(ask(PortKind::Cli, "migrate.list_sources@1", r#"{"status":"nonsense"}"#));
    assert_eq!(code, ErrorCode::ValidationError);
}

#[test]
fn migration_probe_uses_the_hosts_import_roots_and_compares_content_with_extension() {
    let command = "migrate.check_source@1";
    let base = temp_dir("migration");
    let csv = include_bytes!("../../../fixtures/mig/src/gate/points.csv");
    std::fs::write(base.join("points.csv"), csv).unwrap();
    std::fs::write(base.join("points.qif"), csv).unwrap();
    std::fs::write(base.join("unknown.csv"), b"not a point file").unwrap();
    let params = r#"{"file":"root:qa/points.csv"}"#;
    // Probe the shipped register. A detection signature is never itself an admission.
    let direct = computed(ask(PortKind::Cli, command, r#"{"format":"csv-points"}"#));
    assert_eq!(text(&direct, "format"), "csv-points");
    for kind in [PortKind::Cli, PortKind::Mcp] {
        let mut transport = tracker(host(plain_host(), kind, roots("qa", "import", &base)).into_transport());
        assert_eq!(computed(send(&mut transport, command, json(params))), direct);
        for name in ["points.qif", "unknown.csv", "../points.csv", "absent.csv", "points.exe"] {
            let reply = send(&mut transport, command, obj(&[("file", CValue::Str(format!("root:qa/{name}")))]));
            assert_eq!(reply.outcome, Outcome::Failed, "{name}: {reply:?}");
        }
        let raw = CValue::Str(base.join("points.csv").to_string_lossy().into_owned());
        assert_eq!(send(&mut transport, command, obj(&[("file", raw)])).outcome, Outcome::Failed);
    }
    for denied in [Roots::default(), roots("qa", "export", &base)] {
        let mut transport = tracker(host(plain_host(), PortKind::Cli, denied).into_transport());
        let reply = send(&mut transport, command, json(params));
        assert_eq!(detail(&reply, "bus_reason").as_deref(), Some("bad_root"), "{reply:?}");
    }
}

/// AC-3, AC-5 and AC-6 of CORE.REG.QRY on the host: two manifests by handle, what an agent may know of
/// them, and no file that is no manifest or lies elsewhere.
#[test]
fn two_manifests_are_compared_by_handle() {
    let command = "registry.diff_manifests@1";
    let fixtures =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap().join("fixtures/core/reg");
    let expected = |name: &str| parse(&std::fs::read(fixtures.join("qry").join(name)).unwrap()).unwrap();
    let ask = |kind, folder: &str, a: &str, b: &str| {
        let mut t = tracker(host(plain_host(), kind, roots("m", "import", &fixtures.join(folder))).into_transport());
        let file = |name: &str| {
            CValue::Str(if Path::new(name).is_absolute() { name.into() } else { format!("root:m/{name}") })
        };
        send(&mut t, command, obj(&[("a", file(a)), ("b", file(b))]))
    };
    let both = |kind| computed(ask(kind, "manifest", "v1.json", "v2.json"));
    assert_eq!(both(PortKind::Cli), expected("v1_v2.changes.json"));
    let audience = expected("audience.changes.json");
    for (kind, who) in [(PortKind::Cli, "person"), (PortKind::Mcp, "agent")] {
        let got = computed(ask(kind, "qry", "audience_a.manifest.json", "audience_b.manifest.json"));
        assert_eq!(&got, at(&audience, who));
    }
    let raw = fixtures.join("manifest/v1.json").to_string_lossy().into_owned();
    for kind in [PortKind::Cli, PortKind::Mcp] {
        for (a, code) in [
            ("tampered.json", ErrorCode::ValidationError),
            ("order.digest", ErrorCode::PolicyRefused),
            ("absent.json", ErrorCode::PreconditionFailed),
            ("../qry/cases.json", ErrorCode::RootEscape),
            (raw.as_str(), ErrorCode::RawPathRefused),
        ] {
            assert_eq!(error_of(ask(kind, "manifest", a, "v2.json")).0, code, "{a}");
        }
    }
}

/// With a project open the answers are the same, and the project is not touched.
#[test]
fn ac10_the_same_with_a_project() {
    let base = temp_dir("reads");
    let dir = new_project(&base);
    let contributors = computed(ask(PortKind::Cli, "unc.list_contributor@1", "{}"));
    let contributor = format!(r#"{{"id":"{}"}}"#, ids(&contributors, "contributors")[0]);
    // The approved-file success path for scoring is also exercised through the CLI
    // and project bus in quality_io.rs. Here a missing source must fail the same way.
    let asked = READS.map(|command| match command {
        "migrate.check_source@1" => (command, r#"{"format":"csv-points"}"#),
        "registry.describe_command@1" => (command, r#"{"id":"project.create_part"}"#),
        "unc.show_contributor@1" => (command, contributor.as_str()),
        _ => (command, "{}"),
    });
    for (command, params) in asked.into_iter().chain([("unc.show_contributor@1", r#"{"id":"uc:no_such@1.0.0"}"#)]) {
        let mut open = host(plain_host(), PortKind::Cli, roots("work", "export", &base));
        open.open_project(fid_compose::ProjectRef::Handle("root:work/p".to_string()), OpenMode::Read).unwrap();
        let with = send(&mut tracker(open.into_transport()), command, json(params));
        if command == "rdl.run_selftest@1" {
            // It keeps its record in the journal, so a project open for reading refuses it.
            assert_eq!(with.outcome, Outcome::Failed);
            assert_eq!(error_of(with).1, "the project is open read-only");
            continue;
        }
        let closed = host(plain_host(), PortKind::Cli, roots("work", "export", &base)).into_transport();
        let without = send(&mut tracker(closed), command, json(params));
        assert_eq!(with.outcome, without.outcome, "{command}");
        if command == "doctor.run_check@1" {
            // It measures this computer (determinism N): free memory and disk space change from one
            // run to the next, what the report concludes does not.
            let conclusion = |e: &Envelope| at(e.result.as_ref().unwrap(), "assessment").clone();
            assert_eq!(conclusion(&with), conclusion(&without), "{command}");
        } else {
            assert_eq!(with.result, without.result, "{command}");
        }
        assert_eq!(with.error.map(|e| e.message), without.error.map(|e| e.message), "{command}");
    }
    assert!(journal_headers(&dir).is_empty());
}
