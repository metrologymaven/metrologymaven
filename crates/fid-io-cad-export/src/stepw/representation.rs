//! Assemble typed Part 21 instances. Only the shared printer serialises STEP text.
use super::*;
use fid_geo_nurbs::{KnotVector, Placement};
use fid_io_step::{Ident, Instance, P21File, Param, StepText};
use Param::{Derived, Int, List, Real, Ref, Unset};

fn id(s: &str) -> Result<Ident> {
    Ident::new(s).ok_or_else(|| "invalid_step_name".into())
}
fn text(s: &str) -> Param {
    Param::Str(StepText::new(s))
}
fn en(s: &str) -> Result<Param> {
    Ok(Param::Enum(id(s)?))
}
fn real(x: f64) -> Param {
    Real(x, None)
}
fn instance(number: u64, parts: Vec<(&str, Vec<Param>)>) -> Result<Instance> {
    let parts = parts.into_iter().map(|(name, params)| Ok((id(name)?, params))).collect::<Result<_>>()?;
    Ok(Instance { number, parts, offset: 0 })
}
fn knots(k: &KnotVector) -> (Param, Param) {
    let (mult, values) = k.multiplicities().into_iter().map(|(x, n)| (Int(n as i64), real(x))).unzip();
    (List(mult), List(values))
}
struct File {
    data: BTreeMap<u64, Instance>,
    scale: f64,
}
impl File {
    fn complex(&mut self, parts: Vec<(&str, Vec<Param>)>) -> Result<Param> {
        let n = self.data.len() as u64 + 1;
        self.data.insert(n, instance(n, parts)?);
        Ok(Ref(n))
    }
    fn put(&mut self, entity: &str, params: Vec<Param>) -> Result<Param> {
        self.complex(vec![(entity, params)])
    }
    fn context(&mut self, unit: Unit, frame: FrameId) -> Result<Param> {
        let prefix = if unit == Unit::Mm { en("MILLI")? } else { Unset };
        let metre = self.complex(vec![
            ("LENGTH_UNIT", vec![]),
            ("NAMED_UNIT", vec![Derived]),
            ("SI_UNIT", vec![prefix, en("METRE")?]),
        ])?;
        let length = if unit == Unit::Inch {
            let measure = Param::Typed(id("LENGTH_MEASURE")?, Box::new(real(unit.scale())));
            let ratio = self.put("LENGTH_MEASURE_WITH_UNIT", vec![measure, metre])?;
            let dimension =
                self.put("DIMENSIONAL_EXPONENTS", [1., 0., 0., 0., 0., 0., 0.].into_iter().map(real).collect())?;
            self.complex(vec![
                ("CONVERSION_BASED_UNIT", vec![text("INCH"), ratio]),
                ("LENGTH_UNIT", vec![]),
                ("NAMED_UNIT", vec![dimension]),
            ])?
        } else {
            metre
        };
        let angle = self.complex(vec![
            ("NAMED_UNIT", vec![Derived]),
            ("PLANE_ANGLE_UNIT", vec![]),
            ("SI_UNIT", vec![Unset, en("RADIAN")?]),
        ])?;
        let solid = self.complex(vec![
            ("NAMED_UNIT", vec![Derived]),
            ("SI_UNIT", vec![Unset, en("STERADIAN")?]),
            ("SOLID_ANGLE_UNIT", vec![]),
        ])?;
        self.complex(vec![
            ("GEOMETRIC_REPRESENTATION_CONTEXT", vec![Int(3)]),
            ("GLOBAL_UNIT_ASSIGNED_CONTEXT", vec![List(vec![length, angle, solid])]),
            ("REPRESENTATION_CONTEXT", vec![text(&frame_name(frame)), text("3D")]),
        ])
    }
    fn point(&mut self, name: &str, p: [f64; 3]) -> Result<Param> {
        let coords = p.into_iter().map(|v| real(v / self.scale)).collect();
        self.put("CARTESIAN_POINT", vec![text(name), List(coords)])
    }
    fn direction(&mut self, p: [f64; 3]) -> Result<Param> {
        self.put("DIRECTION", vec![text(""), List(p.into_iter().map(real).collect())])
    }
    fn place(&mut self, pl: &Placement) -> Result<Param> {
        let p = self.point("", pl.origin())?;
        let z = self.direction(pl.axis())?;
        let x = self.direction(pl.ref_dir())?;
        self.put("AXIS2_PLACEMENT_3D", vec![text(""), p, z, x])
    }
    fn trim(&mut self, name: &str, basis: Param, a: f64, b: f64) -> Result<Param> {
        let bound = |x| -> Result<Param> { Ok(List(vec![Param::Typed(id("PARAMETER_VALUE")?, Box::new(real(x)))])) };
        self.put("TRIMMED_CURVE", vec![text(name), basis, bound(a)?, bound(b)?, en("T")?, en("PARAMETER")?])
    }
    fn bounded(&mut self, name: &str, basis: Param, bounds: Option<Extent>) -> Result<Param> {
        let (u0, u1, v0, v1) = match bounds {
            Some(Extent::Rect(a, b, c, d)) => (a / self.scale, b / self.scale, c / self.scale, d / self.scale),
            Some(Extent::Axial(a, b)) => (0., std::f64::consts::TAU, a / self.scale, b / self.scale),
            _ => return Err("extent_required".into()),
        };
        self.put(
            "RECTANGULAR_TRIMMED_SURFACE",
            vec![text(name), basis, real(u0), real(u1), real(v0), real(v1), en("T")?, en("T")?],
        )
    }
    fn item(&mut self, item: &PlanItem, arc: Option<(f64, f64)>) -> Result<Param> {
        let name = item.name().as_untrusted_str();
        let n = text(name);
        let s = self.scale;
        match item.geom() {
            Geometry::Point(p) => self.point(name, *p),
            Geometry::Line(x) => {
                let Some(Extent::Line(a, b)) = item.extent() else { return Err("extent_required".into()) };
                let p = self.point("", x.placement().origin())?;
                let d = self.direction(x.placement().ref_dir())?;
                let v = self.put("VECTOR", vec![text(""), d, real(1.)])?;
                let line = self.put("LINE", vec![text(""), p, v])?;
                self.trim(name, line, a / s, b / s)
            }
            Geometry::Circle(x) => {
                let p = self.place(x.placement())?;
                let circle =
                    self.put("CIRCLE", vec![if arc.is_some() { text("") } else { n }, p, real(x.radius() / s)])?;
                if let Some((a, b)) = arc {
                    self.trim(name, circle, a, b)
                } else {
                    Ok(circle)
                }
            }
            Geometry::Ellipse(x) => {
                let p = self.place(x.placement())?;
                let (a, b) = x.semi_axes();
                self.put("ELLIPSE", vec![n, p, real(a / s), real(b / s)])
            }
            Geometry::Sphere(x) => {
                let p = self.place(x.placement())?;
                self.put("SPHERICAL_SURFACE", vec![n, p, real(x.radius() / s)])
            }
            Geometry::Torus(x) => {
                let p = self.place(x.placement())?;
                let (a, b) = x.radii();
                self.put("TOROIDAL_SURFACE", vec![n, p, real(a / s), real(b / s)])
            }
            Geometry::Plane(x) => {
                let p = self.place(x.placement())?;
                let basis = self.put("PLANE", vec![text(""), p])?;
                self.bounded(name, basis, item.extent())
            }
            Geometry::Cylinder(x) => {
                let p = self.place(x.placement())?;
                let basis = self.put("CYLINDRICAL_SURFACE", vec![text(""), p, real(x.radius() / s)])?;
                self.bounded(name, basis, item.extent())
            }
            Geometry::Cone(x) => {
                let p = self.place(x.placement())?;
                let basis =
                    self.put("CONICAL_SURFACE", vec![text(""), p, real(x.radius() / s), real(x.half_angle())])?;
                self.bounded(name, basis, item.extent())
            }
            Geometry::NurbsCurve(x) => {
                let points = x.ctrl().iter().map(|&p| self.point("", p)).collect::<Result<_>>()?;
                let (m, k) = knots(x.knots());
                let base = vec![Int(x.degree() as i64), List(points), en("UNSPECIFIED")?, en("U")?, en("U")?];
                let tail = vec![m, k, en("UNSPECIFIED")?];
                if let Some(w) = x.weights() {
                    let weights = List(w.iter().copied().map(real).collect());
                    self.complex(vec![
                        ("BOUNDED_CURVE", vec![]),
                        ("B_SPLINE_CURVE", base),
                        ("B_SPLINE_CURVE_WITH_KNOTS", tail),
                        ("CURVE", vec![]),
                        ("GEOMETRIC_REPRESENTATION_ITEM", vec![]),
                        ("RATIONAL_B_SPLINE_CURVE", vec![weights]),
                        ("REPRESENTATION_ITEM", vec![n]),
                    ])
                } else {
                    self.put("B_SPLINE_CURVE_WITH_KNOTS", [vec![n], base, tail].concat())
                }
            }
            Geometry::NurbsSurface(x) => {
                let (_, width) = x.shape();
                if width == 0 {
                    return Err("invalid_surface".into());
                }
                let points = x
                    .ctrl()
                    .chunks(width)
                    .map(|row| row.iter().map(|&p| self.point("", p)).collect::<Result<_>>().map(List))
                    .collect::<Result<_>>()?;
                let (mu, ku) = knots(x.knots_u());
                let (mv, kv) = knots(x.knots_v());
                let base = vec![
                    Int(x.degree_u() as i64),
                    Int(x.degree_v() as i64),
                    List(points),
                    en("UNSPECIFIED")?,
                    en("U")?,
                    en("U")?,
                    en("U")?,
                ];
                let tail = vec![mu, mv, ku, kv, en("UNSPECIFIED")?];
                if let Some(w) = x.weights() {
                    let weights =
                        List(w.chunks(width).map(|row| List(row.iter().copied().map(real).collect())).collect());
                    self.complex(vec![
                        ("BOUNDED_SURFACE", vec![]),
                        ("B_SPLINE_SURFACE", base),
                        ("B_SPLINE_SURFACE_WITH_KNOTS", tail),
                        ("GEOMETRIC_REPRESENTATION_ITEM", vec![]),
                        ("RATIONAL_B_SPLINE_SURFACE", vec![weights]),
                        ("REPRESENTATION_ITEM", vec![n]),
                        ("SURFACE", vec![]),
                    ])
                } else {
                    self.put("B_SPLINE_SURFACE_WITH_KNOTS", [vec![n], base, tail].concat())
                }
            }
        }
    }
}
pub(super) fn write(plan: &ExportPlan, opts: &Options<'_>, arcs: &BTreeMap<ElementId, (f64, f64)>) -> Result<Vec<u8>> {
    let system = text(concat!("fid ", env!("CARGO_PKG_VERSION")));
    let header = vec![
        instance(0, vec![("FILE_DESCRIPTION", vec![List(vec![text("Geometric elements")]), text("2;1")])])?,
        instance(
            0,
            vec![(
                "FILE_NAME",
                vec![
                    text("geometry.step"),
                    text(opts.journal_timestamp),
                    List(vec![text("")]),
                    List(vec![text("")]),
                    system.clone(),
                    system,
                    text(""),
                ],
            )],
        )?,
        instance(
            0,
            vec![(
                "FILE_SCHEMA",
                vec![List(vec![text("AP242_MANAGED_MODEL_BASED_3D_ENGINEERING_MIM_LF { 1 0 10303 442 1 1 4 }")])],
            )],
        )?,
    ];
    let mut file = File { data: BTreeMap::new(), scale: opts.unit.scale() };
    let ctx = file.context(opts.unit, plan.frame())?;
    let mut elements = Vec::new();
    for entry in plan.items() {
        elements.push(file.item(entry, arcs.get(&entry.element()).copied())?);
    }
    let set = file.put("GEOMETRIC_SET", vec![text(""), List(elements)])?;
    file.put("SHAPE_REPRESENTATION", vec![text(""), List(vec![set]), ctx])?;
    let step = P21File { header, data: file.data, report: Default::default(), names: vec![] };
    Ok(fid_io_step::print(&step).map_err(|e| e.code())?.into_bytes())
}
