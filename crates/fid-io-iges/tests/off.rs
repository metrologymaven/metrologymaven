//! IO.CAD.IGES.ENT AC-13 and IO.CAD.STEP.BREP AC-12: parts whose edges an independent program moved off
//! their faces, compared with the sizes and distances that this program gives for the parts themselves.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::CValue;
use fid_geo_cad::Defect;
use fid_geo_dist::{BodyTarget, Projection, ProjectionOptions, ProjectionTarget};
use fid_geo_types::FrameRef;
use fid_io_iges::ent::{build, EntOptions};
use fid_io_reg::{Budget, LimitRequest, Principal};
use fid_io_step::brep::{AdjustmentCode, BodyKind, MAX_TRIM_M};
use fid_io_step::{build_bodies, resolve_header, BrepOptions, HeaderOptions, StepBody};
use std::path::{Path, PathBuf};

fn folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/cad/iges/off")
}

fn id(n: u64) -> [u8; 16] {
    let mut b = [7u8; 16];
    b[..8].copy_from_slice(&n.to_le_bytes());
    b
}

/// The bodies of a file, and the number and distance of its warning `edges_off_surface`.
fn read(path: &Path) -> (Vec<StepBody>, Option<Vec<f64>>) {
    let bytes = std::fs::read(path).unwrap();
    let mut budget = Budget::new(Principal::Script, &LimitRequest::default()).unwrap();
    if path.extension().unwrap() == "stp" {
        let f = fid_io_step::parse(&bytes).unwrap();
        let h = resolve_header(&f, &HeaderOptions::default()).unwrap();
        let b = build_bodies(&f, &h, &BrepOptions::default(), &id, &mut budget, &|| false).unwrap();
        return (b.bodies, None);
    }
    let f = fid_io_iges::parse(&bytes).unwrap();
    let b = build(&f, &EntOptions::default(), &|n| id(u64::from(n)), &mut budget, &|| false).unwrap();
    assert!(b.left_out.is_empty(), "{path:?}: {:?}", b.left_out);
    let off = b.warnings.iter().find(|w| w.code == "edges_off_surface").map(|w| w.values.clone());
    (b.bodies.into_iter().map(|b| b.built).collect(), off)
}

fn at<'a>(v: &'a CValue, key: &str) -> &'a CValue {
    let CValue::Obj(o) = v else { panic!("{key}") };
    &o[key]
}

fn list(v: &CValue) -> &[CValue] {
    let CValue::Arr(a) = v else { panic!("no list") };
    a
}

fn num(v: &CValue) -> f64 {
    match v {
        CValue::I64(i) => *i as f64,
        CValue::Num(x) => *x,
        other => panic!("{other:?}"),
    }
}

fn check(part: &str) {
    let truth = fid_canon::parse(&std::fs::read(folder().join("truth.json")).unwrap()).unwrap();
    let truth = at(&truth, part);
    let mut files: Vec<PathBuf> = std::fs::read_dir(folder()).unwrap().map(|e| e.unwrap().path()).collect();
    files.retain(|p| p.file_name().unwrap().to_str().unwrap().starts_with(&format!("{part}__")));
    files.sort();
    assert_eq!(files.len(), if part == "blade" { 9 } else { 7 });
    for path in files {
        let stem = path.file_stem().unwrap().to_str().unwrap();
        let moved = stem.split("__").nth(1).unwrap().parse::<f64>().unwrap() * 1e-3;
        let (bodies, warned) = read(&path);
        let [b] = bodies.as_slice() else { panic!("{stem}: {} bodies", bodies.len()) };
        assert_eq!(b.kind, BodyKind::Solid, "{stem}");
        assert_eq!(b.body.faces().len() as f64, num(at(truth, "faces")), "{stem}");
        assert!(b.omitted.is_empty() && b.blind.is_empty() && b.turned.is_empty() && b.unsure.is_empty(), "{stem}");
        let (lo, hi) = b.extent_m.unwrap();
        for (k, want) in list(at(truth, "size_mm")).iter().enumerate() {
            let away = (hi[k] - lo[k] - num(want) * 1e-3).abs();
            assert!(away <= 2.0 * moved + 1e-6, "{stem}: {k} {away:e}");
        }
        // What was moved is said, in STEP by the adjustments and in IGES by the warning too.
        let trimmed = b.adjustments.iter().filter(|a| a.code == AdjustmentCode::TrimmedAtTolerance);
        let farthest = trimmed.filter_map(|a| a.value).fold(0.0, f64::max);
        assert!(farthest <= MAX_TRIM_M, "{stem}: {farthest:e}");
        let off = b.validation.as_ref().unwrap().defects.iter();
        let off = off.filter(|d| matches!(d, Defect::EdgeOffSurface { .. })).count();
        if moved > 5e-5 {
            assert!(farthest > 0.5 * moved && off > 0, "{stem}: {farthest:e} {off}");
        }
        if path.extension().unwrap() == "igs" {
            assert_eq!(warned.map(|w| w[0]).unwrap_or(0.0), off as f64, "{stem}");
        }
        let target = BodyTarget::new(&b.body, FrameRef::from_bytes([3; 16])).unwrap();
        let options = ProjectionOptions { max_distance: Some(2e-3), subset: None, direction: None };
        let (mut told, mut open) = (0, 0);
        for p in list(at(truth, "points")) {
            let v: Vec<f64> = list(p).iter().map(|x| num(x) * 1e-3).collect();
            let near = v[4] < 5e-4;
            let got = match target.project([v[0], v[1], v[2]], &options) {
                Ok(Projection::Hit(h)) => h.signed_distance.into(),
                Ok(other) => panic!("{stem} {v:?}: {other:?}"),
                Err(e) if near => {
                    assert!(format!("{e:?}").contains("Mapping"), "{stem} {v:?}: {e:?}");
                    None
                }
                Err(e) => panic!("{stem} {v:?}: {e:?}"),
            };
            match got {
                Some(d) if near => {
                    let d: f64 = d;
                    told += 1;
                    assert!(d * v[3] > 0.0 && (d - v[3]).abs() <= 2.5 * moved + 1e-6, "{stem} {v:?}: {d:e}");
                }
                Some(d) => {
                    told += 1;
                    assert!((d - v[3]).abs() < 1e-6, "{stem} {v:?}: {d:e}");
                }
                None => open += 1,
            }
        }
        eprintln!("{stem}: {told} told, {open} open, trimmed at {farthest:e}, {off} edges off");
        assert!(open * 10 <= told, "{stem}: {told} {open}");
    }
}

