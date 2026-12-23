//! Lengths, areas and angles that a command takes as a text, so that their schema does not say what
//! they are (REQ-AUTO.CLI.ARGS-010). The rule is that of the declared ones: no unit, no number.

use std::collections::{BTreeMap, BTreeSet};

use fid_canon::CValue;

use fid_num::kdec::Decimal;

use crate::args::{escaped, quantity_value, split_quantity, without_unit};

/// Command, parameter and kind. The kind of `value` is that of the relation in `variant`.
pub const WRITTEN: [(&str, &str, &str); 35] = [
    ("align.set_matrix@1", "matrix", "length"),
    ("align.set_matrix@1", "translation", "length"),
    ("compare.section_create@1", "definition", "planes"),
    ("compare.section_slice_cloud@1", "definition", "planes"),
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
    ("mesh.check_defects@1", "degenerate_area", "area"),
    ("mesh.remove_noise@1", "min_area", "area"),
    ("mesh.repair@1", "degenerate_area", "area"),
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

/// Those of them that are objects or lists in JSON, for which the schema has the rule.
const LISTED: [(&str, &str); 3] =
    [("geo.create_frame@1", "translation"), ("geo.grow_selection@1", "radius"), ("geo.set_transform@1", "translation")];

/// The commands whose answer does not say with what length they worked.
const SILENT: [(&str, &[&str]); 3] = [
    ("geo.grow_selection@1", &["radius"]),
    ("geo.query_radius@1", &["radius"]),
    ("view.set_clip@1", &["centre", "half", "point"]),
];

/// The typed lengths of such a command, in metres, each with the name of its parameter: said back, so that a
/// slip in the unit shows.
pub(crate) fn understood(cmd: &str, typed: &BTreeSet<String>, params: &CValue) -> Vec<(&'static str, Vec<f64>)> {
    let CValue::Obj(params) = params else { return Vec::new() };
    let metres = |raw: &str| in_metres(raw.trim()).ok()?.parse::<f64>().ok();
    let read = |v: &CValue| -> Option<Vec<f64>> {
        match v {
            CValue::Str(s) if cmd.starts_with("view.") => s.split(',').map(|x| x.trim().parse().ok()).collect(),
            CValue::Str(s) => Some(vec![metres(s)?]),
            CValue::Obj(o) => match (o.get("text").or(o.get("value")), o.get("unit")) {
                (Some(CValue::Str(text)), Some(CValue::Str(unit))) => Some(vec![metres(&format!("{text}{unit}"))?]),
                _ => None,
            },
            _ => None,
        }
    };
    let names = SILENT.iter().filter(|(c, _)| *c == cmd).flat_map(|(_, names)| names.iter());
    names.filter(|name| typed.contains(**name)).filter_map(|name| Some((*name, read(params.get(*name)?)?))).collect()
}

/// Whether the command takes such a text.
pub(crate) fn takes(cmd: &str) -> bool {
    WRITTEN.iter().any(|(c, ..)| *c == cmd)
}

/// Checks the texts among `values` whose parameter is `typed` on the command line, and gives a zero its
/// unit. The other values come from a JSON document; they say what goes with a typed one.
pub(crate) fn check(cmd: &str, typed: &BTreeSet<String>, values: &mut BTreeMap<String, CValue>) -> Result<(), String> {
    if cmd == "align.set_matrix@1" {
        return motion(typed, values);
    }
    let angle = matches!(values.get("variant"), Some(CValue::Str(v)) if v.contains("angle"));
    for (_, name, kind) in WRITTEN.iter().filter(|(c, name, _)| *c == cmd && typed.contains(*name)) {
        if *kind == "value" && values.get("variant").is_some_and(|v| !matches!(v, CValue::Str(_))) {
            if let Some(x) = values.get(*name).and_then(number_alone) {
                return Err(format!(
                    "parameter `{name}`: `{0}` has no unit, and only the run knows whether it is a length or an \
                     angle. Say the unit: {0}mm or {0}deg",
                    escaped(&x, 60)
                ));
            }
            continue;
        }
        let text = match values.get_mut(*name) {
            Some(CValue::Str(text)) => text,
            // In JSON; the command would take it as metres or refuse it without a word about the unit.
            Some(CValue::Num(x)) if *x != 0.0 => {
                let kind = if *kind == "value" && angle { "angle" } else { *kind };
                let kind = if ["area", "angle"].contains(&kind) { kind } else { "length" };
                let x = fid_canon::format_number(*x).unwrap_or_default();
                let why = without_unit(&x, kind).err().unwrap_or_default();
                return Err(format!("parameter `{name}`: `{x}` has no unit{why}"));
            }
            // Not the text that the command takes; the bus would keep it in a program, where it fails when it runs.
            Some(v @ (CValue::Arr(_) | CValue::Obj(_))) if bare(v) && !LISTED.contains(&(cmd, *name)) => {
                let such = such_as(if ["area", "angle"].contains(kind) { kind } else { "length" });
                return Err(format!("parameter `{name}`: this is one text with its unit in it, such as {such}"));
            }
            _ => continue,
        };
        let checked = match (*kind, *name) {
            ("planes", _) => planes(text),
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

/// The decimal that `v` is without a unit, zero too.
fn number_alone(v: &CValue) -> Option<String> {
    match v {
        CValue::Num(x) => fid_canon::format_number(*x).ok(),
        CValue::Str(s) => s.trim().parse::<f64>().is_ok().then(|| s.trim().to_string()),
        _ => None,
    }
}

/// Parameters whose schema does not say what is inside, with the parameter that has the unit of the numbers.
/// These are lengths, but for the names of directions.
const INSIDE: [(&str, &[&str]); 2] =
    [("align.run_321_iterative@1", &["primary", "secondary", "tertiary"]), ("align.run_rps_vector@1", &["points"])];
/// Definitions with lengths and angles inside, in SI, that have no place for a unit.
const DEFINED: [(&str, &str); 4] = [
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
            // A patch says nothing of the command of its step; [`crate::patches`] asks for it.
            if !crate::patches::is_one(cmd, name) {
                steps(value, None, schemas, 0)?;
            }
            continue;
        }
        let Some(CValue::Obj(root)) = schema else { continue };
        let Some(CValue::Obj(all)) = root.get("properties") else { continue };
        let (Some(own), Some(root)) = (all.get(name), schema) else { continue };
        // `unit` is for the plain numbers in these.
        let counted = in_unit && inside(name);
        let united = only_united(root, name);
        *value = crate::units::typed(value, own, root, &|v, kind, unit| match v {
            CValue::Num(_) if counted => Ok(v.clone()),
            v if united => say_united(name, v, kind, unit),
            v => say(name, v, kind, unit),
        })?;
    }
    Ok(())
}

pub(crate) const FILE: &str = "in a file for --params they are in metres and radians";

/// Whether the command takes no plain number in the parameter `name`, in a file neither. Its schema says so of the
/// value as it was entered, under `dependentSchemas`.
fn only_united(root: &CValue, name: &str) -> bool {
    let CValue::Obj(root) = root else { return false };
    matches!(root.get("dependentSchemas"), Some(CValue::Obj(all)) if all.contains_key(name))
}

/// [`say`] for such a parameter: zero gets a unit too, and a file is no way out.
fn say_united(name: &str, v: &CValue, kind: &str, unit: Option<&str>) -> Result<CValue, String> {
    match v {
        CValue::Num(x) if *x == 0.0 => say(name, &CValue::Str("0".to_string()), kind, unit),
        v => say(name, v, kind, unit).map_err(|why| why.replace(FILE, "the same in a file for --params")),
    }
}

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
/// says. `command` is that of the step whose fields `v` has, unless they name another one. The arguments of a
/// call have no command: what they mean is what the subroutine does with them.
pub(crate) fn steps(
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
    let text = |key: &str| if let Some(CValue::Str(s)) = o.get(key) { Some(s.as_str()) } else { None };
    let major = if let Some(CValue::Num(major)) = o.get("major") { Some(major.to_string()) } else { None };
    let (was, its) = command.and_then(|c| c.split_once('@')).unzip();
    let its = if text("command").is_some() { None } else { its };
    let own = match text("kind") {
        None | Some("invoke") => text("command").or(was),
        Some(_) => None,
    };
    let own = own.map(|id| format!("{id}@{}", major.as_deref().or(its).unwrap_or("1")));
    for (key, x) in o.iter_mut() {
        let CValue::Obj(args) = x else {
            steps(x, None, schemas, depth + 1)?;
            continue;
        };
        if key != "args" {
            steps(x, None, schemas, depth + 1)?;
            continue;
        }
        constants(own.as_deref(), args, schemas);
        match own.as_deref() {
            Some(own) => step_of(own, args, schemas)?,
            None => unnamed(args, schemas)?,
        }
    }
    Ok(())
}

/// The arguments of a step of the command `cmd`.
pub(crate) fn step_of(
    cmd: &str,
    args: &mut BTreeMap<String, CValue>,
    schemas: &BTreeMap<String, CValue>,
) -> Result<(), String> {
    if schemas.contains_key(cmd) {
        step(cmd, args, schemas)
    } else {
        unknown(cmd, args)
    }
}

/// Whether the parameter `name` of `cmd` is on the list.
pub(crate) fn is_written(cmd: &str, name: &str) -> bool {
    WRITTEN.iter().any(|(c, n, _)| *c == cmd && *n == name)
}

/// An expression that is one text, `{"expr": "\"2mm2\""}`, is a literal by another name. Where such a text can be
/// a length it is read as one, so that its unit is asked for too.
fn constants(cmd: Option<&str>, args: &mut BTreeMap<String, CValue>, schemas: &BTreeMap<String, CValue>) {
    let cmd = cmd.filter(|cmd| schemas.contains_key(*cmd));
    let known = |name: &str| WRITTEN.iter().any(|(c, n, _)| *n == name && cmd.is_none_or(|cmd| cmd == *c));
    for (name, given) in args.iter_mut() {
        let CValue::Obj(o) = &given else { continue };
        let (Some(CValue::Str(source)), 1) = (o.get("expr"), o.len()) else { continue };
        let Some(text) = one_text(source).filter(|text| known(name) || bare(&CValue::Str(text.clone()))) else {
            continue;
        };
        if known(name) || cmd.is_none() {
            *given = CValue::Obj(BTreeMap::from([("literal".to_string(), CValue::Str(text))]));
        }
    }
}

/// The text that the expression `source` is, if it is nothing but one.
fn one_text(source: &str) -> Option<String> {
    let mut source = source.trim();
    while let Some(inner) = source.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
        source = inner.trim();
    }
    let mut rest = source.strip_prefix('"')?.strip_suffix('"')?.chars();
    let mut out = String::new();
    while let Some(c) = rest.next() {
        out.push(match c {
            '"' => return None,
            '\\' => match rest.next()? {
                c @ ('"' | '\\') => c,
                'n' => '\n',
                'r' => '\r',
                't' => '\t',
                'u' => {
                    let digits: String = rest.by_ref().skip_while(|c| *c == '{').take_while(|c| *c != '}').collect();
                    u32::from_str_radix(&digits, 16).ok().and_then(char::from_u32)?
                }
                _ => return None,
            },
            c => c,
        });
    }
    Some(out)
}

/// The literal of an argument, if it has one.
fn literal(given: &mut CValue) -> Option<&mut CValue> {
    if let CValue::Obj(given) = given {
        given.get_mut("literal")
    } else {
        None
    }
}

/// The schema of the parameter `name` in that of a command.
fn param<'s>(root: &'s CValue, name: &str) -> Option<&'s CValue> {
    let CValue::Obj(root) = root else { return None };
    let Some(CValue::Obj(all)) = root.get("properties") else { return None };
    all.get(name)
}

