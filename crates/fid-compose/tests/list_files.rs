//! `import.list_files@1` (D-116) on the composed bus.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use common::*;
use fid_bus::policy::fs::Roots;
use fid_bus_api::PortKind;
use fid_canon::CValue as V;
use fid_compose::ProjectRef;
use fid_store::OpenMode;
use fid_surface::{Envelope, Outcome};
use std::cell::RefCell;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

fn s(t: &str) -> V {
    V::Str(t.into())
}
struct Place {
    base: PathBuf,
    roots: Vec<V>,
    /// A session with these roots. Opening one takes seconds.
    open: RefCell<Option<Track>>,
}
impl Place {
    /// An import folder `in`, an export folder `work` beside it, and something outside of both.
    fn new(name: &str) -> Place {
        let base = temp_dir(name);
        for folder in ["in", "work", "outside"] {
            fs::create_dir(base.join(folder)).unwrap();
        }
        fs::write(base.join("outside/secret.stl"), "x").unwrap();
        fs::write(base.join("work/result.stl"), "x").unwrap();
        let mut place = Place { base, roots: Vec::new(), open: RefCell::default() };
        place.root("in", "import", "in", &[]);
        place.root("work", "export", "work", &[]);
        place
    }
    fn root(&mut self, id: &str, kind: &str, folder: &str, extensions: &[&str]) {
        let path = self.base.join(folder);
        let mut root = vec![("id", s(id)), ("kind", s(kind)), ("path", s(path.to_str().unwrap()))];
        if !extensions.is_empty() {
            root.push(("extensions", V::Arr(extensions.iter().map(|e| s(e)).collect())));
        }
        self.roots.push(obj(&root));
        self.open.take();
    }
    fn put(&self, file: &str, text: &str) {
        let path = self.base.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    /// No project is open.
    fn session(&self) -> Track {
        let roots = Roots::from_value(&V::Arr(self.roots.clone())).unwrap();
        tracker(host(plain_host(), PortKind::Cli, roots).into_transport())
    }
    fn ask(&self, params: &[(&str, V)]) -> Envelope {
        let mut open = self.open.borrow_mut();
        let session = open.get_or_insert_with(|| self.session());
        let answer = send(session, "import.list_files@1", obj(params));
        // Whatever the answer is, it holds no path of this computer.
        let text = String::from_utf8(answer.encode().unwrap()).unwrap();
        assert!(!text.contains(self.base.to_str().unwrap()), "{text}");
        answer
    }
    fn list(&self, params: &[(&str, V)]) -> V {
        let answer = self.ask(params);
        assert_eq!(answer.outcome, Outcome::Computed, "{answer:?}");
        answer.result.unwrap()
    }
    fn refused(&self, params: &[(&str, V)]) -> String {
        let answer = self.ask(params);
        assert_eq!(answer.outcome, Outcome::Failed, "{answer:?}");
        answer.error.unwrap().message
    }
}
impl Drop for Place {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}
fn items<'a>(answer: &'a V, key: &str) -> &'a [V] {
    let V::Obj(fields) = answer else { panic!("{answer:?}") };
    let V::Arr(items) = &fields[key] else { panic!("{answer:?}") };
    items
}
fn names(answer: &V, key: &str) -> Vec<String> {
    items(answer, key).iter().map(|f| text_at(f, &["name"]).unwrap()).collect()
}
fn file<'a>(answer: &'a V, name: &str) -> &'a V {
    items(answer, "files").iter().find(|f| text_at(f, &["name"]).as_deref() == Some(name)).unwrap()
}
fn kind(file: &V) -> String {
    text_at(file, &["kind"]).unwrap()
}
fn why(answer: &V, name: &str) -> String {
    let file = file(answer, name);
    assert!(text_at(file, &["handle"]).is_none() && kind(file) == "not_readable", "{file:?}");
    text_at(file, &["reason"]).unwrap()
}
fn notes(answer: &V) -> String {
    items(answer, "notes").iter().map(|n| if let V::Str(n) = n { n.as_str() } else { panic!() }).collect()
}

