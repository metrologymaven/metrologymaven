//! The licence notices of what is linked into a program: `licences/THIRD-PARTY.txt` and
//! `licences/RUST-STANDARD-LIBRARY.html` of every package.
//!
//! The crates are those that `Cargo.lock` resolves for the program on its target, without the ones
//! that only run during the build; `rel sbom` lists the same ones. Their texts are read from the crate
//! sources Cargo has unpacked, so nothing is downloaded and nothing is written by hand. The notices of
//! the standard library are the file the toolchain brings.
//!
//! A crate without a licence text stops the package, unless `--not-for-release yes` was given for a test:
//! then the package says in `licences/NOT-FOR-RELEASE.txt` which texts are missing. There is one way out: when its licence is one of
//! [`STANDARD`], whose text is the same for every work and names no holder, the text in this
//! repository stands in and the notice says so. The MIT and BSD licences are not among them, because
//! their texts name the holders.
//!
//! `cargo xtask rel notices-check` finds such crates without building anything and for every system, and
//! compares them with `ci/licence-texts.txt`, so that a new dependency is noticed in its pull request.

use super::archive::{Node, Tree};
use super::{Build, Entry};
use crate::rel::sbom::{artefact_crates, metadata_output, parse_metadata, PlanArtefact, Scope, MAX_METADATA_BYTES};
use fid_canon::{parse_with_limits, CValue};
use fid_platform_core::matrix::{Arch, OsFamily};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

/// Where the notices are in a package.
pub const THIRD_PARTY: &str = "licences/THIRD-PARTY.txt";
pub const STANDARD_LIBRARY: &str = "licences/RUST-STANDARD-LIBRARY.html";
/// Licences whose standard text may stand in for a missing one, and that text in the workspace.
const STANDARD: [(&str, &str); 2] = [("Apache-2.0", "LICENSE-APACHE"), ("CC0-1.0", "packaging/licences/CC0-1.0.txt")];
/// In a package that lacks a licence text: which ones.
pub const NOT_FOR_RELEASE: &str = "licences/NOT-FOR-RELEASE.txt";
/// The programs of the packages, and the targets they are built for (`packaging/cli-plan.sh`).
const PROGRAMS: [&str; 3] = ["fid", "fid-desktop", "fid-verify"];
const TARGETS: [(&str, &str); 3] =
    [("linux", "x86_64-unknown-linux-gnu"), ("macos", "aarch64-apple-darwin"), ("windows", "x86_64-pc-windows-msvc")];
const LIST: &str = "ci/licence-texts.txt";
const LICENCE_FOLDERS: [&str; 4] = ["license", "licenses", "licence", "licences"];
const MAX_TEXT: u64 = 1 << 20;
const MAX_LIBRARY: u64 = 16 << 20;
const MAX_DEPTH: usize = 12;
const MAX_FILES: usize = 100_000;

/// What `cargo metadata` says about a crate beyond the fields of the SBOM.
struct Source {
    folder: PathBuf,
    /// The `license-file` of its manifest.
    file: Option<String>,
    link: Option<String>,
}

/// The two notice files of `entry`.
pub fn tree(b: &Build, entry: &Entry) -> Result<Tree, String> {
    let (json, base) = match &b.metadata {
        Some(path) => {
            let base = path.parent().unwrap_or(Path::new("")).to_path_buf();
            (super::read(path, MAX_METADATA_BYTES as u64)?, base)
        }
        None => (metadata_output(&b.workspace, &entry.target, &[]).map_err(|e| e.to_string())?, PathBuf::new()),
    };
    let found = third_party(&json, &base, &b.workspace, entry)?;
    let missing: Vec<String> = found.without.iter().filter(|w| w.instead.is_none()).map(Without::name).collect();
    let mut text = found.text;
    let mut mark = Tree::new();
    if !missing.is_empty() {
        let why = format!("no licence text of {}", missing.join(", "));
        if !b.not_for_release {
            return Err(format!("NOTICE-MISSING {why}"));
        }
        eprintln!("warning: {} is NOT FOR RELEASE: {why}", entry.file_name);
        let why = format!(
            "NOT FOR RELEASE\n\nThis package was built for a test. Do not pass it on: it has {why}.\n\
             Their licences ask for that text in every copy.\n"
        );
        text = format!("{why}\n{text}");
        mark.insert(NOT_FOR_RELEASE.to_string(), Node::file(0o644, why.into_bytes()));
    }
    mark.extend(Tree::from([
        (THIRD_PARTY.to_string(), Node::file(0o644, text.into_bytes())),
        (STANDARD_LIBRARY.to_string(), Node::file(0o644, standard_library(&b.workspace)?)),
    ]));
    Ok(mark)
}

