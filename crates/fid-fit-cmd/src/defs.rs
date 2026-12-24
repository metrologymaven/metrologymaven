//! The registry definitions of the fit commands. What the kernel's data rows say is taken from them
//! (`fid_fit::contract::CommandRow`): the command ID, the algorithm ID, the side-effect class and the
//! determinism class. The rest, a title and a description among it, is here, since a row has none.

use fid_canon::CValue;
use fid_fit::contract::{CommandRow, Method, Primitive, StopReason};
use fid_fit::tan_rock::TanVariant;
use fid_fit::{ls_lin, ls_rnd, tan_cyl, tan_line, tan_plane};
use fid_project::container::ID_PATTERN;
use fid_registry::{CommandDef, DefError};

use crate::shape::feature_keys;
use crate::{commands, more, obj, proof, reject, text, FitCommand, FEATURE_FITTED};

const LIFECYCLE_SINCE: &str = "2026-12-15";
const REJECT_SINCE: &str = "2026-12-22";
/// Largest radius and largest coordinate of a vector in a call, in metres: far beyond any part, and
/// far below what the arithmetic of a fit could not hold.
pub const MAX_GIVEN: f64 = 1e6;

/// A list of texts.
pub fn strs(items: &[&str]) -> CValue {
    CValue::Arr(items.iter().map(|s| text(s)).collect())
}

/// An object with these members and no other.
pub fn object(required: &[&str], properties: Vec<(&str, CValue)>) -> CValue {
    obj([
        ("type", text("object")),
        ("additionalProperties", CValue::Bool(false)),
        ("required", strs(required)),
        ("properties", CValue::Obj(properties.into_iter().map(|(k, v)| (k.to_string(), v)).collect())),
    ])
}

/// A plain type with a description.
pub fn described(ty: &str, d: &str) -> CValue {
    obj([("type", text(ty)), ("description", text(d))])
}

/// The ID of an entity.
pub fn id(d: &str) -> CValue {
    obj([("type", text("string")), ("pattern", text(ID_PATTERN)), ("description", text(d))])
}

/// A length in metres.
pub fn length() -> CValue {
    obj([("type", text("number")), ("x-quantity", text("length")), ("x-unit", text("m"))])
}

/// An area, or a square of lengths, in square metres.
pub fn area() -> CValue {
    obj([("type", text("number")), ("x-quantity", text("area")), ("x-unit", text("m2"))])
}

/// A number without a unit.
pub fn ratio() -> CValue {
    obj([("type", text("number")), ("x-quantity", text("dimensionless")), ("x-unit", text("1"))])
}

/// `schema` with a description.
pub fn saying(schema: CValue, d: &str) -> CValue {
    match schema {
        CValue::Obj(mut o) => {
            o.insert("description".to_string(), text(d));
            CValue::Obj(o)
        }
        other => other,
    }
}

/// `schema` with the limits [`MAX_GIVEN`].
pub fn limited(schema: CValue) -> CValue {
    match schema {
        CValue::Obj(mut o) => {
            o.insert("minimum".to_string(), CValue::Num(-MAX_GIVEN));
            o.insert("maximum".to_string(), CValue::Num(MAX_GIVEN));
            CValue::Obj(o)
        }
        other => other,
    }
}

/// Three coordinates.
pub fn three(items: CValue, d: &str) -> CValue {
    coordinates(3.0, items, d)
}

pub(crate) fn coordinates(len: f64, items: CValue, d: &str) -> CValue {
    obj([
        ("type", text("array")),
        ("items", items),
        ("minItems", CValue::Num(len)),
        ("maxItems", CValue::Num(len)),
        ("description", text(d)),
    ])
}

/// The name of a new element.
pub(crate) fn name_schema() -> CValue {
    obj([
        ("type", text("string")),
        ("x-untrusted", CValue::Bool(true)),
        (
            "description",
            text("Untrusted name, 0 to 256 characters, no control or bidi control, NFC (else validation/name). Need not be unique."),
        ),
    ])
}

/// A `sha256:` digest. With the pattern an agent gets it as trusted text.
pub fn digest(d: &str) -> CValue {
    obj([("type", text("string")), ("pattern", text("^sha256:[0-9a-f]{64}$")), ("description", text(d))])
}

