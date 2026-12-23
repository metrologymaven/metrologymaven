//! The fits that ended in a wrong place without a word in the review of 5d69d1289 (D-131), with scans made anew. Each has to
//! end in the right place or to say that it is in doubt.
#![allow(clippy::unwrap_used, clippy::panic)]

use fid_align::{
    rps_run::{Actor, Cloud, Sources, Surface},
    runs::BESTFIT_CMD,
    workspace::Workspace,
    PrincipalKind,
};
use fid_canon::{parse, CValue as V};
use fid_geo_index::PrimitiveBvh;
use fid_geo_types::{digest_mesh, digest_point_set, FrameRef, Mesh, PointSet};
use fid_num::rng::{Address, Cursor};
use fid_uuid::Uuid;
use std::{array::from_fn, path::Path, sync::Arc};

type P3 = [f64; 3];

fn sub(a: P3, b: P3) -> P3 {
    from_fn(|k| a[k] - b[k])
}
fn cross(a: P3, b: P3) -> P3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn length(a: P3) -> f64 {
    a.iter().map(|x| x * x).sum::<f64>().sqrt()
}

/// A part of `fixtures/aln/parts`: see its README.
fn part(name: &str) -> Surface {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/aln/parts").join(format!("{name}.txt"));
    let text = std::fs::read_to_string(path).unwrap();
    let mut lines = text.lines().map(|l| l.split(' ').map(|x| x.parse::<f64>().unwrap()).collect::<Vec<_>>());
    let n = lines.next().unwrap()[0] as usize;
    let points: Vec<P3> = lines.by_ref().take(n).map(|l| from_fn(|k| l[k] * 1e-3)).collect();
    let faces: Vec<[u64; 3]> = lines.map(|l| from_fn(|k| l[k] as u64)).collect();
    let frame = FrameRef::from_bytes([0; 16]);
    let mesh = Mesh::from_points(frame, &points, &faces).unwrap();
    let bvh = PrimitiveBvh::build(&mesh, &(0..mesh.triangle_count()).collect::<Vec<_>>(), 1).unwrap();
    Surface { digest: digest_mesh(&mesh).into(), mesh, bvh, frame }
}

/// One case: `piece` is what of x was scanned, in millimetres; the scan lies at `R p + T`, `R` as a turn in degrees about
/// the direction of the three numbers, `T` in millimetres.
struct Case {
    part: &'static str,
    piece: [f64; 2],
    n: usize,
    noise_mm: f64,
    turn: P3,
    shift: P3,
    more: &'static str,
    /// Whether the scan has enough of the part to tell the place: then the fit has to find it.
    whole: bool,
}

