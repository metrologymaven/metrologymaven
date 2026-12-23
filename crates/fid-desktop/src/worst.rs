//! The place of the worst deviation in the 3D view: the direction to see it from, and a mark on it.
use fid_view::draw::{cross, dot, sub, unit, Point, Scene};
use fid_view::state::{Camera, Projection};
use std::sync::atomic::{AtomicBool, Ordering};

/// Whether something of the scene's surfaces lies between a point and an eye far away in a direction.
/// A search that was given up finds everything covered.
fn is_covered(scene: &Scene, at: Point, towards: Point, reach: f64, stop: &AtomicBool) -> bool {
    let from: Point = std::array::from_fn(|k| at[k] + towards[k] * reach * 1e-4);
    let mut parts = scene.meshes.iter().flat_map(|m| m.triangles.chunks(4096).map(move |t| (m, t)));
    parts.any(|(m, triangles)| {
        if stop.load(Ordering::Relaxed) {
            return true;
        }
        triangles.iter().filter_map(|t| m.triangle(t)).any(|v| {
            let [a, b, c] = v.map(|v| v.position);
            // Moeller and Trumbore (1997).
            let (ab, ac) = (sub(b, a), sub(c, a));
            let p = cross(towards, ac);
            let det = dot(ab, p);
            if det == 0. {
                return false;
            }
            let s = sub(from, a);
            let u = dot(s, p) / det;
            let q = cross(s, ab);
            let w = dot(towards, q) / det;
            u >= 0. && w >= 0. && u + w <= 1. && dot(ac, q) / det > 0.
        })
    })
}

/// The most tests of a triangle for the search in finer directions: about half a second.
const MAX_TESTS: usize = 60_000_000;

/// The direction from a point of the scene to an eye that sees it: the present one if it does, then
/// the one that the surface faces, then others that see the surface from its front, steeply first.
/// None when no direction that was tried sees it, as for a place deep in a narrow hole.
/// `stop` ends it early, without an answer.
pub(crate) fn eye_direction(
    scene: &Scene,
    at: Point,
    facing: Option<Point>,
    now: Point,
    reach: f64,
    stop: &AtomicBool,
) -> Option<Point> {
    let front = facing.unwrap_or(now);
    let steep = |d: &Point, least: f64| facing.is_none_or(|f| dot(*d, f) > least);
    let sees = |d: &Point| !stop.load(Ordering::Relaxed) && !is_covered(scene, at, *d, reach, stop);
    let sorted = |mut all: Vec<Point>| {
        all.retain(|d| *d != [0.; 3]);
        all.sort_by(|a, b| dot(*b, front).total_cmp(&dot(*a, front)));
        all
    };
    let mut plain = Vec::new();
    for x in [-1., 0., 1.] {
        for y in [-1., 0., 1.] {
            plain.extend([-1., 0., 1.].map(|z| unit([x, y, z])));
        }
    }
    // From too low above the surface its colour is hard to read.
    let mut first = [now, front].into_iter().chain(sorted(plain)).filter(|d| steep(d, 0.3));
    if let Some(d) = first.find(sees) {
        return Some(d);
    }
    // Finer, evenly over the sphere (a Fibonacci lattice), and flatter: better than not at all.
    let triangles: usize = scene.meshes.iter().map(|m| m.triangles.len()).sum();
    let count = (MAX_TESTS / triangles.max(1)).min(600);
    let turn = std::f64::consts::PI * (3. - 5_f64.sqrt());
    let fine = (0..count).map(|i| {
        let z = 1. - (2. * i as f64 + 1.) / count as f64;
        let (sin, cos) = (turn * i as f64).sin_cos();
        let r = (1. - z * z).sqrt();
        [r * cos, r * sin, z]
    });
    sorted(fine.collect()).into_iter().filter(|d| steep(d, 0.05)).find(sees)
}

/// The place of a point in a view, in its pixels; none behind the eye.
pub(crate) fn pixel(camera: &Camera, at: Point, size: [f64; 2]) -> Option<[f64; 2]> {
    let forward = unit(sub(camera.target_m, camera.eye_m));
    let right = unit(cross(forward, camera.up));
    let up = cross(right, forward);
    let d = sub(at, camera.eye_m);
    let half = match camera.projection {
        Projection::Ortho { height_m } => height_m / 2.,
        Projection::Perspective { fov_y_rad } => dot(d, forward) * (fov_y_rad / 2.).tan(),
    };
    let per_metre = size[1] / 2. / half;
    (half > 0.).then(|| [size[0] / 2. + dot(d, right) * per_metre, size[1] / 2. - dot(d, up) * per_metre])
}

/// A dark ring between two light ones, `side` pixels wide, with straight alpha. It is seen on every
/// colour, and the place itself stays free.
pub(crate) fn ring(side: u32) -> Vec<u8> {
    let half = f64::from(side) / 2.;
    let wide = half * 0.12;
    let mut out = Vec::with_capacity(side as usize * side as usize * 4);
    for i in 0..side * side {
        let [x, y] = [i % side, i / side].map(|v| f64::from(v) + 0.5 - half);
        let from_middle = (x.hypot(y) - (half - 1.5 * wide - 1.)).abs();
        let light = (1.5 * wide + 0.5 - from_middle).clamp(0., 1.);
        let dark = (0.5 * wide + 0.5 - from_middle).clamp(0., 1.);
        let grey = (255. * (1. - dark)).round() as u8;
        out.extend([grey, grey, grey, (light * 255.).round() as u8]);
    }
    out
}

