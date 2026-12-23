//! A project whose state cannot be read (D-134, part 2; `CORE.JRN.CHAIN.VERIFY` REQ-015): its history can still
//! be checked and listed, and every other command that needs the project says what is damaged.

use super::{
    invariant, router_for, ActivityLog, ComposedProject, Composition, LocalBus, NoProjectJournal, NoProjectParts,
    ProjectGuard, ProjectHold, RECORD_STREAM, WORKING_BRANCH,
};
use fid_bus::error::{BusError, Detail, InternalReason};
use fid_bus::handler::{Event, Handler, HandlerCtx, HandlerError};
use fid_journal::verify::{
    list_store, verify_whole_store, ListPage, ListQuery, ReadError, VerifyOptions, VerifyReport,
};
use fid_journal_cmd::{register_history, HistorySource};
use fid_project::Uuid;
use fid_store::Store;
use std::sync::{Arc, OnceLock};

/// The history of a project of which nothing else can be read.
struct OnlyHistory(Arc<Store>);

impl HistorySource for OnlyHistory {
    fn verify(&self, opts: &VerifyOptions) -> Result<VerifyReport, ReadError> {
        verify_whole_store(&self.0, RECORD_STREAM, opts)
    }

    fn list(&self, query: &ListQuery) -> Result<ListPage, ReadError> {
        list_store(&self.0, RECORD_STREAM, query)
    }
}

/// Why the state of a project cannot be read. The journal is looked at when somebody is told.
struct Reason {
    store: Arc<Store>,
    error: BusError,
    told: OnceLock<BusError>,
}

/// The stub of every command that needs the state of the project.
struct Refused(Arc<Reason>);

impl Handler for Refused {
    fn run(
        &self,
        _: &dyn fid_bus::handler::StateView,
        _: &fid_bus::handler::ValidParams,
        _: &HandlerCtx,
    ) -> Result<Vec<Event>, HandlerError> {
        let Reason { store, error, told } = &*self.0;
        Err(HandlerError::Refused(told.get_or_init(|| tell(store, error.clone())).clone()))
    }
}

/// `e`, which came up when the project in `store` was read, with the damage of the journal if it has any: the
/// first entry, how many there are, and what a person can do. Anything else than damage stays as it is.
pub(crate) fn tell(store: &Store, e: BusError) -> BusError {
    if !matches!(e, BusError::Internal(..)) {
        return e;
    }
    let Ok(report) = verify_whole_store(store, RECORD_STREAM, &VerifyOptions::default()) else { return e };
    let Some(damage) = &report.damage else { return e };
    let what = match &report.failure {
        Some(first) => {
            let at = first.seq.map_or_else(|| "a row".to_string(), |seq| format!("entry {seq}"));
            format!("{at} ({}/{}). Damaged entries or rows: {}", first.kind, first.reason, damage.count)
        }
        None => {
            let first = damage.without_payload.first.first().copied().unwrap_or_default();
            format!("the content of entry {first} is not there. Such entries: {}", damage.without_payload.count)
        }
    };
    let text = format!(
        "the project is damaged and its content cannot be read: {what}; entries that depend on them: {}. \
         `fid journal verify-chain` names them. Nothing was changed. The way back is a sound copy of the project",
        damage.dependants.count
    );
    BusError::Internal(InternalReason::InvariantViolated, Detail::new(&text))
}

impl Composition {
    /// The bus of a project that is open for reading and whose state could not be read because of `error`.
    pub(crate) fn unreadable_project(&self, store: Arc<Store>, error: BusError) -> Result<ComposedProject, BusError> {
        let mut set = self.free_sources()?;
        let history: Arc<dyn HistorySource> = Arc::new(OnlyHistory(Arc::clone(&store)));
        register_history(&mut set, &history)?;
        let reason = Arc::new(Reason { store: Arc::clone(&store), error, told: OnceLock::new() });
        for (id, def) in &self.defs {
            if set.get(id).is_err() {
                set.register(def.clone(), Box::new(Refused(Arc::clone(&reason))))?;
            }
        }
        crate::observe::watch(&mut set, &[]);
        let router = router_for(WORKING_BRANCH, None)?;
        let activity = ActivityLog::nowhere(self.manifests);
        let bus = self.bus(set, Arc::new(NoProjectJournal), None, router, activity)?;
        let bus = Arc::new(LocalBus::new(bus, Arc::new(NoProjectParts), None));
        let uuid = Uuid::parse(store.location().uuid()).map_err(|e| invariant(&format!("layout uuid: {e:?}")))?;
        let guard = ProjectGuard {
            bus: Some(Arc::clone(&bus)),
            open: None,
            hold: Some(ProjectHold::ReadOnly(store)),
            opening: None,
            namespace: uuid,
        };
        Ok(ComposedProject { bus, guard })
    }
}
