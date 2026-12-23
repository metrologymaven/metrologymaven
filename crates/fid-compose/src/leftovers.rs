//! What a run that was cut off has left behind (decision D-125): files under the names that the part gets again
//! when its batch is resumed.
//!
//! No export replaces a file, so the names have to be free. A file gets another name only if the run itself says
//! that it wrote it: an entry of its own names the file with the digest of its content, the content is still that,
//! and nothing that was journaled after the run says that it wrote this file. Two names can lead to one file, on a
//! disk that makes no difference between `A` and `a` or through two approved folders of which one holds the other.
//! And a folder or a link may have moved since, or a disk may number its files by their names or not at all. So a
//! later entry counts for this file if it wrote the content that the file has, and either the disk says that the two
//! are one file or they have the same name but for its case. When in doubt the file stays, and the batch says why.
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

/// What an entry says of a file that it wrote.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Written {
    pub digest: Digest,
    /// The place of the entry in the journal.
    pub seq: u64,
}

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

/// A file that something journaled later says it wrote.
pub(crate) struct Later {
    file: String,
    /// Who wrote it, for a person.
    by: String,
    written: Written,
    /// What is at that place now, if it can be looked at.
    is: Option<FolderId>,
}

impl Later {
    pub(crate) fn new(roots: &Roots, file: String, written: Written, by: String) -> Later {
        let is = lies(roots, &file).and_then(|(dir, _, name)| identity(&dir, &name).ok());
        Later { file, by, written, is }
    }

    /// Why the file `from` of `dir`, with the identity `id` and the content that `mine` had, is not the run's.
    fn against(&self, dir: &Dir, from: &str, id: FolderId, mine: Written) -> Option<String> {
        if self.written.seq < mine.seq || self.written.digest != mine.digest {
            return None;
        }
        if self.is == Some(id) {
            return Some(format!("{} has written this file since", self.by));
        }
        let name = self.file.rsplit('/').next()?;
        // Where the folder lists both, `A` and `a` are two files.
        let doubt = name == from || (name.to_lowercase() == from.to_lowercase() && !lists(dir, name));
        doubt.then(|| format!("{} has written a file of this name and content since, and this may be it", self.by))
    }
}

/// Whether `dir` lists a file under exactly this name.
fn lists(dir: &Dir, name: &str) -> bool {
    dir.entries().is_ok_and(|all| all.flatten().any(|e| e.file_name().to_str() == Some(name)))
}

/// A file to rename, in the folder that was opened for it.
struct Held {
    dir: Dir,
    from: String,
    to: String,
    digest: Digest,
}

/// Gives `from` the name `to` in one step that fails if there is a file of that name. `false`: this disk or this
/// system has no such step, and nothing has happened.
fn in_one_step(dir: &Dir, from: &str, to: &str) -> std::io::Result<bool> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use rustix::fs::{renameat_with, RenameFlags};
        use rustix::io::Errno;
        match renameat_with(dir, from, dir, to, RenameFlags::NOREPLACE) {
            Ok(()) => Ok(true),
            Err(Errno::INVAL | Errno::NOSYS | Errno::OPNOTSUPP) => Ok(false),
            Err(e) => Err(e.into()),
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (dir, from, to);
        Ok(false)
    }
}

/// Somebody else was at the file while it got its name.
fn changed() -> std::io::Error {
    std::io::Error::other("somebody has just changed it")
}

impl Held {
    /// Whether the file `name` has the content that the run wrote. Not by its identity, which some disks make from
    /// the name.
    fn is_mine(&self, name: &str) -> bool {
        opened(&self.dir, name).ok().and_then(|f| fid_run::sha256_stream(f).ok()) == Some(self.digest)
    }

    /// Takes the old name away where the new one has the same content too.
    fn one_name(&self) -> std::io::Result<()> {
        if self.is_mine(&self.from) && self.is_mine(&self.to) {
            self.dir.remove_file(&self.from)
        } else {
            Err(changed())
        }
    }

    fn rename(&self) -> std::io::Result<()> {
        // A resume that was cut off between the two halves of the step leaves the file with both names.
        if self.is_mine(&self.to) {
            return self.one_name();
        }
        if in_one_step(&self.dir, &self.from, &self.to)? {
            if self.is_mine(&self.to) {
                return Ok(());
            }
            // Somebody has changed it or put another in its place since it was looked at.
            in_one_step(&self.dir, &self.to, &self.from)?;
            return Err(changed());
        }
        self.in_two_halves()
    }

