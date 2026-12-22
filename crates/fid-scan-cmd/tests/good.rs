//! How many places of good parts are decided (SCAN.CMP.CPT): a check that calls nothing good is of no use.
//! Plates of 20 x 15 mm of several thicknesses, scanned from all sides with noise, with the normals of
//! the scanner or with ones that the program guessed, as a cloud and meshed. The tolerance is 0.1 mm and
//! the search radius 1 mm, with 0.15 mm between the points.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod synth;
use fid_canon::CValue as V;
use fid_geo_types::Mesh;
use fid_scan_cmd::{Allowed, Element, Probe, Project};
use synth::*;

type V3 = [f64; 3];
const LIMIT: f64 = 0.0001;
const STEP: f64 = 0.00015;
const RADIUS: f64 = 0.001;
const PLACES: usize = 60;

/// The six sides of a box: two axes along it, the one across, and whether it is the upper one.
const SIDES: [(usize, usize, usize, bool); 6] =
    [(0, 1, 2, true), (0, 1, 2, false), (1, 2, 0, true), (1, 2, 0, false), (2, 0, 1, true), (2, 0, 1, false)];

fn nominal(size: V3) -> Element {
    let corners: Vec<V3> =
        (0..8).map(|i| turned(std::array::from_fn(|k| if i >> k & 1 == 0 { 0. } else { size[k] }))).collect();
    let quads: [[u64; 4]; 6] = [[1, 3, 7, 5], [0, 4, 6, 2], [2, 6, 7, 3], [0, 1, 5, 4], [4, 5, 7, 6], [0, 2, 3, 1]];
    let faces: Vec<[u64; 3]> = quads.iter().flat_map(|q| [[q[0], q[1], q[2]], [q[0], q[2], q[3]]]).collect();
    mesh(Mesh::from_points(FRAME, &corners, &faces).unwrap())
}

/// The scan with the normals of its faces; the lower side is `off` further out. The points lie on a grid with
/// a scatter of `scatter` steps in all, and the grid of each lower side is shifted against that of the upper.
fn scan(size: V3, noise: f64, off: f64, scatter: f64, rng: &mut Rng) -> (Vec<V3>, Vec<V3>) {
    let (mut points, mut normals) = (Vec::new(), Vec::new());
    for (a, b, c, upper) in SIDES {
        let [n, m] = [a, b].map(|k| (size[k] / STEP).floor() as usize);
        for i in 0..n * m {
            let mut q = [0.; 3];
            let start = if upper { [0.5, 0.5] } else { [0.87, 0.21] };
            q[a] = (((i % n) as f64) + start[0] + scatter * (rng.uniform() - 0.5)) * STEP;
            q[b] = (((i / n) as f64) + start[1] + scatter * (rng.uniform() - 0.5)) * STEP;
            let out = noise * rng.normal() + if c == 2 && !upper { off } else { 0. };
            q[c] = if upper { size[c] + out } else { 0. - out };
            let mut d = [0.; 3];
            d[c] = if upper { 1. } else { -1. };
            points.push(turned(q));
            normals.push(turned(d));
        }
    }
    (points, normals)
}

/// Places on the large sides, at least 0.3 mm from an edge.
fn places(size: V3, rng: &mut Rng) -> Vec<Probe> {
    (0..PLACES)
        .map(|k| {
            let mut at = [0.; 3];
            let upper = k % 2 == 0;
            for (a, x) in at.iter_mut().enumerate().take(2) {
                *x = 0.0003 + (size[a] - 0.0006) * rng.uniform();
            }
            at[2] = if upper { size[2] } else { 0. };
            Probe {
                position: turned(at),
                direction: turned([0., 0., if upper { 1. } else { -1. }]),
                search_radius: RADIUS,
                max_angle: std::f64::consts::FRAC_PI_4,
            }
        })
        .collect()
}

/// How many of the places are decided as good.
fn decided(p: &Project, actual: fid_uuid::Uuid, probes: &[Probe]) -> usize {
    let found = p.read_probes(actual, None, FRAME, probes).unwrap();
    let moved = p.displaced_at_probes(actual, None, probes, &found).unwrap();
    let allowed: Vec<(Probe, Allowed)> =
        probes.iter().map(|q| (*q, Allowed { lower: -LIMIT, upper: LIMIT, along: q.direction })).collect();
    let outside = p.outside(actual, None, id(1), &allowed, &[]).unwrap();
    (0..probes.len())
        .filter(|&k| {
            let value = found[k].map(|v| (0..3).map(|i| v[i] * probes[k].direction[i]).sum::<f64>());
            value.is_some_and(|v| v.abs() + moved[k].metres <= LIMIT) && outside[k].proves()
        })
        .count()
}