#[test]
fn the_files_of_the_import_folder_have_handles_and_kinds() {
    let place = Place::new("list-files");
    for name in ["scan 10.stl", "scan 2.STL", "part.obj", "points.csv", "notes.pdf", "plain", ".hidden.stl"] {
        place.put(&format!("in/{name}"), "abc");
    }
    place.put("in/today/left/deep.ply", "abcd");
    place.put("in/.cache/no.stl", "x");
    let answer = place.list(&[]);
    let order = ["notes.pdf", "part.obj", "plain", "points.csv", "scan 2.STL", "scan 10.stl"];
    assert_eq!(names(&answer, "files"), order);
    assert_eq!(names(&answer, "folders"), ["today"]);
    let scan = file(&answer, "scan 2.STL");
    assert_eq!(text_at(scan, &["handle"]).as_deref(), Some("root:in/scan 2.STL"));
    assert_eq!(kind(scan), "mesh-stl");
    assert_eq!(text_at(scan, &["size"]).as_deref(), Some("3"));
    let time = text_at(scan, &["modified"]).unwrap();
    assert!(time.len() == 20 && time.starts_with("20") && time.ends_with('Z'), "{time}");
    let table = file(&answer, "points.csv");
    assert_eq!((kind(table), items(table, "other_kinds")), ("cloud-ascii".into(), &[s("results-csv")][..]));
    assert_eq!(text_at(&answer, &["folder"]).as_deref(), Some("root:in"));
    assert_eq!(why(&answer, "notes.pdf"), "no import reads files with the extension pdf");
    assert_eq!(why(&answer, "plain"), "its name has no extension");
    assert_eq!(text_at(&answer, &["kinds_from"]).as_deref(), Some("extension"));
    assert!(notes(&answer).contains("No file was opened"), "{answer:?}");

    // One folder below, and everything.
    let left = place.list(&[("folder", s("root:in/today/left"))]);
    assert_eq!(text_at(file(&left, "deep.ply"), &["handle"]).as_deref(), Some("root:in/today/left/deep.ply"));
    let today = place.list(&[("folder", s("root:in/today/"))]);
    assert_eq!(text_at(&items(&today, "folders")[0], &["folder"]).as_deref(), Some("root:in/today/left"));
    assert!(notes(&today).contains("only folders"), "{today:?}");
    let all = place.list(&[("recursive", V::Bool(true))]);
    assert_eq!(names(&all, "files").len(), 7);
    assert_eq!(names(&all, "folders"), ["today", "left"]);
    assert_eq!(text_at(file(&all, "deep.ply"), &["folder"]).as_deref(), Some("root:in/today/left"));
}

/// The handle of a listed file is what an import takes.
#[test]
fn a_listed_handle_can_be_imported() {
    let place = Place::new("list-import");
    new_project(&place.base);
    place.put("in/below/flat part.obj", "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n");
    let mut place = place;
    place.root("home", "export", ".", &[]);
    let all = place.list(&[("recursive", V::Bool(true))]);
    let handle = text_at(file(&all, "flat part.obj"), &["handle"]).unwrap();
    let roots = Roots::from_value(&V::Arr(place.roots.clone())).unwrap();
    let mut open = host(plain_host(), PortKind::Cli, roots);
    let project = ProjectRef::Handle("root:home/p".into());
    open.open_project(project, OpenMode::Write).unwrap();
    let mut session = tracker(open.into_transport());
    let made = send(&mut session, "import.mesh_obj@1", obj(&[("source", s(&handle)), ("unit", s("mm"))]));
    assert_eq!(made.outcome, Outcome::Committed, "{made:?}");
    // With a project open the listing is the same.
    let again = send(&mut session, "import.list_files@1", obj(&[("recursive", V::Bool(true))]));
    assert_eq!(again.result.unwrap(), all);
}

