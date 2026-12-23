//! AC-11 of spec node AUTO.SURF.COMPOSE: the branch commands on a real project, over the branch
//! table that its journal holds.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus_api::PortKind;
use fid_canon::CValue;
use fid_compose::{InProcessHost, ProjectRef};
use fid_store::OpenMode;
use fid_surface::{Envelope, ErrorCode, Outcome};
use std::path::Path;

/// A session of `host` on the project `root:work/p`.
fn on(mut host: InProcessHost, mode: OpenMode) -> Track {
    host.open_project(ProjectRef::Handle("root:work/p".to_string()), mode).unwrap();
    tracker(host.into_transport())
}

fn script(base: &Path, mode: OpenMode) -> Track {
    on(host(plain_host(), PortKind::Cli, roots("work", "export", base)), mode)
}

fn ask(t: &mut Track, command: &str, params: &[(&str, &str)]) -> Envelope {
    send(t, command, obj(&params.iter().map(|(k, v)| (*k, CValue::Str((*v).to_string()))).collect::<Vec<_>>()))
}

/// The result of a call that ended as `outcome`.
fn done(envelope: Envelope, outcome: &Outcome) -> CValue {
    assert_eq!(&envelope.outcome, outcome, "{envelope:?}");
    envelope.result.unwrap()
}

fn refused(envelope: Envelope) -> ErrorCode {
    assert_eq!(envelope.outcome, Outcome::Failed, "{envelope:?}");
    envelope.error.unwrap().code
}

/// `name`, `head`, `created_from` and `protected` of every branch.
fn listed(t: &mut Track) -> Vec<(String, String, Option<String>, bool)> {
    let CValue::Obj(result) = done(ask(t, "journal.list_branches@1", &[]), &Outcome::Computed) else { panic!() };
    let CValue::Arr(rows) = &result["branches"] else { panic!() };
    rows.iter()
        .map(|b| {
            let CValue::Obj(row) = b else { panic!() };
            let protected = row["protected"] == CValue::Bool(true);
            (text_at(b, &["name"]).unwrap(), text_at(b, &["head"]).unwrap(), text_at(b, &["created_from"]), protected)
        })
        .collect()
}

fn part(t: &mut Track, label: &str) -> String {
    let envelope = ask(t, "project.create_part@1", &[("label", label)]);
    assert_eq!(envelope.outcome, Outcome::Committed, "{envelope:?}");
    envelope.journal_entry_hash.unwrap().to_string()
}

/// A branch is created at a head, and the next session finds it in the journal.
#[test]
fn ac11_a_branch_is_created_listed_and_kept() {
    let base = temp_dir("branches");
    let dir = new_project(&base);
    let mut t = script(&base, OpenMode::Write);
    let empty = listed(&mut t);
    assert_eq!((empty.len(), empty[0].0.as_str(), empty[0].3), (1, "main", false));

    let head = part(&mut t, "A");
    let main = ("main".to_string(), head.clone(), None, false);
    assert_eq!(listed(&mut t), std::slice::from_ref(&main));

    let trial = [("name", "trial"), ("from", head.as_str())];
    let envelope = ask(&mut t, "journal.create_branch@1", &trial);
    let entry = envelope.journal_entry_hash.as_ref().unwrap().to_string();
    let created = done(envelope, &Outcome::Committed);
    assert_eq!(text_at(&created, &["branch", "name"]).as_deref(), Some("trial"));
    assert_eq!(text_at(&created, &["branch", "head"]).as_deref(), Some(head.as_str()));
    let both =
        vec![("main".to_string(), entry, None, false), ("trial".to_string(), head.clone(), Some(head.clone()), false)];
    assert_eq!(listed(&mut t), both);

    // The name is taken now, and a head must be an entry of this journal.
    for name in ["trial", "Trial A", "agent/x/1"] {
        let envelope = ask(&mut t, "journal.create_branch@1", &[("name", name), ("from", &head)]);
        assert_eq!(refused(envelope), ErrorCode::ValidationError, "{name}");
    }
    let nowhere = format!("sha256:{}", "7".repeat(64));
    let envelope = ask(&mut t, "journal.create_branch@1", &[("name", "lost"), ("from", &nowhere)]);
    assert_eq!(refused(envelope), ErrorCode::NotFound);
    drop(t);
    assert_eq!(journal_headers(&dir).len(), 2);

    // Read-only: the same table, also after another session has written, and no change.
    let mut reader = script(&base, OpenMode::Read);
    assert_eq!(listed(&mut reader), both);
    let mut writer = script(&base, OpenMode::Write);
    let later = part(&mut writer, "B");
    assert_eq!(listed(&mut reader)[0].1, later);
    let envelope = ask(&mut reader, "journal.create_branch@1", &[("name", "other"), ("from", head.as_str())]);
    assert_eq!(refused(envelope), ErrorCode::PreconditionFailed);
    // Any entry will do as a head, not only the newest of a branch.
    let envelope = ask(&mut writer, "journal.create_branch@1", &[("name", "old"), ("from", both[0].1.as_str())]);
    assert_eq!(envelope.outcome, Outcome::Committed, "{envelope:?}");
}

