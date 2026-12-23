//! `gdt.list_results@1`, the table of the results of a project, and the form in which a journal
//! entry holds a finished record.
//!
//! A record names the entry that commits it, so it cannot be written into that entry as it is. The
//! entry holds the record without that name ([`uncommitted`]), and whoever reads the entry puts the
//! hash of the entry back ([`committed`]). Both sides then have the same bytes and the same digest as
//! `gdt.get_result@1`.

use super::{decided, RecordError, ResultRecord};
use crate::chars::changes;
use crate::chars::list::notice_schema;
use crate::chars::model::{Characteristic, CharacteristicKind, Wire};
use crate::decide::{self, readable};
use crate::evidence::{self, STATED_BY};
use crate::rules::{self, ACCEPTED_BY};
use fid_canon::CValue;
use fid_num::kdec::Decimal;
use fid_registry::{CommandDef, DefError};
use fid_types::Digest;

pub const LIST_RESULTS_COMMAND: &str = "gdt.list_results@1";
/// Rows of a page when the call names no limit.
pub const DEFAULT_LIMIT: usize = 100;
/// Most rows of a page.
pub const MAX_LIMIT: usize = 1000;
/// What stands for a part that nobody has named.
pub const NOT_KNOWN: &str = "not known";
const ENTRY: &str = "journal_entry";
const LIFECYCLE_SINCE: &str = "2026-12-22";

fn text(s: &str) -> CValue {
    CValue::Str(s.to_owned())
}

fn obj<const N: usize>(items: [(&str, CValue); N]) -> CValue {
    CValue::Obj(items.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

fn at<'a>(v: &'a CValue, path: &[&str]) -> Option<&'a CValue> {
    path.iter().try_fold(v, |v, k| if let CValue::Obj(o) = v { o.get(*k) } else { None })
}

fn copy(v: &CValue, path: &[&str]) -> CValue {
    at(v, path).cloned().unwrap_or(CValue::Null)
}

fn bits(v: Option<&CValue>) -> Option<f64> {
    let x = match v? {
        CValue::F64Bits(x) | CValue::Num(x) => *x,
        CValue::Str(s) => f64::from_bits(u64::from_str_radix(s.strip_prefix("0x")?, 16).ok()?),
        _ => return None,
    };
    x.is_finite().then_some(x)
}

/// The record without the entry that commits it.
pub fn uncommitted(record: &ResultRecord) -> Result<CValue, RecordError> {
    let bytes = record.canonical_json();
    let mut v = fid_canon::parse_with_limits(bytes, bytes.len(), 32).map_err(|_| RecordError::CanonicalEncoding)?;
    if let CValue::Obj(o) = &mut v {
        o.remove(ENTRY);
    }
    Ok(v)
}

/// The record that `entry` commits, and its digest. `None` if `body` is no uncommitted record.
pub fn committed(body: &CValue, entry: Digest) -> Option<(CValue, Digest)> {
    let CValue::Obj(o) = body else { return None };
    if o.contains_key(ENTRY) {
        return None;
    }
    let mut o = o.clone();
    o.insert(ENTRY.to_owned(), text(entry.as_str()));
    let record = CValue::Obj(o);
    let bytes = fid_canon::to_canonical_bytes(&record).ok()?;
    Some((record, Digest::from_bytes(fid_canon::digest_bytes(&bytes).0)))
}

/// The value of a record in SI units, and its unit.
pub fn value_of(record: &CValue) -> Option<(f64, &str)> {
    match at(record, &["value", "unit"])? {
        CValue::Str(unit) => Some((bits(at(record, &["value", "value"]))?, unit)),
        _ => None,
    }
}

/// A number as people read it, as a decimal text, and its unit: `mm`, `deg` or `1`. It is rounded to
/// 12 decimals, which is far below what any machine measures; the record has the exact value.
fn plain(si: f64, unit: &str) -> Option<(String, &'static str)> {
    let CValue::Obj(shown) = readable(si, unit) else { return None };
    let (key, CValue::Num(x)) = shown.first_key_value()? else { return None };
    let shown = match key.as_str() {
        "mm" => "mm",
        "deg" => "deg",
        _ => "1",
    };
    Some((short(&format!("{x:.12}")), shown))
}

