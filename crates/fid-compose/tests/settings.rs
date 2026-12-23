//! `CORE.STO.SET` and `CORE.STO.PRIV` on the composed host, with a person whose presence a test
//! provider confirms, and with an agent.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use common::*;
use fid_bus_api::PortKind;
use fid_canon::CValue;
use fid_cli::dispatch::TargetTransport;
use fid_cli::target::Connector;
use fid_compose::{HostConnector, InProcessHost, ProjectRef, SettingsFiles};
use fid_store::OpenMode;
use fid_surface::jobs::{BusEvent, BusRequest, BusTransport, CountingKeySource, ManualClock, SendError, Tracker};
use fid_surface::{Envelope, ErrorCode, Outcome};
use fid_types::CommandId;
use std::path::Path;
use std::time::Duration;

fn s(t: &str) -> CValue {
    CValue::Str(t.into())
}

fn session(base: &Path, presence: bool, kind: PortKind) -> InProcessHost {
    let provider = if presence { confirming_host() } else { plain_host() };
    let files = SettingsFiles::new(base.join("user/settings.json"), base.join("machine/settings.json")).unwrap();
    host(provider, kind, roots("work", "export", base))
        .with_catalog_settings(base.join("user/journal"))
        .with_settings_files(files)
        .unwrap()
}

fn fields(v: Option<CValue>) -> std::collections::BTreeMap<String, CValue> {
    let Some(CValue::Obj(o)) = v else { panic!("{v:?}") };
    o
}

struct Opened(Box<dyn TargetTransport>);

impl BusTransport for Opened {
    fn send(&mut self, request: &BusRequest) -> Result<(), SendError> {
        self.0.send(request)
    }

    fn recv(&mut self) -> Option<BusEvent> {
        self.0.recv()
    }
}

type Person = Tracker<Opened, ManualClock, CountingKeySource>;

/// A session of a person who confirmed on their own journal, as `fid --confirm-human` opens it
/// without a project.
fn person(base: &Path) -> Person {
    let mut connector = HostConnector::new(session(base, true, PortKind::Cli)).unwrap();
    connector.confirm_human().unwrap();
    let transport = Box::new(connector).open_settings().unwrap_or_else(|e| panic!("{e:?}"));
    Tracker::new(Opened(transport), ManualClock::new(), CountingKeySource::new(0x0190_1234_5678))
}

fn ask(t: &mut Person, id: &str, params: CValue) -> Envelope {
    let id = t.submit(CommandId::parse(id).unwrap(), params, Duration::from_secs(60)).unwrap();
    t.pump(&mut ());
    t.take(id).unwrap().envelope
}

/// AC-4: an administrator setting changes for a person, with one entry of class A0 in the user's
/// journal. A script gets nowhere with it.
#[test]
fn a_person_changes_an_administrator_setting() {
    let base = temp_dir("settings-admin");
    let roots = CValue::Arr(vec![obj(&[("id", s("in")), ("kind", s("import")), ("path", s("/data"))])]);
    let set = [("key", s("bus.fs_roots")), ("scope", s("machine")), ("value", roots.clone())];
    let mut script = tracker(session(&base, false, PortKind::Cli).into_transport());
    let refused = send(&mut script, "settings.set_admin_value@1", obj(&set)).error.unwrap();
    assert!(matches!(refused.code, ErrorCode::PolicyRefused | ErrorCode::NotFound), "{refused:?}");
    assert!(!base.join("user").exists());

    let mut t = person(&base);
    let done = ask(&mut t, "settings.set_admin_value@1", obj(&set));
    assert_eq!(done.outcome, Outcome::Committed, "{done:?}");
    // It is not a way around the ordinary command.
    let ordinary = [("key", s("report.grid_pitch")), ("scope", s("user")), ("value", CValue::Num(50.0))];
    let refused = ask(&mut t, "settings.set_admin_value@1", obj(&ordinary));
    assert_eq!(refused.error.unwrap().code, ErrorCode::ValidationError);
    drop(t);
    let entries = journal_headers(&base.join("user/journal"));
    let commands: Vec<_> = entries.iter().filter_map(|h| text_at(h, &["command", "class"])).collect();
    assert_eq!(commands, ["A0"], "{entries:?}");
    let file = std::fs::read(base.join("machine/settings.json")).unwrap();
    let file = fid_canon::parse(&file).unwrap();
    assert_eq!(fields(fields(Some(file)).remove("values"))["bus.fs_roots"], roots);
}

