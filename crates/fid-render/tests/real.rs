//! The realistic look (VIZ.RENDER.SHADE.REAL, D-135) against what can be calculated and against the measuring look.
#![allow(clippy::unwrap_used, clippy::panic, clippy::expect_used)]
use fid_render::{
    headless::{HeadlessError, OffscreenImage, Options, Renderer},
    shade::real::{has_hollows, has_shadow, notes, Instead, Look, Material},
};
use fid_render_oracle::fixtures::{cube, ortho};
use fid_uuid::Uuid;
use fid_view_state::{
    draw::*,
    state::{ClipPlane, Projection, TransparencyEntry, ViewState},
};

fn software() -> Option<Renderer> {
    match Renderer::new(true) {
        Ok(r) => Some(r),
        Err(HeadlessError::NoAdapter) if !cfg!(windows) => {
            fid_render_oracle::gate::unchecked("a test of the realistic look").unwrap();
            None
        }
        Err(e) => panic!("{e:?}"),
    }
}
const REAL: Options = Options { force_software: true, look: Look::Realistic, ..Options::REPORT };
fn even(material: Material) -> Options {
    Options { material, even_light: true, ..REAL }
}
const SIZE: [u32; 2] = [160, 120];

fn mesh(id: u32, points: &[Point], triangles: &[[u32; 3]]) -> Mesh {
    let mut normals = vec![[0.; 3]; points.len()];
    for t in triangles {
        let [a, b, c] = t.map(|i| points[i as usize]);
        for i in t {
            let n = cross(sub(b, a), sub(c, a));
            normals[*i as usize] = std::array::from_fn(|k| normals[*i as usize][k] + n[k]);
        }
    }
    Mesh {
        entity: Uuid::from_u128(id.into()),
        vertices: points.iter().zip(normals).map(|(p, n)| Vertex::at(*p, unit(n))).collect(),
        triangles: (0..)
            .zip(triangles)
            .map(|(i, c)| Triangle { id: [id, i], corners: *c, colour: [0.3, 0.65, 0.9], paint: Paint::Lit })
            .collect(),
        mode: MeshDisplayMode::Shaded,
        cap_id: None,
        exaggeration: 1,
    }
}
/// A square in the plane z, looking up.
fn square(id: u32, half: f64, z: f64) -> Mesh {
    mesh(id, &[[-half, -half, z], [half, -half, z], [half, half, z], [-half, half, z]], &[[0, 1, 2], [0, 2, 3]])
}
fn sphere(steps: u32) -> Mesh {
    let mut points = Vec::new();
    for i in 0..=steps {
        for j in 0..steps * 2 {
            let (a, b) = (f64::from(i) / f64::from(steps), f64::from(j) / f64::from(steps));
            let (a, b) = (a * std::f64::consts::PI, b * std::f64::consts::PI);
            points.push([a.sin() * b.cos(), a.sin() * b.sin(), a.cos()]);
        }
    }
    let at = |i: u32, j: u32| i * steps * 2 + j % (steps * 2);
    let mut triangles = Vec::new();
    for i in 0..steps {
        for j in 0..steps * 2 {
            if i > 0 {
                triangles.push([at(i, j), at(i + 1, j), at(i, j + 1)]);
            }
            if i + 1 < steps {
                triangles.push([at(i, j + 1), at(i + 1, j), at(i + 1, j + 1)]);
            }
        }
    }
    mesh(1, &points, &triangles)
}
fn scene(meshes: Vec<Mesh>) -> Scene {
    Scene { meshes, points: vec![], lines: vec![] }
}
fn light_of(code: u8) -> f64 {
    let x = f64::from(code) / 255.;
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}
/// The light before the tone curve.
fn light(code: u8) -> f64 {
    let y = light_of(code);
    // With x = 1.25 c: x (1 + x / 80) / (1 + x) = y
    let b = 1. - y;
    40. * (-b + (b * b + y / 20.).sqrt()) / 1.25
}
fn at(image: &OffscreenImage, x: u32, y: u32) -> [u8; 4] {
    image.rgba[(y * SIZE[0] + x) as usize]
}
/// The pixels whose neighbours, up to `reach` away, all have the same entity.
fn inner(image: &OffscreenImage, reach: i64) -> Vec<usize> {
    let [w, h] = SIZE.map(i64::from);
    let id = |x: i64, y: i64| image.ids[(y * w + x) as usize][0];
    let same = |x: i64, y: i64| {
        (-reach..=reach).all(|dy| {
            (-reach..=reach).all(|dx| {
                let (x1, y1) = (x + dx, y + dy);
                x1 >= 0 && y1 >= 0 && x1 < w && y1 < h && id(x1, y1) == id(x, y)
            })
        })
    };
    let all = (0..h).flat_map(|y| (0..w).map(move |x| (x, y)));
    all.filter(|(x, y)| same(*x, *y)).map(|(x, y)| (y * w + x) as usize).collect()
}
fn eye(view: &mut ViewState, from: Point) {
    view.camera.eye_m = from;
}

