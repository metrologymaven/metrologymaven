//! Acceptance tests of `KRN.CONS.DERIV.SECT.MODEL`. Frames, canonical branches and digests come from
//! `fixtures/cons/make_sect_model_fixtures.py`, which works with exact rational and 50-digit decimal
//! arithmetic and does not use this crate. The digests are pinned, so another target that gives other
//! bits fails the same tests.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_construct::contract::{ConstructError, ConstructParams, Measure, QuantityKind, UndefinedReason};
use fid_construct::deriv_sect::{
    canonicalize_branches, check_chord_ratio, check_graze_angle, eval_error, fit_error, invert_error,
    plane_misses_surface, trim_error, SectionBranch, SectionParams, SectionPlane, SectionResult,
};
use fid_fit::contract::{FitError, FittedFeature};
use fid_geo_cad::TrimError;
use fid_geo_nurbs::{EvalError, InvertError};
use fid_num::NumError;

const PLANES: &str = include_str!("../../../fixtures/cons/sect-model-v1/planes.tsv");
const BRANCHES: &str = include_str!("../../../fixtures/cons/sect-model-v1/branches.txt");

type V3 = [f64; 3];

fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn three(s: &str) -> V3 {
    s.split(' ').map(|x| x.parse().unwrap()).collect::<Vec<f64>>().try_into().unwrap()
}
fn reason(e: ConstructError) -> UndefinedReason {
    let ConstructError::Undefined { reason } = e else { panic!("{e:?}") };
    reason
}

#[test]
fn frames_keep_the_direction_of_the_normal() {
    for line in PLANES.lines().filter(|l| !l.starts_with('#')) {
        let cells: Vec<&str> = line.split('\t').collect();
        let normal = three(cells[0]);
        let reference = (cells[1] != "-").then(|| three(cells[1]));
        let p = SectionPlane::new([0.1, 0.2, 0.3], normal, reference).unwrap();
        for (axis, want) in [p.normal(), p.u_axis(), p.v_axis()].into_iter().zip(&cells[2..]) {
            let want = three(want);
            assert!((0..3).all(|k| (axis[k] - want[k]).abs() <= 4e-16), "{line}: {axis:?}");
        }
        assert!(dot(p.normal(), normal) > 0.);
        let (u, v, n) = (p.u_axis(), p.v_axis(), p.normal());
        for x in [dot(u, v), dot(u, n), dot(v, n), dot(u, u) - 1., dot(v, v) - 1., dot(n, n) - 1.] {
            assert!(x.abs() <= 1e-15, "{x}");
        }
        let cross = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
        assert!((dot(cross, n) - 1.).abs() <= 1e-15);
        let back = p.project_to_2d(p.unproject_from_2d([0.7, -0.4]).unwrap()).unwrap();
        assert!((back[0] - 0.7).abs() < 1e-15 && (back[1] + 0.4).abs() < 1e-15);
        assert!(p.distance(p.unproject_from_2d([3., 5.]).unwrap()).unwrap().abs() < 2e-15);
    }
}

#[test]
fn bad_planes_are_refused() {
    let new = |n, r| SectionPlane::new([0.; 3], n, r).unwrap_err();
    assert_eq!(reason(new([0.; 3], None)), UndefinedReason::ZeroLength);
    assert_eq!(reason(new([0., 0., 1.], Some([0.; 3]))), UndefinedReason::ZeroLength);
    for r in [[0.3, 0.6, 0.6], [-0.3, -0.6, -0.6], [1., 2., 2.]] {
        assert_eq!(reason(new([1. / 3., 2. / 3., 2. / 3.], Some(r))), UndefinedReason::Collinear, "{r:?}");
    }
    assert!(matches!(new([f64::NAN, 0., 1.], None), ConstructError::Num(NumError::NotANumber { .. })));
    assert!(matches!(new([0., 0., 1.], Some([f64::INFINITY, 0., 0.])), ConstructError::Num(NumError::Infinite { .. })));
    assert!(SectionPlane::new([f64::NAN; 3], [0., 0., 1.], None).is_err());
}

fn hex(s: &str) -> f64 {
    f64::from_bits(u64::from_str_radix(s, 16).unwrap())
}
fn branch(cells: &[&str]) -> SectionBranch {
    let numbers: Vec<f64> = cells[3].split(' ').map(hex).collect();
    let uv: Vec<[f64; 2]> = numbers.chunks(2).map(|c| [c[0], c[1]]).collect();
    SectionBranch {
        closed: cells[1] == "closed",
        xyz: uv.iter().map(|q| [q[0], q[1], 0.]).collect(),
        uv,
        source_ids: cells[2].split(' ').map(|x| x.parse().unwrap()).collect(),
    }
}
fn bits(b: &SectionBranch) -> (bool, Vec<u64>, Vec<u64>, &[u64]) {
    let all = |v: &[f64]| v.iter().map(|x| x.to_bits()).collect();
    (b.closed, all(b.uv.as_flattened()), all(b.xyz.as_flattened()), &b.source_ids)
}

