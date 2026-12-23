//! Real project journal, chunk store and surface commands, including cold replay.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus_api::PortKind;
use fid_canon::CValue as V;
use fid_compose::{Composition, InProcessHost, ProjectRef};
use fid_geo_cmd::scan_def::text;
use fid_project::Uuid;
use fid_store::OpenMode;
use fid_surface::Outcome;
use std::path::Path;

fn open(base: &Path, mode: OpenMode, composition: Composition) -> Track {
    let mut h =
        InProcessHost::with_host(plain_host(), PortKind::Cli, roots("work", "export", base), composition).unwrap();
    h.open_project(ProjectRef::Handle("root:work/p".to_string()), mode).unwrap();
    tracker(h.into_transport())
}

fn commit(t: &mut Track, command: &str, params: &[(&str, V)]) -> V {
    let response = send(t, command, obj(params));
    assert_eq!(response.outcome, Outcome::Committed, "{command}: {response:?}");
    response.result.unwrap()
}
fn computed(t: &mut Track, command: &str, params: &[(&str, V)]) -> V {
    let response = send(t, command, obj(params));
    assert_eq!(response.outcome, Outcome::Computed, "{command}: {response:?}");
    assert!(response.journal_entry_hash.is_none());
    response.result.unwrap()
}
fn first(result: V) -> String {
    let V::Obj(fields) = result else { panic!() };
    let V::Arr(outputs) = &fields["outputs"] else { panic!() };
    text_at(&outputs[0], &["element"]).unwrap()
}

#[test]
fn point_sets_and_chunked_outputs_follow_the_working_head() {
    conversion_and_copy(16, 128, 32);
}

#[test]
#[ignore = "writes and copies 4096 physical chunks"]
fn a_high_fanout_conversion_is_reachable_from_one_entry_after_copy() {
    conversion_and_copy(64, 4096, 1);
}

