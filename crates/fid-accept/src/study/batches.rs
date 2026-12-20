//! Project-local study batches. Publish the validated records and their event
//! together, then replay in sequence on open. Only the digest-only event is
//! exposed by the command journal. Raw timing records never enter a report.
use super::{records::MAX_FILE, StudyError, StudyStore};
use crate::report::AcceptanceStore;
use std::{
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};

type R<T> = Result<T, StudyError>;
const BOUND: usize = MAX_FILE * 2;
static TEMP: AtomicUsize = AtomicUsize::new(0);
fn invalid() -> StudyError {
    StudyError { code: "study.store_invalid", field: "batches".into() }
}
fn dir(path: &Path) -> R<bool> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_dir() => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        _ => Err(invalid()),
    }
}
fn name(sequence: usize) -> String {
    format!("{sequence:016}.batch")
}

impl StudyStore {
    /// Open an existing project store. Opening an empty store performs no writes.
    pub fn open(store: &AcceptanceStore) -> R<Self> {
        if !dir(store.root())? {
            return Err(invalid());
        }
        let path = store.root().join("studies");
        let mut data = Self::default();
        if dir(&path)? {
            let mut files: Vec<PathBuf> = Vec::new();
            for entry in fs::read_dir(&path).map_err(|_| invalid())? {
                let file = entry.map_err(|_| invalid())?.path();
                if file.extension().is_some_and(|x| x == "tmp") {
                    continue;
                }
                files.push(file);
            }
            files.sort();
            for (i, file) in files.iter().enumerate() {
                if file != &path.join(name(i + 1))
                    || !fs::symlink_metadata(file).map_err(|_| invalid())?.file_type().is_file()
                {
                    return Err(invalid());
                }
                let mut bytes = Vec::new();
                fs::File::open(file)
                    .map_err(|_| invalid())?
                    .take(BOUND as u64 + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|_| invalid())?;
                if bytes.len() > BOUND {
                    return Err(invalid());
                }
                let newline = bytes.iter().position(|v| *v == b'\n').ok_or_else(invalid)?;
                data.replay(&bytes[newline + 1..], &bytes[..newline])?;
            }
        }
        data.directory = Some(path);
        Ok(data)
    }
}

/// An exclusive hard link rejects writers racing for the same sequence
/// number. A failed publish never advances the caller's in-memory state.
pub(super) fn publish(path: &Path, sequence: usize, event: &[u8], raw: &[u8]) -> R<()> {
    if event.len().saturating_add(raw.len()) >= BOUND || !dir(path.parent().ok_or_else(invalid)?)? {
        return Err(invalid());
    }
    if !dir(path)? {
        match fs::create_dir(path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && dir(path)? => {}
            _ => return Err(invalid()),
        }
    }
    let dest = path.join(name(sequence));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let id = TEMP.fetch_add(1, Ordering::Relaxed);
    let temp = path.join(format!(".{}-{id}.tmp", std::process::id()));
    let mut out = options.open(&temp).map_err(|_| invalid())?;
    let result = out
        .write_all(event)
        .and_then(|()| out.write_all(b"\n"))
        .and_then(|()| out.write_all(raw))
        .and_then(|()| out.sync_all());
    drop(out);
    let published = result.and_then(|()| fs::hard_link(&temp, &dest));
    let _ = fs::remove_file(&temp);
    published.map_err(|e| {
        if e.kind() == io::ErrorKind::AlreadyExists {
            StudyError { code: "conflict/head_moved", field: "batches".into() }
        } else {
            invalid()
        }
    })
}

/// Query a project's timing aggregates from the standalone acceptance binary.
/// Import is an authenticated bus operation and cannot be authorised by a flag.
pub fn show_cli(args: &[String]) -> (i32, String, String) {
    let usage = || (2, String::new(), "usage: fid-accept show-study [--job JOB] [--release RELEASE] [--json]\n".into());
    let mut job = None;
    let mut release = None;
    let mut json = false;
    let mut args = args.iter();
    while let Some(key) = args.next() {
        let target = match key.as_str() {
            "--json" if !json => {
                json = true;
                continue;
            }
            "--job" if job.is_none() => &mut job,
            "--release" if release.is_none() => &mut release,
            _ => return usage(),
        };
        let Some(v) = args.next().filter(|v| !v.is_empty() && !v.starts_with("--") && v.chars().count() <= 64) else {
            return usage();
        };
        *target = Some(v.as_str());
    }
    let Ok(dir) = std::env::current_dir() else { return (1, String::new(), "cannot read working directory\n".into()) };
    let Ok(store) = AcceptanceStore::discover(&dir) else {
        return (1, String::new(), "acceptance store unavailable\n".into());
    };
    let result = StudyStore::open(&store)
        .and_then(|data| data.show_study(job, release))
        .and_then(|v| fid_canon::to_canonical_bytes(&v).map_err(|_| invalid()))
        .and_then(|bytes| String::from_utf8(bytes).map_err(|_| invalid()));
    match result {
        Ok(text) => (0, format!("{text}\n"), String::new()),
        Err(e) => (1, String::new(), format!("{}\n", e.code)),
    }
}