#[test]
fn an_empty_folder_says_how_files_get_there() {
    let place = Place::new("list-empty");
    let answer = place.list(&[]);
    assert!(items(&answer, "files").is_empty());
    let said = notes(&answer);
    assert!(said.contains("Copy or save your scans and CAD files into the import folder in"), "{said}");
    // A folder with hidden files only is as empty, and says that they are there.
    place.put("in/.DS_Store", "x");
    assert_eq!(notes(&place.list(&[])), said + "One hidden file or folder is left out.");
}

#[test]
fn nothing_outside_of_the_folder_is_shown() {
    let mut place = Place::new("list-outside");
    place.put("in/real.stl", "abc");
    let (at, out) = (place.base.join("in"), place.base.join("outside"));
    symlink(out.join("secret.stl"), at.join("out.stl")).unwrap();
    symlink("../outside/secret.stl", at.join("up.stl")).unwrap();
    symlink(&out, at.join("folder")).unwrap();
    symlink("real.stl", at.join("alias.stl")).unwrap();
    symlink("gone.stl", at.join("broken.stl")).unwrap();
    symlink(".", at.join("loop")).unwrap();
    fs::hard_link(out.join("secret.stl"), at.join("twin.stl")).unwrap();
    for recursive in [false, true] {
        let answer = place.list(&[("recursive", V::Bool(recursive))]);
        for name in ["out.stl", "up.stl", "folder"] {
            assert_eq!(why(&answer, name), "a link that leads out of the folder; it is not followed", "{name}");
            assert!(text_at(file(&answer, name), &["size"]).is_none());
        }
        assert_eq!(why(&answer, "loop"), "a link to a folder; it is not followed");
        assert_eq!(why(&answer, "broken.stl"), "a link that leads to no file");
        assert!(why(&answer, "twin.stl").contains("hard link"), "{answer:?}");
        // One that stays inside is read by an import too.
        assert_eq!(text_at(file(&answer, "alias.stl"), &["handle"]).as_deref(), Some("root:in/alias.stl"));
        assert!(!names(&answer, "files").contains(&"secret.stl".to_string()));
    }
    for folder in ["..", "../outside", "a/../../outside", "/etc", "./x", "a//b", "a\\b", "C:/x", "folder", "folder/x"] {
        let said = place.refused(&[("folder", s(&format!("root:in/{folder}")))]);
        assert!(said.contains("folder"), "{folder}: {said}");
        let said = place.refused(&[("folder", s(folder))]);
        assert!(said.contains("as root:NAME"), "{folder}: {said}");
    }
    assert!(place.refused(&[("folder", s("root:in/missing"))]).contains("folder_missing"));

    // Other approved folders are not for this.
    assert!(place.refused(&[("folder", s("root:work"))]).contains("root:work is an export folder"));
    assert!(place.refused(&[("folder", s("root:other"))]).contains("The import folders are: root:in"));
    place.root("more", "import", "in/sub", &["ply"]);
    assert!(place.refused(&[]).contains("Give folder: root:in, root:more"));
    assert!(place.refused(&[("folder", s("root:more"))]).contains("import_folder_missing"));
    place.put("in/sub/a.ply", "x");
    place.put("in/sub/a.stl", "x");
    let more = place.list(&[("folder", s("root:more"))]);
    assert_eq!(why(&more, "a.stl"), "files with the extension stl are not approved in this folder");
    assert_eq!(text_at(file(&more, "a.ply"), &["handle"]).as_deref(), Some("root:more/a.ply"));
    place.roots.clear();
    place.open.take();
    assert!(place.refused(&[]).contains("no_import_folder"));
}

/// Names come from the disk, and some of them cannot be in a handle.
#[test]
fn names_that_no_handle_can_hold_say_so() {
    use std::os::unix::ffi::OsStrExt;
    let place = Place::new("list-names");
    for name in ["a:b.stl", "turned\u{202e}lts.stl", "trailing .", "back\\slash.stl", "SCAN~1.STL"] {
        place.put(&format!("in/{name}"), "x");
    }
    fs::write(place.base.join("in").join(std::ffi::OsStr::from_bytes(b"bad\xff.stl")), "x").unwrap();
    let answer = place.list(&[]);
    assert_eq!(items(&answer, "files").len(), 6);
    for name in names(&answer, "files") {
        assert!(why(&answer, &name).contains("rename it"), "{name}");
    }
}

