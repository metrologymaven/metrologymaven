//! The operator's first screen: a released program of the station, then the part's serial (spec
//! node `VIZ.KIOSK.PROGPICK`).
//!
//! The choices are the result of `program.list_operator_programs@1` with the station. The list is
//! read again when a program is touched ([`select`]), so one that left the released state in the
//! meantime is not started; the start of the run checks it once more.

use fid_canon::CValue;
use fid_program::output::is_serial;
use fid_program::Uuid7;
use std::collections::BTreeMap;
use std::fmt;

/// Longest serial, in characters.
pub const MAX_SERIAL_CHARS: usize = 64;
/// Longest serial pattern, in bytes.
pub const MAX_PATTERN_BYTES: usize = 256;
/// Largest compiled pattern, in bytes.
const MAX_COMPILED: usize = 1 << 20;

/// One program on the screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub program: Uuid7,
    pub digest: String,
    pub version: u32,
    /// Untrusted text: shown as it is, never as markup.
    pub title: String,
    /// Untrusted texts.
    pub variants: Vec<String>,
    /// What a serial must look like, if the program says so.
    pub serial_pattern: Option<String>,
    /// The parameters that take a file of the part: every run names its own.
    pub files: Vec<String>,
    /// The other parameters a run needs and the program gives no value for.
    pub values: Vec<String>,
    /// A file is named by the serial, so a run needs one.
    pub needs_serial: bool,
    /// Why no run of it can succeed now, in words. It stays on the screen and cannot be chosen.
    pub blocked: Option<String>,
    /// Why a run of it may stop, depending on the way it takes. To be shown before the part is clamped.
    pub may_stop: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickError {
    /// The program is not on the list any more: read the list again.
    ProgramNotReleased,
    SerialTooLong,
    SerialInvalid,
    /// The program's own pattern is no usable pattern, so no serial can be accepted.
    BadPattern,
    /// The result is not one of `program.list_operator_programs@1`.
    BadList,
    /// The part's file for this parameter is missing.
    FileMissing(String),
    /// The value of this parameter is missing.
    ValueMissing(String),
    SerialMissing,
    /// No run of the program can succeed now; the reason in words.
    Blocked(String),
}

impl PickError {
    pub fn code(&self) -> &'static str {
        match self {
            PickError::ProgramNotReleased => "ProgramNotReleased",
            PickError::SerialTooLong => "SerialTooLong",
            PickError::SerialInvalid => "SerialInvalid",
            PickError::BadPattern => "BadPattern",
            PickError::BadList => "BadList",
            PickError::FileMissing(_) => "FileMissing",
            PickError::ValueMissing(_) => "ValueMissing",
            PickError::SerialMissing => "SerialMissing",
            PickError::Blocked(_) => "Blocked",
        }
    }
}

impl fmt::Display for PickError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for PickError {}

fn text(v: Option<&CValue>) -> Option<&str> {
    match v {
        Some(CValue::Str(s)) => Some(s),
        // Text of the document: {"text", "untrusted"}.
        Some(CValue::Obj(o)) => match o.get("text") {
            Some(CValue::Str(s)) => Some(s),
            _ => None,
        },
        _ => None,
    }
}

/// The choices of a list result, in its order. One entry that does not read refuses the list.
pub fn choices(result: &CValue) -> Result<Vec<Choice>, PickError> {
    let one = |v: &CValue| {
        let CValue::Obj(o) = v else { return None };
        let Some(CValue::Num(version)) = o.get("version") else { return None };
        let Some(CValue::Arr(variants)) = o.get("variants") else { return None };
        let Some(CValue::Arr(required)) = o.get("required_params") else { return None };
        let Some(CValue::Bool(needs_serial)) = o.get("needs_serial") else { return None };
        let (mut files, mut values) = (Vec::new(), Vec::new());
        for p in required {
            let CValue::Obj(p) = p else { return None };
            let list = if text(p.get("type"))? == "data_handle" { &mut files } else { &mut values };
            list.push(text(p.get("name"))?.to_owned());
        }
        Some(Choice {
            files,
            values,
            needs_serial: *needs_serial,
            blocked: match o.get("blocked") {
                Some(b @ CValue::Obj(_)) => Some(text(Some(b))?.to_owned()),
                _ => None,
            },
            may_stop: match o.get("may_stop") {
                Some(b @ CValue::Obj(_)) => Some(text(Some(b))?.to_owned()),
                _ => None,
            },
            program: Uuid7::parse(text(o.get("program_id"))?)?,
            digest: text(o.get("program_digest"))?.to_owned(),
            version: *version as u32,
            title: text(o.get("title"))?.to_owned(),
            variants: variants.iter().map(|v| text(Some(v)).map(str::to_owned)).collect::<Option<_>>()?,
            serial_pattern: text(o.get("serial_pattern")).map(str::to_owned),
        })
    };
    let CValue::Obj(o) = result else { return Err(PickError::BadList) };
    let Some(CValue::Arr(programs)) = o.get("programs") else { return Err(PickError::BadList) };
    programs.iter().map(one).collect::<Option<_>>().ok_or(PickError::BadList)
}

