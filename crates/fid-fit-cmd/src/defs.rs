//! The registry definitions of the fit commands. What the kernel's data rows say is taken from them
//! (`fid_fit::contract::CommandRow`): the command ID, the algorithm ID, the side-effect class and the
//! determinism class. The rest, a title and a description among it, is here, since a row has none.

use fid_canon::CValue;
use fid_fit::contract::CommandRow;
use fid_fit::{ls_lin, ls_rnd};
use fid_project::container::ID_PATTERN;
use fid_registry::{CommandDef, DefError};

use crate::{obj, text, FitCommand, FEATURE_FITTED, FITS};

const LIFECYCLE_SINCE: &str = "2026-12-15";

fn strs(items: &[&str]) -> CValue {
    CValue::Arr(items.iter().map(|s| text(s)).collect())
}

fn object(required: &[&str], properties: Vec<(&str, CValue)>) -> CValue {
    obj([
        ("type", text("object")),
        ("additionalProperties", CValue::Bool(false)),
        ("required", strs(required)),
        ("properties", CValue::Obj(properties.into_iter().map(|(k, v)| (k.to_string(), v)).collect())),
    ])
}

fn described(ty: &str, d: &str) -> CValue {
    obj([("type", text(ty)), ("description", text(d))])
}

fn id(d: &str) -> CValue {
    obj([("type", text("string")), ("pattern", text(ID_PATTERN)), ("description", text(d))])
}

fn length() -> CValue {
    obj([("type", text("number")), ("x-quantity", text("length")), ("x-unit", text("m"))])
}

fn ratio() -> CValue {
    obj([("type", text("number")), ("x-quantity", text("dimensionless")), ("x-unit", text("1"))])
}

/// `schema` with a description.
fn saying(schema: CValue, d: &str) -> CValue {
    match schema {
        CValue::Obj(mut o) => {
            o.insert("description".to_string(), text(d));
            CValue::Obj(o)
        }
        other => other,
    }
}

fn three(items: CValue, d: &str) -> CValue {
    coordinates(3.0, items, d)
}

/// At least `fewest` coordinates, and three at most.
fn coordinates(fewest: f64, items: CValue, d: &str) -> CValue {
    obj([
        ("type", text("array")),
        ("items", items),
        ("minItems", CValue::Num(fewest)),
        ("maxItems", CValue::Num(3.0)),
        ("description", text(d)),
    ])
}

/// What a command is called, and what it says about itself.
fn words(c: &FitCommand) -> (&'static str, &'static str) {
    use fid_fit::contract::Primitive as P;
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

fn params_schema(c: &FitCommand) -> CValue {
    let mut p = vec![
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
        (
            "name",
            obj([
                ("type", text("string")),
                ("x-untrusted", CValue::Bool(true)),
                (
                    "description",
                    text("Untrusted name, 0 to 256 characters, no control or bidi control, NFC (else validation/name). Need not be unique."),
                ),
            ]),
        ),
        ("parent", id("Parent group UUID; the root group if omitted.")),
    ];
    if c.direction {
        let d = match c.primitive {
            fid_fit::contract::Primitive::Plane => "Fixed normal [x, y, z] of any length; only the offset is fitted.",
            _ => "Fixed direction [x, y, z] of any length; only the position is fitted.",
        };
        p.push(("direction", three(ratio(), d)));
    }
    if c.plane {
        p.push(("plane_normal", three(ratio(), "Normal [x, y, z] of the projection plane; z if omitted.")));
        p.push(("plane_point", three(length(), "A point [x, y, z] of the projection plane; the origin if omitted.")));
    }
    if c.radius {
        p.push(("radius", saying(length(), "Fixed radius; fitted too if omitted.")));
    }
    object(&["element", "name"], p)
}

fn result_schema(c: &FitCommand) -> CValue {
    let feature = object(
        &["kind"],
        vec![
            ("c", coordinates(2.0, length(), "Centre; two coordinates in `frame` if there is one.")),
            ("d", coordinates(2.0, ratio(), "Unit direction; two coordinates in `frame` if there is one.")),
            ("kind", described("string", "The kind of feature.")),
            ("n", three(ratio(), "Unit normal.")),
            ("p", coordinates(2.0, length(), "A point on it; two coordinates in `frame` if there is one.")),
            ("r", saying(length(), "Radius.")),
        ],
    );
    let diagnostics = object(
        &["cond", "grad_norm", "iterations", "rank", "stop"],
        vec![
            ("cond", saying(ratio(), "Condition of the fit in scaled coordinates.")),
            ("grad_norm", saying(ratio(), "Gradient left at the end, in scaled coordinates.")),
            ("iterations", described("integer", "Steps of the solver; 0 for a direct fit.")),
            ("rank", described("integer", "Rank of the fit.")),
            ("stop", described("string", "Why the fit ended.")),
        ],
    );
    let stats = object(
        &["max", "mean", "min", "n", "rms", "std_dev"],
        vec![
            ("max", saying(length(), "Largest residual, with its sign.")),
            ("mean", saying(length(), "Mean residual.")),
            ("min", saying(length(), "Smallest residual, with its sign.")),
            ("n", described("integer", "Number of points.")),
            ("rms", saying(length(), "Root mean square of the residuals.")),
            ("std_dev", saying(length(), "Standard deviation of the residuals.")),
        ],
    );
    let mut members = vec![
        ("algorithm", described("string", "The algorithm ID.")),
        ("diagnostics", diagnostics),
        ("digest", described("string", "The digest of the stored value, residuals and parameters included.")),
        ("element", id("The new feature's ID.")),
        ("feature", feature),
        ("output_digest", described("string", "The digest of the exact result of the kernel.")),
        ("stats", stats),
    ];
    if c.plane {
        let frame = vec![
            ("origin", three(length(), "The point with the coordinates [0, 0].")),
            ("u", three(ratio(), "Unit vector of the first coordinate.")),
            ("v", three(ratio(), "Unit vector of the second coordinate.")),
        ];
        members.push(("frame", object(&["origin", "u", "v"], frame)));
    }
    let required: Vec<&str> = members.iter().map(|(k, _)| *k).collect();
    object(&required, members)
}

fn def(c: &FitCommand, row: &CommandRow) -> Result<CommandDef, DefError> {
    let (title, description) = words(c);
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
        ("algorithms", strs(&[&row.algorithm.to_string()])),
        ("exposure", strs(&["cli", "mcp"])),
        ("lifecycle", obj([("state", text("active")), ("since", text(LIFECYCLE_SINCE))])),
        ("human_only", CValue::Bool(false)),
        ("network", text("none")),
        ("web", text("available")),
        ("cli_bare", CValue::Bool(false)),
    ]))
}

/// The definitions of the fit commands, in the order of [`FITS`].
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    let bad = |e: String| DefError::BadAlgorithm(e);
    let mut rows = ls_lin::command_rows().map_err(|e| bad(e.to_string()))?;
    rows.extend(ls_rnd::command_rows().map_err(|e| bad(e.to_string()))?);
    FITS.iter()
        .map(|c| {
            let row = rows.iter().find(|r| r.algorithm.feature == c.primitive.slug());
            def(c, row.ok_or_else(|| bad(format!("no row for {}", c.primitive.slug())))?)
        })
        .collect()
}
