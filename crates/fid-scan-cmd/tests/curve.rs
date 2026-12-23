//! Acceptance tests of SCAN.MESHOP.CUT.CURVE through the commands.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod synth;
use fid_geo_types::Mesh;
use fid_scan_cmd::{Element, Project};
use fid_uuid::Uuid;
use std::collections::BTreeMap;
use std::f64::consts::TAU;
use synth::*;

type V3 = [f64; 3];

/// A flat plate of 1 mm squares, 30 by 30, at z = 0 around the origin.
fn grid_plate() -> Mesh {
    let points: Vec<V3> =
        (0..31 * 31).map(|i| [0.001 * f64::from(i % 31) - 0.015, 0.001 * f64::from(i / 31) - 0.015, 0.]).collect();
    let mut t = Vec::new();
    for j in 0..30 {
        for i in 0..30 {
            let a = j * 31 + i;
            t.extend([[a, a + 1, a + 32], [a, a + 32, a + 31]]);
        }
    }
    Mesh::from_points(FRAME, &points, &t).unwrap()
}
/// `n` points of a circle of radius `r`, the first repeated.
fn circle(n: usize, r: f64) -> Vec<[f64; 2]> {
    let mut c: Vec<[f64; 2]> =
        (0..n).map(|i| (TAU * i as f64 / n as f64).sin_cos()).map(|(s, c)| [r * c, r * s]).collect();
    c.push(c[0]);
    c
}
fn polygon_area(c: &[[f64; 2]]) -> f64 {
    0.5 * c.windows(2).map(|w| w[0][0] * w[1][1] - w[1][0] * w[0][1]).sum::<f64>()
}
fn line(points: &[V3]) -> String {
    points.iter().flatten().map(|v| v.to_string()).collect::<Vec<_>>().join(",")
}
fn at(c: &[[f64; 2]], z: f64) -> Vec<V3> {
    c.iter().map(|p| [p[0], p[1], z]).collect()
}
fn start(m: Mesh) -> Project {
    let mut p = Project::default();
    p.elements.insert(id(1), mesh(m));
    p
}
fn shape(p: &Project, id: Uuid) -> Mesh {
    p.mesh(id).unwrap().mesh().clone()
}
fn open_edges(m: &Mesh) -> Vec<[u64; 2]> {
    let mut n = BTreeMap::new();
    for [a, b, c] in m.triangles() {
        for (a, b) in [(a, b), (b, c), (c, a)] {
            *n.entry([a.min(b), a.max(b)]).or_insert(0) += 1;
        }
    }
    assert!(n.values().all(|c| *c <= 2));
    n.into_iter().filter(|e| e.1 == 1).map(|e| e.0).collect()
}
/// Distance of `p` from the polyline.
fn off(c: &[[f64; 2]], p: V3) -> f64 {
    c.windows(2)
        .map(|w| {
            let d = [w[1][0] - w[0][0], w[1][1] - w[0][1]];
            let r = [p[0] - w[0][0], p[1] - w[0][1]];
            let s = ((r[0] * d[0] + r[1] * d[1]) / (d[0] * d[0] + d[1] * d[1])).clamp(0., 1.);
            (r[0] - s * d[0]).hypot(r[1] - s * d[1])
        })
        .fold(f64::INFINITY, f64::min)
}
fn cut(p: &mut Project, points: &[V3], direction: &str, side: &str) -> (Vec<Uuid>, usize) {
    let command = format!(
        "mesh cut-curve --mesh {} --polyline {} --direction {direction} --side {side} --json",
        id(1),
        line(points)
    );
    let (made, report) = cli(p, &command).unwrap();
    (made, num(field(&report, "layers")) as usize)
}

#[test]
fn a_circle_cuts_a_disc_out_of_a_plate() {
    let mut p = start(grid_plate());
    let c = circle(256, 0.01);
    let before = p.elements[&id(1)].digest();
    let (made, layers) = cut(&mut p, &at(&c, 0.02), "0,0,-1", "both");
    assert_eq!((made.len(), layers), (2, 1));
    assert_eq!(p.elements[&id(1)].digest(), before);
    let [disc, rest] = [shape(&p, made[0]), shape(&p, made[1])];
    let rim = open_edges(&disc);
    assert!(rim.len() >= 256);
    for v in rim.iter().flatten() {
        assert!(off(&c, disc.vertex(*v).unwrap()) <= 1e-12);
    }
    assert!((area(&disc) / polygon_area(&c) - 1.).abs() <= 1e-9);
    assert!(((area(&disc) + area(&rest)) / (0.03 * 0.03) - 1.).abs() <= 1e-9);
    // The rest has the edge of the plate and that of the hole, which is the rim of the disc.
    assert_eq!(open_edges(&rest).len(), 120 + rim.len());
    // Every corner of the curve is a vertex, at its place.
    for q in &c {
        let here = |p: V3| (p[0] - q[0]).hypot(p[1] - q[1]) < 1e-15 && p[2] == 0.;
        assert!((0..disc.vertex_count()).any(|v| here(disc.vertex(v).unwrap())));
    }
    let inside = cut(&mut p, &at(&c, 0.02), "0,0,-1", "inside").0;
    let outside = cut(&mut p, &at(&c, 0.02), "0,0,-1", "outside").0;
    assert_eq!(
        [inside[0], outside[0]].map(|k| p.elements[&k].digest()),
        [made[0], made[1]].map(|k| p.elements[&k].digest())
    );
    replays(&p, start(grid_plate()));
}

