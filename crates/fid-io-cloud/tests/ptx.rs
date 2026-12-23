//! `IO.CLOUD.PTX`: AC-1 to AC-5.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{Bench, Blobs};
use fid_geo_types::PointCloud;
use fid_io_cloud::doc::{self, CloudDoc};
use fid_io_cloud::ptx::import_command;
use fid_io_reg::env::import::{ImportParams, ImportRun, PreparedImport};
use fid_io_reg::prov::LengthUnit;
use fid_replay::ReplayOutcome;

fn params(file: &str, unit: LengthUnit) -> ImportParams {
    let mut p = ImportParams::new(&format!("root://in/{file}"));
    p.unit = Some(unit);
    p
}
fn read(bench: &Bench, plan: &PreparedImport) -> Vec<(CloudDoc, PointCloud)> {
    let store = Blobs(&bench.blobs.blobs);
    bench.payloads(plan).iter().map(|p| doc::read(p, &store, 1 << 30).unwrap()).collect()
}
fn points(c: &PointCloud) -> Vec<[f64; 3]> {
    c.x().iter().zip(c.y()).zip(c.z()).map(|((x, y), z)| [*x, *y, *z]).collect()
}
fn report(plan: &PreparedImport) -> String {
    String::from_utf8(fid_canon::to_canonical_bytes(&plan.report().to_cvalue()).unwrap()).unwrap()
}
fn bench(name: &str) -> Bench {
    Bench::new(name, &[&import_command().unwrap()])
}
/// A scan of 2 x 1 cells with the given place and axes of the scanner, and rows of the transform.
fn scan(place: &str, axes: [&str; 3], rows: [&str; 3], last: &str) -> String {
    let [a, b, c] = axes;
    let [d, e, f] = rows;
    format!("2\n1\n{place}\n{a}\n{b}\n{c}\n{d} 0\n{e} 0\n{f} 0\n{last}\n1 2 3 0.5\n4 5 6 0.5\n")
}
const AXES: [&str; 3] = ["1 0 0", "0 1 0", "0 0 1"];

#[test]
fn ac1_ac2_ac5_each_scan_keeps_its_points_and_its_place() {
    let (mut bench, command) = (bench("ptx"), import_command().unwrap());
    bench.fixture("ptx/two_scans.ptx");
    let mut p = params("two_scans.ptx", LengthUnit::M);
    let plan = bench.prepare(&command, &p).unwrap();
    let scans = read(&bench, &plan);
    assert_eq!(scans.len(), 2);
    // Two of the six cells of the first grid are empty.
    assert_eq!(
        points(&scans[0].1),
        [[0.5, 0.25, 1.125], [-0.5, 0.1, 1.2], [0.123456789, 2.0, 3.0], [1.0, -1.0, 0.0000001]]
    );
    assert_eq!(scans[0].1.attributes().intensity, Some(vec![0.5, 0.25, 1.0, 0.0]));
    let said = report(&plan);
    assert!(said.contains("missing_returns") && said.contains("scan 1: 2"), "{said}");
    // The second stands at (1, 2, 3) m, and its points are as in the file.
    let pose = scans[1].0.meta.pose.unwrap();
    assert_eq!((pose.t, pose.r), ([1.0, 2.0, 3.0], [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]));
    assert_eq!(points(&scans[1].1)[3], [3.1, 0.2, 0.3]);
    assert_eq!(scans[1].1.attributes().colour.as_ref().unwrap()[0], [10, 20, 30]);

    let (before, recorded) = (bench.tree.clone(), plan.events().to_vec());
    let out = bench.commit(plan);
    assert_eq!(out.event.entities.len(), 2);
    let again = command.replay(&bench.env(&before), &out.event, &recorded).unwrap();
    assert_eq!(again, ReplayOutcome::Identical);

    p.unit = Some(LengthUnit::Mm);
    let mut other = Bench::new("ptx-mm", &[&command]);
    other.fixture("ptx/two_scans.ptx");
    let plan = other.prepare(&command, &p).unwrap();
    let scans = read(&other, &plan);
    assert_eq!(scans[1].0.meta.pose.unwrap().t, [0.001, 0.002, 0.003]);
    assert_eq!(points(&scans[0].1)[0], [0.0005, 0.00025, 0.001125]);
    p.unit = None;
    assert_eq!(other.prepare(&command, &p).unwrap_err().code(), "unit_required");
}

