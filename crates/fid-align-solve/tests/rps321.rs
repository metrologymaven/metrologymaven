//! Acceptance tests for `ALN.RPS.CLASSIC` solver in `fid-align-solve` (`REQ-001`..`REQ-007`,
//! `AC-1`..`AC-5`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_align_solve::{
    solve_321_elements, solve_321_three_points, Rps321Error, Rps321Tolerances, RpsElement, SignedAxis,
};

fn fixture_text() -> String {
    let path = format!("{}/fixtures/aln/rps/block_321.json", fid_testkit::WORKSPACE_ROOT);
    std::fs::read_to_string(path).unwrap()
}

/// Extracts all floating-point numbers appearing after `"key":` up to the closing bracket/brace
/// of that field in our structured fixture JSON.
fn extract_floats_after(text: &str, key: &str, count: usize) -> Vec<f64> {
    let needle = format!("\"{key}\":");
    let start = text.find(&needle).unwrap_or_else(|| panic!("missing key {key}")) + needle.len();
    let mut out = Vec::with_capacity(count);
    let bytes = text.as_bytes();
    let mut i = start;
    while i < bytes.len() && out.len() < count {
        let b = bytes[i];
        if b == b'-' || b.is_ascii_digit() {
            let mut j = i + 1;
            while j < bytes.len()
                && (bytes[j].is_ascii_digit()
                    || bytes[j] == b'.'
                    || bytes[j] == b'e'
                    || bytes[j] == b'E'
                    || bytes[j] == b'+'
                    || bytes[j] == b'-')
            {
                j += 1;
            }
            if let Ok(v) = text[i..j].parse::<f64>() {
                out.push(v);
            }
            i = j;
        } else {
            i += 1;
        }
    }
    assert_eq!(out.len(), count, "expected {count} floats after {key}");
    out
}

fn mat3(v: &[f64]) -> [[f64; 3]; 3] {
    [[v[0], v[1], v[2]], [v[3], v[4], v[5]], [v[6], v[7], v[8]]]
}

fn vec3(v: &[f64]) -> [f64; 3] {
    [v[0], v[1], v[2]]
}

fn det3(r: &[[f64; 3]; 3]) -> f64 {
    r[0][0] * (r[1][1] * r[2][2] - r[1][2] * r[2][1]) - r[0][1] * (r[1][0] * r[2][2] - r[1][2] * r[2][0])
        + r[0][2] * (r[1][0] * r[2][1] - r[1][1] * r[2][0])
}

fn apply(r: &[[f64; 3]; 3], t: [f64; 3], p: [f64; 3]) -> [f64; 3] {
    [
        r[0][0] * p[0] + r[0][1] * p[1] + r[0][2] * p[2] + t[0],
        r[1][0] * p[0] + r[1][1] * p[1] + r[1][2] * p[2] + t[1],
        r[2][0] * p[0] + r[2][1] * p[1] + r[2][2] * p[2] + t[2],
    ]
}

fn dist(a: [f64; 3], b: [f64; 3]) -> f64 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    (dx * dx + dy * dy + dz * dz).sqrt()
}

fn fixture_elements(text: &str) -> (RpsElement, RpsElement, RpsElement) {
    let top = extract_floats_after(text, "top_plane", 6);
    let front = extract_floats_after(text, "front_line", 6);
    let end = extract_floats_after(text, "end_point", 3);
    (
        RpsElement::Plane { point: vec3(&top[0..3]), normal: vec3(&top[3..6]) },
        RpsElement::Line { point: vec3(&front[0..3]), direction: vec3(&front[3..6]) },
        RpsElement::Point { position: vec3(&end[0..3]) },
    )
}

