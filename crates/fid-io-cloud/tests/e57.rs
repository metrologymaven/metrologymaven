//! `IO.CLOUD.E57.READ`, AC-1 to AC-4 and AC-6. AC-5 needs the sample files of `corpus/e57.toml`,
//! which is not in the repository.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{obj, text, Bench, Blobs, Seeded};
use fid_canon::CValue;
use fid_geo_types::{AttributeSet, PointBuffer, PointCloud};
use fid_io_cloud::doc::{self, CloudDoc};
use fid_io_cloud::e57::{export_command, import_command, ScanExport};
use fid_io_e57::cvec::{CvecWriter, FieldColumn, RecordBatch};
use fid_io_e57::xml::{scan_tree, write_tree, FieldDesc, FieldKind, Key, Pose, Precision, ScanDesc, XmlText};
use fid_io_e57::LogicalWriter;
use fid_io_reg::env::export::{ExportEnv, ExportError, ExportParams, ExportRun, SourceRef};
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
    file_with(scans, |_| {})
}

/// The same with what it says about each scan changed, and nothing of the data.
fn file_with(scans: &[Made], change: impl Fn(&mut ScanDesc)) -> Vec<u8> {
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
    described.iter_mut().for_each(change);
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

/// libE57, which most scanner programs use, writes zero as an element without a value.
#[test]
fn a_file_of_libe57_has_its_zeros() {
    let command = import_command().unwrap();
    let mut bench = Bench::new("zeros", &[&command]);
    bench.fixture("e57/read/zeros_pye57.e57");
    let plan = bench.prepare(&command, &params("zeros_pye57.e57")).unwrap();
    let scans = read(&bench, &plan);
    let [(doc, cloud)] = &scans[..] else { panic!("{}", scans.len()) };
    assert_eq!(bits(cloud), bits_of(&[[0.0; 3], [1.5, 0.0, 0.0], [0.0, 2.25, -0.5]]));
    assert_eq!(cloud.attributes().intensity.as_ref().unwrap()[..], [0.0, 0.5, 1.0]);
    let pose = doc.meta.pose.unwrap();
    assert_eq!((pose.t, pose.r), ([0.0; 3], [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]));
    assert!(plan.event().to_json().is_ok() && report(&plan).contains("\"warnings\":[]"), "{}", report(&plan));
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

/// The ID of a scan is that of its place in the file, so a selection does not change it.
#[test]
fn the_scans_of_one_file_come_in_one_after_the_other() {
    let command = import_command().unwrap();
    let mut bench = Bench::new("scans", &[&command]);
    bench.fixture("e57/read/two_scans.e57");
    let all = bench.prepare(&command, &params("two_scans.e57")).unwrap().event().entities.clone();
    let pick = |scan: &str| {
        let mut p = params("two_scans.e57");
        p.options = obj([("scans", CValue::Arr(vec![text(scan)]))]);
        p
    };
    let mut found = Vec::new();
    for scan in ["1", "0"] {
        let plan = bench.prepare(&command, &pick(scan)).unwrap();
        let (before, recorded) = (bench.tree.clone(), plan.events().to_vec());
        let out = bench.commit(plan);
        found.push(out.event.entities[0]);
        let again = command.replay(&bench.env(&before), &out.event, &recorded).unwrap();
        assert_eq!(again, ReplayOutcome::Identical);
    }
    found.reverse();
    assert_eq!(found, all);
    let e = bench.prepare(&command, &pick("1")).unwrap_err();
    assert_eq!(e.code(), "id_collision");
    assert!(e.to_string().contains(&found[1].to_string()) && e.to_string().contains("already"), "{e}");
}

/// Every point of a cloud has the same attributes, so one that the file calls invalid is zero, and
/// the report says how many are.
#[test]
fn invalid_attributes_are_counted() {
    let mut fields = CARTESIAN.to_vec();
    let mut all = columns(&triples(4, 100, [1.0; 3], [0.0; 3]));
    let every = |n: i64| FieldColumn::I64((0..100).map(|i| i64::from(i % n == 0)).collect());
    let full = || FieldColumn::I64(vec![200; 100]);
    fields.extend([("intensity", whole(255)), ("isIntensityInvalid", whole(1))]);
    all.extend([full(), every(10)]);
    fields.extend([("colorRed", whole(255)), ("colorGreen", whole(255)), ("colorBlue", whole(255))]);
    all.extend([full(), full(), full()]);
    fields.extend([("isColorInvalid", whole(1)), ("timeStamp", whole(255)), ("isTimeStampInvalid", whole(1))]);
    all.extend([every(20), full(), every(50)]);
    let command = import_command().unwrap();
    let mut bench = Bench::new("attributes", &[&command]);
    bench.put("a.e57", &file(&[Made { name: "a", pose: None, fields, columns: all }]));
    let plan = bench.prepare(&command, &params("a.e57")).unwrap();
    assert_eq!(read(&bench, &plan)[0].1.len(), 100);
    let report = report(&plan);
    for detail in ["scan 0: intensity of 10 points", "scan 0: colour of 5 points", "scan 0: timestamp of 2 points"] {
        assert!(report.contains("invalid_attributes_zero") && report.contains(detail), "{detail}: {report}");
    }
}

/// Every import of these is refused, stores nothing and takes neither long nor much memory.
fn refused(bench: &mut Bench, name: &str, bytes: &[u8]) {
    let command = import_command().unwrap();
    bench.put("x.e57", bytes);
    let started = std::time::Instant::now();
    let answer = bench.prepare(&command, &params("x.e57"));
    assert!(answer.is_err(), "{name} was imported");
    assert!(bench.blobs.blobs.is_empty(), "{name}: {} blobs", bench.blobs.blobs.len());
    assert!(started.elapsed().as_secs() < 20, "{name}: {:?}", started.elapsed());
}

#[test]
fn hostile_files_are_refused() {
    let command = import_command().unwrap();
    let mut bench = Bench::new("hostile", &[&command]);
    let good = two_scans();
    // The numbers of the file header, with a checksum of the page that fits them.
    let page = 1024;
    for (field, at, len) in
        [("version", 8, 4), ("length", 16, 8), ("xml offset", 24, 8), ("xml length", 32, 8), ("page size", 40, 8)]
    {
        for value in [u64::MAX, 1 << 62, 1 << 40, 1 << 31, 48, 1, 0] {
            let mut bytes = good.clone();
            bytes[at..at + len].copy_from_slice(&value.to_le_bytes()[..len]);
            let sum = fid_io_e57::crc32c(&bytes[..page - 4]).to_be_bytes();
            bytes[page - 4..page].copy_from_slice(&sum);
            if bytes != good {
                refused(&mut bench, &format!("{field} {value}"), &bytes);
            }
        }
    }
    // Where the points are, and how many.
    let scan = || [Made { name: "s", pose: None, fields: CARTESIAN.to_vec(), columns: columns(&first()) }];
    for value in [u64::MAX, (1 << 63) - 1, 1 << 40, 41, 39] {
        refused(&mut bench, &format!("{value} points"), &file_with(&scan(), |s| s.points.records = value));
    }
    for value in [u64::MAX, (1 << 63) - 1, 1 << 40, 0, 1, 47, 1020] {
        refused(&mut bench, &format!("points at {value}"), &file_with(&scan(), |s| s.points.offset = value));
    }
    // A field with one possible value takes no room in the file, so the file can claim any number.
    let same = FieldKind::Integer { minimum: Some(5), maximum: Some(5) };
    let fields = vec![("cartesianX", same), ("cartesianY", same), ("cartesianZ", same)];
    let columns = (0..3).map(|_| FieldColumn::I64(vec![5; 10])).collect();
    let bomb = file_with(&[Made { name: "b", pose: None, fields, columns }], |s| s.points.records = 1 << 40);
    refused(&mut bench, "points without data", &bomb);
    // Cut anywhere.
    for end in (0..good.len()).step_by(97) {
        refused(&mut bench, &format!("the first {end} bytes"), &good[..end]);
    }
}

/// The refusal of one scan says what to do, too.
#[test]
fn a_scan_without_its_data_says_what_to_do() {
    let command = import_command().unwrap();
    let mut bench = Bench::new("no-data", &[&command]);
    let same = FieldKind::Integer { minimum: Some(5), maximum: Some(5) };
    let fields = vec![("cartesianX", same), ("cartesianY", same), ("cartesianZ", same)];
    let columns = (0..3).map(|_| FieldColumn::I64(vec![5; 10])).collect();
    bench
        .put("one.e57", &file_with(&[Made { name: "b", pose: None, fields, columns }], |s| s.points.records = 1 << 40));
    let e = bench.prepare(&command, &params("one.e57")).unwrap_err().to_string();
    assert!(e.contains("more_points_than_data") && e.contains("export it again") && e.contains("in 1 scan,"), "{e}");
}

/// Each scan alone claims no more points than the file could hold, but all of them together do.
#[test]
fn many_scans_without_data_are_refused_together() {
    let command = import_command().unwrap();
    let mut bench = Bench::new("sum", &[&command]);
    let same = FieldKind::Integer { minimum: Some(5), maximum: Some(5) };
    let scan = || Made {
        name: "s",
        pose: None,
        fields: vec![("cartesianX", same), ("cartesianY", same), ("cartesianZ", same)],
        columns: (0..3).map(|_| FieldColumn::I64(vec![5; 10])).collect(),
    };
    let scans: Vec<Made> = (0..30).map(|_| scan()).collect();
    let bytes = file_with(&scans, |s| s.points.records = 100_000);
    assert!(bytes.len() < 370_000, "{}", bytes.len());
    bench.put("many.e57", &bytes);
    let e = bench.prepare(&command, &params("many.e57")).unwrap_err();
    let said = format!("{e} {e:?}");
    for part in ["more_points_than_data", "3000000 points in 30 scans", r#"options.scans = [\"0\"]"#] {
        assert!(said.contains(part), "{part}: {said}");
    }
    assert!(bench.blobs.blobs.is_empty());
    let ours = format!("fid-cloud-{}-", std::process::id());
    let left = std::fs::read_dir(std::env::temp_dir()).unwrap();
    assert!(!left.flatten().any(|f| f.file_name().to_string_lossy().starts_with(&ours)));
    // Only the chosen scans count, so that the advice helps.
    let mut one = params("many.e57");
    one.options = obj([("scans", CValue::Arr(vec![text("0")]))]);
    let plan = bench.prepare(&command, &one).unwrap();
    assert_eq!(read(&bench, &plan)[0].1.len(), 100_000);
}

#[test]
fn the_damaged_files_of_the_format_crate_are_refused() {
    let command = import_command().unwrap();
    let mut bench = Bench::new("damaged", &[&command]);
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/io/cloud/e57/cvec");
    let mut seen = 0;
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap().to_string();
        if name.starts_with("bad_") {
            refused(&mut bench, &name, &std::fs::read(&path).unwrap());
            seen += 1;
        }
    }
    assert!(seen > 25, "{seen}");
}

/// Three clouds in three places, with 10^5 points each.
fn to_write() -> Vec<ScanExport> {
    let half = std::f64::consts::FRAC_1_SQRT_2;
    let (s, c) = 2.5f64.sin_cos();
    let poses = [
        None,
        Some(doc::Pose { r: [[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]], t: [1.0, 2.0, 3.0] }),
        // About x and then about z, more than a quarter turn, so that w is not the largest part.
        Some(doc::Pose {
            r: [[c, -s * half, s * half], [s, c * half, -c * half], [0.0, half, half]],
            t: [-1e3, 1e-7, 12.25],
        }),
    ];
    let scan = |(i, pose): (usize, Option<doc::Pose>)| {
        let points = triples(20 + i as u64, 100_000, [3.0, 7.0, 0.1], [-1.0, 1e-9, -50.0]);
        let axis = |k: usize| points.iter().map(|p| p[k]).collect();
        let attributes = AttributeSet {
            intensity: Some((0..points.len()).map(|n| n as f32 * 0.1).collect()),
            colour: Some((0..points.len()).map(|n| [n as u8, 7, 255]).collect()),
            quality: (i == 0).then(|| vec![3; points.len()]),
            ..AttributeSet::default()
        };
        let cloud = PointCloud::new(doc::WORLD, PointBuffer::new(axis(0), axis(1), axis(2)), attributes).unwrap();
        ScanExport { cloud, pose, name: format!("Place {i} <&>") }
    };
    poses.into_iter().enumerate().map(scan).collect()
}
fn export(bench: &Bench, scans: &[ScanExport], name: &str, options: CValue) -> Result<String, ExportError> {
    let env = ExportEnv::new(&bench.reg, &bench.roots, fid_io_reg::Principal::Agent);
    let id = SourceRef::One("6f1c0f5e-0000-5000-8000-000000000001".into());
    let mut p = ExportParams::new(id, None, &format!("root://out/{name}"));
    p.options = options;
    let plan = export_command().unwrap().prepare(&env, &p, scans)?;
    let report = fid_canon::to_canonical_bytes(&plan.report().to_cvalue()).unwrap();
    plan.place()?;
    Ok(String::from_utf8(report).unwrap())
}

/// `IO.CLOUD.E57.WRITE`, AC-1 to AC-4.
#[test]
fn clouds_written_and_read_again_are_the_same() {
    let command = import_command().unwrap();
    let mut bench = Bench::new("e57-out", &[&command]);
    let scans = to_write();
    let report = export(&bench, &scans, "all.e57", obj([])).unwrap();
    assert!(report.contains(r#""lossy":["quality"]"#), "{report}");
    export(&bench, &scans, "twice.e57", obj([])).unwrap();
    let folder = bench.dir.join("out");
    let out = |name: &str| std::fs::read(folder.join(name)).unwrap();
    let file = out("all.e57");
    assert!(file == out("twice.e57"));

    bench.put("all.e57", &file);
    let plan = bench.prepare(&command, &params("all.e57")).unwrap();
    let back = read(&bench, &plan);
    assert_eq!(back.len(), 3);
    for (wrote, (meta, cloud)) in scans.iter().zip(&back) {
        assert!(bits(&wrote.cloud) == bits(cloud), "{}", wrote.name);
        assert!(wrote.cloud.attributes().intensity == cloud.attributes().intensity);
        assert!(wrote.cloud.attributes().colour == cloud.attributes().colour);
        match (&wrote.pose, &meta.meta.pose) {
            (Some(a), Some(b)) => {
                assert_eq!(a.t, b.t);
                for (a, b) in a.r.iter().flatten().zip(b.r.iter().flatten()) {
                    assert!((a - b).abs() <= 1e-15, "{a} {b}");
                }
            }
            (a, b) => assert_eq!(a, b),
        }
    }

    let only = |a: &str| obj([("attributes", CValue::Arr(vec![text(a)]))]);
    export(&bench, &scans[1..], "less.e57", only("intensity")).unwrap();
    let less = out("less.e57");
    bench.put("less.e57", &less);
    let plan = bench.prepare(&command, &params("less.e57")).unwrap();
    let a = read(&bench, &plan)[0].1.attributes().clone();
    assert!(a.intensity.is_some() && a.colour.is_none());

    let refused = export(&bench, &scans, "normal.e57", only("normal")).unwrap_err();
    assert_eq!(refused.code(), "attribute_unsupported");
    assert!(!bench.dir.join("out").join("normal.e57").exists());
}
