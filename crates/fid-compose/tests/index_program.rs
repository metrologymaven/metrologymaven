//! `GEO.INDEX.CMD` with the real `fid` program and on the composed host. The expected neighbours are
//! found by comparing every point with every other, not by an index.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;
mod computer;

use common::text_at;
use computer::Computer;
use fid_canon::CValue;
use fid_surface::ErrorCode;

/// Points of a lattice bent out of shape, with some twice, so that there are ties.
fn cloud() -> Vec<[f64; 3]> {
    let bent = |i: u32| f64::from(i).mul_add(0.001, f64::from(i * i % 7) * 0.0001);
    let mut out: Vec<[f64; 3]> = (0..400).map(|i| [bent(i % 20), bent(i / 20), f64::from(i % 3) * 0.0005]).collect();
    out.extend_from_within(0..20);
    out
}

fn queries() -> Vec<[f64; 3]> {
    vec![[0.0, 0.0, 0.0], [0.0101, 0.0099, 0.0], [-1.0, 5.0, 0.25], cloud()[7]]
}

fn distance(a: &[f64; 3], b: &[f64; 3]) -> f64 {
    let d: Vec<f64> = (0..3).map(|i| a[i] - b[i]).collect();
    (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
}

/// Every point by its distance to `q`, the nearest first, equal ones by their index.
fn ranked(q: &[f64; 3]) -> Vec<(u64, f64)> {
    let mut all: Vec<(u64, f64)> = (0..).zip(cloud().iter().map(|p| distance(p, q))).collect();
    all.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
    all
}

fn hits(v: &CValue) -> Vec<Vec<(u64, f64)>> {
    let CValue::Obj(o) = v else { panic!("{v:?}") };
    assert_eq!(o["truncated"], CValue::Bool(false));
    let CValue::Arr(rows) = &o["results"] else { panic!("{v:?}") };
    let number = |v: &CValue, k: &str| {
        let CValue::Obj(o) = v else { panic!("{v:?}") };
        let CValue::Num(n) = o[k] else { panic!("{v:?}") };
        n
    };
    let row = |r: &CValue| {
        let CValue::Arr(r) = r else { panic!("{r:?}") };
        r.iter().map(|h| (number(h, "index") as u64, number(h, "distance_m"))).collect()
    };
    rows.iter().map(row).collect()
}

fn same(found: &[(u64, f64)], expected: &[(u64, f64)]) {
    assert_eq!(found.len(), expected.len());
    for (f, e) in found.iter().zip(expected) {
        assert!(f.0 == e.0 && (f.1 - e.1).abs() <= 1e-15, "{f:?} instead of {e:?}");
    }
}

fn points_of(pc: &Computer, name: &str, points: &[[f64; 3]]) -> String {
    let c: Vec<String> = points.iter().map(|[x, y, z]| format!("{x} {y} {z}")).collect();
    let args = ["geo", "create-point-set", "--name", name, "--unit", "m", "--coordinates", &c.join(";")];
    text_at(&pc.run(&args), &["element"]).unwrap()
}

/// AC-1, AC-3, AC-4.
#[test]
fn neighbours_are_found_and_nothing_is_written() {
    let pc = Computer::with_project("index-program");
    let id = points_of(&pc, "Scan", &cloud());
    let rows = |points: &[[f64; 3]]| {
        let rows: Vec<String> = points.iter().map(|[x, y, z]| format!("[{x},{y},{z}]")).collect();
        format!("[{}]", rows.join(","))
    };
    std::fs::write(pc.base.join("in/q.json"), rows(&queries())).unwrap();
    let before = pc.entries();

    let near = hits(&pc.run(&["geo", "query-knn", &id, "--k", "16", "--points", "root:in/q.json"]));
    assert_eq!(near.len(), queries().len());
    for (found, q) in near.iter().zip(queries()) {
        same(found, &ranked(&q)[..16]);
    }
    let within = hits(&pc.run(&["geo", "query-radius", &id, "--radius", "2.5mm", "--points", "root:in/q.json"]));
    for (found, q) in within.iter().zip(queries()) {
        let expected: Vec<_> = ranked(&q).into_iter().filter(|(_, d)| *d <= 0.0025).collect();
        same(found, &expected);
    }
    let boxed = hits(&pc.run(&["geo", "query-box", &id, "--min", "0 mm,1 mm,0 mm", "--max", "5 mm,3 mm,0.6 mm"]));
    let inside = |p: &[f64; 3]| (0.0..=0.005).contains(&p[0]) && (0.001..=0.003).contains(&p[1]) && p[2] <= 0.0006;
    let expected: Vec<(u64, f64)> = (0..).zip(cloud()).filter(|(_, p)| inside(p)).map(|(i, _)| (i, 0.0)).collect();
    assert!(!expected.is_empty());
    assert_eq!(boxed, [expected]);

    // The points of a selection, on the element itself and on another one.
    let chosen = pc.run(&["geo", "create-selection", &id, "--domain", "points", "--indices", "3-4,407"]);
    let chosen = text_at(&chosen, &["id"]).unwrap();
    let selected = hits(&pc.run(&["geo", "query-knn", &id, "--k", "3", "--selection", &chosen]));
    for (found, i) in selected.iter().zip([3, 4, 407]) {
        same(found, &ranked(&cloud()[i])[..3]);
    }

    assert_eq!(text_at(&pc.run(&["geo", "build-index", &id]), &["kind"]).as_deref(), Some("point"));
    // 1 KiB is not enough for 420 points; what is said to be needed is.
    let (code, message) = pc.no(&["geo", "build-index", &id, "--budget-bytes", "1024"]);
    assert!(code == ErrorCode::ValidationError && message.contains("budget_exceeded"), "{code:?} {message}");
    let needed = message.split(' ').find(|w| w.parse::<u64>().is_ok()).unwrap();
    pc.run(&["geo", "build-index", &id, "--budget-bytes", needed]);

    let one = "[0,0,0]";
    let frame =
        pc.run(&["geo", "create-frame", "--name", "part", "--parent", "world", "--translation", "1 mm,0 mm,0 mm"]);
    let frame = text_at(&frame, &["id"]).unwrap();
    let elsewhere = ["geo", "query-knn", &id, "--k", "1", "--points", one, "--frame", &frame];
    assert!(pc.no(&elsewhere).1.contains("frame_mismatch"));
    let nowhere = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    assert_eq!(pc.no(&["geo", "query-knn", nowhere, "--k", "1", "--points", one]).0, ErrorCode::NotFound);
    assert_eq!(pc.no(&["geo", "query-knn", &id, "--k", "1", "--selection", nowhere]).0, ErrorCode::NotFound);
    for wrong in [
        &["geo", "query-knn", &id, "--k", "0", "--points", one][..],
        &["geo", "query-knn", &id, "--k", "1"],
        &["geo", "query-radius", &id, "--radius", "2", "--points", one],
        &["geo", "query-radius", &id, "--radius=-2mm", "--points", one],
        &["geo", "query-box", &id, "--min", "1 mm,0 mm,0 mm", "--max", "0 mm,1 mm,1 mm"],
        &["geo", "build-index", &id, "--kind", "primitive"],
    ] {
        let (code, message) = pc.no(wrong);
        assert!(matches!(code, ErrorCode::ValidationError | ErrorCode::UsageError), "{wrong:?}: {code:?} {message}");
    }
    assert_eq!(pc.entries(), before + 2, "only the selection and the frame are new");
}
