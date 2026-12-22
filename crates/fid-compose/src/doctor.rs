//! The bus handlers of `doctor.run_check@1` and `doctor.show_report@1` (`PLAT.DOCTOR.CMD`): reads of
//! the machine and of a report document, with a project or without. The work is
//! [`fid_doctor::cmd`]'s, which the `fid doctor` command line calls too.

use fid_bus::error::{BusError, Detail, InternalReason};
use fid_bus::handler::HandlerSet;
use fid_canon::CValue;
use fid_doctor::cmd::{self, Install, Options};
use fid_doctor::report::{DoctorReport, ReportError};
use std::collections::BTreeMap;

use crate::reads::{self, bad_params, failed};

/// Registers the two commands over this computer.
pub(crate) fn register(set: &mut HandlerSet) -> Result<(), BusError> {
    register_with(set, |options| {
        let install = Install::of_this_program(env!("CARGO_PKG_VERSION"))?;
        cmd::run_check(install.real_env(), &install, options, cmd::identity)
    })
}

/// Registers the two commands with `check` as the check of the computer.
pub fn register_with(
    set: &mut HandlerSet,
    check: impl Fn(Options) -> Result<DoctorReport, ReportError> + Send + Sync + 'static,
) -> Result<(), BusError> {
    let source = fid_registry_build::SOURCES.iter().find(|s| s.krate == "fid-doctor");
    let missing = || BusError::Internal(InternalReason::InvariantViolated, Detail::new("no doctor definitions"));
    let defs = (source.ok_or_else(missing)?.defs)().map_err(|e| failed(&e))?;
    let run_check = move |params: &CValue, _: &_| {
        let asked = matches!(params, CValue::Obj(m) if m.get("check_install") == Some(&CValue::Bool(true)));
        let options = Options { check_install: asked, include_identifying: false };
        check(options).map(|r| r.to_cvalue()).map_err(|e| failed(&e))
    };
    reads::register(
        set,
        defs,
        vec![
            ("doctor.run_check@1", Box::new(run_check)),
            ("doctor.show_report@1", Box::new(|params, _| show_report(params))),
        ],
    )
}

fn show_report(params: &CValue) -> Result<CValue, BusError> {
    let document = match params {
        CValue::Obj(m) => m.get("report"),
        _ => None,
    };
    let bytes = fid_canon::to_canonical_bytes(document.unwrap_or(&CValue::Null)).map_err(|e| bad_params(&e))?;
    let report = cmd::show_report(&bytes).map_err(|e| bad_params(&e))?;
    let text = report.to_text().map_err(|e| failed(&e))?;
    Ok(CValue::Obj(BTreeMap::from([
        ("report".to_string(), report.to_cvalue()),
        ("text".to_string(), CValue::Str(text)),
    ])))
}
