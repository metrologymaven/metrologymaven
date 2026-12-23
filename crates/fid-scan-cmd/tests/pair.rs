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
/// `noise` from `seed` along their normals. Returns it with the points of scan 2 where they belong.
fn project(scans: &[(Vec<V3>, Vec<V3>)], off: Rigid, noise: f64, seed: u64) -> (Project, Vec<V3>) {
    let mut rng = Rng(seed);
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

/// `size` points of a scan from `x0` about `step` apart, of the part z = `a` sin(x/6 mm) cos(y/5 mm).
fn bumpy(x0: f64, a: f64, step: f64, size: [usize; 2], seed: u64) -> (Vec<V3>, Vec<V3>) {
    let mut rng = Rng(seed);
    let (mut points, mut normals) = (Vec::new(), Vec::new());
    for i in 0..size[0] * size[1] {
        let x = x0 + step * ((i % size[0]) as f64 + 0.4 * (rng.uniform() - 0.5));
        let y = step * ((i / size[0]) as f64 + 0.4 * (rng.uniform() - 0.5));
        let (u, v) = (x / 0.006, y / 0.005);
        let slope = [a / 0.006 * u.cos() * v.cos(), -a / 0.005 * u.sin() * v.sin()];
        let len = (slope[0] * slope[0] + slope[1] * slope[1] + 1.).sqrt();
        points.push([x, y, a * u.sin() * v.cos()]);
        normals.push([-slope[0] / len, -slope[1] / len, 1. / len]);
    }
    (points, normals)
}
/// A 30 mm by 20 mm scan from `x0` with about 0.2 mm between points.
fn wavy(x0: f64, seed: u64) -> (Vec<V3>, Vec<V3>) {
    bumpy(x0, 0.0015, 0.0002, [151, 101], seed)
}
/// `two_scans_relief`: the design is in `fixtures/scan/reg/two_scans_relief.py`, which also computes
/// the uncertainty of its pose.
fn relief() -> [(Vec<V3>, Vec<V3>); 2] {
    [(0., 71), (0.078, 72)].map(|(x0, seed)| bumpy(x0, 0.004, 0.00025, [481, 321], seed))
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
    let (mut p, truth) = project(&scans, off, 0., 77);
    let start = p.clone();
    let line = format!(
        "cloud register-pair --moving {} --fixed {} --metric point_to_plane --max-corr-distance 3mm --overlap-distance 1mm --json",
        id(2),
        id(1)
    );
    let (made, report) = cli(&mut p, &line).unwrap();
    assert_eq!((made.len(), p.elements.len()), (2, 4));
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
    // The same in numbers that people can read: one scan was turned back by 2 degrees.
    let fit = field(&report, "fit");
    let read = &list(field(fit, "pairs"))[0];
    assert_eq!(num(field(read, "overlap")), 121. / 187.);
    assert_eq!(num(field(read, "rms")), metres(field(pair, "rms")));
    assert_eq!(num(field(read, "max")), metres(field(pair, "max_abs")));
    let mut turned: Vec<f64> = list(field(fit, "scans")).iter().map(|s| num(field(s, "turned"))).collect();
    turned.sort_unstable_by(f64::total_cmp);
    assert!(turned[0] == 0. && (turned[1] - 2f64.to_radians()).abs() < 1e-9, "{turned:?}");
    // Its shallow quadratic surface hardly fixes a shift that a tilt makes up for.
    assert!(num(field(&report, "condition_number")) > 1e5);
    let weak = fid_canon::CValue::Arr(vec![fid_canon::CValue::Str("weak_pose".into())]);
    assert_eq!(field(&report, "warnings"), &weak);
    assert!(num(field(&report, "leverage")) > 1e3);
    // In words with the direction: the scans lie nearly in the plane z = 0, so a shift in it is weak.
    let words = string(field(&report, "weakness")).to_string();
    assert!(words.starts_with("the scans hardly fix the pose: along ("), "{words}");
    let along: Vec<f64> = words.split(['(', ')']).nth(1).unwrap().split(", ").map(|v| v.parse().unwrap()).collect();
    assert!(along[2].abs() < 0.3, "{words}");
    let said = fid_canon::CValue::Arr(vec![fid_canon::CValue::Str("weak_pose".into()), fid_canon::CValue::Str(words)]);
    // The warning stays with both versions and reaches what is made from them.
    for k in &made {
        let fit = p.cloud(*k).unwrap().registration.as_ref().unwrap().fit.clone().unwrap();
        assert_eq!(fit.warnings, ["weak_pose"]);
    }
    let merged = cli(&mut p, &format!("cloud merge-clouds --clouds {} {}", made[0], made[1])).unwrap();
    assert_eq!(field(&merged.1, "registration_warnings"), &said);
    let line = format!(
        "mesh polygonize-scans --cloud {} --resolution 6mm --max-gap 12mm --overlap-distance 5mm --rule local_noise",
        merged.0[0]
    );
    assert_eq!(field(&cli(&mut p, &line).unwrap().1, "registration_warnings"), &said);
    // With the default distances of points this sparse the pose is wrong, and the warning says so.
    let line = format!("cloud register-pair --moving {} --fixed {}", id(2), id(1));
    let (made, report) = cli(&mut p, &line).unwrap();
    assert!(errors(&p, made[0], &truth, off).0 > 0.001);
    let both = ["weak_pose", "border_pairs"].map(|w| fid_canon::CValue::Str(w.into()));
    assert_eq!(field(&report, "warnings"), &fid_canon::CValue::Arr(both.into()));
    replays(&p, start);
}

#[test]
fn one_command_registers_two_noisy_scans() {
    let scans = relief();
    let off = motion([0.36, 0.48, 0.8], 2f64.to_radians(), mean(&scans[1].0), [0.0012, -0.0012, 0.001]);
    let (mut p, truth) = project(&scans, off, 1e-5, 71);
    let start = p.clone();
    let line = format!("cloud register-pair --moving {} --fixed {} --metric point_to_plane --json", id(2), id(1));
    let (made, report) = cli(&mut p, &line).unwrap();
    let (distance, angle) = errors(&p, made[0], &truth, off);
    assert!(distance < 5e-6 && angle < 2e-5, "{distance} {angle}");

    // Both scans are members of the group; the fixed one keeps its coordinates, both inputs are as before.
    let [m, f, fixed] = [made[0], made[1], id(1)].map(|k| p.cloud(k).unwrap());
    let marker = |c: &Cloud| c.registration.as_ref().unwrap().marker.clone();
    assert_eq!(marker(m).group_id(), marker(f).group_id());
    assert_eq!(marker(f).pose(), Rigid::IDENTITY);
    assert!((0..f.data.len()).all(|i| f.data.point(i) == fixed.data.point(i)));
    assert!(fixed.registration.is_none());
    for k in 1..=2 {
        assert_eq!(p.elements[&id(k)].digest(), start.elements[&id(k)].digest());
    }

    // The predicted uncertainty is that of the design at the far end of the moving scan: about 14 um of
    // residual with a pose that turns 3, 6 and 7 urad about the overlap, up to 0.11 m away.
    let predicted = num(field(&report, "pose_uncertainty_at_least"));
    assert!((0.5e-6..2e-6).contains(&predicted) && num(field(&report, "leverage")) < 0.2, "{predicted}");
    // From the point spacing: three times about 0.23 mm. The first run looked further.
    assert!((0.0006..0.0008).contains(&num(field(&report, "overlap_distance"))), "{report:?}");
    assert_eq!(num(field(&report, "max_corr_distance")), 0.005);
    // The scans share about a third of their area.
    let doubt = vec![fid_canon::CValue::Str("border_pairs".into())];
    assert_eq!(field(&report, "warnings"), &fid_canon::CValue::Arr(doubt));
    assert!(string(field(&report, "weakness")).contains("just outside the fixed one"));
    assert!(num(field(&report, "condition_number")) < 100.);
    let registration = field(&report, "registration");
    assert_eq!(string(field(registration, "algorithm_id")), "align.bestfit.point_to_plane@1.0.0");
    let pair = &list(field(registration, "pairs"))[0];
    assert!((0.3..0.4).contains(&metres(field(pair, "overlap"))));
    // Both scans are noisy, so a residual has 1.4 times the noise of one.
    assert!((1e-5..2e-5).contains(&metres(field(pair, "rms"))));
    replays(&p, start);
}

#[test]
fn what_does_not_converge_or_fit_makes_nothing() {
    let scans = [wavy(0., 1), wavy(0.01, 2)];
    let off = motion([0., 0., 1.], 5f64.to_radians(), mean(&scans[1].0), [0.; 3]);
    let (mut p, _) = project(&scans, off, 0., 77);
    let pair = format!("cloud register-pair --moving {} --fixed {}", id(2), id(1));
    let once = format!("{pair} --max-iterations 1 --max-corr-distance 3mm");
    let (made, report) = cli(&mut p, &once).unwrap();
    assert!(made.is_empty() && p.elements.len() == 2);
    assert_eq!(string(field(field(&report, "registration"), "status")), "not_converged");
    let made = cli(&mut p, &format!("{once} --accept-not-converged")).unwrap().0;
    assert_eq!(p.cloud(made[0]).unwrap().registration.as_ref().unwrap().marker.status().as_str(), "not_converged");

    let before = p.journal.clone();
    let mut fail = |line: String| cli(&mut p, &line).unwrap_err().code;
    assert_eq!(fail(format!("{pair} --rotation 1,0,0,0,1,0,0,0,2")), "geo.frame.not_rigid");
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
fn an_alignment_or_a_pose_maps_between_frames() {
    let scans = [wavy(0., 1), wavy(0.01, 2)];
    let off = motion([0., 0., 1.], 90f64.to_radians(), [0.; 3], [0.1, 0.2, 0.3]);
    let (mut p, truth) = project(&scans, off, 0., 77);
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
    let join = |v: &[f64]| v.iter().map(f64::to_string).collect::<Vec<_>>().join(",");
    let start_at = format!("--rotation {} --translation {}", join(r.as_flattened()), join(&t));
    let mut placed = vec![cli(&mut p, &format!("{pair} {start_at}")).unwrap().0[0]];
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

/// A thin plate: many points on its top, a few on its ends. With a part of the points only, too few hold it along x.
#[test]
fn a_direction_that_few_points_hold_is_named() {
    let (mut points, mut normals) = (Vec::new(), Vec::new());
    let mut add = |q: V3, n: V3| (points.push(q), normals.push(n));
    for (i, j) in (0..100).flat_map(|i| (0..100).map(move |j| (f64::from(i), f64::from(j)))) {
        add([4e-4 * i, 4e-4 * j, 0.], [0., 0., 1.]);
    }
    for (end, k) in (0..150).flat_map(|k| [(-1., f64::from(k)), (1., f64::from(k))]) {
        add([0.02 + end * 0.0201, 2.6e-4 * k, -1e-4], [end, 0., 0.]);
        for row in [-1e-4, -2e-4, -3e-4] {
            add([2.6e-4 * k, 0.02 + end * 0.0201, row], [0., end, 0.]);
        }
    }
    for turn in [0., 0.7] {
        let m = Transform::Rigid(motion([0., 0., 1.], turn, [0.; 3], [0.; 3]));
        let put: Vec<V3> = points.iter().map(|q| m.apply_point(q).unwrap()).collect();
        let faces: Vec<V3> = normals.iter().map(|n| m.apply_dir(n).unwrap()).collect();
        let mut p = Project::default();
        p.elements.insert(id(1), oriented(&put, &faces));
        let off = Transform::Rigid(motion([0.6, 0., 0.8], 0.001, [0.; 3], [5e-5, 3e-5, 1e-5]));
        let moved: Vec<V3> = put.iter().map(|q| off.apply_point(q).unwrap()).collect();
        let faces: Vec<V3> = faces.iter().map(|n| off.apply_dir(n).unwrap()).collect();
        p.elements.insert(id(2), oriented(&moved, &faces));
        let line = format!("cloud register-pair --moving {} --fixed {}", id(2), id(1));
        let warned =
            |report: &fid_canon::CValue| list(field(report, "warnings")).iter().any(|w| string(w) == "few_points_hold");
        let (_, report) = cli(&mut p, &line).unwrap();
        assert!(!warned(&report), "{report:?}");
        let (_, report) = cli(&mut p, &format!("{line} --max-samples 2500")).unwrap();
        assert!(warned(&report), "{report:?}");
        let words = string(field(&report, "weakness")).to_owned();
        let along: Vec<f64> = words.split(['(', ')']).nth(1).unwrap().split(", ").map(|v| v.parse().unwrap()).collect();
        assert!((along[0] - turn.cos()).abs() < 0.02 && (along[1] - turn.sin()).abs() < 0.02, "{words}");
        assert!(words.contains("--max-samples"), "{words}");
    }
}
