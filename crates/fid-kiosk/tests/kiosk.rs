//! Spec nodes VIZ.KIOSK.PROGPICK, .STATUS, .STEPS.LOCK, .STEPS.FORM, .CYCLE.SUMMARY and
//! .CYCLE.ESCAL without a window. Expected values are written by hand. A real program run through
//! the kiosk is in `crates/fid-compose/tests/programs.rs`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_kiosk::cycle::{rounds, EndAction, Round, Summary};
use fid_kiosk::form::{Form, Widget};
use fid_kiosk::host::{End, Escalation, Kiosk, NotInStep, Resolution, Screen, Touch};
use fid_kiosk::progpick::{choices, select, serial, PickError};
use fid_kiosk::size::{Density, STATUS_MM, TARGET_MM};
use fid_kiosk::status::{counts, overall};
use fid_overlay::status::{status_glyph, DisplayState, Theme};
use fid_program::interp::engine::RunEventKind;
use fid_program::interp::{RunEvent, StepKey};
use fid_program::{OperatorDescriptor, Program, Uuid7};

fn json(text: &str) -> CValue {
    parse(text.as_bytes()).unwrap()
}

fn canon(v: &CValue) -> String {
    String::from_utf8(to_canonical_bytes(v).unwrap()).unwrap()
}

fn id(n: u32) -> Uuid7 {
    Uuid7::parse(&format!("0190d000-0000-7000-8000-{n:012}")).unwrap()
}

fn descriptor(fields: &str) -> OperatorDescriptor {
    let text = format!(r#"{{"format":"operator-v1","prompt":"<b>Read</b> [it](http://x)","fields":[{fields}]}}"#);
    let CValue::Obj(o) = json(&text) else { panic!() };
    OperatorDescriptor::from_object(&o, &fid_registry::Catalogue::geo_frame().unwrap()).unwrap()
}

/// A warning is apart from the prompt, so that a screen can show it first.
#[test]
fn a_form_has_the_warning_of_its_step() {
    let text = r#"{"format":"operator-v1","prompt":"Turn the part.","warning":"Keep 1 m away.","fields":[]}"#;
    let CValue::Obj(o) = json(text) else { panic!() };
    let d = OperatorDescriptor::from_object(&o, &fid_registry::Catalogue::geo_frame().unwrap()).unwrap();
    let form = fid_kiosk::form::Form::new(&d);
    assert_eq!((form.prompt(), form.warning()), ("Turn the part.", Some("Keep 1 m away.")));
    assert_eq!(fid_kiosk::form::Form::new(&descriptor("")).warning(), None);
}

// ------------------------------------------------------------------ sizes and status

#[test]
fn controls_have_their_size_on_the_real_display() {
    // 15 mm at 96, 141 and 220 dpi: 56.7, 83.3 and 129.9 px.
    for (dpi, px) in [(96.0, 57), (141.0, 84), (220.0, 130)] {
        let d = Density::new(Some(dpi / 25.4), None).unwrap();
        assert_eq!((d.px(TARGET_MM), d.from_station), (px, false));
        assert_eq!(d.too_small(&[(px, px), (px - 1, px), (px, px - 1), (400, 400)]), [1, 2]);
        assert!(f64::from(d.px(STATUS_MM)) / dpi * 25.4 >= 20.0);
    }
    // No density from the display: the station's, with a warning; and none at all is an error.
    assert!(Density::new(None, Some(4.0)).unwrap().from_station);
    assert!(Density::new(Some(f64::NAN), Some(4.0)).unwrap().from_station);
    for bad in [None, Some(0.0), Some(-3.0), Some(f64::INFINITY)] {
        assert_eq!(Density::new(None, bad).unwrap_err().to_string().split(':').next(), Some("unknown_dpi"));
    }
}

#[test]
fn the_sign_says_conforms_only_when_everything_does() {
    use DisplayState::*;
    let ten = vec![Conforms; 10];
    assert_eq!(overall(&ten), Conforms);
    assert_eq!(status_glyph(overall(&ten), Theme::Floor).state, Conforms);
    assert_eq!(overall(&[]), NotEvaluated);
    for (one, want) in [(Stale, Stale), (NotEvaluated, NotEvaluated), (Nonconforms, Nonconforms)] {
        let mut mixed = ten.clone();
        mixed[4] = one;
        assert_eq!(overall(&mixed), want);
        assert_eq!(counts(&mixed), [(want, 1), (Conforms, 9)]);
    }
    assert_eq!(overall(&[Stale, Indeterminate, NotDecidable, Nonconforms]), Nonconforms);
    assert_eq!(overall(&[NotEvaluated, Stale, Indeterminate, NotDecidable]), NotDecidable);
    assert_eq!(overall(&[NotEvaluated, Stale, Indeterminate]), Indeterminate);
    assert_eq!(overall(&[NotEvaluated, Stale]), Stale);
}

// ------------------------------------------------------------------ PROGPICK

fn listed(digest: &str) -> CValue {
    json(&format!(
        r#"{{"programs":[{{"needs_serial":true,"program_digest":"{digest}","program_id":"{}","required_params":[],"serial_pattern":"[A-Z]{{2}}[0-9]{{6}}",
        "title":{{"text":"<i>bracket</i>","untrusted":true}},"variants":[{{"text":"B-120","untrusted":true}}],"version":2}}]}}"#,
        id(1)
    ))
}

