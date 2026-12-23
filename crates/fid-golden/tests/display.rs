//! End-to-end render evidence, read back entirely from the selected wgpu device.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use fid_render::{
    headless::{render_offscreen, HeadlessError, Options, Renderer},
    shade::{
        clipr::clip_box,
        mesh::{meshlets, pick, EdgeCache},
        oit::Quality,
    },
};
use fid_render_oracle::{
    fixtures::{fixture, ortho, plane},
    probe::{probe, ResultPixel},
    raster::{render, Path},
};
use fid_types::Digest;
use fid_uuid::Uuid;
use fid_view::{
    draw::*,
    named::{self, export, restore, Context, Store},
    state::{LegendLayoutRef, References},
    state::{Projection, ViewState},
};
use std::collections::BTreeSet;

fn software() -> Option<Renderer> {
    match Renderer::new(true) {
        Ok(g) => Some(g),
        Err(HeadlessError::NoAdapter) if !cfg!(windows) => {
            fid_render_oracle::gate::unchecked("a test of the display modes").unwrap();
            None
        }
        Err(e) => panic!("{e:?}"),
    }
}
const OPTIONS: Options = Options {
    force_software: true,
    quality: Quality::REPORT,
    read_ids: true,
    absolute_f32_control: false,
    background: [0., 0., 0., 1.],
    ..Options::REPORT
};
#[test]
fn headless_manifest_triangle_ids_and_exaggeration() {
    let (mut scene, view) = fixture("golden-cube").unwrap();
    assert!(matches!(
        render_offscreen(&scene, &view, [65536, 480], OPTIONS),
        Err(HeadlessError::SizeExceedsAdapterLimit)
    ));
    let mut cache = EdgeCache::default();
    assert_eq!(cache.features(&scene.meshes[0]).unwrap().len(), 12);
    let Some(mut renderer) = software() else {
        return;
    };
    let a = renderer.render(&scene, &view, [640, 480], OPTIONS).unwrap();
    let b = renderer.render(&scene, &view, [640, 480], OPTIONS).unwrap();
    assert!(a.manifest.adapter.contains("software"));
    assert_eq!(a.manifest.image_sha256, b.manifest.image_sha256);
    assert_eq!(a.manifest.scene_digest, scene.digest());
    assert_eq!(a.manifest.view_digest, view.digest().unwrap());
    for [id, primitive] in a.ids.iter().copied().filter(|v| v[0] != 0) {
        assert_eq!(primitive / 2 + 101, id);
    }
    assert_eq!(a.stats.tri_total, 12);
    let p = pick(&scene.meshes[0], [101, 0], [0.25, 0.25, 0.5]).unwrap();
    scene.meshes[0].exaggeration = 100;
    for v in &mut scene.meshes[0].vertices {
        v.deviation_m = 0.001;
    }
    let x = renderer.render(&scene, &view, [640, 480], OPTIONS).unwrap();
    assert_eq!(x.stats.exaggerated, Some(100));
    assert_ne!(a.rgba, x.rgba);
    assert_eq!(pick(&scene.meshes[0], [101, 0], [0.25, 0.25, 0.5]), Some(p));
    scene.meshes[0].vertices[0].position[0] = f64::NAN;
    assert!(matches!(renderer.render(&scene, &view, [640, 480], OPTIONS), Err(HeadlessError::NonFiniteVertex)));
}
#[test]
fn clip_and_interior_probe() {
    let Some(mut gpu) = software() else {
        return;
    };
    let (mut scene, view) = fixture("cube-clipcap").unwrap();
    let a = gpu.render(&scene, &view, [179, 135], OPTIONS).unwrap();
    let p = probe([179, 135], &a.rgba, &a.ids, &[[107, 1]]).unwrap();
    let ResultPixel::Visible { colour, .. } = p[0] else { panic!("expected cap") };
    assert!(colour[0] > colour[1] && colour[1] > colour[2]);
    scene.meshes[0].cap_id = None;
    let b = gpu.render(&scene, &view, [179, 135], OPTIONS).unwrap();
    assert!(b.ids.iter().all(|id| id[0] != 107));
    let (cloud, mut view) = fixture("cloud-1m").unwrap();
    view.clips = clip_box([-0.25; 3], [0.25; 3]).unwrap().to_vec();
    let frame = gpu.render(&cloud, &view, [320, 320], OPTIONS).unwrap();
    assert!(frame.ids.iter().any(|id| id[0] == 7));
    for id in frame.ids.iter().filter(|id| id[0] == 7) {
        let p = cloud.points[0].1[id[1] as usize].position;
        assert!(p.iter().all(|v| v.abs() <= 0.25));
    }
}
#[test]
fn probe_headless_lut_and_occlusion() {
    let Some(mut gpu) = software() else { return };
    let (mut scene, view) = fixture("points-bins").unwrap();
    let size = [640, 640];
    let frame = gpu.render(&scene, &view, size, OPTIONS).unwrap();
    let queries: Vec<_> = (0..1000).map(|i| [7, i]).collect();
    let points = probe(size, &frame.rgba, &frame.ids, &queries).unwrap();
    assert_eq!(points, probe(size, &frame.rgba, &frame.ids, &queries).unwrap());
    for (i, r) in points.iter().enumerate() {
        let ResultPixel::Visible { colour, .. } = r else { panic!("missing sprite {i}") };
        let lut = fid_render_oracle::fixtures::lut(i as u32);
        assert!(lut
            .iter()
            .enumerate()
            .all(|(k, &c)| colour[k].abs_diff(fid_render_oracle::raster::srgb(c.into())) <= 2));
    }
    scene.meshes.push(plane(11, 0.5, [1., 0., 0.]));
    let occluded = gpu.render(&scene, &view, size, OPTIONS).unwrap();
    assert_eq!(probe(size, &occluded.rgba, &occluded.ids, &[[7, 500]]).unwrap(), [ResultPixel::NotVisible]);
}

