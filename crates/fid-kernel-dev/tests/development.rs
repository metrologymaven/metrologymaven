//! The name of a kernel that has not been released (D-128, points 2 and 7 of `KRN.MAN.ASM`).
// It starts git and cargo.
#![cfg(not(target_family = "wasm"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../build/dependencies.rs"]
mod dependencies;

use fid_kci::kci::sha256_digest;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

/// The digest is made again here from what git knows of, by other code than the build script.
#[test]
fn the_name_is_that_of_the_committed_sources() {
    let root = root();
    let mut files = vec!["Cargo.lock".to_owned(), "Cargo.toml".to_owned()];
    let mut dirs: Vec<String> = env!("FID_KERNEL_CRATES").split(' ').map(str::to_owned).collect();
    dirs.push("kernel-build".to_owned());
    let git = ["ls-files", "-co", "--exclude-standard", "--"];
    let out = std::process::Command::new("git").args(git).args(&dirs).current_dir(&root).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    for file in String::from_utf8(out.stdout).unwrap().lines() {
        let dir = dirs.iter().find(|d| file.starts_with(&format!("{d}/"))).unwrap();
        let first = file[dir.len() + 1..].split_once('/').map_or("", |(first, _)| first);
        if !["tests", "benches", "examples", "target"].contains(&first) {
            files.push(file.to_owned());
        }
    }
    files.sort();
    files.dedup();
    let mut text = "fid-development-core@1\n".to_owned();
    for file in &files {
        text += &format!("{} {file}\n", sha256_digest(&std::fs::read(root.join(file)).unwrap()).as_str());
    }
    let name = fid_kernel_dev::development_core().unwrap();
    assert_eq!(name, sha256_digest(text.as_bytes()));
    // It is no digest of a release: the table does not have it.
    assert_eq!(fid_kernel::identity().unwrap(), fid_kernel::Identity::Unreleased);
    assert!(files.iter().any(|f| f == "crates/fid-kernel/src/lib.rs"));
}

/// Whatever way a dependency is written in, it is found or stops the build.
#[test]
fn no_dependency_is_passed_over() {
    let read = |text: &str| dependencies::paths(text);
    let normal = "[package]\nname = \"x\"\n[dependencies]\na = { path = \"../a\" }\nb = \"1\"\n[dev-dependencies]\nc = { path = \"../c\" }\n";
    assert_eq!(read(normal), Ok(vec!["../a".to_owned()]));
    assert_eq!(read("[dependencies.a]\npath = \"../a\"\n"), Ok(vec!["../a".to_owned()]));
    for refused in [
        "[ dependencies ]\na = { path = \"../a\" }",
        "[\"dependencies\"]\na = { path = \"../a\" }",
        "['dependencies'.a]\npath = \"../a\"",
        "[target.x.dependencies]\na = { path = \"../a\" }",
        "dependencies.a.path = \"../a\"",
        "\"dependencies\" . a = { path = \"../a\" }",
        "dependencies = { a = { path = \"../a\" } }",
        "[dependencies]\na = { path= \"../a\" }",
        "[dependencies]\na.workspace = true",
    ] {
        assert!(read(refused).is_err(), "{refused}");
    }
}

/// The build script reads the manifests by itself. It has to find the crates that cargo builds in.
#[test]
fn the_digest_covers_every_crate_that_cargo_builds_the_kernel_from() {
    let root = root();
    let out = std::process::Command::new(env!("CARGO"))
        .args(["tree", "--offline", "-p", "fid-kernel", "-e", "normal", "--target", "all", "--prefix", "none"])
        .args(["--format", "{p}"])
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = String::from_utf8(out.stdout).unwrap();
    // `name v1.2.3 (/path)`, and no path for a crate that is not of this repository.
    let path = |line: &str| Some(line.split_once('(')?.1.split_once(')')?.0.to_owned());
    let mut cargo: Vec<String> = text
        .lines()
        .map(|line| path(line).ok_or_else(|| format!("a crate from elsewhere is in the kernel: {line}")).unwrap())
        .map(|p| Path::new(&p).canonicalize().unwrap())
        .map(|p| p.strip_prefix(&root).unwrap().to_str().unwrap().replace('\\', "/"))
        .collect();
    cargo.sort();
    cargo.dedup();
    assert_eq!(env!("FID_KERNEL_CRATES").split(' ').collect::<Vec<_>>(), cargo);
}