/// What a command is called, and what it says about itself.
fn words(c: &FitCommand) -> (&'static str, &'static str) {
    use Primitive as P;
    if c.says_more() {
        return more::words(c);
    }
    match c.primitive {
        P::Point => ("Fit point", "Fits a point to a point set by least squares: their centroid."),
        P::Line2 => (
            "Fit line in a plane",
            "Projects a point set onto a plane and fits a line in it by least squares of the distances.",
        ),
        P::Line3 => ("Fit line", "Fits a line in space to a point set by least squares of the distances."),
        P::Plane => ("Fit plane", "Fits a plane to a point set by least squares of the distances."),
        P::Circle2 => (
            "Fit circle in a plane",
            "Projects a point set onto a plane and fits a circle in it by least squares of the distances.",
        ),
        P::Circle3 => ("Fit circle", "Fits a circle in space to a point set by least squares of the distances."),
        _ => ("Fit sphere", "Fits a sphere to a point set by least squares of the distances."),
    }
}

/// What a residual of the fit is (`fid_fit::ls_lin` rule 6, `fid_fit::ls_rnd` rule 6).
pub fn residual(p: Primitive) -> &'static str {
    match p {
        Primitive::Point => "the distance of a point from the fitted point, never negative",
        Primitive::Line2 => {
            "the distance of a point from the line in the plane, positive to the left of d (u to the right, v up)"
        }
        Primitive::Line3 => "the distance of a point from the line, never negative",
        Primitive::Plane => "the distance of a point from the plane, positive on the side to which n points",
        Primitive::Circle2 => "the distance of a point from the circle in the plane, positive outside of it",
        Primitive::Circle3 => {
            "the distance of a point from the circle in space, negative when the point is nearer to the axis than r"
        }
        Primitive::Ellipse => "the distance of a point from the ellipse in the plane, positive outside of it",
        Primitive::Slot => "the distance of a point from the slot in the plane, positive outside of it",
        Primitive::Rectangle => "the distance of a point from the rectangle in the plane, positive outside of it",
        Primitive::Cylinder => "the distance of a point from the cylinder, positive outside of it",
        Primitive::Cone => "the distance of a point from the cone, positive outside of it",
        Primitive::Paraboloid => "the distance of a point from the paraboloid, positive on its convex side",
        Primitive::Torus => "the distance of a point from the torus, positive outside of the tube",
        Primitive::Polyline => "the distance of a point from the placed curve in the plane, positive outside of a closed one and to the left of an open one (u to the right, v up)",
        _ => "the distance of a point from the sphere, positive outside of it",
    }
}

/// The sign of a direction is not kept (`fid_fit::contract::normalize_direction`).
const SIGN: &str = "Only its direction counts, neither its length nor its sign";

/// The parameters of every fit command.
fn common_params() -> Vec<(&'static str, CValue)> {
    vec![
        (
            "element",
            obj([
                ("type", text("string")),
                ("pattern", text(ID_PATTERN)),
                ("x-ref", text("element")),
                ("description", text("The point set, with a current value in the active stage.")),
            ]),
        ),
        ("id", id("Imported ID of the new feature, kept unchanged; omit it to get a new UUIDv7.")),
        ("name", name_schema()),
        ("parent", id("Parent group UUID; the root group if omitted.")),
    ]
}

fn params_schema(c: &FitCommand) -> CValue {
    let mut p = common_params();
    if c.direction {
        let d = match c.primitive {
            Primitive::Plane => "Fixed normal [x, y, z]; only the offset is fitted.",
            _ => "Fixed direction [x, y, z]: the axis is held exactly there, and only its position is fitted.",
        };
        p.push(("direction", three(limited(ratio()), &format!("{d} {SIGN}: see the result."))));
    }
    if c.near() {
        let d = "About where the axis points, for example [0, 0, 1]; the axis is still fitted and can be up to 30 degrees from it. Few points, such as two rings of four, can lie on two cylinders: then the call is refused without it. Not with `direction`.";
        p.push(("near", three(limited(ratio()), d)));
    }
    if c.plane {
        let d = format!("Normal [x, y, z] of the projection plane. {SIGN}: see `frame` of the result.");
        p.push(("plane_normal", three(limited(ratio()), &d)));
        let d =
            "A point [x, y, z] of the projection plane, the origin of its coordinates; the feature lies in the plane through it. If omitted, the plane is at the height of the points: half way between the lowest and the highest along the normal.";
        p.push(("plane_point", three(limited(length()), d)));
    }
    if c.radius {
        p.push(("radius", saying(limited(length()), "Fixed radius, positive; fitted too if omitted.")));
    }
    let mut required = vec!["element", "name"];
    if c.plane {
        required.push("plane_normal");
    }
    for (name, schema, must) in more::params(c) {
        p.push((name, schema));
        if must {
            required.push(name);
        }
    }
    object(&required, p)
}

