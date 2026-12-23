//! compare.surface_cad and compare.surface_bin: a point without a judgement is told first, with its place.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../../fid-geo-cad/tests/common/solids.rs"]
mod solids;

use fid_canon::CValue;
use fid_geo_frame::Rigid;
use fid_geo_types::{FrameRef, PointCloud};
use fid_scan_cmd::{Cloud, Element, Project, Selection};
use fid_uuid::Uuid;
use solids::{metres, Shape, IDENTITY};

fn get<'a>(v: &'a CValue, path: &[&str]) -> Option<&'a CValue> {
    path.iter().try_fold(v, |v, key| match v {
        CValue::Obj(m) => m.get(*key),
        CValue::Arr(a) => a.get(key.parse::<usize>().ok()?),
        _ => None,
    })
}

fn num(v: &CValue, path: &[&str]) -> f64 {
    match get(v, path) {
        Some(CValue::Num(x)) => *x,
        x => panic!("{path:?}: {x:?}"),
    }
}

#[test]
fn a_point_that_is_not_judged_is_told_first() {
    let frame = FrameRef::from_bytes([1; 16]);
    let [actual, nominal, alignment, faces] = [1, 2, 3, 4].map(Uuid::from_u128);
    // On its axis below the dome alone, a whole circle of the dome is equally near.
    let body = Shape::Dome(11.0, 18.0, 0.03, 16.0).body(IDENTITY).unwrap().body;
    let mask: Vec<bool> = body.faces().iter().map(|f| f.surface().as_nurbs().is_some()).collect();
    // The scan lies elsewhere: places are told as on the nominal.
    let pose = Rigid::new(Rigid::IDENTITY.r(), metres([5.0, 0.0, -2.0])).unwrap();
    let run = |lost: usize| {
        let mut points = vec![metres([-5.0, 0.0, 21.0]); 40];
        for p in points.iter_mut().skip(7).take(lost) {
            *p = metres([-5.0, 0.0, 1.0]);
        }
        let cloud = PointCloud::from_points(frame, &points).unwrap();
        let mut p = Project::default();
        p.elements.insert(actual, Element::Cloud(Box::new(Cloud::new(cloud))));
        p.elements.insert(nominal, Element::Cad { body: Box::new(body.clone()), frame });
        p.elements.insert(alignment, Element::Alignment { from: frame, to: frame, pose });
        let digest = p.elements[&nominal].digest();
        p.selections.insert(faces, Selection { target: nominal, digest, mask: mask.clone() });
        let raw = format!(
            r#"{{"actual":"{actual}","nominal":"{nominal}","alignment":"{alignment}","nominal_selection":"{faces}","method":"shortest","max_distance":1,"max_angle":3}}"#
        );
        let got = p.invoke_mcp("compare_surface_cad", raw.as_bytes());
        (p, got)
    };
    let (_, sound) = run(0);
    let CValue::Obj(sound) = get(&sound.unwrap(), &["report"]).unwrap().clone() else { panic!() };
    // The elements were put in without a journal entry: hence `history_not_known`.
    assert_eq!(
        sound.keys().collect::<Vec<_>>(),
        ["excluded", "history_not_known", "max", "mean", "min", "no_match", "not_judged", "valid"]
    );
    assert_eq!(sound["not_judged"], CValue::Null);

    let (mut p, got) = run(2);
    let got = got.unwrap();
    let CValue::Obj(report) = get(&got, &["report"]).unwrap() else { panic!() };
    assert_eq!(report.keys().next().unwrap(), "attention");
    let Some(CValue::Str(first)) = get(&got, &["report", "attention", "0"]) else { panic!("{got:?}") };
    let why = "the search for the nearest point of a face did not come to an end (2)";
    assert!(first.starts_with(&format!("2 of 40 points (5.00 %) were not judged: {why}. ")), "{first}");
    assert!(first.contains("More than 2 ") && first.contains("(0.000, 0.000, -1.000) mm in the"), "{first}");
    assert_eq!(num(&got, &["report", "not_judged", "count"]), 2.0);
    let lost = ["report", "not_judged", "no_answer"];
    let at = |rest: &[&str]| num(&got, &[&lost[..], rest].concat());
    assert_eq!((at(&["count"]), at(&["limit"])), (2.0, 2.0));
    assert_eq!((at(&["places", "0", "count"]), at(&["places", "0", "size"])), (2.0, 0.0));
    assert_eq!((at(&["points", "1", "index"]), at(&["points", "1", "point", "2"])), (8.0, -1e-3));
    assert_eq!((num(&got, &["report", "valid"]), num(&got, &["report", "no_match"])), (38.0, 2.0));

    // They are in no bin.
    let field = p.journal[0].outputs[0].0;
    let raw = format!(r#"{{"field":"{field}","bands":[-1,1]}}"#);
    let bins = p.invoke_mcp("compare_surface_bin", raw.as_bytes()).unwrap();
    assert_eq!((num(&bins, &["not_judged"]), num(&bins, &["summary", "1", "count"])), (2.0, 38.0));
    assert!(matches!(get(&bins, &["attention", "0"]), Some(CValue::Str(t)) if t.starts_with("2 of the points")));

    // The largest deviations are told with what is not among them, and a label on such a point says why it is empty.
    let raw = format!(r#"{{"field":"{field}","count":1,"separation":0}}"#);
    let extremes = p.invoke_mcp("compare_extreme_search", raw.as_bytes()).unwrap();
    assert_eq!(num(&extremes, &["report", "not_judged"]), 2.0);
    let Some(CValue::Str(told)) = get(&extremes, &["report", "attention", "0"]) else { panic!("{extremes:?}") };
    assert!(told.starts_with("2 of the points were not judged") && told.ends_with("can be among them."), "{told}");
    let raw = format!(r#"{{"source":"{field}","at":[-0.005,0,0.001]}}"#);
    let label = p.invoke_mcp("compare_point_add_label", raw.as_bytes()).unwrap();
    let Some(CValue::Str(why)) = get(&label, &["report", "not_judged"]) else { panic!("{label:?}") };
    assert_eq!(why, "not judged: the search for the nearest point of a face did not come to an end");
    let drawn = p.label(p.journal.last().unwrap().outputs[0].0).unwrap();
    assert_eq!((drawn.value, drawn.note.as_ref()), (None, Some(why)));

    // One more is more than one in twenty.
    let refused = run(3).1.unwrap_err();
    assert_eq!(refused.code, "scan.cmp.not_judged");
    let said = "no deviation is known for at least 3 of 40 points, too many for a comparison. The first is point 7 at (0.000, \
                0.000, -1.000) mm in the coordinates of the nominal: the search for the nearest point of a face did not \
                come to an end. ";
    assert!(refused.detail.starts_with(said), "{}", refused.detail);
}
