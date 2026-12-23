//! The settings and privacy commands on the bus (spec nodes `CORE.STO.SET` and `CORE.STO.PRIV`).
//!
//! **Two journals.** A change for one project is an entry of that project, and the project keeps
//! the value ([`Values`]). A change for the user or the computer, and the telemetry consent, are
//! entries of the user's own journal (REQ-CORE.STO.SET-008): [`goes_to_the_user`] says which, and
//! the port of the host sends those calls to that journal, which it opens for one call. On it a
//! [`FileHook`] brings the settings file up to the entry once that is committed. On any other
//! journal such a change is refused, because nothing there would write the file.
//!
//! **Who.** The checks are those of the bus and of `fid_store::settings`: an agent changes project
//! values only, an administrator setting and the consent take a person.
//!
//! The Activity Log is not recorded by this program, so what a read did not use is in its answer:
//! `ignored` of `settings.list_values@1`.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use fid_bus::error::{BusError, Detail, InternalReason, PolicyReason, PreconditionReason, ValidationReason};
use fid_bus::handler::{
    Event, EventType, ExecCaps, Handler, HandlerCtx, HandlerError, HandlerOutcome, HandlerSet, SettingKey, StateView,
    ValidParams,
};
use fid_bus::pipeline::{CommitHook, CommitRecord, StagedFold, Watch};
use fid_bus::policy::fs::{Folders, LIMIT_KEY, OWN_FOLDERS_KEY, ROOTS_KEY};
use fid_bus::principal::Principal;
use fid_bus::PrincipalKind;
use fid_bus_api::{BusCall, PortKind};
use fid_canon::CValue;
use fid_cli::units::Units;
use fid_journal::{Field, Journal};
use fid_num::fmt::Unit;
use fid_registry::Surface;
use fid_store::privacy::{
    self, NoopTelemetry, PrivacyCtx, SetTelemetryConsentParams, ShowPrivacyParams, TelemetryController,
    TelemetryDescription, REASON_NOT_JOURNALED, REASON_UNCONFIRMED, REASON_WITHDRAWN, SET_TELEMETRY_CONSENT,
    SHOW_PRIVACY, TELEMETRY_CONSENT_KEY,
};
use fid_store::settings::{
    self, encode_record, list_to_value, list_values, plan_change, ActivityLog, Caller, ChangeEntry, FileStore,
    JournalTarget, ListValuesParams, ListedValue, ProjectScope, ProjectValues, Scope, SettingWarning, SettingsCtx,
    SettingsError, SettingsJournal, SettingsRegistry, Source, WarningReason, LIST_VALUES, RESET_VALUE, SET_ADMIN_VALUE,
    SET_VALUE,
};
use fid_store::{OpenMode, Store};

use crate::compose::{host_time, invariant, RECORD_STREAM, WORKING_BRANCH};
use crate::lifecycle::{Open, Warnings};
use crate::managed::Administrator;
use crate::sources::{FreeParts, ProjectParts};

/// The events of a changed setting; they have the names of their commands.
pub(crate) const EVENTS: [&str; 4] = [SET_VALUE, RESET_VALUE, SET_ADMIN_VALUE, SET_TELEMETRY_CONSENT];

/// Why there is no consent when the machine settings are not used.
const REASON_LOCKS_UNKNOWN: &str = "machine_settings_not_used";

/// The settings files of the user and of the computer.
#[derive(Debug, Clone)]
pub struct SettingsFiles {
    user: FileStore,
    machine: FileStore,
    /// The folder of the user's journal, where there is one.
    journal: Option<std::path::PathBuf>,
    /// Whether these are the files of this process's computer, so that its administrator decides.
    of_computer: bool,
}

/// The last journaled value of each setting of the user or the computer; `None` for a reset.
type Journaled = BTreeMap<(Scope, String), Option<CValue>>;

impl SettingsFiles {
    /// The files at these paths. Only the program that owns the process may name them. The machine file is
    /// read without the owner check and without locks: a program for people takes the files of
    /// [`InProcessHost::for_process`](crate::InProcessHost::for_process).
    pub fn new(user: std::path::PathBuf, machine: std::path::PathBuf) -> Result<SettingsFiles, BusError> {
        let store = |scope, path| FileStore::new(scope, path).map_err(refusal);
        let (user, machine) = (store(Scope::User, user)?, store(Scope::Machine, machine)?);
        Ok(SettingsFiles { user, machine, journal: None, of_computer: false })
    }

