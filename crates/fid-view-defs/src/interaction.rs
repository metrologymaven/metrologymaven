//! Registry declarations shared by the interactive viewport and the manifest collector.
use crate::inbox::{obj, record, s, strings, text};
use fid_canon::CValue as V;
use fid_registry::{CommandDef, DefError};
use fid_types::SideEffect;

pub(crate) fn array(item: V, max: usize) -> V {
    obj([("type", s("array")), ("items", item), ("maxItems", V::Num(max as f64))])
}
/// The same parameter with its help text.
pub(crate) fn told(description: &str, parameter: V) -> V {
    match parameter {
        V::Obj(mut o) => {
            o.insert("description".into(), s(description));
            V::Obj(o)
        }
        other => other,
    }
}
/// Additional CLI spellings for explicitly annotated array fields. On the
/// wire the argument is always the typed array, including for MCP clients.
pub(crate) fn array_input(item: V, max: usize, input: &str) -> V {
    obj([
        ("type", s("array")),
        ("items", item),
        ("maxItems", V::Num(max as f64)),
        ("x-ui", obj([("cli_array", s(input))])),
    ])
}
pub(crate) fn params<const N: usize>(fields: [(&str, V); N], required: &[&str]) -> V {
    obj([
        ("type", s("object")),
        ("required", strings(required.iter().copied())),
        ("additionalProperties", V::Bool(false)),
        ("properties", obj(fields)),
    ])
}
pub(crate) fn command(
    id: &str,
    title: &str,
    desc: &str,
    side: SideEffect,
    args: V,
    result: V,
) -> Result<CommandDef, DefError> {
    let write = side == SideEffect::W2;
    CommandDef::from_value(obj([
        ("id", s(id)),
        ("major", V::Num(1.0)),
        ("title", s(title)),
        ("description", s(desc)),
        ("params_schema", args),
        ("result_schema", result),
        ("side_effect", s(side.as_str())),
        ("mcp_projection", s("exposed")),
        ("determinism", s("D0")),
        ("idempotency", s("none")),
        ("fs_effect", s("none")),
        ("undo", s(if write { "head_move" } else { "not_undoable" })),
        ("preconditions", strings([])),
        ("effects", if write { strings(["ViewportLayoutSet"]) } else { strings([]) }),
        ("algorithms", strings([])),
        ("exposure", strings(["cli", "mcp"])),
        ("lifecycle", obj([("state", s("active")), ("since", s("2026-12-19"))])),
        ("human_only", V::Bool(false)),
        ("network", s("none")),
        ("web", s("available")),
        ("cli_bare", V::Bool(false)),
    ]))
}

const LAYOUT: &str =
    "How the window is divided, into at most 8 viewports called main, v2, v3 and so on: single, split (two halves), \
    quad (four), or an object with dir (H or V), ratio (decimal text from 0.1 to 0.9) and the two parts a and b, \
    each again one of these.";
const SYNC: &str =
    "Which cameras move together: full links the whole camera and rotation only the direction of view, for all \
    viewports; a list does so for groups of them. Default: every camera moves alone.";
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    let entities = || array(text(36, "Entity UUID."), 100_000);
    let viewport = || text(64, "Viewport ID.");
    let ghosts = array(
        record([("entity", text(36, "Proposed entity UUID.")), ("branch", text(100, "Review branch."))]),
        100_000,
    );
    let highlight = params(
        [
            ("viewport", viewport()),
            (
                "entities",
                told(
                    "Entities to highlight, each by its UUID. Default: none.",
                    array_input(text(36, "Entity UUID."), 100_000, "csv"),
                ),
            ),
            ("ghosts", told("Proposed entities of review branches to show as ghosts. Default: none.", ghosts)),
            ("ghost", text(36, "Proposed entity UUID in the calling branch.")),
            ("mode", text(5, "set, add or clear.")),
            (
                "expiry_s",
                told(
                    "Seconds until the highlight goes away by itself. Default: it stays until it is changed or cleared.",
                    obj([("type", s("integer")), ("minimum", V::Num(0.)), ("maximum", V::Num(u32::MAX as f64))]),
                ),
            ),
        ],
        &["viewport"],
    );
    let sync = record([
        ("group", array(viewport(), 8)),
        ("mode", obj([("type", s("string")), ("enum", strings(["full", "rotation"]))])),
    ]);
    let binding =
        record([("viewport", viewport()), ("source", text(128, "working, a branch name or an entry digest."))]);
    let layout = params(
        [
            (
                "layout",
                told(
                    LAYOUT,
                    obj([(
                        "anyOf",
                        V::Arr(vec![
                            obj([("type", s("string")), ("enum", strings(["single", "split", "quad"]))]),
                            obj([("type", s("object"))]),
                        ]),
                    )]),
                ),
            ),
            (
                "sync",
                told(
                    SYNC,
                    obj([(
                        "anyOf",
                        V::Arr(vec![
                            obj([("type", s("string")), ("enum", strings(["full", "rotation"]))]),
                            array(sync, 8),
                        ]),
                    )]),
                ),
            ),
            (
                "bindings",
                told(
                    "What each viewport shows. A viewport without an entry shows the working state.",
                    array(binding, 8),
                ),
            ),
        ],
        &["layout"],
    );
    Ok(vec![
        command(
            "view.highlight",
            "Highlight viewport entities",
            "Highlight resolved entities and mark proposal ghosts without editing the document.",
            SideEffect::R1,
            highlight,
            record([("resolved", entities()), ("unresolved", entities())]),
        )?,
        command(
            "view.set_viewports",
            "Set viewport layout",
            "Apply a split or quad layout with document bindings and camera synchronisation.",
            SideEffect::W2,
            layout,
            record([("layout_digest", crate::inbox::hash()), ("viewports", array(viewport(), 8))]),
        )?,
    ])
}
pub fn view_commands() -> Result<Vec<CommandDef>, DefError> {
    let mut all = crate::named::command_defs()?;
    all.extend(command_defs()?);
    all.extend(crate::edits::command_defs()?);
    Ok(all)
}
