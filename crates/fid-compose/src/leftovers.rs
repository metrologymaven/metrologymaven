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
        // An export of a report has no argument that is its file: only the receipt says it.
        let done = RecordedCommand {
            entry: fid_types::Digest::from_bytes([1; 32]),
            command: "report.export_csv".to_owned(),
            major: 1,
            principal: fid_bus::principal::PrincipalRef {
                kind: fid_types::PrincipalKind::Script,
                id: fid_bus::principal::PrincipalId::new("a").unwrap(),
            },
            class: fid_types::SideEffect::W1,
            args: CValue::Obj(Default::default()),
            events: vec![fid_canon::parse(v.as_bytes()).unwrap()],
        };
        let manifest = Manifest {
            format: 1,
            quantity_catalogue_digest: fid_types::Digest::from_bytes([0; 32]),
            commands: Default::default(),
        };
        assert_eq!(written(&[done], &manifest).into_iter().collect::<Vec<_>>(), ["root:work/t.csv"]);
    }

    #[test]
    fn a_file_is_gone_only_if_its_place_says_so() {
        let dir = std::env::temp_dir().join(format!("fid-leftovers-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.dfq"), "x").unwrap();
        let root = format!(r#"[{{"id":"work","kind":"export","path":{:?}}}]"#, dir.to_string_lossy());
        let roots = Roots::from_value(&fid_canon::parse(root.as_bytes()).unwrap()).unwrap();
        assert!(may_be_there(&roots, "root:work/a.dfq"));
        assert!(!may_be_there(&roots, "root:work/b.dfq"));
        // Of a folder that is not known any more nobody can tell.
        assert!(may_be_there(&roots, "root:other/a.dfq"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