fn standard_library(workspace: &Path) -> Result<Vec<u8>, String> {
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
    let out = Command::new(&rustc).current_dir(workspace).args(["--print", "sysroot"]).output();
    let out = out.map_err(|e| format!("cannot run {rustc}: {e}"))?;
    if !out.status.success() {
        return Err(format!("{rustc} --print sysroot: {}", out.status));
    }
    let root = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    let path = root.join("share").join("doc").join("rust").join("COPYRIGHT-library.html");
    super::read(&path, MAX_LIBRARY).map_err(|e| format!("the notices of the Rust standard library: {e}"))
}

/// Name, version and source of a crate.
type Key = (String, String, Option<String>);

fn sources(json: &[u8], base: &Path) -> Result<BTreeMap<Key, Source>, String> {
    let root = parse_with_limits(json, MAX_METADATA_BYTES, 64).map_err(|e| format!("cargo metadata: {e}"))?;
    let packages = match &root {
        CValue::Obj(o) => match o.get("packages") {
            Some(CValue::Arr(a)) => a.as_slice(),
            _ => &[],
        },
        _ => &[],
    };
    let mut out = BTreeMap::new();
    for p in packages {
        let CValue::Obj(o) = p else { continue };
        let get = |key: &str| match o.get(key) {
            Some(CValue::Str(s)) if !s.is_empty() => Some(s.clone()),
            _ => None,
        };
        let (Some(name), Some(version), Some(manifest)) = (get("name"), get("version"), get("manifest_path")) else {
            return Err("cargo metadata: a package without name, version or manifest_path".into());
        };
        let folder = base.join(manifest).parent().map(Path::to_path_buf).unwrap_or_default();
        let link = get("repository").or_else(|| get("homepage"));
        out.insert((name, version, get("source")), Source { folder, file: get("license_file"), link });
    }
    Ok(out)
}

/// The shortest text that can be a licence. ISC, one of the shortest, has about 700 characters; a file that only
/// points to the texts has fewer than this.
const MIN_LICENCE: usize = 400;

/// How many licences hold at the same time: `(MIT OR Apache-2.0) AND Unicode-3.0` are two.
fn together(expression: &str) -> usize {
    expression.split(" AND ").count()
}

/// Whether a file holds a licence text (`Some(true)`) or another notice (`Some(false)`).
fn kind(name: &str, in_licence_folder: bool) -> Option<bool> {
    let name = name.to_ascii_lowercase();
    let code = [".rs", ".toml", ".json", ".py", ".c", ".h", ".sh", ".yml", ".yaml", ".lock"];
    if code.iter().any(|c| name.ends_with(c)) {
        return None;
    }
    let begins =
        |word: &str| name.strip_prefix(word).is_some_and(|rest| rest.is_empty() || rest.starts_with(['-', '_', '.']));
    if in_licence_folder || ["license", "licence", "copying", "unlicense", "unlicence"].iter().any(|w| begins(w)) {
        return Some(true);
    }
    ["notice", "notices", "copyright"].iter().any(|w| begins(w)).then_some(false)
}

/// The licence and notice files of a crate: path in the crate, text, whether it is a licence text.
fn texts(source: &Source) -> Result<BTreeMap<String, (String, bool)>, String> {
    let mut out = BTreeMap::new();
    let mut seen = 0usize;
    let mut stack = vec![(source.folder.clone(), String::new(), 0usize, false)];
    while let Some((dir, rel, depth, licences)) = stack.pop() {
        let io = |e: std::io::Error| format!("{}: {e}", dir.display());
        for item in fs::read_dir(&dir).map_err(io)? {
            let item = item.map_err(io)?;
            seen += 1;
            if seen > MAX_FILES || depth > MAX_DEPTH {
                return Err(format!("{}: too many files or folders", source.folder.display()));
            }
            let name = item.file_name().to_string_lossy().into_owned();
            let path = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            let kind_of_file = item.file_type().map_err(io)?;
            if kind_of_file.is_dir() {
                let own = LICENCE_FOLDERS.contains(&name.to_ascii_lowercase().as_str());
                stack.push((item.path(), path, depth + 1, licences || own));
            } else if kind_of_file.is_file() {
                if let Some(licence) = kind(&name, licences) {
                    out.insert(path, (read(&item.path())?, licence));
                }
            }
        }
    }
    if let Some(file) = &source.file {
        let text = read(&source.folder.join(file))?;
        out.insert(file.clone(), (text, true));
    }
    out.retain(|_, (text, _)| !text.is_empty());
    Ok(out)
}