    /// Those of the user, and what the administrator of the computer says.
    pub(crate) fn of_computer(
        user: Option<std::path::PathBuf>,
        computer: &Administrator,
    ) -> Result<SettingsFiles, BusError> {
        // An empty path is read as a missing file, and nothing can be written there.
        let user = FileStore::new(Scope::User, user.unwrap_or_default()).map_err(refusal)?;
        let user = user.with_managed(computer.machine.all_managed().clone());
        Ok(SettingsFiles { user, machine: computer.machine.clone(), journal: None, of_computer: true })
    }

    pub(crate) fn with_journal(mut self, folder: Option<std::path::PathBuf>) -> SettingsFiles {
        self.journal = folder;
        self
    }

    pub(crate) fn user_path(&self) -> &std::path::Path {
        self.user.path()
    }

    /// The folders as they are now, for a change of the user's list. What the administrator says is read again:
    /// a session can be older than the machine file. An `agent` is not told why that file is not used.
    pub(crate) fn folders(&self, agent: bool) -> Result<Folders, BusError> {
        let refused = |why: &dyn fmt::Display| {
            let why = format!("no folder can be allowed or removed: {why}");
            BusError::Policy(PolicyReason::BadRoot, Detail::new(&why))
        };
        let now = if self.of_computer { Some(Administrator::read().map_err(|e| refused(&e))?) } else { None };
        let machine = now.as_ref().map_or(&self.machine, |computer| &computer.machine);
        if machine.managed(OWN_FOLDERS_KEY).is_some() {
            return Err(refusal(settings::locked(OWN_FOLDERS_KEY)));
        }
        if agent && machine.refusal().is_some() {
            return Err(refused(&crate::managed::FOR_AN_AGENT));
        }
        let folders = match &now {
            Some(computer) => computer.folders(&self.user),
            None => crate::folders::read(&self.user, machine),
        };
        folders.map_err(|why| refused(&why))
    }

    /// What the user's journal says. The file is written after the entry, so a change that was cut
    /// off in between is in the journal only; and a person may edit the file.
    fn journaled(&self) -> Result<Journaled, BusError> {
        let mut last = Journaled::new();
        let Some(folder) = self.journal.as_deref() else { return Ok(last) };
        let unread = |e: &dyn fmt::Display| {
            BusError::Internal(InternalReason::Storage, Detail::new(&format!("the user's journal: {e}")))
        };
        if !folder.join(fid_store::layout::FORMAT_FILE).try_exists().map_err(|e| unread(&e))? {
            return Ok(last);
        }
        let store = Store::open(folder, OpenMode::Read).map_err(|e| unread(&e))?;
        let read = Journal::visit_verified_store(&store, RECORD_STREAM, |e| -> Result<(), BusError> {
            let Some(CValue::Arr(events)) = e.payload().values.get(&Field::Events) else { return Ok(()) };
            for event in events {
                let event = Event::from_value(event.clone())?;
                let kind = event.type_id().as_str();
                if crate::folders::is_write(kind) {
                    let list = crate::folders::Change::of_entry(kind, event.body())?.list;
                    last.insert((Scope::User, OWN_FOLDERS_KEY.to_string()), Some(list));
                } else if EVENTS.contains(&kind) {
                    let entry = committed(kind, event.body())?;
                    last.insert((entry.scope(), entry.key().to_string()), entry.value().cloned());
                }
            }
            Ok(())
        });
        read.map_err(|e| unread(&e))??;
        Ok(last)
    }