/// LIGHT AC-1 and ACCUM AC-5: the measuring look does not notice the other one, and both pick the same.
#[test]
fn the_measuring_look_is_the_same_before_and_after() {
    let Some(mut r) = software() else { return };
    let mut solid = cube();
    solid.cap_id = None;
    let mut scene = scene(vec![solid]);
    let dot = |i: u32| Sprite {
        id: [9, i],
        position: [f64::from(i) * 0.3 - 1.4, 1.3, 0.5],
        colour: [0.9, 0.1, 0.2],
        size_px: 4,
    };
    scene.points.push((Uuid::from_u128(9), (0..8).map(dot).collect()));
    let mut view = ortho(SIZE[0], SIZE[1]);
    eye(&mut view, [2., 3., 4.]);
    let measuring = Options { look: Look::Measuring, ..REAL };
    let before = r.render(&scene, &view, SIZE, measuring).unwrap();
    let real = r.render(&scene, &view, SIZE, REAL).unwrap();
    let after = r.render(&scene, &view, SIZE, measuring).unwrap();
    assert!(before.rgba == after.rgba && before.ids == after.ids);
    assert!(before.ids == real.ids && before.rgba != real.rgba);
    // Back to a picture that was finished before.
    assert!(r.render(&scene, &view, SIZE, REAL).unwrap().rgba == real.rgba);
    // The points are there in their colour.
    let red = (0..).zip(&real.ids).filter(|(_, id)| id[0] == 9).map(|(i, _): (usize, _)| real.rgba[i]);
    assert!(red.clone().count() > 50 && red.filter(|c| c[0] > 200 && c[1] < 120).count() > 30);
}

/// LIGHT AC-2: colours of a key and their marks are the same bytes in both looks.
#[test]
fn a_measured_colour_is_never_lit() {
    let Some(mut r) = software() else { return };
    use Paint::{Below, Flat, Hatched, NoData, Outside, OutsideBelow};
    for paints in [[Flat, Hatched, NoData, Outside, Flat, Flat], [Flat, Below, OutsideBelow, Below, Below, Flat]] {
        // Colours of a key are sRGB codes.
        let linear = |c: u8| {
            let x = f64::from(c) / 255.;
            (if x <= 0.04045 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) }) as f32
        };
        let codes = [[135, 61, 2], [245, 245, 245], [0, 0, 0], [1, 70, 140], [173, 206, 241], [201, 103, 12]];
        let colours = codes.map(|c: [u8; 3]| c.map(linear));
        let mut parts = Vec::new();
        for (i, (paint, colour)) in (0..).zip(paints.into_iter().zip(colours)) {
            let mut part = square(10 + i, 0.4, 0.);
            let shift = [f64::from(i % 3) - 1., f64::from(i / 3) - 0.5, 0.];
            // Each leans another way, so that light would change it.
            for v in &mut part.vertices {
                v.position[2] += v.position[0] * f64::from(i) * 0.3;
                v.position = std::array::from_fn(|k| v.position[k] + shift[k]);
            }
            for t in &mut part.triangles {
                (t.paint, t.colour) = (paint, colour);
            }
            parts.push(part);
        }
        // Something above them that takes their light away.
        parts.push(square(20, 0.1, 1.));
        let (scene, view) = (scene(parts), ortho(SIZE[0], SIZE[1]));
        let measuring = r.render(&scene, &view, SIZE, Options { look: Look::Measuring, ..REAL }).unwrap();
        for rough in [0.2, 0.9] {
            let material = Material { rough, ..REAL.material };
            let real = r.render(&scene, &view, SIZE, Options { material, ..REAL }).unwrap();
            let mut compared = 0;
            for i in inner(&measuring, 3).into_iter().filter(|i| (10..16).contains(&measuring.ids[*i][0])) {
                assert_eq!(measuring.rgba[i], real.rgba[i], "{:?}", measuring.ids[i]);
                compared += 1;
            }
            assert!(compared > 2000, "{compared}");
        }
    }
}

/// LIGHT AC-3: nothing sends back more light than it gets, and metal without loss sends back all of it.
#[test]
fn no_material_makes_light() {
    let Some(mut r) = software() else { return };
    let (scene, view) = (scene(vec![sphere(24)]), ortho(SIZE[0], SIZE[1]));
    for metal in [0., 1.] {
        for rough in [0.1, 0.3, 0.5, 0.75, 1.] {
            let material = Material { base: [1.; 3], metal, rough, averaged: false };
            let image = r.render(&scene, &view, SIZE, even(material)).unwrap();
            let seen: Vec<f64> = inner(&image, 2)
                .into_iter()
                .filter(|i| image.ids[*i][0] != 0)
                .map(|i| light(image.rgba[i][1]))
                .collect();
            assert!(seen.len() > 1000);
            let (low, high) = seen.iter().fold((9f64, 0f64), |(a, b), v| (a.min(*v), b.max(*v)));
            assert!(high <= 1.02, "metal {metal} rough {rough}: {high}");
            assert!(low >= 0.93, "metal {metal} rough {rough}: {low}");
        }
    }
}

