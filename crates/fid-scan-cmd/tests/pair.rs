//! Acceptance tests of SCAN.CLOUD.REG.PAIR through the command.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod synth;
use fid_geo_frame::{Rigid, Transform};
use fid_geo_types::{FrameRef, PointCloud};
use fid_scan_cmd::{Cloud, Element, Normals, Project};
use synth::*;

type V3 = [f64; 3];

/// The scans of the shared fixture as (points, normals) in part coordinates.
fn fixture() -> Vec<(Vec<V3>, Vec<V3>)> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/scan/reg/three_scans_known.txt");
    let file = std::fs::read_to_string(path).unwrap();
    let mut scans: Vec<(Vec<V3>, Vec<V3>)> = Vec::new();
    let mut pose = [0.; 12];
    for line in file.lines() {
        let Some((key, rest)) = line.split_once(' ') else { continue };
        let v: Vec<f64> = rest.split(' ').map_while(|w| w.parse().ok()).collect();
        let turn = |a: &[f64], t: f64| -> V3 {
            std::array::from_fn(|r| (0..3).map(|c| pose[3 * r + c] * a[c]).sum::<f64>() + t * pose[9 + r])
        };
        match key {
            "scan" => scans.push(Default::default()),
            "pose" => pose = v.try_into().unwrap(),
            "p" => {
                let (point, normal) = (turn(&v[..3], 1.), turn(&v[3..], 0.));
                let last = scans.last_mut().unwrap();
                last.0.push(point);
                last.1.push(normal);
            }
            _ => {}
        }
    }
    scans
}

/// A turn by `angle` about the unit axis through `centre`, then a shift.
fn motion(axis: V3, angle: f64, centre: V3, shift: V3) -> Rigid {
    let (s, c) = angle.sin_cos();
    let [x, y, z] = axis;
    let k = 1. - c;
    let r = [
        [c + k * x * x, k * x * y - s * z, k * x * z + s * y],
        [k * x * y + s * z, c + k * y * y, k * y * z - s * x],
        [k * x * z - s * y, k * y * z + s * x, c + k * z * z],
    ];
    let t = std::array::from_fn(|i| centre[i] + shift[i] - (0..3).map(|j| r[i][j] * centre[j]).sum::<f64>());
    Rigid::new(r, t).unwrap()
}
fn mean(points: &[V3]) -> V3 {
    std::array::from_fn(|k| points.iter().map(|p| p[k]).sum::<f64>() / points.len() as f64)
}

/// A project with the fixed scan 1 and the moving scan 2, the latter moved off by `off` and both with
/// `noise` along their normals. Returns it with the points of scan 2 where they belong.
fn project(scans: &[(Vec<V3>, Vec<V3>)], off: Rigid, noise: f64) -> (Project, Vec<V3>) {
    let mut rng = Rng(77);
    let mut p = Project::default();
    let mut truth = Vec::new();
    for (k, (points, normals)) in scans[..2].iter().enumerate() {
        let noisy = points.iter().zip(normals).map(|(q, n)| {
            let e = noise * rng.normal();
            std::array::from_fn(|i| q[i] + e * n[i])
        });
        let noisy: Vec<V3> = noisy.collect();
        let element = if k == 0 {
            oriented(&noisy, normals)
        } else {
            truth.clone_from(&noisy);
            let m = Transform::Rigid(off);
            let moved: Vec<V3> = noisy.iter().map(|q| m.apply_point(q).unwrap()).collect();
            let turned: Vec<V3> = normals.iter().map(|n| m.apply_dir(n).unwrap()).collect();
            oriented(&moved, &turned)
        };
        p.elements.insert(id(k as u128 + 1), element);
    }
    (p, truth)
}
/// Largest distance of a registered point from where it belongs, and the angle left.
fn errors(p: &Project, cloud: fid_uuid::Uuid, truth: &[V3], off: Rigid) -> (f64, f64) {
    let c = p.cloud(cloud).unwrap();
    let far = |i: usize| {
        let q = c.data.point(i as u64).unwrap();
        (0..3).map(|k| (q[k] - truth[i][k]).powi(2)).sum::<f64>().sqrt()
    };
    let left =
        Transform::Rigid(c.registration.as_ref().unwrap().marker.pose()).compose(&Transform::Rigid(off)).unwrap();
    let Transform::Rigid(left) = left else { panic!() };
    let r = left.r();
    let skew = [r[2][1] - r[1][2], r[0][2] - r[2][0], r[1][0] - r[0][1]];
    let angle = 0.5 * skew.iter().map(|v| v * v).sum::<f64>().sqrt();
    ((0..truth.len()).map(far).fold(0., f64::max), angle)
}

