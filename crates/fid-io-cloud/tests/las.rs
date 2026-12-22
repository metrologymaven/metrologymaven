//! `IO.CLOUD.LAS.CMD`: AC-1, AC-3, AC-4, AC-5, AC-7 and the LAS half of AC-2. LAZ and COPC are not
//! written or read yet, and AC-6 needs `corpus/las.toml`, which is not in the repository.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{obj, text, Bench, Blobs, Seeded};
use fid_canon::CValue;
use fid_geo_frame::LengthUnit;
use fid_geo_types::{AttributeSet, PointBuffer, PointCloud};
use fid_io_cloud::ascii::CloudExport;
use fid_io_cloud::doc::{self, CloudDoc, WORLD};
use fid_io_cloud::las::{export_command, import_command};
use fid_io_las::{AttributeColumns, LasHeader, LasWriter, PointFormat, RawPointBatch, Vlr, USER_LASF_PROJECTION};
use fid_io_reg::env::export::{ExportEnv, ExportError, ExportParams, ExportRun, SourceRef};
use fid_io_reg::env::import::{ImportParams, ImportRun, PreparedImport};
use fid_io_reg::Principal;
use fid_replay::ReplayOutcome;

const WKT_CRS: u16 = 2112;
const N: usize = 1000;

/// Steps of a millimetre, as the file stores them.
fn steps() -> Vec<[i32; 3]> {
    let mut s = Seeded(5);
    (0..N).map(|_| std::array::from_fn(|_| (s.unit() * 200_000.0) as i32 - 100_000)).collect()
}

/// The points of [`steps`] with a scale of 0.001, in LAS 1.2 and point format 0.
fn small(crs: Option<&str>) -> Vec<u8> {
    let steps = steps();
    let format = PointFormat::new(0).unwrap();
    let mut h = LasHeader::new(2, format, 0);
    h.legacy_point_count = N as u32;
    h.legacy_points_by_return[0] = N as u32;
    h.scale = [0.001; 3];
    let end = |k: usize, f: fn(i32, i32) -> i32| f64::from(steps.iter().map(|p| p[k]).reduce(f).unwrap()) * 0.001;
    h.max = std::array::from_fn(|k| end(k, i32::max));
    h.min = std::array::from_fn(|k| end(k, i32::min));
    let crs = crs.map(|t| Vlr::new(USER_LASF_PROJECTION, WKT_CRS, b"wkt", format!("{t}\0").into_bytes()).unwrap());
    let zeros = || vec![0u8; N];
    let attrs = AttributeColumns {
        intensity: (0..N).map(|i| i as u16 * 3).collect(),
        return_number: vec![1; N],
        number_of_returns: vec![1; N],
        scan_direction: zeros(),
        edge_of_flight_line: zeros(),
        classification: zeros(),
        class_flags: zeros(),
        scan_angle_rank: Some(vec![0; N]),
        user_data: zeros(),
        point_source_id: vec![4; N],
        ..AttributeColumns::default()
    };
    let axis = |k: usize| steps.iter().map(|p| p[k]).collect::<Vec<_>>();
    let mut w = LasWriter::new(Vec::new(), &h, crs.as_slice(), &[], &[]).unwrap();
    w.write_batch(&RawPointBatch { format, xi: axis(0), yi: axis(1), zi: axis(2), attrs }).unwrap();
    w.finish().unwrap()
}

