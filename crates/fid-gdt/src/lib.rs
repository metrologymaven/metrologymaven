//! GD&T characteristics and the DMT workflow of Metrology Maven (spec domain `GDT`). This crate
//! grows one leaf at a time; today it holds:
//!
//! - [`dmt_flow::roster`] (`GDT.RES.ROWFLOW.ROSTER`): the `dmt-reviewers/v1` roster file,
//!   its loader, its digest and the reviewer role lookup;
//! - [`dmt_flow::state`] (`GDT.RES.ROWFLOW.STATE`): row revisions, the review state machine
//!   (two distinct human roster reviewers, edition-held attestations, reset on any content
//!   change, content digest bound to the reviewed content) and its journal records;
//! - [`dmt_flow::status`] (`GDT.RES.STATUS`): the interpretation status register
//!   `gdt-rule-status/v1` rebuilt from the workflow journal with conflict-of-interest rules,
//!   its verification against `gdt-published/v1`, `status_of`, the trusted-roster loader and
//!   `gdt.export_rule_status@1`;
//! - [`chars::dprof`] (`GDT.CHAR.DPROF`): defaults profiles as immutable, content-addressed,
//!   versioned objects, with the publish and re-point commands, their journal events and
//!   exact replay;
//! - [`chars::spec`] (`GDT.CHAR.SPEC`): the governing spec of a characteristic (dialect,
//!   standard designators with editions, defaults profile), `gdt.set_governing_spec@1`,
//!   creation-time inheritance from plan and tenant defaults, and the evaluation gate;
//! - [`chars::record`] (`GDT.CHAR.RECORD`): the ResultRecord builder every evaluation ends
//!   in, the binding of the UNC decision (GDT never decides conformance), one record per
//!   characteristic per run, and `gdt.get_result@1`;
//! - [`chars::interp`] (`GDT.CHAR.INTERP`): the interpretation block of every record (the
//!   rules used with recomputed digests, their statuses from a verified status register, the
//!   `provisional` / `signed_off` label, the register pin and its replay) and
//!   [`requires_provisional_label`] and [`requires_provisional_label_bytes`];
//! - [`chars::qpid`] (`GDT.CHAR.IDENT`): the stable identity of a characteristic (imported
//!   QPId kept, else one UUIDv7, both through the project ID service and checked for
//!   collisions), the edit check that rejects identity changes, and the native-QPId /
//!   `fx:qpid` mapping of QIF elements;
//! - [`resolve`] (`GDT.RES.RESOLVE`): the commands `gdt.resolve_chain@1` and
//!   `gdt.get_dmt_row@1` over the pure resolver of `fid-gps`, behind the governing-spec gate;
//! - [`drf::datum`] (`GDT.DRF.DATUM`): datum declarations (label, datum feature, nominal faces,
//!   feature type, datum targets) and the command `gdt.define_datum@1`;
//! - [`drf::build`] (`GDT.DRF.BUILD`): DRF construction from declared planar datums at RMB,
//!   simulated from measured points by certified tangential planes, with the commands
//!   `gdt.build_drf@1` and `gdt.get_drf@1`, the provisional label of D-045 and exact replay;
//! - [`dim::radial`] (`GDT.DIM.RADIAL`): the diameter and radius checks `check.eval_diameter@1`
//!   and `check.eval_radius@1` over `fid-gps`'s pure evaluation, their ResultRecord, journal
//!   event and exact replay;
//! - [`form`] (`GDT.FORM`): the form checks on measured points, today flatness
//!   (`GDT.FORM.FLAT`, `check.eval_flatness@1`), their ResultRecord, journal event and exact
//!   replay;
//! - [`loc`] (`GDT.LOC`): parallelism, perpendicularity, angularity and the position of one feature
//!   in the datum reference frame that the characteristic names;
//! - [`requirement`]: what a tolerance frame asks for, and what in it no check evaluates;
//! - [`rules`]: the draft rules the program ships and their adoption (D-071);
//! - [`chars::record::decided`]: `check.record_decision@1`, the same decision kept in the project.
//! - [`decide`]: `check.decide_result@1`, a result against the limits of its characteristic under a
//!   stated uncertainty (D-071);
//! - [`dmt_inventory`] (`GDT.RES.ROWASME.INV`): the `dmt-inventory/v1` key inventory
//!   loader and deterministic [`dmt_inventory::coverage`] check over a [`fid_gps::dmt::DmtTable`];
//! - [`dmt_lint`] (`GDT.RES.LINT`): the DMT copyright and ORS-link lint (rules L1 to L5), the
//!   `fid.ors-index/1` case index it checks links against and its `fid.dmt-lint-report/1`
//!   report.
//!
//! Nothing here panics on any input: every outcome is a returned `Result`.

pub mod chars;
pub mod conform;
pub mod decide;
pub use chars::interp::{requires_provisional_label, requires_provisional_label_bytes};
pub mod dim;
pub mod dmt_flow;
pub mod dmt_inventory;
pub mod dmt_lint;
pub mod drf;
pub mod evidence;
pub mod form;
pub mod loc;
pub mod requirement;
pub mod resolve;
pub mod rules;

