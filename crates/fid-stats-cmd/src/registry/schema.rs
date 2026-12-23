//! Closed schemas shared by the statistical commands. Every measurement is a
//! coefficient in its row's unit, just as in the control-limit declaration.

use fid_canon::CValue;
use fid_registry::DefError;
use std::collections::BTreeMap;

pub(super) fn text(s: &str) -> CValue {
    CValue::Str(s.to_owned())
}

pub(super) fn strings(items: &[&str]) -> CValue {
    CValue::Arr(items.iter().map(|s| text(s)).collect())
}

pub(super) fn obj<const N: usize>(items: [(&str, CValue); N]) -> CValue {
    CValue::Obj(items.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

pub(super) fn closed<'a>(fields: impl IntoIterator<Item = (&'a str, CValue)>, optional: &[&str]) -> CValue {
    let props: BTreeMap<_, _> = fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect();
    let required = props.keys().filter(|k| !optional.contains(&k.as_str())).map(|k| text(k)).collect();
    obj([
        ("type", text("object")),
        ("additionalProperties", CValue::Bool(false)),
        ("required", CValue::Arr(required)),
        ("properties", CValue::Obj(props)),
    ])
}

pub(super) fn record<const N: usize>(fields: [(&str, CValue); N]) -> CValue {
    closed(fields, &[])
}

pub(super) fn kind(name: &str) -> CValue {
    obj([("type", text(name))])
}

pub(super) fn choice(names: &[&str]) -> CValue {
    obj([("type", text("string")), ("enum", strings(names))])
}

pub(super) fn pattern(p: &str) -> CValue {
    obj([("type", text("string")), ("pattern", text(p))])
}

pub(super) fn id() -> CValue {
    obj([("type", text("string")), ("minLength", CValue::Num(1.0)), ("maxLength", CValue::Num(256.0))])
}

/// A snapshot may contain IDs longer than those accepted in explicit definition lists.
/// The snapshot reader checks its byte budget separately from JSON character counts.
pub(super) fn source_id() -> CValue {
    obj([("type", text("string")), ("minLength", CValue::Num(1.0))])
}

pub(super) fn untrusted(max: u32) -> CValue {
    obj([
        ("type", text("string")),
        ("x-untrusted", CValue::Bool(true)),
        ("minLength", CValue::Num(1.0)),
        ("maxLength", CValue::Num(f64::from(max))),
    ])
}

pub(super) fn digest() -> CValue {
    pattern("^sha256:[0-9a-f]{64}$")
}

fn value_bits() -> CValue {
    pattern("^0x[0-9a-f]{16}$")
}

pub(super) fn count() -> CValue {
    obj([("type", text("integer")), ("minimum", CValue::Num(0.0))])
}

pub(super) fn array(items: CValue) -> CValue {
    obj([("type", text("array")), ("items", items)])
}

pub(super) fn either(a: CValue, b: CValue) -> CValue {
    obj([("anyOf", CValue::Arr(vec![a, b]))])
}

pub(super) fn nullable(schema: CValue) -> CValue {
    either(schema, kind("null"))
}

pub(super) fn selection() -> CValue {
    obj([
        ("type", text("array")),
        ("minItems", CValue::Num(1.0)),
        ("maxItems", CValue::Num(65536.0)),
        ("uniqueItems", CValue::Bool(true)),
        ("items", id()),
    ])
}

pub(super) fn definition() -> CValue {
    let all_or_list = || either(choice(&["all"]), selection());
    let project = closed([("runs", all_or_list()), ("stages", selection())], &["stages"]);
    let exclusions = obj([
        ("type", text("array")),
        ("maxItems", CValue::Num(65536.0)),
        ("items", record([("record", id()), ("reason", untrusted(500)), ("by", id())])),
    ]);
    closed(
        [
            ("id", obj([("type", text("string")), ("maxLength", CValue::Num(256.0))])),
            ("schema", obj([("type", text("integer")), ("const", CValue::Num(1.0))])),
            ("name", untrusted(200)),
            ("source", either(project, record([("query", id())]))),
            ("chars", all_or_list()),
            ("order", order()),
            ("rows_are", choice(&["pieces", "repeats"])),
            ("user_exclusions", exclusions),
        ],
        &["id", "schema", "chars", "rows_are", "user_exclusions"],
    )
}

pub(super) fn order() -> CValue {
    choice(&["stage", "run-time", "part-sequence"])
}

/// One definition, or its parts one by one. Which of them go together is said by the command, in words.
pub(super) fn save_params() -> CValue {
    let fields = [
        ("def", definition()),
        ("name", untrusted(200)),
        ("id", id()),
        ("runs", selection()),
        ("stages", selection()),
        ("query", id()),
        ("chars", selection()),
        ("order", order()),
        ("rows_are", choice(&["pieces", "repeats"])),
    ];
    closed(fields.clone(), &fields.map(|(name, _)| name))
}

