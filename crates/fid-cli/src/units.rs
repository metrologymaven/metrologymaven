//! Lengths and angles as people read them (REQ-AUTO.CLI.OUT-005 to -007).
//!
//! Every result is SI. [`readable`] is the one place where the readable output turns it into the
//! units of the shop floor: a length into millimetres, an angle into degrees, each with its unit
//! beside it, and an area or a square of lengths into square millimetres. It works on any command, because it goes by what the result says about itself:
//!
//! 1. the result schema of the command, where a number has `x-quantity` and `x-unit`, or the bits of an
//!    exact one, which is `{"dec": ..., "hex": ...}`;
//! 2. an object `{"unit": "m", "value": ...}`;
//! 3. an object of the decisions, with `"unit": "si:m"` or `"si:rad"` and exact decimals beside it
//!    ([`EXACT`]);
//! 4. a member whose name ends with `_m`, `_m2` or `_rad`, which is how this program names SI numbers.
//!
//! A number about which none of the four says anything stays as it is: a guess could turn a count
//! into a length. A text that somebody wrote, such as `12.70 mm`, is never touched. A
//! `metres_per_unit` in an object says that its lengths are counted in the units of a frame.
//!
//! The digits come from `fid_num::fmt` (`fmt.length@1`, `fmt.angle@1`): 15 significant ones, without
//! the zeros at the end. That hides the noise of a conversion and nothing else.

use std::collections::BTreeMap;

use fid_canon::CValue;
use fid_num::fmt::{self, FormatSpec, FormatterId, Precision, Unit};
use fid_num::kdec::Decimal;

/// How many of a unit of length are a metre.
fn per_metre(unit: Unit) -> Option<f64> {
    match unit {
        Unit::M => Some(1.0),
        Unit::Mm => Some(1e3),
        Unit::Um => Some(1e6),
        Unit::In => Some(1.0 / 0.0254),
        Unit::One | Unit::Rad | Unit::Deg | Unit::Dms => None,
    }
}

/// The units of the readable output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Units {
    pub length: Unit,
    pub angle: Unit,
}

impl Default for Units {
    /// Millimetres and degrees, for a user who chose nothing (`I18N.UNITS.PREF`).
    fn default() -> Units {
        Units { length: Unit::Mm, angle: Unit::Deg }
    }
}

const DIGITS: Precision = Precision::SigDigits(15);
/// Below this, and from its inverse on, a number is written with an exponent.
const SMALL: f64 = 1e-9;
/// A result is at most as deep as the JSON reader takes; the schemas are the program's own.
const MAX_DEPTH: usize = 128;

