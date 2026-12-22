//! `fid-install`: what an installation consists of (spec domain `PLAT.DEPLOY`). Layer `services`
//! in `layers.toml`.
//!
//! - [`install_manifest`]: the offline bundle listing and install manifest formats, their readers
//!   and writers, and the bundle check (`PLAT.DEPLOY.OFFLINE.BUNDLE`). Moved unchanged from
//!   `fid-platform`, a `tool` crate no other crate may depend on, and re-exported there: the
//!   package builders (`ECO.REL.PKG`), `fid doctor` (`PLAT.DOCTOR.HOSTCHK.INSTALL`) and the
//!   offline updater (`PLAT.DEPLOY.UPDATE`) read and write the same format.

#![forbid(unsafe_code)]

pub mod install_manifest;
