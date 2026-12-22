//! Inline exact geometry (GEO.NURBS.CMD). SI quantities, row-major nets.
//! The input format also accepts the reference set's decimal/IEEE pairs.

use crate::adapter::*;
use fid_geo_nurbs::{self as n, AnalyticCurve as AC, AnalyticSurface as AS, Curve, Surface};

pub const EVALUATE_CURVE: &str = "geo.evaluate_curve";
pub const EVALUATE_SURFACE: &str = "geo.evaluate_surface";
pub const INVERT_POINT: &str = "geo.invert_point";

enum Geometry {
    Curve(n::NurbsCurve),
    Surface(n::NurbsSurface),
    AnalyticCurve(AC),
    AnalyticSurface(AS),
}

fn data_error(e: n::NurbsError) -> CommandError {
    use n::NurbsError::*;
    match e {
        BadWeight { index } => error("bad_weight", e).at(index),
        BadKnots { index, .. } => error("bad_knots", e).at(index),
        BadDegree { .. } => error("bad_degree", e),
        NonFiniteCtrl { index } => error("non_finite_ctrl", e).at(index),
        CountMismatch { .. } | NetShape { .. } | WeightCount { .. } => error("count_mismatch", e),
    }
}
fn analytic(e: n::AnalyticError) -> CommandError {
    use n::AnalyticError::*;
    error(
        match e {
            BadAngle { .. } => "bad_angle",
            BadRadius { .. } => "bad_radius",
            BadPlacement { .. } => "bad_placement",
            NotANumber | NonFinite => "non_finite",
        },
        e,
    )
}
fn eval(e: n::EvalError) -> CommandError {
    match e {
        n::EvalError::OutsideDomain { .. } => error("outside_domain", e),
        n::EvalError::SubnormalWeight { index } => error("bad_weight", e).at(index),
        _ => bad(e),
    }
}

fn raw(v: &V) -> &V {
    if let V::Obj(m) = v {
        m.get("hex").or_else(|| m.get("dec")).unwrap_or(v)
    } else {
        v
    }
}
fn scalar(v: &V) -> Result<f64> {
    match raw(v) {
        V::Str(s) if s.len() == 18 && s.starts_with("0x") => {
            let n = f64::from_bits(u64::from_str_radix(&s[2..], 16).map_err(bad)?);
            if n.is_finite() {
                Ok(n)
            } else {
                Err(bad("non-finite binary64"))
            }
        }
        v => number(v),
    }
}
fn vector(v: &V) -> Result<[f64; 3]> {
    match array(raw(v))? {
        [x, y, z] => Ok([scalar(x)?, scalar(y)?, scalar(z)?]),
        _ => Err(bad("expected a triple")),
    }
}
fn scalars(v: &V) -> Result<Vec<f64>> {
    array(raw(v))?.iter().enumerate().map(|(i, x)| scalar(x).map_err(|e| e.at(i))).collect()
}
fn definition(v: &V) -> Result<Geometry> {
    let m = object(v)?;
    let tag = string(m.get("type").or_else(|| m.get("kind")).ok_or_else(|| bad("missing geometry type"))?)?;
    if matches!(tag, "nurbs_curve" | "nurbs_surface" | "curve" | "surface") {
        let count = |key: &str| usize::try_from(uint(get(m, key)?)?).map_err(bad);
        let periodic = |key: &str| m.get(key).map(flag).transpose().map(Option::unwrap_or_default);
        let ctrl = array(raw(get(m, "ctrl")?))?
            .iter()
            .enumerate()
            .map(|(i, row)| vector(row).map_err(|e| e.at(i)))
            .collect::<Result<Vec<_>>>()?;
        let weights = match m.get("weights") {
            None | Some(V::Null) => None,
            Some(w) => Some(scalars(w)?),
        };
        if tag.ends_with("curve") {
            return n::NurbsCurve::new(n::NurbsCurveParts {
                degree: count("degree")?,
                knots: scalars(get(m, "knots")?)?,
                ctrl,
                weights,
                periodic: periodic("periodic")?,
            })
            .map(Geometry::Curve)
            .map_err(data_error);
        }
        return n::NurbsSurface::new(n::NurbsSurfaceParts {
            degree_u: count("degree_u")?,
            degree_v: count("degree_v")?,
            n_u: count("n_u")?,
            n_v: count("n_v")?,
            knots_u: scalars(get(m, "knots_u")?)?,
            knots_v: scalars(get(m, "knots_v")?)?,
            ctrl,
            weights,
            periodic_u: periodic("periodic_u")?,
            periodic_v: periodic("periodic_v")?,
        })
        .map(Geometry::Surface)
        .map_err(data_error);
    }
    let pl = m.get("placement").map(object).transpose()?.unwrap_or(m);
    let p = n::Placement::new(vector(get(pl, "origin")?)?, vector(get(pl, "axis")?)?, vector(get(pl, "ref_dir")?)?)
        .map_err(analytic)?;
    let attrs = m.get("params").map(object).transpose()?.unwrap_or(m);
    let value = |key: &str| scalar(get(attrs, key)?);
    Ok(match tag {
        "line" => Geometry::AnalyticCurve(AC::Line(n::Line::new(p))),
        "circle" => Geometry::AnalyticCurve(AC::Circle(n::Circle::new(p, value("radius")?).map_err(analytic)?)),
        "ellipse" => Geometry::AnalyticCurve(AC::Ellipse(
            n::Ellipse::new(p, value("semi_axis_1")?, value("semi_axis_2")?).map_err(analytic)?,
        )),
        "plane" => Geometry::AnalyticSurface(AS::Plane(n::Plane::new(p))),
        "cylinder" => Geometry::AnalyticSurface(AS::Cylinder(n::Cylinder::new(p, value("radius")?).map_err(analytic)?)),
        "cone" => Geometry::AnalyticSurface(AS::Cone(
            n::Cone::new(p, value("radius")?, value("semi_angle")?).map_err(analytic)?,
        )),
        "sphere" => Geometry::AnalyticSurface(AS::Sphere(n::Sphere::new(p, value("radius")?).map_err(analytic)?)),
        "torus" => Geometry::AnalyticSurface(AS::Torus(
            n::Torus::new(p, value("major_radius")?, value("minor_radius")?).map_err(analytic)?,
        )),
        _ => return Err(bad("unknown definition type")),
    })
}

