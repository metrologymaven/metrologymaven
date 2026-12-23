//! Native chunk jobs. Blob writes are content-addressed staging writes. No
//! staged blob is reachable from the project before the last cancellation poll.
use crate::{
    derive_id,
    scan_def::{definition, obj, schema, text},
    Derivation,
};
use fid_canon::{digest_bytes, parse_with_limits, to_canonical_bytes, CValue};
use fid_geo_ooc::{
    lod::{cached_lod, LodParams},
    *,
};
use fid_geo_types::{digest::digest_point_cloud, PointCloud};
use fid_jobs::{CancelToken, ProgressSink};
use fid_registry::{CommandDef, DefError};
use fid_store::Cache;
use fid_types::{CommandId, Digest};
use fid_uuid::Uuid;
use std::{cell::Cell, collections::BTreeMap};

pub const CONVERT: &str = "geo.convert_chunks@1";
pub const VERIFY: &str = "geo.verify_chunks@1";
pub const BUILD_LOD: &str = "geo.build_lod@1";

pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    Ok(vec![
        definition(
            "geo.convert_chunks",
            "Convert a cloud to chunked or in-memory storage",
            "W2",
            "D0",
            schema(&[
                ("element", "entity"),
                ("to", "chunked|memory"),
                ("max_chunk_points?", "integer"),
                ("memory_budget_bytes?", "integer"),
            ]),
            schema(&[("element", "id"), ("digest", "string"), ("original_digest", "string")]),
        )?,
        definition(
            "geo.verify_chunks",
            "Check the manifest and every chunk digest",
            "R1",
            "D0",
            schema(&[("element", "entity")]),
            schema(&[("ok", "boolean"), ("failures", "chunks")]),
        )?,
        definition(
            "geo.build_lod",
            "Cache display-only samples",
            "R1",
            "D0",
            schema(&[("element", "entity"), ("seed?", "integer"), ("node_budget?", "integer")]),
            schema(&[("nodes", "integer"), ("points", "integer"), ("bytes", "integer")]),
        )?,
    ])
}

#[derive(Debug, Clone)]
pub enum Version {
    Memory(std::sync::Arc<PointCloud>),
    Chunked { manifest: Box<ChunkManifest>, address: [u8; 32], bytes: u64 },
}
impl Version {
    pub fn digest(&self) -> Digest {
        match self {
            Self::Memory(c) => digest_point_cloud(c).into(),
            Self::Chunked { manifest, .. } => Digest::from_bytes(manifest.manifest_digest),
        }
    }
    fn checked(&self, store: &dyn ChunkStore) -> Result<&ChunkManifest, Error> {
        let Self::Chunked { manifest, address, bytes } = self else { return Err(Error::WrongKind) };
        if manifest.validate().is_err()
            || get_manifest(store, address, *bytes).map(|m| m.manifest_digest) != Ok(manifest.manifest_digest)
        {
            return Err(Error::IntegrityFailed(vec![]));
        }
        Ok(manifest)
    }
}
#[derive(Debug, PartialEq)]
pub enum Error {
    InvalidParameter,
    NotFound,
    WrongKind,
    Cancelled,
    Collision,
    BudgetExceeded { needed: u64 },
    IntegrityFailed(Vec<(CellCode, Digest)>),
    Storage(OocError),
}
impl Error {
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidParameter => "invalid_parameter",
            Self::NotFound => "not_found",
            Self::WrongKind => "wrong_kind",
            Self::Cancelled => "cancelled",
            Self::Collision => "id_collision",
            Self::BudgetExceeded { .. } => "budget_exceeded",
            Self::IntegrityFailed(_) => "integrity_failed",
            Self::Storage(e) => e.code(),
        }
    }
}
impl From<OocError> for Error {
    fn from(e: OocError) -> Self {
        match e {
            OocError::Cancelled => Self::Cancelled,
            OocError::BudgetExceeded { needed } => Self::BudgetExceeded { needed },
            _ => Self::Storage(e),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub params: CValue,
    pub input: Digest,
    pub result: Digest,
    pub id: Uuid,
}

#[derive(Default)]
pub struct Clouds {
    pub versions: BTreeMap<Uuid, Version>,
    pub journal: Vec<Entry>,
}

/// The progress sink and cancel token are the job handler's CORE.JOB values.
pub struct Job<'a> {
    pub namespace: Uuid,
    pub store: &'a dyn ChunkStore,
    pub disk: &'a mut Cache,
    pub progress: ProgressSink,
    pub cancel: CancelToken,
}
struct Monitored<'a> {
    store: &'a dyn ChunkStore,
    progress: &'a ProgressSink,
    cancel: &'a CancelToken,
    completed: Cell<u64>,
    total: u64,
}
impl Monitored<'_> {
    fn checkpoint(&self) -> Result<(), OocError> {
        let n = self.completed.get();
        self.completed.set(n.saturating_add(1));
        self.progress.report((n as f64 / (self.total.max(n + 1) as f64)) * 0.95, "chunks");
        if self.cancel.is_cancelled() {
            return Err(OocError::Cancelled);
        }
        Ok(())
    }
}
impl ChunkStore for Monitored<'_> {
    fn put_blob(&self, bytes: &[u8]) -> Result<[u8; 32], OocError> {
        self.checkpoint()?;
        self.store.put_blob(bytes)
    }
    fn get_blob(&self, address: &[u8; 32], size: u64) -> Result<Vec<u8>, OocError> {
        self.checkpoint()?;
        self.store.get_blob(address, size)
    }
}