#[test]
fn ac3_ac4_a_bad_scan_is_named() {
    let (mut bench, command) = (bench("ptx-bad"), import_command().unwrap());
    let body = scan("0 0 0", AXES, AXES, "0 0 0 1");
    bench.fixture("ptx/short_scan.ptx");
    bench.fixture("ptx/shear.ptx");
    // The head of the next scan stands where points should be.
    bench.put(
        "early.ptx",
        format!("{}{body}", body.trim_end().rsplit_once('\n').unwrap().0.to_string() + "\n").as_bytes(),
    );
    let mirrored = scan("0 0 0", AXES, ["-1 0 0", "0 1 0", "0 0 1"], "0 0 0 1");
    bench.put("mirror.ptx", mirrored.as_bytes());
    bench.put("scaled.ptx", scan("0 0 0", AXES, AXES, "0 0 0 2").as_bytes());
    bench.put("head.ptx", body.lines().take(6).collect::<Vec<_>>().join("\n").as_bytes());
    bench.put("grid.ptx", body.replacen('2', "0", 1).as_bytes());
    bench.put("width.ptx", body.replace("4 5 6 0.5", "4 5 6").as_bytes());
    bench.put("empty.ptx", b"\n\n");
    for (file, code, scan) in [
        ("short_scan.ptx", "truncated_file", "scan: 2"),
        ("shear.ptx", "malformed", "scan: 1"),
        ("early.ptx", "truncated_file", "scan: 1"),
        ("mirror.ptx", "malformed", "transform_not_orthonormal"),
        ("scaled.ptx", "malformed", "transform_not_rigid"),
        ("head.ptx", "truncated_file", "scan: 1"),
        ("grid.ptx", "malformed", "grid_size"),
        ("width.ptx", "malformed", "column_count"),
        ("empty.ptx", "malformed", "no_points"),
    ] {
        let e = bench.prepare(&command, &params(file, LengthUnit::M)).unwrap_err();
        assert!(e.code() == code && e.to_string().contains(scan), "{file}: {e}");
    }
    assert!(bench.blobs.blobs.is_empty());
}

/// Scanner software writes the transform with six or seven decimals (D-129).
#[test]
fn a_transform_with_few_digits_is_brought_to_a_rotation() {
    let (mut bench, command) = (bench("ptx-digits"), import_command().unwrap());
    let (s, c) = 0.3f64.sin_cos();
    let rows = |d: usize| [format!("{c:.d$} {s:.d$} 0"), format!("{:.d$} {c:.d$} 0", -s), "0 0 1".to_string()];
    let made = |d: usize| {
        let rows = rows(d);
        let rows = rows.each_ref().map(String::as_str);
        scan("7 8 9", rows, rows, "7 8 9 1")
    };
    bench.put("six.ptx", made(6).as_bytes());
    let plan = bench.prepare(&command, &params("six.ptx", LengthUnit::M)).unwrap();
    assert!(report(&plan).contains("pose_normalised") && !report(&plan).contains("scanner_pose_differs"));
    let pose = read(&bench, &plan)[0].0.meta.pose.unwrap();
    // The first axis of the scanner is the first column of its rotation.
    let wanted = [[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]];
    for (a, b) in pose.r.iter().flatten().zip(wanted.iter().flatten()) {
        assert!((a - b).abs() < 1e-6, "{:?}", pose.r);
    }
    for a in 0..3 {
        for b in 0..3 {
            let dot: f64 = (0..3).map(|k| pose.r[a][k] * pose.r[b][k]).sum();
            assert!((dot - f64::from(u8::from(a == b))).abs() < 1e-15);
        }
    }
    // The same error with digits enough to know better is one.
    let off = made(6).replace("0.955336 ", "0.955336000000 ");
    bench.put("off.ptx", off.as_bytes());
    assert_eq!(bench.prepare(&command, &params("off.ptx", LengthUnit::M)).unwrap_err().code(), "malformed");
    // The scanner's own place says something else than the transform.
    let rows = ["1 0 0", "0 1 0", "0 0 1"];
    bench.put("other.ptx", scan("7 8 9.5", rows, rows, "7 8 9 1").as_bytes());
    let plan = bench.prepare(&command, &params("other.ptx", LengthUnit::M)).unwrap();
    assert!(report(&plan).contains("scanner_pose_differs"));
    assert_eq!(read(&bench, &plan)[0].0.meta.pose.unwrap().t, [7.0, 8.0, 9.0]);
}
