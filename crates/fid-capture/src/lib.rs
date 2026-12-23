//! `fid-capture`: screenshots, recordings and their governance (spec domain `VIZ.CAPTURE`).
//! Viewer layer.
//!
//! - [`rec::policy`]: the org recording-policy settings and the fail-closed evaluation every
//!   capture medium asks before it captures anything (`VIZ.CAPTURE.REC.POLICY`).
//! - [`shot`]: one still through the headless renderer, and its PNG form.
//! - [`anim`]: turntable and view-path cameras and the frame-sequence manifest
//!   (`VIZ.CAPTURE.ANIM`).
//! - [`export`]: file names of exported media (`VIZ.CAPTURE.EXPORT`).
//! - [`track`]: the sampled view states of a recording (`VIZ.CAPTURE.TRACK.SAMPLE`).
//! - [`verify`]: stored media against the digests in the journal (`VIZ.CAPTURE.VIDEO.VERIFY`).
//!
//! Nothing in this crate sends anything off the machine (CONSTITUTION §3.1).

#![deny(clippy::todo, clippy::unimplemented, clippy::unreachable)]

pub mod anim;
pub mod export;
pub mod rec;
pub mod shot;
pub mod track;
pub mod verify;
