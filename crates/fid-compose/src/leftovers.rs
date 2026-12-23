//! What a run that was cut off has left behind (decision D-125): files under the names that the part gets again
//! when its batch is resumed.
//!
//! No export replaces a file, so the names have to be free. A file gets another name only if the run itself says
//! that it wrote it: an entry of its own names the file with the digest of its content, the content is still that,
//! and nothing that was journaled after the run says that it wrote this file. Two names can lead to one file, on a
//! disk that makes no difference between `A` and `a` or through two approved folders of which one holds the other,
//! so files are compared by their identity on the disk and never by what they are called. When in doubt the file
//! stays, and the batch says why.
//!
//! It stays in its folder, and its new name says what it is. The folder is opened once, inside the approved one,
//! and everything happens in what was opened. Nothing is deleted or replaced, and a link is no file that an export
//! wrote, wherever it leads. A file that was written right before the end, without its entry, is nobody's for
//! certain, and the refusal of the next run names it. What is to be renamed is in the journal before it is done.

use crate::programs::place;
use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt};
use cap_std::ambient_authority;
use cap_std::fs::{Dir, OpenOptions};
use fid_bus::error::BusError;
use fid_bus::policy::fs::Roots;
use fid_canon::CValue;
use fid_program::output::writes_file;
use fid_program_rec::conv::RecordedCommand;
use fid_registry::{CommandRef, Manifest};
use fid_store::layout::FolderId;
use fid_types::Digest;
use std::collections::BTreeMap;
use std::fs::File;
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

/// The folder of the file `handle` and its name there. The links to the folder are followed, and the folder is in
/// the approved one. The name itself is not followed, since an export never writes through a link.
fn lies(roots: &Roots, handle: &str) -> Option<(Dir, PathBuf, String)> {
    let (folder, name) = handle.rsplit_once('/').filter(|(_, name)| !name.is_empty())?;
    let root = folder.split('/').next().filter(|r| r.starts_with("root:"))?;
    let (folder, root) = (place(roots, folder)?, place(roots, root)?);
    let below = folder.strip_prefix(&root).ok()?;
    let dir = Dir::open_ambient_dir(&root, ambient_authority()).ok()?;
    let dir = if below.as_os_str().is_empty() { dir } else { dir.open_dir(below).ok()? };
    Some((dir, folder, name.to_owned()))
}

/// The file `name` of `dir`, if it is one and no link.
fn opened(dir: &Dir, name: &str) -> std::io::Result<File> {
    let mut how = OpenOptions::new();
    let file = dir.open_with(name, how.read(true).follow(FollowSymlinks::No))?;
    if file.metadata()?.is_file() {
        Ok(file.into_std())
    } else {
        Err(std::io::Error::other("no file"))
    }
}

fn identity(dir: &Dir, name: &str) -> std::io::Result<FolderId> {
    FolderId::of(&opened(dir, name)?)
}

/// The longest name of a file on common disks, in bytes.
const MAX_NAME: usize = 255;

/// A file that something journaled after the run says it wrote.
pub(crate) struct Later {
    file: String,
    /// Who wrote it, for a person.
    by: String,
    /// `Ok(None)`: there is no such file now. `Err`: nobody can tell.
    is: Result<Option<FolderId>, ()>,
}

impl Later {
    pub(crate) fn new(roots: &Roots, file: String, by: String) -> Later {
        let is = match lies(roots, &file) {
            None => Err(()),
            Some((dir, _, name)) => match identity(&dir, &name) {
                Ok(id) => Ok(Some(id)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(_) => Err(()),
            },
        };
        Later { file, by, is }
    }

    /// Whether it is the file with the identity `id`, which is called `name`; if nobody can tell, whether it could be.
    fn may_be(&self, id: FolderId, name: &str) -> bool {
        match self.is {
            Ok(is) => is == Some(id),
            Err(()) => self.file.rsplit('/').next().is_some_and(|n| n.to_lowercase() == name.to_lowercase()),
        }
    }
}

/// A file to rename, in the folder that was opened for it.
struct Held {
    dir: Dir,
    from: String,
    to: String,
    id: FolderId,
    digest: Digest,
}

/// Gives `from` the name `to` in one step that fails if there is a file of that name.
fn step(dir: &Dir, from: &str, to: &str) -> std::io::Result<()> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use rustix::fs::{renameat_with, RenameFlags};
        use rustix::io::Errno;
        match renameat_with(dir, from, dir, to, RenameFlags::NOREPLACE) {
            Ok(()) => return Ok(()),
            // This disk does not know such a step.
            Err(Errno::INVAL | Errno::NOSYS | Errno::OPNOTSUPP) => {}
            Err(e) => return Err(e.into()),
        }
    }
    // A hard link fails if there is a file of the new name, a plain rename would replace it. A disk that has none
    // either, such as a FAT stick on some systems, keeps the file as it is.
    dir.hard_link(from, dir, to)?;
    one_name(dir, from, to)
}