    /// A hard link fails if there is a file of the new name, a plain rename would replace it. A disk that has none
    /// either, such as a FAT stick on some systems, keeps the file as it is.
    fn in_two_halves(&self) -> std::io::Result<()> {
        if !self.is_mine(&self.from) {
            return Err(changed());
        }
        self.dir.hard_link(&self.from, &self.dir, &self.to)?;
        self.one_name()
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

/// What is there of the files that the run `run` has `written`. `later` are the files that others wrote.
pub(crate) fn left(run: &str, written: BTreeMap<String, Written>, roots: &Roots, later: &[Later]) -> Vec<Left> {
    let one = |(file, mine): (String, Written)| {
        let (dir, folder, from) = lies(roots, &file)?;
        dir.symlink_metadata(&from).ok()?;
        let to = aside(&folder.join(&from), run)?.file_name()?.to_str()?.to_owned();
        let looked = opened(&dir, &from).and_then(|f| Ok((FolderId::of(&f)?, fid_run::sha256_stream(f))));
        let name = match looked {
            Err(_) => Err("it is a link or a folder, or nobody may read it".to_owned()),
            Ok((is, content)) => {
                let taken = || {
                    let other = opened(&dir, &to).ok().and_then(|f| fid_run::sha256_stream(f).ok());
                    dir.symlink_metadata(&to).is_ok() && other != Some(mine.digest)
                };
                if content.ok() != Some(mine.digest) {
                    Err("it is not what the interrupted run wrote".to_owned())
                } else if let Some(why) = later.iter().find_map(|l| l.against(&dir, &from, is, mine)) {
                    Err(why)
                } else if to.len() > MAX_NAME {
                    Err("its new name would be too long".to_owned())
                } else if taken() {
                    Err(format!("the name {to} is taken"))
                } else {
                    Ok(to.clone())
                }
            }
        };
        let held = name.is_ok().then_some(Held { dir, from, to, digest: mine.digest });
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
        let digest = fid_run::sha256_stream(&b"a"[..]).unwrap();
        (base, Held { dir, from: "a".into(), to: "b".into(), digest })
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

    /// Where a disk has no such step, the file gets its name in two halves, and still nothing is replaced or lost.
    #[test]
    fn a_rename_in_two_halves_replaces_no_file() {
        let (base, held) = folder("halves");
        std::fs::write(base.join("b"), "b").unwrap();
        assert!(held.in_two_halves().is_err() && held.one_name().is_err());
        assert_eq!((read(&base, "a"), read(&base, "b")), (Some(b"a".to_vec()), Some(b"b".to_vec())));
        std::fs::remove_file(base.join("b")).unwrap();
        std::fs::write(base.join("a"), "edited").unwrap();
        assert!(held.in_two_halves().is_err());
        assert_eq!((read(&base, "a"), read(&base, "b")), (Some(b"edited".to_vec()), None));
        std::fs::write(base.join("a"), "a").unwrap();
        held.in_two_halves().unwrap();
        assert_eq!((read(&base, "a"), read(&base, "b")), (None, Some(b"a".to_vec())));
        std::fs::remove_dir_all(base).unwrap();
    }

    /// One file under two names, as a disk without upper case and two nested folders have it, is one file. So may be
    /// what has the same name and content, if its folder has moved or the disk numbers files by their names.
    #[test]
    fn a_later_file_is_known_by_what_it_is_and_in_doubt_by_its_name() {
        let (base, held) = folder("later");
        std::fs::write(base.join("c"), "a").unwrap();
        let (id, other) = (identity(&held.dir, "a").unwrap(), identity(&held.dir, "c").unwrap());
        let mine = Written { digest: held.digest, seq: 5 };
        let at = |file: &str, is, written| {
            Later { file: file.into(), by: "run 2".into(), written, is }.against(&held.dir, "a", id, mine)
        };
        let since = Written { seq: 6, ..mine };
        assert!(at("root:x/other", Some(id), since).unwrap().contains("this file since"));
        for is in [None, Some(other)] {
            assert!(at("root:x/a", is, since).unwrap().contains("may be it"));
            assert!(at("root:x/A", is, since).unwrap().contains("may be it"));
            assert_eq!(at("root:x/b", is, since), None);
        }
        // Written before, or with another content, which this file does not have.
        assert_eq!(at("root:x/a", Some(id), Written { seq: 4, ..mine }), None);
        let content = fid_run::sha256_stream(&b"b"[..]).unwrap();
        assert_eq!(at("root:x/a", Some(id), Written { digest: content, seq: 6 }), None);
        // Both are there, so they are two. A disk without upper case has the one name only.
        std::fs::write(base.join("A"), "a").unwrap();
        assert_eq!(at("root:x/A", Some(other), since).is_none(), lists(&held.dir, "A"));
        std::fs::remove_dir_all(base).unwrap();
    }
}
