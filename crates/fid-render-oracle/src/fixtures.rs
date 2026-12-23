//! Project-authored deterministic scenes. The cube follows golden-cube/make_fixtures.py.
use fid_uuid::Uuid;
use fid_view_state::{
    draw::*,
    state::{self, Projection, TransparencyEntry, ViewState},
};

pub fn cube() -> Mesh {
    let mut m = Mesh {
        entity: Uuid::from_u128(1),
        vertices: vec![],
        triangles: vec![],
        cap_id: Some(107),
        mode: MeshDisplayMode::Shaded,
        exaggeration: 1,
    };
    for i in 0..8 {
        let position = std::array::from_fn(|k| if (i >> k) & 1 == 1 { 1.0 } else { -1.0 });
        m.vertices.push(Vertex::at(position, unit(position)));
    }
    for face in 0..6 {
        let axis = face / 2;
        let positive = face % 2 == 0;
        let ids = [(false, false), (true, false), (true, true), (false, true)].map(|(a, b)| {
            u32::from(positive) << axis
                | u32::from(a) << ((axis + 1) % 3)
                | u32::from(b == positive) << ((axis + 2) % 3)
        });
        let colour = [[0.76, 0.28, 0.13], [0.18, 0.67, 0.35], [0.16, 0.4, 0.8]][axis];
        for corners in [[ids[0], ids[1], ids[2]], [ids[0], ids[2], ids[3]]] {
            m.triangles.push(Triangle {
                id: [101 + face as u32, m.triangles.len() as u32],
                corners,
                colour,
                paint: Default::default(),
            });
        }
    }
    m
}

pub fn plane(id: u32, z: f64, colour: Rgb) -> Mesh {
    let vertices =
        [[-1., -1., z], [1., -1., z], [1., 1., z], [-1., 1., z]].map(|p| Vertex::at(p, [0., 0., 1.])).to_vec();
    let triangles = vec![
        Triangle { id: [id, 0], corners: [0, 1, 2], colour, paint: Default::default() },
        Triangle { id: [id, 1], corners: [0, 2, 3], colour, paint: Default::default() },
    ];
    Mesh {
        entity: Uuid::from_u128(id.into()),
        vertices,
        triangles,
        cap_id: None,
        mode: MeshDisplayMode::Shaded,
        exaggeration: 1,
    }
}
pub fn ortho(w: u32, h: u32) -> ViewState {
    let mut view = fid_view_state::state::default_view_state(w, h);
    view.camera.eye_m = [0., 0., 3.];
    view.camera.target_m = [0.; 3];
    view.camera.up = [0., 1., 0.];
    view.camera.near_m = 0.1;
    view.camera.far_m = 10.;
    view.camera.projection = Projection::Ortho { height_m: 3.0 };
    view
}
pub fn lut(i: u32) -> Rgb {
    let v = (i % 16) as f32 / 15.;
    [v, 0.25, 1. - v]
}

pub fn points(n: u32, cols: u32) -> Vec<Sprite> {
    (0..n)
        .map(|i| {
            let x = (i % cols) as f64 + 0.5;
            let y = (i / cols) as f64 + 0.5;
            Sprite {
                id: [7, i],
                position: [(x / cols as f64 - 0.5) * 3.0, (0.5 - y / n.div_ceil(cols) as f64) * 3.0, 0.],
                colour: lut(i),
                size_px: 4,
            }
        })
        .collect()
}

/// Two plates before a larger one, by less and by more than the step of a contour: 9 and 15 pixels.
fn steps(z: f64, y: f64, pixel: f64) -> [Mesh; 3] {
    [(16, 1.2, -1.5, 0.), (17, 0.2, -2.1, 9.), (18, 0.2, -0.9, 15.)].map(|(id, half, x, before)| {
        let mut plate = plane(id, z + before * pixel, [0.; 3]);
        for v in &mut plate.vertices {
            (v.position[0], v.position[1]) = (v.position[0] * half + x, v.position[1] * half.min(0.3) + y);
        }
        plate
    })
}