fn result_schema(c: &FitCommand) -> CValue {
    let p = c.primitive;
    // These are given in space, though they are fitted in a plane.
    let flat =
        c.plane && !matches!(p, Primitive::Ellipse | Primitive::Slot | Primitive::Rectangle | Primitive::Polyline);
    let (n, place) = if flat { (2.0, " Two coordinates in `frame`.") } else { (3.0, "") };
    let sign = "The last component of a size of at least 0.4375 is positive, whatever the side of the material.";
    let part = |key: &'static str| match key {
        "c" => coordinates(n, length(), &format!("Centre.{place}")),
        "a" | "b" => saying(length(), "Half the longer (a) or the shorter (b) axis."),
        "apex" if p == Primitive::Paraboloid => three(length(), "The vertex."),
        "apex" => three(length(), "The apex."),
        "focal" => saying(length(), "Distance of the focus from the vertex."),
        "half_angle" => saying(angle(), "Angle between the axis and the surface."),
        "d" if p == Primitive::Cone => three(ratio(), "Unit direction from the apex into the cone."),
        "d" if p == Primitive::Ellipse => three(ratio(), &format!("Unit direction of the longer axis. {sign}")),
        "d" if matches!(p, Primitive::Slot | Primitive::Rectangle) => {
            three(ratio(), &format!("Unit direction of the longer side. {sign}"))
        }
        "length" if p == Primitive::Slot => saying(length(), "Distance of the centres of the two ends."),
        "length" => saying(length(), "Length of the longer sides."),
        "width" => saying(length(), "Distance of the longer sides."),
        "d" => coordinates(n, ratio(), &format!("Unit direction. {sign}{place}")),
        "n" => three(ratio(), &format!("Unit normal. {sign}")),
        "p" => coordinates(n, length(), &format!("The point of it at the centroid of the points.{place}")),
        "r" => saying(length(), "Radius."),
        "major_r" => saying(length(), "Radius of the circle of tube centres."),
        "minor_r" => saying(length(), "Radius of the tube."),
        "control" => saying(
            obj([("type", text("array")), ("items", three(length(), "A control point."))]),
            "The control points in the direction of the points; the curve begins at the first and ends at the last.",
        ),
        "degree" => described("integer", "Degree of the curve."),
        "knots" => saying(
            obj([("type", text("array")), ("items", saying(ratio(), "A knot."))]),
            "All knots, `degree` + 1 of them at 0 and as many at 1.",
        ),
        "vertices" => saying(
            obj([("type", text("array")), ("items", three(length(), "A corner."))]),
            if c.chain() {
                "The polyline, vertex by vertex in the direction of the points."
            } else {
                "The placed curve, corner by corner; a closed one ends where it begins."
            },
        ),
        _ => obj([("type", text("string")), ("const", text(p.slug())), ("description", text("The kind of feature."))]),
    };
    let keys = feature_keys(p);
    let feature = object(&keys, keys.iter().map(|k| (*k, part(k))).collect());
    let diagnostics = match c.method {
        Method::LeastSquares => diagnostics_schema(cond(p)),
        _ => diagnostics_with(CONTACT_COND, &[StopReason::ClosedForm, StopReason::Exchange]),
    };
    let stats = if c.may_plane() {
        stats_schema("the distance of a point from the nearest place of the curve, never negative")
    } else {
        stats_schema(residual(p))
    };
    let mut members = vec![
        ("algorithm", described("string", "The algorithm ID.")),
        ("diagnostics", diagnostics),
        ("digest", digest("The digest of the stored value, residuals and parameters included.")),
        ("element", id("The new feature's ID.")),
        ("feature", feature),
        ("output_digest", digest("The digest of the exact result of the kernel.")),
        ("stats", stats),
        proof::schema(),
        proof::warnings_schema(),
    ];
    if c.plane || c.may_plane() {
        let frame = vec![
            ("origin", three(length(), "The point with the coordinates [0, 0].")),
            ("u", three(ratio(), "Unit vector of the first coordinate.")),
            ("v", three(ratio(), "Unit vector of the second coordinate.")),
        ];
        members.push(("frame", object(&["origin", "u", "v"], frame)));
        let off = vec![("max", saying(length(), "Largest distance.")), ("min", saying(length(), "Smallest distance."))];
        let d = "How far the points lie from the projection plane, positive on the side of u x v. The fit does not use these distances: when they differ by more than the points should, the plane does not suit them.";
        members.push(("off_plane", saying(object(&["max", "min"], off), d)));
    }
    members.extend(more::result(c));
    // Only when asked for.
    let required: Vec<&str> = members
        .iter()
        .map(|(k, _)| *k)
        .filter(|k| !matches!(*k, "axis_bound" | "warnings") && !(c.may_plane() && matches!(*k, "frame" | "off_plane")))
        .collect();
    object(&required, members)
}

