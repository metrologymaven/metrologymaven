//! SCAN.CMP.DEV.PRIM: one face without an answer ends a comparison only when it takes most of the points.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../../fid-geo-cad/tests/common/solids.rs"]
mod solids;

#[path = "../../fid-geo-dist/tests/common/blind.rs"]
mod blind;

use core::sync::atomic::AtomicBool;

use blind::{faces, without_an_answer};
use fid_geo_dist::{BatchConfig, BodyError, FaceSetTarget, Unanswered};
use fid_geo_types::{FrameRef, PointSet};
use fid_kci::AlgorithmId;
use fid_scan_cmp::{
    deviation, deviation_field, DevError, DevParams, DevResult, DeviationField, FieldProvenance, Method, NoMatchReason,
    NominalRef, PointError,
};
use fid_types::Digest;
use solids::{metres, Shape, IDENTITY};

const FRAME: FrameRef = FrameRef::from_bytes([7; 16]);
const BOX: Shape = Shape::Box(20.0, 14.0, 9.0);

fn field(set: &FaceSetTarget<'_>, points: &[[f64; 3]], threads: usize) -> Result<DeviationField, DevError> {
    let nominal = NominalRef::Cad(set);
    let points = PointSet::from_points(FRAME, points).unwrap();
    let d = |b: u8| Digest::from_bytes([b; 32]);
    let provenance = FieldProvenance {
        method: Method::Shortest,
        max_distance_m: 1.0,
        max_angle_rad: 3.0,
        alignment_id: "aln-1".to_string(),
        alignment_digest: d(1),
        actual_digest: d(2),
        nominal_digest: d(3),
        nominal_kind: nominal.kind(),
        actual_selection: None,
        nominal_selection: None,
        algorithm_id: AlgorithmId::parse(Method::Shortest.algorithm()).unwrap(),
        kernel_version: "0.0.1".to_string(),
    };
    let config = BatchConfig { threads, ..BatchConfig::default() };
    deviation_field(&points, nominal, provenance, &config, &AtomicBool::new(false))
}

#[test]
fn the_rest_of_the_part_is_compared() {
    let body = BOX.body(IDENTITY).unwrap().body;
    // The face at z = 0.
    let low = body.faces().iter().position(|f| {
        let at = |l: &fid_geo_cad::LoopIx| {
            let c = body.r#loop(*l).unwrap().coedges();
            c.iter().all(|c| {
                body.vertex(body.edge(body.coedge(*c).unwrap().edge()).unwrap().start()).unwrap().point()[2] == 0.0
            })
        };
        f.loops().iter().all(at)
    });
    let low = low.unwrap();
    let blind = without_an_answer(&body, low, true);
    let set = FaceSetTarget::new(&blind, FRAME, &faces(&blind)).unwrap();

    // 1000 points in all, some below the face at the bottom and all others over the one at the top.
    let points = |below: usize| -> Vec<[f64; 3]> {
        let z = |k: usize| if k % 1000 >= 1000 - below { -0.5 } else { 9.25 };
        (0..1000).map(|k| metres([1.0 + 0.018 * k as f64, 7.0, z(k)])).collect()
    };
    for below in [0, 1, 400, 500] {
        let f = field(&set, &points(below), 4).unwrap();
        assert_eq!(f.not_judged().len(), below);
        assert!(f.not_judged().iter().all(|x| x.1 == Unanswered::Refused && x.0 >= 1000 - below as u64));
        for k in 0..1000 - below {
            assert!((f.value(k).unwrap() - 0.25e-3).abs() < 1e-15, "{k}");
        }
    }
    // More than half: one refusal, which names the face, for any number of threads.
    let e = field(&set, &points(501), 1).unwrap_err();
    assert_eq!(field(&set, &points(501), 4).unwrap_err(), e);
    assert_eq!(e.code(), "scan.cmp.projection_failed");
    let DevError::Point { error: PointError::Body(BodyError::Face { face, .. }), .. } = &e else { panic!("{e}") };
    assert_eq!(face, blind.faces()[low].id());
    assert!(e.to_string().contains(&face.to_string()), "{e}");

    let params = DevParams { method: Method::Shortest, max_distance: 1.0, max_angle: 3.0 };
    let one = deviation(points(501)[999], None, NominalRef::Cad(&set), &params);
    assert_eq!(one, Ok(DevResult::NoMatch(NoMatchReason::NotJudged(Unanswered::Refused))));
}