use fid_canon::CValue;
use fid_registry::{CommandDef, DefError};

/// A characteristic of a call on the bus: its ID, with or without its plan before it.
const CHAR_PATTERN: &str =
    "^([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/)?[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$";

/// Every command of this crate that is in the product, as a host offers them.
///
/// The host resolves a few things that the commands themselves take from their caller, so two
/// definitions gain a member here. `gdt.define_datum@1` takes the `plan` that the datum belongs to
/// and the nominal `direction` of its feature, and can go without `faces` where there is no CAD
/// model. A characteristic can be given as `<plan>/<ID>`, which the host reads. None takes `dry_run`,
/// which a call on the bus has for every command. Each check gives `measured`, its value as a decimal number under the key `mm`, `deg` or
/// `number`, beside the exact one ([`with_measured`]), and what it does not prove ([`evidence`]).
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    let mut defs = rules::command_defs()?;
    defs.extend(chars::spec::plan::command_defs()?);
    defs.extend(chars::cmds::command_defs()?);
    defs.extend(chars::dprof::command::command_defs()?);
    defs.extend(resolve::command_defs()?);
    defs.extend([
        chars::list::command_def()?,
        chars::record::command_def()?,
        chars::record::list::list_command_def()?,
        dmt_flow::status::command_def()?,
        drf::datum::command::command_def()?,
        drf::build::build_command_def()?,
        drf::build::get_command_def()?,
        dim::angle::command::angle_command_def()?,
        dim::linear::command::distance_command_def()?,
        dim::linear::command::caliper_command_def()?,
        dim::ptdev::command::deviation_command_def()?,
        dim::radial::command::diameter_command_def()?,
        dim::radial::command::radius_command_def()?,
        dim::scalar::command::scalar_command_def()?,
        dim::scalar::command::minmax_command_def()?,
        form::flatness_command_def()?,
        form::roundness_command_def()?,
        form::cylindricity_command_def()?,
        form::straightness_command_def()?,
    ]);
    defs.extend(decide::command_defs()?);
    defs.extend(loc::command_defs()?);
    let text = |s: &str| CValue::Str(s.to_owned());
    for def in &mut defs {
        // A dry run is a property of a call on the bus, not a parameter of a command.
        if let CValue::Obj(schema) = &mut def.params_schema {
            if let Some(CValue::Obj(properties)) = schema.get_mut("properties") {
                properties.remove("dry_run");
                if let Some(CValue::Obj(char)) = properties.get_mut("char") {
                    char.insert("pattern".to_owned(), text(CHAR_PATTERN));
                    char.insert("description".to_owned(), text("The characteristic: its ID, or <plan>/<ID>."));
                }
            }
        }
        if def.id == "gdt.define_datum" {
            let plan = [("description", text("The plan; it can be left out when the project has one."))];
            let plan = plan.into_iter().chain([("maxLength", CValue::Num(128.0)), ("type", text("string"))]);
            let plan = CValue::Obj(plan.map(|(k, v)| (k.to_owned(), v)).collect());
            add_member(&mut def.params_schema, "plan", plan, false);
            let number = [("type", "number"), ("x-quantity", "dimensionless"), ("x-unit", "1")];
            let number = CValue::Obj(number.map(|(k, v)| (k.to_owned(), text(v))).into());
            let direction = [
                ("description", text("The nominal direction in the coordinates of the project: the outward normal of a plane, or the axis of a cylinder. It need not have length 1, and directions within 10 degrees of square to each other count as square.")),
                ("items", number),
                ("maxItems", CValue::Num(3.0)),
                ("minItems", CValue::Num(3.0)),
                ("type", text("array")),
            ];
            let direction = CValue::Obj(direction.map(|(k, v)| (k.to_owned(), v)).into());
            add_member(&mut def.params_schema, "direction", direction, true);
            if let CValue::Obj(schema) = &mut def.params_schema {
                if let Some(CValue::Arr(names)) = schema.get_mut("required") {
                    names.retain(|n| *n != text("faces"));
                }
            }
        }
        if def.id == "gdt.get_result" {
            for (name, schema) in evidence::schemas() {
                if [evidence::JUDGED_ON, evidence::STATED_BY].contains(&name) {
                    add_member(&mut def.result_schema, name, schema, true);
                }
            }
        }
        if def.id.starts_with("check.eval_") {
            let measured = decide::measured_schema(&["object"], &["deg", "mm", "number"]);
            add_member(&mut def.result_schema, "measured", measured, true);
            for (name, schema) in evidence::schemas() {
                add_member(&mut def.result_schema, name, schema, true);
            }
            for (name, schema) in conform::params(&def.id) {
                add_member(&mut def.params_schema, name, schema, false);
            }
            for (name, schema) in repeated_schemas() {
                add_member(&mut def.result_schema, name, schema, true);
            }
            let member = |d: &str| {
                CValue::Obj([("description", text(d)), ("type", text("string"))].map(|(k, v)| (k.to_owned(), v)).into())
            };
            add_member(&mut def.result_schema, "part", member("The part that was measured, or: not known."), true);
            add_member(&mut def.result_schema, "result", member("The ID of the result; a dry run has none."), false);
            for (k, v) in piece_schemas() {
                add_member(&mut def.result_schema, k, v, true);
            }
        }
        if def.id.starts_with("check.") {
            add_member(&mut def.result_schema, "changes", chars::changes::schema(), true);
            add_member(&mut def.result_schema, rules::ACCEPTED_BY, rules::accepted_by_schema(true), true);
            add_member(&mut def.result_schema, "notice", chars::list::notice_schema(), true);
        }
        own_unit(&mut def.params_schema);
    }
    // Through the checks of a definition again.
    defs.into_iter().map(|d| CommandDef::from_value(d.to_value())).collect()
}