fn small_mm() -> Vec<u8> {
    small(Some(r#"ENGCRS["part",EDATUM["part"],CS[Cartesian,3],LENGTHUNIT["metre",1]]"#))
}
fn no_crs() -> Vec<u8> {
    small(None)
}
type Maker = fn() -> Vec<u8>;
const FIXTURES: [(&str, Maker); 2] = [("small_mm.las", small_mm), ("no_crs.las", no_crs)];
fn folder() -> std::path::PathBuf {
    concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/io/cloud/las/cmd").into()
}

/// `cargo test -p fid-io-cloud --test las -- --ignored write_the_fixtures`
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
fn read(bench: &Bench, plan: &PreparedImport) -> (CloudDoc, PointCloud) {
    let payloads = bench.payloads(plan);
    assert_eq!(payloads.len(), 1);
    doc::read(&payloads[0], &Blobs(&bench.blobs.blobs), 1 << 30).unwrap()
}
fn points(c: &PointCloud) -> Vec<[f64; 3]> {
    c.x().iter().zip(c.y()).zip(c.z()).map(|((x, y), z)| [*x, *y, *z]).collect()
}

#[test]
fn ac1_ac7_a_file_in_millimetre_steps() {
    let command = import_command().unwrap();
    let mut bench = Bench::new("small", &[&command]);
    bench.fixture("las/cmd/small_mm.las");
    let plan = bench.prepare(&command, &params("small_mm.las")).unwrap();
    let (doc, cloud) = read(&bench, &plan);
    let wanted: Vec<[f64; 3]> = steps().iter().map(|p| p.map(|v| f64::from(v) * 0.001)).collect();
    assert_eq!(points(&cloud), wanted);
    assert_eq!(cloud.attributes().intensity.as_ref().unwrap()[999], 2997.0);
    for a in doc.meta.rounding.unwrap() {
        assert_eq!((a.scale, a.offset), (0.001, 0.0));
        assert!((a.u - 0.001 / 12f64.sqrt()).abs() < 1e-18, "{a:?}");
    }
    let journal = String::from_utf8(plan.event().to_json().unwrap()).unwrap();
    assert!(journal.contains("ENGCRS"), "the coordinate system is kept: {journal}");

    let (before, recorded) = (bench.tree.clone(), plan.events().to_vec());
    let out = bench.commit(plan);
    assert_eq!(out.event.entities.len(), 1);
    let again = command.replay(&bench.env(&before), &out.event, &recorded).unwrap();
    assert_eq!(again, ReplayOutcome::Identical);
}

#[test]
fn ac3_without_a_coordinate_system_the_unit_is_asked_for() {
    let command = import_command().unwrap();
    let mut bench = Bench::new("unit", &[&command]);
    bench.fixture("las/cmd/no_crs.las");
    let mut p = params("no_crs.las");
    assert_eq!(bench.prepare(&command, &p).unwrap_err().code(), "unit_required");
    p.unit = Some(LengthUnit::Mm);
    let plan = bench.prepare(&command, &p).unwrap();
    let [x, _, _] = points(&read(&bench, &plan).1)[0];
    assert!((x - f64::from(steps()[0][0]) * 1e-6).abs() < 1e-16);
}

#[test]
fn ac5_a_file_that_ends_early() {
    let command = import_command().unwrap();
    let mut bench = Bench::new("short", &[&command]);
    bench.fixture("las/hdr/short_points.las");
    let mut p = params("short_points.las");
    p.unit = Some(LengthUnit::M);
    let e = bench.prepare(&command, &p).unwrap_err();
    assert!(format!("{e:?}").contains("truncated_file"), "{e:?}");
    assert!(bench.blobs.blobs.is_empty());
}

fn cloud(size: f64) -> CloudExport {
    let mut s = Seeded(6);
    let mut axis = || (0..500).map(|_| (s.unit() - 0.5) * size).collect::<Vec<_>>();
    let buffer = PointBuffer::new(axis(), axis(), axis());
    let attrs = AttributeSet {
        intensity: Some((0..500).map(|i| i as f32).collect()),
        colour: Some((0..500).map(|i| [i as u8, 7, 255]).collect()),
        ..AttributeSet::default()
    };
    CloudExport { cloud: PointCloud::new(WORLD, buffer, attrs).unwrap(), labels: None }
}

fn export(bench: &Bench, source: &CloudExport, options: CValue) -> Result<(), ExportError> {
    let env = ExportEnv::new(&bench.reg, &bench.roots, Principal::Agent);
    let id = SourceRef::One("6f1c0f5e-0000-5000-8000-000000000001".into());
    let mut p = ExportParams::new(id, None, "root://out/out.las");
    p.options = options;
    export_command().unwrap().prepare(&env, &p, source)?.place().map(|_| ())
}

#[test]
fn ac2_an_export_reads_back_within_its_rounding() {
    let command = import_command().unwrap();
    let mut bench = Bench::new("back", &[&command]);
    let source = cloud(2.0);
    export(&bench, &source, obj([])).unwrap();
    bench.put("back.las", &std::fs::read(bench.dir.join("out/out.las")).unwrap());
    let plan = bench.prepare(&command, &params("back.las")).unwrap();
    let (_, back) = read(&bench, &plan);
    assert_eq!(back.len(), source.cloud.len());
    for (a, b) in points(&source.cloud).iter().flatten().zip(points(&back).iter().flatten()) {
        assert!((a - b).abs() <= 0.500_001e-7, "{a} {b}");
    }
    assert_eq!(back.attributes().colour, source.cloud.attributes().colour);
    assert_eq!(back.attributes().intensity, source.cloud.attributes().intensity);
}

#[test]
fn ac4_what_does_not_fit_is_not_written() {
    let command = import_command().unwrap();
    let bench = Bench::new("range", &[&command]);
    let e = export(&bench, &cloud(500.0), obj([])).unwrap_err();
    assert!(format!("{e:?}").contains("out_of_range"), "{e:?}");
    assert!(export(&bench, &cloud(1.0), obj([("container", text("laz"))])).is_err());
    let absent = obj([("attributes", CValue::Arr(vec![text("timestamp")]))]);
    assert!(export(&bench, &cloud(1.0), absent).is_err());
    assert_eq!(std::fs::read_dir(bench.dir.join("out")).unwrap().count(), 0);
}
