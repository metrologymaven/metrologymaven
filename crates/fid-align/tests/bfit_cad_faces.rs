//! A best-fit to some faces of a CAD body takes the points of the scan that belong to them (D-131).
#![allow(clippy::unwrap_used, clippy::panic)]

use fid_align::{
    rps_run::{Actor, CadSource, Cloud, Sources},
    runs::BESTFIT_CMD,
    workspace::Workspace,
    PrincipalKind,
};
use fid_canon::{parse, CValue as V};
use fid_geo_cad::{
    Body, BodyBuilder, Curve2, CurveDef, CurveParams, Frame as CadFrame, Sense, SurfaceDef, SurfaceParams,
};
use fid_geo_types::{digest_point_set, FrameRef, PointSet};
use fid_num::rng::{Address, Cursor};
use fid_uuid::Uuid;
use std::{array::from_fn, sync::Arc};

#[path = "../../fid-geo-cad/tests/common/solids.rs"]
mod solids;

type P3 = [f64; 3];
const HALF: P3 = [0.03, 0.02, 0.01];

/// The box with [`HALF`] as a body.
fn box_body() -> Body {
    let mut b = BodyBuilder::new(*b"aln-bfit-edges-1");
    let corner = |k: usize| -> P3 { from_fn(|i| if k >> i & 1 == 1 { HALF[i] } else { -HALF[i] }) };
    let unit = |i: usize| -> P3 { from_fn(|k| f64::from(u8::from(k == i))) };
    let v: Vec<_> = (0..8).map(|k| b.add_vertex(corner(k), None)).collect();
    let mut edges = Vec::new();
    for (k, i) in (0..24).map(|n| (n / 3, n % 3)).filter(|(k, i)| k >> i & 1 == 0) {
        let frame = CadFrame { origin: corner(k), axis: unit((i + 1) % 3), ref_dir: unit(i) };
        let line = CurveDef::analytic(CurveParams::Line { frame }).unwrap();
        edges.push((k, k | 1 << i, b.add_edge(Some(line), v[k], v[k | 1 << i], [0.0, 2.0 * HALF[i]], None)));
    }
    let mut faces = Vec::new();
    for (a, up) in (0..6).map(|n| (n / 2, n % 2)) {
        let (u, w) = ((a + 1) % 3, (a + 2) % 3);
        let mut ring = [0, 1 << u, 1 << u | 1 << w, 1 << w].map(|k| k | up << a);
        if up == 0 {
            ring.reverse();
        }
        let sides = (0..4).map(|k| (ring[k], ring[(k + 1) % 4]));
        let coedges = sides.map(|(from, to)| {
            let same = edges.iter().find(|e| (e.0, e.1) == (from, to));
            let e = same.or_else(|| edges.iter().find(|e| (e.0, e.1) == (to, from))).unwrap();
            // Only the top needs its curves given: the others lie on their planes.
            let trim = (a == 2 && up == 1).then(|| {
                let (p, q) = (corner(e.0), corner(e.1));
                let d = [q[0] - p[0], q[1] - p[1]];
                Curve2::line([p[0], p[1]], d.map(|x| x / d[0].hypot(d[1]))).unwrap()
            });
            b.add_coedge(e.2, if same.is_some() { Sense::Same } else { Sense::Reversed }, trim, None)
        });
        let ring = coedges.collect();
        let ring = b.add_loop(ring, true, None);
        let origin = unit(a).map(|x| if up == 1 { x * HALF[a] } else { -x * HALF[a] });
        let axis = unit(a).map(|x| if up == 1 { x } else { -x });
        let plane = SurfaceDef::analytic(SurfaceParams::Plane { frame: CadFrame { origin, axis, ref_dir: unit(u) } });
        faces.push(b.add_face(plane.unwrap(), Sense::Same, vec![ring], None));
    }
    b.add_shell(faces, true);
    b.build().unwrap()
}

