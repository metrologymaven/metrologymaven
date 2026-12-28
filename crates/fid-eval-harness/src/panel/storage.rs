//! Panel files live beside their archived run records. Never interpret an ID
//! supplied by the reviewer or the archive as a filesystem path.

use super::{Error, Verdict, MAX_VERDICT_BYTES};
use crate::record::{ArchivedRunRecord, MAX_RECORD_BYTES, MAX_RUN_RECORDS};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, Metadata, OpenOptions, TryLockError};
use std::io::{ErrorKind, Read, Write};
use std::path::{Component, Path, PathBuf};

const RECORD: &str = "run-record.json";
const PANEL: &str = "panel.jsonl";
const MAX_PANEL_BYTES: usize = 16 * 1024 * 1024;
const MAX_ARCHIVE_BYTES: usize = 256 * 1024 * 1024;
const IO: Error = Error("io");
const UNSAFE: Error = Error("unsafe_path");
const LIMIT: Error = Error("panel_limit");
const DUPLICATE: Error = Error("duplicate_verdict");

#[derive(Debug)]
pub(super) struct Run {
    pub record: ArchivedRunRecord,
    pub votes: Vec<Verdict>,
}

fn is_link(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Include junctions and other reparse points.
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    meta.file_type().is_symlink()
}

