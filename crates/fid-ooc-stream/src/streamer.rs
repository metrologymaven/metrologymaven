//! Display-only view-frustum LOD page streamer (`fid-render::lod`) + `CONSTITUTION C1`
//! full-resolution out-of-core metrology query facade (`fid-geo-ooc::ChunkedIndex`).

#![forbid(unsafe_code)]

use crate::error::OocStreamError;
use fid_geo_index::Neighbour;
use fid_geo_ooc::lod::{build_lod, DisplaySource, LodParams};
use fid_geo_ooc::{ChunkCache, ChunkManifest, ChunkStore, ChunkedIndex, Provenance, QueryConfig, QueryStats};
use fid_geo_types::Aabb;
use fid_render::lod::trav::{traverse, Bounds, ChunkHierarchy, Cut, Id, Node};
use fid_view_state::state::ViewState;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::AtomicBool;

/// Default resident page cache memory budget (128 MiB).
pub const DEFAULT_PAGE_CACHE_BUDGET_BYTES: u64 = 128 * 1024 * 1024;
/// Default per-frame upload budget (16 MiB).
pub const DEFAULT_PER_FRAME_UPLOAD_BYTES: u64 = 16 * 1024 * 1024;
/// Hard ceiling for the display page cache budget (512 MiB).
pub const MAX_PAGE_CACHE_BUDGET_BYTES: u64 = 512 * 1024 * 1024;

/// Bytes accounted per resident display point (`[f64; 3]` = 24 B + `u64` original index = 8 B).
const BYTES_PER_DISPLAY_POINT: u64 = 32;
/// Fixed per-page metadata overhead accounted against the cache budget.
const PAGE_OVERHEAD_BYTES: u64 = 128;

/// Configuration for [`OocPageStreamer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamerConfig {
    /// Maximum resident display page memory in bytes (must be `> 0` and `<= 512 MiB`).
    pub budget_bytes: u64,
    /// Maximum page bytes uploaded from the `ChunkStore` in a single frame.
    pub per_frame_upload_bytes: u64,
    /// Maximum point count displayed per frame (`fid_render::lod::trav::traverse`).
    pub point_budget: u64,
}

impl Default for StreamerConfig {
    fn default() -> Self {
        Self {
            budget_bytes: DEFAULT_PAGE_CACHE_BUDGET_BYTES,
            per_frame_upload_bytes: DEFAULT_PER_FRAME_UPLOAD_BYTES,
            point_budget: 2_000_000,
        }
    }
}

/// One resident display-only LOD page.
///
/// Strictly display-only (`CONSTITUTION C1`): never implements `fid_geo_types::PointSource`
/// and cannot be passed to measurement/fitting kernels.
///
/// ```compile_fail,E0277
/// fn measure(_: impl fid_geo_types::PointSource) {}
/// fn bad(p: fid_ooc_stream::ResidentPage) { measure(p); }
/// ```
#[derive(Debug, Clone)]
pub struct ResidentPage {
    points: Vec<[f64; 3]>,
    original_indices: Vec<u64>,
    bytes: u64,
    last_used_frame: u64,
}

impl ResidentPage {
    /// Display coordinates for rendering only.
    pub fn display_points(&self) -> &[[f64; 3]] {
        &self.points
    }

    /// Original cloud point indices for picking/highlighting only.
    pub fn original_indices(&self) -> &[u64] {
        &self.original_indices
    }

    /// Accounted memory size in bytes.
    pub const fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Last frame index in which this page was drawn or loaded.
    pub const fn last_used_frame(&self) -> u64 {
        self.last_used_frame
    }
}

/// Deterministic `ChunkHierarchy` built from `fid-geo-ooc::lod::DisplaySource::layout()`.
#[derive(Debug, Clone)]
pub struct OocStreamHierarchy {
    nodes: BTreeMap<Id, Node>,
    total: u64,
    region: Bounds,
}

impl ChunkHierarchy for OocStreamHierarchy {
    fn root(&self) -> Id {
        0
    }

    fn node(&self, id: Id) -> Option<&Node> {
        self.nodes.get(&id)
    }

    fn total(&self) -> u64 {
        self.total
    }
}