    /// What a reader of a setting outside a project reads from.
    pub fn sources(&self) -> settings::Sources<'_> {
        settings::Sources { project: None, user: &self.user, machine: &self.machine }
    }

    /// Where the results catalog is. With a setting that names no file, or that cannot be read, nobody
    /// knows, and the commands of the catalog refuse: it is not kept somewhere else.
    pub(crate) fn catalog_path(&self) -> Result<std::path::PathBuf, String> {
        let key = fid_catalog::CATALOG_PATH_KEY;
        let (path, warnings) = fid_catalog::configured_catalog_path(&self.sources()).map_err(|e| e.to_string())?;
        // Only the user's file may name the place, and after a policy it does not matter.
        let lost = warnings.iter().find(|w| match w.key.as_deref() {
            Some(k) => k == key && w.scope == Scope::User,
            None => w.scope == Scope::User && w.reason == WarningReason::Unreadable,
        });
        match lost {
            Some(w) if self.machine.managed(key).is_none() => Err(format!(
                "the setting {key} in the settings file of the user cannot be used ({}); repair the file or reset \
                 the setting",
                w.reason.code()
            )),
            _ => Ok(path),
        }
    }

    /// The units in which this user reads results (`I18N.UNITS.PREF`), and why one of their settings is
    /// not used.
    pub(crate) fn display_units(&self) -> Result<(Units, Vec<String>), String> {
        let registry = SettingsRegistry::build(&fid_view_defs::unit_settings())
            .map_err(|_| "the settings of the units do not build".to_string())?;
        let (values, warnings) = settings::resolve(&registry, &self.sources(), |_| true);
        let mut units = Units::default();
        for v in values {
            match (v.key.as_str(), &v.value) {
                ("units.length", CValue::Str(u)) if u == "in" => units.length = Unit::In,
                ("units.angle", CValue::Str(u)) if u == "rad" => units.angle = Unit::Rad,
                _ => {}
            }
        }
        let shown =
            format!("lengths are shown in `{}` and angles in `{}`", units.length.symbol(), units.angle.symbol());
        let said = warnings.iter().filter_map(|w| match (&w.key, w.scope, w.reason) {
            // The registry here knows these two only, so the key of another setting is no news.
            (Some(key), scope, why) if why != WarningReason::UnknownKey => {
                Some(format!("the setting {key} of the {scope} is not used ({}); {shown}", why.code()))
            }
            // Why the machine file is not used is said elsewhere.
            (None, Scope::User, WarningReason::Unreadable) => {
                Some(format!("the settings file of the user cannot be read; {shown}"))
            }
            _ => None,
        });
        Ok((units, said.collect()))
    }

    fn apply(&self, entry: &ChangeEntry) -> Result<(), SettingsError> {
        match entry.scope() {
            Scope::Project => Ok(()),
            Scope::User => self.user.apply(entry),
            Scope::Machine => self.machine.apply(entry),
        }
    }
}

/// What the handlers get from the composition.
#[derive(Debug, Clone, Default)]
pub(crate) struct Parts {
    pub files: Option<Arc<SettingsFiles>>,
    /// The surface of the session's port.
    pub port: Option<PortKind>,
    /// Whether the journal is the user's own.
    pub user_journal: bool,
}

fn refusal(e: SettingsError) -> BusError {
    let (code, reason) = e.bus_code();
    BusError::from_wire(code, reason, &e.to_string()).unwrap_or_else(|| invariant(&e.to_string()))
}

/// Whether a call changes what belongs to the user or the computer and is made by someone who may
/// ask for that. Everything else stays on the project's bus, which refuses what is not allowed.
pub(crate) fn goes_to_the_user(call: &BusCall, who: PrincipalKind) -> bool {
    let scope = match &call.params {
        CValue::Obj(o) => o.get("scope"),
        _ => None,
    };
    match call.command.as_str() {
        SET_VALUE | RESET_VALUE => {
            who != PrincipalKind::Agent && matches!(scope, Some(CValue::Str(s)) if s == "user" || s == "machine")
        }
        SET_ADMIN_VALUE | SET_TELEMETRY_CONSENT => who == PrincipalKind::Human,
        // The folders of the user are for everybody whom the user lets work here (D-131).
        command if crate::folders::is_write(command) => true,
        _ => false,
    }
}

// ------------------------------------------------------------------ project values

/// The value a project holds for each key, after the changes that lead to its head.
pub(crate) type Values = BTreeMap<String, CValue>;

/// The committed change in the body of one of [`EVENTS`].
fn committed(kind: &str, body: &CValue) -> Result<ChangeEntry, BusError> {
    let entry = ChangeEntry::from_value(body).map_err(|e| invariant(&format!("{kind}: {e}")))?;
    if entry.command() == kind {
        Ok(entry)
    } else {
        Err(invariant(&format!("{kind}: an entry of {}", entry.command())))
    }
}