fn conversion_and_copy(side: usize, count: u32, limit: u32) {
    let base = temp_dir("scan-replay");
    // Use the real project identity. A copy gets a different layout UUID
    // while retaining the entity namespace of the original project.
    use fid_bus::principal::{Channel, ChannelKind, Identity, PrincipalId, SessionId, SessionKey, SessionTable};
    use fid_project::SystemSource;
    use fid_project_cmd::lifecycle::{create_project, open_project, save_project_as, RecentProjects};
    use std::sync::Arc;
    struct Desktop(SessionKey);
    impl Channel for Desktop {
        fn kind(&self) -> ChannelKind {
            ChannelKind::Gui
        }
        fn authenticated_identity(&self) -> Option<Identity> {
            Some(Identity::new(PrincipalId::new("scan_fixture").unwrap()))
        }
        fn session(&self) -> &SessionKey {
            &self.0
        }
    }
    let mut table = SessionTable::new();
    let channel = Desktop(table.open_session(SessionId::new("scan-session").unwrap()).unwrap());
    let actor = table.derive_principal(&channel).unwrap();
    let dir = base.join("p");
    let access = roots("work", "export", &base);
    let mut recent = RecentProjects::new();
    let d = fid_canon::digest_bytes(b"scan");
    let manifests = fid_journal::entry::Manifests { kernel: d, registry: d, kernel_state: None };
    let clock = Arc::new(fid_journal::append::SystemClock);
    let (origin, created) = create_project(
        &actor,
        &access,
        &mut recent,
        &obj(&[("target", text("root:work/p")), ("label", text("Scan"))]),
        &mut SystemSource,
        clock.clone(),
        manifests,
    )
    .unwrap();
    drop(origin);
    let initial = journal_headers(&dir).len();
    let session = |mode| open(&base, mode, Composition::workspace().unwrap());
    let mut t = session(OpenMode::Write);
    let coords = (0..side * side).map(|n| format!("{} {} 0", n % side, n / side)).collect::<Vec<_>>().join(";");
    let original = commit(
        &mut t,
        "geo.create_point_set@1",
        &[("name", text("grid")), ("coordinates", text(&coords)), ("unit", text("mm"))],
    );
    let cloud = text_at(&original, &["element"]).unwrap();
    let sample = first(commit(
        &mut t,
        "cloud.subsample_count@1",
        &[("cloud", text(&cloud)), ("target", V::Num(f64::from(count)))],
    ));
    let converted = commit(
        &mut t,
        "geo.convert_chunks@1",
        &[("element", text(&sample)), ("to", text("chunked")), ("max_chunk_points", V::Num(f64::from(limit)))],
    );
    let chunked = text_at(&converted, &["element"]).unwrap();
    let element = [("element", text(&chunked))];
    computed(&mut t, "geo.verify_chunks@1", &element);
    computed(&mut t, "geo.build_lod@1", &element);
    assert_eq!(journal_headers(&dir).len(), initial + 3);
    assert_eq!(send(&mut t, "journal.undo@1", obj(&[])).outcome, Outcome::Committed);
    assert_eq!(send(&mut t, "geo.verify_chunks@1", obj(&element)).outcome, Outcome::Failed);
    assert_eq!(send(&mut t, "journal.redo@1", obj(&[("steps", V::Num(1.))])).outcome, Outcome::Committed);
    drop(t);
    computed(&mut session(OpenMode::Read), "geo.verify_chunks@1", &element);
    let mut t = session(OpenMode::Write);
    let repeated =
        first(commit(&mut t, "cloud.subsample_count@1", &[("cloud", text(&chunked)), ("target", V::Num(64.))]));
    assert_ne!(sample, repeated);
    if limit > 1 {
        // Rebuild the output from the journal in another process session,
        // then ask for exactly the same derivation again on chunked data.
        drop(t);
        t = session(OpenMode::Write);
        let again =
            first(commit(&mut t, "cloud.subsample_count@1", &[("cloud", text(&chunked)), ("target", V::Num(64.))]));
        assert_eq!(repeated, again);
    }
    // Stored in another way it is still what is left of the original.
    for (cloud, removed) in [(&cloud, false), (&chunked, (count as usize) < side * side)] {
        let slab = [("definition", text("single:x=0.0021")), ("thickness", V::Num(0.003))];
        let params: Vec<(&str, V)> = [("cloud", text(cloud))].into_iter().chain(slab).collect();
        let answer = send(&mut t, "compare.section_slice_cloud@1", obj(&params));
        assert_eq!(answer.outcome, Outcome::Committed, "{answer:?}");
        let V::Obj(result) = answer.result.unwrap() else { panic!() };
        let V::Obj(report) = &result["report"] else { panic!() };
        assert_eq!(report.contains_key("changed_inputs"), removed, "{report:?}");
        assert!(!report.contains_key("history_not_known"));
        assert_eq!(send(&mut t, "journal.undo@1", obj(&[])).outcome, Outcome::Committed);
    }
    let memory = commit(&mut t, "geo.convert_chunks@1", &[("element", text(&chunked)), ("to", text("memory"))]);
    assert_eq!(text_at(&memory, &["digest"]), text_at(&converted, &["original_digest"]));
    drop(t);
    let headers = journal_headers(&dir);
    // Two slices were made and undone.
    assert_eq!(headers.len(), initial + 7 + 4 + usize::from(limit > 1));
    for (header, output) in headers[initial + 1..initial + 3].iter().zip([&sample, &chunked]) {
        let raw = String::from_utf8(fid_canon::to_canonical_bytes(header).unwrap()).unwrap();
        assert!(raw.contains(output), "missing output {output} in {raw}");
    }
    let dest = temp_dir("scan-copy");
    let (source, _) = open_project(
        &actor,
        &access,
        &mut recent,
        &obj(&[("source", text("root:work/p"))]),
        &mut SystemSource,
        clock,
        manifests,
    )
    .unwrap();
    let copied = save_project_as(
        &source,
        &actor,
        &roots("exports", "export", &dest),
        &mut recent,
        &obj(&[("target", text("root:exports/p"))]),
        &mut SystemSource,
    )
    .unwrap();
    assert_eq!(copied.namespace, created.namespace);
    drop(source);
    computed(&mut session(OpenMode::Read), "geo.verify_chunks@1", &element);
    std::fs::remove_dir_all(&base).unwrap();
    let mut copy = open(&dest, OpenMode::Read, Composition::workspace().unwrap());
    computed(&mut copy, "geo.verify_chunks@1", &element);
    drop(copy);
    std::fs::remove_dir_all(dest).unwrap();
}

