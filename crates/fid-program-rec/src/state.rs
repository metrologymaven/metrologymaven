//! The program state of a project at one journal head: lifecycles, provenance and open drafts,
//! folded from committed entries only (`AUTO.REC.LIFE`, `AUTO.REC.ADOPT`, `AUTO.REC.CONV`).
//!
//! [`ProgramState::fold`] takes the project's program events in replay order, each with the
//! verified facts of its entry ([`EntryMeta`]). These states carry authority (a released program
//! runs unattended, an adopted step is a person's), so the fold never trusts an event body for
//! who committed it (REQ-CORE.RPL.RECON.FOLD-008):
//!
//! - the event type must be the entry's own command, and a lifecycle or adoption event the
//!   entry's branch;
//! - a W3 lifecycle event and an adoption need an entry by a `human`, and the branch rule of
//!   `AUTO.REC.LIFE` holds;
//! - every lifecycle and adoption event is derived again from the state before it, by the checks
//!   of the live command, and must come out the same. The one input not derived again is the
//!   verdict of `program.check@1` at a release, which belongs to the manifest of that day;
//! - a step converted from an entry is authored by that entry's principal kind.
//!
//! Anything else is `internal/invariant_violated`: the journal is damaged or forged, and no
//! program command runs on it.

use crate::adopt::{self, step_contents, AdoptEvent, Programs, ProvenanceStore, ScriptId, Target};
use crate::draft::{DraftEvent, DRAFT_EVENTS};
use crate::life::command::{prepare, Actor, Drafts, View};
use crate::life::{self, ArtifactId, CheckVerdict, LifeEvent, LifeStore, ProgramChecker, ScriptBundle, Verb};
use crate::record::{damaged, title_of, Recording, MARKS, RECORD_STOP};
use fid_bus::error::{BusError, Detail, InternalReason};
use fid_bus::handler::Event;
use fid_bus::principal::{PrincipalId, PrincipalKind, PrincipalRef};
use fid_canon::to_canonical_bytes;
use fid_program::{Program, Uuid7};
use fid_types::Digest;
use std::collections::BTreeMap;

/// The verified facts of one journal entry, read from its header, never from an event body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryMeta {
    pub seq: u64,
    pub hash: Digest,
    pub kind: PrincipalKind,
    /// `name@major`.
    pub command: String,
    pub branch: String,
}

/// The program state at one head (module docs).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProgramState {
    life: LifeStore,
    provenance: ProvenanceStore,
    drafts: BTreeMap<Uuid7, Program>,
    scripts: BTreeMap<ScriptId, ScriptBundle>,
    recording: Option<Recording>,
    vouched: BTreeMap<Uuid7, Program>,
}

impl Drafts for ProgramState {
    fn program(&self, id: &Uuid7) -> Option<&Program> {
        self.drafts.get(id)
    }
    fn script(&self, id: &ScriptId) -> Option<&ScriptBundle> {
        self.scripts.get(id)
    }
}

impl Programs for ProgramState {
    fn program(&self, id: &Uuid7) -> Option<&Program> {
        self.drafts.get(id)
    }
}

/// The checker of the fold (module docs).
struct AsCommitted;

impl ProgramChecker for AsCommitted {
    fn check(&self, _: &Program) -> CheckVerdict {
        CheckVerdict::Passed
    }
}

/// Whether the fold reads events of this type.
pub fn is_program_event(kind: &str) -> bool {
    DRAFT_EVENTS.contains(&kind)
        || MARKS.contains(&kind)
        || Verb::from_command(kind).is_some()
        || adopt::is_adopt_command(kind)
}

/// Every event type the fold reads.
pub fn program_events() -> Vec<&'static str> {
    use life::ArtifactKind::{Program, Script};
    let life = [Program, Script].into_iter().flat_map(|k| Verb::ALL.into_iter().map(move |v| v.command(k)));
    DRAFT_EVENTS.into_iter().chain(MARKS).chain(life).chain(adopt::COMMANDS).collect()
}

