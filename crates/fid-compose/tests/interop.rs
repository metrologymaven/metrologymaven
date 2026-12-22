//! Cold reopen between commands forces ordinary journal replay, including
//! authenticated provenance, entity data, and formula-safe template output.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;
#[path = "common/lab.rs"]
mod lab;
use common::*;
use fid_bus::{handler::Event, policy::fs::Roots};
use fid_bus_api::PortKind;
use fid_canon::CValue::{self, Arr, Obj, Str};
use fid_compose::{Composition, InProcessHost, ProjectRef};
use fid_store::{OpenMode, Store};
use fid_surface::Outcome;
use std::{fs, path::Path};
fn s(t: &str) -> CValue {
    Str(t.into())
}
fn root(dir: &Path, id: &str, kind: &str) -> CValue {
    obj(&[("id", s(id)), ("kind", s(kind)), ("path", s(dir.to_str().unwrap()))])
}
fn project(base: &Path) -> Track {
    let roots =
        Roots::from_value(&Arr(vec![root(base, "work", "export"), root(&base.join("in"), "src", "import")])).unwrap();
    let mut h = host(plain_host(), PortKind::Cli, roots);
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    tracker(h.into_transport())
}
fn import_record(base: &Path, kind: &str) -> String {
    use fid_journal::{Field, Journal};
    let store = Store::open(&base.join("p"), OpenMode::Write).unwrap();
    let mut result = String::new();
    Journal::on_store(&store, "record")
        .unwrap()
        .for_each_verified_entry::<()>(|entry| {
            let Some(Arr(events)) = entry.payload.values.get(&Field::Events) else { return Ok(()) };
            for event in events {
                let event = Event::from_value(event.clone()).unwrap();
                if event.type_id().as_str() != kind {
                    continue;
                }
                let Obj(o) = event.body() else { panic!() };
                let record = fid_io_reg::env::import::ImportEvent::from_value(&o["record"]).unwrap();
                let principal = entry.header.principal;
                assert_eq!(text_at(&record.provenance, &["principal", "kind"]).unwrap(), principal.kind.as_str());
                assert_eq!(
                    text_at(&record.provenance, &["principal", "commit"]).unwrap(),
                    principal.commit.to_string()
                );
                result = record.entities[0].to_string();
            }
            Ok(())
        })
        .unwrap()
        .unwrap();
    assert!(!result.is_empty());
    result
}
fn source(base: &Path, name: &str, target: &str) {
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures").join(name);
    fs::copy(from, base.join("in").join(target)).unwrap();
}
fn start(name: &str) -> std::path::PathBuf {
    let base = temp_dir(name);
    new_project(&base);
    fs::create_dir(base.join("in")).unwrap();
    base
}
/// What was undone is not listed, what is done again is, and a file can be imported again after its undo.
#[test]
fn an_undone_import_leaves_the_catalog_and_can_come_again() {
    let lab = lab::Lab::new("catalog-undo");
    let map = r#"{"schema":"colmap@1","id":"t.u","version":"1.0.0","layout":"long","dialect":{"delimiter":"semicolon",
"decimal_mark":".","header":true,"quote":"rfc4180","encoding":"utf-8"},"columns":[{"field":"characteristic_id","header":"c",
"required":true},{"field":"actual","header":"v","required":true},{"field":"unit","header":"u","required":true}]}"#;
    std::fs::write(lab.0.join("in/map.json"), map).unwrap();
    let import = |name: &str, c: &str| {
        std::fs::write(lab.0.join("in").join(name), format!("c;v;u\n{c};1;mm\n")).unwrap();
        let params = [
            ("source", lab::s(&format!("root:src/{name}"))),
            ("map", lab::s("root:src/map.json")),
            ("source_software", lab::s("G")),
            ("create_missing", CValue::Bool(true)),
        ];
        lab.ok("import.results_csv@1", &params);
    };
    let listed = || {
        let all = lab.ok("stats.query_results@1", &[("sort", CValue::Arr(vec![lab::s("characteristic")]))]);
        let name = |e: &CValue| text_at(e, &["characteristic"]).unwrap().rsplit('/').next().unwrap().to_owned();
        lab::list(&all, &["entries"]).iter().map(name).collect::<Vec<_>>()
    };
    import("a.csv", "A");
    lab.ok("stats.register_catalog@1", &[("project", lab::s("root:work/p"))]);
    import("b.csv", "B");
    assert_eq!(listed(), ["A", "B"]);
    lab.ok("journal.undo@1", &[]);
    assert_eq!(listed(), ["A"]);
    lab.ok("journal.redo@1", &[]);
    assert_eq!(listed(), ["A", "B"]);
    lab.ok("journal.undo@1", &[]);
    import("b.csv", "B");
    assert_eq!(listed(), ["A", "B"]);
    // The same where all of it is read at once, by a user who has just registered the project.
    std::fs::remove_dir_all(lab.0.join("settings")).unwrap();
    lab.ok("stats.register_catalog@1", &[("project", lab::s("root:work/p"))]);
    assert_eq!(listed(), ["A", "B"]);
}