#[test]
fn ac13_a_plate_with_moved_edges() {
    check("plate");
}

#[test]
fn ac13_a_sheet_of_splines_with_moved_edges() {
    check("sheet");
}

#[test]
fn ac13_a_blade_with_moved_edges() {
    check("blade");
}

/// IO.CAD.STEP.BREP REQ-013: with an edge a millimetre off nobody knows how far its curved face goes. Then no
/// size is told, and what is known has a name of its own.
#[test]
fn a_size_that_is_not_known_is_not_told() {
    let text = std::fs::read_to_string(folder().join("sheet__1e-06__stp.stp")).unwrap().replace(['\n', '\r'], "");
    let records: Vec<&str> = text.split(';').collect();
    let numbers = |r: &str| -> Vec<String> {
        r.split('#').skip(1).map(|n| n.chars().take_while(char::is_ascii_digit).collect()).collect()
    };
    let find = |n: &String| records.iter().position(|r| r.starts_with(&format!("#{n} ="))).unwrap();
    let bodies = |records: &[String]| {
        let f = fid_io_step::parse(records.join(";\n").as_bytes()).unwrap();
        let h = resolve_header(&f, &HeaderOptions::default()).unwrap();
        let mut budget = Budget::new(Principal::Script, &LimitRequest::default()).unwrap();
        build_bodies(&f, &h, &BrepOptions::default(), &id, &mut budget, &|| false).unwrap().bodies
    };
    let whole: Vec<String> = records.iter().map(|r| r.to_string()).collect();
    let (lo, hi) = bodies(&whole)[0].extent_m.unwrap();
    let mut unknown = 0;
    for edge in records.iter().filter(|r| r.contains("EDGE_CURVE")) {
        // `EDGE_CURVE('',#start,#end,#curve,.T.)`; the curve of the surfaces holds the one in space first.
        let mut curve = find(&numbers(edge)[3]);
        if !records[curve].contains("B_SPLINE_CURVE") {
            curve = find(&numbers(records[curve])[1]);
        }
        let points = numbers(records[curve]);
        let mut bad = whole.clone();
        for p in &points[2..points.len() - 1] {
            let r = &mut bad[find(p)];
            let at = r.rfind(',').unwrap() + 1;
            let end = at + r[at..].find(')').unwrap();
            let z: f64 = r[at..end].trim().parse().unwrap();
            r.replace_range(at..end, &format!("{:.6}", z + 1.0));
        }
        for b in bodies(&bad) {
            let least = b.at_least_m.unwrap();
            match b.extent_m {
                Some(all) => assert_eq!(all, least),
                None => {
                    unknown += 1;
                    assert!((0..3).all(|k| least.0[k] >= lo[k] - 2e-3 && least.1[k] <= hi[k] + 2e-3));
                }
            }
        }
    }
    assert!(unknown > 0);
}
