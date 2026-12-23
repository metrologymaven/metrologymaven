//! Command Programs on an open project (`AUTO.PROG`, `AUTO.REC`): what the handlers of
//! `fid-program-rec` read of the project, and the release preconditions' context.
//!
//! The program state itself is folded from the committed events of the call's own head
//! (`fid_program_rec::state`); here are the verified journal behind it, the running manifest, the
//! ID source and the file policy.

use crate::program_files;
use crate::reads::Commands;
use crate::seen::Seen;
use crate::sources::{FreeParts, ProjectParts, NO_PROJECT_OPEN};
use fid_bus::error::{BusError, Detail, InternalReason, NotFoundReason, PreconditionReason};
use fid_bus::handler::{Event, HandlerSet, StateView};
use fid_bus::policy::fs::{self, Roots};
use fid_bus::principal::{Principal, PrincipalId, PrincipalRef};
use fid_canon::CValue;
use fid_inbox::EntrySource;
use fid_journal::{CommandHeader, EntryHeader, Field, HeaderBody, VerifiedEntry};
use fid_journal_cmd::{BranchSource, UndoSource};
use fid_program::interp::links::identities;
use fid_program::stage::RecordedStage;
use fid_program::Uuid7;
use fid_program_rec::bus::{ProgramHost, MAX_SHARED_FILE_BYTES};
use fid_program_rec::conv::RecordedCommand;
use fid_program_rec::state::EntryMeta;
use fid_project::{uuid_v7, ElementTypeRegistry, Tree, Uuid, DEFAULT_STAGE_LABEL};
use fid_project_cmd::SharedSource;
use fid_registry::{CommandDef, FieldPath, FsEffect, Manifest, ManifestInForce, PredContext, PredError, Value};
use fid_run::bus::RunProject;
use fid_run::play::results::RunResults;
use fid_run::{run_branch, run_stage, RunRecord};
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::PathBuf;
use std::sync::Arc;

fn invariant(what: &str) -> BusError {
    BusError::Internal(InternalReason::InvariantViolated, Detail::new(what))
}

/// What a replay says of a file that could not be read when the command was recorded.
const UNREAD: &str = "the file could not be read";

/// What reads one journal: its entries, the undo tree and the branch table.
pub(crate) type JournalSources = (Arc<dyn EntrySource>, Arc<dyn UndoSource>, Arc<dyn BranchSource>);

/// The project as the program commands see it.
pub(crate) struct Host {
    entries: Arc<dyn EntrySource>,
    /// What the open project has read of its journal; none without a project.
    seen: Option<Arc<Seen>>,
    undo: Arc<dyn UndoSource>,
    branches: Arc<dyn BranchSource>,
    commands: Arc<Commands>,
    roots: Arc<Roots>,
    ids: SharedSource,
    namespace: Uuid,
    branch: String,
    /// The folder of the project, for copies of input files.
    root: Option<Arc<PathBuf>>,
    /// The project at any entry; only the handlers of an open project have it.
    revisions: Option<Arc<dyn crate::RevisionSource>>,
}

impl Host {
    fn new(parts: &ProjectParts) -> Host {
        let (entries, undo) = (Arc::clone(&parts.entries), Arc::clone(&parts.undo));
        let host = Host::over(
            (entries, undo, Arc::clone(&parts.branches)),
            parts.seen.clone(),
            &parts.free,
            Arc::clone(&parts.ids),
            parts.namespace,
            &parts.branch,
        );
        Host { revisions: parts.revisions.clone(), ..host }
    }

    /// The host of the program commands of `branch`, over the sources of one journal.
    pub(crate) fn over(
        (entries, undo, branches): JournalSources,
        seen: Option<Arc<Seen>>,
        free: &FreeParts,
        ids: SharedSource,
        namespace: Uuid,
        branch: &str,
    ) -> Host {
        let (commands, roots) = (Arc::clone(&free.commands), Arc::clone(&free.roots));
        Host {
            root: free.project_root.clone(),
            entries,
            seen,
            undo,
            branches,
            commands,
            roots,
            ids,
            namespace,
            branch: branch.to_owned(),
            revisions: None,
        }
    }