fn refuse(meta: &EntryMeta, what: &str) -> BusError {
    let text = format!("entry {}: {}: {what}", meta.hash.as_str(), meta.command);
    BusError::Internal(InternalReason::InvariantViolated, Detail::new(&text))
}

impl ProgramState {
    /// The state after `events`, each with the entry that committed it. `metas` gives the facts of
    /// any entry of the journal, for the sources of converted steps.
    pub fn fold<'a>(
        events: impl IntoIterator<Item = (Digest, &'a Event)>,
        metas: &BTreeMap<Digest, EntryMeta>,
    ) -> Result<ProgramState, BusError> {
        let mut state = ProgramState::default();
        for (hash, event) in events {
            if !is_program_event(event.type_id().as_str()) {
                continue;
            }
            let meta = metas.get(&hash).ok_or_else(|| {
                let text = format!("entry {} of a program event is not in the verified journal", hash.as_str());
                BusError::Internal(InternalReason::InvariantViolated, Detail::new(&text))
            })?;
            state.apply(meta, event, metas)?;
        }
        Ok(state)
    }

    fn apply(&mut self, meta: &EntryMeta, event: &Event, metas: &BTreeMap<Digest, EntryMeta>) -> Result<(), BusError> {
        let kind = event.type_id().as_str();
        if meta.command != kind {
            return Err(refuse(meta, "the entry holds an event of another command"));
        }
        if MARKS.contains(&kind) || kind == RECORD_STOP {
            let title = if kind == RECORD_STOP { None } else { title_of(event.body()).map_err(|e| refuse(meta, e))? };
            self.recording = Recording::step(self.recording.as_ref(), kind, meta.hash, title).map_err(damaged)?;
            if kind != RECORD_STOP {
                return Ok(());
            }
        }
        if DRAFT_EVENTS.contains(&kind) {
            let d = DraftEvent::from_value(event.body()).map_err(|e| refuse(meta, e))?;
            return self.write_draft(meta, d, metas);
        }
        let bytes = to_canonical_bytes(event.body()).map_err(|_| refuse(meta, "no canonical form"))?;
        if adopt::is_adopt_command(kind) {
            let e = AdoptEvent::from_canonical_bytes(&bytes).map_err(|e| refuse(meta, e.0))?;
            if meta.kind != e.by().kind || !adopt::may_adopt(meta.kind) || e.command() != kind {
                return Err(refuse(meta, "the adoption names somebody else"));
            }
            let ProgramState { drafts, provenance, .. } = self;
            adopt::reapply(provenance, &InMap(drafts), &e, meta.seq).map_err(|e| refuse(meta, e))?;
            if let AdoptEvent::Steps { program, .. } = &e {
                self.vouch(*program);
            }
            return Ok(());
        }
        let e = LifeEvent::from_canonical_bytes(&bytes).map_err(|e| refuse(meta, e.0))?;
        if e.command() != kind || e.branch != meta.branch || !life::replay::may_commit(meta.kind, &e) {
            return Err(refuse(meta, "the entry's principal, command or branch may not make this change"));
        }
        let prepared = {
            let view = View { store: &self.life, drafts: &*self, provenance: &self.provenance, checker: &AsCommitted };
            let actor = Actor { by: &e.by, branch: &e.branch };
            prepare(&view, e.verb, &e.artifact, &e.digest, &actor, e.note.clone())
        }
        .map_err(|x| refuse(meta, &x.to_string()))?;
        if prepared.event != e {
            return Err(refuse(meta, "the change does not follow from the state before it"));
        }
        self.life.apply(&prepared.change, meta.seq);
        self.move_draft(&e, meta).map_err(|e| refuse(meta, e))
    }

