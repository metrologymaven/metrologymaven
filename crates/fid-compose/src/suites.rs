//! `rdl.run_suite@1` on the bus (`UNC.ORS.RUN`): the cases of the reference suites are evaluated by
//! registry commands, on a bus of their own that has no project.
//!
//! **The input of a case** is `ors-call/v1`: `{command, params, read, schema}`. `read` says where the
//! answer is in the result of the command: `{"outcome": [path]}`, or `{"values": {name: {path, unit}}}`
//! with `unit` one of `m`, `mm`, `µm`, `rad`, `deg` and `1`.
//!
//! **Which commands.** Only those of class R0 and R1 that run without a project. A case can then change
//! nothing and see nothing of the open project. A command of another class gives the case the error
//! `not_a_read`, and a read that needs a project `needs_a_project`, so its suite fails and is not passed
//! over. The alignment commands need one, and their cases (`ors-align-input/v1`) give
//! `input_not_supported` here.

use fid_bus::error::BusError;
use fid_bus::handler::{Event, EventType, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams};
use fid_bus::port::{LocalPort, SessionHost};
use fid_bus::principal::SessionId;

use fid_bus_api::{ApiReply, BusCall, BusPort as _, PortKind};
use fid_canon::CValue;
use fid_ors::run::{self, Answer, RunCtx, RunError, RunJournal, RunParams, RunRecord, SuiteHost, RUN_SUITE};
use fid_types::{CommandId, Digest, SideEffect};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use crate::sources::FreeParts;
use crate::uncertainty::{artifact, failed, invalid, not_now, unknown, Inputs};
use crate::{Composition, SystemUpgradeClock};

/// Evaluates cases by commands of a composition, on a bus without a project.
pub struct BusSuites {
    composition: Composition,
    free: BTreeSet<String>,
    port: Mutex<LocalPort>,
    kernel: Option<Digest>,
}

impl std::fmt::Debug for BusSuites {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BusSuites").finish_non_exhaustive()
    }
}

impl BusSuites {
    /// Over the commands of `composition`, as a script of the user of this process.
    pub fn new(composition: Composition) -> Result<BusSuites, BusError> {
        let session = SessionHost::new(crate::process_os_user()?, None, Box::new(SystemUpgradeClock));
        let session = Arc::new(session.map_err(|e| failed(e.to_string()))?);
        let label = SessionId::new("fid/reference-suites").map_err(|_| failed("session label"))?;
        let port =
            session.open(PortKind::Cli, label, composition.no_project_bus()?).map_err(|e| failed(e.to_string()))?;
        Ok(BusSuites { free: composition.wired_free()?, composition, port: Mutex::new(port), kernel: None })
    }

    /// The same, for a kernel whose release manifest has the digest `kernel`.
    pub fn of_kernel(self, kernel: Option<Digest>) -> BusSuites {
        BusSuites { kernel, ..self }
    }

    fn call(&self, command: &str, params: &CValue) -> Result<CValue, String> {
        let id = CommandId::parse(command).map_err(|_| "command_unknown")?;
        let def = self.composition.def(command).ok_or("command_unknown")?;
        if !matches!(def.side_effect, SideEffect::R0 | SideEffect::R1) {
            return Err("not_a_read".into());
        }
        if !self.free.contains(command) {
            return Err("needs_a_project".into());
        }
        let call = BusCall { command: id, params: params.clone(), dry_run: false };
        match self.port.lock().map_err(|_| "bus_unusable")?.call(&call) {
            ApiReply::Computed { result } => result.ok_or_else(|| "no_result".into()),
            ApiReply::Failed(e) => Err(format!("{}/{}", e.code(), e.reason())),
            _ => Err("not_computed".into()),
        }
    }
}

fn at<'a>(v: &'a CValue, path: &CValue) -> Option<&'a CValue> {
    let CValue::Arr(path) = path else { return None };
    path.iter().try_fold(v, |v, step| match (v, step) {
        (CValue::Obj(o), CValue::Str(k)) => o.get(k),
        (CValue::Arr(a), CValue::Num(i)) if i.fract() == 0.0 && *i >= 0.0 => a.get(*i as usize),
        _ => None,
    })
}

/// A number as commands write it: JSON, a decimal, or the bits after `0x`.
fn number(v: &CValue) -> Option<f64> {
    match v {
        CValue::Num(x) => Some(*x),
        CValue::Str(s) => match s.strip_prefix("0x") {
            Some(_) => fid_ors::coverage::number(v),
            None => s.parse().ok(),
        },
        _ => None,
    }
}

impl SuiteHost for BusSuites {
    fn evaluate(&self, input: &CValue) -> Result<Answer, String> {
        let CValue::Obj(o) = input else { return Err("input_invalid".into()) };
        if o.get("schema") != Some(&CValue::Str("ors-call/v1".into())) {
            return Err("input_not_supported".into());
        }
        let (Some(CValue::Str(command)), Some(params), Some(CValue::Obj(read)), 4) =
            (o.get("command"), o.get("params"), o.get("read"), o.len())
        else {
            return Err("input_invalid".into());
        };
        let result = self.call(command, params)?;
        match (read.get("outcome"), read.get("values"), read.len()) {
            (Some(path), None, 1) => match at(&result, path) {
                Some(CValue::Str(s)) => Ok(Answer::Outcome(s.clone())),
                _ => Err("output_missing".into()),
            },
            (None, Some(CValue::Obj(values)), 1) => {
                let one = |(name, from): (&String, &CValue)| {
                    let CValue::Obj(from) = from else { return Err("input_invalid") };
                    let (Some(path), Some(CValue::Str(unit))) = (from.get("path"), from.get("unit")) else {
                        return Err("input_invalid");
                    };
                    let x = at(&result, path).and_then(number).ok_or("output_missing")?;
                    let (x, _) = run::si(x, unit).ok_or("input_invalid")?;
                    Ok((name.clone(), x))
                };
                Ok(Answer::Values(values.iter().map(one).collect::<Result<BTreeMap<_, _>, _>>()?))
            }
            _ => Err("input_invalid".into()),
        }
    }

