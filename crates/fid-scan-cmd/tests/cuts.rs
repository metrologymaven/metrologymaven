//! Acceptance tests of SCAN.MESHOP.CUT.PLANE and SCAN.MESHOP.CUT.MERGE through the commands.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod synth;
use fid_geo_types::{FrameRef, Mesh};
use fid_scan_cmd::{Element, Project};
use fid_uuid::Uuid;
use std::collections::BTreeMap;
use synth::*;

fn start() -> Project {
    let mut p = Project::default();
    p.elements.insert(id(1), mesh(icosphere(0.05, 5)));
    p
}
fn shape(p: &Project, id: Uuid) -> Mesh {
    p.mesh(id).unwrap().mesh().clone()
}
/// Vertices of the edges with one triangle.
fn rim(m: &Mesh) -> Vec<u64> {
    let mut edges = BTreeMap::new();
    for [a, b, c] in m.triangles() {
        for (a, b) in [(a, b), (b, c), (c, a)] {
            *edges.entry((a.min(b), a.max(b))).or_insert(0) += 1;
        }
    }
    let mut v: Vec<u64> = edges.iter().filter(|e| *e.1 == 1).flat_map(|(e, _)| [e.0, e.1]).collect();
    v.sort_unstable();
    v.dedup();
    v
}
const CUT: &str = "--point 0,0,0.007 --normal 0,0,1";

#[test]
fn a_sphere_is_cut_in_two_and_merged_again() {
    let mut p = start();
    let before = p.elements[&id(1)].digest();
    let line = format!("mesh cut-plane --mesh {} {CUT} --side both --json", id(1));
    let (parts, _) = cli(&mut p, &line).unwrap();
    let whole = shape(&p, id(1));
    let [up, down] = [shape(&p, parts[0]), shape(&p, parts[1])];
    let mut rims = 0;
    for (m, sign) in [(&up, 1.), (&down, -1.)] {
        let edge = rim(m);
        assert!(edge.len() > 100);
        rims = edge.len();
        for v in edge {
            assert!((m.vertex(v).unwrap()[2] - 0.007).abs() <= 1e-12);
        }
        for i in 0..m.vertex_count() {
            assert!(sign * (m.vertex(i).unwrap()[2] - 0.007) >= -1e-12);
        }
    }
    assert!(((area(&up) + area(&down)) / area(&whole) - 1.).abs() <= 1e-9);
    assert_eq!(p.elements[&id(1)].digest(), before);

    // MERGE AC-1, AC-2 and AC-4.
    let line = format!("mesh merge-meshes --meshes {} {} --weld 1e-9m --json", parts[0], parts[1]);
    let (made, report) = cli(&mut p, &line).unwrap();
    let welded = num(field(&report, "welded_vertices"));
    assert_eq!(welded, rims as f64);
    assert_eq!(num(field(&report, "degenerate_triangles")), 0.);
    let Element::DerivedMesh(m) = &p.elements[&made[0]] else { panic!() };
    assert_eq!((m.quality_after().boundary_edges, m.quality_after().boundary_loops), (0, 0));
    assert_eq!(m.mesh().vertex_count(), up.vertex_count() + down.vertex_count() - rims as u64);
    let first = m.output_digest();
    let line = format!("mesh merge-meshes --meshes {} {}", parts[0], parts[1]);
    let (loose, report) = cli(&mut p, &line).unwrap();
    let Element::DerivedMesh(m) = &p.elements[&loose[0]] else { panic!() };
    assert_eq!(m.quality_after().boundary_loops, 2);
    assert_eq!(rim(m.mesh()).len(), 2 * rims);
    assert_eq!(num(field(&report, "welded_vertices")), 0.);
    let line = format!("mesh merge-meshes --meshes {} {} --weld 1e-9m", parts[1], parts[0]);
    let (turned, report) = cli(&mut p, &line).unwrap();
    assert_eq!(num(field(&report, "welded_vertices")), welded);
    assert_ne!(p.elements[&turned[0]].digest(), first);
    replays(&p, start());
}

