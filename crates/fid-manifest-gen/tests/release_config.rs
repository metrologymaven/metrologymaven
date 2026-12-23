//! The configuration with which `fid-manifest-gen core` is run for the real kernel (D-090, point 8),
//! `crates/fid-kernel/release/manifest-gen.toml`. Its list of algorithms is that of the table in
//! `fid-kernel` and its list of crates that of `layers.toml` and `kernel-allowlist.toml`. Nobody writes either
//! by hand: with `KRN_MANI_GEN_WRITE=1` this test writes the file.
#![cfg(not(target_os = "wasi"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fmt::Write;
use std::path::{Path, PathBuf};

use fid_kci::manifest::NativeGate;
use fid_kci::KernelAlgorithm;
use fid_kernel::fits::{CRATE, FITS};
use fid_kernel::settings::SETTINGS_FITS;
use fid_manifest_gen::gen::{Config, GenError};
use toml::{Table, Value};

const HEAD: &str = r#"# What `fid-manifest-gen core` reads for a release of the kernel (KRN.MAN.MANI.GEN, D-090).
# Written by the test `release_config` of `fid-manifest-gen` (KRN_MANI_GEN_WRITE=1), not by hand.
#
# Paths are relative to this file, `constant` to the workspace. The files below `target` are made in the
# release itself: `cargo metadata --format-version 1 --locked --offline` and the record of
# `fid-manifest-gen toolchain`.
#
# `rdl_release` is missing: no release of reference data is frozen (REQ-UNC.RDL.FREEZE-004), and until a
# person has done that `core` stops with `missing_source`.
schema = "1"
name = "fid-kernel"
semver = "0.0.1"
numeric_profile = "knp-1"
workspace = "../../.."
metadata = "../../../target/kernel-release/metadata.json"
constant = "crates/fid-kernel/src/manifest_core_digest.rs"
toolchain_record = "../../../target/kernel-release/toolchain-record.json"
replay_runtime = "../../fid-kernel-wasm/wasm-runtime.toml"
solver_limits = "../../fid-solv/solver-limits.json"
native_gate_policy = "native-gate.toml"
"#;

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn table(name: &str) -> Table {
    std::fs::read_to_string(workspace().join(name)).unwrap().parse().unwrap()
}

/// The crates that the closure of an algorithm may reach.
fn allowed() -> Vec<String> {
    let layers = table("layers.toml");
    let Some(Value::Table(crates)) = layers.get("crates") else { panic!("layers.toml") };
    let kernel = crates.iter().filter(|(_, l)| matches!(l.as_str(), Some("num" | "kernel")));
    let mut out: Vec<String> = kernel.map(|(name, _)| name.clone()).collect();
    if let Some(Value::Array(more)) = table("kernel-allowlist.toml").get("allow") {
        out.extend(more.iter().map(|e| e.get("name").and_then(Value::as_str).unwrap().to_string()));
    }
    out.sort();
    out
}

fn wanted() -> String {
    let mut out = HEAD.to_string();
    out.push_str("allowlist = [\n");
    for name in allowed() {
        writeln!(out, "    \"{name}\",").unwrap();
    }
    out.push_str("]\n");
    let fits: Vec<_> =
        FITS.iter().map(KernelAlgorithm::id).chain(SETTINGS_FITS.iter().map(KernelAlgorithm::id)).collect();
    for id in fid_kernel::table().unwrap().ids() {
        // What is no fit is an operator of an uncertainty model.
        let krate = if fits.contains(&id) { CRATE } else { "fid-kunc" };
        write!(out, "\n[[algorithm]]\nid = \"{id}\"\ncrate = \"{krate}\"\ncard = \"../../{krate}/cards/{id}.toml\"\n")
            .unwrap();
    }
    out
}

#[test]
fn the_configuration_is_that_of_the_table() {
    let path = workspace().join("crates/fid-kernel/release/manifest-gen.toml");
    if std::env::var_os("KRN_MANI_GEN_WRITE").is_some() {
        std::fs::write(&path, wanted()).unwrap();
    }
    let text = std::fs::read_to_string(&path).unwrap().replace("\r\n", "\n");
    assert_eq!(text, wanted(), "write it with KRN_MANI_GEN_WRITE=1");

    let c = Config::load(&path).unwrap();
    let ids: Vec<_> = c.algorithms.iter().map(|a| a.id.clone()).collect();
    assert_eq!(ids, fid_kernel::table().unwrap().ids());
    assert!(c.algorithms.iter().all(|a| a.card.is_file()));
    assert!(c.workspace.as_ref().unwrap().join(&c.constant).is_file());
    for file in [&c.replay_runtime, &c.solver_limits, &c.native_gate_policy] {
        assert!(file.as_ref().unwrap().is_file(), "{file:?}");
    }
    // Only the steering group changes this one.
    let gate = std::fs::read_to_string(c.native_gate_policy.unwrap()).unwrap().parse::<Table>().unwrap();
    assert_eq!(gate["native_gate"].as_str(), Some(NativeGate::MeasuredOnly.as_str()));
}

/// The configuration names no reference data, and a source that a release has to make first is asked for by name.
#[test]
fn what_only_a_release_has_is_missing() {
    let mut c = Config::load(&workspace().join("crates/fid-kernel/release/manifest-gen.toml")).unwrap();
    assert_eq!(c.rdl_release, None);
    c.toolchain_record = None;
    let e = fid_manifest_gen::gen::core(&c).unwrap_err();
    assert!(matches!(e, GenError::MissingSource { field: "toolchain_digest" }), "{e}");
}