/// Takes the name `from` away from a file that has the name `to` as well.
fn one_name(dir: &Dir, from: &str, to: &str) -> std::io::Result<()> {
    if identity(dir, from)? == identity(dir, to)? {
        dir.remove_file(from)
    } else {
        Err(std::io::Error::other("somebody else has put a file there"))
    }
}

impl Held {
    fn is_mine(&self, name: &str) -> bool {
        let file = opened(&self.dir, name).ok().filter(|f| FolderId::of(f).ok() == Some(self.id));
        file.and_then(|f| fid_run::sha256_stream(f).ok()) == Some(self.digest)
    }

    fn rename(&self) -> std::io::Result<()> {
        // A resume that was cut off between the two halves of the step leaves the file with both names.
        if identity(&self.dir, &self.to).is_ok_and(|id| id == self.id) {
            return one_name(&self.dir, &self.from, &self.to);
        }
        step(&self.dir, &self.from, &self.to)?;
        if self.is_mine(&self.to) {
            return Ok(());
        }
        // Somebody has changed it or put another in its place since it was looked at.
        step(&self.dir, &self.to, &self.from)?;
        Err(std::io::Error::other("somebody has just changed it"))
    }
}

/// A file with a name that a run wrote.
pub(crate) struct Left {
    pub file: String,
    /// Its new name, or why it keeps the one it has.
    pub name: Result<String, String>,
    held: Option<Held>,
}

impl Left {
    pub(crate) fn rename(&self) -> std::io::Result<()> {
        self.held.as_ref().ok_or_else(|| std::io::Error::other("no file"))?.rename()
    }
}

