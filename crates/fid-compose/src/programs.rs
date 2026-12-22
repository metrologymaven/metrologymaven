//! Command Programs on an open project (`AUTO.PROG`, `AUTO.REC`): what the handlers of
//! `fid-program-rec` read of the project, and the release preconditions' context.
//!
//! The program state itself is folded from the committed events of the call's own head
//! (`fid_program_rec::state`); here are the verified journal behind it, the running manifest, the
//! ID source and the file policy.

use crate::reads::Commands;
use crate::sources::ProjectParts;
use fid_bus::error::{BusError, Detail, InternalReason, NotFoundReason, PreconditionReason};
use fid_bus::handler::HandlerSet;
use fid_bus::policy::fs::{self, Roots};
use fid_bus::principal::{Principal, PrincipalId, PrincipalRef};
use fid_canon::CValue;
use fid_inbox::EntrySource;
use fid_journal::{Field, HeaderBody, VerifiedEntry};
use fid_journal_cmd::{BranchSource, UndoSource};
use fid_program::Uuid7;
use fid_program_rec::bus::ProgramHost;
use fid_program_rec::conv::RecordedCommand;
use fid_program_rec::state::EntryMeta;
use fid_project::uuid_v7;
use fid_project_cmd::SharedSource;
use fid_registry::{CommandDef, FieldPath, ManifestInForce, PredContext, PredError, Value};
use fid_types::Digest;
use std::collections::BTreeMap;
use std::io::Read;
use std::sync::Arc;

fn invariant(what: &str) -> BusError {
    BusError::Internal(InternalReason::InvariantViolated, Detail::new(what))
}

/// The project as the program commands see it.
pub(crate) struct Host {
    entries: Arc<dyn EntrySource>,
    undo: Arc<dyn UndoSource>,
    branches: Arc<dyn BranchSource>,
    commands: Arc<Commands>,
    roots: Arc<Roots>,
    ids: SharedSource,
    branch: String,
}

impl Host {
    pub(crate) fn new(parts: &ProjectParts) -> Host {
        Host {
            entries: Arc::clone(&parts.entries),
            undo: Arc::clone(&parts.undo),
            branches: Arc::clone(&parts.branches),
            commands: Arc::clone(&parts.free.commands),
            roots: Arc::clone(&parts.free.roots),
            ids: Arc::clone(&parts.ids),
            branch: parts.branch.clone(),
        }
    }

    /// The commands that lead to the head of `branch`, or to its fork point while it has none.
    fn path(&self, branch: &str) -> Result<Vec<Digest>, BusError> {
        let tree = self.undo.tree().map_err(|e| invariant(&format!("undo tree: {e:?}")))?;
        let head = match tree.head(branch) {
            Some(h) => h,
            None => {
                let table = self.branches.branches()?;
                if table.get(branch).is_none() {
                    let text = format!("no branch {branch}");
                    return Err(BusError::NotFound(NotFoundReason::UnknownBranch, Detail::new(&text)));
                }
                let Some(h) = table.head(branch) else { return Ok(Vec::new()) };
                h
            }
        };
        tree.entry_path(head).map_err(|e| invariant(&format!("undo tree: {e:?}")))
    }
}

fn recorded(e: VerifiedEntry) -> Result<Option<RecordedCommand>, BusError> {
    let HeaderBody::Command(c) = &e.header.body else { return Ok(None) };
    let mut values = e.payload.values;
    let bad = || invariant(&format!("entry {} has no readable payload", e.header.hash));
    let Some(CValue::Str(id)) = values.remove(&Field::Identity) else { return Err(bad()) };
    let principal = PrincipalRef { kind: e.header.principal.kind, id: PrincipalId::new(&id).map_err(|_| bad())? };
    let Some(CValue::Arr(events)) = values.remove(&Field::Events) else { return Err(bad()) };
    let events = events
        .into_iter()
        .map(|v| match v {
            CValue::Obj(mut o) => o.remove("body").ok_or_else(bad),
            _ => Err(bad()),
        })
        .collect::<Result<_, _>>()?;
    Ok(Some(RecordedCommand {
        entry: Digest::from_bytes(e.header.hash.0),
        principal,
        command: c.id.clone(),
        major: c.major,
        class: c.class,
        args: values.remove(&Field::Args).ok_or_else(bad)?,
        events,
    }))
}