/// The members of an object with an SI unit code that have this unit. Others, such as `k` and `p`, are
/// pure numbers.
const EXACT: [&str; 9] =
    ["value", "lower_limit", "upper_limit", "nominal", "U", "u_used", "u_std", "lower_deviation", "upper_deviation"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Quantity {
    Length,
    Area,
    Angle,
}

/// `result` with its lengths and angles in `units`, by the result schema of the command, if there is
/// one. What has no known quantity is unchanged.
pub fn readable(result: &CValue, schema: Option<&CValue>, units: Units) -> CValue {
    let walk = Walk { root: schema, units, people: false, whole: false };
    walk.value(result, &walk.expand(schema.into_iter().collect(), result), None, 1.0, 0)
}

/// [`readable`] for a person at a terminal: a number that is none of the three, by its schema or by the unit
/// beside it, becomes a text or a whole number, so that what is left as a number is one about which nothing is
/// known. A length whose frame has no known scale says so. Without `units`, in SI with every digit.
pub fn for_people(result: &CValue, schema: Option<&CValue>, units: Option<Units>) -> CValue {
    let si = Units { length: Unit::M, angle: Unit::Rad };
    let walk = Walk { root: schema, units: units.unwrap_or(si), people: true, whole: units.is_none() };
    walk.value(result, &walk.expand(schema.into_iter().collect(), result), None, 1.0, 0)
}

/// The command that shows a stored value, whose result schema also describes the values in the events of a dry
/// run.
pub(crate) const SHOWS: &str = "project.show_value@1";

/// The result schema of a dry run: the events, each with a value as `shows` describes it.
pub(crate) fn of_events(shows: Option<&CValue>) -> Option<CValue> {
    let CValue::Obj(root) = shows? else { return None };
    let value = member(root.get("properties")?, "value")?;
    let object = |key: &str, v: CValue| {
        let properties = CValue::Obj(BTreeMap::from([(key.to_string(), v)]));
        CValue::Obj(BTreeMap::from([("properties".to_string(), properties)]))
    };
    let events = CValue::Obj(BTreeMap::from([("items".to_string(), object("body", object("value", value.clone())))]));
    let mut out = BTreeMap::new();
    // Where the references of the value lead.
    if let Some(defs) = root.get("$defs") {
        out.insert("$defs".to_string(), defs.clone());
    }
    if let CValue::Obj(events) = object("events", events) {
        out.extend(events);
    }
    Some(CValue::Obj(out))
}

/// The events of a dry run, where a value in another frame than that of the part says that its scale is not
/// known: the event does not have it.
pub(crate) fn scales(result: &CValue) -> CValue {
    let world = |frame: &CValue| matches!(frame, CValue::Str(s) if s.bytes().all(|b| b == b'0' || b == b'-'));
    let mut out = result.clone();
    let CValue::Obj(o) = &mut out else { return out };
    let Some(CValue::Arr(events)) = o.get_mut("events") else { return out };
    for event in events {
        let CValue::Obj(event) = event else { continue };
        let Some(CValue::Obj(body)) = event.get_mut("body") else { continue };
        // The transform of a frame is counted in units of the frame above it.
        if let Some(CValue::Obj(args)) = body.get_mut("args") {
            let known = args.get("parent").is_some_and(world);
            if let Some(CValue::Obj(transform)) = args.get_mut("transform").filter(|_| !known) {
                transform.entry("metres_per_unit".to_string()).or_insert(CValue::Null);
            }
        }
        let Some(CValue::Obj(value)) = body.get_mut("value") else { continue };
        if value.get("frame").is_some_and(|frame| !world(frame)) {
            value.entry("metres_per_unit".to_string()).or_insert(CValue::Null);
        }
    }
    out
}

/// What to send for a typed text or number of a kind, with the unit that the schema declares.
pub(crate) type Say<'a> = dyn Fn(&CValue, &str, Option<&str>) -> Result<CValue, String> + 'a;

/// Checks the lengths, areas and angles in `value`, a parameter that was typed as JSON, by its schema: each
/// has its unit, as a text or beside the value, unless it is zero. `say` gives what to send for a text, or why
/// it cannot be read, and refuses a number.
pub(crate) fn typed(value: &CValue, schema: &CValue, root: &CValue, say: &Say<'_>) -> Result<CValue, String> {
    let si = Units { length: Unit::M, angle: Unit::Rad };
    let walk = Walk { root: Some(root), units: si, people: false, whole: false };
    walk.typed(value, &walk.expand(vec![schema], value), say, 0)
}

/// Lengths in metres as a person reads them; without `units`, in metres with every digit.
pub(crate) fn lengths(metres: &[f64], units: Option<Units>) -> Option<String> {
    let si = Units { length: Unit::M, angle: Unit::Rad };
    let walk = Walk { root: None, units: units.unwrap_or(si), people: true, whole: units.is_none() };
    match metres {
        [one] => walk.text(*one, Quantity::Length, 1.0),
        all => walk.list(&all.iter().map(|x| (*x, Quantity::Length)).collect::<Vec<_>>(), 1.0),
    }
}

/// A quantity in SI as its digits and its unit, as the user reads them and could type them.
pub(crate) fn shown(kind: &str, x: f64, units: Option<Units>) -> Option<(String, String)> {
    let quantity = match kind {
        "length" => Quantity::Length,
        "area" => Quantity::Area,
        "angle" => Quantity::Angle,
        _ => return None,
    };
    let walk = Walk { root: None, units: units?, people: true, whole: false };
    let (digits, unit) =
        walk.text(x, quantity, 1.0)?.split_once(' ').map(|(d, u)| (d.to_string(), u.replace('^', "")))?;
    Some((digits, unit))
}

const NO_SCALE: &str = "in units of the frame, whose scale is not known";

struct Walk<'s> {
    root: Option<&'s CValue>,
    units: Units,
    /// See [`for_people`].
    people: bool,
    /// Every digit of a number, and not 15.
    whole: bool,
}

fn member<'v>(v: &'v CValue, key: &str) -> Option<&'v CValue> {
    if let CValue::Obj(o) = v {
        o.get(key)
    } else {
        None
    }
}

fn str_of(v: Option<&CValue>) -> Option<&str> {
    if let Some(CValue::Str(s)) = v {
        Some(s)
    } else {
        None
    }
}

