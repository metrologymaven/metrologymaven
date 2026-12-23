//! The folders that a user allows without an administrator (decision D-131).
//!
//! **Three settings.** [`super::ROOTS_KEY`] is the administrator's list, in the machine settings.
//! [`OWN_FOLDERS_KEY`] is the user's, in the user's settings, and both lists count together. [`LIMIT_KEY`] is
//! the administrator's again and says which folders a user may allow ([`Limit`]). A machine file that has a
//! list and says nothing about a limit allows no other folder: that is what its administrator was told when
//! they wrote it.
//!
//! **Without a list of their own** a user has the two folders of [`built_in`] below their documents. The first
//! project makes them ([`Roots::make_built_in`]); nothing else does.
//!
//! **What no folder may be** ([`Places::trouble`]) holds for everybody alike, whoever asks: the root of a disk,
//! a folder of the system or of a program, the home folder as a whole and the settings that programs keep in
//! it. It is looked at when a folder is added and again at every read of the settings, because people edit the
//! file by hand too. A folder that is not used does not stop the others; a handle that names it is refused with
//! the reason.
//!
//! **Links.** The list holds the path that the system itself gives after following every link. If the folder is
//! reached through a link later, somebody has put something else in its place, and it is not used. The folders
//! of the program are found anew at each read, so a link of the user's own in their documents leads to them. The
//! administrator's paths hold as they are written ([`limit`](super::limit)).

use super::exact;
use super::limit::place_here;
use super::{
    has_prefix, path_key, policy, KeyPart, Root, RootId, RootKind, RootOrigin, Roots, RootsError, Snapshot,
    HANDLE_PREFIX, LIMIT_KEY, MAX_ROOTS, OWN_FOLDERS_KEY, ROOTS_KEY,
};
use crate::error::{BusError, Detail, PolicyReason, PreconditionReason, ValidationReason};
use fid_canon::CValue;
use fid_registry::query::levenshtein;
use fid_registry::{CommandDef, DefError};
use fid_store::settings::{
    resolve as resolve_settings, Scope, SettingWarning, SettingsRegistry, Source, Sources, WarningReason,
};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

/// Allows a folder.
pub const ADD_FOLDER: &str = "settings.add_folder@1";
/// Shows every folder, who allowed it and whether it is used.
pub const LIST_FOLDERS: &str = "settings.list_folders@1";
/// Takes a folder of the user's off the list.
pub const REMOVE_FOLDER: &str = "settings.remove_folder@1";

/// The folder below the user's documents that holds [`built_in`].
pub const HOME_NAME: &str = "Metrology Maven";
/// What a user without a list of their own has: the ID and name of the folder, and its kind.
const BUILT_IN: [(&str, RootKind); 2] = [("projects", RootKind::Export), ("incoming", RootKind::Import)];
const ANY: &str = "any";

/// Which folders the administrator lets a user allow.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Limit {
    /// Every folder that no technical rule excludes.
    Open,
    /// Folders in one of these; an empty list allows none.
    Within(Vec<Bound>),
    /// None, because there is a list of the administrator's and no word about others.
    ByList,
}

/// One folder of the administrator's limit.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Bound {
    /// As the administrator wrote it.
    written: PathBuf,
    /// The place that it stands for, or why it stands for none and allows nothing.
    place: Result<PathBuf, String>,
}

/// Why the user's list is not used.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Broken {
    why: String,
    /// The whole settings file cannot be read, and not only the list in it.
    whole_file: bool,
}

/// What the host knows about this computer and this user. No command and no setting supplies any of it.
#[derive(Debug, Clone, Default)]
pub struct Places {
    /// The home folder.
    pub home: Option<PathBuf>,
    /// The documents folder; without one, the home folder takes its place.
    pub documents: Option<PathBuf>,
    /// The folder of the user's settings of this program.
    pub settings: Option<PathBuf>,
    /// The folder of the program itself.
    pub program: Option<PathBuf>,
    /// The file of the machine settings, to name it.
    pub machine_file: Option<PathBuf>,
}

/// The names of `path` below its root, as the system compares them for its own folders, and `None` for a path
/// that is not absolute and local.
fn names(path: &Path) -> Option<Vec<String>> {
    let key = path_key(path)?;
    let plain = |part: &KeyPart| match part {
        KeyPart::Head(_) => None,
        KeyPart::Name(name) => Some(name.to_string_lossy().into_owned()),
    };
    Some(key.iter().filter_map(plain).collect())
}

/// Whether a folder with these `names` below the root of a disk belongs to the system `os` or its programs.
fn of_the_system(os: &str, names: &[String]) -> bool {
    let fold = |name: &String| if matches!(os, "windows" | "macos") { name.to_ascii_lowercase() } else { name.clone() };
    let names: Vec<String> = names.iter().map(fold).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let Some(first) = names.first() else { return true };
    let (system, except): (&[&str], &[&[&str]]) = match os {
        "windows" => (
            &[
                "windows",
                "windows.old",
                "program files",
                "program files (x86)",
                "programdata",
                "recovery",
                "system volume information",
                "$recycle.bin",
            ],
            &[],
        ),
        "macos" => (
            &[
                "applications",
                "bin",
                "cores",
                "dev",
                "etc",
                "library",
                "network",
                "opt",
                "private",
                "sbin",
                "system",
                "usr",
                "var",
            ],
            &[&["private", "tmp"], &["private", "var", "folders"]],
        ),
        _ => (
            &[
                "bin", "boot", "dev", "etc", "lib", "lib32", "lib64", "libx32", "opt", "proc", "root", "run", "sbin",
                "snap", "sys", "usr", "var",
            ],
            &[&["run", "media"], &["var", "tmp"]],
        ),
    };
    system.contains(first) && !except.iter().any(|e| names.len() > e.len() && names.starts_with(e))
}

/// Whether the names below the home folder start with one where the system `os` keeps settings of programs.
fn of_programs(os: &str, below_home: &[String]) -> bool {
    below_home.first().is_some_and(|first| {
        first.starts_with('.')
            || os == "windows" && first.eq_ignore_ascii_case("AppData")
            || os == "macos" && first.eq_ignore_ascii_case("Library")
    })
}

/// The path that the system gives for `path` after following every link, as far as there is something.
pub(super) fn settled(path: &Path) -> io::Result<PathBuf> {
    let mut missing = Vec::new();
    let mut there = path;
    let canon = loop {
        match std::fs::canonicalize(there) {
            Ok(canon) => break canon,
            Err(e) if e.kind() == io::ErrorKind::NotFound && std::fs::symlink_metadata(there).is_err() => {
                let (Some(parent), Some(name)) = (there.parent(), there.file_name()) else { return Err(e) };
                missing.push(name.to_owned());
                there = parent;
            }
            Err(e) => return Err(e),
        }
    };
    Ok(missing.iter().rev().fold(plain(canon), |path, name| path.join(name)))
}