#[test]
fn approved_measurements_and_mesh_feed_a_durable_field_and_colour_map() {
    use fid_geo_cmd::{ElementFacts, GeoEntry, OriginKind, TreeEntry};
    use fid_geo_types::{FrameRef, GeometryElement, Mesh, PointCloud};
    use fid_scan_cmd::{Cloud, Element};
    let base = temp_dir("scan-field");
    let dir = new_project(&base);
    let frame = FrameRef::from_bytes([1; 16]);
    let reference = Uuid::from_u128(1);
    let actual = Uuid::from_u128(2);
    let session = |mode| {
        let composition = Composition::workspace()
            .unwrap()
            .with_geometry_loader(move |_, state| {
                let pts = [[0., 0., 0.], [0.2, 0., 0.], [0.2, 0.1, 0.], [0., 0.1, 0.]];
                let mesh = Mesh::from_points(frame, &pts, &[[0, 1, 2], [0, 2, 3]]).unwrap();
                let element = GeometryElement::Mesh(mesh);
                let facts = ElementFacts::of(&element).unwrap();
                state.tree.insert(
                    reference,
                    TreeEntry::Geometry(Box::new(GeoEntry {
                        element,
                        facts,
                        origin: OriginKind::Imported,
                        source_id: Some(reference.to_string()),
                    })),
                );
                Ok(())
            })
            .with_scan_loader(move |_, inputs| {
                let pts = [[0.01, 0.025, 0.00015], [0.02, 0.025, 0.], [0.03, 0.025, -0.0001]];
                let cloud = PointCloud::from_points(frame, &pts).unwrap();
                inputs.project.elements.insert(actual, Element::Cloud(Box::new(Cloud::new(cloud))));
                Ok(())
            });
        open(&base, mode, composition)
    };
    let mut t = session(OpenMode::Write);
    let field = first(commit(
        &mut t,
        "compare.surface_actual@1",
        &[
            ("actual", text(&actual.to_string())),
            ("reference", text(&reference.to_string())),
            ("method", text("normal")),
            ("max_distance", V::Num(0.2)),
        ],
    ));
    let spec = fid_canon::parse(include_bytes!("../../../fixtures/viz/devfield-10k/cmap-5bin.json")).unwrap();
    let palette = commit(&mut t, "view.set_colormap@1", &[("field", text(&field)), ("spec", spec)]);
    assert!(text_at(&palette, &["spec_id"]).is_some());
    let params = [("field", text(&field)), ("bands", V::Arr(vec![V::Num(0.), V::Num(0.0001)]))];
    let bins = computed(&mut t, "compare.surface_bin@1", &params);
    drop(t);
    assert_eq!(computed(&mut session(OpenMode::Read), "compare.surface_bin@1", &params), bins);
    assert_eq!(journal_headers(&dir).len(), 2);
}

