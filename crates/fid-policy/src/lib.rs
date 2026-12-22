//! The managed policy file of a computer (spec node `PLAT.DEPLOY.MCONF`): settings that an
//! administrator locks for everybody.
//!
//! [`ManagedPolicy::parse`] understands the bytes of a `policy.toml`. Every setting in it has that
//! value whatever the project, the user or the default say ([`effective`]). Without the file nothing
//! is locked. A file that cannot be used is an error that names the file, the line and the key; the
//! program must not start then, because it would ignore what the administrator wants.
//!
//! This crate opens no file. The program reads the policy beside the machine settings, with the same
//! check that only an administrator can change it (D-101; D-112 rule 6): `read_machine_file` of
//! `fid-store`.
//!
//! ```toml
//! [meta]
//! description = "Fleet policy 7"
//!
//! [telemetry]
//! enabled = false
//!
//! [io]
//! export_roots = ["D:/QA/exports"]
//! ```
//!
//! The tables mirror the keys: this sets `telemetry.enabled` and `io.export_roots`. Which keys there
//! are, and which values, is known to the settings layer ([`SettingsSchema`]). Values are given to
//! it as JSON values, so that it needs no TOML; a date has no JSON form and is refused.
//!
//! Nothing here touches the network.

use fid_canon::{digest_bytes, to_canonical_bytes, CValue};
use fid_types::Digest;
use std::collections::BTreeMap;
use std::fmt;
use std::ops::Range;
use std::path::PathBuf;
use toml_edit::{ImDocument, Item, TableLike, Value};

/// The name of the policy file.
pub const POLICY_FILE: &str = "policy.toml";
/// Largest policy file, in bytes.
pub const MAX_POLICY_BYTES: usize = 256 * 1024;
/// The table about the file itself; it locks nothing.
const META: &str = "meta";

// ------------------------------------------------------------------ schema and errors

/// Why the settings layer does not take a value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SchemaError {
    /// There is no setting of this name.
    UnknownKey,
    /// The value is not one of this setting; the text says why and does not repeat the value.
    BadValue(String),
}

/// The settings that there are.
pub trait SettingsSchema {
    /// Whether `key` is a setting. A table that is not one is a group of settings.
    fn knows(&self, key: &str) -> bool;
    /// The value to lock `key` to, for a value from the file.
    fn validate(&self, key: &str, value: &CValue) -> Result<CValue, SchemaError>;
}

/// Why a policy file cannot be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyFault {
    /// More than [`MAX_POLICY_BYTES`].
    TooLarge,
    /// Not TOML in UTF-8.
    Parse { line: usize, message: String },
    /// A key that is no setting.
    UnknownKey { key: String, line: usize },
    /// A value that the setting does not take.
    BadValue { key: String, line: usize, why: String },
}

/// A policy file that cannot be used. The program must refuse to start with this message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyError {
    pub path: PathBuf,
    pub fault: PolicyFault,
}

impl PolicyFault {
    /// Stable machine-readable code.
    pub fn code(&self) -> &'static str {
        match self {
            PolicyFault::TooLarge => "too_large",
            PolicyFault::Parse { .. } => "parse",
            PolicyFault::UnknownKey { .. } => "unknown_key",
            PolicyFault::BadValue { .. } => "bad_value",
        }
    }
}

/// `s` on one line of at most 120 characters: the file is not to be trusted with the terminal.
fn shown(s: &str) -> String {
    s.chars().flat_map(char::escape_debug).take(120).collect()
}

impl fmt::Display for PolicyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the policy file {}", self.path.display())?;
        match &self.fault {
            PolicyFault::TooLarge => write!(f, " is larger than {MAX_POLICY_BYTES} bytes"),
            PolicyFault::Parse { line, message } => write!(f, ", line {line}: {}", shown(message)),
            PolicyFault::UnknownKey { key, line } => write!(f, ", line {line}: there is no setting {}", shown(key)),
            PolicyFault::BadValue { key, line, why } => write!(f, ", line {line}: {}: {}", shown(key), shown(why)),
        }
    }
}

impl std::error::Error for PolicyError {}