impl OocStreamHierarchy {
    /// Constructs a validated Morton octree hierarchy matching `fid_render::lod::cache::Cache::new`.
    pub fn from_layout(region: Bounds, total: u64, layout: &BTreeMap<Id, u64>) -> Result<Self, OocStreamError> {
        if !layout.contains_key(&0) {
            return Err(OocStreamError::Lod("LOD layout missing pinned root node 0".to_string()));
        }
        if !region[0].iter().chain(&region[1]).all(|v| v.is_finite()) {
            return Err(OocStreamError::Lod("LOD hierarchy region contains non-finite bounds".to_string()));
        }
        for k in 0..3 {
            if region[0][k] > region[1][k] {
                return Err(OocStreamError::Lod(format!("LOD hierarchy region inverted on axis {k}")));
            }
        }
        if !box_diagonal(region).is_finite() {
            return Err(OocStreamError::Lod("LOD hierarchy region diagonal overflows binary64".to_string()));
        }
        let mut nodes: BTreeMap<Id, Node> = BTreeMap::new();
        for (&id, &points) in layout {
            if points == 0 || points > total {
                return Err(OocStreamError::Lod(format!(
                    "invalid point count {points} (total {total}) for LOD node {id}"
                )));
            }
            let b = if id == 0 {
                region
            } else {
                let mut parent = id >> 3;
                while parent > 0 && !nodes.contains_key(&parent) {
                    parent >>= 3;
                }
                let pnode = nodes
                    .get_mut(&parent)
                    .ok_or_else(|| OocStreamError::Lod(format!("missing ancestor for LOD node {id}")))?;
                pnode.children.push(id);
                pnode.error_m = box_diagonal(pnode.bounds);
                morton_bounds(region, id)?
            };
            nodes.insert(id, Node { bounds: b, error_m: 0.0, points, children: Vec::new(), resident: false });
        }
        Ok(Self { nodes, total, region })
    }

    /// World-space bounding box of the root node.
    pub const fn region(&self) -> Bounds {
        self.region
    }

    /// Number of nodes (internal LOD summaries + full-resolution leaves).
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    fn set_resident(&mut self, id: Id, resident: bool) {
        if let Some(n) = self.nodes.get_mut(&id) {
            n.resident = resident;
        }
    }
}

fn box_diagonal([a, b]: Bounds) -> f64 {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let dz = b[2] - a[2];
    (dx * dx + dy * dy + dz * dz).sqrt()
}

fn child_bounds(mut bounds: Bounds, octant: usize) -> Bounds {
    for k in 0..3 {
        let mid = bounds[0][k] * 0.5 + bounds[1][k] * 0.5;
        bounds[1 - ((octant >> k) & 1)][k] = mid;
    }
    bounds
}

fn morton_bounds(mut region: Bounds, code: Id) -> Result<Bounds, OocStreamError> {
    if code == 0 {
        return Ok(region);
    }
    let bit = 63 - code.leading_zeros();
    if !bit.is_multiple_of(3) {
        return Err(OocStreamError::Lod(format!("malformed Morton cell code {code:#x}")));
    }
    for i in (0..bit / 3).rev() {
        region = child_bounds(region, ((code >> (3 * i)) & 7) as usize);
    }
    Ok(region)
}

/// Telemetry and cut produced by one [`OocPageStreamer::step_frame`] call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamFrame {
    /// Deterministic zero-overlap `fid-render::lod::trav` cut for this frame.
    pub cut: Cut,
    /// Page IDs loaded from `DisplaySource` during this frame.
    pub uploaded_pages: Vec<Id>,
    /// Bytes loaded during this frame (strictly `<= per_frame_upload_bytes`).
    pub uploaded_bytes: u64,
    /// LRU pages evicted during this frame to keep resident memory strictly `<= budget_bytes`.
    pub evicted_pages: Vec<Id>,
    /// Requested pages that failed integrity checks or exceed `min(per_frame_upload_bytes, budget_bytes - root_bytes)`.
    pub unavailable_pages: Vec<Id>,
    /// Total resident pages at end of frame (always `>= 1` because root `0` is pinned).
    pub resident_pages: usize,
    /// Total accounted resident bytes at end of frame (strictly `<= budget_bytes`).
    pub resident_bytes: u64,
    /// Cumulative draw-cut hits.
    pub cache_hits: u64,
    /// Cumulative page load requests (excluding permanently memoized `failed` IDs).
    pub cache_misses: u64,
}

