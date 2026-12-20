//! CPU-resolved picks. Screen arguments are deliberately absent from the result.
use crate::{
    inbox::{hash, obj, record, s, text},
    interaction::{array, command, params},
};
use fid_canon::CValue as V;
use fid_registry::{CommandDef, DefError};
use fid_types::SideEffect;
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    let integer = || obj([("type", s("integer")), ("minimum", V::Num(0.)), ("maximum", V::Num(u32::MAX as f64))]);
    let num = || obj([("type", s("number")), ("x-quantity", s("dimensionless")), ("x-unit", s("1"))]);
    let length = || obj([("type", s("number")), ("x-quantity", s("length")), ("x-unit", s("m"))]);
    let view = || text(128, "Saved view or viewport ID.");
    let id = || text(36, "Document entity UUID.");
    let hit =
        params([("entity", id()), ("sub", integer()), ("point_m", array(length(), 3)), ("uv", array(num(), 2))], &[]);
    let point = params(
        [
            ("view", view()),
            ("x", integer()),
            ("y", integer()),
            ("neighbourhood", text(4, "One or Five.")),
            ("snap", text(4, "None.")),
        ],
        &["view", "x", "y"],
    );
    let selection = params(
        [("entity", id()), ("count", integer()), ("digest", hash()), ("indices", array(integer(), 1_000_000))],
        &["entity", "count", "digest"],
    );
    let lasso = params(
        [
            ("view", view()),
            ("polygon", array(array(num(), 2), 4096)),
            ("mode", text(7, "through or visible.")),
            ("targets", array(id(), 100_000)),
            ("shape", text(9, "polygon, rectangle or brush.")),
            ("radius", num()),
        ],
        &["view", "polygon", "mode"],
    );
    Ok(vec![
        command(
            "view.pick_point",
            "Pick a point",
            "Refine a viewport candidate on the CPU against document geometry.",
            SideEffect::R1,
            point,
            hit,
        )?,
        command(
            "view.resolve_lasso",
            "Resolve lasso selection",
            "Preview selection membership using CPU geometry and depth.",
            SideEffect::R1,
            lasso,
            record([("targets", array(selection, 100_000))]),
        )?,
    ])
}