/// Without the `\\?\` that Windows puts before a canonical path, where the path means the same without it.
pub(super) fn plain(path: PathBuf) -> PathBuf {
    if !cfg!(windows) {
        return path;
    }
    let short =
        path.to_str().and_then(|p| p.strip_prefix(r"\\?\")).filter(|p| !p.starts_with("UNC\\") && p.len() < 248);
    short.map(PathBuf::from).unwrap_or(path)
}

pub(super) fn same(a: &Path, b: &Path) -> bool {
    match (path_key(a), path_key(b)) {
        (Some(a), Some(b)) => a.len() == b.len() && has_prefix(&a, &b),
        _ => false,
    }
}

/// Whether `path` is `folder` or in it.
fn within(path: &Path, folder: &Path) -> bool {
    match (path_key(path), path_key(folder)) {
        (Some(path), Some(folder)) => has_prefix(&path, &folder),
        _ => false,
    }
}

impl Places {
    /// Why nobody may allow `path`, a path without links, for `kind`. `None` if they may.
    fn trouble(&self, os: &str, path: &Path, kind: RootKind) -> Option<&'static str> {
        let Some(own) = names(path) else { return Some("it is no folder of this computer") };
        if own.is_empty() {
            return Some("it is a whole disk; allow a folder on it");
        }
        // Compared with the places as the system gives them too.
        let known = |place: &Option<PathBuf>| place.as_ref().map(|p| settled(p).unwrap_or_else(|_| p.clone()));
        let home = known(&self.home).filter(|home| names(home).is_some_and(|names| !names.is_empty()));
        let below_home = home.as_ref().filter(|home| within(path, home) && !same(path, home));
        if home.as_ref().is_some_and(|home| within(home, path)) {
            return Some("it holds the home folder with the settings of all programs; allow a folder in it");
        }
        match below_home.and_then(|home| names(home)) {
            Some(home) if of_programs(os, own.get(home.len()..).unwrap_or_default()) => {
                return Some("programs keep their settings there")
            }
            None if of_the_system(os, &own) => return Some("it belongs to the system or to its programs"),
            _ => {}
        }
        let near = |place: &PathBuf| within(path, place) || within(place, path);
        if known(&self.settings).is_some_and(|place| near(&place)) {
            return Some("the settings of this program are in it");
        }
        if kind == RootKind::Export && known(&self.program).is_some_and(|place| near(&place)) {
            return Some("this program itself is in it");
        }
        None
    }

    fn machine_file(&self) -> String {
        self.machine_file.as_ref().map_or_else(|| "the machine settings".to_owned(), |p| p.display().to_string())
    }

    /// Why the administrator does not let a user allow `path`.
    fn beyond(&self, limit: &Limit, path: &Path) -> Option<String> {
        let mut more = String::new();
        let which = match limit {
            Limit::Open => return None,
            Limit::Within(folders) if folders.iter().any(|f| f.place.as_ref().is_ok_and(|p| within(path, p))) => {
                return None
            }
            Limit::Within(folders) if folders.is_empty() => {
                format!("no folder of a user's own, by the setting {LIMIT_KEY}")
            }
            Limit::Within(folders) => {
                for bound in folders {
                    if let Err(why) = &bound.place {
                        more.push_str(&format!(". {} allows nothing: {why}", bound.written.display()));
                    }
                }
                let folders: Vec<String> = folders.iter().map(|f| f.written.display().to_string()).collect();
                format!("only folders in {}, by the setting {LIMIT_KEY}", folders.join(", "))
            }
            Limit::ByList => format!("only the folders of the setting {ROOTS_KEY}, because {LIMIT_KEY} is not set"),
        };
        Some(format!(
            "the administrator of this computer allows {which} in {}; only an administrator can change that{more}",
            self.machine_file()
        ))
    }

    /// Where the folders of [`BUILT_IN`] are.
    fn built_in_folder(&self) -> Option<PathBuf> {
        Some(self.documents.as_ref().or(self.home.as_ref())?.join(HOME_NAME))
    }
}

/// The folders of a user who has no list of their own. A link on the way to them is the user's own, so it is
/// followed: `Metrology Maven` may lie on a bigger disk.
fn built_in(places: &Places) -> Vec<Root> {
    let Some(folder) = places.built_in_folder() else { return Vec::new() };
    let root = |(id, kind): &(&str, RootKind)| {
        let path = folder.join(id);
        // If it leads nowhere, `Folders::unused` says so.
        let path = settled(&path).unwrap_or(path);
        Some(Root {
            id: RootId::new(id)?,
            kind: *kind,
            path,
            extensions: None,
            origin: RootOrigin::Program,
            added: None,
            fixed: true,
        })
    };
    BUILT_IN.iter().filter_map(root).collect()
}

fn text<'a>(o: &'a BTreeMap<String, CValue>, key: &str) -> Option<&'a str> {
    match o.get(key) {
        Some(CValue::Str(s)) => Some(s),
        _ => None,
    }
}

/// The user's list. The schema of the setting has been checked.
fn own_list(value: &CValue) -> Result<Vec<Root>, String> {
    let CValue::Arr(items) = value else { return Err("it is no list".to_owned()) };
    let mut parsed = Roots::parse_value(&CValue::Arr(
        items
            .iter()
            .map(|item| match item {
                CValue::Obj(o) => {
                    let mut o = o.clone();
                    o.remove("added_at");
                    o.remove("added_by");
                    CValue::Obj(o)
                }
                other => other.clone(),
            })
            .collect(),
    ))
    .map_err(|e| e.why)?;
    let mut out = Vec::new();
    for item in items {
        let CValue::Obj(o) = item else { continue };
        let Some(mut root) = text(o, "id").and_then(RootId::new).and_then(|id| parsed.roots.remove(&id)) else {
            continue;
        };
        root.origin = RootOrigin::User;
        root.fixed = true;
        root.added = text(o, "added_at").zip(text(o, "added_by")).map(|(at, by)| (at.to_owned(), by.to_owned()));
        out.push(root);
    }
    Ok(out)
}

fn to_value(roots: &[Root]) -> CValue {
    let item = |r: &Root| {
        let mut o = BTreeMap::from([
            ("id".to_owned(), CValue::Str(r.id.to_string())),
            ("kind".to_owned(), CValue::Str(r.kind.as_str().to_owned())),
            ("path".to_owned(), CValue::Str(r.path.display().to_string())),
        ]);
        if let Some(extensions) = &r.extensions {
            let list = extensions.iter().map(|e| CValue::Str(e.as_str().to_owned())).collect();
            o.insert("extensions".to_owned(), CValue::Arr(list));
        }
        if let Some((at, by)) = &r.added {
            o.insert("added_at".to_owned(), CValue::Str(at.clone()));
            o.insert("added_by".to_owned(), CValue::Str(by.clone()));
        }
        CValue::Obj(o)
    };
    CValue::Arr(roots.iter().map(item).collect())
}

/// The folder settings of one read.
#[derive(Debug, Clone)]
pub struct Folders {
    admin: Snapshot,
    limit: Limit,
    own: Vec<Root>,
    broken: Option<Broken>,
    /// What looks wrong in the machine settings and does not keep them from being used.
    notes: Vec<String>,
    places: Places,
}

impl Folders {
    /// Reads the three settings. What is wrong in the machine settings is an error, and no folder is used
    /// (D-101); what is wrong in the user's list only costs the user's folders.
    pub fn read(sources: &Sources<'_>, places: &Places) -> Result<Folders, RootsError> {
        let undeclared = |key: &'static str| RootsError { key, why: "the built-in declaration does not build".into() };
        let registry = SettingsRegistry::build(&super::fs_settings()).map_err(|_| undeclared(ROOTS_KEY))?;
        let keys = [ROOTS_KEY, LIMIT_KEY, OWN_FOLDERS_KEY];
        let (values, warnings) = resolve_settings(&registry, sources, |d| keys.contains(&d.key()));
        let of = |key: &'static str| values.iter().find(|r| r.key == key).ok_or_else(|| undeclared(key));
        let told = |scope: Scope, key: &str| {
            let about = |w: &&SettingWarning| w.scope == scope && w.key.as_deref().is_none_or(|k| k == key);
            // An undeclared key is no fault of the ones here: this registry holds only these three.
            warnings.iter().filter(about).find(|w| w.key.is_some() || w.reason == WarningReason::Unreadable)
        };
        for key in [ROOTS_KEY, LIMIT_KEY] {
            if let Some(w) = told(Scope::Machine, key) {
                return Err(RootsError { key, why: w.to_string() });
            }
        }
        let list = of(ROOTS_KEY)?;
        let mut admin = Roots::parse_value(&list.value)?;
        let limit = limit(&of(LIMIT_KEY)?.value, list.source != Source::Default)?;
        if limit != Limit::Open {
            // The list is the administrator's limit too, so nobody else moves a folder of it.
            keep_in_place(&mut admin);
        }
        let file = sources.user.path().display();
        let broken_list = |why: &str| {
            let why = format!("The setting {OWN_FOLDERS_KEY} in {file} is not used: {why}");
            Some(Broken { why, whole_file: false })
        };
        let (own, broken) = match (told(Scope::User, OWN_FOLDERS_KEY), &of(OWN_FOLDERS_KEY)?.value) {
            (Some(w), _) if w.reason == WarningReason::Unreadable => {
                let why = format!("{file} is damaged and is not used: it is no settings file as fid reads it");
                (Vec::new(), Some(Broken { why, whole_file: true }))
            }
            (Some(_), _) => (Vec::new(), broken_list("it is no list of folders")),
            (None, CValue::Null) => (built_in(places), None),
            (None, value) => match own_list(value) {
                Ok(mut own) => {
                    // The first change of the list writes the program's folders down, which nobody added.
                    let of_program = built_in(places);
                    for root in own.iter_mut().filter(|r| r.added.is_none()) {
                        // Written down while the disk that a link leads to was away, it has the path of the link.
                        let by_name = places.built_in_folder().map(|folder| folder.join(root.id.as_str()));
                        let same_place = |b: &&Root| b.path == root.path || by_name.as_ref() == Some(&root.path);
                        let mut same = of_program.iter().filter(|b| b.id == root.id && b.kind == root.kind);
                        if let Some(own) = same.find(same_place) {
                            (root.origin, root.path) = (RootOrigin::Program, own.path.clone());
                        }
                    }
                    (own, None)
                }
                Err(why) => (Vec::new(), broken_list(&why)),
            },
        };
        let mut notes = unknown_keys(&warnings, &places.machine_file());
        notes.extend(idle_limits(&limit, &places.machine_file()));
        Ok(Folders { admin, limit, own, broken, notes, places: places.clone() })
    }

