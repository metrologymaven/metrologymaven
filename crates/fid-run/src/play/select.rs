//! `program.list_operator_programs@1`: the released programs an operator may run (spec node
//! `AUTO.RUN.PLAY.SELECT`).
//!
//! One entry per program with a released version, the newest one, by title and then by program ID,
//! in byte order. A program names the stations it is for in its `meta.stations`, a list of texts;
//! with `station`, only programs that name it are listed. The assignment is thus part of the
//! released content. `meta.serial_pattern`, a regular expression, says what a part serial for the
//! program looks like.

use crate::bus::{invariant, text, RunProject};
use fid_bus::error::BusError;
use fid_bus::handler::{Event, Handler, HandlerCtx, HandlerError, StateView, ValidParams};
use fid_canon::{parse, CValue};
use fid_program::{Family, ParamDecl, ParamType, Program, Uuid7};
use fid_program_rec::bus::state_at;
use fid_program_rec::life::{ArtifactId, LifeState};
use fid_registry::{CommandDef, DefError, Manifest};
use std::collections::BTreeMap;
use std::sync::Arc;

const DEF: &str = r#"{
 "id":"program.list_operator_programs","major":1,"title":"List operator programs",
 "description":"Lists the programs an operator may run: the newest released version of each, with its variants and the parameters it needs, which are those without a default and the files of the part. With a station, only programs whose meta.stations names it.",
 "params_schema":{"type":"object","additionalProperties":false,"properties":{"station":{"type":"string","minLength":1,"maxLength":64}}},
 "result_schema":{"type":"object","additionalProperties":false,"required":["programs"],"properties":{"programs":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["needs_serial","program_digest","program_id","required_params","serial_pattern","title","variants","version"],"properties":{
  "needs_serial":{"type":"boolean"},"program_digest":{"type":"string"},"program_id":{"type":"string"},
  "required_params":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["name","quantity_kind","type"],"properties":{"name":{"type":"string"},"quantity_kind":{"type":["string","null"]},"type":{"type":"string"}}}},
  "serial_pattern":{"type":["string","null"]},"title":{"x-untrusted":true},"variants":{"type":"array","items":{"x-untrusted":true}},"version":{"type":"integer","minimum":1}}}}}},
 "side_effect":"R0","mcp_projection":"exposed","determinism":"D0","idempotency":"natural","fs_effect":"none","undo":"not_undoable",
 "preconditions":[],"effects":[],"algorithms":[],"exposure":["cli","mcp","gui"],
 "lifecycle":{"state":"active","since":"2026-12-22"},"human_only":false,"network":"none","web":"available","cli_bare":false}"#;

pub(crate) fn command_def() -> Result<CommandDef, DefError> {
    CommandDef::from_value(parse(DEF.as_bytes()).unwrap_or(CValue::Null))
}

/// A released program an operator may run.
struct Entry {
    title: String,
    id: Uuid7,
    version: u32,
    digest: String,
    variants: Vec<String>,
    required: Vec<ParamDecl>,
    serial_pattern: Option<String>,
    /// A file is named by the serial, so a run needs one.
    needs_serial: bool,
}

fn s(v: &str) -> CValue {
    CValue::Str(v.to_owned())
}

fn obj<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    CValue::Obj(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect::<BTreeMap<_, _>>())
}

fn untrusted(t: &str) -> CValue {
    obj([("text", s(t)), ("untrusted", CValue::Bool(true))])
}

impl Entry {
    fn to_value(&self) -> CValue {
        let param = |p: &ParamDecl| {
            obj([
                ("name", s(&p.name)),
                ("quantity_kind", p.quantity_kind.as_deref().map_or(CValue::Null, s)),
                ("type", s(&p.ty.name())),
            ])
        };
        obj([
            ("needs_serial", CValue::Bool(self.needs_serial)),
            ("program_digest", s(&self.digest)),
            ("program_id", s(&self.id.to_string())),
            ("required_params", CValue::Arr(self.required.iter().map(param).collect())),
            ("serial_pattern", self.serial_pattern.as_deref().map_or(CValue::Null, s)),
            ("title", untrusted(&self.title)),
            ("variants", CValue::Arr(self.variants.iter().map(|v| untrusted(v)).collect())),
            ("version", CValue::Num(f64::from(self.version))),
        ])
    }
}

/// Whether `program` is for `station`.
fn is_for(program: &Program, station: &str) -> bool {
    matches!(program.meta.get("stations"), Some(CValue::Arr(xs)) if xs.contains(&s(station)))
}

fn list(project: &dyn RunProject, view: &dyn StateView, station: Option<&str>) -> Result<CValue, BusError> {
    let state = state_at(project, view)?;
    let mut out = Vec::new();
    let manifest = Manifest::from_json(&project.manifest().export().bytes).map_err(|e| invariant(&e.to_string()))?;
    for id in state.life().artifacts() {
        let ArtifactId::Program(program_id) = id else { continue };
        let newest = state.life().versions(id).into_iter().rfind(|v| v.state == LifeState::Released);
        let Some(v) = newest else { continue };
        let program = state.life().frozen_bytes(id, v.version).and_then(|b| Program::parse(b).ok());
        let program = program.ok_or_else(|| invariant("a released version does not parse"))?;
        if station.is_some_and(|s| !is_for(&program, s)) {
            continue;
        }
        let family = Family::from_program(&program, project.manifest().catalogue())
            .map_err(|_| invariant("a released version has bad parameters"))?;
        // The recorded file of a parameter is one part's, so a run needs its own (decision D-099).
        let used = fid_program::output::words(&program);
        let needed = |p: &&ParamDecl| match p.default {
            None => p.required,
            Some(_) => p.ty == ParamType::DataHandle && used.contains(&p.name),
        };
        let title = text(program.meta.get("title")).map_or_else(|| program_id.to_string(), str::to_owned);
        out.push(Entry {
            title,
            id: *program_id,
            version: v.version,
            needs_serial: fid_program::output::wants_serial(&program, &manifest),
            digest: v.digest.as_str().to_owned(),
            variants: family.variants().iter().map(|v| v.name.clone()).collect(),
            serial_pattern: text(program.meta.get("serial_pattern")).map(str::to_owned),
            required: family.params().iter().filter(needed).cloned().collect(),
        });
    }
    out.sort_by(|a, b| (a.title.as_bytes(), a.id).cmp(&(b.title.as_bytes(), b.id)));
    Ok(obj([("programs", CValue::Arr(out.iter().map(Entry::to_value).collect()))]))
}

pub(crate) struct List(pub(crate) Arc<dyn RunProject>);

impl Handler for List {
    fn run(&self, _: &dyn StateView, _: &ValidParams, _: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        Ok(Vec::new())
    }

    fn run_with_result(
        &self,
        view: &dyn StateView,
        p: &ValidParams,
        _: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        let station = match p.value() {
            CValue::Obj(o) => text(o.get("station")),
            _ => None,
        };
        list(self.0.as_ref(), view, station).map(|v| (Vec::new(), Some(v))).map_err(HandlerError::Refused)
    }
}