#[test]
fn a_curve_through_corners_and_along_edges_adds_nothing_needless() {
    // A square along the grid lines, and one turned by 45 degrees, whose sides run along the diagonals
    // of the squares or through their middles.
    let grid = |v: f64| (v * 1000.).round() * 0.001 - 0.015;
    let square =
        [[5., 5.], [20., 5.], [20., 20.], [5., 20.], [5., 5.]].map(|[x, y]| [grid(x / 1000.), grid(y / 1000.)]);
    let mut p = start(grid_plate());
    let made = cut(&mut p, &at(&square, 0.), "0,0,1", "inside").0;
    let m = shape(&p, made[0]);
    assert_eq!((m.triangle_count(), m.vertex_count()), (2 * 15 * 15, 16 * 16));
    let turned =
        [[15., 5.], [25., 15.], [15., 25.], [5., 15.], [15., 5.]].map(|[x, y]| [grid(x / 1000.), grid(y / 1000.)]);
    let made = cut(&mut p, &at(&turned, 0.), "0,0,1", "both").0;
    let [m, rest] = [shape(&p, made[0]), shape(&p, made[1])];
    assert!((area(&m) / 2e-4 - 1.).abs() < 1e-9 && ((area(&m) + area(&rest)) / 9e-4 - 1.).abs() < 1e-9);
    assert!(open_edges(&m).iter().flatten().all(|v| off(&turned, m.vertex(*v).unwrap()) <= 1e-12));
}

#[test]
fn every_layer_of_a_closed_part_is_cut() {
    let mut p = start(icosphere(0.05, 5));
    let c = circle(256, 0.01);
    let (made, layers) = cut(&mut p, &at(&c, 0.1), "0,0,-1", "both");
    assert_eq!(layers, 2);
    let [caps, band] = [shape(&p, made[0]), shape(&p, made[1])];
    let (rim, other) = (open_edges(&caps), open_edges(&band));
    assert_eq!(rim.len(), other.len());
    let up = |m: &Mesh| (0..m.vertex_count()).filter(|&v| m.vertex(v).unwrap()[2] > 0.).count() as u64;
    assert!(up(&caps) > 0 && up(&caps) < caps.vertex_count());
    assert!(rim.iter().flatten().all(|v| off(&c, caps.vertex(*v).unwrap()) <= 1e-12));
    assert!(((area(&caps) + area(&band)) / area(&icosphere(0.05, 5)) - 1.).abs() <= 1e-9);
    // The same along a slanted direction: the points move along it, so the cut stays.
    let slanted: Vec<V3> = at(&c, 0.);
    let (made, layers) = cut(&mut p, &slanted, "0.3,-0.2,0.9", "both");
    assert_eq!(layers, 2);
    let [a, b] = [shape(&p, made[0]), shape(&p, made[1])];
    assert_eq!(open_edges(&a).len(), open_edges(&b).len());
    assert!(((area(&a) + area(&b)) / area(&icosphere(0.05, 5)) - 1.).abs() <= 1e-9);
    for v in open_edges(&a).iter().flatten() {
        let q = a.vertex(*v).unwrap();
        // Back along the direction to z = 0.
        let s = q[2] / 0.9;
        assert!(off(&c, [q[0] - 0.3 * s, q[1] + 0.2 * s, 0.]) <= 1e-12);
    }
}