/// The number that `v` is: plain, its bits as 16 hexadecimal digits, or an object of its decimal text
/// and its bits.
fn number(v: &CValue) -> Option<f64> {
    match v {
        CValue::Num(x) | CValue::F64Bits(x) => Some(*x),
        CValue::Str(s) if s.len() == 18 => {
            u64::from_str_radix(s.strip_prefix("0x")?, 16).ok().map(f64::from_bits).filter(|x| x.is_finite())
        }
        CValue::Obj(o) if o.len() == 2 && o.contains_key("dec") => {
            o.get("hex").filter(|bits| matches!(bits, CValue::Str(_))).and_then(number)
        }
        _ => None,
    }
}

/// Whether `value` can be what the branch `schema` of a choice describes.
fn fits(schema: &CValue, value: &CValue) -> bool {
    if let Some(want) = member(schema, "const") {
        return want == value;
    }
    if let Some(CValue::Arr(all)) = member(schema, "enum") {
        return all.contains(value);
    }
    let is = |ty: &str| match value {
        CValue::Null => ty == "null",
        CValue::Bool(_) => ty == "boolean",
        CValue::Num(_) => ty == "number" || ty == "integer",
        CValue::Str(_) | CValue::I64(_) | CValue::U64(_) | CValue::F64Bits(_) => ty == "string",
        CValue::Arr(_) => ty == "array",
        CValue::Obj(_) => ty == "object",
    };
    let typed = match member(schema, "type") {
        Some(CValue::Str(ty)) => is(ty),
        Some(CValue::Arr(types)) => types.iter().any(|t| str_of(Some(t)).is_some_and(is)),
        _ => true,
    };
    let CValue::Obj(o) = value else { return typed };
    let known = member(schema, "properties");
    let required = match member(schema, "required") {
        Some(CValue::Arr(keys)) => keys.iter().all(|k| str_of(Some(k)).is_none_or(|k| o.contains_key(k))),
        _ => true,
    };
    let closed = member(schema, "additionalProperties") == Some(&CValue::Bool(false));
    typed
        && required
        && o.iter().all(|(k, v)| match known.and_then(|p| member(p, k)) {
            // Only what names a branch: a text or a choice. The rest is not checked again here.
            Some(s) => {
                let one_of = !matches!(member(s, "enum"), Some(CValue::Arr(all)) if !all.contains(v));
                one_of && member(s, "const").is_none_or(|c| c == v)
            }
            None => !closed,
        })
}

/// Whether the schemas say that a number is a count or a pure one.
fn is_pure(schemas: &[&CValue]) -> bool {
    schemas.iter().any(|s| {
        let whole = |ty: &CValue| str_of(Some(ty)) == Some("integer");
        let count = match member(s, "type") {
            Some(CValue::Arr(types)) => {
                types.iter().any(whole) && !types.iter().any(|t| str_of(Some(t)) == Some("number"))
            }
            Some(ty) => whole(ty),
            None => false,
        };
        count || str_of(member(s, "x-quantity")).is_some_and(|q| !["length", "area", "angle"].contains(&q))
    })
}

/// Whether a number is left in `v`, plain or as a text of its digits only.
fn has_number(v: &CValue) -> bool {
    match v {
        CValue::Num(x) => *x != 0.0,
        CValue::Str(s) => s.parse::<f64>().is_ok_and(|x| x != 0.0) || number(v).is_some_and(|x| x != 0.0),
        CValue::Arr(all) => all.iter().any(has_number),
        CValue::Obj(o) => o.values().any(has_number),
        _ => false,
    }
}

/// `v` as something that is no number any more, so that nobody asks for its unit.
fn told(v: &CValue) -> CValue {
    match v {
        CValue::Num(x) | CValue::F64Bits(x) => fid_canon::format_number(*x).map_or_else(|_| v.clone(), CValue::Str),
        CValue::Str(s) => match number(v).and_then(|x| fid_canon::format_number(x).ok()) {
            Some(x) => CValue::Str(format!("{s} ({x})")),
            None => v.clone(),
        },
        CValue::Arr(all) => CValue::Arr(all.iter().map(told).collect()),
        CValue::Obj(o) => CValue::Obj(o.iter().map(|(k, v)| (k.clone(), told(v))).collect()),
        _ => v.clone(),
    }
}

/// Whether `o` is a rigid motion as this program writes it: the rotation `r`, three rows, and the translation
/// `t`, which is in metres. A scale is `s`.
fn is_motion(o: &BTreeMap<String, CValue>) -> bool {
    let three = |v: Option<&CValue>| if let Some(CValue::Arr(all)) = v { all.len() == 3 } else { false };
    let numbers = |v: &CValue| if let CValue::Arr(all) = v { all.iter().all(|x| number(x).is_some()) } else { false };
    three(o.get("r"))
        && three(o.get("t"))
        && o.get("t").is_some_and(numbers)
        && matches!(o.get("r"), Some(CValue::Arr(rows)) if rows.iter().all(numbers))
}

