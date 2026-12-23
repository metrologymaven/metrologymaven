//! One digest of the sources that the kernel of this program is made of (D-108): those that `fid-kernel` names for
//! itself (`fid-kernel/build/sources.rs`), and `fid-unc` without what it depends on: it decides which trials of a
//! Monte Carlo run count and when the run ends. Reads files of this repository only.
use std::error::Error;
use std::path::Path;
use std::{env, fs, process::Command};

#[path = "../fid-kernel/build/dependencies.rs"]
mod dependencies;
#[path = "../fid-kernel/build/sources.rs"]
mod sources;

fn digest(bytes: &[u8]) -> String {
    let hex: String = fid_canon::digest_bytes(bytes).0.iter().map(|b| format!("{b:02x}")).collect();
    format!("sha256:{hex}")
}

fn main() -> Result<(), Box<dyn Error>> {
    let root = Path::new(&env::var("CARGO_MANIFEST_DIR")?).join("../..").canonicalize()?;
    println!("cargo::rerun-if-changed={}", root.join("crates/fid-compose/build.rs").display());
    let mut all = sources::Sources::of_the_kernel(&root, digest)?;
    all.add_dir(&root, &root.join("crates/fid-unc"), digest)?;
    println!("cargo::rustc-env=FID_KERNEL_SOURCES={}", digest(all.list().as_bytes()));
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
