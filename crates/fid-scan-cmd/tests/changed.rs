//! Every step that changes the shape is in the record of the mesh and in the report of a later
//! comparison (SCAN.MESHOP.PROV AC-6, SCAN.CMP.CPT REQ-008).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod synth;
use fid_canon::CValue as V;
use fid_geo_types::Mesh;
use fid_scan_cmd::{Element, Probe, Project};
use fid_scan_mesh::ShapeChange;
use synth::*;

/// A 20 mm plate of 0.5 mm cells with one vertex 0.3 mm high, without the cells in `hole`, and, if
/// asked for, a loose triangle.
fn plate(hole: impl Fn(u64, u64) -> bool, loose: bool) -> Mesh {
    let n = 40u64;
    let at = |i: u64| i as f64 * 0.0005;
    let mut points: Vec<[f64; 3]> = (0..(n + 1) * (n + 1))
        .map(|k| [at(k % (n + 1)), at(k / (n + 1)), if k == 20 * (n + 1) + 20 { 0.0003 } else { 0. }])
        .collect();
    let mut triangles = Vec::new();
    for (i, j) in (0..n * n).map(|k| (k % n, k / n)).filter(|(i, j)| !hole(*i, *j)) {
        let a = j * (n + 1) + i;
        triangles.extend([[a, a + 1, a + n + 2], [a, a + n + 2, a + n + 1]]);
    }
    if loose {
        let first = points.len() as u64;
        points.extend([[0., 0., 0.005], [0.001, 0., 0.005], [0., 0.001, 0.005]]);
        triangles.push([first, first + 1, first + 2]);
    }
    Mesh::from_points(FRAME, &points, &triangles).unwrap()
}
fn change(p: &Project, id: fid_uuid::Uuid) -> ShapeChange {
    let Element::DerivedMesh(m) = &p.elements[&id] else { panic!() };
    // The record says the same.
    let record = fid_canon::parse(m.record_json()).unwrap();
    let c = *m.change();
    let said = |k: &str| string(field(field(&record, "change"), k)).parse::<f64>().unwrap();
    assert_eq!(said("max_displacement"), c.max_displacement);
    let counts = [
        ("removed_points", c.removed_points),
        ("removed_triangles", c.removed_triangles),
        ("added_points", c.added_points),
        ("added_triangles", c.added_triangles),
    ];
    assert!(counts.iter().all(|(k, v)| said(k) == *v as f64));
    c
}
/// The steps a comparison of `actual` with the plate names, and the largest displacement.
fn named(p: &mut Project, actual: fid_uuid::Uuid) -> (Vec<String>, f64) {
    let line =
        format!("compare surface-actual --actual {actual} --reference {} --method shortest --max-distance 2mm", id(9));
    let V::Obj(report) = cli(p, &line).unwrap().1 else { panic!() };
    let Some(rows) = report.get("changed_inputs") else { return (Vec::new(), 0.) };
    let [row] = list(rows) else { panic!("{rows:?}") };
    let steps = list(field(row, "steps")).iter().map(|s| string(field(s, "command")).to_string()).collect();
    (steps, num(field(row, "max_displacement")))
}
fn with(m: Mesh) -> Project {
    let mut p = Project::default();
    p.elements.insert(id(1), mesh(m));
    p.elements.insert(id(9), mesh(plate(|_, _| false, false)));
    p
}
fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-12
}

