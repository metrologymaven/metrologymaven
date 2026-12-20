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
    assert_eq!(command_defs().unwrap().len(), 4);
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
    assert_eq!(csv::import(&[], None, None, false, &req).unwrap_err().code, "colmap_required");
    assert_eq!(parse("missing_actual.csv", None, false).unwrap_err(), Error::malformed(7, "actual"));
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
    let rows = [row];
    let map = load_user_map_bytes(&data("csv/in/user_map.json")).unwrap();
    assert_eq!(render(&rows, &map).unwrap_err().code(), "interpretation_label_unsupported");
    assert_eq!(out::render(&rows, "default").unwrap_err().at, "provisional-result");
    assert_eq!(piweb::render(&rows).unwrap_err().code, "interpretation_label_unsupported");
    let map = load_user_map_bytes(&data("csv/in/labels.json")).unwrap();
    assert!(String::from_utf8(render(&rows, &map).unwrap().bytes).unwrap().contains("provisional"));
    assert!(ensure_interpretation_label(&rows, LabelCapability::report(None), "report").is_err());
    assert!(ensure_interpretation_label(&rows, LabelCapability::report(Some("RPT.MODEL.FMT")), "report").is_ok());
}