#[test]
fn ac1_and_ac2_block_321_poses_and_determinant() {
    let text = fixture_text();
    let (top, front, end) = fixture_elements(&text);
    let corners_part = extract_floats_after(&text, "corners_part", 24);
    let corners_world = extract_floats_after(&text, "corners_world", 24);
    let exp_zx = extract_floats_after(&text, "expected_zx", 12);
    let exp_y_negx = extract_floats_after(&text, "expected_y_negx", 12);

    // AC-1: default +Z primary, +X secondary.
    let sol_zx =
        solve_321_elements(&top, &front, &end, SignedAxis::PosZ, SignedAxis::PosX, Rps321Tolerances::default())
            .unwrap();
    let r = sol_zx.transform.r();
    let t = sol_zx.transform.t();
    assert!((det3(&r) - 1.0).abs() <= 1e-15, "det = {}", det3(&r));
    let exp_r = mat3(&exp_zx[0..9]);
    let exp_t = vec3(&exp_zx[9..12]);
    for i in 0..3 {
        assert!((t[i] - exp_t[i]).abs() <= 1e-12);
        for j in 0..3 {
            assert!((r[i][j] - exp_r[i][j]).abs() <= 1e-12);
        }
    }
    for k in 0..8 {
        let pw = vec3(&corners_world[3 * k..3 * k + 3]);
        let pp = vec3(&corners_part[3 * k..3 * k + 3]);
        let got = apply(&r, t, pw);
        assert!(dist(got, pp) <= 1e-12, "corner {k} error {}", dist(got, pp));
    }

    // AC-2: primary +Y, secondary -X.
    let sol_ynx =
        solve_321_elements(&top, &front, &end, SignedAxis::PosY, SignedAxis::NegX, Rps321Tolerances::default())
            .unwrap();
    let r2 = sol_ynx.transform.r();
    let t2 = sol_ynx.transform.t();
    assert!((det3(&r2) - 1.0).abs() <= 1e-15);
    let exp_r2 = mat3(&exp_y_negx[0..9]);
    let exp_t2 = vec3(&exp_y_negx[9..12]);
    for k in 0..8 {
        let pw = vec3(&corners_world[3 * k..3 * k + 3]);
        let got = apply(&r2, t2, pw);
        let want = apply(&exp_r2, exp_t2, pw);
        assert!(dist(got, want) <= 1e-12, "AC-2 corner {k} error {}", dist(got, want));
    }
}

#[test]
fn ac3_ac4_and_req_errors() {
    let text = fixture_text();
    let (top, front, end) = fixture_elements(&text);
    let tol = Rps321Tolerances::default();

    // REQ-003: same axis (regardless of sign) -> invalid_axis_assignment.
    let err = solve_321_elements(&top, &front, &end, SignedAxis::PosZ, SignedAxis::NegZ, tol).unwrap_err();
    assert_eq!(err.code(), "invalid_axis_assignment");

    // AC-3: secondary line parallel to primary normal.
    let top_n = match top {
        RpsElement::Plane { normal, .. } => normal,
        _ => unreachable!(),
    };
    let parallel_line = RpsElement::Line { point: [0.0, 0.0, 0.0], direction: top_n };
    let err = solve_321_elements(&top, &parallel_line, &end, SignedAxis::PosZ, SignedAxis::PosX, tol).unwrap_err();
    assert_eq!(err.code(), "secondary_parallel_to_primary");

    // Antiparallel secondary also rejected.
    let antiparallel = RpsElement::Line { point: [0.0, 0.0, 0.0], direction: [-top_n[0], -top_n[1], -top_n[2]] };
    let err = solve_321_elements(&top, &antiparallel, &end, SignedAxis::PosZ, SignedAxis::PosX, tol).unwrap_err();
    assert_eq!(err.code(), "secondary_parallel_to_primary");

    // AC-4: tertiary point lying on the secondary line.
    let on_front = RpsElement::Point { position: front.locus_point() };
    let err = solve_321_elements(&top, &front, &on_front, SignedAxis::PosZ, SignedAxis::PosX, tol).unwrap_err();
    assert_eq!(err.code(), "tertiary_on_secondary");

    // No direction on primary/secondary point or sphere.
    let pt = RpsElement::Point { position: [0.0, 0.0, 0.0] };
    let err = solve_321_elements(&pt, &front, &end, SignedAxis::PosZ, SignedAxis::PosX, tol).unwrap_err();
    assert_eq!(err.code(), "no_direction");
    let sph = RpsElement::Sphere { center: [0.0, 0.0, 0.0] };
    let err = solve_321_elements(&top, &sph, &end, SignedAxis::PosZ, SignedAxis::PosX, tol).unwrap_err();
    assert_eq!(err.code(), "no_direction");

    // NaN input rejected.
    let bad = RpsElement::Point { position: [f64::NAN, 0.0, 0.0] };
    let err = solve_321_elements(&top, &front, &bad, SignedAxis::PosZ, SignedAxis::PosX, tol).unwrap_err();
    assert_eq!(err, Rps321Error::NanInput);
}