    fn kernel_manifest_digest(&self) -> Option<Digest> {
        self.kernel
    }
}

/// Reads a suite directory into `store`: `suite.json`, `cases/*.json` and `inputs/*`. For CI and tests,
/// which name directories of this repository; nothing takes a path from a caller of the bus here.
pub fn load_dir(store: &mut fid_ors::SuiteStore, dir: &std::path::Path) -> Result<String, String> {
    let error = |e: &dyn std::fmt::Display| format!("{}: {e}", dir.display());
    let read = |path: &std::path::Path| {
        let meta = std::fs::metadata(path).map_err(|e| error(&e))?;
        if meta.len() > run::MAX_INPUT_BYTES as u64 {
            return Err(error(&"a file is too large"));
        }
        std::fs::read(path).map_err(|e| error(&e))
    };
    let files = |name: &str| {
        let mut paths = Vec::new();
        for entry in std::fs::read_dir(dir.join(name)).map_err(|e| error(&e))? {
            paths.push(entry.map_err(|e| error(&e))?.path());
        }
        paths.sort();
        paths.iter().map(|p| read(p)).collect::<Result<Vec<_>, String>>()
    };
    let cases = files("cases")?;
    let cases: Vec<&[u8]> = cases.iter().map(Vec::as_slice).collect();
    let suite = fid_ors::Suite::from_json(&read(&dir.join("suite.json"))?, &cases).map_err(|e| error(&e))?;
    let handle = suite.handle();
    store.install(suite).map_err(|e| error(&e))?;
    for input in files("inputs")? {
        store.add_input(input);
    }
    Ok(handle)
}

/// The host of one call: its cancellation, and the kernel of the program.
struct Host<'a> {
    inner: &'a dyn SuiteHost,
    kernel: Option<Digest>,
    ctx: &'a HandlerCtx,
}

impl SuiteHost for Host<'_> {
    fn evaluate(&self, input: &CValue) -> Result<Answer, String> {
        self.inner.evaluate(input)
    }

    fn kernel_manifest_digest(&self) -> Option<Digest> {
        self.kernel
    }

    fn stopped(&self) -> Option<RunError> {
        if self.ctx.cancel().is_cancelled() {
            return Some(RunError::Cancelled);
        }
        self.inner.stopped()
    }
}

fn run_error(e: &RunError) -> BusError {
    match e {
        RunError::SuiteNotFound(_) => unknown(e),
        RunError::NoSuites => not_now(e),
        RunError::SuiteNotInOrder { .. } | RunError::ShardsDiffer(_) | RunError::BadRecord(_) => artifact(e),
        RunError::BadShard => invalid(e),
        RunError::Cancelled | RunError::BudgetExceeded | RunError::Journal(_) | RunError::Internal(_) => failed(e),
    }
}

#[derive(Default)]
struct Pending(Vec<CValue>);

impl RunJournal for Pending {
    fn commit(&mut self, record: &RunRecord) -> Result<(), String> {
        self.0.push(record.to_value());
        Ok(())
    }
}

struct RunSuite(Arc<crate::inspection::Inputs>);

impl RunSuite {
    fn inputs(&self) -> &Inputs {
        &self.0.uncertainty
    }
}

impl Handler for RunSuite {
    fn run(&self, view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(view, params, ctx).map(|(events, _)| events)
    }

    fn run_with_result(
        &self,
        _: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        let params = RunParams::from_value(params.value()).map_err(invalid)?;
        let own;
        let inner: &dyn SuiteHost = match &self.inputs().suite_host {
            Some(host) => host.as_ref(),
            None => {
                own = BusSuites::new(Composition::workspace()?)?;
                &own
            }
        };
        let kernel = crate::refdata::manifest_digest(self.inputs())?;
        let host = Host { inner, kernel, ctx };
        let mut journal = Pending::default();
        let mut call = RunCtx { host: &host, store: &self.inputs().suites, journal: &mut journal };
        let record = run::run_suite(&mut call, params).map_err(|e| match e {
            RunError::Cancelled => HandlerError::Cancelled,
            e => run_error(&e).into(),
        })?;
        let events = journal.0.into_iter().map(|body| Ok(Event::new(EventType::new(RUN_SUITE)?, body)));
        Ok((events.collect::<Result<_, BusError>>()?, Some(record.0.to_value())))
    }
}

/// The runner of the suites the host holds, with a project or, as a dry run, without.
pub(crate) fn register(set: &mut HandlerSet, parts: &FreeParts) -> Result<(), BusError> {
    for d in run::declarations() {
        set.register(d.def, Box::new(RunSuite(Arc::clone(&parts.inspection))))?;
    }
    Ok(())
}
