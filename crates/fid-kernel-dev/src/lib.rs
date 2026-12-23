//! The name of the sources of a kernel that has not been released. Spec node `KRN.MAN.ASM`, D-128.
//!
//! An entry records it for such a kernel. It is never the core digest of a release and never attached to the table of
//! `fid-kernel`, so whoever needs a released kernel gets none. `build.rs` makes it from the bytes of the kernel's
//! crates, `Cargo.lock` and `kernel-build`, the same on every machine. It names the sources and does not prove which
//! compiler built them.
//!
//! This crate is beside the kernel: a crate of the kernel has no build script, because the implementation digests of a
//! release (`KRN.MAN.MANI.IMPL`) are over files and cannot see what a script makes.

use fid_types::{Digest, TypesError};

/// The name of the kernel that this build has, where it is not a release (`fid_kernel::identity`).
///
/// # Errors
///
/// None in a program that was built by `build.rs`.
pub fn development_core() -> Result<Digest, TypesError> {
    Digest::parse(env!("FID_DEVELOPMENT_CORE"))
}
