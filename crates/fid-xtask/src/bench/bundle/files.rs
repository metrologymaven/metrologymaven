//! Logical paths always begin at history/ or fidelity/, independent of checkout location.

use super::MAX_JSON_BYTES;
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

fn linked(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0 // Includes directory junctions.
    }
    #[cfg(not(windows))]
    meta.is_symlink()
}

// Catch linked ancestors before descending or creating missing output directories.
fn check_dirs(dir: &Path, missing_ok: bool) -> io::Result<PathBuf> {
    let mut existing = None;
    for path in dir.ancestors().filter(|p| !p.as_os_str().is_empty()) {
        match fs::symlink_metadata(path) {
            Ok(meta) if !linked(&meta) && meta.is_dir() => {
                existing.get_or_insert(path);
            }
            Err(e) if missing_ok && e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e),
            _ => return Err(io::Error::other("expected an ordinary directory")),
        }
    }
    existing.unwrap_or_else(|| Path::new(".")).canonicalize()
}

fn component(s: &str) -> bool {
    !matches!(s, "" | "." | "..") && !s.contains(['\\', ':']) && !s.chars().any(char::is_control)
}

pub(super) fn valid_name(s: &str) -> bool {
    let mut parts = s.split('/');
    matches!(parts.next(), Some("history" | "fidelity"))
        && s.len() <= 1024
        && s.to_ascii_lowercase().ends_with(".json")
        && parts.all(component)
}

pub(super) fn inventory(history: &Path, fidelity: &Path) -> Result<BTreeMap<String, PathBuf>, String> {
    let mut files = BTreeMap::new();
    let mut left = 100_000_usize;
    for (name, root) in [("history", history), ("fidelity", fidelity)] {
        check_dirs(root, false).map_err(|e| format!("{name}: {e}"))?;
        let mut pending = vec![(name.to_owned(), root.to_owned())];
        while let Some((prefix, dir)) = pending.pop() {
            let fail = |e| format!("{prefix}: {e}");
            for item in fs::read_dir(dir).map_err(fail)? {
                left = left.checked_sub(1).ok_or("too many directory entries")?;
                let entry = item.map_err(fail)?;
                let segment = entry.file_name().into_string().map_err(|_| format!("{prefix}: non-UTF-8 path"))?;
                let name = format!("{prefix}/{segment}");
                let meta = entry.metadata().map_err(|e| format!("{name}: {e}"))?;
                if name.len() > 1024 || !component(&segment) || linked(&meta) {
                    return Err(format!("{prefix}: unsafe path component"));
                }
                if meta.is_dir() {
                    pending.push((name, entry.path()));
                } else if valid_name(&name) {
                    if !meta.is_file() || meta.len() > MAX_JSON_BYTES as u64 {
                        return Err(format!("{name}: expected regular JSON file of at most 16 MiB"));
                    }
                    files.insert(name, entry.path());
                }
            }
        }
    }
    Ok(files)
}

pub(super) fn read(path: &Path) -> io::Result<Vec<u8>> {
    let meta = fs::symlink_metadata(path)?;
    if linked(&meta) || !meta.is_file() {
        return Err(io::Error::other("expected an ordinary file"));
    }
    let mut bytes = Vec::new();
    File::open(path)?.take(MAX_JSON_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_JSON_BYTES {
        return Err(io::Error::other("input exceeds size limit"));
    }
    Ok(bytes)
}

pub(super) fn publish(out: &Path, history: &Path, fidelity: &Path, bytes: &[u8]) -> io::Result<()> {
    let existing = check_dirs(out, true)?;
    let history = history.canonicalize()?;
    let fidelity = fidelity.canonicalize()?;
    let outside = |dir: &Path| {
        if dir.starts_with(&history) || dir.starts_with(&fidelity) {
            return Err(io::Error::other("output must be outside the input trees"));
        }
        Ok(())
    };
    outside(&existing)?;
    fs::create_dir_all(out)?;
    let dir = out.canonicalize()?;
    outside(&dir)?;
    let dest = dir.join("release-numbers.json");
    match fs::symlink_metadata(&dest) {
        Ok(meta) if !linked(&meta) && meta.is_file() => {}
        Ok(_) => return Err(io::Error::other("expected an ordinary output file")),
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let stage = dir.join(format!(".release-numbers.{}.tmp", std::process::id()));
    let mut file = OpenOptions::new().write(true).create_new(true).open(&stage)?;
    let result = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&stage, dest)
    })();
    if result.is_err() {
        let _ = fs::remove_file(stage);
    }
    result
}
