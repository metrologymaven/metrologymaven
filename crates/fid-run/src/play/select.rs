//! `program.list_operator_programs@1`: the released programs an operator may run (spec node
//! `AUTO.RUN.PLAY.SELECT`).
//!
//! One entry per program with a released version, the newest one, by title and then by program ID,
//! in byte order. A program names the stations it is for in its `meta.stations`, a list of texts;
//! with `station`, only programs that name it are listed. The assignment is thus part of the
//! released content. `meta.serial_pattern`, a regular expression, says what a part serial for the
//! program looks like.

use crate::bus::{invariant, shared_files, text, Known, RunProject};
use crate::exec::cmd::MOTION_UNAVAILABLE;
use crate::play::live::{plan_steps, PlanStep};
use crate::play::said::{self, refusal, said, Said};
use fid_bus::error::BusError;
use fid_bus::handler::{Event, Handler, HandlerCtx, HandlerError, StateView, ValidParams};
use fid_bus::principal::Principal;
use fid_canon::{parse, CValue};
use fid_program::check::check_program;
use fid_program::flow::Severity;
use fid_program::interp::links::Elements;
use fid_program::stage::{is_known, NOT_STAGE_BOUND};
use fid_program::{Family, ParamDecl, ParamType, Program, Step, StepKind, Uuid7};
use fid_program_rec::bus::state_at;
use fid_program_rec::life::{ArtifactId, LifeState};
use fid_registry::{CommandDef, DefError};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

fn def_text() -> String {
    DEF.replace("{WHY}", said::SCHEMA)
}

const DEF: &str = r#"{
 "id":"program.list_operator_programs","major":1,"title":"List operator programs",
 "description":"Lists the programs an operator may run: the newest released version of each, with its variants and the parameters it needs, which are those without a default and the files of the part. With a station, only programs whose meta.stations names it. A program that cannot run now is listed with the reason, and one without a released version stands apart.",
 "params_schema":{"type":"object","additionalProperties":false,"properties":{"station":{"type":"string","minLength":1,"maxLength":64,"description":"Only programs for this station, by the name that programs give it."}}},
 "result_schema":{"type":"object","additionalProperties":false,"required":["not_released","programs"],"properties":{
  "not_released":{"type":"array","description":"Programs without a released version. Only their authors run them, as a trial.","items":{"type":"object","additionalProperties":false,"required":["program_id","title"],"properties":{"program_id":{"type":"string"},"title":{"x-untrusted":true}}}},
  "programs":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["asks_person","blocked","may_stop","needs_serial","program_digest","program_id","required_params","serial_pattern","title","variants","version"],"properties":{
  "asks_person":{"type":"boolean","description":"A step may ask a person. Such a run needs a confirmed person who starts it."},"blocked":{WHY},"may_stop":{WHY},
  "needs_serial":{"type":"boolean"},"program_digest":{"type":"string"},"program_id":{"type":"string"},
  "required_params":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["description","name","quantity_kind","recorded","type"],"properties":{"description":{"x-untrusted":true},"recorded":{"type":["string","null"],"description":"The file of the part that the program was recorded with, for a file."},"name":{"type":"string"},"quantity_kind":{"type":["string","null"]},"type":{"type":"string"}}}},
  "serial_pattern":{"type":["string","null"]},"title":{"x-untrusted":true},"variants":{"type":"array","items":{"x-untrusted":true}},"version":{"type":"integer","minimum":1}}}}}},
 "side_effect":"R0","mcp_projection":"exposed","determinism":"D0","idempotency":"natural","fs_effect":"none","undo":"not_undoable",
 "preconditions":[],"effects":[],"algorithms":[],"exposure":["cli","mcp","gui"],
 "lifecycle":{"state":"active","since":"2026-12-22"},"human_only":false,"network":"none","web":"available","cli_bare":false}"#;

