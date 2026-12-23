//! Command-line text as typed parameter values (spec node `AUTO.CLI.ARGS`).
//!
//! [`Args`] is the [`ArgParser`] of [`crate::dispatch`]. What a text means follows from the
//! parameter's declaration alone, never from how the text looks:
//!
//! | Declared | Text |
//! |---|---|
//! | `x-quantity` | a decimal with a unit, `12.700mm` or `12.700 mm`; a length, an area or an angle of zero needs none |
//! | `x-quantity` of kind `dimensionless` | a decimal; its one unit, `1`, may be left out |
//! | text only | taken as it is |
//! | boolean only | `true` or `false`; the flag alone is `true` |
//! | integer or number only | a decimal without a unit |
//! | array only | one element per occurrence, read by the declaration of the elements |
//! | anything else | JSON, so a text needs its quotes: `"mm"` |
//!
//! `null` beside another type does not change the reading; to pass `null`, use `--params`.
//!
//! A quantity goes to the bus as typed, digits and unit, as `{"unit": "mm", "value": "12.700"}`
//! (REQ-001, REQ-003). Its one rounding is made and journaled there. A number without a unit is
//! a JSON number on the bus; one that cannot carry the typed value is refused (REQ-006).

use std::collections::BTreeMap;
use std::io::Read;

use fid_canon::{format_number, parse_with_limits, CValue, CanonError};
use fid_surface::roots::is_handle;
use fid_surface::{Envelope, ErrorCode, JsonTypes};

use crate::dispatch::{usage_detail, ArgParser, MAX_OBJECT_BYTES, MAX_OBJECT_DEPTH};
use crate::output::CLI_COMMAND_ID;
use crate::tree::{CliMajor, CliParam};

/// The units of each quantity kind, for messages and shell completion only: the bus decides what
/// it accepts.
/// `fid-cli` may not link the unit catalogue (REQ-CORE.BUS.LINT-004); a test compares the two.
pub const UNITS: [(&str, &[&str]); 5] = [
    ("angle", &["arcmin", "arcsec", "deg", "gon", "rad"]),
    ("area", &["m2"]),
    ("dimensionless", &["1"]),
    ("length", &["cm", "ft", "in", "m", "mm", "nm", "thou", "um"]),
    ("time", &["h", "min", "ms", "s"]),
];

/// The kind of pure numbers. It has one unit, so a number without one can mean nothing else (REQ-007).
const PURE: (&str, &str) = ("dimensionless", "1");

/// The kinds of which zero needs no unit (REQ-008), each with the unit that is sent for it and with the
/// units that a message proposes for any other number.
const ZERO: [(&str, &str, &[&str]); 3] =
    [("angle", "rad", &["deg", "rad"]), ("area", "m2", &["mm2", "m2"]), ("length", "m", &["mm", "in"])];

/// Longest part of a typed text that a message repeats, in characters.
const SHOWN_CHARS: usize = 60;
/// Longest reason of the system or the target that a message repeats, in characters.
const REASON_CHARS: usize = 300;

/// Opens the file behind a root handle (`root:in/params.json`) for reading.
pub trait HandleReader {
    /// The file's content, or why it cannot be read.
    fn open(&mut self, handle: &str) -> Result<Box<dyn Read + '_>, String>;
    /// A generated array flag may have a narrower permission than --params.
    fn open_array(&mut self, handle: &str) -> Result<Box<dyn Read + '_>, String> {
        self.open(handle)
    }
}

/// The parser, with the two places a `--params` document can come from.
pub struct Args<'a> {
    pub stdin: &'a mut dyn Read,
    pub handles: &'a mut dyn HandleReader,
}

