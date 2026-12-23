#![allow(clippy::unwrap_used)]
use fid_io_res::{
    aqdef::{kset, out, r#in as dfq},
    csv::{
        map::{load_user_map_bytes, Field},
        out::{load_records, render, ResultRow},
        r#in as csv,
    },
    exchange::*,
    ilabel::*,
    piweb,
};
use fid_project::Uuid;
use std::collections::{BTreeMap, BTreeSet};
fn data(name: &str) -> Vec<u8> {
    std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/res").join(name)).unwrap()
}
fn input() -> Input<'static> {
    Input {
        project: Uuid::parse("018ee362-73fa-7000-8000-000000000001").unwrap(),
        imported_at: "2026-12-01T00:00:00Z",
        software: None,
        version: None,
        by_id: BTreeSet::new(),
        by_name: BTreeMap::new(),
        create_missing: true,
        file: None,
        unit: None,
    }
}
#[test]
fn kset_and_commands() {
    let t = kset::load(kset::TABLE).unwrap();
    let docs = t.docs();
    assert!(docs.contains("not Q-DAS certified"));
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("aqdef.md");
    if std::env::var_os("GENERATE_AQDEF_DOC").is_some() {
        std::fs::write(&path, &docs).unwrap()
    }
    assert_eq!(std::fs::read_to_string(path).unwrap().replace("\r\n", "\n"), docs);
    for (old, new, code) in [
        ("source =", "missing =", "kfield_source_missing"),
        ("\"K0100\"", "\"K9999\"", "kfield_profile_unknown"),
        ("max_len = 30", "max_len = 31", "kset_version_not_bumped"),
    ] {
        let changed = kset::TABLE.replacen(old, new, 1);
        assert_eq!(kset::load(&changed).err().unwrap().code, code);
        assert!(!piweb::available(&changed));
    }
    assert!(piweb::available(kset::TABLE));
    assert_eq!(command_defs().unwrap().len(), 5);
    assert!(import_command(input(), Table::Aqdef).is_ok());
    assert!(out::command(true).is_ok());
}
#[test]
fn result_tables() {
    let map = load_user_map_bytes(&data("csv/in/user_map.json")).unwrap();
    let mut req = input();
    req.software = Some("VendorC 2");
    let parse = |name: &str, sheet, skip| csv::import(&data(&format!("csv/in/{name}")), Some(&map), sheet, skip, &req);
    let a = parse("cmm_export.csv", None, false).unwrap();
    assert_eq!(a.map, Some(map.identity().to_cvalue()));
    assert_eq!(a.transcription.results().len(), 40);
    assert!(a.transcription.results()[0].value().is("0.0100"));
    assert_eq!(a.normalized, 40);
    let b = parse("readings.xlsx", Some("Data"), false).unwrap();
    assert_eq!(b.warnings.len(), 2);
    for (l, r) in a.transcription.results().iter().zip(b.transcription.results()) {
        assert_eq!(l.value(), r.value())
    }
    assert_eq!(csv::import(&[], None, None, false, &req).unwrap_err().code, "headings_not_recognised");
    assert_eq!(
        parse("missing_actual.csv", None, false).unwrap_err(),
        Error::malformed(7, "actual\nnothing stands under \"actual\"")
    );
    let c = parse("missing_actual.csv", None, true).unwrap();
    assert_eq!(c.dropped.len(), 1);
    assert_eq!(c.transcription.results().len(), 39);
    assert_eq!(
        a.transcription.to_canonical_json(),
        parse("cmm_export.csv", None, false).unwrap().transcription.to_canonical_json()
    );
}
#[test]
fn history() {
    let read = |name: &str| dfq::import(&data(&format!("aqdef/in/{name}.dfq")), &input());
    let b = read("history").unwrap();
    assert_eq!(b.transcription.results().len(), 100);
    let history = b.transcription.results();
    assert!(history.iter().all(|r| r.part().is_some_and(|p| p.is("P"))));
    assert_eq!(history[0].source_occurrence(), Some(1));
    assert_eq!(history[2].source_occurrence(), Some(2));
    assert_ne!(history[0].id(), history[2].id());
    assert!(b.transcription.record().source_software().is("VendorC 2"));
    assert_eq!(read("no_software").unwrap_err().code, "source_software_required");
    assert_eq!(read("garbage_line").unwrap_err().at, "12");
    let extra = read("extra_fields").unwrap();
    assert_eq!(extra.transcription.record().raw_fields().len(), 4);
    assert_eq!(extra.warnings.len(), 4);
    assert_eq!(b.transcription.to_canonical_json(), read("history").unwrap().transcription.to_canonical_json());
}
#[test]
fn exports() {
    for (folder, file) in [("aqdef/out", "r"), ("piweb", "piweb")] {
        let records = load_records(&data(&format!("{folder}/records.json"))).unwrap();
        let r = if folder == "piweb" {
            assert_eq!(piweb::target("root://out/", &records, "run:1").unwrap(), "root://out/P_1_run_1_2026-11-04.dfq");
            let r = piweb::render(&records).unwrap();
            assert!(r.notices.contains(&piweb::NOTICE));
            r
        } else {
            out::render(&records, "default").unwrap()
        };
        assert_eq!(r.bytes, data(&format!("{folder}/{file}.golden.dfq")));
        let b = dfq::import(&r.bytes, &input()).unwrap();
        assert_eq!(b.transcription.results().len(), records.len());
        for (a, b) in records.iter().zip(b.transcription.results()) {
            assert!(b.value().is(a.get(Field::Actual).unwrap()))
        }
        let signed = br#"{"interpretation":"signed_off","interpretation_rules":[{"status":"signed_off"}],"schema":"fid.gdt-result/2"}"#;
        let trusted = records[0].clone().with_gdt_record(signed);
        assert_eq!(trusted.get(Field::Interpretation), Some("signed_off"));
        out::render(&[trusted], "default").unwrap();
        let mut mixed = records.clone();
        mixed[3] = mixed[3].clone().with(Field::Unit, "in");
        assert_eq!(out::render(&mixed, "default").unwrap_err().code, "characteristic_metadata_conflict");
        let long = records[0].clone().with(Field::CharacteristicName, &"x".repeat(100));
        assert_eq!(out::render(&[long], "default").unwrap().warnings.len(), 1);
        assert_eq!(
            out::render(&[records[0].clone().with(Field::Actual, &"1".repeat(80))], "default").unwrap_err().code,
            "kfield_value_too_long"
        );
    }
}
#[test]
fn guards() {
    let row = ResultRow::new("provisional-result")
        .with(Field::CharacteristicId, "C1")
        .with(Field::Actual, "1.50")
        .with(Field::Unit, "mm")
        .with(Field::Interpretation, "provisional");
    use fid_canon::CValue::{Obj, Str};
    let Obj(cases) = fid_canon::parse(&data("../../gdt/interp/cases.json")).unwrap() else { unreachable!() };
    let Obj(cases) = &cases["cases"] else { unreachable!() };
    let Obj(case) = &cases["position_mmc_mixed"] else { unreachable!() };
    let Obj(mut record) = case["expect"].clone() else { unreachable!() };
    record.remove("verification");
    record.insert("schema".into(), Str("fid.gdt-result/2".into()));
    record.insert("interpretation".into(), Str("signed_off".into()));
    let bytes = fid_canon::to_canonical_bytes(&Obj(record)).unwrap();
    let unverified = row.clone().with(Field::Interpretation, "signed_off");
    assert!(piweb::render(&[unverified]).is_err());
    let rows = [row.with_gdt_record(&bytes).with(Field::Interpretation, "signed_off")];
    let map = load_user_map_bytes(&data("csv/in/user_map.json")).unwrap();
    assert_eq!(render(&rows, &map).unwrap_err().code(), "interpretation_label_unsupported");
    assert_eq!(out::render(&rows, "default").unwrap_err().at, "provisional-result");
    assert_eq!(piweb::render(&rows).unwrap_err().code, "interpretation_label_unsupported");
    let map = load_user_map_bytes(&data("csv/in/labels.json")).unwrap();
    assert!(String::from_utf8(render(&rows, &map).unwrap().bytes).unwrap().contains("provisional"));
    let legacy = ResultRow::new("legacy")
        .with(Field::CharacteristicId, "C1")
        .with(Field::Actual, "1.50")
        .with(Field::Unit, "mm");
    let text = String::from_utf8(render(&[legacy], &map).unwrap().bytes).unwrap();
    assert!(!text.contains("signed_off"));
    assert!(ensure_interpretation_label(&rows, LabelCapability::report(None), "report").is_err());
    assert!(ensure_interpretation_label(&rows, LabelCapability::report(Some("RPT.MODEL.FMT")), "report").is_ok());
}

use fid_io_reg::{
    env::{
        export::{ExportEnv, ExportParams, ExportRun, SourceRef},
        import::{register_import_events, ImportEnv, ImportParams, ImportRun},
    },
    prov::{PrincipalCommit, PrincipalKind},
    Registry, RootAccess, RootId, RootSet,
};
use fid_project::{ElementTypeDef, ElementTypeRegistry, Tree};
use fid_replay::ReplayOutcome;

