//! Acceptance tests of SCAN.MESHOP.REPAIR.FIXSELF and RCMD and of SCAN.MESHOP.HOLES.CLOSE.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod synth;
use fid_canon::CValue as V;
use fid_geo_types::Mesh;
use fid_scan_cmd::{Element, Project};
use fid_scan_mesh::defects::{detect_defects, DefectOptions};
use fid_scan_mesh::MeshOpOutput;
use fid_uuid::Uuid;
use std::collections::BTreeSet;
use synth::*;

fn with(points: &[[f64; 3]], triangles: &[[u64; 3]]) -> Project {
    let mut p = Project::default();
    p.elements.insert(id(1), mesh(Mesh::from_points(FRAME, points, triangles).unwrap()));
    p
}
fn output(p: &Project, id: Uuid) -> &MeshOpOutput {
    let Element::DerivedMesh(m) = &p.elements[&id] else { panic!() };
    m
}
fn count(report: &V, side: &str, kind: &str) -> f64 {
    num(field(field(field(report, side), kind), "count"))
}
const KINDS: [&str; 6] = [
    "self_intersections",
    "nonmanifold_edges",
    "nonmanifold_vertices",
    "duplicates",
    "degenerates",
    "winding_inconsistencies",
];

/// A sheet of `n` x `n` unit cells whose height and position `place` gives.
fn sheet(n: u64, place: impl Fn(u64, u64) -> [f64; 3]) -> (Vec<[f64; 3]>, Vec<[u64; 3]>) {
    let points = (0..=n).flat_map(|j| (0..=n).map(move |i| (i, j))).map(|(i, j)| place(i, j)).collect();
    let mut t = Vec::new();
    for j in 0..n {
        for i in 0..n {
            let a = j * (n + 1) + i;
            t.extend([[a, a + 1, a + n + 2], [a, a + n + 2, a + n + 1]]);
        }
    }
    (points, t)
}
/// Two vertices of a sheet pulled sideways through their neighbours: a folded flap. A count in
/// rational arithmetic outside this code base gives 12 intersecting pairs.
fn self_fold() -> (Vec<[f64; 3]>, Vec<[u64; 3]>) {
    sheet(12, |i, j| {
        let z = 0.02 * ((i * 7 + j * 3) % 5) as f64;
        if (i, j) == (6, 6) {
            [8.58, 5.21, -0.22]
        } else if (i, j) == (6, 7) {
            [8.43, 6.29, 0.17]
        } else {
            [i as f64, j as f64, z]
        }
    })
}

#[test]
fn a_folded_flap_is_cut_out_and_closed() {
    let (points, t) = self_fold();
    let start = || with(&points, &t);
    let mut p = start();
    let before = p.elements[&id(1)].digest();
    let line = format!("mesh repair --mesh {} --no-fix-topology --json", id(1));
    let (made, report) = cli(&mut p, &line).unwrap();
    assert_eq!(count(&report, "before", "self_intersections"), 12.);
    for kind in KINDS {
        assert_eq!(count(&report, "after", kind), 0., "{kind}");
    }
    let out = output(&p, made[0]);
    assert_eq!(out.quality_before()[0].boundary_loops, 1);
    assert_eq!(out.quality_after().boundary_loops, 1);
    assert_eq!(out.quality_after().boundary_edges, 48);
    // Every input triangle still there is measured, and only the new ones are synthesized.
    let input: BTreeSet<[[u64; 3]; 3]> = t.iter().map(|t| t.map(|v| points[v as usize].map(f64::to_bits))).collect();
    // A fill may give a removed triangle back; it is still not a measured one.
    for (i, t) in out.mesh().triangles().enumerate() {
        let known = input.contains(&t.map(|v| out.mesh().vertex(v).unwrap().map(f64::to_bits)));
        assert!(known || out.synthesized().get(i as u64) == Some(true));
    }
    let rounds = list(field(&report, "rounds"));
    assert_eq!(rounds.len(), 1);
    let [rings, removed, created] = ["rings", "removed", "created"].map(|k| num(field(&rounds[0], k)));
    assert!(rings == 1. && created > 0. && removed > 12.);
    assert_eq!(out.synthesized().count() as f64, created);
    assert_eq!(out.mesh().triangle_count() as f64, t.len() as f64 - removed + created);
    assert_eq!(p.elements[&id(1)].digest(), before);
    replays(&p, start());
}