/// A decimal text with a point, without the zeros at its end.
pub(super) fn short(all: &str) -> String {
    match all.trim_end_matches('0').trim_end_matches('.') {
        "" | "-" | "-0" => "0".to_owned(),
        s => s.to_owned(),
    }
}

/// A decimal with no more than 30 places on either side of its point, as a text.
fn written(d: &Decimal) -> Option<String> {
    let (sign, digits) = (if d.is_negative() { "-" } else { "" }, d.coeff().to_string());
    let exp = d.exp10();
    if !(-30..=30).contains(&exp) {
        return None;
    }
    let places = usize::try_from(exp.min(0).unsigned_abs()).ok()?;
    let zeros = "0".repeat(usize::try_from(exp.max(0)).ok()?);
    let all = format!("{digits:0>width$}{zeros}", width = places + 1);
    let (whole, part) = all.split_at(all.len() - places);
    Some(short(&format!("{sign}{whole}.{part}")))
}

fn number(x: Option<f64>, unit: &str) -> CValue {
    x.and_then(|x| plain(x, unit)).map_or(CValue::Null, |(t, _)| text(&t))
}

/// An authored number: a length is exact, because millimetres only move its point.
fn authored(d: &Decimal, unit: &str) -> CValue {
    let mm = d.shift10(3).ok().filter(|_| unit == "si:m");
    match mm.as_ref().and_then(written) {
        Some(t) => text(&t),
        None => number(d.to_f64().ok(), unit),
    }
}