/// A 30 mm by 20 mm scan from `x0` with about 0.2 mm between points, of a part with bumps.
fn wavy(x0: f64, seed: u64) -> (Vec<V3>, Vec<V3>) {
    let mut rng = Rng(seed);
    let (mut points, mut normals) = (Vec::new(), Vec::new());
    for i in 0..151 * 101 {
        let x = x0 + 0.0002 * ((i % 151) as f64 + 0.4 * (rng.uniform() - 0.5));
        let y = 0.0002 * ((i / 151) as f64 + 0.4 * (rng.uniform() - 0.5));
        let (a, u, v) = (0.0015, x / 0.006, y / 0.005);
        let slope = [a / 0.006 * u.cos() * v.cos(), -a / 0.005 * u.sin() * v.sin()];
        let len = (slope[0] * slope[0] + slope[1] * slope[1] + 1.).sqrt();
        points.push([x, y, a * u.sin() * v.cos()]);
        normals.push([-slope[0] / len, -slope[1] / len, 1. / len]);
    }
    (points, normals)
}
/// The last number of a report quantity, written as the bits of a double.
fn metres(v: &fid_canon::CValue) -> f64 {
    let bits = string(field(v, "value")).trim_start_matches("0x").to_string();
    f64::from_bits(u64::from_str_radix(&bits, 16).unwrap())
}

#[test]
fn the_fixture_scan_returns_to_its_place() {
    let scans = fixture();
    let off = motion([0.36, 0.48, 0.8], 2f64.to_radians(), mean(&scans[1].0), [0.0012, -0.0012, 0.001]);
    let (mut p, truth) = project(&scans, off, 0.);
    let start = p.clone();
    let line = format!(
        "cloud register-pair --moving {} --fixed {} --metric point_to_plane --max-corr-distance 3mm --overlap-distance 1mm --json",
        id(2),
        id(1)
    );
    let (made, report) = cli(&mut p, &line).unwrap();
    assert_eq!((made.len(), p.elements.len()), (1, 3));
    for k in 1..=2 {
        assert_eq!(p.elements[&id(k)].digest(), start.elements[&id(k)].digest());
    }
    let (distance, angle) = errors(&p, made[0], &truth, off);
    assert!(distance < 1e-9 && angle < 1e-9, "{distance} {angle}");
    let registration = field(&report, "registration");
    assert_eq!(string(field(registration, "algorithm_id")), "align.bestfit.point_to_plane@1.0.0");
    assert_eq!(string(field(registration, "status")), "converged");
    let pair = &list(field(registration, "pairs"))[0];
    // The scans share 121 of the 187 lattice points of scan 1.
    assert_eq!(metres(field(pair, "overlap")), 121. / 187.);
    assert!(metres(field(pair, "rms")) < 1e-12 && metres(field(pair, "max_abs")) < 1e-12);
    // Its shallow quadratic surface hardly fixes a shift that a tilt makes up for.
    assert!(num(field(&report, "condition_number")) > 1e5);
    replays(&p, start);
}

#[test]
fn noisy_scans_register_from_two_millimetres_and_two_degrees() {
    let scans = [wavy(0., 1), wavy(0.01, 2)];
    let off = motion([0.36, 0.48, 0.8], 2f64.to_radians(), mean(&scans[1].0), [0.0012, -0.0012, 0.001]);
    let (mut p, truth) = project(&scans, off, 1e-5);
    let stop = "--translation-tol 0.1um --rotation-tol 0.0001deg";
    let coarse = format!("cloud register-pair --moving {} --fixed {} --max-corr-distance 3mm {stop}", id(2), id(1));
    let near = cli(&mut p, &coarse).unwrap().0[0];
    let fine = format!("cloud register-pair --moving {near} --fixed {} {stop}", id(1));
    let (made, report) = cli(&mut p, &fine).unwrap();
    // From the point spacing: three times about 0.17 mm.
    assert!((0.0004..0.0006).contains(&num(field(&report, "overlap_distance"))), "{report:?}");
    assert_eq!(field(&report, "warnings"), &fid_canon::CValue::Arr(Vec::new()));
    assert!(num(field(&report, "condition_number")) < 100.);
    let pair = &list(field(field(&report, "registration"), "pairs"))[0];
    // Both scans are noisy, so a residual has 1.4 times the noise of one.
    assert!((1e-5..2e-5).contains(&metres(field(pair, "rms"))));
    let c = p.cloud(made[0]).unwrap();
    let far = |i: usize| {
        let q = c.data.point(i as u64).unwrap();
        (0..3).map(|k| (q[k] - truth[i][k]).powi(2)).sum::<f64>().sqrt()
    };
    let worst = (0..truth.len()).map(far).fold(0., f64::max);
    assert!(worst < 5e-6, "{worst}");
}

