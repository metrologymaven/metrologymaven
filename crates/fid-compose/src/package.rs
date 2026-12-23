//! `sign.export_package@1`: fitted values of the open project as a package that `fid-verify replay` can calculate again
//! (spec nodes `TRUST.PKG.EXPORT`, `TRUST.REPLAY.VALUE`, D-127).
//!
//! The package says where the values are. What was calculated the verifier reads from the journal in it, which reaches
//! from the points to the last entry of the stream, so that a later value cannot be left out unseen. It has the events
//! of each entry. Who made it, why and with which arguments a verifier does not need, so they stay here.
//!
//! The file gets its name after the entry of the export is in the journal, so the package never holds its own export.

use crate::compose::WORKING_BRANCH;
use crate::interop::{bad, fields, get, root_set, text, who, Fields, Reply, TreeSnapshot};
use crate::reporting::{obj, placed};
use crate::ProjectParts;
use fid_bus::error::{
    BusError, CancelledReason, Detail, InternalReason, NotFoundReason, PolicyReason, PreconditionReason,
};
use fid_bus::handler::{
    CancelToken, Event, EventType, ExecCaps, Handler, HandlerCtx, HandlerError, HandlerOutcome, HandlerSet, StateView,
    ValidParams,
};
use fid_bus::policy::fs::{self, Roots};
use fid_canon::CValue::{self, Arr, Bool, Obj, Str};
use fid_fit_cmd::FEATURE_FITTED;
use fid_geo_cmd::given::POINT_SET_CREATED;
use fid_io_reg::RootId;
use fid_journal::entry::{Field, HeaderBody};
use fid_journal::undo::{UndoEntry, UndoTree};
use fid_journal::{Journal, VerifiedEntry, NO_KERNEL_MANIFEST};
use fid_pkg::content::export::{command_defs, EXPORTED};
use fid_pkg::content::jseg::{AnchorBytes, EntryPosition, JournalRead, SourceEntry};
use fid_pkg::content::values::{assemble, About, ValueRef};
use fid_pkg::PkgError;
use fid_project::Uuid;
use fid_registry::CommandDef;
use fid_report_out::ExportSink;
use fid_store::Store;
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

struct Host {
    def: CommandDef,
    roots: Arc<Roots>,
    tree: Option<TreeSnapshot>,
    scan: Option<Arc<crate::scan::Host>>,
    version: Arc<str>,
}

fn own(d: fid_canon::Digest) -> Digest {
    Digest::from_bytes(d.0)
}

fn refused(why: impl std::fmt::Display) -> BusError {
    BusError::Precondition(PreconditionReason::False, Detail::new(&why.to_string()))
}

fn storage(why: impl std::fmt::Display) -> BusError {
    BusError::Internal(InternalReason::Storage, Detail::new(&why.to_string()))
}

/// A fitted value in the journal.
struct Fitted {
    entry: Digest,
    stage: String,
    digest: String,
    /// The element whose points were fitted.
    points: String,
    kernel: Digest,
}

/// Where things are in the journal. The entries are read again when the package is made.
struct Places<'a> {
    store: &'a Store,
    cancel: &'a CancelToken,
    at: BTreeMap<Digest, EntryPosition>,
    sessions: Vec<u64>,
    fitted: BTreeMap<String, Vec<Fitted>>,
    points: BTreeMap<String, Vec<Digest>>,
    /// The newest entry that changes the project.
    last: Option<Digest>,
    tree: UndoTree,
}

