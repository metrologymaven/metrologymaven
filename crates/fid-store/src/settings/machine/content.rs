//! What a machine file says (D-112): `values`, defaults for the computer that a user may change where the
//! key allows it, and `locked`, which holds before every scope and which nobody changes in the program.
//!
//! ```json
//! {
//!   "format": "fid-settings/2",
//!   "description": "Fleet settings 7",
//!   "values": { "bus.fs_roots": [] },
//!   "locked": { "report.grid_pitch": 25 }
//! }
//! ```
//!
//! A file of format 1 is one without `locked`. Nothing in the file is passed over: a member, a format or a
//! rule that this version cannot follow is a refusal that names it.

use super::super::check::validate_value;
use super::super::files::{value_bytes, FILE_FORMAT, MAX_FILE_BYTES};
use super::super::{is_valid_key, SettingsRegistry, MAX_SETTINGS};
use fid_canon::{digest_bytes, parse_with_limits, CValue};
use fid_types::Digest;
use std::collections::BTreeMap;

/// `format` of a machine file with `locked`.
pub const MACHINE_FORMAT: &str = "fid-settings/2";
/// Deepest nesting read from the file.
const MAX_DEPTH: usize = 64;

/// What the file says, by key.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Content {
    pub values: BTreeMap<String, CValue>,
    pub locked: BTreeMap<String, CValue>,
    /// Members of `values` whose name is no key; ignored with a warning when read.
    pub malformed_keys: usize,
    /// The SHA-256 of the file; `None` without one.
    pub digest: Option<Digest>,
}

/// Why the content is not used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Fault {
    /// No settings file at all.
    NotSettings,
    /// Something of another version, in words.
    Unknown(String),
    /// A mistake, in words.
    Rule(String),
}

/// On one line and short: the file is not to be trusted with the terminal.
fn shown(s: &str) -> String {
    s.chars().flat_map(char::escape_debug).take(80).collect()
}

fn table(o: &mut BTreeMap<String, CValue>, name: &str) -> Result<BTreeMap<String, CValue>, Fault> {
    match o.remove(name) {
        None => Ok(BTreeMap::new()),
        Some(CValue::Obj(t)) if t.len() <= MAX_SETTINGS => Ok(t),
        Some(CValue::Obj(_)) => Err(Fault::Rule(format!("\"{name}\" has more than {MAX_SETTINGS} settings"))),
        Some(_) => Err(Fault::Rule(format!("\"{name}\" is not a list of settings with their values in {{}}"))),
    }
}

/// Reads the bytes of a machine file.
pub(crate) fn read(bytes: &[u8]) -> Result<Content, Fault> {
    let most = usize::try_from(MAX_FILE_BYTES).unwrap_or(usize::MAX);
    let Ok(CValue::Obj(mut o)) = parse_with_limits(bytes, most, MAX_DEPTH) else { return Err(Fault::NotSettings) };
    let Some(CValue::Str(format)) = o.remove("format") else { return Err(Fault::NotSettings) };
    let members: &[&str] = match format.as_str() {
        FILE_FORMAT => &["values"],
        MACHINE_FORMAT => &["values", "locked", "description"],
        _ => return Err(Fault::Unknown(format!("the format \"{}\"", shown(&format)))),
    };
    if let Some(extra) = o.keys().find(|k| !members.contains(&k.as_str())) {
        let hint = if extra == "locked" { format!(" in the format {FILE_FORMAT}") } else { String::new() };
        return Err(Fault::Unknown(format!("the member \"{}\"{hint}", shown(extra))));
    }
    if !matches!(o.get("description"), None | Some(CValue::Str(_))) {
        return Err(Fault::Rule("\"description\" is not a text".to_string()));
    }
    let mut values = table(&mut o, "values")?;
    let locked = table(&mut o, "locked")?;
    if let Some(bad) = locked.keys().find(|k| !is_valid_key(k)) {
        return Err(Fault::Rule(format!("\"{}\" in \"locked\" is not the name of a setting", shown(bad))));
    }
    if let Some(both) = locked.keys().find(|k| values.contains_key(*k)) {
        return Err(Fault::Rule(format!("{both} is in \"values\" and in \"locked\"; it can be in one of them only")));
    }
    let all = values.len();
    values.retain(|k, _| is_valid_key(k));
    let malformed_keys = all.saturating_sub(values.len());
    Ok(Content { values, locked, malformed_keys, digest: Some(Digest::from_bytes(digest_bytes(bytes).0)) })
}

impl Content {
    /// Checks everything that is a rule of the administrator: all of `locked`, and the settings in `values`
    /// that only an administrator sets. `further` is what a schema does not say about a value. Another
    /// value that is wrong is ignored with a warning when it is read.
    pub fn check(
        &self,
        registry: &SettingsRegistry,
        further: &dyn Fn(&str, &CValue) -> Result<(), String>,
    ) -> Result<(), String> {
        let rules = self.values.iter().filter(|(k, _)| registry.get(k).is_some_and(|d| d.admin()));
        let tables = [("locked", self.locked.iter().collect::<Vec<_>>()), ("values", rules.collect())];
        for (table, rules) in tables {
            for (key, value) in rules {
                let declared =
                    registry.get(key).ok_or_else(|| format!("there is no setting {key}, which is in \"{table}\""))?;
                value_bytes(value)
                    .and_then(|_| validate_value(declared.schema(), value).map_err(|e| e.to_string()))
                    .and_then(|()| further(key, value))
                    .map_err(|why| format!("the value of {key} in \"{table}\" is not valid: {}", shown_long(&why)))?;
            }
        }
        Ok(())
    }
}

fn shown_long(s: &str) -> String {
    s.chars().flat_map(char::escape_debug).take(300).collect()
}