/// The stage of a result and its name. Each stage is a piece with results of its own.
pub(crate) fn piece_schemas() -> [(&'static str, CValue); 2] {
    let text = |s: &str| CValue::Str(s.to_owned());
    let member = |d: &str, t: CValue| {
        CValue::Obj([("description", text(d)), ("type", t)].map(|(k, v)| (k.to_owned(), v)).into())
    };
    [
        ("stage", member("The stage that the measured elements are in, which is one piece.", text("string"))),
        (
            "stage_label",
            member("The name of that stage, such as Piece 1.", CValue::Arr(vec![text("string"), text("null")])),
        ),
    ]
}

/// What a check says when its characteristic already has a result for this piece in the run (D-105).
fn repeated_schemas() -> [(&'static str, CValue); 2] {
    let text = |s: &str| CValue::Str(s.to_owned());
    let obj = |items: Vec<(&str, CValue)>| CValue::Obj(items.into_iter().map(|(k, v)| (k.to_owned(), v)).collect());
    let nullable = |t: &str| CValue::Arr(vec![text(t), text("null")]);
    let string = || obj(vec![("type", text("string"))]);
    let existing = obj(vec![
        ("additionalProperties", CValue::Bool(false)),
        ("description", text("Who had this result calculated and when, if nothing that it depends on has changed since. The check then calculated it again, with the same outcome, and stored no second one.")),
        ("properties", obj(vec![
            ("by", string()),
            ("entry", string()),
            ("when", obj(vec![("type", nullable("string"))])),
        ])),
        ("required", CValue::Arr(vec![text("by"), text("entry"), text("when")])),
        ("type", nullable("object")),
    ]);
    let supersedes = obj(vec![
        ("description", text("The journal entry of the earlier result for the same piece that this one replaces, because something that it depends on has changed.")),
        ("type", nullable("string")),
    ]);
    [("existing", existing), ("supersedes", supersedes)]
}

/// Takes `x-unit` from the numbers under `mm` and `deg`: it names the unit of a plain number as a handler gets
/// it, and one that was entered with its own unit comes in metres or radians. The key and the description say
/// the unit of a plain one.
fn own_unit(schema: &mut CValue) {
    fn without(schema: &mut CValue) {
        if let CValue::Obj(o) = schema {
            o.remove("x-unit");
            o.values_mut().for_each(without);
        }
    }
    match schema {
        CValue::Obj(o) => {
            for (k, v) in o.iter_mut() {
                if ["mm", "deg"].contains(&k.as_str()) {
                    without(v);
                } else {
                    own_unit(v);
                }
            }
        }
        CValue::Arr(a) => a.iter_mut().for_each(own_unit),
        _ => {}
    }
}

/// Adds a property to the schema of an object.
fn add_member(schema: &mut CValue, name: &str, property: CValue, required: bool) {
    let CValue::Obj(schema) = schema else { return };
    if let Some(CValue::Obj(properties)) = schema.get_mut("properties") {
        properties.insert(name.to_owned(), property);
    }
    if let (true, Some(CValue::Arr(names))) = (required, schema.get_mut("required")) {
        names.push(CValue::Str(name.to_owned()));
    }
}

/// The value in SI units and its unit (`si:m`, `si:rad` or `si:1`) of the result of a check.
pub fn value_of(result: &CValue) -> Option<(f64, &'static str)> {
    let CValue::Obj(o) = result else { return None };
    let bits = |k: &str| match o.get(k) {
        Some(CValue::F64Bits(v)) => Some(*v),
        Some(CValue::Str(s)) => Some(f64::from_bits(u64::from_str_radix(s.strip_prefix("0x")?, 16).ok()?)),
        _ => None,
    };
    if let Some(v) = bits("value_rad") {
        return Some((v, "si:rad"));
    }
    let unit = match o.get("unit") {
        Some(CValue::Str(u)) if u == "si:rad" => "si:rad",
        Some(CValue::Str(u)) if u == "si:1" => "si:1",
        _ => "si:m",
    };
    bits("value_si").or_else(|| bits("value")).map(|v| (v, unit))
}

/// `result` with the member `measured`: the value under the name of its unit ([`decide::readable`]).
pub fn with_measured(mut result: CValue) -> CValue {
    let value = value_of(&result).map(|(si, unit)| decide::readable(si, unit));
    if let (CValue::Obj(o), Some(value)) = (&mut result, value) {
        o.insert("measured".to_owned(), value);
    }
    result
}