    /// Whether the user's list is damaged, so that [`Folders::add`] starts a new one, and with it the whole
    /// settings file.
    pub fn damage(&self) -> Option<bool> {
        self.broken.as_ref().map(|b| b.whole_file)
    }

    /// Why `root`, one of the user's, is not used.
    fn unused(&self, root: &Root) -> Option<String> {
        if self.admin.roots.contains_key(&root.id) {
            return Some("a folder of the administrator has the same ID".to_owned());
        }
        match settled(&root.path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let folder = root.path.display();
                return Some(format!(
                    "the way to {folder} is a link to a place that is not there. Is its drive connected?"
                ));
            }
            Err(e) => return Some(format!("{} cannot be looked at: {e}", root.path.display())),
            Ok(path) if !same(&path, &root.path) => {
                return Some(format!("a link leads from there to {}; remove it and add that folder", path.display()))
            }
            Ok(_) => {}
        }
        let trouble = self.places.trouble(std::env::consts::OS, &root.path, root.kind);
        trouble.map(str::to_owned).or_else(|| self.places.beyond(&self.limit, &root.path))
    }

    /// The approved roots: the administrator's, and the user's that are used.
    pub fn roots(&self) -> Roots {
        let mut all = self.admin.clone();
        all.broken = self.broken.as_ref().map(|b| format!("{}. {START_ANEW}", b.why));
        all.notes.clone_from(&self.notes);
        for root in &self.own {
            let of_program = root.origin == RootOrigin::Program;
            match self.unused(root) {
                None => drop(all.roots.insert(root.id.clone(), root.clone())),
                // Nobody has asked for these, and they are not missed beside the administrator's.
                Some(_) if of_program && self.limit != Limit::Open => {}
                Some(_) if of_program && self.admin.roots.contains_key(&root.id) => {}
                Some(why) => drop(all.unused.insert(root.id.clone(), (root.clone(), why))),
            }
        }
        all.closed = match &self.limit {
            Limit::Open => None,
            Limit::Within(folders) if folders.iter().any(|f| f.place.is_ok()) => None,
            limit => self.places.beyond(limit, Path::new("")),
        };
        Roots::of(all)
    }

    /// Allows the folder of `new`: the list with it, and what was added. The folder is made if it is not there,
    /// unless this is a `dry_run`. A damaged list starts anew, as that of a user who has none; the caller keeps
    /// the file ([`Folders::damage`]).
    pub fn add(&self, new: &NewFolder<'_>, dry_run: bool) -> Result<(CValue, Root, bool), BusError> {
        let mut list = if self.broken.is_some() { built_in(&self.places) } else { self.own.clone() };
        let bad = |why: &str| BusError::Validation(ValidationReason::Schema, Detail::new(why));
        let asked = Path::new(new.path);
        if new.path.contains('\0') || !asked.is_absolute() {
            return Err(bad("path is the whole path of a folder, from the root of the disk on"));
        }
        let look = |e: &io::Error| {
            BusError::Precondition(
                PreconditionReason::False,
                Detail::new(&format!("{} cannot be looked at: {e}", asked.display())),
            )
        };
        let path = settled(asked).map_err(|e| look(&e))?;
        let refused =
            |why: &str| Err(policy(PolicyReason::BadRoot, &format!("{} cannot be allowed: {why}", path.display())));
        if path.to_str().is_none() || path.components().any(|c| c == std::path::Component::ParentDir) {
            return Err(bad("path is no text that a setting can hold"));
        }
        if let Some(why) = self.places.trouble(std::env::consts::OS, &path, new.kind) {
            return refused(why);
        }
        if let Some(why) = self.places.beyond(&self.limit, &path) {
            return refused(&why);
        }
        let all = || self.admin.roots.values().chain(&list);
        if let Some(there) = all().find(|r| r.kind == new.kind && same(&r.path, &path)) {
            let why = format!("{} is allowed already, as root:{}/", path.display(), there.id);
            return Err(BusError::Precondition(PreconditionReason::False, Detail::new(&why)));
        }
        let taken = |id: &RootId| all().any(|r| r.id == *id);
        let id = match new.id {
            Some(id) => RootId::new(id).ok_or_else(|| bad("id is made of a-z, 0-9, - and _"))?,
            None => free_id(&path, &taken).ok_or_else(|| bad("give the folder an id"))?,
        };
        if taken(&id) {
            return Err(bad(&format!("another folder has the ID {id}; give this one another with id")));
        }
        if list.len() >= MAX_ROOTS {
            return Err(bad("the list is full"));
        }
        let missing = match std::fs::metadata(&path) {
            Ok(there) if there.is_dir() => false,
            Ok(_) => return refused("it is a file"),
            Err(e) if e.kind() == io::ErrorKind::NotFound => true,
            Err(e) => return Err(look(&e)),
        };
        if missing && !dry_run {
            // Not by its name: a link may have taken the place of a folder on the way since it was looked at.
            make(&path, "")?;
        }
        let added = Some((new.at.to_owned(), new.by.to_owned()));
        let root = Root { id, kind: new.kind, path, extensions: None, origin: RootOrigin::User, added, fixed: true };
        list.push(root.clone());
        Ok((to_value(&list), root, missing))
    }

    /// Takes the folder `id` of the user's off the list. Nothing on the disk changes.
    pub fn remove(&self, id: &str) -> Result<(CValue, Root), BusError> {
        if let Some(broken) = &self.broken {
            return Err(damaged(&format!("{}. {START_ANEW}", broken.why)));
        }
        let mut list = self.own.clone();
        let Some(at) = list.iter().position(|r| r.id.as_str() == id) else {
            let why = if self.admin.roots.keys().any(|r| r.as_str() == id) {
                format!(
                    "the administrator allows that folder, in {}; only they can take it back",
                    self.places.machine_file()
                )
            } else {
                "you have allowed no folder with this ID; `fid settings list-folders` shows them".to_owned()
            };
            return Err(BusError::Precondition(PreconditionReason::False, Detail::new(&why)));
        };
        let gone = list.remove(at);
        Ok((to_value(&list), gone))
    }
}

/// Makes the folder at `path`, which has no link in it, with those above it.
fn make(path: &Path, what: &str) -> Result<(), BusError> {
    let refused = |why: &str| {
        let why = format!("{what}{} cannot be made: {why}", path.display());
        BusError::Precondition(PreconditionReason::False, Detail::new(&why))
    };
    match exact::open(path, true) {
        Ok(_) => Ok(()),
        Err(exact::Astray::Link) => Err(refused("something on the way to it is a link, or no folder")),
        Err(exact::Astray::Io(e)) => Err(refused(&e.to_string())),
    }
}