/// LIGHT AC-4: a triangle has the normal it was measured with, and averaged ones are said.
#[test]
fn each_triangle_keeps_its_own_normal() {
    let Some(mut r) = software() else { return };
    let tilt = 20f64.to_radians().tan();
    // Two squares that meet at x = 0; the right one rises.
    let points =
        [[-1.4, -1., 0.], [0., -1., 0.], [1.4, -1., 1.4 * tilt], [-1.4, 1., 0.], [0., 1., 0.], [1.4, 1., 1.4 * tilt]];
    let fold = scene(vec![mesh(1, &points, &[[0, 1, 4], [0, 4, 3], [1, 2, 5], [1, 5, 4]])]);
    let view = ortho(SIZE[0], SIZE[1]);
    let row = |r: &mut Renderer, averaged| {
        let material = Material { averaged, ..REAL.material };
        let image = r.render(&fold, &view, SIZE, Options { material, ..REAL }).unwrap();
        (30..130).map(|x| i32::from(at(&image, x, 60)[1])).collect::<Vec<_>>()
    };
    let steps = |row: &[i32]| row.windows(2).map(|w| (w[1] - w[0]).abs()).max().unwrap();
    let (own, averaged) = (row(&mut r, false), row(&mut r, true));
    let (left, right) = (&own[..45], &own[55..]);
    let spread = |r: &[i32]| r.iter().max().unwrap() - r.iter().min().unwrap();
    // One tone on each side and a step between them, or many small steps.
    assert!(steps(&own) >= 4 && spread(left) <= 2 && spread(right) <= 2, "{own:?}");
    assert!(steps(&averaged) <= 2 && spread(&averaged) >= 4, "{averaged:?}");
    let said = |averaged| notes(&Material { averaged, ..REAL.material }, false, false).join(" ");
    assert!(said(true).contains("averaged") && !said(false).contains("averaged"));
    assert!(said(false).contains("Realistic view") && said(false).contains("material chosen"));
}

/// LIGHT AC-5 and the parts that the look leaves to the other one.
#[test]
fn what_is_cut_or_seen_through() {
    let Some(mut r) = software() else { return };
    let mut solid = cube();
    solid.cap_id = None;
    let mut view = ortho(SIZE[0], SIZE[1]);
    view.clips.push(ClipPlane { id: 1, normal: [1., 0., 0.], offset_m: 0. });
    let mut all = scene(vec![solid]);
    let cut = r.render(&all, &view, SIZE, REAL).unwrap();
    assert_eq!(r.instead(), None);
    assert!(cut.ids.iter().enumerate().all(|(i, id)| id[0] == 0 || i % 160 >= 79));
    assert!(cut.ids.iter().filter(|id| id[0] != 0).count() > 1500);
    let measuring = Options { look: Look::Measuring, ..REAL };
    all.meshes[0].cap_id = Some(107);
    let (a, b) = (r.render(&all, &view, SIZE, REAL).unwrap(), r.render(&all, &view, SIZE, measuring).unwrap());
    assert!(a.rgba == b.rgba);
    r.render(&all, &view, SIZE, REAL).unwrap();
    assert_eq!((r.instead(), r.progress()), (Some(Instead::Cut), None));
    view.clips.clear();
    view.transparency.push(TransparencyEntry { entity: all.meshes[0].entity, alpha: 0.5 });
    r.render(&all, &view, SIZE, REAL).unwrap();
    assert_eq!(r.instead(), Some(Instead::Transparent));
}

/// The share of the sky, weighted as a matt floor takes it, that a square plate of half width `half` at
/// height `up` leaves free at a place of the floor.
fn open_sky([x, y]: [f64; 2], half: f64, up: f64) -> f64 {
    let n = 400;
    let mut hidden = 0.;
    let step = 2. * half / f64::from(n);
    for i in 0..n {
        for j in 0..n {
            let (dx, dy) = ((f64::from(i) + 0.5) * step - half - x, (f64::from(j) + 0.5) * step - half - y);
            let d2 = dx * dx + dy * dy + up * up;
            hidden += up * up / (d2 * d2) * step * step / std::f64::consts::PI;
        }
    }
    1. - hidden
}