/// Two coarse tetrahedra through each other: cutting out the crossing would leave nothing.
fn self_knot() -> (Vec<[f64; 3]>, Vec<[u64; 3]>) {
    let one = [[1., 1., 1.], [1., -1., -1.], [-1., 1., -1.], [-1., -1., 1.]];
    let points = one.iter().copied().chain(one.iter().map(|p| p.map(|v| 0. - v))).collect();
    let t = [[0, 1, 2], [0, 3, 1], [0, 2, 3], [1, 3, 2]];
    (points, t.into_iter().chain(t.map(|[a, b, c]| [a + 4, c + 4, b + 4])).collect())
}

#[test]
fn a_knot_is_refused_unless_a_partial_result_is_allowed() {
    let (points, t) = self_knot();
    let mut p = with(&points, &t);
    let line = format!("mesh repair --mesh {}", id(1));
    assert_eq!(cli(&mut p, &line).unwrap_err().code, "scan.mesh.unresolved_intersections");
    assert!(p.journal.is_empty() && p.elements.len() == 1);
    let (_, report) = cli(&mut p, &format!("{line} --allow-partial")).unwrap();
    let before = count(&report, "before", "self_intersections");
    assert!(before > 0.);
    assert_eq!(count(&report, "after", "self_intersections"), before);
    let after = field(field(field(&report, "after"), "self_intersections"), "locations");
    assert_eq!(list(after).len() as f64, before);
    assert_eq!(list(field(&report, "rounds")).len(), 5);
}

/// The sheet with the flap, a fin, a bow tie, a duplicate, a degenerate and a flipped triangle.
#[test]
fn a_repair_removes_every_kind_of_defect() {
    let (mut points, mut t) = self_fold();
    let n = 13;
    t[0].swap(1, 2); // flipped, in the corner cell
    let mut add = |p: [f64; 3]| {
        points.push(p);
        points.len() as u64 - 1
    };
    let fin = add([1.5, 11., 1.]);
    let (a, b) = (add([-1., 13., 0.]), add([-1., 14., 0.]));
    t.push([11 * n + 1, 11 * n + 2, fin]); // a third triangle at a sheet edge
    t.push([12 * n, b, a]); // meets the sheet in its corner only
    t.push(t[80]); // an inner triangle again
    t.push([5, 6, 6]);
    let start = || with(&points, &t);
    let mut p = start();
    let before = p.elements[&id(1)].digest();
    let (made, report) = cli(&mut p, &format!("mesh repair --mesh {} --json", id(1))).unwrap();
    let planted = [12., 1., 1., 1., 1.];
    for (kind, want) in KINDS.iter().zip(planted) {
        // The duplicate adds a third triangle to the edges of its original.
        let extra = if *kind == "nonmanifold_edges" { 3. } else { 0. };
        assert_eq!(count(&report, "before", kind), want + extra, "{kind}");
    }
    assert!(count(&report, "before", "winding_inconsistencies") >= 1.);
    for kind in KINDS {
        assert_eq!(count(&report, "after", kind), 0., "{kind}");
    }
    assert!(detect_defects(output(&p, made[0]).mesh(), &DefectOptions::default()).unwrap().is_clean());
    let fixed = field(&report, "topology");
    for (kind, want) in
        [("duplicates_removed", 1.), ("degenerates_removed", 1.), ("fins_removed", 1.), ("vertices_split", 1.)]
    {
        assert_eq!(num(field(fixed, kind)), want, "{kind}");
    }
    assert_eq!(p.elements[&id(1)].digest(), before);
    replays(&p, start());
}

// ------------------------------------------------------------------ close

/// The cube of the given cells per side without the cells `open` names, on the unit grid.
fn grid_box(n: i64, open: impl Fn(usize, i64, i64, i64) -> bool) -> (Vec<[f64; 3]>, Vec<[u64; 3]>) {
    let mut points: Vec<[f64; 3]> = Vec::new();
    let mut known = std::collections::BTreeMap::new();
    let mut t = Vec::new();
    for axis in 0..3 {
        for side in [0, n] {
            let mut at = |i: i64, j: i64| {
                let mut k = [0; 3];
                k[axis] = side;
                k[(axis + 1) % 3] = i;
                k[(axis + 2) % 3] = j;
                *known.entry(k).or_insert_with(|| {
                    points.push(k.map(|v| v as f64));
                    points.len() as u64 - 1
                })
            };
            for i in 0..n {
                for j in 0..n {
                    if open(axis, side, i, j) {
                        continue;
                    }
                    let c = [at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)];
                    if side == n {
                        t.extend([[c[0], c[1], c[2]], [c[0], c[2], c[3]]]);
                    } else {
                        t.extend([[c[0], c[2], c[1]], [c[0], c[3], c[2]]]);
                    }
                }
            }
        }
    }
    (points, t)
}

