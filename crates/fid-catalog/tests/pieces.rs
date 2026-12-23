//! A later result takes the place of an earlier one of the same stage only: each stage is a piece.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use fid_catalog::index::{catch_up, Change, JournalEntry, JournalView, Sources};
use fid_catalog::*;
use fid_project::Uuid;
use fid_types::Digest;

const PROJECT: Uuid = Uuid::from_u128(5);

fn hash(i: u64) -> Digest {
    Digest::from_bytes(fid_canon::digest_bytes(&i.to_be_bytes()).0)
}

fn text(s: &str) -> CatalogText {
    CatalogText::new(s)
}

/// Results 1 and 3 are of the first piece and 2 of the second.
fn row(i: u64) -> CatalogEntryRow {
    CatalogEntryRow {
        project_id: PROJECT,
        record_id: text(&format!("r{i}")),
        part: text("part"),
        revision: None,
        plan: text("plan"),
        run: text("run"),
        stage: text(if i == 2 { "second" } else { "first" }),
        characteristic: text("flat"),
        timestamp: text("2026-12-23T00:00:00Z"),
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

/// A journal of so many checks. Each says that it replaces the one before, or 3 that it replaces 1.
struct Log(u64);
impl JournalView for Log {
    fn project_id(&self) -> Uuid {
        PROJECT
    }
    fn head(&self) -> u64 {
        self.0
    }
    fn hash_at(&self, i: u64) -> Option<Digest> {
        Some(hash(i))
    }
    fn read(&self, i: u64) -> Result<JournalEntry, CatalogError> {
        let mut all = vec![Change::Commit(Box::new(row(i)))];
        if let Some(old) = [None, Some("r1"), Some("r1")][i as usize - 1] {
            all.push(Change::Replace { old: text(old), new: text(&format!("r{i}")) });
        }
        Ok(JournalEntry { hash: hash(i), change: Change::Batch(all) })
    }
}
impl Sources for Log {
    fn open_approved(&self, _: &str) -> Option<Box<dyn JournalView + '_>> {
        Some(Box::new(Log(self.0)))
    }
}

fn status(c: &Catalog) -> Vec<RecordStatus> {
    let of = |i: u64| c.entry(&PROJECT, &text(&format!("r{i}"))).unwrap().map(|r| r.record_status);
    (1..4).filter_map(of).collect()
}

#[test]
fn a_check_of_the_next_piece_replaces_nothing() {
    use RecordStatus::{Active, Superseded};
    let mut c = Catalog::scratch().unwrap();
    c.reconcile_projects(&[(PROJECT, text("root://work/p"))].into()).unwrap();
    catch_up(&mut c, &Log(2)).unwrap();
    assert_eq!(status(&c), [Active, Active]);
    catch_up(&mut c, &Log(3)).unwrap();
    assert_eq!(status(&c), [Superseded, Active, Active]);
}

/// The catalog that version 3 of the format would have: the second piece had replaced the first.
fn older(path: &std::path::Path, results: u64) {
    let mut c = Catalog::open(path, Mode::ReadWrite).unwrap();
    c.reconcile_projects(&[(PROJECT, text("root://work/p"))].into()).unwrap();
    catch_up(&mut c, &Log(results)).unwrap();
    drop(c);
    let conn = rusqlite::Connection::open(path).unwrap();
    conn.execute_batch(
        "DROP TABLE project_content; UPDATE catalog_meta SET schema_version=3;
         UPDATE entry SET record_status='superseded' WHERE record_id='r1';",
    )
    .unwrap();
}

struct Nowhere;
impl Sources for Nowhere {
    fn open_approved(&self, _: &str) -> Option<Box<dyn JournalView + '_>> {
        None
    }
}

