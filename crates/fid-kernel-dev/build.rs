//! The name of a kernel that has not been released (D-128): one digest of its sources, of `Cargo.lock` and of the
//! files in `kernel-build`. No target, path, time or compiler flag is in it, so one commit gives the same name on
//! every machine, natively and as WASM. It names the sources and does not prove which compiler built them.
use std::env;
use std::error::Error;
use std::path::Path;

#[path = "build/dependencies.rs"]
mod dependencies;
#[path = "build/sources.rs"]
mod sources;

fn digest(bytes: &[u8]) -> String {
    fid_kci::kci::sha256_digest(bytes).as_str().to_owned()
}

fn main() -> Result<(), Box<dyn Error>> {
    let root = Path::new(&env::var("CARGO_MANIFEST_DIR")?).join("../..").canonicalize()?;
    let mut all = sources::Sources::of_the_kernel(&root, digest)?;
    all.add_file(&root, "Cargo.lock", digest)?;
    all.add_dir(&root, &root.join("kernel-build"), digest)?;
    println!("cargo::rustc-env=FID_KERNEL_CRATES={}", all.crates.join(" "));
    let text = format!("fid-development-core@1\n{}", all.list());
    println!("cargo::rustc-env=FID_DEVELOPMENT_CORE={}", digest(text.as_bytes()));
    Ok(())
}
