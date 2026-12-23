//! The declaration of `sign.export_package@1` (spec node `TRUST.PKG.EXPORT`). The handler is in `fid-compose`.

use fid_canon::CValue;
use fid_registry::{CommandDef, DefError};
use fid_types::Digest;

/// Command ID without its major version.
pub const EXPORT_PACKAGE: &str = "sign.export_package";
/// The event of an export.
pub const EXPORTED: &str = "sign.export_package@1";
/// Extension of a package.
pub const EXTENSION: &str = "fidpkg";
/// Most elements of one call.
pub const MAX_ELEMENTS: u32 = 1_000;

const UUID: &str = "^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$";
const ROOT: &str = r"^root:/{0,2}[a-z0-9][a-z0-9_-]{0,63}$";
const NAME: &str = r"^[A-Za-z0-9_-][A-Za-z0-9._-]*\.fidpkg$";

fn text(s: &str) -> CValue {
    CValue::Str(s.to_owned())
}

fn obj<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    CValue::Obj(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

fn texts(items: &[&str]) -> CValue {
    CValue::Arr(items.iter().map(|s| text(s)).collect())
}

fn like(pattern: &str, description: &str) -> CValue {
    obj([("type", text("string")), ("pattern", text(pattern)), ("description", text(description))])
}

fn params() -> CValue {
    let elements = obj([
        ("type", text("array")),
        ("items", obj([("type", text("string")), ("pattern", text(UUID)), ("x-ref", text("feature"))])),
        ("minItems", CValue::Num(1.0)),
        ("maxItems", CValue::Num(f64::from(MAX_ELEMENTS))),
        ("description", text("IDs of fitted features. Their values in the active stage go into the package.")),
    ]);
    let root = obj([
        ("type", text("string")),
        ("pattern", text(ROOT)),
        ("path_like", CValue::Bool(true)),
        ("x-extensions", texts(&[EXTENSION])),
        ("description", text("Approved export folder, for example root:out. No file name and no folder in it.")),
    ]);
    let mut name = like(NAME, "Name of the new file in the folder, for example bracket.fidpkg.");
    if let CValue::Obj(o) = &mut name {
        o.insert("maxLength".to_owned(), CValue::Num(128.0));
    }
    let preview = obj([
        ("type", text("boolean")),
        ("default", CValue::Bool(false)),
        ("description", text("Check everything and return the size and SHA-256. Writes no file and no journal entry.")),
    ]);
    obj([
        ("type", text("object")),
        ("additionalProperties", CValue::Bool(false)),
        ("properties", obj([("elements", elements), ("root", root), ("name", name), ("preview", preview)])),
        ("required", texts(&["elements", "name", "root"])),
        (
            "examples",
            CValue::Arr(vec![obj([
                ("elements", texts(&["0193a5b0-1c2d-7e3f-8a4b-5c6d7e8f9a0b"])),
                ("name", text("bracket.fidpkg")),
                ("root", text("root:out")),
            ])]),
        ),
    ])
}

fn result() -> CValue {
    let digest = |what: &str| like(Digest::PATTERN, what);
    let whole =
        |what: &str| obj([("type", text("integer")), ("minimum", CValue::Num(0.0)), ("description", text(what))]);
    let members = [
        ("bytes", whole("Size of the package.")),
        ("dry_run", obj([("type", text("boolean"))])),
        ("entries", whole("Steps of the journal in the package.")),
        ("name", obj([("type", text("string"))])),
        ("sha256", digest("Of the package.")),
        ("statement", digest("Of its statement, which a signature covers.")),
        ("values", whole("Values in the package.")),
    ];
    let required = members.each_ref().map(|(k, _)| *k);
    obj([
        ("type", text("object")),
        ("additionalProperties", CValue::Bool(false)),
        ("properties", obj(members)),
        ("required", texts(&required)),
    ])
}

/// The one command.
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    let description = "Write fitted values with the points they were calculated from as one unsigned package into an \
                       approved export folder. fid-verify can calculate them again without this program. The package has \
                       every step of the journal up to the last one, with its names and points. It can have notes, reasons of a \
                       rejection and who gave them; look before you give it away.";
    let def = CommandDef::from_value(obj([
        ("id", text(EXPORT_PACKAGE)),
        ("major", CValue::Num(1.0)),
        ("title", text("Export package")),
        ("description", text(description)),
        ("params_schema", params()),
        ("result_schema", result()),
        ("side_effect", text("W1")),
        ("mcp_projection", text("exposed")),
        ("determinism", text("D0")),
        ("idempotency", text("none")),
        ("fs_effect", text("write_root")),
        ("undo", text("head_move")),
        ("preconditions", texts(&[])),
        ("effects", texts(&[EXPORTED])),
        ("algorithms", texts(&[])),
        ("exposure", texts(&["cli", "mcp"])),
        ("lifecycle", obj([("state", text("active")), ("since", text("2026-12-22"))])),
        ("human_only", CValue::Bool(false)),
        ("network", text("none")),
        ("web", text("unavailable")),
        ("web_note", text("A local export root is required.")),
        ("cli_bare", CValue::Bool(false)),
    ]))?;
    Ok(vec![def])
}
