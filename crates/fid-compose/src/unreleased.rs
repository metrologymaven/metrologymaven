//! The kernel of a program that has not been released (D-108).
//!
//! No released manifest names this kernel. For uncertainty models the program then uses what its build says of
//! it: a manifest with the algorithms of the table, the digests of their spec cards, and one digest of the
//! sources of every crate that the kernel is made of. `build.rs` makes that digest, so it comes from no file and
//! no parameter at run time, and there is no way to turn off the mark `kernel_unreleased`.
//!
//! **One digest for all algorithms.** The implementation digests of a release (`KRN.MAN.MANI.IMPL`) say which
//! algorithm changed. They are made by a tool that a crate of this layer cannot build with, so here a change of
//! any kernel source changes the digest of every algorithm. That is stricter, and the manifest says so in its
//! name.
//!
//! This manifest is in no release and is not written anywhere. What a release records and this does not know
//! (reference data, self-tests, the replay runtime) is the digest of a text that says so.

use fid_canon::digest_bytes;
use fid_kci::manifest::{AlgorithmEntry, ManifestCore, NativeGate, ReplayRuntime};
use fid_kci::{
    parse_card, AlgorithmId, AlgorithmTable, CardRegistry, KernelCall, KernelError, KernelManifest, KernelResult,
};
use fid_types::Digest;
use fid_unc::model_store::{ReleaseManifestSource, RunningKernel};
use std::sync::OnceLock;

/// Name of the manifest: not a release, and one digest of all kernel sources for each algorithm.
pub const NAME: &str = "fid-kernel-unreleased-one-source-digest";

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
