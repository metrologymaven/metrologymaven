//! Project-authored parts, each built three ways: closed form (volume, area, support function,
//! signed distance), our B-rep (`fid_geo_cad::Body`, topology written out here), and springrep's
//! own primitives, booleans, blends and sweeps. Sizes are in millimetres; our bodies in metres.

use std::f64::consts::{PI, TAU};

use springrep::{
    blend, boolean,
    math::{Frame as SFrame, Vec2, Vec3},
    primitive,
    profile::{NamedSegment, Profile, ProfileLoop, Segment},
    sweep,
    topo::Brep,
};

#[path = "../../../crates/fid-geo-cad/tests/common/notch.rs"]
pub mod notch;
#[path = "../../../crates/fid-geo-cad/tests/common/solids.rs"]
mod solids;
#[path = "../../../crates/fid-geo-cad/tests/common/torus.rs"]
pub mod torus;

pub use solids::*;

impl Place {
    pub fn frame(&self) -> Res<SFrame> {
        SFrame::new(v3(self.t), v3(self.dir([0.0, 0.0, 1.0])), v3(self.dir([1.0, 0.0, 0.0]))).map_err(err)
    }
}

pub fn v3(a: P3) -> Vec3 {
    Vec3::from_array(a)
}

#[derive(Debug, Clone, Copy)]
pub struct Part {
    pub name: &'static str,
    pub shape: Shape,
    pub at: Place,
}

/// What closed form says about a part (mm).
#[derive(Debug, Clone, Copy)]
pub struct Exact {
    pub volume: f64,
    pub area: f64,
    /// Faces, edges, vertices, poles and other degenerate edges not counted.
    pub counts: [usize; 3],
}

pub fn catalogue() -> Vec<Part> {
    let shapes = [
        ("box", Shape::Box(40.0, 25.0, 10.0)),
        ("cylinder", Shape::Cylinder(12.5, 30.0)),
        ("cone frustum", Shape::Cone(15.0, 6.0, 20.0)),
        ("cone with apex", Shape::Cone(9.0, 0.0, 14.0)),
        ("sphere", Shape::Sphere(17.0)),
        ("torus", Shape::Torus(30.0, 7.0)),
        ("drilled plate", Shape::Plate(60.0, 40.0, 8.0, 22.0, 17.0, 6.0)),
        ("filleted block", Shape::Fillet4(50.0, 30.0, 12.0, 4.0, false)),
        ("filleted block (rational B-spline rounds)", Shape::Fillet4(50.0, 30.0, 12.0, 4.0, true)),
        ("block rounded on all edges", Shape::Round(20.0, 14.0, 9.0, 3.0)),
        ("domed post (trimmed B-spline)", Shape::Dome(11.0, 18.0, 0.03, 16.0)),
    ];
    let mut out = Vec::new();
    for (name, shape) in shapes {
        for at in [IDENTITY, SKEW] {
            out.push(Part { name, shape, at });
        }
    }
    out
}

impl Part {
    pub fn label(&self) -> String {
        format!("{}{}", self.name, if self.at.den == 1.0 { "" } else { ", skewed" })
    }

    /// Whether the apex of a pointed cone is the nearest point to `l`.
    pub fn beyond_apex(&self, l: P3) -> bool {
        match self.shape {
            Shape::Cone(r, 0.0, h) => l[0].hypot(l[1]) * r <= (l[2] - h) * h,
            _ => false,
        }
    }

