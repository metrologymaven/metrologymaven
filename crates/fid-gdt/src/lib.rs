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
//! - [`rules`]: the draft rules the program ships and their adoption by a person (D-071);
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
pub mod decide;
pub use chars::interp::{requires_provisional_label, requires_provisional_label_bytes};
pub mod dim;
pub mod dmt_flow;
pub mod dmt_inventory;
pub mod dmt_lint;
pub mod drf;
pub mod form;
pub mod resolve;
pub mod rules;

use fid_canon::CValue;
use fid_registry::{CommandDef, DefError};
use std::collections::BTreeMap;

/// Every command of this crate that is in the product, as a host offers them.
///
/// The host resolves a few things that the commands themselves take from their caller, so two
/// definitions gain a member here: `gdt.define_datum@1` takes the `plan` that the datum belongs to,
/// and each check gives `measured`, its value as a decimal number in `mm`, `deg` or `1` beside the
/// exact one ([`with_measured`]).
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    let mut defs = rules::command_defs()?;
    defs.extend(chars::spec::plan::command_defs()?);
    defs.extend(chars::cmds::command_defs()?);
    defs.extend(resolve::command_defs()?);
    defs.extend([
        chars::record::command_def()?,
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
        decide::command_def()?,
    ]);
    let text = |s: &str| CValue::Str(s.to_owned());
    for def in &mut defs {
        if def.id == "gdt.define_datum" {
            let plan = [("description", text("The plan; it can be left out when the project has one."))];
            let plan = plan.into_iter().chain([("maxLength", CValue::Num(128.0)), ("type", text("string"))]);
            let plan = CValue::Obj(plan.map(|(k, v)| (k.to_owned(), v)).collect());
            add_member(&mut def.params_schema, "plan", plan, false);
        }
        if def.id.starts_with("check.eval_") {
            let member = |kind: &str| CValue::Obj([("type".to_owned(), text(kind))].into());
            let mut measured = CValue::Obj(
                [
                    ("additionalProperties".to_owned(), CValue::Bool(false)),
                    ("properties".to_owned(), CValue::Obj(BTreeMap::new())),
                    ("required".to_owned(), CValue::Arr(Vec::new())),
                    ("type".to_owned(), text("object")),
                ]
                .into(),
            );
            add_member(&mut measured, "unit", member("string"), true);
            add_member(&mut measured, "value", member("number"), true);
            add_member(&mut def.result_schema, "measured", measured, true);
        }
    }
    // Through the checks of a definition again.
    defs.into_iter().map(|d| CommandDef::from_value(d.to_value())).collect()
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

/// `result` with the member `measured`: the value in millimetres, degrees or as a plain number.
pub fn with_measured(mut result: CValue) -> CValue {
    let Some((si, unit)) = value_of(&result) else { return result };
    let (value, unit) = match unit {
        "si:m" => (si * 1e3, "mm"),
        "si:rad" => (si * (180.0 / std::f64::consts::PI), "deg"),
        _ => (si, "1"),
    };
    if let CValue::Obj(o) = &mut result {
        let measured =
            [("unit".to_owned(), CValue::Str(unit.to_owned())), ("value".to_owned(), CValue::Num(value + 0.0))];
        o.insert("measured".to_owned(), CValue::Obj(measured.into()));
    }
    result
}
