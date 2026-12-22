//! The register of instruments and hand gauges (`fid_unc_inst::register`) on the open project.
//!
//! The entries are the events of the three write commands at the head of a call, in order. An agent writes on
//! its own branch like everywhere, and each state says who entered it. The check of a gauge
//! ([`crate::readings`]) reads the same entries.

use fid_bus::error::BusError;
use fid_bus::handler::{Event, EventType, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams};
use fid_bus::policy::fs::Roots;
use fid_canon::CValue;
use fid_io_res::csv::map::{decode_utf8, DecimalMark, Delimiter, Dialect, LineEnding};
use fid_registry::CommandDef;
use fid_types::Digest;
use fid_unc_inst::register::{
    self as book, InstrumentRegister, Origin, RegisterEnv, RegisterError, Taken, ADD_INSTRUMENT, IMPORT_INSTRUMENT,
    RETIRE_INSTRUMENT, UPDATE_INSTRUMENT,
};
use fid_unc_inst::ModelSelector;

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read as _;
use std::sync::Arc;

use crate::interop::{file, root_set, who};
use crate::sources::ProjectParts;
use crate::uncertainty::{failed, invalid, not_now, unknown};

/// The events of this module, in the list of project operations.
pub(crate) const EVENTS: [&str; 3] = [ADD_INSTRUMENT, RETIRE_INSTRUMENT, UPDATE_INSTRUMENT];

