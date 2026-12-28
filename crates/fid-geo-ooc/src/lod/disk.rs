//! The cache is expendable. CORE checks the item digest, this decoder checks
//! record lengths, membership, and bounded node sizes before displaying.
use super::*;
use fid_kci::kci::Sha256;
use fid_store::{Cache, CacheKey};
use fid_types::{CommandName, Digest};

pub fn cache_key(m: &ChunkManifest, params: LodParams) -> Result<CacheKey, OocError> {
    let mut args = Sha256::new();
    args.update(&params.seed.to_le_bytes());
    args.update(&(params.node_budget as u64).to_le_bytes());
    let mut kernel = Sha256::new();
    kernel.update(b"lod-v1-splitmix64");
    kernel.update(&[DEPTH]);
    Ok(CacheKey::Memo {
        command: CommandName::parse("geo.build_lod").map_err(|_| BAD)?,
        major: 1,
        args_digest: Digest::from_bytes(args.finish()),
        input_digests: vec![Digest::from_bytes(m.manifest_digest)],
        kernel_digest: Digest::from_bytes(kernel.finish()),
    })
}

fn decode(m: &ChunkManifest, params: LodParams, data: &[u8]) -> Option<Lod> {
    if data.is_empty() || !data.len().is_multiple_of(47) {
        return None;
    }
    let grid = Grid::new(&m.aabb).ok()?;
    let mut result = Lod { nodes: BTreeMap::new(), channels: channels(m) };
    for r in data.as_chunks::<47>().0 {
        let cell = CellCode::from_raw(u64::from_le_bytes(r[..8].try_into().ok()?))?;
        let index = u64::from_le_bytes(r[8..16].try_into().ok()?);
        let xyz = [
            f64::from_le_bytes(r[16..24].try_into().ok()?),
            f64::from_le_bytes(r[24..32].try_into().ok()?),
            f64::from_le_bytes(r[32..40].try_into().ok()?),
        ];
        if cell.depth() > DEPTH || index >= m.n_points || !grid.inside(xyz) || !cell.contains(grid.morton(xyz)) {
            return None;
        }
        let p = Point {
            index,
            xyz,
            colour: r[40..43].try_into().ok()?,
            intensity: f32::from_le_bytes(r[43..].try_into().ok()?),
        };
        let sample = result.nodes.entry(cell).or_default();
        if sample.len() >= params.node_budget || sample.insert(rank(params.seed, index), p).is_some() {
            return None;
        }
    }
    result.nodes.contains_key(&CellCode::ROOT).then_some(result)
}

pub fn cached_lod(
    m: &ChunkManifest,
    store: &dyn ChunkStore,
    cache: &ChunkCache,
    disk: &mut Cache,
    params: LodParams,
    provenance: Provenance,
    cancel: Option<&AtomicBool>,
) -> Result<Lod, OocError> {
    m.validate()?;
    if cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed)) {
        return Err(OocError::Cancelled);
    }
    let key = cache_key(m, params)?;
    if let Some(lod) = disk.get(&key).and_then(|data| decode(m, params, &data)) {
        return Ok(lod);
    }
    let lod = build_lod(m, store, cache, params, provenance, cancel)?;
    let mut bytes = Vec::new();
    let size = lod.stats().2;
    if usize::try_from(size).is_ok_and(|n| bytes.try_reserve_exact(n).is_ok()) {
        for (cell, sample) in &lod.nodes {
            for p in sample.values() {
                bytes.extend(cell.raw().to_le_bytes());
                bytes.extend(p.index.to_le_bytes());
                for x in p.xyz {
                    bytes.extend(x.to_le_bytes());
                }
                bytes.extend(p.colour);
                bytes.extend(p.intensity.to_le_bytes());
            }
        }
        disk.put(&key, &bytes);
    }
    Ok(lod)
}
