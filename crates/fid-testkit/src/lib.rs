//! Test-support helpers for Metrology Maven crates.
//!
//! This crate is in the `test-support` layer of `layers.toml`: any crate may use it as a
//! dev-dependency, and none may use it as a normal dependency (ECO.REPO.LAYERS). It lets
//! dependency-free kernel crates check golden digests in their tests.

use sha2::{Digest, Sha256};
use std::io::{ErrorKind, Result};
use std::process::{Child, Command};
use std::time::Duration;

/// The workspace root directory (absolute, `/`-joined onto this crate's manifest directory),
/// for fixture paths. Kernel crates use it instead of `env!("CARGO_MANIFEST_DIR")`, which the
/// implementation-digest scan (KRN.MAN.MANI.IMPL) refuses in sources under `src/`, unit-test
/// modules included. Absolute, so it also resolves under the wasm32 test runner.
pub const WORKSPACE_ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

/// The text of a file of the workspace, named from its root: for a test that stands in the sources of a kernel crate,
/// which name no function of `std::fs` (`KNP1-IO-FS`).
pub fn workspace_text(path: &str) -> std::io::Result<String> {
    std::fs::read_to_string(format!("{WORKSPACE_ROOT}/{path}"))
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

/// Starts a program that this process has just written or copied.
///
/// Another thread that starts a program at that moment hands the file, still open for writing, to its child until
/// the child runs. The system refuses to start the file for so long ("Text file busy"). This waits and tries again
/// for that reason only, two seconds at most; every other error comes back at once.
pub fn spawn_new_program(command: &mut Command) -> Result<Child> {
    const TRIES: u32 = 100;
    for _ in 1..TRIES {
        match command.spawn() {
            Err(e) if e.kind() == ErrorKind::ExecutableFileBusy => std::thread::sleep(Duration::from_millis(20)),
            started => return started,
        }
    }
    command.spawn()
}

#[cfg(all(test, target_os = "linux"))]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::fs::{self, OpenOptions};

    #[test]
    fn a_program_that_is_still_open_for_writing_starts_a_little_later() {
        let copy = std::env::temp_dir().join(format!("fid-testkit-busy-{}", std::process::id()));
        fs::copy("/bin/true", &copy).unwrap();
        let writer = OpenOptions::new().append(true).open(&copy).unwrap();
        assert_eq!(Command::new(&copy).spawn().unwrap_err().kind(), ErrorKind::ExecutableFileBusy);
        let closes = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            drop(writer);
        });
        assert!(spawn_new_program(&mut Command::new(&copy)).unwrap().wait().unwrap().success());
        closes.join().unwrap();
        fs::remove_file(&copy).unwrap();
        // Any other reason is no reason to wait.
        let start = std::time::Instant::now();
        assert_eq!(spawn_new_program(&mut Command::new(&copy)).unwrap_err().kind(), ErrorKind::NotFound);
        assert!(start.elapsed() < Duration::from_secs(1));
    }
}