/// ACCUM AC-2, AC-3 and AC-7: the shade under a plate is the calculated one, a finished picture is the same bytes
/// again, and the first frame is near it.
#[test]
fn many_directions_make_the_right_shade() {
    let Some(mut r) = software() else { return };
    let (half, up) = (0.35, 0.3);
    let scene = scene(vec![square(1, 3., 0.), square(2, half, up)]);
    // From the side, so that the floor under the plate is seen.
    let mut view = ortho(SIZE[0], SIZE[1]);
    eye(&mut view, [0., -3., 2.4]);
    view.camera.projection = Projection::Ortho { height_m: 2. };
    // A dark matt floor, so that light goes to and fro only a little.
    let material = Material { base: [0.18; 3], metal: 0., rough: 1., averaged: false };
    let image = r.render(&scene, &view, SIZE, even(material)).unwrap();
    let progress = r.progress().unwrap();
    assert!(!progress.is_refining() && progress.done >= 64, "{progress:?}");
    let forward = unit(sub([0.; 3], view.camera.eye_m));
    let high = cross([1., 0., 0.], forward);
    let pixel = |p: [f64; 2]| {
        let p = [p[0], p[1], 0.];
        let (x, y) = (p[0] / 2. * 120. + 80., 60. - dot(p, high) / 2. * 120.);
        (x as u32, y as u32)
    };
    let shown = |p: [f64; 2]| {
        let (x, y) = pixel(p);
        assert_eq!(image.ids[(y * 160 + x) as usize][0], 1, "{p:?}");
        light(at(&image, x, y)[1])
    };
    let far = shown([-1.2, -0.8]) / open_sky([-1.2, -0.8], half, up);
    let places = [
        [0., -0.2],
        [0.2, -0.2],
        [-0.2, -0.3],
        [0., -0.4],
        [0.5, 0.],
        [-0.6, 0.1],
        [0.45, -0.4],
        [0., -0.7],
        [0.9, 0.3],
    ];
    for p in places {
        let (seen, right) = (shown(p) / far, open_sky(p, half, up));
        assert!((seen - right).abs() <= 0.05, "{p:?}: {seen} and {right}");
    }
    let Some(mut other) = software() else { return };
    assert!(other.render(&scene, &view, SIZE, even(material)).unwrap().rgba == image.rgba);
    // The first frame alone.
    let Some(mut first) = software() else { return };
    let clear = wgpu::Color { r: 0., g: 0., b: 0., a: 1. };
    first.draw(&scene, &view, SIZE, even(material), clear).unwrap();
    assert_eq!(first.progress().unwrap().done, 1);
    let whole = fid_render::frame::graph::Rect { x: 0, y: 0, width: 160, height: 120 };
    let first = first.graph().read_colour(first.targets().unwrap(), whole).unwrap();
    for i in inner(&image, 1) {
        let apart = (i32::from(first[i][1]) - i32::from(image.rgba[i][1])).abs();
        assert!(apart <= 64, "pixel {i}: {} and {}", first[i][1], image.rgba[i][1]);
    }
}

/// A coloured hole has to be seen as one, and its colour stays within its limit. On open ground it is as it is.
#[test]
fn a_colour_is_darker_in_a_hollow_and_nowhere_else() {
    const CODE: [u8; 3] = [0xae, 0xce, 0xf1];
    const LIMIT: f32 = 0.76;
    let Some(mut r) = software() else { return };
    let linear = |c: u8| ((f64::from(c) / 255. + 0.055) / 1.055).powf(2.4) as f32;
    // A square well in a wide plane: four walls and a bottom.
    let (a, b, deep) = (0.35, 1.6, -0.8);
    let ring = |h: f64, z: f64| [[-h, -h, z], [h, -h, z], [h, h, z], [-h, h, z]];
    let points = [ring(b, 0.), ring(a, 0.), ring(a, deep)].concat();
    let mut faces = Vec::new();
    for (outer, inner) in [(0, 4), (4, 8)] {
        for k in 0..4 {
            let next = (k + 1) % 4;
            faces.extend([[outer + k, outer + next, inner + next], [outer + k, inner + next, inner + k]]);
        }
    }
    faces.extend([[8, 9, 10], [8, 10, 11]]);
    let mut well = mesh(1, &points, &faces);
    for t in &mut well.triangles {
        (t.paint, t.colour) = (Paint::Flat, CODE.map(linear));
    }
    let scene = scene(vec![well]);
    let mut view = ortho(SIZE[0], SIZE[1]);
    eye(&mut view, [0.6, -1.2, 3.]);
    let plain = r.render(&scene, &view, SIZE, REAL).unwrap();
    let dark = r.render(&scene, &view, SIZE, Options { hollows: &[(CODE, LIMIT)], ..REAL }).unwrap();
    let (mut open, mut hollow) = (0, 0);
    for i in inner(&plain, 2).into_iter().filter(|i| plain.ids[*i][0] == 1) {
        let (is, was) = (dark.rgba[i], plain.rgba[i]);
        let is_line = was[..3] != CODE;
        let least = CODE.map(|c| (f64::from(linear(c) * LIMIT).powf(1. / 2.4) * 1.055 - 0.055) * 255.);
        for k in 0..3 {
            assert!(is[k] <= was[k] && (is_line || f64::from(is[k]) >= least[k] - 1.), "pixel {i}: {is:?}");
        }
        // The plane outside is the first eight triangles.
        let near = [i, i - 1, i + 1, i - 160, i + 160, i - 161, i + 161, i - 159, i + 159];
        let on_plane = near.iter().all(|k| plain.ids[*k][1] < 8);
        if on_plane && !is_line {
            // Away from the hole nothing hides the sky.
            assert_eq!(is, was, "pixel {i}");
            open += 1;
        } else if plain.ids[i][1] >= 8 && !is_line {
            hollow += i32::from(is[0] + 8 < was[0]);
        }
    }
    assert!(open > 2000 && hollow > 300, "{open} {hollow}");
}

