//! The definition of `unc.derive_circle_model@1`.

use fid_canon::CValue;
use fid_fit_cmd::defs::{angle, described, digest, id, length, object, ratio, saying, strs, MAX_GIVEN};
use fid_fit_cmd::{num, obj, text};
use fid_registry::{CommandDef, DefError};

/// A standard uncertainty in metres. Zero is refused by the handler, which says why.
fn uncertainty(d: &str) -> CValue {
    match saying(length(), d) {
        CValue::Obj(mut o) => {
            o.insert("minimum".to_owned(), num(0.0));
            o.insert("maximum".to_owned(), num(MAX_GIVEN));
            CValue::Obj(o)
        }
        other => other,
    }
}

fn matching(pattern: &str, d: &str) -> CValue {
    obj([("type", text("string")), ("pattern", text(pattern)), ("description", text(d))])
}

fn list(d: &str) -> CValue {
    let item = obj([("type", text("string"))]);
    obj([("type", text("array")), ("items", item), ("description", text(d))])
}

fn params_schema() -> CValue {
    // A first call, for the help. The words in capitals stand for the caller's own values.
    let u_point = obj([("unit", text("mm")), ("value", text("0.005"))]);
    let example = obj([("element", text("CIRCLE_ID")), ("name", text("bore-ls")), ("u_point", u_point)]);
    let mut schema = object(
        &["element", "name", "u_point"],
        vec![
            ("element", id("The fitted circle.")),
            ("name", matching("^[a-z0-9][a-z0-9-]{0,63}$", "The name of the new model, for example bore-ls.")),
            ("semver", matching("^[0-9]{1,9}\\.[0-9]{1,9}\\.[0-9]{1,9}$", "The version of the new model, 1.0.0 if left out. A changed model needs a new one.")),
            ("u_common", uncertainty("The standard uncertainty of an error that all points share, outwards or inwards for all of them, for example from the calibration of the stylus. Left out if there is none.")),
            ("u_point", uncertainty("The standard uncertainty of one measured point along the radius, without the part that all points share. Not an expanded uncertainty and not a permissible error of a length.")),
        ],
    );
    if let CValue::Obj(o) = &mut schema {
        o.insert("examples".to_owned(), CValue::Arr(vec![example]));
    }
    schema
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

/// The definition of the command.
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    CommandDef::from_value(obj([
        ("id", text("unc.derive_circle_model")),
        ("major", num(1.0)),
        ("title", text("Make the uncertainty model of a fitted circle")),
        (
            "description",
            text("Makes the Uncertainty Model of the diameter of a least-squares circle of the project from the points it was fitted to and the standard uncertainty of one point. Returns the text of the model and how to bind it. Nothing is stored. The answer says what is assumed, first of all that the errors of the points are independent."),
        ),
        ("params_schema", params_schema()),
        ("result_schema", result_schema()),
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
    .map(|def| vec![def])
}
