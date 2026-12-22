//! `fid-capture-video`: video segments of what a viewport showed (spec node
//! `VIZ.CAPTURE.VIDEO`). Viewer layer.
//!
//! - [`encode`]: what an encoder of timestamped RGBA frames has to do (`VIZ.CAPTURE.VIDEO.ENCODE`).
//!   This workspace has no encoder; see decision D-073.
//! - [`pipe`]: cutting a recording into segments of about ten seconds and their manifests
//!   (`VIZ.CAPTURE.VIDEO.PIPE`).
//! - [`file`]: checking a finished file that `tools/video-encode` made (D-073).
//!
//! Nothing here opens a file, a socket or a clock.

#![deny(clippy::todo, clippy::unimplemented, clippy::unreachable)]

pub mod encode;
pub mod file;
pub mod pipe;