/// What helps with a damaged list.
const START_ANEW: &str = "Correct it, or allow a folder with `fid settings add-folder`: that starts a new list and \
keeps the damaged file beside it";

fn damaged(why: &str) -> BusError {
    BusError::Precondition(PreconditionReason::False, Detail::new(why))
}

/// Takes the administrator's paths as they are written. One that stands for no place is not used.
fn keep_in_place(admin: &mut Snapshot) {
    for (id, mut root) in std::mem::take(&mut admin.roots) {
        match place_here(&root.path) {
            Ok(place) => {
                (root.path, root.fixed) = (place, true);
                admin.roots.insert(id, root);
            }
            Err(why) => {
                let why = format!("the setting {ROOTS_KEY} names no lasting place: {why}");
                admin.unused.insert(id, (root, why));
            }
        }
    }
}

/// The folders of the `limit` in which nobody can have a folder now, and why. An administrator who has misspelled one,
/// or whose disk is away, would else see only that there are no folders.
fn idle_limits(limit: &Limit, file: &str) -> Vec<String> {
    let Limit::Within(folders) = limit else { return Vec::new() };
    let idle = folders.iter().filter_map(|bound| {
        let why = match &bound.place {
            Err(why) => why.clone(),
            Ok(place) => match std::fs::metadata(place) {
                Ok(there) if there.is_dir() => return None,
                Ok(_) => "it is no folder".to_owned(),
                Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => {
                    "it is not there".to_owned()
                }
                Err(e) => format!("it cannot be looked at: {e}"),
            },
        };
        Some(format!("{file}: {LIMIT_KEY} names {}, and no folder in it is used: {why}", bound.written.display()))
    });
    idle.collect()
}

/// The keys in the machine settings that no setting has and that were probably meant for the bus, with the setting that
/// was. A limit under a misspelled name limits nothing, and the administrator has to hear of it. The settings of other
/// parts of the program are unknown here too, so a key outside `bus.` counts only if it is a slip away from one of these.
fn unknown_keys(warnings: &[SettingWarning], file: &str) -> Vec<String> {
    let declared = super::fs_settings().into_iter().chain(crate::policy::egress::egress_settings());
    let known: Vec<&str> = declared.map(|d| d.key).collect();
    let near = |key: &str| {
        let far = |k: &&&str| levenshtein(key, k);
        known.iter().min_by_key(far).filter(|k| far(k) * 3 <= k.chars().count())
    };
    let is_slip = |key: &str| known.iter().any(|k| levenshtein(key, k) <= 2);
    let strange = warnings.iter().filter(|w| w.scope == Scope::Machine && w.reason == WarningReason::UnknownKey);
    strange
        .filter_map(|w| match &w.key {
            Some(key) if !known.contains(&key.as_str()) && (key.starts_with("bus.") || is_slip(key)) => {
                let meant = near(key).map_or_else(String::new, |k| format!("; did you mean {k}?"));
                Some(format!("{file}: there is no setting {key}, so it has no effect{meant}"))
            }
            Some(_) => None,
            None => Some(format!(
                "{file}: a name in it cannot be that of a setting, so it has no effect; a name is like bus.folder_limit, of a-z, 0-9 and _ with a dot between its parts"
            )),
        })
        .collect()
}

/// Whether `v` is a value of [`LIMIT_KEY`] that can be used, before an administrator's file with it counts.
pub fn check_limit_value(v: &CValue) -> Result<(), RootsError> {
    limit(v, false).map(|_| ())
}

fn limit(found: &CValue, has_list: bool) -> Result<Limit, RootsError> {
    let bad = |why: &str| Err(RootsError { key: LIMIT_KEY, why: why.to_owned() });
    match found {
        CValue::Null if has_list => Ok(Limit::ByList),
        CValue::Null => Ok(Limit::Open),
        CValue::Str(word) if word == ANY => Ok(Limit::Open),
        CValue::Arr(items) => {
            let mut folders = Vec::new();
            for item in items {
                match item {
                    CValue::Str(p) if !p.contains('\0') && Path::new(p).is_absolute() => {
                        let written = PathBuf::from(p);
                        folders.push(Bound { place: place_here(&written), written });
                    }
                    _ => return bad("each folder is an absolute path"),
                }
            }
            Ok(Limit::Within(folders))
        }
        _ => bad("a list of folders, or the word any"),
    }
}

/// An ID from the name of the folder, that no other folder has.
fn free_id(path: &Path, taken: &dyn Fn(&RootId) -> bool) -> Option<RootId> {
    let name = path.file_name()?.to_string_lossy().to_lowercase();
    let mut id = String::new();
    for c in name.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            id.push(c);
        } else if !id.is_empty() && !id.ends_with('-') {
            id.push('-');
        }
        if id.len() >= 40 {
            break;
        }
    }
    let id = match id.trim_end_matches('-') {
        "" => "folder",
        id => id,
    };
    let numbered = (2..=MAX_ROOTS + 2).map(|n| format!("{id}-{n}"));
    std::iter::once(id.to_owned()).chain(numbered).filter_map(|id| RootId::new(&id)).find(|id| !taken(id))
}

/// What a caller wants to allow.
#[derive(Debug, Clone, Copy)]
pub struct NewFolder<'a> {
    pub path: &'a str,
    pub kind: RootKind,
    /// Without one, the ID comes from the name of the folder.
    pub id: Option<&'a str>,
    /// When, as RFC 3339, and who: the kind and name of the principal.
    pub at: &'a str,
    pub by: &'a str,
}

impl Roots {
    /// Every folder with who allowed it and whether it is used, for [`LIST_FOLDERS`].
    pub fn list(&self) -> Result<CValue, BusError> {
        self.check_usable()?;
        let now = self.now();
        if let Some(why) = &now.broken {
            return Err(damaged(why));
        }
        let used = now.roots.values().map(|r| (r, None));
        let mut all: Vec<_> = used.chain(now.unused.values().map(|(r, why)| (r, Some(why)))).collect();
        all.sort_by(|a, b| (&a.0.id, a.1).cmp(&(&b.0.id, b.1)));
        let rows = all.into_iter().map(|(root, why)| root.row(why.map(String::as_str))).collect();
        let notes = now.notes.iter().map(|note| CValue::Str(note.clone())).collect();
        Ok(CValue::Obj(BTreeMap::from([
            ("folders".to_owned(), CValue::Arr(rows)),
            ("notes".to_owned(), CValue::Arr(notes)),
        ])))
    }

    /// The root that `handle` names.
    fn of_handle(&self, handle: &str) -> Option<&Root> {
        self.get(&RootId::new(handle.strip_prefix(HANDLE_PREFIX)?.split('/').next()?)?)
    }

    /// The path of the folder `handle`, to show it to people.
    pub fn path_of(&self, handle: &str) -> Option<PathBuf> {
        let rest = handle.strip_prefix(HANDLE_PREFIX)?.split_once('/')?.1;
        Some(rest.split('/').fold(self.of_handle(handle)?.path.clone(), |path, name| path.join(name)))
    }

    /// Whether `handle` names a folder that the first project makes ([`Root::is_not_made_yet`]).
    pub fn is_not_made_yet(&self, handle: &str) -> bool {
        self.of_handle(handle).is_some_and(Root::is_not_made_yet)
    }

    /// Makes the folders that a user has from the start, if `handle` names one of them.
    pub fn make_built_in(&self, handle: &str) -> Result<(), BusError> {
        let of_program = |r: &&Root| r.origin == RootOrigin::Program;
        if !self.of_handle(handle).as_ref().is_some_and(of_program) {
            return Ok(());
        }
        for root in self.iter().filter(of_program) {
            make(&root.path, "the folder ")?;
        }
        Ok(())
    }
}

impl Root {
    /// Whether this is a folder of the program's own that no project has made so far.
    pub fn is_not_made_yet(&self) -> bool {
        self.origin == RootOrigin::Program && std::fs::symlink_metadata(&self.path).is_err()
    }

