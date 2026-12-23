//! `IO.CLOUD.ASCII`, AC-1 to AC-8.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_io_reg::env::export::ExportRun;
mod common;

use common::{obj, text, Bench, Blobs, Seeded};
use fid_canon::CValue;
use fid_geo_frame::LengthUnit;
use fid_geo_types::{AttributeSet, FrameRef, PointBuffer, PointCloud};
use fid_io_cloud::ascii::{export_command, import_command, CloudExport};
use fid_io_cloud::doc::{self, CloudDoc, Role};
use fid_io_reg::env::export::{ExportEnv, ExportParams, SourceRef};
use fid_io_reg::env::import::{ImportError, ImportParams, ImportRun, PreparedImport};
use fid_io_reg::Principal;
use fid_replay::ReplayOutcome;

const YES: CValue = CValue::Bool(true);

fn params<const N: usize>(file: &str, unit: LengthUnit, options: [(&str, CValue); N]) -> ImportParams {
    let mut p = ImportParams::new(&format!("root://in/{file}"));
    p.unit = Some(unit);
    p.options = obj(options);
    p
}

fn read(bench: &Bench, plan: &PreparedImport) -> (CloudDoc, PointCloud, Option<Vec<String>>) {
    let payloads = bench.payloads(plan);
    assert_eq!(payloads.len(), 1);
    let store = Blobs(&bench.blobs.blobs);
    let (doc, cloud) = doc::read(&payloads[0], &store, 1 << 30).unwrap();
    assert_eq!(CloudDoc::from_bytes(&doc.to_bytes().unwrap()), Some(doc.clone()));
    let labels = doc::labels(&doc, &store).unwrap();
    (doc, cloud, labels)
}

fn points(cloud: &PointCloud) -> Vec<[f64; 3]> {
    cloud.x().iter().zip(cloud.y()).zip(cloud.z()).map(|((x, y), z)| [*x, *y, *z]).collect()
}

fn check_nominal(bench: &Bench, plan: &PreparedImport) {
    let (doc, cloud, labels) = read(bench, plan);
    assert_eq!(doc.meta.role, Some(Role::Nominal));
    let expected: Vec<[f64; 3]> = include_str!("../../../fixtures/io/cloud/ascii/nominal_10.csv")
        .lines()
        .skip(1)
        // The digits in millimetres are the digits in metres with e-3: one rounding.
        .map(|l| l.split(',').skip(1).map(|v| format!("{v}e-3").parse().unwrap()).collect::<Vec<f64>>())
        .map(|v| v.try_into().unwrap())
        .collect();
    assert_eq!(points(&cloud), expected);
    assert_eq!(labels.unwrap(), (0..10).map(|i| format!("P{i:02}")).collect::<Vec<_>>());
}

fn journal(plan: &PreparedImport) -> String {
    String::from_utf8(plan.event().to_json().unwrap()).unwrap()
}

