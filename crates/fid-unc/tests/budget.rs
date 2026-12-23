//! `UNC.UEC.BUDGET` on a project in memory. `crates/fid-compose/tests/propagation.rs` has a real one.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_canon::CValue;
use fid_kunc::dist::{Distribution, Quantity, UnitCode};
use fid_kunc::model::CorrelationGroup;
use fid_unc::propagate::budget::SHOW_BUDGET;
use fid_unc::propagate::select::PROPAGATE_AUTO;
use fid_unc::propagate::{PropagateError, PROPAGATE_COMMIT};

fn s(t: &str) -> CValue {
    CValue::Str(t.into())
}

fn show(w: &World) -> CValue {
    w.call(SHOW_BUDGET, &[("result", s("R-1"))]).unwrap()
}

fn has(v: &CValue, key: &str) -> bool {
    matches!(v, CValue::Obj(o) if o.contains_key(key))
}

fn inputs(v: &CValue) -> Vec<&CValue> {
    let CValue::Arr(rows) = get(v, "inputs") else { panic!("{v:?}") };
    rows.iter().collect()
}

fn ids(v: &CValue) -> Vec<String> {
    inputs(v).iter().map(|i| text(i, "input")).collect()
}

fn printed(w: &World, format: &str) -> String {
    texts(&w.call(SHOW_BUDGET, &[("result", s("R-1")), ("format", s(format))]).unwrap(), "printout").join("\n")
}

fn sum() -> World {
    World::new(budget(&[("a", "length", normal(0.0, 3e-7, M)), ("b", "length", normal(0.0, 4e-7, M))]), &["a"])
}

fn rect(half: f64) -> Distribution {
    let q = |value| Quantity { value, unit: M };
    Distribution::rect(q(-half), q(half)).unwrap()
}

/// AC-1: 0.3 um and 0.4 um give 0.5 um, of which they are 36 % and 64 %. The numbers are those of the other command.
#[test]
fn each_input_has_its_share() {
    let w = sum();
    let got = show(&w);
    assert_eq!(ids(&got), ["b", "a"], "the largest first");
    let rows = inputs(&got);
    for (row, (u, share)) in rows.iter().zip([(4e-7, 0.64), (3e-7, 0.36)]) {
        assert_eq!((number(row, "u"), number(row, "contribution"), number(row, "sensitivity")), (u, u, 1.0));
        assert!((number(row, "share") - share).abs() < 1e-12);
        assert_eq!((text(row, "distribution").as_str(), text(row, "unit").as_str()), ("normal", "si:m"));
    }
    assert_eq!((text(rows[1], "characteristic"), has(rows[0], "characteristic")), ("C-1".into(), false));
    let auto = w.call(PROPAGATE_AUTO, &[("result", s("R-1")), ("seed", CValue::Num(1.0))]).unwrap();
    let lpu = get(&auto, "lpu");
    for key in ["u_c", "k", "U", "y"] {
        assert_eq!(text(&got, key), text(lpu, key), "{key}");
    }
    assert!(!has(&got, "no_shares") && !has(&got, "in_force") && texts(&got, "correlated").is_empty());
    assert_eq!(get(&got, "in_force_is_this"), &CValue::Bool(false));
    let table = printed(&w, "table");
    for part in ["10.004000 mm", "0.400 um", "64.0 %", "u_c = 0.500 um", "k = 2", "U = 1.00 um"] {
        assert!(table.contains(part), "{part}\n{table}");
    }
}

