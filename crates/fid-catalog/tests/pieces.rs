//! A later result takes the place of an earlier one of the same stage only: each stage is a piece.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use fid_catalog::index::{catch_up, Change, JournalEntry, JournalView, Sources};
use fid_catalog::schema::{MigrationPlan, OpenOptions, BUSY_TIMEOUT, V4_SQL};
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

/// A catalog of version 3, in which the second piece had replaced the first, has the first again.
#[test]
fn an_older_catalog_gets_the_first_piece_back() {
    use RecordStatus::{Active, Superseded};
    let dir = std::env::temp_dir().join(format!("fid-pieces-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for (results, want) in [(2, vec![Active, Active]), (3, vec![Superseded, Active, Active])] {
        let path = dir.join(format!("{results}.sqlite"));
        let old = MigrationPlan { latest: 3, migrations: &schema::MIGRATIONS[..3] };
        let options =
            OpenOptions { source: &mut fid_project::SystemSource, owner: None, plan: old, busy_timeout: BUSY_TIMEOUT };
        let mut c = Catalog::open_with(&path, Mode::ReadWrite, options).unwrap();
        c.reconcile_projects(&[(PROJECT, text("root://work/p"))].into()).unwrap();
        catch_up(&mut c, &Log(results)).unwrap();
        drop(c);
        // What the program did before.
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute("UPDATE entry SET record_status='superseded' WHERE record_id='r1'", []).unwrap();
        drop(conn);
        assert_eq!(status(&Catalog::open(&path, Mode::ReadWrite).unwrap()), want);
    }
    assert!(!V4_SQL.contains("TABLE"));
    std::fs::remove_dir_all(&dir).unwrap();
}
