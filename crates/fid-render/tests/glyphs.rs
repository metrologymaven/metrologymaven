#![allow(clippy::unwrap_used, clippy::panic, clippy::expect_used)]
use fid_geo_frame::{Frame, FrameId, FrameKind, FrameTree, Rigid, Transform};
use fid_render::{
    glyph::{
        actor::*,
        panel::Panel,
        path::*,
        stylus::{self, Display, Element, Glyph, Status, StylusSpec},
    },
    headless::{HeadlessError, Options, Renderer},
    scene::idtab::*,
    shade::back::is_seen,
};
use fid_render_oracle::{fixtures::ortho, raster};
use fid_uuid::Uuid;
use fid_view_state::{
    draw::*,
    state::{Projection, ViewState},
};
use std::collections::BTreeSet;

fn software() -> Option<Renderer> {
    match Renderer::new(true) {
        Ok(r) => Some(r),
        Err(HeadlessError::NoAdapter) if !cfg!(windows) => {
            fid_render_oracle::gate::unchecked("a test of the glyphs").unwrap();
            None
        }
        Err(e) => panic!("{e:?}"),
    }
}
fn camera(w: u32, h: u32, px_per_m: f64) -> ViewState {
    let mut view = ortho(w, h);
    view.camera.projection = Projection::Ortho { height_m: f64::from(h) / px_per_m };
    view
}
fn rigid(p: Point) -> Rigid {
    Rigid::new([[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]], p).unwrap()
}
fn csv(row: &str) -> [f64; 5] {
    row.split(',').map(|s| s.parse::<f64>().unwrap()).collect::<Vec<_>>().try_into().unwrap()
}

#[test]
fn five_greyscale_patterns_touch_pick_and_zoom() {
    let mut line = PathPolyline { vertices: vec![], segments: vec![] };
    for row in include_str!("../../../fixtures/viz/path-5kinds/steps.csv").lines() {
        let mut cells = row.split(',');
        let step = Uuid::from_u128(cells.next().unwrap().parse().unwrap());
        let kind = match cells.next().unwrap() {
            "rapid" => MoveKind::Rapid,
            "approach" => MoveKind::Approach,
            "touch" => MoveKind::Touch,
            "scan" => MoveKind::Scan,
            "retract" => MoveKind::Retract,
            _ => panic!(),
        };
        let y = cells.next().unwrap().parse::<f64>().unwrap();
        let from = line.vertices.len();
        line.vertices.extend([[-0.12, y, 0.], [0.12, y, 0.]]);
        line.segments.push(Segment { from, to: from + 1, step, kind });
    }
    let mut ids = IdTable::new();
    let Some(mut r) = software() else {
        return;
    };
    for zoom in [1., 0.1, 10.] {
        let view = camera(320, 128, 1000. * zoom);
        let meshes = Pen::default().draw(&line, &view, &mut ids).unwrap();
        let image = r.render(&Scene { meshes, ..Scene::default() }, &view, [320, 128], Options::default()).unwrap();
        let touch = image.ids[64 * 320..65 * 320].iter().position(|p| p[0] == 3).unwrap();
        let picked = ids.resolve(image.ids[64 * 320 + touch][0]).unwrap().unwrap();
        assert_eq!(picked, Slot::Live(Identity::Derived(DerivedId { source: Uuid::from_u128(3), op: ViewOp::Leader })));
        assert_eq!((0..128).filter(|&y| image.ids[y * 320 + touch][0] == 3).count(), 2);
        if zoom != 1. {
            continue;
        }
        let grey =
            |[red, green, blue, _]: [u8; 4]| (30 * u32::from(red) + 59 * u32::from(green) + 11 * u32::from(blue)) / 100;
        let mut lengths = BTreeSet::new();
        for y in [96, 80, 64, 48, 32] {
            let row = &image.rgba[320 * y..320 * (y + 1)];
            let width = row[40..].iter().take_while(|&&pixel| grey(pixel) != grey(row[0])).count();
            assert!(width > 0 && lengths.insert(width));
        }
        assert_eq!(lengths, BTreeSet::from([3, 6, 9, 15, 24]));
    }
}

