//! Display-only, fixed-depth octree. A discarded point has k better neighbours in
//! its leaf, so it cannot win in any ancestor's bottom-k sample.
use crate::{
    CellCode, Channel, ChannelSet, ChunkCache, ChunkManifest, ChunkStore, ChunkStream, Grid, OocError, Provenance,
    StreamConfig, MAX_DEPTH,
};
use fid_geo_types::Aabb;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::AtomicBool;

mod source;
pub use source::DisplaySource;

const DEPTH: u8 = 5;
const BAD: OocError = OocError::InvalidParams { what: "lod" };
#[derive(Clone, Copy, Debug)]
pub struct LodParams {
    pub seed: u64,
    pub node_budget: usize,
}
impl Default for LodParams {
    fn default() -> Self {
        Self { seed: 0, node_budget: 64 }
    }
}

/// A display sample has no measurement trait or geometry conversion.
///
/// Stable Rust does not check the error code of a `compile_fail` example. So each of the two has
/// a control that compiles and differs from it only in the last line.
///
/// ```
/// fn measure(_: impl fid_geo_types::PointSource) {}
/// let points = fid_geo_ooc::lod::LodPoints::default();
/// let _ = |source: fid_geo_ooc::ChunkStream<'_>| measure(source);
/// ```
///
/// ```compile_fail,E0277
/// fn measure(_: impl fid_geo_types::PointSource) {}
/// let points = fid_geo_ooc::lod::LodPoints::default();
/// measure(points);
/// ```
///
/// ```
/// fn element<T: Into<fid_geo_types::GeometryElement>>(_: T) {}
/// let points = fid_geo_ooc::lod::LodPoints::default();
/// let _ = |other: fid_geo_types::GeometryElement| element(other);
/// ```
///
/// ```compile_fail,E0277
/// fn element<T: Into<fid_geo_types::GeometryElement>>(_: T) {}
/// let points = fid_geo_ooc::lod::LodPoints::default();
/// element(points);
/// ```
#[derive(Default, Clone, Debug, PartialEq)]
pub struct LodPoints {
    pub original_index: Vec<u64>,
    pub xyz: Vec<[f64; 3]>,
    pub colour: Option<Vec<[u8; 3]>>,
    pub intensity: Option<Vec<f32>>,
}
#[derive(Clone, Copy, Debug)]
struct Point {
    index: u64,
    xyz: [f64; 3],
    colour: [u8; 3],
    intensity: f32,
}
type Sample = BTreeMap<u64, Point>;
#[derive(Debug)]
pub struct Lod {
    nodes: BTreeMap<CellCode, Sample>,
    channels: ChannelSet,
}

fn rank(seed: u64, index: u64) -> u64 {
    let mut z = (seed ^ index).wrapping_add(0x9e3779b97f4a7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
    z ^ (z >> 31)
}
fn retain(sample: &mut Sample, key: u64, p: Point, limit: usize) {
    if sample.len() >= limit {
        if sample.last_key_value().is_some_and(|(k, _)| *k <= key) {
            return;
        }
        sample.pop_last();
    }
    sample.insert(key, p);
}
fn channels(m: &ChunkManifest) -> ChannelSet {
    [Channel::Colour, Channel::Intensity]
        .into_iter()
        .filter(|c| m.channels.contains(*c))
        .fold(ChannelSet::EMPTY, ChannelSet::with)
}

/// TrustedWriter is reserved for freshly produced manifests. A manifest read
/// from disk needs an integrity pass before its spatial traversal.
pub fn build_lod(
    m: &ChunkManifest,
    store: &dyn ChunkStore,
    cache: &ChunkCache,
    params: LodParams,
    provenance: Provenance,
    cancel: Option<&AtomicBool>,
) -> Result<Lod, OocError> {
    if params.node_budget == 0 || params.node_budget > 65536 {
        return Err(BAD);
    }
    let grid = Grid::new(&m.aabb)?;
    let channels = channels(m);
    let mut stream =
        ChunkStream::new(m, store, cache, cancel, StreamConfig { channels, ..Default::default() }, provenance)?;
    stream.verify()?;
    let mut level = BTreeMap::new();
    while let Some(block) = stream.next_stream_block() {
        let b = block?;
        for (i, index) in b.original_index.into_iter().enumerate() {
            let xyz = [b.x[i], b.y[i], b.z[i]];
            let cell = CellCode::new(DEPTH, grid.morton(xyz) >> (3 * (MAX_DEPTH - DEPTH))).ok_or(BAD)?;
            let colour = b.attrs.colour.as_ref().map_or([0; 3], |c| c[i]);
            let intensity = b.attrs.intensity.as_ref().map_or(0., |c| c[i]);
            retain(
                level.entry(cell).or_default(),
                rank(params.seed, index),
                Point { index, xyz, colour, intensity },
                params.node_budget,
            );
        }
    }
    let mut nodes = BTreeMap::new();
    for _ in 0..DEPTH {
        let mut parents = BTreeMap::new();
        for (cell, sample) in level {
            if cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed)) {
                return Err(OocError::Cancelled);
            }
            let parent = CellCode::from_raw(cell.raw() >> 3).ok_or(BAD)?;
            let selected = parents.entry(parent).or_default();
            for (&key, &pt) in &sample {
                retain(selected, key, pt, params.node_budget);
            }
            nodes.insert(cell, sample);
        }
        level = parents;
    }
    nodes.append(&mut level);
    Ok(Lod { nodes, channels })
}

impl Lod {
    /// The display renderer can request one cell without rescanning the
    /// complete octree. No measurement interfaces are exposed by the sample.
    pub fn display_count(&self, cell: CellCode) -> Option<usize> {
        self.nodes.get(&cell).map(Sample::len)
    }
    pub fn display_sample(&self, cell: CellCode) -> Option<LodPoints> {
        let sample = self.nodes.get(&cell)?;
        Some(LodPoints {
            original_index: sample.values().map(|p| p.index).collect(),
            xyz: sample.values().map(|p| p.xyz).collect(),
            colour: self.channels.contains(Channel::Colour).then(|| sample.values().map(|p| p.colour).collect()),
            intensity: self
                .channels
                .contains(Channel::Intensity)
                .then(|| sample.values().map(|p| p.intensity).collect()),
        })
    }
    /// CellCode order starts with the sentinel bit, hence by depth, then Morton code.
    pub fn lod_query(&self, region: &Aabb, max_points: usize) -> LodPoints {
        let mut result = LodPoints {
            colour: self.channels.contains(Channel::Colour).then(Vec::new),
            intensity: self.channels.contains(Channel::Intensity).then(Vec::new),
            ..Default::default()
        };
        let mut seen = BTreeSet::new();
        for p in self.nodes.values().flat_map(|sample| sample.values()) {
            if seen.len() >= max_points {
                break;
            }
            if (0..3).any(|k| p.xyz[k] < region.min()[k] || p.xyz[k] > region.max()[k]) || !seen.insert(p.index) {
                continue;
            }
            result.original_index.push(p.index);
            result.xyz.push(p.xyz);
            if let Some(c) = &mut result.colour {
                c.push(p.colour);
            }
            if let Some(c) = &mut result.intensity {
                c.push(p.intensity);
            }
        }
        result
    }
    /// Node count, stored representatives (including parent samples), encoded bytes.
    pub fn stats(&self) -> (usize, usize, u64) {
        let count: usize = self.nodes.values().map(Sample::len).sum();
        (self.nodes.len(), count, (count as u64) * 47)
    }
}
#[cfg(feature = "store")]
mod disk;
#[cfg(feature = "store")]
pub use disk::{cache_key, cached_lod};
