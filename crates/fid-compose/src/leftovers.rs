//! What a run that was cut off has left behind (decision D-125): files under the names that the part gets again
//! when its batch is resumed.
//!
//! No export replaces a file, so the names have to be free. A file is moved away only if the run itself says that
//! it wrote it: an entry on its branch names the file with the digest of its content, and the content is still
//! that. It keeps its folder and gets a name that says what it is. Nothing is deleted. A file that was written
//! right before the end, without its entry, is nobody's for certain, and the refusal of the next run names it.

use crate::programs::place;
use fid_bus::policy::fs::Roots;
use fid_canon::CValue;
use fid_program::output::writes_file;
use fid_program_rec::conv::RecordedCommand;
use fid_registry::{CommandRef, Manifest};
use fid_run::RunRecord;
use fid_types::Digest;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Every file that `v` names as written: `{"name", "root", "sha256"}` of an export of a report.
fn receipts(v: &CValue, out: &mut BTreeMap<String, Digest>) {
    match v {
        CValue::Obj(o) => {
            let text = |key: &str| if let Some(CValue::Str(s)) = o.get(key) { Some(s.as_str()) } else { None };
            let digest = text("sha256").and_then(|d| Digest::parse(d).ok());
            if let (Some(root), Some(name), Some(digest)) = (text("root"), text("name"), digest) {
                let root = root.trim_start_matches("root:").trim_start_matches("//");
                out.insert(format!("root:{root}/{name}"), digest);
            }
            o.values().for_each(|v| receipts(v, out));
        }
        CValue::Arr(all) => all.iter().for_each(|v| receipts(v, out)),
        _ => {}
    }
}

/// The digest that an export of one file has in its event.
fn digest(v: &CValue) -> Option<Digest> {
    match v {
        CValue::Obj(o) => match o.get("sha256") {
            Some(CValue::Str(d)) => Digest::parse(d).ok(),
            _ => o.values().find_map(digest),
        },
        CValue::Arr(all) => all.iter().find_map(digest),
        _ => None,
    }
}

/// The files that the commands `done` on the branch of a run have written, each with the digest it had.
fn written(done: &[RecordedCommand], manifest: &Manifest) -> BTreeMap<String, Digest> {
    let mut out = BTreeMap::new();
    for c in done {
        c.events.iter().for_each(|e| receipts(e, &mut out));
        let (key, CValue::Obj(args)) = (CommandRef { id: c.command.clone(), major: c.major }, &c.args) else {
            continue;
        };
        let Some(def) = manifest.commands.get(&key) else { continue };
        for (_, v) in args.iter().filter(|(name, _)| writes_file(def, name)) {
            if let (CValue::Str(file), Some(digest)) = (v, c.events.iter().find_map(digest)) {
                out.insert(file.clone(), digest);
            }
        }
    }
    out
}

/// `part.pdf` of the run `..-0123456789ab` becomes `part-interrupted-0123456789ab.pdf`.
fn aside(file: &Path, run: &str) -> Option<PathBuf> {
    let stem = file.file_stem()?.to_str()?;
    let of = run.rsplit('-').next()?;
    let ext = file.extension().and_then(|e| e.to_str()).map(|e| format!(".{e}")).unwrap_or_default();
    Some(file.with_file_name(format!("{stem}-interrupted-{of}{ext}")))
}

/// Moves the files away that `run` has written with its commands `done`: the handle and the new name of each.
pub(crate) fn set_aside(
    run: &RunRecord,
    done: &[RecordedCommand],
    manifest: &Manifest,
    roots: &Roots,
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (handle, digest) in written(done, manifest) {
        let Some(at) = place(roots, &handle) else { continue };
        // A link leads to a file of another place, which no export has written.
        let own = std::fs::symlink_metadata(&at).is_ok_and(|m| m.is_file());
        let same = || std::fs::File::open(&at).ok().and_then(|f| fid_run::sha256_stream(f).ok()) == Some(digest);
        let Some(to) = aside(&at, &run.run_id().to_string()) else { continue };
        // The project has one writer, so nobody else gives a file of this run its name.
        if own && same() && std::fs::symlink_metadata(&to).is_err() && std::fs::rename(&at, &to).is_ok() {
            let name = to.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            out.push((handle, name));
        }
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_new_name_says_what_the_file_is() {
        let run = "0190d000-0000-7000-8000-0123456789ab";
        let to = |file: &str| aside(Path::new(file), run).unwrap();
        assert_eq!(to("/w/SN-1.pdf"), Path::new("/w/SN-1-interrupted-0123456789ab.pdf"));
        assert_eq!(to("/w/a.b"), Path::new("/w/a-interrupted-0123456789ab.b"));
        assert_eq!(to("/w/table"), Path::new("/w/table-interrupted-0123456789ab"));
    }

    #[test]
    fn a_receipt_names_a_file_at_any_depth() {
        let digest = format!("sha256:{}", "a".repeat(64));
        let v = format!(r#"[{{"data":{{"files":[{{"name":"t.csv","root":"root://work","sha256":"{digest}"}}]}}}}]"#);
        let mut out = BTreeMap::new();
        receipts(&fid_canon::parse(v.as_bytes()).unwrap(), &mut out);
        assert_eq!(out.into_keys().collect::<Vec<_>>(), ["root:work/t.csv"]);
    }
}