const BAD: Error = Error::InvalidParameter;
fn converted_id(namespace: Uuid, params: &CValue, element: Uuid, input: Digest) -> Result<Uuid, Error> {
    let hash = Digest::from_bytes(digest_bytes(&to_canonical_bytes(params).map_err(|_| BAD)?).0);
    derive_id(
        namespace,
        &Derivation {
            command: CommandId::parse(CONVERT).map_err(|_| BAD)?,
            params: hash,
            output: "cloud".into(),
            inputs: vec![(element, input)],
        },
    )
    .map_err(|_| BAD)
}

fn conversion_result(id: Uuid, result: Digest, original: Digest) -> CValue {
    obj([
        ("element", text(&id.to_string())),
        ("digest", text(result.as_str())),
        ("original_digest", text(original.as_str())),
    ])
}

impl Clouds {
    /// Reattach a committed conversion on cold replay. A replay never writes a
    /// blob and never re-partitions the original cloud. The caller checks the
    /// returned result against the journal before publishing the projection.
    pub fn restore_chunked(
        &mut self,
        namespace: Uuid,
        params: &CValue,
        store: &dyn ChunkStore,
        address: [u8; 32],
        bytes: u64,
    ) -> Result<CValue, Error> {
        let CValue::Obj(map) = params else { return Err(BAD) };
        let Some(CValue::Str(source)) = map.get("element") else { return Err(BAD) };
        let element = Uuid::parse(source).map_err(|_| BAD)?;
        if map.get("to") != Some(&text("chunked")) {
            return Err(BAD);
        }
        let max = match map.get("max_chunk_points") {
            None => DEFAULT_MAX_CHUNK_POINTS,
            Some(CValue::Num(n)) if n.fract() == 0. && (1.0..=4294967296.).contains(n) => *n as u64,
            _ => return Err(BAD),
        };
        let Some(Version::Memory(source)) = self.versions.get(&element) else { return Err(Error::WrongKind) };
        let manifest = get_manifest(store, &address, bytes).map_err(|_| Error::IntegrityFailed(vec![]))?;
        if manifest.max_chunk_points != max || manifest.original_digest != digest_point_cloud(source) {
            return Err(Error::IntegrityFailed(vec![]));
        }
        let input = Digest::from(manifest.original_digest);
        let result = Digest::from_bytes(manifest.manifest_digest);
        let id = converted_id(namespace, params, element, input)?;
        if self.versions.contains_key(&id) {
            return Err(Error::Collision);
        }
        self.versions.insert(id, Version::Chunked { manifest: Box::new(manifest), address, bytes });
        Ok(conversion_result(id, result, input))
    }

