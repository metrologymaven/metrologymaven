#![allow(clippy::unwrap_used)]
use fid_geo_frame::Rigid;
use fid_geo_types::{FrameRef, Mesh, PointCloud};
use fid_render::frame::graph::{Backend, FrameGraph, FrameTargets, GraphError, WgpuSource};
use fid_scan_cmd::{Cloud, Element, Project};
use fid_scan_cmp::{DevStatus, DeviationField};
use fid_scan_preview::{cross_check, xcheck::Tolerance, Error, Preview, PreviewField};
use fid_uuid::Uuid;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;

type Point = [f64; 3];
type Geometry = (Vec<Point>, Vec<[u64; 3]>, Vec<Point>);
const NAMES: [&str; 3] = ["panel_scan", "dev_sphere", "dev_cube_edges"];
fn points(tsv: &str) -> Vec<Point> {
    tsv.lines()
        .filter(|line| !line.starts_with('#') && !line.is_empty())
        .map(|line| {
            let mut values = line.split_whitespace().skip(1);
            std::array::from_fn(|_| f64::from_bits(u64::from_str_radix(values.next().unwrap(), 16).unwrap()))
        })
        .collect()
}

fn cube() -> Geometry {
    let vertices = (0..8usize).map(|v| [0, 1, 2].map(|k| if (v >> k) & 1 == 1 { 0.01 } else { -0.01 })).collect();
    let triangles = vec![
        [0, 4, 6],
        [0, 6, 2],
        [1, 3, 7],
        [1, 7, 5],
        [0, 1, 5],
        [0, 5, 4],
        [2, 6, 7],
        [2, 7, 3],
        [0, 2, 3],
        [0, 3, 1],
        [4, 5, 7],
        [4, 7, 6],
    ];
    (vertices, triangles, points(include_str!("../../../fixtures/scan/cmp/dev_cube_edges.tsv")))
}
fn sphere() -> Geometry {
    let mut v = vec![[0., 0., 0.05], [0., 0., -0.05]];
    let mut faces = Vec::new();
    const N: u64 = 32;
    let ix = |i: u64, j: u64| 2 + (i - 1) * (2 * N) + j % (2 * N);
    for i in 1..N {
        let (r, z) = (std::f64::consts::PI * i as f64 / N as f64).sin_cos();
        for j in 0..2 * N {
            let (y, x) = (std::f64::consts::PI * j as f64 / N as f64).sin_cos();
            v.push([0.05 * r * x, 0.05 * r * y, 0.05 * z]);
            let (a, b) = (ix(i, j), ix(i, j + 1));
            if i == 1 {
                faces.push([0, a, b]);
            }
            if i == N - 1 {
                faces.push([1, b, a]);
            } else {
                let (c, d) = (ix(i + 1, j), ix(i + 1, j + 1));
                faces.extend([[a, c, b], [c, d, b]]);
            }
        }
    }
    (v, faces, points(include_str!("../../../fixtures/scan/cmp/dev_sphere.tsv")))
}
#[derive(Deserialize)]
struct Panel {
    cells: u64,
    width: f64,
    height: f64,
    bow: f64,
    amplitude: f64,
    seed: u64,
}
fn panel() -> Geometry {
    let p: Panel = serde_json::from_str(include_str!("../../../fixtures/scan/cmp/panel_scan/panel.json")).unwrap();
    let n = p.cells;
    let at = |i: u64, j: u64| {
        let (u, v) = (i as f64 / n as f64, j as f64 / n as f64);
        [p.width * u, p.height * v, p.bow * (u * u - v * v + 0.7 * u * v)]
    };
    let mut seed = p.seed;
    let (mut vertices, mut faces, mut samples) = (Vec::new(), Vec::new(), Vec::new());
    for j in 0..=n {
        for i in 0..=n {
            let a = j * (n + 1) + i;
            vertices.push(at(i, j));
            if i == n || j == n {
                continue;
            }
            faces.extend([[a, a + 1, a + n + 1], [a + 1, a + n + 2, a + n + 1]]);
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            let mut sample: Point = std::array::from_fn(|k| (at(i, j)[k] + at(i + 1, j)[k] + at(i, j + 1)[k]) / 3.);
            sample[2] += p.amplitude * (2. * seed as f64 / u64::MAX as f64 - 1.);
            samples.push(sample);
        }
    }
    (vertices, faces, samples)
}
fn fixture(name: &str) -> (Project, String, Uuid) {
    let frame = FrameRef::from_bytes([1; 16]);
    let (v, t, pts) = match name {
        "panel_scan" => panel(),
        "dev_sphere" => sphere(),
        _ => cube(),
    };
    let mut project = Project::default();
    let [actual, nominal, alignment] = [1, 2, 3].map(Uuid::from_u128);
    let a = PointCloud::from_points(frame, &pts).unwrap();
    let n = Mesh::from_points(frame, &v, &t).unwrap();
    project.elements.insert(actual, Element::Cloud(Box::new(Cloud::new(a))));
    project.elements.insert(nominal, Element::Mesh(Box::new(n)));
    project.elements.insert(alignment, Element::Alignment { from: frame, to: frame, pose: Rigid::IDENTITY });
    let method = if name == "panel_scan" { "normal" } else { "shortest" };
    let params=json!({"actual":actual.to_string(),"nominal":nominal.to_string(),"alignment":alignment.to_string(),"method":method,"max_distance":0.005,"max_angle":1.0}).to_string();
    project.invoke_mcp("compare_surface_cad", params.as_bytes()).unwrap();
    let id = project.journal[0].outputs[0].0;
    (project, params, id)
}
fn field(p: &Project, id: Uuid) -> Option<&DeviationField> {
    match &p.elements[&id] {
        Element::Field { field, .. } => Some(field),
        _ => None,
    }
}