fn exact(x: f64) -> V {
    obj([("dec", text(format!("{x:.16e}"))), ("hex", text(format!("0x{:016x}", x.to_bits())))])
}
fn triple(p: [f64; 3]) -> V {
    V::Arr(p.map(exact).to_vec())
}
fn optional(p: Option<[f64; 3]>) -> V {
    p.map_or(V::Null, triple)
}
fn curve(c: &dyn Curve, t: f64, order: usize) -> Result<V> {
    let d = c.eval(t, order).map_err(eval)?;
    let k = match (d.d1, d.d2) {
        (Some(a), Some(b)) => n::curve_geometry(a, b).map_err(eval)?.curvature,
        _ => None,
    };
    Ok(obj([
        ("t", exact(d.t)),
        ("p", triple(d.p)),
        ("d1", optional(d.d1)),
        ("d2", optional(d.d2)),
        ("curvature", k.map_or(V::Null, exact)),
    ]))
}
fn surface(s: &dyn Surface, u: f64, v: f64, order: usize) -> Result<V> {
    let d = s.eval(u, v, order).map_err(eval)?;
    let normal = match (d.su, d.sv) {
        (Some(a), Some(b)) => n::surface_normal(a, b).map_err(eval)?,
        _ => None,
    };
    let curvature = match (d.su, d.sv, d.suu, d.suv, d.svv) {
        (Some(a), Some(b), Some(c), Some(e), Some(f)) => n::surface_curvature(a, b, c, e, f).map_err(eval)?,
        _ => None,
    };
    let k = curvature.map_or(V::Null, |k| {
        obj([
            ("k1", exact(k.k1)),
            ("k2", exact(k.k2)),
            ("mean", exact(k.mean)),
            ("gaussian", exact(k.gaussian)),
            ("d1", optional(k.d1)),
            ("d2", optional(k.d2)),
        ])
    });
    Ok(obj([
        ("u", exact(d.u)),
        ("v", exact(d.v)),
        ("p", triple(d.p)),
        ("su", optional(d.su)),
        ("sv", optional(d.sv)),
        ("suu", optional(d.suu)),
        ("suv", optional(d.suv)),
        ("svv", optional(d.svv)),
        ("normal", optional(normal)),
        ("curvature", k),
    ]))
}
fn invert(g: &Geometry, p: [f64; 3]) -> Result<V> {
    let line = |t, foot, d| obj([("t", exact(t)), ("foot", triple(foot)), ("distance_m", exact(d))]);
    let face =
        |u, v, foot, d| obj([("u", exact(u)), ("v", exact(v)), ("foot", triple(foot)), ("distance_m", exact(d))]);
    Ok(match g {
        Geometry::AnalyticCurve(c) => {
            let h = c.invert(p).map_err(analytic)?;
            line(h.t, h.foot, h.distance)
        }
        Geometry::AnalyticSurface(s) => {
            let h = s.invert(p).map_err(analytic)?;
            face(h.u, h.v, h.foot, h.distance)
        }
        Geometry::Curve(c) => {
            let h = n::invert_curve(c, p).map_err(|e| error("non_convergence", e.code()))?;
            line(h.t, h.foot, h.distance)
        }
        Geometry::Surface(s) => {
            let h = n::invert_surface(s, p).map_err(|e| error("non_convergence", e.code()))?;
            face(h.u, h.v, h.foot, h.distance)
        }
    })
}