#[test]
fn stations_at_10km_match_analytic_mask_and_follow_tree() {
    let mut tree = FrameTree::new();
    let mut nodes = vec![];
    let mut centres = vec![];
    for (i, row) in include_str!("../../../fixtures/viz/stations-3/centres.csv").lines().enumerate() {
        let [x, y, z, u, v] = csv(row);
        centres.push((u as usize, v as usize));
        let id = FrameId::from_bytes([i as u8 + 1; 16]);
        tree.insert(Frame {
            id,
            name: format!("station-{i}"),
            kind: FrameKind::Instrument,
            parent: Some(tree.world()),
            to_parent: Transform::Rigid(rigid([x, y, z])),
        })
        .unwrap();
        nodes.push(Node {
            entity: Uuid::from_u128(11 + i as u128),
            kind: Kind::Station,
            frame: id,
            size_px: 6,
            axes: false,
            mesh: None,
        });
    }
    let mut view = camera(384, 192, 1000.);
    view.camera.eye_m[0] = 10000.;
    view.camera.target_m[0] = 10000.;
    let mut table = IdTable::new();
    let mut scene = Scene::default();
    assert!(draw(&nodes, &tree, &view, &mut table, &mut scene).unwrap().is_empty());
    let Some(mut r) = software() else {
        return;
    };
    let image = r.render(&scene, &view, [384, 192], Options::default()).unwrap();
    let cpu = raster::render(&scene, &view, [384, 192], raster::Path::Mesh).unwrap();
    let rows = include_str!("../../../fixtures/viz/stations-3/golden.txt")
        .lines()
        .map(|s| s.parse::<usize>().unwrap())
        .collect::<Vec<_>>();
    for (i, &(u, v)) in centres.iter().enumerate() {
        let id = i as u32 + 1;
        let mut count = 0;
        for (j, &len) in rows.iter().enumerate() {
            let start = (v - 12 + j) * 384 + u;
            for index in start - len / 2..start + len / 2 {
                assert_eq!(image.ids[index][0], id);
                assert_eq!(cpu.ids[index][0], id);
                assert!(image.rgba[index].iter().zip(cpu.rgba[index]).all(|(a, b)| a.abs_diff(b) <= 2));
                count += 1;
            }
        }
        assert_eq!(image.ids.iter().filter(|p| p[0] == id).count(), count);
        assert_eq!(image.ids[384 * v + u][0], id);
    }
    tree.reparent(nodes[0].frame, tree.world(), Transform::Rigid(rigid([10000., 0., 0.]))).unwrap();
    nodes[1].frame = FrameId::from_bytes([9; 16]);
    let mut next = Scene::default();
    let notes = draw(&nodes, &tree, &view, &mut table, &mut next).unwrap();
    assert_eq!(notes, [Diagnostic::UnresolvedFrame { entity: nodes[1].entity, frame: nodes[1].frame }]);
    let image = r.render(&next, &view, [384, 192], Options::default()).unwrap();
    assert_eq!(image.ids[96 * 384 + 192][0], 1);
    assert_eq!(image.ids[121 * 384 + 71][0], 0);
    assert!(!image.ids.iter().any(|id| id[0] == 2));
}

#[test]
fn fixture_mesh_ids_are_rebound_at_every_pixel() {
    let tree = FrameTree::new();
    let view = camera(96, 96, 1000.);
    let mut scene = Scene::default();
    let mut ids = IdTable::new();
    let source = Mesh {
        entity: Uuid::from_u128(100),
        vertices: [[-0.032, -0.032, 0.], [0.032, -0.032, 0.], [0., 0.032, 0.]]
            .map(|p| Vertex::at(p, [0., 0., 1.]))
            .to_vec(),
        triangles: vec![Triangle {
            corners: [0, 1, 2],
            colour: [1., 0.5, 0.2],
            id: [99, 23],
            paint: Default::default(),
        }],
        cap_id: None,
        mode: Default::default(),
        exaggeration: 1,
    };
    let node = Node {
        entity: Uuid::from_u128(8),
        kind: Kind::Fixture,
        frame: tree.world(),
        size_px: 48,
        axes: false,
        mesh: Some(&source),
    };
    assert!(draw(&[node], &tree, &view, &mut ids, &mut scene).unwrap().is_empty());
    let Some(mut r) = software() else {
        return;
    };
    let image = r.render(&scene, &view, [96, 96], Options::default()).unwrap();
    assert_eq!(image.ids.iter().filter(|&&p| p == [1, 23]).count(), 2048);
    assert!(image.ids.iter().all(|&p| p == [1, 23] || p == [0, 0]));
}

/// The back of a surface is drawn duller, so whatever is drawn to face the viewer has to show its front.
#[test]
fn what_faces_the_viewer_shows_its_front() {
    let tree = FrameTree::new();
    for eye in [[0., 0., 1.], [1., 0.4, -0.7], [-0.5, -2., 0.3]] {
        let mut view = camera(96, 96, 1000.);
        view.camera.eye_m = eye;
        view.camera.up = [0.1, 0.9, 0.3];
        let mut ids = IdTable::new();
        let mut scene = Scene::default();
        let kinds = [Kind::Instrument, Kind::Station, Kind::Machine, Kind::Fixture];
        let nodes: Vec<_> = (8..)
            .zip(kinds)
            .map(|(id, kind)| Node {
                entity: Uuid::from_u128(id),
                kind,
                frame: tree.world(),
                size_px: 48,
                axes: true,
                mesh: None,
            })
            .collect();
        assert!(draw(&nodes, &tree, &view, &mut ids, &mut scene).unwrap().is_empty());
        let mut panel = Panel::new(Uuid::from_u128(9), &view, &mut ids).unwrap();
        panel.rect([5., 5., 40., 20.], [1.; 3]);
        panel.fill(&[vec![[50., 50.], [70., 55.], [60., 80.]], vec![[58., 60.], [60., 70.], [63., 58.]]], [1.; 3]);
        scene.meshes.push(panel.into_mesh());
        assert!(scene.meshes.iter().all(|m| !m.triangles.is_empty()));
        assert_eq!(is_seen(&scene.meshes, &view, None, &|| false), Some(false), "{eye:?}");
    }
}

