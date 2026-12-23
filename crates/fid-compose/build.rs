//! One digest of the sources that the kernel of this program is made of (D-108): those that `fid-kernel-dev`
//! names (`build/sources.rs` there), and `fid-unc` without what it depends on: it decides which trials of a
//! Monte Carlo run count and when the run ends. Reads files of this repository only.
use std::collections::BTreeSet;
use std::error::Error;
use std::path::{Path, PathBuf};
use std::{env, fs, process::Command};

#[path = "../fid-kernel-dev/build/dependencies.rs"]
mod dependencies;
#[path = "../fid-kernel-dev/build/sources.rs"]
mod sources;

fn digest(bytes: &[u8]) -> String {
    let hex: String = fid_canon::digest_bytes(bytes).0.iter().map(|b| format!("{b:02x}")).collect();
    format!("sha256:{hex}")
}

/// Every crate that `fid-compose` depends on by a path, on any platform, so that the digest is the same on all of them. A
/// crate that this does not read is missed, and then a change of it alone looks like the same program.
fn crates_of_the_program(root: &Path) -> Result<BTreeSet<PathBuf>, Box<dyn Error>> {
    let (mut open, mut crates) = (vec![root.join("crates/fid-compose")], BTreeSet::new());
    while let Some(dir) = open.pop() {
        if crates.insert(dir.clone()) {
            let paths = dependencies::anywhere(&fs::read_to_string(dir.join("Cargo.toml"))?);
            open.extend(paths.iter().map(|p| dir.join(p).canonicalize()).collect::<Result<Vec<_>, _>>()?);
        }
    }
    Ok(crates)
}

fn main() -> Result<(), Box<dyn Error>> {
    let root = Path::new(&env::var("CARGO_MANIFEST_DIR")?).join("../..").canonicalize()?;
    println!("cargo::rerun-if-changed={}", root.join("crates/fid-compose/build.rs").display());
    let mut all = sources::Sources::of_the_kernel(&root, digest)?;
    all.add_dir(&root, &root.join("crates/fid-unc"), digest)?;
    println!("cargo::rustc-env=FID_KERNEL_SOURCES={}", digest(all.list().as_bytes()));
    // Everything that the commands are made of, by which a run knows that another program made the last one.
    let own = crates_of_the_program(&root)?;
    let names: Vec<_> = own.iter().filter_map(|c| c.strip_prefix(&root).ok()?.to_str()).collect();
    println!("cargo::rustc-env=FID_CRATES={}", names.join(" ").replace('\\', "/"));
    let mut program = sources::Sources::default();
    for dir in &own {
        program.add_dir(&root, dir, digest)?;
    }
    for file in ["Cargo.toml", "Cargo.lock"] {
        program.add_file(&root, file, digest)?;
    }
    println!("cargo::rustc-env=FID_SOURCES={}", digest(program.list().as_bytes()));
    println!("cargo::rerun-if-changed={}", root.join("Cargo.lock").display());
    println!("cargo::rustc-env=FID_LOCKFILE={}", digest(&fs::read(root.join("Cargo.lock"))?));
    let rustc = Command::new(env::var("RUSTC")?).arg("-V").output()?;
    let version = String::from_utf8(rustc.stdout)?;
    let (target, level) = (env::var("TARGET")?, env::var("OPT_LEVEL")?);
    // The flags are separated by a control character, which an environment variable for rustc can hold.
    let flags = env::var("CARGO_ENCODED_RUSTFLAGS").unwrap_or_default().replace('\u{1f}', " ");
    println!("cargo::rustc-env=FID_TOOLCHAIN={} {target} opt-level={level} {flags}", version.trim());
    Ok(())
}