/// The arguments of one step, by the rules for the flags of its command.
fn step(cmd: &str, args: &mut BTreeMap<String, CValue>, schemas: &BTreeMap<String, CValue>) -> Result<(), String> {
    let mut values = BTreeMap::new();
    let mut names = BTreeSet::new();
    for (name, given) in args.iter_mut() {
        match literal(given) {
            Some(value) => {
                values.insert(name.clone(), value.clone());
                names.insert(name.clone());
            }
            // It is there, and only the run knows what it is.
            None => {
                values.insert(name.clone(), CValue::Null);
            }
        }
    }
    let of_step = |why: String| {
        let flag =
            |name: &str| (format!("--{} mm", name.replace('_', "-")), format!("--{} in", name.replace('_', "-")));
        let mut why = why;
        for name in ["length_unit", "unit"] {
            let (mm, inch) = flag(name);
            let given = format!("\"{name}\": {{\"literal\": \"mm\"}} beside it");
            why = why.replace(&format!("{mm} or {inch}"), &given).replace(&mm, &given);
        }
        format!("in the step of {cmd}: {why}")
    };
    if let Some((_, name)) =
        DEFINED.iter().find(|(c, name)| *c == cmd && names.contains(*name) && values.get(*name).is_some_and(has_length))
    {
        return Err(format!(
            "in the step of {cmd}: the lengths and angles in `{name}` have no unit and no place for one. Give the \
             steps in a file, as --params -, where they are in metres and radians"
        ));
    }
    check(cmd, &names, &mut values).map_err(of_step)?;
    typed(cmd, &names, schemas, &mut values).map_err(of_step)?;
    for name in &names {
        let (Some(value), Some(root)) = (values.get_mut(name), schemas.get(cmd)) else { continue };
        if let Some(schema) = param(root, name).filter(|_| !matches!(value, CValue::Arr(_) | CValue::Obj(_))) {
            let united = only_united(root, name);
            let say = |v: &CValue, kind: &str, unit: Option<&str>| {
                if united {
                    say_united(name, v, kind, unit)
                } else {
                    say(name, v, kind, unit)
                }
            };
            *value = crate::units::typed(value, schema, root, &say).map_err(of_step)?;
        }
    }
    for (name, value) in values {
        let known = names.contains(&name);
        let place = args.entry(name).or_insert_with(|| CValue::Obj(BTreeMap::new()));
        if let CValue::Obj(place) = place {
            if known || (place.is_empty() && value != CValue::Null) {
                place.insert("literal".to_string(), value);
            }
        }
    }
    Ok(())
}

