//! From which corner a picture shows most: the one way to choose it, for `fit:best` and for reports. A camera that always
//! looks from one corner can show nothing but the back of what was scanned.
use fid_overlay::label::draw::project;
use fid_project::Uuid;
use fid_render::shade::back;
use fid_scan_cmd::{Element, Project};
use fid_scan_cmp::DevStatus;
use fid_view::{
    draw::{cross, dot, sub, unit, Point, Scene},
    nav::{fit_camera, BoundingSphere},
    state::{default_view_state, Projection, ViewState},
};
use std::collections::BTreeSet;

/// What follows `fit:` in the name of the view.
pub(crate) const NAME: &str = "best";

/// A place that the picture is about, such as the largest deviation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Place {
    pub at: Point,
    /// Away from the material of the reference. `None` when nobody knows it: then it is on no far side.
    pub outward: Option<Point>,
}

/// How a place is seen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sight {
    Seen,
    /// It points away from the viewer, so at best it is seen from behind.
    FarSide,
    /// Something stands in front of it.
    Hidden,
}
impl Sight {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Seen => "seen",
            Self::FarSide => "far_side",
            Self::Hidden => "hidden",
        }
    }
}

/// A scene from one view.
pub(crate) struct Eye<'a> {
    view: &'a ViewState,
    scene: &'a Scene,
    cover: Option<Cover>,
}
impl<'a> Eye<'a> {
    pub fn new(view: &'a ViewState, scene: &'a Scene) -> Self {
        Self { view, scene, cover: Cover::new(view, scene) }
    }
    pub fn sight(&self, place: &Place) -> Sight {
        if place.outward.is_some_and(|out| !self.faces(place.at, out)) {
            Sight::FarSide
        } else if super::labels::behind(place.at, self.view, &self.scene.meshes)
            || self.cover.as_ref().is_some_and(|c| c.hides(self.view, place.at))
        {
            Sight::Hidden
        } else {
            Sight::Seen
        }
    }
    fn faces(&self, at: Point, outward: Point) -> bool {
        let c = &self.view.camera;
        let to_eye = match c.projection {
            Projection::Perspective { .. } => sub(c.eye_m, at),
            Projection::Ortho { .. } => sub(c.eye_m, c.target_m),
        };
        dot(outward, to_eye) > 0.
    }
    /// How much of the front is seen: pixels of surfaces, and those points of clouds whose outward side is known.
    fn front(&self, facing: &Facing, cancelled: &dyn Fn() -> bool) -> Option<u64> {
        let is_reversed = |entity| facing.reversed.contains(&entity);
        let surfaces = back::count(&self.scene.meshes, self.view, &is_reversed, cancelled)?.front;
        let hides = |at| self.cover.as_ref().is_some_and(|c| c.hides(self.view, at));
        let points = facing.known.iter().filter(|(at, out)| self.faces(*at, *out) && !hides(*at));
        Some(surfaces + points.count() as u64)
    }
}

/// What points stand in front of: the nearest point in each cell of a coarse picture. There is always something between
/// two points, so the cells are so wide that a few points fall into each, and what is only a little nearer is the same
/// surface.
struct Cover {
    nearest: Vec<f64>,
    cells: [usize; 2],
    /// Side of a cell in pixels of the view.
    cell_px: f64,
}
impl Cover {
    /// Nearer by this many cells is something else. A surface that leans by less than this times its width is not in front
    /// of itself.
    const SAME_CELLS: f64 = 4.;

