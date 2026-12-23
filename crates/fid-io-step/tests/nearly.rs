//! IO.CAD.STEP.BREP: a free wall whose two ends do not quite meet in the file. The parts are those of an
//! independent program (`fixtures/io/cad/step/brep/nearly`), exact there; the test moves the last control
//! points of the wall. Both uses of the seam have to come out at the two ends of the surface.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "common/measure.rs"]
mod measure;

use fid_geo_cad::DefectKind;
use fid_io_reg::{Budget, LimitRequest, Principal};
use fid_io_step::brep::AdjustmentCode;
use fid_io_step::{build_bodies, parse, resolve_header, BrepBuild, BrepOptions, HeaderOptions};
use std::path::Path;

/// The part with the points `ids`, the last ones of its wall, moved by `d` mm in x and in y.
fn part(name: &str, ids: &[u64], d: f64) -> BrepBuild {
    let at = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../fixtures/io/cad/step/brep/nearly/{name}.stp"));
    let mut text = std::fs::read_to_string(at).unwrap();
    for id in ids {
        let head = format!("\n#{id} = CARTESIAN_POINT('',(");
        assert_eq!(text.matches(&head).count(), 1, "{name} #{id}");
        let from = text.find(&head).unwrap() + head.len();
        let to = from + text[from..].find(')').unwrap();
        let p: Vec<f64> = text[from..to].split(',').map(|x| x.trim().parse().unwrap()).collect();
        text.replace_range(from..to, &format!("{:?},{:?},{:?}", p[0] + d, p[1] + d, p[2]));
    }
    let file = parse(text.as_bytes()).unwrap();
    let header = resolve_header(&file, &HeaderOptions::default()).unwrap();
    let id = |n: u64| {
        let mut b = [7u8; 16];
        b[..8].copy_from_slice(&n.to_le_bytes());
        b
    };
    let mut budget = Budget::new(Principal::Script, &LimitRequest::default()).unwrap();
    build_bodies(&file, &header, &BrepOptions::default(), &id, &mut budget, &|| false).unwrap()
}

/// Area and volume, in mm.
fn size(b: &BrepBuild) -> [f64; 2] {
    let m = measure::measure(&b.bodies[0].body, [0.0; 3]);
    assert!(m.undecided.is_empty(), "{:?}", m.undecided);
    [m.area * 1e6, m.volume * 1e9]
}

/// Whether the first face, the wall, is closed in one of its directions.
fn round(b: &BrepBuild) -> bool {
    let body = &b.bodies[0].body;
    body.faces()[0].surface().as_nurbs().is_some_and(|n| n.periodic_u() || n.periodic_v())
}

fn gap(b: &BrepBuild) -> Vec<(AdjustmentCode, u64, f64)> {
    b.bodies[0].adjustments.iter().map(|a| (a.code, a.entity, a.value.unwrap_or(0.0))).collect()
}

/// The parts, the entity of the wall's surface and its last control points.
const WALLS: [(&str, u64, &[u64]); 5] = [
    ("swept", 32, &[45]),
    ("spline", 31, &[54, 55]),
    ("spline_v", 31, &[54, 55]),
    ("half", 32, &[45]),
    ("notch", 39, &[52]),
];

#[test]
fn ends_of_a_wall_that_nearly_meet_are_one_seam() {
    let mut wrong = Vec::new();
    for (name, surface, ids) in WALLS {
        let exact = part(name, ids, 0.0);
        let [area, volume] = size(&exact);
        assert!(round(&exact) && gap(&exact).is_empty(), "{name}: {:?}", gap(&exact));
        // The volume of the wall made of splines, by the program that wrote it.
        if name.starts_with("spline") {
            assert!((volume - 15337.217501639669).abs() < 1e-6 * volume, "{name} {volume}");
        }
        for d in [2e-6, 1e-4, -1e-4, 1e-3, -0.01, 0.05, -0.05] {
            let b = part(name, ids, d);
            let left = 2f64.sqrt() * d.abs();
            let [a, v] = size(&b);
            // The wall is 30 mm high and less than 130 mm long, and it moved by at most the gap.
            let near = |x: f64, y: f64, of: f64| (x - y).abs() <= of * left + 1e-9 * y;
            // The gap is told with the surface; the edges along that end are off it by no more.
            let (seam, edges): (Vec<_>, Vec<_>) =
                gap(&b).into_iter().partition(|t| t.0 == AdjustmentCode::SurfaceNearlyClosed);
            let says = match seam[..] {
                [] => left <= 1e-5 && edges.is_empty(),
                [(_, at, g)] => {
                    let within = |e: f64| e * 1e3 <= left * 1.001;
                    at == surface
                        && within(g)
                        && edges.iter().all(|&(c, _, e)| c == AdjustmentCode::TrimmedAtTolerance && within(e))
                }
                _ => false,
            };
            // Where edges are ten micrometres off, the seam can cross the rims by as much.
            let sound = b.bodies[0].validation.as_ref().is_ok_and(|v| {
                v.defects.iter().all(|d| match d.kind() {
                    DefectKind::PcurveMismatch | DefectKind::EdgeOffSurface => true,
                    DefectKind::SelfIntersectingLoop => left > 0.01,
                    _ => false,
                })
            });
            let whole = b.bodies[0].omitted.is_empty() && b.bodies[0].turned.is_empty();
            if !(round(&b) && near(v, volume, 4000.0) && near(a, area, 200.0) && says && sound && whole) {
                wrong.push(format!(
                    "{name} {d}: {a} for {area}, {v} for {volume}, {seam:?} {edges:?} {:?}",
                    b.bodies[0].validation
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A wall that does not close by 5 um and has a face of that width there: each end has its own edge.
#[test]
fn a_slot_is_no_seam() {
    let b = part("slot", &[], 0.0);
    let [area, volume] = size(&b);
    assert!(!round(&b) && gap(&b).is_empty() && b.bodies[0].body.faces().len() == 4);
    // As the program that wrote it has them.
    assert!((volume - 15237.188145627715).abs() < 1e-6 * volume, "{volume}");
    assert!((area - 3907.9880418038088).abs() < 1e-6 * area, "{area}");
}

/// Farther apart than an edge may be from its face: the wall is named as missing and never taken as empty.
#[test]
fn a_seam_whose_ends_are_far_apart_is_refused() {
    for (name, surface, ids) in WALLS.into_iter().filter(|w| w.0 != "half") {
        let b = part(name, ids, 0.2);
        let o = &b.bodies[0].omitted;
        assert_eq!(o.len(), 1, "{name}: {o:?}");
        assert_eq!((o[0].entity, o[0].cause, o[0].because), (17, "geometry_skipped", surface), "{name}");
        assert!(b.bodies[0].incomplete());
    }
}
