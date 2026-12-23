//! Registry definitions of the four reading commands.

use super::model::ReadingFlag;
use super::{MAX_REMARK_BYTES, MAX_SERIES, MAX_VALUE_BYTES};
use crate::balloon::register::defs::{def_since, id, num, object, pattern, strs, text, Spec, CHAR_PATTERN};
use crate::doc::model::obj;
use crate::fmt::GaugeId;
use fid_canon::CValue;
use fid_gdt::chars::record::fields::MAX_RUN_ID_LEN;
use fid_registry::{CommandDef, DefError};

const LIFECYCLE_SINCE: &str = "2026-12-14";
const SERIES_SINCE: &str = "2026-12-15";

fn or_null(schema: CValue) -> CValue {
    obj([("anyOf", CValue::Arr(vec![schema, obj([("type", text("null"))])]))])
}

/// Free text as a parameter.
fn typed(most: usize, null: bool, description: &str) -> CValue {
    let mut v = obj([
        ("type", if null { strs(&["string", "null"]) } else { text("string") }),
        ("maxLength", num(most)),
        ("x-untrusted", CValue::Bool(true)),
        ("description", text(description)),
    ]);
    if let CValue::Obj(m) = &mut v {
        let (key, value) = if null { ("default", CValue::Null) } else { ("minLength", num(1)) };
        m.insert(key.to_string(), value);
    }
    v
}

/// Free text in a result.
fn marked(description: &str) -> CValue {
    let mut v = object(
        &["text", "untrusted"],
        obj([
            ("text", obj([("type", text("string")), ("x-untrusted", CValue::Bool(true))])),
            ("untrusted", obj([("const", CValue::Bool(true))])),
        ]),
    );
    if let CValue::Obj(m) = &mut v {
        m.insert("description".to_string(), text(description));
    }
    v
}

fn string(description: &str) -> CValue {
    obj([("type", text("string")), ("description", text(description))])
}

fn words(items: &[&str], description: &str) -> CValue {
    obj([("type", text("string")), ("enum", strs(items)), ("description", text(description))])
}

fn list(items: CValue, description: &str) -> CValue {
    obj([("type", text("array")), ("items", items), ("description", text(description))])
}

fn result_schema() -> CValue {
    let names = ["basis", "digest", "interpretation", "outcome", "reason", "rule", "uncertainty_class"];
    object(
        &names,
        obj([
            ("basis", words(&["DIRECT_READING"], "How the value was obtained.")),
            ("digest", or_null(string("SHA-256 of the result record; null until it is committed."))),
            ("interpretation", words(&["provisional", "signed_off"], "Status of the rules behind the result.")),
            ("outcome", string("The decision, from UNC: CONFORMS, NONCONFORMS, INDETERMINATE or NOT_DECIDABLE.")),
            ("reason", or_null(string("Why it was not decided."))),
            ("rule", or_null(string("The decision rule."))),
            ("uncertainty_class", string("UEC-0 unless the gauge links an accepted instrument model.")),
        ]),
    )
}

fn reading_schema() -> CValue {
    let flags: Vec<&str> = ReadingFlag::ALL.iter().map(|f| f.as_str()).collect();
    let void = object(
        &["at", "by", "reason"],
        obj([
            ("at", string("UTC time.")),
            ("by", string("Who did it: the kind, such as human, agent or script, and the name behind a colon.")),
            ("reason", marked("The reason.")),
        ]),
    );
    let names =
        ["characteristic", "entered_at", "flags", "gauge", "id", "note", "operator", "result", "run", "value", "void"];
    object(
        &names,
        obj([
            ("characteristic", pattern(CHAR_PATTERN, "The characteristic.")),
            ("entered_at", string("UTC time of the entry.")),
            ("flags", list(words(&flags, "A flag."), "What a reader must know.")),
            ("gauge", string("The gauge.")),
            ("id", id("Reading ID (UUIDv7).")),
            ("note", or_null(marked("The note."))),
            (
                "operator",
                string("Who entered it: the kind, such as human, agent or script, and the name behind a colon."),
            ),
            ("result", result_schema()),
            ("run", pattern(CHAR_PATTERN, "The run.")),
            ("stage", pattern(CHAR_PATTERN, "The stage of the run; only in a series.")),
            ("value", marked("The value with its unit, exactly as typed.")),
            ("void", or_null(void)),
        ]),
    )
}

fn gauge_param() -> CValue {
    obj([
        ("type", strs(&["string", "null"])),
        ("maxLength", num(GaugeId::MAX_BYTES)),
        ("default", CValue::Null),
        ("description", text("The gauge. Without one the command answers report.reading_without_gauge.")),
    ])
}