    fn new(view: &ViewState, scene: &Scene) -> Option<Self> {
        let count = scene.points.iter().map(|(_, all)| all.len()).sum::<usize>();
        if count == 0 {
            return None;
        }
        let size = [view.viewport.width_px, view.viewport.height_px].map(f64::from);
        // Four points in a cell if they filled the picture, and about eight as they do not.
        let along = ((count as f64).sqrt() / 2.).clamp(8., f64::from(SIDE_PX));
        let cell_px = (size[0].min(size[1]) / along).max(1.);
        let cells = size.map(|v| (v / cell_px).ceil().max(1.) as usize);
        let mut out = Self { nearest: vec![f64::INFINITY; cells[0] * cells[1]], cells, cell_px };
        let is_cut = |p: Point| view.clips.iter().any(|c| dot(c.normal, p) < c.offset_m);
        for p in scene.points.iter().flat_map(|(_, all)| all).map(|s| s.position).filter(|p| !is_cut(*p)) {
            if let Some(there) = out.cell(view, p).and_then(|[x, y]| out.nearest.get_mut(y * cells[0] + x)) {
                *there = there.min(depth(view, p));
            }
        }
        Some(out)
    }
    fn cell(&self, view: &ViewState, p: Point) -> Option<[usize; 2]> {
        let at = project(view, p)?.map(|v| v / self.cell_px);
        let is_inside = at.iter().zip(self.cells).all(|(v, n)| *v >= 0. && *v < n as f64);
        is_inside.then(|| at.map(|v| v as usize))
    }
    /// Whether points in the cell of `p` and in most of those around it are nearer than its surface. One loose point
    /// hides nothing.
    fn hides(&self, view: &ViewState, p: Point) -> bool {
        let Some([x, y]) = self.cell(view, p) else { return false };
        let far = depth(view, p);
        let high = f64::from(view.viewport.height_px);
        let per_px = match view.camera.projection {
            Projection::Perspective { fov_y_rad } => 2. * far * (fov_y_rad / 2.).tan() / high,
            Projection::Ortho { height_m } => height_m / high,
        };
        let same = Self::SAME_CELLS * self.cell_px * per_px;
        let is_nearer = |x: usize, y: usize| {
            x < self.cells[0] && self.nearest.get(y * self.cells[0] + x).is_some_and(|near| *near < far - same)
        };
        let around = (y.saturating_sub(1)..=y + 1).flat_map(|y| (x.saturating_sub(1)..=x + 1).map(move |x| (x, y)));
        is_nearer(x, y) && around.filter(|(x, y)| is_nearer(*x, *y)).count() > 4
    }
}
/// How far a point is before the camera.
fn depth(view: &ViewState, p: Point) -> f64 {
    let c = &view.camera;
    dot(sub(p, c.eye_m), unit(sub(c.target_m, c.eye_m)))
}

/// Most points of a comparison for which its reference is asked where outside is.
const ASKED: usize = 4_000;

/// The largest deviation above or below nominal of one comparison.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Extreme {
    pub place: Place,
    pub deviation_m: f64,
    pub field: Uuid,
}

/// What the references of the comparisons in a picture say about where outside is: the triangles of a scan can run the
/// wrong way round, and a cloud has no front at all.
#[derive(Debug, Default)]
pub(crate) struct Facing {
    /// Of each comparison the largest deviation above and the largest below nominal, the one farthest from nominal first.
    pub extremes: Vec<Extreme>,
    /// Points of clouds whose outward side is known, with that side.
    known: Vec<(Point, Point)>,
    /// The scans most of whose triangles run around another side than the outward one of the reference.
    reversed: BTreeSet<Uuid>,
    /// Whether the reference of one of them is a mesh too, so that it can be the one that faces inwards.
    is_either: bool,
}
impl Facing {
    /// What the key says when the triangles run the wrong way round, because the renderer draws the outer side as a back,
    /// and what a person can do about it.
    pub fn reversal(&self) -> Option<[&'static str; 2]> {
        match (self.reversed.is_empty(), self.is_either) {
            (true, _) => None,
            (_, false) => Some([
                "The triangles of this scan face inwards",
                "turn them round with `mesh invert-normals` and compare again with the mesh that this makes",
            ]),
            (_, true) => Some([
                "The triangles of scan and reference face opposite ways",
                "one of the two faces inwards; turn that one round with `mesh invert-normals` and compare again with the \
                 mesh that this makes",
            ]),
        }
    }

