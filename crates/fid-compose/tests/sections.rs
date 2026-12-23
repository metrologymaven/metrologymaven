//! JOB.ACC.07 through the composed project: sections of an imported part, their comparison, and
//! the same answers after the project is closed and opened again.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;
use common::*;
use fid_bus_api::PortKind;
use fid_canon::CValue as V;
use fid_compose::{Composition, InProcessHost, ProjectRef};
use fid_geo_cmd::scan_def::text;
use fid_geo_cmd::{ElementFacts, GeoEntry, OriginKind, TreeEntry};
use fid_geo_types::{FrameRef, GeometryElement, Mesh};
use fid_project::Uuid;
use fid_store::OpenMode;
use fid_surface::Outcome;
use std::path::Path;

/// A closed plate 60 x 40 mm of the given thickness, outward normals.
fn plate(top: f64) -> Mesh {
    let p: Vec<[f64; 3]> =
        (0..8).map(|i| [0.06 * f64::from(i & 1), 0.04 * f64::from(i >> 1 & 1), top * f64::from(i >> 2 & 1)]).collect();
    let quads: [[u64; 4]; 6] = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
    let t: Vec<[u64; 3]> = quads.iter().flat_map(|q| [[q[0], q[1], q[2]], [q[0], q[2], q[3]]]).collect();
    Mesh::from_points(FrameRef::from_bytes([1; 16]), &p, &t).unwrap()
}

fn session(base: &Path, mode: OpenMode) -> Track {
    let composition = Composition::workspace().unwrap().with_geometry_loader(|_, state| {
        for (key, top) in [(1, 0.002), (2, 0.0021)] {
            let element = GeometryElement::Mesh(plate(top));
            let facts = ElementFacts::of(&element).unwrap();
            let id = Uuid::from_u128(key);
            let entry = GeoEntry { element, facts, origin: OriginKind::Imported, source_id: Some(id.to_string()) };
            state.tree.insert(id, TreeEntry::Geometry(Box::new(entry)));
        }
        Ok(())
    });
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
fn first(result: &V) -> String {
    let V::Obj(fields) = result else { panic!() };
    let V::Arr(outputs) = &fields["outputs"] else { panic!() };
    text_at(&outputs[0], &["element"]).unwrap()
}
fn at<'a>(v: &'a V, k: &str) -> &'a V {
    let V::Obj(o) = v else { panic!() };
    &o[k]
}

#[test]
fn twenty_sections_are_cut_and_compared_on_the_project_bus() {
    let base = temp_dir("sections");
    let dir = new_project(&base);
    let mut t = session(&base, OpenMode::Write);
    let id = |k| text(&Uuid::from_u128(k).to_string());
    let section = commit(
        &mut t,
        "compare.section_create@1",
        &[
            ("definition", text("parallel:x0=0.0015,step=0.003,count=20")),
            ("actual", id(2)),
            ("nominal", id(1)),
            ("alignment", text("none")),
        ],
    );
    let handle = first(&section);
    let params = [("section", text(&handle)), ("spacing", V::Num(0.001)), ("max_distance", V::Num(0.0005))];
    let result = commit(&mut t, "compare.section_compare@1", &params);
    let V::Arr(planes) = at(at(&result, "report"), "planes") else { panic!() };
    assert_eq!(planes.len(), 20);
    for row in planes {
        let (V::Num(max), V::Num(min)) = (at(row, "max"), at(row, "min")) else { panic!() };
        assert!((max - 1e-4).abs() < 1e-12 && min.abs() < 1e-12);
    }
    drop(t);
    // Reopening replays both entries and checks every digest; the same question has the same answer.
    let mut t = session(&base, OpenMode::Write);
    assert_eq!(commit(&mut t, "compare.section_compare@1", &params), result);
    let bad = send(&mut t, "compare.section_create@1", obj(&[("definition", text("single:z=0"))]));
    assert_eq!(bad.outcome, Outcome::Failed);
    assert_eq!(journal_headers(&dir).len(), 3);
}

#[test]
fn a_thickness_map_and_its_limits_survive_a_reopen() {
    let base = temp_dir("thickness");
    let dir = new_project(&base);
    let mut t = session(&base, OpenMode::Write);
    let source = text(&Uuid::from_u128(1).to_string());
    let params = [("source", source), ("max_thickness", V::Num(0.01)), ("method", text("ray"))];
    let map = commit(&mut t, "compare.thickness_wall@1", &params);
    let limits = [("field", text(&first(&map))), ("min", V::Num(0.001)), ("max", V::Num(0.01))];
    let result = commit(&mut t, "compare.thickness_stats@1", &limits);
    let V::Arr(rows) = at(at(&result, "report"), "regions") else { panic!() };
    // The corners of a box have a diagonal normal; what counts here is that every vertex is reported.
    let count = |k: &str| if let V::Num(n) = at(&rows[0], k) { *n } else { panic!() };
    assert_eq!(count("below") + count("within") + count("above") + count("no_match"), 8.);
    drop(t);
    let mut t = session(&base, OpenMode::Write);
    assert_eq!(commit(&mut t, "compare.thickness_stats@1", &limits), result);
    assert_eq!(journal_headers(&dir).len(), 3);
}

#[test]
fn freshly_imported_meshes_are_merged_and_the_merge_survives_a_reopen() {
    let base = temp_dir("merge");
    let dir = new_project(&base);
    let ids = V::Arr([1, 2].map(|k| text(&Uuid::from_u128(k).to_string())).to_vec());
    let mut t = session(&base, OpenMode::Write);
    let result = commit(&mut t, "mesh.merge_meshes@1", &[("meshes", ids.clone())]);
    let merged = text(&first(&result));
    drop(t);
    let mut t = session(&base, OpenMode::Write);
    assert_eq!(commit(&mut t, "mesh.merge_meshes@1", &[("meshes", ids)]), result);
    // The merged mesh is there to be read after the reopen.
    let checked = send(&mut t, "mesh.check_defects@1", obj(&[("mesh", merged)]));
    assert_eq!(checked.outcome, Outcome::Computed);
    let V::Arr(inputs) = at(at(&result, "report"), "inputs") else { panic!() };
    assert!(inputs.len() == 2 && inputs.iter().all(|m| at(m, "triangles") == &V::Num(12.)));
    // The merge and its repeat; reading is not journalled.
    assert_eq!(journal_headers(&dir).len(), 2);
}