/// 250 by 200 quads. Seeded height field with two elongated lobes and a rounded body.
/// A smooth unit sphere, 48 by 24, in the colour of a band around zero,
/// with a cap without data and a belt outside the limits.
pub fn sphere(eye: Point) -> Mesh {
    let mut mesh = plane(12, 0., [0.; 3]);
    mesh.vertices.clear();
    mesh.triangles.clear();
    mesh.mode = MeshDisplayMode::ShadedEdges;
    for j in 0..=24_u32 {
        for i in 0..48_u32 {
            // Turned and moved a little, so that no pixel centre lies on an edge.
            let (a, b) =
                (0.0257 + f64::from(i) * std::f64::consts::TAU / 48., f64::from(j) * std::f64::consts::PI / 24.);
            let p = [b.sin() * a.cos(), b.sin() * a.sin(), b.cos()];
            mesh.vertices.push(Vertex::at([p[0] + 0.0031, p[1] - 0.0017, p[2] + 0.0023], p));
        }
    }
    for j in 0..24_u32 {
        for i in 0..48_u32 {
            // Each pole is one point.
            let at = |i: u32, j: u32| if j == 0 || j == 24 { j * 48 } else { j * 48 + i % 48 };
            let (paint, colour) = match j {
                0..4 => (Paint::NoData, [0.; 3]),
                8..13 => (Paint::Outside, [0.79, 0.35, 0.09]),
                _ => (Paint::Flat, [0.91; 3]),
            };
            let faces = [[at(i, j), at(i, j + 1), at(i + 1, j + 1)], [at(i, j), at(i + 1, j + 1), at(i + 1, j)]];
            // The two rows at the poles have one triangle for each step.
            for (corners, _) in faces.into_iter().zip([j < 23, j > 0]).filter(|(_, real)| *real) {
                // Without the far side, which meets the near one at equal depth on the outline.
                if corners.iter().map(|&c| mesh.vertices[c as usize]).all(|v| dot(v.normal, sub(eye, v.position)) < 0.)
                {
                    continue;
                }
                // One ID for each paint: a GPU may give a pixel on a shared edge to either triangle.
                mesh.triangles.push(Triangle { id: [12, paint as u32], corners, colour, paint });
            }
        }
    }
    mesh
}

pub fn bunny() -> Mesh {
    let mut mesh = plane(11, 0., [0.; 3]);
    mesh.vertices.clear();
    mesh.triangles.clear();
    let mut seed = 41u32;
    let height = |x: f64, y: f64| {
        let lobe = |x0: f64, y0: f64, a: f64, b: f64| (-((x - x0) / a).powi(2) - ((y - y0) / b).powi(2)).exp();
        0.5 * lobe(0., -0.3, 0.6, 0.46)
            + 0.4 * lobe(0., 0.15, 0.34, 0.32)
            + 0.25 * (lobe(-0.15, 0.55, 0.09, 0.44) + lobe(0.15, 0.55, 0.09, 0.44))
    };
    for y in 0..=200 {
        for x in 0..=250 {
            let (a, b) = (x as f64 / 125. - 1., y as f64 / 100. - 1.);
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let z = height(a, b) + (seed as f64 / u32::MAX as f64) * 0.0001;
            let n =
                unit([height(a - 0.001, b) - height(a + 0.001, b), height(a, b - 0.001) - height(a, b + 0.001), 0.002]);
            mesh.vertices.push(Vertex::at([a, b, z], n));
            if x < 250 && y < 200 {
                let k = y * 251 + x;
                for corners in [[k, k + 1, k + 252], [k, k + 252, k + 251]] {
                    mesh.triangles.push(Triangle {
                        id: [11, mesh.triangles.len() as u32],
                        corners,
                        colour: [0.48, 0.62, 0.83],
                        paint: Default::default(),
                    });
                }
            }
        }
    }
    mesh
}

