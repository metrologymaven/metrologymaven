//! The register of instruments and hand gauges (`fid_unc_inst::register`) on the open project.
//!
//! The entries are the events of the three write commands at the head of a call, in order. An agent writes on
//! its own branch like everywhere, and each state says who entered it. The check of a gauge
//! ([`crate::readings`]) reads the same entries.

use fid_bus::error::BusError;
use fid_bus::handler::{Event, EventType, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams};
use fid_canon::CValue;
use fid_types::Digest;
use fid_unc_inst::register::{
    self as book, InstrumentRegister, RegisterEnv, RegisterError, ADD_INSTRUMENT, RETIRE_INSTRUMENT, UPDATE_INSTRUMENT,
};
use fid_unc_inst::ModelSelector;

use crate::sources::ProjectParts;
use crate::uncertainty::{failed, invalid, not_now, unknown};

/// The events of this module, in the list of project operations.
pub(crate) const EVENTS: [&str; 3] = [ADD_INSTRUMENT, RETIRE_INSTRUMENT, UPDATE_INSTRUMENT];

fn refused(e: &RegisterError) -> BusError {
    match e {
        RegisterError::EntryNotFound(_) | RegisterError::ProfileNotFound(_) => unknown(e),
        RegisterError::EntryExists(_) | RegisterError::EffectiveTooEarly(_) | RegisterError::Retired(_) => not_now(e),
        RegisterError::StoreInvalid(_) => failed(e),
        RegisterError::BadParams(_)
        | RegisterError::InvalidResolution
        | RegisterError::InvalidRange
        | RegisterError::TextTooLong(_) => invalid(e),
    }
}

/// The register at the head of `view`.
pub(crate) fn register_at(view: &dyn StateView) -> Result<InstrumentRegister, BusError> {
    let mut register = InstrumentRegister::default();
    for (_, event) in view.project_events() {
        let kind = event.type_id().as_str();
        if EVENTS.contains(&kind) {
            register.restore(kind, event.body()).map_err(|e| refused(&e))?;
        }
    }
    Ok(register)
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
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        let units = fid_registry_build::workspace_catalogue().map_err(failed)?;
        let models = crate::uncertainty::instrument_models(view)?;
        let model = |name: &str| -> Option<Digest> {
            let selector = ModelSelector::parse(name).ok()?;
            models.lookup(&selector).ok().map(|stored| stored.digest)
        };
        let by = (ctx.principal().kind().as_str(), ctx.principal().id().as_str());
        let env = RegisterEnv { units: &units, models: &model, by };
        let mut register = register_at(view)?;
        let (result, event) = register.execute(&self.0, params.value(), &env).map_err(|e| refused(&e))?;
        let event = event.map(|body| Ok(Event::new(EventType::new(&self.0)?, body)));
        Ok((event.into_iter().collect::<Result<_, BusError>>()?, Some(result)))
    }
}

pub(crate) fn register(set: &mut HandlerSet, _: &ProjectParts) -> Result<(), BusError> {
    for def in book::command_defs().map_err(failed)? {
        let command = format!("{}@{}", def.id, def.major);
        set.register(def, Box::new(Adapter(command)))?;
    }
    Ok(())
}