#[test]
fn a_cancelled_scheduled_conversion_cannot_publish_an_element() {
    use fid_jobs::{Execution, JobId, JobOpts, Jobs, JobsConfig, NullLifecycleSink};
    use std::sync::{mpsc, Arc};
    struct Cancel;
    impl fid_compose::scan::ChunkObserver for Cancel {
        fn submitted(&self, jobs: &Jobs<V>, id: JobId) {
            jobs.status(id).unwrap();
            jobs.cancel(id).unwrap();
        }
    }
    let base = temp_dir("scan-cancel");
    let dir = new_project(&base);
    let pool =
        Arc::new(Jobs::new(JobsConfig { max_running: 1, ..Default::default() }, Arc::new(NullLifecycleSink)).unwrap());
    // Occupy the one worker so cancellation is independent of CPU speed.
    let (tx, rx) = mpsc::channel();
    let (started, wait) = mpsc::channel();
    let blocker = Execution::new(fid_types::CommandId::parse("geo.build_lod@1").unwrap(), move |_, _| {
        started.send(()).unwrap();
        let _ = rx.recv_timeout(std::time::Duration::from_secs(120));
        Ok(V::Null)
    });
    pool.submit(blocker, JobOpts::default()).unwrap();
    wait.recv_timeout(std::time::Duration::from_secs(20)).unwrap();
    let composition = Composition::workspace().unwrap().with_scan_loader(move |_, inputs| {
        inputs.scheduler = Some(pool.clone());
        inputs.chunk_observer = Some(Arc::new(Cancel));
        Ok(())
    });
    let mut t = open(&base, OpenMode::Write, composition);
    let original = commit(
        &mut t,
        "geo.create_point_set@1",
        &[("name", text("source")), ("coordinates", text("0 0 0;1 0 0;0 1 0")), ("unit", text("mm"))],
    );
    let key = text_at(&original, &["element"]).unwrap();
    let reply = send(&mut t, "geo.convert_chunks@1", obj(&[("element", text(&key)), ("to", text("chunked"))]));
    tx.send(()).unwrap();
    assert_ne!(reply.outcome, Outcome::Committed, "{reply:?}");
    assert!(format!("{reply:?}").to_ascii_lowercase().contains("cancel"), "{reply:?}");
    assert_eq!(journal_headers(&dir).len(), 1);
    drop(t);
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn sparse_normals_survive_chunk_conversion_replay_and_restore() {
    use fid_geo_types::{FrameRef, PointCloud};
    use fid_scan_cmd::{Cloud, Element, Normals};
    let base = temp_dir("scan-sidecars");
    let dir = new_project(&base);
    let actual = Uuid::from_u128(42);
    let points: Vec<_> = (0..64).map(|i| [(i % 8) as f64, (i / 8) as f64, 0.]).collect();
    let mut cloud = Cloud::new(PointCloud::from_points(FrameRef::from_bytes([1; 16]), &points).unwrap());
    let mut normals = vec![None; points.len()];
    normals[7] = Some([0., 0., 1.]);
    cloud.sparse = Some(Normals::from_vectors(&cloud.data, normals).unwrap().into());
    let expected = cloud.digest();
    let session = || {
        let source = cloud.clone();
        let composition = Composition::workspace().unwrap().with_scan_loader(move |_, inputs| {
            inputs.project.elements.insert(actual, Element::Cloud(Box::new(source.clone())));
            Ok(())
        });
        open(&base, OpenMode::Write, composition)
    };
    let chunks = commit(
        &mut session(),
        "geo.convert_chunks@1",
        &[("element", text(&actual.to_string())), ("to", text("chunked")), ("max_chunk_points", V::Num(4.))],
    );
    assert_eq!(text_at(&chunks, &["original_digest"]).as_deref(), Some(expected.as_str()));
    let key = text_at(&chunks, &["element"]).unwrap();
    let memory = commit(&mut session(), "geo.convert_chunks@1", &[("element", text(&key)), ("to", text("memory"))]);
    assert_eq!(text_at(&memory, &["digest"]).as_deref(), Some(expected.as_str()));
    computed(&mut session(), "geo.verify_chunks@1", &[("element", text(&key))]);
    assert_eq!(journal_headers(&dir).len(), 2);

    // Corrupt more cells than can fit into a scheduler's short status.
    // The later conversion to memory must not try to consume the
    // corrupted cells before the verification job can enumerate them.
    let mut t = session();
    let manifest = fid_geo_ooc::to_chunks(
        &cloud.data,
        &fid_geo_ooc::MemStore::new(),
        &fid_geo_ooc::LayoutParams { max_chunk_points: 4 },
    )
    .unwrap();
    let blobs = fid_store::BlobStore::open_existing(&dir.join("blobs")).unwrap();
    let mut expected = Vec::new();
    for chunk in manifest.chunks.iter().take(6) {
        let digest = fid_types::Digest::from_bytes(chunk.blob);
        let path = blobs.path_of(&digest);
        assert!(path.is_file());
        std::fs::write(path, b"invalid").unwrap();
        expected.push(obj(&[("cell", text(&chunk.cell.raw().to_string())), ("digest", text(digest.as_str()))]));
    }
    assert_eq!(expected.len(), 6);
    let failed = send(&mut t, "geo.verify_chunks@1", obj(&[("element", text(&key))]));
    assert_eq!(failed.outcome, Outcome::Failed, "{failed:?}");
    let error = failed.error.unwrap();
    assert_eq!(error.message, "integrity_failed");
    assert_eq!(error.details, Some(obj(&[("ok", V::Bool(false)), ("failures", V::Arr(expected))])));
    assert_eq!(journal_headers(&dir).len(), 2);
}
