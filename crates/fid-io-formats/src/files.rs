//! The definition of `import.list_files@1` (D-116): what lies in an approved import folder. The files
//! come from [`fid_io_reg::folder`]; the kinds of files are those of [`crate::registry`].

use fid_canon::CValue;
use fid_registry::{CommandDef, DefError};

/// The most files and folders that one answer names, each.
pub const MAX_LISTED: usize = 1000;

fn s(v: &str) -> CValue {
    CValue::Str(v.to_string())
}
fn obj<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    CValue::Obj(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}
fn typed(kind: &str, about: &str) -> CValue {
    obj([("type", s(kind)), ("description", s(about))])
}
fn from_disk(about: &str) -> CValue {
    obj([("type", s("string")), ("description", s(about)), ("x-untrusted", CValue::Bool(true))])
}
fn list(items: CValue, about: &str) -> CValue {
    obj([
        ("type", s("array")),
        ("items", items),
        ("maxItems", CValue::Num(MAX_LISTED as f64)),
        ("description", s(about)),
    ])
}
fn strs(v: &[&str]) -> CValue {
    CValue::Arr(v.iter().map(|x| s(x)).collect())
}
fn closed<const N: usize>(required: &[&str], properties: [(&str, CValue); N]) -> CValue {
    obj([
        ("type", s("object")),
        ("additionalProperties", CValue::Bool(false)),
        ("required", strs(required)),
        ("properties", obj(properties)),
    ])
}

/// The registry definition of `import.list_files@1`.
pub fn list_files_def() -> Result<CommandDef, DefError> {
    let mut off = typed("boolean", "Also the files in the folders below. Default false.");
    if let CValue::Obj(o) = &mut off {
        o.insert("default".into(), CValue::Bool(false));
    }
    let mut params = closed(
        &[],
        [
            (
                "folder",
                obj([
                    ("type", s("string")),
                    ("minLength", CValue::Num(1.0)),
                    ("maxLength", CValue::Num(1024.0)),
                    (
                        "description",
                        s("An approved import folder as `root:NAME`, or a folder below it as `root:NAME/FOLDER`. It can \
                           be left out when there is only one approved import folder."),
                    ),
                ]),
            ),
            (
                "name",
                obj([
                    ("type", s("string")),
                    ("minLength", CValue::Num(1.0)),
                    ("maxLength", CValue::Num(255.0)),
                    (
                        "description",
                        s("Only the files and folders that have this text in their name. Capital and small letters are \
                           the same."),
                    ),
                ]),
            ),
            ("recursive", off),
        ],
    );
    if let CValue::Obj(schema) = &mut params {
        schema.insert("examples".into(), CValue::Arr(vec![obj([("folder", s("root:in"))])]));
    }
    let decimal = |about| obj([("type", s("string")), ("pattern", s("^(0|[1-9][0-9]*)$")), ("description", s(about))]);
    let file = closed(
        &["folder", "kind", "name"],
        [
            ("folder", from_disk("The folder that the file is in, as the parameter `folder` takes it.")),
            ("handle", from_disk("The handle that names the file in an import; absent when none reads it.")),
            (
                "kind",
                typed(
                    "string",
                    "The format of files with this extension, as `import.list_formats@1` names it, or `not_readable`. The \
                     import command of a format has the same name.",
                ),
            ),
            ("modified", typed("string", "The time of the last change, in UTC.")),
            ("name", from_disk("The name of the file.")),
            (
                "other_kinds",
                obj([
                    ("type", s("array")),
                    ("items", obj([("type", s("string"))])),
                    ("description", s("More formats that have this extension; absent when there are none.")),
                ]),
            ),
            ("reason", from_disk("Why no import reads the file, for the kind `not_readable`.")),
            ("size", decimal("The size in bytes.")),
        ],
    );
    let folder = closed(
        &["folder", "name"],
        [
            ("folder", from_disk("The folder, as the parameter `folder` takes it.")),
            ("name", from_disk("The name of the folder.")),
            ("reason", from_disk("Why it cannot be listed; absent when it can.")),
        ],
    );
    let result = closed(
        &["complete", "files", "files_total", "folder", "folders", "folders_total", "kinds_from", "notes"],
        [
            ("complete", typed("boolean", "Whether every file is in the answer.")),
            ("files", list(file, "The files in natural order.")),
            ("files_total", decimal("The files that were found, including those not listed.")),
            ("folder", typed("string", "The folder that was listed.")),
            ("folders", list(folder, "The folders in natural order.")),
            ("folders_total", decimal("The folders that were found, including those not listed.")),
            (
                "kinds_from",
                obj([
                    ("const", s("extension")),
                    ("description", s("No file is opened: its extension gives its format.")),
                ]),
            ),
            (
                "notes",
                obj([
                    ("type", s("array")),
                    ("items", obj([("type", s("string"))])),
                    ("description", s("What a person should know about the answer.")),
                ]),
            ),
        ],
    );
    CommandDef::from_value(obj([
        ("id", s("import.list_files")),
        ("major", CValue::Num(1.0)),
        ("title", s("List files to import")),
        (
            "description",
            s("Lists the files in an approved import folder with the handles that an import takes. The format is \
               guessed from the extension; no file is opened. Hidden files are left out and links are not followed."),
        ),
        ("params_schema", params),
        ("result_schema", result),
        ("side_effect", s("R0")),
        ("mcp_projection", s("exposed")),
        ("determinism", s("D0")),
        ("idempotency", s("natural")),
        ("fs_effect", s("read_root")),
        ("undo", s("not_undoable")),
        ("preconditions", CValue::Arr(Vec::new())),
        ("effects", CValue::Arr(Vec::new())),
        ("algorithms", CValue::Arr(Vec::new())),
        ("exposure", strs(&["cli", "mcp"])),
        ("lifecycle", obj([("state", s("active")), ("since", s("2026-12-22"))])),
        ("human_only", CValue::Bool(false)),
        ("network", s("none")),
        ("web", s("unavailable")),
        ("web_note", s("Reads a local import folder; the web build has no file system.")),
        ("cli_bare", CValue::Bool(false)),
    ]))
}