pub(crate) fn command_def() -> Result<CommandDef, DefError> {
    CommandDef::from_value(parse(def_text().as_bytes()).unwrap_or(CValue::Null))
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
    asks_person: bool,
    /// Why no run of it can succeed now, whatever its files.
    blocked: Option<Said>,
    /// Why a run of it may stop, depending on the way it takes.
    may_stop: Option<Said>,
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
            let recorded = match (&p.default, p.ty) {
                (Some(d), ParamType::DataHandle) => d.to_value(),
                _ => CValue::Null,
            };
            obj([
                ("description", p.description.as_deref().map_or(CValue::Null, untrusted)),
                ("name", s(&p.name)),
                ("quantity_kind", p.quantity_kind.as_deref().map_or(CValue::Null, s)),
                ("recorded", recorded),
                ("type", s(&p.ty.name())),
            ])
        };
        obj([
            ("asks_person", CValue::Bool(self.asks_person)),
            ("blocked", self.blocked.as_ref().map_or(CValue::Null, Said::to_value)),
            ("may_stop", self.may_stop.as_ref().map_or(CValue::Null, Said::to_value)),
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

/// The steps of `program` that every run reaches which is not stopped before: those of the main program that
/// stand in no `if`, loop or subroutine, up to the first way past them.
fn certain(program: &Program) -> BTreeSet<Uuid7> {
    fn leaves(s: &Step) -> bool {
        match &s.kind {
            StepKind::Return { .. } | StepKind::Jump { .. } => true,
            StepKind::Loop { body, .. } => body.iter().any(leaves),
            StepKind::If { branches, else_body } => {
                branches.iter().any(|b| b.body.iter().any(leaves)) || else_body.iter().any(leaves)
            }
            _ => false,
        }
    }
    program.main.iter().take_while(|s| !leaves(s)).map(|s| s.step_id).collect()
}

/// Why a run stops at one of `steps`: the first that no run gets past, as `blocked`, or else the first that
/// a run may come to, as `may_stop`.
fn stops(steps: &[PlanStep], certain: &BTreeSet<Uuid7>) -> (Option<Said>, Option<Said>) {
    let why = |s: &PlanStep| {
        let code = match s.command.as_deref() {
            Some(c) if !is_known(c) => NOT_STAGE_BOUND,
            _ if s.moves => MOTION_UNAVAILABLE,
            _ => return None,
        };
        Some(said(code, &message(format!("step {}: {}", s.index, s.title))))
    };
    let first = |sure: bool| steps.iter().filter(|s| certain.contains(&s.step) == sure).find_map(why);
    (first(true), first(false))
}

fn message(t: String) -> CValue {
    obj([("message", CValue::Str(t))])
}

/// Why a run of the released `program` cannot succeed now whatever part it is for: the program has errors, a
/// file that all parts share is another by now or cannot be read, or a step that every run reaches moves a
/// machine or is not cleared. The second is such a step that a run may come to.
fn blocked(
    project: &dyn RunProject,
    who: &Principal,
    (bytes, program): (&[u8], &Program),
    steps: &[PlanStep],
    known: &Known,
) -> Result<(Option<Said>, Option<Said>), BusError> {
    let manifest = &*project.parsed_manifest()?;
    let force = project.manifest();
    let checked = check_program(bytes, manifest, force.export().digest, force.catalogue());
    if !checked.passed {
        let errors = checked.diagnostics.iter().filter(|d| d.severity == Severity::Error);
        let first: Vec<&str> = errors.take(3).map(|d| d.message.as_str()).collect();
        return Ok((Some(said("program_check_failed", &message(first.join("; ")))), None));
    }
    let (sure, may) = stops(steps, &certain(program));
    let elements = Elements::read(&program.meta).map_err(|_| invariant("a released version has bad links"))?;
    match shared_files(project, who, program, manifest, &elements, known) {
        Ok(_) => Ok((sure, may)),
        // Of this program only: the others can be run all the same.
        Err(e) => Ok((Some(refusal(&e)), may)),
    }
}

fn title_of(program: &Program, id: &Uuid7) -> String {
    text(program.meta.get("title")).map_or_else(|| id.to_string(), str::to_owned)
}

fn list(
    project: &dyn RunProject,
    view: &dyn StateView,
    who: &Principal,
    station: Option<&str>,
) -> Result<CValue, BusError> {
    let state = state_at(project, view)?;
    let known = Known::default();
    let mut released = BTreeSet::new();
    let mut out = Vec::new();
    let manifest = project.parsed_manifest()?;
    for id in state.life().artifacts() {
        let ArtifactId::Program(program_id) = id else { continue };
        let newest = state.life().versions(id).into_iter().rfind(|v| v.state == LifeState::Released);
        let Some(v) = newest else { continue };
        released.insert(*program_id);
        let bytes = state.life().frozen_bytes(id, v.version).unwrap_or_default();
        let program = Program::parse(bytes).map_err(|_| invariant("a released version does not parse"))?;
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
        let steps = plan_steps(&program, &manifest);
        let (blocked, may_stop) = blocked(project, who, (bytes, &program), &steps, &known)?;
        out.push(Entry {
            title: title_of(&program, program_id),
            asks_person: steps.iter().any(|s| s.person),
            blocked,
            may_stop,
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
    // The newest text of every program that has no released version: its draft, or what was registered last.
    let mut others: BTreeMap<Uuid7, Program> = BTreeMap::new();
    for id in state.life().artifacts() {
        let ArtifactId::Program(program_id) = id else { continue };
        let last = state.life().versions(id).last().and_then(|v| state.life().frozen_bytes(id, v.version));
        if let Some(p) = last.and_then(|b| Program::parse(b).ok()) {
            others.insert(*program_id, p);
        }
    }
    others.extend(state.drafts().iter().map(|(id, p)| (*id, p.clone())));
    others.retain(|id, p| !released.contains(id) && station.is_none_or(|s| is_for(p, s)));
    let mut others: Vec<(String, Uuid7)> = others.iter().map(|(id, p)| (title_of(p, id), *id)).collect();
    others.sort_by(|a, b| (a.0.as_bytes(), a.1).cmp(&(b.0.as_bytes(), b.1)));
    let other = |(title, id): &(String, Uuid7)| obj([("program_id", s(&id.to_string())), ("title", untrusted(title))]);
    Ok(obj([
        ("not_released", CValue::Arr(others.iter().map(other).collect())),
        ("programs", CValue::Arr(out.iter().map(Entry::to_value).collect())),
    ]))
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
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        let station = match p.value() {
            CValue::Obj(o) => text(o.get("station")),
            _ => None,
        };
        list(self.0.as_ref(), view, ctx.principal(), station)
            .map(|v| (Vec::new(), Some(v)))
            .map_err(HandlerError::Refused)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use fid_registry::Manifest;

    /// A machine move blocks the program only where every run comes to it.
    #[test]
    fn a_step_that_may_be_left_out_does_not_block() {
        let id = |n: usize| format!("0190d000-0000-7000-8000-{n:012}");
        let go = |n: usize, command: &str| {
            format!(r#"{{"kind":"invoke","step_id":"{}","command":"{command}","major":1,"args":{{}}}}"#, id(n))
        };
        let iff = |n: usize, body: &str| {
            format!(
                r#"{{"kind":"if","step_id":"{}","branches":[{{"cond":"true","body":[{body}]}}],"else_body":[]}}"#,
                id(n)
            )
        };
        let back = format!(r#"{{"kind":"return","step_id":"{}"}}"#, id(9));
        let (known, moves) = (go(1, "fit.ls_plane"), go(2, "demo.move_axis"));
        let mut manifest = Manifest::from_json(include_bytes!("../../../../fixtures/manifest/prog-demo.json")).unwrap();
        // A move that somebody has cleared, so that only the move is left to stop it.
        let axis = manifest.commands.values().find(|d| d.id == "demo.move_axis").cloned().unwrap();
        let plane = fid_registry::CommandRef { id: "fit.ls_plane".into(), major: 1 };
        let codes = |main: &str, manifest: &Manifest| {
            let text = format!(
                r#"{{"format":"fid-program","format_version":1,"main":[{main}],"meta":{{}},"params":[],"program_id":"{}","subroutines":[],"variables":[]}}"#,
                id(99)
            );
            let bytes = fid_canon::to_canonical_bytes(&parse(text.as_bytes()).unwrap()).unwrap();
            let p = Program::parse(&bytes).unwrap();
            let (sure, may) = stops(&plan_steps(&p, manifest), &certain(&p));
            (sure.map(|s| s.code), may.map(|s| s.code))
        };
        let motion = Some(MOTION_UNAVAILABLE.to_owned());
        assert_eq!(codes(&known, &manifest), (None, None));
        assert_eq!(codes(&moves, &manifest), (Some(NOT_STAGE_BOUND.to_owned()), None));
        manifest.commands.insert(plane, axis);
        assert_eq!(codes(&known, &manifest), (motion.clone(), None));
        assert_eq!(codes(&iff(3, &known), &manifest), (None, motion.clone()));
        assert_eq!(codes(&format!("{},{known}", iff(3, &back)), &manifest), (None, motion));
    }
}