#[test]
fn a_plane_through_vertices_splits_nothing() {
    // The grid's third row of vertices lies on y = 0.003.
    let (m, _) = step_plate(1, [0.002; 3], |_, _| false);
    let grid: Vec<[f64; 3]> = (0..121).map(|k| [f64::from(k % 11) * 0.001, f64::from(k / 11) * 0.001, 0.]).collect();
    let mut t = Vec::new();
    for k in (0..110u64).filter(|k| k % 11 != 10) {
        t.extend([[k, k + 1, k + 12], [k, k + 12, k + 11]]);
    }
    let grid = Mesh::from_points(FRAME, &grid, &t).unwrap();
    let mut p = Project::default();
    p.elements.insert(id(1), mesh(grid.clone()));
    p.elements.insert(id(2), mesh(m));
    let line = format!("mesh cut-plane --mesh {} --point 0,0.003,0 --normal 0,1,0 --side both", id(1));
    let (parts, _) = cli(&mut p, &line).unwrap();
    let (up, down) = (shape(&p, parts[0]), shape(&p, parts[1]));
    assert_eq!(up.triangle_count() + down.triangle_count(), grid.triangle_count());
    assert_eq!(up.vertex_count() + down.vertex_count(), grid.vertex_count() + 11);
    let line = |m: &Mesh| (0..m.vertex_count()).filter(|&i| m.vertex(i).unwrap()[1] == 0.003).count();
    assert_eq!((line(&up), line(&down)), (11, 11));
    // A face lying in the plane goes to the positive part.
    let line = format!("mesh cut-plane --mesh {} --point 0,0,0.002 --normal 0,0,1 --side positive", id(2));
    let top = cli(&mut p, &line).unwrap().0[0];
    assert!((area(&shape(&p, top)) - 3. * WIDTH * DEPTH).abs() < 1e-15);
}

#[test]
fn a_box_clip_is_six_half_space_clips() {
    let mut p = start();
    // 40 degrees about z, then moved.
    let (s, c) = 40f64.to_radians().sin_cos();
    let t = [0.004, -0.003, 0.01];
    let half = [0.03, 0.02, 0.035];
    let numbers = |v: &[f64]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(",");
    let transform = numbers(&[c, -s, 0., s, c, 0., 0., 0., 1.]);
    let line = format!(
        "mesh clip-box --mesh {} --rotation {transform} --translation {} --half-extents {}",
        id(1),
        numbers(&t),
        numbers(&half)
    );
    let clipped = cli(&mut p, &line).unwrap().0[0];
    let mut last = id(1);
    for (k, column) in [[c, s, 0.], [-s, c, 0.], [0., 0., 1.]].iter().enumerate() {
        for sign in [-1., 1.] {
            let point: [f64; 3] = std::array::from_fn(|i| t[i] + sign * half[k] * column[i]);
            let normal = column.map(|x| sign * x);
            let line =
                format!("mesh clip-halfspace --mesh {last} --point {} --normal {}", numbers(&point), numbers(&normal));
            last = cli(&mut p, &line).unwrap().0[0];
        }
    }
    assert_eq!(p.elements[&clipped].digest(), p.elements[&last].digest());
    let m = shape(&p, clipped);
    assert!(m.triangle_count() > 1000);
    for i in 0..m.vertex_count() {
        let v = m.vertex(i).unwrap();
        let d = [v[0] - t[0], v[1] - t[1], v[2] - t[2]];
        let q = [c * d[0] + s * d[1], c * d[1] - s * d[0], d[2]];
        assert!((0..3).all(|k| q[k].abs() <= half[k] + 1e-12));
    }
    let line = format!("mesh clip-box --mesh {} --min -0.1,-0.1,0 --max 0.1,0.1,0.1", id(1));
    let dome = cli(&mut p, &line).unwrap().0[0];
    assert!((area(&shape(&p, dome)) / area(&shape(&p, id(1))) - 0.5).abs() < 1e-3);
    for bad in ["--min 0,0,0 --max 0,1,1", "--min 0,0,0", "--min 0,0,0 --max 1,1,1 --half-extents 1,1,1"] {
        let e = cli(&mut p, &format!("mesh clip-box --mesh {} {bad}", id(1))).unwrap_err();
        assert_eq!(e.code, "scan.mesh.invalid_parameter", "{bad}");
    }
}

#[test]
fn pieces_of_a_synthesized_triangle_stay_synthesized() {
    let open = |x: f64, y: f64| (0.0275..0.0315).contains(&x) && (0.0125..0.0165).contains(&y);
    let mut p = Project::default();
    p.elements.insert(id(1), mesh(step_plate(59, [0.003; 3], open).0));
    let filled = cli(&mut p, &format!("mesh fill-holes --mesh {} --max-perimeter 0.03", id(1))).unwrap().0[0];
    let line = format!("mesh cut-plane --mesh {filled} --point 0.0301,0.015,0 --normal 1,0.3,0 --side both");
    let parts = cli(&mut p, &line).unwrap().0;
    for part in parts {
        let view = p.mesh(part).unwrap();
        let m = view.mesh();
        let mut patch = 0.;
        for (i, t) in m.triangles().enumerate() {
            let c: [f64; 3] = std::array::from_fn(|k| t.iter().map(|&v| m.vertex(v).unwrap()[k]).sum::<f64>() / 3.);
            let inside = c[2] == 0. && c[0] > 0.028 && c[0] < 0.032 && c[1] > 0.013 && c[1] < 0.017;
            assert_eq!(view.synthesized(i as u64), Some(inside), "{c:?}");
            patch += if inside { 1. } else { 0. };
        }
        assert!(patch > 0.);
    }
}