/// Something about the policy file that an administrator should know. See each for whether the policy applies.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum PolicyWarning {
    /// There is no policy file, but somebody who is no administrator could have removed it: the text
    /// says why. Nothing is locked.
    MayBeMissing(String),
    /// There is a policy file on a system where none is read. It locks nothing.
    NotReadHere,
}

impl PolicyWarning {
    pub fn as_str(&self) -> &'static str {
        match self {
            PolicyWarning::MayBeMissing(_) => "policy_may_be_missing",
            PolicyWarning::NotReadHere => "policy_not_read_here",
        }
    }
}

// ------------------------------------------------------------------ the policy

/// The settings that a policy file locks; none without one.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ManagedPolicy {
    digest: Option<Digest>,
    locked: BTreeMap<String, CValue>,
    warnings: Vec<PolicyWarning>,
}

impl ManagedPolicy {
    /// No policy, with something that an administrator should know about that.
    pub fn none_with(warning: PolicyWarning) -> ManagedPolicy {
        ManagedPolicy { warnings: vec![warning], ..ManagedPolicy::default() }
    }

    /// The policy in the bytes of a file.
    pub fn parse(bytes: &[u8], schema: &dyn SettingsSchema) -> Result<ManagedPolicy, PolicyFault> {
        if bytes.len() > MAX_POLICY_BYTES {
            return Err(PolicyFault::TooLarge);
        }
        let text = std::str::from_utf8(bytes).map_err(|e| PolicyFault::Parse {
            line: line_at(bytes, e.valid_up_to()),
            message: "the text is not UTF-8".to_string(),
        })?;
        let line = |span: Option<Range<usize>>| line_at(bytes, span.map_or(0, |s| s.start));
        let document = ImDocument::parse(text)
            .map_err(|e| PolicyFault::Parse { line: line(e.span()), message: e.message().to_string() })?;
        let mut locked = BTreeMap::new();
        // The tables that are still to be read, with the name of each.
        let mut tables: Vec<(String, &dyn TableLike)> = vec![(String::new(), document.as_table())];
        while let Some((group, table)) = tables.pop() {
            for (name, _) in table.iter() {
                let Some((name, item)) = table.get_key_value(name) else { continue };
                // Counting lines takes as long as the file is, so only for an error.
                let line = || line(name.span().or_else(|| item.span()));
                let name = name.get();
                // A dot inside a quoted name would make the name of another setting.
                let key = if group.is_empty() { name.to_string() } else { format!("{group}.{name}") };
                if name.contains('.') {
                    return Err(PolicyFault::UnknownKey { key, line: line() });
                }
                if group.is_empty() && name == META {
                    meta(item, &line)?;
                } else if schema.knows(&key) {
                    let bad = |why| PolicyFault::BadValue { key: key.clone(), line: line(), why };
                    let value = json(item).map_err(|why| bad(why.to_string()))?;
                    let value = schema.validate(&key, &value).map_err(|e| match e {
                        SchemaError::UnknownKey => PolicyFault::UnknownKey { key: key.clone(), line: line() },
                        SchemaError::BadValue(why) => bad(why),
                    })?;
                    locked.insert(key, value);
                } else {
                    match item.as_table_like() {
                        Some(group) if !group.is_empty() => tables.push((key, group)),
                        _ => return Err(PolicyFault::UnknownKey { key, line: line() }),
                    }
                }
            }
        }
        Ok(ManagedPolicy { digest: Some(Digest::from_bytes(digest_bytes(bytes).0)), locked, warnings: Vec::new() })
    }

    /// Whether the policy sets `key`.
    pub fn is_locked(&self, key: &str) -> bool {
        self.locked.contains_key(key)
    }

    /// The value the policy gives `key`.
    pub fn value(&self, key: &str) -> Option<&CValue> {
        self.locked.get(key)
    }

    /// Every locked setting with its value, by key.
    pub fn locked(&self) -> &BTreeMap<String, CValue> {
        &self.locked
    }

    /// The SHA-256 of the file; `None` when there is none.
    pub fn digest(&self) -> Option<&Digest> {
        self.digest.as_ref()
    }

