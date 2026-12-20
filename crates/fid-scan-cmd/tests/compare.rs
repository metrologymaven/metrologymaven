#![allow(clippy::unwrap_used)]
use fid_geo_frame::Rigid;
use fid_geo_ooc::{to_chunks, ChunkCache, LayoutParams, MemStore};
use fid_geo_types::{AttributeSet, FrameRef, Mesh, PointBuffer, PointCloud};
use fid_scan_cmd::{Cloud, Element, Project, Selection};
use fid_uuid::Uuid;
fn fixture() -> Project {
    let frame = FrameRef::from_bytes([1; 16]);
    let mut p = Project::default();
    let pts = [[0., 0., 0.], [0.2, 0., 0.], [0.2, 0.1, 0.], [0., 0.1, 0.]];
    let plate = Mesh::from_points(frame, &pts, &[[0, 1, 2], [0, 2, 3]]).unwrap();
    p.elements.insert(Uuid::from_u128(1), Element::Mesh(Box::new(plate)));
    let normals = [vec![0.; 4], vec![0.; 4], vec![1.; 4]];
    let c = PointCloud::new(
        frame,
        PointBuffer::from_points(&pts),
        AttributeSet { normal: Some(normals), ..Default::default() },
    )
    .unwrap();
    p.elements.insert(Uuid::from_u128(2), Element::Cloud(Box::new(Cloud::new(c))));
    let cloud = PointCloud::from_points(
        frame,
        &(0..100).map(|i| [0.005 + i as f64 * 0.001, 0.025, if i < 50 { 0.00015 } else { 0. }]).collect::<Vec<_>>(),
    )
    .unwrap();
    p.elements.insert(Uuid::from_u128(3), Element::Cloud(Box::new(Cloud::new(cloud))));
    p.elements.insert(Uuid::from_u128(4), Element::Alignment { from: frame, to: frame, pose: Rigid::IDENTITY });
    p
}
#[test]
fn references_share_a_field_schema_and_replay() {
    let mut p = fixture();
    let actual = Uuid::from_u128(3);
    for i in [1, 2] {
        let reference = Uuid::from_u128(i);
        p.invoke_cli(
            "compare",
            "surface-actual",
            &[
                "--actual",
                &actual.to_string(),
                "--reference",
                &reference.to_string(),
                "--method",
                "normal",
                "--max-distance",
                "0.2",
            ],
        )
        .unwrap();
        let id = p.journal.last().unwrap().outputs[0].0;
        let Element::Field { field, .. } = &p.elements[&id] else {
            assert!(matches!(p.elements[&id], Element::Field { .. }));
            return;
        };
        for k in 0..100 {
            let expected = if k < 50 { 0.00015 } else { 0. };
            assert!((field.value(k).unwrap() - expected).abs() < 1e-10);
        }
        let prov = std::str::from_utf8(field.provenance_json()).unwrap();
        assert!(prov.contains(r#""nominal_kind":"actual""#));
        if i == 2 {
            assert!(prov.contains("reference_normal"));
        }
        p.invoke_cli("compare", "surface-bin", &["--field", &id.to_string(), "--bands", "0,0.0001"]).unwrap();
    }
    assert_eq!(p.journal.len(), 2);
    assert_eq!(
        p.invoke_cli(
            "compare",
            "surface-actual",
            &[
                "--actual",
                &actual.to_string(),
                "--reference",
                &actual.to_string(),
                "--method",
                "normal",
                "--max-distance",
                "0.2"
            ]
        )
        .unwrap_err()
        .code,
        "scan.cmp.reference_normals_missing"
    );
    let mut replay = fixture();
    for e in &p.journal {
        replay.replay(e).unwrap();
    }
}
#[test]
fn stream_invariance_and_stale_selection() {
    let mut p = fixture();
    let (actual, nominal, alignment) = (Uuid::from_u128(3), Uuid::from_u128(1), Uuid::from_u128(4));
    let raw = format!(
        r#"{{"actual":"{actual}","nominal":"{nominal}","alignment":"{alignment}","method":"normal","max_distance":0.005,"max_angle":1}}"#
    );
    p.invoke_mcp("compare_surface_cad", raw.as_bytes()).unwrap();
    for max_chunk_points in [5, 64] {
        let mut other = fixture();
        let store = MemStore::new();
        let manifest =
            to_chunks(&other.cloud(actual).unwrap().data, &store, &LayoutParams { max_chunk_points }).unwrap();
        other
            .invoke_chunked("compare_surface_cad", raw.as_bytes(), &manifest, &store, &ChunkCache::new(4 << 20))
            .unwrap();
        assert_eq!(other.journal, p.journal);
    }
    let sel = Uuid::from_u128(8);
    p.selections.insert(sel, Selection { target: actual, digest: fid_types::Digest::TOMBSTONE, mask: vec![true; 100] });
    let stale = raw.replace('}', &format!(r#","actual_selection":"{sel}"}}"#));
    assert_eq!(p.invoke_mcp("compare_surface_cad", stale.as_bytes()).unwrap_err().code, "scan.cmp.stale_selection");
    assert_eq!(p.journal.len(), 1);
}
