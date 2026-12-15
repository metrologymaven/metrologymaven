//! Handlers of the reads whose answer is built into the program: the registry of commands, the
//! shipped uncertainty contributors and the register of migration sources. They look at no project,
//! so they are registered for an open project and for the bus without one. Each is an adapter over
//! the function of the crate that owns the command.

use std::fmt;
use std::sync::OnceLock;

use fid_bus::error::{BusError, Detail, InternalReason, NotFoundReason, ValidationReason};
use fid_bus::handler::{Event, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams};
use fid_bus::principal::Principal;
use fid_canon::CValue;
use fid_registry::manifest::{show_manifest, ManifestError, ManifestInForce, ShowParams};
use fid_registry::query::{describe_command, list_commands, DescribeParams, ListParams, QueryError, Registry};
use fid_registry::query::{Audience, DESCRIBE_COMMAND, LIST_COMMANDS};
use fid_types::PrincipalKind;
use fid_unc::contrib::command::{list_contributor, show_contributor, LIST_CONTRIBUTOR, SHOW_CONTRIBUTOR};
use fid_unc::contrib::command::{ContribCtx, ListContributorParams, ShowContributorParams};
use fid_unc::contrib::{stylus::STYLUS_QUAL_JSON, ContribError, ContributorLibrary, ContributorModel};

/// The files of `crates/fid-unc/contributors/`, the shipped library.
const CONTRIBUTORS: &[&[u8]] = &[STYLUS_QUAL_JSON];

type ReadFn = fn(&CValue, &Principal) -> Result<CValue, BusError>;

/// One read. It returns no event.
struct Read(ReadFn);

impl Handler for Read {
    fn run(&self, view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(view, params, ctx).map(|(events, _)| events)
    }

    fn run_with_result(
        &self,
        _view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        if ctx.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        Ok((Vec::new(), Some((self.0)(params.value(), ctx.principal())?)))
    }
}

fn failed(e: &dyn fmt::Display) -> BusError {
    BusError::Internal(InternalReason::HandlerFailed, Detail::new(&e.to_string()))
}

fn bad_params(e: &dyn fmt::Display) -> BusError {
    BusError::Validation(ValidationReason::Schema, Detail::new(&e.to_string()))
}

fn unknown(what: &str) -> BusError {
    BusError::NotFound(NotFoundReason::UnknownEntity, Detail::new(what))
}

/// Registers the majors of `reads`, each with its definition from `defs`.
fn register(
    set: &mut HandlerSet,
    defs: Vec<fid_registry::CommandDef>,
    reads: &[(&str, ReadFn)],
) -> Result<(), BusError> {
    for (id, read) in reads {
        let def = defs.iter().find(|d| format!("{}@{}", d.id, d.major) == *id);
        let def = def.ok_or_else(|| {
            BusError::Internal(InternalReason::InvariantViolated, Detail::new(&format!("no definition of {id}")))
        })?;
        set.register(def.clone(), Box::new(Read(*read)))?;
    }
    Ok(())
}

// ------------------------------------------------------------------ registry

/// What the caller may know: an agent, or whoever acts for one, sees no command that is `never` on
/// MCP (D-035).
fn audience(principal: &Principal) -> Audience {
    let agent = |kind: PrincipalKind| kind == PrincipalKind::Agent;
    if agent(principal.kind()) || principal.on_behalf_of().is_some_and(|p| agent(p.kind)) {
        Audience::Agent
    } else {
        Audience::Person
    }
}

/// The manifest in force and its index, built by the first call that asks for them.
fn in_force() -> Result<&'static (ManifestInForce, Registry), BusError> {
    static IN_FORCE: OnceLock<Result<(ManifestInForce, Registry), String>> = OnceLock::new();
    let built = IN_FORCE.get_or_init(|| {
        let catalogue = fid_registry_build::workspace_catalogue().map_err(|e| e.to_string())?;
        let manifest = fid_registry_build::manifest_in_force(catalogue).map_err(|e| e.to_string())?;
        let registry = Registry::new(&manifest).map_err(|e| e.to_string())?;
        Ok((manifest, registry))
    });
    built.as_ref().map_err(|e| failed(e))
}

fn query_error(e: &QueryError) -> BusError {
    match e {
        QueryError::NotFound(near) if near.is_empty() => unknown("no such command"),
        QueryError::NotFound(near) => unknown(&format!("no such command; the nearest are {}", near.join(", "))),
        QueryError::BadParams(_) | QueryError::ManifestInvalid(_) | QueryError::InputTooLarge(_) => bad_params(e),
        QueryError::UnknownCommand | QueryError::Internal(_) => failed(e),
    }
}

