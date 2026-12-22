//! Readings from hand gauges: what the program can do about them, and what it says about the rest.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
#[path = "common/lab.rs"]
mod lab;

use common::*;
use fid_bus_api::PortKind;
use fid_canon::CValue;
use fid_compose::ProjectRef;
use fid_store::OpenMode;
use lab::*;

const CHAR: &str = "0190a1b2-c3d4-7e5f-8a6b-1c2d3e4f5a6b";

fn writes() -> [(&'static str, Vec<(&'static str, CValue)>); 3] {
    let typed = [("char", s(CHAR)), ("run", s("run-1")), ("gauge", s("G-1"))];
    let with = |more: &[(&'static str, CValue)]| [&typed, more].concat();
    [
        ("report.enter_reading@1", with(&[("value", s("12.009 mm"))])),
        ("report.enter_series_reading@1", with(&[("values", CValue::Arr(vec![s("S1=12.009 mm")]))])),
        ("report.void_reading@1", vec![("reading", s(CHAR)), ("reason", s("typing error"))]),
    ]
}

/// The way of a script or an agent ends at the bus, and nothing is written.
#[test]
fn only_a_person_can_ask_to_enter_a_reading() {
    let lab = Lab::new("readings-script");
    for (command, params) in writes() {
        let reply = lab.call(command, &params);
        assert_eq!(detail(&reply, "bus_reason").as_deref(), Some("human_only"), "{command}: {reply:?}");
    }
    assert_eq!(lab.entries(), 0);
}

/// A person is told what it waits for.
#[test]
fn a_person_is_told_why_no_reading_can_be_entered() {
    let base = temp_dir("readings-person");
    new_project(&base);
    let mut h = host(confirming_host(), PortKind::Cli, roots("work", "export", &base));
    h.confirm_human().unwrap();
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    let mut t = tracker(h.into_transport());
    let before = journal_headers(&base.join("p")).len();
    for (command, params) in writes() {
        let reply = send(&mut t, command, obj(&params));
        let why = reply.error.unwrap_or_else(|| panic!("{command} was not refused")).message;
        assert!(why.contains("D-072"), "{command}: {why}");
    }
    assert_eq!(journal_headers(&base.join("p")).len(), before);
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn the_list_is_empty_and_no_gauge_is_known() {
    let lab = Lab::new("readings-reads");
    let none = lab.ok("report.list_reading@1", &[("run", s("run-1"))]);
    assert!(list(&none, &["readings"]).is_empty());
    lab.refused("report.list_reading@1", &[]);
    let gauge = [("gauge", s("G-1")), ("date", s("2026-12-22")), ("unit", s("mm"))];
    let why = lab.refused("report.check_gauge@1", &gauge);
    assert!(why.contains("no register of gauges"), "{why}");
}

#[cfg(target_os = "linux")]
#[path = "common/program.rs"]
mod program;

#[cfg(target_os = "linux")]
#[test]
fn the_program_says_the_same() {
    let pc = program::Computer::new("readings-program");
    pc.create_project();
    let none = pc.fid(&["report", "list-reading", "--run", "run-1"]);
    assert!(list(&none, &["readings"]).is_empty());
    let (code, reply) = pc.try_fid(&["report", "check-gauge", "--gauge", "G-1", "--date", "2026-12-22"]);
    assert_eq!(code, 4);
    assert!(reply.error.unwrap().message.contains("no register of gauges"));
    let enter = ["report", "enter-reading", "--char", CHAR, "--run", "run-1", "--value", "12.009 mm", "--gauge", "G-1"];
    let (code, reply) = pc.try_fid(&enter);
    assert!(code != 0 && reply.error.is_some());
}