#[test]
fn ac5_three_points_and_collinear_error() {
    let text = fixture_text();
    let pts = extract_floats_after(&text, "three_points_world", 9);
    let corners_part = extract_floats_after(&text, "corners_part", 24);
    let corners_world = extract_floats_after(&text, "corners_world", 24);
    let p3 = [vec3(&pts[0..3]), vec3(&pts[3..6]), vec3(&pts[6..9])];

    let sol = solve_321_three_points(p3, SignedAxis::PosX, SignedAxis::PosY, Rps321Tolerances::default()).unwrap();
    let r = sol.transform.r();
    let t = sol.transform.t();
    assert!((det3(&r) - 1.0).abs() <= 1e-15);
    for k in 0..8 {
        let pw = vec3(&corners_world[3 * k..3 * k + 3]);
        let pp = vec3(&corners_part[3 * k..3 * k + 3]);
        assert!(dist(apply(&r, t, pw), pp) <= 1e-12);
    }

    // Collinear points fail with `collinear_points`.
    let col = [[0.0, 0.0, 0.0], [1.0, 2.0, 3.0], [2.0, 4.0, 6.0 + 1e-9]];
    let err = solve_321_three_points(col, SignedAxis::PosX, SignedAxis::PosY, Rps321Tolerances::default()).unwrap_err();
    assert_eq!(err.code(), "collinear_points");
}

#[test]
fn supports_cylinder_cone_circle_and_sphere_elements() {
    let cyl = RpsElement::Cylinder { point: [0.0, 0.0, 0.05], axis: [0.0, 0.0, 1.0] };
    let cone = RpsElement::Cone { point: [0.0, 0.02, 0.0], axis: [1.0, 0.0, 0.0] };
    let sph = RpsElement::Sphere { center: [0.03, 0.10, 0.0] };
    let sol =
        solve_321_elements(&cyl, &cone, &sph, SignedAxis::PosZ, SignedAxis::PosX, Rps321Tolerances::default()).unwrap();
    // The origin is on the axis of the cylinder, at the height of the sphere. Version 1.0.0 gave (0.03, 0.02, 0.05), with
    // the height at which the cylinder was probed, and passed over the place of its axis.
    assert!(dist(sol.origin_world, [0.0, 0.0, 0.0]) <= 1e-15);

    let circle = RpsElement::Circle { center: [0.0, 0.0, 0.05], normal: [0.0, 0.0, 1.0] };
    let sol2 =
        solve_321_elements(&circle, &cone, &sph, SignedAxis::PosZ, SignedAxis::PosX, Rps321Tolerances::default())
            .unwrap();
    assert!(dist(sol2.origin_world, [0.03, 0.02, 0.05]) <= 1e-15);
}

/// A generator of numbers in -1..1 (splitmix64).
struct Dice(u64);
impl Dice {
    fn side(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        2.0 * ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64 - 1.0
    }
    fn vec(&mut self, size: f64) -> [f64; 3] {
        [self.side() * size, self.side() * size, self.side() * size]
    }
    /// A rotation: a random unit quaternion.
    fn turn(&mut self) -> [[f64; 3]; 3] {
        let q = [self.side(), self.side(), self.side(), self.side()];
        let n = q.iter().map(|x| x * x).sum::<f64>().sqrt();
        let [w, x, y, z] = q.map(|v| v / n);
        [
            [1. - 2. * (y * y + z * z), 2. * (x * y - w * z), 2. * (x * z + w * y)],
            [2. * (x * y + w * z), 1. - 2. * (x * x + z * z), 2. * (y * z - w * x)],
            [2. * (x * z - w * y), 2. * (y * z + w * x), 1. - 2. * (x * x + y * y)],
        ]
    }
}

