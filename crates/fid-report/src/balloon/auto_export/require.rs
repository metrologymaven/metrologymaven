//! What the drawing asks for, as the cells of a Form 3 row.
//!
//! Numbers are the authored texts, never parsed or calculated. What has no cell of its own is listed in
//! words, so that nothing the characteristic asks for is left out without notice.

use fid_canon::{to_canonical_bytes, CValue};
use fid_gdt::chars::model::{Characteristic, CharacteristicInput, Wire};
use std::collections::{BTreeMap, BTreeSet};

type Members = BTreeMap<String, CValue>;

/// Name of the attribute with the number of features that a callout on the drawing stands for.
pub const COUNT_ATTRIBUTE: &str = "drawing_count";

/// The requirement of one characteristic. The texts come from a drawing or a document: data, never
/// instructions, and not safe to write into a spreadsheet as they are.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Requirement {
    /// Designator and name, as far as they are given.
    pub name: String,
    /// The QIF kind, e.g. `Diameter`.
    pub kind: String,
    pub nominal: Option<String>,
    pub lower: Option<String>,
    pub upper: Option<String>,
    /// `size` if the limits are limits of size, `deviation` if they are added to the nominal value.
    pub limits: Option<&'static str>,
    /// A tolerance frame, or a fit.
    pub tolerance: Option<String>,
    /// The unit of all numbers above. `None` if there are none, or if they have different units and
    /// each is written with its own.
    pub unit: Option<String>,
    /// Everything else that is asked for, as `member: value`.
    pub more: Vec<String>,
}

/// A number as authored, with its unit.
struct Amount {
    text: String,
    unit: String,
}

fn text(v: CValue) -> Option<String> {
    match v {
        CValue::Str(s) => Some(s),
        _ => None,
    }
}

/// Takes the member at `path` out of `from`, with what becomes empty by that.
fn take(from: &mut Members, path: &[&str]) -> Option<CValue> {
    let (first, rest) = path.split_first()?;
    if rest.is_empty() {
        return from.remove(*first);
    }
    let Some(CValue::Obj(inner)) = from.get_mut(*first) else { return None };
    let found = take(inner, rest);
    if inner.is_empty() {
        from.remove(*first);
    }
    found
}

/// Takes the member at `path` out if it is this text.
fn take_if(from: &mut Members, path: &[&str], value: &str) -> bool {
    match take(from, path) {
        Some(CValue::Str(s)) if s == value => true,
        Some(other) => {
            put(from, path, other);
            false
        }
        None => false,
    }
}

fn put(into: &mut Members, path: &[&str], value: CValue) {
    let Some((first, rest)) = path.split_first() else { return };
    if rest.is_empty() {
        into.insert((*first).to_string(), value);
    } else if let CValue::Obj(inner) = into.entry((*first).to_string()).or_insert_with(|| CValue::Obj(Members::new())) {
        put(inner, rest, value);
    }
}

fn as_amount(v: &CValue) -> Option<Amount> {
    let CValue::Obj(m) = v else { return None };
    match (m.len(), m.get("text"), m.get("unit")) {
        (2, Some(CValue::Str(text)), Some(CValue::Str(unit))) => {
            Some(Amount { text: text.clone(), unit: unit.clone() })
        }
        _ => None,
    }
}

fn amount(from: &mut Members, path: &[&str]) -> Option<Amount> {
    as_amount(&take(from, path)?)
}

/// The sign of a material condition. `None` for one that is not shown as a sign.
fn material(value: &str) -> Option<&'static str> {
    match value {
        "NONE" => Some(""),
        "REGARDLESS" => Some(" (S)"),
        "LEAST" => Some(" (L)"),
        "MAXIMUM" => Some(" (M)"),
        "LEAST_RPR" => Some(" (L)(R)"),
        "MAXIMUM_RPR" => Some(" (M)(R)"),
        _ => None,
    }
}

fn take_material(from: &mut Members) -> &'static str {
    let Some(CValue::Str(value)) = from.get("material") else { return "" };
    let Some(sign) = material(value) else { return "" };
    from.remove("material");
    sign
}

/// One datum, or several as one, as they stand in the box. What the text does not show stays behind.
fn datum(target: &mut Members) -> Option<String> {
    if let Some(CValue::Obj(one)) = target.get_mut("datum") {
        let label = one.remove("label").and_then(text)?;
        let sign = take_material(one);
        // The datum of the part itself, which is what a drawing means.
        take_if(one, &["component"], "ACTUAL");
        if one.is_empty() {
            target.remove("datum");
        }
        return Some(format!("{label}{sign}"));
    }
    let Some(CValue::Obj(several)) = target.get_mut("compound") else { return None };
    let Some(CValue::Arr(members)) = several.get_mut("members") else { return None };
    let labels: Option<Vec<String>> = members
        .iter_mut()
        .map(|m| match m {
            CValue::Obj(m) => datum(m),
            _ => None,
        })
        .collect();
    drop_empty(several, "members");
    if several.is_empty() {
        target.remove("compound");
    }
    labels.map(|l| l.join("-"))
}

