//! A surface is seen from both sides (VIZ.RENDER.SHADE.MESH): a scan of one side, triangles that are turned inwards,
//! a part cut open. In as many triangles as are drawn in groups, because whole groups can be left out.
#![allow(clippy::unwrap_used, clippy::panic)]
use fid_render::{
    headless::{HeadlessError, Options, Renderer},
    shade::real::Look,
};
use fid_render_oracle::{
    fixtures::ortho,
    raster::{render, Path},
};
use fid_uuid::Uuid;
use fid_view_state::{
    draw::*,
    state::{ClipPlane, ViewState},
};

const SIZE: [u32; 2] = [160, 120];
fn software() -> Option<Renderer> {
    match Renderer::new(true) {
        Ok(r) => Some(r),
        Err(HeadlessError::NoAdapter) if !cfg!(windows) => {
            fid_render_oracle::gate::unchecked("surfaces seen from behind").unwrap();
            None
        }
        Err(e) => panic!("{e:?}"),
    }
}
/// A grid of `wide` by `high` cells, bent by `at`, with its triangles to the side that `turned` says.
fn grid(wide: u32, high: u32, turned: bool, at: impl Fn(f64, f64) -> (Point, Point)) -> Scene {
    let row = |j: u32| (0..=wide).map(move |i| (f64::from(i) / f64::from(wide), f64::from(j) / f64::from(high)));
    let vertices = (0..=high).flat_map(row).map(|(u, v)| at(u, v)).map(|(p, n)| Vertex::at(p, n)).collect();
    let cell = |k: u32| {
        let a = k / wide * (wide + 1) + k % wide;
        [[a, a + 1, a + wide + 2], [a, a + wide + 2, a + wide + 1]]
    };
    let turn = |[a, b, c]: [u32; 3]| if turned { [a, c, b] } else { [a, b, c] };
    let triangle =
        |(i, c): (u32, [u32; 3])| Triangle { id: [1, i], corners: turn(c), colour: [0.3; 3], paint: Paint::Lit };
    let mesh = Mesh {
        entity: Uuid::from_u128(1),
        vertices,
        triangles: (0..).zip((0..wide * high).flat_map(cell)).map(triangle).collect(),
        mode: MeshDisplayMode::Shaded,
        cap_id: None,
        exaggeration: 1,
    };
    Scene { meshes: vec![mesh], points: vec![], lines: vec![] }
}
fn ball(cells: u32, turned: bool) -> Scene {
    use std::f64::consts::{PI, TAU};
    grid(cells * 2, cells, turned, |u, v| {
        let (a, b) = (u * TAU, (v - 0.5) * PI);
        let p = [b.cos() * a.cos(), b.cos() * a.sin(), b.sin()];
        (p, p)
    })
}
fn from(eye: Point) -> ViewState {
    let mut view = ortho(SIZE[0], SIZE[1]);
    view.camera.eye_m = eye;
    view
}

#[test]
fn a_surface_is_seen_from_behind() {
    let Some(mut r) = software() else { return };
    let mut ids = |scene: &Scene, view: &ViewState| {
        let ids = r.render(scene, view, SIZE, Options { force_software: true, ..Options::default() }).unwrap().ids;
        (ids.iter().filter(|id| id[0] != 0).count(), ids)
    };
    let sheet = grid(24, 24, false, |u, v| ([2. * u - 1., 2. * v - 1., 0.], [0., 0., 1.]));
    let above = from([0.1, 0.2, 4.]);
    let (front, back) = (ids(&sheet, &above).0, ids(&sheet, &from([0.1, -0.2, -4.])).0);
    assert!(front > 3000 && back.abs_diff(front) < 100, "{front} {back}");
    let whole = ids(&ball(24, false), &above);
    assert!(whole.0 > 3000);
    assert!(ids(&ball(24, true), &above).1 == whole.1, "turned inwards, the near side is still the one that is seen");
    let mut open = above;
    open.clips.push(ClipPlane { id: 1, normal: [0., 0., -1.], offset_m: 0. });
    let inside = ids(&ball(24, false), &open).0;
    assert!(inside.abs_diff(whole.0) < 100, "{inside}");
}

