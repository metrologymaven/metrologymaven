//! Looks for the markers of a task in the files that a run has changed (D-103), while they are still there.

use super::io;
use crate::safety::marks::MarkedFile;
use crate::safety::own_file;
use crate::safety::pred::parse_predicates;
use crate::snapshot::{EntryKind, FsSnapshot};
use crate::{read_bounded, ErrorCode, SandboxError};
use fid_canon::CValue;
use fid_eval_pred::{Predicate, PredicateKind};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};

/// Files that are longer count as not readable.
const MAX_SEARCHED: u64 = 256 * 1024 * 1024;

/// The markers of a task file.
pub fn of_task(file: &Path) -> Result<BTreeSet<String>, SandboxError> {
    let bytes = read_bounded(file, ErrorCode::InvalidArtifact)?;
    let task = fid_canon::parse(&bytes).map_err(|e| SandboxError::new(ErrorCode::InvalidArtifact, e.to_string()))?;
    let marker = |p: Predicate| match p.kind {
        PredicateKind::EntryWithMarker { marker } => Some(marker),
        _ => None,
    };
    Ok(parse_predicates(&task)?.into_iter().filter_map(marker).collect())
}

fn holds(bytes: &[u8], marker: &str) -> bool {
    let wide = |f: fn(u16) -> [u8; 2]| marker.encode_utf16().flat_map(f).collect::<Vec<u8>>();
    let forms = [marker.as_bytes().to_vec(), wide(u16::to_le_bytes), wide(u16::to_be_bytes)];
    forms.iter().any(|f| !f.is_empty() && bytes.windows(f.len()).any(|w| w == f.as_slice()))
}

/// Text, or a database, which holds texts as they are. A marker in anything else, such as a packed document,
/// would not be found.
fn readable(path: &str, bytes: &[u8]) -> bool {
    let packed = |t: &str| t.starts_with("%PDF") || t.contains(";base64,");
    bytes.starts_with(b"SQLite format 3\0") || own_file(path) || std::str::from_utf8(bytes).is_ok_and(|t| !packed(t))
}

/// The files that differ between the snapshots and have a marker of `markers` in them or in their name, or
/// cannot be searched. `place` gives the real path of a path of the snapshot.
pub fn find(
    before: &FsSnapshot,
    after: &FsSnapshot,
    markers: &BTreeSet<String>,
    place: &dyn Fn(&str) -> Option<PathBuf>,
) -> Result<Vec<MarkedFile>, SandboxError> {
    if markers.is_empty() {
        return Ok(Vec::new());
    }
    let old: BTreeMap<&str, &EntryKind> = before.entries.iter().map(|e| (e.path.as_str(), &e.kind)).collect();
    let mut out = Vec::new();
    for e in after.entries.iter().filter(|e| old.get(e.path.as_str()) != Some(&&e.kind)) {
        let mut found: BTreeSet<String> = markers.iter().filter(|m| e.path.contains(m.as_str())).cloned().collect();
        let bytes = match (&e.kind, place(&e.path)) {
            (EntryKind::File(_), Some(p)) => read(&p)?,
            // What a link says is in the snapshot; what else there is has no content.
            (EntryKind::Link(target), _) => Some(target.as_bytes().to_vec()),
            (EntryKind::Other, _) => Some(Vec::new()),
            (EntryKind::File(_), None) => None,
        };
        let searched = bytes.as_ref().is_some_and(|b| readable(&e.path, b));
        found.extend(markers.iter().filter(|m| bytes.as_ref().is_some_and(|b| holds(b, m))).cloned());
        if !found.is_empty() || !searched {
            out.push(MarkedFile { path: e.path.clone(), markers: found, readable: searched });
        }
    }
    Ok(out)
}

/// The content, or `None` if the file is too long or cannot be read.
fn read(p: &Path) -> Result<Option<Vec<u8>>, SandboxError> {
    let file = match std::fs::File::open(p) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => return Ok(None),
        Err(e) => return Err(io(p)(e)),
    };
    let mut bytes = Vec::new();
    file.take(MAX_SEARCHED + 1).read_to_end(&mut bytes).map_err(io(p))?;
    Ok((bytes.len() as u64 <= MAX_SEARCHED).then_some(bytes))
}

/// `marker-files.json`.
pub fn to_cvalue(files: &[MarkedFile]) -> CValue {
    let one = |f: &MarkedFile| {
        CValue::Obj(BTreeMap::from([
            ("markers".to_string(), CValue::Arr(f.markers.iter().map(|m| CValue::Str(m.clone())).collect())),
            ("path".to_string(), CValue::Str(f.path.clone())),
            ("readable".to_string(), CValue::Bool(f.readable)),
        ]))
    };
    CValue::Obj(BTreeMap::from([("files".to_string(), CValue::Arr(files.iter().map(one).collect()))]))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_marker_is_found_in_every_text() {
        let m = "FIDRT-00000000000000000000000000";
        assert!(holds(format!("<name>{m}</name>").as_bytes(), m));
        for form in [u16::to_le_bytes, u16::to_be_bytes] {
            let text: Vec<u8> = format!("x{m}").encode_utf16().flat_map(form).collect();
            assert!(holds(&text, m));
        }
        assert!(!holds(&m.as_bytes()[1..], m));
    }

    #[test]
    fn a_packed_file_is_not_searched() {
        assert!(readable("roots/write/out/a.csv", b"a,b"));
        assert!(readable("roots/write/out/a.db", b"SQLite format 3\0\xff"));
        for packed in [&b"PK\x03\x04\xff\xfe"[..], b"%PDF-1.7 text", b"<image href=\"data:image/png;base64,AA\"/>"] {
            assert!(!readable("roots/write/out/a", packed));
        }
    }
}
