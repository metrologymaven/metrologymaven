//! ALN.MODEL.ACTIVE AC-2 to AC-6 on a chain of three known placements, with a test evaluator, and
//! ALN.QA.CMP AC-4 on a failed alignment.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_align::{
    rps_run::{Actor, Cloud, Sources},
    runs::PICK_PAIRS,
    workspace::Workspace,
    AlignmentStamp, AlignmentStatus, PrincipalKind, SET_ACTIVE, SET_MATRIX,
};
use fid_canon::{digest, parse, CValue as V};
use fid_uuid::Uuid;
use std::sync::Arc;

const ACTOR: Actor<'static> = Actor { principal: "user:a", kind: PrincipalKind::Human };

fn key(n: u8) -> Uuid {
    Uuid::parse(&format!("0190a3b2-0000-7000-8000-0000000000{n:02x}")).unwrap()
}
fn activate(w: &mut Workspace, id: &str) -> Result<V, String> {
    w.execute(SET_ACTIVE, None, &V::Obj([("alignment".into(), V::Str(id.into()))].into())).map_err(|e| e.code)
}
/// A0, A1 below it and A2 below that, each a shift along x by 1, 2 and 4 mm.
fn chain() -> Workspace {
    let mut w = Workspace::default();
    for (n, shift) in [(0, 1), (1, 2), (2, 4)] {
        let parent = if n == 0 { String::new() } else { format!(r#","parent":"{}""#, key(n - 1)) };
        let p = format!(
            r#"{{"form":"matrix4","direction":"data_to_reference","order":"row_major","length_unit":"mm","matrix":["1","0","0","{shift}","0","1","0","0","0","0","1","0","0","0","0","1"]{parent}}}"#
        );
        w.run_solver(SET_MATRIX, Some(key(n)), &parse(p.as_bytes()).unwrap(), &Sources::default(), ACTOR).unwrap();
    }
    w
}
/// An evaluator that needs an alignment: its result is the stamp it was evaluated with.
fn evaluate(w: &Workspace) -> Result<AlignmentStamp, String> {
    w.stamp_for_evaluation(true).map(|s| s.expect("an alignment")).map_err(|e| e.code)
}

#[test]
fn an_evaluation_is_stamped_with_what_was_active() {
    let mut w = chain();
    assert_eq!(evaluate(&w).unwrap_err(), "no_active_alignment");
    assert_eq!(w.stamp_for_evaluation(false).unwrap(), None);

    let events = w.journal().len();
    activate(&mut w, &key(2).to_string()).unwrap();
    assert_eq!(w.journal().len(), events + 1);
    let result = evaluate(&w).unwrap();
    let a2 = w.model.get(&key(2)).unwrap();
    assert_eq!((result.alignment, result.digest, result.status), (key(2), a2.digest(), AlignmentStatus::Ok));
    // A0 A1 A2 is a shift by 7 mm: the canonical JSON of that transform, typed here.
    let bits = |x: f64| V::F64Bits(x);
    let row = |x: [f64; 3]| V::Arr(x.map(bits).to_vec());
    let root = V::Obj(
        [
            ("kind".to_string(), V::Str("rigid".into())),
            ("r".into(), V::Arr(vec![row([1., 0., 0.]), row([0., 1., 0.]), row([0., 0., 1.])])),
            ("t".into(), row([0.001 + (0.002 + 0.004), 0., 0.])),
        ]
        .into(),
    );
    let sum = fid_align::compose_to_root(&w.model, key(2)).unwrap().translation()[0];
    assert!((sum - 0.007).abs() < 1e-17);
    if sum == 0.001 + (0.002 + 0.004) {
        assert_eq!(result.root_transform_digest.to_bytes(), digest(&root).unwrap().0);
    }

    // AC-5: another active alignment changes neither the result nor any alignment.
    let before: Vec<_> = w.model.iter().cloned().collect();
    activate(&mut w, &key(1).to_string()).unwrap();
    assert_eq!(w.stamp(key(2)).unwrap(), result);
    assert_ne!(evaluate(&w).unwrap().root_transform_digest, result.root_transform_digest);
    assert_eq!(w.model.iter().cloned().collect::<Vec<_>>(), before);
    assert_eq!(activate(&mut w, "none").unwrap(), {
        V::Obj([("previous".into(), V::Str(key(1).to_string())), ("active".into(), V::Null)].into())
    });
    assert_eq!(evaluate(&w).unwrap_err(), "no_active_alignment");

    // AC-6: the journal gives the same pointer and the same bytes.
    activate(&mut w, &key(0).to_string()).unwrap();
    let mut again = Workspace::default();
    for event in w.journal() {
        if String::from_utf8_lossy(event).contains(SET_MATRIX) {
            again.replay_run(event, &Sources::default()).unwrap();
        } else {
            again.replay(event).unwrap();
        }
    }
    assert_eq!((again.active(), again.journal()), (Some(key(0)), w.journal()));
}

/// REQ-002, REQ-006: a failed alignment cannot be active, one that is outdated says so on the stamp.
#[test]
fn a_failed_alignment_is_refused_and_an_outdated_one_shows() {
    use fid_geo_types::{FrameRef, PointSet};
    let points = |n: usize| {
        let all = [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]];
        let points = PointSet::from_points(FrameRef::from_bytes([0; 16]), &all[..n]).unwrap();
        Arc::new(Cloud { digest: fid_geo_types::digest_point_set(&points).into(), points })
    };
    let mut sources = Sources::default();
    sources.points.insert(key(9), points(3));
    let pair =
        |i: usize| format!(r#"{{"measured":{{"element":"{}","index":{i}}},"reference":[{i},0,{}]}}"#, key(9), i * i);
    let p = parse(format!(r#"{{"pairs":[{},{},{}]}}"#, pair(0), pair(1), pair(2)).as_bytes()).unwrap();
    let mut w = Workspace::default();
    w.run_solver(PICK_PAIRS, Some(key(1)), &p, &sources, ACTOR).unwrap();
    activate(&mut w, &key(1).to_string()).unwrap();
    w.mark_outdated(|_| None).unwrap();
    assert_eq!(evaluate(&w).unwrap().status, AlignmentStatus::Outdated);

    // The scan is there again, but shorter: the pair no longer has its point.
    sources.points.insert(key(9), points(2));
    w.recompute(&[key(9)], Arc::new(sources)).unwrap();
    assert_eq!(w.model.get(&key(1)).unwrap().status(), AlignmentStatus::Failed);
    let events = w.journal().len();
    assert_eq!(activate(&mut w, &key(1).to_string()).unwrap_err(), "alignment_failed");
    assert_eq!(activate(&mut w, &key(7).to_string()).unwrap_err(), "not_found");
    assert_eq!(w.journal().len(), events);
    let ask = parse(format!(r#"{{"a":"{0}","b":"{0}"}}"#, key(1)).as_bytes()).unwrap();
    assert_eq!(w.compare(&ask, &Sources::default()).unwrap_err().code, "alignment_failed");
}