/// CORE.STO.PRIV AC-5 and AC-6: consent by a person, and withdrawn.
#[test]
fn a_person_gives_consent_and_takes_it_back() {
    let base = temp_dir("settings-consent");
    let consent =
        |on: bool| ask(&mut person(&base), "settings.set_telemetry_consent@1", obj(&[("consent", CValue::Bool(on))]));
    let given = consent(true);
    assert_eq!(given.outcome, Outcome::Committed, "{given:?}");
    let shown = || {
        let mut t = tracker(session(&base, false, PortKind::Cli).into_transport());
        fields(send(&mut t, "settings.show_privacy@1", obj(&[])).result)
    };
    let state = shown();
    assert_eq!((&state["consent"], &state["changed_by_kind"]), (&CValue::Bool(true), &s("human")));
    // Another description than the one that was agreed to: off, with the reason.
    let file = base.join("user/settings.json");
    let text = std::fs::read_to_string(&file).unwrap();
    let CValue::Str(digest) = &state["description_digest"] else { panic!() };
    std::fs::write(&file, text.replace(digest.as_str(), &format!("sha256:{}", "0".repeat(64)))).unwrap();
    let state = shown();
    assert_eq!((&state["consent"], &state["reason"]), (&CValue::Bool(false), &s("description_changed")));
    std::fs::write(&file, text).unwrap();

    assert_eq!(consent(false).outcome, Outcome::Committed);
    assert_eq!(shown()["consent"], CValue::Bool(false));
    // The consent is no setting like another.
    let set = [
        ("key", s("privacy.telemetry_consent")),
        ("scope", s("user")),
        ("value", obj(&[("consent", CValue::Bool(true))])),
    ];
    let around = ask(&mut person(&base), "settings.set_value@1", obj(&set));
    assert_eq!(around.error.unwrap().code, ErrorCode::PolicyRefused);
    assert_eq!(shown()["consent"], CValue::Bool(false));
    // After a release-class entry a script can still change an ordinary setting.
    let mut script = tracker(session(&base, false, PortKind::Cli).into_transport());
    let pitch = [("key", s("report.grid_pitch")), ("scope", s("user")), ("value", CValue::Num(50.0))];
    let done = send(&mut script, "settings.set_value@1", obj(&pitch));
    assert_eq!(done.outcome, Outcome::Committed, "{done:?}");
}

/// AC-5: an agent changes nothing of the user or the computer, and no journal is made for it.
#[test]
fn an_agent_changes_no_setting_of_the_user() {
    let base = temp_dir("settings-agent");
    let project = new_project(&base);
    let mut h = session(&base, false, PortKind::Mcp);
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    let mut t = tracker(h.into_transport());
    for (command, key, scope) in [
        ("settings.set_value@1", "report.grid_pitch", "user"),
        ("settings.set_value@1", "viz.render.point_budget", "machine"),
        ("settings.reset_value@1", "report.grid_pitch", "user"),
        ("settings.set_admin_value@1", "bus.fs_roots", "machine"),
    ] {
        let mut params = vec![("key", s(key)), ("scope", s(scope))];
        if !command.contains("reset") {
            params.push(("value", CValue::Num(50.0)));
        }
        let e = send(&mut t, command, obj(&params)).error.unwrap();
        assert!(matches!(e.code, ErrorCode::PolicyRefused | ErrorCode::NotFound), "{command}: {e:?}");
    }
    let consent = send(&mut t, "settings.set_telemetry_consent@1", obj(&[("consent", CValue::Bool(true))]));
    assert!(matches!(consent.error.unwrap().code, ErrorCode::PolicyRefused | ErrorCode::NotFound));
    assert!(send(&mut t, "settings.list_values@1", obj(&[])).error.is_none());
    assert!(!base.join("user").exists() && !base.join("machine").exists());
    assert!(journal_headers(&project).is_empty());
}

/// A session without the user's journal says so and does not write a file or a project entry.
#[test]
fn without_a_journal_nothing_is_changed() {
    let base = temp_dir("settings-no-journal");
    let project = new_project(&base);
    let files = SettingsFiles::new(base.join("user/settings.json"), base.join("machine/settings.json")).unwrap();
    let mut h = host(plain_host(), PortKind::Cli, roots("work", "export", &base)).with_settings_files(files).unwrap();
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    let mut t = tracker(h.into_transport());
    let pitch = [("key", s("report.grid_pitch")), ("scope", s("user")), ("value", CValue::Num(50.0))];
    assert!(send(&mut t, "settings.set_value@1", obj(&pitch)).error.is_some());
    assert!(!base.join("user/settings.json").exists());
    assert!(journal_headers(&project).is_empty());
    // One without the files says that, also for a read.
    let mut t = tracker(host(plain_host(), PortKind::Cli, Default::default()).into_transport());
    let e = send(&mut t, "settings.list_values@1", obj(&[])).error.unwrap();
    assert!(e.code == ErrorCode::PreconditionFailed && e.message.contains("settings files"), "{e:?}");
}