#[test]
fn branches_take_one_direction_start_and_order() {
    let plane = SectionPlane::new([0.; 3], [0., 0., 1.], None).unwrap();
    let (mut given, mut wanted, mut cases) = (Vec::new(), Vec::new(), 0);
    let mut digests = Vec::new();
    for line in BRANCHES.lines().filter(|l| !l.starts_with('#')) {
        let cells: Vec<&str> = line.split('\t').collect();
        match cells[0] {
            "case" => (given, wanted) = (Vec::new(), Vec::new()),
            "in" => given.push(branch(&cells)),
            "out" => wanted.push(branch(&cells)),
            _ => {
                cases += 1;
                let result = SectionResult::new(plane, given.clone()).unwrap();
                assert_eq!(result.branches.len(), wanted.len());
                for (got, want) in result.branches.iter().zip(&wanted) {
                    assert_eq!(bits(got), bits(want));
                }
                assert_eq!(result.digest().as_str().trim_start_matches("sha256:"), cells[1]);
                digests.push(cells[1].to_string());
                // Any order, start and direction of the same curves gives the same bytes.
                let mut other = given.clone();
                other.reverse();
                for (k, b) in other.iter_mut().enumerate() {
                    b.uv.reverse();
                    b.xyz.reverse();
                    b.source_ids.reverse();
                    if b.closed {
                        // Segment i runs from vertex i to the next, so the last one stays last.
                        b.source_ids.rotate_left(1);
                        let by = k % b.uv.len();
                        b.uv.rotate_left(by);
                        b.xyz.rotate_left(by);
                        b.source_ids.rotate_left(by);
                    }
                }
                assert_eq!(SectionResult::new(plane, other).unwrap().canonical_bytes(), result.canonical_bytes());
            }
        }
    }
    assert_eq!(cases, 10);
    // The last two cases are one set in two orders.
    assert_eq!(digests[8], digests[9]);
}

#[test]
fn polylines_repeat_the_start_of_a_closed_branch_only() {
    let line = |b: &SectionBranch, plane: bool| {
        let f = if plane { b.to_plane_polyline() } else { b.to_world_polyline() };
        let FittedFeature::Polyline { vertices } = f else { panic!() };
        vertices
    };
    let mut b = SectionBranch {
        closed: true,
        uv: vec![[0., 0.], [1., 0.], [0., 1.]],
        xyz: vec![[5., 0., 0.], [6., 0., 0.], [5., 1., 0.]],
        source_ids: vec![1, 2, 3],
    };
    assert_eq!(line(&b, true), [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [0., 0., 0.]]);
    assert_eq!(line(&b, false), [[5., 0., 0.], [6., 0., 0.], [5., 1., 0.], [5., 0., 0.]]);
    b.closed = false;
    b.source_ids.pop();
    assert_eq!((line(&b, true).len(), line(&b, false).len()), (3, 3));
    b.source_ids.pop();
    assert!(canonicalize_branches(&mut [b]).is_err());
}

/// The same closed curve of the part turns the other way about the reversed normal.
#[test]
fn a_reversed_normal_reverses_closed_branches() {
    let corners: [V3; 4] = [[0., 0., 0.], [1., 0., 0.], [1., 1., 0.], [0., 1., 0.]];
    let run = |normal: V3| {
        let plane = SectionPlane::new([0.; 3], normal, Some([1., 0., 0.])).unwrap();
        let uv = corners.iter().map(|p| plane.project_to_2d(*p).unwrap()).collect();
        let b = SectionBranch { closed: true, uv, xyz: corners.to_vec(), source_ids: vec![0, 1, 2, 3] };
        SectionResult::new(plane, vec![b]).unwrap().branches.remove(0)
    };
    let (up, down) = (run([0., 0., 1.]), run([0., 0., -1.]));
    let around = |b: &SectionBranch| -> f64 {
        (0..4).map(|i| (b.xyz[i], b.xyz[(i + 1) % 4])).map(|(p, q)| p[0] * q[1] - q[0] * p[1]).sum()
    };
    assert_eq!((around(&up), around(&down)), (2., -2.));
}

#[test]
fn a_miss_has_its_own_reason() {
    assert_eq!(reason(plane_misses_surface()).as_str(), "plane_misses_surface");
    let all: Vec<&str> = UndefinedReason::ALL.iter().map(|r| r.as_str()).collect();
    let want = "parallel coincident collinear zero_length no_intersection skew not_supported not_parallel unknown_face unknown_edge no_curve plane_misses_surface";
    assert_eq!(all.join(" "), want);
}

