//! Exercise the project bus, the journal commit hook and a cold replay, with no mock CAD host.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use common::*;
use fid_bus_api::PortKind;
use fid_canon::CValue;
use fid_compose::ProjectRef;
use fid_store::OpenMode;
use fid_surface::Outcome;

#[test]
fn group_edits_survive_reopening_the_project() {
    let base = temp_dir("cad-collections");
    new_project(&base);
    let commit = |command: &str, params: CValue| {
        let mut h = host(plain_host(), PortKind::Cli, roots("work", "export", &base));
        h.open_project(ProjectRef::Handle("root:work/p".to_string()), OpenMode::Write).unwrap();
        let outcome = send(&mut tracker(h.into_transport()), command, params);
        assert_eq!(outcome.outcome, Outcome::Committed, "{outcome:?}");
        text_at(&outcome.result.unwrap(), &["id"]).unwrap()
    };
    let group = commit("geo.create_group@1", obj(&[("name", CValue::Str("fixtures".into()))]));
    let rename = obj(&[("group", CValue::Str(group.clone())), ("name", CValue::Str("jigs".into()))]);
    assert_eq!(commit("geo.rename_group@1", rename), group);
    assert_eq!(commit("geo.delete_group@1", obj(&[("group", CValue::Str("jigs".into()))])), group);
}

#[test]
fn host_mesh_is_available_on_the_project_bus() {
    use fid_compose::{Composition, InProcessHost};
    use fid_geo_cmd::{ElementFacts, GeoEntry, OriginKind, TreeEntry};
    use fid_geo_types::{FrameRef, GeometryElement, Mesh};
    let base = temp_dir("cad-mesh");
    new_project(&base);
    let id = fid_project::Uuid::from_u128(0x0190_0000_0000_4000_8000_0000_0000_0012);
    let composition = Composition::workspace().unwrap().with_geometry_loader(move |namespace, state| {
        assert_ne!(namespace, id);
        let mesh =
            Mesh::from_points(FrameRef::from_bytes([1; 16]), &[[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]], &[[0, 1, 2]])
                .unwrap();
        let element = GeometryElement::Mesh(mesh);
        let facts = ElementFacts::of(&element).unwrap();
        state.tree.insert(
            id,
            TreeEntry::Geometry(Box::new(GeoEntry {
                element,
                facts,
                origin: OriginKind::Imported,
                source_id: Some(id.to_string()),
            })),
        );
        Ok(())
    });
    let mut h =
        InProcessHost::with_host(plain_host(), PortKind::Cli, roots("work", "export", &base), composition).unwrap();
    h.open_project(ProjectRef::Handle("root:work/p".to_string()), OpenMode::Write).unwrap();
    let mut t = tracker(h.into_transport());
    let points = fid_canon::parse(b"[[0.25,0.25,2]]").unwrap();
    let reply =
        send(&mut t, "geo.project_points@1", obj(&[("target", CValue::Str(id.to_string())), ("points", points)]));
    assert_eq!(reply.outcome, Outcome::Computed, "{reply:?}");
    assert!(reply.journal_entry_hash.is_none());
    let CValue::Obj(result) = reply.result.unwrap() else { panic!() };
    let CValue::Obj(summary) = &result["summary"] else { panic!() };
    assert_eq!(summary["hits"], CValue::Num(1.));
}