/// Whether there is a number without a unit in `v`, plain or as a text, alone or in a list with commas. A member
/// `unit` is that of the others.
pub(crate) fn bare(v: &CValue) -> bool {
    match v {
        CValue::Num(x) => *x != 0.0,
        CValue::Str(s) => s.split(',').any(|x| x.trim().parse::<f64>().is_ok_and(|x| x != 0.0)),
        CValue::Arr(all) => all.iter().any(bare),
        CValue::Obj(o) => match o.get("unit") {
            Some(CValue::Str(unit)) if !unit.trim().is_empty() => false,
            _ => o.values().any(bare),
        },
        _ => false,
    }
}

/// [`bare`] for a command that nobody knows, whose texts nobody can read: any number that stands alone in one.
fn bare_somewhere(v: &CValue) -> bool {
    match v {
        CValue::Str(s) => {
            let apart = |c: char| c.is_whitespace() || ",;:=/()[]{}\"".contains(c);
            s.split(apart).any(|x| x.parse::<f64>().is_ok_and(|x| x != 0.0))
        }
        CValue::Arr(all) => all.iter().any(bare_somewhere),
        CValue::Obj(o) => bare(v) && o.values().any(bare_somewhere),
        v => bare(v),
    }
}

/// The arguments of a command that this program does not know, as an old or a newer program can have one: whether a
/// number is a length nobody can say, so none is kept.
fn unknown(cmd: &str, args: &mut BTreeMap<String, CValue>) -> Result<(), String> {
    for (name, given) in args.iter_mut() {
        let source = if let CValue::Obj(o) = &*given { o.get("expr").cloned() } else { None };
        let constant = |v: &CValue| matches!(v, CValue::Str(s) if s.trim().parse::<f64>().is_ok_and(|x| x != 0.0));
        if source.as_ref().is_some_and(constant) || literal(given).is_some_and(|v| bare_somewhere(v)) {
            return Err(format!(
                "this version of the program does not know {}, so it cannot say whether the number in `{}` is a \
                 length, an area or an angle. Give it in a file, as --params -, where such numbers are in metres, \
                 square metres and radians",
                escaped(cmd, 80),
                escaped(name, 60)
            ));
        }
    }
    Ok(())
}

