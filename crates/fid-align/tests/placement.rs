//! What a parent means (ALN.MODEL.HIER, ALN.MODEL.ELEM): every solved alignment places the data in the root
//! frame where its references are, with a parent or without one. A stated matrix is relative to its parent.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_align::{
    compose_to_root,
    rps_run::{Actor, Cloud, Feature, Sources, Surface},
    runs::{BESTFIT_CMD, COMMANDS, ELEMENTS_CMD, FEATURES_CMD, LOCKS_CMD, PICK_PAIRS, PREALIGN_CMD},
    workspace::Workspace,
    PrincipalKind, COMPARE_ALIGNMENTS, RUN_321, RUN_POINT_PAIRS, SET_MATRIX,
};
use fid_canon::{digest_bytes, parse, CValue as V};
use fid_fit::contract::FittedFeature as F;
use fid_geo_frame::{Rigid, Transform};
use fid_geo_index::PrimitiveBvh;
use fid_geo_types::{digest_mesh, digest_point_set, FrameRef, Mesh, PointSet};
use fid_uuid::Uuid;
use std::sync::Arc;

type P3 = [f64; 3];
const ACTOR: Actor<'static> = Actor { principal: "user:a", kind: PrincipalKind::Human, session: None };
const SCAN: u8 = 0x10;
const MESH: u8 = 0x11;
const ROUGH: u8 = 0x01;
/// Without two equal edges, so that the block fits in one way only near its place.
const BOX: [P3; 8] = [
    [0., 0., 0.],
    [0.4, 0., 0.],
    [0.4, 0.25, 0.],
    [0., 0.25, 0.],
    [0., 0., 0.15],
    [0.4, 0., 0.15],
    [0.4, 0.25, 0.15],
    [0., 0.25, 0.15],
];
const FACES: [[u64; 3]; 12] = [
    [0, 2, 1],
    [0, 3, 2],
    [4, 5, 6],
    [4, 6, 7],
    [0, 1, 5],
    [0, 5, 4],
    [1, 2, 6],
    [1, 6, 5],
    [2, 3, 7],
    [2, 7, 6],
    [3, 0, 4],
    [3, 4, 7],
];

