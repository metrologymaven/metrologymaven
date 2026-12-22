//! Shorthands of the documented selection, frame and index commands (`GEO.SEL.CMD`,
//! `GEO.FRAME.CMD`, `GEO.INDEX.CMD`, `GEO.TYPES.REG`) and of the dependency commands
//! (`CORE.DEP.EDGE`, `CORE.DEP.PROP`). They are written out as the ordinary typed
//! flags before those are read, so that the checks for repeats, limits, policy and schema stay in
//! force. No other command is touched.

use std::collections::BTreeMap;

use fid_canon::{to_canonical_bytes, CValue};

use crate::args::{split_quantity, without_unit};

/// Most indexes one `--indices` may stand for; the command accepts no more either.
const MAX_INDICES: u64 = 1_000_000;

/// The flags that the arguments without a flag stand for, in their order.
fn positionals(cmd: &str) -> Option<&'static [&'static str]> {
    Some(match cmd {
        "geo.apply_transform@1" | "geo.build_index@1" | "geo.describe_element@1" => &["--element"],
        "geo.query_box@1" | "geo.query_knn@1" | "geo.query_radius@1" => &["--element"],
        "geo.create_selection@1" | "geo.query_selection@1" | "geo.resolve_selection@1" => &["--target"],
        "geo.describe_selection@1" | "geo.grow_selection@1" | "geo.reevaluate_selection@1" => &["--selection"],
        "geo.combine_selection@1" => &["--a", "--b"],
        "geo.delete_frame@1" | "geo.set_transform@1" => &["--frame"],
        "project.set_recompute_mode@1" => &["--mode"],
        "project.show_dependencies@1" => &["--element"],
        "geo.convert_units@1" | "geo.create_frame@1" | "geo.project_points@1" | "geo.resolve_transform@1" => &[],
        _ => return None,
    })
}

/// Flags without a value.
const SWITCHES: [&str; 6] = ["--json", "--si", "--dry-run", "--app", "--confirm-human", "--version"];

/// The parameters that may name an approved JSON file instead.
pub(crate) fn from_file(cmd: &str, flag: &str) -> bool {
    match cmd {
        "geo.resolve_selection@1" => matches!(flag, "--camera" | "--lasso" | "--pick"),
        "geo.query_knn@1" | "geo.query_radius@1" => flag == "--points",
        "geo.query_selection@1" => flag == "--query",
        _ => false,
    }
}

/// Takes the query points of a file: a list of `[x, y, z]` in metres, or an object with that list as
/// `points` and the `frame` they are in.
pub(crate) fn points(document: CValue, values: &mut BTreeMap<String, CValue>) -> Result<(), String> {
    let (points, frame) = match document {
        CValue::Obj(mut o) => {
            let taken = (o.remove("points"), o.remove("frame"));
            if !o.is_empty() {
                return Err("the file holds more than points and frame".to_string());
            }
            taken
        }
        list => (Some(list), None),
    };
    let Some(points @ CValue::Arr(_)) = points else { return Err("the file holds no list of points".to_string()) };
    if values.insert("points".to_string(), points).is_some() {
        return Err("give the points once".to_string());
    }
    if let Some(frame) = frame {
        if values.insert("frame".to_string(), frame.clone()).is_some_and(|given| given != frame) {
            return Err("the frame in the file is not the one of --frame".to_string());
        }
    }
    Ok(())
}

/// The arguments with every shorthand written out, or `None` for a command without any.
pub(crate) fn expand(cmd: &str, rest: &[String]) -> Result<Option<Vec<String>>, String> {
    let Some(names) = positionals(cmd) else { return Ok(None) };
    let mut names = names.iter();
    let mut out = Vec::new();
    let mut args = rest.iter().peekable();
    while let Some(arg) = args.next() {
        if !arg.starts_with('-') {
            match names.next() {
                Some(name) => out.push(format!("{name}={arg}")),
                None => return Err(format!("unexpected argument `{}`", crate::args::escaped(arg, 60))),
            }
            continue;
        }
        let (flag, inline) = match arg.split_once('=') {
            Some((flag, value)) => (flag, Some(value)),
            None => (arg.as_str(), None),
        };
        if SWITCHES.contains(&flag) {
            out.push(arg.clone());
            continue;
        }
        let bare = [("geo.grow_selection@1", "--shrink"), ("project.show_dependencies@1", "--transitive")];
        if inline.is_none() && bare.contains(&(cmd, flag)) {
            let value = args.next_if(|next| matches!(next.as_str(), "true" | "false"));
            out.push(format!("{flag}={}", value.map_or("true", String::as_str)));
            continue;
        }
        let Some(value) = inline.or_else(|| args.next().map(String::as_str)) else {
            // The ordinary reading says which flag has no value.
            out.push(arg.clone());
            continue;
        };
        match (cmd, flag) {
            ("geo.create_selection@1", "--indices") => indices(value, &mut out)?,
            ("geo.create_frame@1" | "geo.set_transform@1", "--translation") if !value.starts_with('{') => {
                for part in value.split(',') {
                    out.push(format!("--translation={}", length(part)?));
                }
            }
            ("geo.create_frame@1" | "geo.set_transform@1", "--rotation-euler") => {
                out.push(format!("--rotation={}", object([("angles", value), ("kind", "euler")])?));
            }
            ("geo.query_box@1", "--min" | "--max") => {
                for part in value.split(',') {
                    out.push(format!("{flag}={}", part.trim()));
                }
            }
            // These two take the length as one text.
            ("geo.project_points@1", "--max-distance") | ("geo.query_radius@1", "--radius")
                if !value.starts_with('{') =>
            {
                out.push(match split_quantity(value.trim()) {
                    Some((number, "")) => format!("{flag}={number}{}", unit_of_zero(number)?),
                    _ => format!("{flag}={value}"),
                });
            }
            ("geo.grow_selection@1", "--radius") if !value.starts_with('{') => {
                out.push(format!("--radius={}", length(value)?));
            }
            _ => out.push(format!("{flag}={value}")),
        }
    }
    // The index of the points is the one that every element has.
    if cmd == "geo.build_index@1" && !out.iter().any(|arg| arg.starts_with("--kind")) {
        out.push("--kind=point".to_string());
    }
    Ok(Some(out))
}

