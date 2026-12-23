//! Whether files of a run that was cut off may still be there when its part is measured again (decision D-125).
//!
//! No export replaces a file, so the new run would be refused. Which file is whose cannot be proven: the journal
//! says what a run wrote and not into which folder its names led then. So nothing that is there gets another name
//! or is touched at all. The new run gives its own files names that nobody has
//! ([`fid_program::output::other_name`]), and the batch says which files belong to the run that counts.

use crate::programs::place;
use fid_bus::policy::fs::Roots;
use fid_canon::CValue;
use fid_program::output::writes_file;
use fid_program_rec::conv::RecordedCommand;
use fid_registry::{CommandRef, Manifest};
use std::collections::BTreeSet;
use std::io::ErrorKind;

/// Every file that `v` names as written: `{"name", "root", "sha256"}` of an export of a report.
fn receipts(v: &CValue, out: &mut BTreeSet<String>) {
    match v {
        CValue::Obj(o) => {
            let text = |key: &str| if let Some(CValue::Str(s)) = o.get(key) { Some(s.as_str()) } else { None };
            if let (Some(root), Some(name), Some(_)) = (text("root"), text("name"), text("sha256")) {
                let root = root.trim_start_matches("root:").trim_start_matches("//");
                out.insert(format!("root:{root}/{name}"));
            }
            o.values().for_each(|v| receipts(v, out));
        }
        CValue::Arr(all) => all.iter().for_each(|v| receipts(v, out)),
        _ => {}
    }
}

/// The files that the commands `done` of a run have written.
pub(crate) fn written(done: &[RecordedCommand], manifest: &Manifest) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for c in done {
        c.events.iter().for_each(|e| receipts(e, &mut out));
        let (key, CValue::Obj(args)) = (CommandRef { id: c.command.clone(), major: c.major }, &c.args) else {
            continue;
        };
        let Some(def) = manifest.commands.get(&key) else { continue };
        out.extend(args.iter().filter(|(name, _)| writes_file(def, name)).filter_map(|(_, v)| match v {
            CValue::Str(file) => Some(file.clone()),
            _ => None,
        }));
    }
    out
}

/// Whether there is something at the place of `file` now, or nobody can tell.
pub(crate) fn may_be_there(roots: &Roots, file: &str) -> bool {
    let seen = place(roots, file).map(|at| at.symlink_metadata());
    !matches!(seen, Some(Err(e)) if e.kind() == ErrorKind::NotFound)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_receipt_names_a_file_at_any_depth() {
        let digest = format!("sha256:{}", "a".repeat(64));
        let v = format!(r#"[{{"data":{{"files":[{{"name":"t.csv","root":"root://work","sha256":"{digest}"}}]}}}}]"#);
        let mut out = BTreeSet::new();
        receipts(&fid_canon::parse(v.as_bytes()).unwrap(), &mut out);
        assert_eq!(out.into_iter().collect::<Vec<_>>(), ["root:work/t.csv"]);
    }
}