    pub fn exact(&self) -> Exact {
        let ex = |volume, area, counts| Exact { volume, area, counts };
        match self.shape {
            Shape::Box(a, b, c) => ex(a * b * c, 2.0 * (a * b + b * c + c * a), [6, 12, 8]),
            Shape::Cylinder(r, h) => ex(PI * r * r * h, TAU * r * (r + h), [3, 3, 2]),
            Shape::Cone(r, q, h) => {
                let v = PI * h * (r * r + r * q + q * q) / 3.0;
                let a = PI * (r + q) * (h * h + (r - q) * (r - q)).sqrt() + PI * (r * r + q * q);
                ex(v, a, if q == 0.0 { [2, 2, 2] } else { [3, 3, 2] })
            }
            Shape::HalfCone(r, h) => {
                let a = PI * r * r / 2.0 + r * h + PI * r * r.hypot(h) / 2.0;
                ex(PI * r * r * h / 6.0, a, [3, 4, 3])
            }
            Shape::Sphere(r) | Shape::Ball(r, ..) | Shape::Whole(r) | Shape::Slit(r, ..) => {
                ex(4.0 * PI * r * r * r / 3.0, 4.0 * PI * r * r, [1, 1, 2])
            }
            Shape::Cut(r, h, ..) => {
                let (c, v) = (r - h, 4.0 * PI * r * r * r / 3.0);
                ex(v - PI * c * c * (3.0 * r - c) / 3.0, TAU * r * (r + h) + PI * (r * r - h * h), [2, 1, 1])
            }
            Shape::Torus(m, r) => ex(2.0 * PI * PI * m * r * r, 4.0 * PI * PI * m * r, [1, 2, 1]),
            Shape::Plate(a, b, c, _, _, r) => {
                ex((a * b - PI * r * r) * c, 2.0 * (a * b - PI * r * r) + 2.0 * (a + b) * c + TAU * r * c, [7, 15, 10])
            }
            Shape::Fillet4(a, b, c, r, _) => {
                let s = a * b - (4.0 - PI) * r * r;
                ex(s * c, 2.0 * s + (2.0 * (a + b) - (8.0 - TAU) * r) * c, [10, 24, 16])
            }
            Shape::Round(x, y, z, r) => {
                // Steiner's formula for the core box [2(x-r)] x [2(y-r)] x [2(z-r)].
                let (a, b, c) = (2.0 * (x - r), 2.0 * (y - r), 2.0 * (z - r));
                let (f, e) = (a * b + b * c + c * a, a + b + c);
                ex(
                    a * b * c + 2.0 * f * r + PI * e * r * r + 4.0 * PI * r * r * r / 3.0,
                    2.0 * f + TAU * e * r + 4.0 * PI * r * r,
                    [26, 48, 24],
                )
            }
            Shape::SlitCone(r, h, ..) => ex(PI * r * r * h / 3.0, PI * r * r.hypot(h) + PI * r * r, [2, 3, 3]),
            Shape::SlitPin(r, h, _, _, one) => {
                let counts = if one { [3, 4, 3] } else { [3, 5, 4] };
                ex(PI * r * r * h + TAU * r * r * r / 3.0, PI * r * r + TAU * r * h + TAU * r * r, counts)
            }
            Shape::Pin(r, h, ..) => {
                ex(PI * r * r * h + TAU * r * r * r / 3.0, PI * r * r + TAU * r * h + TAU * r * r, [3, 4, 3])
            }
            Shape::Dome(r, h, k, _) => {
                let cap = PI / (6.0 * k * k) * ((1.0 + 4.0 * k * k * r * r).powf(1.5) - 1.0);
                ex(PI * r * r * h - PI * k * r.powi(4) / 2.0, PI * r * r + TAU * r * (h - k * r * r) + cap, [3, 3, 2])
            }
        }
    }

    /// The exact axis-aligned box in the placed frame.
    pub fn bbox(&self) -> [P3; 2] {
        let mut out = [[0.0; 3]; 2];
        for i in 0..3 {
            let d = self.at.rows[i].map(|x| x / self.at.den);
            out[1][i] = self.at.t[i] + self.shape.support(d);
            out[0][i] = self.at.t[i] - self.shape.support(d.map(|x| -x));
        }
        out
    }

    /// A box in the part's own frame that holds it.
    pub fn local_box(&self) -> [P3; 2] {
        self.shape.local_box()
    }

    /// Signed distance from the boundary at a point of the part's own frame, negative inside.
    pub fn sdf(&self, p: P3) -> f64 {
        self.shape.sdf(p)
    }

    /// Our B-rep of the part, metres.
    pub fn body(&self) -> Res<Ours> {
        self.shape.body(self.at)
    }