    /// Opens and closes drafts with the lifecycle.
    fn move_draft(&mut self, e: &LifeEvent, meta: &EntryMeta) -> Result<(), &'static str> {
        let frozen = || self.life.frozen_bytes(&e.artifact, e.version).ok_or("the version has no bytes");
        match (&e.artifact, e.verb) {
            (_, Verb::Release | Verb::Deprecate) => {}
            (ArtifactId::Program(id), Verb::Register) => {
                self.drafts.remove(id);
            }
            (ArtifactId::Program(id), Verb::Unregister | Verb::OpenDraft) => {
                let p = Program::parse(frozen()?).map_err(|_| "the version does not parse")?;
                self.drafts.insert(*id, p);
            }
            (ArtifactId::Script(id), Verb::Register) => {
                self.scripts.remove(id);
                let author = principal(meta.kind, &e.by)?;
                life::command::registered_by(&mut self.provenance, id, e.digest, &author, meta.seq);
            }
            (ArtifactId::Script(id), Verb::Unregister | Verb::OpenDraft) => {
                let b = ScriptBundle::parse(frozen()?).map_err(|_| "the version does not parse")?;
                self.scripts.insert(id.clone(), b);
            }
        }
        Ok(())
    }

    fn write_draft(
        &mut self,
        meta: &EntryMeta,
        d: DraftEvent,
        metas: &BTreeMap<Digest, EntryMeta>,
    ) -> Result<(), BusError> {
        let id = d.program.program_id;
        self.life.guard_edit(&ArtifactId::Program(id)).map_err(|e| refuse(meta, &e.to_string()))?;
        let current = self.drafts.get(&id).map(|p| p.digest().map_err(|_| refuse(meta, "a draft has no digest")));
        if current.transpose()? != d.before {
            return Err(refuse(meta, "the draft was written from another state"));
        }
        let contents = step_contents(&d.program).ok_or_else(|| refuse(meta, "the steps have no digests"))?;
        let own = principal(meta.kind, &d.by).map_err(|e| refuse(meta, e))?;
        for w in &d.steps {
            let author = match &w.source {
                None => &own,
                Some(s) if metas.get(&s.entry).is_some_and(|m| m.kind == s.principal.kind) => &s.principal,
                Some(_) => return Err(refuse(meta, "a step's source entry is not by the principal named")),
            };
            let content = *contents.get(&w.step).ok_or_else(|| refuse(meta, "a written step has no content"))?;
            self.provenance.record_author(Target::Step { program: id, step: w.step }, content, author, meta.seq);
        }
        self.drafts.insert(id, d.program);
        self.vouch(id);
        Ok(())
    }

    /// Keeps the draft of `id` as the last one whose header a person wrote or adopted, if it is.
    fn vouch(&mut self, id: Uuid7) {
        let Some(p) = self.drafts.get(&id) else { return };
        let header = step_contents(p).and_then(|c| c.get(&id).copied());
        if header.is_some_and(|h| !self.provenance.is_unadopted(&Target::Step { program: id, step: id }, &h)) {
            self.vouched.insert(id, p.clone());
        }
    }

    /// The last state of program `id` whose header a person wrote or adopted.
    pub fn vouched(&self, id: &Uuid7) -> Option<&Program> {
        self.vouched.get(id)
    }

    /// Lifecycle states and frozen versions.
    pub fn life(&self) -> &LifeStore {
        &self.life
    }

    /// Who wrote and who adopted what.
    pub fn provenance(&self) -> &ProvenanceStore {
        &self.provenance
    }

    /// The open draft of program `id`.
    pub fn draft(&self, id: &Uuid7) -> Option<&Program> {
        self.drafts.get(id)
    }

    /// The active recording.
    pub fn recording(&self) -> Option<&Recording> {
        self.recording.as_ref()
    }

    /// The open drafts, by program ID.
    pub fn drafts(&self) -> &BTreeMap<Uuid7, Program> {
        &self.drafts
    }
}

fn principal(kind: PrincipalKind, id: &str) -> Result<PrincipalRef, &'static str> {
    Ok(PrincipalRef { kind, id: PrincipalId::new(id).map_err(|_| "a bad principal identity")? })
}

struct InMap<'a>(&'a BTreeMap<Uuid7, Program>);

impl Programs for InMap<'_> {
    fn program(&self, id: &Uuid7) -> Option<&Program> {
        self.0.get(id)
    }
}
