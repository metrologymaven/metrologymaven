//! Bound input reads and stage fully rendered reports before replacing output files.
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

pub(super) fn read(path: &Path) -> Result<Vec<u8>, String> {
    read_limited(path, fid_canon::MAX_INPUT_BYTES)
}

pub(super) fn read_limited(path: &Path, limit: usize) -> Result<Vec<u8>, String> {
    let limit = limit.min(fid_canon::MAX_INPUT_BYTES);
    let meta = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.len() > limit as u64 {
        return Err(format!("expected regular file of at most {limit} bytes"));
    }
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(|e| e.to_string())?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > limit {
        return Err("input too large".into());
    }
    Ok(bytes)
}

struct Staged(PathBuf);
impl Drop for Staged {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn stage(dir: &Path, files: &[(&str, &[u8])]) -> std::io::Result<()> {
    // In particular, reject a pre-existing symlink used as a release tag.
    fs::create_dir_all(dir)?;
    if !fs::symlink_metadata(dir)?.is_dir() {
        return Err(std::io::Error::other("expected output directory"));
    }
    let mut pending = Vec::new();
    for &(name, bytes) in files {
        let dest = dir.join(name);
        match fs::symlink_metadata(&dest) {
            Ok(meta) if meta.is_file() => {}
            Ok(_) => return Err(std::io::Error::other("expected ordinary report file")),
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let path = dir.join(format!(".{name}.{}.tmp", std::process::id()));
        let mut file = OpenOptions::new().write(true).create_new(true).open(&path)?;
        pending.push((Staged(path), dest));
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    for (tmp, dest) in pending {
        fs::rename(&tmp.0, dest)?;
    }
    Ok(())
}

pub(super) fn publish(dir: &Path, files: &[(&str, &[u8])]) -> Result<(), String> {
    stage(dir, files).map_err(|e| format!("{}: {e}", dir.display()))
}
