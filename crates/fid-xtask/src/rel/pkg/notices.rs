//! The licence notices of what is linked into a program: `licences/THIRD-PARTY.txt` and
//! `licences/RUST-STANDARD-LIBRARY.html` of every package.
//!
//! The crates are those that `Cargo.lock` resolves for the program on its target, without the ones
//! that only run during the build; `rel sbom` lists the same ones. Their texts are read from the crate
//! sources Cargo has unpacked, so nothing is downloaded and nothing is written by hand. The notices of
//! the standard library are the file the toolchain brings.
//!
//! A crate without a licence text stops the package. There is one way out: when its licence is one of
//! [`STANDARD`], whose text is the same for every work and names no holder, the text in this
//! repository stands in and the notice says so. The MIT and BSD licences are not among them, because
//! their texts name the holders.

use super::archive::{Node, Tree};
use super::{Build, Entry};
use crate::rel::sbom::{artefact_crates, metadata_output, parse_metadata, PlanArtefact, Scope, MAX_METADATA_BYTES};
use fid_canon::{parse_with_limits, CValue};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Where the notices are in a package.
pub const THIRD_PARTY: &str = "licences/THIRD-PARTY.txt";
pub const STANDARD_LIBRARY: &str = "licences/RUST-STANDARD-LIBRARY.html";
/// Licences whose standard text may stand in for a missing one, and that text in the workspace.
const STANDARD: [(&str, &str); 2] = [("Apache-2.0", "LICENSE-APACHE"), ("CC0-1.0", "packaging/licences/CC0-1.0.txt")];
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
    let text = third_party(&json, &base, &b.workspace, entry)?;
    Ok(Tree::from([
        (THIRD_PARTY.to_string(), Node::file(0o644, text.into_bytes())),
        (STANDARD_LIBRARY.to_string(), Node::file(0o644, standard_library(&b.workspace)?)),
    ]))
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
                let own = ["license", "licenses", "licence", "licences"].contains(&name.to_ascii_lowercase().as_str());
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

/// The licence of [`STANDARD`] that `expression` lets us choose.
fn standard(expression: &str) -> Option<(&'static str, &'static str)> {
    if expression.contains('(') || expression.contains(" AND ") {
        return None;
    }
    let choices: BTreeSet<&str> = expression.split(" OR ").flat_map(|c| c.split('/')).map(str::trim).collect();
    STANDARD.into_iter().find(|(id, _)| choices.contains(id))
}

/// `THIRD-PARTY.txt`: every crate with its licence and the numbers of its texts, then each text once.
fn third_party(json: &[u8], base: &Path, workspace: &Path, entry: &Entry) -> Result<String, String> {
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
    let mut missing = Vec::new();
    for (key, p) in &linked {
        let source = sources.get(key).ok_or_else(|| format!("cargo metadata: no source of {}", p.name))?;
        let licence = p.license.as_deref().unwrap_or("see its text");
        let _ = writeln!(list, "{} {}\n    licence: {licence}", p.name, p.version);
        if let Some(link) = &source.link {
            let _ = writeln!(list, "    source: {link}");
        }
        let mut own = texts(source)?;
        if !own.values().any(|(_, is_licence)| *is_licence) {
            let Some((id, file)) = standard(licence) else {
                missing.push(format!("{} {} ({licence})", p.name, p.version));
                continue;
            };
            let _ = writeln!(
                list,
                "    The author ships no licence text with this crate. Used under {id}, whose standard text\n    \
                 follows. NOTICE upstream not checked."
            );
            if source.link.is_none() {
                missing.push(format!("{} {} (no text and no repository address)", p.name, p.version));
            }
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
    if !missing.is_empty() {
        return Err(format!("NOTICE-MISSING no licence text of {}", missing.join(", ")));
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
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fid_platform_core::matrix::{Arch, OsFamily};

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

    fn fixture(change: impl Fn(String) -> String, binary: &str) -> Result<String, String> {
        let path = repo().join(METADATA);
        let json = change(String::from_utf8(super::super::read(&path, MAX_TEXT)?).map_err(|e| e.to_string())?);
        third_party(json.as_bytes(), path.parent().unwrap_or(Path::new("")), &repo(), &entry(binary))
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
    fn a_crate_without_a_text_stops_the_package() {
        let r = fixture(|j| j.replace("MIT OR Apache-2.0", "MIT"), "fid");
        assert_eq!(r, Err("NOTICE-MISSING no licence text of bare 0.1.0 (MIT)".into()));
        let r = fixture(|j| j.replace("\"MIT OR Apache-2.0\"", "null"), "fid");
        assert!(r.is_err_and(|e| e.starts_with("NOTICE-MISSING")));
        let r = fixture(|j| j.replace("\"https://example.org/bare\"", "null"), "fid");
        assert!(r.is_err_and(|e| e.contains("bare 0.1.0 (no text and no repository address)")));
        assert!(fixture(|j| j, "other").is_err());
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