/// The shadow under a part is on the background only, says so, and is not there from below. A transparent
/// background stays transparent.
#[test]
fn the_shadow_below_a_part_is_a_choice() {
    let Some(mut r) = software() else { return };
    let mut ball = sphere(16);
    for v in &mut ball.vertices {
        v.position = v.position.map(|x| x * 0.6);
    }
    let scene = scene(vec![ball]);
    let mut view = ortho(SIZE[0], SIZE[1]);
    view.camera.up = [0., 0., 1.];
    let grey = [0.5, 0.5, 0.5, 1.];
    let on = Options { background: grey, contact_shadow: true, ..REAL };
    let off = Options { background: grey, ..REAL };
    let count = |r: &mut Renderer, view: &ViewState| {
        let (with, without) = (r.render(&scene, view, SIZE, on).unwrap(), r.render(&scene, view, SIZE, off).unwrap());
        assert!(with.ids == without.ids);
        let mut darker = 0;
        for i in inner(&with, 1) {
            let (a, b) = (with.rgba[i], without.rgba[i]);
            if with.ids[i][0] != 0 {
                assert_eq!(a, b);
            } else {
                assert!(a[0] <= b[0] && light_of(a[0]) >= 0.5 * 0.4 - 0.01, "{a:?} {b:?}");
                darker += i32::from(a[0] + 6 < b[0]);
            }
        }
        darker
    };
    eye(&mut view, [0., -3., 1.5]);
    assert!(count(&mut r, &view) > 400);
    eye(&mut view, [0., -3., -1.5]);
    assert_eq!(count(&mut r, &view), 0);
    let said = |on| notes(&REAL.material, false, on).join(" ");
    assert!(said(true).contains("added") && !said(false).contains("added"));

    let clear = Options { background: [0.; 4], contact_shadow: true, ..REAL };
    let image = r.render(&scene, &view, SIZE, clear).unwrap();
    assert_eq!(image.rgba[0], [0; 4]);
    let solid = Options { background: [0., 0., 0., 1.], ..REAL };
    let solid = r.render(&scene, &view, SIZE, solid).unwrap();
    let mut edge = 0;
    for (a, b) in image.rgba.iter().zip(&solid.rgba) {
        if a[3] == 255 {
            assert_eq!(a, b);
        }
        // At the edge the colour is that of the part and only the cover is less.
        edge += i32::from((20..235).contains(&a[3]) && a[0] >= b[0]);
    }
    assert!(edge > 60, "{edge}");
}

/// No face turned any way is only white: what is uneven stays visible.
#[test]
fn nothing_is_overexposed() {
    let Some(mut r) = software() else { return };
    let (scene, view) = (scene(vec![sphere(32)]), ortho(SIZE[0], SIZE[1]));
    for rough in [0.2, REAL.material.rough, 0.7] {
        let material = Material { rough, ..REAL.material };
        let image = r.render(&scene, &view, SIZE, Options { material, ..REAL }).unwrap();
        let most = image.rgba.iter().map(|c| c[0]).max().unwrap();
        assert!((200..=250).contains(&most), "{rough}: {most}");
    }
}

/// ACCUM AC-5 and AC-8: every ID and depth, also of a part far from the origin, of triangles of many metres and of
/// a part of many metres in small triangles that come in no order of place.
#[test]
fn ids_and_depth_are_those_of_the_measuring_look() {
    let Some(mut r) = software() else { return };
    let moved = |mut m: Mesh, by: Point, times: f64| {
        for v in &mut m.vertices {
            v.position = std::array::from_fn(|k| v.position[k] * times + by[k]);
        }
        m
    };
    let mut wide = moved(sphere(40), [0.; 3], 4.);
    let count = wide.triangles.len();
    wide.triangles = (0..count).map(|i| wide.triangles[i * 7 % count]).collect();
    assert_eq!(count % 7, 3, "every triangle once");
    let far = [812.3, -455.1, 97.7];
    let mut one = cube();
    one.cap_id = None;
    for (part, at, size) in [
        (one.clone(), [0.; 3], 1.),
        (moved(one, far, 1.), far, 1.),
        (moved(sphere(24), far, 0.9), far, 1.),
        (square(1, 9., 0.), [0.; 3], 6.),
        (wide, [0.; 3], 4.),
    ] {
        let scene = scene(vec![part]);
        let mut view = ortho(SIZE[0], SIZE[1]);
        view.camera.target_m = at;
        view.camera.eye_m = std::array::from_fn(|k| at[k] + [2.1, 3.3, 4.7][k] * size);
        view.camera.projection = Projection::Ortho { height_m: 3. * size };
        view.camera.far_m = 100.;
        let whole = fid_render::frame::graph::Rect { x: 0, y: 0, width: 160, height: 120 };
        let mut seen = |opts: Options| {
            let ids = r.render(&scene, &view, SIZE, opts).unwrap().ids;
            assert_eq!(r.instead(), None);
            (ids, r.graph().read_depth(r.targets().unwrap(), whole).unwrap())
        };
        let (ids, depth) = seen(Options { look: Look::Measuring, ..REAL });
        let mut shadowless = None;
        for contact_shadow in [false, true] {
            let (real_ids, real_depth) = seen(Options { contact_shadow, ..REAL });
            let other = ids.iter().zip(&real_ids).filter(|(a, b)| a != b).count();
            let most = depth.iter().zip(&real_depth).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max);
            assert!(ids.iter().filter(|id| id[0] != 0).count() > 2000);
            // Both looks round their own way; the most that was seen is 9e-7.
            assert!(other == 0 && most <= 1e-6, "size {size} at {at:?}: {other} IDs, {most:e}");
            let same = *shadowless.get_or_insert_with(|| real_depth.clone()) == real_depth;
            assert!(same, "the shadow under a part has no depth");
        }
    }
}

