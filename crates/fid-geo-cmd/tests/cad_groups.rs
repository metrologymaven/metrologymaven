//! GEO.CAD.GROUP AC-1 through AC-7.
#![allow(clippy::unwrap_used)]
mod geo_common;
use fid_dep::EdgesSet;
use fid_geo_cad::{Label, TopologyId};
use fid_geo_cmd::{
    cad_groups::{TopologyLookup, COMMANDS},
    geometry::Context,
};
use fid_geo_sel::{query::CadMembership, EntityId};
use fid_uuid::Uuid;
use geo_common::*;

#[test]
fn uuid_reference_wins_over_another_collections_name() {
    let mut p = Project::new();
    for kind in ["group", "layer"] {
        let create = format!("create-{kind}");
        let delete = format!("delete-{kind}");
        let first = p.cli(&[&create, "--name", "original"]).unwrap();
        let id = s(field(&first, "id"));
        let other = p.cli(&[&create, "--name", id]).unwrap();
        let deleted = p.cli(&[&delete, id]).unwrap();
        assert_eq!(s(field(&deleted, "id")), id);
        let survivor = Uuid::parse(s(field(&other, "id"))).unwrap();
        assert!(p.tree.contains_key(&survivor));
        assert!(!p.tree.contains_key(&Uuid::parse(id).unwrap()));
    }
}

struct Bracket(Uuid, Vec<String>);
impl TopologyLookup for Bracket {
    fn body_exists(&self, id: Uuid) -> bool {
        self.0 == id
    }
    fn face(&self, id: Uuid, label: &str) -> Option<TopologyId> {
        if self.body_exists(id) && self.1.iter().any(|s| s == label) {
            Label::new(label).map(TopologyId::Imported)
        } else {
            None
        }
    }
    fn unique_face(&self, label: &str) -> Option<(Uuid, TopologyId)> {
        self.face(self.0, label).map(|f| (self.0, f))
    }
}
#[test]
fn group_assignment_layer_move_and_exact_replay() {
    check_manifest(&COMMANDS);
    let project = fixture::load("../bracket_groups/project.json");
    let topo = Bracket(
        Uuid::parse(project.get("body").str()).unwrap(),
        project.get("faces").arr().iter().map(|v| v.str().into()).collect(),
    );
    let mut p = Project::new();
    let gid = p.run(|d, c| {
        let mut c = Context {
            tx: c.tx,
            source: c.source,
            topology: &topo,
            selections: c.selections,
            principal: c.principal,
            cancel: c.cancel,
            recording: false,
        };
        for (name, faces) in project.get("layers").obj() {
            d.invoke_cli(&mut c, &["create-layer", "--name", name]).unwrap();
            let mut assign = vec!["assign-layer", name, "--add"];
            assign.extend(faces.arr().iter().map(|v| v.str()));
            d.invoke_cli(&mut c, &assign).unwrap();
        }
        let start = d.journal.len();
        let create = ["create-group", "--name", "datum_faces", "--json"];
        d.invoke_cli(&mut c, &create).unwrap();
        d.invoke_cli(&mut c, &["assign-group", "datum_faces", "--add", "f3", "f1", "f2"]).unwrap();
        assert_eq!(d.journal.len(), start + 2);
        let (&gid, g) = d.collections.groups().first_key_value().unwrap();
        let members = g.members.iter().map(|m| m.face.as_ref().unwrap().clone()).collect::<Vec<_>>();
        assert_eq!(members, ["f1", "f2", "f3"].map(|s| topo.face(topo.0, s).unwrap()));
        assert_eq!(d.collections.group(EntityId::from_bytes(*gid.as_bytes())).unwrap().len(), 3);
        d.invoke_cli(&mut c, &["assign-layer", "L2", "--add", "f1"]).unwrap();
        for layer in d.collections.layers().values() {
            assert_eq!(layer.members.iter().any(|m| m.face == topo.face(topo.0, "f1")), layer.name == "L2");
        }
        assert_eq!(d.journal.len(), start + 3);
        assert_eq!(d.invoke_cli(&mut c, &create).unwrap_err().code(), "name_taken");
        assert_eq!(
            d.invoke_cli(&mut c, &["assign-group", "datum_faces", "--add", "f4", "missing"]).unwrap_err().code(),
            "unknown_member"
        );
        assert_eq!(d.journal.len(), start + 3);
        assert_eq!(d.collections.groups()[&gid].members.len(), 3);
        assert!(d.journal.iter().all(|e| e.principal.branch() == Some("agent/geometry")));
        gid
    });
    let mut replay = Project::new();
    replay.run(|d, c| {
        let mut c = Context {
            tx: c.tx,
            source: c.source,
            topology: &topo,
            selections: c.selections,
            principal: c.principal,
            cancel: c.cancel,
            recording: false,
        };
        d.replay_exact(&mut c, &p.document.journal).unwrap();
    });
    assert_eq!(p.document.collections, replay.document.collections);
    assert_eq!(p.document.journal, replay.document.journal);
    let deps = (1..=25).map(|n| EdgesSet::new(Uuid::from_bytes([n; 16]), vec![gid]).unwrap()).collect::<Vec<_>>();
    p.edges.apply(&deps).unwrap();
    let e = p.cli(&["delete-group", "datum_faces"]).unwrap_err();
    assert_eq!(e.code(), "in_use");
    assert_eq!(e.items.len(), 20);
    assert!(p.document.collections.groups().contains_key(&gid));
}

#[test]
fn names_visibility_and_deletion() {
    let mut p = Project::new();
    let long = "λ".repeat(128);
    p.cli(&["create-group", "--name", &long]).unwrap();
    assert_eq!(p.cli(&["create-layer", "--name", &long]).unwrap_err().code(), "name_taken");
    assert_eq!(p.cli(&["create-layer", "--name", &"λ".repeat(129)]).unwrap_err().code(), "bad_name");
    p.cli(&["rename-group", &long, "--name", "Datum"]).unwrap();
    p.cli(&["create-layer", "--name", "datum"]).unwrap();
    p.cli(&["rename-layer", "datum", "--name", "new"]).unwrap();
    for (cmd, visible) in [("hide-layer", false), ("show-layer", true)] {
        p.cli(&[cmd, "new"]).unwrap();
        assert_eq!(p.document.collections.layers().values().next().unwrap().visible, visible);
    }
    p.cli(&["delete-layer", "new"]).unwrap();
    p.cli(&["delete-group", "Datum"]).unwrap();
    assert!(p.edges.is_empty());
    assert_eq!(p.document.journal.len(), 8);
}
