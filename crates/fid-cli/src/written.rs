//! Lengths, areas and angles that a command takes as a text, so that their schema does not say what
//! they are (REQ-AUTO.CLI.ARGS-010). The rule is that of the declared ones: no unit, no number.

use std::collections::{BTreeMap, BTreeSet};

use fid_canon::CValue;

use crate::args::{escaped, split_quantity, without_unit};

/// Command, parameter and kind. The kind of `value` is that of the relation in `variant`.
pub const WRITTEN: [(&str, &str, &str); 28] = [
    ("align.set_matrix@1", "matrix", "length"),
    ("align.set_matrix@1", "translation", "length"),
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

/// The commands that take lengths with their own unit and, beside them, `unit` for others in a list. They
/// would read the typed lengths a second time, in that unit.
const ONE_UNIT: [(&str, &[&str]); 3] = [
    ("align.create_frame@1", &["translate"]),
    ("align.run_321_iterative@1", &["threshold"]),
    ("align.run_rps_vector@1", &["search_length", "threshold"]),
];

/// Checks the texts among `values` whose parameter is `typed` on the command line, and gives a zero its
/// unit. The other values come from a JSON document; they say what goes with a typed one.
pub(crate) fn check(cmd: &str, typed: &BTreeSet<String>, values: &mut BTreeMap<String, CValue>) -> Result<(), String> {
    if cmd == "align.set_matrix@1" {
        return motion(typed, values);
    }
    if let Some((_, lengths)) = ONE_UNIT.iter().find(|(c, _)| *c == cmd) {
        let metres = values.get("unit").is_none_or(|unit| *unit == CValue::Str("m".into()));
        if let Some(name) = lengths.iter().find(|name| typed.contains(**name)).filter(|_| !metres) {
            return Err(format!(
                "`{name}` has its own unit, and this command would read it again in `unit`. Leave `unit` out, or use m"
            ));
        }
    }
    let angle = matches!(values.get("variant"), Some(CValue::Str(v)) if v.contains("angle"));
    for (_, name, kind) in WRITTEN.iter().filter(|(c, name, _)| *c == cmd && typed.contains(*name)) {
        let Some(CValue::Str(text)) = values.get_mut(*name) else { continue };
        let checked = match (*kind, *name) {
            ("value", _) => plain(text, if angle { "angle" } else { "length" }),
            (kind, "margins") => {
                let parts: Result<Vec<_>, _> = text.split(',').map(|part| written(part.trim(), kind)).collect();
                parts.map(|all| all.join(","))
            }
            (kind, _) => written(text.trim(), kind),
        };
        *text = checked.map_err(|why| format!("parameter `{name}`: {why}"))?;
    }
    Ok(())
}

/// [`written`] for a command that takes no exponent.
fn plain(raw: &str, kind: &str) -> Result<String, String> {
    match split_quantity(raw) {
        Some((value, "")) if value.contains(['e', 'E']) => {
            if without_unit(value, kind).is_ok() {
                return written("0", kind);
            }
            Err(format!("`{}` has no unit, and has an exponent. Write it as {}", escaped(value, 60), such_as(kind)))
        }
        _ => written(raw, kind),
    }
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

/// The translation of a typed rigid motion has the unit of `length_unit`, which nobody may leave out,
/// unless it is zero.
fn motion(typed: &BTreeSet<String>, values: &mut BTreeMap<String, CValue>) -> Result<(), String> {
    if values.contains_key("length_unit") {
        return Ok(());
    }
    let bare = |x: &CValue| match x {
        CValue::Str(s) => without_unit(s.trim(), "length").is_err(),
        CValue::Num(x) => *x != 0.0,
        _ => true,
    };
    // In a matrix it stands here by rows, or here by columns; the others of these are zero.
    let places: [(&str, &[usize]); 2] = [("matrix", &[3, 7, 11, 12, 13, 14]), ("translation", &[0, 1, 2])];
    for (name, at) in places {
        let Some(CValue::Arr(all)) = values.get(name).filter(|_| typed.contains(name)) else { continue };
        if at.iter().filter_map(|i| all.get(*i)).any(bare) {
            let what = if name == "matrix" { "the translation in `matrix`" } else { "`translation`" };
            return Err(format!("{what} has no unit. Say the unit: --length-unit mm or --length-unit in"));
        }
        values.insert("length_unit".to_string(), CValue::Str("m".to_string()));
        return Ok(());
    }
    Ok(())
}