#[test]
fn qif_export_after_reopen_does_not_reread_the_source() {
    let base = start("qif-import");
    source(&base, "io/qif/json/cmd/ok.json", "data.json");
    let import = send(&mut project(&base), "import.qif_json@1", obj(&[("source", s("root:src/data.json"))]));
    assert_eq!(import.outcome, Outcome::Committed, "{import:?}");
    let expected = text_at(&import.result.unwrap(), &["metadata", "qif_digest", "text"]).unwrap();
    let id = import_record(&base, "import.qif_json@1");
    fs::remove_file(base.join("in/data.json")).unwrap();
    let params = obj(&[("source", s(&id)), ("target", s("root:work/copy.json"))]);
    let export = send(&mut project(&base), "export.qif_json@1", params.clone());
    assert_eq!(export.outcome, Outcome::Committed, "{export:?}");
    let data = fs::read(base.join("copy.json")).unwrap();
    assert_eq!(fid_qif::json::cmd::import_json(&data).unwrap().digest.as_str(), expected);
    let refused = send(&mut project(&base), "export.qif_json@1", params);
    assert!(refused.error.is_some());
    assert_eq!(journal_headers(&base.join("p")).len(), 2);
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn import_transcriptions_check_and_fill_stored_template() {
    let base = start("form-import");
    source(&base, "io/res/csv/in/cmm_export.csv", "measurements.csv");
    let measurements = base.join("in/measurements.csv");
    let csv = fs::read_to_string(&measurements).unwrap().replacen("0,0100", "+1,00E-2", 1);
    fs::write(measurements, csv).unwrap();
    source(&base, "io/res/csv/in/user_map.json", "map.json");
    source(&base, "mig/templ/map/acme-form.xlsx", "blank.xlsx");
    source(&base, "mig/templ/map/bindings.json", "bindings.json");
    let file = base.join("in/bindings.json");
    let bindings = fs::read_to_string(&file)
        .unwrap()
        .replace(r#""field": "characteristic_id""#, r#""field": "actual", "labels_for": "actual""#);
    fs::write(&file, &bindings).unwrap();
    let import = send(
        &mut project(&base),
        "import.results_csv@1",
        obj(&[
            ("source", s("root:src/measurements.csv")),
            ("map", s("root:src/map.json")),
            ("source_software", s("Caliper")),
            ("create_missing", CValue::Bool(true)),
            ("source_version", s("1.5")),
        ]),
    );
    assert_eq!(import.outcome, Outcome::Committed, "{import:?}");
    assert_eq!(text_at(&import.result.unwrap(), &["metadata", "normalized_decimals", "text"]).unwrap(), "40");
    import_record(&base, "import.results_csv@1");
    fs::remove_file(base.join("in/measurements.csv")).unwrap();
    let save = send(
        &mut project(&base),
        "migrate.import_form@1",
        obj(&[("name", s("qa")), ("form", s("root:src/blank.xlsx")), ("bindings", s("root:src/bindings.json"))]),
    );
    assert_eq!(save.outcome, Outcome::Committed, "{save:?}");
    let template = text_at(&save.result.unwrap(), &["template_version"]).unwrap();
    fs::remove_file(file).unwrap();
    let check =
        send(&mut project(&base), "migrate.check_form_map@1", obj(&[("template", s(&template)), ("run", s("active"))]));
    assert_eq!(check.outcome, Outcome::Computed, "{check:?}");
    let report = check.result.unwrap();
    assert_eq!(text_at(&report, &["summary", "UNBOUND_REQUIRED"]).unwrap(), "14");
    assert_eq!(text_at(&report, &["summary", "TYPE_MISMATCH"]).unwrap(), "0");
    let mut params = vec![
        ("template", s(&template)),
        ("run", s("active")),
        ("form", s("root://src/blank.xlsx")),
        ("target", s("root:work/result.xlsx")),
    ];
    params.push(("release", CValue::Bool(true)));
    let blocked = send(&mut project(&base), "migrate.fill_form@1", obj(&params));
    assert!(blocked.error.is_some());
    assert!(!base.join("result.xlsx").exists());
    params.pop();
    let filled = send(&mut project(&base), "migrate.fill_form@1", obj(&params));
    assert_eq!(filled.outcome, Outcome::Committed, "{filled:?}");
    let budget = fid_io_reg::Budget::new(fid_io_reg::Principal::Script, &Default::default()).unwrap();
    let book = fid_io_res::csv::xlsx::read(&fs::read(base.join("result.xlsx")).unwrap(), budget).unwrap();
    let cells = &book.sheets[1].cells;
    assert_eq!(cells[&(2, 2)].kind, fid_io_res::csv::xlsx::Kind::Number);
    assert_eq!(cells[&(2, 2)].value().unwrap(), "+1.00E-2");
    assert!(cells[&(2, 1)].value().unwrap().contains("transcribed from Caliper 1.5"));
    assert_eq!(journal_headers(&base.join("p")).len(), 3);

    // Anybody adopts a form (D-072), and the record says who it was. Then it can be filled for a release.
    fs::write(base.join("in/bindings.json"), &bindings).unwrap();
    for kind in ["agent", "script"] {
        // The branch of an agent is that of its session.
        let mut open = if kind == "agent" { agent(&base, "claude") } else { project(&base) };
        let mut ok = |command: &str, params: &[(&str, CValue)]| {
            let done = send(&mut open, command, obj(params));
            done.result.unwrap_or_else(|| panic!("{kind} {command}: {:?}", done.error))
        };
        let own = [("name", s(kind)), ("form", s("root:src/blank.xlsx")), ("bindings", s("root:src/bindings.json"))];
        let own = ok("migrate.import_form@1", &own);
        let of = |v: &CValue, key: &str| s(&text_at(v, &[key]).unwrap());
        let (template, digest) = (of(&own, "template_version"), of(&own, "form_map_digest"));
        let adopted = ok("migrate.adopt_form_map@1", &[("template", template), ("expected_digest", digest)]);
        ok(
            "migrate.fill_form@1",
            &[
                ("template", of(&adopted, "template_version")),
                ("run", s("active")),
                ("form", s("root://src/blank.xlsx")),
                ("target", s(&format!("root:work/{kind}.xlsx"))),
                ("release", CValue::Bool(true)),
            ],
        );
        assert!(base.join(format!("{kind}.xlsx")).exists());
        drop(open);
        let entry = format!("{:?}", import_events(&base, "migrate.adopt_form_map@1"));
        assert!(entry.contains(&format!(r#""kind": Str("{kind}")"#)), "{entry}");
    }
    fs::remove_dir_all(base).unwrap();
}

/// The snapshots that `command` has stored on any branch.
fn import_events(base: &Path, command: &str) -> Vec<CValue> {
    use fid_journal::{Field, Journal};
    let store = Store::open(&base.join("p"), OpenMode::Write).unwrap();
    let mut found = Vec::new();
    Journal::on_store(&store, "record")
        .unwrap()
        .for_each_verified_entry::<()>(|entry| {
            let Some(Arr(events)) = entry.payload.values.get(&Field::Events) else { return Ok(()) };
            for event in events {
                let event = Event::from_value(event.clone()).unwrap();
                if text_at(event.body(), &["command"]).as_deref() == Some(command) {
                    found.push(event.body().clone());
                }
            }
            Ok(())
        })
        .unwrap()
        .unwrap();
    found
}

fn agent(base: &Path, client: &str) -> Track {
    let roots =
        Roots::from_value(&Arr(vec![root(base, "work", "export"), root(&base.join("in"), "src", "import")])).unwrap();
    let mut h = InProcessHost::with_agent(plain_host(), client, roots, Composition::workspace().unwrap()).unwrap();
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    tracker(h.into_transport())
}

#[test]
fn dfq_history_keeps_part_identity_and_links_by_id_then_name_after_reopen() {
    let base = start("dfq-series");
    let write = |key: &str, name: &str, stage: u32, actual: &str| {
        let data = format!(
            "K0100 1\nK1001 P1\nK1900 source_software=Gauge\nK2001/1 {key}\nK2002/1 {name}\nK2142/1 mm\nK0001/1/{stage} {actual}\n"
        );
        fs::write(base.join("in/series.dfq"), data).unwrap();
    };
    let import = |create: bool| {
        let mut params = vec![("source", s("root:src/series.dfq"))];
        if create {
            params.push(("create_missing", CValue::Bool(true)));
        }
        send(&mut project(&base), "import.results_aqdef@1", obj(&params))
    };
    let export = |name: &str| {
        let reply = send(
            &mut project(&base),
            "export.results_aqdef@1",
            obj(&[("stages", s("active")), ("target", s(&format!("root:work/{name}")))]),
        );
        assert_eq!(reply.outcome, Outcome::Committed, "{reply:?}");
        fs::read_to_string(base.join(name)).unwrap()
    };
    write("C1", "Bore", 1, "3.500");
    assert!(import(false).error.is_some());
    assert!(journal_headers(&base.join("p")).is_empty());
    let created = import(true);
    assert_eq!(created.outcome, Outcome::Committed, "{created:?}");
    let one = export("one.dfq");
    assert!(one.lines().any(|l| l == "K1001 P1"), "{one}");
    assert!(one.contains("K0001/1/1 3.500"));
    write("other", "Bore", 7, "3.510");
    let linked = import(false);
    assert_eq!(linked.outcome, Outcome::Committed, "{linked:?}");
    let history = export("history.dfq");
    assert!(history.lines().any(|l| l == "K1001 P1"));
    assert!(history.contains("K0100 1") && history.contains("K2001/1 C1"), "{history}");
    assert!(history.contains("K0001/1/1 3.500") && history.contains("K0001/1/7 3.510"), "{history}");
    write("C1", "Renamed", 8, "3.520");
    let exact = import(false);
    assert_eq!(exact.outcome, Outcome::Committed, "{exact:?}");
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn results_match_characteristic_items_in_a_saved_qif_document() {
    let base = start("qif-matching");
    fs::write(base.join("in/item.json"), br#"{"$form":"qif-json/lossless@1","DiameterCharacteristicItem":{"@id":42,"Name":"Bore","CharacteristicNominalId":{"$value":1}}}"#).unwrap();
    let item =
        send(&mut project(&base), "import.qif_json@1", obj(&[("source", s("root:src/item.json")), ("unit", s("mm"))]));
    assert_eq!(item.outcome, Outcome::Committed, "{item:?}");
    source(&base, "io/res/csv/in/user_map.json", "map.json");
    fs::write(base.join("in/source.csv"), "characteristic_id;actual;unit\n42;3,50;mm\n").unwrap();
    let csv = send(
        &mut project(&base),
        "import.results_csv@1",
        obj(&[("source", s("root:src/source.csv")), ("map", s("root:src/map.json")), ("source_software", s("Gauge"))]),
    );
    assert_eq!(csv.outcome, Outcome::Committed, "{csv:?}");
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn a_stored_transcription_exports_through_both_dfq_project_commands() {
    let base = start("dfq-project");
    source(&base, "io/res/csv/in/user_map.json", "map.json");
    let map = base.join("in/map.json");
    let mapped = fs::read_to_string(&map)
        .unwrap()
        .replace(r#""columns": ["#, r#""columns": [{"field":"part_id","header":"part_id","required":true},"#);
    fs::write(map, mapped).unwrap();
    fs::write(base.join("in/input.csv"), "part_id;characteristic_id;actual;unit\nP1;C01;3,500;mm\n").unwrap();
    let import = send(
        &mut project(&base),
        "import.results_csv@1",
        obj(&[
            ("source", s("root:src/input.csv")),
            ("map", s("root:src/map.json")),
            ("source_software", s("Gage")),
            ("create_missing", CValue::Bool(true)),
            ("source_version", s("2")),
        ]),
    );
    assert_eq!(import.outcome, Outcome::Committed, "{import:?}");
    let dfq = send(
        &mut project(&base),
        "export.results_aqdef@1",
        obj(&[("stages", s("active")), ("target", s("root:work/out.dfq"))]),
    );
    assert_eq!(dfq.outcome, Outcome::Committed, "{dfq:?}");
    let text = fs::read_to_string(base.join("out.dfq")).unwrap();
    assert!(text.contains("K0001/1/1 3.500") && text.contains("transcribed|RESULTS_ONLY|Gage|2"), "{text}");
    fs::create_dir(base.join("piweb")).unwrap();
    let piweb = send(
        &mut project(&base),
        "export.results_piweb@1",
        obj(&[("stages", s("active")), ("target_dir", s("root:work/piweb"))]),
    );
    assert_eq!(piweb.outcome, Outcome::Committed, "{piweb:?}");
    assert_eq!(fs::read_dir(base.join("piweb")).unwrap().count(), 1);
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn catalog_reads_every_transcription_from_the_committed_batch_without_the_csv() {
    let base = start("import-and-index");
    source(&base, "io/res/csv/in/user_map.json", "map.json");
    let csv = base.join("in/results.csv");
    fs::write(&csv, "characteristic_id;actual;unit\nC01;0,0100;mm\nC02;0,0200;mm\n").unwrap();
    let import = || {
        send(
            &mut project(&base),
            "import.results_csv@1",
            obj(&[
                ("source", s("root:src/results.csv")),
                ("map", s("root:src/map.json")),
                ("source_software", s("Caliper")),
                ("source_version", s("1.5")),
                ("create_missing", CValue::Bool(true)),
            ]),
        )
    };
    let imported = import();
    assert_eq!(imported.outcome, Outcome::Committed, "{imported:?}");
    fs::remove_file(&csv).unwrap();
    fs::remove_file(base.join("in/map.json")).unwrap();
    let before = journal_headers(&base.join("p"));
    let session = || {
        let h = host(plain_host(), PortKind::Cli, roots("work", "export", &base))
            .with_catalog_settings(base.join("settings"));
        tracker(h.into_transport())
    };
    let registered = send(&mut session(), "stats.register_catalog@1", obj(&[("project", s("root://work/p"))]));
    assert_eq!(registered.outcome, Outcome::Committed, "{registered:?}");
    let query = |count| {
        let reply = send(&mut session(), "stats.query_results@1", obj(&[]));
        assert_eq!(reply.outcome, Outcome::Computed, "{reply:?}");
        let Some(Obj(page)) = reply.result else { panic!() };
        let Arr(rows) = &page["entries"] else { panic!() };
        assert_eq!(rows.len(), count, "{page:?}");
        rows.clone()
    };
    let rows = query(2);
    let mut values = std::collections::BTreeSet::new();
    for row in &rows {
        assert_eq!(text_at(row, &["journal_entry_hash"]), imported.journal_entry_hash);
        assert_eq!(text_at(row, &["transcription", "result", "value", "unit"]), Some("mm".into()));
        let Obj(fields) = row else { panic!() };
        assert_eq!(fields["value"], CValue::Null, "a transcription is not a native SI measurement");
        values.insert(text_at(row, &["transcription", "result", "value", "text"]).unwrap());
    }
    assert_eq!(values, ["0.0100".to_owned(), "0.0200".to_owned()].into_iter().collect());
    let refresh = send(&mut session(), "stats.reindex_catalog@1", obj(&[]));
    assert_eq!(refresh.outcome, Outcome::Committed, "{refresh:?}");
    assert_eq!(query(2), rows);
    assert_eq!(journal_headers(&base.join("p")), before);
    // The source ID is stable across placements. A new target stage
    // still needs two new rows when the next query catches up.
    let make = |command: &str, args: &[(&str, CValue)], name: &str| {
        let reply = send(&mut project(&base), command, obj(args));
        assert_eq!(reply.outcome, Outcome::Committed, "{reply:?}");
        text_at(&reply.result.unwrap(), &[name]).unwrap()
    };
    let part = make("project.create_part@1", &[("label", s("P"))], "part");
    let rev = make("project.create_revision@1", &[("part", s(&part)), ("label", s("A"))], "revision");
    let plan = make("project.create_plan@1", &[("revision", s(&rev))], "plan");
    let run = make("project.create_run@1", &[("plan", s(&plan)), ("revision", s(&rev))], "run");
    let stage = make("project.add_stage@1", &[("run", s(&run)), ("label", s("B"))], "stage");
    make("project.set_active_stage@1", &[("stage", s(&stage))], "stage");
    fs::write(&csv, "characteristic_id;actual;unit\nC01;0,0100;mm\nC02;0,0200;mm\n").unwrap();
    source(&base, "io/res/csv/in/user_map.json", "map.json");
    let repeated = import();
    assert_eq!(repeated.outcome, Outcome::Committed, "{repeated:?}");
    let all = query(4);
    let ids = all.iter().map(|v| text_at(v, &["record_id"]).unwrap()).collect::<std::collections::BTreeSet<_>>();
    assert_eq!(ids.len(), 4);
    assert_eq!(all.iter().filter(|v| text_at(v, &["stage"]).as_deref() == Some(stage.as_str())).count(), 2);
    fs::remove_dir_all(base).unwrap();
}
