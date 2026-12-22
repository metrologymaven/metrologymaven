//! Imported scans through the composed project: registered, merged and split, and the same answers
//! after the project is closed and opened again.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;
use common::*;
use fid_bus_api::PortKind;
use fid_canon::CValue as V;
use fid_compose::{Composition, InProcessHost, ProjectRef};
use fid_geo_cmd::scan_def::text;
use fid_geo_cmd::{ElementFacts, GeoEntry, OriginKind, TreeEntry};
use fid_geo_types::{AttributeSet, FrameRef, GeometryElement, PointBuffer, PointCloud};
use fid_project::Uuid;
use fid_store::OpenMode;
use fid_surface::Outcome;
use std::path::Path;

/// A scan of 60 by 40 points 0.5 mm apart on a surface with bumps, lifted by `z`.
fn scan(x0: f64, z: f64) -> PointCloud {
    let (mut points, mut normal) = (Vec::new(), [Vec::new(), Vec::new(), Vec::new()]);
    for i in 0..2400 {
        let (x, y) = (x0 + 0.0005 * f64::from(i % 60), 0.0005 * f64::from(i / 60));
        let (u, v) = (x / 0.006, y / 0.005);
        let slope = [0.25 * u.cos() * v.cos(), -0.3 * u.sin() * v.sin()];
        let len = (slope[0] * slope[0] + slope[1] * slope[1] + 1.).sqrt();
        points.push([x, y, z + 0.0015 * u.sin() * v.cos()]);
        [-slope[0] / len, -slope[1] / len, 1. / len].iter().zip(&mut normal).for_each(|(c, n)| n.push(*c));
    }
    let attrs = AttributeSet { normal: Some(normal), ..Default::default() };
    PointCloud::new(FrameRef::from_bytes([1; 16]), PointBuffer::from_points(&points), attrs).unwrap()
}

fn session(base: &Path, mode: OpenMode) -> Track {
    let composition = Composition::workspace().unwrap().with_geometry_loader(|_, state| {
        for (key, x0, z) in [(1, 0., 0.), (2, 0.01, 0.0001)] {
            let element = GeometryElement::PointCloud(scan(x0, z));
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

fn commit(t: &mut Track, command: &str, params: &[(&str, V)]) -> Vec<String> {
    let response = send(t, command, obj(params));
    assert_eq!(response.outcome, Outcome::Committed, "{command}: {response:?}");
    let V::Obj(result) = response.result.unwrap() else { panic!() };
    let V::Arr(outputs) = &result["outputs"] else { panic!() };
    outputs.iter().map(|o| text_at(o, &["element"]).unwrap()).collect()
}

#[test]
fn imported_scans_register_merge_and_split_on_the_project_bus() {
    let base = temp_dir("scan-groups");
    new_project(&base);
    let scans = [1, 2].map(|k| Uuid::from_u128(k).to_string());
    let pair = |more: &[(&'static str, V)]| {
        let mut p =
            vec![("moving", text(&scans[1])), ("fixed", text(&scans[0])), ("max_corr_distance", V::Num(0.0003))];
        p.extend(more.iter().cloned());
        p
    };
    let list = |ids: &[&String]| V::Arr(ids.iter().map(|s| text(s)).collect());
    let merged;
    {
        let mut t = session(&base, OpenMode::Write);
        // One iteration is not enough: a report and no element.
        assert!(commit(&mut t, "cloud.register_pair@1", &pair(&[("max_iterations", V::Num(1.))])).is_empty());
        let placed = commit(&mut t, "cloud.register_pair@1", &pair(&[]));
        assert_eq!(placed.len(), 2);
        // Both scans of the pair in one mesh.
        let settings = [("resolution", 0.0005), ("max_gap", 0.001), ("overlap_distance", 0.0003)];
        let mut mesh: Vec<_> = settings.map(|(k, v)| (k, V::Num(v))).into();
        mesh.extend([("scans", list(&[&placed[0], &placed[1]])), ("rule", text("local_noise"))]);
        assert_eq!(commit(&mut t, "mesh.polygonize_scans@1", &mesh).len(), 1);
        merged = commit(&mut t, "cloud.merge_clouds@1", &[("clouds", list(&[&placed[1], &placed[0]]))]);
        assert_eq!(merged.len(), 1);
    }
    let mut t = session(&base, OpenMode::Write);
    assert_eq!(commit(&mut t, "cloud.split_cloud@1", &[("cloud", text(&merged[0])), ("by", text("scan"))]).len(), 2);
    // Imported clouds that no command has read yet in this session.
    assert_eq!(
        commit(&mut t, "cloud.group_clouds@1", &[("clouds", list(&[&scans[1], &scans[0]])), ("name", text("raw"))])
            .len(),
        1
    );
}