impl ProgramHost for Host {
    fn metas(&self) -> Result<BTreeMap<Digest, EntryMeta>, BusError> {
        let mut out = BTreeMap::new();
        self.entries.visit(&mut |e| {
            if let HeaderBody::Command(c) = &e.header.body {
                let hash = Digest::from_bytes(e.header.hash.0);
                let meta = EntryMeta {
                    seq: e.header.seq,
                    hash,
                    kind: e.header.principal.kind,
                    command: format!("{}@{}", c.id, c.major),
                    branch: e.header.branch.clone(),
                };
                out.insert(hash, meta);
            }
            Ok(())
        })?;
        Ok(out)
    }

    fn history(&self, branch: &str) -> Result<Vec<RecordedCommand>, BusError> {
        let path = self.path(branch)?;
        let place: BTreeMap<Digest, usize> = path.iter().enumerate().map(|(i, d)| (*d, i)).collect();
        let mut out: Vec<Option<RecordedCommand>> = path.iter().map(|_| None).collect();
        self.entries.visit(&mut |e| {
            let at = place.get(&Digest::from_bytes(e.header.hash.0)).copied();
            if let Some(slot) = at.and_then(|i| out.get_mut(i)) {
                *slot = recorded(e)?;
            }
            Ok(())
        })?;
        out.into_iter().map(|c| c.ok_or_else(|| invariant("a command of the branch is not in the journal"))).collect()
    }

    fn branch(&self) -> &str {
        &self.branch
    }

    fn manifest(&self) -> &ManifestInForce {
        self.commands.manifest()
    }

    fn new_id(&self) -> Result<Uuid7, BusError> {
        let mut ids = self.ids.lock().map_err(|_| invariant("the ID source is poisoned"))?;
        let (ms, bits) = ids.draw_v7().map_err(|e| invariant(&format!("program id: {e}")))?;
        let id = uuid_v7(ms, &bits).map_err(|e| invariant(&format!("program id: {e}")))?;
        Uuid7::parse(&id.to_string()).ok_or_else(|| invariant("the ID source gave no UUIDv7"))
    }

    fn read(
        &self,
        principal: &Principal,
        def: &CommandDef,
        param: &str,
        handle: &str,
        limit: usize,
    ) -> Result<Vec<u8>, BusError> {
        let file = fs::resolve(principal, def, param, handle, &self.roots)?.open_read()?;
        let mut bytes = Vec::new();
        file.take(limit as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| BusError::Internal(InternalReason::Storage, Detail::new(&e.to_string())))?;
        if bytes.len() > limit {
            let text = format!("the file is larger than {limit} bytes");
            return Err(BusError::Precondition(PreconditionReason::False, Detail::new(&text)));
        }
        Ok(bytes)
    }
}

fn host(parts: &ProjectParts) -> Arc<dyn ProgramHost> {
    Arc::new(Host::new(parts))
}

/// `fid-program`: `program.check@1` (`AUTO.PROG.CHECK`).
pub(crate) fn check(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    fid_program_rec::bus::register_check(set, &host(parts))
}

/// `fid-program-rec`: adoption, lifecycle and the commands that write drafts (`AUTO.REC`).
pub(crate) fn records(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    fid_program_rec::bus::register(set, &host(parts))
}

/// The precondition roots of every call besides `params`.
///
/// Only the two release commands declare preconditions over a root: `artifact`, the version to
/// release. The bus gives a context no parameters, so nothing here can know which version that
/// is. The handler does: it evaluates the same declared predicates over the real facts at the
/// call's head before it returns the event (`fid_program_rec::life::command`), under the same
/// branch ticket. So this context lets the bus stage pass, and the handler decides.
pub(crate) struct CallRoots;

impl PredContext for CallRoots {
    fn get(&self, path: &FieldPath) -> Result<Value, PredError> {
        let names: Vec<&str> = path.0.iter().map(String::as_str).collect();
        match names.as_slice() {
            ["artifact", "check_passed"] => Ok(Value::Bool(true)),
            ["artifact", "unadopted"] => Ok(Value::List(Vec::new())),
            _ => Err(PredError::MissingField { path: path.to_string() }),
        }
    }
}
