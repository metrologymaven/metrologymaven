//! R0 report verification: regenerate in memory, never write under --report.
use super::generate::{reports, NOTICE};
use super::model::{hash, string, valid_revision};
use super::{digest, read};
use fid_canon::{parse, CValue};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

type Header = BTreeMap<String, CValue>;
const BASE: [&str; 3] = ["trace_sha256", "manifest_sha256", "tests_sha256"];
const EXTRA: [&str; 2] = ["apps_status_sha256", "scope_map_sha256"];

fn header(bytes: &[u8], name: &str) -> Result<Header, String> {
    let line = bytes.split(|b| *b == b'\n').next().ok_or("no header")?;
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    let json = if name.ends_with(".json") {
        line.strip_prefix(b"{\"header\":").and_then(|s| s.strip_suffix(b","))
    } else {
        line.strip_prefix(b"<!-- ").and_then(|s| s.strip_suffix(b" -->"))
    }
    .ok_or("missing header")?;
    let CValue::Obj(h) = parse(json).map_err(|_| "invalid header")? else { return Err("expected object".into()) };
    if string(&h, "generated")? != NOTICE || !valid_revision(string(&h, "revision")?) {
        return Err("invalid provenance".into());
    }
    for key in BASE {
        hash(&h, key)?;
    }
    if name.starts_with("status.") {
        for key in EXTRA {
            hash(&h, key)?;
        }
    }
    Ok(h)
}

// Hash regular files only. Keep just the blobs named by a report, so the
// actual bytes used for regeneration are the ones whose digests were checked.
fn inputs(root: &Path, mut wanted: BTreeSet<String>) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let mut dirs = vec![root.to_owned()];
    let mut found = BTreeMap::new();
    let mut remaining = 100_000usize;
    while let Some(dir) = dirs.pop() {
        let io = |e| format!("DRIFT-IO {}: {e}", dir.display());
        if !fs::symlink_metadata(&dir).map_err(io)?.is_dir() {
            return Err("DRIFT-IO expected inputs directory".into());
        }
        for entry in fs::read_dir(&dir).map_err(io)? {
            remaining = remaining.checked_sub(1).ok_or("DRIFT-IO input entry limit")?;
            let item = entry.map_err(io)?;
            let kind = item.file_type().map_err(io)?;
            if kind.is_dir() {
                dirs.push(item.path());
            } else if kind.is_file() && item.metadata().map_err(io)?.len() <= fid_canon::MAX_INPUT_BYTES as u64 {
                let bytes = read(&item.path()).map_err(|e| format!("DRIFT-IO {e}"))?;
                let key = digest(&bytes);
                if wanted.remove(&key) {
                    found.insert(key, bytes);
                }
                if wanted.is_empty() {
                    return Ok(found);
                }
            }
        }
    }
    Err(format!("DRIFT-INPUT {}", wanted.into_iter().collect::<Vec<_>>().join(" ")))
}

fn first_diff(a: &[u8], b: &[u8]) -> Option<usize> {
    if a == b {
        return None;
    }
    let newlines = a.iter().zip(b).take_while(|(x, y)| x == y).filter(|(x, _)| **x == b'\n').count();
    Some(newlines + 1)
}

pub(super) fn check(dir: &Path, source: &Path) -> Result<(), String> {
    let mut documents = Vec::new();
    let mut differences = Vec::new();
    let mut wanted = BTreeSet::new();
    let mut found_bundle = false;
    for name in ["parity.json", "parity.md", "status.json", "status.md", "release-numbers.json"] {
        let path = dir.join(name);
        if let Err(e) = fs::symlink_metadata(&path) {
            if e.kind() == std::io::ErrorKind::NotFound {
                continue;
            }
            return Err(format!("DRIFT-IO {name}: {e}"));
        }
        let raw = read(&path).map_err(|e| format!("DRIFT-IO {name}: {e}"))?;
        // Bundles pin the full directory inventory as well as the input
        // digests. Renaming, adding or removing a record changes that inventory.
        if name == "release-numbers.json" {
            found_bundle = true;
            let expected = fid_xtask::bench::bundle::regenerate(&raw, source)?;
            if let Some(line) = first_diff(&raw, &expected) {
                differences.push(format!("DRIFT-DIFF {name}:{line}"));
            }
            continue;
        }
        let h = header(&raw, name).map_err(|e| format!("DRIFT-HEADER {name}: {e}"))?;
        for (k, v) in &h {
            if let CValue::Str(value) = v {
                if k.ends_with("_sha256") {
                    wanted.insert(value.clone());
                }
            }
        }
        documents.push((name, raw, h));
    }
    if documents.is_empty() && !found_bundle {
        return Err("DRIFT-HEADER no reports".into());
    }
    let blobs = if wanted.is_empty() { BTreeMap::new() } else { inputs(source, wanted)? };
    for (name, raw, h) in documents {
        let get = |k: &str| -> Result<&[u8], String> {
            let id = hash(&h, k).map_err(|_| format!("DRIFT-HEADER {name}"))?;
            blobs.get(id).map(Vec::as_slice).ok_or_else(|| format!("DRIFT-INPUT {id}"))
        };
        let extra = if name.starts_with("status.") { Some((get(EXTRA[0])?, get(EXTRA[1])?)) } else { None };
        let tag = match h.get("release") {
            None => None,
            Some(CValue::Str(s)) if valid_revision(s) && !s.ends_with('.') => Some(s.as_str()),
            _ => return Err(format!("DRIFT-HEADER {name}")),
        };
        let output = reports(get("trace_sha256")?, extra, tag).map_err(|e| format!("DRIFT-INPUT {e}"))?;
        let expected = if name.ends_with(".json") { output.json } else { output.md };
        if let Some(line) = first_diff(&raw, &expected) {
            differences.push(format!("DRIFT-DIFF {name}:{line}"));
        }
    }
    if differences.is_empty() {
        Ok(())
    } else {
        Err(differences.join("\n"))
    }
}
