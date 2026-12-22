//! Acceptance tests of SCAN.POLY.MULTI.CMD: registration, merge and one mesh, through the commands.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod synth;
use fid_geo_types::{AttributeSet, FrameRef, Mesh, PointBuffer, PointCloud};
use fid_scan_cmd::{Cloud, Element, Project};
use fid_uuid::Uuid;
use synth::*;

const SETTINGS: &str = "--resolution 0.5mm --max-gap 1mm --overlap-distance 0.3mm --rule local_noise";

/// Height and upward unit normal of the wavy test surface.
fn surface(x: f64, y: f64) -> (f64, [f64; 3]) {
    let (a, u, v) = (0.0015, x / 0.004, y / 0.003);
    let slope = [a / 0.004 * u.cos() * v.cos(), -a / 0.003 * u.sin() * v.sin()];
    let len = (slope[0] * slope[0] + slope[1] * slope[1] + 1.).sqrt();
    (a * u.sin() * v.cos(), [-slope[0] / len, -slope[1] / len, 1. / len])
}
/// A 30 mm by 8 mm scan from `x0` with points about every 0.2 mm and `noise` along the normal.
fn scan(k: u32, x0: f64, noise: f64, origin: [f64; 3]) -> Element {
    let mut rng = Rng(90 + u64::from(k));
    let (mut points, mut normal) = (Vec::new(), [Vec::new(), Vec::new(), Vec::new()]);
    for i in 0..151 * 41 {
        let x = x0 + 0.0002 * ((i % 151) as f64 + 0.4 * (rng.uniform() - 0.5));
        let y = 0.0002 * ((i / 151) as f64 + 0.4 * (rng.uniform() - 0.5));
        let (z, n) = surface(x, y);
        let e = noise * rng.normal();
        points.push([x + e * n[0], y + e * n[1], z + e * n[2]]);
        (0..3).for_each(|c| normal[c].push(n[c]));
    }
    let attrs = AttributeSet {
        normal: Some(normal),
        scanner_id: Some(vec![7 - k; points.len()]),
        scan_origins: vec![(7 - k, origin)],
        ..Default::default()
    };
    Element::Cloud(Box::new(Cloud::new(PointCloud::new(FRAME, PointBuffer::from_points(&points), attrs).unwrap())))
}
/// Two scans that share x in [10, 30] mm, the second one three times as noisy and seen head-on.
fn start() -> Project {
    let mut p = Project::default();
    p.elements.insert(id(1), scan(0, 0., 5e-6, [0.5, 0.004, 0.1]));
    p.elements.insert(id(2), scan(1, 0.01, 15e-6, [0.02, 0.004, 0.9]));
    // Registering a group takes three scans.
    p.elements.insert(id(4), scan(2, 0.005, 1e-5, [0., 0., 1.]));
    p
}
fn register(p: &mut Project, scans: [u128; 3]) -> Vec<Uuid> {
    let [a, b, c] = scans.map(id);
    let line = format!("cloud register-global --scans {a} {b} {c} --overlap-distance 0.3mm --max-corr-distance 0.3mm");
    cli(p, &line).unwrap().0
}
fn registered(p: &mut Project) -> Vec<Uuid> {
    register(p, [1, 2, 4])
}