/// A back looks like a back: no colour of a legend is on it, whatever the paint, and its shape is still seen. The
/// front is as it was. A second renderer draws the same.
#[test]
fn a_back_looks_like_a_back() {
    let Some(mut r) = software() else { return };
    let above = from([0., 0., 4.]);
    let clear = Options { force_software: true, background: [0., 0., 0., 1.], ..Options::default() };
    let red = [0.8, 0.05, 0.02];
    // The middle of the ball, away from its outline.
    let middle = |rgba: &[[u8; 4]]| -> Vec<[u8; 4]> {
        (50..70).flat_map(|y| (70..90).map(move |x| y * SIZE[0] as usize + x)).map(|i| rgba[i]).collect()
    };
    let light = |p: &[[u8; 4]]| p.iter().map(|p| p[..3].iter().map(|&v| u32::from(v)).max().unwrap()).sum::<u32>();
    let all = [Paint::Lit, Paint::Metal, Paint::Flat, Paint::Hatched, Paint::NoData, Paint::Outside];
    for paint in all.into_iter().chain([Paint::Below, Paint::OutsideBelow]) {
        let of = |turned| {
            let mut scene = ball(24, turned);
            scene.meshes[0].triangles.iter_mut().for_each(|t| (t.colour, t.paint) = (red, paint));
            scene
        };
        let mut seen = |turned, look| r.render(&of(turned), &above, SIZE, Options { look, ..clear }).unwrap().rgba;
        let back = seen(true, Look::Measuring);
        let front = seen(false, Look::Measuring);
        for (turned, image) in [(true, &back), (false, &front)] {
            let other = render(&of(turned), &above, SIZE, Path::Mesh).unwrap().rgba;
            let far = |(a, b): &(&[u8; 4], &[u8; 4])| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 2);
            let far = image.iter().zip(&other).filter(far).count();
            assert!(far < 60, "{paint:?} {turned}: {far} pixels differ");
        }
        for look in [Look::Measuring, Look::Realistic] {
            let back = seen(true, look);
            if paint == Paint::Lit {
                assert!(light(&middle(&back)) < light(&middle(&seen(false, look))) * 4 / 5, "{look:?}: not duller");
                continue;
            }
            let grey = |p: &[u8; 4]| p[0].abs_diff(p[1]).max(p[1].abs_diff(p[2])) <= 1;
            assert!(back.iter().all(grey), "{look:?} {paint:?}: a colour of the legend on a back");
            let tones: std::collections::BTreeSet<_> = middle(&back).into_iter().collect();
            assert!(tones.len() >= 4, "{look:?} {paint:?}: neither hatched nor shaded, {tones:?}");
        }
    }
}

/// What it costs that the far side of a closed part is drawn too. Run it alone on a quiet machine.
#[test]
#[ignore = "measures: run alone with --ignored --nocapture"]
fn time_of_a_closed_part() {
    let Some(mut r) = software() else { return };
    println!("adapter: {}", r.graph().adapter_info().name);
    for cells in [500, 1000] {
        let scene = ball(cells, false);
        r.follow_scene(Some(cells.into()));
        let mut times = Vec::new();
        let mut last = None;
        for _ in 0..7 {
            let begun = std::time::Instant::now();
            let size = [1920, 1080];
            let mut view = from([1., 2., 4.]);
            (view.viewport.width_px, view.viewport.height_px) = (size[0], size[1]);
            let opts = Options { force_software: true, read_ids: false, ..Options::default() };
            last = Some(r.draw(&scene, &view, size, opts, wgpu::Color::BLACK).unwrap());
            let one = fid_render::frame::graph::Rect { x: 0, y: 0, width: 1, height: 1 };
            r.graph().read_colour(r.targets().unwrap(), one).unwrap();
            times.push(begun.elapsed().as_millis());
        }
        times.sort_unstable();
        println!("{} triangles: {} ms (median of {times:?}), {last:?}", scene.meshes[0].triangles.len(), times[3]);
    }
}
