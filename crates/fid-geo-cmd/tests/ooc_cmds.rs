#![cfg(not(target_family = "wasm"))]
#![allow(clippy::unwrap_used)]
use fid_geo_cmd::ooc_cmds::*;
use fid_geo_ooc::{ChunkStore, MemStore, OocError};
use fid_geo_types::PointCloud;
use fid_jobs::Progress;
use fid_store::Cache;
use fid_uuid::Uuid;

fn project() -> Clouds {
    let mut p = Clouds::default();
    p.versions.insert(
        Uuid::MAX,
        Version::Memory(std::sync::Arc::new(
            PointCloud::from_points(
                fid_geo_types::FrameRef::from_bytes([1; 16]),
                &(0..1500).map(|i| [i as f64, -0., 1.]).collect::<Vec<_>>(),
            )
            .unwrap(),
        )),
    );
    p
}
fn job<'a>(store: &'a dyn ChunkStore, disk: &'a mut Cache, progress: &Progress) -> Job<'a> {
    Job { namespace: Uuid::NIL, store, disk, progress: progress.sink(), cancel: progress.cancel_token() }
}

#[test]
fn native_jobs_and_exact_replay() {
    assert_eq!(command_defs().unwrap().len(), 3);
    let mut p = project();
    let store = MemStore::new();
    let mut cache = Cache::disabled();
    let progress = Progress::with_system_clock();
    let mut j = job(&store, &mut cache, &progress);
    p.invoke_cli(
        &mut j,
        "convert-chunks",
        &[&Uuid::MAX.to_string(), "--to", "chunked", "--max-chunk-points", "128", "--json"],
    )
    .unwrap();
    let id = p.journal[0].id;
    let arg = id.to_string();
    p.invoke_cli(&mut j, "verify-chunks", &[&arg]).unwrap();
    p.invoke_mcp(&mut j, "geo_build_lod", format!(r#"{{"element":"{arg}"}}"#).as_bytes()).unwrap();
    assert_eq!(p.journal.len(), 1);
    assert!(matches!(
        p.invoke_cli(&mut j, "convert-chunks", &[&arg, "--to", "memory", "--memory-budget-bytes", "1"]),
        Err(Error::BudgetExceeded { .. })
    ));
    p.invoke_cli(&mut j, "convert-chunks", &[&arg, "--to", "memory"]).unwrap();
    assert_eq!(p.journal[1].result, p.journal[0].input);
    let mut replay = project();
    for entry in &p.journal {
        replay.execute(&mut j, CONVERT, entry.params.clone()).unwrap();
    }
    assert_eq!(replay.journal, p.journal);
    let Version::Chunked { manifest, .. } = &p.versions[&id] else { return };
    let mut expected = Vec::new();
    for e in manifest.chunks.iter().take(2) {
        store.replace(e.blob, vec![0; e.bytes as usize]);
        expected.push((e.cell, fid_types::Digest::from_bytes(e.blob)));
    }
    assert_eq!(p.invoke_cli(&mut j, "verify-chunks", &[&arg]), Err(Error::IntegrityFailed(expected)));
    assert_eq!(p.journal.len(), 2);
}

struct CancelDuringPut(MemStore, Progress);
impl ChunkStore for CancelDuringPut {
    fn get_blob(&self, a: &[u8; 32], size: u64) -> Result<Vec<u8>, OocError> {
        self.0.get_blob(a, size)
    }
    fn put_blob(&self, b: &[u8]) -> Result<[u8; 32], OocError> {
        if self.0.len() > 1 {
            self.1.cancel();
        }
        self.0.put_blob(b)
    }
}
#[test]
fn interrupted_job_never_publishes() {
    let mut p = project();
    let store = CancelDuringPut(MemStore::new(), Progress::with_system_clock());
    let mut cache = Cache::disabled();
    let mut j = job(&store, &mut cache, &store.1);
    assert_eq!(
        p.invoke_cli(
            &mut j,
            "convert-chunks",
            &[&Uuid::MAX.to_string(), "--to", "chunked", "--max-chunk-points", "64"]
        ),
        Err(Error::Cancelled)
    );
    assert_eq!(p.versions.len(), 1);
    assert!(p.journal.is_empty());
}
