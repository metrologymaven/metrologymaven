//! A chunked cloud as the overlap detection reads it (`SCAN.POLY.MULTI.OVLP`, REQ-003): radius
//! queries across chunks (`GEO.OOC.QUERY`) and point attributes through the chunk cache.
//!
//! Points stay in the store and in the cache with its budget. In memory for each point are only
//! the number of its chunk (4 bytes) and the caller's flag for a valid normal.
use fid_geo_index::Neighbour;
use fid_geo_ooc::{ChunkCache, ChunkManifest, ChunkStore, ChunkedIndex, OocError, Provenance, QueryConfig, QueryError};
use fid_geo_types::FrameRef;
use fid_scan_poly::{PolyError, ScanPoint, ScanView};

/// No chunk has this number: [`ChunkedScan::new`] refuses a manifest with that many.
const NOWHERE: u32 = u32::MAX;

fn view_error(e: &OocError) -> PolyError {
    PolyError::View { code: e.code() }
}

fn query_error(e: QueryError) -> PolyError {
    match e {
        QueryError::Index(e) => PolyError::Index(e),
        e => PolyError::View { code: e.code() },
    }
}

/// The chunked [`ScanView`]. Its results are those of `fid_scan_poly::MemoryScan` over the same
/// points and flags. Without a verified manifest it answers nothing: see [`ChunkedScan::verify`].
#[derive(Debug)]
pub struct ChunkedScan<'a, S: ChunkStore> {
    manifest: &'a ChunkManifest,
    store: &'a S,
    cache: &'a ChunkCache,
    index: ChunkedIndex<'a, S>,
    valid: &'a [bool],
    /// The chunk of every point, by original index.
    chunk_of: Vec<u32>,
}

impl<'a, S: ChunkStore> ChunkedScan<'a, S> {
    /// Reads every chunk once. `valid[i]` says whether point `i` has a valid normal, as for
    /// `MemoryScan::new`, with the same refusals. Until [`ChunkedScan::verify`] has
    /// succeeded, a view of an `Untrusted` manifest refuses every point and every query.
    pub fn new(
        manifest: &'a ChunkManifest,
        store: &'a S,
        cache: &'a ChunkCache,
        valid: &'a [bool],
        config: QueryConfig,
        provenance: Provenance,
    ) -> Result<Self, PolyError> {
        if u64::try_from(valid.len()).ok() != Some(manifest.n_points) {
            return Err(PolyError::InvalidParameter { name: "valid", reason: "not one flag per cloud point" });
        }
        let index = ChunkedIndex::new(manifest, store, cache, config, provenance).map_err(query_error)?;
        let any_valid = valid.contains(&true);
        let mut chunk_of = Vec::new();
        chunk_of.try_reserve_exact(valid.len()).map_err(|_| PolyError::Allocation)?;
        chunk_of.resize(valid.len(), NOWHERE);
        for at in 0..manifest.chunks.len() {
            let chunk = cache.get(store, manifest, at).map_err(|e| view_error(&e))?;
            if any_valid && chunk.attrs.normal.is_none() {
                return Err(PolyError::InvalidParameter {
                    name: "cloud.normal",
                    reason: "a point is flagged valid but the cloud has no normals",
                });
            }
            let number = u32::try_from(at).ok().filter(|n| *n != NOWHERE).ok_or(PolyError::Inconsistent)?;
            for &i in &chunk.index {
                let slot = usize::try_from(i).ok().and_then(|i| chunk_of.get_mut(i));
                match slot {
                    Some(slot) if *slot == NOWHERE => *slot = number,
                    _ => return Err(PolyError::Inconsistent),
                }
            }
        }
        if chunk_of.contains(&NOWHERE) {
            return Err(PolyError::Inconsistent);
        }
        Ok(Self { manifest, store, cache, index, valid, chunk_of })
    }

    /// Whether the manifest is trusted by its origin or proven by [`ChunkedScan::verify`].
    pub fn verified(&self) -> bool {
        self.index.verified()
    }

    /// Reads the whole cloud once and proves that the chunks hold every point exactly once, each
    /// in its own cell (`ChunkedIndex::verify`). Returns at once if already verified. After an
    /// error the view stays unverified. It does not compare the cloud with the original digest.
    pub fn verify(&mut self) -> Result<(), PolyError> {
        self.index.verify().map_err(query_error)
    }
}

impl<S: ChunkStore> ScanView for ChunkedScan<'_, S> {
    fn frame(&self) -> FrameRef {
        self.manifest.frame
    }

    fn point_count(&self) -> u64 {
        self.manifest.n_points
    }

    fn point(&self, i: u64) -> Result<ScanPoint, PolyError> {
        // As for the queries. A scan that no other one comes near is read but never queried.
        if !self.index.verified() {
            return Err(view_error(&OocError::UnverifiedManifest));
        }
        let at = usize::try_from(i).map_err(|_| PolyError::Inconsistent)?;
        let (number, valid) = self.chunk_of.get(at).zip(self.valid.get(at)).ok_or(PolyError::Inconsistent)?;
        let number = usize::try_from(*number).map_err(|_| PolyError::Inconsistent)?;
        let chunk = self.cache.get(self.store, self.manifest, number).map_err(|e| view_error(&e))?;
        // Points in a chunk are in order of their original index (GEO.OOC.LAYOUT-001).
        let local = chunk.index.binary_search(&i).map_err(|_| PolyError::Inconsistent)?;
        let local = u64::try_from(local).map_err(|_| PolyError::Inconsistent)?;
        let position = chunk.points.point(local).ok_or(PolyError::Inconsistent)?;
        let normal = if *valid { Some(chunk.attrs.normal_at(local).ok_or(PolyError::Inconsistent)?) } else { None };
        Ok(ScanPoint { position, normal })
    }

    fn radius(&self, x: [f64; 3], r: f64) -> Result<Vec<Neighbour>, PolyError> {
        self.index.radius(x, r).map_err(query_error)
    }
}
