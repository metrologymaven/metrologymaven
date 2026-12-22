//! Single hits return model coordinates. Lasso previews also return the lossless GEO query.
use crate::{
    inbox::{hash, obj, record, s, text},
    interaction::{array, array_input, command, params, told},
};
use fid_canon::CValue as V;
use fid_registry::{CommandDef, DefError};
use fid_types::SideEffect;
const POLYGON: &str =
    "Points as [x, y] in pixels from the top left of the viewport: 3 or more corners of a polygon, 2 opposite \
    corners of a rectangle, or 1 to 64 centres of a brush.";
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
            ("x", told("Pixel column in the viewport. 0 is at the left.", integer())),
            ("y", told("Pixel row in the viewport. 0 is at the top.", integer())),
            ("neighbourhood", text(4, "One or Five.")),
            ("snap", text(4, "None.")),
        ],
        &["view", "x", "y"],
    );
    let selection = params(
        [
            ("entity", id()),
            ("domain", text(16, "GEO index domain.")),
            ("count", integer()),
            ("digest", hash()),
            ("indices", array(integer(), 1_000_000)),
        ],
        &["entity", "domain", "count", "digest"],
    );
    let bits = || obj([("type", s("string")), ("pattern", s("^0x[0-9a-f]{16}$")), ("maxLength", V::Num(18.))]);
    let camera = params(
        [
            ("projection", text(16, "Perspective or ortho.")),
            ("aspect", bits()),
            ("near", bits()),
            ("far", bits()),
            ("height", bits()),
            ("fov_y", bits()),
            ("view_r", array(array(bits(), 3), 3)),
            ("view_t", array(bits(), 3)),
            ("viewport", array(integer(), 2)),
        ],
        &["projection", "aspect", "near", "far", "view_r", "view_t", "viewport"],
    );
    let query = params(
        [
            ("camera", camera),
            (
                "polygons",
                array(
                    params(
                        [("pixels", array(array(bits(), 2), 4096)), ("occluders", array(id(), 100_000))],
                        &["pixels"],
                    ),
                    64,
                ),
            ),
            ("mode", text(7, "through or visible.")),
            ("depth_tol", bits()),
            ("targets", array(id(), 100_000)),
        ],
        &["camera", "polygons", "mode", "targets"],
    );
    let lasso = params(
        [
            ("view", view()),
            ("polygon", told(POLYGON, array_input(array(num(), 2), 4096, "json_file"))),
            ("mode", text(7, "through or visible.")),
            (
                "targets",
                told(
                    "Entities to select from, each by its UUID. Default: every entity that the view shows.",
                    array_input(id(), 100_000, "csv"),
                ),
            ),
            ("shape", text(9, "polygon, rectangle or brush.")),
            (
                "radius",
                told("Radius of the brush in pixels, above 0. A brush needs it; other shapes ignore it.", num()),
            ),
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
            record([("query", query), ("results", array(selection, 100_000))]),
        )?,
    ])
}