/// The arguments of a step without a command, such as a call: a name counts in whatever command it means a
/// length, an area or an angle.
fn unnamed(args: &mut BTreeMap<String, CValue>, schemas: &BTreeMap<String, CValue>) -> Result<(), String> {
    let in_unit = args.contains_key("unit") || args.contains_key("length_unit");
    for (arg, given) in args.iter_mut() {
        let Some(value) = literal(given) else { continue };
        let inside = INSIDE.iter().any(|(_, all)| all.contains(&arg.as_str()));
        if inside && !in_unit && has_length(value) {
            return Err(format!("the lengths in `{arg}` have no unit. Give `unit` with them, such as mm or in"));
        }
        let mut said = Vec::new();
        let mut other = false;
        for root in schemas.values() {
            let Some(schema) = param(root, arg) else { continue };
            match crate::units::typed(value, schema, root, &|v, kind, unit| say(arg, v, kind, unit)) {
                Ok(v) if v == *value => other = true,
                Ok(v) if !said.contains(&v) => said.push(v),
                Ok(_) => {}
                // Of another command the text may be right as it is.
                Err(why) if has_length(value) => return Err(why),
                Err(_) => other = true,
            }
        }
        // Commands whose parameter is a text take it as it was typed, but an area, which they take in square metres.
        let mut taken = None;
        for (cmd, name, kind) in WRITTEN.iter().filter(|(_, name, _)| name == arg) {
            let mut one = BTreeMap::from([(name.to_string(), value.clone())]);
            check(cmd, &BTreeSet::from([name.to_string()]), &mut one)?;
            taken = one.remove(*name).filter(|_| *kind == "area").or(taken);
        }
        if let Some(taken) = taken {
            *value = taken;
            continue;
        }
        match (said.as_slice(), other) {
            ([one], false) => *value = one.clone(),
            ([one, ..], true) if matches!(value, CValue::Str(_)) => {
                let one = String::from_utf8(fid_canon::to_canonical_bytes(one).unwrap_or_default()).unwrap_or_default();
                return Err(format!(
                    "`{arg}` is a text in one command and a length, an area or an angle in another, and this step does \
                     not say which. For the second write {{\"literal\": {one}}}"
                ));
            }
            _ => {}
        }
    }
    Ok(())
}

