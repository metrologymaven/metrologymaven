//! Index the canonical IO.RES.TRANS.MODEL corpus wrapped in an IO.REG
//! import event, with the same manifest, tree and digest-addressed payloads
//! as the composition. The catalog never opens the original input files.
#![allow(clippy::unwrap_used)]
use fid_canon::{digest_bytes, parse, to_canonical_bytes, CValue as V};
use fid_catalog::{
    index::{self, Change, JournalEntry, JournalView, Sources},
    register::{Commands, UserSettings},
    *,
};
use fid_io_reg::{
    env::import::{self, ImportEvent},
    FormatId, Location, Principal, RootHandle,
};
use fid_project::{SystemSource, Uuid};
use fid_types::{CommandId, Digest};
use serde_json::{json, Value};
use std::{cell::Cell, collections::BTreeMap};

const CSV: &str = "import.results_csv@1";
const AQDEF: &str = "import.results_aqdef@1";
fn project() -> Uuid {
    Uuid::from_u128(108)
}
fn sha(v: &V) -> Digest {
    Digest::from_bytes(digest_bytes(&to_canonical_bytes(v).unwrap()).0)
}
fn canon(v: &Value) -> V {
    parse(&serde_json::to_vec(v).unwrap()).unwrap()
}
fn json_value(v: &V) -> Value {
    serde_json::from_slice(&to_canonical_bytes(v).unwrap()).unwrap()
}

