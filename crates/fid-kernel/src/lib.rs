//! Kernel assembly (spec node `KRN.MAN.ASM`): the table of algorithms that can be called by ID.
//!
//! Each kernel crate has its algorithms as Rust functions with typed arguments. A call that is
//! recorded, repeated elsewhere or run in the WASM reference artifact has bytes instead: an
//! algorithm ID, parameter bytes and input bytes with their digests ([`fid_kci::KernelCall`]).
//! This crate joins the two. [`table`] gives the one [`AlgorithmTable`] of the kernel, and
//! [`points`] and [`params`] define the bytes.
//!
//! # What is registered
//!
//! The fits of `fid-fit` that need nothing but the fit parameters ([`fits::FITS`]): all least-squares
//! fits, the minimum-zone fits of `KRN.MZ` except the planar Voronoi one, and the smallest
//! circumscribed cylinder. An algorithm is in the table only together with its spec card, and
//! every card of `fid-fit` is either registered or named as not yet registered, with the reason,
//! in `tests/table.rs`.
//!
//! The operators of uncertainty models of `fid-kunc` ([`fid_kunc::contrib::operators`]): the weighted sum of
//! a budget, the thermal deviation and the stylus radius. Their parameters and values have the encodings
//! of `UNC.PROP.MCM.BLOCK`, not those of the fits, and they take no seed.
//!
//! # Rules
//!
//! 1. **One encoding per value.** Bytes that are not exactly what the encoder writes are refused,
//!    so two calls with the same meaning have the same digests. This covers the two zeros too:
//!    `-0.0` is refused on reading, and the encoders write `+0.0` for it.
//! 2. **Every fit parameter is in the bytes.** Defaults of [`fid_fit::contract::FitParams`] are the
//!    business of the caller that makes the bytes. Some fits have further settings, for example
//!    the largest ratio of the axes up to which an ellipse counts as a circle. A call cannot
//!    change them: they belong to the algorithm's version, and `tests/fixed.rs` pins them.
//! 3. **The seed is there exactly if the fit draws random starts** (`seed_required`,
//!    `seed_not_accepted`).
//! 4. **The result is that of the function.** The output is [`fid_fit::contract::encode`] of what
//!    [`fid_fit::contract::Fit::fit`] returns, bit for bit.
//!
//! Determinism D0, KNP-1: no I/O, clock, environment or global state.

pub mod fits;
pub mod params;
pub mod points;

use core::fmt;

use fid_kci::{parse_card, AlgorithmTable, CardError, CardRegistry, KernelAlgorithm, KernelError};
use fid_kunc::contrib::operators::{Operator, OperatorAlgorithm};

/// Why the table could not be put together. It depends on this crate's sources alone, so a test
/// that builds the table once shows that it does not happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssemblyError {
    /// A spec card is malformed, or there are two for one algorithm.
    Card(CardError),
    /// The table refuses an algorithm: an ID twice, or a card that declares another number of
    /// inputs.
    Table(KernelError),
}

impl AssemblyError {
    /// Stable code.
    pub fn code(&self) -> &'static str {
        match self {
            AssemblyError::Card(e) => e.code(),
            AssemblyError::Table(e) => e.code(),
        }
    }
}

impl fmt::Display for AssemblyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AssemblyError::Card(e) => write!(f, "kernel assembly: card: {e}"),
            AssemblyError::Table(e) => write!(f, "kernel assembly: table: {e}"),
        }
    }
}

impl std::error::Error for AssemblyError {}

/// The algorithms of the kernel with their spec cards. It has no manifest core digest: a release
/// build attaches its own ([`AlgorithmTable::with_manifest_core_digest`]).
pub fn table() -> Result<AlgorithmTable, AssemblyError> {
    let mut algorithms: Vec<Box<dyn KernelAlgorithm>> =
        fits::FITS.iter().map(|f| Box::new(*f) as Box<dyn KernelAlgorithm>).collect();
    for operator in Operator::ALL {
        algorithms.push(Box::new(OperatorAlgorithm::new(operator).map_err(AssemblyError::Card)?));
    }
    let ids: Vec<_> = algorithms.iter().map(|a| a.id()).collect();
    let mut cards = Vec::new();
    for text in fid_fit::cards::CARDS.iter().chain(&fid_kunc::cards::CARDS) {
        let card = parse_card(text).map_err(AssemblyError::Card)?;
        if ids.contains(&card.id) {
            cards.push(card);
        }
    }
    let registry = CardRegistry::new(cards).map_err(AssemblyError::Card)?;
    AlgorithmTable::new(algorithms, registry).map_err(AssemblyError::Table)
}