/// Applies a committed event to the values of the project. One for the user or the computer is not
/// about the project.
pub(crate) fn fold(values: &mut Values, kind: &str, body: &CValue) -> Result<(), BusError> {
    let entry = committed(kind, body)?;
    if entry.scope() == Scope::Project {
        match entry.value() {
            Some(v) => values.insert(entry.key().to_string(), v.clone()),
            None => values.remove(entry.key()),
        };
    }
    Ok(())
}

struct ViewValues<'a>(&'a dyn StateView);

impl ProjectValues for ViewValues<'_> {
    fn working_branch(&self) -> &str {
        WORKING_BRANCH
    }

    fn record(&self, key: &str) -> Result<Option<Vec<u8>>, String> {
        let key = SettingKey::new(key).map_err(|e| e.to_string())?;
        match self.0.setting(&key) {
            None => Ok(None),
            Some(v) => encode_record(Some(&v)).map(Some).map_err(|e| e.to_string()),
        }
    }
}

// ------------------------------------------------------------------ handlers

/// An agent, or whoever acts for one, is not told where the folders of the user are: a path often
/// holds the name of a person. It works with `root:` handles.
pub(crate) fn sees_no_paths(who: &Principal) -> bool {
    who.kind() == PrincipalKind::Agent || who.on_behalf_of().is_some_and(|p| p.kind == PrincipalKind::Agent)
}

/// Replaces the folders in a row: an approved folder by its name, what it is for and whether it is
/// there; the place of the results catalog by whether one is set. Why a file is not used can name where
/// a link leads.
fn without_paths(row: &mut ListedValue) {
    let text = |s: &str| CValue::Str(s.to_string());
    row.locked_by = None;
    for detail in row.ignored.iter_mut().flatten().filter_map(|i| i.detail.as_mut()) {
        crate::managed::FOR_AN_AGENT.clone_into(detail);
    }
    if row.key == ROOTS_KEY || row.key == OWN_FOLDERS_KEY {
        let CValue::Arr(roots) = &mut row.value.0 else { return };
        for root in roots {
            let CValue::Obj(o) = root else { continue };
            let there = match o.remove("path") {
                Some(CValue::Str(path)) => std::path::Path::new(&path).is_dir(),
                _ => false,
            };
            o.insert("usable".to_string(), CValue::Bool(there));
        }
    } else if row.key == LIMIT_KEY && matches!(&row.value.0, CValue::Arr(folders) if !folders.is_empty()) {
        row.value.0 = text("(set; the folders are not shown to an agent)");
    } else if row.key == fid_catalog::CATALOG_PATH_KEY && row.source_scope != Source::Default {
        row.value.0 = text("(set; the folder is not shown to an agent)");
    }
}

/// The bus appends the entry, so nothing may come here.
struct BusCommits;

impl SettingsJournal for BusCommits {
    fn commit(&self, _: &JournalTarget, _: &ChangeEntry) -> Result<(), String> {
        Err("the bus appends the entry".to_string())
    }
}

/// See the module documentation.
struct InTheAnswer;

impl ActivityLog for InTheAnswer {
    fn warn(&self, _: &SettingWarning) {}
}

struct Command {
    id: String,
    parts: Parts,
    registry: Arc<SettingsRegistry>,
    /// Whether a project is open, and for writing.
    project: Option<bool>,
}

impl Command {
    fn caller(&self, ctx: &HandlerCtx) -> Result<Caller, BusError> {
        // The window of the app only claims a person, and has the rights of a script (D-072).
        let kind = match ctx.principal().rights() {
            PrincipalKind::Human => settings::PrincipalKind::Human,
            PrincipalKind::Agent => settings::PrincipalKind::Agent,
            PrincipalKind::Script => settings::PrincipalKind::Script,
            other => {
                let d = format!("a {} principal has no settings", other.as_str());
                return Err(BusError::Policy(PolicyReason::ClassForbidden, Detail::new(&d)));
            }
        };
        let surface = match self.parts.port {
            Some(PortKind::Cli) => Surface::Cli,
            Some(PortKind::Mcp) => Surface::Mcp,
            Some(PortKind::Python) => Surface::Python,
            Some(PortKind::Gui) => Surface::Gui,
            // A host that does not say what it is may not do what only the command line and the
            // desktop may.
            Some(PortKind::Control) | None => Surface::Control,
        };
        Ok(Caller { kind, surface })
    }