/// What was saved, and every choice that the caller did not state.
pub(super) fn saved() -> CValue {
    let taken = record([
        ("option", choice(&["chars", "order", "rows_are", "runs"])),
        ("value", nullable(kind("string"))),
        ("reason", kind("string")),
    ]);
    record([("id", id()), ("def_digest", digest()), ("defaults", array(taken))])
}

pub(super) fn definition_ref() -> CValue {
    record([("id", id()), ("def_digest", digest())])
}

pub(super) fn dataset_list() -> CValue {
    let row = record([
        ("id", id()),
        ("name", untrusted(200)),
        ("source_kind", choice(&["project", "catalog"])),
        ("def_digest", digest()),
    ]);
    record([("datasets", array(row))])
}

/// `by` and `note` say who left a record out and why. Only a record with the reason `USER` has them.
fn excluded() -> CValue {
    let fields = [("record", source_id()), ("reason", kind("string")), ("by", id()), ("note", untrusted(500))];
    array(closed(fields, &["by", "note"]))
}

/// Values that their source passes although they lie beyond its own limits. They stay in the calculation.
fn contradicted() -> CValue {
    array(record([("record", source_id()), ("piece", label())]))
}

/// Text that came with the data: a characteristic, a piece or a unit as the source wrote it.
pub(super) fn label() -> CValue {
    obj([("type", text("string")), ("x-untrusted", CValue::Bool(true))])
}

pub(super) fn dataset() -> CValue {
    let entry = record([
        ("piece", label()),
        ("record", source_id()),
        (
            "key",
            obj([
                ("type", text("array")),
                ("items", kind("string")),
                ("minItems", CValue::Num(2.0)),
                ("maxItems", CValue::Num(2.0)),
            ]),
        ),
        ("value_bits", value_bits()),
        ("unit", label()),
        ("outcome", kind("string")),
    ]);
    let column = record([
        ("char", label()),
        ("kind", kind("string")),
        ("unit", label()),
        ("entries", array(entry)),
        ("excluded", excluded()),
        ("contradicted", contradicted()),
        ("units_given", count()),
        ("rows_left_out", nullable(count())),
        ("files_left_out", nullable(count())),
    ]);
    with_lost(record([
        ("def_digest", digest()),
        ("digest", digest()),
        ("sources", array(record([("project", source_id()), ("journal_head", digest())]))),
        ("catalog_snapshot", nullable(kind("string"))),
        ("order", order()),
        ("chars", array(column)),
    ]))
}

/// A result that names the records without a stage, when a selection of stages left any out.
pub(super) fn with_lost(mut result: CValue) -> CValue {
    if let CValue::Obj(schema) = &mut result {
        if let Some(CValue::Obj(fields)) = schema.get_mut("properties") {
            fields.insert("without_stage".to_owned(), array(source_id()));
        }
    }
    result
}

/// A frozen result has exactly the computation's inputs plus an optional digest guard.
pub(super) fn freeze_params(params: &CValue) -> Result<CValue, DefError> {
    let mut params = params.clone();
    let err = || DefError::BadType { field: "params_schema.properties".into(), expected: "an object" };
    let CValue::Obj(schema) = &mut params else { return Err(err()) };
    let Some(CValue::Obj(props)) = schema.get_mut("properties") else { return Err(err()) };
    props.insert("expect".to_owned(), digest());
    Ok(params)
}

fn coefficient() -> CValue {
    obj([("$ref", text("#/$defs/coefficient"))])
}

fn measured<const N: usize>(fields: [(&str, CValue); N]) -> CValue {
    let mut result = record(fields);
    let number = obj([("type", text("number")), ("x-quantity", text("dimensionless"))]);
    if let CValue::Obj(schema) = &mut result {
        schema.insert("$defs".to_owned(), obj([("coefficient", number)]));
    }
    result
}

pub(super) fn comparison() -> CValue {
    let row = record([
        ("char", label()),
        ("unit", label()),
        ("record_a", nullable(source_id())),
        ("record_b", nullable(source_id())),
        ("status", choice(&["OK", "MISSING_IN_A", "MISSING_IN_B", "MULTIPLE_RESULTS", "UNIT_MISMATCH"])),
        ("value", nullable(coefficient())),
        ("value_bits", nullable(value_bits())),
    ]);
    measured([
        ("a", label()),
        ("b", label()),
        ("dataset_digest", digest()),
        ("algorithm", kind("string")),
        ("kernel_version", kind("string")),
        ("rows", array(row)),
    ])
}

pub(super) fn step() -> CValue {
    let row = record([
        ("char", label()),
        ("record", source_id()),
        ("value", coefficient()),
        ("value_bits", value_bits()),
        ("unit", label()),
        ("outcome", kind("string")),
    ]);
    measured([
        ("piece", label()),
        ("dataset_digest", digest()),
        ("position", count()),
        ("count", count()),
        ("at_bound", kind("boolean")),
        ("status", choice(&["AT_BOUND", "OK"])),
        ("rows", array(row)),
    ])
}

