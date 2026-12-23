//! GEO.CAD.TOPO.VALID acceptance tests. Expected reports come from the independent oracle
//! `fixtures/geo/cad/topo/make_valid_fixtures.py` (closed-form geometry, exact rational loop
//! tests); a few further expectations are hand-labelled from the spec's rules and say so.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{build, builder, builder_with, load, J};
use fid_geo_cad::{
    body_digest, encode, validate, Body, BodyBuilder, CurveDef, CurveParams, Defect, DefectKind, FailReason, Frame,
    PairingFault, Sense, SurfaceDef, SurfaceParams, TopoBuildError, TopologyId, Unchecked, ValidError,
    ValidationReport,
};

const TOL: f64 = 1e-7;

const DEFECT_FIXTURES: [&str; 8] = [
    "open_loop",
    "self_intersecting_loop",
    "dangling_edge",
    "inconsistent_orientation",
    "edge_off_surface",
    "pcurve_mismatch",
    "pcurve_failed",
    "seam_winding",
];

fn expected() -> J {
    load("valid_expected.json")
}

fn hex(x: f64) -> String {
    format!("{:016x}", x.to_bits())
}

fn id(t: &TopologyId) -> String {
    match t {
        TopologyId::Imported(l) => l.as_str().to_string(),
        TopologyId::Derived(_) => t.to_string(),
    }
}

fn q(s: &str) -> String {
    let mut out = String::from("\"");
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 || (c as u32) > 0x7e => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn reason(r: FailReason) -> &'static str {
    match r {
        FailReason::NoEdgeCurve => "NoEdgeCurve",
        FailReason::CurveEval => "CurveEval",
        FailReason::SurfaceEval => "SurfaceEval",
        FailReason::Inversion(_) => "Inversion",
        FailReason::Tolerance => "Tolerance",
    }
}

