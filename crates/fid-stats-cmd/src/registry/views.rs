//! Chart and dashboard declarations. Chart outputs share the wire contract
//! published by fid-chart-series, including its bit-exact point coordinates.

use super::command;
use super::schema::{
    array, capability_fields, choice, closed, definition_ref, digest, either, id, kind, label, nullable, obj, order,
    pattern, record, selection, source_id, strings, subgroup, text, untrusted, with_lost,
};
use crate::chart::{HISTOGRAM_ALGORITHM_ID, TREND_ALGORITHM_ID};
use crate::control::CHART_ALGORITHM;
use crate::dashboard::MAX_TILES;
use crate::dataset::{AS_STATED, ORDER_NOTES};
use fid_canon::{parse, CValue};
use fid_registry::{CommandDef, DefError, SideEffect};

const CONTROL: &[&str] = &["CONTROL_XBAR", "CONTROL_I", "CONTROL_R", "CONTROL_S", "CONTROL_MR"];
/// What a table cell without a number says.
const CELL_STATUS: &[&str] = &[
    "INSUFFICIENT_DATA",
    "NO_TOLERANCE",
    "LIMITS_DIFFER",
    "LIMITS_INVALID",
    "UNITS_DIFFER",
    "VALUES_UNREADABLE",
    "LIMITS_NOT_COMPARABLE",
    "TIMES_MISSING",
    "TIMES_NOT_COMPARABLE",
    "NOMINALS_DIFFER",
    "OUT_OF_RANGE",
    "NOT_APPLICABLE",
    "NOT_REQUESTED",
    "UNDEFINED_ZERO_SPREAD",
];
const TILES: &[&str] = &["SUMMARY_TABLE", "TREND", "HISTOGRAM", "CONTROL_CHART", "CAPABILITY_TABLE", "OUTCOME_COUNTS"];

/// Keep only the strict contract emitted by this producer. The bus regex
/// subset excludes lookahead, so express those two exclusions with JSON
/// Schema's `not` instead. All references remain local to the result schema.
fn chart_defs() -> Result<CValue, DefError> {
    let invalid = || DefError::BadType { field: "ChartSeries.$defs".into(), expected: "contract 1.0 definitions" };
    let raw = parse(fid_chart_series::SCHEMA_JSON.as_bytes()).map_err(|e| DefError::Json(e.code()))?;
    let CValue::Obj(mut root) = raw else { return Err(invalid()) };
    let Some(CValue::Obj(mut defs)) = root.remove("$defs") else { return Err(invalid()) };
    defs.retain(|name, _| !name.ends_with("_open"));
    for (name, syntax, excluded) in
        [("f64", "^0x[0-9a-f]{16}$", "^0x[7f]ff"), ("digest", "^sha256:[0-9a-f]{64}$", "^sha256:0{64}$")]
    {
        let Some(CValue::Obj(schema)) = defs.get_mut(name) else { return Err(invalid()) };
        schema.insert("pattern".into(), text(syntax));
        schema.insert("not".into(), pattern(excluded));
    }
    Ok(CValue::Obj(defs))
}

fn with_charts(mut result: CValue, defs: &CValue) -> CValue {
    if let CValue::Obj(schema) = &mut result {
        schema.insert("$defs".into(), defs.clone());
    }
    result
}

fn series(kinds: &[&str]) -> CValue {
    obj([
        ("type", text("object")),
        ("$ref", text("#/$defs/series_strict")),
        ("properties", obj([("kind", choice(kinds))])),
    ])
}

fn violations(in_dashboard: bool) -> CValue {
    let index = || {
        obj([("type", text("integer")), ("minimum", CValue::Num(0.0)), ("maximum", CValue::Num(f64::from(u32::MAX)))])
    };
    let reference = |name: &str| obj([("$ref", text(&format!("#/$defs/{name}")))]);
    let mut fields = vec![
        ("series", choice(CONTROL)),
        ("index", index()),
        ("from", index()),
        ("to", index()),
        ("set_id", reference("set_id")),
        ("set_version", reference("set_version")),
        ("rule_id", reference("rule_id")),
        ("review", reference("review")),
    ];
    if in_dashboard {
        fields.push(("characteristic", label()));
    }
    array(closed(fields, &[]))
}