#[test]
fn a_box_with_three_holes_is_closed() {
    let mid = |v: i64| (2..4).contains(&v);
    let (points, t) = grid_box(6, |axis, side, i, j| match (axis, side) {
        (2, 6) => mid(i) && mid(j),
        (0, 0) => i == 1 && (1..4).contains(&j),
        (1, 6) => i == 4 && j == 4,
        _ => false,
    });
    let start = || with(&points, &t);
    let mut p = start();
    for shape in ["flat", "curvature"] {
        let (made, report) = cli(&mut p, &format!("mesh close --mesh {} --shape {shape} --json", id(1))).unwrap();
        let rows = list(field(&report, "holes"));
        assert_eq!(rows.len(), 3);
        let out = output(&p, made[0]);
        let q = out.quality_after();
        assert_eq!((q.boundary_edges, q.nonmanifold_edges, q.nonmanifold_vertices), (0, 0, 0));
        let new = out.mesh().triangle_count() - t.len() as u64;
        assert_eq!(out.synthesized().count(), new);
        assert!((0..t.len() as u64).all(|i| out.synthesized().get(i) == Some(false)));
        if shape == "flat" {
            assert!((area(out.mesh()) - 6. * 36.).abs() < 1e-12);
            let areas: Vec<f64> = rows.iter().map(|r| num(field(r, "area_m2"))).collect();
            assert!((areas.iter().sum::<f64>() - 8.).abs() < 1e-12);
        }
    }
    replays(&p, start());
}

#[test]
fn a_fill_through_a_flap_is_refused_with_its_loop() {
    // A closed box without one side of its top, and a separate closed wedge standing in the opening.
    let (mut points, mut t) =
        grid_box(6, |axis, side, i, j| (axis, side) == (2, 6) && (2..4).contains(&i) && (2..4).contains(&j));
    let first = points.len() as u64;
    points.extend([[2.8, 2.7, 5.], [3.3, 2.8, 5.1], [2.9, 3.2, 5.2], [3., 3., 7.]]);
    t.extend([[0, 2, 1], [0, 1, 3], [1, 2, 3], [2, 0, 3]].map(|t| t.map(|v| v + first)));
    let mut p = with(&points, &t);
    let err = cli(&mut p, &format!("mesh close --mesh {}", id(1))).unwrap_err();
    assert_eq!(err.code, "scan.mesh.close_obstructed");
    // The loop is named by its lowest vertex.
    let rim = |q: &[f64; 3]| q[2] == 6. && (2. ..=4.).contains(&q[0]) && (2. ..=4.).contains(&q[1]);
    let lowest = points.iter().position(rim).unwrap();
    assert!(err.detail.starts_with(&format!("self_intersecting_fill: loop {lowest}, ")), "{}", err.detail);
    assert!(p.journal.is_empty());
}

#[test]
fn a_mobius_band_cannot_be_closed() {
    let n = 12u64;
    let mut points = Vec::new();
    for i in 0..n {
        let a = std::f64::consts::TAU * i as f64 / n as f64;
        for s in [-0.3, 0.3] {
            let r = 1. + s * (a / 2.).cos();
            points.push([r * a.cos(), r * a.sin(), s * (a / 2.).sin()]);
        }
    }
    let t: Vec<[u64; 3]> = (0..n)
        .flat_map(|i| {
            let (a, b) = (2 * i, 2 * i + 1);
            let (c, d) = if i + 1 < n { (a + 2, b + 2) } else { (1, 0) };
            [[a, b, c], [b, d, c]]
        })
        .collect();
    let mut p = with(&points, &t);
    let err = cli(&mut p, &format!("mesh close --mesh {}", id(1))).unwrap_err();
    assert_eq!(err.code, "scan.mesh.close_obstructed");
    assert!(err.detail.starts_with("non_orientable: at "), "{}", err.detail);
    assert!(p.journal.is_empty());
}

/// A ball of 5 mm with a void of 2 mm, both wound away from the material.
fn hollow() -> Mesh {
    let (outer, inner) = (icosphere(0.005, 3), icosphere(0.002, 3));
    let mut points: Vec<[f64; 3]> = (0..outer.vertex_count()).map(|i| outer.vertex(i).unwrap()).collect();
    let first = points.len() as u64;
    points.extend((0..inner.vertex_count()).map(|i| inner.vertex(i).unwrap()));
    let mut triangles: Vec<[u64; 3]> = outer.triangles().collect();
    triangles.extend(inner.triangles().map(|[a, b, c]| [first + a, first + c, first + b]));
    Mesh::from_points(FRAME, &points, &triangles).unwrap()
}