    fn answer(
        &self,
        view: &dyn StateView,
        params: &CValue,
        ctx: &HandlerCtx,
        dry_run: bool,
    ) -> Result<(Vec<Event>, CValue), BusError> {
        let files = self.parts.files.as_deref().ok_or_else(|| {
            let d = "this session was started without the settings files of the user and the computer";
            BusError::Precondition(PreconditionReason::False, Detail::new(d))
        })?;
        let caller = self.caller(ctx)?;
        let who = ctx.principal();
        let command = self.id.as_str();
        let (entry, result) = if [SHOW_PRIVACY, SET_TELEMETRY_CONSENT].contains(&command) {
            let description = TelemetryDescription::shipped().map_err(refusal)?;
            let now = host_time().utc;
            let ctx = PrivacyCtx {
                caller,
                user: &files.user,
                journal: &BusCommits,
                log: &InTheAnswer,
                description: &description,
                telemetry: &NoopTelemetry,
                now: &now,
            };
            if command == SHOW_PRIVACY {
                let params = ShowPrivacyParams::from_value(params).map_err(refusal)?;
                let mut shown = privacy::show_privacy(&ctx, params).map_err(refusal)?;
                if files.machine.locks_unknown().is_some() {
                    // The administrator may have switched it off.
                    shown.consent = false;
                    shown.reason = Some(REASON_LOCKS_UNKNOWN.to_string());
                } else if shown.consent {
                    // Only a person gives consent, and then there is an entry. Off, when in doubt: the
                    // file alone could be the work of any program, or older than a withdrawal.
                    let key = (Scope::User, TELEMETRY_CONSENT_KEY.to_string());
                    let field = |v: &CValue, k: &str| match v {
                        CValue::Obj(o) => o.get(k).cloned(),
                        _ => None,
                    };
                    let doubt = match files.journaled().map(|mut last| last.remove(&key).flatten()) {
                        Err(_) => Some(REASON_UNCONFIRMED),
                        Ok(said) if said.is_some() && said == files.user.stored(TELEMETRY_CONSENT_KEY) => None,
                        Ok(Some(said)) if field(&said, "consent") == Some(CValue::Bool(false)) => {
                            let text = |k| match field(&said, k) {
                                Some(CValue::Str(s)) => Some(s),
                                _ => None,
                            };
                            shown.changed_at = text("changed_at");
                            shown.changed_by_kind = text("changed_by_kind");
                            Some(REASON_WITHDRAWN)
                        }
                        Ok(_) => Some(REASON_NOT_JOURNALED),
                    };
                    shown.consent = doubt.is_none();
                    shown.reason = doubt.map(str::to_string);
                }
                return Ok((Vec::new(), shown.to_value()));
            }
            let params = SetTelemetryConsentParams::from_value(params).map_err(refusal)?;
            let (entry, result) = privacy::plan_telemetry_consent(&ctx, params).map_err(refusal)?;
            (entry, result.to_value())
        } else {
            let values = ViewValues(view);
            // The bus sends an agent to a branch of its own and does not say here which one. The
            // library wants to see that it is one; the entry's header has its name.
            let agent = caller.is_agent();
            let branch = if agent { "agent/session/1" } else { WORKING_BRANCH }.to_string();
            let project = self.project.map(|writable| ProjectScope { values: &values, branch, writable });
            let ctx = SettingsCtx {
                registry: &self.registry,
                caller,
                project,
                user: &files.user,
                machine: &files.machine,
                journal: &BusCommits,
                log: &InTheAnswer,
            };
            if command == LIST_VALUES {
                let params = ListValuesParams::from_value(params).map_err(refusal)?;
                let mut rows = list_values(&ctx, params).map_err(refusal)?;
                // Without its journal a setting is still the one in the file.
                let last = files.journaled();
                for row in &mut rows {
                    let differs = |scope: Scope, file: &FileStore| {
                        let said = last.as_ref().ok().and_then(|l| l.get(&(scope, row.key.clone())));
                        said.is_some_and(|v| *v != file.stored(&row.key))
                    };
                    let kept = matches!(row.source_scope, Source::User | Source::Machine);
                    row.journal = if differs(Scope::User, &files.user) || differs(Scope::Machine, &files.machine) {
                        Some("differs".to_string())
                    } else {
                        (kept && last.is_err()).then(|| "unreadable".to_string())
                    };
                }
                if sees_no_paths(who) {
                    rows.iter_mut().for_each(without_paths);
                }
                return Ok((Vec::new(), list_to_value(&rows)));
            }
            // Before the answer that tells an administrator what to write.
            if let CValue::Obj(o) = params {
                if let (Some(CValue::Str(key)), Some(value)) = (o.get("key"), o.get("value")) {
                    let rule = self.registry.get(key).is_some_and(|d| d.admin());
                    if rule
                        && settings::validate_value(self.registry.get(key).map_or(&CValue::Null, |d| d.schema()), value)
                            .is_ok()
                    {
                        crate::managed::further(key, value).map_err(|why| {
                            let d = format!("validation: the value of {key} is not valid: {why}");
                            BusError::Validation(ValidationReason::Schema, Detail::new(&d))
                        })?;
                    }
                }
            }
            plan_change(&ctx, command, params).map_err(refusal)?
        };
        // What the schema of the setting cannot say; the catalog would refuse it at the next start.
        if let (fid_catalog::CATALOG_PATH_KEY, Some(place)) = (entry.key(), entry.value()) {
            fid_catalog::catalog_location(place, std::env::consts::OS, |k| std::env::var_os(k))
                .map_err(|e| BusError::Validation(ValidationReason::Schema, Detail::new(&e.to_string())))?;
        }
        if entry.scope() != Scope::Project && !self.parts.user_journal && !dry_run {
            let d = "scope_not_writable: this session has no journal for the settings of the user and the computer";
            return Err(BusError::Precondition(PreconditionReason::CapabilityMissing, Detail::new(d)));
        }
        let mut body = entry.to_value();
        if let CValue::Obj(o) = &mut body {
            o.remove("branch");
        }
        Ok((vec![Event::new(EventType::new(command)?, body)], result))
    }
}