    /// The row of [`LIST_FOLDERS`]; `why` it is not used.
    pub fn row(&self, why: Option<&str>) -> CValue {
        let text = |s: &str| CValue::Str(s.to_owned());
        let mut row = BTreeMap::from([
            ("allowed_by".to_owned(), text(self.origin.as_str())),
            ("exists".to_owned(), CValue::Bool(self.path.is_dir())),
            ("handle".to_owned(), text(&format!("root:{}/", self.id))),
            ("id".to_owned(), text(self.id.as_str())),
            ("kind".to_owned(), text(self.kind.as_str())),
            ("path".to_owned(), text(&self.path.display().to_string())),
            ("used".to_owned(), CValue::Bool(why.is_none())),
        ]);
        if let Some(why) = why {
            row.insert("why_not".to_owned(), text(why));
        }
        if let Some((at, by)) = &self.added {
            row.insert("added_at".to_owned(), text(at));
            row.insert("added_by".to_owned(), text(by));
        }
        CValue::Obj(row)
    }
}

const ROW: &str = r#"{"type":"object","additionalProperties":false,
"required":["id","handle","kind","path","allowed_by","exists","used"],"properties":{
"id":{"type":"string"},
"handle":{"type":"string","description":"How commands name the folder; the path of a file in it follows."},
"kind":{"type":"string","enum":["import","export"]},
"path":{"type":"string"},
"allowed_by":{"type":"string","enum":["administrator","user","program"],"description":"program: one of the two folders that a user without a list of their own has."},
"exists":{"type":"boolean"},
"used":{"type":"boolean"},
"why_not":{"type":"string","description":"Why the folder is not used."},
"added_at":{"type":"string"},
"added_by":{"type":"string"},
"made":{"type":"boolean","description":"The folder was not there and has been made."},
"damaged_settings":{"type":"string","description":"The user's settings file was damaged. It is kept as this file, and the list of folders has started anew."}}}"#;