#[test]
fn opaque_depth_occludes_hidden_layers_and_preserves_uncovered_colour() {
    let Some(mut gpu) = software() else {
        return;
    };
    let (mut scene, mut view) = fixture("transp-stack").unwrap();
    // Green is opaque. The red plane behind it must have no effect, even
    // when it is submitted first or K-buffer writes precede depth tests.
    view.transparency.remove(1);
    let mut front = scene.meshes.pop().unwrap();
    for v in &mut front.vertices {
        v.position[0] *= 0.5;
    }
    let back = scene.meshes.remove(0);
    let size = [128, 128];
    let centre = 64 * 128 + 64;
    let opaque = gpu.render(&scene, &view, size, OPTIONS).unwrap();
    assert_eq!(opaque.ids[centre][0], 2);
    for quality in [Quality::Weighted, Quality::KBuffer(4), Quality::REPORT, Quality::Stochastic] {
        let opts = Options { quality, ..OPTIONS };
        scene.meshes.insert(0, back.clone());
        let hidden = gpu.render(&scene, &view, size, opts).unwrap();
        assert_eq!(hidden.ids, opaque.ids);
        assert_eq!(hidden.rgba, opaque.rgba, "{quality:?}");
        scene.meshes.push(front.clone());
        let mixed = gpu.render(&scene, &view, size, opts).unwrap();
        scene.meshes.remove(0);
        let visible = gpu.render(&scene, &view, size, opts).unwrap();
        assert_eq!(mixed.rgba, visible.rgba, "{quality:?}");
        assert_eq!(mixed.ids[centre][0], 3);
        if quality != Quality::Stochastic {
            let [r, g, b, _] = mixed.rgba[centre];
            assert!(r == 0 && g > 0 && b > 0 && g.abs_diff(b) <= 2, "{quality:?} {r} {g} {b}");
        }
        scene.meshes.pop();
    }
}

#[test]
fn coplanar_near_plane_layers_follow_full_id_order() {
    let Some(mut gpu) = software() else {
        return;
    };
    let (mut scene, mut view) = fixture("transp-stack").unwrap();
    let size = [96, 96];
    view.camera.near_m = 1.;
    for (i, m) in scene.meshes.iter_mut().enumerate() {
        for v in &mut m.vertices {
            v.position[2] = 2.;
        }
        for t in &mut m.triangles {
            t.id = [1, 2 * i as u32 + t.id[1]];
        }
    }
    let expected = render(&scene, &view, size, Path::Transp).unwrap();
    assert!(expected.rgba[48 * 96 + 45][2] > 0);
    for quality in [Quality::REPORT, Quality::KBuffer(4)] {
        for _ in 0..2 {
            let frame = gpu.render(&scene, &view, size, Options { quality, ..OPTIONS }).unwrap();
            assert_eq!(frame.ids, expected.ids);
            for (gpu, cpu) in frame.rgba.iter().zip(&expected.rgba) {
                assert!((0..4).all(|i| gpu[i].abs_diff(cpu[i]) <= 2), "{quality:?} {gpu:?} {cpu:?}");
            }
            scene.meshes.reverse();
        }
    }
}