/// Execute the registry command without a document or journal.
pub fn execute(command: &str, params: &V) -> Result<V> {
    execute_checked(command, params, || false)
}
fn execute_checked(command: &str, params: &V, cancelled: impl Fn() -> bool) -> Result<V> {
    let inversion = command == INVERT_POINT;
    let m = if inversion { only(params, &["def", "points"])? } else { only(params, &["def", "params", "order"])? };
    let queries = array(get(m, if inversion { "points" } else { "params" })?)?;
    if queries.len() > crate::MAX_INLINE_QUERIES {
        return Err(error("too_many_queries", queries.len()));
    }
    let order = if inversion { 0 } else { uint(get(m, "order")?)? };
    if order > 2 {
        return Err(bad("order must be 0, 1 or 2"));
    }
    let g = definition(get(m, "def")?)?;
    // Validate even an empty batch. An empty iterator would otherwise hide an
    // unknown command or an incompatible geometry definition.
    match (command, &g) {
        (EVALUATE_CURVE, Geometry::Surface(_) | Geometry::AnalyticSurface(_)) => return Err(bad("expected a curve")),
        (EVALUATE_SURFACE, Geometry::Curve(_) | Geometry::AnalyticCurve(_)) => return Err(bad("expected a surface")),
        (EVALUATE_CURVE | EVALUATE_SURFACE | INVERT_POINT, _) => {}
        _ => return Err(error("unknown_command", crate::error::kept(command))),
    }
    let query = |v: &V| -> Result<V> {
        if cancelled() {
            return Err(error("cancelled", "geometry query"));
        }
        match command {
            EVALUATE_CURVE => {
                let c: &dyn Curve = match &g {
                    Geometry::Curve(c) => c,
                    Geometry::AnalyticCurve(c) => c,
                    _ => return Err(bad("expected a curve")),
                };
                curve(c, scalar(v)?, order as usize)
            }
            EVALUATE_SURFACE => {
                let s: &dyn Surface = match &g {
                    Geometry::Surface(s) => s,
                    Geometry::AnalyticSurface(s) => s,
                    _ => return Err(bad("expected a surface")),
                };
                let [u, v] = array(v)? else {
                    return Err(bad("expected parameter pair"));
                };
                surface(s, scalar(u)?, scalar(v)?, order as usize)
            }
            INVERT_POINT => invert(&g, vector(v)?),
            _ => Err(error("unknown_command", crate::error::kept(command))),
        }
    };
    let results = queries.iter().enumerate().map(|(i, v)| query(v).map_err(|e| e.at(i))).collect::<Result<Vec<_>>>()?;
    Ok(obj([("results", V::Arr(results))]))
}

