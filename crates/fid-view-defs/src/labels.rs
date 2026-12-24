//! The commands of the labels in a view (`VIZ.OVERLAY.LABEL.MODEL`, `VIZ.OVERLAY.LABEL.LAYOUT`).
use fid_canon::CValue;
use fid_registry::{CommandDef, DefError};

/// Registry command names (major 1).
pub const ADD_LABEL: &str = "view.add_label";
pub const EDIT_LABEL: &str = "view.edit_label";
pub const REMOVE_LABEL: &str = "view.remove_label";
pub const LAYOUT_LABELS: &str = "view.layout_labels";

/// Journal event types emitted by the four commands.
pub const LABEL_ADDED: &str = "LabelAdded";
pub const LABEL_EDITED: &str = "LabelEdited";
pub const LABEL_REMOVED: &str = "LabelRemoved";
pub const LABELS_LAID_OUT: &str = "LabelsLaidOut";

const LIFECYCLE_SINCE: &str = "2026-11-22";
const ID_PATTERN: &str = "^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$";

fn text(s: &str) -> CValue {
    CValue::Str(s.to_string())
}

fn strs(items: &[&str]) -> CValue {
    CValue::Arr(items.iter().map(|s| text(s)).collect())
}

fn obj<const N: usize>(fields: [(&str, CValue); N]) -> CValue {
    CValue::Obj(fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

/// Width or height of the picture that the places are for.
fn pixels(description: &str) -> CValue {
    obj([
        ("type", text("integer")),
        ("minimum", CValue::Num(1.)),
        ("maximum", CValue::Num(8192.)),
        ("description", text(description)),
    ])
}

fn id_schema(description: &str) -> CValue {
    obj([("type", text("string")), ("pattern", text(ID_PATTERN)), ("description", text(description))])
}

fn digest_schema(description: &str) -> CValue {
    obj([("type", text("string")), ("pattern", text("^sha256:[0-9a-f]{64}$")), ("description", text(description))])
}

fn object_schema(required: &[&str], properties: CValue) -> CValue {
    obj([
        ("type", text("object")),
        ("additionalProperties", CValue::Bool(false)),
        ("required", strs(required)),
        ("properties", properties),
    ])
}

/// Declares the W2 registry commands `view.add_label@1`, `view.edit_label@1` and
/// `view.remove_label@1` and `view.layout_labels@1`.
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    let field_enum = strs(&["name", "nominal", "actual", "deviation", "tolerance", "uncertainty", "status"]);
    let template_schema = obj([
        ("type", text("array")),
        ("minItems", CValue::Num(1.0)),
        ("maxItems", CValue::Num(7.0)),
        ("uniqueItems", CValue::Bool(true)),
        ("x-ui", obj([("cli_array", text("csv"))])),
        ("items", obj([("type", text("string")), ("enum", field_enum)])),
        ("description", text("Ordered subset of label template fields to display.")),
    ]);
    let at_schema = obj([
        ("type", text("array")),
        ("minItems", CValue::Num(2.0)),
        ("maxItems", CValue::Num(2.0)),
        (
            "items",
            obj([
                ("type", text("number")),
                ("x-quantity", text("dimensionless")),
                ("minimum", CValue::Num(0.0)),
                ("maximum", CValue::Num(1.0)),
            ]),
        ),
        ("description", text("Manual placement: the left and the top edge of the label as parts of the width and the height of the picture, between 0 and 1. The layout never moves it.")),
    ]);
    let result_schema = object_schema(
        &["label", "label_set_digest", "set"],
        obj([
            ("label", id_schema("The label UUIDv7.")),
            ("label_set_digest", digest_schema("RFC 8785 SHA-256 digest of the LabelSet after the change.")),
            ("set", id_schema("The LabelSet UUID.")),
        ]),
    );

    let add_params = object_schema(
        &["source", "template"],
        obj([
            ("set", id_schema("Optional target LabelSet UUID; defaults to the active LabelSet.")),
            (
                "source",
                obj([
                    ("type", text("string")),
                    ("x-untrusted", CValue::Bool(true)),
                    ("description", text("ID of a label at a comparison, as compare.point_add_label gives it.")),
                ]),
            ),
            ("template", template_schema.clone()),
        ]),
    );

    let edit_params = object_schema(
        &["label"],
        obj([
            ("at", at_schema),
            ("height", pixels("With at: height of the picture in pixels. Default: that of the view.")),
            ("label", id_schema("Label UUIDv7 to edit.")),
            ("pinned", obj([("type", text("boolean")), ("description", text("Pinned state."))])),
            ("template", template_schema),
            (
                "view",
                obj([
                    ("type", text("string")),
                    ("x-untrusted", CValue::Bool(true)),
                    (
                        "description",
                        text(
                            "The picture that the place is in: a viewport, a saved view or fit:<standard view>. The \
                             place counts only for the same camera and size.",
                        ),
                    ),
                ]),
            ),
            ("width", pixels("With at: width of the picture in pixels. Default: that of the view.")),
        ]),
    );

    let remove_params = object_schema(&["label"], obj([("label", id_schema("Label UUIDv7 to remove."))]));

    let layout_params = object_schema(
        &["field", "view", "width", "height"],
        obj([
            ("field", id_schema("The comparison whose labels are placed.")),
            ("height", pixels("Height of the picture in pixels.")),
            ("set", id_schema("Optional LabelSet UUID; defaults to that of the project.")),
            (
                "view",
                obj([
                    ("type", text("string")),
                    ("x-untrusted", CValue::Bool(true)),
                    ("description", text("A viewport, a saved view or fit:<standard view>, as for a screenshot.")),
                ]),
            ),
            ("width", pixels("Width of the picture in pixels.")),
        ]),
    );
    let ids =
        |what: &str| obj([("type", text("array")), ("items", id_schema("A label.")), ("description", text(what))]);
    let count = |what: &str| {
        obj([
            ("type", text("integer")),
            ("minimum", CValue::Num(0.)),
            ("maximum", CValue::Num(10_000.)),
            ("description", text(what)),
        ])
    };
    let layout_result = object_schema(
        &["added", "elsewhere", "hidden", "label_set_digest", "moved", "placed", "set"],
        obj([
            ("added", ids("Labels that were not in the set before.")),
            (
                "elsewhere",
                ids("Labels that a person put in place for another camera or size of this view. They keep that place, and \
                     in this picture they stand where there is room when it is drawn."),
            ),
            ("hidden", ids("Labels that found no place, or whose point is not in the picture.")),
            ("label_set_digest", digest_schema("RFC 8785 SHA-256 digest of the LabelSet after the change.")),
            ("moved", count("Labels that stay where a person put them.")),
            ("placed", count("Labels that the layout placed.")),
            ("set", id_schema("The LabelSet UUID.")),
        ]),
    );

    let specs = [
        (
            ADD_LABEL,
            "Add label",
            "Chooses what the label at a place of a comparison shows in pictures. Pictures show every such label, also one that was not added here, and then with its deviation alone. A place has one label: a second one is refused.",
            add_params,
            result_schema.clone(),
            LABEL_ADDED,
        ),
        (
            EDIT_LABEL,
            "Edit label",
            "Changes what a label shows, puts it somewhere in one picture (at), or pins it where the last layout put it. A layout never moves a label that is pinned or was put somewhere; a pinned label without a place in a view gets its first one from the layout.",
            edit_params,
            result_schema.clone(),
            LABEL_EDITED,
        ),
        (
            REMOVE_LABEL,
            "Remove label",
            "Forgets what a label shows and where a person put it. Pictures go on to show the value at that place of the comparison, as they do for a label that was never added.",
            remove_params,
            result_schema,
            LABEL_REMOVED,
        ),
        (
            LAYOUT_LABELS,
            "Lay out labels",
            "Finds a place for every label of a comparison in one picture, so that none covers another, and stores the \
             places. A label that a person has put somewhere stays there and the others make room. Labels of the \
             comparison that the set does not have yet are added with their value. The places count only for the same \
             camera and size.",
            layout_params,
            layout_result,
            LABELS_LAID_OUT,
        ),
    ];

    specs
        .into_iter()
        .map(|(id, title, description, params, result, effect)| {
            CommandDef::from_value(obj([
                ("id", text(id)),
                ("major", CValue::Num(1.0)),
                ("title", text(title)),
                ("description", text(description)),
                ("params_schema", params),
                ("result_schema", result),
                ("side_effect", text("W2")),
                ("mcp_projection", text("exposed")),
                ("determinism", text("D0")),
                ("idempotency", text("none")),
                ("fs_effect", text("none")),
                ("undo", text("head_move")),
                ("preconditions", CValue::Arr(Vec::new())),
                ("effects", strs(&[effect])),
                ("algorithms", CValue::Arr(Vec::new())),
                ("exposure", strs(&["cli", "mcp"])),
                ("lifecycle", obj([("state", text("active")), ("since", text(LIFECYCLE_SINCE))])),
                ("human_only", CValue::Bool(false)),
                ("network", text("none")),
                ("web", text("available")),
                ("cli_bare", CValue::Bool(false)),
            ]))?
            .with_example(match id {
                ADD_LABEL => r#"{"source":"LABEL_ID","template":["name","deviation"]}"#,
                EDIT_LABEL => r#"{"at":[0.7,0.1],"label":"LABEL_ID","view":"fit:isometric"}"#,
                LAYOUT_LABELS => r#"{"field":"COMPARISON_ID","height":1080,"view":"fit:isometric","width":1920}"#,
                _ => r#"{"label":"LABEL_ID"}"#,
            })
        })
        .collect()
}
