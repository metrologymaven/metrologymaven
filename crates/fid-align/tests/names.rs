//! The names of alignments: given or by the method, one of each in a project, and a journal without them opens.
#![allow(clippy::unwrap_used, clippy::panic)]

mod common;
use fid_align::{
    rps_run::{Actor, Sources},
    workspace::Workspace,
    PrincipalKind, GET_ALIGNMENT, LIST_ALIGNMENTS, SET_MATRIX,
};
use fid_canon::{parse, CValue as V};
use fid_uuid::Uuid;
use std::collections::BTreeSet;

const ACTOR: Actor<'static> = Actor { principal: "qa-1", kind: PrincipalKind::Human, session: None };

fn key(n: u8) -> Uuid {
    Uuid::parse(&format!("0190a3b2-0000-7000-8000-0000000000{n:02x}")).unwrap()
}
fn json(s: &str) -> V {
    parse(s.as_bytes()).unwrap()
}
/// A matrix as the alignment `n`; the name in its answer, or the code of the refusal.
fn matrix(w: &mut Workspace, n: Option<u8>, name: Option<&str>) -> Result<String, String> {
    let V::Obj(mut p) = json(
        r#"{"form":"matrix4","order":"row_major","length_unit":"mm","direction":"data_to_reference",
            "matrix":[1,0,0,5,0,1,0,0,0,0,1,0,0,0,0,1]}"#,
    ) else {
        panic!()
    };
    p.extend(name.map(|n| ("name".to_string(), V::Str(n.into()))));
    let made = w.run_solver(SET_MATRIX, n.map(key), &V::Obj(p), &Sources::default(), ACTOR).map_err(|e| e.code)?;
    let V::Obj(o) = made else { panic!() };
    match o.get("name") {
        Some(V::Str(s)) => Ok(s.clone()),
        _ => Ok(String::new()),
    }
}
fn listed(w: &Workspace) -> Vec<String> {
    let V::Arr(rows) = w.read(LIST_ALIGNMENTS, &json("{}")).unwrap() else { panic!() };
    let name = |r: &V| match r {
        V::Obj(o) => match &o["name"] {
            V::Str(s) => s.clone(),
            v => panic!("{v:?}"),
        },
        _ => panic!(),
    };
    rows.iter().map(name).collect()
}

#[test]
fn a_name_is_given_or_comes_from_the_method_and_is_there_once() {
    let mut w = Workspace::default();
    assert_eq!(matrix(&mut w, Some(1), None).unwrap(), "Matrix 1");
    assert_eq!(matrix(&mut w, Some(2), Some("Pr\u{fc}fling links")).unwrap(), "Pr\u{fc}fling links");
    assert_eq!(matrix(&mut w, Some(3), Some("Matrix 7")).unwrap(), "Matrix 7");
    assert_eq!(matrix(&mut w, Some(4), None).unwrap(), "Matrix 8");
    let frame = json(r#"{"name":"table","mode":"nested"}"#);
    w.execute("align.create_frame@1", Some(key(9)), &frame).unwrap();
    let before = w.journal().len();
    for taken in ["Matrix 1", "matrix 1", "Pr\u{fc}fling links", "table", "TABLE", "world"] {
        assert_eq!(matrix(&mut w, Some(5), Some(taken)).unwrap_err(), "name_exists");
        // Also when nothing would be stored.
        assert_eq!(matrix(&mut w, None, Some(taken)).unwrap_err(), "name_exists");
    }
    let long = "x".repeat(257);
    for bad in ["", " ", " a", "a\n", "0190a3b2-0000-7000-8000-000000000001", &long] {
        assert_eq!(matrix(&mut w, Some(5), Some(bad)).unwrap_err(), "invalid_name", "{bad:?}");
    }
    assert_eq!(w.journal().len(), before);
    assert_eq!(listed(&w), ["Matrix 1", "Pr\u{fc}fling links", "Matrix 7", "Matrix 8"]);
    let V::Obj(one) = w.read(GET_ALIGNMENT, &json(&format!(r#"{{"id":"{}"}}"#, key(2)))).unwrap() else { panic!() };
    assert_eq!(one["name"], V::Str("Pr\u{fc}fling links".into()));
    // The name is no part of the content.
    let digest = |n: u8| w.model.get(&key(n)).unwrap().digest();
    assert_eq!(digest(1), digest(2));
    // A deletion frees it.
    let gone = json(&format!(r#"{{"alignment":"{}"}}"#, key(2)));
    w.execute_by("align.delete_alignment@1", None, &gone, Some(&ACTOR), &BTreeSet::new()).unwrap();
    assert_eq!(matrix(&mut w, Some(5), Some("Pr\u{fc}fling links")).unwrap(), "Pr\u{fc}fling links");
}

/// A number that is no number of this program does not count.
#[test]
fn a_very_large_number_is_a_name_like_others() {
    let mut w = Workspace::default();
    matrix(&mut w, Some(1), Some("Matrix 18446744073709551615")).unwrap();
    assert_eq!(matrix(&mut w, Some(2), None).unwrap(), "Matrix 1");
    matrix(&mut w, Some(3), Some("Matrix 4294967295")).unwrap();
    assert_eq!(matrix(&mut w, Some(4), None).unwrap(), "Matrix 4294967296");
    assert!(String::from_utf8_lossy(w.journal().last().unwrap()).contains("Matrix 4294967296"));
    assert_eq!(matrix(&mut w, Some(5), None).unwrap(), "Matrix 4294967297");
}

/// The journal of an earlier version, and one into which a branch with the same names was merged.
#[test]
fn a_journal_opens_whatever_its_names_are() {
    let mut w = Workspace::default();
    for n in 1..=3 {
        matrix(&mut w, Some(n), None).unwrap();
    }
    let old: Vec<_> = w.journal().iter().map(|e| common::unnamed(e)).collect();
    let (mut opened, mut exact) = (Workspace::default(), Workspace::default());
    for e in &old {
        opened.restore_run(e).unwrap();
        exact.replay_run(e, &Sources::default()).unwrap();
    }
    for again in [&opened, &exact] {
        assert_eq!(again.journal(), old);
        assert_eq!(listed(again), ["Matrix 1", "Matrix 2", "Matrix 3"]);
    }
    assert_eq!(matrix(&mut opened, Some(4), None).unwrap(), "Matrix 4");

    let (mut main, mut branch) = (Workspace::default(), Workspace::default());
    matrix(&mut main, Some(1), Some("bracket")).unwrap();
    matrix(&mut branch, Some(2), Some("bracket")).unwrap();
    let (mut merged, mut exact) = (main.clone(), main);
    merged.restore_run(&branch.journal()[0]).unwrap();
    exact.replay_run(&branch.journal()[0], &Sources::default()).unwrap();
    for w in [merged, exact] {
        assert_eq!(listed(&w), ["bracket", "bracket 2"]);
    }
}