    /// Of these comparisons as `scene` shows them, in the coordinates of their references. `None` when it was cancelled.
    pub fn of(project: &Project, fields: &[Uuid], scene: &Scene, cancelled: &dyn Fn() -> bool) -> Option<Self> {
        let mut out = Self::default();
        for id in fields {
            out.add(project, *id, scene, cancelled)?;
        }
        out.extremes.sort_by(|a, b| b.deviation_m.abs().total_cmp(&a.deviation_m.abs()));
        Some(out)
    }
    fn add(&mut self, project: &Project, id: Uuid, scene: &Scene, cancelled: &dyn Fn() -> bool) -> Option<()> {
        let Some(Element::Field { actual, field }) = project.elements.get(&id) else { return Some(()) };
        // Where each sample is drawn, and a triangle at it.
        let mut drawn: Vec<Option<(Point, Option<u32>)>> = vec![None; field.values().len()];
        for sprite in scene.points.iter().filter(|(id, _)| id == actual).flat_map(|(_, all)| all) {
            if let Some(slot) = drawn.get_mut(sprite.id[1] as usize) {
                *slot = Some((sprite.position, None));
            }
        }
        let mesh = scene.meshes.iter().find(|m| m.entity == *actual);
        if let (Some(mesh), Ok(view)) = (mesh, project.mesh(*actual)) {
            for ((i, t), samples) in (0u32..).zip(&mesh.triangles).zip(view.mesh().triangles()) {
                if i % (1 << 18) == 0 && cancelled() {
                    return None;
                }
                let Some(corners) = mesh.triangle(t) else { continue };
                for (corner, sample) in corners.iter().zip(samples) {
                    if let Some(slot @ None) = drawn.get_mut(sample as usize) {
                        *slot = Some((corner.position, Some(i)));
                    }
                }
            }
        }
        // Only what has a value: a small part of the scan can be all that was judged.
        let judged = drawn.iter().zip(field.values()).zip(field.statuses()).enumerate();
        let judged = judged.filter(|(_, (_, status))| **status == DevStatus::Valid);
        let judged: Vec<(usize, Point, Option<u32>, f64)> =
            judged.filter_map(|(i, ((drawn, value), _))| drawn.map(|(at, t)| (i, at, t, *value))).collect();
        let by_value = |a: &&(usize, Point, Option<u32>, f64), b: &&(usize, Point, Option<u32>, f64)| {
            // Of equal ones the first.
            a.3.total_cmp(&b.3).then(b.0.cmp(&a.0))
        };
        let high = judged.iter().max_by(by_value).filter(|s| s.3 > 0.);
        let low = judged.iter().min_by(|a, b| a.3.total_cmp(&b.3).then(a.0.cmp(&b.0))).filter(|s| s.3 < 0.);
        let every = judged.len().div_ceil(ASKED).max(1);
        let ends: Vec<_> = high.into_iter().chain(low).collect();
        let samples: Vec<_> = ends.iter().copied().chain(judged.iter().step_by(every)).collect();
        if cancelled() {
            return None;
        }
        let asked: Vec<(usize, Point)> = samples.iter().map(|s| (s.0, s.1)).collect();
        let outward = project.outward(field, &asked);
        let out = |k: usize| outward.get(k).copied().flatten();
        let own = |t: Option<u32>| {
            let corners = mesh.and_then(|m| m.triangle(m.triangles.get(t? as usize)?))?;
            Some(normal(corners.map(|v| v.position)))
        };
        let (mut with, mut against) = (0u32, 0u32);
        for (k, (_, at, triangle, _)) in samples.iter().enumerate().skip(ends.len()) {
            match (out(k), own(*triangle)) {
                (Some(out), None) => self.known.push((*at, out)),
                (Some(out), Some(own)) if dot(own, out) < 0. => against += 1,
                (Some(_), Some(_)) => with += 1,
                (None, _) => {}
            }
        }
        let is_reversed = against > with;
        if is_reversed {
            self.reversed.insert(*actual);
            let nominal = field.provenance().nominal_digest;
            let is_body = |e: &Element| matches!(e, Element::Cad { .. }) && e.digest() == nominal;
            self.is_either |= !project.elements.values().any(is_body);
        }
        for (k, (_, at, triangle, value)) in ends.iter().enumerate() {
            // Where the reference has no answer the side of the scan counts, turned round like the rest of it.
            let own = || own(*triangle).map(|n| if is_reversed { n.map(|v| -v) } else { n });
            let place = Place { at: *at, outward: out(k).or_else(own) };
            self.extremes.push(Extreme { place, deviation_m: *value, field: id });
        }
        Some(())
    }
    /// The corner from which these comparisons are seen best, see [`corner`].
    pub fn corner(&self, scene: &Scene, cancelled: &dyn Fn() -> bool) -> Option<Option<Corner>> {
        let places: Vec<_> = self.extremes.iter().map(|e| e.place).collect();
        corner(scene, &places, self, cancelled)
    }
}
/// The side from which the corners run against the clock. Its length is no unit.
fn normal([a, b, c]: [Point; 3]) -> Point {
    cross(sub(b, a), sub(c, a))
}