#[test]
fn a_program_that_left_the_list_is_not_started() {
    let shown = choices(&listed("sha256:aa")).unwrap();
    assert_eq!((shown[0].title.as_str(), shown[0].variants.as_slice()), ("<i>bracket</i>", &["B-120".to_string()][..]));
    assert_eq!(select(&shown[0], &shown).unwrap(), &shown[0]);
    assert_eq!(select(&shown[0], &[]), Err(PickError::ProgramNotReleased));
    // Another version was released meanwhile.
    let newer = choices(&listed("sha256:bb")).unwrap();
    assert_eq!(select(&shown[0], &newer).unwrap_err().code(), "ProgramNotReleased");
    // One that cannot run is not chosen; one that may stop is, and says why it may.
    let with = |key: &str| {
        let said = CValue::Obj([("text".to_owned(), CValue::Str("It moves.".into()))].into());
        let CValue::Obj(mut list) = listed("sha256:aa") else { panic!() };
        let Some(CValue::Arr(programs)) = list.get_mut("programs") else { panic!() };
        let CValue::Obj(p) = &mut programs[0] else { panic!() };
        p.insert(key.to_owned(), said);
        choices(&CValue::Obj(list)).unwrap()
    };
    let blocked = with("blocked");
    assert_eq!(select(&blocked[0], &blocked), Err(PickError::Blocked("It moves.".into())));
    let warned = with("may_stop");
    assert_eq!(select(&warned[0], &warned).unwrap().may_stop.as_deref(), Some("It moves."));
    for bad in ["{}", r#"{"programs":[{}]}"#, "[]"] {
        assert_eq!(choices(&json(bad)), Err(PickError::BadList));
    }
}

#[test]
fn a_serial_is_checked_in_full() {
    let p = Some("^[A-Z]{2}[0-9]{6}$");
    assert_eq!(serial("AB123456", p).unwrap(), "AB123456");
    assert_eq!(serial("AB123456\r\n", p).unwrap(), "AB123456"); // a scanner's line break
    let code = |s: &str, p| serial(s, p).unwrap_err().code();
    assert_eq!(code("AB12", p), "SerialInvalid");
    assert_eq!(code(&"A".repeat(65), p), "SerialTooLong");
    assert_eq!(serial(&"é".repeat(64), None).unwrap().chars().count(), 64);
    // A pattern without anchors, or with an alternative, still describes the whole serial.
    assert_eq!(code("xxAB123456", Some("[A-Z]{2}[0-9]{6}")), "SerialInvalid");
    assert_eq!(code("ABC", Some("AB|C")), "SerialInvalid");
    for bad in ["", "\n", "A\tB", "A\u{0}"] {
        assert_eq!(code(bad, None), "SerialInvalid", "{bad:?}");
    }
    for bad in ["(", "a)|(?:b", "(a)\\1", &"a".repeat(257), "((((a{1000}){1000}){1000}){1000})"] {
        assert_eq!(code("a", Some(bad)), "BadPattern");
    }
}