/// First changes at the same time in one process, and after a start that was cut off when the folder
/// of the user's journal was there and empty.
#[test]
fn the_journal_of_the_user_is_made_once() {
    for round in 0..12 {
        let base = temp_dir(&format!("settings-first-{round}"));
        if round == 0 {
            std::fs::create_dir_all(base.join("user/journal")).unwrap();
        }
        let set = |key: &'static str, value: f64| {
            let mut t = tracker(session(&base, false, PortKind::Cli).into_transport());
            let params = [("key", s(key)), ("scope", s("user")), ("value", CValue::Num(value))];
            let done = send(&mut t, "settings.set_value@1", obj(&params));
            assert_eq!(done.outcome, Outcome::Committed, "{done:?}");
        };
        std::thread::scope(|scope| {
            scope.spawn(|| set("report.grid_pitch", 50.0));
            scope.spawn(|| set("journal.activity_log_keep", 5.0));
        });
        assert_eq!(journal_headers(&base.join("user/journal")).len(), 2);
        let left: Vec<_> = std::fs::read_dir(base.join("user")).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left.len(), 2, "{left:?}");
    }
}

/// An agent never learns where the approved folders are, from no answer and no refusal; a person does.
#[test]
fn an_agent_sees_no_folder() {
    let base = temp_dir("settings-paths").join("home-of-jane.doe");
    let project = new_project(&base);
    std::fs::create_dir_all(base.join("machine")).unwrap();
    let root =
        |id: &str, path: &Path| obj(&[("id", s(id)), ("kind", s("export")), ("path", s(path.to_str().unwrap()))]);
    let list = CValue::Arr(vec![root("work", &base), root("gone", &base.join("gone"))]);
    let values = obj(&[("bus.fs_roots", list.clone())]);
    let write = |file: &str, values: CValue| {
        std::fs::create_dir_all(base.join(file).parent().unwrap()).unwrap();
        let file_value = obj(&[("format", s("fid-settings/1")), ("values", values)]);
        std::fs::write(base.join(file), fid_canon::to_canonical_bytes(&file_value).unwrap()).unwrap();
    };
    write("machine/settings.json", values);
    write("user/settings.json", obj(&[("stats.catalog_path", s(base.join("catalog.db").to_str().unwrap()))]));
    let open = |kind| {
        let files = SettingsFiles::new(base.join("user/settings.json"), base.join("machine/settings.json")).unwrap();
        let roots = fid_bus::policy::fs::Roots::from_value(&list).unwrap();
        let mut h = host(plain_host(), kind, roots).with_settings_files(files).unwrap();
        h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
        tracker(h.into_transport())
    };
    let mut agent = open(PortKind::Mcp);
    let listed = send(&mut agent, "settings.list_values@1", obj(&[]));
    let shown = format!("{listed:?}");
    assert!(shown.contains("\"work\"") && !shown.contains("jane.doe"), "{shown}");
    let CValue::Arr(rows) = listed.result.unwrap() else { panic!() };
    let row = rows.iter().find(|r| text_at(r, &["key"]).as_deref() == Some("bus.fs_roots")).unwrap();
    let CValue::Obj(row) = row else { panic!() };
    let seen = |id: &str, usable| obj(&[("id", s(id)), ("kind", s("export")), ("usable", CValue::Bool(usable))]);
    assert_eq!(row["value"], CValue::Arr(vec![seen("work", true), seen("gone", false)]));

    let handle = |h: &str| obj(&[("source", s(h))]);
    let nowhere = s("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa");
    let raw = base.join("in.3mf");
    for (command, params) in [
        ("project.open_project@1", handle("root:gone/p")),
        ("project.open_project@1", handle("root:work/none")),
        ("project.open_project@1", handle("root:work/p")),
        ("project.open_project@1", handle("root:work/../x")),
        ("import.mesh_3mf@1", handle("root:work/in.3mf")),
        ("import.mesh_3mf@1", handle("root:gone/in.3mf")),
        ("registry.diff_manifests@1", obj(&[("a", s("root:work/a.json")), ("b", s("root:gone/b.json"))])),
        ("geo.describe_element@1", obj(&[("element", nowhere.clone())])),
        ("project.describe_element@1", obj(&[("id", nowhere)])),
        ("project.list_projects@1", obj(&[])),
        ("project.create_group@1", obj(&[("name", s("g"))])),
        ("settings.show_privacy@1", obj(&[])),
        ("journal.list_entries@1", obj(&[])),
        ("stats.query_results@1", obj(&[])),
    ] {
        let shown = format!("{:?}", send(&mut agent, command, params));
        assert!(!shown.contains("jane.doe"), "{command}: {shown}");
    }
    // The refusal of a raw path does not say more than what was sent.
    let refused = send(&mut agent, "import.mesh_3mf@1", handle(raw.to_str().unwrap()));
    assert!(!refused.error.unwrap().message.contains("jane.doe"));
    drop(agent);
    let shown = format!("{:?}", send(&mut open(PortKind::Cli), "settings.list_values@1", obj(&[])));
    assert!(shown.contains("jane.doe"));
    assert!(project.exists());
}

