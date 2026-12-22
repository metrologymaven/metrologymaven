//! Test-support helpers for Metrology Maven crates.
//!
//! This crate is in the `test-support` layer of `layers.toml`: any crate may use it as a
//! dev-dependency, and none may use it as a normal dependency (ECO.REPO.LAYERS). It lets
//! dependency-free kernel crates check golden digests in their tests.

use sha2::{Digest, Sha256};

/// The workspace root directory (absolute, `/`-joined onto this crate's manifest directory),
/// for fixture paths. Kernel crates use it instead of `env!("CARGO_MANIFEST_DIR")`, which the
/// implementation-digest scan (KRN.MAN.MANI.IMPL) refuses in sources under `src/`, unit-test
/// modules included. Absolute, so it also resolves under the wasm32 test runner.
pub const WORKSPACE_ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

/// The text of a file of the workspace, named from its root: for a test that stands in the sources of a kernel crate,
/// which name no function of `std::fs` (`KNP1-IO-FS`).
pub fn workspace_text(path: &str) -> String {
    std::fs::read_to_string(format!("{WORKSPACE_ROOT}/{path}")).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// Incremental SHA-256 that prints as `sha256:<64 lowercase hex>`.
#[derive(Default, Clone)]
pub struct Sha256Hasher(Sha256);

impl Sha256Hasher {
    /// A new, empty hasher.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds bytes.
    pub fn update(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    /// The digest as `sha256:<hex>`.
    pub fn finish(self) -> String {
        let mut out = String::from("sha256:");
        for b in self.0.finalize() {
            out.push_str(&format!("{b:02x}"));
        }
        out
    }
}

/// `sha256:<hex>` of a byte string.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256Hasher::new();
    h.update(bytes);
    h.finish()
}
