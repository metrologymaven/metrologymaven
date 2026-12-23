//! CORE.BUS.POL.PROJ on a real project: a request leaves a call for somebody else, anybody answers it, and
//! nothing needs one (D-072).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus_api::PortKind;
use fid_canon::CValue;
use fid_compose::{Composition, InProcessHost, ProjectRef};
use fid_store::OpenMode;
use fid_surface::{Envelope, Outcome};
use std::path::Path;

const LIST: &str = "request.list_requests@1";
const WITHDRAW: &str = "request.withdraw_request@1";
const REJECT: &str = "request.reject_request@1";
const GROUP: &str = "project.create_group@1";

fn s(text: &str) -> CValue {
    CValue::Str(text.to_string())
}

fn on(mut host: InProcessHost) -> Track {
    host.open_project(ProjectRef::Handle("root:work/p".to_string()), OpenMode::Write).unwrap();
    tracker(host.into_transport())
}

fn agent(base: &Path) -> Track {
    let roots = roots("work", "export", base);
    on(InProcessHost::with_agent(plain_host(), "Claude", roots, Composition::workspace().unwrap()).unwrap())
}

fn script(base: &Path) -> Track {
    on(host(plain_host(), PortKind::Cli, roots("work", "export", base)))
}

fn reason(e: &Envelope) -> String {
    assert_eq!(e.outcome, Outcome::Failed, "{e:?}");
    detail(e, "bus_reason").unwrap()
}

fn file(t: &mut Track, name: &str) -> String {
    let filed = send(t, FILE_REQUEST, asked(GROUP, obj(&[("name", s(name))])));
    assert_eq!(filed.outcome, Outcome::RequestFiled, "{filed:?}");
    filed.request_id.unwrap()
}

fn list(t: &mut Track, state: &[(&str, CValue)]) -> Vec<CValue> {
    let listed = send(t, LIST, obj(state));
    assert_eq!(listed.outcome, Outcome::Computed, "{listed:?}");
    let Some(CValue::Obj(o)) = listed.result else { panic!() };
    let CValue::Arr(rows) = &o["requests"] else { panic!() };
    rows.clone()
}

/// What an agent leaves is there for everybody, with its parameters, and whoever answers is named.
#[test]
fn a_request_is_read_and_answered_by_anybody() {
    let base = temp_dir("requests");
    new_project(&base);
    let dir = base.join("p");
    let mut t = agent(&base);
    let (first, second, third) = (file(&mut t, "bores"), file(&mut t, "slots"), file(&mut t, "faces"));
    let ids: Vec<_> = list(&mut t, &[]).iter().map(|r| text_at(r, &["request"]).unwrap()).collect();
    assert_eq!(ids, [first.clone(), second.clone(), third.clone()]);
    // The agent takes one back itself, once.
    let back = obj(&[("request", s(&first))]);
    assert_eq!(send(&mut t, WITHDRAW, back.clone()).outcome, Outcome::Committed);
    assert_eq!(reason(&send(&mut t, WITHDRAW, back.clone())), "invalid_transition");
    drop(t);

    // A script in another process reads what was asked, on whichever branch.
    let mut t = script(&base);
    let waiting = list(&mut t, &[("state", s("pending"))]);
    assert_eq!(waiting.len(), 2);
    assert_eq!(text_at(&waiting[0], &["command"]).as_deref(), Some(GROUP));
    assert_eq!(text_at(&waiting[0], &["params", "untrusted", "name"]).as_deref(), Some("slots"));
    assert_eq!(text_at(&waiting[0], &["requester", "id"]).as_deref(), Some("claude"));
    let no = obj(&[("request", s(&second)), ("reason", s("they are not on the drawing"))]);
    assert_eq!(send(&mut t, REJECT, no.clone()).outcome, Outcome::Committed);
    assert_eq!(reason(&send(&mut t, REJECT, no)), "invalid_transition");
    assert_eq!(reason(&send(&mut t, WITHDRAW, back)), "invalid_transition");
    drop(t);

    // Another session of an agent withdraws a request that is not its own.
    let mut t = agent(&base);
    assert_eq!(send(&mut t, WITHDRAW, obj(&[("request", s(&third))])).outcome, Outcome::Committed);
    let all = list(&mut t, &[]);
    let state = |r: &CValue| (text_at(r, &["state"]).unwrap(), text_at(r, &["resolved_by", "kind"]).unwrap());
    let states: Vec<_> = all.iter().map(state).collect();
    let is = |state: &str, kind: &str| (state.to_owned(), kind.to_owned());
    assert_eq!(states, [is("withdrawn", "agent"), is("rejected", "script"), is("withdrawn", "agent")]);
    assert_eq!(text_at(&all[1], &["reason"]).as_deref(), Some("they are not on the drawing"));
    assert_eq!(send(&mut t, "journal.verify_chain@1", obj(&[])).outcome, Outcome::Computed);
    drop(t);
    // No group was made by any of it.
    assert!(journal_headers(&dir)
        .iter()
        .all(|h| text_at(h, &["command", "id"]).as_deref() != Some("project.create_group")));
}

