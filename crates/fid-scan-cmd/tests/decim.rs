//! Acceptance tests of SCAN.MESHOP.DECIM through the commands.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod synth;
use fid_canon::CValue as V;
use fid_geo_dist::{MeshProjection, MeshQuery, MeshTarget};
use fid_geo_index::PrimitiveBvh;
use fid_geo_types::Mesh;
use fid_scan_cmd::{Element, Project};
use fid_uuid::Uuid;
use std::collections::BTreeMap;
use synth::*;

fn with(m: Mesh) -> Project {
    let mut p = Project::default();
    p.elements.insert(id(1), mesh(m));
    p
}
fn shape(p: &Project, id: Uuid) -> Mesh {
    p.mesh(id).unwrap().mesh().clone()
}
/// Triangles at every edge.
fn table(m: &Mesh) -> BTreeMap<(u64, u64), usize> {
    let mut out = BTreeMap::new();
    for [a, b, c] in m.triangles() {
        for (a, b) in [(a, b), (b, c), (c, a)] {
            *out.entry((a.min(b), a.max(b))).or_insert(0) += 1;
        }
    }
    out
}
fn farthest(from: &Mesh, to: &Mesh) -> f64 {
    let ids: Vec<u64> = (0..to.triangle_count()).collect();
    let bvh = PrimitiveBvh::build(to, &ids, 1).unwrap();
    let target = MeshTarget::new(to, &bvh).unwrap();
    let any = MeshQuery { max_distance: None, subset: None };
    (0..from.vertex_count())
        .map(|i| match target.closest(from.vertex(i).unwrap(), &any).unwrap() {
            MeshProjection::Hit(h) => h.dist,
            MeshProjection::NoHit => f64::INFINITY,
        })
        .fold(0., |a: f64, b| if b > a { b } else { a })
}
/// Closed, no edge with more than two triangles, and every triangle facing away from the centre.
fn sound_sphere(m: &Mesh) {
    assert!(table(m).values().all(|n| *n == 2));
    for t in m.triangles() {
        let [a, b, c] = t.map(|i| m.vertex(i).unwrap());
        let (u, v): ([f64; 3], [f64; 3]) = (std::array::from_fn(|k| b[k] - a[k]), std::array::from_fn(|k| c[k] - a[k]));
        let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
        assert!(n[0] * a[0] + n[1] * a[1] + n[2] * a[2] > 0.);
    }
}

/// Edges of an icosphere halve with every level, and the distance to the ball falls to a quarter.
fn bounded(depth: usize, bound: f64) {
    let sphere = icosphere(0.05, depth);
    let mut p = with(sphere.clone());
    let before = p.elements[&id(1)].digest();
    let line = format!("mesh thin --mesh {} --max-deviation {bound} --json", id(1));
    let (made, report) = cli(&mut p, &line).unwrap();
    let thin = shape(&p, made[0]);
    let reported = num(field(&report, "max_vertex_distance"));
    assert!(reported <= bound);
    let [out, back] = [farthest(&thin, &sphere), farthest(&sphere, &thin)];
    assert!((num(field(&report, "output_vertices_to_input")) - out).abs() < 1e-12);
    assert!((num(field(&report, "input_vertices_to_output")) - back).abs() < 1e-12);
    assert!((if out > back { out } else { back } - reported).abs() < 1e-12);
    // The other way round: no input vertex is farther from the thinned surface either.
    assert!(farthest(&sphere, &thin) <= bound + 1e-12);
    assert!(thin.triangle_count() * 5 <= sphere.triangle_count(), "{}", thin.triangle_count());
    assert_eq!(string(field(&report, "stopped")), "no_admissible_collapse");
    assert_eq!(num(field(&report, "triangles_after")), thin.triangle_count() as f64);
    sound_sphere(&thin);
    assert_eq!(p.elements[&id(1)].digest(), before);
    replays(&p, with(sphere));
}