#[test]
fn ac1_ac8_labelled_nominal_points_and_their_replay() {
    let command = import_command().unwrap();
    let mut bench = Bench::new("ac1", &[&command]);
    bench.fixture("ascii/nominal_10.csv");
    let options = [("role", text("nominal")), ("map", text("label=id,x=x,y=y,z=z"))];
    let plan = bench.prepare(&command, &params("nominal_10.csv", LengthUnit::Mm, options)).unwrap();
    check_nominal(&bench, &plan);
    assert!(journal(&plan).contains(r#""mapping":"label=0,x=1,y=2,z=3""#), "{}", journal(&plan));

    let (before, recorded) = (bench.tree.clone(), plan.events().to_vec());
    let out = bench.commit(plan);
    assert_eq!(out.event.entities.len(), 1);
    let again = command.replay(&bench.env(&before), &out.event, &recorded).unwrap();
    assert_eq!(again, ReplayOutcome::Identical);
}

#[test]
fn ac2_a_proposed_mapping_waits_for_confirmation() {
    let command = import_command().unwrap();
    let mut bench = Bench::new("ac2", &[&command]);
    bench.fixture("ascii/nominal_10.csv");
    let mut p = params("nominal_10.csv", LengthUnit::Mm, [("role", text("nominal"))]);
    // It does not look as if something was imported.
    let e = bench.prepare(&command, &p).unwrap_err();
    assert_eq!(e.code(), "mapping_not_confirmed");
    let said = e.to_string();
    assert!(said.contains("`label=0,x=1,y=2,z=3`") && said.contains("`confirm_mapping`: true"), "{said}");
    assert!(said.contains("x from `x`"), "{said}");
    p.dry_run = true;
    let plan = bench.prepare(&command, &p).unwrap();
    assert!(plan.events().is_empty());
    assert!(plan.report().dry_run());
    let report = format!("{:?}", plan.report().to_cvalue());
    assert!(report.contains("label=0,x=1,y=2,z=3"), "{report}");
    assert!(bench.blobs.blobs.is_empty(), "nothing is stored");

    let options = [("role", text("nominal")), ("confirm_mapping", YES)];
    let plan = bench.prepare(&command, &params("nominal_10.csv", LengthUnit::Mm, options)).unwrap();
    check_nominal(&bench, &plan);
    assert!(journal(&plan).contains(r#""mapping":"label=0,x=1,y=2,z=3""#));
}

/// A heading that two columns have names neither, and one column is not two coordinates.
#[test]
fn a_mapping_names_each_column_once() {
    let command = import_command().unwrap();
    let mut bench = Bench::new("twice", &[&command]);
    std::fs::write(bench.dir.join("in/t.csv"), "X;Y;Z;X;Y;Z\n1;2;3;1.1;2.1;3.1\n").unwrap();
    for (map, says) in [("x=X,y=1,z=2", "both headed `X`"), ("x=0,y=0,z=2", "column 0 is given for x and for y")] {
        let options = [("role", text("actual")), ("map", text(map))];
        let e = bench.prepare(&command, &params("t.csv", LengthUnit::Mm, options)).unwrap_err();
        assert!(format!("{e} {e:?}").contains(says), "{e:?}");
    }
}

/// The nominal columns come first in most tables with both. Read as the scan, they show a perfect part.
#[test]
fn a_table_with_nominal_and_measured_columns_proposes_nothing() {
    let command = import_command().unwrap();
    let mut bench = Bench::new("both", &[&command]);
    for (i, headings) in ["X Soll;Y Soll;Z Soll;X Ist;Y Ist;Z Ist", "X;Y;Z;X;Y;Z", "x [nominal];y;z;x [actual];b;c"]
        .into_iter()
        .enumerate()
    {
        let name = format!("both{i}.csv");
        std::fs::write(bench.dir.join("in").join(&name), format!("{headings}\n1;2;3;1.1;2.1;3.1\n")).unwrap();
        for sure in [false, true] {
            let options = [("role", text("actual")), ("confirm_mapping", CValue::Bool(sure))];
            let e = bench.prepare(&command, &params(&name, LengthUnit::Mm, options)).unwrap_err();
            assert_eq!(e.code(), "mapping_required", "{headings}");
            let said = format!("{e} {e:?}");
            assert!(said.contains("both can be x") && said.contains("`map`"), "{said}");
        }
        // Given, the measured ones are read.
        let options = [("role", text("actual")), ("map", text("x=3,y=4,z=5"))];
        let plan = bench.prepare(&command, &params(&name, LengthUnit::Mm, options)).unwrap();
        assert_eq!(points(&read(&bench, &plan).1), [[0.0011, 0.0021, 0.0031]]);
    }
}

#[test]
fn ac3_decimal_comma() {
    let command = import_command().unwrap();
    let mut bench = Bench::new("ac3", &[&command]);
    bench.fixture("ascii/semicolon_comma_decimal.txt");
    let options = [
        ("role", text("actual")),
        ("map", text("x=0,y=1,z=2")),
        ("delimiter", text("semicolon")),
        ("decimal", text(",")),
    ];
    let plan = bench.prepare(&command, &params("semicolon_comma_decimal.txt", LengthUnit::Mm, options)).unwrap();
    assert_eq!(points(&read(&bench, &plan).1), [[0.0015, 0.00225, 0.003]]);
}

#[test]
fn ac4_a_bad_row_stops_the_import_or_is_listed() {
    let command = import_command().unwrap();
    let mut bench = Bench::new("ac4", &[&command]);
    bench.fixture("ascii/bad_row_7.xyz");
    let given = [("role", text("actual")), ("map", text("x=0,y=1,z=2"))];
    let e = bench.prepare(&command, &params("bad_row_7.xyz", LengthUnit::Mm, given.clone())).unwrap_err();
    let ImportError::Reader(e) = e else { panic!("{e:?}") };
    assert_eq!((e.code(), e.position().unwrap().line), ("malformed", Some(7)));

    let [role, map] = given;
    let options = [role, map, ("skip_bad_rows", YES)];
    let plan = bench.prepare(&command, &params("bad_row_7.xyz", LengthUnit::Mm, options)).unwrap();
    assert_eq!(read(&bench, &plan).1.len(), 9);
    let report = fid_canon::to_canonical_bytes(&plan.report().to_cvalue()).unwrap();
    let report = String::from_utf8(report).unwrap();
    assert!(report.contains("not_a_number") && report.contains(r#""line":7"#), "{report}");
}

#[test]
fn ac5_the_role_and_the_unit_are_required() {
    let command = import_command().unwrap();
    let mut bench = Bench::new("ac5", &[&command]);
    bench.fixture("ascii/nominal_10.csv");
    let mut p = params("nominal_10.csv", LengthUnit::Mm, [("confirm_mapping", YES)]);
    assert_eq!(bench.prepare(&command, &p).unwrap_err().code(), "role_required");
    p.options = obj([("confirm_mapping", YES), ("role", text("actual"))]);
    p.unit = None;
    let e = bench.prepare(&command, &p).unwrap_err();
    assert!(e.to_string().contains("unit"), "{e:?}");
}

#[test]
fn a_table_without_headings_needs_a_mapping() {
    let command = import_command().unwrap();
    let mut bench = Bench::new("headless", &[&command]);
    bench.fixture("ascii/bad_row_7.xyz");
    let options = [("role", text("actual")), ("confirm_mapping", YES)];
    let e = bench.prepare(&command, &params("bad_row_7.xyz", LengthUnit::Mm, options)).unwrap_err();
    assert_eq!(e.code(), "mapping_required");
}

fn export(bench: &Bench, source: &CloudExport, options: CValue) -> (String, String) {
    let mut p =
        ExportParams::new(SourceRef::One("6f1c0f5e-0000-5000-8000-000000000001".into()), None, "root://out/t.csv");
    p.options = options;
    p.overwrite = true;
    let env = ExportEnv::new(&bench.reg, &bench.roots, Principal::Agent);
    let plan = export_command().unwrap().prepare(&env, &p, source).unwrap();
    let journal = String::from_utf8(plan.event().to_json().unwrap()).unwrap();
    plan.place().unwrap();
    (std::fs::read_to_string(bench.dir.join("out/t.csv")).unwrap(), journal)
}

#[test]
fn ac6_an_export_reads_back_to_the_same_numbers() {
    let mut s = Seeded(6);
    let mut value = || (s.unit() - 0.5) * 10f64.powi((s.bits() % 9) as i32 - 6);
    let columns: [Vec<f64>; 3] = std::array::from_fn(|_| (0..1000).map(|_| value()).collect());
    let intensity = (0..1000).map(|i| i as f32 * 0.1).collect();
    let [x, y, z] = columns;
    let attrs = AttributeSet { intensity: Some(intensity), ..AttributeSet::default() };
    let cloud = PointCloud::new(FrameRef::from_bytes([0; 16]), PointBuffer::new(x, y, z), attrs).unwrap();
    let labels = Some((0..1000).map(|i| format!("a \"{i}\", b")).collect::<Vec<_>>());
    let source = CloudExport { cloud, labels };

    let command = import_command().unwrap();
    let mut bench = Bench::new("ac6", &[&command]);
    let (written, _) = export(&bench, &source, obj([("unit", text("m"))]));
    assert_eq!(written.lines().next(), Some("label,x,y,z,intensity"));
    bench.put("t.csv", written.as_bytes());
    let options = [("role", text("actual")), ("confirm_mapping", YES)];
    let plan = bench.prepare(&command, &params("t.csv", LengthUnit::M, options)).unwrap();
    let (_, back, labels) = read(&bench, &plan);
    let bits = |c: &PointCloud| points(c).into_iter().map(|p| p.map(f64::to_bits)).collect::<Vec<_>>();
    assert_eq!(bits(&back), bits(&source.cloud));
    assert_eq!(back.attributes().intensity, source.cloud.attributes().intensity);
    assert_eq!(labels, source.labels);

    let chosen =
        [("digits", CValue::Num(3.0)), ("columns", text("z,x")), ("header", CValue::Bool(false)), ("unit", text("m"))];
    let (written, journal) = export(&bench, &source, obj(chosen));
    assert!(journal.contains(r#""digits":3"#), "{journal}");
    let first = format!("{:.3},{:.3}", source.cloud.z()[0], source.cloud.x()[0]);
    assert_eq!(written.lines().next(), Some(first.as_str()));
}

/// AC-7. Run by itself: the peak resident memory is the peak of the process.
#[test]
#[ignore = "10^7 rows"]
fn ac7_ten_million_rows_stay_below_the_memory_limit() {
    use std::io::Write as _;
    let command = import_command().unwrap();
    let mut bench = Bench::new("ac7", &[&command]);
    let mut out = std::io::BufWriter::new(std::fs::File::create(bench.dir.join("in/big.xyz")).unwrap());
    let mut s = Seeded(7);
    for _ in 0..10_000_000 {
        writeln!(out, "{:.4} {:.4} {:.4}", s.unit() * 100.0, s.unit() * 100.0, s.unit() * 10.0).unwrap();
    }
    out.flush().unwrap();
    drop(out);
    let options = [("role", text("actual")), ("map", text("x=0,y=1,z=2"))];
    let mut p = params("big.xyz", LengthUnit::Mm, options);
    p.dry_run = true;
    let start = std::time::Instant::now();
    let plan = bench.prepare(&command, &p).unwrap();
    let took = start.elapsed();
    assert!(plan.report().dry_run());
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let peak = status.lines().find(|l| l.starts_with("VmHWM")).unwrap();
    let kib: u64 = peak.split_whitespace().nth(1).unwrap().parse().unwrap();
    println!("{peak}, {took:?}");
    assert!(kib < 3 << 19, "{peak}");
}

fn report(plan: &PreparedImport) -> String {
    String::from_utf8(fid_canon::to_canonical_bytes(&plan.report().to_cvalue()).unwrap()).unwrap()
}

/// `#` starts a comment, and it is also a common name of a point. A comment in the middle of a table
/// that has the columns of a row may be one.
#[test]
fn a_comment_that_looks_like_a_row_is_reported() {
    let command = import_command().unwrap();
    let mut bench = Bench::new("comment", &[&command]);
    bench.put("t.csv", b"# made by hand, 3 rows\nid,x,y,z\n1,1,2,3\n#2,4,5,6\n# a note\n// 3,7,8,9\n4,1,1,1\n");
    let options = [("role", text("actual")), ("map", text("label=0,x=1,y=2,z=3"))];
    let plan = bench.prepare(&command, &params("t.csv", LengthUnit::Mm, options)).unwrap();
    assert_eq!(read(&bench, &plan).1.len(), 2);
    let report = report(&plan);
    assert!(report.contains("#2,4,5,6") && report.contains("// 3,7,8,9"), "{report}");
    assert!(report.contains("comment_like_a_row") && !report.contains("a note"), "{report}");
    assert!(report.contains(r#""dropped_total":"2""#), "{report}");
}

#[test]
fn a_unit_in_a_heading_is_checked_against_the_unit_of_the_caller() {
    let command = import_command().unwrap();
    let mut bench = Bench::new("heading", &[&command]);
    let table = |x: &str, y: &str, z: &str| format!("{x},{y},{z}\n1,2,3\n").into_bytes();
    bench.put("mm.csv", &table("x [mm]", "y (mm)", "z mm"));
    bench.put("two.csv", &table("x [mm]", "y [mm]", "z [in]"));
    bench.put("odd.csv", &table("x [cubit]", "y", "z"));
    let options = || [("role", text("actual")), ("map", text("x=0,y=1,z=2"))];
    assert!(bench.prepare(&command, &params("mm.csv", LengthUnit::Mm, options())).is_ok());
    for (file, unit) in [("mm.csv", LengthUnit::In), ("two.csv", LengthUnit::Mm), ("two.csv", LengthUnit::In)] {
        let e = bench.prepare(&command, &params(file, unit, options())).unwrap_err();
        assert_eq!(e.code(), "unit_conflict", "{file}: {e}");
    }
    // The heading names the unit, but only the caller gives it.
    let mut p = params("mm.csv", LengthUnit::Mm, options());
    p.unit = None;
    assert_eq!(bench.prepare(&command, &p).unwrap_err().code(), "unit_required");
    let plan = bench.prepare(&command, &params("odd.csv", LengthUnit::Mm, options())).unwrap();
    let report = report(&plan);
    assert!(report.contains("heading_unit_not_understood") && report.contains("x [cubit]"), "{report}");
}

#[test]
fn columns_that_are_not_read_are_named_without_headings_too() {
    let command = import_command().unwrap();
    let mut bench = Bench::new("unread", &[&command]);
    bench.put("t.xyz", b"1 2 3 40 50\n4 5 6 70 80\n");
    bench.put("late.xyz", b"1 2 3\n4 5 6 70\n7 8 9\n");
    let options = || [("role", text("actual")), ("map", text("x=0,y=1,z=2"))];
    let plan = bench.prepare(&command, &params("t.xyz", LengthUnit::Mm, options())).unwrap();
    let shown = report(&plan);
    assert!(shown.contains("columns_not_read") && shown.contains("columns 3, 4"), "{shown}");
    // A row with more fields than the first one.
    let plan = bench.prepare(&command, &params("late.xyz", LengthUnit::Mm, options())).unwrap();
    let shown = report(&plan);
    assert!(shown.contains("rows_with_more_columns"), "{shown}");
}

/// A PTS file begins with the number of its points.
#[test]
fn the_first_line_of_a_pts_file_is_the_number_of_points() {
    let command = import_command().unwrap();
    let mut bench = Bench::new("pts", &[&command]);
    let rows = "1.5 2 3 -120 10 20 30\n4 5 6 -80 40 50 60\n";
    let read_as = |bench: &mut Bench, text: String| {
        bench.put("scan.pts", text.as_bytes());
        let given = [("role", text_of("actual")), ("map", text_of("x=0,y=1,z=2,intensity=3,r=4,g=5,b=6"))];
        bench.prepare(&command, &params("scan.pts", LengthUnit::M, given))
    };
    let plan = read_as(&mut bench, format!("2\r\n{rows}")).unwrap();
    assert_eq!(points(&read(&bench, &plan).1), [[1.5, 2.0, 3.0], [4.0, 5.0, 6.0]]);
    assert!(!report(&plan).contains("point_count_differs"), "{}", report(&plan));
    // A file that was cut off has fewer points than it says.
    let plan = read_as(&mut bench, format!("3\n{rows}")).unwrap();
    assert!(report(&plan).contains("point_count_differs") && report(&plan).contains("3 points"), "{}", report(&plan));
    // Without a mapping the columns are asked for, not taken from the count.
    let no_map = params("scan.pts", LengthUnit::M, [("role", text_of("actual"))]);
    assert_eq!(bench.prepare(&command, &no_map).unwrap_err().code(), "mapping_required");
    // Several scans in one file are not run together.
    let e = read_as(&mut bench, format!("2\n{rows}1\n7 8 9 0 1 2 3\n")).unwrap_err();
    assert!(e.to_string().contains("several_scans"), "{e}");
    // One column is no table, whatever is in it.
    assert!(read_as(&mut bench, "2\n3\n".into()).is_err());
}
fn text_of(s: &str) -> CValue {
    text(s)
}

/// A table of points does not say its unit either.
#[test]
fn a_table_is_in_millimetres_unless_another_unit_is_chosen() {
    let bench = Bench::new("unitless", &[]);
    let cloud = PointCloud::from_points(FrameRef::from_bytes([0; 16]), &[[0.0254, 0.5, 0.]]).unwrap();
    let source = CloudExport { cloud, labels: None };
    let empty = || CValue::Obj([].into());
    let (table, journal) = export(&bench, &source, empty());
    assert_eq!(table, "x,y,z\n25.4,500,0\n");
    assert!(journal.contains(r#""unit":"mm""#), "{journal}");
    let inches = CValue::Obj([("unit".to_string(), text("in"))].into());
    assert!(export(&bench, &source, inches).0.starts_with("x,y,z\n1,"));
}