#[test]
fn so_many_places_of_good_parts_are_decided() {
    study(&[0.001, 0.002], &[5e-6, 1e-5]);
}

#[test]
#[ignore = "the whole table of the leaf; run with --release"]
fn the_share_of_decided_places() {
    study(&[0.001, 0.002, 0.003, 0.006], &[2e-6, 5e-6, 1e-5, 2e-5]);
}

fn study(walls: &[f64], noises: &[f64]) {
    let mut rng = Rng(77);
    for &thick in walls {
        for &noise in noises {
            for off in [0., 5e-5] {
                let size = [0.02, 0.015, thick];
                let (points, normals) = scan(size, noise, off, 0.4, &mut rng);
                let probes = places(size, &mut rng);
                let mut p = Project::default();
                p.elements.insert(id(1), nominal(size));
                p.elements.insert(id(2), oriented(&points, &normals));
                p.elements.insert(id(3), cloud(&points));
                let guess = cli(&mut p, &format!("cloud estimate-normals --cloud {} --k 12", id(3))).unwrap().0[0];
                let line = format!("cloud orient-normals --cloud {guess} --propagate --axis z");
                let guess = cli(&mut p, &line).unwrap().0[0];
                let mut row = Vec::new();
                for cloud in [id(2), guess] {
                    row.push(decided(&p, cloud, &probes));
                    let line = format!("mesh polygonize-cloud --cloud {cloud} --resolution 0.4mm --max-gap 0.8mm");
                    let made = cli(&mut p, &line).unwrap().0[0];
                    assert!(p.mesh(made).unwrap().mesh().facts().oriented, "{thick} {noise} {off}");
                    row.push(decided(&p, made, &probes));
                }
                if noise < 1.5e-5 {
                    assert!(row[0] >= 40 && row[1] >= 40, "{thick} {noise} {off}: {row:?}");
                }
                // Among points that lie as irregularly as these a guess is no proof.
                assert!(row[2..] == [0, 0], "{row:?}");
                println!("wall {thick} noise {noise} off {off}: of {PLACES} cloud/mesh measured, guessed {row:?}");
            }
        }
    }
}

/// AC-38: how a scan usually comes, and what is decided of a good plate of 3 mm: as a mesh of the scanner's own
/// program, as a cloud with normals, as two clouds with the position of the scanner for each, and as a cloud
/// without anything, by how regularly the points lie.
#[test]
fn what_is_decided_of_ordinary_scans() {
    let size = [0.02, 0.015, 0.003];
    let mut rng = Rng(9);
    println!("scatter: mesh file, cloud with normals, two clouds with positions, cloud without; of {PLACES}");
    for scatter in [0., 0.1, 0.2, 0.4, 1.] {
        let (points, normals) = scan(size, 5e-6, 2e-5, scatter, &mut rng);
        let probes = places(size, &mut rng);
        let mut p = Project::default();
        p.elements.insert(id(1), nominal(size));
        p.elements.insert(id(2), oriented(&points, &normals));
        p.elements.insert(id(3), cloud(&points));
        // A mesh from a file is one that no command of the project made.
        let line = format!("mesh polygonize-cloud --cloud {} --resolution 0.3mm --max-gap 0.6mm", id(2));
        let made = cli(&mut p, &line).unwrap().0[0];
        let file = p.mesh(made).unwrap().mesh().clone();
        p.elements.insert(id(4), mesh(file));
        // Each side seen from above it.
        let mut halves = Vec::new();
        for (k, up) in [(5, 1.), (6, -1.)] {
            let middle = turned([0.01, 0.0075, 0.0015]);
            let out = turned([0., 0., up]);
            let far: V3 = std::array::from_fn(|i| middle[i] + 0.3 * out[i]);
            let side: Vec<V3> = (points.iter().zip(&normals))
                .filter(|(_, n)| (0..3).map(|i| n[i] * out[i]).sum::<f64>() > 0.5)
                .map(|(q, _)| *q)
                .collect();
            p.elements.insert(id(k), cloud(&side));
            let made = cli(&mut p, &format!("cloud estimate-normals --cloud {} --k 12", id(k))).unwrap().0[0];
            let at = far.map(|x| x.to_string()).join(",");
            let line = format!("cloud orient-normals --cloud {made} --mode sensor_origin --origin {at}");
            halves.push(cli(&mut p, &line).unwrap().0[0]);
        }
        let both = cli(&mut p, &format!("cloud merge-clouds --clouds {} {}", halves[0], halves[1])).unwrap().0[0];
        let guess = cli(&mut p, &format!("cloud estimate-normals --cloud {} --k 12", id(3))).unwrap().0[0];
        let guess = cli(&mut p, &format!("cloud orient-normals --cloud {guess} --propagate --axis z")).unwrap().0[0];
        let row = [id(4), id(2), both, guess].map(|a| decided(&p, a, &probes));
        println!("scatter {scatter}: {row:?}");
        let regular = scatter < 0.3;
        assert!(row[0] >= 45 && (row[1] >= 45 && row[2] >= 45 || scatter > 0.5), "{scatter}: {row:?}");
        assert!(if regular { row[3] >= 40 } else { row[3] == 0 }, "{scatter}: {row:?}");
    }
}