/// A change that was cut off after its entry: the file counts and the list says that they differ.
/// A consent counts only while the journal does not take it back.
#[test]
fn a_file_that_the_journal_does_not_agree_with_is_named() {
    let base = temp_dir("settings-cut");
    let file = base.join("user/settings.json");
    let set = |value: f64| {
        let mut t = tracker(session(&base, false, PortKind::Cli).into_transport());
        let params = [("key", s("report.grid_pitch")), ("scope", s("user")), ("value", CValue::Num(value))];
        assert_eq!(send(&mut t, "settings.set_value@1", obj(&params)).outcome, Outcome::Committed);
    };
    let row = || {
        let mut t = tracker(session(&base, false, PortKind::Cli).into_transport());
        let Some(CValue::Arr(rows)) = send(&mut t, "settings.list_values@1", obj(&[])).result else { panic!() };
        let row = rows.into_iter().find(|r| text_at(r, &["key"]).as_deref() == Some("report.grid_pitch"));
        let row = fields(row);
        (row["value"].clone(), row.get("journal").cloned())
    };
    set(50.0);
    assert_eq!(row(), (CValue::Num(50.0), None));
    let before = std::fs::read(&file).unwrap();
    set(75.0);
    std::fs::write(&file, before).unwrap();
    assert_eq!(row(), (CValue::Num(50.0), Some(s("differs"))));
    set(75.0);
    assert_eq!(row(), (CValue::Num(75.0), None));

    let consent =
        |on: bool| ask(&mut person(&base), "settings.set_telemetry_consent@1", obj(&[("consent", CValue::Bool(on))]));
    let shown = || {
        let mut t = tracker(session(&base, false, PortKind::Cli).into_transport());
        fields(send(&mut t, "settings.show_privacy@1", obj(&[])).result)
    };
    assert_eq!(consent(true).outcome, Outcome::Committed);
    assert_eq!(shown()["consent"], CValue::Bool(true));
    let given = std::fs::read(&file).unwrap();
    assert_eq!(consent(false).outcome, Outcome::Committed);
    std::fs::write(&file, &given).unwrap();
    let state = shown();
    assert_eq!((&state["consent"], &state["reason"]), (&CValue::Bool(false), &s("withdrawn_in_journal")));
    // The same file without an entry of a person is no consent, and a damaged journal is named.
    let journal = base.join("user/journal");
    std::fs::rename(&journal, base.join("user/away")).unwrap();
    assert_eq!(shown()["reason"], s("not_in_journal"));
    std::fs::rename(base.join("user/away"), &journal).unwrap();
    std::fs::write(journal.join("project.db"), b"no database").unwrap();
    assert_eq!((&shown()["consent"], &shown()["reason"]), (&CValue::Bool(false), &s("journal_unreadable")));
    assert_eq!(row(), (CValue::Num(75.0), Some(s("unreadable"))));
}

/// D-101: why the machine settings are not used can name the folder of a person, and an agent is not told.
#[test]
fn an_agent_is_not_told_why_the_machine_settings_are_not_used() {
    let why = "/etc/fiducial is not used: it is a link to /home/ada/cfg.";
    for (kind, told) in [(PortKind::Mcp, false), (PortKind::Cli, true)] {
        let h = host(plain_host(), kind, fid_bus::policy::fs::Roots::refused(why));
        let e = send(&mut tracker(h.into_transport()), "project.list_templates@1", obj(&[])).error.unwrap();
        assert_eq!(e.message.contains("ada"), told, "{e:?}");
        assert_eq!(e.message.contains("a person can see why"), !told, "{e:?}");
        assert!(e.message.contains("not used"), "{e:?}");
    }
}