#[test]
fn a_sphere_is_thinned_within_a_deviation() {
    bounded(6, 1.6e-4);
}
#[test]
#[ignore = "the 1.3 million triangles of AC-1; run with --release"]
fn a_fine_sphere_is_thinned_within_a_deviation() {
    bounded(8, 1e-5);
}

#[test]
fn a_sphere_is_thinned_to_a_count() {
    let mut p = with(icosphere(0.05, 6));
    let (made, report) = cli(&mut p, &format!("mesh thin --mesh {} --target 10000", id(1))).unwrap();
    let thin = shape(&p, made[0]);
    assert!(thin.triangle_count() <= 10_000 && thin.triangle_count() >= 9_998);
    assert_eq!(string(field(&report, "stopped")), "target_reached");
    sound_sphere(&thin);
    // A selection keeps the rest as it was.
    let top: Vec<bool> = {
        let m = p.mesh(id(1)).unwrap();
        (0..m.mesh().vertex_count()).map(|i| m.mesh().vertex(i).unwrap()[2] > 0.).collect()
    };
    let below = top.iter().filter(|t| !**t).count();
    select(&mut p, 9, id(1), top);
    let line = format!("mesh thin --mesh {} --target 1 --selection {}", id(1), id(9));
    let (made, report) = cli(&mut p, &line).unwrap();
    let half = shape(&p, made[0]);
    assert_eq!(string(field(&report, "stopped")), "no_admissible_collapse");
    let kept = (0..half.vertex_count()).filter(|&i| half.vertex(i).unwrap()[2] <= 0.).count();
    assert!(kept >= below && half.triangle_count() < 60_000);
    sound_sphere(&half);
}

/// A cube of 100 mm without its top, 10 mm cells, and its closed form.
fn cube(open: bool) -> Mesh {
    let n = 10usize;
    let mut points: Vec<[f64; 3]> = Vec::new();
    let mut known = BTreeMap::new();
    let mut triangles = Vec::new();
    for axis in 0..3 {
        for side in 0..2 {
            if open && axis == 2 && side == 1 {
                continue;
            }
            let mut at = |i: usize, j: usize| {
                let mut k = [0; 3];
                k[axis] = side * n;
                k[(axis + 1) % 3] = i;
                k[(axis + 2) % 3] = j;
                *known.entry(k).or_insert_with(|| {
                    points.push(k.map(|v| 0.1 * v as f64 / n as f64));
                    points.len() as u64 - 1
                })
            };
            for i in 0..n {
                for j in 0..n {
                    let c = [at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)];
                    let (x, y) = if side == 1 { (1, 2) } else { (2, 1) };
                    triangles
                        .extend([[c[0], c[x], c[y]], if side == 1 { [c[0], c[2], c[3]] } else { [c[0], c[3], c[2]] }]);
                }
            }
        }
    }
    Mesh::from_points(FRAME, &points, &triangles).unwrap()
}

#[test]
fn thinning_an_open_cube_keeps_its_rim() {
    let open = cube(true);
    let rim = |m: &Mesh| {
        let mut v: Vec<[u64; 3]> = table(m)
            .iter()
            .filter(|e| *e.1 == 1)
            .flat_map(|(e, _)| [e.0, e.1])
            .map(|i| m.vertex(i).unwrap().map(f64::to_bits))
            .collect();
        v.sort_unstable();
        v.dedup();
        v
    };
    let mut p = with(open.clone());
    for bound in ["--max-deviation 1e-6", "--target 1"] {
        let made = cli(&mut p, &format!("mesh thin --mesh {} {bound}", id(1))).unwrap().0[0];
        let thin = shape(&p, made);
        assert_eq!(rim(&thin), rim(&open));
        assert_eq!(rim(&thin).len(), 40);
        assert!(thin.triangle_count() < open.triangle_count() / 4, "{}", thin.triangle_count());
    }
    // Within 1 um the flat sides stay flat and the corners stay.
    let made = p.journal[0].outputs[0].0;
    assert!((area(&shape(&p, made)) - 0.05).abs() < 1e-9);
}