/// A text without a byte-order mark, trailing blanks and other line ends than `\n`.
fn read(path: &Path) -> Result<String, String> {
    let bytes = super::read(path, MAX_TEXT)?;
    let text = String::from_utf8(bytes).map_err(|_| format!("{}: not UTF-8", path.display()))?;
    let lines: Vec<&str> = text.trim_start_matches('\u{feff}').lines().map(str::trim_end).collect();
    Ok(lines.join("\n").trim_matches('\n').to_string())
}

/// How many different licence texts are those of the crate itself: at its top, in its folder of licences, or the
/// `file` that its manifest names. One further down is that of something in it.
fn whole_texts(own: &BTreeMap<String, (String, bool)>, file: Option<&str>) -> usize {
    let is_own = |path: &str| match path.split_once('/') {
        None => true,
        Some((first, rest)) => !rest.contains('/') && LICENCE_FOLDERS.contains(&first.to_ascii_lowercase().as_str()),
    };
    let whole = own.iter().filter(|(path, (text, is_licence))| {
        *is_licence && text.len() >= MIN_LICENCE && (is_own(path) || file == Some(path.as_str()))
    });
    whole.map(|(_, (text, _))| text).collect::<BTreeSet<_>>().len()
}

/// The licence of [`STANDARD`] that `expression` lets us choose.
fn standard(expression: &str) -> Option<(&'static str, &'static str)> {
    if expression.contains('(') || expression.contains(" AND ") {
        return None;
    }
    let choices: BTreeSet<&str> = expression.split(" OR ").flat_map(|c| c.split('/')).map(str::trim).collect();
    STANDARD.into_iter().find(|(id, _)| choices.contains(id))
}

/// A crate that ships no licence text.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Without {
    krate: String,
    version: String,
    licence: String,
    link: Option<String>,
    /// The licence whose standard text stands in; without one the text is missing.
    instead: Option<&'static str>,
}

impl Without {
    fn name(&self) -> String {
        let why = match self.link {
            // A standard text would do, but nobody could ask the author.
            None if standard(&self.licence).is_some() => "no text and no repository address",
            _ => &self.licence,
        };
        format!("{} {} ({why})", self.krate, self.version)
    }
}

/// `THIRD-PARTY.txt`, and the crates that ship no licence text.
struct Notices {
    text: String,
    without: Vec<Without>,
}

/// `THIRD-PARTY.txt`: every crate with its licence and the numbers of its texts, then each text once.
fn third_party(json: &[u8], base: &Path, workspace: &Path, entry: &Entry) -> Result<Notices, String> {
    let graph = parse_metadata(json).map_err(|e| e.to_string())?;
    let artefact = PlanArtefact {
        file_name: entry.file_name.clone(),
        package: Some(entry.package.clone()),
        target: entry.target.clone(),
        contents: vec![entry.binary.clone()],
        features: Vec::new(),
        sha256: None,
    };
    let sources = sources(json, base)?;
    let crates = artefact_crates(&graph, &artefact).map_err(|e| e.to_string())?;
    let linked: BTreeMap<_, _> = crates
        .into_iter()
        .filter(|(p, scope)| *scope == Scope::Contained && !p.member)
        .map(|(p, _)| ((p.name.clone(), p.version.clone(), p.source.clone()), p))
        .collect();

    let mut numbers: BTreeMap<String, usize> = BTreeMap::new();
    let mut in_order: Vec<String> = Vec::new();
    let mut list = String::new();
    let mut without = Vec::new();
    for (key, p) in &linked {
        let source = sources.get(key).ok_or_else(|| format!("cargo metadata: no source of {}", p.name))?;
        let licence = p.license.as_deref().unwrap_or("see its text");
        let _ = writeln!(list, "{} {}\n    licence: {licence}", p.name, p.version);
        if let Some(link) = &source.link {
            let _ = writeln!(list, "    source: {link}");
        }
        let mut own = texts(source)?;
        if whole_texts(&own, source.file.as_deref()) < together(licence) {
            let instead = standard(licence).filter(|_| source.link.is_some());
            without.push(Without {
                krate: p.name.clone(),
                version: p.version.clone(),
                licence: licence.to_string(),
                link: source.link.clone(),
                instead: instead.map(|(id, _)| id),
            });
            let Some((id, file)) = instead else {
                let _ = writeln!(list, "    MISSING: the licence text");
                continue;
            };
            let _ = writeln!(
                list,
                "    The author ships no licence text with this crate. Used under {id}, whose standard text\n    \
                 follows. NOTICE upstream not checked."
            );
            own.insert(format!("standard text of {id}"), (read(&workspace.join(file))?, true));
        }
        for (path, (text, _)) in own {
            let n = *numbers.entry(text).or_insert_with_key(|text| {
                in_order.push(text.clone());
                in_order.len()
            });
            let _ = writeln!(list, "    text {n}: {path}");
        }
    }
    let line = "=".repeat(80);
    let mut out = format!(
        "Software of others in {}\n\n\
         The program {} contains the {} Rust crates below. Each has its licence and the numbers of its\n\
         texts, which follow the list. The Rust standard library is in RUST-STANDARD-LIBRARY.html, and code\n\
         that this project adapted from other sources in ATTRIBUTION.md. Written by the package build.\n\n{list}",
        entry.title(),
        entry.binary,
        linked.len(),
    );
    for (i, text) in in_order.iter().enumerate() {
        let _ = write!(out, "\n{line}\ntext {}\n{line}\n\n{text}\n", i + 1);
    }
    Ok(Notices { text: out, without })
}