/// Whoever approves sees what a plain number counts: 25.4 is metres here, however large that is.
#[test]
fn a_plain_number_is_told_with_its_unit() {
    let base = temp_dir("requests-units");
    new_project(&base);
    let mut t = agent(&base);
    let row = |x: f64| CValue::Arr(vec![CValue::Num(x), CValue::Num(0.0), CValue::Num(0.0)]);
    for points in [vec![row(25.4)], vec![row(1.0); 30]] {
        let call = obj(&[("name", s("= 3 mm")), ("points", CValue::Arr(points))]);
        assert_eq!(send(&mut t, FILE_REQUEST, asked("geo.create_point_set@1", call)).outcome, Outcome::RequestFiled);
    }
    file(&mut t, "no numbers");
    let told = |r: &CValue| match r {
        CValue::Obj(o) => match o.get("quantities") {
            Some(CValue::Arr(all)) => all.clone(),
            None => Vec::new(),
            other => panic!("{other:?}"),
        },
        _ => panic!(),
    };
    let rows = list(&mut t, &[]);
    assert_eq!(told(&rows[0]), ["points[0][0] = 25.4 m", "points[0][1] = 0 m", "points[0][2] = 0 m"].map(s));
    // Many are cut, and it says so.
    let many = told(&rows[1]);
    assert_eq!((many.len(), &many[60]), (61, &s("and 30 more, in the same units")));
    assert!(told(&rows[2]).is_empty());
    drop(t);
    std::fs::remove_dir_all(base).unwrap();
}

/// A request that could not be carried out is refused, and one that nobody knows is not answered.
#[test]
fn only_what_could_run_is_filed() {
    let base = temp_dir("requests-refused");
    new_project(&base);
    let mut t = agent(&base);
    let before = journal_headers(&base.join("p")).len();
    for (command, params) in [
        ("settings.set_admin_value@1", obj(&[])),
        ("no.such_command@1", obj(&[])),
        (FILE_REQUEST, asked(GROUP, obj(&[("name", s("x"))]))),
        (GROUP, obj(&[("title", s("x"))])),
    ] {
        let e = send(&mut t, FILE_REQUEST, asked(command, params));
        assert_eq!(e.outcome, Outcome::Failed, "{command}: {e:?}");
    }
    let unknown = obj(&[("request", s("0193a5b0-1c2d-7e3f-8a4b-5c6d7e8f9a0b"))]);
    assert_eq!(reason(&send(&mut t, WITHDRAW, unknown)), "unknown_request");
    assert!(list(&mut t, &[]).is_empty());
    assert_eq!(journal_headers(&base.join("p")).len(), before);
}

const APPROVE: &str = "request.approve_request@1";