#[test]
fn five_metre_triangle_preserves_original_edges_after_subdivision() {
    let Some(mut gpu) = software() else {
        return;
    };
    let (mut scene, mut view) = fixture("transp-stack").unwrap();
    scene.meshes.truncate(1);
    view.transparency.clear();
    view.camera.projection = Projection::Ortho { height_m: 6. };
    for v in &mut scene.meshes[0].vertices {
        v.position[0] *= 2.5;
        v.position[1] *= 2.5;
    }
    for mode in [MeshDisplayMode::ShadedEdges, MeshDisplayMode::Wireframe] {
        scene.meshes[0].mode = mode;
        let size = [192, 192];
        let expected = render(&scene, &view, size, Path::Edges).unwrap();
        let frame = gpu.render(&scene, &view, size, OPTIONS).unwrap();
        for (index, (gpu, cpu)) in frame.rgba.iter().zip(&expected.rgba).enumerate() {
            assert!((0..4).all(|i| gpu[i].abs_diff(cpu[i]) <= 2), "{mode:?} {index} {gpu:?} {cpu:?}");
        }
    }
}

#[test]
fn order_independent_linear_blending() {
    let Some(mut gpu) = software() else {
        return;
    };
    let (mut scene, mut view) = fixture("transp-stack").unwrap();
    let size = [128, 128];
    let expected = render(&scene, &view, size, Path::Transp).unwrap();
    for quality in [Quality::KBuffer(4), Quality::Weighted, Quality::REPORT, Quality::Stochastic] {
        let opts = Options { quality, ..OPTIONS };
        let a = gpu.render(&scene, &view, size, opts).unwrap();
        scene.meshes.reverse();
        let b = gpu.render(&scene, &view, size, opts).unwrap();
        let centre = 64 * 128 + 64;
        assert_eq!(a.ids[centre][0], 3);
        for (lhs, rhs) in a.rgba.iter().zip(&b.rgba) {
            assert!((0..4).all(|k| lhs[k].abs_diff(rhs[k]) <= 2), "{quality:?} {lhs:?} {rhs:?}");
        }
        if matches!(quality, Quality::KBuffer(_) | Quality::Report(_)) {
            for (lhs, rhs) in a.rgba.iter().zip(&expected.rgba) {
                assert!((0..4).all(|k| lhs[k].abs_diff(rhs[k]) <= 2), "{quality:?} {lhs:?} {rhs:?}");
            }
        }
    }
    view.transparency[2].alpha = 0.05;
    let c = gpu.render(&scene, &view, size, OPTIONS).unwrap();
    assert_eq!(c.ids[64 * 128 + 64][0], 2);
    for i in 4..=7 {
        let mesh = plane(i, -0.1 * f64::from(i), [0.2, 0.7, 0.1]);
        view.transparency.push(fid_view::state::TransparencyEntry { entity: mesh.entity, alpha: 0.35 });
        scene.meshes.push(mesh);
    }
    let overflow = Options { quality: Quality::KBuffer(4), ..OPTIONS };
    let a = gpu.render(&scene, &view, size, overflow).unwrap();
    scene.meshes.reverse();
    let b = gpu.render(&scene, &view, size, overflow).unwrap();
    assert!(a.rgba.iter().zip(&b.rgba).all(|(x, y)| (0..4).all(|k| x[k].abs_diff(y[k]) <= 2)));
}

struct All;
impl References for All {
    fn has_entity(&self, _: &Uuid) -> bool {
        true
    }
    fn has_colormap(&self, _: &Digest) -> bool {
        true
    }
    fn has_label_set(&self, _: &Uuid) -> bool {
        true
    }
    fn has_legend_layout(&self, _: &LegendLayoutRef) -> bool {
        true
    }
}
#[test]
fn named_view_images() {
    let Some(mut gpu) = software() else {
        return;
    };
    let package = export::read(include_bytes!("../../../fixtures/viz/named-views/namedviews.json")).unwrap();
    let (scene, _) = fixture("scene-doc-small").unwrap();
    let mut store = Store::default();
    for v in package.views.values() {
        let state = fid_view::state::parse_canonical(&v.payload).unwrap();
        let image = gpu.render(&scene, &state, [160, 120], OPTIONS).unwrap();
        let mut allocate = || Ok(v.id);
        store.viewports.insert("main".into(), state);
        let mut ctx = Context { store: &mut store, refs: &All, allocate: &mut allocate };
        let saved = named::save_view(&mut ctx, named::Save { viewport: "main".into(), name: v.name.clone() }).unwrap();
        ctx.store.viewports.insert("main".into(), ortho(64, 64));
        named::restore_view(&mut ctx, named::Restore { view_id: saved.view_id, viewport: None }).unwrap();
        let failures =
            restore::check_restore(&store.viewports["main"], &image.rgba, [1; 4], &BTreeSet::new(), |state| {
                gpu.render(&scene, state, [160, 120], OPTIONS).map(|f| f.rgba).map_err(|_| named::Error::RenderFailed)
            })
            .unwrap();
        assert_eq!(failures, 0);
    }
}