/// The corners in the order in which they win when several are as good: the usual one, the one below it, the others.
const CORNERS: [(&str, Point); 8] = [
    ("+x+y+z", [1., 1., 1.]),
    ("+x+y-z", [1., 1., -1.]),
    ("+x-y+z", [1., -1., 1.]),
    ("+x-y-z", [1., -1., -1.]),
    ("-x+y+z", [-1., 1., 1.]),
    ("-x+y-z", [-1., 1., -1.]),
    ("-x-y+z", [-1., -1., 1.]),
    ("-x-y-z", [-1., -1., -1.]),
];
/// Two corners that show the front to within this many percent are as good: the opposite sides of a closed part show
/// about the same, and noise of the scan must not decide.
const SAME_PERCENT: u64 = 5;
/// Side of the small picture that is looked at. It does not depend on the picture that is made, so that the corner does
/// not change with its size.
const SIDE_PX: u32 = 480;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Corner {
    /// Where the camera stands, for example `+x+y-z`.
    pub name: &'static str,
    /// The direction in which it looks, of length 1. Up is `+z`.
    pub looks: Point,
    /// How each place is seen from there.
    pub places: Vec<Sight>,
}

/// First a corner from which all `places` are seen, then one from which the first of them is, then the one that shows the
/// most of the front. `places` begin with the most important one. Outer `None` when it was cancelled, inner one when there
/// is nothing to see.
pub(crate) fn corner(
    scene: &Scene,
    places: &[Place],
    facing: &Facing,
    cancelled: &dyn Fn() -> bool,
) -> Option<Option<Corner>> {
    let corners = scene.meshes.iter().flat_map(|m| m.vertices.iter().map(|v| v.position));
    let sprites = scene.points.iter().flat_map(|(_, all)| all.iter().map(|s| s.position));
    let all: Vec<_> = corners.chain(sprites).collect();
    let Some(sphere) = BoundingSphere::from_points(&all) else { return Some(None) };
    let mut found = Vec::with_capacity(CORNERS.len());
    for (name, from) in CORNERS {
        let looks = unit(from.map(|v| -v));
        let mut view = default_view_state(SIDE_PX, SIDE_PX);
        let c = &mut view.camera;
        (c.eye_m, c.target_m, c.up) = (looks.map(|v| -v), [0.; 3], [0., 0., 1.]);
        *c = fit_camera(c, sphere, view.viewport);
        let eye = Eye::new(&view, scene);
        let front = eye.front(facing, cancelled)?;
        let mut sights = Vec::with_capacity(places.len());
        for place in places {
            if cancelled() {
                return None;
            }
            sights.push(eye.sight(place));
        }
        let is_seen = |s: &Sight| *s == Sight::Seen;
        let rank = match (sights.iter().all(is_seen), sights.first().is_some_and(is_seen)) {
            (true, _) => 2,
            (_, true) => 1,
            _ => 0,
        };
        found.push((rank, front, Corner { name, looks, places: sights }));
    }
    let top = found.iter().map(|f| f.0).max().unwrap_or(0);
    found.retain(|f| f.0 == top);
    let most = found.iter().map(|f| f.1).max().unwrap_or(0);
    let is_as_good = |front: u64| front.saturating_mul(100) >= most.saturating_mul(100 - SAME_PERCENT);
    Some(found.into_iter().find(|f| is_as_good(f.1)).map(|f| f.2))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]
    use super::*;
    use fid_view::draw::{Mesh, MeshDisplayMode, Paint, Sprite, Triangle, Vertex};

    /// Triangles with corners of their own; its normals are those of its corners.
    fn part(id: u128, all: &[[Point; 3]]) -> Mesh {
        let normal = |[a, b, c]: &[Point; 3]| unit(cross(sub(*b, *a), sub(*c, *a)));
        let triangle = |i: u32| Triangle {
            id: [1, i],
            corners: [3 * i, 3 * i + 1, 3 * i + 2],
            colour: [0.5; 3],
            paint: Paint::Flat,
        };
        Mesh {
            entity: Uuid::from_u128(id),
            vertices: all.iter().flat_map(|t| t.map(|p| Vertex::at(p, normal(t)))).collect(),
            triangles: (0..all.len() as u32).map(triangle).collect(),
            mode: MeshDisplayMode::Shaded,
            cap_id: None,
            exaggeration: 1,
        }
    }
    /// A square around `at` with the sides `u` and `v`; its front is where `u` and `v` turn against the clock.
    fn square(at: Point, u: Point, v: Point) -> [[Point; 3]; 2] {
        let p = |a: f64, b: f64| std::array::from_fn(|k| at[k] + a * u[k] + b * v[k]);
        let [a, b, c, d] = [p(-1., -1.), p(1., -1.), p(1., 1.), p(-1., 1.)];
        [[a, b, c], [a, c, d]]
    }
    fn scene(meshes: Vec<Mesh>) -> Scene {
        Scene { meshes, points: vec![], lines: vec![] }
    }
    fn best(scene: &Scene, places: &[Place], reversed: bool) -> Corner {
        let reversed = scene.meshes.iter().map(|m| m.entity).filter(|_| reversed).collect();
        corner(scene, places, &Facing { reversed, ..Facing::default() }, &|| false).unwrap().unwrap()
    }
    const X: Point = [1., 0., 0.];
    const Y: Point = [0., 1., 0.];
    const Z: Point = [0., 0., 1.];
    fn cube(h: f64) -> Vec<[Point; 3]> {
        let (x, y, z) = (X.map(|v| v * h), Y.map(|v| v * h), Z.map(|v| v * h));
        let minus = |p: Point| p.map(|v| -v);
        [(x, y, z), (minus(x), z, y), (y, z, x), (minus(y), x, z), (z, x, y), (minus(z), y, x)]
            .into_iter()
            .flat_map(|(at, u, v)| square(at, u, v))
            .collect()
    }

    /// The face of the owner's example points down: from above there is only its back.
    #[test]
    fn a_face_that_points_down_is_seen_from_below() {
        let down = scene(vec![part(1, &square([0.; 3], Y, X))]);
        assert_eq!(best(&down, &[], false).name, "+x+y-z");
        let up = scene(vec![part(1, &square([0.; 3], X, Y))]);
        assert_eq!(best(&up, &[], false).name, "+x+y+z");
        // Triangles that run the wrong way round do not count when the outward side is known.
        assert_eq!(best(&down, &[], true).name, "+x+y+z");
        assert_eq!(best(&up, &[], true).name, "+x+y-z");
    }

    #[test]
    fn a_closed_part_is_seen_from_the_usual_corner_whatever_the_noise() {
        assert_eq!(best(&scene(vec![part(1, &cube(1.))]), &[], false).name, "+x+y+z");
        // A little more to see from another corner is no reason, much more is.
        let with = |wide: f64| {
            let mut all = cube(1.);
            all.extend(square([-1.001, 0., 0.], Z.map(|v| v * wide), Y.map(|v| v * wide)));
            best(&scene(vec![part(1, &all)]), &[], false).name
        };
        assert_eq!(with(1.01), "+x+y+z");
        assert_eq!(with(3.), "-x+y+z");
    }

    #[test]
    fn the_places_decide_before_what_is_seen_most() {
        let part = scene(vec![part(1, &cube(1.))]);
        let at = |p: Point| Place { at: p, outward: Some(p) };
        // On the left and on the bottom.
        let left = at([-1., 0.2, 0.1]);
        let bottom = at([0.1, 0.2, -1.]);
        let found = best(&part, &[left, bottom], false);
        assert_eq!((found.name, found.places), ("-x+y-z", vec![Sight::Seen; 2]));
        // On opposite sides only one can be seen: the first.
        let right = at([1., 0., 0.]);
        for (first, second, name) in [(left, right, "-x+y+z"), (right, left, "+x+y+z")] {
            let found = best(&part, &[first, second], false);
            assert_eq!((found.name, found.places), (name, vec![Sight::Seen, Sight::FarSide]));
        }
    }

    /// Hidden is another thing than seen from behind.
    #[test]
    fn a_place_behind_something_is_hidden() {
        // A plate with a roof over it that is open to no corner above.
        let mut all = square([0.; 3], X, Y).to_vec();
        all.extend(square([0., 0., 0.05], X.map(|v| v * 3.), Y.map(|v| v * 3.)));
        let scene = scene(vec![part(1, &all)]);
        let place = |outward| Place { at: [0.1, 0.2, 0.], outward: Some(outward) };
        let found = best(&scene, &[place(Z)], false);
        assert_eq!((found.name, found.places), ("+x+y+z", vec![Sight::Hidden]));
        let found = best(&scene, &[place(Z.map(|v| -v))], false);
        assert_eq!((found.name, found.places), ("+x+y-z", vec![Sight::Seen]));
        let unknown = Place { at: [0.1, 0.2, 0.], outward: None };
        assert_eq!(best(&scene, &[unknown], false).places, [Sight::Seen]);
    }

    fn cloud(points: impl IntoIterator<Item = Point>) -> Scene {
        let sprite = |(i, p): (u32, Point)| Sprite { id: [2, i], position: p, colour: [0.5; 3], size_px: 5 };
        Scene {
            meshes: vec![],
            points: vec![(Uuid::from_u128(8), (0..).zip(points).map(sprite).collect())],
            lines: vec![],
        }
    }
    /// Points without an order, as a scanner gives them: three coordinates between 0 and 1.
    fn scattered(count: u32, seed: u64) -> impl Iterator<Item = Point> {
        let mut state = seed;
        let mut next = move || {
            state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let z = (state ^ (state >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            let z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
        };
        (0..count).map(move |_| std::array::from_fn(|_| next()))
    }

    /// Of many points only a few are asked, and which they are must not decide between corners that are as good.
    #[test]
    fn a_cloud_is_seen_from_where_the_reference_points() {
        for (count, seed) in [(3_000, 1), (100_000, 1), (100_000, 2), (100_000, 3), (100_000, 4), (1_000_000, 5)] {
            let flat = cloud(scattered(count, seed).map(|[x, y, _]| [x, y, 0.]));
            for (out, name) in [(Z, "+x+y+z"), (Z.map(|v| -v), "+x+y-z")] {
                let every = count as usize / 2_000;
                let known = flat.points[0].1.iter().step_by(every.max(1)).map(|s| (s.position, out)).collect();
                let facing = Facing { known, ..Facing::default() };
                let found = corner(&flat, &[], &facing, &|| false).unwrap().unwrap();
                assert_eq!(found.name, name, "{count} {seed}");
            }
        }
        let flat = cloud(scattered(3_000, 1).map(|[x, y, _]| [x, y, 0.]));
        let place = Place { at: [0.; 3], outward: None };
        assert_eq!(corner(&flat, &[place], &Facing::default(), &|| true), None);
        assert_eq!(corner(&Scene::default(), &[], &Facing::default(), &|| false), Some(None));
    }

    /// Points stand in front of what is behind them, and no surface stands in front of itself.
    #[test]
    fn points_hide_what_is_behind_them() {
        let mut view = default_view_state(1280, 720);
        for count in [3_000, 100_000, 1_000_000] {
            // Two plates, one half a part's width above the other.
            let plate = |z: f64, seed| scattered(count, seed).map(move |[x, y, _]| [x, y, z]);
            let mut two = cloud(plate(0., 1).chain(plate(0.5, 2)));
            let points: Vec<_> = two.points[0].1.iter().map(|s| s.position).collect();
            let c = &mut view.camera;
            (c.eye_m, c.target_m, c.up) = ([1., 1., 1.], [0.; 3], Z);
            *c = fit_camera(c, BoundingSphere::from_points(&points).unwrap(), view.viewport);
            // A loose point stands exactly before the second place, and hides nothing alone.
            let (at, eye_m) = ([0.9, 0.9, 0.], view.camera.eye_m);
            let position = std::array::from_fn(|k| at[k] + 0.3 * (eye_m[k] - at[k]));
            let loose = Sprite { id: [2, 2 * count], position, colour: [0.5; 3], size_px: 5 };
            two.points[0].1.push(loose);
            let eye = Eye::new(&view, &two);
            let sight = |at| eye.sight(&Place { at, outward: Some(Z) });
            // The line of sight from the first one goes through the upper plate, from the second beside it.
            assert_eq!(sight([0.2, 0.2, 0.]), Sight::Hidden, "{count}");
            assert_eq!(sight([0.9, 0.9, 0.]), Sight::Seen, "{count}");
            assert_eq!(eye.sight(&Place { at: [0.9, 0.9, 0.], outward: Some([0., 0., -1.]) }), Sight::FarSide);
            let above = points.iter().filter(|p| p[2] == 0.5);
            let hidden = above.clone().filter(|p| sight(**p) != Sight::Seen).count();
            assert_eq!(hidden, 0, "{count}");
        }
    }

    // -------------------------------------------------------------------- real comparisons

    /// Heights over a profile from left to right that runs along y: a floor with a wall on it, or without.
    const FLOOR: [[f64; 2]; 2] = [[-0.02, 0.], [0.02, 0.]];
    const WALL: [[f64; 2]; 6] = [[-0.02, 0.], [0.005, 0.], [0.005, 0.02], [0.007, 0.02], [0.007, 0.], [0.02, 0.]];

    /// The profile as triangles with their front above; `moved` moves each point of it. With
    /// `turned` the triangles run the other way round and the front is below.
    fn sheet(profile: &[[f64; 2]], moved: impl Fn(Point) -> Point, turned: bool) -> (Vec<Point>, Vec<[u64; 3]>) {
        const EACH: usize = 20;
        let mut points = vec![];
        let mut faces = vec![];
        for side in profile.windows(2) {
            let first = points.len() as u64;
            for j in 0..=EACH {
                for i in 0..=EACH {
                    let (u, v) = (i as f64 / EACH as f64, j as f64 / EACH as f64);
                    let [x, z] = [0, 1].map(|k| side[0][k] + u * (side[1][k] - side[0][k]));
                    points.push(moved([x, 0.04 * v - 0.02, z]));
                }
            }
            for k in 0..(EACH * EACH) as u64 {
                let a = first + k / EACH as u64 * (EACH as u64 + 1) + k % EACH as u64;
                let up = a + EACH as u64 + 1;
                faces.extend(
                    [[a, a + 1, up + 1], [a, up + 1, up]].map(|[a, b, c]| if turned { [a, c, b] } else { [a, b, c] }),
                );
            }
        }
        (points, faces)
    }
    /// What `fit:best` finds for a scan of `profile` against the profile itself. The floor points up, or down.
    fn found(profile: &[[f64; 2]], is_up: bool, is_cloud: bool, turned: bool) -> (Corner, Facing) {
        use fid_geo_types::{FrameRef, PointCloud};
        let frame = FrameRef::from_bytes([1; 16]);
        let id = Uuid::from_u128;
        let mesh = |(points, faces): (Vec<Point>, Vec<[u64; 3]>)| {
            fid_geo_types::Mesh::from_points(frame, &points, &faces).unwrap()
        };
        // A dent of 0.5 mm left of the wall and a smaller hill at the left end, across the normal of the floor.
        let bump = |p: Point| {
            let near = |x: f64, y: f64| (-((p[0] - x).powi(2) + (p[1] - y).powi(2)) / 0.002f64.powi(2)).exp();
            let lift = if p[2] == 0. { 0.0003 * near(-0.018, -0.01) - 0.0005 * near(-0.002, 0.) } else { 0. };
            [p[0], p[1], p[2] + if is_up { lift } else { -lift }]
        };
        let (points, faces) = sheet(profile, bump, turned == is_up);
        let mut project = Project::default();
        let actual = if is_cloud {
            let cloud = PointCloud::from_points(frame, &points).unwrap();
            Element::Cloud(Box::new(fid_scan_cmd::Cloud::new(cloud)))
        } else {
            Element::Mesh(Box::new(mesh((points, faces))))
        };
        project.elements.insert(id(1), actual);
        project.elements.insert(id(2), Element::Mesh(Box::new(mesh(sheet(profile, |p| p, !is_up)))));
        let line = format!("--actual {} --nominal {} --method shortest --max-distance 3mm --max-angle 3", id(1), id(2));
        project.invoke_cli("compare", "surface-cad", &line.split_whitespace().collect::<Vec<_>>()).unwrap();
        let is_field = |e: &Element| matches!(e, Element::Field { .. });
        let field = *project.elements.iter().find(|(_, e)| is_field(e)).unwrap().0;
        let geometry = match &project.elements[&id(1)] {
            Element::Cloud(c) => fid_geo_types::GeometryElement::PointCloud(c.data.as_ref().clone()),
            _ => fid_geo_types::GeometryElement::Mesh(project.mesh(id(1)).unwrap().mesh().clone()),
        };
        let targets = std::collections::BTreeMap::from([(id(1), fid_pick::Target::new(geometry, false).unwrap())]);
        let scene = crate::views::interactive::scene(&targets, &Default::default()).unwrap().0;
        let facing = Facing::of(&project, &[field], &scene, &|| false).unwrap();
        let corner = facing.corner(&scene, &|| false).unwrap().unwrap();
        (corner, facing)
    }

    /// Clouds and meshes of the upper and of the lower side, and triangles that run the wrong way round.
    #[test]
    fn the_reference_says_where_the_front_is() {
        for (is_up, name) in [(true, "+x+y+z"), (false, "+x+y-z")] {
            for (is_cloud, turned) in [(true, false), (false, false), (false, true)] {
                let what = format!("{name} cloud {is_cloud} turned {turned}");
                let (corner, facing) = found(&FLOOR, is_up, is_cloud, turned);
                assert_eq!((corner.name, corner.places.as_slice()), (name, &[Sight::Seen; 2][..]), "{what}");
                let deviations: Vec<_> = facing.extremes.iter().map(|e| e.deviation_m).collect();
                assert_eq!(facing.reversal().is_some(), turned, "{what}");
                // The dent is the farther one, and below nominal.
                assert!(deviations.len() == 2 && deviations[0] < -0.0004 && deviations[1] > 0.0002, "{deviations:?}");
            }
        }
    }

    #[test]
    fn a_wall_in_front_of_the_dent_moves_the_camera() {
        for is_cloud in [false, true] {
            let (corner, facing) = found(&WALL, true, is_cloud, false);
            assert_eq!((corner.name, corner.places.as_slice()), ("-x+y+z", &[Sight::Seen; 2][..]), "{is_cloud}");
            assert_eq!(facing.known.is_empty(), !is_cloud);
        }
    }
}