/// One step: the command runs as it was filed, its entry closes the request and names who approved and who asked.
#[test]
fn an_approval_runs_the_command_and_closes_the_request() {
    let base = temp_dir("requests-approved");
    new_project(&base);
    let dir = base.join("p");
    let mut t = agent(&base);
    let (first, second) = (file(&mut t, "bores"), file(&mut t, "slots"));
    drop(t);

    let mut t = script(&base);
    let id = |id: &str| obj(&[("request", s(id))]);
    let before = journal_headers(&dir).len();
    let done = send(&mut t, APPROVE, id(&first));
    assert_eq!(done.outcome, Outcome::Committed, "{done:?}");
    let result = done.result.unwrap();
    assert_eq!(text_at(&result, &["command"]).as_deref(), Some(GROUP));
    let group = text_at(&result, &["result", "group"]).unwrap();
    let headers = journal_headers(&dir);
    let entry = headers.last().unwrap();
    assert_eq!(headers.len(), before + 1, "one entry for both");
    assert_eq!(text_at(entry, &["command", "id"]).as_deref(), Some("project.create_group"));
    assert_eq!(text_at(entry, &["principal", "kind"]).as_deref(), Some("script"));
    assert_eq!(text_at(entry, &["branch"]).as_deref(), Some("main"));
    let rename = |t: &mut Track, name: &str| {
        send(t, "project.rename_element@1", obj(&[("id", s(&group)), ("name", s(name))])).outcome
    };
    assert_eq!(rename(&mut t, "there"), Outcome::Committed);
    let of = |t: &mut Track, id: &str| {
        list(t, &[]).into_iter().find(|r| text_at(r, &["request"]).as_deref() == Some(id)).unwrap()
    };
    let row = of(&mut t, &first);
    assert_eq!(text_at(&row, &["state"]).as_deref(), Some("approved"));
    assert_eq!(text_at(&row, &["resolved_by", "kind"]).as_deref(), Some("script"));
    assert_eq!(text_at(&row, &["requester", "kind"]).as_deref(), Some("agent"));
    // Once.
    for command in [APPROVE, WITHDRAW] {
        assert_eq!(reason(&send(&mut t, command, id(&first))), "invalid_transition", "{command}");
    }
    let nobody = "0193a5b0-1c2d-7e3f-8a4b-5c6d7e8f9a0b";
    assert_eq!(reason(&send(&mut t, APPROVE, id(nobody))), "unknown_request");
    // What is approved is what was filed: the call takes no other parameters.
    let more = obj(&[("request", s(&second)), ("params", obj(&[("name", s("mine"))]))]);
    assert_eq!(reason(&send(&mut t, APPROVE, more)), "schema");
    let replayed = send(&mut t, "journal.replay_exact@1", obj(&[("branch", s("main"))]));
    let report = replayed.result.unwrap();
    assert_eq!(text_at(&report, &["aggregate"]).as_deref(), Some("IDENTICAL"), "{report:?}");
    drop(t);

    // An agent approves as well, also its own, and the record says that it was the agent.
    let mut t = agent(&base);
    assert_eq!(send(&mut t, APPROVE, id(&second)).outcome, Outcome::Committed);
    let row = of(&mut t, &second);
    assert_eq!(text_at(&row, &["resolved_by", "kind"]).as_deref(), Some("agent"));
    drop(t);
    let headers = journal_headers(&dir);
    assert_eq!(text_at(headers.last().unwrap(), &["branch"]).as_deref(), Some("agent/claude/2"));
}

