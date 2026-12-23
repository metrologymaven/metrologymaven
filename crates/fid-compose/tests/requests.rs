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
    let done = send(&mut t, command, params["untrusted"].clone());
    assert_eq!(done.outcome, Outcome::Committed, "{done:?}");
    let Some(CValue::Obj(result)) = &done.result else { panic!() };
    let CValue::Obj(transform) = &result["transform"] else { panic!() };
    let bits = |x: f64| s(&format!("0x{:016x}", x.to_bits()));
    assert_eq!(transform["t"], CValue::Arr([0.0254, 0.002, 0.0].map(bits).to_vec()));
}
