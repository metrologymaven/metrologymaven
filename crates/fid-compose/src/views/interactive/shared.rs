//! Whether two shapes of a picture lie in each other: one of them has most of its surface on the other one, with
//! the same side out. Two opposite sides of one part, or a fixture round it, take the same room and do not.
use super::Uuid;
use fid_view::draw::{cross, dot, sub, Point, Scene};
use std::collections::{BTreeMap, HashMap};

type Box3 = [Point; 2];
/// A place of a surface and the side it faces, where that is known.
type Place = (Point, Option<Point>);

/// The places taken of the one that lies on the other, and of that other.
const FEW: usize = 1500;
const MANY: usize = 8000;
/// The triangles that are looked at of one shape: a scan of millions says no more than these.
const LOOKED_AT: usize = 60_000;
/// How far apart two scans of one surface may lie, as a part of the size of the smaller one.
const NEAR: f64 = 0.03;

fn grown([lo, hi]: Box3, by: f64) -> Box3 {
    [lo.map(|x| x - by), hi.map(|x| x + by)]
}
fn meet(a: &Box3, b: &Box3) -> bool {
    (0..3).all(|k| a[0][k] <= b[1][k] && b[0][k] <= a[1][k])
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

/// The shapes of a scene by their elements.
pub(super) struct Shapes<'a> {
    scene: &'a Scene,
    boxes: BTreeMap<Uuid, Box3>,
}

impl<'a> Shapes<'a> {
    pub fn of(scene: &'a Scene) -> Self {
        let meshes = scene.meshes.iter().map(|m| (m.entity, around(m.vertices.iter().map(|v| v.position))));
        let clouds = scene.points.iter().map(|(id, all)| (*id, around(all.iter().map(|p| p.position))));
        Self { scene, boxes: meshes.chain(clouds).collect() }
    }
    pub fn ids(&self) -> impl Iterator<Item = &Uuid> {
        self.boxes.keys()
    }

    /// Whether most of the one lies on the other, whichever of the two is the smaller.
    pub fn is_one_in_the_other(&self, a: &Uuid, b: &Uuid) -> bool {
        let (Some(of_a), Some(of_b)) = (self.boxes.get(a), self.boxes.get(b)) else { return false };
        let near = NEAR * size(of_a).min(size(of_b));
        near.is_finite() && meet(&grown(*of_a, near), of_b) && (self.lies_on(a, b, near) || self.lies_on(b, a, near))
    }

    fn lies_on(&self, a: &Uuid, b: &Uuid, near: f64) -> bool {
        let Some(room) = self.boxes.get(a).map(|room| grown(*room, near)) else { return false };
        let (own, _) = self.places(a, &room, FEW);
        let (other, apart) = self.places(b, &room, MANY);
        // Between two places of a coarse shape there is more room than that.
        let near = near.max(2. * apart);
        if own.is_empty() || other.is_empty() || near <= 0. {
            return false;
        }
        let cell = |p: &Point| p.map(|x| (x / near).floor() as i64);
        let mut cells: HashMap<[i64; 3], Vec<&Place>> = HashMap::new();
        other.iter().for_each(|place| cells.entry(cell(&place.0)).or_default().push(place));
        let on = |(p, side): &&Place| {
            let [x, y, z] = cell(p);
            let is_near = |(q, facing): &&Place| {
                let d = sub(*p, *q);
                dot(d, d) <= near * near && side.zip(*facing).is_none_or(|(a, b)| dot(a, b) > 0.)
            };
            (0..27_i64).any(|n| {
                let next = [x + n % 3 - 1, y + n / 3 % 3 - 1, z + n / 9 - 1];
                cells.get(&next).is_some_and(|all| all.iter().any(&is_near))
            })
        };
        2 * own.iter().filter(on).count() > own.len()
    }

    /// Up to `most` places, spread evenly over what a shape has in a room, and how far apart they are.
    fn places(&self, id: &Uuid, room: &Box3, most: usize) -> (Vec<Place>, f64) {
        if let Some(mesh) = self.scene.meshes.iter().find(|m| m.entity == *id) {
            let step = mesh.triangles.len() / LOOKED_AT + 1;
            let mut whole = 0.;
            let mut upto = Vec::new();
            for [a, b, c] in mesh.triangles.iter().step_by(step).filter_map(|t| mesh.triangle(t)) {
                let corners = [a.position, b.position, c.position];
                let side = cross(sub(corners[1], corners[0]), sub(corners[2], corners[0]));
                let area = dot(side, side).sqrt() / 2.;
                if area > 0. && meet(&around(corners.into_iter()), room) {
                    whole += area;
                    upto.push((whole, corners, side));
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
        let within = |p: &Point| (0..3).all(|k| (room[0][k]..=room[1][k]).contains(&p[k]));
        let all: Vec<Point> = cloud.iter().map(|p| p.position).filter(within).collect();
        let places: Vec<Place> = all.iter().step_by(all.len() / most + 1).map(|p| (*p, None)).collect();
        // As far as they would be apart on a flat surface of that size.
        let apart = size(&around(all.into_iter())) / (places.len().max(1) as f64).sqrt();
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

    #[test]
    fn two_sides_of_a_sheet_do_not_lie_in_each_other() {
        let meshes = vec![
            sheet(1, 0., true, 0., 1.),
            sheet(2, 0.01, true, 0., 1.),
            sheet(3, 0.01, false, 0., 1.),
            // A part of the first, and one that shares a quarter of it.
            sheet(4, 0., true, 0.4, 0.6),
            sheet(5, 0., true, 0.75, 1.75),
            sheet(6, 0.2, true, 0., 1.),
        ];
        let scene = Scene { meshes, ..Default::default() };
        let shapes = Shapes::of(&scene);
        let of = |a, b| {
            let one = shapes.is_one_in_the_other(&Uuid::from_u128(a), &Uuid::from_u128(b));
            assert_eq!(one, shapes.is_one_in_the_other(&Uuid::from_u128(b), &Uuid::from_u128(a)));
            one
        };
        assert_eq!([2, 3, 4, 5, 6].map(|other| of(1, other)), [true, false, true, false, false]);
    }
}