/// A surface is seen from both sides: a scan of one side, triangles that are turned inwards, a part cut open. In both
/// looks, and in as many triangles as are drawn in groups.
#[test]
fn a_surface_is_seen_from_behind() {
    let Some(mut r) = software() else { return };
    let side = 24;
    let points: Vec<Point> = (0..=side)
        .flat_map(|j| (0..=side).map(move |i| [f64::from(i) / 12. - 1., f64::from(j) / 12. - 1., 0.]))
        .collect();
    let at = |i: u32, j: u32| j * (side + 1) + i;
    let cells = (0..side).flat_map(|j| (0..side).map(move |i| (i, j)));
    let quad = |(i, j)| [[at(i, j), at(i + 1, j), at(i + 1, j + 1)], [at(i, j), at(i + 1, j + 1), at(i, j + 1)]];
    let sheet = scene(vec![mesh(1, &points, &cells.flat_map(quad).collect::<Vec<_>>())]);
    let mut turned = scene(vec![sphere(24)]);
    turned.meshes[0].triangles.iter_mut().for_each(|t| t.corners.swap(1, 2));
    let whole = scene(vec![sphere(24)]);
    let (above, mut below) = (ortho(SIZE[0], SIZE[1]), ortho(SIZE[0], SIZE[1]));
    eye(&mut below, [0.5, 0.3, -4.]);
    let mut cut = above.clone();
    cut.clips.push(ClipPlane { id: 1, normal: [0., 0., -1.], offset_m: 0. });
    for look in [Look::Measuring, Look::Realistic] {
        let mut covered = |scene: &Scene, view: &ViewState| {
            let image = r.render(scene, view, SIZE, Options { look, ..REAL }).unwrap();
            (image.ids.iter().filter(|id| id[0] != 0).count(), image.ids)
        };
        let ball = covered(&whole, &above);
        assert!(ball.0 > 3000);
        assert!(covered(&sheet, &below).0 > 3000, "{look:?}: a sheet from below");
        assert_eq!(covered(&turned, &above).1, ball.1, "{look:?}: turned inwards");
        assert_eq!(covered(&whole, &cut).0, ball.0, "{look:?}: into an open half");
    }
}

/// ACCUM, errors: a picture without room on the card is drawn in the measuring look, and what comes after is right.
#[test]
fn a_picture_without_room_is_not_the_realistic_one() {
    let Some(mut r) = software() else { return };
    let (scene, view) = (scene(vec![sphere(12)]), ortho(SIZE[0], SIZE[1]));
    let before = r.render(&scene, &view, SIZE, REAL).unwrap();
    let limits = r.graph().device().limits();
    let most = u64::from(limits.max_storage_buffer_binding_size).min(limits.max_buffer_size) / 16;
    let side = (most as f64).sqrt() as u32 + 8;
    if side > limits.max_texture_dimension_2d {
        // No picture is too large for this adapter, so there is nothing to see here.
        fid_render_oracle::gate::unchecked("a picture without room in the realistic look").unwrap();
        return;
    }
    let clear = wgpu::Color::BLACK;
    for _ in 0..2 {
        // Whether the other look has room for it is not the question here.
        let _ = r.draw(&scene, &ortho(side, side), [side; 2], REAL, clear);
        assert_eq!((r.instead(), r.progress()), (Some(Instead::Room), None));
    }
    assert!(r.render(&scene, &view, SIZE, REAL).unwrap().rgba == before.rgba);
    assert_eq!(r.instead(), None);
}