    /// Every identity in the arguments and events of the commands that lead to the branch's head.
    pub(crate) fn identities(&self) -> Result<BTreeSet<String>, BusError> {
        if let Some(seen) = &self.seen {
            if let Some(head) = self.head(&self.branch)? {
                if let Some(known) = seen.identities(head)? {
                    return Ok(known.as_ref().clone());
                }
            }
        }
        let mut out = BTreeSet::new();
        for c in self.history(&self.branch)? {
            identities(&c.args, &mut out);
            c.events.iter().for_each(|e| identities(e, &mut out));
        }
        Ok(out)
    }

    /// The commands that lead to the head of `branch`, or to its fork point while it has none.
    fn path(&self, branch: &str) -> Result<Vec<Digest>, BusError> {
        let Some(head) = self.head(branch)? else { return Ok(Vec::new()) };
        let tree = self.undo.tree().map_err(|e| invariant(&format!("undo tree: {e:?}")))?;
        tree.entry_path(head).map_err(|e| invariant(&format!("undo tree: {e:?}")))
    }

    /// The head of `branch`, or its fork point while it has none.
    fn head(&self, branch: &str) -> Result<Option<Digest>, BusError> {
        let tree = self.undo.tree().map_err(|e| invariant(&format!("undo tree: {e:?}")))?;
        match tree.head(branch) {
            Some(h) => Ok(Some(h)),
            None => {
                let table = self.branches.branches()?;
                if table.get(branch).is_none() {
                    let text = format!("no branch {branch}");
                    return Err(BusError::NotFound(NotFoundReason::UnknownBranch, Detail::new(&text)));
                }
                Ok(table.head(branch))
            }
        }
    }
}

pub(crate) fn meta_of(header: &EntryHeader, c: &CommandHeader) -> EntryMeta {
    EntryMeta {
        seq: header.seq,
        hash: Digest::from_bytes(header.hash.0),
        kind: header.principal.kind,
        command: format!("{}@{}", c.id, c.major),
        branch: header.branch.clone(),
    }
}

fn recorded(e: VerifiedEntry) -> Result<Option<RecordedCommand>, BusError> {
    let header = e.header().clone();
    let HeaderBody::Command(c) = &header.body else { return Ok(None) };
    let mut values = e.into_payload().values;
    let bad = || invariant(&format!("entry {} has no readable payload", header.hash));
    let Some(CValue::Str(id)) = values.remove(&Field::Identity) else { return Err(bad()) };
    let principal = PrincipalRef { kind: header.principal.kind, id: PrincipalId::new(&id).map_err(|_| bad())? };
    let Some(CValue::Arr(events)) = values.remove(&Field::Events) else { return Err(bad()) };
    Ok(Some(RecordedCommand {
        entry: Digest::from_bytes(header.hash.0),
        principal,
        command: c.id.clone(),
        major: c.major,
        class: c.class,
        args: values.remove(&Field::Args).ok_or_else(bad)?,
        events,
    }))
}

impl ProgramHost for Host {
    fn metas(&self) -> Result<Arc<BTreeMap<Digest, EntryMeta>>, BusError> {
        if let Some(seen) = &self.seen {
            seen.note_read()?;
            return seen.metas();
        }
        let mut out = BTreeMap::new();
        self.entries.visit(&mut |e| {
            if let HeaderBody::Command(c) = &e.header().body {
                let meta = meta_of(e.header(), c);
                out.insert(meta.hash, meta);
            }
            Ok(())
        })?;
        Ok(Arc::new(out))
    }

