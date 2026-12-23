//! Writes faces into the instance graph that the STEP parser gives, so that one builder
//! (`IO.CAD.STEP.BREP`) makes the bodies of both formats. In memory only; lengths in metres.

use std::collections::BTreeMap;
use std::sync::Arc;

use fid_io_reg::UnitSource;
use fid_io_step::header::{FileDescription, FileName};
use fid_io_step::{
    AngleUnit, Ident, Instance, P21File, Param, ParseReport, StepHeaderInfo, StepLengthUnit, StepSchema, StepText,
    Uncertainty, UnitContext,
};

use super::face::{Face, Faces};
use super::geom::{cross, dist, sub, Piece, Shape, P3};
use super::surf::{Axes, Srf};

/// The graph with what it says about its numbers.
pub(super) struct Graph<'a> {
    faces: &'a Faces,
    data: BTreeMap<u64, Instance>,
    next: u64,
    context: u64,
    /// The directory entry behind a number that is not one itself.
    pub origin: BTreeMap<u64, u32>,
    edges: BTreeMap<usize, u64>,
    vertices: BTreeMap<usize, u64>,
}

fn list(v: impl IntoIterator<Item = u64>) -> Param {
    Param::List(v.into_iter().map(Param::Ref).collect())
}

fn flag(b: bool) -> Param {
    name(if b { "T" } else { "F" })
}

fn name(s: &str) -> Param {
    Ident::new(s).map_or(Param::Unset, Param::Enum)
}

fn real(v: f64) -> Param {
    Param::Real(v, None)
}

fn reals(v: &[f64]) -> Param {
    Param::List(v.iter().map(|&x| real(x)).collect())
}

/// Distinct knots with their numbers.
fn knots(all: &[f64]) -> (Param, Param) {
    let mut k: Vec<f64> = Vec::new();
    let mut m: Vec<i64> = Vec::new();
    for &x in all {
        match (k.last(), m.last_mut()) {
            (Some(&l), Some(n)) if l == x => *n += 1,
            _ => {
                k.push(x);
                m.push(1);
            }
        }
    }
    (Param::List(m.into_iter().map(Param::Int).collect()), reals(&k))
}

