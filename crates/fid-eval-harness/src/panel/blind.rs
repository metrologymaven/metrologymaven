//! Blinded review bundles. Only the review/ directory may be handed to reviewers.
//! key.json stays with the organiser, who opens the matching read-only sandboxes.

use super::storage::{check_dir, Run};
use super::Error;
use crate::record::MAX_RUN_RECORDS;
use fid_canon::{to_canonical_bytes, CValue};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{DirBuilder, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Component, Path};

/// Bound the aggregate original IDs before copying them into the private key.
const MAX_ID_BYTES: usize = 16 * 1024 * 1024;

/// Encode both files before touching the destination. The public index is
/// constructed solely from the independently generated random IDs.
fn documents(runs: &[Run]) -> Result<(Vec<u8>, Vec<u8>), Error> {
    if runs.len() > MAX_RUN_RECORDS {
        return Err(Error("panel_limit"));
    }
    let mut originals = BTreeSet::new();
    let mut remaining = MAX_ID_BYTES;
    for run in runs {
        let id = run.record.run_id.as_str();
        remaining = remaining.checked_sub(id.len()).ok_or(Error("panel_limit"))?;
        if id.is_empty() || !originals.insert(id) {
            return Err(Error("invalid_run"));
        }
    }

    // An OS-random 128-bit label contains no timestamp or sequential prefix.
    // BTreeMap ordering gives a fresh permutation without using the run ID.
    let mut mapping = BTreeMap::new();
    for run in runs {
        let mut bits = [0; 16];
        getrandom::getrandom(&mut bits).map_err(|_| Error("random_unavailable"))?;
        let review_id = format!("{:032x}", u128::from_be_bytes(bits));
        if originals.contains(review_id.as_str())
            || mapping.insert(review_id, CValue::Str(run.record.run_id.clone())).is_some()
        {
            return Err(Error("review_id_collision"));
        }
    }
    let index = CValue::Obj(BTreeMap::from([
        ("format".into(), CValue::Str("panel-review/v1".into())),
        ("review_ids".into(), CValue::Arr(mapping.keys().cloned().map(CValue::Str).collect())),
    ]));
    let key = CValue::Obj(BTreeMap::from([
        ("format".into(), CValue::Str("panel-key/v1".into())),
        ("runs".into(), CValue::Obj(mapping)),
    ]));
    let encode = |v: &CValue| to_canonical_bytes(v).map_err(|_| Error("encoding"));
    Ok((encode(&key)?, encode(&index)?))
}

fn create_dir(path: &Path) -> Result<(), Error> {
    let mut builder = DirBuilder::new();
    builder.recursive(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path).map_err(|e| match e.kind() {
        ErrorKind::AlreadyExists => Error("package_exists"),
        _ => Error("io"),
    })?;
    check_dir(path)
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.create_new(true).write(true).open(path).map_err(|_| Error("io"))?;
    file.write_all(bytes).and_then(|()| file.sync_all()).map_err(|_| Error("io"))
}

/// Require a new, private bundle under an existing directory. Never reuse an
/// earlier index or place the key in a directory shared with the panel.
pub(super) fn package(runs: &[Run], out: &Path) -> Result<(), Error> {
    if out.file_name().is_none() || out.components().any(|c| c == Component::ParentDir) {
        return Err(Error("unsafe_path"));
    }
    let parent = out.parent().ok_or(Error("unsafe_path"))?;
    check_dir(parent)?;
    let (key, index) = documents(runs)?;
    create_dir(out)?;
    // Write the mapping first: a reviewer must never receive IDs without a key.
    write_new(&out.join("key.json"), &key)?;
    let review = out.join("review");
    create_dir(&review)?;
    write_new(&review.join("index.json"), &index)
}
