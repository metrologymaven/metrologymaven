//! Tables of points as text (`IO.CLOUD.ASCII`): `import.cloud_ascii@1`, `export.cloud_ascii@1`.
//!
//! A table says neither what its columns are, nor its unit, nor whether its points were designed or
//! measured. The caller gives all three. Headings can suggest the columns, but the caller confirms
//! them: until then the import only reports the suggestion.

pub(crate) mod number;
mod read;
mod table;
mod write;

pub use read::{import_command, AsciiReader};
pub(crate) use table::Lines;
pub use table::{split, ColumnMap, Delimiter, Field, MAX_COLUMNS, MAX_LINE};
pub use write::{export_command, AsciiWriter, CloudExport};

use fid_canon::CValue;
use fid_io_reg::detect::{Matcher, Origin, Phase, Predicate, Signature, VersionRange};
use fid_io_reg::prov::LengthUnit;
use fid_io_reg::{DetectError, Direction, FormatDescriptor, FormatId, Registry};

pub const FORMAT: &str = "cloud-ascii";
/// File name extensions of a table of points.
pub const EXTENSIONS: [&str; 9] = ["asc", "csv", "pts", "tsv", "txt", "xyz", "xyzi", "xyzn", "xyzrgb"];

fn text(s: &str) -> CValue {
    CValue::Str(s.to_string())
}
fn obj<const N: usize>(fields: [(&str, CValue); N]) -> CValue {
    CValue::Obj(fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}
fn typed(kind: &str, about: &str) -> CValue {
    obj([("type", text(kind)), ("description", text(about))])
}
fn one_of(values: &[&str], about: &str) -> CValue {
    let list = CValue::Arr(values.iter().map(|v| text(v)).collect());
    obj([("type", text("string")), ("enum", list), ("description", text(about))])
}
fn options<const N: usize>(props: [(&str, CValue); N]) -> CValue {
    obj([("type", text("object")), ("additionalProperties", CValue::Bool(false)), ("properties", obj(props))])
}
fn delimiters(about: &str) -> CValue {
    one_of(&Delimiter::ALL.map(Delimiter::as_str), about)
}

/// Registers the import and the export format.
pub fn register(reg: &mut Registry) -> Result<(), DetectError> {
    let import = options([
        ("role", one_of(&["nominal", "actual"], "Whether the points were designed or measured. Required.")),
        ("map", typed("string", "The columns, as x=0,y=1,z=2: a number from zero or a heading of the table.")),
        ("confirm_mapping", typed("boolean", "Import with the columns that the headings suggest.")),
        ("delimiter", delimiters("Between the fields; found from the first row when not given.")),
        ("decimal", one_of(&[".", ","], "The decimal point; a comma cannot also be the delimiter.")),
        ("header", typed("boolean", "Whether the first row holds headings; found from the row when not given.")),
        ("skip_bad_rows", typed("boolean", "Leave out rows that cannot be read, and list them in the report.")),
    ]);
    let units: Vec<&str> = LengthUnit::ALL.iter().map(|u| u.symbol()).collect();
    let export = options([
        ("columns", typed("string", "The columns in order, as x,y,z,intensity; by default all that the cloud has.")),
        ("delimiter", delimiters("Between the fields: a comma by default.")),
        ("header", typed("boolean", "Write a row of headings first; true by default.")),
        (
            "digits",
            obj([
                ("type", text("integer")),
                ("minimum", CValue::Num(0.0)),
                ("maximum", CValue::Num(f64::from(write::MAX_DIGITS))),
                ("description", text("Decimal places; by default as few as read back to the same number.")),
            ]),
        ),
        ("unit", one_of(&units, "The unit of the coordinates: metres by default.")),
    ]);
    for (schema, direction) in [(import, Direction::Import), (export, Direction::Export)] {
        let invalid = |field| move |_| DetectError::Invalid { field, reason: "point table" };
        reg.register(FormatDescriptor::new(
            FormatId::new(FORMAT).map_err(invalid("format"))?,
            VersionRange::new("1", "*")?,
            vec![Signature::new(0, Matcher::Predicate(Predicate::PointRows), 10)?],
            EXTENSIONS.map(String::from).to_vec(),
            schema,
            Phase::new(1).ok_or(DetectError::Invalid { field: "phase", reason: "point table" })?,
            Origin::FirstParty,
            direction,
        )?)?;
    }
    Ok(())
}