/// What is there of the files that the run `run` has `written`. `later` are the files that were written after it.
pub(crate) fn left(run: &str, written: BTreeMap<String, Digest>, roots: &Roots, later: &[Later]) -> Vec<Left> {
    let one = |(file, digest): (String, Digest)| {
        let (dir, folder, from) = lies(roots, &file)?;
        dir.symlink_metadata(&from).ok()?;
        let to = aside(&folder.join(&from), run)?.file_name()?.to_str()?.to_owned();
        let looked = opened(&dir, &from).and_then(|f| Ok((FolderId::of(&f)?, fid_run::sha256_stream(f))));
        let mut id = None;
        let name = match looked {
            Err(_) => Err("it is a link or a folder, or nobody may read it".to_owned()),
            Ok((is, content)) => {
                id = Some(is);
                let taken = || dir.symlink_metadata(&to).is_ok() && identity(&dir, &to).ok() != Some(is);
                if let Some(other) = later.iter().find(|l| l.may_be(is, &from)) {
                    Err(format!("{} has written this file since", other.by))
                } else if content.ok() != Some(digest) {
                    Err("it is not what the interrupted run wrote".to_owned())
                } else if to.len() > MAX_NAME {
                    Err("its new name would be too long".to_owned())
                } else if taken() {
                    Err(format!("the name {to} is taken"))
                } else {
                    Ok(to.clone())
                }
            }
        };
        let held = id.filter(|_| name.is_ok()).map(|id| Held { dir, from, to, id, digest });
        Some(Left { file, name, held })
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
    let row = |members: &[(&str, &str)]| {
        CValue::Obj(members.iter().map(|(k, v)| ((*k).to_owned(), CValue::Str((*v).to_owned()))).collect())
    };
    if found.is_empty() {
        return Ok(());
    }
    let named = |f: &Left| match &f.name {
        Ok(name) => row(&[("file", &f.file), ("name", name)]),
        Err(why) => row(&[("file", &f.file), ("why", why)]),
    };
    note(CValue::Arr(found.iter().map(named).collect()))?;
    let mut kept = Vec::new();
    for f in found {
        let Ok(name) = &f.name else { continue };
        if let Err(why) = rename(f) {
            let why = format!("it could not be renamed safely: {why}");
            kept.push(row(&[("file", &f.file), ("name", name), ("why", &why)]));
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
        let one = |file: &str| Left { file: file.to_owned(), name: Ok(format!("{file}-interrupted")), held: None };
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
        assert!(
            noted[1].contains(r#""file":"stick","name":"stick-interrupted","why":"it could"#)
                && !noted[1].contains("disk-int"),
            "{noted:?}"
        );
    }

    /// Two files of a folder, and `a` held to become `b`.
    fn folder(name: &str) -> (PathBuf, Held) {
        let base = std::env::temp_dir().join(format!("fid-leftovers-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        std::fs::write(base.join("a"), "a").unwrap();
        let dir = Dir::open_ambient_dir(&base, ambient_authority()).unwrap();
        let id = identity(&dir, "a").unwrap();
        let digest = fid_run::sha256_stream(&b"a"[..]).unwrap();
        (base, Held { dir, from: "a".into(), to: "b".into(), id, digest })
    }

    fn read(base: &Path, name: &str) -> Option<Vec<u8>> {
        std::fs::read(base.join(name)).ok()
    }

    /// The new name replaces nothing, also if the other file came after the look at it.
    #[test]
    fn a_rename_replaces_no_file() {
        let (base, held) = folder("replace");
        std::fs::write(base.join("b"), "b").unwrap();
        assert!(held.rename().is_err());
        assert_eq!((read(&base, "a"), read(&base, "b")), (Some(b"a".to_vec()), Some(b"b".to_vec())));
        std::fs::remove_file(base.join("b")).unwrap();
        held.rename().unwrap();
        assert_eq!((read(&base, "a"), read(&base, "b")), (None, Some(b"a".to_vec())));
        std::fs::remove_dir_all(base).unwrap();
    }

    /// Somebody edits the file or puts another in its place between the look and the rename: it stays as it is.
    #[test]
    fn a_file_that_changes_in_between_stays() {
        for how in ["edited", "replaced"] {
            let (base, held) = folder(how);
            if how == "replaced" {
                std::fs::write(base.join("new"), how).unwrap();
                std::fs::rename(base.join("new"), base.join("a")).unwrap();
            } else {
                std::fs::write(base.join("a"), how).unwrap();
            }
            assert!(held.rename().unwrap_err().to_string().contains("changed"), "{how}");
            assert_eq!((read(&base, "a"), read(&base, "b")), (Some(how.into()), None), "{how}");
            std::fs::remove_dir_all(base).unwrap();
        }
    }

    /// Where the step has two halves, a cut between them leaves both names, and the next resume finishes.
    #[test]
    fn a_rename_cut_in_the_middle_is_finished() {
        let (base, held) = folder("half");
        std::fs::hard_link(base.join("a"), base.join("b")).unwrap();
        held.rename().unwrap();
        assert_eq!((read(&base, "a"), read(&base, "b")), (None, Some(b"a".to_vec())));
        std::fs::remove_dir_all(base).unwrap();
    }

    /// One file under two names, as a disk without upper case and two nested folders have it, is one file. What
    /// cannot be looked at is taken for it if it has the same name but for its case.
    #[test]
    fn a_later_file_is_known_by_its_identity() {
        let (base, held) = folder("later");
        let is = |file: &str, is| Later { file: file.into(), by: "run 2".into(), is }.may_be(held.id, "A.dfq");
        assert!(is("root:x/other.dfq", Ok(Some(held.id))));
        std::fs::write(base.join("c"), "a").unwrap();
        assert!(!is("root:x/A.dfq", Ok(Some(identity(&held.dir, "c").unwrap()))));
        assert!(!is("root:x/A.dfq", Ok(None)));
        assert!(is("root:x/a.dfq", Err(())) && !is("root:x/b.dfq", Err(())));
        std::fs::remove_dir_all(base).unwrap();
    }
}