pub fn fixture(name: &str) -> Result<(Scene, ViewState), String> {
    let mut scene = Scene::default();
    let mut view = ortho(640, 480);
    match name {
        "golden-cube" | "cube-clipcap" | "cube-clipbox" | "bench-small" => {
            let bytes = match name {
                "cube-clipcap" => &include_bytes!("../../../fixtures/viz/golden-cube/clipped.json")[..],
                "cube-clipbox" => &include_bytes!("../../../fixtures/viz/golden-cube/clipbox.json")[..],
                _ => &include_bytes!("../../../fixtures/viz/golden-cube/view.json")[..],
            };
            view = state::parse_canonical(bytes).map_err(|e| e.to_string())?;
            if name == "cube-clipbox" {
                // A card rounds corners to 1/256 of a pixel, so a pixel centre that is nearer to an edge than half of
                // that may be on either side of it. Here one was 1/5000 of a pixel beside an edge of the box. From
                // this eye none is nearer than 1/240 to any edge.
                for (x, by) in view.camera.eye_m.iter_mut().zip([0.051, 0.025, 0.049]) {
                    *x += by;
                }
            }
            scene.meshes.push(cube());
        }
        // Legend colours on the faces that look away from the light, one face beyond its range.
        "cube-data" => {
            view = fixture("golden-cube")?.1;
            let mut cube = cube();
            for t in &mut cube.triangles {
                t.paint = if t.id[0] % 4 < 2 { Paint::Flat } else { Paint::Hatched };
            }
            scene.meshes.push(cube);
        }
        // A body within tolerance, almost as light as a light background: only its outline shows it.
        // Its top has no data.
        "sphere-data" => {
            view = fixture("golden-cube")?.1;
            scene.meshes.push(sphere(view.camera.eye_m));
        }
        // Bodies of one colour without perspective, one before the other: only the contour tells them
        // apart. Narrow strips beside them keep their colour. No pixel centre lies on an edge.
        "contour-data" => {
            view.camera.projection = Projection::Ortho { height_m: 4.93 };
            // The far side is left out, as seen from far away.
            let mut ball = sphere([0., 0., 1e6]);
            ball.mode = MeshDisplayMode::Shaded;
            scene.meshes.push(ball);
            // Straight edges, half a pixel or so away from the pixel centres.
            for (id, wide, at) in [(13, 1.2, 1.1), (14, 0.007, -2.), (15, 0.026, -2.5)] {
                let mut plate = plane(id, -1.7, [0.; 3]);
                for v in &mut plate.vertices {
                    (v.position[0], v.position[1]) = (v.position[0] * wide + at, v.position[1] * 1.6 + 0.4);
                }
                scene.meshes.push(plate);
            }
            scene.meshes.extend(steps(-1.7, -1.9, 4.93 / 480.));
            // One value on a rim of two pixels keeps its colour, and on one of twenty it has a line.
            for (id, x, wide) in [(19, 34., 2.), (20, 104., 20.)] {
                let mut plate = plane(id, -1.7, [0.; 3]);
                let at = |x: f64, y: f64| Vertex::at([x, y, -1.7], [0., 0., 1.]);
                let corners = |from: f64, to: f64| [(from, -205.), (to, -205.), (to, -165.), (from, -165.)];
                let all = corners(x, x + 40.).into_iter().chain(corners(x - wide, x));
                plate.vertices = all.map(|(x, y)| at(x * 4.93 / 480., y * 4.93 / 480.)).collect();
                let rim = plate.triangles.clone().into_iter().map(|t| Triangle {
                    id: [id, t.id[1] + 2],
                    corners: t.corners.map(|c| c + 4),
                    ..t
                });
                plate.triangles.extend(rim);
                scene.meshes.push(plate);
            }
            for t in scene.meshes.iter_mut().flat_map(|m| &mut m.triangles) {
                let rim = t.id[0] > 18 && t.id[1] > 1;
                (t.paint, t.colour) = (Paint::Flat, if rim { [0.6, 0.02, 0.02] } else { [0.91; 3] });
            }
        }
        // Lines of a nominal shape on a ball: one that lies on it, one that lies too far away, one
        // that belongs to a body that is not there, and one that faces away, as on the back of a thin
        // wall. The far side of the first is hidden. The same with perspective.
        "nominal-lines" | "nominal-lines-near" => {
            view = fixture("golden-cube")?.1;
            if name == "nominal-lines-near" {
                view.camera.projection = Projection::Perspective { fov_y_rad: 0.9 };
            }
            let ball = sphere(view.camera.eye_m);
            let ring = |radius: f64, z: f64| -> Vec<NominalLine> {
                let at = |i: u32| {
                    let a = f64::from(i) * std::f64::consts::TAU / 48.;
                    [radius * a.cos(), radius * a.sin(), z]
                };
                (0..48).map(|i| NominalLine { ends: [at(i), at(i + 1)], normal: at(i) }).collect()
            };
            let line = |entity, radius: f64, z: f64| NominalLines { entity, segments: ring(radius, z), within_m: 0.02 };
            let nobody = Uuid::from_u128(99);
            let mut away = line(ball.entity, 0.866, 0.5);
            away.segments.iter_mut().for_each(|s| s.normal = s.normal.map(|n| -n));
            let on = line(ball.entity, 0.714, 0.7);
            scene.lines = vec![on, line(ball.entity, 1.2, 0.), line(nobody, 1., 0.), away];
            scene.meshes.push(ball);
        }
        // The least step with perspective.
        "contour-steps" => {
            view.camera.projection = Projection::Perspective { fov_y_rad: 0.9 };
            let away = 5.;
            scene.meshes.extend(steps(view.camera.eye_m[2] - away, 0., 2. * away * 0.45_f64.tan() / 480.));
            for t in scene.meshes.iter_mut().flat_map(|m| &mut m.triangles) {
                (t.paint, t.colour) = (Paint::Flat, [0.91; 3]);
            }
        }
        "mesh-bunny-like" => {
            // At 640 x 600 each grid cell covers 2 x 2.5 px. A quarter-pixel
            // vertical phase keeps samples clear of shared and diagonal edges.
            view = ortho(640, 600);
            view.camera.projection = Projection::Ortho { height_m: 2.4 };
            view.camera.eye_m[1] = 0.001;
            view.camera.target_m[1] = 0.001;
            scene.meshes.push(bunny());
        }
        "transp-stack" => {
            for (i, c) in [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]].into_iter().enumerate() {
                let m = plane(i as u32 + 1, i as f64 * 0.25, c);
                view.transparency.push(TransparencyEntry { entity: m.entity, alpha: 0.5 });
                scene.meshes.push(m);
            }
        }
        "points-bins" | "points-grid" | "cloud-1m" => {
            view = ortho(640, 640);
            let (n, cols) = match name {
                "points-bins" => (1000, 40),
                "points-grid" => (100, 10),
                _ => (1000000, 1000),
            };
            scene.points.push((Uuid::from_u128(7), points(n, cols)));
        }
        "scene-doc-small" => {
            for (i, line) in include_str!("../../../fixtures/viz/scene-doc-small/doc.txt").lines().enumerate() {
                let mut fields = line.split_whitespace();
                let id = Uuid::parse(fields.next().ok_or("missing ID")?).map_err(|e| e.to_string())?;
                let p = fields
                    .skip(4)
                    .take(3)
                    .map(|s| s.parse::<f64>())
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|e| e.to_string())?;
                let position = p.try_into().map_err(|_| "missing coordinates")?;
                scene
                    .points
                    .push((id, vec![Sprite { id: [i as u32 + 1, 0], position, colour: lut(i as u32), size_px: 5 }]));
            }
        }
        _ => return Err(format!("unknown fixture {name}")),
    }
    Ok((scene, view))
}
