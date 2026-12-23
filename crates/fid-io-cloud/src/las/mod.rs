//! LAS files (`IO.CLOUD.LAS.CMD`): `import.cloud_las@1`, `export.cloud_las@1`.
//!
//! A LAS file holds rounded integers. The import keeps the step, the offset and the uncertainty of
//! the rounding with the points; the export writes a step of at most 0.1 µm and refuses points that
//! do not fit. The compressed containers, LAZ and COPC, are not read or written yet: such a file is
//! refused with `container_unsupported`.

mod read;
mod unit;
mod write;

pub use read::{import_command, LasPoints};
pub use write::{export_command, LasOut};

use fid_canon::CValue;
use fid_io_reg::detect::{Matcher, Origin, Phase, Signature, VersionRange};
use fid_io_reg::{DetectError, Direction, FormatDescriptor, FormatId, Registry};

pub const FORMAT: &str = "cloud-las";

fn text(s: &str) -> CValue {
    CValue::Str(s.to_string())
}
fn obj<const N: usize>(fields: [(&str, CValue); N]) -> CValue {
    CValue::Obj(fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}
fn attributes(about: &str) -> CValue {
    let names = CValue::Arr(write::HELD.supported.iter().map(|(a, _)| text(a.as_str())).collect());
    obj([
        ("type", text("array")),
        ("items", obj([("type", text("string")), ("enum", names)])),
        ("description", text(about)),
    ])
}
fn options<const N: usize>(props: [(&str, CValue); N]) -> CValue {
    obj([("type", text("object")), ("additionalProperties", CValue::Bool(false)), ("properties", obj(props))])
}

/// Registers the import and the export format.
pub fn register(reg: &mut Registry) -> Result<(), DetectError> {
    let import = options([
        ("attributes", attributes("The attributes to import; all that the file has by default.")),
        (
            read::SURVEY_FOOT,
            obj([
                ("type", text("boolean")),
                (
                    "description",
                    text(
                        "The coordinates are in the US survey foot of 1200/3937 m, which `unit` cannot name. For a \
                         file that does not say its unit, or contradicts itself about it. Default false.",
                    ),
                ),
            ]),
        ),
    ]);
    let export = options([
        ("attributes", attributes("The attributes to write; all that LAS can hold by default.")),
        (
            "container",
            obj([
                ("type", text("string")),
                ("enum", CValue::Arr(vec![text("las")])),
                ("description", text("Uncompressed LAS, the only container that is written yet.")),
            ]),
        ),
        (
            "scale",
            obj([
                ("type", text("number")),
                ("exclusiveMinimum", CValue::Num(0.0)),
                ("maximum", CValue::Num(fid_io_las::quant::MAX_WRITE_SCALE)),
                ("description", text("The step of the coordinates in metres: 1e-7 by default and at most.")),
            ]),
        ),
    ]);
    let signature = || Signature::new(0, Matcher::Bytes(fid_io_las::SIGNATURE.to_vec()), 90);
    for (schema, direction, signatures) in
        [(import, Direction::Import, vec![signature()?]), (export, Direction::Export, Vec::new())]
    {
        let format = FormatDescriptor::new(
            FormatId::new(FORMAT).map_err(|_| DetectError::Invalid { field: "format", reason: "LAS" })?,
            VersionRange::new("1", "*")?,
            signatures,
            vec!["las".into()],
            schema,
            Phase::new(1).ok_or(DetectError::Invalid { field: "phase", reason: "LAS" })?,
            Origin::FirstParty,
            direction,
        )?;
        // Some programs give an uncompressed file this name.
        reg.register(match direction {
            Direction::Import => format.with_partly("laz", "LAZ files are compressed: convert it to LAS first")?,
            Direction::Export => format,
        })?;
    }
    Ok(())
}