#[test]
fn command_roundtrip() {
    let project = Uuid::parse("018ee362-73fa-7000-8000-000000000001").unwrap();
    let mut registry = Registry::new();
    register(&mut registry, kset::TABLE).unwrap();
    let mut opts = input();
    opts.software = Some("VendorC 2");
    let writer = out::command(false).unwrap();
    let expected = data("aqdef/out/r.golden.dfq");
    let model = load_records(&data("aqdef/out/records.json")).unwrap();
    let dir = std::env::temp_dir().join(format!(
        "fid-interop-res-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let mut roots = RootSet::new();
    roots.insert(
        RootId::new("in").unwrap(),
        RootAccess::Import,
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/res/csv/in"),
    );
    roots.insert(RootId::new("out").unwrap(), RootAccess::Export, &dir);
    let map = csv::load_map(&roots, fid_io_reg::Principal::Agent, Some("root://in/user_map.json")).unwrap();
    let reader = import_command(opts, Table::Csv { how: csv::How::Map(&map), sheet: None, skip: false }).unwrap();
    let history = import_command(input(), Table::Aqdef).unwrap();
    roots.insert(
        RootId::new("history").unwrap(),
        RootAccess::Import,
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/res/aqdef/in"),
    );
    let mut types = ElementTypeRegistry::new();
    for kind in ["results.transcription_record", "results.transcribed_result"] {
        types
            .register(ElementTypeDef::new(kind, fid_canon::parse(br#"{"type":"object"}"#).unwrap(), "result").unwrap())
            .unwrap();
    }
    register_import_events(&mut types, &[reader.id(), history.id()]).unwrap();
    let before = Tree::new(project, std::sync::Arc::new(types)).unwrap();
    let commitment =
        PrincipalCommit { kind: PrincipalKind::Agent, commit: fid_canon::Digest([1; 32]), on_behalf_of_commit: None };
    let env = ImportEnv::new(&registry, &roots, fid_io_reg::Principal::Agent, commitment, &before, project);
    let defs = command_defs().unwrap();
    let schema = |id: &str| {
        let d = defs.iter().find(|d| d.id == id).unwrap();
        String::from_utf8(fid_canon::to_canonical_bytes(&d.params_schema).unwrap()).unwrap()
    };
    for key in ["map", "sheet", "skip_bad_rows", "source_software", "create_missing"] {
        assert!(schema("import.results_csv").contains(key));
    }
    assert!(schema("import.results_aqdef").contains("create_missing"));
    assert!(schema("export.results_piweb").contains("target_dir"));
    assert!(!schema("export.results_piweb").contains("\"source\""));
    let project_import =
        |json: &[u8]| command::prepare(csv::COMMAND, &env, &fid_canon::parse(json).unwrap(), input(), &[], None);
    let plan=project_import(br#"{"source":"root:in/missing_actual.csv","map":"root:in/user_map.json","source_software":"VendorC 2","skip_bad_rows":true}"#).unwrap();
    assert_eq!(plan.report().dropped_total(), 1);
    let plan=project_import(br#"{"source":"root://in/readings.xlsx","sheet":"Data","map":"root://in/user_map.json","source_software":"VendorC 2"}"#).unwrap();
    assert_eq!(plan.report().warnings_total(), 2);
    let err = project_import(br#"{"source":"root://in/readings.xlsx"}"#).unwrap_err();
    assert_eq!(err.code(), "source_software_required");
    let bad = ImportParams::new("root://in/missing_actual.csv");
    let error = reader.prepare(&env, &bad, None).unwrap_err();
    assert_eq!(error.code(), "malformed");
    assert!(error.to_string().contains("line 7") && error.to_string().contains("actual"), "{error}");
    let bad = ImportParams::new("root://history/garbage_line.dfq");
    assert!(history.prepare(&env, &bad, None).unwrap_err().to_string().contains("line 12"));
    let missing = ImportParams::new("root://history/no_software.dfq");
    assert_eq!(history.prepare(&env, &missing, None).unwrap_err().code(), "source_software_required");
    let params = ImportParams::new("root://in/cmm_export.csv");
    let plan = reader.prepare(&env, &params, None).unwrap();
    let normalized = &plan.report().metadata()[&fid_io_reg::Code::new("normalized_decimals").unwrap()];
    assert_eq!(normalized.text().as_display().to_string(), "40");
    let event = plan.event().clone();
    let recorded = String::from_utf8(event.to_json().unwrap()).unwrap();
    assert!(recorded.contains("example.results"));
    assert_eq!(reader.replay(&env, &event, plan.events()).unwrap(), ReplayOutcome::Identical);
    let mut after = before.clone();
    let committed = plan.commit(&mut after).unwrap();
    assert_eq!(committed.report.entity_counts().values().sum::<u64>(), 41);
    let raw = ImportParams::new("C:/untrusted.json");
    assert_eq!(reader.prepare(&env, &raw, None).unwrap_err().code(), "raw_path_forbidden");
    let plan = history.prepare(&env, &ImportParams::new("root://history/history.dfq"), None).unwrap();
    assert_eq!(history.replay(&env, plan.event(), plan.events()).unwrap(), ReplayOutcome::Identical);
    assert_eq!(plan.commit(&mut before.clone()).unwrap().report.entity_counts().values().sum::<u64>(), 101);
    let target = "root://out/copy.dfq";
    let src = SourceRef::One(project.to_string());
    let export = ExportEnv::new(&registry, &roots, fid_io_reg::Principal::Agent);
    let params = ExportParams::new(src, None, target);
    let report = writer.run(&export, &params, &model).unwrap();
    assert_eq!(std::fs::read(dir.join("copy.dfq")).unwrap(), expected);
    assert!(writer.run(&export, &params, &model).is_err());
    std::fs::remove_file(dir.join("copy.dfq")).unwrap();
    assert_eq!(writer.replay(&export, &report.event, &model).unwrap(), ReplayOutcome::Identical);
    let rows = load_records(&data("piweb/records.json")).unwrap();
    let params = ExportParams::new(SourceRef::One(project.to_string()), None, "root://out/");
    let result = piweb::export_to_dir(&export, params.clone(), &rows, "run:1").unwrap();
    let path = dir.join("P_1_run_1_2026-11-04.dfq");
    assert_eq!(std::fs::read(&path).unwrap(), data("piweb/piweb.golden.dfq"));
    assert_eq!(piweb::export_to_dir(&export, params, &rows, "run:1").err().unwrap().code, "target_exists");
    std::fs::remove_file(path).unwrap();
    assert_eq!(out::command(true).unwrap().replay(&export, &result.event, &rows).unwrap(), ReplayOutcome::Identical);
    let req = fid_canon::parse(br#"{"stages":"S1..S2","target":"root:out/ragged.dfq"}"#).unwrap();
    let ragged = [command::Stage { name: "S1", rows: &model[..1] }, command::Stage { name: "S2", rows: &model[3..5] }];
    let e = command::run_export(out::COMMAND, &export, &req, "r", &ragged).err().unwrap();
    assert_eq!((e.code, e.at.as_str()), ("nonrectangular_stages", "S2"));
    let duplicate = [model[3].clone(), model[6].clone()];
    let stages = [command::Stage { name: "S1", rows: &model[..1] }, command::Stage { name: "S2", rows: &duplicate }];
    assert_eq!(
        command::run_export(out::COMMAND, &export, &req, "r", &stages).err().unwrap().code,
        "duplicate_stage_result"
    );
    assert!(!dir.join("ragged.dfq").exists());
    let names = ["S1", "S2", "S3", "S4", "S5"];
    for (id, rows, json, file, expected) in [
        (
            out::COMMAND,
            &model,
            r#"{"stages":"S1..S5","target":"root:out/stages.dfq","profile":"default"}"#,
            "stages.dfq",
            "aqdef/out/r.golden.dfq",
        ),
        (
            piweb::COMMAND,
            &rows,
            r#"{"stages":"S1..S4","target_dir":"root://out/"}"#,
            "P_1_run_2_2026-11-04.dfq",
            "piweb/piweb.golden.dfq",
        ),
    ] {
        let stages =
            names.iter().zip(rows.chunks(3)).map(|(name, rows)| command::Stage { name, rows }).collect::<Vec<_>>();
        let values = fid_canon::parse(json.as_bytes()).unwrap();
        let mut provisional = rows.clone();
        provisional[1] = provisional[1].clone().with_gdt_record(b"unreadable");
        let blocked = names
            .iter()
            .zip(provisional.chunks(3))
            .map(|(name, rows)| command::Stage { name, rows })
            .collect::<Vec<_>>();
        let e = command::run_export(id, &export, &values, "run:2", &blocked).err().unwrap();
        assert_eq!(e.code, "interpretation_label_unsupported");
        assert_eq!(e.at, provisional[1].result_id());
        assert_eq!(e.column, if id == out::COMMAND { "aqdef" } else { "piweb" });
        assert!(!dir.join(file).exists());
        command::run_export(id, &export, &values, "run:2", &stages).unwrap();
        assert_eq!(std::fs::read(dir.join(file)).unwrap(), data(expected));
        assert_eq!(command::run_export(id, &export, &values, "run:2", &stages).err().unwrap().code, "target_exists");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// A series keeps the time of each reading and its nominal. Times can come before or after the readings,
/// for one characteristic or for all, and a reading without one gets none.
#[test]
fn a_dfq_keeps_times_and_nominals() {
    let head = "K0100 2\nK1001 P\nK1900 source_software=V\nK2001/1 A\nK2142/1 mm\nK2101/1 1,0\nK2001/2 B\nK2142/2 mm\n";
    let text = format!(
        "{head}K0004/1/1 01.03.2026/08:00:00\nK0001/1/1 1,01\nK0001/2/1 2\nK0001/1/2 1,02\nK0001/2/2 2\nK0001/1/3 1\n\
         K0004/0/2 2026-03-01T09:00:00+01:00\n"
    );
    let batch = dfq::import(text.as_bytes(), &input()).unwrap();
    assert!(batch.warnings.is_empty());
    let reported: Vec<_> = batch.transcription.results().iter().map(|r| r.as_reported().clone()).collect();
    let times: Vec<_> = reported.iter().map(|r| r.measured_at.as_ref().map(|t| t.escaped())).collect();
    let (one, all) = (Some("01.03.2026/08:00:00".into()), Some("2026-03-01T09:00:00+01:00".into()));
    assert_eq!(times, [one, None, all.clone(), all, None]);
    assert!(reported[0].nominal.as_ref().unwrap().is("1.0") && reported[1].nominal.is_none());
    let json = String::from_utf8(batch.transcription.results()[2].to_canonical_json().unwrap()).unwrap();
    assert!(json.contains(r#""measured_at":{"text":"2026-03-01T09:00:00+01:00","zone":"+01:00"}"#), "{json}");
    // What the source does not state is not there, so older results keep their bytes.
    let json = String::from_utf8(batch.transcription.results()[1].to_canonical_json().unwrap()).unwrap();
    assert!(!json.contains("measured_at") && !json.contains("nominal"), "{json}");
}

/// A time goes to a value only where its place is certain. The others are counted with their reason, and stop
/// nothing: the meaning of the field is not verified.
#[test]
fn a_dfq_time_goes_only_where_its_place_is_certain() {
    let read = |lines: &str| {
        let head = "K0100 2\nK1001 P\nK1900 source_software=V\nK2001/1 A\nK2142/1 mm\nK2001/2 B\nK2142/2 mm\n";
        let batch = dfq::import(format!("{head}{lines}K0001/2/99 1\n").as_bytes(), &input()).unwrap();
        let of = |r: &fid_io_res::trans::model::TranscribedResult| {
            r.as_reported().measured_at.as_ref().map_or("-".to_owned(), |t| t.escaped())
        };
        let mut times: Vec<_> = batch.transcription.results().iter().map(of).collect();
        times.pop();
        assert!(batch.warnings.iter().all(|w| w.0.contains("time")), "{:?}", batch.warnings);
        (times.join(" "), batch.warnings.into_iter().map(|w| w.1).collect::<Vec<_>>().join("; "))
    };
    for (lines, times, why) in [
        // Numbers on both sides, in front of the values and behind them.
        ("K0004/1/2 b\nK0001/1/1 1\nK0001/1/2 1\nK0004/1/1 a\nK0001/2/7 1\n", "a b -", ""),
        // No numbers: each time follows its value, and a value can have none.
        ("K0001/1 1\nK0004/1 a\nK0001/1 1\nK0001/1 1\nK0004/1 c\n", "a - c", ""),
        // The number of a value that has none is a guess, above all behind a second part.
        ("K0001/1 1\nK0001/1 1\nK0004/1/2 b\n", "- -", "only one of the two has numbers"),
        ("K0001/1 1\nK1001 Q\nK0001/1 2\nK0004/1/1 b\n", "- -", "only one of the two has numbers"),
        ("K0001/1 1\nK0001/1 1\nK0004/0/2 b\n", "- -", "only one of the two has numbers"),
        // Behind their values without the last one, or in front of them without the first one?
        ("K0001/1 1\nK0004/1 b\nK0001/1 1\n", "- -", "before or after its value"),
        // Part Q counts anew and has no second value: the time in its block is not that of the second of part P.
        (
            "K0001/1/1 1\nK0001/1/2 2\nK1001 Q\nK0001/1/1 3\nK0004/1/2 b\n",
            "- - -",
            "stand with another part than the value of their number (K0004/1/2)",
        ),
        // Numbers that go on over the parts are clear wherever the times stand.
        ("K0001/1/1 1\nK1001 Q\nK0001/1/2 2\nK0004/1/1 a\nK0004/1/2 b\n", "a b", ""),
        // Characteristic B shows that part Q counts anew, so the time behind all values can be that of its lost A.
        ("K0001/1/1 1\nK0001/2/1 5\nK1001 Q\nK0001/2/1 5\nK0004/1/1 q\n", "- - -", "stand with another part"),
        // The second time of part P stands before part Q begins: P has lost its second value, and Q did not get it.
        ("K0001/1/1 1\nK0004/1/1 a\nK0004/1/2 b\nK1001 Q\nK0001/1/2 2\n", "a -", "stand with another part"),
        ("K0004/0/1 a\nK0004/0/2 b\nK0001/1/1 1\nK1001 Q\nK0001/1/2 2\n", "a -", "stand with another part"),
        ("K0001/1/1 1\nK1001 Q\nK0004/1/1 a\nK0001/1/2 2\nK0004/1/2 b\n", "- b", "stand with another part"),
        // The general time of part P is not that of part Q.
        ("K0001/1/1 1\nK0004/0/1 p\nK1001 Q\nK0001/2/1 2\n", "- -", "a number that several values have"),
        // An own time that is lost is not replaced by the general one.
        ("K0001/1/1 1\nK0004/1/1 a\nK0004/1/1 b\nK0004/0/1 c\nK0001/2/1 1\n", "- c", "2 times contradict"),
        ("K0001/1/1 1\nK0004/1 a\nK0004/0/1 c\nK0001/2/1 1\n", "- c", "1 times do not fit the values"),
        // The same time twice is one.
        ("K0001/1/1 1\nK0004/1/1 a\nK0004/1/1 a\n", "a", ""),
        // Numbered values out of order, times without a number: which one is meant?
        ("K0001/1/2 1\nK0004/1 b\nK0001/1/1 1\nK0004/1 a\n", "- -", "2 times do not fit the values"),
        ("K0001/1/1 1\nK0001/1 1\nK0004/1/1 a\n", "- -", "or some of the values have none"),
        // A second part that starts to count again.
        (
            "K0001/1/1 1\nK0004/1/1 a\nK1001 Q\nK0001/1/1 1\nK0001/1/2 1\nK0004/1/2 b\n",
            "- - b",
            "1 times have a number that several values have (K0004/1/1); 2 of 4 values have no time",
        ),
        ("K0001/1/1 1\nK0004/0/1 a\nK1001 Q\nK0001/1/1 1\n", "- -", "a number that several values have"),
        // In front of the values nothing says which one is meant.
        ("K0004/1 a\nK0001/1 1\nK0004/1 b\nK0001/1 1\n", "- -", "before or after its value"),
        ("K0001/1 1\nK0004/1 a\nK0004/1 b\nK0001/1 1\n", "- -", "before or after its value"),
        ("K0001/1/1 1\nK0004/1/1 a\nK0004/1/1 b\n", "-", "2 times contradict another time"),
        ("K0001/1/1 1\nK0004/1/7 a\n", "-", "the number of no value"),
        ("K0001/1/1 1\nK0004/0 a\nK0004/1\nK0004/1/1/1 x\nK0004/x x\nK0004\n", "-", "5 times cannot be read"),
        ("K0001/1/1 1\nK0004/1/1 a\0b\n", "-", "cannot be read as the time"),
    ] {
        let (found, said) = read(lines);
        assert_eq!(found, times, "{lines}");
        assert!(if why.is_empty() { said.is_empty() } else { said.contains(why) }, "{lines}: {said}");
    }
    let long = format!("K0001/1/1 1\nK0004/1/1 {}\n", "9".repeat(70_000));
    assert!(read(&long).1.contains("cannot be read as the time"));
    // The general time holds for the other characteristic, and the contradiction is named all the same.
    let text = "K0100 2\nK1001 P\nK1900 source_software=V\nK2001/1 A\nK2001/2 B\nK0001/1/1 1\nK0001/2/1 1\n\
                K0004/0/1 a\nK0004/1/1 b\n";
    let batch = dfq::import(text.as_bytes(), &input()).unwrap();
    let times: Vec<_> = batch.transcription.results().iter().map(|r| r.as_reported().measured_at.is_some()).collect();
    assert_eq!(times, [false, true]);
    assert!(batch.warnings.iter().any(|w| w.1.contains("contradict another time")), "{:?}", batch.warnings);
    // The result says that its file has times, so that nobody says there are none.
    let json = batch.transcription.results()[0].to_canonical_json().unwrap();
    assert!(String::from_utf8(json).unwrap().contains(r#""time_unplaced":true"#));
}

/// A row that is there twice is named by its line in the file.
#[test]
fn a_row_that_is_there_twice_is_named_by_its_line() {
    let text = "K0100 1\nK1001 P\nK1900 source_software=V\nK2001/1 A\nK2142/1 mm\nK0001/1/1 1\nK0001/1/1 1\n";
    let e = dfq::import(text.as_bytes(), &input()).err().unwrap();
    assert_eq!((e.at.as_str(), e.column.as_str()), ("7", "duplicate_row_key"));
}

/// A value before the first part number belongs to the file's part only if there is one alone. A tolerance
/// that is stated twice in two spellings is one statement.
#[test]
fn a_dfq_value_before_its_part_and_a_limit_stated_twice() {
    let parts = |lines: &str| {
        let text = format!("K0100 1\nK1900 source_software=V\nK2001/1 A\nK2142/1 mm\n{lines}");
        let batch = dfq::import(text.as_bytes(), &input()).map_err(|e| format!("{e:?}"))?;
        let part = |r: &fid_io_res::trans::model::TranscribedResult| {
            let json = String::from_utf8(r.to_canonical_json().unwrap()).unwrap();
            json.split(r#""part":"#).nth(1).unwrap().split([',', '}']).next().unwrap().to_owned()
        };
        let codes = batch.warnings.iter().map(|w| w.0).collect::<Vec<_>>().join(",");
        Ok::<_, String>((batch.transcription.results().iter().map(part).collect::<Vec<_>>().join(","), codes))
    };
    let several = parts("K0001/1 1\nK1001 A\nK0001/1 2\nK1001 Z\nK0001/1 3\n").unwrap();
    assert_eq!(several, ("null,null,null".into(), "part_unclear".into()));
    assert_eq!(parts("K0001/1 1\nK1001 A\nK0001/1 2\nK1001 A\n").unwrap(), (r#""A","A""#.into(), String::new()));
    assert!(parts("K1001 A\nK2110/1 0,5\nK2110/1 +0,50\nK0001/1 1\n").is_ok());
    let why = parts("K1001 A\nK2110/1 0,5\nK2110/1 0,51\nK0001/1 1\n").unwrap_err();
    assert!(why.contains("stated before with another value"), "{why}");
}

/// The line of a value is its row in the sheet of a workbook, and the line of its `K0001` in a DFQ file.
#[test]
fn workbook_and_dfq_results_know_their_line() {
    let line = |r: &fid_io_res::trans::model::TranscribedResult| {
        let json = String::from_utf8(r.to_canonical_json().unwrap()).unwrap();
        json.split(r#""source_line":""#).nth(1).and_then(|t| t.split('"').next()?.parse::<usize>().ok())
    };
    let map = load_user_map_bytes(&data("csv/in/user_map.json")).unwrap();
    let mut req = input();
    req.software = Some("VendorC 2");
    let book = csv::import(&data("csv/in/readings.xlsx"), Some(&map), Some("Data"), false, &req).unwrap();
    let lines: Vec<_> = book.transcription.results().iter().map(line).collect();
    assert_eq!(lines, (2..=41).map(Some).collect::<Vec<_>>());

    let bytes = data("aqdef/in/history.dfq");
    let text = String::from_utf8_lossy(&bytes);
    let expected: Vec<_> =
        text.lines().enumerate().filter(|(_, l)| l.starts_with("K0001")).map(|(i, _)| Some(i + 1)).collect();
    let batch = dfq::import(&bytes, &input()).unwrap();
    assert_eq!(expected.len(), 100);
    assert_eq!(batch.transcription.results().iter().map(line).collect::<Vec<_>>(), expected);
}

/// A table without a map: value, unit, limits and part of each result, and what the answer says.
fn by_headings(text: &str) -> std::result::Result<(Vec<String>, String), String> {
    let mut req = input();
    req.software = Some("S");
    let batch = csv::import(text.as_bytes(), None, None, false, &req)
        .map_err(|e| format!("{} {} {}", e.code, e.at, e.column))?;
    let own = |t: Option<&fid_io_res::trans::model::SourceText>| t.map_or("-".to_owned(), |t| t.escaped());
    let line = |r: &fid_io_res::trans::model::TranscribedResult| {
        let a = r.as_reported();
        let limits = [a.nominal.as_ref(), a.lower_limit.as_ref(), a.upper_limit.as_ref()].map(own).join(" ");
        [
            own(Some(r.characteristic())),
            own(r.part()),
            own(Some(r.value())),
            own(r.unit()),
            limits,
            r.outcome().as_str().into(),
        ]
        .join(" ")
    };
    let said = batch.warnings.iter().map(|(code, text)| format!("{code}: {text}")).collect::<Vec<_>>().join("\n");
    Ok((batch.transcription.results().iter().map(line).collect(), said))
}

#[test]
fn a_table_is_read_by_its_headings() {
    let of = |text: &str| by_headings(text).unwrap();
    let (rows, said) = of("Characteristic;Part;Actual;Unit;Nominal;LSL;USL;Status\nD1;1;10,01;mm;10;9,95;10,05;OK\n");
    assert_eq!(rows, ["D1 1 10.01 mm 10 9.95 10.05 CONFORMS"]);
    for part in
        ["\"LSL\" as lower limit", "\"Actual\" as measured value", "decimal comma", "line 1", "so 10,01 is 10.01"]
    {
        assert!(said.contains(part), "{part}: {said}");
    }
    // German, tabs, the unit in the headings, lines before the table and empty ones behind it.
    let german =
        "Prüfbericht 17\t\t\n\t\t\nMerkmal\tIstwert [mm]\tNennmaß [mm]\nBohrung\t10.01\t10\n\t\t\nNut\t5.00\t5\n\t\t\n";
    let (rows, said) = of(german);
    assert_eq!(rows, ["Bohrung - 10.01 mm 10 - - NOT_DECIDABLE", "Nut - 5.00 mm 5 - - NOT_DECIDABLE"]);
    assert!(said.contains("line 3") && said.contains("the unit mm from") && !said.contains("cells_without"), "{said}");
    // Min and max can be the extremes that were measured.
    let (rows, said) = of("Feature,Nominal,Min,Max,Measured,Operator\nD,10,9.9,10.1,10,Ada\n");
    assert_eq!(rows, ["D - 10 - 10 - - NOT_DECIDABLE"]);
    assert!(said.contains("columns_not_read") && said.contains("columns_unclear: \"Min\", \"Max\""), "{said}");
    // Deviations are no limits, whatever they are called.
    for heads in ["Lower limit,Upper limit", "-Tol,+Tol"] {
        let (rows, said) = of(&format!("Feature,Nominal,{heads},Actual\nD,10,-0.05,0.05,10.01\n"));
        assert!(rows[0].contains("10 - -") && said.contains("tolerances_not_read"), "{heads}: {said}");
    }
    // `Result` is a number in one table and a word in the other.
    assert_eq!(of("Dim,Result\nD,1.5\n").0, ["D - 1.5 - - - - NOT_DECIDABLE"]);
    assert_eq!(of("Dim,Value,Result\nD,1.5,NOK\n").0, ["D - 1.5 - - - - NONCONFORMS"]);
    // The same values as with the map of this file.
    let (rows, _) = of(&String::from_utf8(data("csv/in/cmm_export.csv")).unwrap());
    assert_eq!((rows.len(), rows[0].as_str()), (40, "C01 - 0.0100 mm - - - NOT_DECIDABLE"));
    // The table that this program writes itself.
    assert!(of("characteristic_id,characteristic_name,actual,lower_limit\nC1,Bore,1.5,1\n").0[0]
        .starts_with("C1 - 1.5 - - 1 -"));
}

#[test]
fn a_table_that_is_not_understood_says_what_to_do() {
    let why = |text: &str| by_headings(text).unwrap_err();
    let plain = why("Pos,Länge,Breite\n1,2,3\n");
    for part in
        ["headings_not_recognised 1", "\"Länge\"", "the measured value (for example Actual", "--map root:in/map.json"]
    {
        assert!(plain.contains(part), "{part}: {plain}");
    }
    assert!(why("Feature,Serial,SN,Actual\nD,1,2,3\n").contains("both look like the part"));
    assert!(why("Feature,Actual,Measured\nD,1,2\n").contains("both look like the measured value"));
    assert!(why("Feature;Actual;Nominal\nD;1,5;1.5\n").contains("decimal point and some a comma"));
    assert!(why("Feature,Actual\nD,\"1,5\"\n").contains("comma between the columns"));
    assert!(why("Feature,Actual [mm],Nominal [in]\nD,1,2\n").contains("different units"));
    assert!(why("Feature,Actual,Nominal [in]\nD,1,2\n").contains("the measured value names none"));
    assert!(why("Feature,Actual\nD,1\nD,2\n").contains("duplicate_row_key"));
    assert!(why("Feature,Actual\nD,\n").contains("malformed 2 actual"));
    for text in ["", "\n", "\"", ",,,\n", "Feature,Actual\n", "Feature;Actual\nD;1;2;3\n\0;\u{202e};"] {
        let _ = by_headings(text);
    }
    // A workbook with one sheet needs no name of it.
    let mut req = input();
    req.software = Some("S");
    let book = csv::import(&data("csv/in/readings.xlsx"), None, None, false, &req).unwrap();
    assert_eq!(book.transcription.results().len(), 40);
}

/// The map in the documentation and the one in the help are maps, with fields that exist.
#[test]
fn the_maps_that_are_shown_can_be_used() {
    let doc = include_str!("../../../docs/cli/results.md");
    let shown = doc.split("```json").nth(1).unwrap().split("```").next().unwrap();
    assert_eq!(load_user_map_bytes(shown.as_bytes()).unwrap().columns().len(), 3);
    let fields = doc.split("`field` is one of ").nth(1).unwrap().split(". The last").next().unwrap();
    for field in fields.split('`').skip(1).step_by(2) {
        assert!(Field::parse(field).is_some(), "{field}");
    }
    let defs = command_defs().unwrap();
    let help = defs.iter().find(|d| d.id == "import.results_csv").unwrap();
    let member = |v: &fid_canon::CValue, key: &str| match v {
        fid_canon::CValue::Obj(o) => o.get(key).cloned().unwrap(),
        _ => fid_canon::CValue::Null,
    };
    let text = ["properties", "map", "description"].iter().fold(help.params_schema.clone(), |v, key| member(&v, key));
    let text = match text {
        fid_canon::CValue::Str(text) => text,
        _ => String::new(),
    };
    let (from, to) = (text.find('{').unwrap(), text.rfind('}').unwrap());
    assert_eq!(load_user_map_bytes(&text.as_bytes()[from..=to]).unwrap().columns().len(), 2);
}

/// What a reviewer found: numbers that went in as something else than the table says, without a word.
#[test]
fn a_table_never_says_more_than_it_does() {
    let of = |text: &str| by_headings(text).unwrap();
    let why = |text: &str| by_headings(text).unwrap_err();
    let first = |text: &str| of(text).0.remove(0);
    // Numbers with a comma in a table with commas.
    assert!(why("Feature,Actual,LSL,USL\nD,10,01,9,95,10,05\n").contains("line 2 has more cells"));
    // Units that contradict each other, that fill a gap, and that stand above.
    assert!(why("Feature;Actual [mm];Unit\nD;1;inch\n").contains("mm, and the column \"Unit\" has inch"));
    assert_eq!(first("Feature;Actual [mm];Unit\nD;1;\n"), "D - 1 mm - - - NOT_DECIDABLE");
    let (rows, said) = of("Report 7\nUnits;inch\n\nFeature;Actual\nD;1\n");
    assert_eq!(rows, ["D - 1 in - - - NOT_DECIDABLE"]);
    assert!(said.contains("the unit inch from the lines above") && said.contains("lines_not_read: 2 above"), "{said}");
    assert!(why("Units: inch\nFeature;Actual [mm]\nD;1\n").contains("different units"));
    assert_eq!(first("Feature;Istwert [mm];Abweichung [\u{b5}m]\nD;1;5\n"), "D - 1 mm - - - NOT_DECIDABLE");
    // The program of a measurement is not the program that wrote the table.
    assert!(of("Feature;Actual;Program\nD;1;OP20.PRG\n").1.contains("columns_not_read: Program"));
    // Deviations on one side of the nominal, alone, or without a nominal.
    for table in [
        "Nominal;LSL;USL;Actual\nD;20;-0.020;-0.007;19.99",
        "Nominal;USL;Actual\nD;20;0.05;20.01",
        "LSL;USL;Actual\nD;-0.05;0.05;20.01",
    ] {
        let (rows, said) = of(&format!("Feature;{table}\n"));
        assert!(rows[0].ends_with("- - NOT_DECIDABLE") && said.contains("tolerances_not_read"), "{rows:?} {said}");
    }
    assert_eq!(first("Feature;Nominal;USL;Actual\nF;0;0.1;0.05\n"), "F - 0.05 - 0 - 0.1 NOT_DECIDABLE");
    assert_eq!(first("Feature;Nominal;LSL;USL;Actual\nD;0.5;0.1;0.9;0.4\n"), "D - 0.4 - 0.5 0.1 0.9 NOT_DECIDABLE");
    // A part that stands only in the first row of its block.
    assert!(why("Part;Feature;Actual\nS1;A;10\n;B;20\n").contains("malformed 3 part_id"));
    // Sums below the table, and the headings once more.
    let (rows, said) = of("Feature;Actual\nD;1\nMean;1\nFeature;Actual\nE;2\nTotal;2\n");
    assert!(
        rows.len() == 2 && said.contains("2 that sum up others or are remarks, the first in line 3 (Mean)"),
        "{rows:?} {said}"
    );
    assert!(why("Feature;Nominal;Actual\nD;1;2\nFeature;Actual;Nominal\nE;2;1\n").contains("in another order"));
    // A judgement of 1 and 0 is no measured value.
    assert!(why("Feature;Measured diameter;Result\nD;1.5;1\n").contains("no column has measured values"));
    assert_eq!(first("Feature;Istwert;Result\nD;1.5;\n"), "D - 1.5 - - - - NOT_DECIDABLE");
    // Serial numbers and the number of the drawing, words of a status, numbers with a blank.
    assert!(first("Part No;Serial No;Feature;Actual\nX-1;7;D; 1.5\n").starts_with("D 7 1.5 "));
    assert!(first("Merkmal-Nr.;Actual\n5;1.5\n").starts_with("5 - 1.5"));
    for (word, outcome) in [("nicht i.O.", "NONCONFORMS"), ("i. O.", "CONFORMS"), ("In tolerance", "CONFORMS")] {
        assert!(first(&format!("Feature;Actual;Status\nD;1;{word}\n")).ends_with(outcome), "{word}");
    }
    assert!(of("Feature;Actual;Status\nD;1;Nacharbeit\n").1.contains("status_not_known: \"Nacharbeit\" (1)"));
    assert!(why("Feature;Actual\nD 1/2\" UNC;1\n").contains("malformed 2 record"));
    // Every detail of an answer holds 256 characters.
    let long = ["Merkmal;Merkmal-Nr.;Teil;Istwert [mm];Nennma\u{df} [mm];Untere Grenze [mm];Obere Grenze [mm];Bewertung;Datum;Software", "A;1;2;1,5;1;0,5;2;iO;1.1.;S"].join("\n");
    let said = of(&long).1;
    assert!(
        said.lines().all(|l| l.chars().count() < 280) && said.contains("so 1,5 is 1.5") && said.contains("as part"),
        "{said}"
    );
}

/// Many headings of one kind, and many short rows.
#[test]
fn a_hostile_table_ends_soon() {
    let start = std::time::Instant::now();
    for word in ["Min", "Result", "Tol", "Unit", "x"] {
        let table = format!("Feature;Actual{}\n{}", format!(";{word}").repeat(12_000), "D;1\n".repeat(50_000));
        let _ = by_headings(&table);
    }
    let _ = by_headings(&",\n".repeat(500_000));
    assert!(start.elapsed().as_secs() < 30, "{:?}", start.elapsed());
}

/// The second reading by the same reviewer.
#[test]
fn a_table_is_read_as_a_whole() {
    let of = |text: &str| by_headings(text).unwrap();
    let why = |text: &str| by_headings(text).unwrap_err();
    let first = |text: &str| of(text).0.remove(0);
    assert!(why("Feature,Actual,Remark,Operator\nD,10,01,,\n").contains("line 2 has more cells"));
    // Deviations and limits, as all rows show them.
    let limits = |rows: &str| by_headings(&format!("Feature;Nominal;LSL;USL;Actual\n{rows}\n"));
    for rows in ["D;0.5;-0.3;0.3;0.4", "D;1;-0.6;0.6;1.1", "D;20;-0.05;;20", "D;20;;0.05;20\nE;0;0;0.1;0.05"] {
        let (found, said) = limits(rows).unwrap();
        assert!(found[0].contains("- - NOT") && said.contains("tolerances_not_read"), "{rows}: {found:?}");
    }
    let mixed = limits("Bore;10;9.9;10.1;10\nRa;0.8;;1.6;0.9\nHardness;60;25;;61\nPin;10;10.01;10.02;10.015").unwrap();
    assert!(
        mixed.0[0].contains("9.9 10.1") && mixed.0[1].contains("- 1.6") && mixed.0[2].contains("25 -"),
        "{mixed:?}"
    );
    let both = limits("Bore;10;9.9;10.1;10\nSlot;5;-0.02;0.02;5.01").unwrap_err();
    assert!(
        both.contains("in line 3 look like allowed deviations") && both.contains("in line 2 like limits"),
        "{both}"
    );
    for rows in ["D;0;0.05;20.01", "D;0.01;0.03;20.01", "D;-0.05;0.05;20.01"] {
        let (found, said) = of(&format!("Feature;LSL;USL;Actual\n{rows}\n"));
        assert!(found[0].contains("- - - NOT") && said.contains("tolerances_not_read"), "{rows}: {found:?}");
    }
    // Units above the table, those of angles, and one unit in two spellings.
    for above in ["Units (inch)", "Units = inch", "Dimensions in inch", "Units;inch"] {
        assert!(first(&format!("{above}\nFeature;Actual\nD;1\n")).starts_with("D - 1 in "), "{above}");
    }
    let (rows, _) = of("Units: mm\nFeature;Actual\nD;1\nAngle 1;90.1\n");
    assert!(rows[0].contains("1 mm") && rows[1].contains("90.1 - "), "{rows:?}");
    let (rows, _) = of("Feature;Actual [mm];Unit\nD;1;mm\nA;90;deg\nF;5;N\nE;2;\n");
    let units: Vec<&str> = rows.iter().map(|r| r.split(' ').nth(3).unwrap()).collect();
    assert_eq!(units, ["mm", "deg", "N", "mm"]);
    assert!(by_headings("Feature;Actual [inch];Unit\nD;1;in\n").is_ok());
    assert!(by_headings("Feature;Actual [mm];Nominal [inch]\nD;1;1\n").is_err());
    // Rows that sum up, and characteristics that are called like them.
    let table = "Balloon;Characteristic;Serial;Nominal;Actual;Status\n1;Total;7;10;10.1;NOK\n2;Range;7;1;1;OK\n";
    assert_eq!(of(table).0.len(), 2);
    assert_eq!(of("Feature;Part;Actual\nA;1;10\nA;Mean;10.1\nStdDev;;0.1\n").0.len(), 1);
    // The part from the column that has it.
    assert!(first("Part No;Serial No;Feature;Actual\n7;;D;1\n").starts_with("D 7 1 "));
    assert!(first("Sample;Serial No;Feature;Actual\n1;S7;D;1\n").starts_with("D S7 1 "));
    // A feature and what of it was measured.
    let (rows, said) = of("Feature;Axis;Actual\nCIR1;X;1\nCIR1;Y;2\nPLN1;;3\n");
    let names: Vec<&str> = rows.iter().map(|r| r.split(" - ").next().unwrap()).collect();
    assert_eq!(names, ["CIR1 X", "CIR1 Y", "PLN1"]);
    assert!(said.contains("\"Feature\" and \"Axis\" together name the characteristic"), "{said}");
    assert!(first("Feature;Characteristic;Actual\nCIR1;D;1\n").starts_with("CIR1 D - 1"));
    assert!(first("5. Char No.;9. Results\n5;1.5\n").starts_with("5 - 1.5"));
    assert!(first("Dim;Mesur\u{e9}\nD;1.5\n").starts_with("D - 1.5"));
    assert!(first("Feature;Actual;Status\nD;1;OK?\n").ends_with("NOT_DECIDABLE"));
}

/// The last pass of the same reviewer.
#[test]
fn a_table_with_blocks_and_remarks() {
    let of = |text: &str| by_headings(text).unwrap();
    let why = |text: &str| by_headings(text).unwrap_err();
    let block = "Feature;Characteristic;Nominal;Actual\nCircle 1;Diameter;10;10.01\n;Roundness;0;0.01\n";
    assert!(why(block).contains("malformed 3 feature"));
    let (rows, said) = of("Feature;LSL;USL;Actual\nBore;-0.05;0.05;20.01\nFlatness;0;0.05;0.01\n");
    assert!(rows[0].ends_with("- - - NOT_DECIDABLE") && said.contains("tolerances_not_read"), "{rows:?}");
    assert!(why("Feature,Actual,Remark\nD,10,01\n").contains("can be the decimals of"));
    // Nobody can tell a comma too many from a decimal comma whose digits are missing.
    assert!(why("Characteristic,Nominal,Actual\nA,10,10.01,\n").contains("more cells than there are headings"));
    let (rows, said) = of("Feature;Nominal;Lower limit;Upper limit;Actual\nB;10;-0.1;0.1;10\nC;0.2;-0.2;0.2;0.3\n");
    assert!(rows.iter().all(|r| r.contains("- - NOT")) && said.contains("tolerances_not_read"), "{rows:?}");
    let (rows, said) = of("Feature;Actual\nB;10\nInspector: Ada;\n");
    assert!(rows.len() == 1 && said.contains("line 3 (Inspector: Ada)"), "{said}");
    let unit = |table: &str| of(table).0.remove(0).contains(" mm ");
    assert!(unit("Feature;Actual [mm]\nRectangle width;5\n") && unit("Feature;Actual [mm]\nRechtwinkligkeit;0.1\n"));
    assert!(
        !unit("Units: mm\nFeature;Axis;Actual\nAngle 1;A;90.1\n")
            && !unit("Units: mm\nFeature;Actual\nKegelwinkel;30\n")
    );
}

/// How a table is shown before it is stored: its reading and the rows.
fn shown(bytes: &[u8]) -> std::result::Result<fid_io_res::exchange::Shown, Error> {
    let mut req = input();
    req.software = Some("S");
    Ok(csv::import(bytes, None, None, false, &req)?.shown.unwrap())
}

#[test]
fn what_is_shown_is_what_is_stored() {
    let mut req = input();
    req.software = Some("S");
    let text = "Shop 7\nMerkmal;Teil;Soll;UTG;OTG;Ist [mm];Bem;Status\nD1;1;10;9,95;10,05;10,012;x;iO\n\
                D2;1;5;4,9;5,1;5,0;;iO\nL1;1;20;19;21;20;;iO\nL2;1;8;7,975;8,025;8,031;;niO\nL3;1;3;2;4;3;;iO\n";
    let first = csv::import(text.as_bytes(), None, None, false, &req).unwrap();
    let seen = first.shown.as_ref().unwrap();
    let reading = seen.reading.to_string();
    for part in ["separator=semicolon", "decimal=comma", "characteristic=1", "part=2", "actual=6", "all=mm"] {
        assert!(reading.contains(part), "{reading}");
    }
    assert_eq!(seen.rows.len(), 3, "{:?}", seen.rows);
    let most = &seen.most.as_ref().unwrap().1;
    assert_eq!(seen.rows[0], "line 3: D1, part 1: measured 10.012 mm, nominal 10, limits 9.95 to 10.05, status iO");
    // The value furthest from its nominal is outside its limits here.
    assert!(most.starts_with("line 6: L2") && most.contains("8.031"), "{most}");

    let by = fid_io_res::csv::reading::Reading::parse(&reading).unwrap();
    let second = csv::read(text.as_bytes(), csv::How::Reading(&by), None, false, &req).unwrap();
    assert!(second.shown.is_none());
    assert_eq!(second.transcription.to_canonical_json(), first.transcription.to_canonical_json());

    // One digit is another file.
    let other = text.replace("10,012", "10,013");
    let e = csv::read(other.as_bytes(), csv::How::Reading(&by), None, false, &req).unwrap_err();
    assert_eq!(e.code, "reading_of_another_file");
    // Without the mark of the file it is a map for these headings.
    let any = fid_io_res::csv::reading::Reading { file: None, ..by.clone() };
    csv::read(other.as_bytes(), csv::How::Reading(&any), None, false, &req).unwrap();
    // A reading that a person changed is the one that is offered for the next table with these headings.
    let own = fid_io_res::csv::reading::Reading::parse(&reading.replace("upper=5,", "")).unwrap();
    let earlier = [own.clone(), by.clone()];
    let next = csv::read(other.as_bytes(), csv::How::Show(&earlier), None, false, &req).unwrap();
    assert_eq!(next.warnings[0].0, "read_as_before");
    let next = next.shown.unwrap().reading;
    assert!(next.same_way(&own) && next.file != own.file);
    // Also one with headings that nobody knows.
    let strange = other.replace("Ist [mm]", "Wert X");
    assert_eq!(shown(strange.as_bytes()).unwrap_err().code, "headings_not_recognised");
    let mark = shown(strange.replace("Wert X", "Ist").as_bytes()).unwrap().reading.headings;
    assert_ne!(mark, by.headings);
}

#[test]
fn a_spreadsheet_that_changed_a_typed_number_is_refused() {
    let req = Input { software: Some("S"), ..input() };
    let map = fid_io_res::csv::map::load_user_map_bytes(
        br#"{"schema":"colmap@1","id":"t.t","version":"1.0.0","layout":"long","dialect":{"delimiter":"semicolon","decimal_mark":",","header":true,"quote":"rfc4180","encoding":"utf-8"},"columns":[{"field":"characteristic_name","header":"Merkmal","required":true},{"field":"actual","header":"Istwert [mm]","required":true}]}"#,
    )
    .unwrap();
    for map in [None, Some(&map)] {
        let read = |name: &str| csv::import(&data(&format!("csv/in/{name}")), map, None, false, &req);
        assert_eq!(read("typed_right.xlsx").unwrap().transcription.results().len(), 2);
        for name in ["typed_day.xlsx", "typed_own_day.xlsx", "typed_duration.xlsx"] {
            let e = read(name).unwrap_err();
            assert_eq!((e.code, e.at.as_str()), ("date_in_a_column_of_numbers", "Data!B3"), "{name}");
            assert!(e.column.contains("Istwert [mm]"), "{e:?}");
        }
        assert_eq!(read("typed_comma.xlsx").unwrap_err().code, "comma_beside_numbers");
    }
}

#[test]
fn a_row_that_cannot_be_right_is_refused_also_with_a_map() {
    let req = Input { software: Some("S"), ..input() };
    let map = |delimiter: &str| {
        let columns: Vec<String> = [("characteristic_name", 0), ("lower_limit", 1), ("upper_limit", 2), ("actual", 3)]
            .iter()
            .map(|(f, i)| format!(r#"{{"field":"{f}","index":{i},"required":true}}"#))
            .collect();
        let text = format!(
            r#"{{"schema":"colmap@1","id":"t.t","version":"1.0.0","layout":"long","dialect":{{"delimiter":"{delimiter}","decimal_mark":".","header":true,"quote":"rfc4180","encoding":"utf-8"}},"columns":[{}]}}"#,
            columns.join(",")
        );
        fid_io_res::csv::map::load_user_map_bytes(text.as_bytes()).unwrap()
    };
    let (comma, semicolon) = (map("comma"), map("semicolon"));
    let why = |text: &str, map| {
        let e = csv::import(text.as_bytes(), map, None, false, &req).unwrap_err();
        format!("{} {} {}", e.code, e.at, e.column)
    };
    let wide = "Feature,LSL,USL,Actual\nD,9.95,10.05,10,01\n";
    assert_eq!(why(wide, Some(&comma)), "malformed 2 more_cells_than_headings");
    assert!(why(wide, None).contains("more cells than there are headings"));
    let turned = "Feature;LSL;USL;Actual\nD;10.05;9.95;10.01\n";
    for map in [Some(&semicolon), None] {
        assert!(
            why(turned, map).starts_with("limits_reversed 2 the lower limit 10.05 is above"),
            "{}",
            why(turned, map)
        );
    }
    // Left out by the caller's wish, and named.
    let batch = csv::import(format!("{turned}E;1;2;1.5\n").as_bytes(), None, None, true, &req).unwrap();
    assert_eq!((batch.transcription.results().len(), batch.dropped.len()), (1, 1));
}

#[test]
fn a_comma_that_can_be_a_decimal_mark_is_refused() {
    for text in [
        "Characteristic,Actual,Nominal\nBore,10,01\n",
        "Feature,Nominal,Actual\nBore,10,5\nPin,9,95\n",
        "Feature,Actual,Remark\nD,10,01\n",
    ] {
        let e = shown(text.as_bytes()).unwrap_err();
        assert!(e.code == "headings_unclear" && e.column.contains("can be the decimals of"), "{text}: {e:?}");
    }
    shown(b"Feature,Nominal,Actual\nBore,10.0,10.5\nPin,9,95\n").unwrap();
}

#[test]
fn limits_without_a_nominal_are_not_guessed_from_one_value() {
    let of = |text: &str| by_headings(text).unwrap();
    // A flatness far out of tolerance says nothing about the limits of the bore.
    let (rows, _) =
        of("Characteristic;LSL;USL;Actual [mm];Status\nBore D1;9.95;10.05;10.08;NOK\nFlatness A;;0.02;0.21;NOK\n");
    assert!(rows[0].contains("9.95 10.05") && rows[1].contains("- - 0.02"), "{rows:?}");
    let (rows, said) = of("Feature;LSL;USL;Actual\nWall;-0.05;0.05;0.30\n");
    assert!(rows[0].contains("- - - NOT") && said.contains("tolerances_not_read"), "{rows:?} {said}");
    let (rows, _) = of("Feature;LSL;USL;Actual\nOffset;-0.05;0.05;0.02\n");
    assert!(rows[0].contains("-0.05 0.05"), "{rows:?}");
}

#[test]
fn a_unit_above_the_table_and_two_values() {
    let (rows, _) = by_headings("Units: mm\nFeature;Actual\nD;1\nAxis A;30.1\nB-Achse;12\nAxis X;4\n").unwrap();
    let units: Vec<_> = rows.iter().map(|r| r.contains(" mm ")).collect();
    assert_eq!(units, [true, false, false, true], "{rows:?}");
    let e = by_headings("Feature;Value;Measured diameter\nD;1;2.5\n").unwrap_err();
    assert!(e.contains("\"Value\" and \"Measured diameter\" both look like"), "{e}");
    let (_, said) = by_headings("Feature;Actual;Measured by\nD;1.234;Ada\n").unwrap();
    assert!(said.contains("1.234 is 1.234, not a number of thousands"), "{said}");
}

/// An earlier reading says which column is what. What the new table says of itself is never overruled by it.
#[test]
fn an_earlier_reading_does_not_speak_for_another_table() {
    let req = Input { software: Some("S"), ..input() };
    let head = "Feature;LSL;USL;Actual";
    let first = format!("Units: mm\n{head}\nBore;9.95;10.05;10.01\n");
    let earlier = [shown(first.as_bytes()).unwrap().reading];
    let of = |text: &str| csv::read(text.as_bytes(), csv::How::Show(&earlier), None, false, &req);
    let inch = of(&format!("Units: inch\n{head}\nBore;0.390;0.396;0.394\n")).unwrap().shown.unwrap();
    assert!(inch.reading.to_string().ends_with("all=inch") && inch.rows[0].contains("0.394 in,"), "{inch:?}");
    let none = of(&format!("{head}\nBore;9.95;10.05;10.01\n")).unwrap().shown.unwrap();
    assert!(none.reading.all.is_none() && none.rows[0].contains("without a unit"), "{none:?}");
    let comma = of(&format!("Units: mm\n{head}\nBore;9,95;10,05;10,01\n")).unwrap().shown.unwrap();
    assert!(comma.rows[0].contains("measured 10.01 mm, limits 9.95 to 10.05"), "{comma:?}");
    let deviations = of(&format!("Units: mm\n{head}\nBore;-0.05;0.05;10.01\n")).unwrap();
    assert!(deviations.warnings.iter().any(|w| w.0 == "tolerances_not_read"), "{:?}", deviations.warnings);
    assert!(deviations.shown.unwrap().rows[0].contains("no limits"));

    let earlier = [shown(b"Characteristic,Actual,Nominal\nBore,10.01,10.0\n").unwrap().reading];
    let split = csv::read(b"Characteristic,Actual,Nominal\nBore,10,01\n", csv::How::Show(&earlier), None, false, &req);
    assert_eq!(split.unwrap_err().code, "headings_unclear");
    // Headings that nobody knows are known from an earlier reading, and the rest is judged all the same.
    let strange = "Pos;Wert X [mm]\nA;10,5\n";
    let mark = earlier[0].headings.clone();
    let probe = shown(strange.replace("Pos", "Merkmal").replace("Wert X", "Ist").as_bytes()).unwrap().reading;
    assert_ne!(probe.headings, mark);
}

#[test]
fn a_table_that_changes_its_unit_or_its_marks_is_refused() {
    let why = |text: &str| by_headings(text).unwrap_err();
    let text = "Units: mm\nFeature;Actual\nA;10\nB;11\nC;12\nNote: x\nUnits: inch\nFeature;Actual\nD;0.4\n";
    assert!(why(text).contains("7 the table names the unit inch here"), "{}", why(text));
    let same = text.replace("inch", "millimeter");
    assert_eq!(by_headings(&same).unwrap().0.len(), 4);
    assert!(why("Characteristic,Nominal,Actual,Comment\nBore,10.00,10,01,\n").contains("more cells"));
    let req = Input { software: Some("S"), ..input() };
    let reading = shown(b"Characteristic,Actual,Nominal\nBore,10.01,10.0\n").unwrap().reading;
    let any = fid_io_res::csv::reading::Reading { file: None, ..reading };
    let e = csv::read(b"Characteristic,Actual,Nominal\nBore,10,01,,\n", csv::How::Reading(&any), None, false, &req);
    assert_eq!(e.unwrap_err().column, "more_cells_than_headings");
}

#[test]
fn what_turns_gets_no_length() {
    let rows = "Angle 1;1\nAng 1;1\nANG1;1\nDrehachse C;1\nWinkelma\u{df} 1;1\nTilt;1\nAxis A;1\nD1;1\nRechtwinkligkeit;1\nRectangle;1\n";
    let (read, _) = by_headings(&format!("Units: mm\nFeature;Actual\n{rows}")).unwrap();
    let with: Vec<_> = read.iter().filter(|r| r.contains(" mm ")).map(|r| r.split(" - ").next().unwrap()).collect();
    assert_eq!(with, ["D1", "Rechtwinkligkeit", "Rectangle"], "{read:?}");
    let (read, _) = by_headings("Units: mm\nFeature ID;Actual\nAngle 1;30.5\n").unwrap();
    assert!(!read[0].contains("mm"), "{read:?}");
    let (read, _) = by_headings("Units: mm\nFeature;Axis;Actual\nCYL1;A;45.0\nCYL1;X;4.0\n").unwrap();
    assert!(!read[0].contains("mm") && read[1].contains("mm"), "{read:?}");
    // A unit of angle in the heading is that of an angle.
    let (read, _) = by_headings("Characteristic;Actual [deg]\nAngle 1;45.0\n").unwrap();
    assert!(read[0].contains("deg"), "{read:?}");
    // The caller's length is not for an angle either.
    let req = Input { software: Some("S"), unit: Some("mm"), ..input() };
    let batch = csv::import(b"Feature;Actual\nAxis A;45\nD1;10\n", None, None, false, &req).unwrap();
    let units: Vec<_> = batch.transcription.results().iter().map(|r| r.unit().map(|u| u.escaped())).collect();
    assert_eq!((units, batch.units_filled), (vec![None, Some("mm".to_owned())], Some(1)));
}

#[test]
fn cells_of_a_workbook_that_are_no_numbers() {
    let req = Input { software: Some("S"), ..input() };
    let of = |name: &str| csv::import(&data(&format!("csv/in/{name}")), None, None, false, &req);
    let truth = of("typed_true.xlsx").unwrap_err();
    assert_eq!((truth.code, truth.at.as_str()), ("malformed", "Data!B3"));
    assert_eq!(of("typed_year.xlsx").unwrap_err().code, "date_in_a_column_of_numbers");
    assert_eq!(of("typed_name.xlsx").unwrap_err().at, "Data!A3");
    assert!(of("typed_marks.xlsx").unwrap_err().column.contains("decimal point and some a comma"));
    // The same cells on two sheets are two readings.
    let sheet = |name: &str| csv::import(&data("csv/in/two_sheets.xlsx"), None, Some(name), false, &req).unwrap();
    let a = sheet("A").shown.unwrap().reading;
    assert_eq!(a.headings, sheet("B").shown.unwrap().reading.headings);
    let e = csv::read(&data("csv/in/two_sheets.xlsx"), csv::How::Reading(&a), Some("B"), false, &req).unwrap_err();
    assert_eq!(e.code, "reading_of_another_file");
}

/// What the second review found: what is shown with a unit is stored with it, and no unit goes unseen.
#[test]
fn a_unit_is_shown_as_it_is_stored() {
    let req = Input { unit: Some("mm"), software: Some("S"), ..input() };
    let batch =
        csv::import(b"Feature;Actual\nBore;10.01\nAxis A;45\nRotation Z;30\n", None, None, false, &req).unwrap();
    let rows = batch.shown.unwrap().rows;
    assert!(rows[0].contains("10.01 mm") && rows[1].contains("45 without a unit"), "{rows:?}");
    assert!(rows[2].contains("30 without a unit"), "{rows:?}");
    // The axis in a column of its own.
    let batch = csv::import(b"Feature;Axis;Actual\nCIR1;X;1\nCIR1;A;45\n", None, None, false, &req).unwrap();
    let units: Vec<_> = batch.transcription.results().iter().map(|r| r.unit().map(|u| u.escaped())).collect();
    assert_eq!(units, [Some("mm".to_owned()), None]);

    let table = |line: &str| format!("Units: mm\nFeature;Actual\nA;1.5\n{line}\nD;0.4\n");
    for line in [
        "Units: inches (all)",
        "Note: next in inch not mm",
        "Note: next block in inch",
        "Units;inch",
        "Note: mm above, inch below",
    ] {
        for skip in [false, true] {
            let e = csv::import(table(line).as_bytes(), None, None, skip, &shop()).unwrap_err();
            assert!(e.code == "headings_unclear" && e.at == "4" && e.column.contains("inch"), "{line}: {e:?}");
        }
    }
    csv::import(table("Note: all in mm").as_bytes(), None, None, false, &shop()).unwrap();
    let e = by_headings("Units: inch\nUnits: mm\nFeature;Actual\nA;1.5\n").unwrap_err();
    assert!(e.contains("line 1 names the unit inch and line 2 the unit mm"), "{e}");
}

/// Limits that the earlier import did not read are named.
#[test]
fn limits_left_out_before_are_named() {
    let read =
        |text: &str, earlier: &[_]| csv::read(text.as_bytes(), csv::How::Show(earlier), None, false, &shop()).unwrap();
    let head = "Feature;LSL;USL;Actual\n";
    let first = read(&format!("{head}Bore;-0.05;0.05;10.01\n"), &[]).shown.unwrap().reading;
    let next = read(&format!("{head}Bore;9.95;10.05;10.08\n"), &[first]);
    let said = format!("{:?}", next.warnings);
    assert!(said.contains("limits_not_read") && said.contains("column 2 and 3"), "{said}");
}

fn shop() -> Input<'static> {
    Input { software: Some("S"), ..input() }
}

/// What the third review found: a remark about something else is no unit, and lengths keep theirs.
#[test]
fn remarks_and_lengths_are_not_taken_for_others() {
    let read = |text: &str| csv::import(text.as_bytes(), None, None, false, &shop());
    for line in ["Datum: 1.1. um 10:00", "Surface: Ra 0.8 \u{b5}m", "Note: mil piezas", "Probe: 3 mm"] {
        for unit in ["mm", "inch"] {
            read(&format!("Units: {unit}\nFeature;Actual\nA;1.5\n{line}\nD;0.4\n")).unwrap();
        }
    }
    let table = "Units: deg\nUnits: mm\nFeature;Actual\nCone diameter;1\nRotation axis position;2\nTaper length;3\n\
                 Angularity;0.1\nTaper;4\n";
    let batch = read(table).unwrap();
    let units: Vec<_> = batch.transcription.results().iter().map(|r| r.unit().map(|u| u.escaped())).collect();
    let mm = || Some("mm".to_owned());
    assert_eq!(units, [mm(), mm(), mm(), mm(), None]);
    assert!(format!("{:?}", batch.warnings).contains("angles by their names"), "{:?}", batch.warnings);
}

/// A table that alone would be refused says so if an earlier import helps it.
#[test]
fn an_earlier_reading_does_not_hide_a_doubt() {
    let read = |text: &str, earlier: &[_]| csv::read(text.as_bytes(), csv::How::Show(earlier), None, false, &shop());
    let head = "Feature;LSL;USL;Actual\n";
    let first = read(&format!("{head}Bore;-0.05;0.05;10.01\n"), &[]).unwrap().shown.unwrap().reading;
    let both = format!("{head}Bore;9.95;10.05;10.08\nPin;-0.05;0.05;5.01\n");
    assert!(read(&both, &[]).is_err());
    let said = format!("{:?}", read(&both, &[first]).unwrap().warnings);
    assert!(said.contains("this table would be refused") && said.contains("allowed deviations"), "{said}");
}

#[test]
fn a_remark_in_micrometres_is_seen() {
    let table = "Units: mm\nFeature;Actual\nA;1.5\nNote: next values in \u{b5}m\nD;0.4\n";
    assert_eq!(csv::import(table.as_bytes(), None, None, false, &shop()).unwrap_err().code, "headings_unclear");
}

/// A name that can be an angle or a length says which unit it takes.
#[test]
fn names_that_can_be_angles_say_their_unit() {
    let said = |text: &str, input: &Input<'_>| {
        let batch = csv::import(text.as_bytes(), None, None, false, input).unwrap();
        batch.warnings.into_iter().filter(|(code, _)| *code == "angle_or_length").map(|(_, t)| t).collect::<Vec<_>>()
    };
    let table =
        "Feature;Part;Actual [mm]\nBore;1;10\nPitch;1;1.5\nPhi;1;30\nCYL1 A;1;90.1\nBore A length;1;3\nPitch;2;1.6\n";
    let all = said(table, &shop());
    assert_eq!(all.len(), 3, "{all:?}");
    assert!(all.iter().any(|t| t.starts_with("Pitch in line 3 takes mm, the unit of the table.")), "{all:?}");
    // Also a unit that the caller gives, and none if the row has its own.
    let given = Input { unit: Some("mm"), ..shop() };
    assert_eq!(said("Feature;Actual\nPhi;30\n", &given).len(), 1);
    assert!(said("Feature;Actual;Unit\nPhi;30;deg\nPitch;1.5;mm\n", &shop()).is_empty());
}

fn typed(name: &str) -> std::result::Result<Batch, Error> {
    csv::import(&data(&format!("csv/in/{name}")), None, None, false, &shop())
}
fn notes(batch: &Batch, code: &str) -> Vec<String> {
    batch.warnings.iter().filter(|(c, _)| *c == code).map(|(_, t)| t.clone()).collect()
}

/// The outside review: a workbook stores binary numbers, and a person sees others.
#[test]
fn numbers_of_a_workbook_are_those_that_it_shows() {
    let batch = typed("typed_binary.xlsx").unwrap();
    let values: Vec<_> = batch.transcription.results().iter().map(|r| r.value().escaped()).collect();
    assert_eq!(values, ["9.95", "0.3", "0.01"]);
    let said = notes(&batch, "numbers_as_shown");
    assert!(said.len() == 1 && said[0].contains("3 numbers") && said[0].contains("9.949999999999999 in"), "{said:?}");
    assert!(notes(&typed("typed_right.xlsx").unwrap(), "numbers_as_shown").is_empty());
}

#[test]
fn what_a_workbook_hides_or_shows_otherwise_is_said() {
    let batch = typed("typed_hidden.xlsx").unwrap();
    let hidden = notes(&batch, "hidden_cells").join("; ");
    assert!(hidden.contains("the first is row 3") && hidden.contains("the first at B1"), "{hidden}");
    let formats = notes(&batch, "cell_format");
    assert!(
        formats.len() == 1 && formats[0].contains("1 numbers") && formats[0].contains("100 times the number"),
        "{formats:?}"
    );
    assert_eq!(typed("typed_inch.xlsx").unwrap_err().code, "unit_in_format");
}

#[test]
fn a_part_before_the_value_can_be_the_whole_number() {
    let e = by_headings("Characteristic,Part,Actual\nBore,10,01\n").unwrap_err();
    assert!(e.contains("\"Part\" in front of \"Actual\""), "{e}");
    for split in ["Dev,-10,01", "Dev2,+0,5", "Bore,10,01 mm"] {
        let e = by_headings(&format!("Characteristic,Part,Actual [mm]\n{split}\n")).unwrap_err();
        assert!(e.contains("\"Part\" in front of \"Actual [mm]\""), "{split}: {e}");
    }
    // Whole numbers are ordinary values too: that they can be decimals stands beside them.
    let (rows, said) = by_headings("Characteristic,Part,Actual,Unit\nHardness,1,45,HRC\n").unwrap();
    assert!(rows[0].contains("45 HRC") && said.contains("If 1,45 is one number"), "{rows:?} {said}");
    by_headings("Characteristic,Part,Actual\nBore,10,1.0\n").unwrap();
    by_headings("Characteristic;Part;Actual\nBore;10;1\n").unwrap();
    by_headings("Char no,Actual\n5,10\n").unwrap();
}

#[test]
fn units_of_a_column_are_counted_read_and_shown() {
    let mut text = "Feature;Actual;Unit\n".to_owned();
    for i in 0..9 {
        text.push_str(&format!("M{i};1.5;mm\n"));
    }
    text.push_str("N;1.5;MM\nO;0.5;Inches\nP;8;micron\nQ;1;Millimeter\nR;30;N\u{b7}m\n");
    let batch = csv::import(text.as_bytes(), None, None, false, &shop()).unwrap();
    assert_eq!(notes(&batch, "units_read_as"), ["Inches as in, MM as mm, Millimeter as mm, micron as um"]);
    let shown = batch.shown.unwrap();
    assert_eq!(exchange_units(&shown).unwrap(), "units: mm 11, N\u{b7}m 1, in 1, um 1");
    let rows = fid_io_res::exchange::Shown::with(shown.rows, shown.most, &shown.units);
    for part in ["O: measured 0.5 in", "P: measured 8 um", "R: measured 30 N\u{b7}m"] {
        assert!(rows.iter().any(|r| r.contains(part)), "{part}: {rows:?}");
    }
    // Nearly a length is a mistake, any other word is the unit of somebody.
    for wrong in ["mmm", "inhc", "inchs", "Milimeter", "degre"] {
        let e = by_headings(&format!("Feature;Actual;Unit\nA;1;mm\nB;2;{wrong}\n")).unwrap_err();
        assert!(e.contains("unit_unknown 3"), "{wrong}: {e}");
    }
    for known in ["N.m", "Nmm", "HV10", "GPa", "deg C", "mm^2", "mm/m", "Shore A", "\u{3a9}", "cm", "um", "nm", "km"] {
        let (rows, said) = by_headings(&format!("Feature;Actual;Unit\nB;2;{known}\n")).unwrap();
        assert!(
            rows[0].contains(&format!("2 {known} ")) && !said.contains("units_not_known"),
            "{known}: {rows:?} {said}"
        );
    }
    for none in ["none", "n/a", "-"] {
        let (rows, said) = by_headings(&format!("Feature;Actual [mm];Unit\nB;2;{none}\nC;2;[mm]\n")).unwrap();
        assert!(rows[0].starts_with("B - 2 - ") && rows[1].contains("2 mm"), "{none}: {rows:?}");
        assert!(said.contains("unit_not_stated"), "{said}");
    }
    let (rows, said) = by_headings("Feature;Actual;Unit\nB;2;widgets\n").unwrap();
    assert!(rows[0].contains("2 widgets") && said.contains("widgets: not known as units"), "{said}");
}
fn exchange_units(shown: &fid_io_res::exchange::Shown) -> Option<String> {
    fid_io_res::exchange::units_line(&shown.units)
}

#[test]
fn angles_without_a_unit_are_named_wherever_they_stand() {
    let mut text = "Units: mm\nFeature;Actual\n".to_owned();
    for i in 0..20 {
        text.push_str(&format!("M{i};1.5\n"));
    }
    text.push_str("Angle 7;30\nCYL1 RX;1\nHole B;2\nTheta1;3\n");
    let batch = csv::import(text.as_bytes(), None, None, false, &shop()).unwrap();
    assert_eq!(notes(&batch, "angle_without_unit"), ["Angle 7"]);
    let named = notes(&batch, "angle_or_length");
    assert!(named.len() == 2 && named[0].starts_with("CYL1 RX in line 24 takes mm"), "{named:?}");
    let given = Input { unit: Some("mm"), ..shop() };
    let batch = csv::import(b"Feature;Actual\nPhi;30\n", None, None, false, &given).unwrap();
    assert!(notes(&batch, "angle_or_length")[0].contains("the unit that you gave"));
}

#[test]
fn a_line_about_units_that_is_not_read_is_quoted() {
    let text = "All dimensions in inches unless noted\nFeature;Actual\nA;1.5\n";
    let batch = csv::import(text.as_bytes(), None, None, false, &shop()).unwrap();
    let said = notes(&batch, "lines_not_read").join("; ");
    assert!(said.contains("\"All dimensions in inches unless noted\" in line 1 names a unit"), "{said}");
}

/// The tables that the CSV export of a report writes.
#[test]
fn tables_of_our_own_reports_can_be_read_again() {
    let (rows, _) = by_headings(
        "Characteristic,Value,Nominal,Deviation,Limits\n\"Bore, part 1\",5.01 mm,5 mm,0.01 mm,\"min 4.95 mm, max 5.05 mm\"\n\
         \"Offset, part 1\",'-0.02 mm,0 mm,'-0.02 mm,none\n\"Flat, part 1\",0.017 mm,none,no nominal,max 0.03 mm\n",
    )
    .unwrap();
    assert!(rows[0].starts_with("Bore, part 1 - 5.01 mm") && rows[1].contains("-0.02 mm"), "{rows:?}");
    let (rows, _) = by_headings(
        "Characteristic ID,Name,Nominal [mm],Lower Limit [mm],Upper Limit [mm],Stage 1 ID,Stage 1 Measured [mm]\n\
         C1,Bore,5.00,4.95,5.05,x,5.01\n",
    )
    .unwrap();
    assert!(rows[0].contains("5.01 mm") && rows[0].contains("4.95") && rows[0].contains("5.05"), "{rows:?}");
    // The unit beside a number is that of its row, or the row is refused.
    let e = by_headings("Feature;Nominal;Actual [mm]\nA;0.394 in;10\n").unwrap_err();
    assert!(e.contains("unit_in_cell"), "{e}");
    let e = by_headings("Feature;Nominal;Actual\nA;10 mm;10\n").unwrap_err();
    assert!(e.contains("unit_in_cell"), "{e}");
}

/// The review of the fixes: a unit or an apostrophe in the cell hides no allowed deviation.
#[test]
fn deviations_with_a_unit_in_their_cells_are_no_limits() {
    let head = "Characteristic;Part;Nominal;Lower limit;Upper limit;Actual";
    for row in [
        "10 mm;-0.05 mm;0.05 mm;10.01 mm",
        "10 mm;'-0.05 mm;'+0.05 mm;10.01 mm",
        "10 mm;0 mm;0.05 mm;10.01 mm",
        ";-0.05 mm;0.05 mm;10.01 mm",
        "10;'-0.05;'+0.05;10.01",
    ] {
        let (rows, said) = by_headings(&format!("{head}\nBore;1;{row}\n")).unwrap();
        assert!(said.contains("tolerances_not_read") && !rows[0].contains("0.05"), "{row}: {rows:?}");
    }
    let (rows, _) = by_headings(&format!("{head}\nBore;1;10 mm;9.95 mm;10.05 mm;10.01 mm\n")).unwrap();
    assert!(rows[0].contains("9.95") && rows[0].contains("10.05"), "{rows:?}");
    // One row has a nominal and the other does not.
    let e = by_headings(&format!("{head}\nBore;1;10;9.95;10.05;10.01\nPin;1;;-0.05;0.05;10.01\n")).unwrap_err();
    assert!(e.contains("in line 3 look like allowed deviations"), "{e}");
    by_headings(&format!("{head}\nBore;1;10;9.95;10.05;10.01\nOffset;1;;-0.05;0.05;0.06\n")).unwrap();
    // Exponents, and the hint on thousands.
    let (rows, _) = by_headings("Feature;Actual\nA;3e-5 mm\n").unwrap();
    assert!(rows[0].contains("3e-5 mm"), "{rows:?}");
    let (_, said) = by_headings("Feature;Actual\nA;1,234 mm\n").unwrap();
    assert!(said.contains("not a number of thousands"), "{said}");
}

#[test]
fn numbers_of_parts_keep_their_digits() {
    let batch = typed("typed_serial.xlsx").unwrap();
    let parts: Vec<_> = batch.transcription.results().iter().map(|r| r.part().unwrap().escaped()).collect();
    assert_eq!(parts, ["1234567890123451", "1234567890123449"]);
}

#[test]
fn every_format_that_shows_more_is_named_or_refused() {
    assert_eq!(notes(&typed("typed_formats.xlsx").unwrap(), "cell_format").len(), 2);
    for name in ["typed_bracket.xlsx", "typed_degrees.xlsx", "typed_sign.xlsx"] {
        assert_eq!(typed(name).unwrap_err().code, "unit_in_format", "{name}");
    }
    // The unit of the caller counts too.
    let given = Input { unit: Some("mm"), ..shop() };
    let e = csv::import(&data("csv/in/typed_given.xlsx"), None, None, false, &given).unwrap_err();
    assert_eq!(e.code, "unit_in_format");
    assert_eq!(typed("typed_percent.xlsx").unwrap_err().code, "unit_in_format");
    assert!(notes(&typed("typed_percent_text.xlsx").unwrap(), "cell_format").is_empty());
}

#[test]
fn a_name_is_that_of_the_characteristic_only_beside_its_number() {
    let (rows, _) = by_headings("Characteristic;Part;Actual [mm];Name\nBore;1;5;Miller\n").unwrap();
    assert!(rows[0].starts_with("Bore 1 5 mm"), "{rows:?}");
    let batch = csv::import(b"Char No;Part;Actual [mm];Name\n1;1;5;Miller\n", None, None, false, &shop()).unwrap();
    assert!(!batch.shown.unwrap().rows[0].contains("Miller"));
}

/// The second look at the same: no way around the judgement of the limits.
#[test]
fn no_reading_stores_deviations_as_limits() {
    let head = "Characteristic;Part;Nominal;Lower limit;Upper limit;Actual [mm]";
    let table = |rows: &str| format!("{head}\n{rows}\n");
    let good = csv::import(table("A;1;10;9.9;10.1;10.01").as_bytes(), None, None, false, &shop()).unwrap();
    let any = fid_io_res::csv::reading::Reading { file: None, ..good.shown.unwrap().reading };
    let by = |rows: &str| csv::read(table(rows).as_bytes(), csv::How::Reading(&any), None, false, &shop());
    assert_eq!(by("A;4;10;-0.1;0.1;10.03").unwrap_err().code, "limits_are_deviations");
    assert_eq!(by("A;4;10;9.9;10.1;10.03").unwrap().transcription.results().len(), 1);

    // Rows without a nominal beside others: far beyond both limits is refused or not read, the rest is said.
    let shown = |rows: &str| csv::import(table(rows).as_bytes(), None, None, false, &shop());
    assert_eq!(shown("Len;1;20;19.9;20.1;20.0\nBore;1;;0;0.05;10.01").unwrap_err().code, "headings_unclear");
    let batch = shown("Flat;1;0;;0.02;0.01\nShaft;1;;-0.05;-0.02;9.97").unwrap();
    assert!(!format!("{:?}", batch.shown).contains("-0.05"), "{:?}", batch.shown);
    for rows in [
        "Len;1;20;19.9;20.1;20.1\nBore;1;;;0.05;10.01",
        "Len;1;20;19.9;;20.1\nLen;2;20;19.9;20.1;20.1\nGap;1;;-0.05;0.05;0.31",
    ] {
        let said = notes(&shown(rows).unwrap(), "limits_unclear");
        let line = format!("the first is line {}.", rows.lines().count() + 1);
        assert!(said.len() == 1 && said[0].contains(&line), "{rows}: {said:?}");
    }
    // No row shows limits.
    for rows in ["Len;1;20;;;20.1\nBore;1;;;0.05;10.01", "Flat;1;0;;0.02;0.01\nGap;1;;-0.05;0.05;0.31"] {
        let said = notes(&shown(rows).unwrap(), "tolerances_not_read");
        assert!(said.len() == 1 && said[0].contains("in line 3"), "{rows}: {said:?}");
    }
}

#[test]
fn units_of_made_kinds_are_known_and_a_none_is_not_overruled() {
    for known in ["mNm", "\u{b5}Nm", "\u{b5}m\u{b2}", "inch\u{b2}", "mm4", "m/m"] {
        let (rows, said) = by_headings(&format!("Feature;Actual;Unit\nB;2;{known}\n")).unwrap();
        assert!(
            rows[0].contains(&format!("2 {known} ")) && !said.contains("units_not_known"),
            "{known}: {rows:?} {said}"
        );
    }
    for made in ["inch3", "m\u{3a9}m"] {
        by_headings(&format!("Feature;Actual;Unit\nB;2;{made}\n")).unwrap();
    }
    let (rows, _) = by_headings("Feature;Actual;Unit\nB;2;centimeters\nC;2;metres\n").unwrap();
    assert!(rows[0].contains("2 cm ") && rows[1].contains("2 m "), "{rows:?}");
    let given = Input { unit: Some("in"), ..shop() };
    let none = b"Characteristic;Actual [mm];Unit\nT;1.5;-\n";
    assert_eq!(csv::import(none, None, None, false, &given).unwrap_err().code, "unit_in_cell");
}

/// A bad part is no reason to refuse a table or to take the limits from the others.
#[test]
fn a_bad_part_keeps_the_limits_of_the_table() {
    let with = "Characteristic;Nominal;Lower limit;Upper limit;Actual [mm]";
    let without = "Characteristic;Lower limit;Upper limit;Actual [mm]";
    for (head, rows, unclear) in [
        (without, "Len;19.9;20.1;20.0\nFlat;0;0.02;0.25", true),
        (with, "Len;20;19.9;20.1;20.0\nFlat;;0;0.02;0.25", true),
        (with, "Len;10;9.9;10.1;254\nPin;;9.9;10.1;254", true),
        (without, "Flat;0;0.02;0.01\nFlat 2;0;0.02;0.25\nFlat 3;0;0.02;0.01", true),
        (without, "Len;19.9;20.1;20.0\nY;-0.1;0.1;0.15", true),
        (without, "Len;19.9;20.1;20.0\nY;-0.1;0.1;0.05", false),
        (with, "Len;-10;-10.1;-9.9;-10.2", false),
        (with, "Y;-0.02;-0.07;0.03;0.01", false),
    ] {
        let batch = csv::import(format!("{head}\n{rows}\n").as_bytes(), None, None, false, &shop()).unwrap();
        assert!(notes(&batch, "tolerances_not_read").is_empty(), "{rows}: {:?}", batch.warnings);
        assert_eq!(notes(&batch, "limits_unclear").len(), usize::from(unclear), "{rows}: {:?}", batch.warnings);
        let rows_shown = batch.shown.unwrap().rows;
        assert!(rows_shown.iter().all(|r| r.contains("limits ")), "{rows_shown:?}");
    }
    // Allowed deviations from a negative nominal.
    for row in ["A;-10;0;0.05;-9.98", "A;-10;;0.05;-9.98", "A;-10;-0.05;;-9.98", "A;10;-0.05;;9.98"] {
        let batch = csv::import(format!("{with}\n{row}\n").as_bytes(), None, None, false, &shop()).unwrap();
        assert_eq!(notes(&batch, "tolerances_not_read").len(), 1, "{row}: {:?}", batch.warnings);
    }
    let mixed = format!("{with}\nA;10;-0.05;0.05;10.01\nB;;9.9;10.1;10.0\n");
    assert_eq!(csv::import(mixed.as_bytes(), None, None, false, &shop()).unwrap_err().code, "headings_unclear");
    // A row without a unit goes beside a unit of the caller that is the one of the heading.
    let given = Input { unit: Some("mm"), ..shop() };
    csv::import(b"Characteristic;Actual [mm];Unit\nT;1.5;-\nU;2;mm\n", None, None, false, &given).unwrap();
}

/// The third look at the limits: what every row is on its own, and what the table makes of it.
#[test]
fn what_is_in_doubt_is_never_kept_without_a_word() {
    const N: &str = "Characteristic;Nominal;Lower limit;Upper limit;Actual [mm]";
    const W: &str = "Characteristic;Lower limit;Upper limit;Actual [mm]";
    const S: &str = "Sample;Characteristic;Lower limit;Upper limit;Actual [mm]";
    #[derive(Debug, PartialEq)]
    enum Is {
        Kept,
        KeptAndSaid,
        LeftOut,
        Refused,
    }
    use Is::*;
    let is = |head: &str, rows: &str| {
        let batch = match csv::import(format!("{head}\n{rows}\n").as_bytes(), None, None, false, &shop()) {
            Ok(batch) => batch,
            Err(e) => {
                assert_eq!(e.code, "headings_unclear", "{rows}: {e:?}");
                return Refused;
            }
        };
        let (kept, out) = (notes(&batch, "limits_unclear").len(), notes(&batch, "tolerances_not_read").len());
        let limits = batch.shown.unwrap().rows.iter().any(|r| !r.contains("no limits"));
        assert_eq!(limits, out == 0, "{rows}");
        match (kept, out) {
            (0, 0) => Kept,
            (1, 0) => KeptAndSaid,
            both => {
                assert_eq!(both, (0, 1), "{rows}");
                LeftOut
            }
        }
    };
    let mut wrong = Vec::new();
    for (head, rows, want) in [
        // One deviation of a small size.
        (N, "Chamfer;0.4;-0.05;;0.41", LeftOut),
        (N, "Edge 1;0.5;-0.1;;0.45\nEdge 2;0.5;-0.1;;0.35", LeftOut),
        (N, "Len;20;19.9;20.1;20.0\nChamfer;0.4;-0.05;;0.41", Refused),
        (N, "Y;-0.4;;0.05;-0.41", LeftOut),
        (N, "Bore;10;0.02;;10.03", LeftOut),
        // The nominal is outside of them.
        (N, "Radius;0.3;0;0.2;0.41", LeftOut),
        (N, "Weld;3;0;2;4.1\nBore;10;0;0.05;10.02", LeftOut),
        (N, "Depth;5;0;3;5.2", LeftOut),
        (N, "Depth;0.5;;0.3;0.7", LeftOut),
        (N, "Pin;10;9.98;9.99;9.97", Kept),
        // Around zero, and the nominal between them.
        (N, "X;0.03;-0.05;0.05;0.031", KeptAndSaid),
        (N, "X;0.5;-1;1;1.2", KeptAndSaid),
        (N, "Y;0.1;0;0.2;0.25", KeptAndSaid),
        (N, "Y;-0.1;-0.2;0;-0.25", KeptAndSaid),
        (N, "Y;0.1;0;0.2;0.15", KeptAndSaid),
        (N, "P;0.2;0;0.2;0.9", Kept),
        (N, "Rough;0.8;;1.6;1.5", Kept),
        (N, "Rough;0.8;;1.6;2.2", KeptAndSaid),
        (N, "Len;10;9.9;10.1;254", Kept),
        // A 0 where nobody filled in the nominal.
        (N, "Bore;0;-0.05;0.05;10.01", LeftOut),
        (N, "Flat;0;0;0.02;0.05", Kept),
        (N, "A;10;;;10.0\nBore;;-0.05;0.05;3.01\nBore2;;-0.05;0.05;4.01", LeftOut),
        // Without a nominal.
        (W, "Bore;0;0.3;2.9", KeptAndSaid),
        (W, "Shaft;-0.3;0;2.9", LeftOut),
        (W, "Shaft;-0.3;-0.1;2.5", LeftOut),
        (W, "Shaft;-0.05;-0.02;0.4", LeftOut),
        (W, "Bore;0.01;0.03;0.2", KeptAndSaid),
        (W, "Shaft;-0.05;0;9.97\nPin;-0.3;0;2.9", LeftOut),
        (W, "Bore;-0.05;0.05;3.01\nBore2;-0.05;0.05;4.01\nBore3;-0.05;0.05;4.5\nGap;-0.05;0.05;0.03", LeftOut),
        (W, "Bore;-0.05;0.05;3.01\nFlat;0;0.05;0.01", LeftOut),
        (W, "Flat;0;0.02;0.05", KeptAndSaid),
        (W, "Flat;0;0.02;0.05\nFlat 2;0;0.02;0.01", Kept),
        (W, "Len;9.9;10.1;10.3", Kept),
        // Rows that sum up others say nothing, and a bad part does not take the limits from the good ones.
        (S, "1;Len;9.9;10.1;10.0\n1;Flat;0;0.02;0.01\nCount;Flat;0;0.02;5", Kept),
        (S, "1;Bore;-0.05;0.05;3.01\n2;Bore;-0.05;0.05;3.02\nStd dev;Bore;-0.05;0.05;0.01", LeftOut),
        (S, "1;Flat;0;0.02;0.01\n2;Flat;0;0.02;0.012\nCount;Flat;0;0.02;5", Kept),
        (S, "1;Flat;0;0.02;0.01\n2;Flat;0;0.02;2.5", LeftOut),
        (S, "1;Flat;0;0.02;0.01\n2;Flat;0;0.02;0.012\n3;Flat;0;0.02;2.5", KeptAndSaid),
        // The second look. One limit alone, without a nominal or with a 0 for it.
        (W, "Shaft;-0.05;;0.4", LeftOut),
        (W, "Shaft;-0.3;;2.9\nShaft 2;-0.5;;4.8", LeftOut),
        (W, "Len;19.9;20.1;20\nShaft;-0.3;;2.9", KeptAndSaid),
        (W, "Y;;0.3;-2.9", LeftOut),
        (N, "Bore;0;;0.05;10.01", LeftOut),
        (N, "Len;20;19.9;20.1;20.0\nBore;0;;0.05;10.01", KeptAndSaid),
        (N, "Shaft;0;-0.05;;9.96", LeftOut),
        (N, "Bore;0;-0.05;0.05;3.01", KeptAndSaid),
        // One bad part among good ones.
        (N, "F 1;0;0;0.02;0.01\nF 2;0;0;0.02;0.01\nF 3;0;0;0.02;2.5", KeptAndSaid),
        (W, "F 1;;0.02;0.01\nF 2;;0.02;0.015\nF 3;;0.02;0.25", KeptAndSaid),
        (W, "F 1;0;0.02;0.01\nF 2;0;0.02;0.012\nF 3;0;0.02;999.999", LeftOut),
        (N, "Rough;0.8;;1.6;1.2\nRough 2;0.8;;1.6;1.3\nFlat;;0;0.02;0.25", KeptAndSaid),
        (N, "Len;10;9.9;;10.0\nLen 2;20;;20.1;20.0\nFlat;0;0;0.02;2.5", KeptAndSaid),
        (W, "Hardness;58;;62\nHardness 2;58;;61\nRough;;1.6;1.1\nFlat;;0.02;0.25", KeptAndSaid),
        (W, "Force;5;;62\nRough;;1.6;1.2", KeptAndSaid),
        (W, "Temp;-40;85;23\nTemp 2;-40;85;95", KeptAndSaid),
        // The value shows that they are no deviations from this nominal.
        (N, "Len;20;19.9;20.1;20.05\nPosition;10;0;0.2;0.05", KeptAndSaid),
        (N, "Len;20;19.9;20.1;20.05\nRough;1.6;;0.8;0.7", KeptAndSaid),
        (N, "Len;20;19.9;20.1;20.05\nForce;100;5;;102", KeptAndSaid),
        (N, "Len;20;19.9;20.1;20.05\nRef;35;0;0;35.02", KeptAndSaid),
        (N, "Flat;0.1;;0.05;0.02", KeptAndSaid),
        (N, "Bore;10;-0.05;0.05;0\nBore 2;10;-0.05;0.05;10.01", LeftOut),
        (N, "Bore;10;-0.05;;9.9", LeftOut),
        // Nothing was measured.
        (S, "1;Bore;-0.05;0.05;10.01\n2;Bore;-0.05;0.05;0", LeftOut),
        (S, "1;Bore;0;0.05;10.01\n2;Bore;0;0.05;10.02\n3;Bore;0;0.05;0\n4;Bore;0;0.05;0", LeftOut),
        (W, "Len;9.9;10.1;0", Kept),
        // The third look.
        (N, "Shaft;0;-0.3;0;2.9", KeptAndSaid),
        (N, "Shaft;0;-0.3;;2.9", KeptAndSaid),
        (N, "Bore;0;-0.5;0.5;3.1", KeptAndSaid),
        (N, "Pos;0;-0.1;0.1;0.15", Kept),
        (W, "Weld;0;2;5.1\nWeld 2;0;2;4.6", KeptAndSaid),
        (W, "Weld;;2;5.1", KeptAndSaid),
        (S, "1;A;-0.1;0.1;0\n2;A;-0.1;0.1;0.06\n3;A;-0.1;0.1;0\n4;A;-0.1;0.1;0.2", KeptAndSaid),
        (W, "M0;-0.1;0.1;0\nM1;-0.1;0.1;0\nZ;-40;85;147.5\nM2;;0.05;0.03", KeptAndSaid),
        // Both meanings fit.
        (N, "R;0.5;0;0.5;0.5", KeptAndSaid),
        (N, "Y;-0.1;-0.2;0;-0.15", KeptAndSaid),
        (W, "Bore;0.02;0.05;0.08", KeptAndSaid),
        (N, "D;1;0.8;0.9;1.85", KeptAndSaid),
        (N, "Len;10;;10.1;10.2\nHRC;60;;62;66", Kept),
        (S, "1;Bore;-0.05;0.05;3.01\n2;Bore;-0.05;0.05;3.02\n3;Bore;-0.05;0.05;0", LeftOut),
    ] {
        let found = is(head, rows);
        if found != want {
            wrong.push(format!("{rows}: {found:?} and not {want:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    // What is said is true: 10 and 9.9 are no deviations, but nothing in the table shows what they are.
    let batch = csv::import(format!("{W}\nLen;9.9;10.1;2540\n").as_bytes(), None, None, false, &shop()).unwrap();
    let said = notes(&batch, "tolerances_not_read");
    assert!(said.len() == 1 && said[0].contains("limits or allowed deviations"), "{said:?}");
    // A map reads rows that sum up others, so they are judged as well.
    let map = fid_io_res::csv::map::load_user_map_bytes(
        br#"{"schema":"colmap@1","id":"t.t","version":"1.0.0","layout":"long","dialect":{"delimiter":"semicolon","decimal_mark":".","header":true,"quote":"rfc4180","encoding":"utf-8"},"columns":[{"field":"part_id","index":0,"required":true},{"field":"characteristic_name","index":1,"required":true},{"field":"lower_limit","index":2,"required":true},{"field":"upper_limit","index":3,"required":true},{"field":"actual","index":4,"required":true}]}"#,
    )
    .unwrap();
    let table = format!("{S}\nMean;Bore;-0.05;0.05;10.01\n");
    let said = csv::import(table.as_bytes(), Some(&map), None, false, &shop()).unwrap();
    assert!(notes(&said, "limits_unclear")[0].contains("in line 2 can be allowed deviations"), "{:?}", said.warnings);
}

/// A value is never compared with a limit in another unit, however the table is read.
#[test]
fn a_limit_in_another_unit_is_no_limit_of_the_row() {
    let why = |text: &str| match csv::import(text.as_bytes(), None, None, false, &shop()) {
        Ok(batch) => format!("stored: {:?}", batch.shown.unwrap().rows),
        Err(e) => format!("{} {}", e.code, e.column),
    };
    let own = "Characteristic;Part;Actual;Unit;Lower limit [mm];Upper limit [mm];Status\nBore;1;5.1;UNIT;1;10;OK\n";
    let value = "Characteristic;Actual [mm];Unit;Lower limit;Upper limit\nBore;5.1;UNIT;1;10\n";
    let nominal = "Characteristic;Nominal [mm];Actual;Unit\nBore;5;5.1;UNIT\n";
    for table in [own, value, nominal] {
        for unit in ["dm", "nm", "km", "uin", "\u{b5}in", "um", "in", "cm", "Hundertstel", "widgets"] {
            let said = why(&table.replace("UNIT", unit));
            assert!(said.contains("names the unit mm"), "{unit}: {said}");
        }
        for unit in ["mm", "MM", "Millimeter", "deg", "N", "Nm", "%", "\u{b5}m\u{b2}", "-", ""] {
            let said = why(&table.replace("UNIT", unit));
            assert!(said.starts_with("stored"), "{unit}: {said}");
        }
    }
    // Angles, and forces that only a map or a reading reads.
    let angle = "Characteristic;Actual;Unit;Lower limit [deg];Upper limit [deg]\nAngle;5.1;UNIT;1;10\n";
    assert!(why(&angle.replace("UNIT", "arcmin")).contains("names the unit deg"));
    assert!(why(&angle.replace("UNIT", "\u{b0}")).starts_with("stored"));
    // The unit of a limit is not that of a value that names none.
    assert!(why(&own.replace("UNIT", "")).contains("5.1 without a unit"), "{}", why(&own.replace("UNIT", "")));
    // With bad rows left out such a row is named, and the others stay.
    let two = format!("{}Pin;1;5;mm;1;10;OK\n", own.replace("UNIT", "Hundertstel"));
    let batch = csv::import(two.as_bytes(), None, None, true, &shop()).unwrap();
    assert_eq!((batch.transcription.results().len(), batch.transcription.record().skipped_count()), (1, 1));
}

/// A reading for every table with these headings does not hold for one that names another unit above them.
#[test]
fn a_reading_does_not_overrule_the_unit_of_the_file() {
    let head = "Feature;LSL;USL;Actual";
    let table = |above: &str| format!("{above}{head}\nBore;0.390;0.396;0.394\n");
    let mm = shown(table("Units: mm\n").as_bytes()).unwrap().reading;
    let none = shown(table("").as_bytes()).unwrap().reading;
    let of = |reading: &fid_io_res::csv::reading::Reading, text: &str| {
        let any = fid_io_res::csv::reading::Reading { file: None, ..reading.clone() };
        csv::read(text.as_bytes(), csv::How::Reading(&any), None, false, &shop())
    };
    for above in ["Units: inch\n", "Report;1\nUnits;in\n", "Units: dm\n", "All dimensions in inches unless noted\n"] {
        for reading in [&mm, &none] {
            let e = of(reading, &table(above)).unwrap_err();
            assert!(e.code == "headings_unclear" && e.column.contains("names the unit"), "{above}: {e:?}");
        }
    }
    for above in ["Units: mm\n", "Units: Millimeter\n", "Units: deg\nUnits: mm\n", "Report;1\n", ""] {
        assert_eq!(of(&mm, &table(above)).unwrap().transcription.results().len(), 1, "{above}");
    }
    of(&none, &table("Report;1\n")).unwrap();
}

#[test]
fn an_empty_line_below_a_map_says_what_it_is() {
    let map = load_user_map_bytes(
        br#"{"schema":"colmap@1","id":"t.t","version":"1.0.0","layout":"long","dialect":{"delimiter":"semicolon","decimal_mark":".","header":true,"quote":"rfc4180","encoding":"utf-8"},"columns":[{"field":"characteristic_name","index":0,"required":true},{"field":"actual","index":1,"required":true}]}"#,
    )
    .unwrap();
    let e = csv::import(b"Name;Actual\nA;1\n\nB;2\n", Some(&map), None, false, &shop()).unwrap_err();
    assert_eq!((e.at.as_str(), e.column.as_str()), ("3", "empty_line"));
    assert!(fid_io_res::exchange::next_step(&e).unwrap().contains("empty line"));
}

/// A map says which column is what. The units in the headings say what they say.
#[test]
fn a_map_does_not_overrule_the_unit_of_a_heading() {
    let map = |unit: bool| {
        let mut columns = vec![("characteristic_name", 0, true), ("actual", 1, true), ("lower_limit", 2, false)];
        columns.extend(unit.then_some(("unit", 3, false)));
        let columns: Vec<String> =
            columns.iter().map(|(f, i, r)| format!(r#"{{"field":"{f}","index":{i},"required":{r}}}"#)).collect();
        let text = format!(
            r#"{{"schema":"colmap@1","id":"m","version":"1.0.0","layout":"long","dialect":{{"delimiter":"semicolon","decimal_mark":".","header":true,"quote":"rfc4180","encoding":"utf-8"}},"columns":[{}]}}"#,
            columns.join(",")
        );
        load_user_map_bytes(text.as_bytes()).unwrap()
    };
    let of = |text: &str, unit: Option<&'static str>, column: bool| {
        let input = Input { unit, ..shop() };
        csv::import(text.as_bytes(), Some(&map(column)), None, false, &input).map(|_| ()).map_err(|e| e.code)
    };
    let refused = Err("units_contradict");
    assert_eq!(of("Name;Actual [in];LSL\nBore;0.5;0.4\n", Some("mm"), false), refused);
    assert_eq!(of("Name;Actual;LSL [in]\nBore;0.5;0.4\n", Some("mm"), false), refused);
    assert_eq!(of("Name;Actual [in];LSL [mm]\nBore;0.5;0.4\n", None, false), refused);
    assert_eq!(of("Name;Actual [in];LSL [inch]\nBore;0.5;0.4\n", Some("in"), false), Ok(()));
    let row =
        |heading: &str, unit: &str| of(&format!("Name;Actual;LSL [{heading}];Unit\nBore;0.5;0.4;{unit}\n"), None, true);
    assert_eq!(row("N", "kN"), Err("unit_not_of_heading"));
    assert_eq!(row("Hundertstel", "mm"), Err("unit_not_of_heading"));
    assert_eq!((row("kN", "kN"), row("mm", "MM"), row("mm", "N")), (Ok(()), Ok(()), Ok(())));
}

/// A row that is left out keeps its place among the results of its own characteristic, and of no other one.
#[test]
fn a_row_left_out_is_noted_beside_its_own_results() {
    let of = |text: &str, input: &Input<'_>| {
        let batch = csv::import(text.as_bytes(), None, None, true, input).unwrap();
        let note = |r: &fid_io_res::trans::model::TranscribedResult| {
            let json = String::from_utf8(r.to_canonical_json().unwrap()).unwrap();
            let at = json.find("\"rows_left_out\":");
            at.map_or("-".to_owned(), |at| json[at + 16..].split('}').next().unwrap().replace('"', ""))
        };
        batch.transcription.results().iter().map(note).collect::<Vec<_>>()
    };
    let head = "Characteristic;Part;Actual;Unit\n";
    let rows = "A;1;1;mm\nB;1;1;mm\nA;2;bad;mm\nB;2;1;mm\nA;3;1;mm\nB;3;bad;mm\n";
    let one = |before: u32, after: u32| format!("{{after:{after},before:{before}");
    assert_eq!(of(&format!("{head}{rows}"), &shop()), ["-".to_owned(), "-".into(), one(0, 1), one(1, 0)]);
    // One that names nothing can be of each of them, and an empty line is of none.
    let nameless = format!("{head}A;1;1;mm\nB;1;1;mm\n;2;1;mm\n\nA;3;1;mm\n");
    assert_eq!(of(&nameless, &shop()), ["-".to_owned(), one(0, 1), one(1, 0)]);
    // One that the project does not have is left out for that, and is of none of the others.
    let known = Input {
        create_missing: false,
        by_id: ["A", "B"].map(str::to_owned).into(),
        by_name: [("A", "A"), ("B", "B")].map(|(n, i)| (n.to_owned(), i.to_owned())).into(),
        ..shop()
    };
    let slot = format!("{head}A;1;1;mm\nB;1;1;mm\nSlot;2;1;mm\nA;3;1;mm\n");
    assert_eq!(of(&slot, &known), ["-", "-", "-"]);
}

/// Nothing is converted, so a value is held against limits in its own unit or against none.
#[test]
fn a_map_holds_every_heading_against_the_unit_of_the_row() {
    let map = {
        let fields = ["characteristic_name", "actual", "unit", "lower_limit", "upper_limit", "status"];
        let column = |(i, f): (usize, &&str)| format!(r#"{{"field":"{f}","index":{i},"required":{}}}"#, i < 2);
        let columns: Vec<String> = fields.iter().enumerate().map(column).collect();
        let text = format!(
            r#"{{"schema":"colmap@1","id":"m","version":"1.0.0","layout":"long","dialect":{{"delimiter":"semicolon","decimal_mark":".","header":true,"quote":"rfc4180","encoding":"utf-8","line_ending":"lf"}},"columns":[{}]}}"#,
            columns.join(",")
        );
        load_user_map_bytes(text.as_bytes()).unwrap()
    };
    let req = Input { software: Some("S"), ..input() };
    let read = |head: &str, unit: &str, skip| {
        let unit = if unit.contains('"') { "\"\"\"\"" } else { unit };
        let text = format!("{head}\nBore;5.1;{unit};1;10;CONFORMS\n");
        csv::import(text.as_bytes(), Some(&map), None, skip, &req)
    };
    let said = |head: &str, unit: &str| match read(head, unit, false) {
        Err(e) => format!("{} {}", e.code, e.column),
        Ok(batch) => {
            let one = &batch.transcription.results()[0];
            format!("{} {}", one.outcome().as_str(), one.side().as_str())
        }
    };
    const LIMITS: &str = "Name;Actual;Unit;Lower limit [mm];Upper limit [mm];Status";
    const VALUE: &str = "Name;Actual [mm];Unit;Lower limit;Upper limit;Status";
    const BARE: &str = "Name;Actual;Unit;Lower limit;Upper limit;Status";
    for head in [LIMITS, VALUE, "Name;Actual;Unit;LSL (mm);USL mm;Status"] {
        for unit in ["dm", "nm", "um", "\u{b5}m", "in", "inch", "cm", "m", "uin", "km", "Hundertstel", "mmm"] {
            let said = said(head, unit);
            assert!(said.starts_with("unit_not_of_heading") && said.contains("names the unit mm"), "{unit}: {said}");
            assert!(
                said.contains(&format!("the unit of the row is {unit}.")) && said.contains("in the file"),
                "{said}"
            );
            // With bad rows left out it is named, and nothing of it is stored.
            let batch = read(head, unit, true).unwrap();
            assert_eq!((batch.transcription.results().len(), batch.dropped.len()), (0, 1));
        }
        for unit in [
            "mm",
            "MM",
            "[mm]",
            "Millimeter",
            "deg",
            "\u{b0}",
            "N",
            "Nm",
            "N\u{b7}m",
            "%",
            "HRC",
            "-",
            "n.a.",
            "HV0.5",
            "",
        ] {
            assert_eq!(said(head, unit), "CONFORMS INSIDE", "{unit}");
        }
    }
    for unit in ["mm", "in", "dm", "deg", "N/mm2", "\u{b5}m\u{b2}", ""] {
        assert_eq!(said(BARE, unit), "CONFORMS INSIDE", "{unit}");
    }
    for unit in ["Hundertstel", "widgets", "m\u{200b}m"] {
        assert_eq!(said(BARE, unit), "NOT_DECIDABLE UNDECIDABLE", "{unit}");
    }
    let batch = read(BARE, "widgets", false).unwrap();
    assert_eq!(batch.transcription.results()[0].reason().unwrap().as_str(), "unit_unknown");
    let cell =
        |text: &str| if text.contains('"') { format!("\"{}\"", text.replace('"', "\"\"")) } else { text.to_owned() };
    let limits =
        |low: &str, high: &str| format!("Name;Actual;Unit;{};{};Status", cell(low), cell(&high.replace('~', "|")));
    let mut wrong = Vec::new();
    // Not every bracket is a unit, and the same unit has many spellings.
    for (high, unit) in [
        ("USL (max)|USL [3s]|USL [spec]|USL [T1]|USL (C)|USL [H]|USL [C]|Limit [DIN 7168]|Limit (min)|USL [CAD]|USL [1]", "mm"),
        ("Nominal (N)|USL [S]|USL (L)|USL [A]|Wert (Mittel)|Soll|USL PA|USL HB|USL|Maximum|Limit at 20|Abstand um 5", "mm"),
        ("USL [mm]|[mm] USL|USL mm abs|USL in mm|USL [in mm]|USL_mm|USL-mm|USL.mm|USLmm|USL{mm}|USL [\u{339c}]", "mm"),
        ("USL (Min)|USL (MIN)|USL (min.)|USL [Min]|Ma\u{df} min.|USL T2|USL A2|USL H2|USL [T2]|USL (A2)|USL A-1|USL-T2|USL.A2", "mm"),
        ("USL (20 \u{b0}C) [mm]|USL [mm] (20 \u{b0}C)|USL at 20 \u{b0}C [mm]|USL (20 \u{b0}C)|USL bei 20 \u{b0}C|USL (100 %)", "mm"),
        ("Bar length USL|Torsion bar USL|Rad OTG|Drawing rev USL|das Ma\u{df}|USL Cp|USL St. 1|Nennma\u{df} St.|foot USL", "mm"),
        ("um Mitte USL|USL Umfang um max|USL [ST]|USL (PC)|USL [PA]|USL [MA]|USL [HB]|Programm USL|Bore 5 mm USL", "mm"),
        ("USL [mm~\u{b0}]|USL [mm/\u{b0}]|USL [mm / deg]|USL [mm, \u{b0}]", "mm|\u{b0}"),
        ("USL [mm~\u{b0}]", "N"),
        ("USL mm (inch)|USL mm/inch", "mm"),
        ("USL [mm]|USL mm", "deg|N|Nm|HRC|%|N/mm\u{b2}|\u{b0}C|bar|St\u{fc}ck"),
        ("USL [Nm]|USL Nm", "N\u{b7}m|N m|Nm"),
        ("USL [mm2]|USL [mm\u{b2}]", "mm\u{b2}|mm^2|mm2"),
        ("USL [\u{b0}]|USL [deg]|USL deg", "\u{b0}|deg|Grad"),
        ("USL [N/mm]|USL N/mm", "N/mm"),
        ("USL [in]|USL_in|USL (inch)|USL [\"]", "in|inch|\""),
        ("USL [HV10]", "HV 10"),
        ("USL (g)", "g|mm"),
    ] {
        for (high, unit) in high.split('|').flat_map(|h| unit.split('|').map(move |u| (h, u))) {
            let said = said(&limits("LSL", high), unit);
            wrong.extend((said != "CONFORMS INSIDE").then(|| format!("{high} with {unit}: {said}")));
        }
    }
    for (high, unit) in [
        ("USL [\u{b5}m] ISO|USL \u{b5}m abs|[\u{b5}m] USL|\u{3bc}m USL|USL in \u{b5}m|USL [in inch]|USL [Hundertstel]|USL [tenth]", "mm"),
        ("USL [1/100mm]|USL [1/100 mm]|USL [0.001mm]|USL [x0.01mm]|USL (Hundertstel mm)|USL [\u{b5}]|USL_in|USL \u{b0}C", "mm"),
        ("USL MPa|USL N/mm\u{b2}|USL um abs|um USL|nm USL|USL nm abs|USL mil abs|USL deg abs|USL [cNm]|USL [N/mm]", "mm"),
        ("USL [N/mm]|USL [cN]|USL [kN]|USL [Nm]", "N"),
                ("USL [1/1000 inch]|USL (1/1000\")|USL [thousandth]|USL [mil]", "inch"),
        ("USL [10\u{b5}m]|USL [mm]", "\u{b5}m"),
        ("USL (Einheit: \u{b5}m)|USL (Einheit \u{b5}m)|USL (Angabe in \u{b5}m)|USL (\u{b5}m abs)|USL (\u{b5}m, 20\u{b0}C)", "mm"),
        ("USL (unit: inch)|USL (alle in Zoll)|USL ((\u{b5}m))|USL \u{b5}m)|USL=\u{b5}m|USL <\u{b5}m>|USL \u{b1}\u{b5}m|USLcm", "mm"),
        ("USL 1/100 mm|USL in 1/100 mm|USL 0.01 mm|USL 0,01mm|USL Hundertstel mm|USL Hundertstel|USL 10^-3 mm", "mm"),
        ("USL mm/100|USL (mm/100)|USL (mm x 100)|USL (10\u{207b}\u{b3} mm)|USL (1e-3 mm)|USL (x0.01)|USL in", "mm"),
        ("USL x10 \u{b5}m", "\u{b5}m"),
        ("USL 1/1000 inch", "inch"),
        ("USL [mm/U]|USL [mm~\u{b0}]", "cm"),
        ("USL [cNm]|USL [kN]", "Nm"),
        ("USL (g)", "kg"),
        ("USL (mA)", "A"),
        ("USL [A]", "mA"),
        ("USL [min]", "s"),
        ("USL [kV]", "V"),
        ("USL [\u{b0}]|USL [%]", "mm"),
        ("USL [deg]", "arcmin|\u{2032}|N"),
        ("USL-mm|USL.mm|USLmm|USL{mm}|USL [\u{339c}]|USL \u{ff08}\u{ff4d}\u{ff4d}\u{ff09}|USL mm", "dm"),
    ] {
        for (high, unit) in high.split('|').flat_map(|h| unit.split('|').map(move |u| (h, u))) {
            let said = said(&limits("LSL", high), unit);
            wrong.extend((!said.starts_with("unit_not_of_heading")).then(|| format!("{high} with {unit}: {said}")));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    // Two headings that differ, over rows that say nothing.
    for (a, b) in [
        ("[m]", "[mm]"),
        ("(m)", "(mm)"),
        ("[V]", "[mV]"),
        ("(g)", "(kg)"),
        ("[s]", "[min]"),
        ("[m]", "[cm]"),
        ("mm", "\u{b5}m"),
    ] {
        let said = said(&format!("Name;Actual {a};Unit;LSL;USL {b};Status"), "");
        assert!(said.starts_with("units_contradict"), "{a} {b}: {said}");
    }
    assert_eq!(said("Name;Actual [L];Unit;LSL [L];USL [H];Status", ""), "CONFORMS INSIDE");
    // What is not understood is said, and what can be read in two ways too.
    let batch = read(&limits("LSL", "USL [N]"), "Nm", false).unwrap();
    assert!(
        batch.warnings.iter().any(|w| w.0 == "unit_of_heading_unclear" && w.1.contains("N in")),
        "{:?}",
        batch.warnings
    );
    let batch = read(&limits("LSL", "USL [spec]"), "mm", false).unwrap();
    assert!(
        batch.warnings.iter().any(|w| w.0 == "unit_of_heading_unknown" && w.1.contains("spec in")),
        "{:?}",
        batch.warnings
    );
    let two = said("Name;Actual [in];Unit;Lower limit [mm];Upper limit [mm];Status", "");
    assert!(two.starts_with("units_contradict") && two.contains("in and mm"), "{two}");
}