#[test]
fn marker_is_required_by_command() {
    let defs = fid_scan_preview::command_defs().unwrap();
    assert_eq!(defs.len(), 1);
    let schema = format!("{:?}", defs[0].result_schema);
    assert!(schema.contains("preview") && schema.contains("boolean") && schema.contains("required"));
}
#[test]
fn explicit_no_adapter_and_seeded_failure() {
    for name in NAMES {
        let (p, params, id) = fixture(name);
        let cpu = field(&p, id).unwrap();
        assert!(cpu.valid_indexes().next().is_some());
        let cmd = Preview { project: &p, frame: None, tessellations: &BTreeMap::new() };
        assert_eq!(cmd.invoke_mcp("compare_surface_preview", params.as_bytes()), Err(Error::NO_ADAPTER));
        if name == "panel_scan" {
            let mut wire: Value = serde_json::from_str(&params).unwrap();
            let marked = json!({
            "preview":true,"badge":"scan.cmp.preview_badge",
            "values":cpu.values().iter().map(|v|(*v+5e-6) as f32).collect::<Vec<_>>(),
            "status":cpu.statuses().iter().copied().map(DevStatus::as_str).collect::<Vec<_>>(),
            "params":{"method":wire["method"].take(),"max_distance":0.005,"max_angle":1.0},
            "actual_digest":cpu.provenance().actual_digest.as_str(),"nominal_digest":cpu.provenance().nominal_digest.as_str()
            });
            let fault: PreviewField = serde_json::from_value(marked).unwrap();
            let check = cross_check(cpu, &fault, Tolerance::default()).unwrap();
            assert!(!check.passed(), "{name}");
            assert_eq!(check.within_tolerance, 0.);
            assert_eq!(check.status_agreement, 1.);
            assert!(check.worst_index.is_some());
        }
        assert_eq!(p.journal.len(), 1);
    }
}