impl<'a> Graph<'a> {
    /// An empty graph whose own numbers start above `last`, the last directory entry.
    pub fn new(faces: &'a Faces, last: u32) -> Graph<'a> {
        let mut g = Graph {
            faces,
            data: BTreeMap::new(),
            next: u64::from(last) + 1,
            context: 0,
            origin: BTreeMap::new(),
            edges: BTreeMap::new(),
            vertices: BTreeMap::new(),
        };
        g.context = g.add(0, "GEOMETRIC_REPRESENTATION_CONTEXT", vec![text(), text(), Param::Int(3)]);
        g
    }

    fn put(&mut self, number: Option<u64>, de: u32, parts: Vec<(&str, Vec<Param>)>) -> u64 {
        let n = match number {
            Some(n) if !self.data.contains_key(&n) => n,
            _ => {
                self.next += 1;
                self.next - 1
            }
        };
        self.origin.insert(n, de);
        let parts = parts.into_iter().filter_map(|(k, p)| Some((Ident::new(k)?, p))).collect();
        self.data.insert(n, Instance { number: n, parts, offset: 0 });
        n
    }

    fn add(&mut self, de: u32, kind: &str, p: Vec<Param>) -> u64 {
        self.put(None, de, vec![(kind, p)])
    }

    fn point(&mut self, p: P3) -> u64 {
        self.add(0, "CARTESIAN_POINT", vec![text(), reals(&p)])
    }

    fn direction(&mut self, p: P3) -> u64 {
        self.add(0, "DIRECTION", vec![text(), reals(&p)])
    }

    fn vector(&mut self, d: P3, l: f64) -> u64 {
        let d = self.direction(d);
        self.add(0, "VECTOR", vec![text(), Param::Ref(d), real(l)])
    }

    fn placement(&mut self, a: &Axes) -> u64 {
        let (o, z, x) = (self.point(a.o), self.direction(a.z), self.direction(a.x));
        self.add(0, "AXIS2_PLACEMENT_3D", vec![text(), Param::Ref(o), Param::Ref(z), Param::Ref(x)])
    }

    fn curve(&mut self, p: &Piece) -> u64 {
        match &p.shape {
            Shape::Line(a, b) => {
                let d = sub(*b, *a);
                let l = dist(*a, *b);
                let (o, v) = (self.point(*a), self.vector(d, l));
                self.add(p.from, "LINE", vec![text(), Param::Ref(o), Param::Ref(v)])
            }
            Shape::Conic { c, x, y, a, b } => {
                let at = self.placement(&Axes { o: *c, z: cross(*x, *y), x: *x });
                if a == b {
                    self.add(p.from, "CIRCLE", vec![text(), Param::Ref(at), real(*a)])
                } else {
                    self.add(p.from, "ELLIPSE", vec![text(), Param::Ref(at), real(*a), real(*b)])
                }
            }
            Shape::Nurbs(n) => {
                let ctrl: Vec<u64> = n.ctrl().iter().map(|&q| self.point(q)).collect();
                let (m, k) = knots(n.knots().as_slice());
                let degree = Param::Int(n.degree() as i64);
                let rest = [name("UNSPECIFIED"), flag(false), flag(false)];
                match n.weights() {
                    None => {
                        let mut v = vec![text(), degree, list(ctrl)];
                        v.extend(rest);
                        v.extend([m, k, name("UNSPECIFIED")]);
                        self.add(p.from, "B_SPLINE_CURVE_WITH_KNOTS", v)
                    }
                    Some(w) => {
                        let mut v = vec![degree, list(ctrl)];
                        v.extend(rest);
                        self.put(
                            None,
                            p.from,
                            vec![
                                ("B_SPLINE_CURVE", v),
                                ("B_SPLINE_CURVE_WITH_KNOTS", vec![m, k, name("UNSPECIFIED")]),
                                ("RATIONAL_B_SPLINE_CURVE", vec![reals(w)]),
                            ],
                        )
                    }
                }
            }
        }
    }

    fn surface(&mut self, s: &Srf, de: u32) -> u64 {
        let mut placed = |a: &Axes, kind: &str, sizes: &[f64]| {
            let at = self.placement(a);
            let mut v = vec![text(), Param::Ref(at)];
            v.extend(sizes.iter().map(|&x| real(x)));
            self.add(de, kind, v)
        };
        match s {
            Srf::Plane(a) => placed(a, "PLANE", &[]),
            Srf::Cylinder(a, r) => placed(a, "CYLINDRICAL_SURFACE", &[*r]),
            Srf::Cone(a, r, half) => placed(a, "CONICAL_SURFACE", &[*r, *half]),
            Srf::Sphere(a, r) => placed(a, "SPHERICAL_SURFACE", &[*r]),
            Srf::Torus(a, major, minor) => placed(a, "TOROIDAL_SURFACE", &[*major, *minor]),
            Srf::Extrude(c, v) => {
                let c = self.curve(c);
                let v = self.vector(*v, super::geom::norm(*v));
                self.add(de, "SURFACE_OF_LINEAR_EXTRUSION", vec![text(), Param::Ref(c), Param::Ref(v)])
            }
            Srf::Revolve(c, o, d) => {
                let c = self.curve(c);
                let (o, d) = (self.point(*o), self.direction(*d));
                let axis = self.add(de, "AXIS1_PLACEMENT", vec![text(), Param::Ref(o), Param::Ref(d)]);
                self.add(de, "SURFACE_OF_REVOLUTION", vec![text(), Param::Ref(c), Param::Ref(axis)])
            }
            Srf::Offset(base, by) => {
                let b = self.surface(base, de);
                self.add(de, "OFFSET_SURFACE", vec![text(), Param::Ref(b), real(*by), flag(false)])
            }
            Srf::Nurbs(n) => {
                let (_, nv) = n.shape();
                let rows: Vec<Param> = n
                    .ctrl()
                    .chunks(nv.max(1))
                    .map(|r| list(r.iter().map(|&p| self.point(p)).collect::<Vec<_>>()))
                    .collect();
                let ((mu, ku), (mv, kv)) = (knots(n.knots_u().as_slice()), knots(n.knots_v().as_slice()));
                let mut net = vec![
                    Param::Int(n.degree_u() as i64),
                    Param::Int(n.degree_v() as i64),
                    Param::List(rows),
                    name("UNSPECIFIED"),
                    flag(false),
                    flag(false),
                    flag(false),
                ];
                let own = [mu, mv, ku, kv, name("UNSPECIFIED")];
                match n.weights() {
                    None => {
                        net.insert(0, text());
                        net.extend(own);
                        self.add(de, "B_SPLINE_SURFACE_WITH_KNOTS", net)
                    }
                    Some(w) => {
                        let w = Param::List(w.chunks(nv.max(1)).map(reals).collect());
                        self.put(
                            None,
                            de,
                            vec![
                                ("B_SPLINE_SURFACE", net),
                                ("B_SPLINE_SURFACE_WITH_KNOTS", own.to_vec()),
                                ("RATIONAL_B_SPLINE_SURFACE", vec![w]),
                            ],
                        )
                    }
                }
            }
        }
    }

    fn vertex(&mut self, v: usize) -> u64 {
        if let Some(&n) = self.vertices.get(&v) {
            return n;
        }
        let p = self.faces.vertices.get(v).copied().unwrap_or([f64::NAN; 3]);
        let p = self.point(p);
        let n = self.add(0, "VERTEX_POINT", vec![text(), Param::Ref(p)]);
        self.vertices.insert(v, n);
        n
    }

    fn edge(&mut self, e: usize) -> u64 {
        if let Some(&n) = self.edges.get(&e) {
            return n;
        }
        let faces = self.faces;
        let n = match faces.edges.get(e) {
            Some(edge) => {
                let (a, b) = (self.vertex(edge.ends[0]), self.vertex(edge.ends[1]));
                let c = self.curve(&edge.piece);
                let v = vec![text(), Param::Ref(a), Param::Ref(b), Param::Ref(c), flag(true)];
                self.add(edge.piece.from, "EDGE_CURVE", v)
            }
            None => 0,
        };
        self.edges.insert(e, n);
        n
    }

    /// A face; returns its number and those of its loops.
    pub fn face(&mut self, f: &Face, outer: Option<usize>) -> (u64, Vec<u64>) {
        let mut bounds = Vec::new();
        let mut loops = Vec::new();
        for (i, l) in f.loops.iter().enumerate() {
            let mut uses = Vec::with_capacity(l.len());
            for u in l {
                let e = self.edge(u.edge);
                let v = vec![text(), Param::Derived, Param::Derived, Param::Ref(e), flag(u.forward)];
                uses.push(self.add(f.de, "ORIENTED_EDGE", v));
            }
            let l = self.add(f.de, "EDGE_LOOP", vec![text(), list(uses)]);
            loops.push(l);
            let kind = if outer == Some(i) { "FACE_OUTER_BOUND" } else { "FACE_BOUND" };
            bounds.push(self.add(f.de, kind, vec![text(), Param::Ref(l), flag(true)]));
        }
        if f.loops.is_empty() {
            if let Some((p, _)) = f.surf.srf.normal() {
                let p = self.point(p);
                let v = self.add(f.de, "VERTEX_POINT", vec![text(), Param::Ref(p)]);
                let l = self.add(f.de, "VERTEX_LOOP", vec![text(), Param::Ref(v)]);
                bounds.push(self.add(f.de, "FACE_BOUND", vec![text(), Param::Ref(l), flag(true)]));
            }
        }
        let s = self.surface(&f.surf.srf, f.de);
        let v = vec![text(), list(bounds), Param::Ref(s), flag(!f.turned)];
        (self.put(Some(u64::from(f.de)), f.de, vec![("ADVANCED_FACE", v)]), loops)
    }

    /// A shell of faces. Returns its number.
    pub fn shell(&mut self, faces: &[u64], closed: bool, de: u32) -> u64 {
        let kind = if closed { "CLOSED_SHELL" } else { "OPEN_SHELL" };
        self.add(de, kind, vec![text(), list(faces.iter().copied())])
    }

    /// A solid of its outer shell and its voids, whose faces already point away from the
    /// material.
    pub fn solid(&mut self, shells: &[u64], de: u32) -> u64 {
        let (Some(&outer), voids) = (shells.first(), shells.get(1..).unwrap_or(&[])) else { return 0 };
        if voids.is_empty() {
            return self.add(de, "MANIFOLD_SOLID_BREP", vec![text(), Param::Ref(outer)]);
        }
        self.add(de, "BREP_WITH_VOIDS", vec![text(), Param::Ref(outer), list(voids.iter().copied())])
    }

    pub fn model(&mut self, shells: &[u64], de: u32) -> u64 {
        self.add(de, "SHELL_BASED_SURFACE_MODEL", vec![text(), list(shells.iter().copied())])
    }

    /// The graph as the file and header that the builder wants, with the joining tolerance.
    pub fn finish(self, tol: f64) -> (P21File, StepHeaderInfo, BTreeMap<u64, u32>) {
        let unit = StepLengthUnit::M;
        let context = UnitContext {
            context: self.context,
            length_unit: unit,
            length_factor_m: 1.0,
            declared: Some(unit),
            angle: Some(AngleUnit::Radian),
            uncertainty: Some(Uncertainty {
                value: tol,
                authored: Arc::from(""),
                unit,
                length_factor_m: 1.0,
                reexpressed_from: None,
            }),
            source: UnitSource::Declared,
            owns_geometry: true,
        };
        let header = StepHeaderInfo {
            schema: StepSchema::Ap242,
            raw_schema: StepText::default(),
            originating_system: StepText::default(),
            file_name: FileName::default(),
            description: FileDescription::default(),
            contexts: BTreeMap::from([(self.context, context)]),
            unitless: Vec::new(),
            parametric: 0,
            warnings: Vec::new(),
        };
        let file = P21File { header: Vec::new(), data: self.data, report: ParseReport::default(), names: Vec::new() };
        (file, header, self.origin)
    }
}

fn text() -> Param {
    Param::Str(StepText::default())
}