    /// Springrep's own construction of the part.
    pub fn springrep(&self) -> Res<Brep> {
        let f = self.at.frame()?;
        let b = match self.shape {
            Shape::Box(a, b, c) => primitive::block(&f, Vec3::new(a, b, c), "p"),
            Shape::Cylinder(r, h) => primitive::cylinder(&f, r, h, "p"),
            Shape::Cone(r, t, h) => primitive::cone(&f, r, t, h, "p"),
            Shape::SlitCone(r, h, ..) => primitive::cone(&f, r, 0.0, h, "p"),
            Shape::Sphere(r) | Shape::Ball(r, ..) | Shape::Whole(r) | Shape::Slit(r, ..) => {
                primitive::sphere(&f, r, "p")
            }
            Shape::HalfCone(r, h) => {
                let cone = primitive::cone(&f, r, 0.0, h, "p").map_err(err)?;
                let g = f.translated(f.dir_to_world(Vec3::new(-2.0 * r, -2.0 * r, -h)));
                let cut = primitive::block(&g, Vec3::new(4.0 * r, 2.0 * r, 3.0 * h), "h").map_err(err)?;
                boolean::difference(&cone, &cut)
            }
            Shape::Cut(r, h, ..) => {
                let ball = primitive::sphere(&f, r, "p").map_err(err)?;
                let g = f.translated(f.dir_to_world(Vec3::new(-2.0 * r, -2.0 * r, h)));
                let cut = primitive::block(&g, Vec3::new(4.0 * r, 4.0 * r, 2.0 * r), "h").map_err(err)?;
                boolean::difference(&ball, &cut)
            }
            Shape::Torus(m, r) => primitive::torus(&f, m, r, "p"),
            Shape::Plate(a, b, c, cx, cy, r) => {
                let plate = primitive::block(&f, Vec3::new(a, b, c), "p").map_err(err)?;
                let g = f.translated(f.dir_to_world(Vec3::new(cx, cy, -1.0)));
                let drill = primitive::cylinder(&g, r, c + 2.0, "h").map_err(err)?;
                boolean::difference(&plate, &drill)
            }
            Shape::Fillet4(a, b, c, r, _) => {
                let block = primitive::block(&f, Vec3::new(a, b, c), "p").map_err(err)?;
                let up: Vec<_> = block
                    .edge_ids()
                    .filter(|&e| {
                        let e = block.edge(e);
                        let d = block.vertex(e.end).point - block.vertex(e.start).point;
                        d.cross(f.z).norm() < 1e-6
                    })
                    .collect();
                blend::fillet_edges(&block, &up, r, "r")
            }
            Shape::Round(x, y, z, r) => {
                let g = f.translated(f.dir_to_world(Vec3::new(-x, -y, -z)));
                let block = primitive::block(&g, Vec3::new(2.0 * x, 2.0 * y, 2.0 * z), "p").map_err(err)?;
                let all: Vec<_> = block.edge_ids().collect();
                blend::fillet_edges(&block, &all, r, "r")
            }
            Shape::Pin(r, h, ..) | Shape::SlitPin(r, h, ..) => {
                let c = f.translated(f.dir_to_world(Vec3::new(0.0, 0.0, h)));
                let post = primitive::cylinder(&f, r, h, "p").map_err(err)?;
                boolean::union(&post, &primitive::sphere(&c, r, "b").map_err(err)?)
            }
            Shape::Dome(r, h, k, _) => {
                let named = |segment, n: &str| NamedSegment::new(segment, n);
                let line = |a, b| Segment::Line { a, b };
                let top = h - k * r * r;
                let pts = [Vec2::ZERO, Vec2::new(r, 0.0), Vec2::new(r, top), Vec2::new(0.0, h)];
                // The parabola as a quadratic Bezier: its end tangents meet at (r / 2, h).
                let arc = Segment::Bezier { ctrl: vec![pts[2], Vec2::new(r / 2.0, h), pts[3]], weights: vec![1.0; 3] };
                let profile = Profile {
                    loops: vec![ProfileLoop {
                        segments: vec![
                            named(line(pts[0], pts[1]), "bottom"),
                            named(line(pts[1], pts[2]), "side"),
                            named(arc, "dome"),
                            named(line(pts[3], pts[0]), "axis"),
                        ],
                    }],
                };
                let plane = SFrame::new(f.origin, -f.y, f.x).map_err(err)?;
                sweep::revolve(&profile, &plane, f.origin, f.z, TAU, "p")
            }
        };
        b.map_err(err)
    }
}
