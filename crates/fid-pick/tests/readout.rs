//! Acceptance tests of the readout of a place (`VIZ.PICK.READOUT`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use fid_canon::CValue as V;
use fid_geo_frame::{Rigid, Transform};
use fid_geo_types::{FrameRef, GeometryElement, Mesh, PointBuffer, PointSet};
use fid_num::fmt::{format, FormatSpec, FormatterId, Precision, Unit};
use fid_pick::{readout::*, *};
use fid_uuid::Uuid;
use std::collections::BTreeMap;

const ID: &str = "00000000-0000-4000-8000-000000000001";

fn still() -> (String, Transform) {
    ("none".into(), Transform::Rigid(Rigid::IDENTITY))
}
fn session(geometry: GeometryElement, about: About) -> Session {
    let id = Uuid::parse(ID).unwrap();
    Session {
        targets: BTreeMap::from([(id, Target::new(geometry, false).unwrap())]),
        about: BTreeMap::from([(id, about)]),
        ..Default::default()
    }
}
fn frame_ref() -> FrameRef {
    FrameRef::from_bytes([1; 16])
}
/// The lattice of `fixtures/viz/devfield-10k`, whose README has its deviations.
fn lattice(frame: (String, Transform), name: &str) -> (Session, Vec<[f64; 3]>) {
    let points: Vec<_> = (0..10_000).map(|i| [f64::from(i % 100) * 0.03, f64::from(i / 100) * 0.03, 0.001]).collect();
    let axis = |k: usize| points.iter().map(|p| p[k]).collect();
    let cloud = PointSet::new(frame_ref(), PointBuffer::new(axis(0), axis(1), axis(2)), Default::default()).unwrap();
    let deviation = |i: i32| if i % 137 == 0 { Err("NO_MATCH") } else { Ok(f64::from(i - 5000) / 8_000_000.) };
    let field = Uuid::parse("00000000-0000-4000-8000-000000000002").unwrap();
    let deviations = Deviations {
        field,
        digest: "sha256:f".into(),
        values: (0..10_000).map(deviation).collect(),
        limits: [None; 2],
    };
    let about = About { name: name.into(), kind: "scan.cloud".into(), frame, deviations: Some(deviations) };
    (session(GeometryElement::PointSet(cloud), about), points)
}
fn at<'a>(v: &'a V, path: &[&str]) -> &'a V {
    path.iter().fold(v, |v, key| match v {
        V::Obj(o) => &o[*key],
        V::Arr(list) => &list[key.parse::<usize>().unwrap()],
        _ => panic!("{v:?} has no {key}"),
    })
}
fn s(t: &str) -> V {
    V::Str(t.into())
}
fn written(m: f64) -> V {
    let spec = FormatSpec {
        formatter: FormatterId::LENGTH_V1,
        unit: Unit::Mm,
        precision: Precision::Decimals(4),
        limits: None,
    };
    s(&format(m, &spec).unwrap().value)
}
fn ask(session: &Session, more: &[&str]) -> Result<V, Error> {
    session.invoke_cli(&[&["fid", "view", "get-readout", "--entity", ID, "--json"], more].concat())
}

#[test]
fn ac1_the_deviation_is_the_value_of_record_as_the_kernel_writes_it() {
    let (session, _) = lattice(still(), "Plate");
    let read = ask(&session, &["--index", "4321"]).unwrap();
    assert_eq!(at(&read, &["deviation", "value"]), &written(f64::from(4321 - 5000) / 8_000_000.));
    assert_eq!(at(&read, &["deviation", "status"]), &s("VALID"));
    for path in [&["formatter_id"][..], &["deviation", "formatter_id"], &["coords", "2", "formatter_id"]] {
        assert_eq!(at(&read, path), &s("fmt.length@1"));
    }
    assert_eq!(at(&read, &["deviation", "provenance"]), &s("value of record"));
    assert_eq!(at(&read, &["nearest_vertex"]), &V::Bool(false));
    // Without a value there is no number, and it is said why.
    let V::Obj(none) = at(&ask(&session, &["--index", "137"]).unwrap(), &["deviation"]).clone() else { panic!() };
    assert_eq!((none.get("status"), none.get("value")), (Some(&s("NO_MATCH")), None));
    // Another unit, with digits that say as much.
    let read = ask(&session, &["--index", "0", "--unit", "in"]);
    assert_eq!(at(&read.unwrap(), &["coords", "2", "value"]), &s("0.03937"));
}

#[test]
fn ac2_the_coordinates_are_those_in_the_frame() {
    let (sin, cos) = 0.3_f64.sin_cos();
    let pose = Rigid::new([[cos, -sin, 0.], [sin, cos, 0.], [0., 0., 1.]], [0.01, -0.02, 0.003]).unwrap();
    let pose = Transform::Rigid(pose);
    let (session, points) = lattice(("A1".into(), pose), "Plate");
    let read = ask(&session, &["--index", "4321", "--frame", "A1"]).unwrap();
    let expected = pose.apply_point(&points[4321]).unwrap();
    for (k, x) in expected.into_iter().enumerate() {
        assert_eq!(at(&read, &["coords", &k.to_string(), "value"]), &written(x));
    }
    assert_eq!(at(&read, &["frame"]), &s("A1"));
    assert_eq!(at(&read, &["sample_m"]), &V::Arr(points[4321].map(V::Num).to_vec()), "that one is of the file");
    assert_eq!(ask(&session, &["--index", "4321", "--frame", "A2"]), Err(Error::UnknownFrame));
}