pub(super) fn step_params() -> CValue {
    let movement = pattern("^(first|FIRST|prev|PREV|next|NEXT|last|LAST|(piece|PIECE):.+)$");
    closed([("dataset", id()), ("current", source_id()), ("move", movement)], &["current"])
}

fn analysis_row<const N: usize>(fields: [(&str, CValue); N]) -> CValue {
    let provenance = [
        ("char", label()),
        ("unit", label()),
        ("n", count()),
        ("units_given", count()),
        ("used", array(source_id())),
        ("excluded", excluded()),
        ("dataset_digest", digest()),
        ("kernel_version", kind("string")),
        ("algorithm", kind("string")),
    ];
    closed(provenance.into_iter().chain(fields), &[])
}

pub(super) fn summaries() -> CValue {
    let value = |name| (name, either(coefficient(), choice(&["INSUFFICIENT_DATA", "OUT_OF_RANGE"])));
    with_lost(measured([(
        "summaries",
        array(analysis_row([
            value("mean"),
            value("min"),
            value("max"),
            value("range"),
            value("std_dev"),
            ("rows_left_out", nullable(count())),
            ("files_left_out", nullable(count())),
        ])),
    )]))
}

pub(super) fn subgroup() -> CValue {
    pattern("^(individuals|(fixed|piece):[1-9][0-9]*)$")
}

/// A saved capability tile pins all three parameters. On the command
/// surface they are optional, with the same estimator choices and limits.
pub(super) fn capability_fields() -> [(&'static str, CValue); 3] {
    let min_n = obj([
        ("type", text("integer")),
        ("minimum", CValue::Num(2.0)),
        ("maximum", CValue::Num(f64::from(u32::MAX))),
        ("default", CValue::Num(fid_stats::DEFAULT_MIN_N as f64)),
    ]);
    let estimator = choice(&["rbar_d2@1", "sbar_c4@1", "mrbar_d2@1", "pooled_sd@1"]);
    [("subgroup", subgroup()), ("estimator", estimator), ("min_n", min_n)]
}

pub(super) fn capability_params() -> CValue {
    closed([("dataset", id())].into_iter().chain(capability_fields()), &["subgroup", "estimator", "min_n"])
}

pub(super) fn indices() -> CValue {
    let index = || {
        either(
            coefficient(),
            choice(&[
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
                "NOT_REQUESTED",
                "NOT_APPLICABLE",
                "INSUFFICIENT_DATA",
                "UNDEFINED_ZERO_SPREAD",
            ]),
        )
    };
    let constants = record([("id", kind("string")), ("version", kind("string")), ("status", kind("string"))]);
    let stability = record([
        ("status", choice(&["NOT_CHECKED", "NO_SIGNAL", "SIGNALS"])),
        (
            "reason",
            nullable(choice(&[
                "TOO_FEW_SUBGROUPS",
                "CATALOG",
                "ZERO_SPREAD",
                "OUT_OF_RANGE",
                "UNITS_DIFFER",
                "VALUES_UNREADABLE",
                "LIMITS_NOT_COMPARABLE",
                "TIMES_MISSING",
                "TIMES_NOT_COMPARABLE",
                "NOMINALS_DIFFER",
            ])),
        ),
        ("chart", nullable(kind("string"))),
        ("rule_set", kind("string")),
        ("points", count()),
        ("points_beyond_limits", count()),
    ]);
    let source = record([
        ("values", choice(&[crate::dataset::AS_STATED])),
        ("order", nullable(choice(&crate::dataset::ORDER_NOTES))),
        ("without_status", count()),
        ("without_place", nullable(count())),
        ("rows_left_out", nullable(count())),
        ("files_left_out", nullable(count())),
        ("contradicted", contradicted()),
    ]);
    let row = analysis_row([
        ("lsl", nullable(coefficient())),
        ("usl", nullable(coefficient())),
        ("pp", index()),
        ("ppk", index()),
        ("cp", index()),
        ("cpk", index()),
        ("overall_estimator", kind("string")),
        ("within_estimator", nullable(kind("string"))),
        ("constants", nullable(constants)),
        ("within_used", array(source_id())),
        ("within_excluded", excluded()),
        ("within_n", count()),
        ("min_n", count()),
        ("limits_stated", nullable(count())),
        ("side", nullable(kind("string"))),
        ("stability", stability),
        ("uncertainty", choice(&["NOT_EVALUATED"])),
        ("pieces", count()),
        ("source", nullable(source)),
        (
            "status",
            choice(&[
                "OK",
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
            ]),
        ),
    ]);
    with_lost(measured([("indices", array(row))]))
}