/// An element of the part, anywhere that its shape allows it to be probed: in the plane through the origin across
/// `axis`, on the line along `axis`, or a point with the free coordinates at random.
fn probed(d: &mut Dice, kind: &str, axis: usize, free: &[usize]) -> RpsElement {
    let mut p = [0.0; 3];
    let mut n = [0.0; 3];
    n[axis] = 1.0;
    let open: Vec<usize> = match kind {
        "plane" => (0..3).filter(|k| *k != axis).collect(),
        "line" | "cylinder" | "cone" => free.iter().copied().chain([axis]).collect(),
        _ => free.to_vec(),
    };
    for k in open {
        p[k] = 0.08 * d.side() + 0.05;
    }
    match kind {
        "plane" => RpsElement::Plane { point: p, normal: n },
        "line" => RpsElement::Line { point: p, direction: n },
        "cylinder" => RpsElement::Cylinder { point: p, axis: n },
        "cone" => RpsElement::Cone { point: p, axis: n },
        "circle" => RpsElement::Circle { center: p, normal: n },
        "sphere" => RpsElement::Sphere { center: p },
        _ => RpsElement::Point { position: p },
    }
}
/// The element where the part lies: `r` times it, plus `t`.
fn moved(e: RpsElement, r: &[[f64; 3]; 3], t: [f64; 3]) -> RpsElement {
    let at = |p| apply(r, t, p);
    let to = |v| apply(r, [0.0; 3], v);
    match e {
        RpsElement::Plane { point, normal } => RpsElement::Plane { point: at(point), normal: to(normal) },
        RpsElement::Line { point, direction } => RpsElement::Line { point: at(point), direction: to(direction) },
        RpsElement::Cylinder { point, axis } => RpsElement::Cylinder { point: at(point), axis: to(axis) },
        RpsElement::Cone { point, axis } => RpsElement::Cone { point: at(point), axis: to(axis) },
        RpsElement::Circle { center, normal } => RpsElement::Circle { center: at(center), normal: to(normal) },
        RpsElement::Point { position } => RpsElement::Point { position: at(position) },
        RpsElement::Sphere { center } => RpsElement::Sphere { center: at(center) },
    }
}

/// The part frame does not depend on where an element was probed, for every mix of them. The frame is planted: Z from the
/// primary, X from the secondary, and every element passes through the origin in the directions that it fixes.
#[test]
fn the_origin_is_where_the_elements_meet_for_every_mix() {
    let (mut d, mut n) = (Dice(321), 0);
    let mut check = |d: &mut Dice, what: &str, e: [RpsElement; 3]| {
        let (r, t) = (d.turn(), d.vec(0.3));
        let e = e.map(|e| moved(e, &r, t));
        let tol = Rps321Tolerances::default();
        let s = solve_321_elements(&e[0], &e[1], &e[2], SignedAxis::PosZ, SignedAxis::PosX, tol)
            .unwrap_or_else(|x| panic!("{what}: {x}"));
        for corner in [[0.0; 3], [0.1, 0.0, 0.0], [0.0, 0.1, 0.0], [0.0, 0.0, 0.1]] {
            let back = apply(&s.transform.r(), s.transform.t(), apply(&r, t, corner));
            assert!(dist(back, corner) < 1e-14, "{what}: {corner:?} at {back:?}");
        }
        assert!(s.report.stats().max_abs().unwrap().value() < 1e-15);
        n += 1;
    };
    let lines = ["line", "cylinder", "cone"];
    let points = ["point", "sphere", "circle"];
    for _ in 0..8 {
        for first in ["plane", "circle"] {
            // The circle lies in the face Z = 0, anywhere.
            let one = |d: &mut Dice| probed(d, first, 2, &[0, 1]);
            // A plane gives X, so that Y is left; an axis along X, or a circle across it, gives Y, so that X is left.
            for second in ["plane", "line", "cylinder", "cone", "circle"] {
                let (left, two) = if second == "plane" { (1, vec![1, 2]) } else { (0, vec![0, 2]) };
                let given = 1 - left;
                for third in ["plane", "line", "cylinder", "cone", "point", "sphere", "circle"] {
                    let what = format!("{first} {second} {third}");
                    let a = one(&mut d);
                    let b = probed(&mut d, second, 0, &two);
                    if lines.contains(&third) {
                        // Down through the face, and along it.
                        let c = probed(&mut d, third, 2, &[given]);
                        check(&mut d, &format!("{what} down"), [a, b, c]);
                        let c = probed(&mut d, third, given, &[2]);
                        check(&mut d, &format!("{what} along"), [a, b, c]);
                    } else {
                        let free = if points.contains(&third) { vec![given, 2] } else { vec![] };
                        let c = probed(&mut d, third, left, &free);
                        check(&mut d, &what, [a, b, c]);
                    }
                }
            }
        }
        for first in lines {
            // The origin is on the axis; the secondary turns the frame only, and the tertiary gives the height.
            for second in ["plane", "line", "cylinder", "circle"] {
                for third in ["plane", "line", "cylinder", "point", "sphere", "circle"] {
                    let a = probed(&mut d, first, 2, &[]);
                    let mut b = probed(&mut d, second, 0, &[1, 2]);
                    if let RpsElement::Plane { point, .. } = &mut b {
                        point[0] = 0.03 * d.side();
                    }
                    let c = if lines.contains(&third) {
                        probed(&mut d, third, 1, &[])
                    } else {
                        probed(&mut d, third, 2, &[0, 1])
                    };
                    check(&mut d, &format!("{first} {second} {third}"), [a, b, c]);
                }
            }
        }
    }
    assert_eq!(n, 8 * (2 * 5 * 10 + 3 * 4 * 6));
}

