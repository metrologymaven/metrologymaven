//! The kernel's WASM reference command (spec node `KRN.MAN.WASM`).
//!
//! Built for `wasm32-wasip1`, the binary reads one canonical [`fid_kci::KernelCall`] on stdin
//! ([`call`]), calls [`fid_kci::evaluate`] with the assembled table and writes the canonical
//! result or error to stdout ([`shim`]). The crate is outside the kernel graph and holds no
//! logic beyond reading, calling and writing. The table is that of `fid-kernel` (spec node
//! `KRN.MAN.ASM`). `stand_in` carries test algorithms that recurse and allocate on demand. With
//! the `test-algorithms` feature they take the place of the kernel's; the reference artifact does
//! not contain them.
//!
//! The table has the manifest core digest of a release build in it, so the module answers the
//! `kernel.manifest.core_digest@1.0.0` query from a compiled-in constant, without reading a file.
//! `fid kernel-call` is the same command inside `fid` (D-090): both are [`shim::serve`].

pub mod call;
pub mod shim;
#[cfg(any(test, feature = "test-algorithms"))]
pub mod stand_in;
