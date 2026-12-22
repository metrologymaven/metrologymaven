//! `fid-capture-video`: video segments of what a viewport showed (spec node
//! `VIZ.CAPTURE.VIDEO`). Viewer layer.
//!
//! - [`encode`]: timestamped RGBA frames to one self-contained AV1 segment in WebM
//!   (`VIZ.CAPTURE.VIDEO.ENCODE`), determinism class N.
//! - [`pipe`]: cutting a recording into segments of about ten seconds and their manifests
//!   (`VIZ.CAPTURE.VIDEO.PIPE`; the threaded queue is not built yet).
//! - [`webm`]: the clean-room WebM writer it uses.
//!
//! Nothing here opens a file, a socket or a clock.

#![deny(clippy::todo, clippy::unimplemented, clippy::unreachable)]

pub mod encode;
pub mod pipe;
pub mod webm;