/// What was chosen, scanned and named reaches the run.
#[test]
fn a_choice_starts_a_run_of_this_part() {
    let list = listed("sha256:aa");
    let text = String::from_utf8(fid_canon::to_canonical_bytes(&list).unwrap()).unwrap();
    let file = r#""required_params":[{"name":"scan","quantity_kind":null,"type":"data_handle"},{"name":"gap","quantity_kind":"length","type":"quantity"}]"#;
    let shown = choices(&json(&text.replace(r#""required_params":[]"#, file))).unwrap();
    assert_eq!((shown[0].files.as_slice(), shown[0].values.as_slice()), (&["scan".into()][..], &["gap".into()][..]));
    let gap = std::collections::BTreeMap::from([("gap".to_string(), json(r#"{"unit":"mm","value":"2"}"#))]);
    let unset = std::collections::BTreeMap::new();
    let files = std::collections::BTreeMap::from([("scan".to_string(), "root:in/p7.ply".to_string())]);
    let got = shown[0].run_params(Some("B-120"), Some("AB123456"), &files, &unset).unwrap();
    let want = format!(
        r#"{{"binding":{{}},"inputs":{{"scan":"root:in/p7.ply"}},"program":"{}","program_digest":"sha256:aa","serial":"AB123456","variant":"B-120"}}"#,
        id(1)
    );
    assert_eq!(got, json(&want));
    let none = std::collections::BTreeMap::new();
    let serial = Some("AB123456");
    assert_eq!(shown[0].run_params(None, None, &files, &gap), Err(PickError::SerialMissing));
    assert_eq!(shown[0].run_params(None, serial, &none, &gap), Err(PickError::FileMissing("scan".into())));
    assert_eq!(shown[0].run_params(None, serial, &files, &unset), Err(PickError::ValueMissing("gap".into())));
    let CValue::Obj(own) = shown[0].run_params(None, serial, &files, &gap).unwrap() else { panic!() };
    assert_eq!(own["binding"], CValue::Obj(gap));
    for bad in ["é", "A B", "../A", "A."] {
        assert_eq!(shown[0].run_params(None, Some(bad), &files, &unset).unwrap_err().code(), "SerialInvalid", "{bad}");
    }
}

// ------------------------------------------------------------------ FORM

#[test]
fn a_form_hands_on_what_was_typed() {
    let gap = r#"{"name":"gap","label":"Gap <1>","response":"quantity","quantity_kind":"length","unit":"mm","rules":{"min":"10.0","max":"10.5"}}"#;
    let d = descriptor(&format!(
        r#"{gap},{{"name":"n","response":"integer"}},{{"name":"ok","response":"bool"}},{{"name":"seen","response":"ack"}},
        {{"name":"side","response":"choice","rules":{{"choices":["left","right"]}}}},{{"name":"note","response":"text","rules":{{"required":false}}}}"#
    ));
    let mut f = Form::new(&d);
    assert_eq!(f.prompt(), "<b>Read</b> [it](http://x)");
    let g = &f.fields[0];
    assert_eq!((g.label.as_str(), g.unit.as_deref()), ("Gap <1>", Some("mm")));
    assert_eq!((g.min.as_deref(), g.max.as_deref()), (Some("10.0"), Some("10.5")));
    assert_eq!(f.fields[4].widget, Widget::Choices(vec!["left".into(), "right".into()]));
    // Nothing entered: every required field says so, in its place.
    assert_eq!(f.submit(), None);
    let errors: Vec<_> = f.fields.iter().map(|x| x.error).collect();
    assert_eq!(errors, [Some("missing"), Some("missing"), Some("missing"), Some("missing"), Some("missing"), None]);

    for key in "10.10".chars() {
        assert!(f.key("gap", key));
    }
    assert!(!f.key("gap", '.') && !f.key("gap", '-') && !f.key("gap", 'e') && !f.key("gap", ' '));
    assert!(f.key("n", '-') && f.key("n", '7') && !f.key("n", '.'));
    assert!(!f.key("ok", '1') && !f.key("nope", '1'));
    assert!(f.enter("ok", Some("false")) && f.enter("seen", Some("true")) && f.enter("side", Some("left")));
    let answer = f.submit().unwrap();
    let want = r#"{"gap":{"unit":"mm","value":"10.10"},"n":"-7","ok":false,"seen":true,"side":"left"}"#;
    assert_eq!(canon(&answer), want);
    assert!(f.fields.iter().all(|x| x.error.is_none()));

    // Too large: the error is at the field, and what was typed stays.
    f.enter("gap", Some("10.51"));
    assert_eq!(f.submit(), None);
    assert_eq!((f.fields[0].error, f.fields[0].entered.as_deref()), (Some("above_max"), Some("10.51")));
    // All keys taken back is no answer, not a wrong one.
    (0..5).for_each(|_| assert!(f.key("gap", '\u{8}')));
    assert!(!f.key("gap", '\u{8}') && f.submit().is_none());
    assert_eq!(f.fields[0].error, Some("missing"));
    assert!(!f.enter("note", Some(&"x".repeat(4097))) && f.enter("note", None));
}

// ------------------------------------------------------------------ LOCK and ESCAL

fn key(n: u32) -> StepKey {
    StepKey { step_id: id(n), iteration_path: vec![] }
}

#[test]
fn the_screen_offers_only_what_the_step_accepts() {
    let d = descriptor(r#"{"name":"note","response":"text"}"#);
    let mut k = Kiosk::new();
    assert_eq!((k.screen(), k.controls()), (Screen::Choose, vec![Touch::Start]));
    k.started();
    assert_eq!((k.screen(), k.controls()), (Screen::Working, vec![Touch::Pause, Touch::Cancel]));
    k.asked(&key(1), &d);
    assert_eq!(k.controls(), [Touch::Answer(key(1)), Touch::Pause, Touch::Cancel]);
    // Another step's answer, the same step in another round, a second start: nothing gets through.
    let round_2 = StepKey { step_id: id(1), iteration_path: vec![2] };
    for t in [Touch::Answer(key(2)), Touch::Answer(round_2), Touch::Start, Touch::NextPart, Touch::Resume] {
        assert_eq!(k.admit(&t), Err(NotInStep));
    }
    assert_eq!(k.admit(&Touch::Answer(key(1))), Ok(()));
    // Asked again after a refused answer, the form is the same one.
    k.form().unwrap().enter("note", Some("x"));
    k.asked(&key(1), &d);
    assert_eq!(k.form().unwrap().fields[0].entered.as_deref(), Some("x"));
    // A pause covers the step and gives it back.
    k.paused(true);
    assert_eq!((k.screen(), k.controls()), (Screen::Paused, vec![Touch::Resume, Touch::Cancel]));
    assert!(k.form().is_none());
    k.paused(false);
    assert_eq!(k.form().unwrap().fields[0].entered.as_deref(), Some("x"));
    // Accepted: the program works until it asks again.
    k.accepted();
    assert_eq!((k.screen(), k.admit(&Touch::Answer(key(1)))), (Screen::Working, Err(NotInStep)));
    assert!(!k.next_part());
    k.asked(&key(2), &d);
    assert_eq!(k.form().unwrap().fields[0].entered, None);
    k.ended(End::Succeeded, None);
    assert_eq!(k.controls(), [Touch::NextPart]);
    assert!(k.next_part());
    assert_eq!(k.screen(), Screen::Choose);
}

#[test]
fn a_failure_blocks_until_a_supervisor_decides_also_after_a_restart() {
    let e = Escalation {
        run: id(9),
        step: Some(StepKey { step_id: id(2), iteration_path: vec![3, 1] }),
        code: "x/y".into(),
    };
    let mut k = Kiosk::new();
    k.started();
    assert_eq!(k.resolve(Resolution::RestartCycle), None);
    k.ended(End::Failed, Some(e.clone()));
    assert_eq!((k.screen(), k.controls()), (Screen::Blocked, vec![Touch::CallSupervisor]));
    assert!(!k.next_part());
    // The process restarts with what it kept.
    let kept = json(&canon(&k.escalation().unwrap().to_value()));
    let mut k = Kiosk::blocked(Escalation::from_value(&kept).unwrap());
    assert_eq!((k.screen(), k.escalation()), (Screen::Blocked, Some(&e)));
    assert_eq!(k.resolve(Resolution::RestartCycle), Some(true));
    assert_eq!((k.screen(), k.escalation()), (Screen::Choose, None));
    k = Kiosk::blocked(Escalation { step: None, ..e });
    assert_eq!(k.resolve(Resolution::AbandonCycle), Some(false));
    let bad = [
        "{}".to_string(),
        format!(r#"{{"code":"x","run":"{}","step":{{"step_id":"{}","iteration_path":[-1]}}}}"#, id(1), id(2)),
        format!(r#"{{"code":"x","run":"{}","step":null,"more":1}}"#, id(1)),
    ];
    assert!(bad.iter().all(|b| Escalation::from_value(&json(b)).is_none()));
}

// ------------------------------------------------------------------ SUMMARY

fn pallet() -> Program {
    let step = |n: u32, rest: &str| format!(r#"{{"step_id":"{}",{rest}}}"#, id(n));
    let call = |n, c: &str| step(n, &format!(r#""kind":"invoke","command":"{c}","major":1,"args":{{}}"#));
    let each = |n, from: &str, to: &str, by: &str, max: u32, body: &str| {
        let head = format!(r#""kind":"loop","mode":"counted","var":"v{n}","from":"{from}","to":"{to}","step":"{by}""#);
        step(n, &format!(r#"{head},"max_iterations":{max},"body":[{body}]"#))
    };
    let inner = each(12, "5", "1", "-2", 9, &call(13, "scan.take"));
    let main = [
        each(11, "1", "4", "1", 4, &inner),
        each(14, "1", "n", "1", 4, &call(15, "scan.take")),
        each(16, "1", "9", "1", 4, &call(17, "scan.take")),
        call(18, "report.render"),
        call(19, "export.pdf"),
    ];
    let doc = format!(
        r#"{{"format":"fid-program","format_version":1,"program_id":"{}","meta":{{}},"params":[],"variables":[],"subroutines":[],"main":[{}]}}"#,
        id(10),
        main.join(",")
    );
    Program::parse(canon(&json(&doc)).as_bytes()).unwrap()
}

#[test]
fn the_part_counter_comes_from_the_program() {
    let p = pallet();
    let at = |n, path: &[u32]| rounds(&p, &StepKey { step_id: id(n), iteration_path: path.to_vec() });
    let round = |done, total| Round { done, total };
    // Part 3 of 4, and in it round 2 of 3 (5, 3, 1).
    assert_eq!(at(13, &[3, 2]), [round(3, Some(4)), round(2, Some(3))]);
    // A bound that is no number, and one the loop's limit does not let it reach.
    assert_eq!((at(15, &[1]), at(17, &[1])), (vec![round(1, None)], vec![round(1, None)]));
    assert!(at(18, &[]).is_empty() && at(99, &[1]).is_empty() && at(13, &[1]).is_empty());
}

#[test]
fn the_summary_lists_reports_and_exports() {
    let mut s = Summary::new(&pallet());
    let event = |n, kind| RunEvent { run_id: id(9), step: Some(key(n)), kind };
    let stop = || RunEventKind::Stopped { code: "x".into(), detail: CValue::Null };
    for e in [
        event(13, RunEventKind::Finished),
        event(18, RunEventKind::Started),
        event(18, RunEventKind::Finished),
        event(19, stop()),
        RunEvent { run_id: id(9), step: None, kind: RunEventKind::Ended },
    ] {
        s.event(&e);
    }
    let action = |n, c: &str, succeeded, entry| EndAction { step: key(n), command: c.into(), succeeded, entry };
    assert_eq!(s.actions, [action(18, "report.render@1", true, None), action(19, "export.pdf@1", false, None)]);
    // Asked for the step in its round, and none for the step that failed.
    s.sent(|k| (*k == key(18)).then(|| "sha256:ab".to_owned()));
    assert_eq!(s.actions[0], action(18, "report.render@1", true, Some("sha256:ab".into())));
    assert_eq!(s.actions[1], action(19, "export.pdf@1", false, None));
}