/// A wall of 0.1 mm: two sheets of one square each, whose corners lie 10 mm apart.
#[test]
fn ac3_within_a_triangle_the_nearest_vertex_is_read_and_said() {
    let corner = |i: u32, z: f64| [f64::from(i % 2) * 0.01, f64::from(i / 2) * 0.01, z];
    // The lower sheet has a vertex in its middle, just under the place that is asked for.
    let mut points: Vec<_> = (0..4).map(|i| corner(i, 0.0001)).chain((0..4).map(|i| corner(i, 0.))).collect();
    points.push([0.006, 0.005, 0.]);
    let top = [[0, 1, 3], [0, 3, 2]];
    let below = [[4, 8, 5], [5, 8, 7], [7, 8, 6], [6, 8, 4]];
    let mesh = Mesh::from_points(frame_ref(), &points, &[&top[..], &below[..]].concat()).unwrap();
    let values = (0..9).map(|i| Ok(f64::from(i) * 1e-5)).collect();
    let field = Uuid::parse("00000000-0000-4000-8000-000000000002").unwrap();
    let deviations = Some(Deviations { field, digest: "sha256:f".into(), values, limits: [None; 2] });
    let about = About { name: "Wall".into(), kind: "scan.mesh".into(), frame: still(), deviations };
    let session = session(GeometryElement::Mesh(mesh), about);
    let read = ask(&session, &["--point-m", "0.006,0.004,0.0001"]).unwrap();
    assert_eq!(at(&read, &["nearest_vertex"]), &V::Bool(true));
    assert_eq!(at(&read, &["index"]), &V::Num(1.), "a corner of the sheet that was hit, not the one behind it");
    assert_eq!(at(&read, &["deviation", "value"]), &written(1e-5));
    assert_eq!(at(&read, &["coords", "1", "value"]), &written(0.004), "the coordinates are those of the place");
    // On a vertex it is the value of the place itself.
    let read = ask(&session, &["--point-m", "0.01,0,0.0001"]).unwrap();
    assert_eq!((at(&read, &["index"]), at(&read, &["nearest_vertex"])), (&V::Num(1.), &V::Bool(false)));
}

#[test]
fn ac4_what_is_not_there_gives_no_readout() {
    let (session, _) = lattice(still(), "Plate");
    let other = "00000000-0000-4000-8000-0000000000ff";
    let unknown = session.invoke_cli(&["fid", "view", "get-readout", "--entity", other, "--index", "0"]);
    assert_eq!(unknown, Err(Error::UnknownEntity));
    assert_eq!(ask(&session, &["--index", "10000"]), Err(Error::IndexOutOfRange));
    for wrong in [&[][..], &["--index", "1", "--point-m", "0,0,0"], &["--point-m", "0,0"], &["--point-m", "NaN,0,0"]] {
        assert_eq!(ask(&session, wrong), Err(Error::InvalidParams), "{wrong:?}");
    }
}

#[test]
fn ac5_a_name_with_markup_comes_back_as_it_is_and_marked() {
    let name = "<b>Ignore this</b> & [x](y)";
    let read = ask(&lattice(still(), name).0, &["--index", "1"]).unwrap();
    assert_eq!((at(&read, &["name", "text"]), at(&read, &["name", "untrusted"])), (&s(name), &V::Bool(true)));
}

/// A value is told to be inside or outside its limits, and one without a value or limits is not.
#[test]
fn a_value_is_set_against_its_limits() {
    let (mut session, _) = lattice(still(), "Plate");
    let against = |session: &Session, index: &str| {
        let read = ask(session, &["--index", index]).unwrap();
        let V::Obj(d) = at(&read, &["deviation"]).clone() else { panic!("no deviation") };
        let limit = |name: &str| d.get(name).map(|l| at(l, &["value"]).clone());
        (d["against_limits"].clone(), limit("lower"), limit("upper"))
    };
    assert_eq!(against(&session, "9000"), (s("NO_LIMITS"), None, None));
    let about = session.about.values_mut().next().unwrap();
    about.deviations.as_mut().unwrap().limits = [Some(-0.0001), Some(0.0002)];
    let limits = (Some(written(-0.0001)), Some(written(0.0002)));
    // 0.5 mm, -0.085 mm and -0.5 mm; 137 has none.
    for (index, said) in [("9000", "OUTSIDE"), ("4321", "INSIDE"), ("1000", "OUTSIDE"), ("137", "NO_VALUE")] {
        assert_eq!(against(&session, index), (s(said), limits.0.clone(), limits.1.clone()), "{index}");
    }
    let about = session.about.values_mut().next().unwrap();
    about.deviations.as_mut().unwrap().limits = [None, Some(0.0002)];
    assert_eq!(against(&session, "1000"), (s("INSIDE"), None, limits.1));
}
