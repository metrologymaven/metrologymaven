//! GEO.DIST.CMD AC-1 through AC-5. Exercise the same mesh both through the
//! command surface and directly through the kernel.
#![allow(clippy::unwrap_used, clippy::panic)]
mod geo_common;
use fid_canon::CValue as V;
use fid_geo_cmd::{dist_cmds::*, StoredSelection};
use fid_geo_dist::{project_batch, summary, BatchConfig, MeshTarget, ProjectionOptions, SignTarget};
use fid_geo_index::PrimitiveBvh;
use fid_geo_sel::{Domain, EntityId, IndexSet, Selection, SelectionBody};
use fid_geo_types::{FrameRef, GeometryElement as G, Mesh, PointSet};
use fid_uuid::Uuid;
use geo_common::*;

fn input(p: &Project) -> ProjectionInputs<'_> {
    ProjectionInputs {
        tree: &p.tree,
        selections: &p.selections,
        bodies: &p.blobs,
        config: BatchConfig::default(),
        cancel: &p.cancel,
    }
}
fn mesh() -> Mesh {
    Mesh::from_points(FRAME, &[[0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [1., 1., 0.]], &[[0, 1, 2], [1, 3, 2]])
        .unwrap()
}

#[test]
fn a_one_shot_cancellation_cannot_return_unprocessed_points() {
    use std::sync::atomic::{AtomicBool, Ordering};
    struct OneShot(AtomicBool);
    impl Cancellation for OneShot {
        fn is_cancelled(&self) -> bool {
            self.0.swap(false, Ordering::AcqRel)
        }
    }
    let mut p = Project::new();
    let target = p.add(G::Mesh(mesh()));
    let once = OneShot(AtomicBool::new(true));
    let inputs = ProjectionInputs { cancel: &once, ..input(&p) };
    let json = format!(r#"{{"target":"{target}","points":[[0.1,0.1,1]]}}"#);
    let params = fid_canon::parse(json.as_bytes()).unwrap();
    assert_eq!(project_points(&inputs, &params).unwrap_err().code(), "cancelled");
    assert!(!once.is_cancelled());
}

#[test]
fn agent_cli_does_not_open_raw_file_arguments() {
    let mut p = Project::new();
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/geo/cad/topo/cube_labelled.json");
    for arg in ["--points", "--def", "--params", "--direction"] {
        for input in [path, "nonexistent-geometry.json"] {
            assert_eq!(p.cli(&["project-points", arg, input]).unwrap_err().code(), "raw_path_refused");
        }
    }
    let id = Uuid::from_bytes([41; 16]).to_string();
    let run = |input| ["project-points", "--target", id.as_str(), "--points", input];
    for input in ["[[0, 1, 2]]", &id] {
        assert_eq!(p.cli(&run(input)).unwrap_err().code(), "not_found");
    }
    p.run(|document, context| {
        let human = fid_geo_cmd::FramePrincipal::Human { id: "desk".into() };
        let mut human_ctx = fid_geo_cmd::geometry::Context {
            tx: context.tx,
            source: context.source,
            topology: context.topology,
            selections: context.selections,
            principal: &human,
            cancel: context.cancel,
            recording: false,
        };
        // The JSON was read successfully. Execution reaches the missing target.
        assert_eq!(document.invoke_cli(&mut human_ctx, &run(path)).unwrap_err().code(), "not_found");
    });
}
#[test]
fn inline_projections_match_library_and_log_conversion() {
    check_manifest(&[PROJECT_POINTS]);
    let mut p = Project::new();
    let mesh = mesh();
    let id = p.add(G::Mesh(mesh.clone()));
    let positions = (0..1000).map(|i| [0.25, 0.25, (i as f64 - 500.) / 1e6]).collect::<Vec<_>>();
    let points = PointSet::from_points(FRAME, &positions).unwrap();
    let params = V::Obj(
        [
            ("target".to_owned(), V::Str(id.to_string())),
            ("points".to_owned(), V::Arr(positions.iter().map(|p| V::Arr(p.map(V::Num).to_vec())).collect())),
        ]
        .into_iter()
        .collect(),
    );
    let bvh = PrimitiveBvh::build(&mesh, &[0, 1], 1).unwrap();
    let target = SignTarget::new(MeshTarget::new(&mesh, &bvh).unwrap()).unwrap();
    let expected =
        project_batch(&points, &target, &ProjectionOptions::default(), &BatchConfig::default(), &p.cancel).unwrap();
    let actual = project_points(&input(&p), &params).unwrap();
    assert_eq!(actual.summary, summary(&expected).unwrap());
    assert_eq!(actual.results.unwrap(), expected);
    let v = p
        .cli(&[
            "project-points",
            "--target",
            &id.to_string(),
            "--points",
            "[[0.2,0.2,0.1],[0.3,0.3,0.0001]]",
            "--max-distance",
            "0.5 mm",
            "--direction",
            "[0,0,1]",
            "--json",
        ])
        .unwrap();
    assert_eq!(s(&rows(field(&v, "results"))[0]), "no_hit");
    let record = p.document.activity[0].conversion.as_ref().unwrap();
    assert_eq!((&*record.text, &*record.unit), ("0.5", "mm"));
    assert!(p.document.journal.is_empty());
}
#[test]
fn large_element_summary_and_frame_error() {
    let mut p = Project::new();
    let id = p.add(G::Mesh(mesh())).to_string();
    let pts = PointSet::from_points(FRAME, &vec![[2., 1., 2.]; 1_000_000]).unwrap();
    let source = p.add(G::PointSet(pts)).to_string();
    let v = p.cli(&["project-points", "--target", &id, "--points", &source, "--max-distance", "1mm"]).unwrap();
    let V::Obj(m) = &v else { panic!() };
    assert!(!m.contains_key("results"));
    assert_eq!(field(field(&v, "summary"), "no_hits"), &V::Num(1_000_000.));
    assert_eq!(
        p.cli(&["project-points", "--target", &id, "--points", &source, "--summary", "false"]).unwrap_err().code(),
        "result_too_large"
    );
    let frame = FrameRef::from_bytes([3; 16]);
    let other = p.add(G::PointSet(PointSet::from_points(frame, &[[0.; 3]]).unwrap())).to_string();
    let e = p.cli(&["project-points", "--target", &id, "--points", &other]).unwrap_err();
    assert_eq!(e.code(), "frame_mismatch");
    for frame in [FRAME, frame] {
        assert!(e.detail.contains(&Uuid::from_bytes(frame.to_bytes()).to_string()));
    }
}
#[test]
fn subset_and_point_selection_are_resolved_before_projection() {
    let mut p = Project::new();
    let target = G::Mesh(mesh());
    let source = G::PointSet(PointSet::from_points(FRAME, &[[0.1, 0.1, 0.], [0.8, 0.8, 0.]]).unwrap());
    let id = p.add(target.clone());
    let points = p.add(source.clone());
    let query = Uuid::from_bytes([5; 16]);
    let subset = Uuid::from_bytes([6; 16]);
    for (sid, eid, el, domain, i) in
        [(query, points, &source, Domain::Points, 0), (subset, id, &target, Domain::Triangles, 1)]
    {
        let selection = Selection::new(
            EntityId::from_bytes(*eid.as_bytes()),
            fid_geo_types::digest(el),
            SelectionBody::IndexSet(IndexSet::from_indices(domain, &[i], 2).unwrap()),
        );
        p.selections.insert(StoredSelection { id: sid, selection });
    }
    let v =
        p.mcp("geo_project_points", &format!(r#"{{"target":"{id}","points":"{query}","subset":"{subset}"}}"#)).unwrap();
    let result = rows(field(&v, "results"));
    assert_eq!(result.len(), 1);
    assert_eq!(field(&result[0], "entity_id"), &V::Num(1.));
}

/// Without a sign there is no number that could be read as a signed distance: a query beside
/// the free edge of an open mesh, and one far from it beside a point inside.
#[test]
fn an_undefined_sign_is_null_with_its_reason() {
    let mut p = Project::new();
    let id = p.add(G::Mesh(mesh())).to_string();
    let v = p.cli(&["project-points", "--target", &id, "--points", "[[-3,0.5,4],[0.25,0.25,-2]]"]).unwrap();
    let hits = rows(field(&v, "results"));
    let get = |i: usize, name: &str| field(&hits[i], name).clone();
    assert_eq!(get(0, "distance_m"), V::Num(5.0));
    assert_eq!(get(0, "signed_distance_m"), V::Null);
    assert_eq!(get(0, "sign_defined"), V::Bool(false));
    assert_eq!(get(0, "sign_undefined_reason"), V::Str("boundary".into()));
    assert_eq!(get(1, "distance_m"), V::Num(2.0));
    assert_eq!(get(1, "signed_distance_m"), V::Num(-2.0));
    assert_eq!(get(1, "sign_defined"), V::Bool(true));
    assert_eq!(get(1, "sign_undefined_reason"), V::Null);
    let V::Obj(summary) = field(&v, "summary") else { panic!() };
    assert_eq!((&summary["sign_undefined"], &summary["max_signed"]), (&V::Num(1.0), &V::Num(-2.0)));
}
