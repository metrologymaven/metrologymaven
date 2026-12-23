//! The kernel of a program that has not been released (D-108).
//!
//! No released manifest names this kernel. For uncertainty models the program then uses what its build says of
//! it: a manifest with the algorithms of the table, the digests of their spec cards, and one digest of the
//! sources of every crate that the kernel is made of and of `fid-unc`, which runs the trials. `build.rs` makes that digest, so it comes from no file and
//! no parameter at run time, and there is no way to turn off the mark `kernel_unreleased`.
//!
//! **One digest for all algorithms.** The implementation digests of a release (`KRN.MAN.MANI.IMPL`) say which
//! algorithm changed. They are made by a tool that a crate of this layer cannot build with, so here a change of
//! any kernel source changes the digest of every algorithm. That is stricter, and the manifest says so in its
//! name.
//!
//! **It is not the core digest of a release (D-090),** and the two never exist in one program: a build outside a
//! release has no core digest, and a release does not use this ([`is_unreleased`]).
//!
//! **What it does not notice:** a source that changes between the run of `build.rs` and that of the compiler,
//! and settings of the compiler beyond version, target, optimisation level and flags.
//!
//! This manifest is in no release and is not written anywhere. What a release records and this does not know
//! (reference data, self-tests, the replay runtime) is the digest of a text that says so.

use fid_canon::digest_bytes;
use fid_kci::manifest::{AlgorithmEntry, ManifestCore, NativeGate, ReplayRuntime};
use fid_kci::{
    parse_card, AlgorithmId, AlgorithmTable, CardRegistry, KernelCall, KernelError, KernelManifest, KernelResult,
};
use fid_kunc::{Mark, UncertaintyStatement};
use fid_types::Digest;
use fid_unc::model_store::{running_core_digest, ReleaseManifestSource, RunningKernel, StoreError};
use std::sync::OnceLock;

/// Name of the manifest: not a release, and one digest of all kernel sources for each algorithm.
pub const NAME: &str = "fid-kernel-unreleased-one-source-digest";

/// Whether `kernel`, the one built into this program, has no core digest of a release. That digest is the constant
/// of D-090, which only a release has, and the kernel answers with it itself. So there is one source for the
/// question, and a program built for a release never gets the manifest below: without the manifest of its
/// release it refuses. An answer that cannot be read is no reason to calculate either.
pub(crate) fn is_unreleased(kernel: &dyn RunningKernel) -> bool {
    matches!(running_core_digest(kernel), Err(StoreError::KernelManifestUnset))
}

/// The kernel of this program with the manifest of its build.
pub(crate) struct Own;

fn manifest() -> Result<&'static KernelManifest, &'static str> {
    static MADE: OnceLock<Result<KernelManifest, &'static str>> = OnceLock::new();
    MADE.get_or_init(make).as_ref().map_err(|e| *e)
}

fn make() -> Result<KernelManifest, &'static str> {
    let table = fid_kernel::table().map_err(|_| "the kernel table of this program cannot be put together")?;
    let sources = Digest::parse(env!("FID_KERNEL_SOURCES")).map_err(|_| "the build gave no digest of the kernel")?;
    let lockfile = Digest::parse(env!("FID_LOCKFILE")).map_err(|_| "the build gave no digest of the lock file")?;
    let of_text = |text: &str| Digest::from_bytes(digest_bytes(text.as_bytes()).0);
    let unknown = || of_text("not recorded by a program that has not been released");
    let ids = table.ids();
    let mut cards = Vec::new();
    for text in fid_fit::cards::CARDS.iter().chain(&fid_kunc::cards::CARDS) {
        let card = parse_card(text).map_err(|_| "a spec card of this program cannot be read")?;
        if ids.contains(&card.id) {
            cards.push(card);
        }
    }
    let cards = CardRegistry::new(cards).map_err(|_| "the spec cards of this program do not go together")?;
    let entry = |id: &AlgorithmId| {
        cards.digest(id).map(|card| AlgorithmEntry { id: id.clone(), card_digest: *card, impl_digest: sources })
    };
    let algorithms: Option<Vec<_>> = ids.iter().map(entry).collect();
    let mut algorithms = algorithms.ok_or("an algorithm of this program has no spec card")?;
    algorithms.sort_by(|a, b| a.id.cmp(&b.id));
    let core = ManifestCore {
        name: NAME.to_owned(),
        semver: env!("CARGO_PKG_VERSION").to_owned(),
        numeric_profile: "knp-1".to_owned(),
        source_tree_digest: sources,
        lockfile_digest: lockfile,
        toolchain_digest: of_text(env!("FID_TOOLCHAIN")),
        replay_runtime: ReplayRuntime { version: "0.0.0".to_owned(), config_digest: unknown() },
        algorithms,
        facade_selftest_digest: unknown(),
        solver_limits_digest: unknown(),
        reference_suite_digest: unknown(),
        reference_results_digest: unknown(),
        native_gate: NativeGate::MeasuredOnly,
    };
    KernelManifest::new(core, Vec::new()).map_err(|_| "the manifest of this build is not valid")
}

