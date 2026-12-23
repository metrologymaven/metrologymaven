//! `CORE.BUS.POL.PROJ`, `TRUST.PROFILE.SELECT`, `TRUST.ESIG.MEANING` and the qualification status
//! on the composed host: what an agent asks for, who answers it, and what a project still
//! knows when it is opened again.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use common::*;
use fid_bus::port::LocalPort;
use fid_bus::principal::{ClientId, SessionId};
use fid_bus_api::{ApiReply, BusCall, BusPort, PortKind};
use fid_canon::CValue;
use fid_compose::{ComposedProject, Composition, OpenedProject, ProjectRef};
use fid_store::OpenMode;
use fid_surface::{ErrorCode, Outcome};
use fid_types::CommandId;
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn s(t: &str) -> CValue {
    CValue::Str(t.into())
}

fn project(name: &str) -> PathBuf {
    let base = temp_dir(name);
    new_project(&base);
    std::fs::create_dir(base.join("in")).unwrap();
    base
}

/// An agent whose client has authenticated, on a port of the composed bus.
struct Agent {
    port: LocalPort,
    _project: ComposedProject,
}

impl Agent {
    fn open(base: &Path, mode: OpenMode) -> Agent {
        let project = OpenedProject::open(&base.join("p"), mode).unwrap();
        let project = Composition::workspace().unwrap().compose_project(project).unwrap();
        let label = SessionId::new("agent").unwrap();
        let mut port = plain_host().open(PortKind::Mcp, label, Arc::clone(project.bus())).unwrap();
        port.authenticate_client_for_tests(ClientId::new("tester").unwrap());
        Agent { port, _project: project }
    }

    fn call(&mut self, command: &str, params: &[(&str, CValue)]) -> ApiReply {
        self.port.call(&BusCall { command: CommandId::parse(command).unwrap(), params: obj(params), dry_run: false })
    }

    fn file(&mut self, branch: &str) -> String {
        let asked = [("command", s("journal.protect_branch@1")), ("params", obj(&[("branch", s(branch))]))];
        let reply = self.call("request.file_request@1", &asked);
        let ApiReply::RequestFiled { request_id } = reply else { panic!("{reply:?}") };
        request_id
    }

    fn requests(&mut self, params: &[(&str, CValue)]) -> Vec<CValue> {
        let reply = self.call("request.list_requests@1", params);
        let ApiReply::Computed { result: Some(CValue::Obj(mut o)) } = reply else { panic!("{reply:?}") };
        let Some(CValue::Arr(list)) = o.remove("requests") else { panic!("{o:?}") };
        list
    }