impl Handler for Command {
    fn run(&self, view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        Ok(self.answer(view, params.value(), ctx, false)?.0)
    }

    fn run_extended(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
        caps: &ExecCaps<'_, '_>,
    ) -> Result<HandlerOutcome, HandlerError> {
        let (events, result) = self.answer(view, params.value(), ctx, caps.dry_run())?;
        Ok(HandlerOutcome::with_result(events, Some(result)))
    }
}

fn register(set: &mut HandlerSet, parts: &FreeParts, project: Option<bool>) -> Result<(), BusError> {
    let bad = |e: &dyn fmt::Display| invariant(&format!("settings: {e}"));
    let catalogue = fid_registry_build::workspace_catalogue().map_err(|e| bad(&e))?;
    let registry = Arc::new(fid_registry_build::workspace_settings(&catalogue).map_err(|e| bad(&e))?);
    for declared in settings::declarations().into_iter().chain(privacy::declarations()) {
        let def = declared.def;
        let id = format!("{}@{}", def.id, def.major);
        let command = Command { id, parts: parts.settings.clone(), registry: Arc::clone(&registry), project };
        set.register(def, Box::new(command))?;
    }
    Ok(())
}

/// The handlers without a project.
pub(crate) fn free(set: &mut HandlerSet, parts: &FreeParts) -> Result<(), BusError> {
    register(set, parts, None)
}

/// The handlers of an open project, or of the user's own journal, which is no project.
pub(crate) fn project(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    let writable = matches!(parts.free.life.open, Some(Open::Writable { .. }));
    register(set, &parts.free, (!parts.free.settings.user_journal).then_some(writable))
}

// ------------------------------------------------------------------ the files

/// Writes the settings file after the entry of a change is in the user's journal.
pub(crate) struct FileHook(pub Arc<SettingsFiles>, pub Warnings);

struct StagedFiles<'a> {
    files: &'a SettingsFiles,
    warnings: &'a Warnings,
    entries: Vec<ChangeEntry>,
    folders: Vec<crate::folders::Change>,
}

impl CommitHook for FileHook {
    fn name(&self) -> &str {
        "fid-compose settings files"
    }

    fn watch(&self) -> Watch {
        Watch::Effects(EVENTS.iter().chain(&crate::folders::WRITES).map(|e| (*e).to_string()).collect())
    }

    fn stage(&self) -> Result<Box<dyn StagedFold + '_>, BusError> {
        Ok(Box::new(StagedFiles { files: &self.0, warnings: &self.1, entries: Vec::new(), folders: Vec::new() }))
    }
}