    pub fn invoke_mcp(&mut self, job: &mut Job<'_>, tool: &str, input: &[u8]) -> Result<CValue, Error> {
        let params = parse_with_limits(input, 4096, 2).map_err(|_| BAD)?;
        let cmd = match tool {
            "geo_convert_chunks" => CONVERT,
            "geo_build_lod" => BUILD_LOD,
            "geo_verify_chunks" => VERIFY,
            _ => return Err(BAD),
        };
        self.execute(job, cmd, params)
    }
    pub fn invoke_cli(&mut self, job: &mut Job<'_>, sub: &str, args: &[&str]) -> Result<CValue, Error> {
        let cmd = match sub {
            "convert-chunks" => CONVERT,
            "build-lod" => BUILD_LOD,
            "verify-chunks" => VERIFY,
            _ => return Err(BAD),
        };
        if args.len() > 12 || args.iter().any(|s| s.len() > 128) {
            return Err(BAD);
        }
        let mut a = args.iter().copied().filter(|s| *s != "--json");
        let mut map = BTreeMap::from([("element".to_string(), text(a.next().ok_or(BAD)?))]);
        while let Some(flag) = a.next() {
            let key = flag.strip_prefix("--").ok_or(BAD)?.replace('-', "_");
            let v = a.next().ok_or(BAD)?;
            let value = if key == "to" { text(v) } else { CValue::Num(v.parse::<u64>().map_err(|_| BAD)? as f64) };
            if map.insert(key, value).is_some() {
                return Err(BAD);
            }
        }
        self.execute(job, cmd, CValue::Obj(map))
    }
    pub fn execute(&mut self, job: &mut Job<'_>, cmd: &str, params: CValue) -> Result<CValue, Error> {
        let CValue::Obj(map) = &params else { return Err(BAD) };
        let fields: &[&str] = match cmd {
            CONVERT => &["to", "max_chunk_points", "memory_budget_bytes"],
            VERIFY => &[],
            BUILD_LOD => &["seed", "node_budget"],
            _ => return Err(BAD),
        };
        if map.keys().any(|k| k != "element" && !fields.contains(&k.as_str())) {
            return Err(BAD);
        }
        let string = |k: &str| match map.get(k) {
            Some(CValue::Str(s)) => Ok(s.as_str()),
            _ => Err(BAD),
        };
        let number = |k: &str, default: u64| match map.get(k) {
            None => Ok(default),
            Some(CValue::Num(n)) if n.fract() == 0. && (0.0..=9007199254740991.).contains(n) => Ok(*n as u64),
            _ => Err(BAD),
        };
        let element = Uuid::parse(string("element")?).map_err(|_| BAD)?;
        let source = self.versions.get(&element).ok_or(Error::NotFound)?;
        let total = match source {
            Version::Memory(c) => c.len().div_ceil(number("max_chunk_points", DEFAULT_MAX_CHUNK_POINTS)?.max(1)),
            Version::Chunked { manifest, .. } => manifest.chunks.len() as u64,
        };
        let store = Monitored {
            store: job.store,
            progress: &job.progress,
            cancel: &job.cancel,
            completed: Cell::new(0),
            total: total + 3,
        };
        store.checkpoint()?;
        let mut commit = None;
        let result = match cmd {
            CONVERT => {
                let (version, original) = match (source, string("to")?) {
                    (Version::Memory(c), "chunked") => {
                        let m = to_chunks(
                            c,
                            &store,
                            &LayoutParams { max_chunk_points: number("max_chunk_points", DEFAULT_MAX_CHUNK_POINTS)? },
                        )?;
                        let (address, bytes) = put_manifest(&store, &m)?;
                        let original = Digest::from(m.original_digest);
                        (Version::Chunked { manifest: Box::new(m), address, bytes }, original)
                    }
                    (Version::Chunked { .. }, "memory") => {
                        let m = source.checked(&store)?;
                        (
                            Version::Memory(std::sync::Arc::new(to_memory(
                                m,
                                &store,
                                number("memory_budget_bytes", DEFAULT_CACHE_BUDGET)?,
                            )?)),
                            Digest::from(m.original_digest),
                        )
                    }
                    (_, "memory" | "chunked") => return Err(Error::WrongKind),
                    _ => return Err(BAD),
                };
                let input = source.digest();
                let id = converted_id(job.namespace, &params, element, input)?;
                if self.versions.contains_key(&id) {
                    return Err(Error::Collision);
                }
                let result = version.digest();
                commit = Some((Entry { params, input, result, id }, version));
                conversion_result(id, result, original)
            }
            VERIFY => {
                let m = source.checked(&store)?;
                let cache = ChunkCache::new(DEFAULT_CACHE_BUDGET);
                let mut failures = Vec::new();
                for (i, e) in m.chunks.iter().enumerate() {
                    match cache.get(&store, m, i) {
                        Ok(_) => {}
                        Err(OocError::Cancelled) => return Err(Error::Cancelled),
                        Err(OocError::CacheExhausted { needed, .. }) => return Err(Error::BudgetExceeded { needed }),
                        Err(_) => failures.push((e.cell, Digest::from_bytes(e.blob))),
                    }
                }
                if !failures.is_empty() {
                    return Err(Error::IntegrityFailed(failures));
                }
                obj([("ok", CValue::Bool(true)), ("failures", CValue::Arr(vec![]))])
            }
            BUILD_LOD => {
                let m = source.checked(&store)?;
                let params = LodParams {
                    seed: number("seed", 0)?,
                    node_budget: usize::try_from(number("node_budget", 64)?).map_err(|_| BAD)?,
                };
                let (nodes, points, bytes) = cached_lod(
                    m,
                    &store,
                    &ChunkCache::new(DEFAULT_CACHE_BUDGET),
                    job.disk,
                    params,
                    Provenance::Untrusted,
                    None,
                )?
                .stats();
                obj([
                    ("nodes", CValue::Num(nodes as f64)),
                    ("points", CValue::Num(points as f64)),
                    ("bytes", CValue::Num(bytes as f64)),
                ])
            }
            _ => return Err(BAD),
        };
        store.checkpoint()?;
        if let Some((entry, version)) = commit {
            self.versions.insert(entry.id, version);
            self.journal.push(entry);
        }
        job.progress.report(1., "complete");
        Ok(result)
    }
}

