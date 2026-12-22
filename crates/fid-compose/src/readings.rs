//! Readings from hand gauges (`RPT.BALLOON.ENTRY`, `RPT.BALLOON.GAUGE`) on the open project.
//!
//! **Entering and voiding** are open to everybody (D-072) and still missing here, and the commands say so instead of
//! pretending. A reading becomes a result only by the drawing standard of its plan, and no command of this program
//! sets one yet ([`WAITS`]). Nothing is stored, so the list of readings of a project is empty.
//!
//! **The check of a gauge** reads the register of the project ([`crate::gauges`]) as it was on the date of the
//! measurement. An instrument model gives no uncertainty class until `UNC` accepts it, so every answer says
//! UEC-0.

use fid_bus::error::BusError;
use fid_bus::handler::{Event, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams};
use fid_canon::CValue;
use fid_gdt::dmt_flow::roster::Date;
use fid_report::balloon::entry::{self, ReadingStore, ENTER_READING, ENTER_SERIES_READING, LIST_READING, VOID_READING};
use fid_report::balloon::gauge::{
    self, GaugeError, GaugeRecordView, GaugeRegister, GaugeStatus, ModelLink, Resolution, CHECK_GAUGE,
};
use fid_report::fmt::GaugeId;
use fid_unc_inst::register::InstrumentRegister;

use crate::sources::ProjectParts;
use crate::uncertainty::{failed, invalid, not_now, unknown};

const WAITS: &str = "readings cannot be entered or voided yet: a reading needs the drawing standard of its plan, and \
                     this program has no command that sets one";

struct Gauges(InstrumentRegister);
impl GaugeRegister for Gauges {
    fn get(&self, id: &GaugeId, date: Date) -> Option<GaugeRecordView> {
        let state = self.0.at(id.as_str(), &date.to_string())?;
        let (value, unit) = state.resolution()?;
        Some(GaugeRecordView {
            status: if state.is_retired() { GaugeStatus::Retired } else { GaugeStatus::Active },
            resolution: Resolution::new(value, unit)?,
            calibrated_on: state.calibrated_on().and_then(Date::parse),
            calibration_due: state.calibration_due().and_then(Date::parse),
            model: state.profile().map(|model_ref| ModelLink { model_ref, accepted: None }),
            entered_by: state.by().0.to_owned(),
            state: *state.digest(),
        })
    }
}

struct Adapter(String);

impl Handler for Adapter {
    fn run(&self, view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(view, params, ctx).map(|(events, _)| events)
    }

    fn run_with_result(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        _: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        let result = match self.0.as_str() {
            LIST_READING => entry::command::execute_list(&ReadingStore::new(), params.value()).map_err(invalid)?,
            CHECK_GAUGE => {
                let units = fid_registry_build::workspace_catalogue().map_err(failed)?;
                let gauges = Gauges(crate::gauges::register_at(view)?);
                gauge::execute(params.value(), &gauges, &units).map_err(|e| match e {
                    GaugeError::Unknown(id) => unknown(format!(
                        "report.gauge_unknown: the register of this project does not know {} on that date",
                        id.as_str()
                    )),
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
