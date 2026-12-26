//! The bus owns persistence. A call folds only the selected branch into a
//! scratch session, then hands back zero or one immutable ProjectOperation.
//! No reader, clock, ID allocator or live catalog is consulted during replay.

use super::*;
use crate::freeze::{FreezeEvent, FrozenLimits, FREEZE_LIMITS, UNFREEZE_LIMITS};
use fid_canon::digest;

mod snapshot;

/// Expand the CLI's data-set shorthands after command resolution. The
/// generated parser still handles all common flags and validates the one
/// declared parameter. The MCP and journal schemas remain unchanged.
pub fn prepare_dataset_args(command: &str, args: &mut Vec<String>) -> Result<(), DispatchError> {
    if command == "stats.compute_dataset@1" {
        // A string-or-object union takes JSON at the generated surface.
        // Accept a bare saved UUID as well as quoted text and inline JSON.
        let mut previous = false;
        for arg in args {
            if let Some(id) = arg.strip_prefix("--dataset=") {
                if fid_uuid::Uuid::parse(id).is_ok() {
                    *arg = format!("--dataset=\"{id}\"");
                }
            } else if previous && fid_uuid::Uuid::parse(arg).is_ok() {
                *arg = format!("\"{arg}\"");
            }
            previous = arg == "--dataset";
        }
        return Ok(());
    }
    if command != "stats.save_dataset@1" {
        return Ok(());
    }
    let mut keep = Vec::new();
    let mut fields = Vec::new();
    let mut iter = args.iter().map(String::as_str);
    while let Some(arg) = iter.next() {
        let (flag, inline) = arg.split_once('=').map_or((arg, None), |(k, v)| (k, Some(v)));
        match flag {
            "--name" | "--id" | "--chars" | "--order" | "--runs" | "--stages" | "--query" => {
                let value = inline.or_else(|| iter.next()).ok_or_else(|| bad("missing option value"))?;
                fields.extend([flag, value]);
            }
            "--params" | "--def" => return Ok(()), // mixed forms fail as unknown flags
            "--major" | "--project" if inline.is_none() => {
                keep.push(arg.to_owned());
                keep.push(iter.next().ok_or_else(|| bad("missing option value"))?.to_owned());
            }
            _ => keep.push(arg.to_owned()),
        }
    }
    if !fields.is_empty() {
        let params = cli_params("save_dataset", &fields)?;
        let raw = to_canonical_bytes(params.get("def").ok_or_else(mismatch)?)?;
        keep.push("--def".into());
        keep.push(String::from_utf8(raw).map_err(|_| bad("def"))?);
        *args = keep;
    }
    Ok(())
}

fn mismatch() -> DispatchError {
    crate::definition::DefError::ReplayMismatch.into()
}

fn fields(value: &CValue) -> Result<&Params, DispatchError> {
    match value {
        CValue::Obj(p) => Ok(p),
        _ => Err(mismatch()),
    }
}

fn name(command: &str) -> Result<&str, DispatchError> {
    command.strip_prefix("stats.").and_then(|s| s.strip_suffix("@1")).ok_or_else(mismatch)
}

fn output(id: &str, hash: &str) -> CValue {
    obj([("element", text(id)), ("digest", text(hash))])
}

fn frozen_output(r: &FrozenLimits) -> Result<CValue, DispatchError> {
    let state = obj([
        ("limits_digest", text(r.limits_digest.as_str())),
        ("frozen_by", text(&r.frozen_by)),
        ("supersedes", r.supersedes.map_or(CValue::Null, |id| text(&id.to_string()))),
        ("active", CValue::Bool(r.active)),
    ]);
    Ok(output(&r.id.to_string(), &digest(&state)?.to_string()))
}