/// What the measuring look refuses is refused here too, and spoils no picture after it.
#[test]
fn what_is_no_geometry_is_refused_in_both_looks() {
    let Some(mut r) = software() else { return };
    let (good, view) = (scene(vec![sphere(12)]), ortho(SIZE[0], SIZE[1]));
    let picture = r.render(&good, &view, SIZE, REAL).unwrap();
    let mut colour = good.clone();
    colour.meshes[0].triangles[3].colour[1] = f32::NAN;
    let mut exaggerated = good.clone();
    exaggerated.meshes[0].exaggeration = 0;
    let mut point = good.clone();
    let sprite = Sprite { id: [9, 0], position: [0.; 3], colour: [0., f32::INFINITY, 0.], size_px: 4 };
    point.points.push((Uuid::from_u128(9), vec![sprite]));
    for bad in [&colour, &exaggerated, &point] {
        for look in [Look::Measuring, Look::Realistic] {
            let refused = r.render(bad, &view, SIZE, Options { look, ..REAL });
            assert_eq!(refused.err(), Some(HeadlessError::InvalidGeometry), "{look:?}");
        }
        assert!(r.render(&good, &view, SIZE, REAL).unwrap().rgba == picture.rgba);
    }
    exaggerated.meshes[0].exaggeration = 20;
    assert_eq!(r.render(&exaggerated, &view, SIZE, REAL).unwrap().stats.exaggerated, Some(20));
}

/// The words are said only of what can be in the picture.
#[test]
fn nothing_is_said_that_is_not_there() {
    let mut view = ortho(SIZE[0], SIZE[1]);
    view.camera.up = [0., 0., 1.];
    eye(&mut view, [0., -3., 1.5]);
    let ball = scene(vec![sphere(8)]);
    assert!(has_shadow(&ball, &view, 1.) && !has_shadow(&ball, &view, 0.));
    let sprite = Sprite { id: [9, 0], position: [0.; 3], colour: [0.5; 3], size_px: 4 };
    let cloud = Scene { meshes: vec![], points: vec![(Uuid::from_u128(9), vec![sprite])], lines: vec![] };
    assert!(!has_shadow(&cloud, &view, 1.));
    let mut cut = view.clone();
    cut.clips.push(ClipPlane { id: 1, normal: [1., 0., 0.], offset_m: 0. });
    let mut below = view;
    eye(&mut below, [0., -3., -1.5]);
    assert!(!has_shadow(&ball, &cut, 1.) && !has_shadow(&ball, &below, 1.));
    let hollows = &[([0xff, 0, 0], 0.5)];
    let mut coloured = ball.clone();
    coloured.meshes[0].triangles[5].colour = [1., 0., 0.];
    assert!(!has_hollows(&coloured, hollows) && !has_hollows(&cloud, hollows));
    coloured.meshes[0].triangles[5].paint = Paint::Flat;
    assert!(has_hollows(&coloured, hollows));
}

/// ACCUM AC-1, AC-4 and AC-6: what is on the card stays there, and nothing of an older picture is left.
#[test]
fn a_change_begins_again_and_sends_only_what_is_new() {
    let Some(mut r) = software() else { return };
    let mut scene = scene(vec![sphere(12)]);
    let view = ortho(SIZE[0], SIZE[1]);
    let clear = wgpu::Color { r: 0., g: 0., b: 0., a: 1. };
    let step = |r: &mut Renderer, scene: &Scene, view: &ViewState| {
        r.draw(scene, view, SIZE, REAL, clear).unwrap();
        r.progress().unwrap()
    };
    r.follow_scene(Some(1));
    let first = step(&mut r, &scene, &view);
    assert!(first.sent > 0 && first.done == 1 && first.is_refining());
    assert_eq!(first.level.as_str(), "low");
    let second = step(&mut r, &scene, &view);
    assert!(second.sent == 0 && second.done == 2);
    let mut moved = view.clone();
    eye(&mut moved, [1., 0.5, 3.]);
    let turned = step(&mut r, &scene, &moved);
    assert!(turned.sent == 0 && turned.done == 1);
    for v in &mut scene.meshes[0].vertices {
        v.position[0] += 0.4;
    }
    r.follow_scene(Some(2));
    let other = step(&mut r, &scene, &moved);
    assert!(other.sent > 0 && other.done == 1);
    let after = r.render(&scene, &moved, SIZE, REAL).unwrap();
    assert!(!r.progress().unwrap().is_refining());
    let Some(mut fresh) = software() else { return };
    assert!(fresh.render(&scene, &moved, SIZE, REAL).unwrap().rgba == after.rgba);
    // Without a number of its owner the scene is known by what is in it, how it is filled too.
    r.follow_scene(None);
    r.render(&scene, &moved, SIZE, REAL).unwrap();
    scene.meshes[0].triangles.iter_mut().for_each(|t| t.paint = Paint::Flat);
    let flat = r.render(&scene, &moved, SIZE, REAL).unwrap();
    assert!(r.progress().unwrap().sent == 0 && flat.rgba != after.rgba);
    // A hidden part leaves no shadow and no picture.
    let mut hidden = moved.clone();
    let entity = scene.meshes[0].entity;
    hidden.visibility.push(fid_view_state::state::VisibilityRule { entity, visible: false });
    let empty = r.render(&scene, &hidden, SIZE, REAL).unwrap();
    assert!(empty.ids.iter().all(|id| id[0] == 0) && empty.rgba.iter().all(|c| *c == [0, 0, 0, 255]));
}

