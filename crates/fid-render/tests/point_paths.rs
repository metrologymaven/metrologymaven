#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use fid_render::{
    frame::{graph::*, tier::PointRasterPath as Path},
    lod::{attr::*, raster::*},
};
use fid_render_oracle::{
    fixtures::{fixture, ortho},
    raster,
};
use fid_uuid::Uuid;
use fid_view_state::draw::{Scene, Sprite};
fn software() -> Option<FrameGraph> {
    match FrameGraph::create(&WgpuSource::new(), &[Backend::Software], None) {
        Ok(graph) => Some(graph),
        Err(GraphError::NoAdapter { .. }) if !cfg!(windows) => {
            fid_render_oracle::gate::unchecked("a test of the point paths").unwrap();
            None
        }
        Err(e) => panic!("{e:?}"),
    }
}
fn draw(g: &mut FrameGraph, path: Path, pass: PointPass) -> raster::Image {
    let width = pass.view.viewport.width_px;
    let height = pass.view.viewport.height_px;
    let targets = FrameTargets::new_srgb(g, width, height).unwrap();
    g.reset_passes();
    let n = pass.chunk.points.len();
    assert_eq!(pass.register(g, Some(path)).unwrap(), path);
    g.render(&targets, wgpu::Color::BLACK).unwrap();
    let rect = Rect { x: 0, y: 0, width, height };
    assert_eq!(g.render_info().points.displayed, n as u64);
    raster::Image {
        rgba: g.read_colour(&targets, rect).unwrap(),
        ids: g.read_id(&targets, rect).unwrap(),
        depth: g.read_depth(&targets, rect).unwrap().into_iter().map(f64::from).collect(),
    }
}
#[test]
fn compact_grid_all_available_paths_match_independent_cpu_oracle() {
    let Some(mut graph) = software() else {
        return;
    };
    assert_eq!(std::mem::size_of::<Packed>(), 12);
    let view = ortho(512, 512);
    let pos = (0..512 * 512)
        .map(|i| [((i % 512) as f64 - 255.5) * 3. / 512., (255.5 - (i / 512) as f64) * 3. / 512., i as f64 / 262144.])
        .collect::<Vec<_>>();
    let attrs = vec![Attributes { rgb: Some([1., 0.25, 0.]), ..Default::default() }; pos.len()];
    let sprites = pos
        .iter()
        .enumerate()
        .map(|(i, &position)| Sprite { id: [17, i as u32], colour: [1., 0.25, 0.], position, size_px: 1 })
        .collect();
    let scene = Scene { meshes: vec![], points: vec![(Uuid::from_u128(17), sprites)], ..Scene::default() };
    let expected = raster::render(&scene, &view, [512, 512], raster::Path::Points).unwrap();
    let before = pos.clone();
    let packed = Chunk::pack(&pos, None, &attrs).unwrap();
    assert_eq!(pos, before);
    for path in [Path::Sprites, Path::TwoPass32, Path::Compute64] {
        if !supported(&graph, path) {
            eprintln!("NOT CHECKED: {path:?} unsupported on test adapter");
            continue;
        }
        let actual = draw(
            &mut graph,
            path,
            PointPass {
                view: view.clone(),
                chunk: packed.clone(),
                style: Style::default(),
                material: material(&attrs, Mode::Rgb, &[]).0,
                render_id: 17,
                index_base: 0,
                total: pos.len() as u64,
            },
        );
        for i in 0..100 {
            let k = (i * 2657) % pos.len();
            assert_eq!(actual.ids[k], [17, k as u32]);
        }
        assert!(actual.ids == expected.ids, "{path:?} mismatched IDs");
        for (a, b) in actual.rgba.iter().zip(&expected.rgba) {
            assert!((0..4).all(|k| a[k].abs_diff(b[k]) <= 1));
        }
        for (a, b) in actual.depth.iter().zip(&expected.depth) {
            assert!((a - b).abs() < 2e-6);
        }
    }
}
#[test]
fn attributes_and_hatching_leave_pick_ids_unchanged() {
    let Some(mut g) = software() else {
        return;
    };
    let (scene, view) = fixture("points-bins").unwrap();
    let pos = scene.points[0].1.iter().map(|v| v.position).collect::<Vec<_>>();
    let lut = (0..10).map(|i| [14 + i * 19, 52 + i * 9, 204 - i * 8, 255]).collect::<Vec<_>>();
    let mut attrs: Vec<_> = (0..1000).map(|i| Attributes { bin: Some(i % 10), ..Default::default() }).collect();
    let draw_pass = |g: &mut FrameGraph, a: &[Attributes], style: Style| {
        let (m, diag) = material(a, Mode::Deviation, &lut);
        assert_eq!(diag, None);
        draw(
            g,
            Path::Sprites,
            PointPass {
                view: view.clone(),
                chunk: Chunk::pack(&pos, None, a).unwrap(),
                style,
                material: m,
                render_id: 7,
                index_base: 0,
                total: 1000,
            },
        )
    };
    let style = Style { size_px: 7., excluded: [1., 0., 1.], ..Style::default() };
    let normal = draw_pass(&mut g, &attrs, style);
    for a in attrs.iter_mut().take(100) {
        a.excluded = true;
    }
    for a in attrs.iter_mut().skip(100).take(50) {
        a.indeterminate = true;
    }
    let excluded = draw_pass(&mut g, &attrs, style);
    let isolated = draw_pass(&mut g, &attrs, Style { isolate: Some(2), ..style });
    let hatch = draw_pass(&mut g, &attrs, Style { hatch: true, ..style });
    let edl = draw_pass(&mut g, &attrs, Style { edl: true, ..style });
    for other in [&excluded, &isolated, &hatch, &edl] {
        assert!(other.ids == normal.ids);
    }
    let mut seen = vec![false; 1000];
    let mut striped = vec![false; 1000];
    for (i, &[id, index]) in normal.ids.iter().enumerate() {
        if id == 0 {
            continue;
        }
        let n = index as usize;
        seen[n] = true;
        assert_eq!(normal.rgba[i], lut[n % 10], "{n}");
        if n < 100 {
            assert_eq!(excluded.rgba[i], [255, 0, 255, 255]);
        } else if n % 10 == 2 {
            assert_eq!(isolated.rgba[i], normal.rgba[i]);
        } else {
            assert!(isolated.rgba[i][2] < normal.rgba[i][2]);
        }
        striped[n] |= hatch.rgba[i] != excluded.rgba[i];
        assert_eq!(edl.rgba[i], excluded.rgba[i]);
    }
    assert!(seen.iter().all(|&v| v));
    assert!(striped.iter().enumerate().all(|(i, &x)| x == (100..150).contains(&i)));
    assert_eq!(material(&attrs, Mode::Timestamp, &lut).1, Some(Diagnostic::ModeUnavailable(Mode::Timestamp)));
}