/// A length as the decimal of its metres, exactly.
pub(crate) fn in_metres(raw: &str) -> Result<String, String> {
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
    let raw = &letters(raw);
    let bad = || format!("`{}` is not a length with a unit, such as 0.1mm or 0.1in", escaped(raw, 60));
    let (value, unit) = split_quantity(raw).ok_or_else(bad)?;
    if unit.is_empty() {
        without_unit(value, "length").map_err(|advice| format!("`{}` has no unit{advice}", escaped(value, 60)))?;
        return Ok("0".to_string());
    }
    let factor = METRES.iter().find(|(name, _)| *name == unit).ok_or_else(bad)?.1;
    let product = |a: &str, b: &str| Decimal::parse(a).ok()?.mul(&Decimal::parse(b).ok()?).ok();
    product(value, factor)
        .map(|metres| metres.to_string())
        .ok_or_else(|| format!("`{}` has too many digits, or is too large or too small", escaped(raw, 60)))
}

/// `raw` with a unit that starts with the sign for micro written as the bus knows it.
pub(crate) fn letters(raw: &str) -> String {
    match split_quantity(raw) {
        Some((value, "\u{b5}m" | "\u{3bc}m")) => format!("{value}um"),
        _ => raw.to_string(),
    }
}

/// An area as the decimal of its square metres, exactly; none for what is no area with a unit.
pub(crate) fn in_square_metres(value: &str, unit: &str) -> Option<String> {
    const SQUARE_METRES: [(&str, &str); 6] = [
        ("m2", "1"),
        ("cm2", "0.0001"),
        ("mm2", "0.000001"),
        ("um2", "0.000000000001"),
        ("in2", "0.00064516"),
        ("ft2", "0.09290304"),
    ];
    let unit = unit.replace(['\u{b5}', '\u{3bc}'], "u").replace('\u{b2}', "2");
    let factor = SQUARE_METRES.iter().find(|(name, _)| *name == unit)?.1;
    if factor == "1" {
        return Some(value.to_string());
    }
    Some(Decimal::parse(value).ok()?.mul(&Decimal::parse(factor).ok()?).ok()?.to_string())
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
    let raw = &letters(raw);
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
        given if kind == "area" => given
            .and_then(|(value, unit)| in_square_metres(value, unit))
            .ok_or_else(|| format!("`{}` is not an area with a unit, such as {}", escaped(raw, 60), such_as(kind))),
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
        "area" => "100mm2 or 0.1m2",
        "angle" => "0.1deg or 0.1rad",
        _ => "",
    }
}

