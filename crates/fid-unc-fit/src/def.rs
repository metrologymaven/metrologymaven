//! The definitions of the commands.

use fid_canon::CValue;
use fid_fit_cmd::defs::{angle, described, digest, id, length, object, ratio, saying, strs, MAX_GIVEN};
use fid_fit_cmd::{num, obj, text};
use fid_registry::{CommandDef, DefError};

fn bounded(schema: CValue, [low, high]: [f64; 2]) -> CValue {
    match schema {
        CValue::Obj(mut o) => {
            o.insert("minimum".to_owned(), num(low));
            o.insert("maximum".to_owned(), num(high));
            CValue::Obj(o)
        }
        other => other,
    }
}

/// A standard uncertainty in metres. Zero is refused by the handler, which says why.
fn uncertainty(d: &str) -> CValue {
    bounded(saying(length(), d), [0.0, MAX_GIVEN])
}

/// A standard uncertainty in radians, at most one.
fn tilt(d: &str) -> CValue {
    bounded(saying(angle(), d), [0.0, 1.0])
}

fn matching(pattern: &str, d: &str) -> CValue {
    obj([("type", text("string")), ("pattern", text(pattern)), ("description", text(d))])
}

fn list(d: &str) -> CValue {
    let item = obj([("type", text("string"))]);
    obj([("type", text("array")), ("items", item), ("description", text(d))])
}

fn params_schema() -> CValue {
    object(
        &["element", "name", "u_point"],
        vec![
            ("element", id("The fitted circle.")),
            ("name", matching("^[a-z0-9][a-z0-9-]{0,63}$", "The name of the new model, for example bore-ls.")),
            ("semver", matching("^[0-9]{1,9}\\.[0-9]{1,9}\\.[0-9]{1,9}$", "The version of the new model, 1.0.0 if left out. A changed model needs a new one.")),
            ("u_common", uncertainty("The standard uncertainty of an error that all points share, outwards or inwards for all of them, for example from the calibration of the stylus. Left out if there is none.")),
            ("u_point", uncertainty("The standard uncertainty of one measured point along the radius, without the part that all points share. Not an expanded uncertainty and not a permissible error of a length.")),
        ],
    )
}

fn result_schema() -> CValue {
    object(
        &[
            "assumptions",
            "doubts",
            "factor",
            "interpretation",
            "largest_gap",
            "map",
            "model",
            "model_digest",
            "points",
            "reference",
            "u_diameter",
        ],
        vec![
            ("assumptions", list("What the model takes for granted. Read it before you use the model.")),
            ("doubts", list("What speaks against the given uncertainty.")),
            ("factor", saying(ratio(), "The standard uncertainty of the diameter over that of a point, for independent errors. It is large if the points cover a small part of the circle.")),
            ("interpretation", described("string", "provisional: no uncertainty expert has reviewed these rules.")),
            ("largest_gap", saying(angle(), "The largest angle between neighbouring points, seen from the centre.")),
            ("map", list("What to give unc.bind_model@1 as map: the diameter is the measured value.")),
            ("model", described("string", "The text of the model, for unc.create_model@1.")),
            ("model_digest", digest("SHA-256 of the model.")),
            ("out_of_plane", saying(length(), "How far the points lie from the plane of the circle, as a standard deviation. Missing with three points.")),
            ("points", described("integer", "How many points the circle was fitted to.")),
            ("reference", described("string", "What to give unc.bind_model@1 as model, once it is stored.")),
            ("scatter", saying(length(), "How far the points scatter about the circle, as a standard deviation. Missing with three points.")),
            ("u_diameter", saying(length(), "The standard uncertainty of the diameter from this model.")),
        ],
    )
}

/// The parameters that both commands for two features have.
fn pair_params(own: Vec<(&'static str, CValue)>, required: &[&'static str]) -> CValue {
    let mut all = vec![
        ("correlation", bounded(saying(ratio(), "The correlation between the errors of the two features, along the line between them or in the plane of the angle: 0 if they share nothing, close to 1 if they share nearly everything, for example the same setup and frame. The project does not know it, so there is no default."), [-1.0, 1.0])),
        ("first", id("The one feature.")),
        ("name", matching("^[a-z0-9][a-z0-9-]{0,63}$", "The name of the new model, for example hole-distance.")),
        ("second", id("The other feature.")),
        ("semver", matching("^[0-9]{1,9}\\.[0-9]{1,9}\\.[0-9]{1,9}$", "The version of the new model, 1.0.0 if left out. A changed model needs a new one.")),
    ];
    all.extend(own);
    all.sort_by_key(|(key, _)| *key);
    // The correlation is checked by the handler, which says what it depends on.
    object(&[&["first", "name", "second"], required].concat(), all)
}