/// Bounded-memory view-frustum LOD page streamer bridging `fid-geo-ooc` -> `fid-render::lod`.
pub struct OocPageStreamer<S: ChunkStore> {
    source: DisplaySource<S>,
    layout: BTreeMap<Id, u64>,
    hierarchy: OocStreamHierarchy,
    cfg: StreamerConfig,
    root_bytes: u64,
    resident: BTreeMap<Id, ResidentPage>,
    failed: BTreeSet<Id>,
    resident_bytes: u64,
    frame: u64,
    cache_hits: u64,
    cache_misses: u64,
}

impl<S: ChunkStore> OocPageStreamer<S> {
    /// Builds the display-only LOD hierarchy (`fid-geo-ooc::lod::build_lod`), creates
    /// `DisplaySource`, pins root node `0`, and enforces `cfg.budget_bytes <= 512 MiB`.
    pub fn from_manifest(
        manifest: &ChunkManifest,
        store: S,
        lod_params: LodParams,
        ooc_cache_budget: u64,
        cfg: StreamerConfig,
        cancel: Option<&AtomicBool>,
    ) -> Result<Self, OocStreamError> {
        if cfg.budget_bytes == 0 || cfg.budget_bytes > MAX_PAGE_CACHE_BUDGET_BYTES {
            return Err(OocStreamError::Config(format!(
                "page cache budget {} out of range (1..={MAX_PAGE_CACHE_BUDGET_BYTES})",
                cfg.budget_bytes
            )));
        }
        if cfg.per_frame_upload_bytes == 0 || cfg.point_budget == 0 {
            return Err(OocStreamError::Config("per_frame_upload_bytes and point_budget must be non-zero".to_string()));
        }
        manifest.validate()?;
        let ooc_cache = ChunkCache::new(ooc_cache_budget.max(1024 * 1024));
        let lod = build_lod(manifest, &store, &ooc_cache, lod_params, Provenance::Untrusted, cancel)?;
        let source = DisplaySource::new(manifest, lod, store)?;
        let layout = source.layout();
        let region = [manifest.aabb.min(), manifest.aabb.max()];
        let mut hierarchy = OocStreamHierarchy::from_layout(region, manifest.n_points, &layout)?;

        let (root_pts, root_idx) = source
            .load(0)
            .ok_or_else(|| OocStreamError::Lod("failed to load pinned root display sample 0".to_string()))?;
        let root_count = root_pts.len() as u64;
        if root_pts.len() != root_idx.len()
            || layout.get(&0).copied() != Some(root_count)
            || root_idx.iter().any(|&i| i >= manifest.n_points)
        {
            return Err(OocStreamError::Lod("pinned root display sample 0 failed integrity check".to_string()));
        }
        if root_count > cfg.point_budget {
            return Err(OocStreamError::Config(format!(
                "pinned root sample ({root_count} pts) exceeds point_budget ({})",
                cfg.point_budget
            )));
        }
        let root_bytes = page_cost(root_count);
        if root_bytes > cfg.budget_bytes {
            return Err(OocStreamError::Config(format!(
                "pinned root page ({root_bytes} B) exceeds budget_bytes ({})",
                cfg.budget_bytes
            )));
        }

        let mut resident = BTreeMap::new();
        resident.insert(
            0,
            ResidentPage { points: root_pts, original_indices: root_idx, bytes: root_bytes, last_used_frame: 0 },
        );
        hierarchy.set_resident(0, true);

        Ok(Self {
            source,
            layout,
            hierarchy,
            cfg,
            root_bytes,
            resident,
            failed: BTreeSet::new(),
            resident_bytes: root_bytes,
            frame: 0,
            cache_hits: 0,
            cache_misses: 0,
        })
    }

