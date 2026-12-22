//! The install check (spec node `PLAT.DOCTOR.HOSTCHK.INSTALL`): hashes every file below the install
//! root and compares it with the `install-manifest.json` the package carries. Reads only; no
//! symbolic link is followed. Whatever goes wrong is a result, never an error.

use crate::probe::bound_detail;
use crate::report::{InstallSection, InstallUnknown, MAX_LISTED};
use fid_install::install_manifest::{hash_file, parse_install_manifest, MAX_BYTES, MAX_ENTRIES, MAX_WALK_DEPTH};
use std::collections::BTreeMap;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

/// Name of the manifest at the install root.
pub const MANIFEST_FILE: &str = "install-manifest.json";

/// Checks the install at `root`.
pub fn check(root: &Path) -> InstallSection {
    let unknown = |reason, detail: &str| InstallSection::Unknown { reason, detail: bound_detail(detail) };
    let mut bytes = Vec::new();
    let read = std::fs::File::open(root.join(MANIFEST_FILE))
        .and_then(|f| f.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes));
    match read {
        Err(e) if e.kind() == ErrorKind::NotFound => {
            return unknown(InstallUnknown::NoManifest, "the install has no install-manifest.json");
        }
        Err(e) => return unknown(InstallUnknown::BadManifest, &format!("{MANIFEST_FILE}: {}", e.kind())),
        Ok(_) => {}
    }
    let manifest = match parse_install_manifest(&bytes, MANIFEST_FILE) {
        Ok(m) => m,
        Err(e) => return unknown(InstallUnknown::BadManifest, &e.to_string()),
    };
    let mut found = match files(root) {
        Ok(f) => f,
        Err(why) => return unknown(InstallUnknown::Unreadable, &why),
    };
    found.remove(MANIFEST_FILE);
    let (mut missing, mut modified) = (Vec::new(), Vec::new());
    for want in &manifest.files {
        match found.remove(&want.relpath) {
            None => missing.push(want.relpath.clone()),
            // A file that cannot be read, or that became a link, is not what the release shipped.
            Some(path) => match path.map(|p| hash_file(&p, &want.relpath)) {
                Some(Ok((digest, size))) if digest == want.sha256 && size == want.size => {}
                _ => modified.push(want.relpath.clone()),
            },
        }
    }
    InstallSection::Known {
        extra: listed(found.into_keys().collect()),
        missing: listed(missing),
        modified: listed(modified),
    }
}

fn listed(mut paths: Vec<String>) -> (u32, Vec<String>) {
    let count = u32::try_from(paths.len()).unwrap_or(u32::MAX);
    paths.sort();
    paths.truncate(MAX_LISTED);
    (count, paths)
}

/// Every entry below `root` that is no folder, by relative path; `None` for one that is no regular
/// file either.
fn files(root: &Path) -> Result<BTreeMap<String, Option<PathBuf>>, String> {
    let mut out = BTreeMap::new();
    let mut folders = vec![(root.to_path_buf(), String::new(), 0)];
    while let Some((dir, prefix, depth)) = folders.pop() {
        let shown = if prefix.is_empty() { "the install folder" } else { prefix.as_str() };
        let entries = std::fs::read_dir(&dir).map_err(|e| format!("{shown}: {}", e.kind()))?;
        for entry in entries {
            let entry = entry.map_err(|e| format!("{shown}: {}", e.kind()))?;
            let kind = entry.file_type().map_err(|e| format!("{shown}: {}", e.kind()))?;
            let path = format!("{prefix}{}", entry.file_name().to_string_lossy());
            if kind.is_dir() {
                if depth + 1 >= MAX_WALK_DEPTH {
                    return Err(format!("{shown}: folders nested deeper than {MAX_WALK_DEPTH}"));
                }
                folders.push((entry.path(), format!("{path}/"), depth + 1));
            } else {
                out.insert(path, kind.is_file().then(|| entry.path()));
            }
            if out.len() > MAX_ENTRIES + 1 {
                return Err(format!("more than {MAX_ENTRIES} files"));
            }
        }
    }
    Ok(out)
}
