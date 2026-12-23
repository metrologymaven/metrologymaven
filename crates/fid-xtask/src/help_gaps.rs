//! `cargo xtask help-gaps --manifest <registry manifest json>`: the parameters that `fid ... --help` cannot
//! explain, because the registry has no description of them, and the commands without an example.
//! One line a command; owners of the commands fill the texts in where the commands are defined. Exit 0
//! whether there are any or not. The gate is `tests/help_gaps.rs`: `ci/help-gaps.txt` has both numbers for
//! each domain, which may only go down.

use crate::qual::input;
use fid_canon::{parse_with_limits, CValue};
use std::collections::BTreeMap;
use std::path::Path;
use std::process::ExitCode;

pub const USAGE: &str = "usage: cargo xtask help-gaps --manifest <registry manifest json>";

/// `<command>: <parameter> ...` for every command on the command line that has gaps, then a summary.
pub fn gaps(manifest: &CValue) -> Option<Vec<String>> {
    let CValue::Obj(m) = manifest else { return None };
    let CValue::Arr(commands) = m.get("commands")? else { return None };
    let (mut out, mut open, mut all, mut no_example) = (Vec::new(), 0, 0, 0);
    for c in commands {
        let CValue::Obj(c) = c else { return None };
        let (CValue::Str(id), CValue::Obj(schema)) = (c.get("id")?, c.get("params_schema")?) else { return None };
        if !matches!(c.get("exposure"), Some(CValue::Arr(on)) if on.contains(&CValue::Str("cli".into()))) {
            continue;
        }
        let example = matches!(schema.get("examples"), Some(CValue::Arr(e)) if !e.is_empty());
        no_example += usize::from(!example);
        let none = BTreeMap::new();
        let properties = if let Some(CValue::Obj(p)) = schema.get("properties") { p } else { &none };
        all += properties.len();
        let missing: Vec<&str> = properties.iter().filter(|(_, p)| !explained(p)).map(|(n, _)| n.as_str()).collect();
        open += missing.len();
        if !missing.is_empty() || !example {
            let note = if example { "" } else { " (no example)" };
            out.push(format!("{id}:{note}{}", missing.iter().map(|m| format!(" {m}")).collect::<String>()));
        }
    }
    out.sort();
    out.push(format!("{open} of {all} parameters have no description; {no_example} commands have no example"));
    Some(out)
}

/// By domain, from the lines of [`gaps`]: parameters without a description, and commands without an example.
/// As `ci/help-gaps.txt` has them: `<domain> <parameters> <commands>`, sorted.
pub fn counts(gaps: &[String]) -> BTreeMap<String, [usize; 2]> {
    let mut out: BTreeMap<String, [usize; 2]> = BTreeMap::new();
    for (id, missing) in gaps.iter().filter_map(|line| line.split_once(':')) {
        let of = out.entry(id.split('.').next().unwrap_or(id).to_string()).or_default();
        let parameters = missing.replace(" (no example)", "");
        of[0] += parameters.split_whitespace().count();
        of[1] += usize::from(parameters != missing);
    }
    out
}

/// Whether the help has a text for it: its own, or that of the only alternative to `null`.
fn explained(p: &CValue) -> bool {
    let CValue::Obj(p) = p else { return false };
    if matches!(p.get("description"), Some(CValue::Str(s)) if !s.trim().is_empty()) {
        return true;
    }
    let null = |w: &&CValue| !matches!(w, CValue::Obj(w) if w.get("type") == Some(&CValue::Str("null".into())));
    ["oneOf", "anyOf"].iter().any(|key| match p.get(*key) {
        Some(CValue::Arr(ways)) => {
            matches!(ways.iter().filter(null).collect::<Vec<_>>().as_slice(), [only] if explained(only))
        }
        _ => false,
    })
}

pub fn cli(args: &[String]) -> ExitCode {
    let [flag, file] = args else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    if flag != "--manifest" {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    }
    let read = input::read(Path::new(file));
    let parsed = read.and_then(|b| parse_with_limits(&b, input::MAX_INPUT_BYTES, 64).map_err(|e| e.code().to_string()));
    match parsed.map(|m| gaps(&m)) {
        Ok(Some(lines)) => {
            lines.iter().for_each(|l| println!("{l}"));
            ExitCode::SUCCESS
        }
        Ok(None) => {
            eprintln!("help-gaps: {file}: not a registry manifest");
            ExitCode::from(2)
        }
        Err(e) => {
            eprintln!("help-gaps: {file}: {e}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn a_parameter_without_a_text_is_listed() {
        let m = r#"{"commands":[
            {"id":"b.x","exposure":["cli"],"params_schema":{"properties":{"p":{"type":"string"},"q":{"description":"Q."},
             "r":{"anyOf":[{"type":"null"},{"type":"string","description":"R."}]},"s":{"description":" "}}}},
            {"id":"a.y","exposure":["cli"],"params_schema":{"examples":[{}],"properties":{}}},
            {"id":"c.z","exposure":["mcp"],"params_schema":{"properties":{"p":{}}}}]}"#;
        let got = gaps(&fid_canon::parse(m.as_bytes()).unwrap()).unwrap();
        assert_eq!(got, ["b.x: (no example) p s", "2 of 4 parameters have no description; 1 commands have no example"]);
        assert_eq!(counts(&got), BTreeMap::from([("b".to_string(), [2, 1])]));
        assert_eq!(gaps(&CValue::Null), None);
    }
}