/// An exact number: decimal text and the bits of the binary64.
fn exact_schema(quantity: Option<(&str, &str)>) -> V {
    // Not on the object: an object with a quantity is a typed literal, with a value and a unit.
    let bits = match quantity {
        Some((kind, unit)) => obj([("type", text("string")), ("x-quantity", text(kind)), ("x-unit", text(unit))]),
        None => ty("string"),
    };
    schema(&["dec", "hex"], obj([("dec", ty("string")), ("hex", bits)]))
}
/// A schema with a description, for what has no quantity in the catalogue.
fn described(mut schema: V, what: &str) -> V {
    if let V::Obj(m) = &mut schema {
        m.insert("description".into(), text(what));
    }
    schema
}
fn or_null(schema: V) -> V {
    obj([("oneOf", V::Arr(vec![schema, ty("null")]))])
}
fn triple_schema(item: V) -> V {
    obj([("type", text("array")), ("items", item), ("minItems", V::Num(3.0)), ("maxItems", V::Num(3.0))])
}
/// One result of a command: what [`curve`], [`surface`] and [`invert`] make.
fn found_schema(command: &str) -> V {
    let length = || exact_schema(Some(("length", "m")));
    let direction = || or_null(triple_schema(exact_schema(Some(("dimensionless", "1")))));
    let parameter = || described(exact_schema(None), "A parameter of the geometry, as in params.");
    let derivative = |what: &str| described(or_null(triple_schema(exact_schema(None))), what);
    let (first, second) = (
        "The first derivative of the point, in metres for each unit of the parameter.",
        "The second derivative of the point, in metres for each unit of the parameters.",
    );
    let curved = || described(exact_schema(None), "In 1/m.");
    match command {
        EVALUATE_CURVE => schema(
            &["curvature", "d1", "d2", "p", "t"],
            obj([
                ("t", parameter()),
                ("p", triple_schema(length())),
                ("d1", derivative(first)),
                ("d2", derivative(second)),
                ("curvature", or_null(curved())),
            ]),
        ),
        EVALUATE_SURFACE => {
            let curvature = schema(
                &["d1", "d2", "gaussian", "k1", "k2", "mean"],
                obj([
                    ("k1", curved()),
                    ("k2", curved()),
                    ("mean", curved()),
                    ("gaussian", described(exact_schema(None), "In 1/m^2.")),
                    ("d1", direction()),
                    ("d2", direction()),
                ]),
            );
            schema(
                &["curvature", "normal", "p", "su", "suu", "suv", "sv", "svv", "u", "v"],
                obj([
                    ("u", parameter()),
                    ("v", parameter()),
                    ("p", triple_schema(length())),
                    ("su", derivative(first)),
                    ("sv", derivative(first)),
                    ("suu", derivative(second)),
                    ("suv", derivative(second)),
                    ("svv", derivative(second)),
                    ("normal", direction()),
                    ("curvature", or_null(curvature)),
                ]),
            )
        }
        // A curve has the parameter t, a surface u and v.
        _ => schema(
            &["distance_m", "foot"],
            obj([
                ("t", parameter()),
                ("u", parameter()),
                ("v", parameter()),
                ("foot", triple_schema(length())),
                ("distance_m", length()),
            ]),
        ),
    }
}