impl StatsSession {
    /// Fold committed statistics operations in logical parent order. A bad
    /// intermediate digest rejects the entire fold, even after a later undo
    /// of an exclusion or a subsequent freeze of the same characteristic.
    pub fn from_project<'a>(events: impl IntoIterator<Item = &'a CValue>) -> Result<Self, DispatchError> {
        let mut session = Self::default();
        for body in events {
            let entry = fields(body)?;
            let command = string(entry, "command")?;
            let params = entry.get("params").ok_or_else(mismatch)?;
            let p = fields(params)?;
            let actor = string(entry, "principal")?;
            let result = fields(entry.get("result").ok_or_else(mismatch)?)?;
            let id = || string(result, "id");
            let dataset = || string(p, "dataset");
            let record = || string(p, "record");
            let keys = allowed(name(command)?)?;
            if p.keys().any(|k| !keys.contains(&k.as_str())) {
                return Err(mismatch());
            }
            let accepted = match command {
                crate::dashboard::SAVE_DASHBOARD => {
                    let dashboard = Dashboard::parse(p.get("dashboard").ok_or_else(mismatch)?)?;
                    session.dashboards.save(dashboard, &session.definitions, id()?, actor)?
                }
                "stats.save_dataset@1" => {
                    let def = DataSetDef::parse(p.get("def").ok_or_else(mismatch)?)?;
                    session.definitions.save_checked(def, None, id()?, actor)?
                }
                "stats.exclude_dataset@1" => {
                    session.definitions.exclude(dataset()?, record()?, string(p, "reason")?, actor)?
                }
                "stats.reinclude_dataset@1" => session.definitions.reinclude(dataset()?, record()?, None, actor)?,
                FREEZE_LIMITS => {
                    let request = limits_request(p)?;
                    session.definitions.get(request.dataset)?;
                    let expected = optional(p, "expect")?.map(Digest::parse).transpose().map_err(|_| mismatch())?;
                    let assigned = session.frozen.check_id(id()?, actor)?;
                    let limits = snapshot::read(entry.get("snapshot").ok_or_else(mismatch)?, &request)?;
                    let r = session.frozen.accept(&request, expected, assigned, actor, limits)?;
                    obj([("id", text(&r.id.to_string())), ("limits_digest", text(r.limits_digest.as_str()))])
                }
                UNFREEZE_LIMITS => session.frozen.unfreeze_json(string(p, "char")?, chart(p)?, actor)?,
                _ => return Err(mismatch()),
            };
            if session.operation(command, params, actor, &accepted)? != *body {
                return Err(mismatch());
            }
        }
        Ok(session)
    }

    /// Validated registry parameters, a snapshot at this exact head and,
    /// for W2 only, a trusted identity and any newly allocated UUID.
    pub fn dispatch_project(
        &mut self,
        source: &Snapshot,
        command: &str,
        params: &CValue,
        writer: Option<WriteContext<'_>>,
    ) -> Result<(CValue, Option<CValue>), DispatchError> {
        let raw = to_canonical_bytes(params)?;
        let bounded = parse_with_limits(&raw, MAX_REQUEST, MAX_DEPTH)?;
        let result = self.run_value(source, name(command)?, fields(&bounded)?, writer)?;
        let event = writer.map(|w| self.operation(command, &bounded, w.principal, &result)).transpose()?;
        Ok((result, event))
    }

    fn operation(&self, command: &str, params: &CValue, actor: &str, result: &CValue) -> Result<CValue, DispatchError> {
        let mut snapshot = CValue::Null;
        let mut outputs = Vec::new();
        match command {
            crate::dashboard::SAVE_DASHBOARD => {
                let event = self.dashboards.journal().last().ok_or_else(mismatch)?;
                outputs.push(output(&event.dashboard.id, event.def_digest.as_str()));
            }
            FREEZE_LIMITS | UNFREEZE_LIMITS => {
                let event = self.frozen.journal().last().ok_or_else(mismatch)?;
                if event.command() != command {
                    return Err(mismatch());
                }
                let id = match event {
                    FreezeEvent::Freeze { record, .. } => {
                        snapshot = snapshot::write(&record.limits)?;
                        if let Some(old) = record.supersedes {
                            outputs.push(frozen_output(self.frozen.record(old).ok_or_else(mismatch)?)?);
                        }
                        record.id
                    }
                    FreezeEvent::Unfreeze { id, .. } => *id,
                };
                outputs.push(frozen_output(self.frozen.record(id).ok_or_else(mismatch)?)?);
            }
            _ => {
                let event = self.definitions.journal().last().ok_or_else(mismatch)?;
                if event.command() != command {
                    return Err(mismatch());
                }
                outputs.push(output(&event.dataset, event.def_digest.as_str()));
            }
        }
        let mut body = obj([
            ("stats", CValue::Num(1.0)),
            ("command", text(command)),
            ("params", params.clone()),
            ("principal", text(actor)),
            ("result", result.clone()),
            ("snapshot", snapshot),
            ("project_outputs", CValue::Arr(outputs)),
        ]);
        // Bind the exact snapshot and actor as well as the public result.
        // Canonical numeric result digests alone merge both signs of zero.
        let hash = digest(&body)?;
        if let CValue::Obj(m) = &mut body {
            m.insert("operation_digest".into(), text(&hash.to_string()));
        }
        Ok(body)
    }
}