/// Bind an invocation to the native scheduler. The project lock serializes
/// its commit with other conversions on the same branch.
pub struct JobState<S> {
    pub project: Clouds,
    pub namespace: Uuid,
    pub store: S,
    pub disk: Cache,
}
pub fn execution<S: ChunkStore + Send + 'static>(
    state: std::sync::Arc<std::sync::Mutex<JobState<S>>>,
    cmd: &'static str,
    params: CValue,
) -> Result<fid_jobs::Execution<CValue>, Error> {
    execution_reporting(state, cmd, params, |_| {})
}

/// Report all failing cells to the host before the scheduler bounds its
/// human-readable status detail. The callback cannot change the outcome.
pub fn execution_reporting<S: ChunkStore + Send + 'static>(
    state: std::sync::Arc<std::sync::Mutex<JobState<S>>>,
    cmd: &'static str,
    params: CValue,
    report: impl FnOnce(&Error) + Send + 'static,
) -> Result<fid_jobs::Execution<CValue>, Error> {
    if !matches!(cmd, CONVERT | VERIFY | BUILD_LOD) {
        return Err(BAD);
    }
    Ok(fid_jobs::Execution::new(CommandId::parse(cmd).map_err(|_| BAD)?, move |progress, cancel| {
        let mut guard = state.lock().map_err(|_| fid_jobs::HandlerError::Failed("store_unavailable".into()))?;
        let JobState { project, namespace, store, disk } = &mut *guard;
        let mut job = Job { namespace: *namespace, store, disk, progress: progress.clone(), cancel: cancel.clone() };
        project.execute(&mut job, cmd, params).inspect_err(report).map_err(|e| match e {
            Error::Cancelled => fid_jobs::HandlerError::Cancelled,
            _ => fid_jobs::HandlerError::Failed(format!("{} {e:?}", e.code())),
        })
    }))
}