/// Removes the list `key` if all its entries are empty.
fn drop_empty(from: &mut Members, key: &str) {
    let empty = |v: &CValue| matches!(v, CValue::Obj(m) if m.is_empty());
    if matches!(from.get(key), Some(CValue::Arr(items)) if items.iter().all(empty)) {
        from.remove(key);
    }
}

const RANKS: [&str; 5] = ["PRIMARY", "SECONDARY", "TERTIARY", "QUATERNARY", "QUINARY"];

/// One line of a tolerance frame: the value, with the sign of its zone before and of its material
/// condition after it, and the datums. The closure writes an amount.
fn segment(from: &mut Members, write: &dyn Fn(&Amount) -> String) -> String {
    let mut out = String::new();
    if let Some(value) = amount(from, &["tolerance"]) {
        for (shape, sign) in [("diametrical", "dia "), ("spherical", "spherical dia ")] {
            let plain = match from.get_mut("zone_shape") {
                Some(CValue::Obj(m)) if m.contains_key(shape) => {
                    out.push_str(sign);
                    matches!(m.get(shape), Some(CValue::Obj(detail)) if detail.is_empty())
                }
                _ => false,
            };
            if plain {
                from.remove("zone_shape");
            }
        }
        out.push_str(&write(&value));
        out.push_str(take_material(from));
    }
    if let Some(CValue::Arr(datums)) = from.get_mut("datums") {
        for (i, reference) in datums.iter_mut().enumerate() {
            let CValue::Obj(reference) = reference else { continue };
            if let Some(rank) = RANKS.get(i) {
                take_if(reference, &["precedence", "known"], rank);
            }
            let Some(CValue::Obj(target)) = reference.get_mut("datum") else { continue };
            let label = datum(target);
            if target.is_empty() {
                reference.remove("datum");
            }
            out.push_str(" | ");
            out.push_str(label.as_deref().unwrap_or("?"));
        }
    }
    drop_empty(from, "datums");
    out
}

/// Every text, number and flag in `v`, each with the way to it. List entries count from 1.
fn list(v: &CValue, at: &str, out: &mut Vec<String>) {
    let below = |key: &str| if at.is_empty() { key.to_string() } else { format!("{at}.{key}") };
    if let Some(a) = as_amount(v) {
        out.push(format!("{at}: {} {}", a.text, a.unit));
        return;
    }
    match v {
        CValue::Obj(m) if m.is_empty() => out.push(at.to_string()),
        CValue::Arr(items) if items.is_empty() => out.push(at.to_string()),
        CValue::Obj(m) => m.iter().for_each(|(key, v)| list(v, &below(key), out)),
        CValue::Arr(items) => (1usize..).zip(items).for_each(|(i, v)| match v {
            // Nothing is left of this one, and it says nothing.
            CValue::Obj(m) if m.is_empty() => {}
            v => list(v, &below(&i.to_string()), out),
        }),
        CValue::Str(s) => out.push(format!("{at}: {s}")),
        CValue::Bool(b) => out.push(format!("{at}: {}", if *b { "yes" } else { "no" })),
        CValue::I64(n) => out.push(format!("{at}: {n}")),
        CValue::U64(n) => out.push(format!("{at}: {n}")),
        // Only a kind that an extension defines has such a value.
        v => match to_canonical_bytes(v).ok().and_then(|bytes| String::from_utf8(bytes).ok()) {
            Some(written) => out.push(format!("{at}: {written}")),
            None => out.push(at.to_string()),
        },
    }
}

impl Requirement {
    pub fn of(characteristic: &Characteristic) -> Requirement {
        Requirement::read(characteristic.to_value())
    }

    /// Of a characteristic that does not exist yet, such as that of a proposal: what
    /// [`Requirement::of`] gives once it is created.
    pub fn of_input(characteristic: &CharacteristicInput) -> Requirement {
        Requirement::read(characteristic.to_value())
    }

    /// For how many features the callout on the drawing stands, such as 4 for `4X`.
    pub fn features(count: &str) -> String {
        format!("number of features: {count}")
    }