/// An approval opens nothing: what its command refuses it refuses, and the request goes on waiting.
#[test]
fn an_approval_that_is_refused_leaves_the_request() {
    let base = temp_dir("requests-refused-late");
    new_project(&base);
    let mut t = script(&base);
    let made = send(&mut t, GROUP, obj(&[("name", s("here"))])).result.unwrap();
    let group = text_at(&made, &["group"]).unwrap();
    let ask = |t: &mut Track, command: &str, params: CValue| {
        let filed = send(t, FILE_REQUEST, asked(command, params));
        assert_eq!(filed.outcome, Outcome::RequestFiled, "{filed:?}");
        filed.request_id.unwrap()
    };
    let made = send(&mut t, GROUP, obj(&[("name", s("goes"))])).result.unwrap();
    let goes = text_at(&made, &["group"]).unwrap();
    let late = ask(&mut t, "project.rename_element@1", obj(&[("id", s(&group)), ("name", s("late"))]));
    assert_eq!(send(&mut t, "journal.undo@1", obj(&[])).outcome, Outcome::Failed, "a request is a barrier");
    drop(t);
    // On the branch of an agent that has renamed it away nothing is different, but a group that is gone is.
    let before = journal_headers(&base.join("p")).len();
    let mut t = script(&base);
    // What names nothing is refused at once. What names something waits, and that can be deleted meanwhile.
    let rename = |id: &str| asked("project.rename_element@1", obj(&[("id", s(id)), ("name", s("x"))]));
    let nothing = send(&mut t, FILE_REQUEST, rename("0193a5b0-1c2d-7e3f-8a4b-5c6d7e8f9a0b"));
    assert_eq!((nothing.outcome.clone(), reason(&nothing).as_str()), (Outcome::Failed, "bad_reference"), "{nothing:?}");
    let gone = ask(&mut t, "project.rename_element@1", obj(&[("id", s(&goes)), ("name", s("x"))]));
    let deleted = send(&mut t, "project.delete_element@1", obj(&[("ids", CValue::Arr(vec![s(&goes)]))]));
    assert_eq!(deleted.outcome, Outcome::Committed, "{deleted:?}");
    let refused = send(&mut t, APPROVE, obj(&[("request", s(&gone))]));
    assert_eq!(refused.outcome, Outcome::Failed, "{refused:?}");
    assert_eq!(journal_headers(&base.join("p")).len(), before + 2, "only the request itself and the deletion");
    assert_eq!(list(&mut t, &[("state", s("pending"))]).len(), 2);
    assert_eq!(send(&mut t, APPROVE, obj(&[("request", s(&late))])).outcome, Outcome::Committed);
    // Nobody asks for an approval, which could go round in circles.
    let loop_ = send(&mut t, FILE_REQUEST, asked(APPROVE, obj(&[("request", s(&gone))])));
    assert_eq!(reason(&loop_), "schema");
}

/// Whoever reads a request gets the parameters as they were typed, units and all, so running the command with them
/// does what was asked.
#[test]
fn a_request_keeps_the_units_that_were_typed() {
    let base = temp_dir("requests-units");
    new_project(&base);
    // One length with its own unit and two plain numbers in the unit of the call.
    let stated = obj(&[("value", s("25.4")), ("unit", s("mm"))]);
    let moved = CValue::Arr(vec![stated, CValue::Num(2.0), CValue::Num(0.0)]);
    let frame = obj(&[("name", s("fixture")), ("mode", s("nested")), ("translate", moved), ("unit", s("mm"))]);
    let command = "align.create_frame@1";
    let mut t = agent(&base);
    let filed = send(&mut t, FILE_REQUEST, asked(command, frame.clone()));
    assert_eq!(filed.outcome, Outcome::RequestFiled, "{filed:?}");
    drop(t);
    let mut t = script(&base);
    let waiting = list(&mut t, &[]);
    let CValue::Obj(row) = &waiting[0] else { panic!() };
    let CValue::Obj(params) = &row["params"] else { panic!() };
    assert_eq!(params["untrusted"], frame);
    let bits = |x: f64| s(&format!("0x{:016x}", x.to_bits()));
    let moved = CValue::Arr([0.0254, 0.002, 0.0].map(bits).to_vec());
    let done = send(&mut t, APPROVE, obj(&[("request", row["request"].clone())]));
    assert_eq!(done.outcome, Outcome::Committed, "{done:?}");
    assert_eq!(text_at(done.result.as_ref().unwrap(), &["command"]).as_deref(), Some(command));
    let Some(CValue::Obj(result)) = &done.result else { panic!() };
    let CValue::Obj(result) = &result["result"] else { panic!() };
    let CValue::Obj(transform) = &result["transform"] else { panic!() };
    assert_eq!(transform["t"], moved);
}
