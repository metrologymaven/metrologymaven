//! Single hits return model coordinates. Lasso previews also return the lossless GEO query.
use crate::{
    inbox::{hash, obj, record, s, text},
    interaction::{array, array_input, command, params, told},
};
use fid_canon::CValue as V;
use fid_registry::{CommandDef, DefError};
use fid_types::SideEffect;
use std::collections::BTreeMap;
const POLYGON: &str =
    "Points as [x, y] in pixels from the top left of the viewport: 3 or more corners of a polygon, 2 opposite \
    corners of a rectangle, or 1 to 64 centres of a brush.";
/// The answer of `view.get_readout@1`.
fn readout_schema() -> V {
    let length_of = |what: &str| {
        let members = [
            ("value", "The number as the kernel writes it."),
            ("unit", "Its unit."),
            ("formatter_id", "The formatter that wrote it."),
            ("provenance", "Where the number comes from."),
        ];
        told(what, record(members.map(|(name, what)| (name, text(128, what)))))
    };
    let written = |more: &[&str]| {
        let mut fields = BTreeMap::new();
        if !more.is_empty() {
            fields.insert("lower".into(), length_of("The lower limit, if there is one."));
            fields.insert("upper".into(), length_of("The upper limit, if there is one."));
        }
        for (name, what) in [
            ("value", "The number as the kernel writes it."),
            ("unit", "Its unit."),
            ("formatter_id", "The formatter that wrote it."),
            ("provenance", "Where the number comes from."),
            ("status", "VALID, NO_MATCH or EXCLUDED."),
            ("field", "UUID of the deviation field."),
            ("field_digest", "Digest of the field."),
            ("against_limits", "INSIDE or OUTSIDE the limits, NO_LIMITS or NO_VALUE. The uncertainty is not in it."),
        ] {
            if more.contains(&name) || !matches!(name, "status" | "field" | "field_digest" | "against_limits") {
                fields.insert(name.to_string(), text(128, what));
            }
        }
        let required = if more.is_empty() { &["value", "unit", "formatter_id", "provenance"][..] } else { more };
        obj([
            ("type", s("object")),
            ("additionalProperties", V::Bool(false)),
            ("required", crate::inbox::strings(required.iter().copied())),
            ("properties", V::Obj(fields)),
        ])
    };
    let number = || obj([("type", s("number")), ("x-quantity", s("length")), ("x-unit", s("m"))]);
    let flag = |what: &str| told(what, obj([("type", s("boolean"))]));
    let count = obj([("type", s("integer")), ("minimum", V::Num(0.)), ("maximum", V::Num(f64::from(u32::MAX)))]);
    params(
        [
            ("entity", text(36, "UUID of the element.")),
            (
                "name",
                record([
                    ("text", text(65_536, "Name of the element.")),
                    ("untrusted", flag("Always true: the name can come from a file.")),
                ]),
            ),
            ("kind", text(64, "Type of the element.")),
            ("frame", text(36, "The frame of the coordinates, or none.")),
            ("index", told("The vertex or point that was read.", count)),
            ("sample_m", told("Its place in the frame of its file, metres.", array(number(), 3))),
            ("coords", told("The place in the frame: x, y, z.", array(written(&[]), 3))),
            (
                "deviation",
                told(
                    "The deviation of record. Without a value the status says why.",
                    written(&["status", "field", "field_digest", "against_limits"]),
                ),
            ),
            ("nearest_vertex", flag("The deviation is that of the nearest vertex and not of the place itself.")),
            ("formatter_id", text(32, "The formatter of all lengths.")),
        ],
        &["entity", "name", "kind", "frame", "index", "sample_m", "coords", "nearest_vertex", "formatter_id"],
    )
}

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
    let point_m = array_input(length(), 3, "csv");
    let mut place = params(
        [
            ("entity", text(36, "UUID of the element.")),
            ("index", told("Number of a vertex of the mesh or of a point of the cloud, from 0. Give this or point_m.", integer())),
            ("point_m", told("A place on the element as x, y, z in metres, in the frame of its file. Give this or index.", point_m)),
            ("frame", text(36, "UUID of the alignment or frame that the coordinates are given in, or none for that of the file. Default: the active alignment, if there is one.")),
            ("field", text(36, "UUID of the deviation field to read. Default: the one whose colours the element shows.")),
            ("unit", told("Unit of the lengths in the answer. Default: mm.", obj([("type", s("string")), ("enum", crate::inbox::strings(["mm", "um", "in", "m"]))]))),
        ],
        &["entity"],
    );
    if let V::Obj(place) = &mut place {
        let example = obj([("entity", s("7cfc1252-c8cb-5f42-8aa7-d03100cbc09b")), ("index", V::Num(4321.))]);
        place.insert("examples".into(), V::Arr(vec![example]));
    }
    Ok(vec![
        command(
            "view.get_readout",
            "Read what is at a place",
            "The name and type of an element, the coordinates of a place on it, and the deviation of record there, as the kernel writes them. On a mesh the deviation is that of the nearest vertex, which the answer says.",
            SideEffect::R0,
            place,
            readout_schema(),
        )?,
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