/// What `cond` is for a fit of `p`.
pub fn cond(p: Primitive) -> &'static str {
    use Primitive as P;
    if matches!(
        p,
        P::Circle2
            | P::Circle3
            | P::Sphere
            | P::Ellipse
            | P::Cylinder
            | P::Cone
            | P::Torus
            | P::Paraboloid
            | P::Polyline
            | P::Spline
            | P::Slot
            | P::Rectangle
    ) {
        "Estimated condition number of the Jacobian at the end, in scaled coordinates. 1 is best and large is bad; above 1e8 the fit is refused."
    } else {
        "Ratio of the two spreads (second moments) of the points that decide the direction. 0 is best, and above 0.9 the fit is refused. It is 0 when no direction is fitted."
    }
}

/// What `cond` is for a zone or an envelope.
const CONTACT_COND: &str = "Estimated condition number of the equations of the deciding points; 0 when it was not computed, because the result has no certified equations. 1 is best and large is bad.";

/// An angle in radians.
pub fn angle() -> CValue {
    obj([("type", text("number")), ("x-quantity", text("angle")), ("x-unit", text("rad"))])
}

/// What the solver of a fit says; `cond` says what the number of that name is.
pub fn diagnostics_schema(cond: &str) -> CValue {
    let stops =
        [StopReason::ClosedForm, StopReason::ZeroResidual, StopReason::Gradient, StopReason::Step, StopReason::Cost];
    diagnostics_with(cond, &stops)
}

fn diagnostics_with(cond: &str, stops: &[StopReason]) -> CValue {
    let stops: Vec<&str> = stops.iter().map(|s| s.as_str()).collect();
    object(
        &["cond", "grad_norm", "iterations", "rank", "stop"],
        vec![
            ("cond", saying(ratio(), cond)),
            ("grad_norm", saying(ratio(), "Gradient left at the end, in scaled coordinates.")),
            ("iterations", described("integer", "Steps of the solver; 0 for a direct fit.")),
            ("rank", described("integer", "Number of quantities that were fitted.")),
            (
                "stop",
                obj([("type", text("string")), ("enum", strs(&stops)), ("description", text("Why the fit ended."))]),
            ),
        ],
    )
}

/// What the solver of any fit says.
pub(crate) fn diagnostics_all() -> CValue {
    let stops = [
        StopReason::ClosedForm,
        StopReason::ZeroResidual,
        StopReason::Gradient,
        StopReason::Step,
        StopReason::Cost,
        StopReason::Exchange,
    ];
    diagnostics_with("How well the points determine the result; see the command of the fit.", &stops)
}

/// The statistics of the residuals; `residual` says what one is.
pub fn stats_schema(residual: &str) -> CValue {
    object(
        &["max", "mean", "min", "n", "rms", "std_dev"],
        vec![
            ("max", saying(length(), &format!("Largest residual. A residual is {residual}."))),
            ("mean", saying(length(), "Mean residual, with the signs.")),
            ("min", saying(length(), &format!("Smallest residual. A residual is {residual}."))),
            ("n", described("integer", "Number of points.")),
            ("rms", saying(length(), "Root mean square of the residuals.")),
            ("std_dev", saying(length(), "Standard deviation of the residuals about their mean, with the divisor n.")),
        ],
    )
}

