//! `fit.select_points@1` through the real host (KRN.OUT.SEL): the new set is one that a fit takes.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use common::*;
use fid_bus_api::PortKind;
use fid_canon::CValue::{self, Arr, Num, Obj, Str};
use fid_compose::ProjectRef;
use fid_store::OpenMode;
use fid_surface::Outcome;
use std::path::Path;

const SELECT: &str = "fit.select_points@1";
const POINTS: &str = include_str!("../../../fixtures/out/sel-tagged-v1/points.tsv");

fn s(t: &str) -> CValue {
    Str(t.into())
}
fn open(base: &Path) -> Track {
    let mut h = host(plain_host(), PortKind::Cli, roots("work", "export", base));
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    tracker(h.into_transport())
}
fn numbers(v: impl IntoIterator<Item = u32>) -> CValue {
    Arr(v.into_iter().map(|x| Num(f64::from(x))).collect())
}

#[test]
fn a_selected_set_is_fitted_like_any_other() {
    let base = temp_dir("select");
    new_project(&base);
    let mut t = open(&base);
    let made = |t: &mut Track, command: &str, params: &[(&str, CValue)]| {
        let r = send(t, command, obj(params));
        assert_eq!(r.outcome, Outcome::Committed, "{r:?}");
        let Obj(r) = r.result.unwrap() else { panic!() };
        r
    };
    // Four corners of the plane z = 1 mm, and two points far off.
    let z = 0.001;
    let p = [[0.0, 0.0, z], [0.0, 0.0, 9.0], [0.1, 0.0, z], [0.1, 0.1, z], [5.0, 0.0, 0.0], [0.0, 0.1, z]];
    let points = Arr(p.iter().map(|p| Arr(p.map(Num).to_vec())).collect());
    let all = made(&mut t, "geo.create_point_set@1", &[("name", s("all")), ("points", points)])["element"].clone();
    let good = [0, 2, 3, 5];
    let r =
        made(&mut t, SELECT, &[("name", s("good")), ("element", all.clone()), ("indices", numbers([5, 3, 2, 0, 3]))]);
    assert_eq!((&r["selected"], &r["excluded"]), (&numbers(good), &numbers([1, 4])));
    assert_eq!(r["algorithm"], s("filter.select.indices@1.0.0"));
    let fit =
        |t: &mut Track, element: &CValue| made(t, "fit.ls_plane@1", &[("name", s("p")), ("element", element.clone())]);
    let plane = fit(&mut t, &r["element"]);
    let (Obj(stats), Obj(feature)) = (&plane["stats"], &plane["feature"]) else { panic!() };
    assert_eq!((&stats["n"], &feature["n"]), (&Num(4.0), &Arr(vec![Num(0.0), Num(0.0), Num(1.0)])));
    let Obj(whole) = fit(&mut t, &all)["stats"].clone() else { panic!() };
    assert_eq!(whole["n"], Num(6.0));

    // The project opens again on the selection, and the set can be fitted and selected from.
    drop(t);
    let mut t = open(&base);
    assert_eq!(fit(&mut t, &r["element"])["output_digest"], plane["output_digest"]);
    let again = made(
        &mut t,
        SELECT,
        &[("name", s("less")), ("element", r["element"].clone()), ("ranges", Arr(vec![numbers([1, 4])]))],
    );
    assert_eq!(again["selected"], numbers([1, 2, 3]));

    // By source, with the tags of the call.
    let rows: Vec<Vec<f64>> = POINTS.lines().map(|l| l.split('\t').map(|x| x.parse().unwrap()).collect()).collect();
    let points = Arr(rows.iter().map(|r| Arr(r[..3].iter().map(|x| Num(*x)).collect())).collect());
    let tags = Arr(rows.iter().map(|r| Num(r[3])).collect());
    let set = made(&mut t, "geo.create_point_set@1", &[("name", s("tagged")), ("points", points)])["element"].clone();
    let r = made(
        &mut t,
        SELECT,
        &[("name", s("section")), ("element", set.clone()), ("sources", numbers([2])), ("tags", tags.clone())],
    );
    let section = (0u32..).zip(&rows).filter(|(_, r)| r[3] == 2.0).map(|(i, _)| i);
    assert_eq!((&r["selected"], &r["excluded_count"]), (&numbers(section), &Num(2000.0)));

    // AC-3: refused with the reason, and nothing is journalled.
    let before = journal_headers(&base.join("p")).len();
    for (more, why) in [
        (vec![("indices", numbers([1, 3000]))], "index_out_of_range: 3000"),
        (vec![("indices", numbers([1])), ("ranges", Arr(vec![numbers([0, 2])]))], "exactly one of"),
        (vec![], "exactly one of"),
        (vec![("indices", numbers([1])), ("tags", tags.clone())], "tags: unused"),
        (vec![("sources", numbers([4])), ("tags", tags)], "no point has the tag 4"),
        (vec![("sources", numbers([1]))], "tags: missing"),
    ] {
        let r = send(&mut t, SELECT, obj(&[&[("name", s("x")), ("element", set.clone())], &more[..]].concat()));
        let e = format!("{:?}", r.error);
        assert!(e.contains(why), "{why}: {e}");
    }
    assert_eq!(journal_headers(&base.join("p")).len(), before);
    std::fs::remove_dir_all(base).unwrap();
}