fn bin_rule() -> CValue {
    // Parse decimal and scientific notation. The kernel enforces the bounds.
    let decimal = r"([0-9]+(\.[0-9]*)?|\.[0-9]+)([eE][+-]?[0-9]+)?";
    let syntax = format!("^(sturges@1|fixed_count@1:[0-9]+|fixed_width@1:[+]?{decimal}:[+-]?{decimal})$");
    obj([("type", text("string")), ("maxLength", CValue::Num(128.0)), ("pattern", text(&syntax))])
}

fn chart_params() -> CValue {
    let mut params = closed(
        [
            ("dataset", id()),
            ("char", source_id()),
            ("kind", choice(&["trend", "TREND", "histogram", "HISTOGRAM"])),
            ("order", order()),
            ("rule", bin_rule()),
        ],
        &["order", "rule"],
    );
    if let CValue::Obj(schema) = &mut params {
        let histogram = obj([("properties", obj([("kind", choice(&["histogram", "HISTOGRAM"]))]))]);
        schema.insert("dependentSchemas".into(), obj([("rule", histogram)]));
    }
    params
}

fn chart_type() -> CValue {
    choice(&["xbar-r", "xbar-s", "imr"])
}

fn rule_set() -> CValue {
    let rules = fid_stats::SHIPPED_RULE_SETS.iter().map(|(name, major, _)| text(&format!("{name}@{major}"))).collect();
    obj([("type", text("string")), ("enum", CValue::Arr(rules))])
}

fn control_params() -> CValue {
    let mut params = closed(
        [
            ("dataset", id()),
            ("char", source_id()),
            ("chart", chart_type()),
            ("subgroup", subgroup()),
            ("rule_set", rule_set()),
            ("ignore_frozen", obj([("type", text("boolean")), ("default", CValue::Bool(false))])),
        ],
        &["subgroup", "rule_set", "ignore_frozen"],
    );
    if let CValue::Obj(schema) = &mut params {
        let xbar = obj([("properties", obj([("chart", choice(&["xbar-r", "xbar-s"]))]))]);
        schema.insert("if".into(), xbar);
        schema.insert("then".into(), obj([("required", strings(&["subgroup"]))]));
    }
    params
}

fn tiles(items: CValue) -> CValue {
    obj([
        ("type", text("array")),
        ("items", items),
        ("minItems", CValue::Num(1.0)),
        ("maxItems", CValue::Num(MAX_TILES as f64)),
    ])
}

fn dashboard() -> CValue {
    let tile = |names: &[&str], params| {
        closed(
            [("title", untrusted(200)), ("kind", choice(names)), ("chars", selection()), ("params", params)],
            &["chars"],
        )
    };
    let control = record([("chart", chart_type()), ("subgroup", subgroup()), ("rules", rule_set())]);
    let variants = vec![
        tile(&["SUMMARY_TABLE", "OUTCOME_COUNTS"], record([])),
        tile(&["TREND"], record([("order", order())])),
        tile(&["HISTOGRAM"], record([("rule", bin_rule())])),
        tile(&["CONTROL_CHART"], control),
        tile(&["CAPABILITY_TABLE"], record(capability_fields())),
    ];
    closed(
        [
            ("id", obj([("type", text("string")), ("maxLength", CValue::Num(256.0))])),
            ("schema", obj([("type", text("integer")), ("const", CValue::Num(1.0))])),
            ("name", untrusted(200)),
            ("dataset", id()),
            ("tiles", tiles(obj([("oneOf", CValue::Arr(variants))]))),
        ],
        &["id", "schema"],
    )
}

fn dashboard_list() -> CValue {
    let row = record([
        ("id", id()),
        ("name", untrusted(200)),
        ("dataset", id()),
        (
            "tile_count",
            obj([("type", text("integer")), ("minimum", CValue::Num(1.0)), ("maximum", CValue::Num(MAX_TILES as f64))]),
        ),
    ]);
    record([("dashboards", array(row))])
}

fn value_text() -> CValue {
    let conversion = record([
        ("from", kind("string")),
        ("to", kind("string")),
        ("factor", kind("string")),
        ("pi_enclosure", obj([("type", strings(&["integer", "null"]))])),
    ]);
    record([
        ("canonical", kind("string")),
        ("display", kind("string")),
        ("unit", kind("string")),
        ("formatter", choice(&["fmt.length@1", "fmt.angle@1", "fmt.scalar@1"])),
        ("formatter_version", obj([("type", text("integer")), ("const", CValue::Num(1.0))])),
        ("digits_added", obj([("type", text("integer")), ("minimum", CValue::Num(0.0))])),
        ("side", choice(&["not_applicable"])),
        ("labels", array(kind("string"))),
        ("markers", array(kind("string"))),
        ("exact_conversion", conversion),
    ])
}