fn refused(e: &RegisterError) -> BusError {
    match e {
        RegisterError::EntryNotFound(_) | RegisterError::ProfileNotFound(_) => unknown(e),
        RegisterError::EntryExists(_)
        | RegisterError::EffectiveTooEarly(_)
        | RegisterError::EffectiveTooLate(_)
        | RegisterError::Retired(_) => not_now(e),
        RegisterError::StoreInvalid(_) => failed(e),
        RegisterError::BadParams(_)
        | RegisterError::CorrectionWithoutDate(_)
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

/// Most bytes of a list of gauges.
const MAX_LIST: u64 = 4 << 20;
/// Most entries of a list.
const MAX_ENTRIES: usize = 10_000;

struct Adapter {
    command: String,
    def: CommandDef,
    roots: Arc<Roots>,
}

/// The entries of a CSV list, each with its line. The first line names the columns.
fn entries(bytes: &[u8]) -> Result<Vec<(usize, CValue)>, BusError> {
    let at = |line: usize, what: &str| invalid(format!("the list of gauges cannot be read: line {line}: {what}"));
    let text = decode_utf8(bytes).map_err(|_| at(1, "the text is not UTF-8"))?;
    let mut lines = text.lines().enumerate().map(|(n, line)| (n + 1, line)).filter(|(_, l)| !l.trim().is_empty());
    let (first, header) = lines.next().ok_or_else(|| at(1, "it is empty"))?;
    let delimiter = if header.contains(';') { Delimiter::Semicolon } else { Delimiter::Comma };
    let csv = Dialect::new(delimiter, DecimalMark::Point, true, LineEnding::Lf).map_err(failed)?;
    let record = |line: usize, text: &str| csv.decode_record(text).map_err(|_| at(line, "the quotes are not closed"));
    let columns = record(first, header)?;
    let known = |c: &str| c == "effective" || book::FIELDS.contains(&c);
    if let Some(other) = columns.iter().map(|c| c.trim()).find(|c| !known(c)) {
        let shown: String = other.chars().take(40).collect();
        return Err(at(
            first,
            &format!("no column is called {shown:?}; there are {}, effective", book::FIELDS.join(", ")),
        ));
    }
    let mut out = Vec::new();
    for (line, text) in lines {
        if out.len() >= MAX_ENTRIES {
            return Err(at(line, "a list has at most 10000 entries"));
        }
        let cells = record(line, text)?;
        if cells.len() != columns.len() {
            return Err(at(line, "it has another number of columns than the first line"));
        }
        let mut entry = BTreeMap::new();
        for (key, cell) in columns.iter().map(|c| c.trim()).zip(cells) {
            let cell = cell.trim();
            let filled = !cell.is_empty();
            if filled && entry.insert(key.to_owned(), CValue::Str(cell.to_owned())).is_some() {
                return Err(at(first, "two columns have the same name"));
            }
        }
        out.push((line, CValue::Obj(entry)));
    }
    Ok(out)
}

impl Adapter {
    /// All entries of the list, or none if one of them is refused.
    fn take_over(
        &self,
        register: &mut InstrumentRegister,
        params: &CValue,
        env: &RegisterEnv<'_>,
        ctx: &HandlerCtx,
    ) -> Result<(CValue, Vec<Event>), BusError> {
        let given = |key: &str| match params {
            CValue::Obj(o) => match o.get(key) {
                Some(CValue::Str(s)) => Ok(s.as_str()),
                _ => Err(invalid(key)),
            },
            _ => Err(invalid(key)),
        };
        let path = file(&self.roots, ctx, &self.def, "file", given("file")?)?;
        let opened = root_set(&self.roots)?.resolve_import(who(ctx), &path).map_err(invalid)?;
        let mut bytes = Vec::new();
        opened.file.take(MAX_LIST + 1).read_to_end(&mut bytes).map_err(failed)?;
        if bytes.len() as u64 > MAX_LIST {
            return Err(invalid("a list of gauges of more than 4 MiB is not read"));
        }
        let digest = Digest::from_bytes(fid_canon::digest_bytes(&bytes).0);
        let replace_corrections =
            matches!(params, CValue::Obj(o) if o.get("replace_corrections") == Some(&CValue::Bool(true)));
        let origin = Origin { name: given("origin")?, digest, taken_on: given("taken_on")?, replace_corrections };
        let (mut added, mut updated, mut kept, mut events) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let (mut differs, mut corrected) = (Vec::new(), Vec::new());
        let mut seen = BTreeSet::new();
        for (line, entry) in entries(&bytes)? {
            if ctx.cancel().is_cancelled() {
                return Err(failed("cancelled"));
            }
            let id = match &entry {
                CValue::Obj(o) => o.get("id").cloned().unwrap_or(CValue::Null),
                _ => CValue::Null,
            };
            if let CValue::Str(id) = &id {
                if !seen.insert(id.clone()) {
                    return Err(invalid(format!("line {line}: the list has this entry twice")));
                }
            }
            let taken = register.take_over(&entry, &origin, env).map_err(|e| invalid(format!("line {line}: {e}")))?;
            let (list, event) = match taken {
                Taken::Added(event) => (&mut added, Some((ADD_INSTRUMENT, event))),
                Taken::Updated(event) => (&mut updated, Some((UPDATE_INSTRUMENT, event))),
                Taken::Kept { differs: false } => (&mut kept, None),
                Taken::Kept { differs: true } => {
                    differs.push(id.clone());
                    (&mut kept, None)
                }
                Taken::Corrected => {
                    corrected.push(id.clone());
                    (&mut kept, None)
                }
            };
            list.push(id);
            if let Some((kind, body)) = event {
                events.push(Event::new(EventType::new(kind)?, body));
            }
        }
        let lists =
            [("added", added), ("updated", updated), ("kept", kept), ("differs", differs), ("corrected", corrected)];
        let mut result: BTreeMap<_, _> = lists.into_iter().map(|(k, v)| (k.to_owned(), CValue::Arr(v))).collect();
        result.insert("origin_digest".into(), CValue::Str(origin.digest.to_string()));
        Ok((CValue::Obj(result), events))
    }
}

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
        if self.command == IMPORT_INSTRUMENT {
            let (result, events) = self.take_over(&mut register, params.value(), &env, ctx)?;
            return Ok((events, Some(result)));
        }
        let (result, event) = register.execute(&self.command, params.value(), &env).map_err(|e| refused(&e))?;
        let event = event.map(|body| Ok(Event::new(EventType::new(&self.command)?, body)));
        Ok((event.into_iter().collect::<Result<_, BusError>>()?, Some(result)))
    }
}

pub(crate) fn register(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    for def in book::command_defs().map_err(failed)? {
        let command = format!("{}@{}", def.id, def.major);
        let adapter = Adapter { command, def: def.clone(), roots: Arc::clone(&parts.free.roots) };
        set.register(def, Box::new(adapter))?;
    }
    Ok(())
}