impl ArgParser for Args<'_> {
    fn parse_value(&self, param: &CliParam, raw: &str) -> Result<CValue, Box<Envelope>> {
        let (accepts, quantity) = match &param.items {
            Some(items) => (items.accepts, items.quantity_kind.as_deref()),
            None => (param.accepts, param.quantity_kind.as_deref()),
        };
        let value = match quantity {
            Some(kind) => quantity_value(raw, kind, param.unit.as_deref()),
            None if param.presets.iter().any(|p| p == raw) => Ok(CValue::Str(raw.to_string())),
            None => plain_value(raw, accepts),
        };
        value.map_err(|why| usage(format!("parameter `{}`: {why}", param.name)))
    }

    fn array_items(&mut self, param: &CliParam, raw: &str) -> Result<Vec<CValue>, Box<Envelope>> {
        use fid_surface::ArrayInput;
        match param.array_input {
            Some(ArrayInput::Csv) => raw
                .split(',')
                .map(|part| {
                    let item = part.trim();
                    let numbers = param.items.as_ref().is_some_and(|i| !i.accepts.names().contains(&"string"));
                    if item.is_empty() {
                        let like = if numbers { "; write a list as `1,2,3`" } else { "" };
                        return Err(usage(format!("parameter `{}` has an empty list item{like}", param.name)));
                    }
                    self.parse_value(param, item).map_err(|mut why| {
                        if let Some(e) = why.error.as_mut().filter(|_| numbers) {
                            e.message
                                .push_str("; a list is written with commas, each value with its unit if it has one");
                        }
                        why
                    })
                })
                .collect(),
            Some(ArrayInput::JsonFile) => {
                let handle = raw.strip_prefix('@').unwrap_or(raw);
                if !is_handle(handle) {
                    // Repeated JSON elements remain valid. Never open a raw path.
                    return self.parse_value(param, raw).map(|item| vec![item]);
                }
                let file = self.handles.open_array(handle).map_err(|why| cannot_read(handle, &why))?;
                let mut bytes = vec![];
                file.take(MAX_OBJECT_BYTES as u64 + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|e| cannot_read(handle, &e.to_string()))?;
                let value = read_json(&bytes).map_err(|e| e.refusal(CLI_COMMAND_ID, &param.name))?;
                match value {
                    CValue::Arr(items)
                        if !items.is_empty() && items.iter().all(|item| matches!(item, CValue::Arr(_))) =>
                    {
                        Ok(items)
                    }
                    _ => Err(usage(format!("parameter `{}` requires an array of arrays", param.name))),
                }
            }
            None => self.parse_value(param, raw).map(|item| vec![item]),
        }
    }

    fn read_file(&mut self, source: &str) -> Result<CValue, Box<Envelope>> {
        if !is_handle(source) {
            return Err(usage(format!(
                "give the value as JSON, or a file as a handle such as `root:in/value.json`, not {}",
                shown(source)
            )));
        }
        let file = self.handles.open_array(source).map_err(|why| cannot_read(source, &why))?;
        let mut bytes = Vec::new();
        let limit = u64::try_from(MAX_OBJECT_BYTES).unwrap_or(u64::MAX).saturating_add(1);
        file.take(limit).read_to_end(&mut bytes).map_err(|e| cannot_read(source, &e.to_string()))?;
        read_json(&bytes).map_err(|fault| fault.refusal(CLI_COMMAND_ID, source))
    }

    fn read_params(&mut self, source: &str) -> Result<BTreeMap<String, CValue>, Box<Envelope>> {
        let mut file;
        let from: &mut dyn Read = if source == "-" {
            &mut *self.stdin
        } else {
            let handle = source.strip_prefix('@').unwrap_or(source);
            if !is_handle(handle) {
                return Err(usage(format!(
                    "`--params` takes `-` for standard input or a file handle such as `@root:incoming/params.json`, not {}",
                    shown(source)
                )));
            }
            file = self.handles.open(handle).map_err(|why| cannot_read(source, &why))?;
            &mut file
        };
        let mut bytes = Vec::new();
        let limit = u64::try_from(MAX_OBJECT_BYTES).unwrap_or(u64::MAX).saturating_add(1);
        from.take(limit).read_to_end(&mut bytes).map_err(|e| cannot_read(source, &e.to_string()))?;
        match read_json(&bytes) {
            Ok(CValue::Obj(document)) => Ok(document),
            Ok(_) => Err(Fault::Parse("must be a JSON object".to_string()).refusal(CLI_COMMAND_ID, "--params")),
            Err(fault) => Err(fault.refusal(CLI_COMMAND_ID, "--params")),
        }
    }
}

fn usage(message: String) -> Box<Envelope> {
    Box::new(Envelope::failed(CLI_COMMAND_ID, ErrorCode::UsageError, &message, None))
}

fn cannot_read(source: &str, why: &str) -> Box<Envelope> {
    usage(format!("cannot read {} for `--params`: {}", shown(source), escaped(why, REASON_CHARS)))
}

/// A typed text for a message: quoted, escaped and cut.
fn shown(raw: &str) -> String {
    format!("`{}`", escaped(raw, SHOWN_CHARS))
}

