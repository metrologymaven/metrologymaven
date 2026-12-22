//! Lengths, areas and angles that a command takes as a text, so that their schema does not say what
//! they are (REQ-AUTO.CLI.ARGS-010). The rule is that of the declared ones: no unit, no number.

use std::collections::BTreeMap;

use fid_canon::CValue;

use crate::args::{escaped, split_quantity, without_unit};

/// Command, parameter and kind. The kind of `value` is that of the relation in `variant`.
pub const WRITTEN: [(&str, &str, &str); 27] = [
    ("align.set_matrix@1", "matrix", "length"),
    ("construct.relate_elements@1", "lower_deviation", "value"),
    ("construct.relate_elements@1", "nominal", "value"),
    ("construct.relate_elements@1", "upper_deviation", "value"),
    ("geo.create_frame@1", "translation", "length"),
    ("geo.extract_nominal@1", "merge_angle", "angle"),
    ("geo.extract_nominal@1", "merge_tolerance", "length"),
    ("geo.extract_nominal@1", "tolerance", "length"),
    ("geo.grow_selection@1", "radius", "length"),
    ("geo.project_points@1", "max_distance", "length"),
    ("geo.query_radius@1", "radius", "length"),
    ("geo.set_transform@1", "translation", "length"),
    ("geo.validate_body@1", "tolerance", "length"),
    ("mesh.remove_noise@1", "min_area", "area"),
    ("report.move_block_layout@1", "dh", "length"),
    ("report.move_block_layout@1", "dw", "length"),
    ("report.move_block_layout@1", "dx", "length"),
    ("report.move_block_layout@1", "dy", "length"),
    ("report.move_block_layout@1", "h", "length"),
    ("report.move_block_layout@1", "w", "length"),
    ("report.move_block_layout@1", "x", "length"),
    ("report.move_block_layout@1", "y", "length"),
    ("report.set_page_layout@1", "footer", "length"),
    ("report.set_page_layout@1", "header", "length"),
    ("report.set_page_layout@1", "height", "length"),
    ("report.set_page_layout@1", "margins", "length"),
    ("report.set_page_layout@1", "width", "length"),
];

/// Whether the command takes such a text.
pub(crate) fn takes(cmd: &str) -> bool {
    WRITTEN.iter().any(|(c, ..)| *c == cmd)
}

/// Checks the texts among the typed `values` and gives a zero its unit.
pub(crate) fn check(cmd: &str, values: &mut BTreeMap<String, CValue>) -> Result<(), String> {
    if cmd == "align.set_matrix@1" {
        return matrix(values);
    }
    let angle = matches!(values.get("variant"), Some(CValue::Str(v)) if v.contains("angle"));
    for (_, name, kind) in WRITTEN.iter().filter(|(c, ..)| *c == cmd) {
        let Some(CValue::Str(text)) = values.get_mut(*name) else { continue };
        let kind = match *kind {
            "value" if angle => "angle",
            "value" => "length",
            kind => kind,
        };
        let parts: Result<Vec<String>, String> = text.split(',').map(|part| written(part.trim(), kind)).collect();
        *text = parts.map_err(|why| format!("parameter `{name}`: {why}"))?.join(",");
    }
    Ok(())
}

/// One text as the command takes it.
fn written(raw: &str, kind: &str) -> Result<String, String> {
    match split_quantity(raw) {
        Some((value, "")) => {
            without_unit(value, kind).map_err(|advice| format!("`{}` has no unit{advice}", escaped(value, 60)))?;
            Ok(match kind {
                "area" => value.to_string(),
                "angle" => format!("{value}deg"),
                _ => format!("{value}mm"),
            })
        }
        // The command takes an area as the bare number of square metres, which nobody has to know.
        Some((value, "m2")) if kind == "area" => Ok(value.to_string()),
        _ if kind == "area" => Err(format!("`{}` is not an area in m2, such as 0.0001m2", escaped(raw, 60))),
        // Anything else is for the command to judge, but for a number that the bus could not read.
        None if raw.starts_with(['.', '+', '-']) || raw.ends_with('.') => {
            Err(format!("`{}` is not a decimal number with a unit, such as {}", escaped(raw, 60), such_as(kind)))
        }
        _ => Ok(raw.to_string()),
    }
}

/// An example for a refusal; empty for a kind that is none of the three.
pub(crate) fn such_as(kind: &str) -> &'static str {
    match kind {
        "length" => "0.1mm or 0.1in",
        "area" => "0.1m2",
        "angle" => "0.1deg or 0.1rad",
        _ => "",
    }
}

/// The translation in a typed 4x4 matrix has the unit of `--length-unit`, which nobody may leave out.
fn matrix(values: &BTreeMap<String, CValue>) -> Result<(), String> {
    let Some(CValue::Arr(all)) = values.get("matrix") else { return Ok(()) };
    if values.contains_key("length_unit") {
        return Ok(());
    }
    // Where the translation is by rows, and by columns; the rest of these is zero in a rigid motion.
    let bare = [3, 7, 11, 12, 13, 14].iter().filter_map(|i| all.get(*i)).any(|x| match x {
        CValue::Str(s) => without_unit(s.trim(), "length").is_err(),
        CValue::Num(x) => *x != 0.0,
        _ => true,
    });
    if bare {
        return Err(
            "the translation in `matrix` has no unit. Say the unit: --length-unit mm or --length-unit in".into()
        );
    }
    Ok(())
}