    fn no(&mut self, command: &str, params: &[(&str, CValue)]) -> String {
        let reply = self.call(command, params);
        let ApiReply::Failed(e) = reply else { panic!("{reply:?}") };
        e.code().to_string()
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Who {
    Script,
    Person,
}

fn open(base: &Path, who: Who, mode: OpenMode) -> Track {
    let session = if who == Who::Person { confirming_host() } else { plain_host() };
    let mut h = host(session, PortKind::Cli, roots("work", "export", base));
    if who == Who::Person {
        h.confirm_human().unwrap();
    }
    h.open_project(ProjectRef::Handle("root:work/p".into()), mode).unwrap();
    tracker(h.into_transport())
}

fn ok(t: &mut Track, command: &str, params: &[(&str, CValue)]) -> CValue {
    let e = send(t, command, obj(params));
    assert!(e.error.is_none(), "{command}: {:?}", e.error);
    e.result.unwrap()
}

fn no(t: &mut Track, command: &str, params: &[(&str, CValue)]) -> ErrorCode {
    let e = send(t, command, obj(params));
    assert_eq!(e.outcome, Outcome::Failed, "{command}: {e:?}");
    e.error.unwrap().code
}

fn text(v: &CValue, key: &str) -> String {
    text_at(v, &[key]).unwrap_or_else(|| panic!("{key}: {v:?}"))
}

fn requests(t: &mut Track, params: &[(&str, CValue)]) -> Vec<CValue> {
    let CValue::Obj(mut o) = ok(t, "request.list_requests@1", params) else { panic!() };
    let Some(CValue::Arr(list)) = o.remove("requests") else { panic!("{o:?}") };
    list
}

/// CORE.BUS.POL.PROJ AC-1, AC-2, AC-5 and AC-6, over three sessions of one project on disk. A request waits for nobody
/// in particular (D-072): everybody sees it and may answer it, and the entry names who did.
#[test]
fn what_an_agent_asks_for_is_there_for_everybody() {
    let base = project("ledger-requests");
    let dir = base.join("p");
    let mut agent = Agent::open(&base, OpenMode::Write);
    let ids: Vec<String> = (0..3).map(|_| agent.file("main")).collect();
    let filed = agent.requests(&[]);
    assert_eq!(filed.iter().map(|r| text(r, "request")).collect::<Vec<_>>(), ids);
    for r in &filed {
        assert_eq!((text(r, "state"), text(r, "command")), ("pending".into(), "journal.protect_branch@1".into()));
    }
    let of = |i: usize| ("request", s(&ids[i]));
    // Nothing ran: the project has the three entries and no other.
    let commands =
        || -> Vec<String> { journal_headers(&dir).iter().filter_map(|h| text_at(h, &["command", "id"])).collect() };
    assert_eq!(commands(), ["request.file_request"; 3]);
    let reply = agent.call("request.withdraw_request@1", &[of(0)]);
    assert!(matches!(reply, ApiReply::Committed { .. }), "{reply:?}");
    assert_eq!(agent.no("request.withdraw_request@1", &[of(0)]), "precondition");
    let unknown = ("request", s("01900000-0000-7000-8000-000000000001"));
    assert_eq!(agent.no("request.withdraw_request@1", std::slice::from_ref(&unknown)), "not_found");
    drop(agent);

    // A script sees all of them, and answers one.
    let reason = ("reason", s("not now"));
    let mut script = open(&base, Who::Script, OpenMode::Write);
    let all = requests(&mut script, &[]);
    assert_eq!(all.iter().map(|r| text(r, "state")).collect::<Vec<_>>(), ["withdrawn", "pending", "pending"]);
    ok(&mut script, "request.reject_request@1", &[of(1), reason.clone()]);
    drop(script);
    assert_eq!(commands().len(), 5);
    let header = journal_headers(&dir).pop().unwrap();
    assert_eq!(text_at(&header, &["principal", "kind"]).as_deref(), Some("script"));

    let mut person = open(&base, Who::Person, OpenMode::Write);
    assert_eq!(no(&mut person, "request.reject_request@1", &[of(1), reason.clone()]), ErrorCode::PreconditionFailed);
    assert_eq!(no(&mut person, "request.reject_request@1", &[unknown, reason]), ErrorCode::NotFound);
    let pending = requests(&mut person, &[("state", s("pending"))]);
    assert_eq!(pending.iter().map(|r| text(r, "request")).collect::<Vec<_>>(), [ids[2].clone()]);
    drop(person);

    // The agent sees the answer, also in a project that is open for reading only.
    let answered = Agent::open(&base, OpenMode::Read).requests(&[("state", s("rejected"))]);
    assert_eq!(answered.iter().map(|r| text(r, "request")).collect::<Vec<_>>(), [ids[1].clone()]);
    assert!(format!("{answered:?}").contains("not now"), "{answered:?}");
}

/// A request belongs to the journal: undoing the work on the document does not take it back.
#[test]
fn a_request_stays_when_the_work_is_undone() {
    let base = project("ledger-undo");
    let mut script = open(&base, Who::Script, OpenMode::Write);
    ok(&mut script, "project.create_group@1", &[("name", s("g"))]);
    drop(script);
    Agent::open(&base, OpenMode::Write).file("main");
    let mut script = open(&base, Who::Script, OpenMode::Write);
    ok(&mut script, "project.create_group@1", &[("name", s("h"))]);
    ok(&mut script, "journal.undo@1", &[]);
    drop(script);
    assert_eq!(requests(&mut open(&base, Who::Person, OpenMode::Write), &[]).len(), 1);
}

/// TRUST.PROFILE.SELECT AC-1 to AC-5 and TRUST.ESIG.MEANING AC-1 and AC-2.
#[test]
fn a_person_sets_the_profile_and_everybody_sees_it() {
    let base = project("ledger-profile");
    let meanings = |t: &mut Track| -> Vec<String> {
        let CValue::Obj(o) = ok(t, "sign.list_meanings@1", &[]) else { panic!() };
        let CValue::Arr(list) = &o["meanings"] else { panic!() };
        list.iter().map(|m| text(m, "code")).collect()
    };
    let mut script = open(&base, Who::Script, OpenMode::Write);
    let shown = ok(&mut script, "sign.show_profile@1", &[]);
    assert_eq!((text(&shown, "name"), text(&shown, "origin")), ("lean".into(), "default".into()));
    let lean = text(&shown, "digest");
    let built_in = ["AUTHORED", "REVIEWED", "APPROVED", "RELEASED"];
    assert_eq!(meanings(&mut script), built_in);
    no(&mut script, "sign.set_profile@1", &[("name", s("regulated"))]);
    drop(script);
    assert!(journal_headers(&base.join("p")).is_empty());

    let mut person = open(&base, Who::Person, OpenMode::Write);
    let set = ok(&mut person, "sign.set_profile@1", &[("name", s("regulated"))]);
    assert_eq!((text(&set, "status"), text(&set, "old_digest")), ("changed".into(), lean));
    let again = ok(&mut person, "sign.set_profile@1", &[("name", s("regulated"))]);
    assert_eq!(text(&again, "status"), "unchanged");
    drop(person);

    let mut script = open(&base, Who::Script, OpenMode::Read);
    let shown = ok(&mut script, "sign.show_profile@1", &[]);
    assert_eq!((text(&shown, "name"), text(&shown, "origin")), ("regulated".into(), "set".into()));
    assert_eq!(text(&shown, "digest"), text(&set, "new_digest"));
    assert_eq!(meanings(&mut script), built_in);
}

/// QUAL.VALPACK.RECORD REQ-004 without a run: nothing is called qualified.
#[test]
fn a_project_without_a_run_is_not_qualified() {
    let base = project("ledger-qual");
    let mut script = open(&base, Who::Script, OpenMode::Write);
    let status = ok(&mut script, "validate.show_record@1", &[]);
    assert_eq!(text(&status, "status"), "NOT_QUALIFIED", "{status:?}");
    assert_eq!(no(&mut script, "validate.show_record@1", &[("id", s("sha256:00"))]), ErrorCode::NotFound);
}