/// With guessed normals only the hole shows a point on the other face of a wall thicker than the reach that
/// was taken from this face. Where the points are too irregular for that, no place is good. The search radius is so large that the hole it leaves is narrower than a gap.
#[test]
fn a_lone_point_on_the_other_face_is_never_good() {
    let size = [0.02, 0.015, 0.003];
    let mut rng = Rng(5);
    for jitter in [0., 0.1, 0.2, 0.3, 0.4, 1.] {
        let mut at_places = Vec::new();
        let (mut points, n) = (Vec::new(), (size[0] / STEP) as usize);
        let rows = (size[1] / STEP) as usize;
        for z in [size[2], 0.] {
            for i in 0..n * rows {
                let mut at = |i: usize| (i as f64 + 0.5 + jitter * (rng.uniform() - 0.5)) * STEP;
                let (x, y) = (at(i % n), at(i / n));
                points.push([x, y, z + 2e-6 * rng.normal()]);
            }
        }
        for k in 0..PLACES {
            let i = (10 + 11 * (k % 10)) + n * (12 + 14 * (k / 10));
            let [x, y, _] = points[i];
            at_places.push(Probe {
                position: turned([x, y, size[2]]),
                direction: turned([0., 0., 1.]),
                search_radius: 0.002,
                max_angle: std::f64::consts::FRAC_PI_4,
            });
            points[i][2] = 1e-6;
        }
        let mut p = Project::default();
        p.elements.insert(id(1), nominal(size));
        p.elements.insert(id(3), cloud(&points.iter().map(|q| turned(*q)).collect::<Vec<_>>()));
        let guess = cli(&mut p, &format!("cloud estimate-normals --cloud {} --k 12", id(3))).unwrap().0[0];
        let guess = cli(&mut p, &format!("cloud orient-normals --cloud {guess} --propagate --axis z")).unwrap().0[0];
        let good = decided(&p, guess, &at_places);
        println!("jitter {jitter}: {good} of {PLACES} lone points still called good");
        assert_eq!(good, 0, "{jitter}");
    }
}

/// One triangle of an imported mesh is the wrong way round: the places beside it have no value, and the
/// rest of the part is decided.
#[test]
fn one_turned_triangle_costs_only_its_place() {
    let (n, step) = (80u64, 0.00025);
    let at = |i: u64| i as f64 * step;
    let points: Vec<V3> = (0..(n + 1) * (n + 1)).map(|k| turned([at(k % (n + 1)), at(k / (n + 1)), 0.])).collect();
    let mut faces: Vec<[u64; 3]> = (0..n * n)
        .flat_map(|k| {
            let a = k / n * (n + 1) + k % n;
            [[a, a + 1, a + n + 2], [a, a + n + 2, a + n + 1]]
        })
        .collect();
    let whole = faces.clone();
    // The lower triangle of the cell 40, 40.
    faces[2 * (40 * n as usize + 40)].swap(1, 2);
    let mut p = Project::default();
    p.elements.insert(id(1), mesh(Mesh::from_points(FRAME, &points, &whole).unwrap()));
    p.elements.insert(id(2), mesh(Mesh::from_points(FRAME, &points, &faces).unwrap()));
    assert_eq!((p.badly_joined(id(1)), p.badly_joined(id(2))), (0, 4));
    let probe = |i: f64, j: f64| Probe {
        position: turned([i * step, j * step, 0.]),
        direction: turned([0., 0., 1.]),
        search_radius: 0.0015,
        max_angle: std::f64::consts::FRAC_PI_4,
    };
    let there = probe(40.7, 40.3);
    assert_eq!(p.read_probes(id(2), None, FRAME, &[there]).unwrap(), [None]);
    let rest: Vec<Probe> = (0..60).map(|k| probe(10.3 + f64::from(k), 20.6)).collect();
    assert_eq!(decided(&p, id(2), &rest), rest.len());
    let V::Obj(_) = p.invoke_cli("mesh", "check-defects", &["--mesh", &id(2).to_string()]).unwrap() else { panic!() };
}