impl StagedFold for StagedFiles<'_> {
    fn precommit(&mut self, _: &CommitRecord<'_>, events: &[Event]) -> Result<(), BusError> {
        for e in events {
            let kind = e.type_id().as_str();
            if crate::folders::is_write(kind) {
                self.folders.push(crate::folders::Change::of_entry(kind, e.body())?);
            } else if EVENTS.contains(&kind) {
                self.entries.push(committed(kind, e.body())?);
            }
        }
        Ok(())
    }

    fn install(self: Box<Self>) -> Result<(), BusError> {
        for change in &self.folders {
            change.apply(&self.files.user)?.into_iter().for_each(|note| self.warnings.note(note));
        }
        for entry in &self.entries {
            self.files.apply(entry).map_err(|e| {
                let d = format!("the change of {} is in the journal, but its file was not written: {e}", entry.key());
                BusError::Internal(InternalReason::Storage, Detail::new(&d))
            })?;
            // REQ-CORE.STO.PRIV-006: before the command returns. Nothing in this program sends any.
            if entry.command() == SET_TELEMETRY_CONSENT {
                NoopTelemetry.stop();
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// No setting that this program declares allows the scope `project` today, so the values of a
    /// project are tested here.
    #[test]
    fn a_project_keeps_only_its_own_values() {
        let body = |command: &str, scope: &str, value: &str| {
            let value = if value.is_empty() { String::new() } else { format!(r#","value":{value}"#) };
            let text =
                format!(r#"{{"command":"{command}","key":"a.b","principal":"script","scope":"{scope}"{value}}}"#);
            fid_canon::parse(text.as_bytes()).unwrap()
        };
        let mut values = Values::new();
        fold(&mut values, SET_VALUE, &body(SET_VALUE, "project", "1")).unwrap();
        fold(&mut values, SET_VALUE, &body(SET_VALUE, "user", "2")).unwrap();
        assert_eq!(values.get("a.b"), Some(&CValue::Num(1.0)));
        fold(&mut values, RESET_VALUE, &body(RESET_VALUE, "project", "")).unwrap();
        assert!(values.is_empty());
        for (kind, bad) in [
            (SET_VALUE, body(RESET_VALUE, "project", "")),
            (SET_VALUE, body(SET_VALUE, "project", "")),
            (SET_VALUE, body(SET_VALUE, "nowhere", "1")),
            (SET_VALUE, CValue::Null),
        ] {
            assert!(fold(&mut values, kind, &bad).is_err());
        }
    }

    /// An agent learns that a file is not used, and not where a link in its place leads.
    #[test]
    fn an_agent_does_not_see_where_a_link_leads() {
        let ignored = settings::IgnoredValue {
            scope: Scope::Machine,
            reason: "unreadable".to_string(),
            detail: Some("it is a link to /home/ada/fid.json".to_string()),
        };
        let mut row = ListedValue {
            key: ROOTS_KEY.to_string(),
            value: settings::SettingValue(CValue::Arr(Vec::new())),
            source_scope: Source::Default,
            default: settings::SettingValue(CValue::Arr(Vec::new())),
            allowed_scopes: vec![Scope::Machine],
            admin: true,
            ignored: Some(vec![ignored]),
            locked_by: Some(settings::LockedBy { file: "/etc/x".into(), sha256: "sha256:0".into() }),
            journal: None,
        };
        without_paths(&mut row);
        assert_eq!(row.locked_by, None);
        let detail = row.ignored.take().unwrap().remove(0).detail.unwrap();
        assert!(detail.contains("not used") && !detail.contains("ada"), "{detail}");
        // Nor where the folders are, whoever has set them.
        let folder = r#"[{"id":"mine","kind":"import","path":"/home/ada/in"}]"#;
        for (key, value) in [(ROOTS_KEY, folder), (OWN_FOLDERS_KEY, folder), (LIMIT_KEY, r#"["/home/ada"]"#)] {
            row.key = key.to_string();
            row.value.0 = fid_canon::parse(value.as_bytes()).unwrap();
            without_paths(&mut row);
            let shown = format!("{:?}", row.value.0);
            assert!(!shown.contains("ada") && shown.contains("mine") == (key != LIMIT_KEY), "{key}: {shown}");
        }
    }
}
