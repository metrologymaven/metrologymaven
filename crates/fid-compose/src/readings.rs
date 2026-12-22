//! Readings from hand gauges (`RPT.BALLOON.ENTRY`, `RPT.BALLOON.GAUGE`) on the open project.
//!
//! Two things are missing, and the commands say so instead of pretending:
//!
//! - **Entering and voiding** are for a person only, and wait for a decision of the project owner
//!   (D-072). The bus refuses anybody who is no person. A person gets [`WAITS`]. Nothing is stored, so the
//!   list of readings of a project is empty.
//! - **The gauge register** (`UNC.INST.LIB.REG`) does not exist yet. No gauge is known, so the check of one
//!   is refused with [`NO_REGISTER`].

use fid_bus::error::BusError;
use fid_bus::handler::{Event, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams};
use fid_canon::CValue;
use fid_gdt::dmt_flow::roster::Date;
use fid_report::balloon::entry::{self, ReadingStore, ENTER_READING, ENTER_SERIES_READING, LIST_READING, VOID_READING};
use fid_report::balloon::gauge::{self, GaugeError, GaugeRecordView, GaugeRegister, CHECK_GAUGE};
use fid_report::fmt::GaugeId;

use crate::sources::ProjectParts;
use crate::uncertainty::{failed, invalid, not_now};

const WAITS: &str = "readings cannot be entered or voided yet: who may do it, and how a person confirms it, waits for \
                     decision D-072 of the project owner";
const NO_REGISTER: &str = "report.gauge_unknown: this version has no register of gauges, so no gauge can be checked";

struct NoGauges;
impl GaugeRegister for NoGauges {
    fn get(&self, _: &GaugeId, _: Date) -> Option<GaugeRecordView> {
        None
    }
}

struct Adapter(String);

impl Handler for Adapter {
    fn run(&self, view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(view, params, ctx).map(|(events, _)| events)
    }

    fn run_with_result(
        &self,
        _: &dyn StateView,
        params: &ValidParams,
        _: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        let result = match self.0.as_str() {
            LIST_READING => entry::command::execute_list(&ReadingStore::new(), params.value()).map_err(invalid)?,
            CHECK_GAUGE => {
                let units = fid_registry_build::workspace_catalogue().map_err(failed)?;
                gauge::execute(params.value(), &NoGauges, &units).map_err(|e| match e {
                    GaugeError::Unknown(_) => not_now(NO_REGISTER),
                    e => invalid(e),
                })?
            }
            ENTER_READING | ENTER_SERIES_READING | VOID_READING => return Err(not_now(WAITS).into()),
            _ => return Err(failed("unknown reading command").into()),
        };
        Ok((Vec::new(), Some(result)))
    }
}

pub(crate) fn register(set: &mut HandlerSet, _: &ProjectParts) -> Result<(), BusError> {
    let mut defs = entry::command_defs().map_err(failed)?;
    defs.extend(gauge::command_defs().map_err(failed)?);
    for def in defs {
        let id = format!("{}@{}", def.id, def.major);
        set.register(def, Box::new(Adapter(id)))?;
    }
    Ok(())
}