#[test]
fn validate_wgsl() {
    for source in [include_str!("../shaders/preview.wgsl"), include_str!("../shaders/display.wgsl")] {
        let module = naga::front::wgsl::parse_str(source).unwrap();
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty())
            .validate(&module)
            .unwrap();
    }
}

#[test]
fn xcheck() {
    let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
    std::fs::create_dir_all(&target).unwrap();
    let path = target.join("scan-preview-xcheck.json");
    let mut failures = Vec::new();
    let mut fixtures = Vec::new();
    let source = WgpuSource::new();
    for backend in [Backend::Vulkan, Backend::Dx12, Backend::Software] {
        let mut graph = match FrameGraph::create(&source, &[backend], None) {
            Ok(g) => g,
            Err(GraphError::NoAdapter { .. }) => continue,
            Err(e) => {
                failures.push(e.to_string());
                continue;
            }
        };
        for name in NAMES {
            let (p, params, id) = fixture(name);
            let cmd = Preview { project: &p, frame: Some(&graph), tessellations: &BTreeMap::new() };
            let q = serde_json::from_str(&params).unwrap();
            let cpu = field(&p, id).unwrap();
            let start = std::time::Instant::now();
            let gpu = cmd.invoke_mcp("compare_surface_preview", params.as_bytes()).unwrap();
            let ms = start.elapsed().as_secs_f64() * 1000.;
            assert!(gpu.preview());
            assert_eq!(gpu.status().len(), cpu.len());
            let check = cross_check(cpu, &gpu, Tolerance::default()).unwrap();
            fixtures.push(json!({"fixture":name,"adapter":graph.adapter_info().name,"backend":backend.as_str(),"tolerance":check.tolerance,"shares":{"within":check.within_tolerance,"status":check.status_agreement},"failures":check.failures,"worst_index":check.worst_index,"worst_m":check.worst_m,"common_valid":check.common_valid,"elapsed_ms":ms}));
            if !check.passed() {
                failures.push(format!("{name}: {backend:?}"));
            }
            if name == "panel_scan" {
                let shown = cmd
                    .invoke_cli(
                        "compare",
                        "surface-preview",
                        &[
                            "--actual",
                            &Uuid::from_u128(1).to_string(),
                            "--nominal",
                            &Uuid::from_u128(2).to_string(),
                            "--alignment",
                            &Uuid::from_u128(3).to_string(),
                            "--method",
                            "normal",
                            "--max-distance",
                            "5 mm",
                            "--max-angle",
                            "1 rad",
                            "--json",
                        ],
                    )
                    .unwrap();
                assert_eq!(shown.status(), gpu.status());
                let display = cmd.gpu_display(&q).unwrap();
                assert!(display.preview());
                let marker = serde_json::to_value(&display).unwrap();
                assert_eq!(marker["preview"], true);
                assert!(marker.get("values").is_none());
                assert_eq!(display.badge(), "scan.cmp.preview_badge");
                let targets = FrameTargets::new(&graph, 640, 320).unwrap();
                let samples = p.cloud(Uuid::from_u128(1)).unwrap();
                let clip = (0..samples.data.len())
                    .map(|i| {
                        let v = samples.data.point(i).unwrap();
                        [(v[0] * 10. - 1.) as f32, (v[1] * 20. - 1.) as f32]
                    })
                    .collect::<Vec<_>>();
                let pass =
                    display.into_pass(&graph, &targets, &clip, &[[0., 0., 1., 1.], [1., 1., 0., 1.]], 999).unwrap();
                graph.register(pass).unwrap();
                graph.render(&targets, wgpu::Color::BLACK).unwrap();
            }
            assert_eq!(p.journal.len(), 1);
        }
    }
    let mut report = json!({"schema_version":1,"fixtures":fixtures,"failures":failures});
    if fixtures.is_empty() && failures.is_empty() {
        report["skipped"] = json!("no_adapter");
    }
    std::fs::write(path, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
    assert!(failures.is_empty(), "{failures:?}");
}
