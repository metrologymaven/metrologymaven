//! How much of a shape of a picture lies on others, with the same side out. Two opposite sides of one part, or a
//! fixture round it, take the same room and do not lie on each other.
use super::Uuid;
use fid_view::draw::{cross, dot, sub, unit, Point, Scene};
use std::collections::{BTreeMap, BTreeSet, HashMap};

type Box3 = [Point; 2];
/// A place of a surface and the side it faces, where that is known.
type Place = (Point, Option<Point>);
/// The normals of the clouds that have them, in the order of their points.
pub type Facings = BTreeMap<Uuid, Vec<Point>>;

/// The places taken of the one that lies on the other, and of that other.
const FEW: usize = 1500;
const MANY: usize = 8000;
/// The triangles that are looked at of one shape: a scan of millions says no more than these.
const LOOKED_AT: usize = 60_000;
/// How far apart two scans of one surface may lie, as a part of their size.
const NEAR: f64 = 0.012;

fn grown([lo, hi]: Box3, by: f64) -> Box3 {
    [lo.map(|x| x - by), hi.map(|x| x + by)]
}
fn meet(a: &Box3, b: &Box3) -> bool {
    (0..3).all(|k| a[0][k] <= b[1][k] && b[0][k] <= a[1][k])
}
fn holds([lo, hi]: &Box3, p: &Point) -> bool {
    (0..3).all(|k| (lo[k]..=hi[k]).contains(&p[k]))
}
fn around(all: impl Iterator<Item = Point>) -> Box3 {
    all.fold([[f64::INFINITY; 3], [f64::NEG_INFINITY; 3]], |[lo, hi], p| {
        [std::array::from_fn(|k| lo[k].min(p[k])), std::array::from_fn(|k| hi[k].max(p[k]))]
    })
}
fn size([lo, hi]: &Box3) -> f64 {
    let d = sub(*hi, *lo);
    dot(d, d).sqrt()
}

/// What a triangle has inside a box: its corners, one after the other.
fn cut(corners: [Point; 3], room: &Box3) -> Vec<Point> {
    let mut out = corners.to_vec();
    if corners.iter().all(|p| holds(room, p)) {
        return out;
    }
    for k in 0..3 {
        for (end, sign) in [(room[0][k], 1.), (room[1][k], -1.)] {
            let inside = |p: &Point| sign * (p[k] - end);
            let before = std::mem::take(&mut out);
            for (a, b) in before.iter().zip(before.iter().cycle().skip(1)) {
                let (at, to) = (inside(a), inside(b));
                if at >= 0. {
                    out.push(*a);
                }
                if (at < 0.) != (to < 0.) {
                    let part = at / (at - to);
                    out.push(std::array::from_fn(|n| a[n] + part * (b[n] - a[n])));
                }
            }
        }
    }
    out
}

/// The shapes of a scene by their elements.
pub(super) struct Shapes<'a> {
    scene: &'a Scene,
    facings: Facings,
    /// Those whose triangles or normals face the wrong way.
    inverted: BTreeSet<Uuid>,
    boxes: BTreeMap<Uuid, Box3>,
}

impl<'a> Shapes<'a> {
    /// `facings` as the scene has the points.
    pub fn of(scene: &'a Scene, facings: Facings, inverted: BTreeSet<Uuid>) -> Self {
        let meshes = scene.meshes.iter().map(|m| (m.entity, around(m.vertices.iter().map(|v| v.position))));
        let clouds = scene.points.iter().map(|(id, all)| (*id, around(all.iter().map(|p| p.position))));
        Self { scene, facings, inverted, boxes: meshes.chain(clouds).collect() }
    }
    pub fn ids(&self) -> impl Iterator<Item = &Uuid> {
        self.boxes.keys()
    }

    /// Whether one lies on another, its target, with the wrong side out. A right scan of one side of a sheet lies on
    /// that side of the target too, however thin it is.
    pub fn is_inside_out(&self, id: &Uuid, target: &Uuid) -> bool {
        let part = |facing: f64| self.lies(id, &[target], facing).map_or(0., |(part, _)| part);
        let turned = part(-1.);
        turned >= 0.5 && part(1.) < 0.2 * turned
    }