/// An older catalog has the first piece again as soon as it is opened, also while its project is out of reach.
/// Then the project is read again from its first entry, once.
#[test]
fn an_older_catalog_gets_the_first_piece_back() {
    use RecordStatus::{Active, Superseded};
    let dir = std::env::temp_dir().join(format!("fid-pieces-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for (results, want) in [(2, vec![Active, Active]), (3, vec![Superseded, Active, Active])] {
        let path = dir.join(format!("{results}.sqlite"));
        older(&path, results);
        let mut c = Catalog::open(&path, Mode::ReadWrite).unwrap();
        assert_eq!((c.schema_version(), status(&c)), (LATEST, want.clone()));
        catch_up(&mut c, &Nowhere).unwrap();
        assert_eq!(status(&c), want);
        assert_eq!(catch_up(&mut c, &Log(results)).unwrap()[0].added, results);
        assert_eq!(status(&c), want);
        assert_eq!(catch_up(&mut c, &Log(results)).unwrap()[0].added, 0);
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// What the indexer took from a journal has a number. A catalog with another one is read again by itself, and
/// what is wrong in it is gone, whether an older or a newer program wrote it.
#[test]
fn another_content_number_reads_the_project_again() {
    let path = std::env::temp_dir().join(format!("fid-content-{}.sqlite", std::process::id()));
    let mut c = Catalog::open(&path, Mode::ReadWrite).unwrap();
    c.reconcile_projects(&[(PROJECT, text("root://work/p"))].into()).unwrap();
    catch_up(&mut c, &Log(3)).unwrap();
    let right = status(&c);
    let number = || {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.query_row("SELECT number FROM project_content", [], |r| r.get::<_, i64>(0)).unwrap()
    };
    for change in ["UPDATE project_content SET number=number+7", "DELETE FROM project_content"] {
        assert_eq!(number(), fid_catalog::index::CONTENT);
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(&format!("DELETE FROM entry WHERE record_id='r2'; {change};")).unwrap();
        drop(conn);
        assert_eq!(status(&c).len(), 2);
        catch_up(&mut c, &Log(3)).unwrap();
        assert_eq!(status(&c), right);
    }
    drop(c);
    for end in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{end}", path.display()));
    }
}

/// A program of schema 3 that had the catalog open when it was converted can still write, by its own rules: it lets
/// the check of the next piece replace the one before. The next command of this program reads the project again.
#[test]
fn what_an_open_older_program_writes_is_read_again() {
    use RecordStatus::{Active, Superseded};
    let dir = folder("open");
    let path = dir.join("c.sqlite");
    older(&path, 1);
    // What the older program does when it checks the head and goes on with the second entry.
    let old = rusqlite::Connection::open(&path).unwrap();
    old.execute_batch("UPDATE entry SET record_status='active'").unwrap();
    let mut c = Catalog::open(&path, Mode::ReadWrite).unwrap();
    catch_up(&mut c, &Log(1)).unwrap();
    let columns = "part,revision,plan,run,characteristic,timestamp,decision_outcome,rule_id,\
                   evaluation_basis,uec_class,claimed,declared_input,uncharacterized_input,interpretation,\
                   journal_entry_hash,entry_status";
    old.execute_batch(&format!(
        "BEGIN IMMEDIATE;
         INSERT INTO entry (project_id,record_id,stage,record_status,journal_seq,{columns})
         SELECT project_id,'r2','second','active',2,{columns} FROM entry WHERE record_id='r1';
         UPDATE entry SET record_status='superseded' WHERE record_id='r1';
         UPDATE project SET availability='available',last_seq=2,head_hash='{}';
         COMMIT;",
        hash(2)
    ))
    .unwrap();
    assert_eq!(status(&c), [Superseded, Active]);
    assert_eq!(catch_up(&mut c, &Log(2)).unwrap()[0].added, 2);
    assert_eq!(status(&c), [Active, Active]);
    // Once, and not again.
    assert_eq!(catch_up(&mut c, &Log(2)).unwrap()[0].added, 0);
    drop((c, old));
    std::fs::remove_dir_all(&dir).unwrap();
}

// ------------------------------------------------- the way from version 3 to 4

fn folder(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("fid-pieces-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Opens the catalog with a step from 3 to 4 that has more to do than the real one.
fn open_with_step(path: &std::path::Path, step: &str) -> Result<Catalog, CatalogError> {
    let step: &'static str = Box::leak(step.to_owned().into_boxed_str());
    let [a, b, c, _] = MIGRATIONS;
    let all = Box::leak(Box::new([a, b, c, schema::Migration { from: 3, to: 4, sql: step }]));
    let plan = schema::MigrationPlan { latest: 4, migrations: all };
    let source = &mut fid_project::SystemSource;
    let options = schema::OpenOptions { source, owner: None, plan, busy_timeout: schema::BUSY_TIMEOUT };
    Catalog::open_with(path, Mode::ReadWrite, options)
}

/// The version that the file says, and every row as it was written.
fn raw(path: &std::path::Path) -> (i64, Vec<String>) {
    let conn = rusqlite::Connection::open(path).unwrap();
    let version = conn.query_row("SELECT schema_version FROM catalog_meta", [], |r| r.get(0)).unwrap();
    let mut rows = conn.prepare("SELECT record_id || ' ' || record_status FROM entry ORDER BY 1").unwrap();
    let rows = rows.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
    assert_eq!(conn.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0)).unwrap(), "ok");
    (version, rows)
}

const BEFORE: [&str; 2] = ["r1 superseded", "r2 active"];

/// The program is killed after it changed the tables and the rows and wrote 20 MB more of the same step. The
/// catalog is the old one, and the next command makes the whole new one of it.
#[test]
fn a_step_that_is_killed_leaves_the_old_catalog() {
    const CHILD: &str = "FID_TEST_KILLED_STEP";
    if let Some(path) = std::env::var_os(CHILD) {
        let more = "CREATE TABLE filler (x BLOB) STRICT;
            INSERT INTO filler WITH RECURSIVE c(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM c WHERE i<20000)
                SELECT randomblob(1000) FROM c;
            WITH RECURSIVE c(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM c) SELECT count(*) FROM c;";
        let _ = open_with_step(path.as_ref(), &format!("{}{more}", schema::V4_SQL));
        return;
    }
    let dir = folder("killed");
    let path = dir.join("c.sqlite");
    older(&path, 2);
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "a_step_that_is_killed_leaves_the_old_catalog"])
        .env(CHILD, &path)
        .spawn()
        .unwrap();
    let log = dir.join("c.sqlite-wal");
    let begun = std::time::Instant::now();
    while std::fs::metadata(&log).map_or(0, |m| m.len()) < 10_000_000 {
        assert!(child.try_wait().unwrap().is_none(), "the step ended by itself");
        assert!(begun.elapsed().as_secs() < 60, "the step does not write");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(raw(&path), (3, BEFORE.map(str::to_owned).to_vec()));
    let c = Catalog::open(&path, Mode::ReadWrite).unwrap();
    assert_eq!((c.schema_version(), status(&c)), (4, vec![RecordStatus::Active; 2]));
    drop(c);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The same when there is no room for the new table: an error, and the old catalog as it was.
#[test]
fn a_step_without_room_leaves_the_old_catalog() {
    let dir = folder("full");
    let path = dir.join("c.sqlite");
    older(&path, 2);
    // The most pages it may have are those it has.
    let e = open_with_step(&path, &format!("PRAGMA max_page_count=1; {}", schema::V4_SQL)).unwrap_err();
    assert!(e.to_string().contains("full"), "{e}");
    assert_eq!(raw(&path), (3, BEFORE.map(str::to_owned).to_vec()));
    assert_eq!(status(&Catalog::open(&path, Mode::ReadWrite).unwrap()), [RecordStatus::Active; 2]);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Several programs open the old catalog at the same moment. Each gets the whole new one.
#[test]
fn an_older_catalog_is_opened_by_several_at_once() {
    let dir = folder("many");
    for round in 0..20 {
        let path = dir.join(format!("{round}.sqlite"));
        older(&path, 2);
        let together = std::sync::Barrier::new(6);
        std::thread::scope(|s| {
            let open = || {
                together.wait();
                let mut c = Catalog::open(&path, Mode::ReadWrite).unwrap();
                assert_eq!((c.schema_version(), status(&c)), (4, vec![RecordStatus::Active; 2]));
                // Who is not the first to read the project again may be told to try again, and nothing else.
                match catch_up(&mut c, &Log(2)) {
                    Ok(_) | Err(CatalogError::Locked) => {}
                    Err(e) => panic!("{e}"),
                }
                assert_eq!(status(&c), [RecordStatus::Active; 2]);
            };
            let all: Vec<_> = (0..6).map(|_| s.spawn(open)).collect();
            all.into_iter().for_each(|h| h.join().unwrap());
        });
        assert_eq!(raw(&path).0, 4);
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