/// ACCUM AC-6: the time of a frame, for a report that names the adapter. Needs a quiet machine and some gigabytes.
#[test]
#[ignore = "measures: run alone with --ignored --nocapture"]
fn time_per_frame() {
    let Some(mut r) = software() else { return };
    let view = ortho(1920, 1080);
    println!("adapter: {}", r.graph().adapter_info().name);
    for millions in [1., 5., 12.5] {
        let side = (millions * 5e5f64).sqrt() as u32;
        let step = 2.6 / f64::from(side);
        let mut points = Vec::with_capacity(((side + 1) * (side + 1)) as usize);
        for j in 0..=side {
            for i in 0..=side {
                let (x, y) = (f64::from(i) * step - 1.3, f64::from(j) * step - 1.3);
                points.push([x, y, 0.05 * (9. * x).sin() * (7. * y).cos()]);
            }
        }
        let at = |i: u32, j: u32| j * (side + 1) + i;
        let cells = (0..side).flat_map(|j| (0..side).map(move |i| (i, j)));
        let quad = |(i, j)| [[at(i, j), at(i + 1, j), at(i + 1, j + 1)], [at(i, j), at(i + 1, j + 1), at(i, j + 1)]];
        let triangles: Vec<_> = cells.flat_map(quad).collect();
        let scene = scene(vec![mesh(1, &points, &triangles)]);
        drop((points, triangles));
        r.follow_scene(Some(side.into()));
        let clear = wgpu::Color::BLACK;
        let mut times = Vec::new();
        for _ in 0..6 {
            let begun = std::time::Instant::now();
            r.draw(&scene, &view, [1920, 1080], REAL, clear).unwrap();
            // Reading a pixel waits until the frame is done.
            let one = fid_render::frame::graph::Rect { x: 0, y: 0, width: 1, height: 1 };
            r.graph().read_colour(r.targets().unwrap(), one).unwrap();
            times.push(begun.elapsed().as_millis());
        }
        let of = r.progress().unwrap().of;
        let measuring = Options { look: Look::Measuring, read_ids: false, ..REAL };
        let mut other = Vec::new();
        // It sends every corner anew for each frame, which is too much memory for the largest.
        for _ in 0..if millions < 10. { 2 } else { 0 } {
            let begun = std::time::Instant::now();
            r.draw(&scene, &view, [1920, 1080], measuring, clear).unwrap();
            let one = fid_render::frame::graph::Rect { x: 0, y: 0, width: 1, height: 1 };
            r.graph().read_colour(r.targets().unwrap(), one).unwrap();
            other.push(begun.elapsed().as_millis());
        }
        println!(
            "{} triangles: ms per frame {times:?}, {of} frames in all; measuring look {other:?}",
            scene.meshes[0].triangles.len()
        );
    }
}

/// Level lines on what is below nominal: they leave the colour between them as it is, are dark on a light colour and
/// light on a dark one, and are seen in a picture without colour.
#[test]
fn lines_below_nominal() {
    let Some(mut r) = software() else { return };
    let linear = |c: u8| (f64::from(c) / 255.).powf(2.2) as f32;
    let view = ortho(SIZE[0], SIZE[1]);
    for code in [[135, 61, 2], [245, 245, 245], [1, 70, 140], [173, 206, 241], [201, 103, 12], [10, 10, 40]] {
        let mut of = |paint, times: u32| {
            let mut part = square(10, 0.8, 0.);
            part.triangles.iter_mut().for_each(|t| (t.paint, t.colour) = (paint, code.map(linear)));
            let size = SIZE.map(|s| s * times);
            let image = r.render(&scene(vec![part]), &view, size, Options { look: Look::Measuring, ..REAL }).unwrap();
            // Down the middle of the part.
            let middle = (size[0] / 2 + 3) as usize;
            let rows = (size[1] * 2 / 5) as usize..(size[1] * 3 / 5) as usize;
            rows.map(|y| (y, image.rgba[y * size[0] as usize + middle])).collect::<Vec<_>>()
        };
        for (times, half) in [(1, 1), (2, 1), (4, 2)] {
            let (flat, below) = (of(Paint::Flat, times), of(Paint::Below, times));
            let grey = |p: [u8; 4]| 0.2126 * f64::from(p[0]) + 0.7152 * f64::from(p[1]) + 0.0722 * f64::from(p[2]);
            for ((y, plain), (_, lined)) in flat.into_iter().zip(below) {
                if y / half % 7 < 2 {
                    assert!((grey(plain) - grey(lined)).abs() > 50., "{code:?} {times} {y}: {plain:?} {lined:?}");
                } else {
                    assert_eq!(plain, lined, "{code:?} {times} {y}");
                }
            }
        }
    }
}