impl<'a> Places<'a> {
    fn new(store: &'a Store, cancel: &'a CancelToken) -> Result<Places<'a>, BusError> {
        let newest = crate::compose::newest_state(store)?;
        crate::observe::journal_read(|| Ok(newest.clone()))?;
        let mut p = Places {
            store,
            cancel,
            at: BTreeMap::new(),
            sessions: Vec::new(),
            fitted: BTreeMap::new(),
            points: BTreeMap::new(),
            last: None,
            tree: UndoTree::new(),
        };
        let read = Journal::visit_verified_store(store, crate::RECORD_STREAM, |e| {
            if cancel.is_cancelled() {
                return Err(BusError::Cancelled(CancelledReason::Requested, Detail::new("while the journal was read")));
            }
            // Only the way to a head is asked for, so what may be undone does not matter here.
            p.tree.apply(&UndoEntry::from_header(e.header(), |_, _| true)).map_err(storage)?;
            p.note(&e);
            Ok(())
        });
        read.map_err(storage)??;
        // The entry of the export names the newest one as it was before the reading.
        if p.last.map(|d| d.as_str().to_owned()) != newest {
            crate::observe::journal_moved()?;
        }
        Ok(p)
    }

    /// The entries that lead to what a session on `branch` sees. One that has no step of its own yet sees the working
    /// branch.
    fn way_to(&self, branch: Option<&str>) -> Result<BTreeSet<Digest>, BusError> {
        let head = branch.and_then(|b| self.tree.head(b)).or_else(|| self.tree.head(WORKING_BRANCH));
        let way = head.map_or(Ok(Vec::new()), |head| self.tree.path(&head));
        Ok(way.map_err(storage)?.into_iter().collect())
    }

    fn note(&mut self, e: &VerifiedEntry) {
        let h = e.header();
        let hash = own(h.hash);
        if matches!(h.body, HeaderBody::Command(_) | HeaderBody::HeadMove(_)) {
            self.last = Some(hash);
        }
        self.at.insert(hash, EntryPosition { stream: h.stream.clone(), branch: h.branch.clone(), seq: h.seq });
        if matches!(h.body, HeaderBody::SessionHeader(_)) {
            self.sessions.push(h.seq);
        }
        let Some(Arr(events)) = e.payload().values.get(&Field::Events) else { return };
        for event in events {
            let Obj(event) = event else { continue };
            let (Some(Str(kind)), Some(Obj(body))) = (event.get("type"), event.get("body")) else { continue };
            let Ok(id) = text(body, "id") else { continue };
            if kind == POINT_SET_CREATED {
                self.points.entry(id.to_owned()).or_default().push(hash);
            } else if kind == FEATURE_FITTED {
                let input = |v: &CValue| {
                    Some(text(fields(get(fields(v).ok()?, "input").ok()?).ok()?, "element").ok()?.to_owned())
                };
                let (Ok(stage), Ok(digest), Some(points)) =
                    (text(body, "stage"), text(body, "digest"), body.get("value").and_then(input))
                else {
                    continue;
                };
                self.fitted.entry(id.to_owned()).or_default().push(Fitted {
                    entry: hash,
                    stage: stage.to_owned(),
                    digest: digest.to_owned(),
                    points,
                    kernel: own(h.manifests.attested_or_none()),
                });
            }
        }
    }
}

impl JournalRead for Places<'_> {
    fn position(&self, entry: &Digest) -> Result<Option<EntryPosition>, PkgError> {
        Ok(self.at.get(entry).cloned())
    }

    /// The checkpoints of a project are not packaged yet; the segment then starts at a session.
    fn checkpoint_at_or_before(&self, _: &str, _: u64) -> Result<Option<AnchorBytes>, PkgError> {
        Ok(None)
    }

    fn session_header_at_or_before(&self, _: &str, seq: u64) -> Result<Option<u64>, PkgError> {
        Ok(self.sessions.iter().rev().find(|s| **s <= seq).copied())
    }

    fn read_range(
        &self,
        stream: &str,
        first: u64,
        last: u64,
        each: &mut dyn FnMut(SourceEntry) -> Result<(), PkgError>,
    ) -> Result<(), PkgError> {
        /// Why the reading ends before the end of the journal.
        enum End {
            Last,
            Refused(PkgError),
        }
        let read = Journal::visit_verified_store(self.store, stream, |e| {
            if self.cancel.is_cancelled() {
                return Err(End::Refused(PkgError::Io(CANCELLED.to_owned())));
            }
            let seq = e.header().seq;
            if seq > last {
                return Err(End::Last);
            }
            if seq < first {
                return Ok(());
            }
            let withheld = e.payload().values.keys().filter(|f| **f != Field::Events);
            each(SourceEntry {
                redacted: withheld.map(|f| f.as_str().to_owned()).collect(),
                header: e.header().to_value(),
                payload: Some(e.payload().to_value()),
            })
            .map_err(End::Refused)
        });
        match read.map_err(|e| PkgError::Io(e.to_string()))? {
            Ok(()) | Err(End::Last) => Ok(()),
            Err(End::Refused(why)) => Err(why),
        }
    }
}