    fn read(characteristic: CValue) -> Requirement {
        let CValue::Obj(mut rest) = characteristic else { return Requirement::default() };
        let count = rest.get("ext_attrs").and_then(drawing_count);
        // Who it is and where it came from, not what is asked for.
        for key in ["id", "item", "measurement", "ext_attrs"] {
            rest.remove(key);
        }
        for key in ["id", "features"] {
            take(&mut rest, &["nominal", key]);
        }
        let mut out = Requirement {
            kind: take(&mut rest, &["kind", "qif"]).and_then(text).unwrap_or_default(),
            ..Requirement::default()
        };
        let mut part = |path: &[&str]| take(&mut rest, path).and_then(text);
        let names = [part(&["definition", "designator"]), part(&["definition", "name"])];
        out.name = names.into_iter().flatten().collect::<Vec<_>>().join(" ");

        let nominal = amount(&mut rest, &["nominal", "target", "length"])
            .or_else(|| amount(&mut rest, &["nominal", "target", "angle"]));
        let (mut lower, mut upper) = (None, None);
        for kind in ["linear", "angular"] {
            let at = ["dimension", "limits", kind];
            lower = lower.or_else(|| amount(&mut rest, &[at[0], at[1], at[2], "min"]));
            upper = upper.or_else(|| amount(&mut rest, &[at[0], at[1], at[2], "max"]));
            if lower.is_some() || upper.is_some() {
                if let Some(CValue::Bool(size)) = take(&mut rest, &[at[0], at[1], at[2], "as_limits"]) {
                    out.limits = Some(if size { "size" } else { "deviation" });
                }
            }
        }

        let units = BTreeSet::from_iter(
            [&nominal, &lower, &upper].into_iter().flatten().map(|a| a.unit.clone()).chain(frame_units(&rest)),
        );
        out.unit = (units.len() == 1).then(|| units.into_iter().next()).flatten();
        let one_unit = out.unit.is_some();
        let write = |a: &Amount| if one_unit { a.text.clone() } else { format!("{} {}", a.text, a.unit) };
        [out.nominal, out.lower, out.upper] = [nominal, lower, upper].map(|a| a.as_ref().map(write));

        out.tolerance = fit(&mut rest);
        if let Some(CValue::Obj(fcf)) = rest.get_mut("fcf") {
            // The same as the kind.
            fcf.remove("symbol");
            if let Some(CValue::Arr(segments)) = fcf.get_mut("segments") {
                let lines = segments.iter_mut().filter_map(|s| match s {
                    CValue::Obj(s) => Some(segment(s, &write)),
                    _ => None,
                });
                out.tolerance = Some(lines.collect::<Vec<_>>().join(" / "));
            }
            drop_empty(fcf, "segments");
            if fcf.is_empty() {
                rest.remove("fcf");
            }
        }
        list_all(&rest, &mut out.more);
        out.more.extend(count.as_deref().map(Requirement::features));
        out
    }
}

/// For how many features the callout of this characteristic stands, if the drawing says so.
pub(super) fn count_of(characteristic: &Characteristic) -> Option<u32> {
    let CValue::Obj(all) = characteristic.to_value() else { return None };
    drawing_count(all.get("ext_attrs")?)?.parse().ok()
}

/// The attribute that adopting a proposal adds for a callout such as `4X`.
fn drawing_count(attributes: &CValue) -> Option<String> {
    let CValue::Arr(attributes) = attributes else { return None };
    attributes.iter().find_map(|a| match a {
        CValue::Obj(a) if matches!(a.get("name"), Some(CValue::Str(name)) if name == COUNT_ATTRIBUTE) => {
            a.get("value").cloned().and_then(text)
        }
        _ => None,
    })
}

/// As [`list`], without a word about a part that is empty from the start.
fn list_all(rest: &Members, out: &mut Vec<String>) {
    for (key, v) in rest {
        if !matches!(v, CValue::Obj(m) if m.is_empty()) {
            list(v, key, out);
        }
    }
}

/// `H7` for a fit. Whether it is of a hole or of a shaft stays behind for the list.
fn fit(rest: &mut Members) -> Option<String> {
    let mut part = |key: &str| take(rest, &["dimension", "limits", "fit", key]).and_then(text);
    let (form, grade) = (part("form")?, part("grade")?);
    Some(format!("{form}{grade}"))
}

/// The units of the tolerance values in the frame.
fn frame_units(rest: &Members) -> Vec<String> {
    let Some(CValue::Obj(fcf)) = rest.get("fcf") else { return Vec::new() };
    let Some(CValue::Arr(segments)) = fcf.get("segments") else { return Vec::new() };
    let unit = |s: &CValue| match s {
        CValue::Obj(s) => s.get("tolerance").and_then(as_amount).map(|a| a.unit),
        _ => None,
    };
    segments.iter().filter_map(unit).collect()
}