#[test]
fn a_smoothed_peak_is_named_through_later_steps() {
    let mut p = with(plate(|_, _| false, false));
    let line = format!("mesh smooth --mesh {} --max-displacement 1mm --iterations 100", id(1));
    let smooth = cli(&mut p, &line).unwrap().0[0];
    let z = p.mesh(smooth).unwrap().mesh().vertex(20 * 41 + 20).unwrap()[2];
    assert!(z < 0.0001, "{z}");
    let c = change(&p, smooth);
    // The peak has no reason to move sideways, and nothing moves further than it.
    assert!(close(c.max_displacement, 0.0003 - z), "{c:?}");
    assert_eq!((c.removed_points, c.removed_triangles, c.added_points, c.added_triangles), (0, 0, 0, 0));
    // Steps that keep the shape are not named, but carry the name on.
    let turned = cli(&mut p, &format!("mesh invert-normals --mesh {smooth}")).unwrap().0[0];
    assert!(!change(&p, turned).is_some());
    let finer = cli(&mut p, &format!("mesh refine --mesh {turned} --max-edge 0.6mm")).unwrap().0[0];
    let c = change(&p, finer);
    assert!(c.added_points > 0 && !c.is_some());
    // Another shape-changing step adds its own displacement.
    let line = format!("mesh smooth --mesh {finer} --max-displacement 0.01mm --iterations 1");
    let twice = cli(&mut p, &line).unwrap().0[0];
    let sum = change(&p, smooth).max_displacement + change(&p, twice).max_displacement;
    for (mesh, steps, total) in [
        (smooth, vec!["mesh.smooth"], 0.0003 - z),
        (finer, vec!["mesh.smooth"], 0.0003 - z),
        (twice, vec!["mesh.smooth", "mesh.smooth"], sum),
        (id(1), vec![], 0.),
    ] {
        let (found, most) = named(&mut p, mesh);
        assert_eq!(found, steps);
        assert!(close(most, total));
    }
    // What is made from a changed mesh names it as well: here the extremes of its field.
    let line =
        format!("compare surface-actual --actual {smooth} --reference {} --method shortest --max-distance 2mm", id(9));
    let compared = cli(&mut p, &line).unwrap().0[0];
    let line = format!("compare extreme-search --field {compared} --count 1 --separation 1mm");
    let report = cli(&mut p, &line).unwrap().1;
    let row = &list(field(&report, "changed_inputs"))[0];
    assert_eq!(string(field(row, "element")), compared.to_string());
    assert!(close(num(field(row, "max_displacement")), 0.0003 - z));
}

#[test]
fn spikes_noise_cuts_and_merges_are_named_with_their_size() {
    let mut p = with(plate(|_, _| false, true));
    let spike = cli(&mut p, &format!("mesh remove-spikes --mesh {} --threshold 0.1mm", id(1))).unwrap().0[0];
    let c = change(&p, spike);
    // The peak is put on the plane of its neighbours; its six triangles are made anew.
    assert!(close(c.max_displacement, 0.0003) && (c.removed_triangles, c.added_triangles) == (6, 6), "{c:?}");
    let clean = cli(&mut p, &format!("mesh remove-noise --mesh {spike} --min-triangles 10")).unwrap().0[0];
    let c = change(&p, clean);
    assert_eq!((c.max_displacement, c.removed_points, c.removed_triangles, c.added_triangles), (0., 3, 1, 0));
    let line = format!("mesh cut-plane --mesh {clean} --point 0.01025,0,0 --normal 1,0,0 --side both");
    let halves = cli(&mut p, &line).unwrap().0;
    let [up, down] = [change(&p, halves[0]), change(&p, halves[1])];
    // 21 columns of points on one side and 20 on the other, 41 in each; every cut edge gets a point.
    assert_eq!((up.removed_points, down.removed_points), (21 * 41, 20 * 41));
    assert_eq!((up.max_displacement, up.added_triangles), (0., 0));
    assert_eq!(up.added_points, down.added_points);
    let merged = cli(&mut p, &format!("mesh merge-meshes --meshes {} {}", halves[0], halves[1])).unwrap().0[0];
    assert!(!change(&p, merged).is_some());
    let (steps, most) = named(&mut p, merged);
    assert_eq!(steps.len(), 4, "{steps:?}");
    for step in ["mesh.remove_spikes", "mesh.remove_noise", "mesh.cut_plane"] {
        assert!(steps.iter().any(|s| s == step), "{step}");
    }
    assert!(close(most, 0.0003));

    // Two plates 4 um apart welded: the joined points of the second one move that far.
    let shift = |x: f64| {
        let m = plate(|_, _| false, false);
        let points: Vec<[f64; 3]> =
            (0..m.vertex_count()).map(|i| m.vertex(i).unwrap()).map(|q| [q[0] + x, q[1], q[2]]).collect();
        mesh(Mesh::from_points(FRAME, &points, &m.triangles().collect::<Vec<_>>()).unwrap())
    };
    p.elements.insert(id(2), shift(0.));
    p.elements.insert(id(3), shift(0.020004));
    let line = format!("mesh merge-meshes --meshes {} {} --weld-tolerance 0.01mm", id(2), id(3));
    let welded = cli(&mut p, &line).unwrap().0[0];
    let c = change(&p, welded);
    assert!(close(c.max_displacement, 4e-6) && c.removed_points == 0, "{c:?}");
    assert_eq!(named(&mut p, welded).0, ["mesh.merge_meshes"]);
}