const CANCELLED: &str = "cancelled while the journal was read";

/// A refusal of the package in the words of a person.
fn package_refused(e: &PkgError) -> BusError {
    match e {
        PkgError::Io(why) => storage(why),
        PkgError::SegmentSplit(_) => {
            refused("pkg.segment_split: the values, their points and the last step are in different journals")
        }
        e => refused(format!("{}: {e}", e.code())),
    }
}

impl Host {
    fn values(
        &self,
        view: &dyn StateView,
        args: &Fields,
        places: &Places<'_>,
        way: &BTreeSet<Digest>,
    ) -> Result<(Vec<ValueRef>, Digest), BusError> {
        let tree = self.tree.as_ref().ok_or_else(|| bad("no project tree"))?(view)?;
        let tree = tree.tree();
        let stage = tree.active_stage();
        let Arr(elements) = get(args, "elements")? else { return Err(bad("expected a list in elements")) };
        let mut kernels = BTreeSet::new();
        let mut values = Vec::with_capacity(elements.len());
        for id in elements {
            let Str(id) = id else { return Err(bad("expected text in elements")) };
            let element = Uuid::parse(id).ok().and_then(|id| tree.element(&id)).ok_or_else(|| {
                BusError::NotFound(NotFoundReason::UnknownEntity, Detail::new(&format!("there is no element {id}")))
            })?;
            let now = element.slots().get(&stage).and_then(|s| s.digest);
            let made = places.fitted.get(id).map(Vec::as_slice).unwrap_or_default();
            let found = now.and_then(|now| {
                made.iter()
                    .filter(|f| way.contains(&f.entry))
                    .rfind(|f| f.stage == stage.to_string() && f.digest == now.as_str())
            });
            let Some(found) = found else {
                return Err(refused(format!(
                    "pkg.no_fitted_value: element {id} has no value in the active stage that a fit made. Name a fitted \
                     feature; constructed and imported ones cannot be exported yet"
                )));
            };
            let made = places.points.get(&found.points).map(Vec::as_slice).unwrap_or_default();
            let Some(input) = made.iter().rfind(|entry| way.contains(entry)) else {
                return Err(refused(format!(
                    "pkg.points_missing: the points of element {id} are not in the journal but in a file or a scan, which \
                     cannot be exported yet"
                )));
            };
            kernels.insert(found.kernel);
            values.push(ValueRef {
                element: id.clone(),
                stage: found.stage.clone(),
                entry: found.entry,
                digest: Digest::parse(&found.digest).map_err(|e| storage(format!("{e:?}")))?,
                input: *input,
            });
        }
        let mut kernels = kernels.into_iter();
        match (kernels.next(), kernels.next()) {
            (Some(kernel), None) => Ok((values, kernel)),
            _ => Err(refused(
                "pkg.mixed_kernels: different versions of the calculation program made these values. Export them apart",
            )),
        }
    }