/// Only an absent path is optional. A dangling link is never an absent file.
fn inspect(path: &Path) -> Result<Option<Metadata>, Error> {
    match fs::symlink_metadata(path) {
        Ok(m) if is_link(&m) => Err(UNSAFE),
        Ok(m) => Ok(Some(m)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(_) => Err(IO),
    }
}

pub(super) fn check_dir(dir: &Path) -> Result<(), Error> {
    let mut path = PathBuf::new();
    for part in dir.components() {
        path.push(part);
        if !matches!(part, Component::Prefix(_)) && !inspect(&path)?.ok_or(IO)?.is_dir() {
            return Err(UNSAFE);
        }
    }
    Ok(())
}

/// Match the harness snapshot reader's no-follow and non-blocking open. Check
/// the actual handle too, before reading, locking or appending to anything.
fn open(path: &Path, append: bool) -> Result<Option<File>, Error> {
    check_dir(path.parent().ok_or(UNSAFE)?)?;
    match inspect(path)? {
        Some(m) if !m.is_file() => return Err(UNSAFE),
        None if !append => return Ok(None),
        _ => {}
    }
    let mut options = OpenOptions::new();
    options.read(true).append(append).create(append);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    let file = options.open(path).map_err(|_| IO)?;
    let meta = file.metadata().map_err(|_| IO)?;
    if is_link(&meta) || !meta.is_file() {
        return Err(UNSAFE);
    }
    #[cfg(unix)]
    if append && std::os::unix::fs::MetadataExt::nlink(&meta) != 1 {
        return Err(UNSAFE);
    }
    Ok(Some(file))
}

fn read(file: &File, limit: usize, budget: &mut usize) -> Result<Vec<u8>, Error> {
    let cap = limit.min(*budget);
    let mut bytes = Vec::new();
    file.take(cap as u64 + 1).read_to_end(&mut bytes).map_err(|_| IO)?;
    if bytes.len() > cap {
        return Err(LIMIT);
    }
    *budget -= bytes.len();
    Ok(bytes)
}

type Archive = BTreeMap<String, (ArchivedRunRecord, PathBuf)>;

/// Scan the same three locations as record::report_dir. Bound the directory
/// walk itself and check artifacts/ before traversing it, even for broken links.
fn discover(root: &Path, budget: &mut usize) -> Result<Archive, Error> {
    check_dir(root)?;
    let mut index = Archive::new();
    let mut add = |dir: &Path| -> Result<bool, Error> {
        let Some(file) = open(&dir.join(RECORD), false)? else { return Ok(false) };
        if index.len() >= MAX_RUN_RECORDS {
            return Err(LIMIT);
        }
        let bytes = read(&file, MAX_RECORD_BYTES, budget)?;
        let record = ArchivedRunRecord::from_json(&bytes, RECORD).map_err(|_| Error("bad_record"))?;
        if index.insert(record.run_id.clone(), (record, dir.to_owned())).is_some() {
            return Err(Error("bad_record"));
        }
        Ok(true)
    };
    let root_record = add(root)?;
    for (i, item) in fs::read_dir(root).map_err(|_| IO)?.enumerate() {
        if i >= 2 * MAX_RUN_RECORDS {
            return Err(LIMIT);
        }
        let dir = item.map_err(|_| IO)?.path();
        if !inspect(&dir)?.ok_or(IO)?.is_dir() {
            continue;
        }
        let direct = add(&dir)?;
        if direct && root_record && dir.file_name().is_some_and(|s| s == "artifacts") {
            return Err(Error("bad_record"));
        }
        let nested = dir.join("artifacts");
        if inspect(&nested)?.is_some_and(|meta| meta.is_dir()) && add(&nested)? && direct {
            // A single archive folder has exactly one authoritative record.
            return Err(Error("bad_record"));
        }
    }
    Ok(index)
}

/// Lock the data file itself. Concurrent readers share a lock. A writer holds
/// the exclusive lock across the duplicate check, append and flush on one handle.
fn panel(dir: &Path, append: bool) -> Result<Option<File>, Error> {
    let Some(file) = open(&dir.join(PANEL), append)? else { return Ok(None) };
    let lock = if append { file.try_lock() } else { file.try_lock_shared() };
    lock.map_err(|err| match err {
        TryLockError::WouldBlock => Error("panel_busy"),
        _ => IO,
    })?;
    Ok(Some(file))
}

fn parse(bytes: &[u8], run_id: &str) -> Result<Vec<Verdict>, Error> {
    let mut votes = Vec::new();
    let mut reviewers = BTreeSet::new();
    for line in bytes.split_inclusive(|&b| b == b'\n') {
        let line = line.strip_suffix(b"\n").unwrap_or(line);
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.is_empty() || line.len() > MAX_VERDICT_BYTES {
            return Err(Error("bad_verdict"));
        }
        let vote = Verdict::from_json(line)?;
        if vote.run_id != run_id {
            return Err(Error("bad_verdict"));
        }
        if !reviewers.insert(vote.reviewer.clone()) {
            return Err(DUPLICATE);
        }
        votes.push(vote);
    }
    Ok(votes)
}

pub(super) fn load(root: &Path) -> Result<Vec<Run>, Error> {
    let mut budget = MAX_ARCHIVE_BYTES;
    let mut runs = Vec::new();
    for (id, (record, dir)) in discover(root, &mut budget)? {
        let votes = match panel(&dir, false)? {
            Some(file) => parse(&read(&file, MAX_PANEL_BYTES, &mut budget)?, &id)?,
            None => Vec::new(),
        };
        runs.push(Run { record, votes });
    }
    Ok(runs)
}

pub(super) fn record(root: &Path, vote: &Verdict) -> Result<(), Error> {
    record_with_budget(root, vote, MAX_ARCHIVE_BYTES)
}

fn record_with_budget(root: &Path, vote: &Verdict, mut budget: usize) -> Result<(), Error> {
    let mut bytes = vote.to_json()?;
    let mut archive = discover(root, &mut budget)?;
    let (_, dir) = archive.remove(&vote.run_id).ok_or(Error("unknown_run"))?;
    // Lock our destination before sizing any other panel and hold it through
    // sync. A competing writer must then see our new size or fail with
    // panel_busy on this file. Nonblocking locks avoid cross-run deadlocks.
    let mut file = panel(&dir, true)?.ok_or(IO)?;
    for (_, other) in archive.values() {
        if let Some(sibling) = panel(other, false)? {
            let size = usize::try_from(sibling.metadata().map_err(|_| IO)?.len()).map_err(|_| LIMIT)?;
            if size > MAX_PANEL_BYTES {
                return Err(LIMIT);
            }
            budget = budget.checked_sub(size).ok_or(LIMIT)?;
        }
    }
    let previous = read(&file, MAX_PANEL_BYTES, &mut budget)?;
    if parse(&previous, &vote.run_id)?.iter().any(|v| v.reviewer == vote.reviewer) {
        return Err(DUPLICATE);
    }
    // A valid final JSON value need not have a terminator. Separate it from the
    // new record without rewriting any earlier byte, including CRLF endings.
    if !previous.is_empty() && !previous.ends_with(b"\n") {
        bytes.insert(0, b'\n');
    }
    bytes.push(b'\n');
    if bytes.len() > budget || previous.len() + bytes.len() > MAX_PANEL_BYTES {
        return Err(LIMIT);
    }
    file.write_all(&bytes).and_then(|()| file.sync_all()).map_err(|_| IO)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const RUN: &[u8] = include_bytes!("../../../../fixtures/agent/harness/panel/a/run-record.json");

    struct ArchiveDir(PathBuf);

    impl ArchiveDir {
        fn new() -> Self {
            let dir = fs::canonicalize(std::env::temp_dir())
                .unwrap()
                .join(format!("fid-panel-{}", crate::new_run_id().unwrap()));
            fs::create_dir(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for ArchiveDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn vote() -> Verdict {
        Verdict::from_json(br#"{"run_id":"a","reviewer":"r1","verdict":"adopt","reason":"other","note":null,"seconds":1,"date":"2026-12-14"}"#).unwrap()
    }

    #[test]
    fn appends_share_the_archive_budget_across_runs_and_respect_other_writers() {
        let archive = ArchiveDir::new();
        let other = archive.0.join("other");
        let run_b = include_bytes!("../../../../fixtures/agent/harness/panel/b/run-record.json");
        let panel_b = include_bytes!("../../../../fixtures/agent/harness/panel/b/panel.jsonl");
        fs::create_dir(&other).unwrap();
        fs::write(archive.0.join(RECORD), RUN).unwrap();
        fs::write(other.join(RECORD), run_b).unwrap();
        fs::write(other.join(PANEL), panel_b).unwrap();
        let limit = RUN.len() + run_b.len() + panel_b.len() + vote().to_json().unwrap().len() + 1;
        let locked = panel(&other, true).unwrap().unwrap();
        assert_eq!(record_with_budget(&archive.0, &vote(), limit), Err(Error("panel_busy")));
        drop(locked);
        assert_eq!(record_with_budget(&archive.0, &vote(), limit - 1), Err(LIMIT));
        assert!(fs::read(archive.0.join(PANEL)).unwrap().is_empty());
        record_with_budget(&archive.0, &vote(), limit).unwrap();
        assert_eq!(load(&archive.0).unwrap()[0].votes.len(), 1);
        assert_eq!(fs::read(other.join(PANEL)).unwrap(), panel_b);
    }

    #[test]
    fn duplicate_run_ids_in_direct_and_nested_records_refuse_before_writing() {
        let archive = ArchiveDir::new();
        let direct = archive.0.join("run");
        let nested = direct.join("artifacts");
        fs::create_dir_all(&nested).unwrap();
        fs::write(direct.join(RECORD), RUN).unwrap();
        fs::write(nested.join(RECORD), RUN).unwrap();
        assert_eq!(record(&archive.0, &vote()), Err(Error("bad_record")));
        assert_eq!(load(&archive.0).unwrap_err(), Error("bad_record"));
        assert!(!direct.join(PANEL).exists() && !nested.join(PANEL).exists());
        let other = include_bytes!("../../../../fixtures/agent/harness/panel/b/run-record.json");
        fs::write(nested.join(RECORD), other).unwrap();
        assert_eq!(load(&archive.0).unwrap_err(), Error("bad_record"));
        assert_eq!(load(&direct).unwrap_err(), Error("bad_record"));
    }

    #[cfg(unix)]
    #[test]
    fn linked_artifacts_directory_cannot_redirect_a_vote() {
        let archive = ArchiveDir::new();
        let outside = ArchiveDir::new();
        fs::write(outside.0.join(RECORD), RUN).unwrap();
        let run = archive.0.join("run");
        fs::create_dir(&run).unwrap();
        std::os::unix::fs::symlink(&outside.0, run.join("artifacts")).unwrap();
        assert_eq!(record(&archive.0, &vote()), Err(UNSAFE));
        assert!(!outside.0.join(PANEL).exists());
    }
}
