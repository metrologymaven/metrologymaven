//! Spec nodes AUTO.PROG.EDIT.OPS, .REFACT and .VIEWS on the library. The programs and the expected
//! views come from `fixtures/program/edit/make_fixtures.py`; other expected values are written by
//! hand. The commands on a real project are tested in `crates/fid-compose/tests/programs.rs`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_bus::handler::CancelToken;
use fid_bus::principal::{PrincipalId, PrincipalKind, PrincipalRef};
use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_program::edit::views::{command_view, page, summary_view, Block, Facts, Row, Tag, PAGE};
use fid_program::edit::{
    delete_steps, extract_subroutine, insert_steps, move_steps, rename_variable, update_step, wrap_steps, EditError,
    Edited, Position, Wrapper,
};
use fid_program::interp::call::RunScope;
use fid_program::interp::{Interpreter, Invocation, Ports, RunArgs, RunEnd, RunState, StepBus, StepReply};
use fid_program::{check_program, Arg, Binding, CheckResult, Program, Step, StepKind, Uuid7};
use fid_registry::{Catalogue, Manifest};
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

fn bytes(rel: &str) -> Vec<u8> {
    std::fs::read(format!("{}/../../fixtures/{rel}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn program(name: &str) -> Program {
    Program::parse(&bytes(&format!("program/edit/{name}.json"))).unwrap()
}

fn sid(group: u32, n: u32) -> Uuid7 {
    Uuid7::parse(&format!("0190d000-0000-7000-8000-{group:04x}{n:08x}")).unwrap()
}

const BASE: u32 = 17;
const MACRO: u32 = 18;

fn list(group: u32, ns: &[u32]) -> Vec<Uuid7> {
    ns.iter().map(|n| sid(group, *n)).collect()
}

/// An ID source that counts from `99:1`.
fn ids() -> impl FnMut() -> Result<Uuid7, String> {
    let mut n = 0;
    move || {
        n += 1;
        Ok(sid(99, n))
    }
}

fn at(text: &str) -> Position {
    Position::parse(text).unwrap()
}

fn json(text: &str) -> CValue {
    parse(text.as_bytes()).unwrap()
}

fn manifest() -> Manifest {
    Manifest::from_json(&bytes("manifest/prog-demo.json")).unwrap()
}

fn catalogue() -> Catalogue {
    Catalogue::from_json(&bytes("program/types/catalogue.json")).unwrap()
}

fn check(p: &Program) -> CheckResult {
    check_program(&p.to_canonical().unwrap(), &manifest(), Digest::from_bytes([0; 32]), &catalogue())
}

fn codes(p: &Program) -> Vec<&'static str> {
    check(p).diagnostics.iter().map(|d| d.code).collect()
}

fn code(r: Result<Edited, EditError>) -> &'static str {
    r.unwrap_err().code()
}

fn main_ids(p: &Program) -> Vec<Uuid7> {
    p.main.iter().map(|s| s.step_id).collect()
}

const NOTE: &str = r#"{"kind":"comment","text":"new"}"#;

// ------------------------------------------------------------------ OPS