    fn run(&self, view: &dyn StateView, ctx: &HandlerCtx, args: &Fields, dry: bool) -> Reply {
        let given = text(args, "root")?;
        let id = given.trim_start_matches("root:").trim_start_matches('/');
        let name = text(args, "name")?;
        // The policy of the bus: the folder is approved for exports, takes this kind of file and does not have it yet.
        // The recorded call has passed it, and a replay reaches no root of this computer.
        if crate::observe::replay_roots().is_none() {
            match fs::resolve(ctx.principal(), &self.def, "root", &format!("root:{id}/{name}"), &self.roots) {
                Err(BusError::Policy(PolicyReason::WouldOverwrite, _)) => {
                    return Err(refused(format!("pkg.exists: there is already a file {name} in the folder {id}")))
                }
                checked => drop(checked?),
            }
        }
        let store = self.scan.as_ref().ok_or_else(|| bad("no project store"))?.store();
        let places = Places::new(store, ctx.cancel())?;
        let (values, kernel) = self.values(view, args, &places, &places.way_to(ctx.commit_branch())?)?;
        let last = places.last.ok_or_else(|| refused("the journal is empty"))?;
        // The reserved digest of nothing, as for the kernel: the journal does not name a profile yet.
        let about = About {
            created_by: format!("fid {}", crate::observe::program_version(&self.version)),
            profile_digest: own(NO_KERNEL_MANIFEST),
            kernel_manifest_digest: kernel,
        };
        let (package, entries) = assemble(&places, &values, last, &about).map_err(|e| package_refused(&e))?;

        let roots = root_set(&self.roots)?;
        let local: BTreeSet<RootId> = match crate::observe::replay_roots() {
            Some(folders) => folders.keys().filter_map(|id| RootId::new(id)).collect(),
            None => self.roots.iter().filter_map(|r| RootId::new(r.id().as_str())).collect(),
        };
        let sink = ExportSink::new(&roots, &local);
        let root = format!("root://{id}");
        let dry = dry || args.get("preview") == Some(&Bool(true));
        let file = if dry {
            None
        } else {
            Some(sink.prepare(who(ctx), &root, name, &package.container, false).map_err(refused)?)
        };
        let receipt = match &file {
            Some(f) => f.receipt().clone(),
            None => sink.check(who(ctx), &root, name, &package.container, false).map_err(refused)?,
        };
        let statement = own(fid_canon::digest_bytes(&package.statement_bytes));
        let number = |n: usize| CValue::Num(n as f64);
        let result = obj([
            ("bytes", number(package.container.len())),
            ("dry_run", Bool(dry)),
            ("entries", number(entries)),
            ("name", Str(name.to_owned())),
            ("sha256", Str(receipt.sha256.as_str().to_owned())),
            ("statement", Str(statement.as_str().to_owned())),
            ("values", number(values.len())),
        ]);
        let Some(file) = file else { return Ok(HandlerOutcome::with_result(vec![], Some(result))) };
        let body = obj([
            ("elements", get(args, "elements")?.clone()),
            ("file", receipt.to_value()),
            ("last", Str(last.as_str().to_owned())),
            ("statement", Str(statement.as_str().to_owned())),
        ]);
        let event = Event::new(EventType::new(EXPORTED)?, body);
        let mut outcome = HandlerOutcome::with_result(vec![event], Some(result));
        outcome.prepared.push(placed(file, |f| f.place().map(drop)));
        Ok(outcome)
    }
}

impl Handler for Host {
    /// A preview changes nothing, so the journal gets no entry for it.
    fn unchanged(&self, result: &CValue) -> bool {
        matches!(result, Obj(o) if o.get("dry_run") == Some(&Bool(true)))
    }
    fn run(&self, _: &dyn StateView, _: &ValidParams, _: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        Err(HandlerError::Refused(bad("an export requires the extended bus")))
    }
    fn run_extended(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
        caps: &ExecCaps<'_, '_>,
    ) -> Result<HandlerOutcome, HandlerError> {
        if ctx.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        let cancelled =
            |e| if ctx.cancel().is_cancelled() { HandlerError::Cancelled } else { HandlerError::Refused(e) };
        Host::run(self, view, ctx, fields(params.value())?, caps.dry_run()).map_err(cancelled)
    }
}

pub(crate) fn register(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    let defs = command_defs()
        .map_err(|e| BusError::Internal(InternalReason::InvariantViolated, Detail::new(&e.to_string())))?;
    for def in defs {
        let host = Host {
            def: def.clone(),
            roots: Arc::clone(&parts.free.roots),
            tree: parts.tree.clone(),
            scan: parts.scan.clone(),
            version: Arc::clone(&parts.free.version),
        };
        set.register(def, Box::new(host))?;
    }
    Ok(())
}
