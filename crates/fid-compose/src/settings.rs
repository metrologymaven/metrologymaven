//! The handlers of `settings.*` (`CORE.STO.SET`, `CORE.STO.PRIV`) over the functions of
//! [`fid_store::settings`] and [`fid_store::privacy`].
//!
//! **Where a value is.**
//!
//! - Project scope: in the project's journal. The values are those of the last change of each key on the
//!   way to the head, so undo, redo and a restored revision bring back the values of that time. The table
//!   `settings_current` is not filled: it holds one branch and could not follow an undo.
//! - User scope: in the user's `settings.json`. Each change is first an entry of the user's own journal
//!   (`catalog-settings`, that of the results catalog), and only when the bus has committed it does
//!   [`SettingsHost::finish`] write the file. Only the changed key is written, because people edit the file
//!   by hand too.
//! - Machine scope: in the file of the machine settings, which only an administrator changes, by hand. A
//!   command that wants to is refused with `scope_not_writable`.
//!
//! **Which bus.** The host sends a change of the user or machine scope to the bus of the user's journal and
//! every other call to that of the project ([`needs_user_journal`]). An agent never gets to the user's bus;
//! the handler refuses its change on the project's.
//!
//! A stored value that is not used (REQ-002) is shown to the user as a warning.

use std::collections::BTreeSet;
use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use fid_bus::error::{BusError, Detail, InternalReason, PolicyReason, PreconditionReason, ValidationReason};
use fid_bus::handler::{Event, EventType, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams};
use fid_bus::principal::Principal;
use fid_canon::CValue;
use fid_registry::{CommandDef, Surface};
use fid_store::privacy::{
    set_telemetry_consent, show_privacy, NoopTelemetry, PrivacyCtx, SetTelemetryConsentParams, ShowPrivacyParams,
    TelemetryDescription, SET_TELEMETRY_CONSENT, SHOW_PRIVACY,
};
use fid_store::settings::commands::PrincipalKind;
use fid_store::settings::{
    encode_record, list_to_value, list_values, reset_value, set_admin_value, set_value, ActivityLog, Caller,
    ChangeEntry, FileStore, JournalTarget, ListValuesParams, ProjectScope, ProjectValues, ResetValueParams, Scope,
    SetValueParams, SettingWarning, SettingsCtx, SettingsError, SettingsJournal, SettingsRegistry, LIST_VALUES,
    RESET_VALUE, SET_ADMIN_VALUE, SET_VALUE,
};

use crate::lifecycle::Warnings;
use crate::sources::{FreeParts, ProjectParts};

/// The events of a change at project scope.
pub(crate) const EVENTS: [&str; 2] = [SET_VALUE, RESET_VALUE];
/// The commands of the user's journal, whatever their parameters say.
const OF_THE_USER: [&str; 2] = [SET_ADMIN_VALUE, SET_TELEMETRY_CONSENT];

/// Where the settings of the user and of the machine are. The embedding host supplies it; no parameter
/// can name a file.
#[derive(Default)]
pub(crate) struct SettingsHost {
    /// The user's settings file; without one there are no user settings and none can be set.
    user: Option<PathBuf>,
    /// Whether the machine settings of this computer count.
    machine: bool,
    registry: OnceLock<Result<SettingsRegistry, String>>,
    /// The change that the last handler prepared, for [`SettingsHost::finish`].
    pending: Mutex<Option<(String, Option<CValue>)>>,
}

impl fmt::Debug for SettingsHost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SettingsHost").field("user", &self.user).field("machine", &self.machine).finish_non_exhaustive()
    }
}

impl SettingsHost {
    pub fn new(user: Option<PathBuf>, machine: bool) -> SettingsHost {
        SettingsHost { user, machine, ..SettingsHost::default() }
    }

    fn registry(&self) -> Result<&SettingsRegistry, BusError> {
        let built = self.registry.get_or_init(|| {
            let catalogue = fid_registry_build::workspace_catalogue().map_err(|e| e.to_string())?;
            fid_registry_build::workspace_settings(&catalogue).map_err(|e| e.to_string())
        });
        built.as_ref().map_err(|e| BusError::Internal(InternalReason::InvariantViolated, Detail::new(e)))
    }