#[test]
fn refining_a_cube_bounds_every_edge() {
    // The coarse cube: its eight corners.
    let corners: Vec<[f64; 3]> =
        (0..8).map(|i| [0.1 * f64::from(i & 1), 0.1 * f64::from(i >> 1 & 1), 0.1 * f64::from(i >> 2 & 1)]).collect();
    let quads: [[u64; 4]; 6] = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
    let t: Vec<[u64; 3]> = quads.iter().flat_map(|q| [[q[0], q[1], q[2]], [q[0], q[2], q[3]]]).collect();
    let start = || with(Mesh::from_points(FRAME, &corners, &t).unwrap());
    let mut p = start();
    let made = cli(&mut p, &format!("mesh refine --mesh {} --max-edge 0.01", id(1))).unwrap().0[0];
    let fine = shape(&p, made);
    for ((a, b), n) in table(&fine) {
        let (a, b) = (fine.vertex(a).unwrap(), fine.vertex(b).unwrap());
        let d: f64 = (0..3).map(|k| (a[k] - b[k]).powi(2)).sum();
        assert!(d.sqrt() <= 0.01 && n == 2);
    }
    for i in 0..fine.vertex_count() {
        let v = fine.vertex(i).unwrap();
        assert!(v.iter().any(|x| x.abs() <= 1e-12 || (x - 0.1).abs() <= 1e-12));
    }
    assert!((area(&fine) - 0.06).abs() < 1e-14);
    // Only the first side: its edges are shared, so the neighbours split along them.
    select(&mut p, 9, id(1), (0..12).map(|i| i < 2).collect());
    let line = format!("mesh refine --mesh {} --max-edge 0.01 --selection {}", id(1), id(9));
    let part = cli(&mut p, &line).unwrap().0[0];
    let part = shape(&p, part);
    assert!(part.triangle_count() < fine.triangle_count() / 2 && table(&part).values().all(|n| *n == 2));
    assert!((area(&part) - 0.06).abs() < 1e-14);
    let mut fresh = start();
    fresh.selections = p.selections.clone();
    replays(&p, fresh);
}

#[test]
fn bad_limits_are_refused() {
    let mut p = with(cube(false));
    for (line, code) in [
        ("thin --max-deviation -1", "scan.mesh.invalid_parameter"),
        ("thin --target 0", "scan.mesh.invalid_parameter"),
        ("thin", "scan.mesh.invalid_parameter"),
        ("refine --max-edge 0", "scan.mesh.invalid_parameter"),
    ] {
        assert_eq!(cli(&mut p, &format!("mesh {line} --mesh {}", id(1))).unwrap_err().code, code, "{line}");
    }
    select(&mut p, 9, id(1), vec![true]);
    let line = format!("mesh thin --mesh {} --target 5 --selection {}", id(1), id(9));
    assert_eq!(cli(&mut p, &line).unwrap_err().code, "scan.mesh.stale_selection");
    assert!(p.journal.is_empty());
}