fn manifest_error(e: &ManifestError) -> BusError {
    match e {
        ManifestError::BadParams(_) | ManifestError::Invalid(_) | ManifestError::TooLarge(_) => bad_params(e),
        ManifestError::TooManyCommands(_) | ManifestError::DeclarationsInvalid(_) => bad_params(e),
        ManifestError::UnknownCommand | ManifestError::Catalogue(_) | ManifestError::Canonical(_) => failed(e),
    }
}

fn list(params: &CValue, principal: &Principal) -> Result<CValue, BusError> {
    let params = ListParams::from_value(params).map_err(|e| query_error(&e))?;
    Ok(list_commands(&in_force()?.1, audience(principal), &params))
}

fn describe(params: &CValue, principal: &Principal) -> Result<CValue, BusError> {
    let params = DescribeParams::from_value(params).map_err(|e| query_error(&e))?;
    describe_command(&in_force()?.1, audience(principal), &params).map_err(|e| query_error(&e))
}

fn show(params: &CValue, principal: &Principal) -> Result<CValue, BusError> {
    let params = ShowParams::from_value(params).map_err(|e| manifest_error(&e))?;
    show_manifest(&in_force()?.0, audience(principal), &params).map_err(|e| manifest_error(&e))
}

/// `fid-registry`: every read but `registry.diff_manifests@1`, which reads two files.
pub(crate) fn registry(set: &mut HandlerSet) -> Result<(), BusError> {
    let mut defs = fid_registry::query::command_defs().map_err(|e| failed(&e))?;
    defs.push(fid_registry::manifest::command_def().map_err(|e| failed(&e))?);
    register(
        set,
        defs,
        &[(LIST_COMMANDS, list), (DESCRIBE_COMMAND, describe), (fid_registry::manifest::SHOW_MANIFEST, show)],
    )
}

// ------------------------------------------------------------------ uncertainty contributors

fn library() -> Result<&'static ContributorLibrary, BusError> {
    static LIBRARY: OnceLock<Result<ContributorLibrary, ContribError>> = OnceLock::new();
    let built = LIBRARY.get_or_init(|| {
        let models: Result<Vec<_>, _> = CONTRIBUTORS.iter().map(|file| ContributorModel::parse(file)).collect();
        ContributorLibrary::from_models(models?)
    });
    built.as_ref().map_err(|e| failed(e))
}

fn contrib_error(e: &ContribError) -> BusError {
    match e {
        ContribError::ContributorNotFound { .. } => unknown(&e.to_string()),
        ContribError::BadParams { .. } => bad_params(e),
        ContribError::OutOfRange { .. }
        | ContribError::SourceKindNotAccepted { .. }
        | ContribError::ContributorInvalid { .. }
        | ContribError::SchemaInvalid { .. }
        | ContribError::PolicyRefused { .. }
        | ContribError::Internal { .. } => failed(e),
    }
}

fn text(params: &CValue, key: &str) -> Option<String> {
    match params {
        CValue::Obj(o) => match o.get(key) {
            Some(CValue::Str(s)) => Some(s.clone()),
            _ => None,
        },
        _ => None,
    }
}

fn contributors(params: &CValue, principal: &Principal) -> Result<CValue, BusError> {
    let ctx = ContribCtx { principal, library: library()? };
    let params = ListContributorParams { applicability: text(params, "applicability") };
    list_contributor(&ctx, params).map(|r| r.to_value()).map_err(|e| contrib_error(&e))
}

fn contributor(params: &CValue, principal: &Principal) -> Result<CValue, BusError> {
    let ctx = ContribCtx { principal, library: library()? };
    let id = text(params, "id").ok_or_else(|| bad_params(&"id is required"))?;
    show_contributor(&ctx, ShowContributorParams { id }).map(|r| r.to_value()).map_err(|e| contrib_error(&e))
}

/// `fid-unc`: the two reads of the shipped contributors. The model commands need a project's store.
pub(crate) fn unc(set: &mut HandlerSet) -> Result<(), BusError> {
    let defs = fid_unc::contrib::declarations().into_iter().map(|d| d.def).collect();
    register(set, defs, &[(LIST_CONTRIBUTOR, contributors), (SHOW_CONTRIBUTOR, contributor)])
}

// ------------------------------------------------------------------ migration sources

fn sources(params: &CValue, _: &Principal) -> Result<CValue, BusError> {
    use fid_mig::src::reg::{run_list_sources, ListError, EMBEDDED};
    run_list_sources(EMBEDDED, params).map_err(|e| match e {
        ListError::BadParams(_) => bad_params(&e),
        ListError::Register(_) => failed(&e),
    })
}

/// `fid-mig`: the embedded register. `migrate.generate_coverage@1` reads and writes files.
pub(crate) fn mig(set: &mut HandlerSet) -> Result<(), BusError> {
    let defs = fid_mig::src::reg::command_defs().map_err(|e| failed(&e))?;
    register(set, defs, &[(fid_mig::src::reg::LIST_SOURCES, sources)])
}
