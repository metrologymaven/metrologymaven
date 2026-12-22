//! Declarations of the commands that change what one viewport shows (`VIZ.VIEW.VISIB.CMD`,
//! `VIZ.VIEW.TRANSP`, `VIZ.VIEW.CLIP`).
//! Each is journaled as one `ViewportStateSet` event with the resulting view state.
use crate::inbox::{hash, obj, s, strings, text};
use crate::interaction::{array_input, command, params};
use fid_canon::CValue as V;
use fid_registry::{CommandDef, DefError};
use fid_types::SideEffect;

/// The event of every command here.
pub const STATE_EVENT: &str = "ViewportStateSet";

fn choice(values: &[&str], description: &str) -> V {
    obj([("type", s("string")), ("enum", strings(values.iter().copied())), ("description", s(description))])
}
fn flag(description: &str) -> V {
    obj([("type", s("boolean")), ("description", s(description))])
}
fn number(description: &str) -> V {
    obj([
        ("type", s("integer")),
        ("minimum", V::Num(0.)),
        ("maximum", V::Num(f64::from(u32::MAX))),
        ("description", s(description)),
    ])
}
/// A record whose optional members may be missing.
fn result<const N: usize>(fields: [(&str, V); N], required: &[&str]) -> V {
    params(fields, required)
}
/// A W2 command whose event is [`STATE_EVENT`].
fn edit(id: &str, title: &str, description: &str, args: V, out: V) -> Result<CommandDef, DefError> {
    let mut def = command(id, title, description, SideEffect::W2, args, out)?.to_value();
    if let V::Obj(o) = &mut def {
        o.insert("effects".into(), strings([STATE_EVENT]));
    }
    CommandDef::from_value(def)
}

fn set_visibility() -> Result<CommandDef, DefError> {
    let ops = [
        "show",
        "hide",
        "isolate",
        "show-only",
        "show-all",
        "add-filter",
        "remove-filter",
        "set-layer",
        "toggle-layer",
    ];
    let args = params(
        [
            ("viewport", text(64, "Viewport ID.")),
            ("op", choice(&ops, "What to do.")),
            (
                "entities",
                entities(
                    "IDs of the entities to show, hide or isolate, or to put into a layer, with commas between them.",
                ),
            ),
            ("query", text(65_536, "Entity query, for example: type = mesh and status = stale.")),
            ("action", choice(&["show", "hide", "only"], "What a new filter does with the entities it matches.")),
            ("id", number("Filter or layer ID.")),
            ("name", text(128, "Layer name (untrusted text).")),
            ("visible", flag("Whether the layer is shown. Default: true.")),
        ],
        &["viewport", "op"],
    );
    edit(
        "view.set_visibility",
        "Set what a viewport shows",
        "Show, hide or isolate entities, filter them by a query, or group them in layers, in one viewport.",
        args,
        result(
            [
                ("view_state_digest", hash()),
                ("visible_count", number("Entities that the viewport shows.")),
                ("id", number("ID of the filter or layer that was added or changed.")),
            ],
            &["view_state_digest", "visible_count"],
        ),
    )
}

/// A list of entities, with what the call does with them.
fn entities(description: &str) -> V {
    let mut list = array_input(text(36, "Entity UUID."), 10_000, "csv");
    if let V::Obj(fields) = &mut list {
        fields.insert("description".into(), V::Str(description.into()));
    }
    list
}

fn set_transparency() -> Result<CommandDef, DefError> {
    let args = params(
        [
            ("viewport", text(64, "Viewport ID.")),
            (
                "entities",
                entities("IDs of the entities that get the opacity, with commas between them. Or give a query."),
            ),
            ("query", text(65_536, "Entity query in place of a list, for example: type = mesh.")),
            ("opacity", text(8, "Decimal from 0 to 1 with at most 3 decimals. 1 is opaque.")),
        ],
        &["viewport", "opacity"],
    );
    edit(
        "view.set_transparency",
        "Set transparency",
        "Set the opacity of entities, named by ID or by a query, in one viewport.",
        args,
        result([("view_state_digest", hash())], &["view_state_digest"]),
    )
}

fn set_clip() -> Result<CommandDef, DefError> {
    let args = params(
        [
            ("viewport", text(64, "Viewport ID.")),
            ("op", choice(&["add", "replace", "remove", "clear"], "What to do.")),
            ("id", number("Number of the clip to replace or remove.")),
            ("shape", choice(&["plane", "box"], "A plane hides one side, a box hides its outside.")),
            ("point", text(128, "A point of the plane in metres: x,y,z.")),
            ("normal", text(128, "Direction of the side of the plane that stays: x,y,z.")),
            ("centre", text(128, "Centre of the box in metres: x,y,z.")),
            ("half", text(128, "Half sizes of the box in metres: x,y,z.")),
            ("rotation", text(128, "Rotation of the box as a quaternion x,y,z,w. Default: 0,0,0,1.")),
        ],
        &["viewport", "op"],
    );
    edit(
        "view.set_clip",
        "Clip a viewport",
        "Hide what lies beyond a plane or outside a box in one viewport. A display setting, not a section.",
        args,
        result(
            [("view_state_digest", hash()), ("clip_id", number("The clip that was added, replaced or removed."))],
            &["view_state_digest"],
        ),
    )
}

pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    Ok(vec![set_clip()?, set_transparency()?, set_visibility()?])
}
