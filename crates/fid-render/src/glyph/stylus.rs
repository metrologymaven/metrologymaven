//! SI probe assemblies. The supplied pose is authoritative for the entire step.
mod outline;
use super::{bind, cross, empty, offset, sub, unit, Screen};
use crate::scene::idtab::{DerivedId, IdError, IdTable, Identity, ViewOp};
use fid_geo_frame::Rigid;
use fid_uuid::Uuid;
use fid_view_state::{
    draw::{Mesh, Point, Rgb, Scene, Triangle, Vertex},
    state::{TransparencyEntry, ViewState},
};
use std::f64::consts::{PI, TAU};

#[derive(Debug, Clone, Copy)]
pub enum Element {
    Ball { centre_m: Point, radius_m: f64 },
    Disc { centre_m: Point, axis: Point, radius_m: f64, thickness_m: f64 },
    Shank { start_m: Point, end_m: Point, radius_m: f64 },
    Extension { start_m: Point, end_m: Point, radius_m: f64 },
}
/// Each star arm is an independent shank and tip in the head frame.
#[derive(Debug)]
pub struct StylusSpec {
    pub elements: Vec<Element>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Physical,
    Approximate,
}
impl Status {
    pub fn tag(self) -> Option<&'static str> {
        (self == Self::Approximate).then_some("approximate")
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    InvalidStylus,
    Identity(IdError),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Display {
    Head,
    Ghost,
    SweptVolume,
}
#[derive(Debug, Clone, Copy)]
pub struct Glyph {
    pub source: Uuid,
    pub display: Display,
    pub pose: Rigid,
}

const SIDES: u32 = 64;
const TIP: Rgb = [0.76, 0.34, 0.62];
const METAL: Rgb = [0.49, 0.59, 0.72];
const GHOST: Rgb = [0.62, 0.54, 0.93];

fn check(x: f64) -> Result<(), Error> {
    if x.is_finite() && x > 0. {
        Ok(())
    } else {
        Err(Error::InvalidStylus)
    }
}
fn finite(p: Point) -> Result<Point, Error> {
    if p.iter().all(|x| x.is_finite()) {
        Ok(p)
    } else {
        Err(Error::InvalidStylus)
    }
}
fn direction(v: Point) -> Result<Point, Error> {
    check(super::dot(v, v))?;
    Ok(unit(v))
}

struct Builder {
    mesh: Mesh,
    pose: Rigid,
    ghost: bool,
    index: u32,
}
impl Builder {
    fn vertex(&mut self, p: Point, n: Point) -> Result<(), Error> {
        let t = fid_geo_frame::Transform::Rigid(self.pose);
        let v = Vertex::at(
            t.apply_point(&finite(p)?).map_err(|_| Error::InvalidStylus)?,
            t.apply_dir(&n).map_err(|_| Error::InvalidStylus)?,
        );
        self.mesh.vertices.push(v);
        Ok(())
    }
    fn face(&mut self, corners: [u32; 3], colour: Rgb) {
        self.mesh.triangles.push(Triangle {
            id: [0, self.index],
            corners,
            colour: if self.ghost { GHOST } else { colour },
            paint: Default::default(),
        });
    }
    fn join(&mut self, start: u32, colour: Rgb, skip_low: bool, skip_high: bool) {
        for i in 0..SIDES {
            let a = start + i;
            let b = start + (i + 1) % SIDES;
            if !skip_low {
                self.face([a, b, a + SIDES], colour);
            }
            if !skip_high {
                self.face([b, b + SIDES, a + SIDES], colour);
            }
        }
    }
    /// The largest half diagonal spans at most sqrt(2) * pi/64 radians.
    /// The resulting sagitta is under 0.25% of the radius.
    fn ball(&mut self, p: Point, r: f64) -> Result<(), Error> {
        check(r)?;
        let rows = SIDES / 2;
        for j in 0..=rows {
            let (z, radial) = (PI * (f64::from(j) / f64::from(rows) - 0.5)).sin_cos();
            let start = self.mesh.vertices.len() as u32;
            for i in 0..SIDES {
                let (s, c) = (TAU * f64::from(i) / f64::from(SIDES)).sin_cos();
                let normal = [radial * c, radial * s, z];
                self.vertex(offset(p, normal, r), normal)?;
            }
            if j > 0 {
                self.join(start - SIDES, TIP, j == 1, j == rows);
            }
        }
        Ok(())
    }
    fn cylinder(&mut self, a: Point, b: Point, r: f64, colour: Rgb) -> Result<(), Error> {
        check(r)?;
        let z = direction(sub(b, a))?;
        let x = unit(cross(z, if z[0].abs() < 0.9 { [1., 0., 0.] } else { [0., 1., 0.] }));
        let y = cross(z, x);
        let start = self.mesh.vertices.len() as u32;
        for p in [a, b] {
            for i in 0..SIDES {
                let (s, c) = (TAU * f64::from(i) / f64::from(SIDES)).sin_cos();
                let n = offset(x.map(|v| v * c), y, s);
                self.vertex(offset(p, n, r), n)?;
            }
        }
        self.join(start, colour, false, false);
        for (j, p) in [a, b].into_iter().enumerate() {
            let first = start + j as u32 * SIDES;
            let mid = self.mesh.vertices.len() as u32;
            self.vertex(p, if j == 0 { z.map(|v| -v) } else { z })?;
            for i in 0..SIDES {
                let (lo, hi) = (first + i, first + (i + 1) % SIDES);
                self.face(if j == 0 { [mid, hi, lo] } else { [mid, lo, hi] }, colour);
            }
        }
        Ok(())
    }
    fn add(&mut self, element: Element) -> Result<(), Error> {
        match element {
            Element::Ball { centre_m, radius_m } => self.ball(centre_m, radius_m),
            Element::Disc { centre_m, axis, radius_m, thickness_m } => {
                check(thickness_m)?;
                let d = direction(axis)?;
                self.cylinder(
                    offset(centre_m, d, -thickness_m / 2.),
                    offset(centre_m, d, thickness_m / 2.),
                    radius_m,
                    TIP,
                )
            }
            Element::Shank { start_m, end_m, radius_m } | Element::Extension { start_m, end_m, radius_m } => {
                self.cylinder(start_m, end_m, radius_m, METAL)
            }
        }
    }
}
impl Glyph {
    /// Build a complete assembly before touching the scene, ID table or presentation state.
    pub fn draw(
        &self,
        spec: &StylusSpec,
        view: &mut ViewState,
        ids: &mut IdTable,
        scene: &mut Scene,
    ) -> Result<Status, Error> {
        if spec.elements.is_empty() {
            return Err(Error::InvalidStylus);
        }
        let ghost = self.display != Display::Head;
        let mut b = Builder { mesh: empty(self.source), pose: self.pose, ghost, index: 0 };
        let screen = Screen::new(view);
        let mut contours = Vec::new();
        for (i, &e) in spec.elements.iter().enumerate() {
            let start = b.mesh.vertices.len();
            b.index = i as u32;
            b.add(e)?;
            if ghost {
                contours.push(outline::hull(&screen, &b.mesh.vertices[start..]));
            }
        }
        let identity = if ghost {
            Identity::Derived(DerivedId { source: self.source, op: ViewOp::Ghost })
        } else {
            Identity::Entity(self.source)
        };
        let id = bind(ids, identity).map_err(Error::Identity)?;
        for triangle in &mut b.mesh.triangles {
            triangle.id[0] = id;
        }
        let status = if ghost {
            outline::draw(&mut b.mesh, &screen, id, contours);
            view.transparency.retain(|entry| entry.entity != self.source);
            view.transparency.push(TransparencyEntry { entity: self.source, alpha: 0.42 });
            Status::Approximate
        } else {
            Status::Physical
        };
        scene.meshes.push(b.mesh);
        Ok(status)
    }
}