/// Collapsing a filled hole must not turn its area into measured surface.
#[test]
fn a_collapse_over_a_filled_hole_stays_synthesized() {
    let open = |x: f64, y: f64| (0.0275..0.0315).contains(&x) && (0.0125..0.0165).contains(&y);
    let mut p = with(step_plate(59, [0.003; 3], open).0);
    let filled = cli(&mut p, &format!("mesh fill-holes --mesh {} --max-perimeter 0.03", id(1))).unwrap().0[0];
    let thin = cli(&mut p, &format!("mesh thin --mesh {filled} --max-deviation 1e-6")).unwrap().0[0];
    let view = p.mesh(thin).unwrap();
    let m = view.mesh();
    assert!(m.triangle_count() < 500);
    // Every point of the hole lies under a synthesized triangle.
    for (x, y) in [(0.0285, 0.0135), (0.03, 0.015), (0.0315, 0.0165)] {
        let inside = |t: [u64; 3]| {
            let q = t.map(|v| m.vertex(v).unwrap());
            let s = |a: [f64; 3], b: [f64; 3]| (b[0] - a[0]) * (y - a[1]) - (b[1] - a[1]) * (x - a[0]);
            let w = [s(q[0], q[1]), s(q[1], q[2]), s(q[2], q[0])];
            q.iter().all(|c| c[2].abs() < 1e-9) && (w.iter().all(|v| *v <= 0.) || w.iter().all(|v| *v >= 0.))
        };
        let over: Vec<u64> = m.triangles().zip(0..).filter(|(t, _)| inside(*t)).map(|(_, i)| i).collect();
        assert!(!over.is_empty());
        assert!(over.iter().all(|&i| view.synthesized(i) == Some(true)));
    }
    assert!(matches!(&p.elements[&thin], Element::DerivedMesh(_)));
}

/// A 20 mm plate of 0.5 mm cells with the height `z`.
fn plate(z: impl Fn(f64, f64) -> f64) -> Mesh {
    let n = 40u64;
    let at = |i: u64| i as f64 * 0.0005;
    let points: Vec<[f64; 3]> =
        (0..(n + 1) * (n + 1)).map(|k| (at(k % (n + 1)), at(k / (n + 1)))).map(|(x, y)| [x, y, z(x, y)]).collect();
    let cell = |k: u64| {
        let a = k / n * (n + 1) + k % n;
        [[a, a + 1, a + n + 2], [a, a + n + 2, a + n + 1]]
    };
    Mesh::from_points(FRAME, &points, &(0..n * n).flat_map(cell).collect::<Vec<_>>()).unwrap()
}

/// A target alone may take shape away; the report and every comparison say how much.
#[test]
fn what_a_target_takes_away_is_reported() {
    // One vertex stands 0.5 mm above its cells of 0.5 mm.
    let bump = |x: f64, y: f64| if (x - 0.01).abs() + (y - 0.01).abs() < 1e-6 { 0.0005 } else { 0. };
    let wave = |x: f64, y: f64| 0.0005 * (x / 0.001).sin() * (y / 0.0013).cos();
    for (part, gone) in [(plate(bump), 0.0004), (plate(wave), 0.0003)] {
        let mut p = with(part.clone());
        p.elements.insert(id(2), mesh(part.clone()));
        let (made, report) = cli(&mut p, &format!("mesh thin --mesh {} --target 1", id(1))).unwrap();
        let thin = shape(&p, made[0]);
        let [out, back] = [farthest(&thin, &part), farthest(&part, &thin)];
        let value = |k: &str| num(field(&report, k));
        assert!((value("output_vertices_to_input") - out).abs() < 1e-12);
        assert!((value("input_vertices_to_output") - back).abs() < 1e-12);
        assert_eq!(value("max_vertex_distance"), if out > back { out } else { back });
        assert!(back > gone, "{out} {back}");
        // The bound for every place is not below what the vertices show, and not far above.
        let bound = value("max_surface_distance");
        assert!(bound >= back && bound < 1.5 * back + 1e-7, "{bound} {back}");
        // Also after a further step the comparison names what was thinned, and only that.
        let finer = cli(&mut p, &format!("mesh refine --mesh {} --max-edge 5mm", made[0])).unwrap().0[0];
        for (actual, thinned) in [(made[0], true), (finer, true), (id(2), false)] {
            let line = format!(
                "compare surface-actual --actual {actual} --reference {} --method shortest --max-distance 2mm",
                id(1)
            );
            let report = cli(&mut p, &line).unwrap().1;
            let V::Obj(members) = &report else { panic!() };
            let Some(named) = members.get("changed_inputs") else {
                assert!(!thinned);
                continue;
            };
            let row = &list(named)[0];
            assert!(thinned && list(named).len() == 1);
            assert_eq!(string(field(row, "element")), actual.to_string());
            let step = &list(field(row, "steps"))[0];
            assert_eq!(string(field(step, "command")), "mesh.thin");
            assert_eq!(list(field(row, "steps")).len(), 1);
            for v in [row, step] {
                assert_eq!(num(field(v, "max_displacement")), value("max_surface_distance"));
            }
            assert!(num(field(step, "removed_points")) > 0. && num(field(step, "added_triangles")) == 0.);
        }
    }
}