/// At most `most` characters of `text`, escaped.
pub(crate) fn escaped(text: &str, most: usize) -> String {
    let cut = if text.chars().nth(most).is_some() { "…" } else { "" };
    text.chars().take(most).flat_map(char::escape_debug).chain(cut.chars()).collect()
}

// ------------------------------------------------------------------ quantities

/// The decimal and the unit of `raw`, both exactly as typed. The number is read as far as it
/// goes: `[+-]?\d+(\.\d+)?([eE][+-]?\d+)?`, the grammar of the bus, then spaces, then the unit.
pub(crate) fn split_quantity(raw: &str) -> Option<(&str, &str)> {
    let bytes = raw.as_bytes();
    let digits = |from: usize| bytes.iter().skip(from).take_while(|b| b.is_ascii_digit()).count();
    let sign = |at: usize| usize::from(matches!(bytes.get(at), Some(b'+' | b'-')));
    let mut end = sign(0);
    let whole = digits(end);
    if whole == 0 {
        return None;
    }
    end += whole;
    if bytes.get(end) == Some(&b'.') {
        // No number on the bus ends with the point, so `5.mm` is refused below.
        let fraction = digits(end + 1);
        end += if fraction > 0 { 1 + fraction } else { 0 };
    }
    if matches!(bytes.get(end), Some(b'e' | b'E')) {
        let start = end + 1 + sign(end + 1);
        let exponent = digits(start);
        if exponent > 0 {
            end = start + exponent;
        }
    }
    let (value, rest) = raw.split_at_checked(end)?;
    let unit = rest.trim_start();
    // `12,7mm`, `5.mm`, `12-3mm` and `12 7mm` are not a number and a unit. `0.5 1` is: the unit of
    // a pure number is `1`.
    let goes_on = unit.starts_with(|c: char| c.is_numeric() || matches!(c, '.' | ',' | '+' | '-'));
    let broken = (goes_on && unit != "1") || unit.chars().any(|c| c.is_whitespace() || is_invisible(c));
    (!broken).then_some((value, unit))
}

/// A character that does not show in a terminal as itself, for example a control character or a
/// change of the writing direction.
fn is_invisible(c: char) -> bool {
    !matches!(c, '"' | '\'' | '\\') && c.escape_debug().len() > 1
}

/// The unit that is sent for a decimal without one, if it is zero, which is the same in every unit.
/// Otherwise what to type, as `. Say the unit: 0.1mm or 0.1in`: it is not guessed, neither as SI nor as
/// the unit that the user has set, because the same script must mean the same for everyone.
pub(crate) fn without_unit(value: &str, kind: &str) -> Result<&'static str, String> {
    let Some((_, unit, proposed)) = ZERO.iter().find(|(k, ..)| *k == kind) else { return Err(String::new()) };
    // Whatever the exponent is. The bus has its own limits for that.
    let digits = value.split(['e', 'E']).next().unwrap_or_default();
    if digits.contains('0') && !digits.contains(|c: char| ('1'..='9').contains(&c)) {
        return Ok(unit);
    }
    // A number that a message would cut is not repeated: what is proposed can be typed.
    let value = if value.len() <= SHOWN_CHARS { value } else { "0.1" };
    let forms: Vec<String> = proposed.iter().map(|unit| format!("{value}{unit}")).collect();
    Err(format!(". Say the unit: {}", forms.join(" or ")))
}

fn sent(value: &str, unit: &str) -> CValue {
    CValue::Obj(BTreeMap::from([
        ("unit".to_string(), CValue::Str(unit.to_string())),
        ("value".to_string(), CValue::Str(value.to_string())),
    ]))
}

