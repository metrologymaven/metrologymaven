//! The real reference kernel in the sandbox of the verifier, against the answers of the native build.
//!
//! Needs a module that this repository does not hold, so it only runs when asked for:
//!
//! ```text
//! rustup target add wasm32-wasip1
//! cargo build --release --target wasm32-wasip1 -p fid-kernel-wasm
//! cargo run -p fid-wasm-check -- seal target/wasm32-wasip1/release/fid-kernel-wasm.wasm /tmp/kernel.wasm
//! FID_KERNEL_WASM=/tmp/kernel.wasm cargo test --release -p fid-vreplay --test real_kernel -- --ignored
//! ```
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::digest_bytes;
use fid_types::Digest;
use fid_vreplay::sandbox::{Limits, Sandbox};
use std::path::Path;

/// Hypothesis: the interpreter of the verifier gives the bytes of the native kernel for 100 % of the calls of
/// `fixtures/man/asm/golden-v1.txt` (every registered fit, and calls that it refuses). One other byte falsifies it.
#[test]
#[ignore = "needs FID_KERNEL_WASM, the sealed kernel module"]
fn every_reference_call_gives_the_native_bytes() {
    let module = std::fs::read(std::env::var("FID_KERNEL_WASM").expect("FID_KERNEL_WASM")).unwrap();
    let digest = Digest::from_bytes(digest_bytes(&module).0);
    let limits = Limits { wall_clock: None, ..Limits::default() };
    let mut sandbox = Sandbox::load_with_digest(&module, &digest, limits).unwrap();
    let golden = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/man/asm/golden-v1.txt");
    let golden = std::fs::read_to_string(golden).unwrap();
    let mut calls = 0;
    for line in golden.lines().filter(|l| !l.starts_with('#') && !l.is_empty()) {
        let fields: Vec<&str> = line.split('\t').collect();
        let [name, _, call, _, answer] = fields[..] else { panic!("{} fields", fields.len()) };
        let got = sandbox.run_command(call.as_bytes()).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(String::from_utf8_lossy(got.bytes()), answer, "{name}");
        calls += 1;
    }
    assert!(calls >= 27, "{calls}");
}
