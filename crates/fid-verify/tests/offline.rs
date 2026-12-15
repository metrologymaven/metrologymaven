//! What is in the program (spec node `TRUST.VERIFY.CLI`, AC-6): a list of every crate, so that a
//! new one, above all one that can reach the network, is a decision and not an accident.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

/// Crates of this repository: no GUI, GPU, device, store or bus crate (REQ-TRUST.VERIFY-009).
const OURS: [&str; 14] = [
    "fid-canon",
    "fid-chain",
    "fid-geo-frame",
    "fid-geo-types",
    "fid-kci",
    "fid-num",
    "fid-pkg",
    "fid-registry",
    "fid-registry-macros",
    "fid-rep",
    "fid-sign-core",
    "fid-trust-canon",
    "fid-types",
    "fid-vreplay",
];

/// Other crates: hashes and signatures with the arithmetic they need, Unicode tables, and what
/// the macros of `fid-registry` use while compiling. None opens a file or a connection.
const OTHERS: [&str; 41] = [
    "base16ct",
    "block-buffer",
    "cfg-if",
    "cmov",
    "const-oid",
    "cpubits",
    "cpufeatures",
    "crypto-bigint",
    "crypto-common",
    "ctutils",
    "curve25519-dalek",
    "curve25519-dalek-derive",
    "der",
    "digest",
    "ecdsa",
    "ed25519",
    "ed25519-dalek",
    "elliptic-curve",
    "ff",
    "generic-array",
    "group",
    "hmac",
    "hybrid-array",
    "num-traits",
    "p256",
    "primefield",
    "primeorder",
    "proc-macro2",
    "quote",
    "rand_core",
    "rfc6979",
    "sec1",
    "sha2",
    "signature",
    "subtle",
    "syn",
    "tinyvec",
    "typenum",
    "unicode-ident",
    "unicode-normalization",
    "wnaf",
];
/// Needed by some targets only, or only while compiling.
const SOMETIMES: [&str; 8] =
    ["autocfg", "fiat-crypto", "libc", "rustc_version", "semver", "tinyvec_macros", "version_check", "zeroize"];

fn root() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn ac6_only_listed_crates_are_in_the_program() {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
    let args = ["tree", "--offline", "-p", "fid-verify", "-e", "normal,build", "--target", "all", "--prefix", "none"];
    let out = Command::new(cargo).args(args).args(["-f", "{p}"]).current_dir(root()).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let tree = String::from_utf8(out.stdout).unwrap();
    let names: BTreeSet<&str> = tree.lines().filter_map(|l| l.split_whitespace().next()).collect();
    let listed: BTreeSet<&str> = ["fid-verify"].into_iter().chain(OURS).chain(OTHERS).collect();
    let new: Vec<_> = names.iter().filter(|n| !listed.contains(*n) && !SOMETIMES.contains(n)).collect();
    assert!(new.is_empty(), "not on the list: {new:?}");
    let gone: Vec<_> = listed.difference(&names).collect();
    assert!(gone.is_empty(), "on the list, but not in the program: {gone:?}");
}

/// The standard library can open connections too; nothing of ours in the program does.
#[test]
fn ac6_no_source_of_ours_uses_the_network_or_a_clock() {
    fn walk(dir: &Path, found: &mut Vec<String>, files: &mut usize) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(&p, found, files);
            } else if p.extension().is_some_and(|x| x == "rs") {
                *files += 1;
                let s = std::fs::read_to_string(&p).unwrap();
                let words = ["std::net", "TcpStream", "UdpSocket", "ToSocketAddrs", "SystemTime"];
                found.extend(words.iter().filter(|w| s.contains(**w)).map(|w| format!("{}: {w}", p.display())));
            }
        }
    }
    let (mut found, mut files) = (Vec::new(), 0);
    for name in OURS.iter().chain(&["fid-verify"]) {
        walk(&root().join("crates").join(name).join("src"), &mut found, &mut files);
    }
    assert!(files > 50, "{files}");
    assert!(found.is_empty(), "{found:?}");
}