/// The bound holds between the vertices too, on noisy plates with a rim and at every step of thinning.
#[test]
fn the_bound_holds_for_places_inside_triangles() {
    // A fixed scatter of -1 to 1.
    let scatter = |x: f64, y: f64| {
        let k = (x * 2e3).round() as u64 * 41 + (y * 2e3).round() as u64;
        (k.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 40) as f64 / (1u64 << 23) as f64 - 1.
    };
    let wave = |x: f64, y: f64| 0.0003 * (x / 0.002).sin() * (y / 0.003).cos();
    for (noise, lean, limit) in [
        (0., 0., "--max-deviation 0.01mm"),
        (5e-6, 0.3, "--max-deviation 0.01mm"),
        (5e-6, 0.3, "--target 200"),
        (3e-5, 0., "--max-deviation 0.05mm"),
        (3e-5, 1.2, "--target 40"),
        (2e-4, 0.3, "--target 400"),
    ] {
        let part = plate(|x, y| wave(x, y) + noise * scatter(x, y) + lean * x);
        let mut p = with(part);
        let (made, report) = cli(&mut p, &format!("mesh thin --mesh {} {limit}", id(1))).unwrap();
        let thin = shape(&p, made[0]);
        // Refining puts vertices onto the input surface and moves none.
        let fine = cli(&mut p, &format!("mesh refine --mesh {} --max-edge 0.1mm", id(1))).unwrap().0[0];
        let (back, bound) = (farthest(&shape(&p, fine), &thin), num(field(&report, "max_surface_distance")));
        println!("{noise} {lean} {limit}: {back} {bound}");
        assert!(back > 0. && back <= bound + 1e-12, "{noise} {lean} {limit}: {back} {bound}");
        // It is a bound: up to 3.4 times the true distance on these plates.
        assert!(bound < 4. * back, "{noise} {lean} {limit}: {back} {bound}");
    }
}

/// A flat plate cut fine: every collapse costs the same, and still no vertex may gather all the others.
#[test]
fn a_fine_flat_plate_is_thinned_soon() {
    for put in [|q: [f64; 3]| q, turned] {
        let n = 40u64;
        let at = |i: u64| 0.016 * i as f64 / n as f64;
        let points: Vec<[f64; 3]> =
            (0..(n + 1) * (n + 1)).map(|k| put([at(k % (n + 1)), at(k / (n + 1)), 0.])).collect();
        let triangles: Vec<[u64; 3]> = (0..n * n)
            .flat_map(|k| {
                let a = k / n * (n + 1) + k % n;
                [[a, a + 1, a + n + 2], [a, a + n + 2, a + n + 1]]
            })
            .collect();
        let mut p = Project::default();
        p.elements.insert(id(1), mesh(Mesh::from_points(FRAME, &points, &triangles).unwrap()));
        let fine = cli(&mut p, &format!("mesh refine --mesh {} --max-edge 0.3mm", id(1))).unwrap();
        let start = std::time::Instant::now();
        let (_, report) = cli(&mut p, &format!("mesh thin --mesh {} --max-deviation 0.01mm", fine.0[0])).unwrap();
        println!(
            "{} to {}: {:?}",
            num(field(&report, "triangles_before")),
            num(field(&report, "triangles_after")),
            start.elapsed()
        );
        let distance = num(field(&report, "max_surface_distance"));
        assert!(distance < 1e-5, "{distance}");
        assert!(start.elapsed().as_secs() < 60);
    }
}