#[test]
fn what_does_not_converge_or_fit_makes_nothing() {
    let scans = [wavy(0., 1), wavy(0.01, 2)];
    let off = motion([0., 0., 1.], 5f64.to_radians(), mean(&scans[1].0), [0.; 3]);
    let (mut p, _) = project(&scans, off, 0.);
    let pair = format!("cloud register-pair --moving {} --fixed {}", id(2), id(1));
    let once = format!("{pair} --max-iterations 1 --max-corr-distance 3mm");
    let (made, report) = cli(&mut p, &once).unwrap();
    assert!(made.is_empty() && p.elements.len() == 2);
    assert_eq!(string(field(field(&report, "registration"), "status")), "not_converged");
    let made = cli(&mut p, &format!("{once} --accept-not-converged")).unwrap().0;
    assert_eq!(p.cloud(made[0]).unwrap().registration.as_ref().unwrap().marker.status().as_str(), "not_converged");

    let before = p.journal.clone();
    let mut fail = |line: String| cli(&mut p, &line).unwrap_err().code;
    assert_eq!(fail(format!("{pair} --transform 1,0,0,0,0,1,0,0,0,0,2,0,0,0,0,1")), "geo.frame.not_rigid");
    assert_eq!(fail(format!("{pair} --dof-locks tx,up")), "scan.cloud.invalid_parameter");
    assert_eq!(
        fail(format!("cloud register-pair --moving {} --fixed {}", id(1), id(1))),
        "scan.cloud.invalid_parameter"
    );
    let Element::Cloud(bare) = cloud(&scans[0].0) else { panic!() };
    p.elements.insert(id(3), Element::Cloud(bare));
    let line = format!("cloud register-pair --moving {} --fixed {}", id(2), id(3));
    assert_eq!(cli(&mut p, &line).unwrap_err().code, "scan.cloud.no_normals");
    assert_eq!(p.journal, before);
}

/// Scans of two frames need a start pose, and partial normals are used and turned along.
#[test]
fn an_alignment_or_transform_maps_between_frames() {
    let scans = [wavy(0., 1), wavy(0.01, 2)];
    let off = motion([0., 0., 1.], 90f64.to_radians(), [0.; 3], [0.1, 0.2, 0.3]);
    let (mut p, truth) = project(&scans, off, 0.);
    let other = FrameRef::from_bytes([9; 16]);
    for (k, frame) in [(1, FRAME), (2, other)] {
        let mut attrs = p.cloud(id(k)).unwrap().data.attributes().clone();
        let n = attrs.normal.take().unwrap();
        let data = PointCloud::new(frame, p.cloud(id(k)).unwrap().data.buffer().clone(), attrs).unwrap();
        let vectors = (0..n[0].len()).map(|i| (i % 50 != 0).then(|| [n[0][i], n[1][i], n[2][i]])).collect();
        let mut c = Cloud::new(data);
        c.sparse = Some(Normals::from_vectors(&c.data, vectors).unwrap().into());
        p.elements.insert(id(k), Element::Cloud(Box::new(c)));
    }
    let start = p.clone();
    let pair = format!("cloud register-pair --moving {} --fixed {}", id(2), id(1));
    assert_eq!(cli(&mut p, &pair).unwrap_err().code, "geo.frame.mismatch");
    assert!(p.journal.is_empty());
    // A quarter turn back, 0.1 mm off.
    let back = motion([0., 0., -1.], 90f64.to_radians(), [0.; 3], [-0.2, 0.1, -0.3001]);
    let (r, t) = (back.r(), back.t());
    let matrix: Vec<String> =
        (0..3).flat_map(|i| [r[i][0], r[i][1], r[i][2], t[i]]).chain([0., 0., 0., 1.]).map(|v| v.to_string()).collect();
    let mut placed = vec![cli(&mut p, &format!("{pair} --transform {}", matrix.join(","))).unwrap().0[0]];
    let to_fixed = Element::Alignment { from: other, to: FRAME, pose: back };
    p.elements.insert(id(7), to_fixed.clone());
    p.elements.insert(id(8), Element::Alignment { from: FRAME, to: other, pose: back });
    placed.push(cli(&mut p, &format!("{pair} --alignment {}", id(7))).unwrap().0[0]);
    assert_eq!(cli(&mut p, &format!("{pair} --alignment {}", id(8))).unwrap_err().code, "geo.frame.mismatch");
    for k in placed {
        let c = p.cloud(k).unwrap();
        assert_eq!(c.data.frame(), FRAME);
        let q = c.data.point(77).unwrap();
        assert!((0..3).all(|k| (q[k] - truth[77][k]).abs() < 5e-6), "{q:?} {:?}", truth[77]);
        let n = c.sparse.as_ref().unwrap();
        assert!(
            n.vectors[50].is_none() && (0..3).all(|k| (n.vectors[77].unwrap()[k] - scans[1].1[77][k]).abs() < 1e-3)
        );
    }
    let mut fresh = start;
    fresh.elements.insert(id(7), to_fixed);
    fresh.elements.insert(id(8), p.elements[&id(8)].clone());
    replays(&p, fresh);
}
