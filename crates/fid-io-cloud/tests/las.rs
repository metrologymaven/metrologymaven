//! `IO.CLOUD.LAS.CMD`: AC-1, AC-3, AC-4, AC-5, AC-7 and the LAS half of AC-2. LAZ and COPC are not
//! written yet, and AC-6 needs `corpus/las.toml`, which is not in the repository.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{obj, text, Bench, Blobs, Seeded};
use fid_canon::CValue;
use fid_geo_frame::LengthUnit;
use fid_geo_types::{AttributeSet, PointBuffer, PointCloud};
use fid_io_cloud::ascii::CloudExport;
use fid_io_cloud::doc::{self, CloudDoc, WORLD};
use fid_io_cloud::las::{export_command, import_command};
use fid_io_las::{
    AttributeColumns, LasHeader, LasReader, LasWriter, LazWriter, PointFormat, RawPointBatch, Vlr, USER_LASF_PROJECTION,
};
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
    let crs = crs.map(|t| Vlr::new(USER_LASF_PROJECTION, WKT_CRS, b"wkt", format!("{t}\0").into_bytes()).unwrap());
    made(crs, vec![0; N])
}

/// The same points with a record about the coordinate system and the class flags of each point.
fn made(crs: impl IntoIterator<Item = Vlr>, class_flags: Vec<u8>) -> Vec<u8> {
    let crs: Vec<Vlr> = crs.into_iter().collect();
    let steps = steps();
    let format = PointFormat::new(0).unwrap();
    let mut h = LasHeader::new(2, format, 0);
    h.legacy_point_count = N as u32;
    h.legacy_points_by_return[0] = N as u32;
    h.scale = [0.001; 3];
    let end = |k: usize, f: fn(i32, i32) -> i32| f64::from(steps.iter().map(|p| p[k]).reduce(f).unwrap()) * 0.001;
    h.max = std::array::from_fn(|k| end(k, i32::max));
    h.min = std::array::from_fn(|k| end(k, i32::min));
    let zeros = || vec![0u8; N];
    let attrs = AttributeColumns {
        intensity: (0..N).map(|i| i as u16 * 3).collect(),
        return_number: vec![1; N],
        number_of_returns: vec![1; N],
        scan_direction: zeros(),
        edge_of_flight_line: zeros(),
        classification: zeros(),
        class_flags,
        scan_angle_rank: Some(vec![0; N]),
        user_data: zeros(),
        point_source_id: vec![4; N],
        ..AttributeColumns::default()
    };
    let axis = |k: usize| steps.iter().map(|p| p[k]).collect::<Vec<_>>();
    let mut w = LasWriter::new(Vec::new(), &h, &crs, &[], &[]).unwrap();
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

/// The same records with LASzip's coding.
fn compressed(las: Vec<u8>) -> Vec<u8> {
    let mut from = LasReader::open(std::io::Cursor::new(las)).unwrap();
    let mut to = LazWriter::new(std::io::Cursor::new(Vec::new()), from.header(), from.vlrs()).unwrap();
    while let Some(batch) = from.next_batch().unwrap() {
        to.write_batch(&batch).unwrap();
    }
    to.finish().unwrap().into_inner()
}

#[test]
fn a_compressed_file_gives_the_points_of_the_uncompressed_one() {
    let command = import_command().unwrap();
    let mut bench = Bench::new("laz", &[&command]);
    let laz = compressed(small_mm());
    assert!(laz.len() < small_mm().len());
    bench.put("small.las", &small_mm());
    bench.put("small.laz", &laz);
    bench.put("cut.laz", &laz[..laz.len() / 2]);
    let plan = bench.prepare(&command, &params("small.las")).unwrap();
    let plain = read(&bench, &plan).1;
    let plan = bench.prepare(&command, &params("small.laz")).unwrap();
    let back = read(&bench, &plan).1;
    assert_eq!(points(&back), points(&plain));
    assert_eq!(back.attributes(), plain.attributes());
    let e = bench.prepare(&command, &params("cut.laz")).unwrap_err();
    assert_eq!(e.code(), "truncated_file", "{e}");
}

/// A file of LASzip itself, without a unit: it is asked for as with LAS.
#[test]
fn a_file_of_laszip_is_imported() {
    let command = import_command().unwrap();
    let mut bench = Bench::new("laszip", &[&command]);
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/io/cloud/las/laz/chunks6.laz");
    bench.put("scan.laz", &std::fs::read(file).unwrap());
    let mut p = params("scan.laz");
    assert_eq!(bench.prepare(&command, &p).unwrap_err().code(), "unit_required");
    p.unit = Some(LengthUnit::M);
    let plan = bench.prepare(&command, &p).unwrap();
    let (_, back) = read(&bench, &plan);
    assert_eq!(back.len(), 50_100);
    // Point 301 of the grid in steps of 2.5 mm from (10, 20).
    let [x, y, z] = points(&back)[301];
    let height = (400.0 * (301.0f64 / 97.0).sin()).round() * 1e-4;
    assert!((x - 10.0025).abs() < 1e-12 && (y - 20.0025).abs() < 1e-12 && (z - height).abs() < 1e-12, "{x} {y} {z}");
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

fn wkt(up: &str, across: &str) -> String {
    format!(r#"COMPD_CS["c",PROJCS["p",GEOGCS["g",UNIT["degree",0.0174532925199433]],{across}],VERT_CS["v",{up}]]"#)
}
fn keys(list: &[[u16; 2]]) -> Vlr {
    let all = [[1, 1, 0, list.len() as u16]].into_iter().chain(list.iter().map(|[k, v]| [*k, 0, 1, *v]));
    let bytes: Vec<u8> = all.flatten().flat_map(u16::to_le_bytes).collect();
    Vlr::new(USER_LASF_PROJECTION, 34735, b"keys", bytes).unwrap()
}
fn report(plan: &PreparedImport) -> String {
    String::from_utf8(fid_canon::to_canonical_bytes(&plan.report().to_cvalue()).unwrap()).unwrap()
}
const FOOT: &str = r#"UNIT["foot",0.3048]"#;
const METRE: &str = r#"UNIT["metre",1]"#;
const SURVEY: &str = r#"UNIT["US survey foot",0.304800609601219]"#;

/// Heights in another unit than the rest: no single unit of the caller is right.
#[test]
fn a_file_with_two_units_is_refused_whatever_the_caller_says() {
    let command = import_command().unwrap();
    let mut bench = Bench::new("mixed", &[&command]);
    bench.put("wkt.las", &small(Some(&wkt(METRE, FOOT))));
    bench.put("keys.las", &made(Some(keys(&[[3076, 9002], [4099, 9001]])), vec![0; N]));
    for file in ["wkt.las", "keys.las"] {
        for unit in [None, Some(LengthUnit::Ft), Some(LengthUnit::M)] {
            let mut p = params(file);
            p.unit = unit;
            let e = bench.prepare(&command, &p).unwrap_err();
            assert_eq!(e.code(), "units_mixed", "{file} {unit:?}: {e}");
        }
    }
    assert!(bench.blobs.blobs.is_empty());
}

/// Two records about the coordinates that contradict each other: only the user knows which is right.
#[test]
fn a_file_that_contradicts_itself_needs_the_unit() {
    let command = import_command().unwrap();
    let mut bench = Bench::new("two-records", &[&command]);
    let text = |t: String| Vlr::new(USER_LASF_PROJECTION, WKT_CRS, b"wkt", t.into_bytes()).unwrap();
    let records = [text(wkt(METRE, METRE)), keys(&[[3076, 9001], [4099, 9002]])];
    bench.put("two.las", &made(records, vec![0; N]));
    let mut p = params("two.las");
    let e = bench.prepare(&command, &p).unwrap_err();
    assert!(e.code() == "unit_required" && e.to_string().contains("m across and ft up"), "{e}");
    p.unit = Some(LengthUnit::Mm);
    assert_eq!(bench.prepare(&command, &p).unwrap_err().code(), "unit_conflict");
    assert!(bench.blobs.blobs.is_empty());
    p.unit = Some(LengthUnit::Ft);
    let plan = bench.prepare(&command, &p).unwrap();
    assert!(report(&plan).contains("units_contradict"), "{}", report(&plan));
    let wanted = f64::from(steps()[0][2]) * 0.001 * 0.3048;
    assert!((points(&read(&bench, &plan).1)[0][2] - wanted).abs() < 1e-12);
}

/// A unit that this program does not know is no licence for a third one.
#[test]
fn an_unknown_unit_beside_a_known_one_allows_only_the_known_one() {
    let command = import_command().unwrap();
    let mut bench = Bench::new("unknown", &[&command]);
    let text = Vlr::new(USER_LASF_PROJECTION, WKT_CRS, b"wkt", wkt(METRE, METRE).into_bytes()).unwrap();
    bench.put("clarke.las", &made([text, keys(&[[3076, 9005]])], vec![0; N]));
    let mut p = params("clarke.las");
    let e = bench.prepare(&command, &p).unwrap_err();
    assert!(e.code() == "unit_required" && e.to_string().contains("EPSG unit 9005"), "{e}");
    for unit in [LengthUnit::Mm, LengthUnit::Ft] {
        p.unit = Some(unit);
        let e = bench.prepare(&command, &p).unwrap_err();
        assert!(e.code() == "unit_conflict" && e.to_string().contains("only the unit m"), "{e}");
    }
    assert!(bench.blobs.blobs.is_empty());
    p.unit = Some(LengthUnit::M);
    assert!(report(&bench.prepare(&command, &p).unwrap()).contains("units_contradict"));
}

/// The survey foot is no unit of the project, but a file may be in it.
#[test]
fn the_us_survey_foot_can_be_given() {
    let command = import_command().unwrap();
    let mut bench = Bench::new("survey-given", &[&command]);
    let text = Vlr::new(USER_LASF_PROJECTION, WKT_CRS, b"wkt", wkt(METRE, METRE).into_bytes()).unwrap();
    bench.put("both.las", &made([text, keys(&[[3076, 9003]])], vec![0; N]));
    bench.put("none.las", &small(None));
    bench.put("metre.las", &small(Some(&wkt(METRE, METRE))));
    let e = bench.prepare(&command, &params("both.las")).unwrap_err();
    assert!(e.code() == "unit_required" && e.to_string().contains("us_survey_foot"), "{e}");
    let given = |file: &str, unit| {
        let mut p = params(file);
        p.options = obj([("us_survey_foot", CValue::Bool(true))]);
        p.unit = unit;
        p
    };
    for file in ["both.las", "none.las"] {
        let plan = bench.prepare(&command, &given(file, None)).unwrap();
        let wanted = f64::from(steps()[0][2]) * 0.001 * 1200.0 / 3937.0;
        assert!((points(&read(&bench, &plan).1)[0][2] - wanted).abs() < 1e-12, "{file}");
        let record = String::from_utf8(plan.event().to_json().unwrap()).unwrap();
        assert!(record.contains("US survey foot of 1200/3937 m"), "{record}");
    }
    // Not beside another unit, and not against the file.
    for p in [given("none.las", Some(LengthUnit::Ft)), given("metre.las", None)] {
        assert_eq!(bench.prepare(&command, &p).unwrap_err().code(), "unit_conflict");
    }
}

/// The other half of the units: a system for the heights, and nothing about their unit.
#[test]
fn heights_without_a_unit_are_reported() {
    let command = import_command().unwrap();
    let mut bench = Bench::new("heights", &[&command]);
    bench.put("bare.las", &small(Some(&wkt(r#"VERT_DATUM["d",2005]"#, METRE))));
    let plan = bench.prepare(&command, &params("bare.las")).unwrap();
    assert!(report(&plan).contains("vertical_unit_assumed"), "{}", report(&plan));
    bench.put("full.las", &small(Some(&wkt(METRE, METRE))));
    let plan = bench.prepare(&command, &params("full.las")).unwrap();
    assert!(!report(&plan).contains("vertical_unit_assumed"), "{}", report(&plan));
}

#[test]
fn survey_feet_are_not_feet() {
    let command = import_command().unwrap();
    let mut bench = Bench::new("survey", &[&command]);
    bench.put("wkt.las", &small(Some(&wkt(SURVEY, SURVEY))));
    bench.put("keys.las", &made(Some(keys(&[[3076, 9003], [4099, 9003]])), vec![0; N]));
    for file in ["wkt.las", "keys.las"] {
        let plan = bench.prepare(&command, &params(file)).unwrap();
        let wanted = f64::from(steps()[0][0]) * 0.001 * 1200.0 / 3937.0;
        let [x, _, _] = points(&read(&bench, &plan).1)[0];
        assert!((x - wanted).abs() <= 4.0 * f64::EPSILON * wanted.abs(), "{x} {wanted}");
        let journal = String::from_utf8(plan.event().to_json().unwrap()).unwrap();
        assert!(journal.contains("US survey foot"), "{journal}");
        for unit in [LengthUnit::Ft, LengthUnit::M] {
            let mut p = params(file);
            p.unit = Some(unit);
            let e = bench.prepare(&command, &p).unwrap_err();
            assert_eq!(e.code(), "unit_conflict");
            assert!(e.to_string().contains("US survey foot"), "{e}");
        }
    }
}

#[test]
fn a_unit_that_is_not_understood_is_named() {
    let command = import_command().unwrap();
    let mut bench = Bench::new("odd", &[&command]);
    let clarke = r#"UNIT["Clarke's foot",0.3047972654]"#;
    bench.put("clarke.las", &small(Some(&wkt(clarke, clarke))));
    bench.put("system.las", &made(Some(keys(&[[3072, 2225]])), vec![0; N]));
    let mut p = params("clarke.las");
    for unit in [None, Some(LengthUnit::Ft)] {
        p.unit = unit;
        let e = bench.prepare(&command, &p).unwrap_err();
        assert!(e.code() == "unit_unsupported" && e.to_string().contains("Clarke's foot"), "{e}");
    }
    let mut p = params("system.las");
    let e = bench.prepare(&command, &p).unwrap_err();
    assert!(e.code() == "unit_required" && e.to_string().contains("EPSG:2225"), "{e}");
    p.unit = Some(LengthUnit::Ft);
    let plan = bench.prepare(&command, &p).unwrap();
    let report = report(&plan);
    assert!(report.contains("declared_unit_not_understood") && report.contains("EPSG:2225"), "{report}");
}

/// Bit 2 of the class flags: the point is not to be used.
#[test]
fn withheld_points_are_left_out_and_counted() {
    let command = import_command().unwrap();
    let mut bench = Bench::new("withheld", &[&command]);
    let flags: Vec<u8> = (0..N).map(|i| if i % 400 == 7 { 0b100 } else { 0b011 }).collect();
    bench.put("withheld.las", &made(None, flags));
    bench.put("none.las", &made(None, vec![0b100; N]));
    let mut p = params("withheld.las");
    p.unit = Some(LengthUnit::M);
    let plan = bench.prepare(&command, &p).unwrap();
    let cloud = read(&bench, &plan).1;
    assert_eq!(cloud.len(), N as u64 - 3);
    // The attributes stay with their points.
    assert_eq!(cloud.attributes().intensity.as_ref().unwrap()[7], 24.0);
    let report = report(&plan);
    assert!(report.contains("withheld_points_skipped") && report.contains(r#""text":"3""#), "{report}");
    p.source = params("none.las").source;
    let e = bench.prepare(&command, &p).unwrap_err();
    assert!(e.to_string().contains("no_points"), "{e}");
}

/// LAS holds seconds as a double: a time since 1980 keeps steps of about a quarter microsecond.
#[test]
fn times_that_lose_digits_are_reported() {
    let command = import_command().unwrap();
    let mut bench = Bench::new("times", &[&command]);
    let env = |bench: &Bench, source: &CloudExport, name: &str| {
        let env = ExportEnv::new(&bench.reg, &bench.roots, Principal::Agent);
        let id = SourceRef::One("6f1c0f5e-0000-5000-8000-000000000001".into());
        let p = ExportParams::new(id, None, &format!("root://out/{name}"));
        let plan = export_command().unwrap().prepare(&env, &p, source).unwrap();
        let report = fid_canon::to_canonical_bytes(&plan.report().to_cvalue()).unwrap();
        plan.place().unwrap();
        String::from_utf8(report).unwrap()
    };
    let timed = |from: i64| {
        let CloudExport { cloud, labels } = cloud(1.0);
        let time = Some((0..500).map(|i| from + 1_001 * i).collect());
        let attrs = AttributeSet { timestamp_ns: time, ..AttributeSet::default() };
        CloudExport { cloud: PointCloud::new(WORLD, cloud.buffer().clone(), attrs).unwrap(), labels }
    };
    let late = timed(1_400_000_000_000_000_000);
    let report = env(&bench, &late, "late.las");
    assert!(report.contains("timestamps_rounded"), "{report}");
    bench.put("late.las", &std::fs::read(bench.dir.join("out/late.las")).unwrap());
    let plan = bench.prepare(&command, &params("late.las")).unwrap();
    let back = read(&bench, &plan).1;
    let times = |c: &PointCloud| c.attributes().timestamp_ns.clone().unwrap();
    let off = times(&back).iter().zip(times(&late.cloud)).map(|(a, b)| (a - b).abs()).max().unwrap();
    assert!((1..=128).contains(&off), "{off} ns");
    assert!(report.contains(&format!("{off} ns")), "{off}: {report}");
    // A time since the start of the scan keeps every nanosecond.
    let early = timed(5_000_000_000);
    assert!(!env(&bench, &early, "early.las").contains("timestamps_rounded"));
}