/// The kind of a quantity that a command takes as `{"text": "2.5", "unit": "mm"}`, which its description says.
fn as_written(schema: &CValue) -> Option<&'static str> {
    let of = member(schema, "properties")?;
    member(of, "text").and(member(of, "unit"))?;
    let said = str_of(member(schema, "description"))?;
    let kinds = [("A length as you write it", "length"), ("An angle as you write it", "angle")];
    kinds.into_iter().find(|(start, _)| said.starts_with(start)).map(|(_, kind)| kind)
}

/// `v` in that form: from `"2.5mm"`, from a zero, or from `{"value": 2.5, "unit": "mm"}`.
fn said_as_written(v: &CValue, kind: &str, say: &Say<'_>) -> Result<CValue, String> {
    let text = match (v, member(v, "value"), member(v, "unit")) {
        (CValue::Str(s), ..) => s.clone(),
        (CValue::Num(x), ..) if *x == 0.0 => format!("0{}", if kind == "angle" { "deg" } else { "mm" }),
        // In a file such a parameter takes no plain number either.
        (CValue::Num(_), ..) => {
            let file = format!(
                "in a file too, as {{\"text\": \"10\", \"unit\": \"{}\"}}",
                if kind == "angle" { "deg" } else { "mm" }
            );
            return say(v, kind, None).map_err(|why| why.replace(crate::written::FILE, &file));
        }
        (_, Some(CValue::Num(x)), Some(CValue::Str(unit))) => {
            format!("{}{unit}", fid_canon::format_number(*x).unwrap_or_default())
        }
        (_, Some(CValue::Str(x)), Some(CValue::Str(unit))) => format!("{x}{unit}"),
        _ => return Ok(v.clone()),
    };
    match say(&CValue::Str(text), kind, None)? {
        CValue::Obj(mut o) => {
            if let Some(value) = o.remove("value") {
                o.insert("text".to_string(), value);
            }
            Ok(CValue::Obj(o))
        }
        other => Ok(other),
    }
}