#[test]
fn settings_choose_sprites_and_a_foreshortened_surfel() {
    use fid_canon::CValue as V;
    use fid_render::lod::{cache, trav, Settings};
    let config = Settings::from_resolved([
        (POINT_PATH, &V::Str("sprites".into())),
        (POINT_SPLAT, &V::Str("hqs_surfel".into())),
        (cache::GPU_MEM_FRACTION, &V::Num(0.25)),
        (cache::UPLOAD_PER_FRAME, &V::U64(1024)),
        (trav::POINT_BUDGET, &V::U64(5000)),
    ])
    .unwrap();
    assert_eq!(config.point_budget, 5000);
    let budget = config.budget(1 << 20).unwrap();
    assert_eq!((budget.bytes, budget.per_frame), (1 << 18, 1024));
    assert!(Settings::from_resolved([(POINT_PATH, &V::Str("invalid".into()))]).is_err());
    let Some(mut graph) = software() else {
        return;
    };
    let pass = PointPass {
        view: ortho(96, 96),
        chunk: Chunk::pack(&[[0.; 3]], Some(&[[1., 0., 0.]]), &[Attributes::default()]).unwrap(),
        style: Style { size_px: 48., ..Style::default() },
        material: Material::Stepped(vec![[178, 14, 42, 255]]),
        render_id: 17,
        index_base: 0,
        total: 1,
    };
    let targets = FrameTargets::new_srgb(&graph, 96, 96).unwrap();
    assert_eq!(config.register(pass, &mut graph), Ok(Path::Sprites));
    graph.render(&targets, wgpu::Color::BLACK).unwrap();
    let ids = graph.read_id(&targets, Rect { x: 0, y: 0, width: 96, height: 96 }).unwrap();
    assert_eq!(ids[65 * 96 + 48][0], 17);
    assert_eq!(ids[48 * 96 + 65][0], 0);
}