#[test]
fn filled_closed_and_repaired_places_are_counted() {
    let mut p = with(plate(|i, j| i == 5 && j == 5, false));
    let filled = cli(&mut p, &format!("mesh fill-holes --mesh {} --max-perimeter 3mm", id(1))).unwrap().0[0];
    let c = change(&p, filled);
    assert_eq!((c.max_displacement, c.added_triangles, c.removed_triangles, c.removed_points), (0., 2, 0, 0));
    assert_eq!(named(&mut p, filled).0, ["mesh.fill_holes"]);
    // A cube of 1 mm without its top.
    let corners: Vec<[f64; 3]> = (0..8).map(|i| [i & 1, i >> 1 & 1, i >> 2].map(|b| b as f64 * 0.001)).collect();
    let sides = [[0, 2, 3, 1], [0, 1, 5, 4], [1, 3, 7, 5], [3, 2, 6, 7], [2, 0, 4, 6]];
    let sides: Vec<[u64; 3]> = sides.iter().flat_map(|[a, b, c, d]| [[*a, *b, *c], [*a, *c, *d]]).collect();
    p.elements.insert(id(3), mesh(Mesh::from_points(FRAME, &corners, &sides).unwrap()));
    let closed = cli(&mut p, &format!("mesh close --mesh {}", id(3))).unwrap().0[0];
    let c = change(&p, closed);
    assert_eq!((c.added_triangles, c.removed_triangles, c.max_displacement), (2, 0, 0.));
    assert_eq!(named(&mut p, closed).0, ["mesh.close"]);
    // A triangle there twice goes; nothing else does.
    let m = plate(|_, _| false, false);
    let points: Vec<[f64; 3]> = (0..m.vertex_count()).map(|i| m.vertex(i).unwrap()).collect();
    let mut triangles: Vec<[u64; 3]> = m.triangles().collect();
    triangles.push(triangles[7]);
    p.elements.insert(id(2), mesh(Mesh::from_points(FRAME, &points, &triangles).unwrap()));
    let repaired = cli(&mut p, &format!("mesh repair --mesh {}", id(2))).unwrap().0[0];
    let c = change(&p, repaired);
    assert_eq!((c.max_displacement, c.removed_triangles, c.removed_points, c.added_triangles), (0., 1, 0, 0));
    assert_eq!(named(&mut p, repaired).0, ["mesh.repair"]);
    // Points taken out of a cloud count too.
    let (points, normals): (Vec<_>, Vec<_>) = points.iter().map(|q| (*q, [0., 0., 1.])).unzip();
    p.elements.insert(id(4), oriented(&points, &normals));
    let fewer = cli(&mut p, &format!("cloud subsample-random --cloud {} --target 1000 --seed 5", id(4))).unwrap().0[0];
    let line =
        format!("compare surface-actual --actual {fewer} --reference {} --method shortest --max-distance 2mm", id(9));
    let report = cli(&mut p, &line).unwrap().1;
    let step = &list(field(&list(field(&report, "changed_inputs"))[0], "steps"))[0];
    assert_eq!(num(field(step, "removed_points")), 681.);
}

