//! Advisory, opt-in REQ-SCAN.CMP.GPUPV.PVGPU-004 benchmark.
//! cargo test --release -p fid-scan-preview --test benchmark -- --ignored --nocapture
#![allow(clippy::unwrap_used)]
use fid_geo_frame::Rigid;
use fid_geo_types::{FrameRef, Mesh, PointCloud};
use fid_render::frame::graph::{Backend, FrameGraph, WgpuSource};
use fid_scan_cmd::{Cloud, Element, Project};
use fid_scan_preview::{Preview, Query};
use fid_uuid::Uuid;
use std::collections::BTreeMap;

#[test]
#[ignore = "requires a reference GPU and memory for ten million samples"]
fn preview_10m() {
    let graph = FrameGraph::create(&WgpuSource::new(), &[Backend::Dx12, Backend::Vulkan], None).unwrap();
    let mut project = Project::default();
    let [actual, nominal, alignment] = [1, 2, 3].map(Uuid::from_u128);
    let f = FrameRef::from_bytes([1; 16]);
    let points =
        (0..=500).flat_map(|j| (0..=1000).map(move |i| [i as f64 * 0.001, j as f64 * 0.001, 0.])).collect::<Vec<_>>();
    let triangles = (0..500)
        .flat_map(|j| {
            (0..1000).flat_map(move |i| {
                let k = j * 1001 + i;
                [[k, k + 1, k + 1001], [k + 1, k + 1002, k + 1001]]
            })
        })
        .collect::<Vec<_>>();
    let model = Mesh::from_points(f, &points, &triangles).unwrap();
    project.elements.insert(nominal, Element::Mesh(Box::new(model)));
    let samples = (0..10_000_000)
        .map(|i| {
            [(i % 5000) as f64 * 0.0002 + 0.0001, (i / 5000) as f64 * 0.00025 + 0.000125, ((i % 41) - 20) as f64 * 1e-5]
        })
        .collect::<Vec<_>>();
    let scan = PointCloud::from_points(f, &samples).unwrap();
    drop(samples);
    project.elements.insert(actual, Element::Cloud(Box::new(Cloud::new(scan))));
    project.elements.insert(alignment, Element::Alignment { from: f, to: f, pose: Rigid::IDENTITY });
    let query = Query {
        actual: actual.to_string(),
        nominal: nominal.to_string(),
        alignment: alignment.to_string(),
        method: "normal".into(),
        max_distance: 0.005,
        max_angle: 1.,
        max_points: None,
        mode: Some("gpu_display".into()),
    };
    let command = Preview { project: &project, frame: Some(&graph), tessellations: &BTreeMap::new() };
    let start = std::time::Instant::now();
    let handle = command.gpu_display(&query).unwrap();
    graph.device().poll(wgpu::PollType::Wait { submission_index: None, timeout: None }).unwrap();
    let seconds = start.elapsed().as_secs_f64();
    assert_eq!(handle.point_count(), 10_000_000);
    println!(
        "{}",
        serde_json::json!({"adapter":graph.adapter_info().name,"backend":graph.backend().as_str(),"points":handle.point_count(),"triangles":triangles.len(),"seconds":seconds,"target_seconds":2.0})
    );
}