/// The case of the review: a block with its top at Z = 6, its front at Y = 0 and its end at X = 80, in mm, whose faces
/// were probed in part. The corner is (80, 0, 6) wherever that was. Also where the faces are not at right angles.
#[test]
fn three_planes_meet_in_their_corner() {
    let mm = |p: [f64; 3]| p.map(|x| x * 1e-3);
    let solve = |p: [RpsElement; 3]| {
        let tol = Rps321Tolerances::default();
        solve_321_elements(&p[0], &p[1], &p[2], SignedAxis::PosZ, SignedAxis::NegY, tol)
    };
    let plane = |point, normal| RpsElement::Plane { point: mm(point), normal };
    for front in [40.0, 20.0, 5.0] {
        let top = plane([40.0, 25.0, 6.0], [0.0, 0.0, 1.0]);
        let s = solve([top, plane([front, 0.0, 3.0], [0.0, -1.0, 0.0]), plane([80.0, 11.0, 2.0], [1.0, 0.0, 0.0])]);
        assert!(dist(s.unwrap().origin_world, mm([80.0, 0.0, 6.0])) < 1e-15, "{front}");
    }
    // Planes through a corner that was chosen, at random angles.
    let mut d = Dice(7);
    for _ in 0..200 {
        let (corner, tilt) = (d.vec(100.0), 0.3);
        let mut face = |axis: usize| {
            let mut n = d.vec(tilt);
            n[axis] = 1.0;
            // Anywhere in it: a step across its normal.
            let v = d.vec(50.0);
            let along = (v[0] * n[0] + v[1] * n[1] + v[2] * n[2]) / (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]);
            plane(std::array::from_fn(|k| corner[k] + v[k] - along * n[k]), n)
        };
        let s = solve([face(2), face(1), face(0)]).unwrap();
        assert!(dist(s.origin_world, mm(corner)) < 1e-15, "{:?} {corner:?}", s.origin_world);
    }
    // One that runs along what is left fixes nothing, and is refused.
    let top = plane([0.0; 3], [0.0, 0.0, 1.0]);
    let front = plane([0.0; 3], [0.0, 1.0, 0.0]);
    let line = RpsElement::Line { point: [0.0, 0.0, 0.0], direction: [1.0, 0.0, 0.0] };
    for third in [plane([1.0; 3], [0.0, 1.0, 0.0]), plane([1.0; 3], [0.0, 1.0, 1.0]), line] {
        assert_eq!(solve([top, front, third]).unwrap_err().code(), "tertiary_fixes_nothing");
    }
}
