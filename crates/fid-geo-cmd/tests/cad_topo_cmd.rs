//! GEO.CAD.TOPO.CMD AC-1 through AC-5.
#![allow(clippy::unwrap_used)]
mod geo_common;
use fid_canon::CValue as V;
use fid_geo_cmd::cad_topo::*;
use fid_geo_types::{GeometryElement, PointSet};
use geo_common::*;

#[test]
fn reads_use_encoded_bodies_and_no_journal() {
    check_manifest(&[DESCRIBE_BODY, VALIDATE_BODY]);
    let mut p = Project::new();
    let name = fixture::load("proj_cube/project.json");
    let b = fixture::build(name.get("body").str());
    let hash = fid_geo_cad::body_digest(&b);
    let id = p.body(b).to_string();
    let report = p.cli(&["describe-body", &id, "--json"]).unwrap();
    assert_eq!(s(field(&report, "body_digest")), hash.as_str());
    let counts = field(&report, "counts");
    for (name, n) in
        [("body", 1), ("shells", 1), ("faces", 6), ("loops", 6), ("coedges", 24), ("edges", 12), ("vertices", 8)]
    {
        assert_eq!(field(counts, name), &V::Num(f64::from(n)));
    }
    assert_eq!(field(field(&report, "surface_kinds"), "plane"), &V::Num(6.));
    assert_eq!(rows(field(&report, "ids")).len(), 57);
    assert!(rows(field(&p.cli(&["describe-body", &id, "--page", "1"]).unwrap(), "ids")).is_empty());
    assert!(p.document.journal.is_empty());
    assert_eq!(p.document.activity.len(), 2);
    p.blobs.get_mut(&hash).unwrap().truncate(20);
    assert_eq!(p.cli(&["describe-body", &id]).unwrap_err().code(), "body_corrupt");
    let other = p.add(GeometryElement::PointSet(PointSet::from_points(FRAME, &[[0.; 3]]).unwrap()));
    assert_eq!(p.cli(&["validate-body", &other.to_string()]).unwrap_err().code(), "not_cad_body");
}

#[test]
fn validate_open_loop_and_cap() {
    let mut p = Project::new();
    let name = fixture::load("proj_defects/project.json");
    let id = p.body(fixture::build(name.get("body").str())).to_string();
    let v = p.cli(&["validate-body", &id, "--tolerance", "0.1um", "--json"]).unwrap();
    assert_eq!(rows(field(&v, "defects")).iter().filter(|d| s(field(d, "kind")) == "OpenLoop").count(), 1);
    let v = p.mcp("geo_validate_body", &format!(r#"{{"body":"{id}","cap":0}}"#)).unwrap();
    assert!(rows(field(&v, "defects")).is_empty());
    assert_eq!(p.cli(&["validate-body", &id, "--tolerance", "0.1rad"]).unwrap_err().code(), "bad_quantity");
    assert!(p.document.journal.is_empty());
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn real_blob_store() {
    let mut p = Project::new();
    let body = fixture::build("cube_labelled");
    let path = std::env::temp_dir().join(format!("fid-geo-cmd-cas-{}", std::process::id()));
    let store = fid_store::BlobStore::open(&path).unwrap();
    let addr = store.put_bytes(&fid_geo_cad::encode(&body), Default::default()).unwrap();
    assert_eq!(addr.digest(), fid_geo_cad::body_digest(&body));
    let id = p.body(body);
    let v = describe_body(&p.tree, &store, id, 0).unwrap();
    assert_eq!(s(field(&v, "body_digest")), addr.digest().as_str());
    std::fs::remove_dir_all(path).unwrap();
}