#[test]
fn intersecting_surfels_resolve_each_visible_pixel_on_every_path() {
    let Some(mut graph) = software() else {
        return;
    };
    eprintln!("Point raster adapter: {:?}", graph.adapter_info());
    // The nearer vertical surfel hides only the middle of the horizontal
    // one. The third centre lies beyond the right edge of the viewport.
    let pos = [[0., 0., 0.], [0., 0., 1.], [1.75, 0., 2.]];
    let normals = [[0., 1., 0.], [1., 0., 0.], [0., 0., 1.]];
    let attrs = [0, 1, 2].map(|bin| Attributes { bin: Some(bin), ..Default::default() });
    let chunk = Chunk::pack(&pos, Some(&normals), &attrs).unwrap();
    let lut = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]];
    let pass = || PointPass {
        view: ortho(96, 96),
        chunk: chunk.clone(),
        style: Style { size_px: 48., oriented: true, ..Style::default() },
        material: Material::Stepped(lut.to_vec()),
        render_id: 17,
        index_base: 73,
        total: 3,
    };
    let expected = draw(&mut graph, Path::Sprites, pass());
    for (x, y, i) in [(48, 48, 1), (65, 48, 0), (48, 65, 1), (90, 48, 2)] {
        let k = y * 96 + x;
        assert_eq!(expected.ids[k], [17, 73 + i as u32]);
        assert_eq!(expected.rgba[k], lut[i]);
        assert!((expected.depth[k] - (7. + pos[i][2]) / 9.9).abs() < 2e-6);
    }
    for path in [Path::TwoPass32, Path::Compute64] {
        if !supported(&graph, path) {
            eprintln!("NOT CHECKED: {path:?} unsupported on test adapter");
            continue;
        }
        let actual = draw(&mut graph, path, pass());
        assert_eq!(actual.ids[48 * 96 + 65], [17, 73], "{path:?} lost the exposed horizontal surfel");
        for (k, id) in expected.ids.iter().enumerate() {
            assert_eq!(actual.ids[k], *id, "{path:?} ID at ({}, {})", k % 96, k / 96);
            assert_eq!(actual.rgba[k], expected.rgba[k], "{path:?} colour at {k}");
            assert!((actual.depth[k] - expected.depth[k]).abs() < 2e-6, "{path:?} depth at {k}");
        }
    }
}

#[test]
fn shifted_squares_in_the_same_pixel_keep_their_exposed_edges() {
    let Some(mut graph) = software() else {
        return;
    };
    // Both centres fall in column 48. The rear point is 0.75 px to
    // the right, which gives it an extra visible column at x = 72.
    let pos = [[0., 0., 1.], [0.75 / 32., 0., 0.]];
    let chunk = Chunk::pack(&pos, None, &[Attributes::default(); 2]).unwrap();
    for path in [Path::Sprites, Path::TwoPass32, Path::Compute64] {
        if !supported(&graph, path) {
            continue;
        }
        let pass = PointPass {
            view: ortho(96, 96),
            chunk: chunk.clone(),
            style: Style { size_px: 48., ..Style::default() },
            material: Material::Rgb(vec![[1., 0., 0., 1.], [0., 1., 0., 1.]]),
            render_id: 7,
            index_base: 0,
            total: 2,
        };
        let image = draw(&mut graph, path, pass);
        assert_eq!(image.ids[48 * 96 + 71], [7, 0], "{path:?}");
        assert_eq!(image.ids[48 * 96 + 72], [7, 1], "{path:?}");
        assert_eq!(image.ids[48 * 96 + 73], [0, 0], "{path:?}");
    }
}

fn hue([r, g, b, _]: [u8; 4]) -> f64 {
    let [r, g, b] = [r, g, b].map(f64::from);
    let hi = r.max(g).max(b);
    let range = hi - r.min(g).min(b);
    let sector = if hi == r {
        (g - b) / range
    } else if hi == g {
        (b - r) / range + 2.
    } else {
        (r - g) / range + 4.
    };
    (60. * sector).rem_euclid(360.)
}
#[test]
fn lighting_changes_lightness_at_depth_edges_with_sub_degree_hue_drift() {
    let Some(mut graph) = software() else {
        return;
    };
    let lut: Vec<_> = (0..10).map(|i| [14 + i * 19, 52 + i * 9, 204 - i * 8, 255]).collect();
    let mut pos = vec![];
    let mut attrs = vec![];
    for i in 0..10 {
        let x = (f64::from(i) - 4.5) * 3. / 4.;
        for (y, z) in [(-0.375, 0.), (0.375, 1.)] {
            pos.push([x, y, z]);
            attrs.push(Attributes { bin: Some(i), ..Default::default() });
        }
    }
    let pass = |edl| PointPass {
        view: ortho(160, 64),
        chunk: Chunk::pack(&pos, None, &attrs).unwrap(),
        material: Material::Stepped(lut.clone()),
        style: Style { size_px: 16., edl, ..Style::default() },
        render_id: 7,
        index_base: 0,
        total: 20,
    };
    let a = draw(&mut graph, Path::Sprites, pass(false));
    let b = draw(&mut graph, Path::Sprites, pass(true));
    assert!(a.ids == b.ids);
    for (i, &expected) in lut.iter().enumerate() {
        let k = 32 * 160 + i * 16 + 8;
        let (before, lit) = (a.rgba[k], b.rgba[k]);
        assert_eq!(before, expected);
        assert_ne!(before, lit);
        let delta = (hue(before) - hue(lit)).abs();
        assert!(delta.min(360. - delta) < 1., "{before:?} to {lit:?} gave {delta}");
    }
}