    /// The two files. What an administrator has to repair about the machine settings is a warning here:
    /// their values do not count then.
    fn files(&self, warnings: &Warnings) -> Result<(FileStore, FileStore), SettingsError> {
        let user = match &self.user {
            Some(path) => FileStore::new(Scope::User, path.clone())?.deferred(),
            None => FileStore::empty(Scope::User)?,
        };
        let machine = match self.machine.then(FileStore::machine) {
            Some(Ok(store)) => store,
            Some(Err(refused)) => {
                warnings.say(refused.to_string());
                FileStore::empty(Scope::Machine)?
            }
            None => FileStore::empty(Scope::Machine)?,
        };
        Ok((user, machine))
    }

    /// Ends a call: writes the change that its handler prepared, if the bus has `committed` it.
    pub fn finish(&self, committed: bool) -> Result<(), BusError> {
        let pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner).take();
        let (Some((key, value)), true, Some(path)) = (pending, committed, &self.user) else { return Ok(()) };
        let file = FileStore::new(Scope::User, path.clone()).map_err(refusal)?;
        file.apply(&key, value.as_ref()).map_err(|e| {
            let why = format!(
                "the change of {key} is in the journal, but not in {}, so it has no effect: {e}",
                path.display()
            );
            BusError::Internal(InternalReason::Storage, Detail::new(&why))
        })
    }
}

/// Whether the host runs this call on the bus of the user's journal.
pub(crate) fn needs_user_journal(command: &str, params: &CValue) -> bool {
    let scope = match params {
        CValue::Obj(o) => o.get("scope"),
        _ => None,
    };
    match scope {
        _ if OF_THE_USER.contains(&command) => true,
        Some(CValue::Str(s)) if EVENTS.contains(&command) => s != Scope::Project.as_str(),
        _ => false,
    }
}

fn refusal(e: SettingsError) -> BusError {
    let detail = Detail::new(&e.to_string());
    match e {
        SettingsError::AdminSetting(_) => BusError::Policy(PolicyReason::ClassForbidden, detail),
        SettingsError::Policy(_) => BusError::Policy(PolicyReason::AgentWriteForbidden, detail),
        SettingsError::ScopeNotAllowed(_) | SettingsError::Validation(_) => {
            BusError::Validation(ValidationReason::Schema, detail)
        }
        SettingsError::ScopeNotWritable(_) => BusError::Precondition(PreconditionReason::CapabilityMissing, detail),
        SettingsError::UnknownKey(_) => BusError::Validation(ValidationReason::BadReference, detail),
        SettingsError::Journal(_) => BusError::Internal(InternalReason::JournalUnavailable, detail),
        SettingsError::Storage(_) => BusError::Internal(InternalReason::Storage, detail),
    }
}

/// The values at project scope, from the entries on the way to the head of the view.
struct ViewValues<'a> {
    view: &'a dyn StateView,
    branch: &'a str,
}

impl ProjectValues for ViewValues<'_> {
    fn working_branch(&self) -> &str {
        self.branch
    }

    fn record(&self, key: &str) -> Result<Option<Vec<u8>>, String> {
        let of_key = |event: &Event| {
            let CValue::Obj(body) = event.body() else { return None };
            let is = |name: &str, value: &str| matches!(body.get(name), Some(CValue::Str(s)) if s == value);
            let is_change = EVENTS.contains(&event.type_id().as_str());
            (is_change && is("key", key) && is("scope", Scope::Project.as_str())).then(|| body.get("value").cloned())
        };
        let last = self.view.project_events().iter().rev().find_map(|(_, event)| of_key(event));
        last.map(|value| encode_record(value.as_ref()).map_err(|e| e.to_string())).transpose()
    }
}

/// Keeps the entry of a change for the bus, which commits it as the event of the call.
#[derive(Default)]
struct Entry(Mutex<Option<ChangeEntry>>);

impl SettingsJournal for Entry {
    fn commit(&self, _target: &JournalTarget, entry: &ChangeEntry) -> Result<(), String> {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(entry.clone());
        Ok(())
    }
}

struct Told<'a>(&'a Warnings);

impl ActivityLog for Told<'_> {
    fn warn(&self, warning: &SettingWarning) {
        self.0.say(format!("{warning}; the stored value is not used"));
    }
}