fn star() -> (StylusSpec, Vec<Point>) {
    let mut elements = vec![];
    let mut centres = vec![];
    for row in include_str!("../../../fixtures/viz/stylus-star/tips.csv").lines() {
        let [x, y, z, radius_m, diameter] = csv(row);
        let centre_m = [x, y, z];
        centres.push(centre_m);
        elements.push(Element::Ball { centre_m, radius_m });
        // Arms terminate at the inner tangent of the ball.
        elements.push(Element::Shank { start_m: [0.; 3], end_m: centre_m.map(|v| v * 0.75), radius_m: diameter * 0.5 });
    }
    (StylusSpec { elements }, centres)
}
#[test]
fn star_radius_and_step_transforms_match_cpu() {
    let (spec, tips) = star();
    for delta in [[0.; 3], [0.0001, -0.0002, 0.]] {
        let mut view = camera(1080, 1080, 100000.);
        let mut scene = Scene::default();
        let glyph = Glyph { source: Uuid::from_u128(3), display: Display::Head, pose: rigid(delta) };
        assert_eq!(glyph.draw(&spec, &mut view, &mut IdTable::new(), &mut scene), Ok(Status::Physical));
        let cpu = raster::render(&scene, &view, [1080, 1080], raster::Path::Mesh).unwrap();
        for (i, p) in tips.iter().enumerate() {
            let (cx, cy) = (540. + 100000. * (p[0] + delta[0]), 540. - 100000. * (p[1] + delta[1]));
            let mut min = [1080; 2];
            let mut max = [0; 2];
            for (index, &id) in cpu.ids.iter().enumerate() {
                if id == [1, 2 * i as u32] {
                    let q = [index % 1080, index / 1080];
                    for k in 0..2 {
                        min[k] = min[k].min(q[k]);
                        max[k] = max[k].max(q[k]);
                    }
                }
            }
            for (k, c) in [cx, cy].into_iter().enumerate() {
                let radius = (max[k] + 1 - min[k]) as f64 / 2.;
                assert!((radius - 100.).abs() <= 0.5, "tip {i} {radius}");
                assert!((min[k] as f64 + radius - c).abs() <= 1.);
            }
        }
    }
}
#[test]
fn invalid_dimensions_do_not_partially_build() {
    let (mut spec, _) = star();
    let glyph = Glyph { source: Uuid::from_u128(3), display: Display::Ghost, pose: rigid([0.; 3]) };
    let mut view = camera(320, 320, 20000.);
    for radius_m in [-0.001, 0., f64::NAN, f64::INFINITY] {
        spec.elements.push(Element::Ball { centre_m: [0.; 3], radius_m });
        let mut ids = IdTable::new();
        let mut scene = Scene::default();
        assert_eq!(glyph.draw(&spec, &mut view, &mut ids, &mut scene), Err(stylus::Error::InvalidStylus));
        assert!(view.transparency.is_empty() && scene.meshes.is_empty() && ids.live_count() == 0);
        spec.elements.pop();
    }
}
#[test]
fn step_three_ghost_and_swept_disc_have_approximate_style() {
    let mut view = camera(320, 320, 20000.);
    let mut ids = IdTable::new();
    let Some(mut r) = software() else {
        return;
    };
    let swept = StylusSpec {
        elements: vec![
            Element::Disc { centre_m: [0.; 3], axis: [0., 0., 1.], radius_m: 0.004, thickness_m: 0.0005 },
            Element::Extension { start_m: [0.; 3], end_m: [0., 0., -0.002], radius_m: 0.001 },
        ],
    };
    for (display, spec) in [(Display::Ghost, star().0), (Display::SweptVolume, swept)] {
        let mut scene = Scene::default();
        let glyph = Glyph { source: Uuid::from_u128(3), display, pose: rigid([0.; 3]) };
        let status = glyph.draw(&spec, &mut view, &mut ids, &mut scene).unwrap();
        assert_eq!(status, Status::Approximate);
        assert_eq!(status.tag(), Some("approximate"));
        let image = r.render(&scene, &view, [320, 320], Options::default()).unwrap();
        let i = 160 * 320 + 165;
        let [red, green, blue, _] = image.rgba[i];
        assert!(blue > red && red > green);
        assert_eq!(image.ids[i][0], 1);
        assert!(image.ids.contains(&[1, u32::MAX]));
        assert_eq!(
            ids.resolve(1).unwrap().unwrap().identity(),
            Identity::Derived(DerivedId { source: glyph.source, op: ViewOp::Ghost })
        );
        assert_eq!(view.transparency.len(), 1);
        assert_eq!(view.transparency[0].alpha, 0.42);
    }
}