#[test]
fn refusals_leave_no_trace() {
    let mut p = start();
    let other = FrameRef::from_bytes([2; 16]);
    let far = Mesh::from_points(other, &[[0.; 3], [1., 0., 0.], [0., 1., 0.]], &[[0, 1, 2]]).unwrap();
    p.elements.insert(id(2), mesh(far));
    for (line, code) in [
        (
            format!("mesh cut-plane --mesh {} --point 0,0,1 --normal 0,0,1 --side positive", id(1)),
            "scan.mesh.empty_result",
        ),
        (format!("mesh cut-plane --mesh {} --point 0,0,1 --normal 0,0,1 --side both", id(1)), "scan.mesh.empty_result"),
        (
            format!("mesh cut-plane --mesh {} --point 0,0,1 --normal 0,0,0 --side both", id(1)),
            "scan.mesh.invalid_parameter",
        ),
        (format!("mesh merge-meshes --meshes {} {}", id(1), id(2)), "geo.frame.mismatch"),
        (format!("mesh merge-meshes --meshes {}", id(1)), "scan.mesh.invalid_parameter"),
        (format!("mesh merge-meshes --meshes {} {}", id(1), id(1)), "scan.mesh.invalid_parameter"),
    ] {
        assert_eq!(cli(&mut p, &line).unwrap_err().code, code, "{line}");
    }
    assert!(p.journal.is_empty());
    assert_eq!(p.elements.len(), 2);
}

/// SCAN.MESHOP.REPAIR.DETECT: a read, so nothing is written.
#[test]
fn a_defect_check_reports_and_journals_nothing() {
    let mut p = start();
    let clean = |v: &fid_canon::CValue, kind: &str| num(field(field(v, kind), "count"));
    let flags = ["--mesh", &id(1).to_string(), "--json"].map(String::from);
    let run = |p: &mut Project, flags: &[String]| {
        p.invoke_cli("mesh", "check-defects", &flags.iter().map(String::as_str).collect::<Vec<_>>())
    };
    let report = run(&mut p, &flags).unwrap();
    for kind in ["self_intersections", "nonmanifold_edges", "degenerates", "winding_inconsistencies"] {
        assert_eq!(clean(&report, kind), 0.);
    }
    // Two spheres through each other.
    let sphere = shape(&p, id(1));
    let mut points: Vec<[f64; 3]> = (0..sphere.vertex_count()).map(|i| sphere.vertex(i).unwrap()).collect();
    let n = points.len() as u64;
    points.extend(points.clone().iter().map(|q| [q[0] + 0.03, q[1], q[2]]));
    let mut t: Vec<[u64; 3]> = sphere.triangles().collect();
    t.extend(t.clone().iter().map(|t| t.map(|v| v + n)));
    p.elements.insert(id(2), mesh(Mesh::from_points(FRAME, &points, &t).unwrap()));
    let flags = ["--mesh", &id(2).to_string(), "--max-locations", "3"].map(String::from);
    let report = run(&mut p, &flags).unwrap();
    let found = field(&report, "self_intersections");
    assert!(num(field(found, "count")) > 100.);
    assert_eq!(list(field(found, "locations")).len(), 3);
    for l in list(field(found, "locations")) {
        // The spheres meet in the plane x = 0.015.
        assert!((num(&list(field(l, "point"))[0]) - 0.015).abs() < 0.003);
    }
    assert!(p.journal.is_empty());
}

#[test]
fn a_weld_tolerance_as_large_as_the_part_is_refused() {
    let mut p = start();
    // Two open tubes with 3000 vertices on their rims.
    for k in [2, 3] {
        p.elements.insert(id(k), mesh(tube(1500, 1, 0.01, 1, [1.; 3], |_| Some(0.02 + 1e-4 * k as f64))));
    }
    let line = |w: &str| format!("mesh merge-meshes --meshes {} {} --weld {w}", id(2), id(3));
    assert_eq!(cli(&mut p, &line("1m")).unwrap_err().code, "scan.mesh.weld_too_large");
    assert!(cli(&mut p, &line("0.01mm")).is_ok());
}