/// The planes of a section, `<kind>:<key>=<value>,...`, with their units as the command knows them: every place,
/// step and extent has one.
fn planes(raw: &str) -> Result<String, String> {
    let Some((kind, keys)) = raw.split_once(':') else { return Ok(raw.to_string()) };
    let mut all = Vec::new();
    for item in keys.split(',') {
        let (key, value) = item.split_once('=').unwrap_or((item, ""));
        let quantity = match key.trim().to_ascii_lowercase().as_str() {
            "sweep" => "angle",
            "step" if kind.trim().eq_ignore_ascii_case("radial") => "angle",
            "extent" | "point" | "step" | "x" | "x0" | "y" | "y0" | "z" | "z0" => "length",
            _ => {
                all.push(item.to_string());
                continue;
            }
        };
        let mut parts = Vec::new();
        for part in value.split('/') {
            let bare =
                split_quantity(part.trim()).map_or(part.trim().parse::<f64>().is_ok(), |(_, unit)| unit.is_empty());
            if let Some(why) = without_unit(part.trim(), quantity).err().filter(|_| bare) {
                return Err(format!("`{}` of `{}` has no unit{why}", escaped(part.trim(), 60), key.trim()));
            }
            let known = letters(part.trim());
            parts.push(if known == part.trim() { part.to_string() } else { known });
        }
        all.push(if item.contains('=') { format!("{key}={}", parts.join("/")) } else { item.to_string() });
    }
    Ok(format!("{kind}:{}", all.join(",")))
}

/// The translation of a typed rigid motion has the unit of `length_unit`, which nobody may leave out,
/// unless it is zero.
fn motion(typed: &BTreeSet<String>, values: &mut BTreeMap<String, CValue>) -> Result<(), String> {
    let united = |x: &CValue| match x {
        CValue::Str(s) => split_quantity(s.trim()).is_some_and(|(_, unit)| !unit.is_empty()),
        _ => false,
    };
    if let Some(CValue::Arr(all)) = values.get("translation").filter(|_| typed.contains("translation")) {
        if all.iter().any(united) {
            return Err(
                "`translation` takes plain numbers here, and the unit of all three beside them: --translation \
                        2000,0,0 --length-unit mm"
                    .to_string(),
            );
        }
    }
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
