//! What a run that was cut off has left behind (decision D-125): files under the names that the part gets again
//! when its batch is resumed.
//!
//! No export replaces a file, so the names have to be free. A file gets another name only if the run itself says
//! that it wrote it: an entry of its own names the file with the digest of its content, the content is still that,
//! and no later run has written a file of that name. It stays in its folder, and its new name says what it is.
//! Nothing is deleted, and nothing outside the folder of the export is touched: a link is no file that an export
//! wrote, wherever it leads. A file that was written right before the end, without its entry, is nobody's for
//! certain, and the refusal of the next run names it. What is to be renamed is in the journal before it is done.

use crate::programs::place;
use fid_bus::error::BusError;
use fid_bus::policy::fs::Roots;
use fid_canon::CValue;
use fid_program::output::writes_file;
use fid_program_rec::conv::RecordedCommand;
use fid_registry::{CommandRef, Manifest};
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

/// The files that the commands `done` of a run have written, each with the digest it had.
pub(crate) fn written(done: &[RecordedCommand], manifest: &Manifest) -> BTreeMap<String, Digest> {
    let mut out = BTreeMap::new();
    for c in done {
        c.events.iter().for_each(|e| receipts(e, &mut out));
        let (key, CValue::Obj(args)) = (CommandRef { id: c.command.clone(), major: c.major }, &c.args) else {
            continue;
        };
        let Some(def) = manifest.commands.get(&key) else { continue };
        for (_, v) in args.iter().filter(|(name, _)| writes_file(def, name)) {
            if let (CValue::Str(file), Some(digest)) = (v, c.events.iter().find_map(digest)) {
                out.insert(file.replacen("root://", "root:", 1), digest);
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

/// Where the file `handle` lies: the links to its folder are followed, and the folder is in the approved one. The
/// name itself is not, since an export never writes through a link.
fn lies(roots: &Roots, handle: &str) -> Option<PathBuf> {
    let (folder, name) = handle.rsplit_once('/').filter(|(_, name)| !name.is_empty())?;
    let root = folder.split('/').next().filter(|r| r.starts_with("root:"))?;
    let (folder, root) = (place(roots, folder)?, place(roots, root)?);
    folder.starts_with(root).then(|| folder.join(name))
}

/// The longest name of a file on common disks, in bytes.
const MAX_NAME: usize = 255;

/// A file with a name that a run wrote.
pub(crate) struct Left {
    pub file: String,
    /// Its new name, or why it keeps the one it has.
    pub name: Result<String, String>,
    from: PathBuf,
    to: PathBuf,
}

impl Left {
    /// Gives the file its new name, which no other file has: a hard link fails if there is one, a plain rename
    /// would replace it. A disk without hard links, such as a FAT stick, keeps the file as it is.
    pub(crate) fn rename(&self) -> std::io::Result<()> {
        std::fs::hard_link(&self.from, &self.to)?;
        std::fs::remove_file(&self.from)
    }
}

/// What is there of the files that the run `run` has `written`. `later` says whether a later run has written a
/// file of that name.
pub(crate) fn left(
    run: &str,
    written: BTreeMap<String, Digest>,
    roots: &Roots,
    later: &dyn Fn(&str) -> Option<String>,
) -> Vec<Left> {
    let one = |(file, digest): (String, Digest)| {
        let from = lies(roots, &file)?;
        let there = std::fs::symlink_metadata(&from).ok()?;
        let to = aside(&from, run)?;
        let same = || std::fs::File::open(&from).ok().and_then(|f| fid_run::sha256_stream(f).ok()) == Some(digest);
        let name = to.file_name()?.to_string_lossy().into_owned();
        let name = if !there.is_file() {
            Err("it is a link or a folder, and no export writes one".to_owned())
        } else if let Some(run) = later(&file) {
            Err(format!("run {run} has written a file of this name since"))
        } else if !same() {
            Err("it is not what the interrupted run wrote".to_owned())
        } else if name.len() > MAX_NAME {
            Err("its new name would be too long".to_owned())
        } else if std::fs::symlink_metadata(&to).is_ok() {
            Err(format!("the name {name} is taken"))
        } else {
            Ok(name)
        };
        Some(Left { file, name, from, to })
    };
    written.into_iter().filter_map(one).collect()
}

/// Gives the files their new names with `rename`. `note` writes down before what gets which name and what keeps its
/// own, and after it what could not be renamed, which stays where it was.
pub(crate) fn settle(
    found: &[Left],
    note: &mut dyn FnMut(CValue) -> Result<(), BusError>,
    rename: &dyn Fn(&Left) -> std::io::Result<()>,
) -> Result<(), BusError> {
    let row = |file: &str, name: Result<&str, &str>| {
        let (key, value) = match name {
            Ok(name) => ("name", name),
            Err(why) => ("why", why),
        };
        let row = [("file", file), (key, value)];
        CValue::Obj(row.map(|(k, v)| (k.to_owned(), CValue::Str(v.to_owned()))).into())
    };
    if found.is_empty() {
        return Ok(());
    }
    let named = |f: &Left| row(&f.file, f.name.as_deref().map_err(String::as_str));
    note(CValue::Arr(found.iter().map(named).collect()))?;
    let mut kept = Vec::new();
    for f in found.iter().filter(|f| f.name.is_ok()) {
        if let Err(why) = rename(f) {
            kept.push(row(&f.file, Err(&format!("this disk does not let it be renamed safely: {why}"))));
        }
    }
    if kept.is_empty() {
        Ok(())
    } else {
        note(CValue::Arr(kept))
    }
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

    /// A disk without hard links: the file stays, the others get their names, and the reason is noted.
    #[test]
    fn what_cannot_be_renamed_stays_and_is_told() {
        let one = |file: &str| Left {
            file: file.to_owned(),
            name: Ok(format!("{file}-interrupted")),
            from: PathBuf::from(file),
            to: PathBuf::new(),
        };
        let (mut noted, done) = (Vec::new(), std::cell::RefCell::new(Vec::new()));
        let rename = |f: &Left| {
            if f.file == "stick" {
                return Err(std::io::Error::from(std::io::ErrorKind::Unsupported));
            }
            done.borrow_mut().push(f.file.clone());
            Ok(())
        };
        let mut note = |v: CValue| {
            noted.push(String::from_utf8(fid_canon::to_canonical_bytes(&v).unwrap()).unwrap());
            Ok(())
        };
        settle(&[one("stick"), one("disk")], &mut note, &rename).unwrap();
        assert_eq!(done.into_inner(), ["disk"]);
        assert_eq!(noted.len(), 2);
        assert!(noted[0].contains("stick-interrupted") && noted[0].contains("disk-interrupted"), "{noted:?}");
        assert!(noted[1].contains(r#""file":"stick","why":"this disk"#) && !noted[1].contains("disk-int"), "{noted:?}");
    }

    /// The new name replaces nothing, also if the other file came after the look at it.
    #[test]
    fn a_rename_replaces_no_file() {
        let base = std::env::temp_dir().join(format!("fid-leftovers-{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        let (from, to) = (base.join("a"), base.join("b"));
        std::fs::write(&from, "a").unwrap();
        std::fs::write(&to, "b").unwrap();
        let left = Left { file: String::new(), name: Ok("b".into()), from: from.clone(), to: to.clone() };
        assert!(left.rename().is_err());
        assert_eq!((std::fs::read(from).unwrap(), std::fs::read(to).unwrap()), (b"a".to_vec(), b"b".to_vec()));
        std::fs::remove_dir_all(base).unwrap();
    }
}
