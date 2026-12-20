#![allow(clippy::unwrap_used)]
use fid_geo_types::{FrameRef, Mesh};
use fid_scan_cmd::{Element, Project};
use fid_uuid::Uuid;
#[test]
fn write_once_replay_and_refusal() {
    let m = Mesh::from_points(
        FrameRef::from_bytes([1; 16]),
        &[[0., 0., 0.], [1., 0., 0.], [1., 1., 0.], [0., 1., 0.], [0.5, 0.5, 1.]],
        &[[0, 1, 4], [1, 2, 4], [2, 3, 4], [3, 0, 4]],
    )
    .unwrap();
    let mut p = Project::default();
    let id = Uuid::MAX;
    p.elements.insert(id, Element::Mesh(Box::new(m)));
    let mut replay = p.clone();
    assert_eq!(
        p.invoke_cli("mesh", "fill-hole", &["--mesh", &id.to_string(), "--loop", "3"]).unwrap_err().code,
        "scan.mesh.unknown_loop"
    );
    assert_eq!(
        p.invoke_cli("mesh", "smooth", &["--mesh", &id.to_string(), "--max-displacement", "0"]).unwrap_err().code,
        "scan.mesh.invalid_parameter"
    );
    assert!(p.journal.is_empty());
    p.invoke_cli("mesh", "fill-hole", &["--mesh", &id.to_string(), "--loop", "0", "--json"]).unwrap();
    let output = p.journal[0].outputs[0].0;
    assert_eq!(p.mesh(output).unwrap().synthesized(4), Some(true));
    p.invoke_mcp("mesh_smooth", format!(r#"{{"mesh":"{output}","max_displacement":0.001}}"#).as_bytes()).unwrap();
    assert_eq!(p.mesh(p.journal[1].outputs[0].0).unwrap().synthesized(4), Some(true));
    for entry in &p.journal {
        replay.replay(entry).unwrap();
    }
    assert_eq!(p.journal, replay.journal);
}