fn batch(command: &str) -> (V, Value) {
    at_stage(command, Uuid::from_u128(301))
}
fn at_stage(command: &str, stage: Uuid) -> (V, Value) {
    changed(command, stage, |_| {})
}
fn changed(command: &str, stage: Uuid, change: impl Fn(&mut Value)) -> (V, Value) {
    let mut source: Value =
        serde_json::from_slice(include_bytes!("../../../fixtures/io/res/trans/model/rows_basic.out.json")).unwrap();
    // The transcription model accepts 4096 bytes, including multibyte text.
    source["results"][0]["characteristic"] = json!("é".repeat(2048));
    source["results"][0]["part"] = json!("P".repeat(4096));
    change(&mut source);
    let input = Digest::parse(source["record"]["file_sha256"].as_str().unwrap()).unwrap();
    let mut entities = Vec::new();
    let mut hashes = Vec::new();
    let mut values = BTreeMap::new();
    let mut tree = Vec::new();
    for (i, doc) in std::iter::once(&source["record"]).chain(source["results"].as_array().unwrap()).enumerate() {
        let id = import::entity_id(project(), &input, &stage, i as u64, None).unwrap();
        let kind = if i == 0 { "results.transcription_record" } else { "results.transcribed_result" };
        let value = canon(doc);
        let hash = sha(&value);
        entities.push(id);
        hashes.push(hash);
        values.insert(hash.to_string(), value);
        tree.push(canon(&json!({"id":id.to_string(),"type":kind,"name":doc["id"]})));
        tree.push(canon(&json!({"element":id.to_string(),"stage":stage.to_string(),"digest":hash.to_string()})));
    }
    let manifest = parse(&import::blob_manifest(&hashes).unwrap()).unwrap();
    let provenance = canon(&json!({"file_sha256":input.to_string()}));
    let record = ImportEvent {
        command: CommandId::parse(command).unwrap(),
        principal: Principal::Human,
        source: Location::handle(RootHandle::parse("root://lab/measurements").unwrap()).unwrap(),
        format: FormatId::new(if command == CSV { "results-csv" } else { "results-aqdef" }).unwrap(),
        format_named: true,
        name: None,
        unit: None,
        kept_source: None,
        stage,
        options: V::Obj(BTreeMap::new()),
        provenance_sha256: sha(&provenance),
        provenance,
        report_sha256: sha(&canon(&source)),
        blob_manifest: sha(&manifest),
        blob_count: entities.len() as u64,
        entities,
    };
    let v = V::Obj(BTreeMap::from([
        ("record".into(), record.to_value()),
        ("tree".into(), V::Arr(tree)),
        ("values".into(), V::Obj(values)),
        ("manifest".into(), manifest),
    ]));
    (parse(&to_canonical_bytes(&v).unwrap()).unwrap(), source)
}
struct Log {
    command: &'static str,
    body: V,
    ids: Vec<CatalogText>,
    length: Cell<u64>,
    reads: Cell<usize>,
    duplicate: Cell<bool>,
    second_stage: bool,
}
impl Log {
    fn new(command: &'static str) -> Self {
        let (body, _) = batch(command);
        let ids = json_value(&body)["record"]["entities"]
            .as_array()
            .unwrap()
            .iter()
            .skip(1)
            .map(|v| CatalogText::new(v.as_str().unwrap()))
            .collect();
        Self {
            command,
            body,
            ids,
            length: Cell::new(1),
            reads: Cell::new(0),
            duplicate: Cell::new(false),
            second_stage: false,
        }
    }
}
impl Sources for Log {
    fn open_approved(&self, _: &str) -> Option<Box<dyn JournalView + '_>> {
        Some(Box::new(self))
    }
}
impl JournalView for &Log {
    fn project_id(&self) -> Uuid {
        project()
    }
    fn head(&self) -> u64 {
        self.length.get()
    }
    fn hash_at(&self, seq: u64) -> Option<Digest> {
        Some(Digest::from_bytes([seq as u8; 32]))
    }
    fn read(&self, seq: u64) -> Result<JournalEntry, CatalogError> {
        self.reads.set(self.reads.get() + 1);
        let release = Digest::from_bytes([77; 32]);
        let change = match seq {
            1 => {
                let import = || index::transcription_changes(project(), self.command, &self.body);
                if self.duplicate.get() {
                    Change::Batch(vec![import()?, import()?])
                } else {
                    import()?
                }
            }
            2 if self.second_stage => {
                let (body, _) = at_stage(self.command, Uuid::from_u128(302));
                index::transcription_changes(project(), self.command, &body)?
            }
            2 => {
                // A named header output addresses a tree element, whose id
                // differs from the embedded transcription's stable result id.
                let entities = &json_value(&self.body)["record"]["entities"];
                Change::Batch(vec![
                    Change::Output { record: CatalogText::new(entities[1].as_str().unwrap()), digest: release },
                    Change::Output { record: self.ids[1].clone(), digest: release },
                ])
            }
            3 => Change::SupersedeDigest(Digest::from_bytes([99; 32])),
            4 => Change::SupersedeDigest(release),
            5 => {
                let manifest = &json_value(&self.body)["manifest"];
                Change::SupersedeDigest(Digest::parse(manifest[0].as_str().unwrap()).unwrap())
            }
            _ => Change::Other,
        };
        Ok(JournalEntry { hash: self.hash_at(seq).unwrap(), change })
    }
}
fn catalog() -> Catalog {
    let mut catalog = Catalog::scratch().unwrap();
    catalog
        .insert_project(&ProjectRow {
            project_id: project(),
            handle: CatalogText::new("root://lab/p"),
            indexed: None,
            availability: Availability::Available,
        })
        .unwrap();
    catalog
}
#[test]
fn imported_rows_retain_source_claims_and_lexical_values_without_platform_uncertainty() {
    for command in [CSV, AQDEF] {
        let mut catalog = catalog();
        let log = Log::new(command);
        let result = index::catch_up(&mut catalog, &log).unwrap();
        assert_eq!(result[0].added, 5);
        let (_, fixture) = batch(command);
        let mut settings = UserSettings::default();
        let page = Commands { catalog: &mut catalog, settings: &mut settings, sources: &log }
            .dispatch(query::COMMAND, b"{}", Principal::Human, &mut SystemSource)
            .unwrap();
        let entries = page["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 5);
        for expected in fixture["results"].as_array().unwrap() {
            let row = entries.iter().find(|row| row["transcription"]["result"]["id"] == expected["id"]).unwrap();
            assert_eq!(row["transcription"]["result"], *expected);
            assert_eq!(row["characteristic"], expected["characteristic"]);
            if !expected["part"].is_null() {
                assert_eq!(row["part"], expected["part"]);
            }
            assert_eq!(row["transcription"]["source"]["source_software"], "VendorX");
            assert_eq!(row["timestamp"], fixture["record"]["imported_at"]);
            assert_eq!(row["journal_entry_hash"], Digest::from_bytes([1; 32]).to_string());
            assert_eq!(row["decision_outcome"], expected["decision"]["outcome"]);
            assert_eq!(row["evaluation_basis"], expected["evaluation_basis"]);
            assert_eq!(row["value"], Value::Null);
            assert_eq!(row["uec_class"], "UEC-0");
        }
        assert_eq!(log.reads.get(), 1);
    }
}
/// An earlier version stored that 299.5 is inside of -0.01. The catalog does not repeat it, and finds it under no such
/// outcome.
#[test]
fn a_size_that_was_compared_with_a_deviation_conforms_no_more() {
    let mut catalog = catalog();
    let mut log = Log::new(CSV);
    (log.body, _) = changed(CSV, Uuid::from_u128(301), |source| {
        let result = &mut source["results"][0];
        result["value"]["text"] = json!("299.5");
        for (key, text) in [("value", "299.5"), ("nominal", "300"), ("lower_limit", "-0.01")] {
            result["as_reported"][key] = json!(text);
        }
        result["as_reported"]["upper_limit"] = Value::Null;
        assert_eq!((&result["side"], &result["decision"]["outcome"]), (&json!("INSIDE"), &json!("CONFORMS")));
    });
    index::catch_up(&mut catalog, &log).unwrap();
    let mut ask = |params: &str| {
        let mut settings = UserSettings::default();
        let page = Commands { catalog: &mut catalog, settings: &mut settings, sources: &log }
            .dispatch(query::COMMAND, params.as_bytes(), Principal::Human, &mut SystemSource)
            .unwrap();
        let of = |row: &Value| row["transcription"]["result"]["value"]["text"] == "299.5";
        page["entries"].as_array().unwrap().iter().find(|row| of(row)).cloned()
    };
    let row = ask("{}").unwrap();
    assert_eq!(row["decision_outcome"], "NOT_DECIDABLE");
    let result = &row["transcription"]["result"];
    assert_eq!(
        (&result["side"], &result["decision"]["reason"]),
        (&json!("UNDECIDABLE"), &json!("limits_not_comparable"))
    );
    assert_eq!(ask(r#"{"decision_outcome":"CONFORMS"}"#), None);
    assert!(ask(r#"{"decision_outcome":"NOT_DECIDABLE"}"#).is_some());
}
#[test]
fn unrelated_supersession_is_skipped_then_both_released_records_are_retained() {
    let mut catalog = catalog();
    let log = Log::new(CSV);
    log.length.set(3);
    let counts = index::catch_up(&mut catalog, &log).unwrap();
    assert_eq!((counts[0].added, counts[0].updated), (5, 0));
    log.length.set(4);
    let counts = index::catch_up(&mut catalog, &log).unwrap();
    assert_eq!((counts[0].added, counts[0].updated), (0, 2));
    assert_eq!(log.reads.get(), 4);
    for (i, id) in log.ids.iter().enumerate() {
        let row = catalog.entry(&project(), id).unwrap().unwrap();
        assert_eq!(row.record_status, if i < 2 { RecordStatus::Superseded } else { RecordStatus::Active });
        assert_eq!(row.journal_seq, 1);
        assert!(catalog.transcription(&row).unwrap().is_some());
    }
    log.length.set(5);
    let counts = index::catch_up(&mut catalog, &log).unwrap();
    assert_eq!(counts[0].updated, 3);
    assert_eq!(catalog.count_entries().unwrap(), 5);
}
#[test]
fn malformed_manifest_and_duplicate_commit_do_not_publish_partial_rows_or_cursor() {
    let mut catalog = catalog();
    let mut log = Log::new(CSV);
    let original = log.body.clone();
    let mut broken = json_value(&log.body);
    broken["tree"][11]["digest"] = broken["manifest"][0].clone();
    log.body = canon(&broken);
    assert!(index::catch_up(&mut catalog, &log).is_err());
    log.body = original;
    log.duplicate.set(true);
    assert!(index::catch_up(&mut catalog, &log).is_err());
    assert_eq!(catalog.count_entries().unwrap(), 0);
    assert!(catalog.project(&project()).unwrap().unwrap().indexed.is_none());
    log.duplicate.set(false);
    index::catch_up(&mut catalog, &log).unwrap();
    let mut fresh = self::catalog();
    index::catch_up(&mut fresh, &log).unwrap();
    assert_eq!(content_digest(&fresh).unwrap(), content_digest(&catalog).unwrap());
}

#[test]
fn the_same_input_has_distinct_records_at_two_stages_even_after_incremental_indexing() {
    for command in [CSV, AQDEF] {
        let mut log = Log::new(command);
        log.second_stage = true;
        let mut incremental = catalog();
        assert_eq!(index::catch_up(&mut incremental, &log).unwrap()[0].added, 5);
        log.length.set(2);
        assert_eq!(index::catch_up(&mut incremental, &log).unwrap()[0].added, 5);
        assert_eq!(log.reads.get(), 2);
        let mut fresh = catalog();
        assert_eq!(index::catch_up(&mut fresh, &log).unwrap()[0].added, 10);
        assert_eq!(content_digest(&fresh).unwrap(), content_digest(&incremental).unwrap());
    }
}