impl Choice {
    /// The parameters of `program.run@1` for one part: this version, the chosen variant or the values
    /// the program asks for, the serial and the part's files by parameter. A serial that [`serial`] took and no run would, since it can
    /// become part of a file name, is refused here, before the operator clamps the part.
    pub fn run_params(
        &self,
        variant: Option<&str>,
        serial: Option<&str>,
        files: &BTreeMap<String, String>,
        values: &BTreeMap<String, CValue>,
    ) -> Result<CValue, PickError> {
        if self.needs_serial && serial.is_none() {
            return Err(PickError::SerialMissing);
        }
        if serial.is_some_and(|s| !is_serial(s)) {
            return Err(PickError::SerialInvalid);
        }
        let open = self.files.iter().find(|f| !files.contains_key(*f));
        // A variant may name files itself; the run says which it leaves open.
        if let Some(missing) = open.filter(|_| variant.is_none()) {
            return Err(PickError::FileMissing(missing.clone()));
        }
        let open = self.values.iter().find(|v| !values.contains_key(*v));
        if let Some(missing) = open.filter(|_| variant.is_none()) {
            return Err(PickError::ValueMissing(missing.clone()));
        }
        let s = |t: &str| CValue::Str(t.to_owned());
        let opt = |t: Option<&str>| t.map_or(CValue::Null, s);
        let inputs = files.iter().map(|(k, v)| (k.clone(), s(v))).collect();
        let pairs = [
            ("binding", CValue::Obj(values.clone())),
            ("inputs", CValue::Obj(inputs)),
            ("program", s(&self.program.to_string())),
            ("program_digest", s(&self.digest)),
            ("serial", opt(serial)),
            ("variant", opt(variant)),
        ];
        Ok(CValue::Obj(pairs.map(|(k, v)| (k.to_owned(), v)).into()))
    }
}

/// The touched program as the list read just now has it: still there, the same version, and free to run.
pub fn select<'a>(touched: &Choice, now: &'a [Choice]) -> Result<&'a Choice, PickError> {
    let same = |c: &&Choice| c.program == touched.program && c.digest == touched.digest;
    let found = now.iter().find(same).ok_or(PickError::ProgramNotReleased)?;
    found.blocked.clone().map_or(Ok(found), |why| Err(PickError::Blocked(why)))
}

/// A serial as typed or scanned, checked: at most [`MAX_SERIAL_CHARS`], no control characters,
/// and in full what the pattern describes. A scanner's closing line break is dropped.
pub fn serial(typed: &str, pattern: Option<&str>) -> Result<String, PickError> {
    let serial = typed.trim_end_matches(['\r', '\n']);
    if serial.chars().count() > MAX_SERIAL_CHARS {
        return Err(PickError::SerialTooLong);
    }
    if serial.is_empty() || serial.chars().any(char::is_control) {
        return Err(PickError::SerialInvalid);
    }
    if let Some(p) = pattern {
        if p.len() > MAX_PATTERN_BYTES {
            return Err(PickError::BadPattern);
        }
        let compiled = |p: &str| regex::RegexBuilder::new(p).size_limit(MAX_COMPILED).build();
        // Anchored here as well: a pattern without anchors must not accept a longer text. It must be
        // a pattern of its own first, or an odd parenthesis could end the anchored group early.
        let whole = compiled(p).and_then(|_| compiled(&format!("^(?:{p})$")));
        if !whole.map_err(|_| PickError::BadPattern)?.is_match(serial) {
            return Err(PickError::SerialInvalid);
        }
    }
    Ok(serial.to_owned())
}
