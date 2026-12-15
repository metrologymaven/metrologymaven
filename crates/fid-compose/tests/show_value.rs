//! Spec node CORE.PRJ.TREE.VALUE on a real project: `project.show_value@1`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus_api::PortKind;
use fid_canon::{digest_bytes, to_canonical_bytes, CValue};
use fid_compose::ProjectRef;
use fid_store::OpenMode;
use fid_surface::{Envelope, ErrorCode, Outcome};
use std::path::Path;

fn s(text: &str) -> CValue {
    CValue::Str(text.to_string())
}

fn open(base: &Path, mode: OpenMode) -> Track {
    let mut h = host(plain_host(), PortKind::Cli, roots("work", "export", base));
    h.open_project(ProjectRef::Handle("root:work/p".to_string()), mode).unwrap();
    tracker(h.into_transport())
}

/// Sends a command that commits: the text under `field` of its result.
fn made(t: &mut Track, command: &str, field: &str, params: &[(&str, CValue)]) -> String {
    let envelope = send(t, command, obj(params));
    assert_eq!(envelope.outcome, Outcome::Committed, "{command}: {envelope:?}");
    text_at(&envelope.result.unwrap(), &[field]).unwrap()
}

fn point_set(t: &mut Track, points: &[[f64; 3]]) -> String {
    let rows = points.iter().map(|p| CValue::Arr(p.iter().map(|c| CValue::Num(*c)).collect())).collect();
    made(t, "geo.create_point_set@1", "element", &[("name", s("p")), ("points", CValue::Arr(rows))])
}

fn show(t: &mut Track, id: &str, stage: Option<&str>) -> Envelope {
    let mut params = vec![("id", s(id))];
    params.extend(stage.map(|v| ("stage", s(v))));
    send(t, "project.show_value@1", obj(&params))
}

/// The points in a reply, after a check of the digest (AC-1).
fn points(envelope: &Envelope) -> Vec<[f64; 3]> {
    let Some(CValue::Obj(o)) = &envelope.result else { panic!("{envelope:?}") };
    let digest = digest_bytes(&to_canonical_bytes(&o["value"]).unwrap()).to_string();
    assert_eq!(o["digest"], s(&digest));
    assert_eq!((&o["type"], &o["state"]), (&s("element.point_set"), &s("current")));
    let CValue::Obj(value) = &o["value"] else { panic!() };
    let CValue::Arr(rows) = &value["points"] else { panic!() };
    let number = |v: &CValue| if let CValue::Num(x) = v { *x } else { panic!() };
    rows.iter().map(|r| if let CValue::Arr(r) = r { [0, 1, 2].map(|i| number(&r[i])) } else { panic!() }).collect()
}

fn refusal(envelope: &Envelope) -> ErrorCode {
    assert_eq!(envelope.outcome, Outcome::Failed, "{envelope:?}");
    envelope.error.clone().unwrap().code
}

/// AC-1, AC-3, AC-5.
#[test]
fn the_points_come_back_as_they_were_given() {
    let base = temp_dir("show-value");
    let dir = new_project(&base);
    let given = [[0.1, 0.0, -1.0 / 3.0], [1e-9, 0.0021, 2.0f64.powi(-60)]];
    let mut t = open(&base, OpenMode::Write);
    let group = made(&mut t, "project.create_group@1", "group", &[("name", s("g"))]);
    let id = point_set(&mut t, &given);
    drop(t);
    for mode in [OpenMode::Write, OpenMode::Read] {
        let mut t = open(&base, mode);
        assert_eq!(points(&show(&mut t, &id, None)), given, "{mode:?}");
        for (id, stage) in
            [(&group, None), (&"0190a0b0-0000-7000-8000-0000000000aa".to_string(), None), (&id, Some(&group))]
        {
            let stage: Option<&String> = stage;
            assert_eq!(refusal(&show(&mut t, id, stage.map(String::as_str))), ErrorCode::NotFound);
        }
    }
    assert_eq!(journal_headers(&dir).len(), 2);
}

/// AC-2.
#[test]
fn each_stage_has_its_own_value() {
    let base = temp_dir("show-stage");
    new_project(&base);
    let mut t = open(&base, OpenMode::Write);
    let part = made(&mut t, "project.create_part@1", "part", &[("label", s("P"))]);
    let revision = made(&mut t, "project.create_revision@1", "revision", &[("part", s(&part)), ("label", s("A"))]);
    let plan = made(&mut t, "project.create_plan@1", "plan", &[("revision", s(&revision))]);
    let run = made(&mut t, "project.create_run@1", "run", &[("plan", s(&plan)), ("revision", s(&revision))]);
    let mut stage =
        |label: &str| made(&mut t, "project.add_stage@1", "stage", &[("run", s(&run)), ("label", s(label))]);
    let (one, two) = (stage("1"), stage("2"));
    let id = point_set(&mut t, &[[1.0, 2.0, 3.0]]);
    let shown = show(&mut t, &id, None);
    assert_eq!(text_at(shown.result.as_ref().unwrap(), &["stage"]), Some(one.clone()));
    let empty = show(&mut t, &id, Some(&two));
    assert_eq!(refusal(&empty), ErrorCode::PreconditionFailed);
    assert!(format!("{empty:?}").contains("no value in stage"), "{empty:?}");
    assert_eq!(send(&mut t, "project.set_active_stage@1", obj(&[("stage", s(&two))])).outcome, Outcome::Committed);
    assert_eq!(refusal(&show(&mut t, &id, None)), ErrorCode::PreconditionFailed);
    assert_eq!(points(&show(&mut t, &id, Some(&one))), [[1.0, 2.0, 3.0]]);
}

/// AC-4: 10,000 points of 17 digits, with the longest exponents that a length has.
#[test]
fn the_largest_set_is_shown_whole() {
    let base = temp_dir("show-large");
    new_project(&base);
    let mut t = open(&base, OpenMode::Write);
    let given: Vec<[f64; 3]> = (1..=10_000u32)
        .map(|i| {
            let x = -(f64::from(i) / 7.0);
            [x, x * 1e-7, x * 1e-100]
        })
        .collect();
    let id = point_set(&mut t, &given);
    assert_eq!(points(&show(&mut t, &id, None)), given);
}