    fn history(&self, branch: &str) -> Result<Vec<RecordedCommand>, BusError> {
        let path = self.path(branch)?;
        let place: BTreeMap<Digest, usize> = path.iter().enumerate().map(|(i, d)| (*d, i)).collect();
        let mut out: Vec<Option<RecordedCommand>> = path.iter().map(|_| None).collect();
        self.entries.visit(&mut |e| {
            let at = place.get(&Digest::from_bytes(e.header().hash.0)).copied();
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

    fn default_stage(&self) -> Result<RecordedStage, BusError> {
        let empty = Tree::new(self.namespace, Arc::new(ElementTypeRegistry::new()));
        let id = empty.map_err(|e| invariant(e.code()))?.active_stage().to_string();
        Ok(RecordedStage { id, label: DEFAULT_STAGE_LABEL.to_owned() })
    }

    fn place(&self, handle: &str) -> Option<PathBuf> {
        program_files::place(|| place(&self.roots, handle))
    }

    fn digest(&self, principal: &Principal, def: &CommandDef, param: &str, handle: &str) -> Result<Digest, BusError> {
        let take = || {
            let bytes = self.open(principal, def, param, handle, MAX_SHARED_FILE_BYTES)?;
            Ok(Digest::from_bytes(fid_canon::digest_bytes(&bytes).0))
        };
        let unread = || BusError::Internal(InternalReason::Storage, Detail::new(UNREAD));
        program_files::digest(take, unread)
    }

    fn wired(&self, command: &str) -> bool {
        !crate::sources::UNWIRED.iter().any(|(id, _)| *id == command)
    }

    fn manifest(&self) -> &ManifestInForce {
        self.commands.manifest()
    }

    fn parsed_manifest(&self) -> Result<Arc<Manifest>, BusError> {
        self.commands.parsed()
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
        let store = || crate::observe::blobs(self.root.as_deref().map(PathBuf::as_path));
        program_files::bytes(store, || self.open(principal, def, param, handle, limit))
    }
}

impl Host {
    /// The bytes of a file, by the policy of files; at most `limit`.
    fn open(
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

impl RunProject for Host {
    fn file_digest(
        &self,
        principal: &Principal,
        def: &CommandDef,
        param: &str,
        handle: &str,
    ) -> Result<Digest, String> {
        let take = || {
            let file = fs::resolve(principal, def, param, handle, &self.roots).and_then(|f| f.open_read());
            fid_run::sha256_stream(file.map_err(|e| e.detail().as_untrusted_str().to_owned())?)
        };
        program_files::digest(take, || UNREAD.to_owned())
    }

    fn input_digest(&self, principal: &Principal, param: &str, handle: &str) -> Result<Digest, String> {
        let take = || fid_run::sha256_stream(self.open_input(principal, param, handle)?);
        program_files::digest(take, || UNREAD.to_owned())
    }

    /// Opens an input of a run by the rules of a command that reads such files: the first of the
    /// manifest with a file parameter for the handle's extension. The step that reads the file is
    /// judged again by its own command.
    fn open_input(&self, principal: &Principal, _: &str, handle: &str) -> Result<Box<dyn Read>, String> {
        if !fs::is_handle(handle) {
            return Err("an input is named by a read-root handle".to_owned());
        }
        let ext = fs::file_ext(handle).ok_or("the file has no usable extension")?;
        let manifest = self.commands.parsed().map_err(|e| e.to_string())?;
        let reader = manifest
            .commands
            .values()
            .filter(|d| d.fs_effect == FsEffect::ReadRoot)
            .find_map(|d| Some((d, fs::path_like_params(d).into_iter().find(|p| reads(d, p, ext.as_str()))?)));
        let (def, path) = reader.ok_or_else(|| format!("no command reads .{} files", ext.as_str()))?;
        fs::resolve(principal, def, &path, handle, &self.roots)
            .and_then(|f| f.open_read())
            .map(|f| Box::new(f) as Box<dyn Read>)
            .map_err(|e| format!("{handle}: {}", e.detail().as_untrusted_str()))
    }

    fn check_output(&self, principal: &Principal, def: &CommandDef, param: &str, handle: &str) -> Result<(), String> {
        // The recorded call has passed it, and a replay reaches no root of this computer.
        if crate::observe::replay_roots().is_some() {
            return Ok(());
        }
        fs::resolve(principal, def, param, handle, &self.roots)
            .map(|_| ())
            .map_err(|e| e.detail().as_untrusted_str().to_owned())
    }

    fn namespace(&self) -> Uuid {
        self.namespace
    }

    fn open_stage(
        &self,
        view: &dyn StateView,
        record: &RunRecord,
        shared: &BTreeSet<String>,
    ) -> Result<Event, BusError> {
        crate::run_stage::open(view, self.namespace, record, shared)
    }

    fn results(&self, run: &RunRecord) -> Result<RunResults, BusError> {
        let revisions = self.revisions.as_ref().ok_or_else(|| invariant(NO_PROJECT_OPEN))?;
        let (branch, id) = (run_branch(run.run_id()), run.run_id());
        let metas = self.metas()?;
        let last = metas.values().filter(|m| m.branch == branch).max_by_key(|m| m.seq);
        let last = last.ok_or_else(|| invariant("a run has no entry"))?;
        let at = revisions.revision(last.hash)?;
        let (tree, view) = (at.tree.tree(), at.view.as_ref());
        let stage = Uuid::parse(&run_stage(self.namespace, id)).map_err(|_| invariant("the stage of a run"))?;
        let own = crate::run_stage::own_run(view, self.namespace)?.ok_or_else(|| invariant("no run on its branch"))?;
        let results = crate::interop::records::measured(tree, view, &stage)?;
        let checks = crate::gdt::checks_of(view, self.entries.as_ref(), &stage)?;
        Ok(RunResults { checks, results, elements: crate::run_results::elements(tree, view, &own)? })
    }

    fn is_writable(&self) -> bool {
        self.seen.as_ref().is_some_and(|s| s.is_writable())
    }

    fn imported(&self) -> Result<Arc<BTreeSet<Digest>>, BusError> {
        self.seen.as_ref().ok_or_else(|| invariant(NO_PROJECT_OPEN))?.imported()
    }

    fn runs(&self) -> Result<Arc<BTreeMap<Uuid7, RunRecord>>, BusError> {
        let seen = self.seen.as_ref().ok_or_else(|| invariant(NO_PROJECT_OPEN))?;
        seen.note_read()?;
        seen.runs()
    }
}

/// Whether file parameter `param` of `def` takes files with extension `ext`.
fn reads(def: &CommandDef, param: &str, ext: &str) -> bool {
    let of = |v: &CValue, k: &str| match v {
        CValue::Obj(o) => o.get(k).cloned(),
        _ => None,
    };
    let list = of(&def.params_schema, "properties").and_then(|p| of(&p, param)).and_then(|p| of(&p, "x-extensions"));
    matches!(list, Some(CValue::Arr(xs)) if xs.contains(&CValue::Str(ext.to_owned())))
}

/// `fid-run`: the two commands of a run's own branch (`AUTO.RUN.EXEC`) and the batch commands
/// (`AUTO.RUN.BATCH`).
pub(crate) fn runs(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    let project: Arc<dyn RunProject> = Arc::new(Host::new(parts));
    fid_run::bus::register(set, &project)
}

pub(crate) fn host(parts: &ProjectParts) -> Arc<dyn ProgramHost> {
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

/// Where `handle` leads, without looking whether there is a file.
pub(crate) fn place(roots: &Roots, handle: &str) -> Option<PathBuf> {
    let full = match handle.strip_prefix("root:") {
        Some(rest) => {
            let (id, below) = rest.split_once('/').unwrap_or((rest, ""));
            let mut full = roots.get(&fs::RootId::new(id)?)?.path().to_owned();
            // The root itself is no file, but a folder to write into.
            if !below.is_empty() {
                full.extend(fs::FileHandle::parse(handle).ok()?.rel.segments());
            }
            full
        }
        None => Some(PathBuf::from(handle)).filter(|p| p.is_absolute())?,
    };
    Some(real(&full))
}

/// `path` with every link in it followed, as far as it exists: a file yet to be written has a folder.
fn real(path: &std::path::Path) -> PathBuf {
    for known in path.ancestors() {
        if let (Ok(found), Ok(rest)) = (std::fs::canonicalize(known), path.strip_prefix(known)) {
            return if rest.as_os_str().is_empty() { found } else { found.join(rest) };
        }
    }
    path.to_owned()
}