fn object<const N: usize>(members: [(&str, &str); N]) -> Result<String, String> {
    let members: BTreeMap<_, _> =
        members.into_iter().map(|(k, v)| (k.to_string(), CValue::Str(v.to_string()))).collect();
    let bytes = to_canonical_bytes(&CValue::Obj(members)).map_err(|e| e.to_string())?;
    String::from_utf8(bytes).map_err(|e| e.to_string())
}

/// The unit that is sent for a length without one, which only zero may be.
fn unit_of_zero(number: &str) -> Result<&'static str, String> {
    without_unit(number, "length")
        .map_err(|advice| format!("`{}` has no unit{advice}", crate::args::escaped(number, 60)))
}

/// `10 mm` as an authored length, digits and unit as typed.
fn length(raw: &str) -> Result<String, String> {
    match split_quantity(raw.trim()) {
        Some((value, "")) => object([("text", value), ("unit", unit_of_zero(value)?)]),
        Some((value, unit)) => object([("text", value), ("unit", unit)]),
        None => Err(format!("`{}` is not a length with a unit, such as 10 mm", crate::args::escaped(raw, 60))),
    }
}

/// `1-10,20` as one flag for each index; both ends of a range belong to it.
fn indices(raw: &str, out: &mut Vec<String>) -> Result<(), String> {
    let bad = |part: &str| {
        format!("`{}` is neither an index nor a range of indexes such as 1-10", crate::args::escaped(part, 60))
    };
    let number = |s: &str| if s.bytes().all(|b| b.is_ascii_digit()) { s.parse::<u64>().ok() } else { None };
    let mut total = 0u64;
    for part in raw.split(',').map(str::trim) {
        let (first, last) = part.split_once('-').unwrap_or((part, part));
        let (Some(first), Some(last)) = (number(first.trim()), number(last.trim())) else { return Err(bad(part)) };
        let count = last.checked_sub(first).ok_or_else(|| bad(part))?.saturating_add(1);
        total = total.saturating_add(count);
        if total > MAX_INDICES {
            return Err(format!("more than {MAX_INDICES} indexes"));
        }
        out.extend((first..=last).map(|i| format!("--indices={i}")));
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::expand;

    fn run(cmd: &str, args: &[&str]) -> Result<Vec<String>, String> {
        let args: Vec<String> = args.iter().map(|a| (*a).to_string()).collect();
        expand(cmd, &args).map(Option::unwrap)
    }

    #[test]
    fn shorthands_become_ordinary_flags() {
        assert_eq!(
            run("geo.create_selection@1", &["T", "--indices", "1-3, 7", "--json"]).unwrap(),
            ["--target=T", "--indices=1", "--indices=2", "--indices=3", "--indices=7", "--json"]
        );
        assert_eq!(
            run("geo.combine_selection@1", &["--op", "union", "A", "B"]).unwrap(),
            ["--op=union", "--a=A", "--b=B"]
        );
        assert_eq!(
            run("geo.create_frame@1", &["--translation", "10 mm,-1e-3m,0 mm", "--rotation-euler", "ZYX:0,0,90deg"])
                .unwrap(),
            [
                r#"--translation={"text":"10","unit":"mm"}"#,
                r#"--translation={"text":"-1e-3","unit":"m"}"#,
                r#"--translation={"text":"0","unit":"mm"}"#,
                r#"--rotation={"angles":"ZYX:0,0,90deg","kind":"euler"}"#
            ]
        );
        assert_eq!(
            run("geo.grow_selection@1", &["S", "--radius", "5mm", "--shrink"]).unwrap(),
            ["--selection=S", r#"--radius={"text":"5","unit":"mm"}"#, "--shrink=true"]
        );
        // A value that starts with a sign is still the value of its flag.
        assert_eq!(run("geo.query_box@1", &["E", "--min", "-1 m"]).unwrap(), ["--element=E", "--min=-1 m"]);
        assert_eq!(super::expand("cloud.orient_normals@1", &[]).unwrap(), None);
    }

    #[test]
    fn what_is_not_clear_is_refused() {
        for spec in ["", "1,", "5-3", "-1", "1-2-3", "a", "0-1000000", "+1", "0-18446744073709551615"] {
            assert!(run("geo.create_selection@1", &["T", "--indices", spec]).is_err(), "{spec:?}");
        }
        for spec in ["10,5 mm,0 mm,0 mm", "10,0,5", "mm,0 mm,0 mm", ""] {
            assert!(run("geo.create_frame@1", &["--translation", spec]).is_err(), "{spec:?}");
        }
        assert!(run("geo.describe_element@1", &["A", "B"]).is_err());
        assert!(run("geo.create_frame@1", &["part_a"]).is_err());
    }
}