/// The crates without a licence text in all programs on all systems, one a line, with where they are.
pub fn list(workspace: &Path) -> Result<Vec<String>, String> {
    let mut all: BTreeMap<Without, Vec<String>> = BTreeMap::new();
    for (os, target) in TARGETS {
        let json = metadata_output(workspace, target, &[]).map_err(|e| e.to_string())?;
        for program in PROGRAMS {
            let entry = Entry {
                package: program.into(),
                kind: super::Kind::Cli,
                // Neither is looked at here; the target says which crates are linked.
                os: OsFamily::Ubuntu,
                arch: Arch::X86_64,
                target: target.into(),
                binary: program.into(),
                file_name: program.into(),
            };
            for without in third_party(&json, Path::new(""), workspace, &entry)?.without {
                all.entry(without).or_default().push(format!("{program} on {os}"));
            }
        }
    }
    let line = |(w, places): (&Without, &Vec<String>)| {
        let has = w.instead.map_or("MISSING".to_string(), |id| format!("standard text of {id}"));
        let link = w.link.as_deref().unwrap_or("no address");
        format!("{} {} | {} | {has} | {link} | {}", w.krate, w.version, w.licence, places.join(", "))
    };
    Ok(all.iter().map(line).collect())
}

/// What `now` and the text of the list file do not have in common.
fn differences(now: &[String], file: &str) -> Vec<String> {
    let known: BTreeSet<&str> = file.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()).collect();
    let now: BTreeSet<&str> = now.iter().map(String::as_str).collect();
    let new = now.difference(&known).map(|l| format!("not in {LIST}: {l}"));
    new.chain(known.difference(&now).map(|l| format!("no longer so, take it out of {LIST}: {l}"))).collect()
}