/// A dark cross with light edges, `side` pixels wide, with straight alpha. Its middle stays free.
pub(crate) fn middle(side: u32) -> Vec<u8> {
    let half = f64::from(side) / 2.;
    let mut out = Vec::with_capacity(side as usize * side as usize * 4);
    for i in 0..side * side {
        let [x, y] = [i % side, i / side].map(|v| (f64::from(v) + 0.5 - half).abs());
        let (across, along) = (x.min(y), x.max(y));
        let (free, thin) = (half * 0.3, half * 0.09);
        let light = along > free && across < 2. * thin + 0.5;
        let dark = across < thin.max(0.6) && along > free + 1. && along < half - 1.;
        out.extend(if dark { [0, 0, 0, 255] } else { [255, 255, 255, if light { 255 } else { 0 }] });
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    static GO: AtomicBool = AtomicBool::new(false);
    use fid_view::draw::{Mesh, MeshDisplayMode, Paint, Triangle, Vertex};

    /// A square of two triangles in a plane z, over -1 to 1.
    fn sheet(z: f64) -> Mesh {
        let at = |x, y| Vertex::at([x, y, z], [0., 0., 1.]);
        let triangle = |c| Triangle { id: [1, 0], corners: c, colour: [1.; 3], paint: Paint::Flat };
        Mesh {
            entity: fid_uuid::Uuid::from_u128(1),
            vertices: vec![at(-1., -1.), at(1., -1.), at(1., 1.), at(-1., 1.)],
            triangles: vec![triangle([0, 1, 2]), triangle([0, 2, 3])],
            mode: MeshDisplayMode::Shaded,
            cap_id: None,
            exaggeration: 1,
        }
    }

    #[test]
    fn the_eye_goes_where_it_sees_the_place() {
        let up = [0., 0., 1.];
        let slanted = unit([0., 1., 1.]);
        let mut scene = Scene { meshes: vec![sheet(0.)], ..Scene::default() };
        let from = |scene: &Scene, now| eye_direction(scene, [0.5, 0.2, 0.], Some(up), now, 1., &GO);
        // A view that sees it is kept; one from behind goes to the front.
        assert_eq!(from(&scene, slanted), Some(slanted));
        assert_eq!(from(&scene, [0., 0., -1.]), Some(up));
        // A lid close above covers the front: the eye looks in from the side where the lid ends.
        scene.meshes.push(sheet(0.6));
        let seen = from(&scene, up).unwrap();
        assert!(!is_covered(&scene, [0.5, 0.2, 0.], seen, 1., &GO) && dot(seen, up) > 0.3, "{seen:?}");
        // Under a lid without end nothing sees it, and that is the answer.
        scene.meshes[1].vertices.iter_mut().for_each(|v| v.position = v.position.map(|x| x * 100.));
        scene.meshes[1].vertices.iter_mut().for_each(|v| v.position[2] = 0.6);
        assert_eq!(from(&scene, slanted), None);
    }

    #[test]
    fn a_search_that_is_given_up_has_no_answer() {
        let scene = Scene { meshes: vec![sheet(0.)], ..Scene::default() };
        let up = [0., 0., 1.];
        assert_eq!(eye_direction(&scene, [0.5, 0.2, 0.], Some(up), up, 1., &AtomicBool::new(true)), None);
    }

    /// A round hole, open at both ends, 1 wide and `deep` long, and a place on its wall in the middle.
    fn in_a_hole(deep: f64) -> Option<Point> {
        let n = 48;
        let at = |i: u32, z: f64| {
            let (sin, cos) = (f64::from(i % n) * std::f64::consts::TAU / f64::from(n)).sin_cos();
            Vertex::at([cos / 2., sin / 2., z], [-cos, -sin, 0.])
        };
        let mut hole = sheet(0.);
        hole.vertices = (0..n).flat_map(|i| [at(i, -deep / 2.), at(i, deep / 2.)]).collect();
        let triangle = |corners| Triangle { corners, ..hole.triangles[0] };
        hole.triangles = (0..n)
            .flat_map(|i| {
                let (a, b) = (2 * i, 2 * ((i + 1) % n));
                [triangle([a, b, a + 1]), triangle([b, b + 1, a + 1])]
            })
            .collect();
        let scene = Scene { meshes: vec![hole], ..Scene::default() };
        // The middle of a facet.
        let (sin, cos) = (std::f64::consts::PI / f64::from(n)).sin_cos();
        let r = 0.5 * cos;
        let (place, facing) = ([r * cos, r * sin, 0.01], [-cos, -sin, 0.]);
        let d = eye_direction(&scene, place, Some(facing), [0., 0., 1.], deep.max(1.), &GO)?;
        assert!(!is_covered(&scene, place, d, 1., &GO) && dot(d, facing) > 0.05, "{d:?}");
        Some(d)
    }

    #[test]
    fn a_place_in_a_hole_is_seen_or_said_to_be_hidden() {
        for deep in [0.5, 1.5, 4., 10.] {
            assert!(in_a_hole(deep).is_some(), "{deep}");
        }
        assert_eq!(in_a_hole(100.), None);
    }

    #[test]
    fn a_ring_is_open_in_the_middle_and_has_both_tones() {
        let image = ring(40);
        let at = |x: usize, y: usize| <[u8; 4]>::try_from(&image[(y * 40 + x) * 4..][..4]).unwrap();
        assert_eq!(at(20, 20)[3], 0);
        assert_eq!(at(0, 0)[3], 0);
        let row: Vec<_> = (0..20).map(|x| at(x, 20)).collect();
        assert!(row.contains(&[0, 0, 0, 255]) && row.iter().filter(|p| **p == [255; 4]).count() >= 2);
    }
}