/// What the row of a check says of its characteristic, as it was when the check ran.
fn asked(char: &Characteristic, bonus: Option<f64>, value: Option<(f64, &str)>) -> [(&'static str, CValue); 9] {
    let parts = char.parts();
    let or_null = |d: &Option<Decimal>, unit: &str| d.as_ref().map_or(CValue::Null, |d| authored(d, unit));
    let (lower, upper, note) = match decide::limits(char) {
        Ok(t) => {
            let upper = match (&t.usl, bonus.filter(|b| *b != 0.0)) {
                (Some(d), Some(b)) => number(d.to_f64().ok().map(|x| x + b), &t.unit),
                (d, _) => or_null(d, &t.unit),
            };
            (or_null(&t.lsl, &t.unit), upper, CValue::Null)
        }
        // There are limits, but not as two numbers, or there are none: the row says which.
        Err(e) => (CValue::Null, CValue::Null, text(e.reason())),
    };
    let nominal = decide::nominal(char);
    let deviation = match (&nominal, value) {
        (Some((n, of)), Some((x, unit))) if *of == unit => number(n.to_f64().ok().map(|n| x - n), unit),
        _ => CValue::Null,
    };
    let definition = parts.definition.to_value();
    let label = ["designator", "name"].iter().map(|k| copy(&definition, &[k])).find(|v| *v != CValue::Null);
    let shown = value.and_then(|(x, unit)| plain(x, unit));
    [
        ("bonus", number(bonus, "si:m")),
        ("deviation", deviation),
        ("kind", if let CharacteristicKind::Qif(k) = &parts.kind { text(k.as_str()) } else { CValue::Null }),
        ("label", label.unwrap_or(CValue::Null)),
        ("limits_note", note),
        ("lower", lower),
        ("nominal", nominal.map_or(CValue::Null, |(n, unit)| authored(&n, unit))),
        ("unit", shown.map_or(CValue::Null, |(_, unit)| text(unit))),
        ("upper", upper),
    ]
}

/// What a reader has to know before the number of a row is used. A program that does not know one of
/// them shows the number all the same, and says that it has a note that this version does not know.
pub const MARKS: [(&str, &str); 15] = [
    ("claimed", "the result rests on a claim that nothing here has checked"),
    (
        "decided_before",
        "there was another decision on this characteristic in this run, on other terms or with another outcome",
    ),
    ("declared_input", "an input of the uncertainty was declared by somebody"),
    ("imported", "the result was read from the file of another program"),
    ("kernel_unreleased", "the program that calculated it is not a released one"),
    ("one_setup_by_agent", "an assistant stated that all points are from one setup, and not a person"),
    ("one_setup_by_script", "a script stated that all points are from one setup, and not a person"),
    ("outdated", "the characteristic, its datums or the rules were changed after the check"),
    ("part_unknown", "nobody said which part was measured"),
    ("provisional", "the rules behind the result were not reviewed"),
    ("rule_changed_after_measurement", "it was decided with another rule before"),
    ("superseded", "a later check replaces it"),
    ("uncertainty_unknown", "nothing says how good the value is"),
    ("uncharacterized_input", "an input of the uncertainty is not known well enough"),
    ("voided", "it was declared void"),
];

/// Puts the marks of a finished row and its verdict into it. They follow from its other members, so that the two never
/// disagree.
pub fn mark(row: &mut CValue) {
    let is = |k: &str| at(row, &[k]) == Some(&CValue::Bool(true));
    let says = |k: &str, v: &str| matches!(at(row, &[k]), Some(CValue::Str(s)) if s == v);
    let on = |mark: &str| match mark {
        "one_setup_by_agent" => says(STATED_BY, "agent"),
        "one_setup_by_script" => says(STATED_BY, "script"),
        "part_unknown" => says("part", NOT_KNOWN),
        "superseded" | "voided" => says("status", mark),
        "uncertainty_unknown" => says("uncertainty_class", "UEC-0"),
        _ => is(mark),
    };
    let marks = MARKS.iter().filter(|(m, _)| on(m)).map(|(m, _)| text(m)).collect();
    if let CValue::Obj(o) = row {
        o.insert("marks".to_owned(), CValue::Arr(marks));
        let of = |k: &str| if let Some(CValue::Str(s)) = o.get(k) { Some(s.as_str()) } else { None };
        let verdict = evidence::verdict(of("decision").unwrap_or_default(), of(evidence::HOLDS_IF));
        o.insert(evidence::VERDICT.to_owned(), text(&verdict));
    }
}

fn flag(record: &CValue, path: &[&str]) -> CValue {
    CValue::Bool(at(record, path) == Some(&CValue::Bool(true)))
}

/// The members that the record of a check and that of an imported result both have.
fn common(record: &CValue, digest: Digest) -> [(&'static str, CValue); 9] {
    [
        ("basis", copy(record, &["evaluation_basis"])),
        ("decision", copy(record, &["decision", "outcome"])),
        ("declared_input", flag(record, &["uncertainty", "declared_input"])),
        ("digest", text(digest.as_str())),
        ("reason", copy(record, &["decision", "reason"])),
        ("rule", copy(record, &["decision", "rule"])),
        ("uncertainty_class", copy(record, &["uncertainty", "class"])),
        ("uncertainty_reason", copy(record, &["uncertainty", "uec0_reason"])),
        ("uncharacterized_input", flag(record, &["uncertainty", "uncharacterized_input"])),
    ]
}

/// The row of a check: `record` as [`committed`] gives it, and the characteristic as it was when the
/// check ran. The host adds where the result belongs, and then its marks ([`mark`]).
pub fn checked_row(record: &CValue, digest: Digest, char: &Characteristic, bonus: Option<f64>) -> CValue {
    let value = value_of(record);
    let expanded = |k: &str| bits(at(record, &["uncertainty", "expanded", k]));
    let unit = value.map_or("si:m", |v| v.1);
    let claimed = flag(record, &["uncertainty", "claimed"]);
    let u = number(expanded("U"), unit);
    // Stated by somebody, or worked out here from a model.
    let calculated = u != CValue::Null && claimed != CValue::Bool(true);
    let kind = match (&u, calculated) {
        (CValue::Null, _) => CValue::Null,
        (_, true) => text("calculated"),
        _ => text("declared"),
    };
    let own = [
        ("claimed", claimed),
        ("coverage_factor", number(expanded("k"), "si:1")),
        ("imported", CValue::Bool(false)),
        ("provisional", CValue::Bool(at(record, &["interpretation"]) != Some(&text("signed_off")))),
        ("reported", CValue::Null),
        ("uncertainty_calculated", if calculated { u.clone() } else { CValue::Null }),
        ("uncertainty", u),
        ("uncertainty_kind", kind),
        ("value", number(value.map(|v| v.0), unit)),
    ];
    let row = common(record, digest).into_iter().chain(own).chain(decided::none()).chain(asked(char, bonus, value));
    CValue::Obj(row.map(|(k, v)| (k.to_owned(), v)).collect())
}

/// The row of a result that was read from the file of another program. Its numbers stay the text
/// that the file gives, under `reported`, and never stand where a measured value stands.
pub fn imported_row(result: &CValue, digest: Digest) -> CValue {
    let source = |k: &str| copy(result, &["as_reported", k]);
    let reported = obj([
        ("lower_limit", source("lower_limit")),
        ("status", source("status")),
        ("uncertainty", source("uncertainty")),
        ("unit", source("unit")),
        ("upper_limit", source("upper_limit")),
        ("value", source("value")),
    ]);
    let nothing = [
        "bonus",
        "coverage_factor",
        "deviation",
        "kind",
        "lower",
        "nominal",
        "uncertainty",
        "uncertainty_calculated",
        "uncertainty_kind",
        "unit",
        "upper",
        "value",
    ];
    let own = [
        ("claimed", CValue::Bool(true)),
        ("imported", CValue::Bool(true)),
        ("label", copy(result, &["measurand"])),
        ("limits_note", text("see_reported")),
        ("provisional", CValue::Bool(true)),
        ("reported", reported),
    ];
    let nothing = nothing.map(|k| (k, CValue::Null));
    let row = common(result, digest).into_iter().chain(own).chain(decided::none()).chain(nothing);
    CValue::Obj(row.map(|(k, v)| (k.to_owned(), v)).collect())
}

// ------------------------------------------------------------------ definition

fn types(names: &[&str], description: &str) -> CValue {
    let t = match names {
        [one] => text(one),
        _ => CValue::Arr(names.iter().map(|t| text(t)).collect()),
    };
    obj([("description", text(description)), ("type", t)])
}

fn closed(properties: Vec<(&str, CValue)>, required: &[&str], nullable: bool) -> CValue {
    let t = if nullable { CValue::Arr(vec![text("object"), text("null")]) } else { text("object") };
    obj([
        ("additionalProperties", CValue::Bool(false)),
        ("properties", CValue::Obj(properties.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())),
        ("required", CValue::Arr(required.iter().map(|k| text(k)).collect())),
        ("type", t),
    ])
}

/// Every member is required: what is not known is null, or the text that says so.
fn whole(properties: Vec<(&'static str, CValue)>, nullable: bool) -> CValue {
    let names: Vec<&str> = properties.iter().map(|(k, _)| *k).collect();
    closed(properties, &names, nullable)
}

fn count(d: &str) -> CValue {
    obj([
        ("description", text(d)),
        ("type", text("integer")),
        ("x-quantity", text("dimensionless")),
        ("x-unit", text("1")),
    ])
}

fn row_schema() -> CValue {
    let maybe = |d: &str| types(&["string", "null"], d);
    let yes = |d: &str| types(&["boolean"], d);
    let said = |k: &str| MARKS.iter().find(|m| m.0 == k).map_or("", |m| m.1);
    let marks = obj([
        ("description", text("What a reader has to know before the number is used. Whoever shows the row and does not know one of these still shows the number, and beside it: has a note this version does not know.")),
        (
            "items",
            obj([("enum", CValue::Arr(MARKS.iter().map(|m| text(m.0)).collect())), ("type", text("string"))]),
        ),
        ("type", text("array")),
    ]);
    // Every member of a decision is a text, but for the sentences on what it rests on.
    let member = |k: &str, null: bool, d: &str| match k {
        evidence::JUDGED_ON => {
            obj([("description", text(d)), ("items", obj([("type", text("string"))])), ("type", text("array"))])
        }
        _ => types(if null { &["string", "null"] } else { &["string"] }, d),
    };
    let [judged_on, stated_by] = [evidence::JUDGED_ON, STATED_BY]
        .map(|k| evidence::schemas().into_iter().find(|(name, _)| *name == k).map_or(CValue::Null, |(_, v)| v));
    whole(
        vec![
            ("basis", types(&["string"], "What the value was evaluated from.")),
            ("bonus", maybe("What a material condition added to the tolerance, in mm; upper has it.")),
            ("changes", changes::schema()),
            ("char", types(&["string"], "The ID of the characteristic within its plan.")),
            (
                "characteristic",
                types(&["string"], "The characteristic as <plan>/<ID>, or as the imported file names it."),
            ),
            ("claimed", yes(said("claimed"))),
            ("command", maybe("The check that gave the result.")),
            ("coverage_factor", maybe("The coverage factor of the uncertainty, a decimal text.")),
            ("decided_before", yes(said("decided_before"))),
            (
                "decision",
                types(&["string"], "The outcome of the decision in force: CONFORMS, NONCONFORMS, INDETERMINATE or NOT_DECIDABLE; NOT_EVALUATED when nobody has recorded one, and STALE when it is out of date."),
            ),
            ("decisions", obj([
                ("description", text("Every recorded decision on this characteristic in this run, the one in force first and then the latest; no more than 20.")),
                ("items", whole(decided::SHOWN.map(|(k, null, d)| (k, member(k, null, d))).to_vec(), false)),
                ("type", text("array")),
            ])),
            ("decisions_total", count("How many decisions were recorded on this characteristic in this run.")),
            ("declared_input", yes(said("declared_input"))),
            ("deviation", maybe("The value less the nominal one, a decimal text.")),
            ("digest", types(&["string"], "The digest of the record.")),
            (evidence::HOLDS_IF, maybe("What has to be true for a CONFORMS or a NONCONFORMS, to be read after \"if\". Whoever shows the decision shows this beside it.")),
            ("id", types(&["string"], "The ID of the result.")),
            ("imported", yes(said("imported"))),
            (evidence::JUDGED_ON, judged_on),
            ("kernel_unreleased", yes(said("kernel_unreleased"))),
            ("kind", maybe("The kind of the characteristic.")),
            ("label", maybe("The name of the characteristic.")),
            ("limits_note", maybe("Why there are no limits as numbers.")),
            ("lower", maybe("The lower limit when the check ran, a decimal text.")),
            ("marks", marks),
            ("nominal", maybe("The nominal value when the check ran, a decimal text.")),
            (STATED_BY, stated_by),
            ("outdated", yes(said("outdated"))),
            ("part", types(&["string"], "The part that was measured, or: not known.")),
            ("plan", maybe("The plan of the characteristic.")),
            ("provisional", yes(said("provisional"))),
            ("reason", maybe("Why there is no decision, as a code.")),
            (
                "reported",
                whole(
                    vec![
                        ("lower_limit", maybe("The lower limit in the file.")),
                        ("status", maybe("The status in the file.")),
                        ("uncertainty", maybe("The uncertainty in the file.")),
                        ("unit", maybe("The unit in the file.")),
                        ("upper_limit", maybe("The upper limit in the file.")),
                        ("value", maybe("The value in the file.")),
                    ],
                    true,
                ),
            ),
            ("rule", maybe("The decision rule.")),
            ("rule_changed_after_measurement", yes(said("rule_changed_after_measurement"))),
            ("run", maybe("The run.")),
            (ACCEPTED_BY, rules::accepted_by_schema(true)),
            ("stage", types(&["string"], "The stage that the measured elements are in. Each stage is a piece with results of its own.")),
            ("stage_label", maybe("The name of the stage, such as Piece 1.")),
            ("status", types(&["string"], "active, voided or superseded.")),
            ("uncertainty", maybe("The expanded uncertainty of the value, a decimal text. Null when none is known.")),
            ("uncertainty_calculated", maybe("The same where it was calculated here, a decimal text.")),
            ("uncertainty_class", types(&["string"], "The evidence class.")),
            ("uncertainty_kind", maybe("declared or calculated.")),
            ("uncertainty_reason", maybe("Why there is no uncertainty.")),
            ("uncharacterized_input", yes(said("uncharacterized_input"))),
            ("unit", maybe("The unit of every number of the row: mm, deg or 1.")),
            ("upper", maybe("The upper limit when the check ran, with the bonus, a decimal text.")),
            ("value", maybe("The value, a decimal text rounded to 12 decimals.")),
            (evidence::VERDICT, types(&["string"], evidence::VERDICT_SAYS)),
        ],
        false,
    )
}

/// The registry definition of `gdt.list_results@1` (R0, D0, CLI and MCP).
pub fn list_command_def() -> Result<CommandDef, DefError> {
    let limit = obj([
        ("default", CValue::Num(DEFAULT_LIMIT as f64)),
        ("description", text("Most rows to give.")),
        ("maximum", CValue::Num(MAX_LIMIT as f64)),
        ("minimum", CValue::Num(1.0)),
        ("type", text("integer")),
    ]);
    let bounded = |d: &str| {
        obj([
            ("description", text(d)),
            ("maxLength", CValue::Num(128.0)),
            ("minLength", CValue::Num(1.0)),
            ("type", text("string")),
        ])
    };
    let params = vec![
        ("id", bounded("Only the result with this ID.")),
        ("limit", limit),
        ("page_token", bounded("The next_page_token of the page before.")),
        ("run", bounded("Only the results of this run.")),
    ];
    let rows = obj([("items", row_schema()), ("type", text("array"))]);
    let result = vec![
        ("complete", types(&["boolean"], "Whether results has every result that was asked for: no other page, and none left out.")),
        ("left_out", count("How many results of the project are not in this list, because an earlier version of the program stored them in another form.")),
        ("next_page_token", types(&["string", "null"], "The token of the next page, if there is one.")),
        ("notice", notice_schema()),
        ("results", rows),
        ("results_total", count("How many results were asked for, on all pages.")),
    ];
    let no = || CValue::Bool(false);
    let none = || CValue::Arr(Vec::new());
    let name = LIST_RESULTS_COMMAND.split('@').next().unwrap_or(LIST_RESULTS_COMMAND);
    CommandDef::from_value(obj([
        ("id", text(name)),
        ("major", CValue::Num(1.0)),
        ("title", text("List results")),
        (
            "description",
            text("The results of the project in the order they were made, imported ones last and marked as claimed. The limits and the nominal value are those of the time of the check."),
        ),
        ("params_schema", closed(params, &[], false)),
        ("result_schema", whole(result, false)),
        ("side_effect", text("R0")),
        ("mcp_projection", text("exposed")),
        ("determinism", text("D0")),
        ("idempotency", text("natural")),
        ("fs_effect", text("none")),
        ("undo", text("not_undoable")),
        ("preconditions", none()),
        ("effects", none()),
        ("algorithms", none()),
        ("exposure", CValue::Arr(vec![text("cli"), text("mcp")])),
        ("lifecycle", obj([("since", text(LIFECYCLE_SINCE)), ("state", text("active"))])),
        ("human_only", no()),
        ("network", text("none")),
        ("web", text("available")),
        ("cli_bare", no()),
    ]))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_plain_decimal_texts() {
        for (metres, mm) in [
            ("0.0254", "25.4"),
            ("0.000012", "0.012"),
            ("-0.00005", "-0.05"),
            ("10", "10000"),
            ("0", "0"),
            ("1e-9", "0.000001"),
            ("0.1", "100"),
        ] {
            assert_eq!(authored(&Decimal::parse(metres).unwrap(), "si:m"), text(mm), "{metres}");
        }
        // The nearest number to 0.1 mm in metres, and a value that is 0 but for its last bits.
        assert_eq!(number(Some(0.1 * 1e-3), "si:m"), text("0.1"));
        assert_eq!(number(Some(-1e-20), "si:m"), text("0"));
        assert_eq!(number(Some(std::f64::consts::FRAC_PI_6), "si:rad"), text("30"));
        assert_eq!(number(None, "si:m"), CValue::Null);
    }

    /// Every mark has a member of the row behind it.
    #[test]
    fn each_mark_can_be_set() {
        let yes = || CValue::Bool(true);
        for (name, _) in MARKS {
            let member = match name {
                "one_setup_by_agent" => (STATED_BY, text("agent")),
                "one_setup_by_script" => (STATED_BY, text("script")),
                "part_unknown" => ("part", text(NOT_KNOWN)),
                "superseded" | "voided" => ("status", text(name)),
                "uncertainty_unknown" => ("uncertainty_class", text("UEC-0")),
                _ => (name, yes()),
            };
            let CValue::Obj(schema) = row_schema() else { return };
            let Some(CValue::Obj(properties)) = schema.get("properties") else { return };
            assert!(properties.contains_key(member.0), "{name}");
            let mut row = obj([member]);
            mark(&mut row);
            assert_eq!(copy(&row, &["marks"]), CValue::Arr(vec![text(name)]));
        }
    }
}
