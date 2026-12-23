//! `Project::outward`: which way is out of the material at the points of a comparison (SCAN.CMP.DEV). A picture of the
//! comparison needs it to show the scan from its front, and a cloud has no front of its own.
#![allow(clippy::unwrap_used, clippy::panic)]
mod synth;
use fid_geo_types::Mesh;
use fid_scan_cmd::{Element, Project};
use fid_scan_cmp::DeviationField;
use synth::*;

type P = [f64; 3];
const UP: Option<P> = Some([0., 0., 1.]);
const DOWN: Option<P> = Some([0., 0., -1.]);
/// Over the top of the plate, which is 2 mm thick there, and under its bottom.
const POINTS: [P; 3] = [[0.007, 0.015, 0.0021], [0.007, 0.012, -0.0002], [0.012, 0.015, 0.0019]];

/// The comparison of the element 1 with the element 2.
fn compared(p: &mut Project, command: &str, more: &str) -> DeviationField {
    let what = if command == "surface-cad" { "--nominal" } else { "--reference" };
    let line = format!(
        "compare {command} --actual {} {what} {} --method shortest --max-distance 3mm --max-angle 3 {more}",
        id(1),
        id(2)
    );
    let made = cli(p, &line).unwrap().0[0];
    let Element::Field { field, .. } = &p.elements[&made] else { panic!() };
    (**field).clone()
}
fn outward(p: &Project, field: &DeviationField, points: &[P]) -> Vec<Option<P>> {
    let all: Vec<(usize, P)> = points.iter().copied().enumerate().collect();
    let near = |v: f64| if (v - v.round()).abs() < 1e-9 { v.round() + 0. } else { v };
    p.outward(field, &all).into_iter().map(|normal| normal.map(|n| n.map(near))).collect()
}
fn project(actual: Element, nominal: Element) -> Project {
    let mut p = Project::default();
    p.elements.insert(id(1), actual);
    p.elements.insert(id(2), nominal);
    p
}

#[test]
fn every_kind_of_reference_says_which_way_is_out() {
    let plate = || step_plate(1, STEPS, |_, _| false).0;
    let body = Element::Cad { body: Box::new(step_plate_body()), frame: FRAME };
    // Two layers of points with their normals.
    let grid = |z: f64| (0..600).map(move |i| [f64::from(i % 20) * 1e-3, f64::from(i / 20) * 1e-3, z]);
    let layers: Vec<P> = grid(0.002).chain(grid(0.)).collect();
    let normals: Vec<P> = layers.iter().map(|q| [0., 0., if q[2] > 0. { 1. } else { -1. }]).collect();
    for (command, reference) in [
        ("surface-cad", mesh(plate())),
        ("surface-cad", body),
        ("surface-actual", mesh(plate())),
        ("surface-actual", oriented(&layers, &normals)),
    ] {
        let what = format!("{command} {:?}", reference.digest());
        let mut p = project(cloud(&POINTS), reference);
        let field = compared(&mut p, command, "");
        assert_eq!(outward(&p, &field, &POINTS), [UP, DOWN, UP], "{what}");
        // Nothing is known without the reference, and nothing of a point that is not where it was compared.
        assert_eq!(outward(&p, &field, &[[0.007, 0.015, 0.0025]]), [None], "{what}");
        p.elements.remove(&id(2));
        assert_eq!(outward(&p, &field, &POINTS), [], "{what}");
    }
}

/// The way out does not depend on how the triangles of the scan go round.
#[test]
fn a_scan_with_the_wrong_side_out_changes_nothing() {
    for turn in [[0, 1, 2], [0, 2, 1]] {
        let scan = Mesh::from_points(FRAME, &POINTS, &[turn]).unwrap();
        let mut p = project(mesh(scan), mesh(step_plate(1, STEPS, |_, _| false).0));
        let field = compared(&mut p, "surface-cad", "");
        assert_eq!(outward(&p, &field, &POINTS), [UP, DOWN, UP], "{turn:?}");
    }
}

/// Only the top was compared. The point nearer to the bottom gets no direction from there.
#[test]
fn a_part_that_was_not_compared_gives_no_direction() {
    let (plate, top) = step_plate(1, STEPS, |_, _| false);
    let mask = plate.triangles().map(|t| t.iter().all(|i| (*i as usize) < top)).collect();
    let points = [POINTS[0], [0.007, 0.012, 0.0005]];
    let mut p = project(cloud(&points), mesh(plate));
    let only = select(&mut p, 5, id(2), mask);
    let field = compared(&mut p, "surface-cad", &format!("--nominal-selection {only}"));
    assert!((field.values()[1] + 0.0015).abs() < 1e-9, "{:?}", field.values());
    assert_eq!(outward(&p, &field, &points), [UP, None]);
}