#[test]
fn a_long_listing_ends_with_a_sentence() {
    let place = Place::new("list-many");
    for i in 0..1005 {
        place.put(&format!("in/{i}.stl"), "");
    }
    let answer = place.list(&[]);
    let names = names(&answer, "files");
    assert_eq!((names.len(), names[2].as_str(), names[999].as_str()), (1000, "2.stl", "999.stl"));
    assert_eq!(text_at(&answer, &["files_total"]).as_deref(), Some("1005"));
    assert!(notes(&answer).contains("There are 1005 files, and the first 1000 are listed."), "{}", notes(&answer));
    let V::Obj(fields) = &answer else { panic!() };
    assert_eq!(fields["complete"], V::Bool(false));
}

/// An agent sees the names of approved folders, so it may see what is in them.
#[test]
fn an_agent_may_list() {
    let place = Place::new("list-agent");
    place.put("in/a.stl", "x");
    let roots = Roots::from_value(&V::Arr(place.roots.clone())).unwrap();
    let mut session = tracker(host(plain_host(), PortKind::Mcp, roots).into_transport());
    let answer = send(&mut session, "import.list_files@1", obj(&[]));
    assert_eq!(answer.outcome, Outcome::Computed, "{answer:?}");
    assert_eq!(names(&answer.result.unwrap(), "files"), ["a.stl"]);
}

/// Beyond the first thousand, a part of the name finds a file. What is left out is counted.
#[test]
fn a_part_of_the_name_finds_a_file() {
    let place = Place::new("list-part");
    for i in 0..1005 {
        place.put(&format!("in/day {}/Scan {i}.stl", i % 3), "");
    }
    place.put("in/.trash/Scan 7.stl", "");
    place.put("in/.DS_Store", "");
    let part = |text: &str| place.list(&[("recursive", V::Bool(true)), ("name", s(text))]);
    let answer = part("sCAN 1004.");
    assert_eq!(names(&answer, "files"), ["Scan 1004.stl"]);
    assert!(notes(&answer).contains("2 hidden files or folders are left out."), "{}", notes(&answer));
    let V::Obj(fields) = &answer else { panic!() };
    assert_eq!(fields["complete"], V::Bool(true));
    assert_eq!(names(&part("day"), "folders"), ["day 0", "day 1", "day 2"]);
    assert!(notes(&part("bolt")).contains("No file here has this text in its name."));
}

/// A tree with more folders than the program may have files open is listed to its end, and only a folder
/// that is closed for this user is called so.
#[test]
fn a_wide_tree_needs_few_open_files() {
    const FOLDERS: usize = 700;
    if std::env::var_os("FID_FEW_FILES").is_none() {
        let me = std::env::current_exe().unwrap();
        let test = "a_wide_tree_needs_few_open_files";
        let run = std::process::Command::new("sh")
            .args(["-c", "ulimit -n 256 && exec \"$0\" --exact \"$1\" --nocapture"])
            .arg(me)
            .arg(test)
            .env("FID_FEW_FILES", "1")
            .output()
            .unwrap();
        assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
        assert!(String::from_utf8_lossy(&run.stdout).contains("1 passed"), "the test ran");
        return;
    }
    let place = Place::new("list-wide");
    for i in 0..FOLDERS {
        place.put(&format!("in/{i}/a.stl"), "");
    }
    let answer = place.list(&[("recursive", V::Bool(true))]);
    let total = |key| text_at(&answer, &[key]).unwrap();
    assert_eq!((total("files_total"), total("folders_total")), (FOLDERS.to_string(), FOLDERS.to_string()));
    let closed = items(&answer, "folders").iter().filter(|f| text_at(f, &["reason"]).is_some()).count();
    assert_eq!(closed, 0);
}