fn dashboard_view() -> CValue {
    let no_number = record([("status", choice(CELL_STATUS))]);
    let cells = obj([("type", text("object")), ("additionalProperties", either(value_text(), no_number))]);
    let basis = closed(
        [
            ("n", value_text()),
            ("n_within", value_text()),
            ("excluded", value_text()),
            ("stability", choice(&["NOT_CHECKED", "NO_SIGNAL", "SIGNALS"])),
            ("uncertainty", choice(&["NOT_EVALUATED"])),
            ("pieces", value_text()),
            ("values", choice(&[AS_STATED])),
            ("order", choice(&ORDER_NOTES)),
            ("estimator", kind("string")),
            ("constants", kind("string")),
            ("without_place", value_text()),
            ("units_given", value_text()),
            ("rows_left_out", value_text()),
            ("files_left_out", value_text()),
        ],
        &[
            "estimator",
            "constants",
            "values",
            "order",
            "without_place",
            "units_given",
            "rows_left_out",
            "files_left_out",
        ],
    );
    let row = closed([("characteristic", label()), ("cells", cells), ("basis", basis)], &["basis"]);
    let not_shown = array(record([("characteristic", label()), ("status", source_id())]));
    let notes = array(record([
        ("characteristic", label()),
        ("order", nullable(choice(&ORDER_NOTES))),
        ("without_place", nullable(value_text())),
        ("units_given", value_text()),
        ("rows_left_out", nullable(value_text())),
        ("files_left_out", nullable(value_text())),
    ]));
    let body = vec![
        record([("table", array(row))]),
        closed(
            [
                ("charts", array(obj([("$ref", text("#/$defs/series_strict"))]))),
                ("characteristics", array(label())),
                ("violations", violations(true)),
                ("not_shown", not_shown),
                ("order", choice(&ORDER_NOTES)),
                ("notes", notes),
            ],
            &["not_shown", "order", "notes"],
        ),
        record([("status", source_id())]),
    ];
    let tile = record([
        ("title", untrusted(200)),
        ("kind", choice(TILES)),
        ("body", obj([("oneOf", CValue::Arr(body))])),
        ("ref_line_text", array(value_text())),
    ]);
    with_lost(record([
        ("dashboard", id()),
        ("def_digest", digest()),
        ("dataset_digest", digest()),
        ("tiles", tiles(tile)),
    ]))
}

pub(super) fn definitions() -> Result<Vec<CommandDef>, DefError> {
    use SideEffect::{R0, R1, W2};
    let defs = chart_defs()?;
    let control = record([
        ("order", nullable(choice(&ORDER_NOTES))),
        ("without_place", super::schema::count()),
        ("units_given", super::schema::count()),
        ("rows_left_out", super::schema::count()),
        ("files_left_out", super::schema::count()),
        ("location", series(&["CONTROL_XBAR", "CONTROL_I"])),
        ("dispersion", series(&["CONTROL_R", "CONTROL_S", "CONTROL_MR"])),
        ("violations", violations(false)),
    ]);
    Ok(vec![
        command(
            "build_chart",
            "Build a trend or histogram",
            "Read a characteristic in data-set order or group its measurements into histogram bins.",
            R1,
            &[TREND_ALGORITHM_ID, HISTOGRAM_ALGORITHM_ID],
            chart_params(),
            with_charts(series(&["TREND", "HISTOGRAM"]), &defs),
        )?,
        command(
            "build_control_chart",
            "Build a control chart",
            "Plot location and dispersion with active control limits and mark run-rule violations.",
            R1,
            &[CHART_ALGORITHM],
            control_params(),
            with_charts(control, &defs),
        )?,
        command(
            "save_dashboard",
            "Save a dashboard",
            "Save a dashboard's data-set reference and tile parameters without computed values.",
            W2,
            &[],
            record([("dashboard", dashboard())]),
            definition_ref(),
        )?,
        command(
            "list_dashboard",
            "List dashboards",
            "List saved dashboards by name and identifier with their data sets and tile counts.",
            R0,
            &[],
            record([]),
            dashboard_list(),
        )?,
        command(
            "open_dashboard",
            "Open a dashboard",
            "Evaluate every tile against one data-set snapshot and show any errors in the affected tiles.",
            R1,
            &[],
            record([("dashboard", id())]),
            with_charts(dashboard_view(), &defs),
        )?,
    ])
}