    /// Runs one deterministic view-frustum traversal (`fid-render::lod::trav::traverse`) and
    /// bounded-LRU page upload/eviction step.
    ///
    /// Note on peak memory: LRU eviction runs prior to materializing each requested page so
    /// accounted resident memory never exceeds `budget_bytes` even transiently; if a requested
    /// page fails integrity verification on its first miss, it is memoized in `failed` so no
    /// future frame will evict or retry it.
    pub fn step_frame(&mut self, view: &ViewState) -> Result<StreamFrame, OocStreamError> {
        self.frame = self.frame.saturating_add(1);
        let cut = traverse(&self.hierarchy, view, self.cfg.point_budget)
            .map_err(|e| OocStreamError::Lod(format!("LOD traversal failed: {e:?}")))?;

        let mut protected = BTreeSet::new();
        protected.insert(0u64);
        for &id in &cut.draw {
            protected.insert(id);
            if let Some(page) = self.resident.get_mut(&id) {
                page.last_used_frame = self.frame;
                self.cache_hits = self.cache_hits.saturating_add(1);
            }
        }

        let mut uploaded_pages = Vec::new();
        let mut uploaded_bytes = 0u64;
        let mut evicted_pages = Vec::new();
        let mut unavailable_pages = Vec::new();
        // Matching `fid-render::lod::cache::Cache::update`: any single page exceeding either the
        // per-frame upload cap or the non-root usable cache capacity can never be installed.
        let usable_budget = self.cfg.budget_bytes.saturating_sub(self.root_bytes);
        let max_installable = self.cfg.per_frame_upload_bytes.min(usable_budget);

        for &id in &cut.request {
            if self.resident.contains_key(&id) {
                continue;
            }
            if self.failed.contains(&id) {
                unavailable_pages.push(id);
                continue;
            }
            self.cache_misses = self.cache_misses.saturating_add(1);
            let Some(&expected_pts) = self.layout.get(&id) else {
                self.failed.insert(id);
                unavailable_pages.push(id);
                continue;
            };
            let est_cost = page_cost(expected_pts);
            if est_cost > max_installable {
                self.failed.insert(id);
                unavailable_pages.push(id);
                continue;
            }
            if uploaded_bytes.saturating_add(est_cost) > self.cfg.per_frame_upload_bytes {
                break;
            }

            // Ensure room inside `cfg.budget_bytes` before materializing the new page.
            if !self.make_room(est_cost, &protected, &mut evicted_pages) {
                unavailable_pages.push(id);
                continue;
            }

            let total_pts = self.hierarchy.total();
            match self.source.load(id) {
                Some((pts, indices))
                    if pts.len() as u64 == expected_pts
                        && pts.len() == indices.len()
                        && indices.iter().all(|&i| i < total_pts) =>
                {
                    let actual_cost = page_cost(pts.len() as u64);
                    if self.resident_bytes.saturating_add(actual_cost) > self.cfg.budget_bytes
                        && !self.make_room(actual_cost, &protected, &mut evicted_pages)
                    {
                        unavailable_pages.push(id);
                        continue;
                    }
                    self.resident.insert(
                        id,
                        ResidentPage {
                            points: pts,
                            original_indices: indices,
                            bytes: actual_cost,
                            last_used_frame: self.frame,
                        },
                    );
                    self.resident_bytes = self.resident_bytes.saturating_add(actual_cost);
                    self.hierarchy.set_resident(id, true);
                    protected.insert(id);
                    uploaded_pages.push(id);
                    uploaded_bytes = uploaded_bytes.saturating_add(actual_cost);
                }
                _ => {
                    self.failed.insert(id);
                    unavailable_pages.push(id);
                }
            }
        }

        Ok(StreamFrame {
            cut,
            uploaded_pages,
            uploaded_bytes,
            evicted_pages,
            unavailable_pages,
            resident_pages: self.resident.len(),
            resident_bytes: self.resident_bytes,
            cache_hits: self.cache_hits,
            cache_misses: self.cache_misses,
        })
    }

