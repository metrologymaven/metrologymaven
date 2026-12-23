//! Synthetic project reader. No catalog writer receives a writable project.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use fid_catalog::{
    index::{Change, JournalEntry, JournalView, Sources},
    query::*,
    register::{Commands, UserSettings},
    share::lock::*,
    *,
};
use fid_io_reg::Principal;
use fid_project::Uuid;
use fid_types::Digest;
use std::{
    cell::Cell,
    fs,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

static NEXT: AtomicUsize = AtomicUsize::new(0);
struct Dir(PathBuf);
impl Dir {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "fid-index-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
    fn open(&self) -> Catalog {
        Catalog::open(&self.0.join("catalog.sqlite"), Mode::ReadWrite).unwrap()
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn hash(i: u64) -> Digest {
    Digest::from_bytes(fid_canon::digest_bytes(&i.to_be_bytes()).0)
}
fn text(s: &str) -> CatalogText {
    CatalogText::new(s)
}
fn record(id: Uuid, i: u64) -> CatalogEntryRow {
    CatalogEntryRow {
        project_id: id,
        record_id: text(&format!("r{i:09}")),
        part: text(&format!("P{}", (i + 42) % 5)),
        revision: None,
        plan: text("plan"),
        run: text("run"),
        stage: text("first"),
        characteristic: text(&format!("C{}", (i + 42) / 5 % 10)),
        timestamp: text("2026-01-02T00:00:00Z"),
        value: None,
        decision_outcome: DecisionOutcome::NotDecidable,
        rule_id: None,
        evaluation_basis: EvaluationBasis::ResultsOnly,
        uec_class: UecClass::Uec0,
        labels: EvidenceLabels { claimed: false, declared_input: false, uncharacterized_input: false },
        interpretation: Interpretation::Provisional,
        record_status: RecordStatus::Active,
        journal_seq: i,
        journal_entry_hash: hash(i),
        entry_status: EntryStatus::Ok,
    }
}
struct Projects {
    sizes: [Cell<u64>; 3],
    reads: Cell<usize>,
    missing: Cell<bool>,
    rewritten: Cell<bool>,
    fail: Cell<Option<u64>>,
    void: Cell<bool>,
}
impl Projects {
    fn new() -> Self {
        let sizes: [u64; 3] =
            serde_json::from_str(include_str!("../../../fixtures/rpt/catalog/three_projects/counts.json")).unwrap();
        Self {
            sizes: sizes.map(Cell::new),
            reads: Cell::new(0),
            missing: Cell::new(false),
            rewritten: Cell::new(false),
            fail: Cell::new(None),
            void: Cell::new(false),
        }
    }
}
struct Reader<'a> {
    source: &'a Projects,
    id: usize,
}
impl Sources for Projects {
    fn open_approved(&self, h: &str) -> Option<Box<dyn JournalView + '_>> {
        let id = match h {
            "root://projects/p1" => 1,
            "root://projects/p2" => 2,
            "root://projects/p3" if !self.missing.get() => 3,
            _ => return None,
        };
        Some(Box::new(Reader { source: self, id }))
    }
}
impl JournalView for Reader<'_> {
    fn project_id(&self) -> Uuid {
        Uuid::from_u128(self.id as u128)
    }
    fn head(&self) -> u64 {
        self.source.sizes[self.id - 1].get()
    }
    fn hash_at(&self, i: u64) -> Option<Digest> {
        Some(hash(if self.source.rewritten.get() && self.id == 1 { 0 } else { i }))
    }
    fn read(&self, i: u64) -> Result<JournalEntry, CatalogError> {
        if self.source.fail.get() == Some(i) {
            return Err(CatalogError::Io("interrupted".into()));
        }
        self.source.reads.set(self.source.reads.get() + 1);
        let change = if self.id == 1 && self.source.void.get() && i == 121 {
            Change::Void(text("r000000001"))
        } else if self.id == 1 && self.source.void.get() && i == 122 {
            Change::Supersede(text("r000000002"))
        } else {
            Change::Commit(Box::new(record(self.project_id(), i)))
        };
        Ok(JournalEntry { change, hash: hash(i) })
    }
}
#[test]
fn commands_incremental_and_idempotent() {
    let dir = Dir::new();
    let p = Projects::new();
    let mut s = UserSettings::default();
    let mut c = dir.open();
    let mut api = Commands { catalog: &mut c, sources: &p, settings: &mut s };
    assert_eq!(commands::definitions().unwrap().len(), 5);
    let mut src = fid_project::live_source();
    let arg = br#"{"project":"root://projects/p1"}"#;
    let id = Uuid::from_u128(1);
    let r = api.dispatch(register::REGISTER, arg, Principal::Agent, &mut src).unwrap();
    assert_eq!(r["status"], "registered");
    assert_eq!(api.catalog.project(&id).unwrap().unwrap().indexed, None);
    let d = content_digest(api.catalog).unwrap();
    assert_eq!(
        api.dispatch(register::REGISTER, arg, Principal::Agent, &mut src).unwrap()["status"],
        "already_registered"
    );
    assert_eq!(api.settings.events.len(), 1);
    assert_eq!(content_digest(api.catalog).unwrap(), d);
    for input in ["../p1", "root://projects/../test", "C:\\raw\\p1"] {
        assert!(api.register(Principal::Agent, input).is_err());
    }
    // The handle as the file policy writes it names the same project, and is kept in the form of the catalog.
    assert_eq!(api.register(Principal::Script, "root:projects/p1").unwrap().status(), "already_registered");
    for project in ["root:projects/p2", "root://projects/p3"] {
        api.register(Principal::Script, project).unwrap();
    }
    let kept = |n: u128| api.catalog.project(&Uuid::from_u128(n)).unwrap().unwrap().handle;
    assert_eq!([kept(2), kept(3)], ["root://projects/p2", "root://projects/p3"].map(CatalogText::new));
    api.reindex(None).unwrap();
    assert_eq!(api.catalog.count_entries().unwrap(), 160);
    assert_eq!(api.catalog.entry(&id, &text("r000000001")).unwrap().unwrap().journal_entry_hash, hash(1));
    p.reads.set(0);
    p.sizes[1].set(50);
    let all = api.dispatch(query::COMMAND, b"{}", Principal::Agent, &mut src).unwrap();
    assert_eq!(p.reads.get(), 10);
    assert_eq!(all["entries"].as_array().unwrap().len(), 170);
    p.sizes[0].set(122);
    p.void.set(true);
    p.missing.set(true);
    let result = api.reindex(None).unwrap();
    assert_eq!(result[0].updated, 2);
    assert_eq!(result[2].status, index::Status::Unavailable);
    assert_eq!(api.catalog.entry(&id, &text("r000000001")).unwrap().unwrap().record_status, RecordStatus::Voided);
    assert_eq!(api.catalog.entry(&id, &text("r000000002")).unwrap().unwrap().record_status, RecordStatus::Superseded);
    p.rewritten.set(true);
    assert_eq!(api.reindex(None).unwrap()[0].status, index::Status::HeadMismatch);
    assert_eq!(api.catalog.entry(&id, &text("r000000001")).unwrap().unwrap().entry_status, EntryStatus::Unverified);
    assert_eq!(api.unregister(id).unwrap(), 120);
    assert_eq!(api.catalog.count_entries().unwrap(), 50);
    assert!(api.catalog.project(&id).unwrap().is_none());
}
fn seeded(c: &mut Catalog, p: &Projects, n: u64) {
    p.sizes[0].set(n);
    let mut s = UserSettings::default();
    let mut api = Commands { catalog: c, sources: p, settings: &mut s };
    api.register(Principal::Agent, "root://projects/p1").unwrap();
}
#[test]
fn failed_suffix_rolls_back() {
    let a = Dir::new();
    let b = Dir::new();
    let mut c = a.open();
    let mut d = b.open();
    let p = Projects::new();
    seeded(&mut c, &p, 100);
    seeded(&mut d, &p, 100);
    p.fail.set(Some(51));
    assert!(index::catch_up(&mut c, &p).is_err());
    assert_eq!(c.count_entries().unwrap(), 0);
    assert!(c.projects().unwrap()[0].indexed.is_none());
    p.fail.set(None);
    index::catch_up(&mut c, &p).unwrap();
    index::catch_up(&mut d, &p).unwrap();
    assert_eq!(content_digest(&c).unwrap(), content_digest(&d).unwrap());
}
#[test]
fn query_10k_and_versioned_settings() {
    let a = Dir::new();
    let mut c = a.open();
    let p = Projects::new();
    seeded(&mut c, &p, 10_000);
    index::catch_up(&mut c, &p).unwrap();
    let mut q = CatalogQuery::default();
    q.filters.part = Some("P1".into());
    q.filters.characteristic = Some("C3".into());
    let all = execute(&c, &q).unwrap().entries;
    assert_eq!(all.len(), 200);
    assert!(all.windows(2).all(|w| sort_tuple(&w[0], &[]) < sort_tuple(&w[1], &[])));
    q.page_size = 7;
    let mut paged = vec![];
    loop {
        let page = execute(&c, &q).unwrap();
        paged.extend(page.entries);
        q.cursor = page.next;
        if q.cursor.is_none() {
            break;
        }
    }
    assert_eq!(paged, all);
    let mut src = fid_project::live_source();
    let mut saved = saved::SavedQueries::default();
    let v1 = saved.save(None, "Bore C3", &q, &mut src).unwrap().clone();
    let mut next = q.clone();
    next.filters.from = Some("2025-01-02T00:00:00Z".into());
    assert_eq!(saved.save(Some(v1.id), "Bore C3", &next, &mut src).unwrap().version, 2);
    assert_eq!(saved.resolve(v1.id, 1).unwrap().digest, v1.digest);
    assert_eq!(saved::SavedQueries::replay(saved.journal()).unwrap(), saved);
    next.cursor = execute(&c, &q).unwrap().next;
    assert!(matches!(execute(&c, &next), Err(QueryError::Mismatch)));
    assert!(saved.save(None, "Bore C3", &next, &mut src).is_err());
    assert_eq!(saved.journal().len(), 2);
    q.filters.characteristic = Some("x' OR 1=1 --".into());
    assert!(execute(&c, &q).unwrap().entries.is_empty());
    assert!(CatalogQuery::parse(br#"{"sort":["bad"]}"#).is_err());
    assert!(CatalogQuery::parse(br#"{"alien":true}"#).is_err());
}
#[test]
#[ignore = "manual 1M-entry reference-machine benchmark"]
fn query_1m() {
    let a = Dir::new();
    let mut c = a.open();
    let p = Projects::new();
    seeded(&mut c, &p, 1_000_000);
    index::catch_up(&mut c, &p).unwrap();
    let mut q = CatalogQuery::default();
    q.filters.part = Some("P1".into());
    q.filters.characteristic = Some("C3".into());
    let t = std::time::Instant::now();
    let page = execute(&c, &q).unwrap();
    let elapsed = t.elapsed();
    assert_eq!(page.entries.len(), 500);
    eprintln!("1M first page {elapsed:?}");
    assert!(elapsed.as_secs() < 1);
}
#[test]
fn publication_and_digest() {
    let dir = Dir::new();
    assert_eq!(probe(&dir.0), ShareSafety::Safe);
    let lock = WriterLock::acquire(&dir.0, "a").unwrap();
    assert!(matches!(WriterLock::acquire(&dir.0,"b"),Err(LockError::Locked(h)) if h.owner=="a"));
    let mut c = dir.open();
    let p = Projects::new();
    seeded(&mut c, &p, 100);
    index::catch_up(&mut c, &p).unwrap();
    let digest = lock.finish(&c).unwrap();
    let snapshot = open_snapshot(&dir.0).unwrap();
    assert_eq!(snapshot.mode(), Mode::ReadOnly);
    assert_eq!(snapshot.count_entries().unwrap(), 100);
    drop(snapshot);
    fs::write(dir.0.join(format!("{}.sqlite", digest.hex())), b"damaged").unwrap();
    assert!(matches!(open_snapshot(&dir.0), Err(LockError::SnapshotDigestMismatch)));
}

#[test]
fn historical_map_preserves_source_and_reuses_keys() {
    use fid_catalog::import::map::*;
    use fid_io_res::trans::model::{transcribe, SourceInfo, SourceRow};
    use std::collections::BTreeMap;
    let data = include_str!("../../../fixtures/rpt/catalog/history_csv_two_parts/data.csv");
    let lines: Vec<_> = data.lines().skip(1).collect();
    let mut input = vec![];
    for (n, chunk) in lines.chunks(12).enumerate() {
        let mut samples = BTreeMap::new();
        let mut rows = vec![];
        for (i, line) in chunk.iter().enumerate() {
            let f: Vec<_> = line.split(',').collect();
            samples.insert(i, Sample { revision: None, timestamp: f[1].to_owned(), serial_or_sample: f[2].to_owned() });
            rows.push(SourceRow {
                part: Some(f[0].to_owned()),
                characteristic: Some(f[3].to_owned()),
                value: Some(f[4].to_owned()),
                unit: Some("mm".to_owned()),
                ..SourceRow::default()
            });
        }
        let mut src = fid_project::live_source();
        let existing = Vec::<Uuid>::new();
        let ids = fid_project::IdService::new(Uuid::from_u128(255), &mut src, &existing);
        let source = SourceInfo {
            file_sha256: hash(n as u64),
            software: "Historical lab".into(),
            version: None,
            imported_at: "2026-01-01T00:00:00Z".into(),
            format: "csv".into(),
        };
        let trans = transcribe(&rows, &source, &ids).unwrap();
        input.extend(inputs(&trans, &samples).unwrap());
    }
    let mut view = HistoricalProjectView { project_id: Uuid::from_u128(19), existing: BTreeMap::new() };
    let x = plan(&input, &view).unwrap();
    assert_eq!(
        (x.new_parts.len(), x.new_revisions.len(), x.new_runs.len(), x.new_chars.len(), x.records.len()),
        (2, 2, 3, 12, 36)
    );
    for (r, i) in x.records.iter().zip(&input) {
        assert_eq!(r.source_characteristic, i.characteristic.as_ref().unwrap().as_str());
        assert_eq!(r.timestamp, i.sample.timestamp);
        assert_eq!(r.source_software, i.software);
        assert_eq!(r.evaluation_basis, "RESULTS_ONLY")
    }
    assert_eq!(x.canonical_json().unwrap(), plan(&input, &view).unwrap().canonical_json().unwrap());
    for e in x.new_parts.iter().chain(&x.new_revisions).chain(&x.new_runs).chain(&x.new_chars) {
        view.existing.insert(e.key.clone(), e.id.parse().unwrap());
    }
    let y = plan(&input, &view).unwrap();
    assert!(y.new_parts.is_empty() && y.new_revisions.is_empty() && y.new_runs.is_empty() && y.new_chars.is_empty());
    input[4].characteristic = None;
    assert_eq!(plan(&input, &view).unwrap_err().at, 4);
}

#[test]
fn the_same_id_in_two_plans_is_two_characteristics() {
    let dir = Dir::new();
    let mut catalog = dir.open();
    let sources = Projects::new();
    seeded(&mut catalog, &sources, 0);
    let mut settings = UserSettings::default();
    let mut api = Commands { catalog: &mut catalog, sources: &sources, settings: &mut settings };
    api.register(Principal::Script, "root://projects/p2").unwrap();
    let ids: Vec<Uuid> = catalog.projects().unwrap().iter().map(|p| p.project_id).collect();
    // Project, plan, characteristic and part of each entry.
    let rows = [
        (0, "A", "1", "P1"),
        (0, "B", "1", "P2"),
        (0, "import.results_csv@1", "1", "P1"),
        (0, "A", "2", "P1"),
        (0, "import.results_csv@1", "2", "P1"),
        (1, "B", "2", "P1"),
        // Both a plan and an ID may have a slash in them.
        (1, "C", "x/1", "P1"),
        (1, "C/x", "3", "P1"),
    ];
    for (i, (project, plan, characteristic, part)) in rows.into_iter().enumerate() {
        let mut row = record(ids[project], i as u64 + 1);
        (row.plan, row.characteristic, row.part) = (text(plan), text(characteristic), text(part));
        catalog.insert_entry(&row).unwrap();
    }
    let find = |name: &str, part: Option<&str>| {
        let mut q = CatalogQuery::default();
        (q.filters.characteristic, q.filters.part) = (Some(name.into()), part.map(Into::into));
        let mut found: Vec<_> =
            execute(&catalog, &q)?.entries.into_iter().map(|e| e.record_id.as_display().to_string()).collect();
        found.sort();
        Ok::<_, QueryError>(found)
    };
    let records = |ids: &[usize]| ids.iter().map(|i| format!("r{:09}", i + 1)).collect::<Vec<_>>();
    for (name, part, want) in [
        ("A/1", None, &[0][..]),
        ("B/1", None, &[1]),
        ("import.results_csv@1/1", None, &[2]),
        // One plan of this part has it; the import may be of that plan.
        ("1", Some("P1"), &[0, 2]),
        ("1", Some("P2"), &[1]),
        // Two projects may have plans of their own for it.
        ("2", None, &[3, 4, 5]),
        ("C/x/1", None, &[6]),
        ("x/1", None, &[6]),
        ("C/x/3", None, &[7]),
        ("D/1", None, &[]),
        ("/", None, &[]),
    ] {
        assert_eq!(find(name, part).unwrap(), records(want), "{name} {part:?}");
    }
    let refused = find("1", None).unwrap_err();
    assert_eq!(refused.code(), "stats.characteristic_ambiguous");
    assert!(refused.to_string().ends_with("Name it with its plan: A/1 or B/1"), "{refused}");
}
#[test]
fn mixed_timestamp_precision_has_consistent_bounds_and_cursor_order() {
    let dir = Dir::new();
    let mut catalog = dir.open();
    seeded(&mut catalog, &Projects::new(), 0);
    let project = catalog.projects().unwrap()[0].project_id;
    for (i, fraction) in ["500", "010", "01", ""].iter().enumerate() {
        let mut row = record(project, (i + 1) as u64);
        if !fraction.is_empty() {
            row.timestamp = text(&format!("2026-01-02T00:00:00.{fraction}Z"));
        }
        catalog.insert_entry(&row).unwrap();
    }
    let mut q = CatalogQuery { sort: vec![SortKey::Timestamp], page_size: 1, ..Default::default() };
    q.filters.from = Some("2026-01-02T00:00:00Z".into());
    q.filters.until = Some("2026-01-02T00:00:00.500Z".into());
    for want in ["00Z", "00.010Z", "00.01Z"] {
        let page = execute(&catalog, &q).unwrap();
        assert_eq!(page.entries.len(), 1);
        assert!(page.entries[0].timestamp.as_display().to_string().ends_with(want));
        q.cursor = page.next;
    }
    assert!(q.cursor.is_none());
    for date in ["2026-01-02T00:00:00.000Z", "2026-02-29T00:00:00Z", "2026-01-03T00:00:00.Z"] {
        q.filters.until = Some(date.into());
        assert!(q.validate().is_err());
    }
}