pub fn command_defs() -> std::result::Result<Vec<CommandDef>, DefError> {
    let mut defs = Vec::new();
    for (name, title, desc) in [
        (
            EVALUATE_CURVE,
            "Evaluate curve",
            "Evaluate an inline NURBS or analytic curve and its derivatives up to order two.",
        ),
        (
            EVALUATE_SURFACE,
            "Evaluate surface",
            "Evaluate an inline surface, its derivatives, normal and principal curvatures.",
        ),
        (
            INVERT_POINT,
            "Invert point",
            "Find closest points in metres and their parameters on an inline curve or surface.",
        ),
    ] {
        let mut tags = vec![];
        if name != EVALUATE_SURFACE {
            tags.extend(["nurbs_curve", "curve", "line", "circle", "ellipse"]);
        }
        if name != EVALUATE_CURVE {
            tags.extend(["nurbs_surface", "surface", "plane", "cylinder", "cone", "sphere", "torus"]);
        }
        let tag = obj([("type", text("string")), ("enum", strings(&tags))]);
        let def = obj([
            ("type", text("object")),
            ("anyOf", V::Arr(vec![obj([("required", strings(&["type"]))]), obj([("required", strings(&["kind"]))])])),
            (
                "properties",
                obj([
                    ("type", tag.clone()),
                    ("kind", tag),
                    ("degree", ty("integer")),
                    ("degree_u", ty("integer")),
                    ("degree_v", ty("integer")),
                    ("n_u", ty("integer")),
                    ("n_v", ty("integer")),
                    ("periodic", ty("boolean")),
                    ("periodic_u", ty("boolean")),
                    ("periodic_v", ty("boolean")),
                    ("placement", ty("object")),
                    ("params", ty("object")),
                ]),
            ),
            (
                "description",
                text(concat!(
                    "NURBS use degree, knots, ctrl, optional weights and periodic. ",
                    "Surface nets are row-major with n_u, n_v and _u or _v suffixes on degree, knots and periodic. ",
                    "Analytic definitions use placement {origin, axis, ref_dir} and params in metres and radians."
                )),
            ),
        ]);
        let width = if name == INVERT_POINT { 3.0 } else { 2.0 };
        let rows = if name == EVALUATE_CURVE {
            scalar_schema()
        } else {
            obj([
                ("type", text("array")),
                ("items", if name == INVERT_POINT { length_schema() } else { scalar_schema() }),
                ("minItems", V::Num(width)),
                ("maxItems", V::Num(width)),
            ])
        };
        let queries = array_of(rows);
        let call = if name == INVERT_POINT {
            schema(&["def", "points"], obj([("def", def), ("points", queries)]))
        } else {
            schema(
                &["def", "params", "order"],
                obj([
                    ("def", def),
                    ("params", queries),
                    ("order", obj([("type", text("integer")), ("minimum", V::Num(0.0)), ("maximum", V::Num(2.0))])),
                ]),
            )
        };
        defs.push(build_cmd(
            name,
            title,
            desc,
            "R1",
            "not_undoable",
            &[],
            call,
            schema(&["results"], obj([("results", array_of(found_schema(name)))])),
        )?);
    }
    Ok(defs)
}

#[cfg(not(target_family = "wasm"))]
pub use bus::register;

#[cfg(not(target_family = "wasm"))]
mod bus {
    use super::{command_defs, execute_checked, V};
    use fid_bus::error::{BusError, Detail, InternalReason, ValidationReason};
    use fid_bus::handler::{Event, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams};
    struct Inline(String);
    impl Handler for Inline {
        fn run(
            &self,
            view: &dyn StateView,
            params: &ValidParams,
            ctx: &HandlerCtx,
        ) -> Result<Vec<Event>, HandlerError> {
            self.run_with_result(view, params, ctx).map(|(events, _)| events)
        }
        fn run_with_result(
            &self,
            _: &dyn StateView,
            params: &ValidParams,
            ctx: &HandlerCtx,
        ) -> Result<(Vec<Event>, Option<V>), HandlerError> {
            if ctx.cancel().is_cancelled() {
                return Err(HandlerError::Cancelled);
            }
            match execute_checked(&self.0, params.value(), || ctx.cancel().is_cancelled()) {
                Ok(v) => Ok((vec![], Some(v))),
                Err(e) if e.code == "cancelled" => Err(HandlerError::Cancelled),
                Err(e) => Err(BusError::Validation(
                    if e.code == "too_many_queries" { ValidationReason::InputLimit } else { ValidationReason::Schema },
                    Detail::new(&e.to_string()),
                )
                .into()),
            }
        }
    }
    pub fn register(set: &mut HandlerSet) -> Result<(), BusError> {
        for def in command_defs()
            .map_err(|e| BusError::Internal(InternalReason::InvariantViolated, Detail::new(&e.to_string())))?
        {
            let name = def.id.clone();
            set.register(def, Box::new(Inline(name)))?;
        }
        Ok(())
    }
}
