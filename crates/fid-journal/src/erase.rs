//! `journal.erase_blob@1` (spec node `CORE.JRN.ERASE`): the definition of the command and its event.
//! The handler is in `fid-journal-cmd`; how a verification reads the entry is in [`crate::verify`].

use crate::entry::DIGEST_PATTERN;
use crate::verify::ERASE_BLOB;
use fid_canon::CValue;
use fid_registry::{CommandDef, DefError};

/// The event of an erasure: `{"blob": "sha256:..."}`.
pub const BLOB_ERASED: &str = "BlobErased";

fn obj<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    CValue::Obj(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_string())
}

fn strs(items: &[&str]) -> CValue {
    CValue::Arr(items.iter().map(|s| text(s)).collect())
}

fn object<const N: usize>(required: &[&str], properties: [(&str, CValue); N]) -> CValue {
    obj([
        ("type", text("object")),
        ("additionalProperties", CValue::Bool(false)),
        ("required", strs(required)),
        ("properties", obj(properties)),
    ])
}

fn digest(description: &str) -> CValue {
    obj([("type", text("string")), ("pattern", text(DIGEST_PATTERN)), ("description", text(description))])
}

/// The definition of `journal.erase_blob@1`.
pub fn command_def() -> Result<CommandDef, DefError> {
    let reason = obj([
        ("type", text("string")),
        ("minLength", CValue::Num(1.0)),
        ("maxLength", CValue::Num(500.0)),
        ("description", text("Why the file is erased. Kept in the journal.")),
    ]);
    let entries = obj([
        ("type", text("array")),
        ("items", digest("An entry.")),
        ("description", text("The entries that read the file. They can no longer be replayed.")),
    ]);
    CommandDef::from_value(obj([
        ("id", text(ERASE_BLOB)),
        ("major", CValue::Num(1.0)),
        ("title", text("Erase a source file")),
        (
            "description",
            text(
                "Removes the copy of an imported source file from the project. Every import keeps such a copy in the \
                 blobs folder of the project, so that it can be replayed; the entries that read an erased file can no \
                 longer be replayed. What an import took from the file stays in the journal: for a QIF document that \
                 is all of it. The digest of the file stays too, and so do copies outside the project. The journal \
                 records the erasure, and its verification reports it. Refused for a file that the state of the \
                 project is read from. This cannot be undone.",
            ),
        ),
        ("params_schema", object(&["blob", "reason"], [("blob", digest("Digest of the file.")), ("reason", reason)])),
        ("result_schema", object(&["blob", "entries"], [("blob", digest("The erased file.")), ("entries", entries)])),
        ("side_effect", text("W2")),
        ("mcp_projection", text("request_only")),
        ("determinism", text("D0")),
        ("idempotency", text("none")),
        ("fs_effect", text("none")),
        ("undo", text("not_undoable")),
        ("preconditions", CValue::Arr(Vec::new())),
        ("effects", strs(&[BLOB_ERASED])),
        ("algorithms", CValue::Arr(Vec::new())),
        ("exposure", strs(&["cli", "mcp"])),
        ("lifecycle", obj([("state", text("active")), ("since", text("2026-12-22"))])),
        ("human_only", CValue::Bool(true)),
        ("network", text("none")),
        ("web", text("available")),
        ("cli_bare", CValue::Bool(false)),
    ]))
}