impl<'s> Walk<'s> {
    fn typed(&self, v: &CValue, schemas: &[&'s CValue], say: &Say<'_>, depth: usize) -> Result<CValue, String> {
        if depth > MAX_DEPTH {
            return Ok(v.clone());
        }
        if let Some(kind) = schemas.iter().find_map(|s| as_written(s)) {
            return said_as_written(v, kind, say);
        }
        let kind = match self.quantity(schemas, None) {
            Some(Quantity::Length) => Some("length"),
            Some(Quantity::Area) => Some("area"),
            Some(Quantity::Angle) => Some("angle"),
            None => None,
        };
        let unit = schemas.iter().find_map(|s| str_of(member(s, "x-unit")));
        let text = schemas.iter().any(|s| str_of(member(s, "type")) == Some("string"));
        Ok(match (v, kind) {
            (CValue::Num(_), Some(kind)) => say(v, kind, unit)?,
            (CValue::Str(_), Some(kind)) if !text => say(v, kind, unit)?,
            (CValue::Arr(all), _) => CValue::Arr(
                all.iter()
                    .enumerate()
                    .map(|(i, x)| self.typed(x, &self.of_item(schemas, i, x), say, depth + 1))
                    .collect::<Result<_, _>>()?,
            ),
            // As people write it: `{"value": 1, "unit": "mm"}`; the bus takes the decimal as a text.
            (CValue::Obj(o), Some(kind)) if o.len() == 2 => match (o.get("value"), o.get("unit")) {
                (Some(CValue::Num(x)), Some(CValue::Str(own))) => {
                    let x = fid_canon::format_number(*x).unwrap_or_default();
                    say(&CValue::Str(format!("{x}{own}")), kind, unit)?
                }
                (Some(CValue::Str(x)), Some(CValue::Str(own))) if !own.is_ascii() || kind == "area" => {
                    say(&CValue::Str(format!("{x}{own}")), kind, unit)?
                }
                _ => v.clone(),
            },
            (CValue::Obj(o), None) => CValue::Obj(
                o.iter()
                    .map(|(k, x)| {
                        let next = self.of_member(schemas, k, x);
                        // `{"mm": 0.05}`: the key says the unit of a plain number (I18N.UNITS.INPUT).
                        let own = |v: &CValue, kind: &str, unit: Option<&str>| match v {
                            CValue::Num(_) => Ok(v.clone()),
                            v => say(v, kind, unit),
                        };
                        let named = ["mm", "deg"].contains(&k.as_str())
                            && schemas.iter().any(|s| member(s, "properties").is_some_and(|p| member(p, k).is_some()));
                        let say: &Say<'_> = if named { &own } else { say };
                        Ok((k.clone(), self.typed(x, &next, say, depth + 1)?))
                    })
                    .collect::<Result<_, String>>()?,
            ),
            _ => v.clone(),
        })
    }

    /// The plain schemas that `value` stands under: references followed, and of a choice the branches
    /// that it fits.
    fn expand(&self, mut open: Vec<&'s CValue>, value: &CValue) -> Vec<&'s CValue> {
        let mut out: Vec<&'s CValue> = Vec::new();
        while let Some(schema) = open.pop() {
            // A schema that refers to itself ends here.
            if out.len() >= MAX_DEPTH || out.iter().any(|s| std::ptr::eq(*s, schema)) {
                continue;
            }
            out.push(schema);
            if let Some(target) = str_of(member(schema, "$ref")).and_then(|r| r.strip_prefix("#/")) {
                let step = |at: &'s CValue, key: &str| member(at, &key.replace("~1", "/").replace("~0", "~"));
                open.extend(self.root.and_then(|root| target.split('/').try_fold(root, step)));
            }
            for key in ["anyOf", "oneOf", "allOf"] {
                let Some(CValue::Arr(branches)) = member(schema, key) else { continue };
                open.extend(branches.iter().filter(|b| key == "allOf" || fits(b, value)));
            }
        }
        out
    }

    /// What the number is: by the schemas, or, when they say nothing about it, `otherwise`. Two that
    /// disagree, and a quantity that is none of these, are no such quantity.
    fn quantity(&self, schemas: &[&CValue], otherwise: Option<Quantity>) -> Option<Quantity> {
        let mut found = schemas.iter().filter_map(|s| {
            match (str_of(member(s, "x-quantity"))?, str_of(member(s, "x-unit")).unwrap_or_default()) {
                ("length", "m" | "") => Some(Some(Quantity::Length)),
                ("area", "m2" | "") => Some(Some(Quantity::Area)),
                ("angle", "rad" | "") => Some(Some(Quantity::Angle)),
                _ => Some(None),
            }
        });
        let Some(first) = found.next() else { return otherwise };
        first.filter(|_| found.all(|q| q == first))
    }

    /// [`Walk::quantity`] of the number `v`. What an exact one is, is said of its bits.
    fn quantity_of(&self, v: &CValue, schemas: &[&'s CValue], otherwise: Option<Quantity>) -> Option<Quantity> {
        match v {
            CValue::Obj(o) if number(v).is_some() => {
                let bits = o.get("hex").map(|bits| self.of_member(schemas, "hex", bits));
                self.quantity(&bits.unwrap_or_default(), otherwise)
            }
            _ => self.quantity(schemas, otherwise),
        }
    }

    fn of_member(&self, schemas: &[&'s CValue], key: &str, value: &CValue) -> Vec<&'s CValue> {
        let next = schemas.iter().filter_map(|s| {
            member(s, "properties")
                .and_then(|p| member(p, key))
                .or_else(|| member(s, "additionalProperties").filter(|a| matches!(a, CValue::Obj(_))))
        });
        self.expand(next.collect(), value)
    }

    fn of_item(&self, schemas: &[&'s CValue], i: usize, value: &CValue) -> Vec<&'s CValue> {
        let next = schemas.iter().filter_map(|s| match (member(s, "prefixItems"), member(s, "items")) {
            (Some(CValue::Arr(first)), rest) => first.get(i).or(rest),
            (_, rest) => rest,
        });
        self.expand(next.collect(), value)
    }

    /// `named` is what the name of a member says about the numbers in it.
    fn value(&self, v: &CValue, schemas: &[&'s CValue], named: Option<Quantity>, metres: f64, depth: usize) -> CValue {
        if depth > MAX_DEPTH {
            return v.clone();
        }
        let said = self.quantity_of(v, schemas, named);
        match v {
            CValue::Arr(items) => {
                let each: Vec<_> = items.iter().enumerate().map(|(i, x)| (x, self.of_item(schemas, i, x))).collect();
                let one = |(x, s): &(&CValue, Vec<&'s CValue>)| Some((number(x)?, self.quantity_of(x, s, said)?));
                // Numbers of one quantity are one text, `[0, 50, 0] mm`: a unit behind each is hard to read.
                let all: Option<Vec<_>> = each.iter().map(one).collect();
                if let Some(all) = all.filter(|all| !all.is_empty()) {
                    if let Some(text) = self.list(&all, metres) {
                        return CValue::Str(text);
                    }
                    // Lengths in a frame without a known scale.
                    if self.people && all.iter().all(|(_, q)| *q != Quantity::Angle) && metres.is_nan() {
                        let raw: Vec<String> =
                            all.iter().filter_map(|(x, _)| fid_canon::format_number(*x).ok()).collect();
                        return CValue::Str(format!("[{}] {NO_SCALE}", raw.join(", ")));
                    }
                }
                CValue::Arr(each.iter().map(|(x, s)| self.value(x, s, said, metres, depth + 1)).collect())
            }
            CValue::Obj(o) if said.is_none() || number(v).is_none() => self.object(o, schemas, metres, depth),
            _ => match said.and_then(|q| self.text(number(v)?, q, metres)) {
                Some(text) => CValue::Str(text),
                None if !self.people => v.clone(),
                None => match (number(v), said) {
                    (Some(x), Some(_)) if metres.is_nan() => fid_canon::format_number(x)
                        .map_or_else(|_| v.clone(), |x| CValue::Str(format!("{x} {NO_SCALE}"))),
                    (Some(_), None) if is_pure(schemas) => told(v),
                    _ => v.clone(),
                },
            },
        }
    }

    /// A quantity that is kept as it was typed, in the units of the values beside it, with the typed text behind it
    /// where that has another unit: nobody should have to compare inches with millimetres by eye.
    fn as_typed(&self, v: &CValue, schemas: &[&CValue]) -> Option<String> {
        let CValue::Str(typed) = v else { return None };
        if self.whole {
            return None;
        }
        let says =
            |s: &&&CValue| str_of(member(s, "description")).is_some_and(|d| d.starts_with("As typed: a length or"));
        schemas.iter().find(says)?;
        let (value, unit) = crate::args::split_quantity(typed.trim())?;
        let (x, quantity, shown) = match unit {
            "deg" => (value.parse::<f64>().ok()?.to_radians(), Quantity::Angle, Unit::Deg),
            "rad" => (value.parse().ok()?, Quantity::Angle, Unit::Rad),
            "arcmin" => ((value.parse::<f64>().ok()? / 60.0).to_radians(), Quantity::Angle, Unit::One),
            "arcsec" => ((value.parse::<f64>().ok()? / 3600.0).to_radians(), Quantity::Angle, Unit::One),
            "gon" => ((value.parse::<f64>().ok()? * 0.9).to_radians(), Quantity::Angle, Unit::One),
            _ => {
                let shown = [Unit::M, Unit::Mm, Unit::Um, Unit::In].into_iter().find(|u| u.symbol() == unit);
                let metres = crate::written::in_metres(typed.trim()).ok()?.parse().ok()?;
                (metres, Quantity::Length, shown.unwrap_or(Unit::One))
            }
        };
        if [self.units.length, self.units.angle].contains(&shown) {
            return None;
        }
        Some(format!("{} ({typed})", self.text(x, quantity, 1.0)?))
    }

    fn object(&self, o: &BTreeMap<String, CValue>, schemas: &[&'s CValue], metres: f64, depth: usize) -> CValue {
        let scale = match o.get("metres_per_unit") {
            None => 1.0,
            Some(CValue::Num(x)) => *x,
            Some(CValue::Str(x)) => x.parse().unwrap_or(f64::NAN),
            Some(_) => f64::NAN,
        };
        // Without a scale that can be read, no length in here is known in metres, and it stays bare.
        let metres = if scale.is_finite() && scale > 0.0 { metres * scale } else { f64::NAN };
        if let Some(decided) = self.decided(o, schemas, metres, depth) {
            return decided;
        }
        if let Some(pair) = self.pair(o, metres, depth) {
            return pair;
        }
        let motion = is_motion(o);
        let mut out = BTreeMap::new();
        for (key, v) in o {
            let next = self.of_member(schemas, key, v);
            if motion && ["r", "s", "t"].contains(&key.as_str()) {
                let shown = match key.as_str() {
                    "t" => self.value(v, &next, Some(Quantity::Length), metres, depth + 1),
                    _ if self.people => told(v),
                    _ => v.clone(),
                };
                out.insert(key.clone(), shown);
                continue;
            }
            // Metadata and marked texts are what somebody wrote, their names too.
            if key == "metadata" || next.iter().any(|s| member(s, "x-untrusted") == Some(&CValue::Bool(true))) {
                out.insert(key.clone(), v.clone());
                continue;
            }
            if let Some(shown) = self.as_typed(v, &next) {
                out.insert(key.clone(), CValue::Str(shown));
                continue;
            }
            // A map with free keys holds names from outside, which say nothing.
            let ours = schemas.iter().all(|s| {
                !matches!(member(s, "additionalProperties"), Some(CValue::Obj(_)))
                    || member(s, "properties").is_some_and(|p| member(p, key).is_some())
            });
            let ends = [("_m", Quantity::Length), ("_m2", Quantity::Area), ("_rad", Quantity::Angle)];
            let named = ends.into_iter().find_map(|(end, q)| Some((key.strip_suffix(end)?, Some(q))));
            let (short, named) = named.unwrap_or((key.as_str(), None));
            let named = named.filter(|_| ours);
            let shown = self.value(v, &next, named, metres, depth + 1);
            // `distance_m` is no name for millimetres.
            let name =
                if named.is_some() && shown != *v && !short.is_empty() && !o.contains_key(short) { short } else { key };
            out.insert(name.to_string(), shown);
        }
        // Beside the scale of a frame, a number without a unit is counted in units of that frame.
        let scaled = |key: &str| {
            let one = |v: &CValue| matches!(v, CValue::Str(s) if s == "1") || *v == CValue::Num(1.0);
            o.get(key).is_some_and(|v| !one(v))
        };
        if !self.people || !["metres_per_unit", "to_metres_per_unit"].into_iter().any(scaled) {
            return CValue::Obj(out);
        }
        // Not that of the scale itself.
        let bare = |(k, v): (&String, &CValue)| !k.ends_with("metres_per_unit") && k != "scale" && has_number(v);
        let has_bare = out.iter().any(bare);
        let mut out = CValue::Obj(out);
        if has_bare {
            out = told(&out);
            if let CValue::Obj(o) = &mut out {
                let what = "a length without a unit is in units of the frame";
                o.entry("numbers".to_string()).or_insert_with(|| CValue::Str(what.to_string()));
            }
        }
        out
    }

    /// An object with the SI unit code of the decisions: its numbers with their unit, and without the code.
    ///
    /// They are exact decimals, and what a person compares is the value with its limits. So the shown
    /// numbers have to stand in the same order as the exact ones, and none may become equal to another by
    /// rounding: a value that is just over a limit must not look as if it were on it. If neither 15 nor 17
    /// digits show that, the exact ones stay, in SI.
    fn decided(
        &self,
        o: &BTreeMap<String, CValue>,
        schemas: &[&'s CValue],
        metres: f64,
        depth: usize,
    ) -> Option<CValue> {
        let (q, si) = match str_of(o.get("unit"))? {
            "si:m" => (Quantity::Length, "m"),
            "si:rad" => (Quantity::Angle, "rad"),
            _ => return None,
        };
        let exact = |key: &'static str| {
            let v = o.get(key)?;
            let text = str_of(Some(v)).map(str::to_string).or_else(|| number(v).map(|x| format!("{x:e}")));
            let bits = number(v).map(|x| format!("{x:e}"));
            let text = bits.or(text)?;
            Some((key, text.parse::<Decimal>().ok()?, text))
        };
        let all: Vec<(&'static str, Decimal, String)> = EXACT.iter().filter_map(|k| exact(k)).collect();
        if all.is_empty() {
            return None;
        }
        let rounded = |digits: u8| -> Option<Vec<String>> {
            let one = |(_, _, text): &(&str, Decimal, String)| {
                self.digits_to(text.parse().ok()?, q, metres, Precision::SigDigits(digits))
            };
            let shown: Vec<String> = all.iter().map(one).collect::<Option<_>>()?;
            let again: Vec<Decimal> = shown.iter().map(|s| s.parse().ok()).collect::<Option<_>>()?;
            let same = |i: usize, j: usize| all[i].1.cmp(&all[j].1) == again[i].cmp(&again[j]);
            (0..all.len()).all(|i| (0..i).all(|j| same(i, j))).then_some(shown)
        };
        let (shown, unit) = match rounded(15).or_else(|| rounded(17)) {
            Some(shown) => (shown, self.symbol(q)),
            None => (all.iter().map(|(_, _, text)| text.clone()).collect(), si.to_string()),
        };
        let named: BTreeMap<&str, String> =
            all.iter().zip(shown).map(|((key, _, _), s)| (*key, format!("{s} {unit}"))).collect();
        let mut out = BTreeMap::new();
        for (key, v) in o.iter().filter(|(k, _)| *k != "unit") {
            let shown = named.get(key.as_str()).map(|s| CValue::Str(s.clone()));
            let next = self.of_member(schemas, key, v);
            out.insert(key.clone(), shown.unwrap_or_else(|| self.value(v, &next, None, metres, depth + 1)));
        }
        Some(CValue::Obj(out))
    }

    /// `{"unit": "m", "value": ...}` as one text; with other members, which must hold no number, as
    /// the object without `unit`.
    fn pair(&self, o: &BTreeMap<String, CValue>, metres: f64, depth: usize) -> Option<CValue> {
        let q = match o.get("unit") {
            Some(CValue::Str(u)) if u == "m" => Quantity::Length,
            Some(CValue::Str(u)) if u == "m2" => Quantity::Area,
            Some(CValue::Str(u)) if u == "rad" => Quantity::Angle,
            _ => return None,
        };
        let value = o.get("value")?;
        let others = || o.iter().filter(|(k, _)| *k != "unit" && *k != "value");
        let quiet = |v: &CValue| matches!(v, CValue::Null | CValue::Bool(_) | CValue::Str(_)) && number(v).is_none();
        if !others().all(|(_, v)| quiet(v)) {
            return None;
        }
        let shown = self.value(value, &[], Some(q), metres, depth + 1);
        if shown == *value {
            return None;
        }
        if o.len() == 2 {
            return Some(shown);
        }
        let mut out: BTreeMap<_, _> = others().map(|(k, v)| (k.clone(), v.clone())).collect();
        out.insert("value".to_string(), shown);
        Some(CValue::Obj(out))
    }

    fn symbol(&self, q: Quantity) -> String {
        match q {
            Quantity::Length => self.units.length.symbol().to_string(),
            Quantity::Area => format!("{}^2", self.units.length.symbol()),
            Quantity::Angle => self.units.angle.symbol().to_string(),
        }
    }

    fn text(&self, x: f64, q: Quantity, metres: f64) -> Option<String> {
        Some(format!("{} {}", self.digits(x, q, metres)?, self.symbol(q)))
    }

    fn list(&self, all: &[(f64, Quantity)], metres: f64) -> Option<String> {
        let q = all.first()?.1;
        if all.iter().any(|(_, other)| *other != q) {
            return None;
        }
        let each: Option<Vec<_>> = all.iter().map(|(x, q)| self.digits(*x, *q, metres)).collect();
        Some(format!("[{}] {}", each?.join(", "), self.symbol(q)))
    }

    /// The digits of `x` in the unit of `q`. `None` for a number that has none.
    fn digits(&self, x: f64, q: Quantity, metres: f64) -> Option<String> {
        self.digits_to(x, q, metres, DIGITS)
    }

    fn digits_to(&self, x: f64, q: Quantity, metres: f64, precision: Precision) -> Option<String> {
        let length = self.units.length;
        if self.whole {
            let x = match q {
                Quantity::Length if !metres.is_nan() => x * metres,
                Quantity::Area if !metres.is_nan() => x * metres * metres,
                Quantity::Angle => x,
                _ => return None,
            };
            return fid_canon::format_number(x).ok();
        }
        let (formatter, unit, x) = match q {
            Quantity::Length | Quantity::Area if metres.is_nan() => return None,
            Quantity::Length if metres != 1.0 => (FormatterId::LENGTH_V1, length, x * metres),
            Quantity::Length => (FormatterId::LENGTH_V1, length, x),
            // The formatter divides by the unit once, and this does it once before.
            Quantity::Area => (FormatterId::LENGTH_V1, length, x * metres * metres * per_metre(length)?),
            Quantity::Angle => (FormatterId::ANGLE_V1, self.units.angle, x),
        };
        let spec = FormatSpec { formatter, unit, precision, limits: None };
        let text = fmt::format(x, &spec).ok()?.value;
        let plain =
            |s: &str| if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.') } else { s }.to_string();
        if x == 0.0 || (SMALL..1.0 / SMALL).contains(&x.abs()) {
            return Some(plain(&text));
        }
        // The digits are those of the formatter; only the point moves.
        let (sign, abs) = text.strip_prefix('-').map_or(("", text.as_str()), |t| ("-", t));
        let point = abs.find('.').unwrap_or(abs.len());
        let digits: String = abs.chars().filter(char::is_ascii_digit).collect();
        let first = digits.find(|c| c != '0')?;
        let exponent = i64::try_from(point).ok()? - i64::try_from(first).ok()? - 1;
        let (lead, rest) = digits.get(first..)?.split_at_checked(1)?;
        Some(format!("{sign}{}e{exponent}", plain(&format!("{lead}.{rest}"))))
    }
}
