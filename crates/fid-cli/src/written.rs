//! Lengths, areas and angles that a command takes as a text, so that their schema does not say what
//! they are (REQ-AUTO.CLI.ARGS-010). The rule is that of the declared ones: no unit, no number.

use std::collections::{BTreeMap, BTreeSet};

use fid_canon::CValue;

use fid_num::kdec::Decimal;

use crate::args::{escaped, quantity_value, split_quantity, without_unit};

/// Command, parameter and kind. The kind of `value` is that of the relation in `variant`.
pub const WRITTEN: [(&str, &str, &str); 31] = [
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
    ("view.set_clip@1", "centre", "metres"),
    ("view.set_clip@1", "half", "metres"),
    ("view.set_clip@1", "point", "metres"),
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
            // Coordinates that the command takes as numbers in metres.
            ("metres", _) => {
                let parts: Result<Vec<_>, _> = text.split(',').map(|part| in_metres(part.trim())).collect();
                parts.map(|all| all.join(","))
            }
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

/// Parameters whose schema does not say what is inside, with the parameter that has the unit of the numbers.
/// These are lengths, but for the names of directions.
const INSIDE: [(&str, &[&str]); 2] =
    [("align.run_321_iterative@1", &["primary", "secondary", "tertiary"]), ("align.run_rps_vector@1", &["points"])];
/// Definitions with lengths and angles inside, in SI, that have no place for a unit.
const DEFINED: [(&str, &str); 5] = [
    ("export.cad_step@1", "extents"),
    ("geo.evaluate_curve@1", "def"),
    ("geo.evaluate_surface@1", "def"),
    ("geo.invert_point@1", "def"),
    ("geo.resolve_selection@1", "camera"),
];
/// Members of these that are no length and no angle.
const PURE: [&str; 27] = [
    "axis",
    "degree",
    "degree_u",
    "degree_v",
    "direction",
    "fov",
    "height",
    "index",
    "indices",
    "outward",
    "toward",
    "vector",
    "knots",
    "knots_u",
    "knots_v",
    "n_u",
    "n_v",
    "normal",
    "ref_dir",
    "set",
    "up",
    "viewport",
    "weight",
    "weights",
    "width",
    "w",
    "z_axis",
];

/// Whether there is a number in `v` that could be a length: not zero, and not under a name of [`PURE`]. The
/// bits of a stored number, `0x...`, are what they are: nobody writes these by hand.
fn has_length(v: &CValue) -> bool {
    match v {
        CValue::Num(x) => *x != 0.0,
        CValue::Arr(all) => all.iter().any(has_length),
        CValue::Obj(o) => o.iter().any(|(k, v)| !PURE.contains(&k.as_str()) && has_length(v)),
        _ => false,
    }
}

/// Checks what is `typed` as JSON, by the parameter schema of the command: a length in it has its unit too
/// (REQ-AUTO.CLI.ARGS-012).
pub(crate) fn typed(
    cmd: &str,
    typed: &BTreeSet<String>,
    schemas: &BTreeMap<String, CValue>,
    values: &mut BTreeMap<String, CValue>,
) -> Result<(), String> {
    let schema = schemas.get(cmd);
    let in_unit = values.contains_key("unit");
    let inside = |name: &str| INSIDE.iter().any(|(c, all)| *c == cmd && all.contains(&name));
    for (name, value) in values.iter_mut().filter(|(name, _)| typed.contains(*name)) {
        if !matches!(value, CValue::Arr(_) | CValue::Obj(_)) {
            continue;
        }
        if inside(name) && !in_unit && has_length(value) {
            return Err(format!("the lengths in `{name}` have no unit. Say the unit: --unit mm or --unit in"));
        }
        if DEFINED.contains(&(cmd, name)) && has_length(value) {
            let command = cmd.split('@').next().unwrap_or(cmd).replace('.', " ").replace('_', "-");
            return Err(format!(
                "the lengths and angles in `{name}` have no unit and no place for one here. In a file they are in \
                 metres and radians: write {{\"{name}\": ...}} into value.json and type: fid {command} --params - < \
                 value.json (PowerShell: Get-Content value.json | fid {command} --params -)"
            ));
        }
        if cmd.starts_with("program.edit_") {
            steps(value, None, schemas, 0)?;
            continue;
        }
        let Some(CValue::Obj(root)) = schema else { continue };
        let Some(CValue::Obj(all)) = root.get("properties") else { continue };
        let (Some(own), Some(root)) = (all.get(name), schema) else { continue };
        *value = crate::units::typed(value, own, root, &|v, kind, unit| say(name, v, kind, unit))?;
    }
    Ok(())
}

const FILE: &str = "in a file for --params they are in metres and radians";

/// What to send for a typed `v` of a kind inside of the parameter `name`.
fn say(name: &str, v: &CValue, kind: &str, unit: Option<&str>) -> Result<CValue, String> {
    match v {
        CValue::Num(x) if *x != 0.0 => {
            let x = fid_canon::format_number(*x).unwrap_or_default();
            let such = without_unit(&x, kind).err().unwrap_or_default();
            let quoted = such.replace(". Say the unit: ", "").replace(" or ", "\" or \"");
            Err(format!("`{x}` in `{name}` has no unit. Say the unit: \"{quoted}\"; {FILE}"))
        }
        CValue::Str(s) => quantity_value(s, kind, unit).map_err(|why| format!("parameter `{name}`: {why}")),
        _ => Ok(v.clone()),
    }
}

/// The steps of a program that are typed as JSON: the literal of an argument is what the schema of its command
/// says. A change of one step does not name the command; there the name of the argument counts, in whatever
/// command it means a length, an area or an angle.
fn steps(
    v: &mut CValue,
    command: Option<&str>,
    schemas: &BTreeMap<String, CValue>,
    depth: usize,
) -> Result<(), String> {
    if depth > fid_canon::MAX_DEPTH {
        return Ok(());
    }
    let CValue::Obj(o) = v else {
        if let CValue::Arr(all) = v {
            all.iter_mut().try_for_each(|x| steps(x, command, schemas, depth + 1))?;
        }
        return Ok(());
    };
    let own = match (o.get("command"), o.get("major")) {
        (Some(CValue::Str(id)), Some(CValue::Num(major))) => Some(format!("{id}@{major}")),
        (Some(CValue::Str(id)), _) => Some(format!("{id}@1")),
        _ => command.map(str::to_string),
    };
    for (key, x) in o.iter_mut() {
        let CValue::Obj(args) = x else {
            steps(x, own.as_deref(), schemas, depth + 1)?;
            continue;
        };
        if key != "args" {
            steps(x, own.as_deref(), schemas, depth + 1)?;
            continue;
        }
        for (arg, given) in args.iter_mut() {
            let CValue::Obj(given) = given else { continue };
            let Some(literal) = given.get_mut("literal") else { continue };
            let of = |root: &CValue| match root {
                CValue::Obj(root) => match root.get("properties") {
                    Some(CValue::Obj(all)) => all.get(arg).cloned(),
                    _ => None,
                },
                _ => None,
            };
            let known = own.as_ref().and_then(|own| schemas.get(own));
            let candidates: Vec<&CValue> = known.map_or_else(|| schemas.values().collect(), |one| vec![one]);
            for root in candidates {
                let Some(schema) = of(root) else { continue };
                let said = crate::units::typed(literal, &schema, root, &|v, kind, unit| say(arg, v, kind, unit));
                match said {
                    Ok(said) if known.is_some() => *literal = said,
                    // Of another command the text may be right as it is.
                    Err(why) if known.is_some() || has_length(literal) => return Err(why),
                    _ => {}
                }
            }
        }
    }
    Ok(())
}

/// A length as the decimal of its metres, exactly.
fn in_metres(raw: &str) -> Result<String, String> {
    const METRES: [(&str, &str); 8] = [
        ("m", "1"),
        ("cm", "0.01"),
        ("mm", "0.001"),
        ("um", "0.000001"),
        ("nm", "0.000000001"),
        ("in", "0.0254"),
        ("thou", "0.0000254"),
        ("ft", "0.3048"),
    ];
    let bad = || format!("`{}` is not a length with a unit, such as 0.1mm or 0.1in", escaped(raw, 60));
    let (value, unit) = split_quantity(raw).ok_or_else(bad)?;
    if unit.is_empty() {
        without_unit(value, "length").map_err(|advice| format!("`{}` has no unit{advice}", escaped(value, 60)))?;
        return Ok("0".to_string());
    }
    ascii(unit)?;
    let factor = METRES.iter().find(|(name, _)| *name == unit).ok_or_else(bad)?.1;
    let product = |a: &str, b: &str| Decimal::parse(a).ok()?.mul(&Decimal::parse(b).ok()?).ok();
    product(value, factor)
        .map(|metres| metres.to_string())
        .ok_or_else(|| format!("`{}` has too many digits, or is too large or too small", escaped(raw, 60)))
}

/// The bus knows units by their letters without accents.
pub(crate) fn ascii(unit: &str) -> Result<(), String> {
    match unit {
        "\u{b5}m" | "\u{3bc}m" => Err("write the unit as `um`".to_string()),
        _ => Ok(()),
    }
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