pub(crate) fn quantity_value(raw: &str, kind: &str, declared_unit: Option<&str>) -> Result<CValue, String> {
    let accepted = || match (UNITS.iter().find(|(k, _)| *k == kind), declared_unit) {
        (Some(("area", _)), _) => "accepted units: cm2, ft2, in2, m2, mm2, um2".to_string(),
        (Some((_, units)), _) => format!("accepted units: {}", units.join(", ")),
        (None, Some(unit)) => format!("declared unit: {unit}"),
        (None, None) => "its declaration names no unit".to_string(),
    };
    // Not where the manifest declares another unit for the kind than this program knows.
    let pure = kind == PURE.0 && matches!(declared_unit, None | Some("1"));
    let raw = &crate::written::letters(raw);
    // The bus knows square metres only, and takes a number in them.
    let area = split_quantity(raw).filter(|(_, unit)| kind == "area" && !unit.is_empty() && *unit != "m2");
    if let Some(value) = area.and_then(|(value, unit)| crate::written::in_square_metres(value, unit)) {
        return Ok(sent(&value, "m2"));
    }
    match split_quantity(raw).map(|(value, unit)| (value, if unit.is_empty() && pure { PURE.1 } else { unit })) {
        Some((value, "")) => match without_unit(value, kind) {
            Ok(unit) => Ok(sent(value, unit)),
            Err(advice) => Err(format!("{} has no unit{advice} ({kind}; {})", shown(value), accepted())),
        },
        Some((value, unit)) => Ok(sent(value, unit)),
        None if pure => Err(format!("{} is not a decimal number ({kind}; {})", shown(raw), accepted())),
        None => {
            let such = crate::written::such_as(kind);
            let such = if such.is_empty() { String::new() } else { format!(", such as {such}") };
            Err(format!("{} is not a decimal number with a unit{such} ({kind}; {})", shown(raw), accepted()))
        }
    }
}

// ------------------------------------------------------------------ values without a unit

fn plain_value(raw: &str, accepts: JsonTypes) -> Result<CValue, String> {
    match accepts.without_null().names().as_slice() {
        ["string"] => Ok(CValue::Str(raw.to_string())),
        ["boolean"] => match raw {
            "true" => Ok(CValue::Bool(true)),
            "false" => Ok(CValue::Bool(false)),
            _ => Err(format!("{} is neither `true` nor `false`", shown(raw))),
        },
        ["integer"] => match number(raw)? {
            x if x.fract() == 0.0 => Ok(CValue::Num(x)),
            _ => Err(format!("{} is not a whole number", shown(raw))),
        },
        ["number"] => number(raw).map(CValue::Num),
        // One ID or a list of them: a text needs no quotes here either, unless it begins as JSON does.
        ["array", "string"] if !raw.trim_start().starts_with(['[', '"']) => Ok(CValue::Str(raw.to_string())),
        _ => read_json(raw.as_bytes()).map_err(|fault| match fault {
            Fault::Parse(why) => {
                format!("{} {why}; this parameter takes JSON, in which a text has quotes: `\"mm\"`", shown(raw))
            }
            Fault::TooLarge(why) => format!("the value {why}"),
        }),
    }
}

/// `raw` as a number, if a JSON number has the same value.
fn number(raw: &str) -> Result<f64, String> {
    if decimal(raw).is_none() {
        return Err(format!("{} is not a decimal number without a unit", shown(raw)));
    }
    match raw.parse::<f64>() {
        Ok(x) if keeps_value(raw, x) => Ok(x),
        _ => Err(format!("{} cannot be passed without changing its value", shown(raw))),
    }
}

/// Whether the JSON form of `x` is the same decimal number as `raw`.
fn keeps_value(raw: &str, x: f64) -> bool {
    let sent = format_number(x).ok().and_then(|text| decimal(&text));
    sent.is_some() && sent == decimal(raw)
}

/// A decimal text as sign, digits without zeros at either end, and the power of ten of the
/// last digit. Zero has no sign. `None`: not a decimal number, or an exponent beyond `i32`.
fn decimal(raw: &str) -> Option<(bool, String, i64)> {
    let (negative, rest) = match raw.as_bytes().first()? {
        b'-' => (true, raw.get(1..)?),
        b'+' => (false, raw.get(1..)?),
        _ => (false, raw),
    };
    let (mantissa, exponent) = match rest.split_once(['e', 'E']) {
        Some((m, e)) => (m, i64::from(e.parse::<i32>().ok()?)),
        None => (rest, 0),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let all = format!("{whole}{fraction}");
    if all.is_empty() || !all.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let significant = all.trim_end_matches('0');
    let dropped = i64::try_from(all.len() - significant.len()).ok()?;
    let places = i64::try_from(fraction.len()).ok()?;
    let digits = significant.trim_start_matches('0');
    if digits.is_empty() {
        return Some((false, String::new(), 0));
    }
    Some((negative, digits.to_string(), exponent - places + dropped))
}

// ------------------------------------------------------------------ JSON

/// Why a JSON text is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Fault {
    TooLarge(String),
    Parse(String),
}