#[test]
fn no_case_of_the_review_is_wrong_without_a_word() {
    const POINT: &str = r#","metric":"point_to_point""#;
    let flange = |noise_mm, turn, shift| Case {
        part: "a-flange",
        piece: [-1e3, 1e3],
        n: 10_000,
        noise_mm,
        turn,
        shift,
        more: "",
        whole: true,
    };
    let piece =
        |part, piece, n, turn, shift, more| Case { part, piece, n, noise_mm: 0.02, turn, shift, more, whole: false };
    let cases = [
        flange(0.05, [-0.85, 0.07, 58.87], [0.14, 0.58, 0.25]),
        flange(0.005, [0.22, -1.2, 118.32], [1.06, 0.56, 0.31]),
        flange(0.05, [1.15, 1.04, 179.02], [-0.37, -0.51, -0.66]),
        piece("a-chamfer", [0., 46.], 8000, [-91.02, -0.38, 1.87], [2.31, 11.71, 42.91], ""),
        piece("a-boss", [0., 27.], 8000, [-179.15, 1.01, -2.66], [-0.62, 48.79, 35.35], POINT),
        piece("a-ribs", [82., 200.], 15_000, [1.75, -2.02, 1.98], [-30.33, -2.98, -4.76], POINT),
        piece("a-keyshaft", [135., 200.], 4000, [-1.57, 1.87, 16.21], [1.8, -30.93, 2.17], ""),
        piece("a-holeshaft", [-1., 201.], 800, [39.1, -3.1, -6.5], [3.05, 12.53, 1.47], r#","dof_locks":["rx"]"#),
        // By hand with the built program: a groove off the middle, turned round.
        Case { whole: true, noise_mm: 0.01, ..piece("a-groove", [-1., 61.], 8000, [0., 0., 180.], [60., 40., 0.], "") },
    ];
    let key = |n: u8| Uuid::parse(&format!("0190a3b2-0000-7000-8000-0000000000{n:02x}")).unwrap();
    for (seed, c) in cases.iter().enumerate() {
        let part = part(c.part);
        let mut r = Cursor::new(Address { seed: seed as u64, stream: 5 }, 0);
        let corner = |v: u64| part.mesh.vertices().point(v).unwrap();
        let faces: Vec<[P3; 3]> = part.mesh.triangles().map(|t| t.map(corner)).collect();
        let mut total = 0.0;
        let sums: Vec<f64> = faces
            .iter()
            .map(|t| {
                total += length(cross(sub(t[1], t[0]), sub(t[2], t[0])));
                total
            })
            .collect();
        let mut truth = Vec::new();
        while truth.len() < c.n {
            let at = r.uniform_f64() * total;
            let [p, q, s] = faces[sums.partition_point(|x| *x < at).min(faces.len() - 1)];
            let (u, v) = (r.uniform_f64().sqrt(), r.uniform_f64());
            let x: P3 = from_fn(|k| (1.0 - u) * p[k] + u * (1.0 - v) * q[k] + u * v * s[k]);
            if (c.piece[0]..=c.piece[1]).contains(&(1e3 * x[0])) {
                truth.push(x);
            }
        }
        let angle = length(c.turn);
        let (d, (sin, cos)) = (c.turn.map(|x| x / angle), angle.to_radians().sin_cos());
        let seen: Vec<P3> = truth
            .iter()
            .map(|p| {
                let (w, along) = (cross(d, *p), (0..3).map(|k| p[k] * d[k]).sum::<f64>());
                from_fn(|k| {
                    let turned = cos * p[k] + sin * w[k] + (1.0 - cos) * along * d[k];
                    turned + 1e-3 * (c.shift[k] + c.noise_mm * (2.0 * r.uniform_f64() - 1.0))
                })
            })
            .collect();
        let points = PointSet::from_points(part.frame, &seen).unwrap();
        let mut s = Sources { surfaces: Some([(key(2), Arc::new(part))].into()), ..Default::default() };
        s.points.insert(key(1), Arc::new(Cloud { digest: digest_point_set(&points).into(), points }));
        let p = format!(r#"{{"measured":"{}","reference":"{}"{}}}"#, key(1), key(2), c.more);
        let actor = Actor { principal: "user:a", kind: PrincipalKind::Human, session: None };
        let mut w = Workspace::default();
        let V::Obj(made) = w.run_solver(BESTFIT_CMD, Some(key(9)), &parse(p.as_bytes()).unwrap(), &s, actor).unwrap()
        else {
            panic!()
        };
        let pose = w.model.get(&key(9)).unwrap().transform();
        let off =
            truth.iter().zip(&seen).map(|(t, p)| length(sub(pose.apply_point(p).unwrap(), *t))).fold(0.0, f64::max);
        let V::Arr(doubts) = &made["doubts"] else { panic!() };
        let codes: Vec<_> =
            doubts.iter().filter_map(|d| if let V::Obj(o) = d { Some(&o["code"]) } else { None }).collect();
        println!("{seed} {} off {:.3} mm {:?} {codes:?}", c.part, 1e3 * off, made["status"]);
        let right = off < 2e-3;
        // The flange has one hole more, which goes through: it does not look the same after a sixth of a turn.
        assert!(c.part != "a-flange" || !codes.contains(&&V::Str("symmetric_part".into())), "{codes:?}");
        // A note is no doubt about where it ended.
        let said = codes.iter().any(|c| matches!(c, V::Str(c) if !fid_align::doubts::is_note(c)));
        assert!(right || said && !c.whole, "{seed} {}: off by {:.3} mm, {codes:?}", c.part, 1e3 * off);
    }
}