    pub fn warnings(&self) -> &[PolicyWarning] {
        &self.warnings
    }

    /// The locked settings in canonical JSON: `{file_sha256?, locked: {key: value}, warnings}`.
    pub fn locked_keys(&self) -> Result<Vec<u8>, fid_canon::CanonError> {
        let text = |s: &str| CValue::Str(s.to_string());
        let warnings = self.warnings.iter().map(|w| text(w.as_str())).collect();
        let mut o = BTreeMap::from([
            ("locked".to_string(), CValue::Obj(self.locked.clone())),
            ("warnings".to_string(), CValue::Arr(warnings)),
        ]);
        if let Some(digest) = &self.digest {
            o.insert("file_sha256".to_string(), text(digest.as_str()));
        }
        to_canonical_bytes(&CValue::Obj(o))
    }
}

/// Where an effective value comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Managed,
    Project,
    User,
    Default,
}

/// The value of `key` that counts: the policy, else the project, else the user, else the default.
pub fn effective<'v>(
    key: &str,
    managed: &'v ManagedPolicy,
    project: Option<&'v CValue>,
    user: Option<&'v CValue>,
    default: &'v CValue,
) -> (&'v CValue, Source) {
    let or = |v: Option<&'v CValue>, source| v.map(|v| (v, source));
    or(managed.value(key), Source::Managed)
        .or_else(|| or(project, Source::Project))
        .or_else(|| or(user, Source::User))
        .unwrap_or((default, Source::Default))
}

fn line_at(bytes: &[u8], offset: usize) -> usize {
    bytes.iter().take(offset).filter(|b| **b == b'\n').count().saturating_add(1)
}

/// `[meta]` holds a description and nothing else.
fn meta(item: &Item, line: &dyn Fn() -> usize) -> Result<(), PolicyFault> {
    let Some(table) = item.as_table_like() else {
        return Err(PolicyFault::UnknownKey { key: META.to_string(), line: line() });
    };
    for (name, item) in table.iter() {
        let key = format!("{META}.{name}");
        if name != "description" {
            return Err(PolicyFault::UnknownKey { key, line: line() });
        }
        if !item.is_str() {
            return Err(PolicyFault::BadValue { key, line: line(), why: "the description is a text".to_string() });
        }
    }
    Ok(())
}

/// A TOML value as JSON. Its nesting is bounded by the parser.
fn json(item: &Item) -> Result<CValue, &'static str> {
    if let Some(table) = item.as_table_like() {
        let members = table.iter().map(|(k, v)| Ok((k.to_string(), json(v)?)));
        return members.collect::<Result<_, _>>().map(CValue::Obj);
    }
    if let Some(tables) = item.as_array_of_tables() {
        let member = |t: &toml_edit::Table| json(&Item::Table(t.clone()));
        return tables.iter().map(member).collect::<Result<_, _>>().map(CValue::Arr);
    }
    let Some(value) = item.as_value() else { return Err("there is no value") };
    json_value(value)
}

fn json_value(value: &Value) -> Result<CValue, &'static str> {
    // JSON numbers are exact up to here.
    const EXACT: u64 = 1 << 53;
    match value {
        Value::String(s) => Ok(CValue::Str(s.value().clone())),
        Value::Boolean(b) => Ok(CValue::Bool(*b.value())),
        Value::Integer(i) if i.value().unsigned_abs() <= EXACT => Ok(CValue::Num(*i.value() as f64)),
        Value::Integer(_) => Err("the number is too large"),
        Value::Float(x) if x.value().is_finite() => Ok(CValue::Num(*x.value())),
        Value::Float(_) => Err("the number is not finite"),
        Value::Datetime(_) => Err("a date is no value of a setting"),
        Value::Array(a) => a.iter().map(json_value).collect::<Result<_, _>>().map(CValue::Arr),
        Value::InlineTable(t) => {
            let member = |(k, v): (&str, &Value)| Ok((k.to_string(), json_value(v)?));
            t.iter().map(member).collect::<Result<_, _>>().map(CValue::Obj)
        }
    }
}