/// The three commands of the folders.
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    let folder = r#""id":{"type":"string","minLength":1,"maxLength":64,"description":"#;
    let add = format!(
        r#"{{"type":"object","additionalProperties":false,"required":["path","kind"],
"examples":[{{"path":"/home/ada/measurements","kind":"import"}}],"properties":{{
"path":{{"type":"string","minLength":1,"maxLength":4096,"description":"The whole path of the folder. It is made if it is not there."}},
"kind":{{"type":"string","enum":["import","export"],"description":"import: files are read from it. export: projects and files are written into it, and nothing there is replaced."}},
{folder}"The name of the folder in commands, as in root:<id>/file.csv. Without it, made from the name of the folder."}}}}}}"#
    );
    let remove = format!(
        r#"{{"type":"object","additionalProperties":false,"required":["id"],"examples":[{{"id":"measurements"}}],"properties":{{{folder}"The ID of the folder."}}}}}}"#
    );
    let rows = format!(
        r#"{{"type":"object","additionalProperties":false,"required":["folders","notes"],"properties":{{
"folders":{{"type":"array","items":{ROW}}},
"notes":{{"type":"array","items":{{"type":"string"}},"description":"What looks wrong in the settings of the administrator and does not keep them from being used."}}}}}}"#
    );
    let spec = |id: &str, title: &str, description: &str, params: &str, result: &str, write: bool| {
        let (class, effects) = if write { ("W2", format!(r#"["{id}@1"]"#)) } else { ("R0", "[]".to_owned()) };
        let undo = "not_undoable";
        format!(
            r#"{{"id":"{id}","major":1,"title":"{title}","description":"{description}","params_schema":{params},
"result_schema":{result},"side_effect":"{class}","mcp_projection":"exposed","determinism":"D0","idempotency":"none",
"fs_effect":"none","undo":"{undo}","preconditions":[],"effects":{effects},"algorithms":[],
"exposure":["cli","mcp","python","gui"],"lifecycle":{{"state":"active","since":"2026-12-23"}},"web":"unavailable",
"web_note":"A browser has no folders of the computer."}}"#
        )
    };
    let all = [
        spec(
            "settings.add_folder",
            "Allow a folder",
            "Allows a folder of this computer, so that commands read files from it (import) or write files into it (export). It is written to the settings of the user, with who added it and when. An administrator of the computer can limit which folders may be added. If the user's settings file is damaged, it is kept beside the new one, and the list starts anew.",
            &add,
            ROW,
            true,
        ),
        spec(
            "settings.list_folders",
            "List the allowed folders",
            "Lists the folders that commands may use, how commands name them, who allowed them and why one is not used, and what looks wrong in the settings of the administrator.",
            r#"{"type":"object","additionalProperties":false,"examples":[{}],"properties":{}}"#,
            &rows,
            false,
        ),
        spec(
            "settings.remove_folder",
            "Remove an allowed folder",
            "Takes a folder off the user's list, so that no command uses it any more. Nothing on the disk is deleted.",
            &remove,
            ROW,
            true,
        ),
    ];
    all.iter()
        .map(|json| {
            let value = fid_canon::parse(json.as_bytes());
            CommandDef::from_value(
                value.map_err(|_| DefError::BadType { field: "definition".into(), expected: "JSON" })?,
            )
        })
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::super::open_root;
    use super::*;
    use crate::principal::PrincipalKind;
    use fid_store::settings::FileStore;
    use std::fmt;
    use std::sync::{Arc, Mutex};

    fn list(path: &str) -> Vec<String> {
        path.split('/').filter(|s| !s.is_empty()).map(str::to_owned).collect()
    }

    #[test]
    fn folders_of_the_system_and_of_programs() {
        for (os, path, system) in [
            ("linux", "/", true),
            ("linux", "/etc/fiducial", true),
            ("linux", "/usr/share/x", true),
            ("linux", "/var/lib", true),
            ("linux", "/run/media", true),
            ("linux", "/run/media/ada/stick", false),
            ("linux", "/srv/metrology", false),
            ("linux", "/mnt/data", false),
            ("linux", "/Usr", false),
            ("macos", "/library/x", true),
            ("macos", "/private/var/folders/a/b", false),
            ("macos", "/Volumes/stick", false),
            ("windows", "Windows/System32", true),
            ("windows", "PROGRAM FILES (x86)/x", true),
            ("windows", "metrology", false),
        ] {
            assert_eq!(of_the_system(os, &list(path)), system, "{os} {path}");
        }
        for (os, below_home, programs) in [
            ("linux", ".config/x", true),
            ("linux", "Documents", false),
            ("linux", "Library/x", false),
            ("macos", "library/x", true),
            ("windows", "appdata/Local", true),
        ] {
            assert_eq!(of_programs(os, &list(below_home)), programs, "{os} {below_home}");
        }
    }

    /// A user with a home, in a folder of its own.
    struct User(PathBuf);

    impl User {
        fn new(name: &str) -> User {
            let base = std::env::temp_dir().join(format!("fid-bus-own-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&base);
            for folder in ["home/Documents", "home/.config/fiducial", "data", "program"] {
                std::fs::create_dir_all(base.join(folder)).unwrap();
            }
            User(settled(&base).unwrap())
        }

        fn at(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }

        fn folders(&self, user: &str, machine: &str) -> Result<Folders, RootsError> {
            let store = |scope, name: &str, values: &str| {
                let file = self.at(name);
                std::fs::write(&file, format!(r#"{{"format":"fid-settings/1","values":{{{values}}}}}"#)).unwrap();
                FileStore::new(scope, file).unwrap()
            };
            let user = store(Scope::User, "home/.config/fiducial/settings.json", user);
            let machine = store(Scope::Machine, "machine.json", machine);
            let places = Places {
                home: Some(self.at("home")),
                documents: Some(self.at("home/Documents")),
                settings: Some(self.at("home/.config/fiducial")),
                program: Some(self.at("program")),
                machine_file: Some(self.at("machine.json")),
            };
            Folders::read(&Sources { project: None, user: &user, machine: &machine }, &places)
        }
    }

    impl Drop for User {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn new(path: &Path, kind: RootKind) -> NewFolder<'_> {
        NewFolder { path: path.to_str().unwrap(), kind, id: None, at: "2026-12-23T10:00:00Z", by: "script ada" }
    }

    fn json(value: &CValue) -> String {
        String::from_utf8(fid_canon::to_canonical_bytes(value).unwrap()).unwrap()
    }

    fn own(list: &CValue) -> String {
        format!(r#""bus.own_folders":{}"#, json(list))
    }

    fn ids(roots: &Roots) -> Vec<String> {
        roots.iter().map(|r| r.id().to_string()).collect()
    }

    fn why<T: fmt::Debug>(refused: Result<T, BusError>) -> String {
        refused.unwrap_err().detail().as_untrusted_str().to_owned()
    }

    /// The path is looked at and then opened. What takes the place of the folder, or of one above it, in between
    /// is not opened.
    #[cfg(unix)]
    #[test]
    fn a_link_that_takes_the_place_in_between_is_not_opened() {
        use super::super::test_hooks;
        let ada = User::new("swap");
        let folder = ada.at("data/a/b");
        let (list, ..) = ada.folders("", "").unwrap().add(&new(&folder, RootKind::Export), false).unwrap();
        let roots = ada.folders(&own(&list), "").unwrap().roots();
        let root = roots.get(&RootId::new("b").unwrap()).unwrap().clone();
        root.open().unwrap().write("before", "x").unwrap();
        assert!(folder.join("before").is_file());
        for swapped in ["data/a/b", "data/a"] {
            let (place, aside) = (ada.at(swapped), ada.at("data/aside"));
            let outside = ada.at("outside");
            std::fs::create_dir_all(outside.join("b")).unwrap();
            let (from, to, target) = (place.clone(), aside.clone(), outside.clone());
            test_hooks::set(Some(Box::new(move |point| {
                if point == "root:checked" {
                    std::fs::rename(&from, &to).unwrap();
                    std::os::unix::fs::symlink(&target, &from).unwrap();
                }
            })));
            let opened = root.open();
            test_hooks::set(None);
            assert!(why(opened).contains("a link has taken the place"), "{swapped}");
            std::fs::remove_file(&place).unwrap();
            std::fs::rename(&aside, &place).unwrap();
        }
        // Once it is open, it stays what it was.
        let held = root.open().unwrap();
        std::fs::rename(&folder, ada.at("data/aside")).unwrap();
        std::os::unix::fs::symlink(ada.at("outside"), &folder).unwrap();
        held.write("after", "x").unwrap();
        assert!(ada.at("data/aside/after").is_file() && !ada.at("outside/after").exists());
    }

    #[test]
    fn a_folder_is_added_used_and_removed() {
        let ada = User::new("add");
        let none = ada.folders("", "").unwrap();
        assert_eq!(ids(&none.roots()), ["incoming", "projects"]);
        assert!(none.roots().is_not_made_yet("root:projects/housing"));
        assert!(!ada.at("home/Documents/Metrology Maven").exists());

        // A dry run makes nothing.
        let folder = ada.at("data/Übung 3");
        assert!(none.add(&new(&folder, RootKind::Import), true).unwrap().2);
        assert!(!folder.exists());
        let (list, added, made) = none.add(&new(&folder, RootKind::Import), false).unwrap();
        assert!(made && folder.is_dir());
        assert_eq!(added.id().as_str(), "bung-3");
        let with = ada.folders(&own(&list), "").unwrap();
        assert_eq!(ids(&with.roots()), ["bung-3", "incoming", "projects"]);
        let rows = json(&with.roots().list().unwrap());
        assert!(
            rows.contains(r#""added_at":"2026-12-23T10:00:00Z","added_by":"script ada","allowed_by":"user""#),
            "{rows}"
        );

        assert!(why(with.add(&new(&folder, RootKind::Import), false)).contains("allowed already, as root:bung-3/"));
        let (_, second, made) = with.add(&new(&folder, RootKind::Export), false).unwrap();
        assert_eq!((second.id().as_str(), made), ("bung-3-2", false));
        let data = ada.at("data");
        let given = NewFolder { id: Some("projects"), ..new(&data, RootKind::Export) };
        assert!(why(with.add(&given, false)).contains("another folder has the ID projects"));

        let (list, gone) = with.remove("bung-3").unwrap();
        assert!(gone.path() == folder && folder.is_dir());
        assert_eq!(ids(&ada.folders(&own(&list), "").unwrap().roots()), ["incoming", "projects"]);
        assert!(why(with.remove("nothing")).contains("list-folders"));
        // Whoever removes all of them has none, and not those of the program again.
        assert!(ada.folders(r#""bus.own_folders":[]"#, "").unwrap().roots().is_empty());
    }

    /// The technical limits hold for a folder that is added and for one that somebody writes into the file.
    #[test]
    fn a_folder_that_nobody_may_allow_is_not_used() {
        let ada = User::new("limits");
        let none = ada.folders("", "").unwrap();
        std::fs::write(ada.at("data/file"), "").unwrap();
        let mut bad = vec![
            (PathBuf::from("/"), "whole disk"),
            (ada.at("home"), "home folder"),
            (ada.0.clone(), "home folder"),
            (ada.at("home/.ssh"), "programs keep their settings"),
            (ada.at("program/sub"), "this program itself"),
        ];
        if cfg!(target_os = "linux") {
            bad.push((PathBuf::from("/etc/x"), "belongs to the system"));
        }
        for (path, reason) in &bad {
            let told = why(none.add(&new(path, RootKind::Export), false));
            assert!(told.contains(reason), "{path:?}: {told}");
            let by_hand =
                format!(r#""bus.own_folders":[{{"id":"x","kind":"export","path":{:?}}}]"#, path.to_str().unwrap());
            let roots = ada.folders(&by_hand, "").unwrap().roots();
            assert!(roots.is_empty(), "{path:?}");
            let rows = json(&roots.list().unwrap());
            assert!(rows.contains(r#""used":false"#) && rows.contains(reason), "{rows}");
        }
        assert!(!ada.at("home/.ssh").exists() && !ada.at("program/sub").exists());
        assert!(why(none.add(&new(&ada.at("data/file"), RootKind::Import), false)).contains("it is a file"));
        assert!(why(none.add(&new(Path::new("data"), RootKind::Import), false)).contains("whole path"));
        // A list that is none costs only these folders.
        assert!(ada.folders(r#""bus.own_folders":[{"id":"x"}]"#, "").unwrap().roots().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_followed_once_and_never_later() {
        use crate::policy::fs::{open_root, RootId};
        let ada = User::new("links");
        let link = ada.at("home/etc");
        std::os::unix::fs::symlink(ada.at("home/.config"), &link).unwrap();
        let none = ada.folders("", "").unwrap();
        assert!(why(none.add(&new(&link.join("x"), RootKind::Export), false)).contains("programs keep their settings"));
        let good = ada.at("home/good");
        std::os::unix::fs::symlink(ada.at("data"), &good).unwrap();
        let (list, added, _) = none.add(&new(&good, RootKind::Import), false).unwrap();
        assert_eq!(added.path(), ada.at("data"));

        // Something else takes the place of the folder while the program runs, and after a new start.
        let used = ada.folders(&own(&list), "").unwrap().roots();
        std::fs::remove_dir(ada.at("data")).unwrap();
        std::os::unix::fs::symlink(ada.at("home/.config"), ada.at("data")).unwrap();
        let root = used.get(&RootId::new("data").unwrap()).unwrap();
        assert!(why(open_root(root)).contains("a link has taken the place"));
        let rows = json(&ada.folders(&own(&list), "").unwrap().roots().list().unwrap());
        assert!(rows.contains("a link leads from there"), "{rows}");
    }

    /// The path of a folder may itself lead over a link, of the system (`/tmp` and `/var` of macOS) or of the person: a
    /// home folder on another disk, a linked folder with measurements. It is resolved when the folder is allowed or the
    /// program starts, and what the link leads to later changes nothing.
    #[cfg(unix)]
    #[test]
    fn a_folder_behind_a_link_works() {
        use std::os::unix::fs::symlink;
        let ada = User::new("behind");
        let (disk, other) = (ada.at("disk"), ada.at("other"));
        for folder in [disk.join("home/Measurements"), disk.join("work"), other.join("home"), other.join("work")] {
            std::fs::create_dir_all(folder).unwrap();
        }
        let link = ada.at("linked");
        symlink(&disk, &link).unwrap();
        // The home folder is behind the link, and with it the folders of the program.
        let user = FileStore::new(Scope::User, ada.at("user.json")).unwrap();
        let machine = FileStore::new(Scope::Machine, ada.at("machine.json")).unwrap();
        let read = |machine_text: &str, user_text: &str| {
            let file = |values: &str| format!(r#"{{"format":"fid-settings/1","values":{{{values}}}}}"#);
            std::fs::write(ada.at("user.json"), file(user_text)).unwrap();
            std::fs::write(ada.at("machine.json"), file(machine_text)).unwrap();
            let places = Places { home: Some(link.join("home")), ..Places::default() };
            Folders::read(&Sources { project: None, user: &user, machine: &machine }, &places).unwrap()
        };
        let written = |roots: &Roots, id: &str| {
            let root = roots.get(&RootId::new(id).unwrap()).unwrap();
            root.open().unwrap().write(format!("{id}.txt"), id).unwrap();
            let handle = format!("root:{id}/{id}.txt");
            assert!(roots.path_of(&handle).unwrap().is_file(), "{handle}");
        };
        let first = read("", "").roots();
        first.make_built_in("root:projects/p").unwrap();
        written(&first, "projects");
        assert!(disk.join("home").join(HOME_NAME).join("projects/projects.txt").is_file());
        // One of the user's, and one of the administrator's.
        let (list, added, _) =
            read("", "").add(&new(&link.join("home/Measurements"), RootKind::Export), false).unwrap();
        let id = added.id().to_string();
        let admin = format!(
            r#""bus.folder_limit":"any","bus.fs_roots":[{{"id":"work","kind":"export","path":{:?}}}]"#,
            link.join("work").to_str().unwrap()
        );
        let all = read(&admin, &own(&list)).roots();
        written(&all, &id);
        written(&all, "work");
        assert!(disk.join("home/Measurements").join(format!("{id}.txt")).is_file());
        assert!(disk.join("work/work.txt").is_file());

        // The link leads to another disk now. Those of the user and of the program stay where they were.
        std::fs::remove_file(&link).unwrap();
        symlink(&other, &link).unwrap();
        for id in [id.as_str(), "projects"] {
            all.get(&RootId::new(id).unwrap()).unwrap().open().unwrap().write("later", "x").unwrap();
        }
        assert!(disk.join("home/Measurements/later").is_file());
        assert!(disk.join("home").join(HOME_NAME).join("projects/later").is_file());
        assert_eq!(std::fs::read_dir(other.join("home")).unwrap().count(), 0);
    }

    /// Point 3 of D-131: what the administrator has written holds for everybody.
    #[test]
    fn the_administrator_can_limit_the_folders() {
        let ada = User::new("admin");
        let data = ada.at("data");
        std::fs::create_dir_all(data.join("in")).unwrap();
        let entry =
            |id: &str, path: &Path| format!(r#"{{"id":"{id}","kind":"export","path":{:?}}}"#, path.to_str().unwrap());
        let list = format!(r#""bus.fs_roots":[{}]"#, entry("work", &data));
        let mine = format!(r#""bus.own_folders":[{},{}]"#, entry("a", &data.join("in")), entry("b", &ada.at("home/b")));
        let within = format!(r#""bus.folder_limit":[{:?}]"#, data.to_str().unwrap());
        for (machine, used, addable, told) in [
            (list.clone(), vec!["work"], false, "bus.folder_limit is not set"),
            (format!(r#"{list},"bus.folder_limit":"any""#), vec!["a", "b", "work"], true, ""),
            (format!("{list},{within}"), vec!["a", "work"], false, "only folders in"),
            (within.clone(), vec!["a"], false, "only folders in"),
            (r#""bus.folder_limit":[]"#.to_owned(), vec![], false, "no folder of a user's own"),
            (r#""bus.folder_limit":null"#.to_owned(), vec!["a", "b"], true, ""),
        ] {
            let folders = ada.folders(&mine, &machine).unwrap();
            assert_eq!(ids(&folders.roots()), used, "{machine}");
            match folders.add(&new(&ada.at("home/c"), RootKind::Export), true) {
                Ok(_) => assert!(addable, "{machine}"),
                Err(e) => {
                    let e = e.detail().as_untrusted_str();
                    let file = ada.at("machine.json");
                    assert!(!addable && e.contains(told) && e.contains(file.to_str().unwrap()), "{e}");
                    assert!(e.contains("only an administrator can change that"), "{e}");
                }
            }
            // In the limit a folder can be added, whatever else there is.
            if machine.contains(&within) {
                folders.add(&new(&data.join("new"), RootKind::Import), true).unwrap();
            }
        }
        // The ID of the administrator's wins, and theirs cannot be removed.
        let same = format!(r#""bus.own_folders":[{}]"#, entry("work", &ada.at("home/b")));
        let folders = ada.folders(&same, &format!(r#"{list},"bus.folder_limit":"any""#)).unwrap();
        assert_eq!(folders.roots().iter().next().unwrap().path(), data);
        let folders = ada.folders("", &list).unwrap();
        assert!(why(folders.remove("work")).contains("the administrator allows that folder"));
        // A machine setting that is wrong costs everything.
        for bad in [r#""bus.folder_limit":["data"]"#, r#""bus.folder_limit":"all""#, r#""bus.fs_roots":7"#] {
            assert!(ada.folders(&mine, bad).is_err(), "{bad}");
        }
    }

    /// Whoever may rename a folder of the administrator's does not move the limit: a link in its place, or above
    /// it, leads nowhere, and the refusal says why.
    #[cfg(unix)]
    #[test]
    fn nobody_moves_the_limit_with_a_link() {
        use std::os::unix::fs::symlink;
        let ada = User::new("moved");
        let (limit, outside) = (ada.at("team/metrology"), ada.at("outside"));
        for folder in [limit.join("parts"), outside.join("parts"), ada.at("elsewhere/metrology")] {
            std::fs::create_dir_all(folder).unwrap();
        }
        let quoted = |path: &Path| format!("{:?}", path.to_str().unwrap());
        let within = format!(r#""bus.folder_limit":[{}]"#, quoted(&limit));
        let list = format!(r#""bus.fs_roots":[{{"id":"team","kind":"export","path":{}}}]"#, quoted(&limit));
        let both = format!("{within},{list}");
        let add = |path: &Path| ada.folders("", &both).unwrap().add(&new(path, RootKind::Export), true);
        add(&limit.join("parts")).unwrap();
        assert!(why(add(&outside)).ends_with("only an administrator can change that"));
        assert_eq!(ids(&ada.folders("", &both).unwrap().roots()), ["team"]);
        let before = ada.folders("", &both).unwrap().roots();

        let refused = |link: &Path, told: &str| {
            let told = format!("{} is a link that ", ada.at(told).display());
            for path in [outside.clone(), limit.join("parts"), ada.at("elsewhere/metrology"), link.to_path_buf()] {
                let e = why(add(&path));
                assert!(e.contains(&told) && e.contains("allows nothing"), "{}: {e}", path.display());
            }
            // Nor does the administrator's own folder move, neither for a new program nor for a running one.
            let roots = ada.folders("", &both).unwrap().roots();
            assert!(roots.is_empty());
            let id = RootId::new("team").unwrap();
            assert!(why(roots.approved(&id, None)).contains(&told));
            assert!(why(open_root(before.get(&id).unwrap())).contains("a link has taken the place"));
            // Nothing can be allowed, so no refusal offers a command for it.
            let only = ada.folders("", &within).unwrap().roots();
            assert!(only.how_to_allow("export").contains(&told));
        };
        std::fs::rename(&limit, ada.at("team/metrology.old")).unwrap();
        symlink(&outside, &limit).unwrap();
        refused(&limit, "team/metrology");
        std::fs::remove_file(&limit).unwrap();
        std::fs::rename(ada.at("team/metrology.old"), &limit).unwrap();
        add(&limit.join("parts")).unwrap();

        std::fs::rename(ada.at("team"), ada.at("team.old")).unwrap();
        symlink("elsewhere", ada.at("team")).unwrap();
        refused(&ada.at("team"), "team");

        // Another folder of the limit goes on. Where users may allow any folder, the list is no limit.
        let two = format!(r#""bus.folder_limit":[{},{}]"#, quoted(&limit), quoted(&ada.at("data")));
        let folders = ada.folders("", &two).unwrap();
        folders.add(&new(&ada.at("data/new"), RootKind::Import), true).unwrap();
        let open = ada.folders("", &format!(r#"{list},"bus.folder_limit":"any""#)).unwrap().roots();
        open_root(open.get(&RootId::new("team").unwrap()).unwrap()).unwrap();
    }

    #[test]
    fn a_misspelled_setting_of_the_administrator_is_told() {
        let ada = User::new("misspelled");
        let notes = |machine: &str| ada.folders("", machine).unwrap().roots().notes().join("; ");
        let limits = notes(r#""bus.folder_limits":["/data"],"desk.colour":"red""#);
        assert!(limits.contains("no setting bus.folder_limits") && limits.ends_with("did you mean bus.folder_limit?"));
        assert!(!limits.contains("desk"));
        for slip in ["buss.folder_limit", "bis.folder_limits"] {
            let told = notes(&format!(r#""{slip}":["/data"]"#));
            assert!(told.contains(slip) && told.ends_with("did you mean bus.folder_limit?"), "{told}");
        }
        assert_eq!(notes(r#""doc.folder_limit_of_parts":["/data"]"#), "");
        let other = notes(r#""bus.weather":"fair""#);
        assert!(other.contains("no setting bus.weather") && !other.contains("did you mean"), "{other}");
        for no_name in ["bus.folder-limit", "folder_limit"] {
            let told = notes(&format!(r#""{no_name}":["/data"]"#));
            assert!(told.contains("a name in it cannot be that of a setting"), "{told}");
        }
        // Every setting of the bus is known.
        assert_eq!(notes(r#""bus.folder_limit":"any","bus.egress_destinations":[]"#), "");
    }

    #[test]
    fn a_limit_that_is_not_there_is_told() {
        let ada = User::new("idle");
        let limit = |path: &Path| format!(r#""bus.folder_limit":[{:?}]"#, path.to_str().unwrap());
        let notes = |machine: &str| json(&ada.folders("", machine).unwrap().roots().list().unwrap());
        let away = notes(&limit(&ada.at("dta")));
        assert!(away.contains("dta, and no folder in it is used: it is not there"), "{away}");
        std::fs::write(ada.at("file"), "").unwrap();
        assert!(notes(&limit(&ada.at("file"))).contains("it is no folder"));
        assert!(notes(&limit(&ada.at("data"))).ends_with(r#""notes":[]}"#));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(ada.at("data"), ada.at("link")).unwrap();
            assert!(notes(&limit(&ada.at("link"))).contains("link is a link that"));
        }
    }

    #[test]
    fn a_damaged_list_is_told_and_starts_anew() {
        let ada = User::new("damaged");
        let twice = r#"{"id":"a","kind":"import","path":"/data/a"}"#;
        for user in [r#""bus.own_folders":"none""#.to_owned(), format!(r#""bus.own_folders":[{twice},{twice}]"#)] {
            let folders = ada.folders(&user, "").unwrap();
            assert_eq!(folders.damage(), Some(false));
            for refused in [why(folders.roots().list()), why(folders.remove("a"))] {
                assert!(refused.contains("bus.own_folders") && refused.contains("settings.json"), "{refused}");
                assert!(refused.contains("fid settings add-folder"), "{refused}");
            }
            let (list, _, _) = folders.add(&new(&ada.at("data"), RootKind::Import), true).unwrap();
            let again = ada.folders(&own(&list), "").unwrap();
            assert_eq!(ids(&again.roots()), ["data", "incoming", "projects"]);
            assert_eq!(again.damage(), None);
        }
        let file = ada.at("home/.config/fiducial/broken.json");
        std::fs::write(&file, "{").unwrap();
        let user = FileStore::new(Scope::User, file).unwrap();
        let machine = FileStore::new(Scope::Machine, ada.at("none.json")).unwrap();
        let sources = Sources { project: None, user: &user, machine: &machine };
        let folders = Folders::read(&sources, &Places::default()).unwrap();
        assert_eq!(folders.damage(), Some(true));
        assert!(why(folders.roots().list()).contains("broken.json is damaged"));
    }

    /// The folders of the program may lie on a bigger disk.
    #[cfg(unix)]
    #[test]
    fn the_first_folder_may_be_a_link() {
        let ada = User::new("bigger");
        let link = ada.at("home/Documents/Metrology Maven");
        std::os::unix::fs::symlink(ada.at("data"), &link).unwrap();
        let roots = ada.folders("", "").unwrap().roots();
        assert_eq!(ids(&roots), ["incoming", "projects"]);
        roots.make_built_in("root:projects/p").unwrap();
        assert!(ada.at("data/projects").is_dir());
        open_root(roots.get(&RootId::new("projects").unwrap()).unwrap()).unwrap();

        std::fs::rename(ada.at("data"), ada.at("away")).unwrap();
        let roots = ada.folders("", "").unwrap().roots();
        assert!(roots.is_empty() && roots.leaves_some_out());
        let refused = why(roots.approved(&RootId::new("projects").unwrap(), Some(PrincipalKind::Script)));
        assert!(refused.contains("a link to a place that is not there"), "{refused}");

        // A list that is written now has them again when the disk is back.
        let (list, _, _) = ada.folders("", "").unwrap().add(&new(&ada.at("other"), RootKind::Import), false).unwrap();
        assert_eq!(ids(&ada.folders(&own(&list), "").unwrap().roots()), ["other"]);
        std::fs::rename(ada.at("away"), ada.at("data")).unwrap();
        assert_eq!(ids(&ada.folders(&own(&list), "").unwrap().roots()), ["incoming", "other", "projects"]);
    }

    #[test]
    fn a_file_in_place_of_a_folder_is_named() {
        let ada = User::new("file");
        let (list, _, _) = ada.folders("", "").unwrap().add(&new(&ada.at("data"), RootKind::Import), false).unwrap();
        let roots = ada.folders(&own(&list), "").unwrap().roots();
        std::fs::remove_dir(ada.at("data")).unwrap();
        std::fs::write(ada.at("data"), "").unwrap();
        assert!(why(open_root(roots.get(&RootId::new("data").unwrap()).unwrap())).contains("is a file and no folder"));
    }

    #[test]
    fn roots_with_a_source_follow_it() {
        let ada = User::new("live");
        let next: Arc<Mutex<Option<Roots>>> = Arc::default();
        let source = Arc::clone(&next);
        let live = Roots::refused("no reason").live(move || source.lock().unwrap().take());
        let (other, held) = (live.clone(), live.refusal());
        assert_eq!(held, Some("no reason"));
        *next.lock().unwrap() = Some(ada.folders("", "").unwrap().roots());
        assert_eq!(ids(&live), ["incoming", "projects"]);
        // A copy sees it too, and what was handed out stays.
        assert_eq!(ids(&other), ["incoming", "projects"]);
        assert_eq!(held, Some("no reason"));
        *next.lock().unwrap() = Some(ada.folders(r#""bus.own_folders":[]"#, "").unwrap().roots());
        assert!(other.is_empty() && live.is_empty());
    }

    #[test]
    fn the_commands_are_well_formed() {
        let ids: Vec<String> = command_defs().unwrap().iter().map(|d| format!("{}@{}", d.id, d.major)).collect();
        assert_eq!(ids, [ADD_FOLDER, LIST_FOLDERS, REMOVE_FOLDER]);
    }
}