#[test]
fn conditions_and_parameters_are_checked() {
    let Err(ConstructError::IllConditioned(c)) = check_graze_angle(1e-5, 1e-3) else { panic!() };
    assert_eq!((c.measure(), c.value(), c.threshold()), (Measure::Angle, 1e-5, 1e-3));
    let Err(ConstructError::IllConditioned(c)) = check_chord_ratio(1e-6, 2e-6) else { panic!() };
    assert_eq!((c.measure(), c.value(), c.threshold()), (Measure::Ratio, 0.5, 1.));
    assert!(check_chord_ratio(1e-6, 1e-6).is_ok() && check_chord_ratio(1e-6, 0.).is_ok());

    let full = SectionParams::default_construct_params().unwrap();
    let p = SectionParams::from_construct_params(&full, 1.).unwrap();
    assert_eq!(
        (p.chord_tol_m(), p.graze_angle_rad(), p.distance_threshold_m(), p.max_bisect_depth()),
        (1e-6, 1e-3, 1e-6, 30)
    );
    assert_eq!(SectionParams::new(1e-6, 1e-3, 1e-6, 30, 1.).unwrap(), p);
    assert_eq!(p.params().digest(), full.digest());

    let bare = |angle| ConstructParams::new(angle, 1e-6).unwrap();
    let chord = |p: ConstructParams, v| p.with("chord_tol_m", QuantityKind::Length, v).unwrap();
    let depth = |p: ConstructParams, v| p.with("max_bisect_depth", QuantityKind::Count, v).unwrap();
    let read = |p: &ConstructParams, scale| SectionParams::from_construct_params(p, scale).unwrap_err();
    assert_eq!(read(&depth(bare(1e-3), 5.), 1.), ConstructError::MissingParam { name: "chord_tol_m" });
    assert_eq!(read(&chord(bare(1e-3), 1e-6), 1.), ConstructError::MissingParam { name: "max_bisect_depth" });
    let angle = bare(1e-3).with("chord_tol_m", QuantityKind::Angle, 1e-6).unwrap();
    assert_eq!(read(&depth(angle, 5.), 1.), ConstructError::MissingParam { name: "chord_tol_m" });
    let extra = full.clone().with("another", QuantityKind::Length, 1.).unwrap();
    for (p, scale, field) in [
        (&extra, 1., "values"),
        (&depth(chord(bare(1e-3), 1e-12), 5.), 1., "chord_tol_m"),
        (&full, 1e6, "chord_tol_m"),
        (&depth(chord(bare(1e-6), 1e-6), 5.), 1., "thresholds.angular"),
        (&depth(chord(bare(1e-3), 1e-6), 0.), 1., "max_bisect_depth"),
        (&depth(chord(bare(1e-3), 1e-6), 31.), 1., "max_bisect_depth"),
        (&full, 0., "feature_scale_m"),
        (&full, -1., "feature_scale_m"),
    ] {
        assert_eq!(read(p, scale), ConstructError::InvalidParams { field });
    }
    for scale in [f64::NAN, f64::INFINITY] {
        assert!(matches!(read(&full, scale), ConstructError::Num(_)));
    }
}

#[test]
fn errors_of_the_layers_below_keep_their_meaning() {
    let domain = |op, detail| ConstructError::Num(NumError::Domain { op, detail });
    assert_eq!(eval_error(EvalError::OrderTooHigh { order: 9 }), domain("deriv_sect.eval", "OrderTooHigh"));
    assert_eq!(
        eval_error(EvalError::Inconsistent),
        ConstructError::InvalidFeature { index: Some(0), code: "Inconsistent" }
    );
    assert_eq!(trim_error(&TrimError::OutsideDomain { u: 0., v: 0. }), domain("deriv_sect.trim", "OutsideDomain"));
    assert_eq!(trim_error(&TrimError::UnknownFace), ConstructError::InvalidParams { field: "face_filter" });
    assert_eq!(trim_error(&TrimError::Mismatch), ConstructError::InvalidFeature { index: Some(0), code: "Mismatch" });
    let inverted = invert_error::<()>(InvertError::NonFiniteQuery, [f64::NAN, 0., 0.]);
    assert!(matches!(inverted, ConstructError::Num(NumError::NotANumber { .. })));
    let slow = invert_error(InvertError::NonConvergence { best: () }, [0.; 3]);
    assert!(matches!(slow, ConstructError::Num(NumError::NoConvergence { sweeps: 32, .. })));
    let fit = fit_error(FitError::InvalidDirection, Some(2));
    assert!(matches!(fit, ConstructError::InvalidFeature { index: Some(2), .. }));
}