/// Whether `statement` names the kernel of this build and does not have the mark that all of its statements have.
pub(crate) fn lacks_its_mark(statement: &UncertaintyStatement) -> bool {
    let own = manifest().ok().map(|m| Digest::from_bytes(digest_bytes(m.canonical_json()).0));
    own.is_some() && statement.kernel_manifest() == own.as_ref() && !statement.marks().contains(&Mark::KernelUnreleased)
}

fn table() -> Result<AlgorithmTable, KernelError> {
    let unset = KernelError::ManifestCoreDigestUnset;
    let core = *manifest().map_err(|_| unset.clone())?.core_digest();
    Ok(fid_kernel::table().map_err(|_| unset)?.with_manifest_core_digest(core))
}

impl RunningKernel for Own {
    fn evaluate(&self, call: &KernelCall) -> Result<KernelResult, KernelError> {
        fid_kci::evaluate(&table()?, call)
    }

    fn with_table(&self, run: &mut dyn FnMut(&AlgorithmTable)) -> Result<(), KernelError> {
        run(&table()?);
        Ok(())
    }
}

impl ReleaseManifestSource for Own {
    fn release_manifest(&self) -> Result<Vec<u8>, String> {
        manifest().map(|m| m.canonical_json().to_vec()).map_err(str::to_owned)
    }

    fn unreleased(&self) -> bool {
        true
    }
}

#[cfg(test)]
#[path = "../build/dependencies.rs"]
mod dependencies;

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use fid_unc::model_store::bind_release_manifest;

    #[test]
    fn a_build_for_a_release_is_never_taken_for_an_unreleased_one() {
        let table = || fid_kernel::table().unwrap();
        // As long as the constant of D-090 is empty, this program is not released.
        assert!(is_unreleased(&table()));
        assert!(!is_unreleased(&table().with_manifest_core_digest(Digest::from_bytes([7; 32]))));
        let made = bind_release_manifest(&Own, &Own).unwrap();
        assert!(made.is_unreleased());
        assert_eq!(made.manifest().core().name, NAME);
        assert_eq!(made.manifest().core().algorithms.len(), table().ids().len());
        // The digests of the build are not those of something else.
        let core = made.manifest().core();
        assert!(core.source_tree_digest != core.lockfile_digest && core.source_tree_digest != core.toolchain_digest);
    }

    #[test]
    fn a_statement_of_this_kernel_without_its_mark_is_known() {
        let file = include_bytes!("../../../fixtures/unc/stmt/valid/uec1_lpu_marks.json");
        let mut parts = UncertaintyStatement::parse_canonical(file).unwrap().to_parts();
        let made = |parts| lacks_its_mark(&UncertaintyStatement::new(parts).unwrap());
        assert!(!made(parts.clone()), "it names no kernel");
        parts.kernel_manifest = Some(bind_release_manifest(&Own, &Own).unwrap().manifest_digest());
        assert!(made(parts.clone()));
        parts.marks = vec![Mark::KernelUnreleased];
        assert!(!made(parts));
    }

    /// The program is told from another by the sources of every crate that calculates, on every platform alike.
    #[test]
    fn the_sources_of_the_program_have_its_crates() {
        let crates: Vec<&str> = env!("FID_CRATES").split(' ').collect();
        for name in ["crates/fid-scan-thk", "crates/fid-scan-cmp", "crates/fid-kernel", "crates/fid-ctrl-acl"] {
            assert!(crates.contains(&name), "{name}: {crates:?}");
        }
        let text =
            "[dependencies]\na = { path = \"../a\" }\n[target.'cfg(windows)'.dependencies]\nb = { path = \"../b\" }\n\
                    [dev-dependencies]\nc = { path = \"../c\" }\n[build-dependencies]\nd = { path = \"../d\" }\n";
        assert_eq!(dependencies::anywhere(text), ["../a", "../b"]);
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
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let root = root.canonicalize().unwrap();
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
            .map(|p| std::path::Path::new(&p).canonicalize().unwrap())
            .map(|p| p.strip_prefix(&root).unwrap().to_str().unwrap().replace('\\', "/"))
            .collect();
        cargo.sort();
        cargo.dedup();
        assert_eq!(env!("FID_KERNEL_CRATES").split(' ').collect::<Vec<_>>(), cargo);
    }
}