/// The pinned canonical JSON of a report (see the fixture script's docstring).
fn canonical(r: &ValidationReport) -> String {
    let defects: Vec<String> = r
        .defects
        .iter()
        .map(|d| match d {
            Defect::OpenLoop { r#loop, gap_m } => {
                format!("{{\"gap_m\":{},\"kind\":\"OpenLoop\",\"loop\":{}}}", q(&hex(*gap_m)), q(&id(r#loop)))
            }
            Defect::SelfIntersectingLoop { r#loop } => {
                format!("{{\"kind\":\"SelfIntersectingLoop\",\"loop\":{}}}", q(&id(r#loop)))
            }
            Defect::DanglingEdge { edge, uses } => {
                format!("{{\"edge\":{},\"kind\":\"DanglingEdge\",\"uses\":{uses}}}", q(&id(edge)))
            }
            Defect::NonManifoldEdge { edge, uses } => {
                format!("{{\"edge\":{},\"kind\":\"NonManifoldEdge\",\"uses\":{uses}}}", q(&id(edge)))
            }
            Defect::InconsistentOrientation { edge } => {
                format!("{{\"edge\":{},\"kind\":\"InconsistentOrientation\"}}", q(&id(edge)))
            }
            Defect::EdgeOffSurface { edge, face, deviation_m } => format!(
                "{{\"deviation_m\":{},\"edge\":{},\"face\":{},\"kind\":\"EdgeOffSurface\"}}",
                q(&hex(*deviation_m)),
                q(&id(edge)),
                q(&id(face))
            ),
            Defect::PcurveMismatch { coedge, deviation_m } => format!(
                "{{\"coedge\":{},\"deviation_m\":{},\"kind\":\"PcurveMismatch\"}}",
                q(&id(coedge)),
                q(&hex(*deviation_m))
            ),
            Defect::PcurveFailed { coedge, reason: r, best_deviation_m } => format!(
                "{{\"best_deviation_m\":{},\"coedge\":{},\"kind\":\"PcurveFailed\",\"reason\":{}}}",
                q(&hex(*best_deviation_m)),
                q(&id(coedge)),
                q(reason(*r))
            ),
            Defect::SeamWinding { r#loop, periods } => format!(
                "{{\"kind\":\"SeamWinding\",\"loop\":{},\"periods\":[{},{}]}}",
                q(&id(r#loop)),
                periods[0],
                periods[1]
            ),
            Defect::InsideOut { shell, volume_m3 } => {
                format!("{{\"kind\":\"InsideOut\",\"shell\":{},\"volume_m3\":{}}}", q(&id(shell)), q(&hex(*volume_m3)))
            }
        })
        .collect();
    let unchecked: Vec<String> = r
        .unchecked
        .iter()
        .map(|u| {
            format!("{{\"check\":{},\"entity\":{},\"reason\":{}}}", q(u.check.code()), q(&id(&u.entity)), q(u.reason))
        })
        .collect();
    format!(
        "{{\"defects\":[{}],\"tolerance_m\":{},\"truncated\":{},\"unchecked\":[{}]}}",
        defects.join(","),
        q(&hex(r.tolerance_m)),
        r.truncated,
        unchecked.join(",")
    )
}

/// The measured value of a defect, if it has one.
fn value(d: &Defect) -> Option<f64> {
    match d {
        Defect::OpenLoop { gap_m, .. } => Some(*gap_m),
        Defect::EdgeOffSurface { deviation_m, .. } | Defect::PcurveMismatch { deviation_m, .. } => Some(*deviation_m),
        Defect::PcurveFailed { best_deviation_m, .. } => Some(*best_deviation_m),
        _ => None,
    }
}

/// Compares a report with the oracle's: kinds, IDs, counts and values (within 1e-12 m, AC-2)
/// and the canonical JSON byte for byte (AC-5).
fn check_report(name: &str, r: &ValidationReport, exp: &J) {
    let rows = exp.get("defects").arr();
    assert_eq!(r.defects.len(), rows.len(), "{name}: defect count");
    for (d, row) in r.defects.iter().zip(rows) {
        assert_eq!(d.kind().code(), row.get("kind").str(), "{name}: kind");
        assert_eq!(id(d.entity()), row.get("entity").str(), "{name}: entity");
        if let Some(face) = row.opt("face") {
            assert_eq!(d.second().map(id).as_deref(), Some(face.str()), "{name}: face");
        }
        match (value(d), row.opt("value")) {
            (Some(v), Some(x)) => {
                let x: f64 = x.str().parse().unwrap();
                if x.is_infinite() {
                    assert_eq!(v, x, "{name}: value");
                } else {
                    assert!((v - x).abs() <= 1e-12, "{name}: value {v} against the oracle's {x}");
                }
            }
            (None, None) => {}
            other => panic!("{name}: value mismatch {other:?}"),
        }
    }
    assert_eq!(r.truncated, exp.get("truncated").u() as u64, "{name}: truncated");
    let skipped = exp.get("unchecked").arr();
    assert_eq!(r.unchecked.len(), skipped.len(), "{name}: unchecked count");
    for (u, row) in r.unchecked.iter().zip(skipped) {
        assert_eq!(
            (u.check.code(), id(&u.entity), u.reason),
            (row.get("check").str(), row.get("entity").str().to_string(), row.get("reason").str()),
            "{name}: unchecked"
        );
    }
    assert_eq!(r.is_valid(), rows.is_empty() && skipped.is_empty(), "{name}: is_valid");
    assert_eq!(canonical(r), exp.get("canonical").str(), "{name}: canonical JSON (AC-5)");
}

fn defect_body(name: &str) -> Body {
    build(&format!("defects/{name}"))
}

fn cube_labelled() -> Body {
    builder_with(&load("cube_labelled.json"), true).build().unwrap()
}

#[test]
fn ac1_labelled_cube_is_clean() {
    let r = validate(&cube_labelled(), TOL, None).unwrap();
    assert!(r.defects.is_empty(), "{:?}", r.defects);
    assert_eq!(r.truncated, 0);
    check_report("cube_labelled", &r, expected().get("reports").get("cube_labelled"));
}

#[test]
fn ac2_each_fixture_reports_its_seeded_defect() {
    let exp = expected();
    let mut kinds = std::collections::BTreeSet::new();
    for name in DEFECT_FIXTURES {
        let r = validate(&defect_body(name), TOL, None).unwrap();
        check_report(name, &r, exp.get("reports").get(&format!("defects/{name}")));
        kinds.extend(r.defects.iter().map(Defect::kind));
    }
    // Every kind a built body can carry is exercised (NonManifoldEdge cannot: see below).
    let all = [
        DefectKind::OpenLoop,
        DefectKind::SelfIntersectingLoop,
        DefectKind::DanglingEdge,
        DefectKind::InconsistentOrientation,
        DefectKind::EdgeOffSurface,
        DefectKind::PcurveMismatch,
        DefectKind::PcurveFailed,
        DefectKind::SeamWinding,
    ];
    assert_eq!(kinds.into_iter().collect::<Vec<_>>(), all.to_vec());
}

#[test]
fn ac2_a_non_manifold_edge_never_reaches_validation() {
    // More than two faces on an edge needs more than two coedges, which the builder refuses
    // (GEO.CAD.TOPO.MODEL check 4); expectation hand-labelled in the fixture script.
    let script = load("defects/non_manifold_edge.json");
    let exp = expected();
    let nm = exp.get("non_manifold_edge");
    assert_eq!((nm.get("code").str(), nm.get("fault").str()), ("BadPairing", "TooMany"));
    assert_eq!(
        builder(&script).build().unwrap_err(),
        TopoBuildError::BadPairing { edge: nm.get("edge").u(), fault: PairingFault::TooMany }
    );
}

#[test]
fn ac3_validation_leaves_the_body_unchanged() {
    for name in DEFECT_FIXTURES {
        let body = defect_body(name);
        let (digest, bytes) = (body_digest(&body), encode(&body));
        let copy = body.clone();
        validate(&body, TOL, None).unwrap();
        validate(&body, TOL, Some(1)).unwrap();
        assert_eq!(body_digest(&body), digest, "{name}");
        assert_eq!(encode(&body), bytes, "{name}");
        assert_eq!(body, copy, "{name}");
    }
}

#[test]
fn ac4_cap_lists_the_first_defects_and_counts_the_rest() {
    let exp = expected();
    let body = build("valid_cap50");
    let full = validate(&body, TOL, None).unwrap();
    assert_eq!((full.defects.len(), full.truncated), (50, 0));
    check_report("valid_cap50", &full, exp.get("reports").get("valid_cap50"));
    let capped = validate(&body, TOL, Some(20)).unwrap();
    assert_eq!((capped.defects.len(), capped.truncated), (20, 30));
    check_report("valid_cap50@20", &capped, exp.get("reports").get("valid_cap50@20"));
    assert_eq!(capped.defects[..], full.defects[..20]);
    // Hand-labelled edges of the cap: none kept, exactly all, more than all.
    let none = validate(&body, TOL, Some(0)).unwrap();
    assert_eq!((none.defects.len(), none.truncated), (0, 50));
    assert_eq!(validate(&body, TOL, Some(50)).unwrap(), full);
    assert_eq!(validate(&body, TOL, Some(u64::MAX)).unwrap(), full);
}

#[test]
fn ac5_reports_are_pure_and_canonical() {
    // The canonical JSON equals the oracle's bit patterns in ac2 and ac4 on every platform CI
    // runs; here repeated runs give the same bytes.
    for name in DEFECT_FIXTURES {
        let body = defect_body(name);
        let a = canonical(&validate(&body, TOL, None).unwrap());
        let b = canonical(&validate(&body, TOL, None).unwrap());
        assert_eq!(a, b, "{name}");
    }
}

#[test]
fn capped_cylinder_is_clean() {
    // Oracle-checked (on the same script with labels added; an empty report carries no IDs).
    let r = validate(&build("cylinder_capped"), TOL, None).unwrap();
    check_report("cylinder_capped", &r, expected().get("reports").get("cylinder_capped"));
}

#[test]
fn a_band_without_a_seam_is_measured() {
    // The band of a closed cylinder winds round its surface. Oracle-checked: as built the body is
    // clean; with the top cap marked Reversed its own edge is inconsistent, and with the band marked
    // Reversed both circle edges are.
    let exp = expected();
    for (name, defects) in [("capped_band", 0), ("capped_band_top_reversed", 1), ("capped_band_flipped", 2)] {
        let r = validate(&build(name), TOL, None).unwrap();
        check_report(name, &r, exp.get("reports").get(name));
        assert!(r.is_valid() == (defects == 0) && r.defects.len() == defects && r.unchecked.is_empty(), "{name}");
    }
}

#[test]
fn other_valid_bodies_are_clean() {
    // Hand-labelled: well-formed bodies of the MODEL and PCURVE fixtures. The bands wind once
    // around a singly periodic surface, which is not a defect.
    // Only the MODEL cube gives its line directions in `axis` (see common::curve_with).
    for (name, swap) in [
        ("cube_unlabelled", true),
        ("plate_with_hole_nopcurve", false),
        ("cylinder_band", false),
        ("sphere_hemispheres", false),
    ] {
        let body = builder_with(&load(&format!("{name}.json")), swap).build().unwrap();
        let r = validate(&body, TOL, None).unwrap();
        assert!(r.is_valid(), "{name}: {:?} {:?}", r.defects, r.unchecked);
    }
}

/// Two squares side by side in the plane z = 0 that share the edge x = 0, in one open shell. The second
/// one is looked at from above, or from below: by its sense, or by the axis of its plane.
fn two_squares(first: Sense, second: Sense, axis: f64) -> Body {
    let mut b = BodyBuilder::new([7; 16]);
    let v = [[0.0, 0.0], [0.0, 1.0], [-1.0, 1.0], [-1.0, 0.0], [1.0, 0.0], [1.0, 1.0]]
        .map(|[x, y]| b.add_vertex([x, y, 0.0], None));
    let at = [[0.0, 0.0], [0.0, 1.0], [-1.0, 1.0], [-1.0, 0.0], [1.0, 0.0], [1.0, 1.0]];
    let mut line = |i: usize, j: usize| {
        let d = [at[j][0] - at[i][0], at[j][1] - at[i][1], 0.0];
        let frame = Frame { origin: [at[i][0], at[i][1], 0.0], axis: [0.0, 0.0, 1.0], ref_dir: d };
        let c = CurveDef::analytic(CurveParams::Line { frame }).unwrap();
        b.add_edge(Some(c), v[i], v[j], [0.0, 1.0], Some(&format!("e{i}{j}")))
    };
    let shared = line(0, 1);
    let left = [line(1, 2), line(2, 3), line(3, 0)];
    let right = [line(0, 4), line(4, 5), line(5, 1)];
    let mut face = |edges: [(usize, Sense); 4], sense: Sense, axis: f64| {
        let cs = edges.map(|(e, s)| b.add_coedge(e, s, None, None)).to_vec();
        let l = b.add_loop(cs, true, None);
        let frame = Frame { origin: [0.0; 3], axis: [0.0, 0.0, axis], ref_dir: [1.0, 0.0, 0.0] };
        b.add_face(SurfaceDef::analytic(SurfaceParams::Plane { frame }).unwrap(), sense, vec![l], None)
    };
    let s = Sense::Same;
    // Both loops run counter-clockwise seen from above.
    let faces = vec![
        face([(shared, s), (left[0], s), (left[1], s), (left[2], s)], first, 1.0),
        face([(right[0], s), (right[1], s), (right[2], s), (shared, Sense::Reversed)], second, axis),
    ];
    b.add_shell(faces, false);
    b.build().unwrap()
}

#[test]
fn a_reversed_face_of_an_open_shell_is_reported() {
    // Hand-labelled: the shared edge is reported when exactly one of the squares looks down.
    let (s, r) = (Sense::Same, Sense::Reversed);
    for (first, second, axis, bad) in [
        (s, s, 1.0, false),
        (s, r, 1.0, true),
        (s, s, -1.0, true),
        (s, r, -1.0, false),
        (r, s, -1.0, false),
        (r, r, 1.0, false),
    ] {
        let report = validate(&two_squares(first, second, axis), TOL, None).unwrap();
        let got: Vec<(DefectKind, String)> = report.defects.iter().map(|d| (d.kind(), id(d.entity()))).collect();
        let want = vec![(DefectKind::InconsistentOrientation, "e01".to_string())];
        assert_eq!(got, if bad { want } else { vec![] }, "{first:?} {second:?} {axis}");
        assert!(report.unchecked.is_empty(), "{:?}", report.unchecked);
    }
}

#[test]
fn a_loop_winding_twice_is_reported_on_a_singly_periodic_surface() {
    // Hand-labelled: one loop of two full circles at the same height on a cylinder winds two
    // periods in u, more than any band or cap, so SeamWinding is reported.
    let mut b = BodyBuilder::new([9; 16]);
    let v = b.add_vertex([0.5, 0.0, 0.0], None);
    let circle = || {
        CurveDef::analytic(CurveParams::Circle {
            frame: Frame { origin: [0.0, 0.0, 0.0], axis: [0.0, 0.0, 1.0], ref_dir: [1.0, 0.0, 0.0] },
            radius: 0.5,
        })
        .unwrap()
    };
    let tau = core::f64::consts::TAU;
    let e0 = b.add_edge(Some(circle()), v, v, [0.0, tau], None);
    let e1 = b.add_edge(Some(circle()), v, v, [0.0, tau], None);
    let c0 = b.add_coedge(e0, Sense::Same, None, None);
    let c1 = b.add_coedge(e1, Sense::Same, None, None);
    let l = b.add_loop(vec![c0, c1], false, Some("l-twice"));
    let cyl = SurfaceDef::analytic(SurfaceParams::Cylinder {
        frame: Frame { origin: [0.0; 3], axis: [0.0, 0.0, 1.0], ref_dir: [1.0, 0.0, 0.0] },
        radius: 0.5,
    })
    .unwrap();
    let f = b.add_face(cyl, Sense::Same, vec![l], None);
    b.add_shell(vec![f], false);
    let r = validate(&b.build().unwrap(), TOL, None).unwrap();
    assert!(r.defects.contains(&Defect::SeamWinding {
        r#loop: TopologyId::Imported(fid_geo_cad::Label::new("l-twice").unwrap()),
        periods: [2, 0]
    }));
    assert!(!r.is_valid());
}

#[test]
fn an_imported_pcurve_that_cannot_be_evaluated_disagrees_without_bound() {
    // Hand-labelled: the pcurve_mismatch sheet with the bottom coedge's pcurve replaced by a
    // NURBS line whose domain [0, 0.5] stops short of the edge range [0, 1]. The disagreement
    // cannot be evaluated, so it is infinite. PCURVE gives a loop with such a pcurve no periods
    // (its REQ-004 rules), so TRIM cannot assemble the face (IncompleteLoop) and the
    // self-intersection sweep is unchecked rather than passed.
    let mut script = load("defects/pcurve_mismatch.json");
    let J::Obj(ref mut top) = script else { panic!() };
    let J::Arr(ref mut coedges) = top.get_mut("coedges").unwrap() else { panic!() };
    let J::Obj(ref mut bottom) = coedges[0] else { panic!() };
    let nurbs = |k: &str| J::Str(k.to_string());
    let mut pc = std::collections::BTreeMap::new();
    pc.insert("type".to_string(), nurbs("nurbs"));
    pc.insert("degree".to_string(), J::Num(1.0));
    pc.insert("knots".to_string(), J::Arr(vec![J::Num(0.0), J::Num(0.0), J::Num(0.5), J::Num(0.5)]));
    pc.insert(
        "ctrl".to_string(),
        J::Arr(vec![J::Arr(vec![J::Num(0.0), J::Num(0.0)]), J::Arr(vec![J::Num(0.5), J::Num(0.0)])]),
    );
    pc.insert("weights".to_string(), J::Null);
    pc.insert("periodic".to_string(), J::Bool(false));
    bottom.insert("pcurve".to_string(), J::Obj(pc));
    let body = builder(&script).build().unwrap();
    let r = validate(&body, TOL, None).unwrap();
    let label = |s: &str| TopologyId::Imported(fid_geo_cad::Label::new(s).unwrap());
    assert_eq!(r.defects, vec![Defect::PcurveMismatch { coedge: label("c-bottom"), deviation_m: f64::INFINITY }]);
    assert_eq!(
        r.unchecked,
        vec![Unchecked { check: DefectKind::SelfIntersectingLoop, entity: label("f"), reason: "IncompleteLoop" }]
    );
}

/// The PcurveMismatch deviations when the bottom pcurve of the pcurve_mismatch sheet runs along
/// `v = at` of a bilinear patch over [0, 1]^2, on which one unit of a parameter is 1 m. The edge runs
/// along the end `v = 0` of the patch.
fn off_a_bottom_pcurve_at(at: f64) -> Vec<f64> {
    let mut script = load("defects/pcurve_mismatch.json");
    let J::Obj(ref mut top) = script else { panic!() };
    let nums = |xs: &[f64]| J::Arr(xs.iter().map(|&x| J::Num(x)).collect());
    let J::Arr(ref mut coedges) = top.get_mut("coedges").unwrap() else { panic!() };
    let J::Obj(ref mut bottom) = coedges[0] else { panic!() };
    let J::Obj(ref mut line) = bottom.get_mut("pcurve").unwrap() else { panic!() };
    line.insert("origin".to_string(), nums(&[0.0, at]));
    let J::Arr(ref mut faces) = top.get_mut("faces").unwrap() else { panic!() };
    let J::Obj(ref mut face) = faces[0] else { panic!() };
    let corners = [[0.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0]];
    let patch = [
        ("type", J::Str("nurbs".to_string())),
        ("degree_u", J::Num(1.0)),
        ("degree_v", J::Num(1.0)),
        ("knots_u", nums(&[0.0, 0.0, 1.0, 1.0])),
        ("knots_v", nums(&[0.0, 0.0, 1.0, 1.0])),
        ("n_u", J::Num(2.0)),
        ("n_v", J::Num(2.0)),
        ("ctrl", J::Arr(corners.iter().map(|c| nums(c)).collect())),
        ("weights", J::Null),
        ("periodic_u", J::Bool(false)),
        ("periodic_v", J::Bool(false)),
    ];
    face.insert("surface".to_string(), J::Obj(patch.map(|(k, v)| (k.to_string(), v)).into_iter().collect()));
    let r = validate(&builder(&script).build().unwrap(), TOL, None).unwrap();
    let bottom = TopologyId::Imported(fid_geo_cad::Label::new("c-bottom").unwrap());
    let far = r.defects.into_iter().filter_map(|d| match d {
        Defect::PcurveMismatch { coedge, deviation_m } => {
            assert_eq!(coedge, bottom);
            Some(deviation_m)
        }
        _ => None,
    });
    far.collect()
}

#[test]
fn a_pcurve_rounded_beyond_the_end_of_a_spline_surface_is_no_defect() {
    // CAD systems round the pcurve of an edge along the side of a patch.
    assert!(off_a_bottom_pcurve_at(-(2f64.powi(-30))).is_empty());
}

#[test]
fn how_far_a_pcurve_runs_beyond_a_spline_surface_counts_in_metres() {
    // The image is the end of the patch, on the edge: all of the deviation is what lies beyond. Inside
    // of the patch the same distance is that of the image.
    assert_eq!(off_a_bottom_pcurve_at(-(2f64.powi(-20))), [2f64.powi(-20)]);
    assert_eq!(off_a_bottom_pcurve_at(2f64.powi(-20)), [2f64.powi(-20)]);
}

#[test]
fn a_pcurve_far_outside_of_a_spline_surface_has_no_deviation() {
    // 1/1024 of the range is still measured; more is no rounding.
    assert_eq!(off_a_bottom_pcurve_at(-(2f64.powi(-10))), [2f64.powi(-10)]);
    for past in [2f64.powi(-9), 0.25, 3.0] {
        assert_eq!(off_a_bottom_pcurve_at(-past), [f64::INFINITY], "{past:e}");
    }
}

#[test]
fn a_flipped_seamed_band_is_measured_and_reported() {
    // Hand-labelled: the capped cylinder with a seam (its side loop winds zero periods, so its
    // orientation is measured) with the caps as built and the side face marked Reversed: the
    // side disagrees, the caps agree, so both circle edges are inconsistent and nothing is
    // unchecked.
    let mut script = load("defects/inconsistent_orientation.json");
    let J::Obj(ref mut top) = script else { panic!() };
    let J::Arr(ref mut faces) = top.get_mut("faces").unwrap() else { panic!() };
    for (i, sense) in [(0, "same"), (1, "reversed")] {
        let J::Obj(ref mut f) = faces[i] else { panic!() };
        f.insert("sense".to_string(), J::Str(sense.to_string()));
    }
    let r = validate(&builder(&script).build().unwrap(), TOL, None).unwrap();
    let ids: Vec<(DefectKind, String)> = r.defects.iter().map(|d| (d.kind(), id(d.entity()))).collect();
    assert_eq!(
        ids,
        vec![
            (DefectKind::InconsistentOrientation, "cyl-e0".to_string()),
            (DefectKind::InconsistentOrientation, "cyl-e2".to_string())
        ]
    );
    assert!(r.unchecked.is_empty(), "{:?}", r.unchecked);
}

#[test]
fn reversing_both_caps_flags_both_cap_edges() {
    // Hand-labelled: with both caps marked Reversed (their loops still counter-clockwise about
    // their outward axes) each cap disagrees with its sense and the side face agrees, so both
    // circle edges (cyl-e0 top, cyl-e2 bottom) are inconsistent; the seam lies in one face.
    let mut script = load("defects/inconsistent_orientation.json");
    let J::Obj(ref mut top) = script else { panic!() };
    let J::Arr(ref mut faces) = top.get_mut("faces").unwrap() else { panic!() };
    let J::Obj(ref mut bottom) = faces[2] else { panic!() };
    bottom.insert("sense".to_string(), J::Str("reversed".to_string()));
    let r = validate(&builder(&script).build().unwrap(), TOL, None).unwrap();
    let ids: Vec<(DefectKind, String)> = r.defects.iter().map(|d| (d.kind(), id(d.entity()))).collect();
    assert_eq!(
        ids,
        vec![
            (DefectKind::InconsistentOrientation, "cyl-e0".to_string()),
            (DefectKind::InconsistentOrientation, "cyl-e2".to_string())
        ]
    );
}

#[test]
fn a_pcurve_that_folds_back_along_its_neighbours_self_intersects() {
    // Hand-labelled: the pcurve_mismatch sheet with its imported pcurve 2^-20 m above the
    // bottom edge instead of below. The connectors to the left and right edges then run back
    // along those edges (collinear fold-backs), so the loop meets itself; the disagreement is
    // still 2^-20 m.
    let mut script = load("defects/pcurve_mismatch.json");
    let J::Obj(ref mut top) = script else { panic!() };
    let J::Arr(ref mut coedges) = top.get_mut("coedges").unwrap() else { panic!() };
    let J::Obj(ref mut bottom) = coedges[0] else { panic!() };
    let J::Obj(ref mut pc) = bottom.get_mut("pcurve").unwrap() else { panic!() };
    pc.insert("origin".to_string(), J::Arr(vec![J::Num(0.0), J::Num(2f64.powi(-20))]));
    let r = validate(&builder(&script).build().unwrap(), TOL, None).unwrap();
    assert_eq!(
        r.defects,
        vec![
            Defect::SelfIntersectingLoop { r#loop: TopologyId::Imported(fid_geo_cad::Label::new("l").unwrap()) },
            Defect::PcurveMismatch {
                coedge: TopologyId::Imported(fid_geo_cad::Label::new("c-bottom").unwrap()),
                deviation_m: 2f64.powi(-20)
            },
        ]
    );
}

fn plane_frame(z: f64) -> Frame {
    Frame { origin: [0.0, 0.0, z], axis: [0.0, 0.0, 1.0], ref_dir: [1.0, 0.0, 0.0] }
}

fn line_def(o: [f64; 3], d: [f64; 3]) -> CurveDef {
    CurveDef::analytic(CurveParams::Line { frame: Frame { origin: o, axis: [0.0, 0.0, 1.0], ref_dir: d } }).unwrap()
}

/// A unit square sheet with a circular hole loop of radius `r` about `(cx, 0.5)`.
fn plate_with_hole(cx: f64, r: f64) -> Body {
    let mut b = BodyBuilder::new([7; 16]);
    let pts = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]];
    let dirs = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], [0.0, -1.0, 0.0]];
    let vs: Vec<usize> = pts.iter().map(|&p| b.add_vertex(p, None)).collect();
    let mut cs = Vec::new();
    for i in 0..4 {
        let e = b.add_edge(Some(line_def(pts[i], dirs[i])), vs[i], vs[(i + 1) % 4], [0.0, 1.0], None);
        cs.push(b.add_coedge(e, Sense::Same, None, None));
    }
    let outer = b.add_loop(cs, true, Some("l-outer"));
    let hv = b.add_vertex([cx + r, 0.5, 0.0], None);
    let circle = CurveDef::analytic(CurveParams::Circle {
        frame: Frame { origin: [cx, 0.5, 0.0], axis: [0.0, 0.0, 1.0], ref_dir: [1.0, 0.0, 0.0] },
        radius: r,
    })
    .unwrap();
    let he = b.add_edge(Some(circle), hv, hv, [0.0, core::f64::consts::TAU], None);
    let hc = b.add_coedge(he, Sense::Reversed, None, None);
    let hole = b.add_loop(vec![hc], false, Some("l-hole"));
    let f = b.add_face(
        SurfaceDef::analytic(SurfaceParams::Plane { frame: plane_frame(0.0) }).unwrap(),
        Sense::Same,
        vec![outer, hole],
        None,
    );
    b.add_shell(vec![f], false);
    b.build().unwrap()
}

#[test]
fn two_loops_that_cross_are_both_reported() {
    // Hand-labelled: a hole of radius 0.25 about (1, 0.5) crosses the square's right edge; a
    // hole about (0.5, 0.5) does not.
    let r = validate(&plate_with_hole(1.0, 0.25), TOL, None).unwrap();
    let ids: Vec<(DefectKind, String)> = r.defects.iter().map(|d| (d.kind(), id(d.entity()))).collect();
    assert_eq!(
        ids,
        vec![
            (DefectKind::SelfIntersectingLoop, "l-hole".to_string()),
            (DefectKind::SelfIntersectingLoop, "l-outer".to_string())
        ]
    );
    assert!(validate(&plate_with_hole(0.5, 0.25), TOL, None).unwrap().defects.is_empty());
}

fn crossed(body: &Body) -> usize {
    let v = validate(body, TOL, None).unwrap();
    assert!(v.unchecked.is_empty(), "{:?}", v.unchecked);
    v.defects.iter().filter(|d| d.kind() == DefectKind::SelfIntersectingLoop).count()
}

/// A plate of one metre with square holes, each by two opposite corners.
fn plate_with_squares(holes: &[[f64; 4]]) -> Body {
    let mut b = BodyBuilder::new([8; 16]);
    let mut square = |[x0, y0, x1, y1]: [f64; 4], hole: bool| {
        let mut pts = [[x0, y0, 0.0], [x1, y0, 0.0], [x1, y1, 0.0], [x0, y1, 0.0]];
        if hole {
            pts.reverse();
        }
        let vs = pts.map(|p| b.add_vertex(p, None));
        let mut cs = Vec::new();
        for i in 0..4 {
            let (p, q) = (pts[i], pts[(i + 1) % 4]);
            let d = [q[0] - p[0], q[1] - p[1]];
            let len = d[0].abs() + d[1].abs();
            let line = line_def(p, [d[0] / len, d[1] / len, 0.0]);
            let e = b.add_edge(Some(line), vs[i], vs[(i + 1) % 4], [0.0, len], None);
            cs.push(b.add_coedge(e, Sense::Same, None, None));
        }
        b.add_loop(cs, !hole, None)
    };
    let mut loops = vec![square([0.0, 0.0, 1.0, 1.0], false)];
    loops.extend(holes.iter().map(|&h| square(h, true)));
    let plane = SurfaceDef::analytic(SurfaceParams::Plane { frame: plane_frame(0.0) }).unwrap();
    let f = b.add_face(plane, Sense::Same, loops, None);
    b.add_shell(vec![f], false);
    b.build().unwrap()
}

/// AC-9 (hand-labelled): touching is not crossing.
#[test]
fn loops_that_only_touch_are_no_defect() {
    // A round hole up to the edge, within the tolerance on either side of it, and 1 um over it.
    for (beyond, defects) in [(0.0, 0), (-5e-8, 0), (5e-8, 0), (1e-6, 2), (-1e-6, 0)] {
        assert_eq!(crossed(&plate_with_hole(0.75 + beyond, 0.25)), defects, "{beyond}");
        assert_eq!(crossed(&plate_with_hole(0.25 - beyond, 0.25)), defects, "{beyond}");
    }
    // A corner in common.
    assert_eq!(crossed(&plate_with_squares(&[[0.2, 0.2, 0.4, 0.4], [0.4, 0.4, 0.6, 0.6]])), 0);
    // A side in common, a part of a side in common, a hole on the edge of the plate.
    assert_eq!(crossed(&plate_with_squares(&[[0.2, 0.2, 0.4, 0.4], [0.4, 0.2, 0.6, 0.4]])), 2);
    assert_eq!(crossed(&plate_with_squares(&[[0.2, 0.2, 0.4, 0.4], [0.4, 0.3, 0.6, 0.5]])), 2);
    assert_eq!(crossed(&plate_with_squares(&[[0.8, 0.3, 1.0, 0.6]])), 2);
    // A slot 10 um wide across another, and one that ends on the far side of it.
    assert_eq!(crossed(&plate_with_squares(&[[0.1, 0.400_01, 0.9, 0.400_02], [0.4, 0.1, 0.6, 0.9]])), 2);
    assert_eq!(crossed(&plate_with_squares(&[[0.4, 0.1, 0.6, 0.9], [0.1, 0.400_01, 0.7, 0.400_02]])), 2);
    // Crossing without a corner of one in the other, and one 1 um into the other.
    assert_eq!(crossed(&plate_with_squares(&[[0.1, 0.4, 0.9, 0.6], [0.4, 0.1, 0.6, 0.9]])), 2);
    assert_eq!(crossed(&plate_with_squares(&[[0.2, 0.2, 0.4, 0.4], [0.399_999, 0.399_999, 0.6, 0.6]])), 2);
}

#[test]
fn bad_tolerance_is_refused() {
    let body = cube_labelled();
    for t in [0.0, -1e-7, f64::NAN, f64::INFINITY] {
        match validate(&body, t, None) {
            Err(ValidError::BadTolerance { value }) => assert_eq!(value.to_bits(), t.to_bits()),
            other => panic!("{t}: {other:?}"),
        }
    }
}