/// `cargo xtask rel notices-check [--print]`, from the root of the workspace. Exit 0: the list is right;
/// 1: it is not; 2: bad usage or input.
pub fn cli(args: &[String]) -> ExitCode {
    let print = match args {
        [] => false,
        [a] if a == "--print" => true,
        _ => {
            eprintln!("usage: cargo xtask rel notices-check [--print]");
            return ExitCode::from(2);
        }
    };
    let workspace = Path::new(".");
    let file = if print { Ok(String::new()) } else { super::read_text(&workspace.join(LIST)) };
    let (file, now) = match file.and_then(|file| Ok((file, list(workspace)?))) {
        Ok(found) => found,
        Err(e) => {
            eprintln!("rel notices-check: {e}");
            return ExitCode::from(2);
        }
    };
    if print {
        now.iter().for_each(|l| println!("{l}"));
        return ExitCode::SUCCESS;
    }
    let wrong = differences(&now, &file);
    wrong.iter().for_each(|w| eprintln!("NOTICE-LIST {w}"));
    if wrong.is_empty() {
        let missing = now.iter().filter(|l| l.contains("| MISSING |")).count();
        println!("rel notices-check: {} crates without a licence text as listed, {missing} of them missing", now.len());
        return ExitCode::SUCCESS;
    }
    eprintln!("A package needs the licence text of everything in it. Prefer a crate that ships its text; see {LIST}.");
    ExitCode::from(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    const METADATA: &str = "fixtures/rel/notices/metadata.json";

    fn repo() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    fn entry(binary: &str) -> Entry {
        Entry {
            package: binary.into(),
            kind: super::super::Kind::Cli,
            os: OsFamily::Ubuntu,
            arch: Arch::X86_64,
            target: "x86_64-unknown-linux-gnu".into(),
            binary: binary.into(),
            file_name: format!("{binary}.tar.gz"),
        }
    }

    fn found(change: impl Fn(String) -> String, binary: &str) -> Result<Notices, String> {
        let path = repo().join(METADATA);
        let json = change(String::from_utf8(super::super::read(&path, MAX_TEXT)?).map_err(|e| e.to_string())?);
        third_party(json.as_bytes(), path.parent().unwrap_or(Path::new("")), &repo(), &entry(binary))
    }

    fn fixture(change: impl Fn(String) -> String, binary: &str) -> Result<String, String> {
        found(change, binary).map(|n| n.text)
    }

    /// The notices as a package gets them, from metadata with `change`.
    fn packed(name: &str, change: impl Fn(String) -> String, not_for_release: bool) -> Result<Tree, String> {
        let io = |e: std::io::Error| e.to_string();
        let folder = std::env::temp_dir().join(format!("fid-notices-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        // The folders of the crates are named from where the metadata is.
        // With `/` on Windows too: a `\` would need another before it in JSON.
        let base = repo().join("fixtures/rel/notices").display().to_string().replace('\\', "/");
        let json = change(fs::read_to_string(repo().join(METADATA)).map_err(io)?);
        let json = json.replace("\"manifest_path\":\"", &format!("\"manifest_path\":\"{}/", base));
        let json = json.replace("\"manifest_path\": \"", &format!("\"manifest_path\": \"{}/", base));
        fs::create_dir_all(&folder).map_err(io)?;
        fs::write(folder.join("metadata.json"), json).map_err(io)?;
        let plan = super::super::Plan { version: "1.0.0".into(), commit_time: None, entries: vec![entry("fid")] };
        let mut b = Build::for_tests(plan, repo(), PathBuf::new());
        b.metadata = Some(folder.join("metadata.json"));
        b.not_for_release = not_for_release;
        let done = tree(&b, &entry("fid"));
        fs::remove_dir_all(&folder).map_err(io)?;
        done
    }

    /// Linked crates with every text once; none that only runs during the build, none of the project.
    #[test]
    fn the_notices_hold_every_linked_crate() -> Result<(), String> {
        let text = fixture(|j| j, "fid")?;
        for want in [
            "contains the 3 Rust crates",
            "\nnumbers 2.3.4\n    licence: MIT\n    source: https://example.org/numbers\n    text ",
            "text 2: LICENSE\n    text 3: vendored/licenses/part.txt",
            "\nsame 1.0.0\n    licence: MIT\n    text 2: LICENSE.md\n    text 4: NOTICE\n",
            "\nbare 0.1.0\n    licence: MIT OR Apache-2.0\n    source: https://example.org/bare\n    The author ships no licence text with this crate. Used under Apache-2.0",
            "NOTICE upstream not checked.\n    text 1: standard text of Apache-2.0",
            "Copyright (c) 2020 The numbers authors",
            "Part of numbers by someone else",
            "TERMS AND CONDITIONS FOR USE, REPRODUCTION, AND DISTRIBUTION",
        ] {
            assert!(text.contains(want), "{want}\n{text}");
        }
        assert_eq!(text.matches("Copyright (c) 2020 The numbers authors").count(), 1);
        for not in ["builder", "macros", "\nfid ", "\r"] {
            assert!(!text.contains(not), "{not}\n{text}");
        }
        assert_eq!(text, fixture(|j| j, "fid")?);
        assert!(fixture(|j| j, "fid-verify")?.contains("contains the 1 Rust crates"));
        Ok(())
    }

    /// The MIT text names the holders, so no standard text stands in for it.
    #[test]
    fn a_crate_without_a_text_stops_the_package() -> Result<(), String> {
        let refused = |from: &str, to: &str| packed("stops", |j| j.replace(from, to), false).err().unwrap_or_default();
        let e = refused("MIT OR Apache-2.0", "MIT");
        assert_eq!(e, "NOTICE-MISSING no licence text of bare 0.1.0 (MIT)");
        assert!(refused("\"MIT OR Apache-2.0\"", "null").starts_with("NOTICE-MISSING"));
        let e = refused("\"https://example.org/bare\"", "null");
        assert!(e.contains("bare 0.1.0 (no text and no repository address)"), "{e}");
        assert!(!packed("complete", |j| j, false)?.contains_key(NOT_FOR_RELEASE));
        assert!(fixture(|j| j, "other").is_err());
        Ok(())
    }

    /// Only a whole text of the crate itself counts, and `AND` needs one for each.
    #[test]
    fn a_text_of_something_else_is_none() {
        let long = "x".repeat(MIN_LICENCE);
        let count = |files: &[(&str, &str, bool)], file: Option<&str>| {
            let own = files.iter().map(|(p, t, l)| (p.to_string(), (t.to_string(), *l))).collect();
            whole_texts(&own, file)
        };
        assert_eq!(count(&[("LICENSE", &long, true)], None), 1);
        assert_eq!(count(&[("LICENSES/MIT.txt", &long, true)], None), 1);
        assert_eq!(count(&[("LICENSE", "see LICENSE-MIT", true), ("NOTICE", &long, false)], None), 0);
        assert_eq!(count(&[("vendored/LICENSE", &long, true), ("licenses/other/MIT", &long, true)], None), 0);
        assert_eq!(count(&[("doc/terms.txt", &long, true)], Some("doc/terms.txt")), 1);
        // Twice the same text is one.
        let other = format!("{long}y");
        assert_eq!(count(&[("LICENSE-A", &long, true), ("LICENSE-B", &long, true)], None), 1);
        assert_eq!(count(&[("LICENSE-A", &long, true), ("LICENSE-B", &other, true)], None), 2);
        assert_eq!((together("MIT"), together("(MIT OR Apache-2.0) AND Unicode-3.0")), (1, 2));
        let numbers = r#""license":"MIT","license_file":null,"manifest_path":"crates/numbers/"#;
        let both = numbers.replace("MIT", "MIT AND Zlib");
        let e = packed("both", |j| j.replace(numbers, &both), false).err().unwrap_or_default();
        assert!(e.contains("numbers 2.3.4 (MIT AND Zlib)"), "{e}");
    }

    /// A package for a test can be made all the same, and says of itself what it lacks.
    #[test]
    fn a_package_for_a_test_says_what_is_missing() -> Result<(), String> {
        let tree = packed("test", |j| j.replace("MIT OR Apache-2.0", "MIT"), true)?;
        for path in [NOT_FOR_RELEASE, THIRD_PARTY] {
            let text = tree.get(path).map(|n| String::from_utf8_lossy(n.data()).into_owned()).unwrap_or_default();
            assert!(text.starts_with("NOT FOR RELEASE\n") && text.contains("bare 0.1.0 (MIT)"), "{path}: {text}");
        }
        // Nothing is missing, so nothing is marked.
        assert!(!packed("whole", |j| j, true)?.contains_key(NOT_FOR_RELEASE));
        Ok(())
    }

    #[test]
    fn the_list_is_compared_both_ways() {
        let now = ["a 1 | MIT".to_string(), "b 1 | MIT".to_string()];
        assert!(differences(&now, "# why\n\na 1 | MIT\nb 1 | MIT\n").is_empty());
        let wrong = differences(&now, "a 1 | MIT\nc 1 | MIT\n");
        assert_eq!(wrong.len(), 2, "{wrong:?}");
        assert!(wrong[0].starts_with("not in ci/licence-texts.txt: b 1") && wrong[1].starts_with("no longer so"));
    }

    #[test]
    fn a_standard_text_needs_a_free_choice() {
        assert_eq!(standard("MIT/Apache-2.0").map(|s| s.0), Some("Apache-2.0"));
        assert_eq!(standard("CC0-1.0").map(|s| s.0), Some("CC0-1.0"));
        for e in ["MIT", "Apache-2.0 WITH LLVM-exception", "Apache-2.0 AND MIT", "(MIT OR Apache-2.0) AND Unicode-3.0"]
        {
            assert_eq!(standard(e), None, "{e}");
        }
    }
}
