//! The files that the kernel is made of, for the build scripts of this crate and of `fid-compose`: every file of
//! `fid-kernel` and of each crate it depends on by a path, except tests, benches and examples, with its path and its
//! digest. Reads files of this repository only.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};

use crate::dependencies;

/// `sha256:` and 64 digits for some bytes.
pub(crate) type Digest = fn(&[u8]) -> String;

/// Files by their path from the root of the repository, and the crates that they are from.
#[derive(Default)]
pub(crate) struct Sources {
    pub(crate) files: BTreeMap<String, String>,
    pub(crate) crates: Vec<String>,
}

fn name(root: &Path, path: &Path) -> Result<String, Box<dyn Error>> {
    Ok(path.strip_prefix(root)?.to_str().ok_or("a kernel source has a name that is no text")?.replace('\\', "/"))
}

/// The directories of the crates that the crate in `dir` depends on by a path.
fn dependencies_of(dir: &Path) -> Result<Vec<PathBuf>, Box<dyn Error>> {
    let manifest = dir.join("Cargo.toml");
    let paths = dependencies::paths(&fs::read_to_string(&manifest)?)
        .map_err(|line| format!("{}: build.rs cannot read this dependency: {line}", manifest.display()))?;
    Ok(paths.iter().map(|p| dir.join(p).canonicalize()).collect::<Result<_, _>>()?)
}

fn walk(dir: &Path, top: bool, out: &mut Vec<PathBuf>) -> Result<(), Box<dyn Error>> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            let skip = ["tests", "benches", "examples", "target"].iter().any(|s| entry.file_name() == *s);
            if !(top && skip) {
                walk(&entry.path(), false, out)?;
            }
        } else {
            out.push(entry.path());
        }
    }
    Ok(())
}

impl Sources {
    /// The files of the kernel below `root`, and what every crate inherits: the edition, the lints and the profiles.
    pub(crate) fn of_the_kernel(root: &Path, digest: Digest) -> Result<Sources, Box<dyn Error>> {
        let mut open = vec![root.join("crates/fid-kernel")];
        let mut crates = BTreeSet::new();
        while let Some(dir) = open.pop() {
            if crates.insert(dir.clone()) {
                open.extend(dependencies_of(&dir)?);
            }
        }
        let mut out = Sources::default();
        for dir in &crates {
            out.add_dir(root, dir, digest)?;
            out.crates.push(name(root, dir)?);
        }
        out.add_file(root, "Cargo.toml", digest)?;
        Ok(out)
    }

    /// Adds the files of one directory, and lets cargo look for changes there.
    pub(crate) fn add_dir(&mut self, root: &Path, dir: &Path, digest: Digest) -> Result<(), Box<dyn Error>> {
        println!("cargo::rerun-if-changed={}", dir.display());
        let mut found = Vec::new();
        walk(dir, true, &mut found)?;
        for file in found {
            self.files.insert(name(root, &file)?, digest(&fs::read(&file)?));
        }
        Ok(())
    }

    pub(crate) fn add_file(&mut self, root: &Path, file: &str, digest: Digest) -> Result<(), Box<dyn Error>> {
        println!("cargo::rerun-if-changed={}", root.join(file).display());
        self.files.insert(file.to_owned(), digest(&fs::read(root.join(file))?));
        Ok(())
    }

    /// One line for each file, in the order of their paths.
    pub(crate) fn list(&self) -> String {
        self.files.iter().map(|(name, digest)| format!("{digest} {name}\n")).collect()
    }
}