impl Fault {
    /// The refusal of the value of `flag` (REQ-004).
    pub(crate) fn refusal(&self, command_id: &str, flag: &str) -> Box<Envelope> {
        let (code, why) = match self {
            Fault::TooLarge(why) => ("params_too_large", why),
            Fault::Parse(why) => ("params_parse", why),
        };
        usage_detail(command_id, code, format!("the value of `{flag}` {why}"))
    }
}

/// Reads one JSON text of at most 1 MiB and depth 32 whose numbers all keep their value. It may begin with
/// the byte order mark of UTF-8, which editors and PowerShell write on Windows.
pub(crate) fn read_json(bytes: &[u8]) -> Result<CValue, Fault> {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        // What `>` writes in Windows PowerShell 5.1.
        let how = "is UTF-16; save it as UTF-8, in PowerShell with `Set-Content -Encoding utf8` instead of `>`";
        return Err(Fault::Parse(how.to_string()));
    }
    if bytes.len() > MAX_OBJECT_BYTES {
        return Err(Fault::TooLarge(format!("is larger than {MAX_OBJECT_BYTES} bytes")));
    }
    let value = parse_with_limits(bytes, MAX_OBJECT_BYTES, MAX_OBJECT_DEPTH).map_err(|e| match e {
        CanonError::InputLimit => Fault::TooLarge(format!("is nested deeper than {MAX_OBJECT_DEPTH} levels")),
        e => Fault::Parse(format!("is not valid JSON ({e})")),
    })?;
    match changed_number(bytes) {
        Some(number) => Err(Fault::Parse(format!(
            "has the number {}, which cannot be passed without changing its value",
            shown(&number)
        ))),
        None => Ok(value),
    }
}

/// The first number in `json`, which is valid, that a JSON number on the bus cannot carry.
fn changed_number(json: &[u8]) -> Option<String> {
    let mut rest = json;
    while let Some(&first) = rest.first() {
        let len = match first {
            b'"' => string_len(rest),
            b'-' | b'0'..=b'9' => {
                let in_number = |b: &&u8| matches!(b, b'+' | b'-' | b'.' | b'0'..=b'9' | b'e' | b'E');
                let len = rest.iter().take_while(in_number).count();
                let text = String::from_utf8_lossy(rest.get(..len)?);
                if !text.parse::<f64>().is_ok_and(|x| keeps_value(&text, x)) {
                    return Some(text.into_owned());
                }
                len
            }
            _ => 1,
        };
        rest = rest.get(len..)?;
    }
    None
}

/// Length of the JSON string that `json` starts with, quotes included.
fn string_len(json: &[u8]) -> usize {
    let mut escaped = false;
    let inside = json.iter().skip(1).take_while(|b| {
        let end = !escaped && **b == b'"';
        escaped = !escaped && **b == b'\\';
        !end
    });
    inside.count() + 2
}

// ------------------------------------------------------------------ raw paths

/// A value of a `path_like` parameter that is not a root handle (REQ-005).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawPath<'a> {
    pub param: &'a str,
    pub value: &'a str,
}

/// The raw paths in the assembled parameters of `major`, from flags and from `--params` alike,
/// in the order of the parameter names. The gate decides on them (`AUTO.CLI.GATE`).
pub fn raw_paths<'a>(major: &'a CliMajor, params: &'a CValue) -> Vec<RawPath<'a>> {
    let CValue::Obj(given) = params else { return Vec::new() };
    let path_like = major.params.iter().filter(|p| p.path_like);
    path_like
        .filter_map(|p| match given.get(&p.name) {
            Some(CValue::Str(value)) if !is_handle(value) => Some(RawPath { param: &p.name, value }),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn one_text_or_a_list_of_them_needs_no_quotes_for_one() {
        let accepts = JsonTypes::from_names(["string", "array"]).unwrap();
        let text = |s: &str| CValue::Str(s.to_string());
        for (raw, want) in [
            ("7bd4311a-0de0", text("7bd4311a-0de0")),
            ("12", text("12")),
            ("\"a b\"", text("a b")),
            ("[\"a\",\"b\"]", CValue::Arr(vec![text("a"), text("b")])),
        ] {
            assert_eq!(plain_value(raw, accepts), Ok(want), "{raw}");
        }
        assert!(plain_value("[1", accepts).is_err());
    }
}
