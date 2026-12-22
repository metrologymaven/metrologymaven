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
//! A file of format 1 is one without `locked`. A member, a format or a rule that this version cannot follow
//! is a refusal that names it. A default in `values` that is no setting, or has a wrong value, is ignored,
//! and whoever reads the file says so ([`Content::ignored`]).

use super::super::check::validate_value;
use super::super::files::{value_bytes, FILE_FORMAT, MAX_FILE_BYTES};
use super::super::{is_valid_key, SettingsRegistry, MAX_SETTINGS};
use fid_canon::{digest_bytes, parse_with_limits, CValue, CanonError};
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
    /// Something of another version, in words.
    Unknown(String),
    /// A mistake, in words.
    Rule(String),
}

/// On one line and short: the file is not to be trusted with the terminal.
pub(crate) fn shown(s: &str) -> String {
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
    let not_settings = |why: String| Fault::Rule(format!("it is not a settings file: {why}"));
    let mut o = match parse_with_limits(bytes, most, MAX_DEPTH) {
        Ok(CValue::Obj(o)) => o,
        Ok(_) => return Err(not_settings("its content is not in {}".to_string())),
        Err(CanonError::Syntax(at)) => {
            let line = bytes.iter().take(at).filter(|b| **b == b'\n').count().saturating_add(1);
            return Err(not_settings(format!("line {line} is not JSON, or something before it is missing")));
        }
        Err(CanonError::DuplicateKey(key)) => {
            return Err(not_settings(format!("\"{}\" is there twice", shown(&key))));
        }
        Err(CanonError::InvalidUtf8) => return Err(not_settings("it is not text in UTF-8".to_string())),
        Err(CanonError::InputLimit) => return Err(not_settings("it is too large or nested too deep".to_string())),
        Err(CanonError::NonFiniteNumber) => return Err(not_settings("a number in it is too large".to_string())),
    };
    let Some(CValue::Str(format)) = o.remove("format") else {
        return Err(not_settings(format!("it has no \"format\": \"{MACHINE_FORMAT}\"")));
    };
    let members: &[&str] = match format.as_str() {
        FILE_FORMAT => &["values"],
        MACHINE_FORMAT => &["values", "locked", "description"],
        _ => return Err(Fault::Unknown(format!("the format \"{}\"", shown(&format)))),
    };
    if let Some(extra) = o.keys().find(|k| !members.contains(&k.as_str())) {
        if ["locked", "description"].contains(&extra.as_str()) {
            return Err(Fault::Rule(format!(
                "\"{extra}\" needs \"format\": \"{MACHINE_FORMAT}\", and the file has \"{FILE_FORMAT}\""
            )));
        }
        return Err(Fault::Unknown(format!("the member \"{}\"", shown(extra))));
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

    /// The names in `values` that are no settings, in words; they are ignored.
    pub fn ignored(&self, registry: &SettingsRegistry) -> Vec<String> {
        let unknown = self.values.keys().filter(|k| registry.get(k).is_none());
        let mut out: Vec<String> = unknown.map(|k| format!("there is no setting {k}; it is ignored")).collect();
        if self.malformed_keys > 0 {
            out.push(format!("{} names in \"values\" cannot be names of settings; ignored", self.malformed_keys));
        }
        out
    }
}

fn shown_long(s: &str) -> String {
    s.chars().flat_map(char::escape_debug).take(300).collect()
}