fn key(n: u8) -> Uuid {
    Uuid::parse(&format!("0190a3b2-0000-7000-8000-0000000000{n:02x}")).unwrap()
}
fn json(s: &str) -> V {
    parse(s.as_bytes()).unwrap()
}
fn at<'a>(v: &'a V, k: &str) -> &'a V {
    if let V::Obj(o) = v {
        &o[k]
    } else {
        panic!("{v:?}")
    }
}
fn num(v: &V) -> f64 {
    if let V::Num(x) = v {
        *x
    } else {
        panic!("{v:?}")
    }
}
/// The data lies here: 3 mm and 4 mrad off its nominal place.
fn displacement() -> Rigid {
    let (s, c) = 0.004f64.sin_cos();
    Rigid::new([[c, -s, 0.], [s, c, 0.], [0., 0., 1.]], [0.002, -0.002, 0.001]).unwrap()
}
fn moved(p: P3) -> P3 {
    Transform::Rigid(displacement()).apply_point(&p).unwrap()
}
fn turned(d: P3) -> P3 {
    let r = displacement().r();
    std::array::from_fn(|i| r[i][0] * d[0] + r[i][1] * d[1] + r[i][2] * d[2])
}
fn cloud(points: &[P3]) -> Arc<Cloud> {
    let points = PointSet::from_points(FrameRef::from_bytes([0; 16]), points).unwrap();
    Arc::new(Cloud { digest: digest_point_set(&points).into(), points })
}
/// The scan and the mesh, and three planes and a corner: measured from 0x20, nominal from 0x30.
fn sources() -> Sources {
    let mesh = Mesh::from_points(FrameRef::from_bytes([0; 16]), &BOX, &FACES).unwrap();
    let bvh = PrimitiveBvh::build(&mesh, &(0..12).collect::<Vec<_>>(), 1).unwrap();
    let frame = mesh.frame();
    let surface = Surface { digest: digest_mesh(&mesh).into(), mesh, bvh, frame };
    let mut s = Sources { surfaces: Some([(key(MESH), Arc::new(surface))].into()), ..Default::default() };
    let mut scan = Vec::new();
    for f in FACES {
        let [a, b, c] = f.map(|i| BOX[i as usize]);
        for (u, v) in [(0.2, 0.2), (0.6, 0.2), (0.2, 0.6), (0.4, 0.3)] {
            scan.push(moved(std::array::from_fn(|k| a[k] + u * (b[k] - a[k]) + v * (c[k] - a[k]))));
        }
    }
    s.points.insert(key(SCAN), cloud(&scan));
    for (n, p, d) in
        [(0, [0.2, 0.1, 0.], [0., 0., 1.]), (1, [0.2, 0., 0.07], [0., 1., 0.]), (2, [0., 0.1, 0.07], [1., 0., 0.])]
    {
        for (first, p, n_) in [(0x20, moved(p), turned(d)), (0x30, p, d)] {
            let feature = F::Plane { p, n: n_ };
            let digest = digest_bytes(format!("{feature:?}").as_bytes()).0.into();
            s.features.insert(key(first + n), Feature { digest, feature, extent: Some(0.1) });
        }
    }
    s
}
/// Every command that solves, with what it needs to find the same place.
fn calls() -> Vec<(&'static str, String)> {
    let (scan, mesh) = (key(SCAN), key(MESH));
    let point = |p: P3| format!("[{:?},{:?},{:?}]", p[0], p[1], p[2]);
    let sides = |a: &str, b: &str, i: usize| format!(r#""{a}":{},"{b}":{}"#, point(moved(BOX[i])), point(BOX[i]));
    let corners = [0, 1, 3, 6];
    let pairs = corners.map(|i| format!("{{{}}}", sides("measured", "reference", i))).join(",");
    let lock = |name: &str, i: usize, locks: &str| {
        format!(r#"{{"name":"{name}","locks":[{locks}],{}}}"#, sides("measured", "nominal", i))
    };
    let locks = [lock("a", 0, r#""x","y","z""#), lock("b", 1, r#""y","z""#), lock("c", 3, r#""z""#)].join(",");
    let planes = |more: &str| {
        let row = |n: u8| {
            let more = more.replace('#', &(n + 1).to_string());
            format!(r#"{{"measured":"{}","nominal":"{}"{more}}}"#, key(0x20 + n), key(0x30 + n))
        };
        [0, 1, 2].map(row).join(",")
    };
    vec![
        (RUN_321, format!(r#""primary":"{}","secondary":"{}","tertiary":"{}""#, key(0x20), key(0x22), key(0x21))),
        (BESTFIT_CMD, format!(r#""measured":"{scan}","reference":"{mesh}","metric":"point_to_plane""#)),
        (FEATURES_CMD, format!(r#""pairs":[{}]"#, planes(""))),
        (ELEMENTS_CMD, format!(r#""pairs":[{}]"#, planes(r##","priority":#"##))),
        (PICK_PAIRS, format!(r#""pairs":[{pairs}]"#)),
        (RUN_POINT_PAIRS, format!(r#""pairs":[{pairs}]"#)),
        (RUN_POINT_PAIRS, format!(r#""pairs":[{pairs}],"scale":true"#)),
        (LOCKS_CMD, format!(r#""points":[{locks}]"#)),
    ]
}
fn matrix(w: &mut Workspace, n: u8, shift: &str, parent: Option<u8>) -> V {
    let parent = parent.map_or(String::new(), |p| format!(r#","parent":"{}""#, key(p)));
    let p = format!(
        r#"{{"form":"matrix4","direction":"data_to_reference","order":"row_major","length_unit":"mm","matrix":["1","0","0",{shift},"0","1","0","0","0","0","1","0","0","0","0","1"]{parent}}}"#
    );
    w.run_solver(SET_MATRIX, Some(key(n)), &json(&p), &Sources::default(), ACTOR).unwrap()
}
fn root(w: &Workspace, n: u8) -> Vec<P3> {
    let t = compose_to_root(&w.model, key(n)).unwrap();
    BOX.iter().map(|p| t.apply_point(&moved(*p)).unwrap()).collect()
}
fn near(a: &[P3], b: &[P3], by: f64) -> bool {
    a.iter().zip(b).all(|(a, b)| (0..3).all(|k| (a[k] - b[k]).abs() <= by))
}

#[test]
fn a_solved_alignment_places_the_data_the_same_with_and_without_a_parent() {
    let s = sources();
    let mut seen = vec![SET_MATRIX, PREALIGN_CMD];
    for (command, p) in calls() {
        let mut w = Workspace::default();
        matrix(&mut w, ROUGH, "\"-1.5\"", None);
        w.run_solver(command, Some(key(2)), &json(&format!("{{{p}}}")), &s, ACTOR).unwrap();
        let below = format!(r#"{{{p},"parent":"{}"}}"#, key(ROUGH));
        w.run_solver(command, Some(key(3)), &json(&below), &s, ACTOR).unwrap();
        assert_eq!(w.model.get(&key(3)).unwrap().parent().unwrap().id, key(ROUGH));
        assert!(near(&root(&w, 2), &root(&w, 3), 1e-9), "{command}: {:?} {:?}", root(&w, 2), root(&w, 3));
        if command != RUN_321 {
            assert!(near(&root(&w, 3), &BOX, 1e-9), "{command}: {:?}", root(&w, 3));
        }
        seen.push(command);
    }
    // A command that is added has to be added here too. Prealignment is checked in tests/prealign.rs.
    assert!(COMMANDS.iter().all(|c| seen.contains(c)), "{COMMANDS:?}");

    // A stated matrix is what it says in the frame of its parent.
    let mut w = Workspace::default();
    matrix(&mut w, 1, "\"250\"", None);
    matrix(&mut w, 2, "\"4\"", Some(1));
    assert!((compose_to_root(&w.model, key(2)).unwrap().translation()[0] - 0.254).abs() < 1e-15);
}

/// The locks of point pairs hold what the parent has, in any frame that the project names.
#[test]
fn locked_pairs_keep_the_place_of_the_parent() {
    let s = sources();
    let mut w = Workspace::default();
    matrix(&mut w, ROUGH, "\"-1.5\"", None);
    let (_, p) = calls().into_iter().find(|c| c.0 == RUN_POINT_PAIRS).unwrap();
    for (n, frame) in [(2, ""), (3, r#","lock_frame":"world""#)] {
        let call = format!(r#"{{{p},"dof_locks":["tx"],"parent":"{}"{frame}}}"#, key(ROUGH));
        w.run_solver(RUN_POINT_PAIRS, Some(key(n)), &json(&call), &s, ACTOR).unwrap();
        // The motion from the parent, in the frame of the locks: along x there is none.
        let (root, parent) = (compose_to_root(&w.model, key(n)).unwrap(), key(ROUGH));
        let parent = compose_to_root(&w.model, parent).unwrap().inverse().unwrap();
        let motion = if n == 2 { parent.compose(&root) } else { root.compose(&parent) }.unwrap();
        assert!(motion.translation()[0].abs() < 1e-15 && motion.translation()[1].abs() > 1e-5, "{motion:?}");
    }
    let call = format!(r#"{{{p},"lock_frame":"world"}}"#);
    let e = w.run_solver(RUN_POINT_PAIRS, Some(key(4)), &json(&call), &s, ACTOR).unwrap_err();
    assert_eq!(e.code, "bad_params", "a frame without locks would have no effect");
}

/// ALN.QA.CMP REQ-002: the centroid of a measured element is where A puts it, that of a reference where it is.
#[test]
fn a_comparison_at_an_element_is_made_where_the_element_is() {
    let mut s = Sources::default();
    s.points.insert(key(SCAN), cloud(&[[0.9, 0., 0.], [1.1, 0., 0.]]));
    s.points.insert(key(MESH), cloud(&[[0.9, 0., 0.], [1.1, 0., 0.]]));
    let mut w = Workspace::default();
    matrix(&mut w, 1, "\"-1000\"", None);
    // B turns by 1 mrad about z after A: the centroid lies on the axis then.
    let turn = r#"{"form":"trs","direction":"data_to_reference","length_unit":"m","translation":["0","0","0"],"rotation":{"kind":"axis_angle","axis":["0","0","1"],"angle":"0.001","angle_unit":"rad"}}"#;
    w.run_solver(SET_MATRIX, Some(key(2)), &json(turn), &s, ACTOR).unwrap();
    let below = matrix(&mut w, 3, "\"-1000\"", Some(2));
    assert_eq!(at(&below, "status"), &V::Str("ok".into()));
    let ask = |w: &Workspace, e: u8, more: &str| {
        let p = format!(r#"{{"a":"{}","b":"{}","at_element":"{}"{more}}}"#, key(1), key(3), key(e));
        w.compare(&json(&p), &s).map(|c| num(at(&c, "translation_length"))).map_err(|e| e.code)
    };
    // Matrices use no element, so nothing tells where this one lies.
    assert_eq!(ask(&w, SCAN, "").unwrap_err(), "element_frame_unknown");
    let off = ask(&w, SCAN, r#","at_element_in":"data""#).unwrap();
    assert!(off < 1e-15, "{COMPARE_ALIGNMENTS}: {off}");
    // In the root frame the same coordinates are 1 m from the axis.
    let off = ask(&w, SCAN, r#","at_element_in":"root""#).unwrap();
    assert!((off - 1e-3).abs() < 1e-9, "{off}");

    // An alignment that was made with the element tells it: here from SCAN to MESH, at the place itself.
    let side = |e: u8, i: usize| format!(r#"{{"element":"{}","index":{i}}}"#, key(e));
    let pair = |i: usize| format!(r#"{{"measured":{},"reference":{}}}"#, side(SCAN, i), side(MESH, i));
    let p = format!(r#"{{"pairs":[{},{},{{"measured":[1,1,0],"reference":[1,1,0]}}]}}"#, pair(0), pair(1));
    w.run_solver(PICK_PAIRS, Some(key(4)), &json(&p), &s, ACTOR).unwrap();
    let ask = |a: u8, b: u8, e: u8| {
        let p = format!(r#"{{"a":"{}","b":"{}","at_element":"{}"}}"#, key(a), key(b), key(e));
        w.compare(&json(&p), &s).unwrap()
    };
    // From the shift by -1 m: the data are at 0 there, the reference at 1 m; the turn is about 0.
    let (data, root) = (ask(1, 4, SCAN), ask(1, 4, MESH));
    let x = |v: &V| if let V::Arr(a) = at(v, "at") { num(&a[0]) } else { panic!() };
    assert!(x(&data).abs() < 1e-12 && (x(&root) - 1.0).abs() < 1e-12, "{data:?} {root:?}");
    assert_eq!((at(&data, "status_a"), at(&data, "status_b")), (&V::Str("ok".into()), &V::Str("ok".into())));
    w.mark_outdated(|_| None).unwrap();
    let p = format!(r#"{{"a":"{}","b":"{}"}}"#, key(1), key(4));
    assert_eq!(at(&w.compare(&json(&p), &s).unwrap(), "status_b"), &V::Str("outdated".into()));
}

/// A matrix that somebody states is no measurement.
#[test]
fn a_stated_matrix_has_no_residuals() {
    let mut w = Workspace::default();
    let made = matrix(&mut w, 1, "\"5\"", None);
    assert_eq!((at(&made, "rms_m"), at(&made, "max_abs_m")), (&V::Null, &V::Null));
    assert_eq!((num(at(&made, "n_used")), num(at(&made, "n_rejected"))), (0.0, 0.0));
    let foreign = r#"{"form":"trs","direction":"data_to_reference","length_unit":"m","translation":["0","0","0"],"rotation":{"kind":"quaternion","w":"1","x":"0","y":"0","z":"0"},"order":"row_major"}"#;
    let e = w.run_solver(SET_MATRIX, Some(key(2)), &json(foreign), &Sources::default(), ACTOR).unwrap_err();
    assert_eq!(e.code, "bad_params");
    let scaled = foreign.replace(r#""order":"row_major""#, r#""scale_factor":"1.5""#);
    w.run_solver(SET_MATRIX, Some(key(2)), &json(&scaled), &Sources::default(), ACTOR).unwrap();
    assert_eq!(w.model.get(&key(2)).unwrap().transform().scale(), 1.5);
}

/// A fit that starts from a rough place is no rough place, but what is only placed by one is.
#[test]
fn what_a_rough_alignment_places_is_rough() {
    let s = sources();
    let mut w = Workspace::default();
    let (_, p) = calls().into_iter().find(|c| c.0 == PICK_PAIRS).unwrap();
    w.run_solver(PICK_PAIRS, Some(key(1)), &json(&format!(r#"{{{p},"preset":"quick"}}"#)), &s, ACTOR).unwrap();
    let (_, fit) = calls().into_iter().find(|c| c.0 == BESTFIT_CMD).unwrap();
    let below = format!(r#"{{{fit},"parent":"{}"}}"#, key(1));
    w.run_solver(BESTFIT_CMD, Some(key(2)), &json(&below), &s, ACTOR).unwrap();
    matrix(&mut w, 3, "\"5\"", Some(1));
    matrix(&mut w, 4, "\"5\"", Some(3));
    w.run_solver(BESTFIT_CMD, Some(key(5)), &json(&format!("{{{fit}}}")), &s, ACTOR).unwrap();
    assert_eq!([1, 2, 3, 4, 5].map(|n| w.is_coarse(key(n))), [true, false, true, true, false]);
    let p = json(&format!(r#"{{"alignment":"{}","parent":"{}"}}"#, key(5), key(4)));
    w.execute(fid_align::SET_PARENT, None, &p).unwrap();
    assert!(w.is_coarse(key(5)) && w.stamp(key(5)).unwrap().coarse);
}

/// The same call twice, and one that gets to the same residuals from another start: all are kept.
#[test]
fn a_run_can_be_repeated() {
    let s = sources();
    let mut w = Workspace::default();
    matrix(&mut w, ROUGH, "\"-1.5\"", None);
    let mut n = 0x40;
    for (command, p) in calls() {
        for parent in [String::new(), String::new(), format!(r#","parent":"{}""#, key(ROUGH))] {
            w.run_solver(command, Some(key(n)), &json(&format!("{{{p}{parent}}}")), &s, ACTOR).unwrap();
            n += 1;
        }
    }
    for a in w.model.iter() {
        assert!(w.reports.get(&a.report().id).is_some());
    }
    let first = w.model.iter().next().unwrap().id();
    w.execute("align.delete_alignment@1", None, &json(&format!(r#"{{"alignment":"{}","mode":"cascade"}}"#, first)))
        .unwrap();
}

/// What keeps a rough parent's place in some direction is rough: locks, a working plane, open directions.
#[test]
fn what_is_held_at_a_rough_place_is_rough() {
    let s = sources();
    let mut w = Workspace::default();
    let find = |c: &str| calls().into_iter().find(|(command, _)| *command == c).unwrap().1;
    let quick = format!(r#"{{{},"preset":"quick"}}"#, find(PICK_PAIRS));
    w.run_solver(PICK_PAIRS, Some(key(1)), &json(&quick), &s, ACTOR).unwrap();
    let one = format!(r#"{{"measured":"{}","nominal":"{}","priority":1}}"#, key(0x20), key(0x30));
    let (fit, pairs, planes) = (find(BESTFIT_CMD), find(RUN_POINT_PAIRS), find(FEATURES_CMD));
    let below = [
        (BESTFIT_CMD, fit.clone(), false),
        (BESTFIT_CMD, format!(r#"{fit},"dof_locks":["tx"]"#), true),
        (RUN_POINT_PAIRS, format!(r#"{pairs},"dof_locks":["rz"]"#), true),
        (FEATURES_CMD, format!(r#"{planes},"dof_locks":["tz"]"#), true),
        (ELEMENTS_CMD, find(ELEMENTS_CMD), false),
        (ELEMENTS_CMD, format!(r#""pairs":[{one}]"#), true),
    ];
    for (n, (command, p, rough)) in below.into_iter().enumerate() {
        let k = 0x40 + n as u8;
        let call = json(&format!(r#"{{{p},"parent":"{}"}}"#, key(1)));
        w.run_solver(command, Some(key(k)), &call, &s, ACTOR).unwrap();
        assert_eq!(w.is_coarse(key(k)), rough, "{command} {p}");
    }
    // Without a parent there is nothing rough to hold.
    w.run_solver(BESTFIT_CMD, Some(key(0x50)), &json(&format!(r#"{{{fit},"dof_locks":["tx"]}}"#)), &s, ACTOR).unwrap();
    assert!(!w.is_coarse(key(0x50)));
}

/// Deleting an alignment does not clean what was made from it: a frame keeps its doubt, and a matrix that
/// moves up keeps its roughness.
#[test]
fn a_doubt_outlives_the_alignment_it_comes_from() {
    let s = sources();
    let mut w = Workspace::default();
    let find = |c: &str| calls().into_iter().find(|(command, _)| *command == c).unwrap().1;
    // One iteration is not enough: not_converged.
    let cut = format!(r#"{{{},"max_iterations":1}}"#, find(BESTFIT_CMD));
    w.run_solver(BESTFIT_CMD, Some(key(1)), &json(&cut), &s, ACTOR).unwrap();
    assert_eq!(w.model.get(&key(1)).unwrap().status().as_str(), "not_converged");
    let quick = format!(r#"{{{},"preset":"quick"}}"#, find(PICK_PAIRS));
    w.run_solver(PICK_PAIRS, Some(key(2)), &json(&quick), &s, ACTOR).unwrap();
    matrix(&mut w, 3, "\"5\"", Some(2));
    matrix(&mut w, 4, "\"5\"", None);
    let frame = |w: &mut Workspace, n: u8, p: String| {
        w.execute("align.create_frame@1", Some(key(n)), &json(&format!(r#"{{"name":"f{n}",{p}}}"#))).unwrap();
    };
    frame(&mut w, 0x60, format!(r#""mode":"from_alignment","source":"{}""#, key(1)));
    frame(&mut w, 0x61, format!(r#""mode":"nested","parent_alignment":"{}""#, key(2)));
    frame(&mut w, 0x62, format!(r#""mode":"nested","parent_frame":"{}""#, key(0x60)));
    frame(&mut w, 0x63, format!(r#""mode":"from_alignment","source":"{}""#, key(4)));
    let doubt = |w: &Workspace| {
        [0x60, 0x61, 0x62, 0x63].map(|n| {
            let d = w.frame_doubt(key(n));
            (d.status.map(|s| s.as_str()), d.coarse)
        })
    };
    let bad = Some("not_converged");
    let expected = [(bad, false), (None, true), (bad, false), (None, false)];
    assert_eq!(doubt(&w), expected);
    let delete = |w: &mut Workspace, n: u8, mode: &str| {
        let p = format!(r#"{{"alignment":"{}","mode":"{mode}"}}"#, key(n));
        w.execute("align.delete_alignment@1", None, &json(&p)).unwrap();
    };
    delete(&mut w, 1, "reject");
    delete(&mut w, 2, "re_parent");
    delete(&mut w, 4, "reject");
    assert_eq!(doubt(&w), expected, "the frames know it still");
    assert!(w.is_coarse(key(3)), "the matrix is where the rough alignment had it");
}

fn frame(w: &mut Workspace, n: u8, p: &str) {
    w.execute("align.create_frame@1", Some(key(n)), &json(&format!(r#"{{"name":"f{n}",{p}}}"#))).unwrap();
}
fn status(w: &Workspace, n: u8) -> &'static str {
    w.model.get(&key(n)).unwrap().status().as_str()
}
fn delete(n: u8, mode: &str) -> V {
    json(&format!(r#"{{"alignment":"{}","mode":"{mode}"}}"#, key(n)))
}
/// Opens the journal of `w` again without solving.
fn reopened(w: &Workspace) -> Workspace {
    let mut out = Workspace::default();
    for e in w.journal() {
        if out.restore_run(e).is_err() {
            out.replay(e).unwrap();
        }
    }
    out
}

/// A scan that has changed makes its alignment outdated, which no event says. A deletion records it, so
/// that a frame taken from the alignment is no way round afterwards.
#[test]
fn a_deletion_records_that_an_alignment_was_outdated() {
    let s = sources();
    let fit = calls().into_iter().find(|(command, _)| *command == BESTFIT_CMD).unwrap().1;
    for (mode, stale) in [("re_parent", true), ("cascade", true), ("re_parent", false)] {
        let mut w = Workspace::default();
        w.run_solver(BESTFIT_CMD, Some(key(1)), &json(&format!("{{{fit}}}")), &s, ACTOR).unwrap();
        matrix(&mut w, 2, "\"5\"", Some(1));
        matrix(&mut w, 3, "\"5\"", Some(2));
        matrix(&mut w, 4, "\"5\"", None);
        frame(&mut w, 0x60, &format!(r#""mode":"from_alignment","source":"{}""#, key(1)));
        frame(&mut w, 0x61, &format!(r#""mode":"from_alignment","source":"{}""#, key(4)));
        // Another domain registers its results again when a project opens; a cascade would name them.
        for n in [2, 3].into_iter().filter(|_| mode == "re_parent") {
            w.add_result(key(0x70 + n), key(n)).unwrap();
        }
        let outdated = if stale {
            let mut now = w.clone();
            now.mark_outdated(|_| None).unwrap();
            now.outdated()
        } else {
            Default::default()
        };
        let result = w.execute_by("align.delete_alignment@1", None, &delete(1, mode), None, &outdated).unwrap();
        let V::Obj(shown) = &result else { panic!() };
        assert_eq!(shown.contains_key("outdated"), stale, "{result:?}");
        for w in [w.clone(), reopened(&w)] {
            let doubt = |n: u8| w.frame_doubt(key(n)).status.map(|s| s.as_str());
            assert_eq!((doubt(0x60), doubt(0x61)), (stale.then_some("outdated"), None), "{mode}");
            if mode == "re_parent" {
                assert_eq!([2, 3, 4].map(|n| status(&w, n)), ["outdated", "outdated", "ok"]);
            }
        }
        if mode == "re_parent" {
            // What was evaluated in the moved alignments is outdated with them.
            for n in [2, 3, 0x72, 0x73] {
                assert_eq!(w.states.get(&key(n)).unwrap().as_str(), "outdated", "{n:x}");
            }
        }
    }
}

/// A result in a frame is as good as what the frame was taken from, as long as that is there and after.
#[test]
fn a_result_in_a_frame_says_whether_its_place_holds() {
    let s = sources();
    let fit = calls().into_iter().find(|(command, _)| *command == BESTFIT_CMD).unwrap().1;
    let mut w = Workspace::default();
    w.run_solver(BESTFIT_CMD, Some(key(1)), &json(&format!("{{{fit}}}")), &s, ACTOR).unwrap();
    frame(&mut w, 0x60, &format!(r#""mode":"from_alignment","source":"{}""#, key(1)));
    frame(&mut w, 0x61, &format!(r#""mode":"nested","parent_frame":"{}""#, key(0x60)));
    for (n, on) in [(0x70, 1), (0x71, 0x60), (0x72, 0x61)] {
        w.add_result(key(n), key(on)).unwrap();
    }
    let states = |w: &Workspace| [0x70, 0x71, 0x72].map(|n| w.place_state(key(n)));
    assert_eq!(states(&w), [Some("current"); 3]);
    // The scan has changed.
    let mut now = w.clone();
    now.mark_outdated(|_| None).unwrap();
    assert_eq!(states(&now), [Some("outdated"); 3]);
    let mut gone = w.clone();
    gone.execute_by("align.delete_alignment@1", None, &delete(1, "re_parent"), None, &now.outdated()).unwrap();
    assert_eq!(states(&gone), [Some("outdated"); 3]);
    // A sound alignment that is deleted leaves its snapshots as they are (ALN.MODEL.HIER.DEL-005).
    w.execute("align.delete_alignment@1", None, &delete(1, "re_parent")).unwrap();
    assert_eq!(states(&w), [Some("outdated"), Some("current"), Some("current")]);
    assert_eq!(w.place_state(key(0x7f)), None);
}

/// Moving up keeps what is known about a pose: a poor fit stays one, and a fit that found its place itself
/// does not become rough.
#[test]
fn moving_up_changes_no_mark() {
    let s = sources();
    let find = |c: &str| calls().into_iter().find(|(command, _)| *command == c).unwrap().1;
    let quick = json(&format!(r#"{{{},"preset":"quick"}}"#, find(PICK_PAIRS)));
    let mut w = Workspace::default();
    w.run_solver(PICK_PAIRS, Some(key(1)), &quick, &s, ACTOR).unwrap();
    // The same event as a search with a poor fit leaves it.
    let V::Obj(mut event) = parse(&w.journal()[0]).unwrap() else { panic!() };
    let Some(V::Obj(result)) = event.get_mut("result") else { panic!() };
    result.insert("warnings".into(), json(r#"["coarse_alignment","poor_fit"]"#));
    let mut w = Workspace::default();
    w.restore_run(&fid_canon::to_canonical_bytes(&V::Obj(event)).unwrap()).unwrap();
    matrix(&mut w, 2, "\"5\"", Some(1));
    let below = json(&format!(r#"{{{},"parent":"{}"}}"#, find(BESTFIT_CMD), key(2)));
    w.run_solver(BESTFIT_CMD, Some(key(3)), &below, &s, ACTOR).unwrap();
    matrix(&mut w, 4, "\"5\"", Some(2));
    // The fit has too few points to tell whether they lie on the right faces, so that it clears nothing (D-131).
    let marks = |w: &Workspace| [3, 4].map(|n| (w.is_coarse(key(n)), w.is_poor_fit(key(n))));
    assert_eq!(marks(&w), [(false, true), (true, true)]);
    w.execute("align.delete_alignment@1", None, &delete(2, "re_parent")).unwrap();
    assert_eq!(marks(&w), [(false, true), (true, true)], "below the search itself");
    w.execute("align.delete_alignment@1", None, &delete(1, "re_parent")).unwrap();
    assert_eq!(marks(&w), [(false, true), (true, true)], "below nothing");
}

/// The data behind a pose are those that had a part in it. A full fit takes nothing from its parent.
#[test]
fn the_data_behind_a_full_fit_are_its_own() {
    let s = sources();
    let find = |c: &str| calls().into_iter().find(|(command, _)| *command == c).unwrap().1;
    let mut w = Workspace::default();
    w.run_solver(BESTFIT_CMD, Some(key(1)), &json(&format!("{{{}}}", find(BESTFIT_CMD))), &s, ACTOR).unwrap();
    let first: Vec<_> = w.data_behind(key(1)).iter().map(|r| r.id).collect();
    let with = |p: &str| json(&format!(r#"{{{p},"parent":"{}"}}"#, key(1)));
    w.run_solver(RUN_321, Some(key(2)), &with(&find(RUN_321)), &s, ACTOR).unwrap();
    matrix(&mut w, 3, "\"5\"", Some(1));
    let mut own: Vec<_> = w.model.get(&key(2)).unwrap().inputs().iter().map(|r| r.id).collect();
    own.sort();
    assert!(!own.is_empty() && !first.is_empty() && own.iter().all(|k| !first.contains(k)), "{own:?} {first:?}");
    assert_eq!(w.data_behind(key(2)).iter().map(|r| r.id).collect::<Vec<_>>(), own);
    assert_eq!(w.data_behind(key(3)).iter().map(|r| r.id).collect::<Vec<_>>(), first);
}

/// `root_transform` is every parent and then the transform itself.
#[test]
fn the_root_transform_goes_through_all_parents() {
    let s = sources();
    let mut w = Workspace::default();
    matrix(&mut w, 1, "\"5\"", None);
    matrix(&mut w, 2, "\"7\"", Some(1));
    let last = matrix(&mut w, 3, "\"11\"", Some(2));
    let first = |v: &V| match v {
        V::Arr(a) => num(&a[0]),
        _ => panic!("{v:?}"),
    };
    let sum = fid_align::compose_to_root(&w.model, key(3)).unwrap().translation()[0];
    assert_eq!(first(at(at(&last, "root_transform"), "t")), sum);
    assert!((sum - 0.023).abs() < 1e-15 && (first(at(at(&last, "transform"), "t")) - 0.011).abs() < 1e-15);
    let fit = calls().into_iter().find(|(command, _)| *command == BESTFIT_CMD).unwrap().1;
    let solved = json(&format!(r#"{{{fit},"parent":"{}"}}"#, key(3)));
    let solved = w.run_solver(BESTFIT_CMD, Some(key(4)), &solved, &s, ACTOR).unwrap();
    let root = fid_align::compose_to_root(&w.model, key(4)).unwrap().translation();
    let V::Arr(shown) = at(at(&solved, "root_transform"), "t") else { panic!() };
    assert_eq!(shown.iter().map(num).collect::<Vec<_>>(), root.map(|v| if v == 0.0 { 0.0 } else { v }));
}

/// The directions of a lock are those of the frame it names: a rough frame gives a rough place, and a frame
/// behind which an alignment failed gives none.
#[test]
fn a_lock_frame_passes_its_doubt_on() {
    let s = sources();
    let find = |c: &str| calls().into_iter().find(|(command, _)| *command == c).unwrap().1;
    let mut w = Workspace::default();
    let quick = json(&format!(r#"{{{},"preset":"quick"}}"#, find(PICK_PAIRS)));
    w.run_solver(PICK_PAIRS, Some(key(1)), &quick, &s, ACTOR).unwrap();
    let cut = json(&format!(r#"{{{},"max_iterations":1}}"#, find(BESTFIT_CMD)));
    w.run_solver(BESTFIT_CMD, Some(key(2)), &cut, &s, ACTOR).unwrap();
    for n in [1, 2] {
        frame(&mut w, 0x60 + n, &format!(r#""mode":"from_alignment","source":"{}""#, key(n)));
    }
    let locked = |n: u8| json(&format!(r#"{{{},"dof_locks":["rz"],"lock_frame":"f{n}"}}"#, find(RUN_POINT_PAIRS)));
    w.run_solver(RUN_POINT_PAIRS, Some(key(3)), &locked(0x61), &s, ACTOR).unwrap();
    assert!(w.is_coarse(key(3)) && reopened(&w).is_coarse(key(3)));
    let e = w.run_solver(RUN_POINT_PAIRS, Some(key(4)), &locked(0x62), &s, ACTOR).unwrap_err();
    assert_eq!(e.code, "frame_unusable");
}

/// Until 2026-12-23 a result that was evaluated again without an alignment stayed a dependent of the one it had.
/// The entries of that time count and delete it, and are read as they were made; new ones leave it alone.
#[test]
fn entries_that_still_counted_a_released_result_are_read() {
    let set_parent = |w: &mut Workspace, of: u8, parent: u8| {
        let params = json(&format!(r#"{{"alignment":"{}","parent":"{}"}}"#, key(of), key(parent)));
        w.execute_by("align.set_parent@1", None, &params, Some(&ACTOR), &Default::default()).unwrap()
    };
    let cascade = |w: &mut Workspace, n: u8| {
        w.execute_by("align.delete_alignment@1", None, &delete(n, "cascade"), Some(&ACTOR), &Default::default())
    };
    let begin = || {
        let mut w = Workspace::default();
        (1..=4).for_each(|n| drop(matrix(&mut w, n, "\"5\"", None)));
        w.add_result(key(0x70), key(1)).unwrap();
        w.add_result(key(0x71), key(1)).unwrap();
        w
    };
    // The two results: 70 is evaluated without an alignment afterwards, 71 is not.
    let (mut then, mut now) = (begin(), begin());
    now.release_result(key(0x70)).unwrap();
    for w in [&mut then, &mut now] {
        w.add_result(key(0x72), key(2)).unwrap();
        set_parent(w, 1, 2);
        // It was marked by the first step, so that this one did not count it again.
        set_parent(w, 1, 3);
        set_parent(w, 4, 1);
        cascade(w, 1).unwrap();
        cascade(w, 2).unwrap();
    }
    assert_ne!(then.journal(), now.journal());
    for (old, w) in [(true, &then), (false, &now)] {
        let mut read = begin();
        read.release_result(key(0x70)).unwrap();
        for (n, entry) in w.journal()[4..].iter().enumerate() {
            if n == 0 {
                read.add_result(key(0x72), key(2)).unwrap();
            }
            read.replay(entry).unwrap_or_else(|e| panic!("{old} {n}: {e:?}"));
            assert!(!read.edges.contains(&key(0x70)), "{old} {n}");
        }
        assert_eq!(read.journal(), w.journal());
        // An entry that is neither is refused as before.
        let last = String::from_utf8(w.journal()[4].clone()).unwrap();
        let mut read = begin();
        read.release_result(key(0x70)).unwrap();
        read.add_result(key(0x72), key(2)).unwrap();
        let wrong = last.replace(r#""marked_outdated":"#, r#""marked_outdated":1"#);
        assert_ne!(wrong, last);
        assert_eq!(read.replay(wrong.as_bytes()).unwrap_err().code, "replay_mismatch");
    }
}

/// The same where the alignment was taken away with its children moved up: that marked the result as well.
#[test]
fn a_released_result_is_marked_when_its_alignment_goes() {
    let begin = || {
        let mut w = Workspace::default();
        (1..=3).for_each(|n| drop(matrix(&mut w, n, "\"5\"", None)));
        w.add_result(key(0x70), key(1)).unwrap();
        w
    };
    let mut then = begin();
    then.execute_by("align.delete_alignment@1", None, &delete(1, "re_parent"), Some(&ACTOR), &Default::default())
        .unwrap();
    then.add_result(key(0x70), key(3)).unwrap();
    let params = json(&format!(r#"{{"alignment":"{}","parent":"{}"}}"#, key(3), key(2)));
    then.execute_by("align.set_parent@1", None, &params, Some(&ACTOR), &Default::default()).unwrap();
    let mut read = begin();
    read.release_result(key(0x70)).unwrap();
    read.replay(&then.journal()[3]).unwrap();
    read.add_result(key(0x70), key(3)).unwrap();
    read.replay(&then.journal()[4]).unwrap();
}