struct SettingsCommand {
    id: &'static str,
    host: Arc<SettingsHost>,
    warnings: Warnings,
    /// The working branch of the open project.
    project: Option<String>,
}

impl SettingsCommand {
    fn answer(&self, view: &dyn StateView, params: &CValue, caller: Caller) -> Result<Answer, BusError> {
        let (user, machine) = self.host.files(&self.warnings).map_err(refusal)?;
        let (entry, log) = (Entry::default(), Told(&self.warnings));
        let result = if [SET_TELEMETRY_CONSENT, SHOW_PRIVACY].contains(&self.id) {
            let description = TelemetryDescription::shipped().map_err(refusal)?;
            let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            let ctx = PrivacyCtx {
                caller,
                user: &user,
                journal: &entry,
                log: &log,
                description: &description,
                // This build has no sender of telemetry that would have to stop.
                telemetry: &NoopTelemetry,
                now: &fid_project_cmd::lifecycle::format_utc_rfc3339(now),
            };
            if self.id == SHOW_PRIVACY {
                ShowPrivacyParams::from_value(params).and_then(|p| show_privacy(&ctx, p)).map(|r| r.to_value())
            } else {
                SetTelemetryConsentParams::from_value(params)
                    .and_then(|p| set_telemetry_consent(&ctx, p))
                    .map(|r| r.to_value())
            }
        } else {
            let values = self.project.as_deref().map(|branch| ViewValues { view, branch });
            let project = values.as_ref().map(|values| ProjectScope {
                values,
                // The bus commits the change of an agent on that agent's branch and nowhere else. A handler
                // does not learn which one that is, so any name of an agent's branch stands for it here; it
                // is taken out of the event below.
                branch: if caller.is_agent() { "agent/unnamed/1".to_owned() } else { values.branch.to_owned() },
                writable: true,
            });
            let registry = self.host.registry()?;
            let ctx =
                SettingsCtx { registry, caller, project, user: &user, machine: &machine, journal: &entry, log: &log };
            match self.id {
                LIST_VALUES => ListValuesParams::from_value(params)
                    .and_then(|p| list_values(&ctx, p))
                    .map(|rows| list_to_value(&rows)),
                RESET_VALUE => {
                    ResetValueParams::from_value(params).and_then(|p| reset_value(&ctx, p)).map(|r| r.to_value())
                }
                SET_ADMIN_VALUE => {
                    SetValueParams::from_value(params).and_then(|p| set_admin_value(&ctx, p)).map(|r| r.to_value())
                }
                _ => SetValueParams::from_value(params).and_then(|p| set_value(&ctx, p)).map(|r| r.to_value()),
            }
        };
        let result = result.map_err(refusal)?;
        let entry = entry.0.into_inner().unwrap_or_else(PoisonError::into_inner);
        let events = entry.map(|entry| self.event(&entry)).transpose()?.into_iter().collect();
        Ok((events, Some(result)))
    }

    /// The event of a change. One that a file has to follow is kept for [`SettingsHost::finish`].
    fn event(&self, entry: &ChangeEntry) -> Result<Event, BusError> {
        if entry.scope() != Scope::Project {
            let change = (entry.key().to_owned(), entry.value().cloned());
            *self.host.pending.lock().unwrap_or_else(PoisonError::into_inner) = Some(change);
        }
        let mut body = entry.to_value();
        if let CValue::Obj(fields) = &mut body {
            // The entry of the journal says its branch itself.
            fields.remove("branch");
        }
        Ok(Event::new(EventType::new(entry.command())?, body))
    }
}

type Answer = (Vec<Event>, Option<CValue>);

fn caller(principal: &Principal) -> Result<Caller, BusError> {
    // Whoever acts for an agent may not do more than it.
    let for_agent = principal.on_behalf_of().is_some_and(|p| p.kind == fid_types::PrincipalKind::Agent);
    let kind = if for_agent { fid_types::PrincipalKind::Agent } else { principal.kind() };
    let (kind, surface) = match kind {
        fid_types::PrincipalKind::Human => (PrincipalKind::Human, Surface::Cli),
        fid_types::PrincipalKind::Agent => (PrincipalKind::Agent, Surface::Mcp),
        fid_types::PrincipalKind::Script => (PrincipalKind::Script, Surface::Cli),
        fid_types::PrincipalKind::Service | fid_types::PrincipalKind::Device | fid_types::PrincipalKind::System => {
            return Err(BusError::Policy(PolicyReason::ClassForbidden, Detail::new("no settings for this principal")))
        }
    };
    Ok(Caller { kind, surface })
}

