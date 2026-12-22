//! One digest of the sources that the kernel of this program is made of (D-108): every file of `fid-kernel` and
//! of each crate it depends on by a path, except tests, benches and examples, by its path and bytes. Reads files
//! of this repository only.
use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::path::{Path, PathBuf};
use std::{env, fs, process::Command};

/// The directories of the path dependencies in the `[dependencies]` tables of a manifest.
fn dependencies(dir: &Path) -> Result<Vec<PathBuf>, Box<dyn Error>> {
    let text = fs::read_to_string(dir.join("Cargo.toml"))?;
    let (mut inside, mut out) = (false, Vec::new());
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            // `[dependencies]`, `[dependencies.x]` and `[target.'...'.dependencies]`, not those for tests.
            inside = line.contains("dependencies") && !line.contains("dev-") && !line.contains("build-");
        } else if let (true, false, Some((_, rest))) = (inside, line.starts_with('#'), line.split_once("path = \"")) {
            out.push(dir.join(rest.split('"').next().unwrap_or_default()).canonicalize()?);
        }
    }
    Ok(out)
}

fn files(dir: &Path, top: bool, out: &mut Vec<PathBuf>) -> Result<(), Box<dyn Error>> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        if entry.file_type()?.is_dir() {
            let skip = ["tests", "benches", "examples", "target"].iter().any(|s| name == *s);
            if !(top && skip) {
                files(&entry.path(), false, out)?;
            }
        } else {
            out.push(entry.path());
        }
    }
    Ok(())
}

fn digest(bytes: &[u8]) -> String {
    let hex: String = fid_canon::digest_bytes(bytes).0.iter().map(|b| format!("{b:02x}")).collect();
    format!("sha256:{hex}")
}

fn main() -> Result<(), Box<dyn Error>> {
    let root = Path::new(&env::var("CARGO_MANIFEST_DIR")?).join("../..").canonicalize()?;
    let mut open = vec![root.join("crates/fid-kernel")];
    let mut crates = BTreeSet::new();
    while let Some(dir) = open.pop() {
        if crates.insert(dir.clone()) {
            open.extend(dependencies(&dir)?);
        }
    }
    let mut lines = BTreeMap::new();
    for dir in &crates {
        println!("cargo::rerun-if-changed={}", dir.display());
        let mut found = Vec::new();
        files(dir, true, &mut found)?;
        for file in found {
            let name = file.strip_prefix(&root)?.to_str().ok_or("a kernel source has a name that is no text")?;
            lines.insert(name.replace('\\', "/"), digest(&fs::read(&file)?));
        }
    }
    let list: String = lines.iter().map(|(name, digest)| format!("{digest} {name}\n")).collect();
    println!("cargo::rustc-env=FID_KERNEL_SOURCES={}", digest(list.as_bytes()));
    println!("cargo::rerun-if-changed={}", root.join("Cargo.lock").display());
    println!("cargo::rustc-env=FID_LOCKFILE={}", digest(&fs::read(root.join("Cargo.lock"))?));
    let rustc = Command::new(env::var("RUSTC")?).arg("-V").output()?;
    let version = String::from_utf8(rustc.stdout)?;
    let (target, level) = (env::var("TARGET")?, env::var("OPT_LEVEL")?);
    println!("cargo::rustc-env=FID_TOOLCHAIN={} {target} opt-level={level}", version.trim());
    Ok(())
}
