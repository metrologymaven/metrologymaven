//! Store-facing half of the GPU cache. The UI receives a layout and
//! a display-only loader, never a mutable project handle.
use super::{Lod, BAD};
use crate::{blob_address, decode_chunk, CellCode, ChunkEntry, ChunkManifest, ChunkStore, OocError};
use std::collections::BTreeMap;

pub struct DisplaySource<S> {
    leaves: BTreeMap<u64, ChunkEntry>,
    lod: Lod,
    store: S,
}
impl<S: ChunkStore> DisplaySource<S> {
    pub fn new(manifest: &ChunkManifest, lod: Lod, store: S) -> Result<Self, OocError> {
        manifest.validate()?;
        let leaves = manifest.chunks.iter().map(|e| (e.cell.raw(), *e)).collect();
        if lod.display_count(CellCode::from_raw(1).ok_or(BAD)?).is_none() {
            return Err(BAD);
        }
        Ok(Self { leaves, lod, store })
    }
    /// Sorted Morton IDs and display counts. Zero is the pinned root
    /// sample and one can therefore still name a single full-depth leaf.
    pub fn layout(&self) -> BTreeMap<u64, u64> {
        let mut nodes = BTreeMap::new();
        for (&id, e) in &self.leaves {
            for depth in 0..e.cell.depth() {
                let path = id >> (3 * (e.cell.depth() - depth));
                let Some(n) = CellCode::from_raw(path).and_then(|c| self.lod.display_count(c)) else {
                    break;
                };
                nodes.insert(if depth == 0 { 0 } else { path }, n as u64);
            }
            nodes.insert(id, e.count);
        }
        if let Some(n) = CellCode::from_raw(1).and_then(|c| self.lod.display_count(c)) {
            nodes.insert(0, n as u64);
        }
        nodes
    }
    pub fn load(&self, id: u64) -> Option<(Vec<[f64; 3]>, Vec<u64>)> {
        if let Some(e) = self.leaves.get(&id) {
            let bytes = self.store.get_blob(&e.blob, e.bytes).ok()?;
            if bytes.len() as u64 != e.bytes || blob_address(&bytes) != e.blob {
                return None;
            }
            let chunk = decode_chunk(&bytes, e.bytes).ok()?;
            if chunk.cell != e.cell || chunk.len() != e.count {
                return None;
            }
            let points = (0..e.count).map(|i| chunk.points.point(i)).collect::<Option<Vec<_>>>()?;
            Some((points, chunk.index))
        } else {
            let sample = self.lod.display_sample(CellCode::from_raw(id.max(1))?)?;
            Some((sample.xyz, sample.original_index))
        }
    }
}
