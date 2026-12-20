//! Registry declaration shared with fid-io-corp. The scoring service runs in scratch.
//! Registry construction must not link to a tool crate.
use fid_canon::CValue::{self, Arr, Bool, Num, Obj, Str};
use fid_registry::{CommandDef, DefError};
use std::collections::BTreeMap;
pub const COMMAND: &str = "import.score_fidelity@1";
fn s(text: &str) -> CValue {
    Str(text.into())
}
fn obj<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    Obj(pairs.into_iter().map(|(k, v)| (k.into(), v)).collect())
}
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    let handle = |ext: &[&str]| {
        obj([
            ("type", s("string")),
            ("path_like", Bool(true)),
            ("description", s("Approved import-root file handle.")),
            ("pattern", s("^root:[^/]+/.+")),
            ("maxLength", Num(4096.)),
            ("x-extensions", Arr(ext.iter().map(|e| s(e)).collect())),
        ])
    };
    let props = obj([
        ("format", obj([("type", s("string"))])),
        ("source", handle(&["stl", "3mf", "ptx", "ply", "obj", "json", "dfq"])),
        ("manifest", handle(&["toml"])),
        ("limits", obj([("type", s("object"))])),
    ]);
    let params = obj([("type", s("object")), ("properties", props), ("additionalProperties", Bool(false))]);
    let results =
        obj([("type", s("object")), ("properties", Obj(BTreeMap::new())), ("additionalProperties", Bool(true))]);
    Ok(vec![CommandDef::from_value(obj([
        ("id", s("import.score_fidelity")),
        ("major", Num(1.)),
        ("title", s("Score file fidelity")),
        ("description", s("Compare an imported file or local manifest with a scratch round trip.")),
        ("params_schema", params),
        ("result_schema", results),
        ("side_effect", s("R1")),
        ("mcp_projection", s("exposed")),
        ("determinism", s("D0")),
        ("idempotency", s("natural")),
        ("fs_effect", s("read_root")),
        ("undo", s("not_undoable")),
        ("preconditions", Arr(vec![])),
        ("effects", Arr(vec![])),
        ("algorithms", Arr(vec![])),
        ("exposure", Arr(vec![s("cli"), s("mcp")])),
        ("lifecycle", obj([("state", s("active")), ("since", s("2026-12-19"))])),
        ("human_only", Bool(false)),
        ("network", s("none")),
        ("web", s("unavailable")),
        ("web_note", s("The native reader resolves local import-root files and manifests.")),
        ("cli_bare", Bool(false)),
    ]))?])
}