fn def(c: &FitCommand, row: &CommandRow) -> Result<CommandDef, DefError> {
    let (title, description) = words(c);
    // A tangential command has an algorithm for each variant.
    let algorithms: Vec<String> = if c.tangent() {
        let of = |v: &TanVariant| match c.primitive {
            Primitive::Plane => tan_plane::algorithm_id(*v),
            Primitive::Cylinder => tan_cyl::algorithm_id(*v),
            _ => tan_line::algorithm_id(*v),
        };
        TanVariant::ALL.iter().map(|v| of(v).to_string()).collect()
    } else {
        vec![row.algorithm.to_string()]
    };
    CommandDef::from_value(obj([
        ("id", text(row.command.name())),
        ("major", CValue::Num(f64::from(row.command.major()))),
        ("title", text(title)),
        ("description", text(description)),
        ("params_schema", params_schema(c)),
        ("result_schema", result_schema(c)),
        ("side_effect", text(row.side_effect.as_str())),
        ("mcp_projection", text("exposed")),
        ("determinism", text(row.determinism.as_str())),
        ("idempotency", text("none")),
        ("fs_effect", text("none")),
        ("undo", text("head_move")),
        ("preconditions", CValue::Arr(Vec::new())),
        ("effects", strs(&[FEATURE_FITTED])),
        ("algorithms", strs(&algorithms.iter().map(String::as_str).collect::<Vec<_>>())),
        ("exposure", strs(&["cli", "mcp"])),
        ("lifecycle", obj([("state", text("active")), ("since", text(LIFECYCLE_SINCE))])),
        ("human_only", CValue::Bool(false)),
        ("network", text("none")),
        ("web", text("available")),
        ("cli_bare", CValue::Bool(false)),
    ]))
}

/// A call of a command whose other parameters do not show how it is meant.
fn example(id: &str) -> Option<&'static str> {
    Some(match id {
        "fit.ls_torus" | "fit.ls_paraboloid" | "fit.mz_cone" => r#"{"element":"ELEMENT_ID","name":"Fit"}"#,
        "fit.ls_polyline" => r#"{"element":"ELEMENT_ID","name":"Outline","vertices":5}"#,
        "fit.ls_spline" => {
            r#"{"degree":3,"element":"ELEMENT_ID","knot_count":6,"knot_rule":"averaging","lambda":0,"name":"Curve","passes":10}"#
        }
        "fit.mz_ellipse" | "fit.mz_slot" => r#"{"element":"ELEMENT_ID","name":"Zone","plane_normal":[0,0,1]}"#,
        "fit.mz_rectangle" => r#"{"corner":"sharp","element":"ELEMENT_ID","name":"Zone","plane_normal":[0,0,1]}"#,
        "fit.mz_curve2d" => {
            r#"{"closed":true,"element":"ELEMENT_ID","gate":{"unit":"mm","value":"1"},"name":"Profile","nominal":"NOMINAL_ID","plane_normal":[0,0,1]}"#
        }
        "fit.select_points" => r#"{"element":"ELEMENT_ID","name":"Part of it","ranges":[[0,100]]}"#,
        _ => return None,
    })
}

/// The definitions of the fit commands, in the order of [`commands`], of `fit.reject_outliers@1`, and of
/// `fit.select_points@1`.
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    let bad = |e: String| DefError::BadAlgorithm(e);
    let mut rows = ls_lin::command_rows().map_err(|e| bad(e.to_string()))?;
    rows.extend(ls_rnd::command_rows().map_err(|e| bad(e.to_string()))?);
    rows.extend(more::rows().map_err(|e| bad(e.to_string()))?);
    let mut defs: Vec<CommandDef> = commands()
        .map(|c| {
            let (feature, method) = (c.feature(), c.method.slug());
            let row = rows.iter().find(|r| r.algorithm.feature == feature && r.algorithm.method == method);
            def(c, row.ok_or_else(|| bad(format!("no row for {method} {feature}")))?)
        })
        .collect::<Result<_, _>>()?;
    let algorithm = |c: &FitCommand| {
        let (feature, method) = (c.feature(), c.method.slug());
        rows.iter().find(|r| r.algorithm.feature == feature && r.algorithm.method == method)
    };
    let mut algorithms: Vec<String> = reject::fits().filter_map(algorithm).map(|r| r.algorithm.to_string()).collect();
    algorithms.extend(reject::policy_algorithms());
    defs.push(reject::def(&algorithms, common_params(), REJECT_SINCE)?);
    defs.push(crate::select::command_def()?);
    let told = |def: CommandDef| match example(&def.id) {
        Some(call) => def.with_example(call),
        None => Ok(def),
    };
    defs.into_iter().map(|def| told(fid_registry::say_units(def))).collect()
}