/// Repairing and closing keep a sound void as it is, and mend one with flipped triangles.
#[test]
fn a_void_is_not_turned_inside_out() {
    let sound = hollow();
    for command in ["repair", "close"] {
        for flipped in [false, true] {
            let mut t: Vec<[u64; 3]> = sound.triangles().collect();
            if flipped {
                t.iter_mut().step_by(10).for_each(|t| t.swap(1, 2));
            }
            let points: Vec<[f64; 3]> = (0..sound.vertex_count()).map(|i| sound.vertex(i).unwrap()).collect();
            let mut p = with(&points, &t);
            let (made, report) = cli(&mut p, &format!("mesh {command} --mesh {}", id(1))).unwrap();
            let topology = field(&report, "topology");
            assert_eq!(num(field(topology, "flipped")), if flipped { t.len().div_ceil(10) as f64 } else { 0. });
            assert_eq!(num(field(topology, "inward")), 1.);
            // Up to where a turned triangle starts, the winding is that of the sound ball.
            let around = |[a, b, c]: [u64; 3]| {
                if a < b && a < c {
                    [a, b, c]
                } else if b < c {
                    [b, c, a]
                } else {
                    [c, a, b]
                }
            };
            let mesh = p.mesh(made[0]).unwrap().mesh().clone();
            assert!(mesh.triangles().map(around).eq(sound.triangles().map(around)), "{command} {flipped}");
            // The wall is 3 mm thick, seen from both surfaces.
            let line = format!("compare thickness-wall --source {} --max-thickness 5mm", made[0]);
            let report = cli(&mut p, &line).unwrap().1;
            assert_eq!(num(field(&report, "valid")), sound.vertex_count() as f64);
            assert!(num(field(&report, "min")) > 0.0029 && num(field(&report, "max")) < 0.0031, "{report:?}");
        }
    }
}

/// Every command that can take long stops when asked, at once and after a while, and makes nothing.
#[test]
fn long_mesh_commands_stop_when_asked() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let ball = icosphere(0.01, 5);
    // A sheet with bumps, which fix its place.
    let (mut points, mut normals) = (Vec::new(), Vec::new());
    for k in 0..60 * 60 {
        let (x, y) = (f64::from(k % 60) * 5e-4, f64::from(k / 60) * 5e-4);
        let (u, v) = (x / 0.004, y / 0.003);
        points.push([x, y, 0.001 * u.sin() * v.cos()]);
        let n = [-0.25 * u.cos() * v.cos(), u.sin() * v.sin() / 3., 1.];
        let l = (n[0] * n[0] + n[1] * n[1] + 1.).sqrt();
        normals.push(n.map(|x| x / l));
    }
    let mut p = Project::default();
    for k in [1, 2] {
        p.elements.insert(id(k), mesh(ball.clone()));
        // The second scan is a tenth of a millimetre off.
        let lifted: Vec<[f64; 3]> = points.iter().map(|q| [q[0], q[1], q[2] + 1e-4 * (k - 1) as f64]).collect();
        p.elements.insert(id(k + 2), oriented(&lifted, &normals));
    }
    let (m, n, a, b) = (id(1), id(2), id(3), id(4));
    let registered =
        cli(&mut p, &format!("cloud register-pair --moving {a} --fixed {b} --accept-not-converged")).unwrap().0;
    let [r, f] = [registered[0], registered[1]];
    let lines = [
        format!("mesh thin --mesh {m} --target 100"),
        format!("mesh refine --mesh {m} --max-edge 0.2mm"),
        format!("mesh repair --mesh {m}"),
        format!("mesh close --mesh {m}"),
        format!("mesh smooth --mesh {m} --max-displacement 1mm"),
        format!("mesh cut-plane --mesh {m} --point 0,0,0 --normal 0,0,1 --side both"),
        format!("mesh merge-meshes --meshes {m} {n}"),
        format!("cloud register-pair --moving {a} --fixed {b}"),
        format!("mesh polygonize-scans --scans {r} {f} --resolution 1mm --max-gap 2mm --overlap-distance 1mm --rule local_noise"),
    ];
    for line in lines {
        for after in [0, 2] {
            let mut q = p.clone();
            let asked = std::sync::Arc::new(AtomicUsize::new(0));
            let count = asked.clone();
            q.cancel = fid_scan_cmd::Cancel::when(move || count.fetch_add(1, Ordering::Relaxed) >= after);
            let e = cli(&mut q, &line).unwrap_err();
            assert!(e.code.ends_with(".cancelled"), "{line}: {e:?}");
            assert!(q.elements.len() == p.elements.len() && q.journal.len() == p.journal.len());
        }
    }
}