fn pair_result(own: Vec<(&'static str, CValue)>, required: &[&'static str]) -> CValue {
    let mut all = vec![
        ("assumptions", list("What the model takes for granted. Read it before you use the model.")),
        ("doubts", list("What speaks against what was stated.")),
        ("interpretation", described("string", "provisional: no uncertainty expert has reviewed these rules.")),
        ("map", list("What to give unc.bind_model@1 as map: the distance or the angle is the measured value.")),
        ("model", described("string", "The text of the model, for unc.create_model@1.")),
        ("model_digest", digest("SHA-256 of the model.")),
        ("reference", described("string", "What to give unc.bind_model@1 as model, once it is stored.")),
    ];
    let mut keys: Vec<&str> = all.iter().map(|(key, _)| *key).chain(required.iter().copied()).collect();
    all.extend(own);
    all.sort_by_key(|(key, _)| *key);
    keys.sort_unstable();
    object(&keys, all)
}

fn distance_params() -> CValue {
    let own = vec![
        ("tilt", tilt("The standard uncertainty of the direction of the plane, the second one of two. Needed if the plane is used away from the centre of its points.")),
        ("u_first", uncertainty("The standard uncertainty of the first feature: of the position of a point or centre in any one direction, or of the height of a plane at the centre of its points.")),
        ("u_second", uncertainty("The same of the second feature.")),
    ];
    pair_params(own, &["u_first", "u_second"])
}

fn distance_result() -> CValue {
    let own = vec![
        ("distance", saying(length(), "The distance between the two features in the project. Compare it with the measured value that the model is bound to.")),
        ("lever", saying(length(), "How far from the centre of its points the plane is used. Missing without a plane.")),
        ("u_distance", saying(length(), "The standard uncertainty of the distance from this model.")),
    ];
    pair_result(own, &["distance", "u_distance"])
}

fn angle_params() -> CValue {
    let own = vec![
        (
            "tilt_first",
            tilt("The standard uncertainty of the direction of the first feature, in any one plane through it."),
        ),
        ("tilt_second", tilt("The same of the second feature.")),
    ];
    pair_params(own, &["tilt_first", "tilt_second"])
}

fn angle_result() -> CValue {
    let own = vec![
        ("angle", saying(angle(), "The angle between the two features in the project, 0 to 90 degrees. Compare it with the measured value that the model is bound to.")),
        ("u_angle", saying(angle(), "The standard uncertainty of the angle from this model.")),
    ];
    pair_result(own, &["angle", "u_angle"])
}

/// The definitions of the commands.
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    [
        command(
            "unc.derive_circle_model",
            "Make the uncertainty model of a fitted circle",
            "Makes the Uncertainty Model of the diameter of a least-squares circle of the project from the points it was fitted to and the standard uncertainty of one point. Returns the text of the model and how to bind it. Nothing is stored. The answer says what is assumed, first of all that the errors of the points are independent.",
            params_schema(),
            result_schema(),
        ),
        command(
            "unc.derive_distance_model",
            "Make the uncertainty model of a distance",
            "Makes the Uncertainty Model of the distance between two features of the project from the standard uncertainty of each and the correlation of their errors, which has to be stated. The features are fitted points, centres of circles and spheres, and least-squares planes. Returns the text of the model and how to bind it. Nothing is stored. A distance close to zero is refused.",
            distance_params(),
            distance_result(),
        ),
        command(
            "unc.derive_angle_model",
            "Make the uncertainty model of an angle",
            "Makes the Uncertainty Model of the angle between two planes, lines or cylinders of the project from the standard uncertainty of each direction and the correlation of their errors, which has to be stated. Returns the text of the model and how to bind it. Nothing is stored. Nearly parallel features are refused.",
            angle_params(),
            angle_result(),
        ),
    ]
    .into_iter()
    .collect()
}

fn command(id: &str, title: &str, description: &str, params: CValue, result: CValue) -> Result<CommandDef, DefError> {
    CommandDef::from_value(obj([
        ("id", text(id)),
        ("major", num(1.0)),
        ("title", text(title)),
        ("description", text(description)),
        ("params_schema", params),
        ("result_schema", result),
        ("side_effect", text("R1")),
        ("mcp_projection", text("exposed")),
        ("determinism", text("D0")),
        ("idempotency", text("natural")),
        ("fs_effect", text("none")),
        ("undo", text("not_undoable")),
        ("preconditions", CValue::Arr(Vec::new())),
        ("effects", CValue::Arr(Vec::new())),
        ("algorithms", CValue::Arr(Vec::new())),
        ("exposure", strs(&["cli", "mcp"])),
        ("lifecycle", obj([("state", text("active")), ("since", text("2026-12-22"))])),
        ("human_only", CValue::Bool(false)),
        ("network", text("none")),
        ("web", text("available")),
        ("cli_bare", CValue::Bool(false)),
    ]))
}