/// AC-2: one large rectangle. There is no line, so there is nothing that would look like its shares.
#[test]
fn without_a_straight_line_there_are_no_shares() {
    let w = World::new(budget(&[("a", "length", normal(0.0, 1e-9, M)), ("b", "length", rect(1e-6))]), &["a"]);
    let got = show(&w);
    assert_eq!((texts(&got, "why"), ids(&got)), (vec!["not_normal".to_owned()], vec!["a".to_owned(), "b".into()]));
    for row in inputs(&got) {
        assert!(!has(row, "sensitivity") && !has(row, "contribution") && !has(row, "share"), "{row:?}");
        assert!(has(row, "u"));
    }
    assert!(!has(&got, "u_c") && !has(&got, "U") && !has(&got, "k"));
    let why = text(&got, "no_shares");
    assert!(why.contains("not_normal") && why.contains(PROPAGATE_AUTO), "{why}");
    for format in ["table", "csv"] {
        let printed = printed(&w, format);
        assert!(printed.contains("rectangular") && printed.contains("not_normal"), "{printed}");
        assert!(!printed.contains("u_c") && !printed.contains('%'), "{printed}");
    }
    // Its Monte Carlo statement is shown beside it once it is attached.
    let seed = || ("seed", CValue::Num(1.0));
    let auto = w.call(PROPAGATE_AUTO, &[("result", s("R-1")), seed()]).unwrap();
    let digest = text(&auto, "statement_digest");
    w.call(PROPAGATE_COMMIT, &[("result", s("R-1")), seed(), ("statement", s(&digest))]).unwrap();
    let mut w = w;
    let attached = w.committed.borrow().0[0].statement.clone();
    w.statement = Some(attached);
    let got = show(&w);
    assert_eq!(text(get(&got, "in_force"), "method"), "MCM");
    assert_eq!(get(&got, "in_force_is_this"), &CValue::Bool(false));
    let table = printed(&w, "table");
    assert!(table.contains("in force now: 10.0030") && table.contains(" mm with 95 % (MCM, by "), "{table}");
    // An operator with a kink: nothing is known of the line at all.
    let kinked = World::new(kinked(&[("a", "length", normal(0.0, 3e-7, M))], "length"), &[]);
    assert_eq!(texts(&show(&kinked), "why"), ["nonsmooth_operator"]);
}

/// Then neither method has a number, and the answer does not send anybody to one.
#[test]
fn correlated_shapes_that_nothing_can_calculate() {
    let mut parts = budget(&[("a", "length", rect(1e-6)), ("b", "length", rect(1e-6))]);
    let matrix = vec![vec![1.0, 0.5], vec![0.5, 1.0]];
    parts.correlations.push(CorrelationGroup { inputs: vec!["a".into(), "b".into()], matrix });
    let mut kinked = kinked(&[("a", "length", rect(1e-6)), ("b", "length", rect(1e-6))], "length");
    kinked.correlations = parts.correlations.clone();
    let why = text(&show(&World::new(kinked, &[])), "no_shares");
    assert!(why.contains("cannot draw") && !why.contains(PROPAGATE_AUTO), "{why}");
    // With a straight line there is one, which says that its shape was not checked.
    let got = show(&World::new(parts, &["a"]));
    assert_eq!(texts(&got, "held_back_by"), ["shape_not_checked"]);
}

/// AC-3: (1 - 3.6) / 9.8 and (16 - 3.6) / 9.8.
#[test]
fn a_share_can_be_negative_when_inputs_cancel() {
    let mut parts = budget(&[
        ("a", "length", normal(0.0, 1e-7, M)),
        ("b", "length", normal(0.0, 4e-7, M)),
        ("c", "length", normal(0.0, 1e-9, M)),
    ]);
    let matrix = vec![vec![1.0, -0.9], vec![-0.9, 1.0]];
    parts.correlations.push(CorrelationGroup { inputs: vec!["a".into(), "b".into()], matrix });
    let w = World::new(parts, &["a"]);
    let got = show(&w);
    let shares: Vec<f64> = inputs(&got).iter().map(|i| number(i, "share")).collect();
    let v = 1.0 + 16.0 - 7.2 + 1e-4;
    assert!((shares[0] - 12.4 / v).abs() < 1e-12 && (shares[1] + 2.6 / v).abs() < 1e-12, "{shares:?}");
    assert!((shares.iter().sum::<f64>() - 1.0).abs() < 1e-12);
    assert_eq!(texts(&got, "correlated"), ["a", "b"]);
    for format in ["table", "csv"] {
        assert!(printed(&w, format).contains("can be negative"), "{format}");
    }
}

