//! The place of the worst deviation in the 3D view: the direction to see it from, and a mark on it.
use fid_view::draw::{cross, dot, sub, unit, Point, Scene};
use fid_view::state::{Camera, Projection};

/// Whether something of the scene's surfaces lies between a point and an eye far away in a direction.
fn is_covered(scene: &Scene, at: Point, towards: Point, reach: f64) -> bool {
    let from: Point = std::array::from_fn(|k| at[k] + towards[k] * reach * 1e-4);
    scene.meshes.iter().any(|m| {
        m.triangles.iter().filter_map(|t| m.triangle(t)).any(|v| {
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

/// The direction from a point of the scene to an eye that sees it: the present one if it does, then
/// the one that the surface faces, then others that see the surface from its front. The place can be
/// closed in on all sides; then it is seen from its front, and the mark shows it through the part.
pub(crate) fn eye_direction(scene: &Scene, at: Point, facing: Option<Point>, now: Point, reach: f64) -> Point {
    let front = facing.unwrap_or(now);
    let mut others = Vec::new();
    for x in [-1., 0., 1.] {
        for y in [-1., 0., 1.] {
            others.extend([-1., 0., 1.].map(|z| unit([x, y, z])));
        }
    }
    others.retain(|d| *d != [0.; 3]);
    others.sort_by(|a, b| dot(*b, front).total_cmp(&dot(*a, front)));
    // From too low above the surface its colour cannot be read.
    let in_front = |d: &Point| facing.is_none_or(|f| dot(*d, f) > 0.3);
    let all = [now, front].into_iter().chain(others).filter(in_front);
    all.into_iter().find(|d| !is_covered(scene, at, *d, reach)).unwrap_or(front)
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

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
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
        let from = |scene: &Scene, now| eye_direction(scene, [0.5, 0.2, 0.], Some(up), now, 1.);
        // A view that sees it is kept; one from behind goes to the front.
        assert_eq!(from(&scene, slanted), slanted);
        assert_eq!(from(&scene, [0., 0., -1.]), up);
        // A lid close above covers the front: the eye looks in from the side where the lid ends.
        scene.meshes.push(sheet(0.6));
        let seen = from(&scene, up);
        assert!(!is_covered(&scene, [0.5, 0.2, 0.], seen, 1.) && dot(seen, up) > 0.3, "{seen:?}");
        // Under a lid without end nothing is better than the front.
        scene.meshes[1].vertices.iter_mut().for_each(|v| v.position = v.position.map(|x| x * 100.));
        scene.meshes[1].vertices.iter_mut().for_each(|v| v.position[2] = 0.6);
        assert_eq!(from(&scene, slanted), up);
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
