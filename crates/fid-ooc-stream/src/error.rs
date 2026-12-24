//! Typed error enum for `fid-ooc-stream` (`CONSTITUTION §8`: zero panics).

#![forbid(unsafe_code)]

use std::fmt;

/// Typed failure returned by out-of-core streaming ingest and LOD page streaming.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OocStreamError {
    /// Invalid configuration, budget, or hierarchy parameter.
    Config(String),
    /// Bounded filesystem / symlink / I/O failure.
    Io(String),
    /// Streaming LAS or ASTM E57 decode or validation failure.
    Decode(String),
    /// `fid-geo-ooc` writer, manifest, cache, or LOD failure.
    Ooc(String),
    /// `fid-store` content-addressed blob store failure.
    Store(String),
    /// `fid-render::lod` view-frustum traversal or hierarchy failure.
    Lod(String),
    /// Full-resolution `ChunkedIndex` metrology query failure.
    Query(String),
}

impl OocStreamError {
    /// Stable machine-readable error code.
    pub const fn code(&self) -> &'static str {
        match self {
            OocStreamError::Config(_) => "ooc_stream.config",
            OocStreamError::Io(_) => "ooc_stream.io",
            OocStreamError::Decode(_) => "ooc_stream.decode",
            OocStreamError::Ooc(_) => "ooc_stream.ooc",
            OocStreamError::Store(_) => "ooc_stream.store",
            OocStreamError::Lod(_) => "ooc_stream.lod",
            OocStreamError::Query(_) => "ooc_stream.query",
        }
    }
}

impl fmt::Display for OocStreamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let msg = match self {
            OocStreamError::Config(s)
            | OocStreamError::Io(s)
            | OocStreamError::Decode(s)
            | OocStreamError::Ooc(s)
            | OocStreamError::Store(s)
            | OocStreamError::Lod(s)
            | OocStreamError::Query(s) => s,
        };
        write!(f, "{}: {}", self.code(), msg)
    }
}

impl std::error::Error for OocStreamError {}

impl From<std::io::Error> for OocStreamError {
    fn from(e: std::io::Error) -> Self {
        OocStreamError::Io(e.to_string())
    }
}

impl From<fid_geo_ooc::OocError> for OocStreamError {
    fn from(e: fid_geo_ooc::OocError) -> Self {
        OocStreamError::Ooc(e.to_string())
    }
}

impl From<fid_geo_ooc::QueryError> for OocStreamError {
    fn from(e: fid_geo_ooc::QueryError) -> Self {
        OocStreamError::Query(e.to_string())
    }
}