/// A model without uncertainty at this place has no shares, and that is not hidden behind zeros.
#[test]
fn nothing_to_share() {
    let mut parts = budget(&[("a", "length", normal(0.0, 1e-7, M)), ("b", "length", normal(0.0, 1e-7, M))]);
    let matrix = vec![vec![1.0, -1.0], vec![-1.0, 1.0]];
    parts.correlations.push(CorrelationGroup { inputs: vec!["a".into(), "b".into()], matrix });
    let got = show(&World::new(parts, &["a"]));
    assert!(has(&got, "no_shares"), "{got:?}");
    assert!(inputs(&got).iter().all(|i| !has(i, "share")));
}

/// AC-4.
#[test]
fn what_is_in_force_stands_beside_it() {
    let mut w = sum();
    w.declare("5");
    let got = show(&w);
    assert_eq!(text(get(&got, "in_force"), "method"), "DECLARED");
    assert_eq!(get(&got, "in_force_is_this"), &CValue::Bool(false));
    let table = printed(&w, "table");
    assert!(table.contains("in force now: U = 5.00 um, k = 2 (DECLARED, by alice)"), "{table}");
    // Of an agent and of a script it says so, in both forms.
    for (kind, words) in [
        (fid_kunc::PrincipalKind::Agent, "by alice, an agent"),
        (fid_kunc::PrincipalKind::Script, "by alice, a script"),
    ] {
        let mut other = sum();
        other.declare("5");
        let mut parts = other.declarations.get("C-1").unwrap().statement.to_parts();
        (parts.provenance.principal_kind, parts.provenance.proposal) = (Some(kind), true);
        other.declarations = Default::default();
        other.statement = Some(fid_kunc::UncertaintyStatement::new(parts).unwrap());
        for format in ["table", "csv"] {
            let printed = printed(&other, format);
            assert!(printed.contains(words), "{printed}");
        }
    }
    // The largest one of before and the warning are in it as well.
    w.declare("0.1");
    let (got, table, csv) = (show(&w), printed(&w, "table"), printed(&w, "csv"));
    assert_eq!((text(get(&got, "replaced"), "U"), texts(&got, "warnings").len()), ("5e-6".into(), 1));
    assert!(table.contains("largest other one: U = 5.00 um, k = 2 (DECLARED, by alice)"), "{table}");
    assert!(table.contains("look at: ") && csv.contains("look at,"), "{csv}");

    let auto = w.call(PROPAGATE_AUTO, &[("result", s("R-1")), ("seed", CValue::Num(1.0))]).unwrap();
    let digest = text(&auto, "statement_digest");
    w.call(PROPAGATE_COMMIT, &[("result", s("R-1")), ("seed", CValue::Num(1.0)), ("statement", s(&digest))]).unwrap();
    let attached = w.committed.borrow().0[0].statement.clone();
    w.statement = Some(attached);
    let got = show(&w);
    assert_eq!(get(&got, "in_force_is_this"), &CValue::Bool(true));
    assert!(printed(&w, "table").contains("in force now: this one"));
}

/// AC-5: a model that is not at the measured value.
#[test]
fn doubts_are_in_every_form() {
    let w = World::new(budget(&[("a", "length", normal(1e-3, 3e-7, M)), ("b", "length", normal(0.0, 4e-7, M))]), &[]);
    let got = show(&w);
    assert_eq!(
        (texts(&got, "marks"), texts(&got, "held_back_by")),
        (vec!["value_differs".into()], vec!["value_differs".to_owned()])
    );
    for format in ["table", "csv"] {
        assert!(printed(&w, format).contains("value_differs"), "{format}");
    }
}