/// SCAN.MESHOP.PROV AC-7: the displacement stays with the triangles it belongs to.
#[test]
fn a_displacement_stays_at_its_place_through_later_steps() {
    let mut p = with(plate(|_, _| false, false));
    let line = format!("mesh smooth --mesh {} --max-displacement 1mm --iterations 20", id(1));
    let smooth = cli(&mut p, &line).unwrap().0[0];
    let moved = change(&p, smooth).max_displacement;
    let line = format!("mesh cut-plane --mesh {smooth} --point 0.01025,0,0 --normal 1,0,0 --side both");
    let halves = cli(&mut p, &line).unwrap().0;
    let merged = cli(&mut p, &format!("mesh merge-meshes --meshes {} {}", halves[0], halves[1])).unwrap().0[0];
    let turned = cli(&mut p, &format!("mesh invert-normals --mesh {merged}")).unwrap().0[0];
    let thin = cli(&mut p, &format!("mesh thin --mesh {turned} --max-deviation 1e-9")).unwrap().0[0];
    for made in [smooth, merged, turned, thin] {
        let view = p.mesh(made).unwrap();
        let shift = &view.shifts()[0];
        let (mut peak, mut far) = (0f64, 0);
        for (t, corners) in view.mesh().triangles().enumerate() {
            let q = corners.map(|v| view.mesh().vertex(v).unwrap());
            let away = q.map(|q| ((q[0] - 0.01).powi(2) + (q[1] - 0.01).powi(2)).sqrt());
            let (amount, reach) = shift.at(t as u64);
            if away.iter().all(|d| *d > 0.005) && made != thin {
                far += 1;
                assert!(amount < 1e-6, "{amount}");
            }
            if amount > 0.9 * moved {
                assert!(reach >= amount && away.iter().any(|d| *d < reach + 0.001));
            }
            peak = peak.max(amount);
        }
        assert!(close(peak, moved) && (far > 1000 || made == thin), "{peak} {moved} {far}");
    }
}

/// A point beside the mesh counts with its height, and one far beside it is named.
#[test]
fn no_stray_point_disappears() {
    let mut p = Project::default();
    let mut points: Vec<[f64; 3]> =
        (0..41 * 41).map(|k| [(k % 41) as f64 * 0.0005, (k / 41) as f64 * 0.0005, 0.]).collect();
    points.push([-0.0008, 0.0101, 0.0004]);
    points.push([-0.008, 0.0101, 0.0004]);
    let normals = vec![[0., 0., 1.]; points.len()];
    p.elements.insert(id(4), oriented(&points, &normals));
    let line = format!("mesh polygonize-cloud --cloud {} --resolution 2mm --max-gap 4mm --max-deviation 1mm", id(4));
    let (made, report) = cli(&mut p, &line).unwrap();
    let height = num(field(&report, "largest_point_distance"));
    // The mesh may take it up in part; the rest shows.
    assert!((0.0002..0.0005).contains(&height), "{height}");
    assert_eq!(num(field(&report, "points_far_from_mesh")), 1.);
    p.elements.insert(id(9), mesh(plate(|_, _| false, false)));
    assert_eq!(named(&mut p, made[0]).0, ["mesh.polygonize_cloud"]);
}

/// The displacement bounds what a value along the nominal direction can change by, on a wave with
/// slopes of 36 degrees too, after thinning, smoothing and both.
#[test]
fn no_value_changes_by_more_than_the_displacement() {
    let place = |x: f64, y: f64| {
        let (a, k) = (0.0005 * 36f64.to_radians().tan(), 1. / 0.0005);
        let slope = [a * k * (x * k).cos(), 0.];
        let len = (1. + slope[0] * slope[0]).sqrt();
        ([x, y, a * (x * k).sin()], [-slope[0] / len, 0., 1. / len])
    };
    let n = 100u64;
    let at = |i: u64| i as f64 * 0.0001;
    let grid = |lift: &dyn Fn(f64, f64) -> f64| {
        let points: Vec<[f64; 3]> = (0..(n + 1) * (n + 1))
            .map(|k| {
                let (x, y) = (at(k % (n + 1)), at(k / (n + 1)));
                let (p, d) = place(x, y);
                [0, 1, 2].map(|c| p[c] + lift(x, y) * d[c])
            })
            .collect();
        let cell = |k: u64| {
            let a = k / n * (n + 1) + k % n;
            [[a, a + 1, a + n + 2], [a, a + n + 2, a + n + 1]]
        };
        Mesh::from_points(FRAME, &points, &(0..n * n).flat_map(cell).collect::<Vec<_>>()).unwrap()
    };
    let mut p = Project::default();
    // 0.05 mm of slow form deviation from the nominal wave.
    p.elements.insert(id(1), mesh(grid(&|x, y| 5e-5 * (x / 0.002).sin() * (y / 0.003).cos())));
    let thin = cli(&mut p, &format!("mesh thin --mesh {} --max-deviation 0.01mm", id(1))).unwrap();
    assert!(num(field(&thin.1, "max_surface_distance")) >= num(field(&thin.1, "max_vertex_distance")));
    let line = format!("mesh smooth --mesh {} --max-displacement 0.01mm --iterations 5", id(1));
    let smooth = cli(&mut p, &line).unwrap().0[0];
    let line = format!("mesh thin --mesh {smooth} --max-deviation 0.005mm");
    let both = cli(&mut p, &line).unwrap().0[0];
    let mut rng = Rng(36);
    let probes: Vec<Probe> = (0..4000)
        .map(|_| {
            let (position, direction) = place(0.001 + 0.008 * rng.uniform(), 0.001 + 0.008 * rng.uniform());
            Probe { position, direction, search_radius: 0.002, max_angle: 1.2 }
        })
        .collect();
    let before = p.read_probes(id(1), None, FRAME, &probes).unwrap();
    let along = |v: [f64; 3], q: &Probe| (0..3).map(|k| v[k] * q.direction[k]).sum::<f64>();
    for made in [thin.0[0], smooth, both] {
        let after = p.read_probes(made, None, FRAME, &probes).unwrap();
        let moved = p.displaced_at_probes(made, None, &probes, &after).unwrap();
        let (mut worst, mut compared, mut finite) = (0f64, 0, 0);
        for ((q, d), (a, b)) in probes.iter().zip(&moved).zip(before.iter().zip(&after)) {
            let (Some(a), Some(b)) = (a, b) else { continue };
            let change = (along(*a, q) - along(*b, q)).abs();
            assert!(change <= d.metres + 1e-12, "{change} {d:?} at {q:?}");
            compared += 1;
            finite += usize::from(d.metres.is_finite());
            worst = worst.max(change);
        }
        println!("{compared} compared, {finite} bounded, largest change {worst}");
        assert!(compared > 3900 && finite > 3500 && worst > 1e-7);
    }
}

