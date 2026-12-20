//! GEO.CAD.NOMINAL.CMD AC-1 through AC-7.
#![allow(clippy::unwrap_used)]
mod geo_common;
use fid_dep::ElementState;
use fid_geo_cmd::{cad_nominal::EXTRACT_NOMINAL, replace_element, StoredSelection};
use fid_geo_sel::{Domain, EntityId, IndexSet, Selection, SelectionBody};
use fid_uuid::Uuid;
use geo_common::*;

fn project() -> (Project, Uuid) {
    let mut p = Project::new();
    let id = p.body(fixture::build("../nominal/proj_block/body"));
    (p, id)
}
#[test]
fn merge_preview_replay_and_replacement() {
    check_manifest(&[EXTRACT_NOMINAL]);
    let (mut p, id) = project();
    let target = id.to_string();
    let preview = p.cli(&["extract-nominal", &target, "--faces", "all", "--merge", "--dry-run"]).unwrap();
    assert!(p.document.journal.is_empty());
    assert!(p.document.nominals.elements().is_empty());
    assert_eq!(p.edges.edge_count(), 0);
    let actual = p.cli(&["extract-nominal", &target, "--faces", "all", "--merge", "--json"]).unwrap();
    assert_eq!(preview, actual);
    assert_eq!(p.document.journal.len(), 1);
    assert!(!rows(field(&actual, "merged")).is_empty());
    let misses = rows(field(&actual, "not_recognised"));
    assert!(misses.iter().any(|item| s(field(item, "entity")) == "f.freeform"));
    let created = rows(field(&actual, "created"));
    assert_eq!(created.len(), p.document.nominals.elements().len());
    assert_eq!(created.len(), p.edges.edge_count());
    let (mut replay, _) = project();
    replay.run(|d, c| d.replay_exact(c, &p.document.journal)).unwrap();
    assert_eq!(p.document.nominals, replay.document.nominals);
    assert_eq!(p.edges, replay.edges);
    assert_eq!(p.cli(&["extract-nominal", &target, "--faces", "all", "--merge"]).unwrap(), actual);
    let new_body = fixture::build("../nominal/analytic_block");
    replace_element(&mut p.tx(), &id, geometry(&new_body), &[]).unwrap();
    for nominal in p.document.nominals.elements().keys() {
        assert_eq!(p.states.get(nominal), Some(ElementState::Outdated));
    }
}
#[test]
fn unknown_and_freeform_inputs_and_stale_selection_do_not_write() {
    let (mut p, id) = project();
    for (label, reason) in [("f.freeform", "nothing_recognised"), ("alien.face", "unknown_entity")] {
        let err = p.cli(&["extract-nominal", &id.to_string(), "--faces", label]).unwrap_err();
        assert_eq!(err.code(), reason);
        if label == "f.freeform" {
            assert_eq!(err.items.len(), 1);
        }
    }
    let sid = Uuid::from_bytes([99; 16]);
    let g = geometry(&fixture::build("cube_labelled"));
    let selection = Selection::new(
        EntityId::from_bytes(*id.as_bytes()),
        fid_geo_types::digest(&g),
        SelectionBody::IndexSet(IndexSet::from_indices(Domain::Faces, &[0], 6).unwrap()),
    );
    p.selections.insert(StoredSelection { id: sid, selection });
    let e = p.cli(&["extract-nominal", &id.to_string(), "--selection", &sid.to_string()]).unwrap_err();
    assert_eq!(e.code(), "stale_selection");
    assert!(p.document.journal.is_empty());
    assert!(p.document.nominals.elements().is_empty());
}
#[test]
fn direct_vertices_and_edges_are_derived_in_stable_order() {
    let mut p = Project::new();
    let id = p.body(fixture::build("cube_labelled"));
    let result = p.cli(&["extract-nominal", &id.to_string(), "--edges", "all", "--vertices", "#2", "#1"]).unwrap();
    assert_eq!(rows(field(&result, "created")).len(), 14);
    assert_eq!(p.document.journal.len(), 1);
}