/// The numbers of the CSV are the full ones, in SI units, with as many fields in every line.
#[test]
fn the_csv_has_full_numbers() {
    let mut inputs = vec![("a", "length", normal(0.0, 1.0 / 3e7, M)), ("b", "length", normal(0.0, 4e-7, M))];
    let one = Quantity { value: 5.0, unit: UnitCode::One };
    let q = |value| Quantity { value, unit: M };
    inputs.push(("t", "length", Distribution::scaled_t(q(0.0), q(1e-8), one).unwrap()));
    let csv = printed(&World::new(budget(&inputs), &["a"]), "csv");
    let lines: Vec<Vec<&str>> = csv.lines().map(|l| l.split(',').collect()).collect();
    assert_eq!(
        csv.lines().next().unwrap(),
        "row,name,value,unit,u,distribution,dof,from,sensitivity,contribution,share"
    );
    assert!(lines.iter().all(|l| l.len() == 11), "{csv}");
    let a = lines.iter().find(|l| l[1] == "a").unwrap();
    assert_eq!((a[0], a[2], a[3], a[7]), ("input", "0.010004", "si:m", "C-1"));
    assert_eq!(a[4].parse::<f64>().unwrap(), 1.0 / 3e7);
    let t = lines.iter().find(|l| l[1] == "t").unwrap();
    assert_eq!((t[5], t[6]), ("t", "5"));
    let u_c = lines.iter().find(|l| l[1] == "u_c").unwrap();
    assert!(u_c[2].parse::<f64>().unwrap() > 4e-7 && u_c[3] == "si:m");
}

/// AC-7.
#[test]
fn refusals() {
    let mut w = sum();
    let e = w.call(SHOW_BUDGET, &[("result", s("R-1")), ("format", s("pdf"))]).unwrap_err();
    assert_eq!(e.code(), "bad_params");
    assert_eq!(w.call(SHOW_BUDGET, &[("result", s("R-1")), ("seed", s("1"))]).unwrap_err().code(), "bad_params");
    w.unbind();
    let e = w.call(SHOW_BUDGET, &[("result", s("R-1"))]).unwrap_err();
    assert!(matches!(e, PropagateError::ModelMissing { .. }) && e.to_string().contains("unc.bind_model@1"));
    let mut w = sum();
    w.cancelled = Box::new(|| true);
    assert_eq!(w.call(SHOW_BUDGET, &[("result", s("R-1"))]).unwrap_err(), PropagateError::Cancelled);
}

/// Every column and every line has its own number: a factor of 2, an angle with an arm, and a model that is not at the
/// measured value.
#[test]
fn no_number_stands_in_the_place_of_another() {
    use fid_kunc::contrib::linear::{LinearParams, Term};
    let rad = |value| Quantity { value, unit: UnitCode::Radian };
    let q = |value| Quantity { value, unit: M };
    let turn = Distribution::normal(rad(0.0), rad(5e-6)).unwrap();
    let kelvin = |value| Quantity { value, unit: UnitCode::Kelvin };
    let heat = Distribution::normal(kelvin(0.0), kelvin(0.5)).unwrap();
    let tri = Distribution::tri(q(-1e-7), q(1e-7), q(0.0)).unwrap();
    let mut parts = budget(&[
        ("a", "length", normal(0.0, 3e-7, M)),
        ("t", "angle", turn),
        ("w", "length", tri),
        ("h", "temperature", heat),
    ]);
    let term = |port: &str, unit, factor| Term { port: port.into(), unit, factor };
    let terms =
        vec![term("a", M, 2.0), term("t", UnitCode::Radian, 0.2), term("w", M, 1.0), term("h", UnitCode::Kelvin, 3e-7)];
    parts.operators[0].params = LinearParams::new(terms, M).unwrap().to_json();
    let w = World::new(parts, &["a"]);
    let u_c = (0.36 + 1.0 + 0.01 / 6.0 + 0.0225_f64).sqrt() * 1e-6;
    let csv = printed(&w, "csv");
    let row = |name: &str| csv.lines().map(|l| l.split(',').collect::<Vec<_>>()).find(|l| l[1] == name).unwrap();
    let is =
        |text: &str, want: f64| assert!((text.parse::<f64>().unwrap() / want - 1.0).abs() < 1e-12, "{text} {want}");
    let (a, t, shape) = (row("a"), row("t"), row("w"));
    is(a[4], 3e-7);
    is(a[8], 2.0);
    is(a[9], 6e-7);
    is(a[10], 0.36e-12 / (u_c * u_c));
    is(t[4], 5e-6);
    is(t[8], 0.2);
    is(t[9], 1e-6);
    is(t[10], 1e-12 / (u_c * u_c));
    assert_eq!(shape[5], "triangular");
    is(row("u_c")[2], u_c);
    is(row("k")[2], 2.0);
    is(row("U")[2], 2.0 * u_c);
    is(row("measured value")[2], 0.010004);
    is(row("model value")[2], 0.020008);
    let table = printed(&w, "table");
    let line = |start: &str| table.lines().find(|l| l.starts_with(start)).unwrap().to_owned();
    for (start, parts) in [
        ("t ", &["5.00 urad", "0.200 um/urad", "1.00 um"][..]),
        ("a ", &["0.300 um", " 2.00 ", "0.600 um"]),
        ("w ", &["triangular"]),
        ("h ", &["0.500 K", "0.300 um/K", "0.150 um"]),
        ("value of the model", &["20.008"]),
        ("held back by", &["value_differs"]),
        ("u_c = 1.18 um", &["U = 2.35 um"]),
    ] {
        assert!(parts.iter().all(|p| line(start).contains(p)), "{start}\n{table}");
    }
}