impl Handler for SettingsCommand {
    fn run(&self, view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(view, params, ctx).map(|(events, _)| events)
    }

    fn run_with_result(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<Answer, HandlerError> {
        if ctx.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        Ok(self.answer(view, params.value(), caller(ctx.principal())?)?)
    }
}

fn register(
    set: &mut HandlerSet,
    ids: &[&'static str],
    parts: &FreeParts,
    branch: Option<&str>,
) -> Result<(), BusError> {
    let declared = fid_store::settings::declarations().into_iter().chain(fid_store::privacy::declarations());
    let defs: Vec<CommandDef> = declared.map(|d| d.def).collect();
    for id in ids {
        let handler = SettingsCommand {
            id,
            host: Arc::clone(&parts.settings),
            warnings: parts.life.warnings.clone(),
            project: branch.map(str::to_owned),
        };
        set.register(crate::reads::definition(&defs, id)?, Box::new(handler))?;
    }
    Ok(())
}

/// The reads, which need no project.
pub(crate) fn free(set: &mut HandlerSet, parts: &FreeParts) -> Result<(), BusError> {
    register(set, &[LIST_VALUES, SHOW_PRIVACY], parts, None)
}

pub(crate) fn project(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    let ids = [LIST_VALUES, RESET_VALUE, SET_ADMIN_VALUE, SET_TELEMETRY_CONSENT, SET_VALUE, SHOW_PRIVACY];
    register(set, &ids, &parts.free, Some(&parts.branch))
}

/// The commands that run without a project if the user has a settings folder: those of the user's journal.
pub(crate) fn of_the_user() -> BTreeSet<String> {
    EVENTS.iter().chain(&OF_THE_USER).map(|id| (*id).to_owned()).collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use fid_bus::handler::{EntityId, EntityRef, SettingKey};
    use fid_canon::parse;
    use fid_store::settings::SettingSource;

    /// No setting of the program allows project scope yet, so this one stands for it.
    const PITCH: SettingSource = SettingSource {
        key: "test.pitch",
        owner: "test",
        schema: r#"{"type":"integer","minimum":1}"#,
        default: "10",
        scopes: &[Scope::Project, Scope::User],
        admin: false,
    };

    #[derive(Default)]
    struct View(Vec<(fid_canon::Digest, Arc<Event>)>);

    impl StateView for View {
        fn project_events(&self) -> &[(fid_canon::Digest, Arc<Event>)] {
            &self.0
        }
        fn entity(&self, _: &EntityId) -> Option<EntityRef<'_>> {
            None
        }
        fn head(&self) -> fid_canon::Digest {
            fid_canon::Digest([0; 32])
        }
        fn setting(&self, _: &SettingKey) -> Option<CValue> {
            None
        }
    }

    fn call(host: &Arc<SettingsHost>, view: &View, id: &'static str, params: &str, kind: PrincipalKind) -> Answer {
        let (host, project) = (Arc::clone(host), Some("main".to_owned()));
        let command = SettingsCommand { id, host, warnings: Warnings::default(), project };
        let surface = if kind == PrincipalKind::Agent { Surface::Mcp } else { Surface::Cli };
        command.answer(view, &parse(params.as_bytes()).unwrap(), Caller { kind, surface }).unwrap()
    }

    fn effective(host: &Arc<SettingsHost>, view: &View) -> (CValue, CValue) {
        let (events, rows) = call(host, view, LIST_VALUES, "{}", PrincipalKind::Agent);
        assert!(events.is_empty());
        let Some(CValue::Arr(rows)) = rows else { panic!("{rows:?}") };
        let CValue::Obj(row) = &rows[0] else { panic!("{rows:?}") };
        (row["value"].clone(), row["source_scope"].clone())
    }

    /// AC-2, AC-6 and undo: the project value is that of the entries on the way to the head.
    #[test]
    fn the_project_value_follows_the_journal() {
        let dir = std::env::temp_dir().join(format!("fid-compose-settings-{}", std::process::id()));
        let file = dir.join("settings.json");
        let host = SettingsHost::new(Some(file.clone()), false);
        host.registry.set(Ok(SettingsRegistry::build(&[PITCH]).unwrap())).unwrap();
        let host = Arc::new(host);
        let is = |value: f64, scope: &str| (CValue::Num(value), CValue::Str(scope.to_owned()));
        let mut view = View::default();
        assert_eq!(effective(&host, &view), is(10.0, "default"));

        // The user value: only the entry until the bus has committed it.
        let set = |scope: &str, value: u32| format!(r#"{{"key":"test.pitch","scope":"{scope}","value":{value}}}"#);
        for committed in [false, true] {
            let (events, _) = call(&host, &view, SET_VALUE, &set("user", 5), PrincipalKind::Script);
            assert_eq!(events.len(), 1);
            assert!(!file.exists());
            host.finish(committed).unwrap();
            assert_eq!(file.exists(), committed);
        }
        host.finish(true).unwrap();
        assert_eq!(effective(&host, &view), is(5.0, "user"));

        // The project value wins over it. Its previous value is that of the project.
        for (value, previous) in [(2, None), (3, Some(CValue::Num(2.0)))] {
            let (events, result) = call(&host, &view, SET_VALUE, &set("project", value), PrincipalKind::Script);
            let Some(CValue::Obj(result)) = result else { panic!("{result:?}") };
            assert_eq!(result.get("previous").cloned(), previous);
            assert!(host.pending.lock().unwrap().is_none());
            view.0.extend(events.into_iter().map(|e| (fid_canon::Digest([0; 32]), Arc::new(e))));
            assert_eq!(effective(&host, &view), is(f64::from(value), "project"));
        }
        let reset = r#"{"key":"test.pitch","scope":"project"}"#;
        let (events, _) = call(&host, &view, RESET_VALUE, reset, PrincipalKind::Script);
        view.0.extend(events.into_iter().map(|e| (fid_canon::Digest([0; 32]), Arc::new(e))));
        assert_eq!(effective(&host, &view), is(5.0, "user"));
        // Undo shortens the way to the head.
        view.0.pop();
        assert_eq!(effective(&host, &view), is(3.0, "project"));

        // An agent changes the values of the project, whose entry says its branch, and of the user (D-072). Those
        // of the machine are the administrator's.
        let (events, _) = call(&host, &view, SET_VALUE, &set("project", 4), PrincipalKind::Agent);
        let CValue::Obj(body) = events[0].body() else { panic!("{events:?}") };
        assert!(!body.contains_key("branch"), "{body:?}");
        let (events, _) = call(&host, &view, SET_VALUE, &set("user", 6), PrincipalKind::Agent);
        let CValue::Obj(body) = events[0].body() else { panic!("{events:?}") };
        assert!(format!("{body:?}").contains("agent"), "{body:?}");
        host.finish(false).unwrap();
        let command = SettingsCommand { id: SET_VALUE, host, warnings: Warnings::default(), project: None };
        let agent = Caller { kind: PrincipalKind::Agent, surface: Surface::Mcp };
        let refused = command.answer(&view, &parse(set("machine", 1).as_bytes()).unwrap(), agent).unwrap_err();
        assert!(matches!(refused, BusError::Policy(PolicyReason::AgentWriteForbidden, _)), "{refused:?}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_changes_of_values_of_the_user_and_the_machine_go_to_the_users_journal() {
        let to = |command: &str, params: &str| needs_user_journal(command, &parse(params.as_bytes()).unwrap());
        for scope in ["user", "machine"] {
            assert!(to(SET_VALUE, &format!(r#"{{"scope":"{scope}"}}"#)));
        }
        assert!(!to(SET_VALUE, r#"{"scope":"project"}"#) && !to(SET_VALUE, "{}"));
        assert!(!to(LIST_VALUES, r#"{"scope":"user"}"#));
        for command in OF_THE_USER {
            assert!(to(command, "{}"));
        }
    }
}
