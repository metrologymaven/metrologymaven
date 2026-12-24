//! Out-of-core billion-point streaming bridge (`fid-ooc-stream`):
//!
//! 1. **Bounded-memory streaming ingest ([`ingest`]):** Streams LAS (`fid-io-las`, fail-closed
//!    `QuantPlan` single-rounding decode) and ASTM E57 (`fid-io-e57`, default-namespace isolation,
//!    `cartesianInvalidState` filtering, validated Hamilton quaternion `scan.pose` transform)
//!    directly into `fid-geo-ooc::ChunkWriter` + `fid-store::BlobStore` without materializing the
//!    full point cloud in memory.
//! 2. **Display-only view-frustum LOD page streamer ([`streamer`]):** Builds an octree display
//!    hierarchy from `fid-geo-ooc::lod::DisplaySource` implementing `fid-render::lod::trav::ChunkHierarchy`,
//!    drives `fid-render::lod::trav::traverse` on every camera frame, and enforces a strict bounded-RAM
//!    LRU residency cache (`resident_bytes <= budget_bytes` and per-frame upload budget) while
//!    exposing `DisplaySource` layout/loaders for live GPU `fid-render::lod::cache::Cache`.
//! 3. **`CONSTITUTION C1` separation:** Display pages ([`ResidentPage`]) carry no `PointSource` or
//!    geometry conversion traits; full-resolution metrology queries (`knn`, `radius`, `in_box`) execute
//!    exclusively through [`FullResMetroQuery`] over verified out-of-core chunks (`ChunkedIndex`).
//!
//! Strictly `#![forbid(unsafe_code)]`, deterministic (`BTreeMap`/`BTreeSet` only), zero panics.

#![forbid(unsafe_code)]

pub mod error;
pub mod ingest;
pub mod streamer;

pub use error::OocStreamError;
pub use ingest::{
    open_disk_blob_store, stream_e57_file_to_ooc, stream_e57_to_ooc, stream_las_file_to_ooc, stream_las_to_ooc,
    OocIngestConfig, OocIngestResult,
};
pub use streamer::{
    FullResMetroQuery, OocPageStreamer, OocStreamHierarchy, ResidentPage, StreamFrame, StreamerConfig,
    DEFAULT_PAGE_CACHE_BUDGET_BYTES, DEFAULT_PER_FRAME_UPLOAD_BYTES, MAX_PAGE_CACHE_BUDGET_BYTES,
};