#[test]
fn clusters() {
    let (s, mut view) = fixture("mesh-bunny-like").unwrap();
    let clusters = meshlets(&s.meshes[0]).unwrap();
    assert!(clusters.iter().all(|c| (64..=128).contains(&c.count)));
    assert_eq!(clusters.iter().map(|c| c.count).sum::<u32>(), 100_000);
    let Some(mut gpu) = software() else { return };
    // The full mesh is behind the left frustum plane. An empty image alone
    // would also pass if the device had shaded and discarded the triangles.
    view.camera.eye_m[0] = 20.;
    view.camera.target_m[0] = 20.;
    let image = gpu.render(&s, &view, [160, 120], OPTIONS).unwrap();
    use fid_render::frame::tier::CapabilityTier;
    if matches!(image.manifest.tier, CapabilityTier::T0 | CapabilityTier::T1) {
        assert!(image.stats.meshlets_culled > 0);
        assert_eq!(image.stats.tri_displayed, 0);
    }
    assert!(image.ids.iter().all(|&id| id == [0, 0]));
}

fn far_origin() -> (Scene, ViewState) {
    // The camera crosses a binary32 rounding boundary at the centre of the sweep.
    let x = 10000. + 2f64.powi(-11);
    let mut scene = Scene::default();
    for i in 0..2 {
        let mut m = plane(i + 1, f64::from(i) * 1e-6, if i == 0 { [1., 0., 0.] } else { [0., 0., 1.] });
        for v in &mut m.vertices {
            v.position[0] = x + 0.002 * (v.position[0] + 2. * f64::from(i) - 1.);
            v.position[1] *= 0.001;
        }
        scene.meshes.push(m);
    }
    let mut view = ortho(1920, 1080);
    view.camera.projection = Projection::Ortho { height_m: 0.001 };
    view.camera.eye_m[0] = x;
    view.camera.target_m[0] = x;
    (scene, view)
}
#[test]
fn far_origin_step_sweep() {
    let Some(mut gpu) = software() else {
        return;
    };
    let (scene, base) = far_origin();
    for control in [false, true] {
        let mut columns = Vec::new();
        for frame in 0..120 {
            let mut view = base.clone();
            let x = base.camera.eye_m[0] + (f64::from(frame) - 60.) * 1e-9;
            view.camera.eye_m[0] = x;
            view.camera.target_m[0] = x;
            let image = gpu
                .render(
                    &scene,
                    &view,
                    [1920, 1080],
                    Options { absolute_f32_control: control, read_ids: false, ..OPTIONS },
                )
                .unwrap();
            let row = &image.rgba[540 * 1920..541 * 1920];
            let col = row.iter().position(|px| px[2] > px[0]).unwrap_or(1920);
            columns.push(col);
        }
        let jitter = columns.windows(2).map(|p| p[0].abs_diff(p[1])).max().unwrap();
        eprintln!("absolute f32 {control}, max edge shift {jitter} px");
        assert_eq!(jitter > 1, control);
    }
}

/// Run with --release --ignored --nocapture on a registered REQ-005 machine.
/// Report end-to-end timing including uploads and readback, without implying
/// any throughput result on the software builder.
#[test]
#[ignore = "requires REQ-005 reference hardware and the 10M-triangle memory budget"]
fn reference_10m_meshlets() {
    let mut renderer = Renderer::new(false).unwrap();
    let (mut scene, view) = fixture("mesh-bunny-like").unwrap();
    let source = scene.meshes.pop().unwrap();
    for i in 0..100u32 {
        let mut m = source.clone();
        m.entity = Uuid::from_u128(u128::from(i) + 1);
        for v in &mut m.vertices {
            v.position[0] += 2.0 * f64::from(i % 10);
            v.position[1] += 2.0 * f64::from(i / 10);
        }
        for t in &mut m.triangles {
            t.id[0] = i + 1;
        }
        scene.meshes.push(m);
    }
    let start = std::time::Instant::now();
    let image = renderer.render(&scene, &view, [1920, 1080], Options::default()).unwrap();
    let elapsed = start.elapsed();
    assert!(!image.manifest.adapter.contains("software"));
    assert_eq!(image.stats.tri_total, 10_000_000);
    eprintln!("REQ-005 {} {:?} frame={elapsed:?} {:?}", image.manifest.adapter, image.manifest.tier, image.stats);
}