#[test]
fn a_fit_to_three_faces_of_a_body_is_not_pulled_by_the_others() {
    let mut c = Cursor::new(Address { seed: 1, stream: 2 }, 0);
    let mut side = || 2.0 * c.uniform_f64() - 1.0;
    // All six faces, and the scan lies some tenths of a millimetre off.
    let truth: Vec<P3> = (0..1200)
        .map(|n| {
            let (a, up) = (n / 2 % 3, if n % 2 == 0 { 1.0 } else { -1.0 });
            from_fn(|k| if k == a { up * HALF[k] + 1e-5 * side() } else { HALF[k] * side() })
        })
        .collect();
    let seen: Vec<P3> = truth.iter().map(|p| [p[0] + 4e-4, p[1] - 3e-4, p[2] + 2e-4]).collect();
    let world = FrameRef::from_bytes([0; 16]);
    let key = |n: u8| Uuid::parse(&format!("0190a3b2-0000-7000-8000-0000000000{n:02x}")).unwrap();
    let points = PointSet::from_points(world, &seen).unwrap();
    let mut s = Sources::default();
    s.points.insert(key(1), Arc::new(Cloud { digest: digest_point_set(&points).into(), points }));
    let body = CadSource { digest: fid_types::Digest::from([3; 32]), body: Box::new(box_body()), frame: world };
    s.bodies.insert(key(2), Arc::new(body));
    let p = format!(r#"{{"measured":"{}","reference":"{}","reference_selection":[1,3,5]}}"#, key(1), key(2));
    let actor = Actor { principal: "user:a", kind: PrincipalKind::Human, session: None };
    let mut w = Workspace::default();
    let made = w.run_solver(BESTFIT_CMD, Some(key(9)), &parse(p.as_bytes()).unwrap(), &s, actor).unwrap();
    let V::Obj(made) = made else { panic!() };
    assert_eq!(made["status"], V::Str("ok".into()));
    // On a body no other places are tried yet, and that is said.
    let V::Arr(doubts) = &made["doubts"] else { panic!() };
    assert_eq!(doubts.len(), 1, "{doubts:?}");
    assert!(w.has_doubt(key(9), fid_align::doubts::NOT_TRIED));
    let pose = w.model.get(&key(9)).unwrap().transform();
    for (p, q) in truth.iter().zip(&seen) {
        let r = pose.apply_point(q).unwrap();
        assert!((0..3).all(|k| (r[k] - p[k]).abs() < 5e-6), "{r:?} {p:?}");
    }
}

/// 380 points on a dome and 20 on its axis below it, which have no nearest place on it: every way to it is as long. Moved a
/// little beside the axis they have one, and turn the part. So a fit that leaves them out has to say so.
#[test]
fn points_without_a_nearest_place_are_named() {
    let key = |n: u8| Uuid::parse(&format!("0190a3b2-0000-7000-8000-0000000000{n:02x}")).unwrap();
    use solids::{metres, Shape, IDENTITY};
    let fit = |beside: f64| {
        let mut points: Vec<P3> = (0..380)
            .map(|i| {
                let r = 10.5 * ((f64::from(i) + 0.5) / 380.0).sqrt();
                let (sin, cos) = (f64::from(i) * 2.399_963_229_728_653).sin_cos();
                metres([r * cos, r * sin, 18.0 - 0.03 * r * r])
            })
            .collect();
        points.extend([metres([beside, 0.0, -1.0]); 20]);
        let world = FrameRef::from_bytes([0; 16]);
        let set = PointSet::from_points(world, &points).unwrap();
        let mut s = Sources::default();
        s.points.insert(key(1), Arc::new(Cloud { digest: digest_point_set(&set).into(), points: set }));
        let body = Shape::Dome(11.0, 18.0, 0.03, 16.0).body(IDENTITY).unwrap().body;
        let dome = body.faces().iter().position(|f| f.surface().as_nurbs().is_some()).unwrap();
        let body = CadSource { digest: fid_types::Digest::from([3; 32]), body: Box::new(body), frame: world };
        s.bodies.insert(key(2), Arc::new(body));
        let all: Vec<String> = (0..400).map(|i| i.to_string()).collect();
        let p = format!(
            r#"{{"measured":"{}","reference":"{}","metric":"point_to_point","reference_selection":[{dome}],"measured_selection":[{}]}}"#,
            key(1),
            key(2),
            all.join(",")
        );
        let actor = Actor { principal: "user:a", kind: PrincipalKind::Human, session: None };
        let mut w = Workspace::default();
        let made = w.run_solver(BESTFIT_CMD, Some(key(9)), &parse(p.as_bytes()).unwrap(), &s, actor);
        (made, w.has_doubt(key(9), fid_align::doubts::NO_ANSWER))
    };
    let of = |made: Result<V, fid_align::workspace::EditError>| match made.unwrap() {
        V::Obj(made) => made["n_without_answer"].clone(),
        _ => panic!(),
    };
    let ((left_out, named), (beside, not)) = (fit(0.0), fit(0.05));
    assert_eq!((of(left_out), named, of(beside), not), (V::Num(20.0), true, V::Num(0.0), false));
}