/// A dent of 0.7 mm in a wall of 0.8 mm that meshing or thinning takes away: the other side is nearer to
/// it than its own, but it moved by its whole depth.
#[test]
fn a_dent_near_the_other_side_of_a_thin_wall_moved_by_its_depth() {
    let (n, step) = (80usize, 0.00025);
    let (mut points, mut normals, mut triangles) = (Vec::new(), Vec::new(), Vec::new());
    for side in 0..2usize {
        let first = points.len() as u64;
        for i in 0..(n + 1) * (n + 1) {
            let (x, y) = ((i % (n + 1)) as f64 * step, (i / (n + 1)) as f64 * step);
            let dent = side == 0 && i == n / 2 * (n + 1) + n / 2 + 1;
            points.push([x, y, if dent { -0.0007 } else { -0.0008 * side as f64 }]);
            normals.push([0., 0., if side == 0 { 1. } else { -1. }]);
        }
        for k in 0..n * n {
            let a = first + (k / n * (n + 1) + k % n) as u64;
            let (b, c, d) = (a + 1, a + n as u64 + 2, a + n as u64 + 1);
            triangles.extend(if side == 0 { [[a, b, c], [a, c, d]] } else { [[a, c, b], [a, d, c]] });
        }
    }
    let mut p = Project::default();
    p.elements.insert(id(1), oriented(&points, &normals));
    p.elements.insert(id(2), mesh(Mesh::from_points(FRAME, &points, &triangles).unwrap()));
    let meshed =
        cli(&mut p, &format!("mesh polygonize-cloud --cloud {} --resolution 0.6mm --max-gap 1.2mm", id(1))).unwrap();
    assert!((num(field(&meshed.1, "largest_point_distance")) - 0.0007).abs() < 1e-5, "{:?}", meshed.1);
    let thin = cli(&mut p, &format!("mesh thin --mesh {} --target 1300", id(2))).unwrap();
    // The dent is gone if no vertex is that deep.
    let shape = p.mesh(thin.0[0]).unwrap();
    let deep = |z: f64| (-0.00078..-0.00002).contains(&z);
    let left = (0..shape.mesh().vertex_count()).any(|v| deep(shape.mesh().vertex(v).unwrap()[2]));
    assert!(left || num(field(&thin.1, "max_surface_distance")) > 0.00069, "{:?}", thin.1);
    let place = ([(n / 2 + 1) as f64 * step, (n / 2) as f64 * step, 0.], [0., 0., 1.]);
    assert!(p.displaced_at(meshed.0[0], &[place]).unwrap()[0].metres > 0.00069);
}