/// `report.enter_series_reading@1`.
fn series_def() -> Result<CommandDef, DefError> {
    let codes: Vec<&str> = ReadingFlag::ALL.iter().map(|f| f.warning()).collect();
    let index = obj([
        ("type", text("integer")),
        ("minimum", num(0)),
        ("description", text("Place of the reading in the series, from 0.")),
    ]);
    let warning = object(
        &["code", "detail", "index"],
        obj([("code", words(&codes, "Warning code.")), ("detail", string("What was found.")), ("index", index)]),
    );
    let longest = MAX_RUN_ID_LEN + 1 + MAX_VALUE_BYTES;
    let values = obj([
        ("type", text("array")),
        ("minItems", num(1)),
        ("items", typed(longest, false, "The stage and the value with its unit, for example S1=12.004 mm.")),
        ("description", text(&format!("One value for each stage, in the order to record; at most {MAX_SERIES}."))),
    ]);
    def_since(
        Spec {
            name: "report.enter_series_reading",
            title: "Enter a series of readings from a hand gauge",
            description: "Records the values that were read with one gauge for one characteristic on several \
                          parts, the stages of a run. Each is checked like a single reading, and either all of \
                          them are recorded or none.",
            params: object(
                &["char", "run", "values"],
                obj([
                    ("char", pattern(CHAR_PATTERN, "The characteristic.")),
                    ("gauge", gauge_param()),
                    ("run", pattern(CHAR_PATTERN, "The run.")),
                    ("values", values),
                ]),
            ),
            result: object(
                &["dry_run", "readings", "warnings"],
                obj([
                    ("dry_run", obj([("type", text("boolean"))])),
                    ("readings", list(reading_schema(), "The readings, in the order of the series.")),
                    ("warnings", list(warning, "One for each flag.")),
                ]),
            ),
            write: true,
        },
        SERIES_SINCE,
    )
}

/// `report.enter_reading@1`, `report.void_reading@1` (`W2`), `report.list_reading@1`
/// (`R0`) and `report.enter_series_reading@1` (`W2`).
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    let codes: Vec<&str> = ReadingFlag::ALL.iter().map(|f| f.warning()).collect();
    let warning = object(
        &["code", "detail"],
        obj([("code", words(&codes, "Warning code.")), ("detail", string("What was found."))]),
    );
    let dry_run = || ("dry_run", obj([("type", text("boolean"))]));
    let enter = def_since(
        Spec {
            name: "report.enter_reading",
            title: "Enter a reading from a hand gauge",
            description: "Records one value that was read from a gauge for a characteristic in a run, exactly \
                          as typed, as a result with the basis DIRECT_READING. A characteristic has one reading in \
                          a run; another one needs the first to be voided.",
            params: object(
                &["char", "run", "value"],
                obj([
                    ("char", pattern(CHAR_PATTERN, "The characteristic.")),
                    ("gauge", gauge_param()),
                    ("note", typed(MAX_REMARK_BYTES, true, "A note, at most 500 bytes.")),
                    ("run", pattern(CHAR_PATTERN, "The run.")),
                    ("value", typed(MAX_VALUE_BYTES, false, "The value with its unit, for example 12.009 mm.")),
                ]),
            ),
            result: object(
                &["dry_run", "reading", "warnings"],
                obj([dry_run(), ("reading", reading_schema()), ("warnings", list(warning, "One for each flag."))]),
            ),
            write: true,
        },
        LIFECYCLE_SINCE,
    )?;
    let void = def_since(
        Spec {
            name: "report.void_reading",
            title: "Void a reading",
            description: "Takes a reading back, with a reason. It stays in the list and in the journal, but is no \
                          longer the result of its characteristic, which can then be read again.",
            params: object(
                &["reading", "reason"],
                obj([
                    ("reading", id("Reading ID (UUIDv7).")),
                    ("reason", typed(MAX_REMARK_BYTES, false, "The reason, 1 to 500 bytes.")),
                ]),
            ),
            result: object(&["dry_run", "reading"], obj([dry_run(), ("reading", reading_schema())])),
            write: true,
        },
        LIFECYCLE_SINCE,
    )?;
    let asked = |description: &str| {
        obj([
            ("type", strs(&["string", "null"])),
            ("pattern", text(CHAR_PATTERN)),
            ("default", CValue::Null),
            ("description", text(description)),
        ])
    };
    let list = def_since(
        Spec {
            name: "report.list_reading",
            title: "List readings from hand gauges",
            description: "Lists the readings of a run, of a characteristic across runs, or of both, ordered by \
                          characteristic, run and entry. Voided readings are in the list, with their reasons.",
            params: object(
                &[],
                obj([
                    ("char", asked("Only this characteristic. It or the run must be given.")),
                    ("run", asked("Only this run. It or the characteristic must be given.")),
                ]),
            ),
            result: object(&["readings"], obj([("readings", list(reading_schema(), "The readings."))])),
            write: false,
        },
        LIFECYCLE_SINCE,
    )?;
    fid_registry::explain(vec![enter, void, list, series_def()?], include_bytes!("help.json"))
}