/// Whoever protects a branch is named, and it stays protected.
#[test]
fn ac11_a_branch_is_protected_and_stays_so() {
    let base = temp_dir("protect");
    let dir = new_project(&base);
    let mut t = script(&base, OpenMode::Write);
    part(&mut t, "A");
    let protect = [("branch", "main")];
    assert!(!listed(&mut t)[0].3);
    let envelope = ask(&mut t, "journal.protect_branch@1", &protect);
    assert_eq!(envelope.outcome, Outcome::Committed, "{envelope:?}");
    assert!(listed(&mut t)[0].3);
    drop(t);
    let entries = journal_headers(&dir);
    let last = entries.last().unwrap();
    assert_eq!(text_at(last, &["principal", "kind"]).as_deref(), Some("script"));
    assert!(listed(&mut script(&base, OpenMode::Read))[0].3);
}

/// Changes the sequence number in the header of the first entry.
fn damage(dir: &std::path::Path) {
    let file = dir.join("project.db");
    let mut bytes = std::fs::read(&file).unwrap();
    let (old, new) = (br#""seq":"1""#, br#""seq":"7""#);
    let found: Vec<usize> = (0..=bytes.len() - old.len()).filter(|&i| bytes[i..].starts_with(old)).collect();
    assert!(!found.is_empty(), "the header of the first entry");
    // SQLite can leave an old copy of a row in the free part of a page, so all of them change.
    for at in found {
        bytes[at..at + new.len()].copy_from_slice(new);
    }
    std::fs::write(&file, bytes).unwrap();
}

/// A session that reads a damaged project as the command line and the agent's server do.
fn looking(base: &Path) -> Track {
    on(host(plain_host(), PortKind::Cli, roots("work", "export", base)).reading_damaged(), OpenMode::Read)
}

/// Without having asked for what is left, nobody sees a list that looks whole (D-134, 11).
fn is_refused_as_damaged(t: &mut Track) {
    for command in ["project.list_elements@1", "journal.list_branches@1"] {
        let envelope = ask(t, command, &[]);
        assert_eq!(refused(envelope.clone()), ErrorCode::InternalError, "{command}");
        let said = envelope.error.unwrap().message;
        assert!(said.contains("the project is damaged") && said.contains("--damaged"), "{command}: {said}");
    }
}

/// A journal whose older entries do not verify is not opened for writing. It opens for reading, so
/// that the damage can be looked for, and shows nothing else.
#[test]
fn ac11_a_damaged_journal_is_for_reading_only() {
    let base = temp_dir("damaged");
    let dir = new_project(&base);
    let mut t = script(&base, OpenMode::Write);
    part(&mut t, "A");
    part(&mut t, "B");
    drop(t);
    damage(&dir);
    let mut h = host(plain_host(), PortKind::Cli, roots("work", "export", &base));
    assert!(h.open_project(ProjectRef::Handle("root:work/p".to_string()), OpenMode::Write).is_err());
    assert_eq!(lock_record(&dir).trim(), "");

    let mut reader = looking(&base);
    is_refused_as_damaged(&mut reader);
    let listed = ask(&mut reader, "journal.list_entries@1", &[("from_seq", "2")]);
    assert_eq!(listed.outcome, Outcome::Computed, "{listed:?}");
}

/// The same with an undo in the journal, and the check names the damage.
#[test]
fn ac11_a_damaged_journal_with_an_undo_is_for_reading_only() {
    let base = temp_dir("damaged-undo");
    let dir = new_project(&base);
    let mut t = script(&base, OpenMode::Write);
    part(&mut t, "A");
    part(&mut t, "B");
    assert_eq!(ask(&mut t, "journal.undo@1", &[]).outcome, Outcome::Committed);
    drop(t);
    damage(&dir);
    let mut h = host(plain_host(), PortKind::Cli, roots("work", "export", &base));
    assert!(h.open_project(ProjectRef::Handle("root:work/p".to_string()), OpenMode::Write).is_err());
    let mut reader = looking(&base);
    is_refused_as_damaged(&mut reader);
    let report = ask(&mut reader, "journal.verify_chain@1", &[]).result.unwrap();
    assert!(format!("{report:?}").contains("\"ok\": Bool(false)"), "{report:?}");
}

/// A branch that began when the project had no entry compares like any other.
#[test]
fn a_branch_of_an_empty_project_is_compared() {
    let base = temp_dir("branch-genesis");
    new_project(&base);
    let mut h = host(plain_host(), PortKind::Cli, roots("work", "export", &base));
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    let mut t = tracker(h.into_transport());
    let text = |x: &str| CValue::Str(x.into());
    let from = format!("sha256:{}", "0".repeat(64));
    let made = send(&mut t, "journal.create_branch@1", obj(&[("name", text("a")), ("from", text(&from))]));
    assert_eq!(made.outcome, Outcome::Committed, "{made:?}");
    for (source, target) in [("a", "a"), ("a", "main"), ("main", "a")] {
        let diff = send(&mut t, "journal.diff_branch@1", obj(&[("source", text(source)), ("target", text(target))]));
        assert_eq!(diff.outcome, Outcome::Computed, "{source} {target}: {diff:?}");
    }
    drop(t);
    std::fs::remove_dir_all(base).unwrap();
}
