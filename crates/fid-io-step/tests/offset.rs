//! IO.CAD.STEP.BREP AC-15: an offset surface is replaced by one that is close enough to measure on, or its face
//! is named.

#![allow(clippy::unwrap_used, clippy::panic)]

use fid_canon::CValue;
use fid_geo_dist::{BodyTarget, Projection, ProjectionOptions, ProjectionTarget};
use fid_geo_types::FrameRef;
use fid_io_reg::{Budget, LimitRequest, Principal};
use fid_io_step::{build_bodies, parse, resolve_header, BrepOptions, HeaderOptions, StepBody};
use std::path::{Path, PathBuf};

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/cad/iges/offset")
}

fn read(text: &str) -> StepBody {
    let file = parse(text.as_bytes()).unwrap();
    let header = resolve_header(&file, &HeaderOptions::default()).unwrap();
    let mut budget = Budget::new(Principal::Script, &LimitRequest::default()).unwrap();
    let id = |n: u64| {
        let mut b = [7u8; 16];
        b[..8].copy_from_slice(&n.to_le_bytes());
        b
    };
    let mut bodies = build_bodies(&file, &header, &BrepOptions::default(), &id, &mut budget, &|| false).unwrap().bodies;
    assert_eq!(bodies.len(), 1);
    bodies.remove(0)
}

fn numbers(v: &CValue) -> Vec<f64> {
    let CValue::Arr(a) = v else { panic!() };
    let one = |x: &CValue| match x {
        CValue::Num(x) => *x,
        CValue::I64(x) => *x as f64,
        other => panic!("{other:?}"),
    };
    a.iter().map(one).collect()
}

#[test]
fn a_thick_sheet_is_measured_as_the_program_that_made_it_does() {
    let b = read(&std::fs::read_to_string(dir().join("sheet_05.stp")).unwrap());
    assert!(
        b.blind.is_empty() && b.turned.is_empty() && b.omitted.is_empty(),
        "{:?} {:?} {:?} {:?}",
        b.blind,
        b.turned,
        b.omitted,
        b.validation.as_ref().map(|v| v.defects.clone())
    );
    let [a] = b.approximations.values().collect::<Vec<_>>()[..] else { panic!() };
    assert!(a.max_dev_m <= 1e-7, "{:e}", a.max_dev_m);
    let target = BodyTarget::new(&b.body, FrameRef::from_bytes([3; 16])).unwrap();
    let options = ProjectionOptions { max_distance: Some(2e-3), subset: None, direction: None };
    let CValue::Obj(all) = fid_canon::parse(&std::fs::read(dir().join("truth.json")).unwrap()).unwrap() else {
        panic!()
    };
    let CValue::Arr(points) = &all["sheet_05"] else { panic!() };
    assert!(points.len() > 50);
    for p in points {
        let v: Vec<f64> = numbers(p).iter().map(|x| x * 1e-3).collect();
        let Ok(Projection::Hit(h)) = target.project([v[0], v[1], v[2]], &options) else { panic!("{v:?}") };
        let d: f64 = Option::from(h.signed_distance).unwrap();
        assert!((d - v[3]).abs() < 3e-7, "{v:?}: {d:e}");
    }
}

/// `sheet_2` is thicker than the bend at one of its borders, and the base with one inner control point far away
/// folds itself. The boundary stays.
#[test]
fn an_offset_that_folds_is_none_to_measure_on() {
    let whole = std::fs::read_to_string(dir().join("sheet_2.stp")).unwrap();
    let whys = |b: &StepBody| b.blind.iter().map(|b| b.1).collect::<Vec<_>>();
    assert_eq!(whys(&read(&whole)), ["offset_folds"]);
    let text = whole.replace(['\n', '\r'], "");
    let mut records: Vec<String> = text.split(';').map(String::from).collect();
    let refs = |r: &str| -> Vec<String> {
        r.split('#').skip(1).map(|n| n.chars().take_while(char::is_ascii_digit).collect()).collect()
    };
    let find = |records: &[String], n: &str| records.iter().position(|r| r.starts_with(&format!("#{n} ="))).unwrap();
    let base = refs(records.iter().find(|r| r.contains("OFFSET_SURFACE")).unwrap())[1].clone();
    let points = refs(&records[find(&records, &base)]);
    let far = find(&records, &points[points.len() / 2]);
    let (start, end) = (records[far].rfind('(').unwrap() + 1, records[far].rfind("))").unwrap());
    records[far].replace_range(start..end, "-60.,90.,0.");
    let b = read(&records.join(";\n"));
    assert_eq!(whys(&b), ["offset_folds"]);
}

/// An offset deeper than the surface is bent is named as that, one with a gap as too far off.
#[test]
fn a_fold_and_a_gap_are_told_apart() {
    for (file, why) in [("offset_deep.stp", "offset_folds"), ("offset_ridge.stp", "approximated_too_far")] {
        let b = read(&std::fs::read_to_string(dir().join("../../step/brep/hand").join(file)).unwrap());
        let whys: Vec<&str> = b.blind.iter().map(|b| b.1).collect();
        assert_eq!(whys, [why], "{file}");
    }
}
