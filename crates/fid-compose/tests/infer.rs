//! `construct.infer_feature_type@1` through the real host (KRN.CONS.AUTO.INFER).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use common::*;
use fid_bus_api::PortKind;
use fid_canon::CValue::{self, Arr, Bool, Null, Num, Obj, Str};
use fid_compose::ProjectRef;
use fid_store::OpenMode;
use fid_surface::Outcome;

const INFER: &str = "construct.infer_feature_type@1";
const HITS: &str = include_str!("../../../fixtures/cons/infer-hits-v1/hits.tsv");

fn s(t: &str) -> CValue {
    Str(t.into())
}

/// One set of each kind that the fixture has, with 8 hits or more: the kind, the points, the normals.
fn sets() -> Vec<(String, CValue, CValue)> {
    let mut out: Vec<(String, CValue, CValue)> = Vec::new();
    for block in HITS.split("# ").skip(1) {
        let mut lines = block.lines();
        let (kind, n) = lines.next().unwrap().split_once(' ').unwrap();
        if n.parse::<usize>().unwrap() < 8 || out.iter().any(|o| o.0 == kind) {
            continue;
        }
        let rows: Vec<Vec<CValue>> = lines.map(|l| l.split('\t').map(|x| Num(x.parse().unwrap())).collect()).collect();
        let part = |a: usize| Arr(rows.iter().map(|r| Arr(r[a..a + 3].to_vec())).collect());
        out.push((kind.to_string(), part(0), part(3)));
    }
    out
}

#[test]
fn the_probed_feature_is_found_and_nothing_is_journalled() {
    let base = temp_dir("infer");
    new_project(&base);
    let mut h = host(plain_host(), PortKind::Cli, roots("work", "export", &base));
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    let mut t = tracker(h.into_transport());
    let sets = sets();
    assert_eq!(sets.len(), 6);
    for (made, points, normals) in &sets {
        let r = send(&mut t, "geo.create_point_set@1", obj(&[("name", s(made)), ("points", points.clone())]));
        let element = s(&text_at(&r.result.unwrap(), &["element"]).unwrap());
        let call =
            |more: &[(&str, CValue)]| obj(&[&[("element", element.clone()), ("form_limit", Num(2e-5))], more].concat());
        let r = send(&mut t, INFER, call(&[("normals", normals.clone()), ("normal_angle_gate", Num(0.26))]));
        assert_eq!(r.outcome, Outcome::Computed, "{r:?}");
        assert!(r.journal_entry_hash.is_none());
        let Obj(r) = r.result.unwrap() else { panic!() };
        assert_eq!(r["selected"], s(made));
        let Arr(ranking) = &r["ranking"] else { panic!() };
        assert_eq!(ranking.len(), 6);
        let Obj(first) = &ranking[0] else { panic!() };
        assert_eq!((&first["kind"], &first["eligible"]), (&s(made), &Bool(true)));
        assert_eq!(text_at(&first["feature"], &["kind"]).as_deref(), Some(made.as_str()));
        if made == "circle3" {
            let r = send(&mut t, INFER, call(&[]));
            let Obj(r) = r.result.unwrap() else { panic!() };
            assert_eq!((&r["selected"], &r["ambiguous"]), (&s("plane"), &Bool(true)));
        }
        // What does not go together is refused.
        let two = Arr(vec![Arr(vec![Num(0.0), Num(0.0), Num(1.0)]); 2]);
        let flat =
            |x: f64| Arr(vec![Arr(vec![Num(0.0), Num(0.0), Num(x)]); if let Arr(a) = points { a.len() } else { 0 }]);
        for (more, why) in [
            (vec![("normals", normals.clone())], "need a normal_angle_gate"),
            (vec![("normal_angle_gate", Num(0.1))], "only for a call with normals"),
            (vec![("normals", two), ("normal_angle_gate", Num(0.1))], "one for each point"),
            (vec![("normals", flat(0.0)), ("normal_angle_gate", Num(0.1))], "has no direction"),
            (vec![("min_points", obj(&[("plane", Num(2.0))]))], "which its fit needs"),
            (vec![("form_limit", Num(0.0))], "form_limit"),
        ] {
            let r = send(&mut t, INFER, call(&more));
            let e = format!("{:?}", r.error);
            assert!(e.contains(why), "{why}: {e}");
        }
        // Too few points for what the caller asks is an outcome, not an error.
        let more = ["point", "line3", "plane", "circle3", "sphere", "cylinder"].map(|k| (k, Num(1000.0)));
        let r = send(&mut t, INFER, call(&[("min_points", obj(&more))]));
        let Obj(r) = r.result.unwrap() else { panic!() };
        assert_eq!((&r["selected"], &r["ambiguous"]), (&Null, &Bool(false)));
    }
    assert_eq!(journal_headers(&base.join("p")).len(), sets.len());
    std::fs::remove_dir_all(base).unwrap();
}
