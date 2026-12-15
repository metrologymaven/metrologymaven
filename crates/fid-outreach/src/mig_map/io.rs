//! File bounds and same-directory publication. Refuse links during discovery and generation.

use super::{invalid, shown, Error, Result, LIMIT};
use std::fs::{self, Metadata, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

fn unreadable(path: &Path, detail: &'static str) -> Error {
    Error { code: "InputUnreadable", path: shown(path), detail }
}

fn metadata(path: &Path) -> Result<Metadata> {
    let meta = fs::symlink_metadata(path).map_err(|_| unreadable(path, "cannot inspect file"))?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(unreadable(path, "linked entry"));
        }
    }
    if !meta.is_file() && !meta.is_dir() {
        return Err(unreadable(path, "linked or special entry"));
    }
    Ok(meta)
}

pub(super) fn directory(path: &Path) -> Result<()> {
    if !metadata(path)?.is_dir() {
        return Err(unreadable(path, "expected directory"));
    }
    Ok(())
}

pub(super) fn read(path: &Path) -> Result<String> {
    if !metadata(path)?.is_file() {
        return Err(unreadable(path, "expected regular file"));
    }
    let bytes = crate::site::import::read_bounded(path, LIMIT as u64)
        .map_err(|_| unreadable(path, "cannot read file within size limit"))?;
    String::from_utf8(bytes).map_err(|_| invalid(path, "expected UTF-8"))
}

pub(super) fn markdown(root: &Path) -> Result<Vec<PathBuf>> {
    directory(root)?;
    let mut pending = vec![(root.to_owned(), 0)];
    let mut paths = Vec::new();
    let mut count = 0;
    while let Some((dir, depth)) = pending.pop() {
        let error = |_| unreadable(&dir, "cannot list directory");
        for entry in fs::read_dir(&dir).map_err(error)? {
            count += 1;
            if count > 10_000 || depth > 32 {
                return Err(unreadable(root, "guide tree exceeds traversal limit"));
            }
            let path = entry.map_err(error)?.path();
            if path.to_str().is_none() {
                return Err(invalid(&dir, "invalid file name"));
            }
            if metadata(&path)?.is_dir() {
                pending.push((path, depth + 1));
            } else if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("md")) {
                paths.push(path);
            }
        }
    }
    paths.sort();
    Ok(paths)
}

pub(super) fn replace(path: &Path, original: &str, bytes: &str) -> Result<()> {
    if bytes.len() > LIMIT {
        return Err(invalid(path, "generated guide exceeds size limit"));
    }
    let temporary = path.with_file_name(format!(".mig-map-{}.tmp", std::process::id()));
    let permissions = metadata(path)?.permissions();
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(|_| unreadable(path, "cannot create temporary guide"))?;
    let result = (|| {
        file.write_all(bytes.as_bytes())
            .and_then(|()| file.set_permissions(permissions))
            .and_then(|()| file.sync_all())
            .map_err(|_| unreadable(path, "cannot save temporary guide"))?;
        drop(file);
        if read(path)? != original {
            return Err(unreadable(path, "guide changed while generating"));
        }
        fs::rename(&temporary, path).map_err(|_| unreadable(path, "cannot publish guide"))
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}