/// The walls of a box are lines seen along z; the curve cuts them too.
#[test]
fn walls_along_the_direction_are_cut_without_gaps() {
    let p: Vec<V3> =
        (0..8).map(|i| [0.02 * f64::from(i & 1), 0.02 * f64::from(i >> 1 & 1), 0.01 * f64::from(i >> 2 & 1)]).collect();
    let quads: [[u64; 4]; 6] = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
    let t: Vec<[u64; 3]> = quads.iter().flat_map(|q| [[q[0], q[1], q[2]], [q[0], q[2], q[3]]]).collect();
    let mut project = start(Mesh::from_points(FRAME, &p, &t).unwrap());
    let c = [[-0.01, 0.005], [0.01, 0.003], [0.03, 0.005], [0.03, 0.015], [-0.01, 0.015], [-0.01, 0.005]];
    let made = cut(&mut project, &at(&c, 0.), "0,0,1", "both").0;
    let [a, b] = [shape(&project, made[0]), shape(&project, made[1])];
    assert_eq!(open_edges(&a).len(), open_edges(&b).len());
    // Top and bottom between the lines, and two pieces of wall 11 mm wide and 10 mm high.
    let y = |x: f64| 0.005 - 0.1 * if x < 0.01 { x + 0.01 } else { 0.03 - x };
    let strip = 0.02 * (0.015 - 0.5 * (y(0.) + y(0.01)));
    let want = 2. * strip + 2. * 0.01 * (0.015 - y(0.));
    assert!((area(&a) / want - 1.).abs() < 1e-9, "{} {want}", area(&a));
    assert!(((area(&a) + area(&b)) / (2. * 0.0004 + 4. * 0.0002) - 1.).abs() < 1e-9);
}

#[test]
fn a_selection_is_cut_out_with_its_rim() {
    let mut p = start(grid_plate());
    // Ten by five squares away from the edge of the plate.
    let mask: Vec<bool> = (0..1800).map(|t| (5..15).contains(&(t / 2 % 30)) && (8..13).contains(&(t / 60))).collect();
    assert_eq!(mask.iter().filter(|c| **c).count(), 100);
    select(&mut p, 5, id(1), mask.clone());
    let fresh = p.clone();
    let command = format!("mesh cut-selection --mesh {} --selection {}", id(1), id(5));
    let (made, report) = cli(&mut p, &format!("{command} --keep")).unwrap();
    let whole = grid_plate();
    let corners = |m: &Mesh, t: u64| m.triangle(t).unwrap().map(|v| m.vertex(v).unwrap());
    let kept = shape(&p, made[0]);
    let want: Vec<[V3; 3]> = (0..1800).filter(|&t| mask[t as usize]).map(|t| corners(&whole, t)).collect();
    assert_eq!((0..kept.triangle_count()).map(|t| corners(&kept, t)).collect::<Vec<_>>(), want);
    let rims = list(field(&report, "loops")).to_vec();
    assert_eq!(rims.len(), 1);
    assert!((num(field(&rims[0], "perimeter")) - 0.03).abs() < 1e-12);
    assert_eq!(num(field(&rims[0], "vertices")), 30.);
    // The other part has the edge of the plate too, which is not new.
    let (made, report) = cli(&mut p, &format!("{command} --remove")).unwrap();
    assert_eq!(shape(&p, made[0]).triangle_count(), 1700);
    assert_eq!(list(field(&report, "loops")), rims);
    replays(&p, fresh);
}

#[test]
fn what_cannot_be_cut_is_refused() {
    let mut p = start(grid_plate());
    let mut open = at(&circle(16, 0.01), 0.);
    open.pop();
    let far: Vec<V3> = at(&circle(16, 0.01), 0.).iter().map(|q| [q[0] + 1., q[1], q[2]]).collect();
    let closed = at(&circle(16, 0.01), 0.);
    let mut fail = |points: &[V3], direction: &str, side: &str| {
        let head = format!("mesh cut-curve --mesh {} --polyline {}", id(1), line(points));
        cli(&mut p, &format!("{head} --direction {direction} --side {side}")).unwrap_err().code
    };
    assert_eq!(fail(&open, "0,0,1", "inside"), "scan.mesh.curve_not_closed");
    assert_eq!(fail(&closed, "0,0,0", "inside"), "scan.mesh.invalid_parameter");
    // Beside the plate, and seen from the side, where the curve is a line.
    assert_eq!(fail(&far, "0,0,1", "inside"), "scan.mesh.empty_result");
    assert_eq!(fail(&closed, "1,0,0", "inside"), "scan.mesh.empty_result");
    select(&mut p, 5, id(1), vec![true; 1800]);
    p.selections.get_mut(&id(5)).unwrap().digest = fid_types::Digest::TOMBSTONE;
    let line = format!("mesh cut-selection --mesh {} --selection {} --keep", id(1), id(5));
    assert_eq!(cli(&mut p, &line).unwrap_err().code, "scan.mesh.stale_selection");
    assert!(p.journal.is_empty());
    let Element::Mesh(_) = &p.elements[&id(1)] else { panic!() };
}