    fn make_room(&mut self, needed: u64, protected: &BTreeSet<Id>, evicted: &mut Vec<Id>) -> bool {
        let protected_bytes: u64 = self
            .resident
            .iter()
            .filter(|(id, _)| protected.contains(id))
            .map(|(_, p)| p.bytes)
            .fold(0u64, u64::saturating_add);
        if protected_bytes.saturating_add(needed) > self.cfg.budget_bytes {
            return false;
        }
        while self.resident_bytes.saturating_add(needed) > self.cfg.budget_bytes {
            let victim = self
                .resident
                .iter()
                .filter(|(id, _)| !protected.contains(id))
                .min_by_key(|(id, p)| (p.last_used_frame, **id))
                .map(|(&id, _)| id);
            let Some(vid) = victim else {
                return false;
            };
            if let Some(removed) = self.resident.remove(&vid) {
                self.resident_bytes = self.resident_bytes.saturating_sub(removed.bytes);
                self.hierarchy.set_resident(vid, false);
                evicted.push(vid);
            }
        }
        true
    }

    /// Returns a resident display-only page for presentation rendering (`C1` safe).
    pub fn resident_page(&self, id: Id) -> Option<&ResidentPage> {
        self.resident.get(&id)
    }

    /// Active display hierarchy (compatible with `fid_render::lod::trav::ChunkHierarchy`).
    pub fn hierarchy(&self) -> &OocStreamHierarchy {
        &self.hierarchy
    }

    /// Morton layout map ready for `fid_render::lod::cache::Cache::new`.
    pub fn layout(&self) -> &BTreeMap<Id, u64> {
        &self.layout
    }

    /// Underlying `DisplaySource` for GPU cache wiring.
    pub fn display_source(&self) -> &DisplaySource<S> {
        &self.source
    }

    /// Current accounted resident display bytes.
    pub const fn resident_bytes(&self) -> u64 {
        self.resident_bytes
    }

    /// Permanently failed/uninstallable page IDs memoized so future frames do not thrash.
    pub fn failed_pages(&self) -> &BTreeSet<Id> {
        &self.failed
    }

    /// Active streamer configuration.
    pub const fn config(&self) -> StreamerConfig {
        self.cfg
    }
}

const fn page_cost(point_count: u64) -> u64 {
    point_count.saturating_mul(BYTES_PER_DISPLAY_POINT).saturating_add(PAGE_OVERHEAD_BYTES)
}

/// `CONSTITUTION C1` full-resolution out-of-core metrology query runner (`fid-geo-ooc::ChunkedIndex`).
///
/// Separate from [`OocPageStreamer`] so exact k-NN, radius, and box queries ALWAYS execute over
/// cryptographically verified full-resolution chunks rather than display-only LOD samples.
pub struct FullResMetroQuery<'a, S: ChunkStore> {
    index: ChunkedIndex<'a, S>,
}

impl<'a, S: ChunkStore> FullResMetroQuery<'a, S> {
    /// Opens and cryptographically verifies every chunk in `manifest` under `cache` before queries.
    pub fn open_verified(
        manifest: &'a ChunkManifest,
        store: &'a S,
        cache: &'a ChunkCache,
        index_budget_bytes: u64,
    ) -> Result<Self, OocStreamError> {
        let cfg = QueryConfig { index_budget: index_budget_bytes };
        let mut index = ChunkedIndex::new(manifest, store, cache, cfg, Provenance::Untrusted)?;
        index.verify()?;
        Ok(Self { index })
    }

    /// Exact full-resolution k-nearest-neighbours query.
    pub fn knn(&self, q: [f64; 3], k: usize) -> Result<Vec<Neighbour>, OocStreamError> {
        Ok(self.index.knn(q, k)?)
    }

    /// Exact full-resolution spherical radius query.
    pub fn radius(&self, q: [f64; 3], r: f64) -> Result<Vec<Neighbour>, OocStreamError> {
        Ok(self.index.radius(q, r)?)
    }

    /// Exact full-resolution axis-aligned box query.
    pub fn in_box(&self, b: &Aabb) -> Result<Vec<u64>, OocStreamError> {
        Ok(self.index.in_box(b)?)
    }

    /// Out-of-core index statistics.
    pub fn stats(&self) -> QueryStats {
        self.index.stats()
    }
}