    /// The part of one, from 0 to 1, that lies on any of the others, and the other with the most of it.
    pub fn on<'b>(&self, id: &Uuid, others: &[&'b Uuid]) -> Option<(f64, &'b Uuid)> {
        self.lies(id, others, 1.)
    }

    /// The same with the same side out for a `facing` of 1, and with the other one for -1.
    fn lies<'b>(&self, id: &Uuid, others: &[&'b Uuid], facing: f64) -> Option<(f64, &'b Uuid)> {
        let own = self.boxes.get(id)?;
        let reach = |other: &Uuid| {
            let of = self.boxes.get(other)?;
            let (small, large) = (size(own).min(size(of)), size(own).max(size(of)));
            let near = NEAR * (small * large).sqrt().min(2. * small);
            (near.is_finite() && near > 0. && meet(&grown(*own, near), of)).then_some(near)
        };
        let others: Vec<(&'b Uuid, f64)> = others.iter().filter_map(|o| Some((*o, reach(o)?))).collect();
        if others.is_empty() {
            return None;
        }
        let (places, _) = self.places(id, own, FEW);
        let mut covered = vec![false; places.len()];
        let mut most = (0, others.first()?.0);
        for (other, near) in others {
            let on = self.lie_on(&places, other, &grown(*own, near), near, facing);
            most = most.max((on.iter().filter(|on| **on).count(), other));
            covered.iter_mut().zip(on).for_each(|(all, on)| *all |= on);
        }
        let count = covered.iter().filter(|on| **on).count();
        (count > 0).then_some((count as f64 / places.len() as f64, most.1))
    }

    /// Which places lie on a shape.
    fn lie_on(&self, places: &[Place], other: &Uuid, room: &Box3, near: f64, turn: f64) -> Vec<bool> {
        let (others, apart) = self.places(other, room, MANY);
        // Along the surface there is more room between two places that were taken of it than across.
        let along = near.max(2.5 * apart);
        let cell = |p: &Point| p.map(|x| (x / along).floor() as i64);
        let mut cells: HashMap<[i64; 3], Vec<&Place>> = HashMap::new();
        others.iter().for_each(|place| cells.entry(cell(&place.0)).or_default().push(place));
        let on = |(p, side): &Place| {
            let [x, y, z] = cell(p);
            let is_near = |(q, facing): &&Place| {
                let d = sub(*p, *q);
                let same_side = side.zip(*facing).is_none_or(|(a, b)| turn * dot(a, b) > 0.);
                same_side && dot(d, d) <= along * along && facing.is_none_or(|n| dot(d, n).abs() <= near)
            };
            (0..27_i64).any(|n| {
                let next = [x + n % 3 - 1, y + n / 3 % 3 - 1, z + n / 9 - 1];
                cells.get(&next).is_some_and(|all| all.iter().any(is_near))
            })
        };
        places.iter().map(on).collect()
    }

    /// Up to `most` places, spread evenly over what a shape has in a room, and how far apart they are.
    fn places(&self, id: &Uuid, room: &Box3, most: usize) -> (Vec<Place>, f64) {
        let (mut places, apart) = self.places_as_drawn(id, room, most);
        if self.inverted.contains(id) {
            places.iter_mut().for_each(|(_, side)| *side = side.map(|n| n.map(|x| -x)));
        }
        (places, apart)
    }
    fn places_as_drawn(&self, id: &Uuid, room: &Box3, most: usize) -> (Vec<Place>, f64) {
        if let Some(mesh) = self.scene.meshes.iter().find(|m| m.entity == *id) {
            let step = mesh.triangles.len() / LOOKED_AT + 1;
            let mut whole = 0.;
            let mut upto = Vec::new();
            for [a, b, c] in mesh.triangles.iter().step_by(step).filter_map(|t| mesh.triangle(t)) {
                let corners = [a.position, b.position, c.position];
                if !meet(&around(corners.into_iter()), room) {
                    continue;
                }
                let side = unit(cross(sub(corners[1], corners[0]), sub(corners[2], corners[0])));
                let inside = cut(corners, room);
                let Some((first, rest)) = inside.split_first() else { continue };
                for two in rest.windows(2) {
                    let [b, c] = two else { continue };
                    let across = cross(sub(*b, *first), sub(*c, *first));
                    let area = dot(across, across).sqrt() / 2.;
                    if area > 0. {
                        whole += area;
                        upto.push((whole, [*first, *b, *c], side));
                    }
                }
            }
            if whole <= 0. {
                return (Vec::new(), 0.);
            }
            let mut at = upto.iter().peekable();
            let places = (0..most).filter_map(|n| {
                let area = (n as f64 + 0.5) / most as f64 * whole;
                while at.next_if(|(upto, ..)| *upto < area).is_some() {}
                let (_, [a, b, c], side) = at.peek()?;
                // The same places every time, and no two rows of them alike.
                let (mut u, mut v) = ((n as f64 * 0.754_877_666).fract(), (n as f64 * 0.569_840_291).fract());
                if u + v > 1. {
                    (u, v) = (1. - u, 1. - v);
                }
                Some((std::array::from_fn(|k| a[k] + u * (b[k] - a[k]) + v * (c[k] - a[k])), Some(*side)))
            });
            return (places.collect(), (whole / most as f64).sqrt());
        }
        let Some((_, cloud)) = self.scene.points.iter().find(|(of, _)| of == id) else { return (Vec::new(), 0.) };
        let facings = self.facings.get(id).filter(|all| all.len() == cloud.len());
        let facing = |n: usize| facings.and_then(|all| all.get(n)).copied().filter(|f| dot(*f, *f) > 0.);
        let all = cloud.iter().enumerate().map(|(n, p)| (p.position, facing(n)));
        let all: Vec<Place> = all.filter(|(p, _)| holds(room, p)).collect();
        // As far as they would be apart on a flat surface of that size.
        let room = size(&around(all.iter().map(|(p, _)| *p)));
        let places: Vec<Place> = all.iter().step_by(all.len() / most + 1).copied().collect();
        let apart = if places.is_empty() { 0. } else { room / (2. * places.len() as f64).sqrt() };
        (places, apart)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fid_view::draw::{Mesh, MeshDisplayMode, Paint, Triangle, Vertex};

    /// The upper or the lower side of a sheet of 1 by 1, at a height.
    fn sheet(n: u128, z: f64, up: bool, from: f64, to: f64) -> Mesh {
        let corners = [[from, 0., z], [to, 0., z], [to, 1., z], [from, 1., z]];
        let triangle = |mut corners: [u32; 3]| {
            if !up {
                corners.reverse();
            }
            Triangle { id: [0; 2], corners, colour: [0.; 3], paint: Paint::Lit }
        };
        Mesh {
            entity: Uuid::from_u128(n),
            vertices: corners.map(|p| Vertex::at(p, [0., 0., 1.])).into(),
            triangles: vec![triangle([0, 1, 2]), triangle([0, 2, 3])],
            mode: MeshDisplayMode::Shaded,
            cap_id: None,
            exaggeration: 1,
        }
    }

    fn flat(n: u128, z: f64, [x0, x1]: [f64; 2]) -> Mesh {
        sheet(n, z, true, x0, x1)
    }

    #[test]
    fn two_sides_of_a_sheet_do_not_lie_on_each_other() {
        let meshes = vec![
            flat(1, 0., [0., 1.]),
            flat(2, 0.01, [0., 1.]),
            sheet(3, 0.01, false, 0., 1.),
            flat(4, 0., [0.4, 0.6]),
            flat(5, 0., [0.75, 1.75]),
            flat(6, 0.05, [0., 1.]),
            // As large as a table, of two triangles.
            flat(7, 0.05, [-30., 30.]),
            flat(8, 0., [-30., 30.]),
            flat(9, 0., [0.6, 1.]),
        ];
        let scene = Scene { meshes, ..Default::default() };
        let shapes = Shapes::of(&scene, Facings::new(), BTreeSet::new());
        let of = |id: u128, others: &[u128]| {
            let others: Vec<Uuid> = others.iter().map(|n| Uuid::from_u128(*n)).collect();
            let on = shapes.on(&Uuid::from_u128(id), &others.iter().collect::<Vec<_>>());
            on.map_or(0., |(part, _)| (part * 20.).round() / 20.)
        };
        assert_eq!([2, 3, 4, 5, 6, 7, 8].map(|n| of(1, &[n])), [1., 0., 0.25, 0.25, 0., 0., 1.]);
        assert_eq!([2, 3, 4, 5, 6, 7].map(|n| of(n, &[1])), [1., 0., 1., 0.25, 0., 0.]);
        // Together they cover more of it than each alone.
        assert_eq!(of(1, &[4, 9, 3]), 0.6);
        // The lower side is no upper side that faces the wrong way where its target has both.
        let id = Uuid::from_u128;
        assert!(shapes.is_inside_out(&id(3), &id(1)) && !shapes.is_inside_out(&id(2), &id(1)));
        assert!(!shapes.is_inside_out(&id(6), &id(1)), "it does not lie on it");
        let turned = Shapes::of(&scene, Facings::new(), BTreeSet::from([id(3)]));
        assert_eq!(turned.on(&id(3), &[&id(1)]).map(|(part, _)| part), Some(1.));
    }

    #[test]
    fn two_sides_of_a_thin_cloud_are_told_apart_by_their_normals() {
        let side = |n: u128, z: f64| {
            let point = |i: u32| {
                let position = [f64::from(i % 30) / 30., f64::from(i / 30) / 30., z];
                fid_view::draw::Sprite { id: [0, i], position, colour: [0.; 3], size_px: 5 }
            };
            (Uuid::from_u128(n), (0..900).map(point).collect::<Vec<_>>())
        };
        let scene = Scene { points: vec![side(1, 0.), side(2, 0.01), side(3, 0.01)], ..Default::default() };
        let facing = [(1, 1.), (2, -1.), (3, 1.)].map(|(n, z)| (Uuid::from_u128(n), vec![[0., 0., z]; 900]));
        let shapes = Shapes::of(&scene, facing.into(), BTreeSet::new());
        let of = |other: u128| shapes.on(&Uuid::from_u128(1), &[&Uuid::from_u128(other)]).map(|(part, _)| part);
        assert_eq!([of(2), of(3)], [None, Some(1.)]);
    }
}