#[test]
fn insert_puts_new_steps_in_any_block_and_keeps_the_others() {
    let p = program("base");
    let old = p.step_ids();
    assert_eq!(old.len(), 12);
    // AC-1.
    let e = insert_steps(&p, &at("main:3"), vec![json(NOTE)], &mut ids()).unwrap();
    assert_eq!((e.changed.clone(), e.new_ids.clone()), (vec![sid(99, 1)], vec![sid(99, 1)]));
    assert_eq!(e.program.main[3].step_id, sid(99, 1));
    let left: Vec<_> = e.program.step_ids().into_iter().filter(|s| *s != sid(99, 1)).collect();
    assert_eq!(left, old);

    let (l, i) = (sid(BASE, 3), sid(BASE, 5));
    let places = [
        format!("{l}/body:end"),
        format!("{i}/branch0:0"),
        format!("{i}/else:1"),
        "sub/fix:2".to_string(),
        "main:end".to_string(),
    ];
    // The step before the new one in document order.
    for (place, before) in places.iter().zip([7, 5, 7, 12, 10]) {
        let e = insert_steps(&p, &at(place), vec![json(NOTE)], &mut ids()).unwrap();
        let all = e.program.step_ids();
        let i = all.iter().position(|s| *s == sid(99, 1)).unwrap();
        assert_eq!((all[i - 1], all.len()), (sid(BASE, before), 13), "{place}");
    }
    // Steps inside a new step get IDs too.
    let nested =
        json(r#"{"kind":"if","branches":[{"cond":"true","body":[{"kind":"comment","text":"a"}]}],"else_body":[]}"#);
    let e = insert_steps(&p, &at("main:0"), vec![nested, json(NOTE)], &mut ids()).unwrap();
    assert_eq!(e.program.step_ids()[..3], list(99, &[1, 2, 3])[..]);
}

#[test]
fn insert_refuses_bad_places_and_bad_steps() {
    let p = program("base");
    for text in ["main", "main:-1", "main:01", "main:x", "other:0", "sub/fix", "x/body:0", ":0", "main:+1"] {
        assert_eq!(Position::parse(text).unwrap_err().code(), "bad_position", "{text}");
    }
    let one = |place: &str, step: &str| code(insert_steps(&p, &at(place), vec![json(step)], &mut ids()));
    let (comment, branch) = (format!("{}/body:0", sid(BASE, 1)), format!("{}/branch1:0", sid(BASE, 5)));
    for place in ["main:8", "sub/none:0", &comment, &branch, &format!("{}/body:0", sid(5, 5))] {
        assert_eq!(one(place, NOTE), "bad_position", "{place}");
    }
    let own = format!(r#"{{"kind":"comment","step_id":"{}","text":"x"}}"#, sid(5, 5));
    for step in [&own, r#"{"kind":"comment"}"#, r#"{"kind":"nope"}"#, "3", r#"{"kind":"comment","text":"x","y":1}"#] {
        assert_eq!(one("main:0", step), "invalid_edit", "{step}");
    }
    assert_eq!(code(insert_steps(&p, &at("main:0"), Vec::new(), &mut ids())), "invalid_edit");
    let mut none = || Err("empty".to_string());
    assert_eq!(code(insert_steps(&p, &at("main:0"), vec![json(NOTE)], &mut none)), "id_source");
}

#[test]
fn move_and_delete_keep_every_other_step() {
    let p = program("macro");
    // AC-2.
    let e = move_steps(&p, &list(MACRO, &[4, 5]), &at("main:end")).unwrap();
    assert_eq!(main_ids(&e.program), list(MACRO, &[1, 2, 3, 6, 7, 8, 9, 4, 5]));
    assert_eq!((e.changed, e.new_ids), (list(MACRO, &[4, 5]), vec![]));
    // The listed order is the new order; the index does not count the moved steps.
    let e = move_steps(&p, &list(MACRO, &[5, 4]), &at("main:3")).unwrap();
    assert_eq!(main_ids(&e.program), list(MACRO, &[1, 2, 3, 5, 4, 6, 7, 8, 9]));

    let p = program("base");
    let body = format!("{}/body:0", sid(BASE, 3));
    let e = move_steps(&p, &list(BASE, &[10, 7]), &at(&body)).unwrap();
    assert_eq!(e.program.step_ids(), list(BASE, &[1, 2, 3, 10, 7, 4, 5, 6, 8, 9, 11, 12]));
    // Not into itself, not twice, not a step together with one inside it, and only known steps.
    assert_eq!(code(move_steps(&p, &list(BASE, &[3]), &at(&body))), "bad_position");
    for (steps, want) in [
        (vec![5, 5], "invalid_edit"),
        (vec![], "invalid_edit"),
        (vec![5, 6], "invalid_edit"),
        (vec![99], "unknown_step"),
    ] {
        assert_eq!(code(move_steps(&p, &list(BASE, &steps), &at("main:0"))), want, "{steps:?}");
    }
    // A deleted step takes those inside it along.
    let e = delete_steps(&p, &list(BASE, &[5, 6, 11])).unwrap();
    assert_eq!(e.program.step_ids(), list(BASE, &[1, 2, 3, 4, 8, 9, 10, 12]));
    assert_eq!(e.changed, list(BASE, &[5, 6, 7, 11]));
    assert_eq!(code(delete_steps(&p, &list(BASE, &[13]))), "unknown_step");
}

#[test]
fn update_replaces_fields_and_never_loses_a_step() {
    let p = program("base");
    let up = |n: u32, patch: &str| update_step(&p, sid(BASE, n), json(patch), &mut ids());
    let e = up(10, r#"{"args":{"feature":{"literal":"slot"},"samples":{"literal":3}},"bind":"m"}"#).unwrap();
    let StepKind::Invoke { args, bind, command, .. } = &e.program.main[5].kind else { panic!() };
    assert_eq!((args["samples"].clone(), bind.as_deref()), (Arg::Literal(CValue::Num(3.0)), Some("m")));
    assert_eq!((command.as_str(), e.changed), ("demo.measure", vec![sid(BASE, 10)]));
    let e = up(4, r#"{"bind":null}"#).unwrap();
    assert!(codes(&e.program).contains(&"undeclared"));
    // AC-5: a type error is a diagnostic, not a refusal.
    let e = up(10, r#"{"args":{"feature":{"literal":"slot"},"samples":{"expr":"\"many\""}}}"#).unwrap();
    assert_eq!(codes(&e.program)[0], "type_mismatch");

    // The branches of an `if`, with one step kept and one new.
    let kept = format!(r#"{{"kind":"assign","step_id":"{}","var":"total","expr":"1"}}"#, sid(BASE, 6));
    let e = up(5, &format!(r#"{{"branches":[{{"cond":"true","body":[{kept},{NOTE}]}}]}}"#)).unwrap();
    assert_eq!(e.program.step_ids()[4..8], [sid(BASE, 5), sid(BASE, 6), sid(99, 1), sid(BASE, 7)]);
    assert_eq!(e.changed, [sid(BASE, 5), sid(99, 1)]);

    let stranger = format!(r#"{{"else_body":[{{"kind":"comment","step_id":"{}","text":"x"}}]}}"#, sid(BASE, 1));
    let bad = [
        (5, r#"{"else_body":[]}"#),
        (5, stranger.as_str()),
        (1, r#"{"step_id":"0190d000-0000-7000-8000-000000000009"}"#),
        (1, "{}"),
        (1, "[]"),
        (1, r#"{"text":null}"#),
        (1, r#"{"colour":"red"}"#),
        (1, r#"{"kind":"label"}"#),
    ];
    for (n, patch) in bad {
        assert_eq!(code(up(n, patch)), "invalid_edit", "{patch}");
    }
    assert_eq!(code(up(77, r#"{"text":"x"}"#)), "unknown_step");
}

// ------------------------------------------------------------------ REFACT

fn wrapper(text: &str) -> Result<Wrapper, EditError> {
    Wrapper::from_value(&json(text))
}

const FOUR: &str = r#"{"kind":"loop","mode":"counted","var":"i","from":"1","to":"4","max_iterations":4}"#;

#[test]
fn wrap_puts_a_run_into_a_loop_or_an_if() {
    let whole = program("macro");
    // S7 reads what S4 binds, which the loop would hide.
    let p = delete_steps(&whole, &list(MACRO, &[7])).unwrap().program;
    let run = list(MACRO, &[3, 4, 5, 6]);
    let e = wrap_steps(&p, &run, wrapper(FOUR).unwrap(), &mut ids()).unwrap();
    assert_eq!(main_ids(&e.program), [list(MACRO, &[1, 2]), list(99, &[1]), list(MACRO, &[8, 9])].concat());
    let StepKind::Loop { body, max_iterations: 4, .. } = &e.program.main[2].kind else { panic!() };
    assert_eq!(body, &p.main[2..6]);
    assert_eq!((codes(&e.program), e.changed), (vec![], list(99, &[1])));
    let e = wrap_steps(&whole, &run, wrapper(FOUR).unwrap(), &mut ids()).unwrap();
    assert!(codes(&e.program).contains(&"undeclared"));
    // Listed in any order, and inside a body.
    let p = program("base");
    let e = wrap_steps(&p, &list(BASE, &[5, 4]), wrapper(r#"{"kind":"if","cond":"total < 9"}"#).unwrap(), &mut ids());
    let e = e.unwrap();
    assert_eq!(e.program.step_ids()[2..5], [sid(BASE, 3), sid(99, 1), sid(BASE, 4)]);
    assert_eq!(codes(&e.program), Vec::<&str>::new());

    for bad in [
        r#"{"kind":"if"}"#,
        r#"{"kind":"if","cond":"true","body":[]}"#,
        r#"{"kind":"loop","mode":"while","cond":"true"}"#,
        r#"{"kind":"loop","mode":"while","cond":"true","max_iterations":1.5}"#,
        r#"{"kind":"loop","mode":"until","cond":"true","max_iterations":1}"#,
        r#"{"kind":"comment","cond":"x"}"#,
        "1",
    ] {
        assert_eq!(wrapper(bad).unwrap_err().code(), "invalid_edit", "{bad}");
    }
}

/// AC-3: a gap, two blocks, and a jump over the edge of the run in either direction.
#[test]
fn a_run_is_contiguous_and_no_jump_crosses_its_edge() {
    let p = program("macro");
    let wrap = |p: &Program, steps: &[Uuid7]| wrap_steps(p, steps, wrapper(FOUR).unwrap(), &mut ids());
    assert_eq!(code(wrap(&p, &list(MACRO, &[3, 5]))), "not_contiguous");
    assert_eq!(code(wrap(&program("base"), &list(BASE, &[3, 4]))), "not_contiguous");
    assert_eq!(code(wrap(&program("base"), &list(BASE, &[10, 11]))), "not_contiguous");
    let step = |n, kind| Step { step_id: sid(50, n), kind };
    let mut p = p;
    p.main.insert(3, step(1, StepKind::Label { name: "again".into() }));
    p.main.push(step(2, StepKind::Jump { label: "again".into(), cond: None }));
    let e = wrap(&p, &[sid(MACRO, 3), sid(50, 1)]).unwrap_err();
    assert_eq!(e, EditError::JumpCrossesBoundary(sid(50, 2)));
    let e = wrap(&p, &[sid(MACRO, 9), sid(50, 2)]).unwrap_err();
    assert_eq!(e, EditError::JumpCrossesBoundary(sid(50, 2)));
    // Label and jump both inside.
    let run: Vec<_> = main_ids(&p)[3..].to_vec();
    assert!(wrap(&p, &run).is_ok());
}

struct Scripted {
    replies: std::vec::IntoIter<CValue>,
    sent: Vec<(Uuid7, String, CValue)>,
}

impl StepBus for Scripted {
    fn submit(&mut self, inv: &Invocation) -> StepReply {
        let CValue::Obj(mut o) = inv.to_value() else { panic!() };
        let CValue::Str(id) = &o["step_id"] else { panic!() };
        let id = Uuid7::parse(id).unwrap();
        let CValue::Str(command) = o["command"].clone() else { panic!() };
        self.sent.push((id, command, o.remove("args").unwrap()));
        StepReply::Committed { entry: None, result: self.replies.next().unwrap(), events: Vec::new() }
    }
}

fn sequence(p: &Program) -> Vec<(Uuid7, String, CValue)> {
    let run_id = sid(1, 1);
    let principal = PrincipalRef { kind: PrincipalKind::Human, id: PrincipalId::new("uid:7").unwrap() };
    let program = p.to_canonical().unwrap();
    let manifest = manifest();
    let mut run = Interpreter::start(RunArgs {
        program: &program,
        manifest: &manifest,
        manifest_digest: Digest::from_bytes([0; 32]),
        catalogue: Arc::new(catalogue()),
        binding: &Binding::new(),
        scope: RunScope { run_id, principal, branch: "main".into() },
        hooks: Vec::new(),
        cancel: CancelToken::never(),
        recorded_inputs: None,
    })
    .unwrap();
    let replies =
        [r#"{"ready":true}"#, r#"{"deviation":0.5}"#, r#"{"deviation":0.25}"#, "{}", r#"{"deviation":1}"#, "{}"];
    let replies = replies.map(json).into_iter().chain([json("{}"), json("{}")]).collect::<Vec<_>>();
    let mut bus = Scripted { replies: replies.into_iter(), sent: Vec::new() };
    let state = run.run(&mut Ports { bus: &mut bus, events: &mut |_| {} });
    assert_eq!(state, RunState::Ended(RunEnd::Completed));
    bus.sent
}

/// AC-2 and REQ-006: the same commands with the same arguments go out, before and after.
#[test]
fn extract_and_rename_leave_the_invocations_alone() {
    let (p, m, c) = (program("macro"), manifest(), catalogue());
    let before = sequence(&p);
    assert_eq!(before.len(), 8);
    let run = list(MACRO, &[3, 4, 5, 6]);
    let e = extract_subroutine(&p, &run, "probe_all", &m, &c, &mut ids()).unwrap();
    let sub = &e.program.subroutines[0];
    assert_eq!((sub.name.as_str(), sub.returns.as_deref()), ("probe_all", Some("record<probe.touch_point@2>")));
    let params: Vec<_> = sub.params.iter().map(|v| (v.name.as_str(), v.ty.as_str())).collect();
    assert_eq!(params, [("frame", "record<demo.read_status@1>")]);
    assert_eq!(sub.body[..4], p.main[2..6]);
    assert_eq!(sub.body[4].kind, StepKind::Return { expr: Some("d".into()) });
    let StepKind::Call { subroutine, args, bind } = &e.program.main[2].kind else { panic!() };
    assert_eq!((subroutine.as_str(), bind.as_deref()), ("probe_all", Some("d")));
    assert_eq!(args["frame"], Arg::Expr("frame".into()));
    assert_eq!(codes(&e.program), Vec::<&str>::new());
    assert_eq!(sequence(&e.program), before);
    assert_eq!(
        code(extract_subroutine(&e.program, &list(MACRO, &[8]), "probe_all", &m, &c, &mut ids())),
        "name_conflict"
    );

    let r = rename_variable(&e.program, Some(sid(99, 1)), "d", "dist").unwrap();
    assert_eq!(r.changed, [sid(99, 1), sid(MACRO, 7)]);
    // The `d` inside the subroutine is another one.
    assert_eq!(r.program.subroutines, e.program.subroutines);
    assert_eq!((codes(&r.program), sequence(&r.program)), (vec![], before));
}

#[test]
fn extract_refuses_what_a_subroutine_cannot_do() {
    let (m, c) = (manifest(), catalogue());
    let extract = |p: &Program, steps: &[Uuid7]| extract_subroutine(p, steps, "s", &m, &c, &mut ids());
    // AC-4: S3 and S4 bind `a` and `d`, both read after.
    let e = extract(&program("macro"), &list(MACRO, &[3, 4])).unwrap_err();
    assert_eq!(e, EditError::MultipleOutputs(vec!["a".into(), "d".into()]));
    let p = program("base");
    assert_eq!(code(extract(&p, &list(BASE, &[12]))), "invalid_edit"); // a return
                                                                       // A counted loop's variable goes in as an int; a global needs no parameter.
    let e = extract(&p, &list(BASE, &[4, 5])).unwrap();
    let params: Vec<_> = e.program.subroutines[1].params.iter().map(|v| (v.name.as_str(), v.ty.as_str())).collect();
    assert_eq!((params, e.program.subroutines[1].returns.clone()), (vec![("i", "int")], None));
    assert_eq!(codes(&e.program), Vec::<&str>::new());
    // Assigning a local of the outer block has no way back.
    let mut p = program("macro");
    let again = StepKind::Assign { var: "a".into(), expr: "a".into() };
    p.main.insert(4, Step { step_id: sid(50, 1), kind: again });
    assert_eq!(code(extract(&p, &[sid(50, 1)])), "invalid_edit");
}

/// AC-5.
#[test]
fn rename_follows_the_scope() {
    let p = program("base");
    // The program variable, in expressions and assignments, main and arguments.
    let e = rename_variable(&p, None, "total", "count").unwrap();
    assert_eq!(e.changed, list(BASE, &[2, 7, 9, 10]));
    assert_eq!((e.program.variables[0].name.as_str(), codes(&e.program)), ("count", vec![]));
    let text = String::from_utf8(e.program.to_canonical().unwrap()).unwrap();
    assert!(!text.contains("total") && text.contains("count + 1"));
    // Taken by the loop variable where `total` is not used, but visible at a use of it.
    assert_eq!(code(rename_variable(&p, None, "total", "i")), "name_conflict");
    assert_eq!(code(rename_variable(&p, Some(sid(BASE, 4)), "p", "total")), "name_conflict");
    assert_eq!(code(rename_variable(&p, Some(sid(BASE, 3)), "i", "total")), "name_conflict");
    let e = rename_variable(&p, Some(sid(BASE, 3)), "i", "round").unwrap();
    assert_eq!((e.changed, codes(&e.program)), (list(BASE, &[3, 4]), vec![]));
    // A name declared later in the same block.
    let q = program("macro");
    assert_eq!(code(rename_variable(&q, Some(sid(MACRO, 3)), "a", "d")), "name_conflict");
    for (step, old, new) in [(4, "x", "y"), (1, "p", "y"), (4, "p", "9y"), (4, "p", "if")] {
        assert_eq!(code(rename_variable(&p, Some(sid(BASE, step)), old, new)), "invalid_edit", "{old} {new}");
    }
    assert_eq!(code(rename_variable(&p, None, "none", "y")), "invalid_edit");

    // An inner `a` hides the outer one: each is renamed alone, and neither may capture the other.
    let mut p = q;
    let bind = |n, name: &str| {
        let StepKind::Invoke { command, major, args, .. } = p.main[3].kind.clone() else { panic!() };
        Step { step_id: sid(50, n), kind: StepKind::Invoke { command, major, args, bind: Some(name.into()) } }
    };
    let use_a = Step { step_id: sid(50, 3), kind: StepKind::Return { expr: Some("a".into()) } };
    let body = vec![bind(2, "a"), use_a];
    let branches = vec![fid_program::Branch { cond: "a.deviation > 0[mm]".into(), body }];
    p.main.insert(3, Step { step_id: sid(50, 1), kind: StepKind::If { branches, else_body: vec![] } });
    let e = rename_variable(&p, Some(sid(MACRO, 3)), "a", "outer").unwrap();
    assert_eq!(e.changed, [sid(MACRO, 3), sid(50, 1), sid(MACRO, 5)]);
    let e = rename_variable(&p, Some(sid(50, 2)), "a", "inner").unwrap();
    assert_eq!(e.changed, [sid(50, 2), sid(50, 3)]);
}

// ------------------------------------------------------------------ VIEWS

fn views(p: &Program, unadopted: &BTreeMap<Uuid7, Tag>) -> (Vec<Row>, Vec<Block>) {
    let (manifest, check) = (manifest(), check(p));
    let facts = Facts { manifest: &manifest, check: &check, unadopted };
    (command_view(p, &facts), summary_view(p, &facts))
}

/// AC-1 and AC-2.
#[test]
fn both_views_equal_their_golden_files_and_hold_the_same_steps() {
    for name in ["base", "macro"] {
        let p = program(name);
        let (rows, blocks) = views(&p, &BTreeMap::new());
        let text = |v: Vec<CValue>| String::from_utf8(to_canonical_bytes(&CValue::Arr(v)).unwrap()).unwrap();
        let golden = |view: &str| String::from_utf8(bytes(&format!("program/edit/{name}.{view}.json"))).unwrap();
        assert_eq!(text(rows.iter().map(Row::to_value).collect()), golden("command"));
        assert_eq!(text(blocks.iter().map(Block::to_value).collect()), golden("summary"));
        let order: Vec<_> = rows.iter().map(|r| r.step_id).collect();
        assert_eq!(order, p.step_ids());
        assert_eq!(blocks.iter().flat_map(|b| b.step_ids.clone()).collect::<Vec<_>>(), order);
        // A row says where its step is.
        for r in &rows {
            let e = insert_steps(&p, &at(&r.at), vec![json(NOTE)], &mut ids()).unwrap();
            let all = e.program.step_ids();
            let i = all.iter().position(|s| *s == e.new_ids[0]).unwrap();
            assert_eq!(all[i + 1], r.step_id, "{}", r.at);
        }
    }
}

/// AC-3 and AC-4: a tag and an error show on the row and on every block around the step.
#[test]
fn tags_and_errors_reach_the_blocks_around_a_step() {
    let p = program("base");
    let bad = r#"{"args":{"axis":{"literal":"x"},"note":{"literal":"n"},"offset":{"expr":"true"}}}"#;
    let p = update_step(&p, sid(BASE, 6), json(bad), &mut ids()).unwrap().program;
    let tag = Tag { kind: "agent".into(), id: Some("agent:a".into()) };
    let (rows, blocks) = views(&p, &BTreeMap::from([(sid(BASE, 7), tag.clone())]));
    let tagged: Vec<_> = rows.iter().filter(|r| r.provenance == Some(tag.clone())).map(|r| r.step_id).collect();
    assert_eq!(tagged, [sid(BASE, 7)]);
    let CValue::Obj(d) = &rows[5].diagnostics[0] else { panic!() };
    assert_eq!((rows[5].step_id, &d["code"]), (sid(BASE, 6), &CValue::Str("type_mismatch".into())));
    let with = |f: &dyn Fn(&Block) -> bool| blocks.iter().enumerate().filter(|(_, b)| f(b)).map(|b| b.0).collect();
    let (errors, tags): (Vec<_>, Vec<_>) = (with(&|b| b.has_errors), with(&|b| b.provenance.contains(&tag)));
    assert_eq!((errors, tags), (vec![1, 3, 4], vec![1, 3, 5]));
    let (rows, blocks) = views(&p, &BTreeMap::new());
    assert!(rows.iter().all(|r| r.provenance.is_none()) && blocks.iter().all(|b| b.provenance.is_empty()));
}

/// AC-5.
#[test]
fn pages_cover_a_long_program_in_order() {
    let steps = (0..1200).map(|_| json(NOTE)).collect();
    let p = insert_steps(&program("macro"), &at("main:end"), steps, &mut ids()).unwrap().program;
    let p = delete_steps(&p, &list(MACRO, &[1, 2, 3, 4, 5, 6, 7, 8, 9])).unwrap().program;
    let (rows, _) = views(&p, &BTreeMap::new());
    let (mut cursor, mut seen, mut sizes) = (None, Vec::new(), Vec::new());
    loop {
        let (start, end, next) = page(rows.len(), "v", cursor.as_deref()).unwrap();
        seen.extend(rows[start..end].iter().map(|r| r.step_id));
        sizes.push(end - start);
        cursor = next;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!((sizes, seen), (vec![PAGE, PAGE, 200], p.step_ids()));
    assert_eq!(seen_twice(&p), 0);
    for bad in ["v.0", "v.1200", "w.500", "v", "500", "v.-1", ""] {
        assert_eq!(page(1200, "v", Some(bad)), None, "{bad}");
    }
}

fn seen_twice(p: &Program) -> usize {
    let ids = p.step_ids();
    ids.len() - ids.iter().collect::<BTreeSet<_>>().len()
}

/// What a person has to read of a header somebody else changed.
#[test]
fn changes_names_every_difference_once() {
    use fid_program::edit::changes::changes;
    use std::collections::BTreeMap;
    let text = |t: &str| CValue::Str(t.into());
    let param = |d: &str| BTreeMap::from([("default".to_owned(), text(d)), ("name".to_owned(), text("limit"))]);
    let mut before = program("macro");
    before.params = vec![param("tight")];
    assert!(changes(Some(&before), &before).is_empty());
    let mut after = before.clone();
    after.params = vec![param("loose")];
    after.meta.remove("shared_elements");
    after.variables.push(fid_program::VarDecl { name: "v".into(), ty: "integer".into() });
    let first = after.main.remove(0);
    let gone = after.main.remove(0);
    after.main.push(first.clone());
    let found: Vec<_> = changes(Some(&before), &after).into_iter().map(|c| (c.what, c.name, c.change)).collect();
    let want = [
        ("meta", "shared_elements".to_owned(), "removed"),
        ("parameter", "limit".to_owned(), "changed"),
        ("variable", "v".to_owned(), "added"),
        ("step", gone.step_id.to_string(), "removed"),
        ("step", first.step_id.to_string(), "moved"),
    ];
    assert_eq!(found, want);
}
