//! `IO.CLOUD.E57.READ`, AC-1 to AC-4 and AC-6. AC-5 needs the sample files of `corpus/e57.toml`,
//! which is not in the repository.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{obj, text, Bench, Blobs, Seeded};
use fid_canon::CValue;
use fid_geo_types::PointCloud;
use fid_io_cloud::doc::{self, CloudDoc};
use fid_io_cloud::e57::import_command;
use fid_io_e57::cvec::{CvecWriter, FieldColumn, RecordBatch};
use fid_io_e57::xml::{scan_tree, write_tree, FieldDesc, FieldKind, Key, Pose, Precision, ScanDesc, XmlText};
use fid_io_e57::LogicalWriter;
use fid_io_reg::env::import::{ImportParams, ImportRun, PreparedImport};
use fid_replay::ReplayOutcome;
use std::io::Cursor;

/// A scan to write: its name, its pose, its fields and one column for each.
struct Made {
    name: &'static str,
    pose: Option<Pose>,
    fields: Vec<(&'static str, FieldKind)>,
    columns: Vec<FieldColumn>,
}

const DOUBLE: FieldKind = FieldKind::Float { precision: Some(Precision::Double), minimum: None, maximum: None };
const fn whole(max: i64) -> FieldKind {
    FieldKind::Integer { minimum: Some(0), maximum: Some(max) }
}

fn file(scans: &[Made]) -> Vec<u8> {
    let mut w = LogicalWriter::new(Cursor::new(Vec::new()), 1024).unwrap();
    let mut described = Vec::new();
    for s in scans {
        let prototype: Vec<FieldDesc> =
            s.fields.iter().map(|(n, kind)| FieldDesc { name: Key::new(n), kind: *kind }).collect();
        let batch = RecordBatch { fields: s.columns.clone() };
        let mut out = CvecWriter::new(&mut w, &prototype, batch.len() as u64).unwrap();
        out.push(&batch).unwrap();
        described.push(ScanDesc {
            guid: XmlText::new(&format!("{{{}}}", s.name)),
            name: Some(XmlText::new(s.name)),
            description: None,
            pose: s.pose,
            points: out.finish().unwrap(),
            prototype,
            codecs: 0,
            cartesian_bounds: None,
            spherical_bounds: None,
            intensity_limits: None,
            color_limits: None,
        });
    }
    let xml = write_tree(&scan_tree(&XmlText::new("{file}"), &[], &described).unwrap()).unwrap();
    let at = w.physical_position().unwrap();
    w.append(&xml).unwrap();
    w.finish(at, xml.len() as u64).unwrap().0.into_inner()
}

fn triples(seed: u64, n: usize, scale: [f64; 3], from: [f64; 3]) -> Vec<[f64; 3]> {
    let mut s = Seeded(seed);
    (0..n).map(|_| std::array::from_fn(|k| from[k] + scale[k] * s.unit())).collect()
}
fn columns(points: &[[f64; 3]]) -> Vec<FieldColumn> {
    (0..3).map(|k| FieldColumn::F64(points.iter().map(|p| p[k]).collect())).collect()
}
const CARTESIAN: [(&str, FieldKind); 3] = [("cartesianX", DOUBLE), ("cartesianY", DOUBLE), ("cartesianZ", DOUBLE)];

fn first() -> Vec<[f64; 3]> {
    triples(1, 40, [2.0; 3], [-1.0; 3])
}
fn second() -> Vec<[f64; 3]> {
    triples(2, 30, [2.0; 3], [-1.0; 3])
}

/// Scan 0 is where it stands; scan 1 is turned by 90 degrees about z and moved by (1, 2, 3) m.
fn two_scans() -> Vec<u8> {
    let half = std::f64::consts::FRAC_1_SQRT_2;
    let still = Pose { q: [1.0, 0.0, 0.0, 0.0], t: [0.0; 3] };
    let turned = Pose { q: [half, 0.0, 0.0, half], t: [1.0, 2.0, 3.0] };
    let mut fields = CARTESIAN.to_vec();
    fields.extend([("intensity", whole(4000)), ("colorRed", whole(255))]);
    fields.extend([("colorGreen", whole(255)), ("colorBlue", whole(255))]);
    let mut all = columns(&second());
    all.push(FieldColumn::I64((0..30).map(|i| i * 100).collect()));
    all.extend([30, 60, 90].map(|c| FieldColumn::I64((0..30).map(|i| c + i).collect())));
    file(&[
        Made { name: "still", pose: Some(still), fields: CARTESIAN.to_vec(), columns: columns(&first()) },
        Made { name: "turned", pose: Some(turned), fields, columns: all },
    ])
}

/// Range, azimuth and elevation.
fn polar() -> Vec<[f64; 3]> {
    triples(3, 50, [9.5, 6.25, 3.0], [0.5, -3.125, -1.5])
}
fn spherical() -> Vec<u8> {
    let fields = vec![("sphericalRange", DOUBLE), ("sphericalAzimuth", DOUBLE), ("sphericalElevation", DOUBLE)];
    file(&[Made { name: "polar", pose: None, fields, columns: columns(&polar()) }])
}

/// 5 of 100 points are not there, in both ways that the format has.
fn invalid_flags() -> Vec<u8> {
    let mut fields = CARTESIAN.to_vec();
    fields.push(("cartesianInvalidState", whole(2)));
    let mut all = columns(&triples(4, 100, [1.0; 3], [0.0; 3]));
    all.push(FieldColumn::I64((0..100).map(|i| if i % 20 == 7 { 1 + i / 20 % 2 } else { 0 }).collect()));
    file(&[Made { name: "gaps", pose: None, fields, columns: all }])
}

fn bad_pose() -> Vec<u8> {
    let pose = Pose { q: [1.1, 0.0, 0.0, 0.0], t: [0.0; 3] };
    file(&[Made { name: "bad", pose: Some(pose), fields: CARTESIAN.to_vec(), columns: columns(&first()) }])
}

type Maker = fn() -> Vec<u8>;
const FIXTURES: [(&str, Maker); 4] = [
    ("two_scans.e57", two_scans),
    ("spherical.e57", spherical),
    ("invalid_flags.e57", invalid_flags),
    ("bad_pose.e57", bad_pose),
];

fn folder() -> std::path::PathBuf {
    concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/io/cloud/e57/read").into()
}

/// `cargo test -p fid-io-cloud --test e57 -- --ignored write_the_fixtures`
#[test]
#[ignore = "writes the fixtures"]
fn write_the_fixtures() {
    std::fs::create_dir_all(folder()).unwrap();
    for (name, make) in FIXTURES {
        std::fs::write(folder().join(name), make()).unwrap();
    }
}

#[test]
fn the_fixtures_are_what_this_file_makes() {
    for (name, make) in FIXTURES {
        assert!(std::fs::read(folder().join(name)).unwrap() == make(), "{name}");
    }
}

fn params(file: &str) -> ImportParams {
    ImportParams::new(&format!("root://in/{file}"))
}
fn read(bench: &Bench, plan: &PreparedImport) -> Vec<(CloudDoc, PointCloud)> {
    let store = Blobs(&bench.blobs.blobs);
    bench.payloads(plan).iter().map(|p| doc::read(p, &store, 1 << 30).unwrap()).collect()
}
fn bits(cloud: &PointCloud) -> Vec<[u64; 3]> {
    let all = cloud.x().iter().zip(cloud.y()).zip(cloud.z());
    all.map(|((x, y), z)| [x.to_bits(), y.to_bits(), z.to_bits()]).collect()
}
fn bits_of(points: &[[f64; 3]]) -> Vec<[u64; 3]> {
    points.iter().map(|p| p.map(f64::to_bits)).collect()
}
fn report(plan: &PreparedImport) -> String {
    String::from_utf8(fid_canon::to_canonical_bytes(&plan.report().to_cvalue()).unwrap()).unwrap()
}
fn journal(plan: &PreparedImport) -> String {
    String::from_utf8(plan.event().to_json().unwrap()).unwrap()
}

#[test]
fn ac1_ac6_two_scans_keep_their_points_and_their_poses() {
    let command = import_command().unwrap();
    let mut bench = Bench::new("two", &[&command]);
    bench.fixture("e57/read/two_scans.e57");
    let plan = bench.prepare(&command, &params("two_scans.e57")).unwrap();
    let scans = read(&bench, &plan);
    assert_eq!(scans.len(), 2);
    assert_eq!(bits(&scans[0].1), bits_of(&first()));
    assert_eq!(bits(&scans[1].1), bits_of(&second()));

    let pose = scans[1].0.meta.pose.unwrap();
    assert_eq!(pose.t, [1.0, 2.0, 3.0]);
    let turn = [[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]];
    for (row, wanted) in pose.r.iter().flatten().zip(turn.iter().flatten()) {
        assert!((row - wanted).abs() <= 4.0 * f64::EPSILON, "{pose:?}");
    }
    // Only a reader of the element moves the points.
    let (doc, cloud) = scans[1].clone();
    let placed = doc::placed(&doc, cloud).unwrap();
    for (i, p) in second().iter().enumerate() {
        for (got, wanted) in [(placed.x()[i], 1.0 - p[1]), (placed.y()[i], 2.0 + p[0]), (placed.z()[i], 3.0 + p[2])] {
            assert!((got - wanted).abs() < 1e-14);
        }
    }

    assert!(scans[0].1.attributes().intensity.is_none());
    let a = scans[1].1.attributes();
    assert_eq!(a.intensity.as_ref().unwrap()[29], 2900.0);
    assert_eq!(a.colour.as_ref().unwrap()[1], [31, 61, 91]);
    assert_eq!(scans[1].0.meta.precision, Some(["f64"; 3].map(String::from)));

    let (before, recorded) = (bench.tree.clone(), plan.events().to_vec());
    let out = bench.commit(plan);
    assert_eq!(out.event.entities.len(), 2);
    let again = command.replay(&bench.env(&before), &out.event, &recorded).unwrap();
    assert_eq!(again, ReplayOutcome::Identical);
}

#[test]
fn one_scan_and_one_attribute_when_asked() {
    let command = import_command().unwrap();
    let mut bench = Bench::new("one", &[&command]);
    bench.fixture("e57/read/two_scans.e57");
    let mut p = params("two_scans.e57");
    let list = |s: &str| CValue::Arr(vec![text(s)]);
    p.options = obj([("scans", list("{turned}")), ("attributes", list("colour"))]);
    let plan = bench.prepare(&command, &p).unwrap();
    let scans = read(&bench, &plan);
    assert_eq!(scans.len(), 1);
    assert_eq!(bits(&scans[0].1), bits_of(&second()));
    let a = scans[0].1.attributes();
    assert!(a.intensity.is_none() && a.colour.is_some());

    p.options = obj([("scans", list("2"))]);
    let e = bench.prepare(&command, &p).unwrap_err();
    assert!(format!("{e:?}").contains("scan_not_found"), "{e:?}");
}

#[test]
fn ac2_spherical_points_become_cartesian() {
    let command = import_command().unwrap();
    let mut bench = Bench::new("polar", &[&command]);
    bench.fixture("e57/read/spherical.e57");
    let plan = bench.prepare(&command, &params("spherical.e57")).unwrap();
    let (cos, sin) = (|v| fid_num::f::cos(v).unwrap(), |v| fid_num::f::sin(v).unwrap());
    let reference: Vec<[f64; 3]> = polar()
        .iter()
        .map(|[r, a, e]| {
            let flat = r * cos(*e);
            [flat * cos(*a), flat * sin(*a), r * sin(*e)]
        })
        .collect();
    let scans = read(&bench, &plan);
    assert_eq!(bits(&scans[0].1), bits_of(&reference));
    assert_eq!(scans[0].0.meta.converted_from.as_deref(), Some("spherical"));
    assert!(journal(&plan).contains("spherical"), "{}", journal(&plan));
}

#[test]
fn ac3_invalid_points_are_left_out_and_counted() {
    let command = import_command().unwrap();
    let mut bench = Bench::new("gaps", &[&command]);
    bench.fixture("e57/read/invalid_flags.e57");
    let plan = bench.prepare(&command, &params("invalid_flags.e57")).unwrap();
    assert_eq!(read(&bench, &plan)[0].1.len(), 95);
    let report = report(&plan);
    assert!(report.contains("invalid_points_skipped") && report.contains("scan 0: 5"), "{report}");
}

#[test]
fn ac4_a_pose_that_is_no_rotation_is_refused() {
    let command = import_command().unwrap();
    let mut bench = Bench::new("pose", &[&command]);
    bench.fixture("e57/read/bad_pose.e57");
    let e = bench.prepare(&command, &params("bad_pose.e57")).unwrap_err();
    let shown = format!("{e:?}");
    assert!(shown.contains("malformed") && shown.contains("pose_not_unit") && shown.contains("scan: 0"), "{shown}");
    assert!(bench.blobs.blobs.is_empty());
}