/// Hits of the line through `p` along `n` with the mesh within `reach` of `p`.
fn hits(m: &Mesh, p: [f64; 3], n: [f64; 3], reach: f64) -> usize {
    let sub = |a: [f64; 3], b: [f64; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let cross =
        |a: [f64; 3], b: [f64; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let hit = |t: u64| {
        let [a, b, c] = m.triangle(t).unwrap().map(|v| sub(m.vertex(v).unwrap(), p));
        let w = [dot(n, cross(b, c)), dot(n, cross(c, a)), dot(n, cross(a, b))];
        let area = cross(sub(b, a), sub(c, a));
        let inside = w.iter().all(|v| *v > 0.) || w.iter().all(|v| *v < 0.);
        inside && (dot(a, area) / dot(n, area)).abs() <= reach
    };
    (0..m.triangle_count()).filter(|&t| hit(t)).count()
}
/// One sheet at 100 places of the shared strip.
fn one_sheet(p: &Project, mesh: Uuid) {
    let Element::Mesh(m) = &p.elements[&mesh] else { panic!() };
    let mut rng = Rng(5);
    for _ in 0..100 {
        let (x, y) = (0.011 + 0.018 * rng.uniform(), 0.001 + 0.006 * rng.uniform());
        let (z, n) = surface(x, y);
        assert_eq!(hits(m, [x, y, z], n, 0.0003), 1, "{x} {y}");
    }
}

#[test]
fn registered_scans_make_one_sheet_and_so_does_their_merge() {
    let mut p = start();
    let r = registered(&mut p);
    let line = format!("mesh polygonize-scans --scans {} {} {SETTINGS}", r[0], r[1]);
    let (mesh, report) = cli(&mut p, &line).unwrap();
    one_sheet(&p, mesh[0]);
    let parts: Vec<[f64; 2]> =
        list(field(&report, "contributions")).iter().map(|c| ["kept", "discarded"].map(|k| num(field(c, k)))).collect();
    assert!(parts.iter().all(|c| c[0] + c[1] == 151. * 41.), "{parts:?}");
    assert!(parts[1][1] > 0.4 * 151. * 41., "{parts:?}");
    assert_eq!(string(field(&report, "rule")), "local_noise");
    assert!(num(field(&report, "unscored_cells")) > 0.);

    let merged = cli(&mut p, &format!("cloud merge-clouds --clouds {} {}", r[0], r[1])).unwrap().0[0];
    let same = cli(&mut p, &format!("mesh polygonize-scans --cloud {merged} {SETTINGS}")).unwrap();
    assert_eq!(p.elements[&same.0[0]].digest(), p.elements[&mesh[0]].digest());
    assert_eq!(field(&same.1, "contributions"), field(&report, "contributions"));

    // With larger regions every rule can decide: the sensor rules prefer opposite scans here.
    let coarse = "--resolution 0.5mm --max-gap 1mm --overlap-distance 1mm";
    for (rule, loser) in [("incidence_angle", 0), ("sensor_distance", 1), ("local_noise", 1)] {
        let line = format!("mesh polygonize-scans --scans {} {} {coarse} --rule {rule}", r[0], r[1]);
        let (mesh, report) = cli(&mut p, &line).unwrap();
        one_sheet(&p, mesh[0]);
        let lost: Vec<f64> = list(field(&report, "contributions")).iter().map(|c| num(field(c, "discarded"))).collect();
        assert!(lost[loser] > 0.6 * 151. * 41. && lost[1 - loser] < 0.05 * 151. * 41., "{rule}: {lost:?}");
    }
    replays(&p, start());
}

/// The everyday job: two scans, the second one 1.7 mm off, registered and meshed.
#[test]
fn a_registered_pair_makes_one_sheet() {
    let mut p = start();
    let shift = [0.001, -0.001, 0.001];
    let c = p.cloud(id(2)).unwrap().data.as_ref().clone();
    let moved: Vec<[f64; 3]> =
        (0..c.len()).map(|i| c.point(i).unwrap()).map(|q| std::array::from_fn(|k| q[k] + shift[k])).collect();
    let mut attrs = c.attributes().clone();
    attrs.scan_origins.iter_mut().for_each(|o| o.1 = std::array::from_fn(|k| o.1[k] + shift[k]));
    let moved = PointCloud::new(FRAME, PointBuffer::from_points(&moved), attrs).unwrap();
    p.elements.insert(id(2), Element::Cloud(Box::new(Cloud::new(moved))));
    let before = p.clone();
    let pair = cli(&mut p, &format!("cloud register-pair --moving {} --fixed {}", id(2), id(1))).unwrap().0;
    let line = format!("mesh polygonize-scans --scans {} {} {SETTINGS}", pair[0], pair[1]);
    let mesh = cli(&mut p, &line).unwrap().0;
    one_sheet(&p, mesh[0]);
    replays(&p, before);
}

#[test]
fn scans_that_are_not_registered_together_are_refused() {
    let mut p = start();
    let r = registered(&mut p);
    let mut other = p.cloud(r[1]).unwrap().data.as_ref().clone().into_parts();
    other.0 = FrameRef::from_bytes([2; 16]);
    p.elements.insert(id(3), Element::Cloud(Box::new(Cloud::new(PointCloud::new(other.0, other.1, other.2).unwrap()))));
    // A second registration, of one of the same scans with other partners.
    p.elements.insert(id(5), scan(3, 0.008, 1e-5, [0., 0., 1.]));
    let second = register(&mut p, [1, 5, 4]);
    let before = p.journal.clone();
    let mut fail = |inputs: String, settings: &str, code: &str| {
        let line = format!("mesh polygonize-scans {inputs} {settings}");
        assert_eq!(cli(&mut p, &line).unwrap_err().code, code, "{line}");
    };
    let pair = |a: Uuid, b: Uuid| format!("--scans {a} {b}");
    fail(pair(r[0], id(2)), SETTINGS, "scan.poly.not_registered");
    fail(pair(id(1), id(2)), SETTINGS, "scan.poly.not_registered");
    fail(pair(r[0], second[1]), SETTINGS, "scan.poly.not_registered");
    fail(pair(r[0], id(3)), SETTINGS, "geo.frame.mismatch");
    fail(pair(r[0], r[1]), &SETTINGS.replace("--rule local_noise", ""), "scan.poly.rule_required");
    fail(format!("--cloud {}", r[0]), SETTINGS, "scan.poly.invalid_parameter");
    fail(pair(r[0], r[0]), SETTINGS, "scan.poly.invalid_parameter");
    fail(String::new(), SETTINGS, "scan.poly.invalid_parameter");
    assert_eq!(p.journal, before);
    // Merging across registrations gives a cloud that is not registered.
    let mixed = cli(&mut p, &format!("cloud merge-clouds --clouds {} {}", r[0], second[1])).unwrap().0[0];
    assert!(p.cloud(mixed).unwrap().registration.is_none());
}

/// The shared overlap fixture, a 1 mm wide plate, with the marker of a real registration. There is
/// nowhere a second sheet. Its normals are up to 3 degrees off, for which the surface reconstruction
/// leaves small holes: 9 % of the area of one scan alone, less of the two together.
#[test]
fn the_overlap_fixture_has_no_second_sheet() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/scan/poly/two_sheets_overlap.ovlp.txt");
    let file = std::fs::read_to_string(path).unwrap();
    let mut scans: Vec<[Vec<[f64; 3]>; 2]> = Vec::new();
    for line in file.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        if line.starts_with('#') {
            continue;
        } else if words[0] == "scan" && words[2] == "points" {
            scans.push(Default::default());
        } else if words.len() == 9 {
            let v: Vec<f64> = words[..6].iter().map(|w| w.parse().unwrap()).collect();
            let last = scans.last_mut().unwrap();
            last[0].push([v[0], v[1], v[2]]);
            last[1].push([v[3], v[4], v[5]]);
        }
    }
    assert_eq!(scans.iter().map(|s| s[0].len()).collect::<Vec<_>>(), [605, 480]);
    let mut p = start();
    let r = registered(&mut p);
    for (k, s) in scans.iter().enumerate() {
        let mut e = oriented(&s[0], &s[1]);
        let Element::Cloud(c) = &mut e else { panic!() };
        c.registration = p.cloud(r[k]).unwrap().registration.clone();
        p.elements.insert(id(20 + k as u128), e);
    }
    let line = format!("mesh polygonize-scans --scans {} {} {SETTINGS}", id(20), id(21));
    let mesh = cli(&mut p, &line).unwrap().0[0];
    let Element::Mesh(m) = &p.elements[&mesh] else { panic!() };
    let mut rng = Rng(8);
    let mut count = [0; 2];
    for _ in 0..100 {
        let q = [0.011 + 0.018 * rng.uniform(), 0.0003 + 0.0004 * rng.uniform(), 0.];
        count[hits(m, q, [0., 0., 1.], 0.0003)] += 1;
    }
    assert!(count[1] >= 90, "{count:?}");
}