/// Two inputs that cancel each other are not what matters, however large they are.
#[test]
fn the_largest_share_stands_first() {
    let mut parts = budget(&[
        ("a", "length", normal(0.0, 4e-6, M)),
        ("b", "length", normal(0.0, 4e-6, M)),
        ("c", "length", normal(0.0, 3e-7, M)),
    ]);
    let matrix = vec![vec![1.0, -0.999], vec![-0.999, 1.0]];
    parts.correlations.push(CorrelationGroup { inputs: vec!["a".into(), "b".into()], matrix });
    let got = show(&World::new(parts, &["a"]));
    assert_eq!(ids(&got), ["c", "a", "b"]);
    assert!(number(inputs(&got)[0], "share") > 0.7);
}

/// Each thing that a statement was made from has to be the same for it to be this one.
#[test]
fn a_statement_of_something_else_is_not_this_one() {
    let mut w = sum();
    let auto = w.call(PROPAGATE_AUTO, &[("result", s("R-1")), ("seed", CValue::Num(1.0))]).unwrap();
    let digest = text(&auto, "statement_digest");
    w.call(PROPAGATE_COMMIT, &[("result", s("R-1")), ("seed", CValue::Num(1.0)), ("statement", s(&digest))]).unwrap();
    let own = w.committed.borrow().0[0].statement.clone();
    type Change = fn(&mut fid_kunc::StatementParts);
    let changes: [Change; 4] = [
        |_| {},
        |p| p.binding = Some("binding-2".into()),
        |p| p.model.as_mut().unwrap().digest = fid_types::Digest::from_bytes([7; 32]),
        |p| p.u_std = p.u_std.map(|u| u * 1.0000001),
    ];
    for (i, change) in changes.into_iter().enumerate() {
        let mut parts = own.to_parts();
        change(&mut parts);
        w.statement = Some(fid_kunc::UncertaintyStatement::new(parts).unwrap());
        assert_eq!(get(&show(&w), "in_force_is_this"), &CValue::Bool(i == 0), "{i}");
    }
}

/// `csv-semicolon`: a decimal comma in the numbers and nowhere else.
#[test]
fn a_spreadsheet_with_a_decimal_comma_has_a_form_of_its_own() {
    let w = sum();
    let (point, comma) = (printed(&w, "csv"), printed(&w, "csv-semicolon"));
    let a = comma.lines().map(|l| l.split(';').collect::<Vec<_>>()).find(|l| l[1] == "a").unwrap();
    assert_eq!((a.len(), a[2], a[3], a[4], a[7]), (11, "0,010004", "si:m", "3e-7", "C-1"));
    assert_eq!(point.lines().count(), comma.lines().count());
    assert!(comma.contains("um:test@1.0.0") && comma.lines().all(|l| l.starts_with(char::is_alphabetic)));
}
