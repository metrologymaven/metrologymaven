//! Handlers of the reads whose answer is built into the program: the registry of commands, the
//! shipped uncertainty contributors and the register of migration sources. They look at no project,
//! so they are registered for an open project and for the bus without one. Each is an adapter over
//! the function of the crate that owns the command.

use std::fmt;
use std::io::Read as _;
use std::sync::{Arc, OnceLock};

use fid_bus::error::{
    BusError, Detail, InternalReason, NotFoundReason, PolicyReason, PreconditionReason, ValidationReason,
};
use fid_bus::handler::{Event, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams};
use fid_bus::policy::fs::{is_handle, resolve, Roots};
use fid_bus::principal::Principal;
use fid_canon::CValue;
use fid_registry::manifest::{show_manifest, ManifestError, ManifestInForce, ShowParams, MAX_MANIFEST_BYTES};
use fid_registry::query::{describe_command, list_commands, DescribeParams, ListParams, QueryError, Registry};
use fid_registry::query::{Audience, DESCRIBE_COMMAND, LIST_COMMANDS};
use fid_registry::Manifest;
use fid_types::PrincipalKind;
use fid_unc::contrib::command::{list_contributor, show_contributor, LIST_CONTRIBUTOR, SHOW_CONTRIBUTOR};
use fid_unc::contrib::command::{ContribCtx, ListContributorParams, ShowContributorParams};
use fid_unc::contrib::stylus::STYLUS_QUAL_JSON;
use fid_unc::contrib::thermal::{THERMAL_JSON, THERMAL_NO_SCALE_JSON};
use fid_unc::contrib::{ContribError, ContributorLibrary, ContributorModel};

/// The files of `crates/fid-unc/contributors/`, the shipped library.
const CONTRIBUTORS: &[&[u8]] = &[STYLUS_QUAL_JSON, THERMAL_JSON, THERMAL_NO_SCALE_JSON];

/// The manifest in force of one [`crate::Composition`], the one its buses run by, and its index,
/// which the first read that asks for it builds.
#[derive(Debug)]
pub struct Commands {
    manifest: ManifestInForce,
    index: OnceLock<Result<Registry, String>>,
    /// The manifest in force as read back from its bytes, for whoever looks up many commands.
    parsed: OnceLock<Result<Arc<Manifest>, String>>,
}

impl Commands {
    pub fn new(manifest: ManifestInForce) -> Commands {
        Commands { manifest, index: OnceLock::new(), parsed: OnceLock::new() }
    }

    pub(crate) fn manifest(&self) -> &ManifestInForce {
        &self.manifest
    }

    /// Read once: it does not change while the program runs, and reading it takes longer than a step.
    pub(crate) fn parsed(&self) -> Result<Arc<Manifest>, BusError> {
        let read = || Manifest::from_json(&self.manifest.export().bytes).map(Arc::new).map_err(|e| e.to_string());
        self.parsed.get_or_init(read).clone().map_err(|e| failed(&e))
    }

    fn index(&self) -> Result<&Registry, BusError> {
        let built = self.index.get_or_init(|| Registry::new(&self.manifest).map_err(|e| e.to_string()));
        built.as_ref().map_err(|e| failed(e))
    }
}

pub(crate) type ReadFn = Box<dyn Fn(&CValue, &Principal) -> Result<CValue, BusError> + Send + Sync>;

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

pub(crate) fn failed(e: &dyn fmt::Display) -> BusError {
    BusError::Internal(InternalReason::HandlerFailed, Detail::new(&e.to_string()))
}

pub(crate) fn bad_params(e: &dyn fmt::Display) -> BusError {
    BusError::Validation(ValidationReason::Schema, Detail::new(&e.to_string()))
}

fn unknown(what: &str) -> BusError {
    BusError::NotFound(NotFoundReason::UnknownEntity, Detail::new(what))
}

/// Registers the majors of `reads`, each with its definition from `defs`.
pub(crate) fn register(
    set: &mut HandlerSet,
    defs: Vec<fid_registry::CommandDef>,
    reads: Vec<(&str, ReadFn)>,
) -> Result<(), BusError> {
    for (id, read) in reads {
        let def = defs.iter().find(|d| format!("{}@{}", d.id, d.major) == id);
        let def = def.ok_or_else(|| {
            BusError::Internal(InternalReason::InvariantViolated, Detail::new(&format!("no definition of {id}")))
        })?;
        set.register(def.clone(), Box::new(Read(read)))?;
    }
    Ok(())
}

// ------------------------------------------------------------------ registry

/// What the caller may know: an agent, or whoever acts for one, sees no command that is `never` on
/// MCP (D-035). For whoever acts for an agent this is stricter than the bus, which would run the
/// command: nobody passes on to an agent what it may not know.
fn audience(principal: &Principal) -> Audience {
    let agent = |kind: PrincipalKind| kind == PrincipalKind::Agent;
    if agent(principal.kind()) || principal.on_behalf_of().is_some_and(|p| agent(p.kind)) {
        Audience::Agent
    } else {
        Audience::Person
    }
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
        ManifestError::BadParams(_) => bad_params(e),
        // The parameters are right; the manifest handed in for `check` is not one.
        ManifestError::Invalid(_) => BusError::Validation(ValidationReason::BadArtifact, Detail::new(&e.to_string())),
        ManifestError::TooLarge(_)
        | ManifestError::TooManyCommands(_)
        | ManifestError::DeclarationsInvalid(_)
        | ManifestError::UnknownCommand
        | ManifestError::Catalogue(_)
        | ManifestError::Canonical(_) => failed(e),
    }
}

fn list(commands: &Commands, params: &CValue, principal: &Principal) -> Result<CValue, BusError> {
    let params = ListParams::from_value(params).map_err(|e| query_error(&e))?;
    Ok(list_commands(commands.index()?, audience(principal), &params))
}

fn describe(commands: &Commands, params: &CValue, principal: &Principal) -> Result<CValue, BusError> {
    let params = DescribeParams::from_value(params).map_err(|e| query_error(&e))?;
    describe_command(commands.index()?, audience(principal), &params).map_err(|e| query_error(&e))
}

fn show(commands: &Commands, params: &CValue, principal: &Principal) -> Result<CValue, BusError> {
    let params = ShowParams::from_value(params).map_err(|e| manifest_error(&e))?;
    show_manifest(&commands.manifest, audience(principal), &params).map_err(|e| manifest_error(&e))
}

/// The two manifests of `registry.diff_manifests@1`, which only a handle below an approved root names.
struct ManifestFiles {
    roots: Arc<Roots>,
    def: fid_registry::CommandDef,
}

impl ManifestFiles {
    fn read(&self, params: &CValue, principal: &Principal, name: &str) -> Result<Vec<u8>, BusError> {
        let value = text(params, name).ok_or_else(|| bad_params(&format!("{name} is required")))?;
        if !is_handle(&value) {
            return Err(BusError::Policy(PolicyReason::BadHandle, Detail::new("a root: handle is required")));
        }
        let input = resolve(principal, &self.def, name, &value, &self.roots)?.open_read()?;
        let mut bytes = Vec::new();
        // One byte more than allowed, so that a file that is too large is refused and not cut.
        input
            .take(MAX_MANIFEST_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| BusError::Internal(InternalReason::Storage, Detail::new("a manifest file cannot be read")))?;
        if bytes.len() > MAX_MANIFEST_BYTES {
            return Err(query_error(&QueryError::InputTooLarge(bytes.len())));
        }
        Ok(bytes)
    }

    fn diff(&self, params: &CValue, principal: &Principal) -> Result<CValue, BusError> {
        let (a, b) = (self.read(params, principal, "a")?, self.read(params, principal, "b")?);
        fid_registry::query::diff_manifests(audience(principal), &a, &b).map_err(|e| query_error(&e))
    }
}

/// `fid-registry`: the reads of the manifest in force, and the comparison of two others.
pub(crate) fn registry(set: &mut HandlerSet, commands: &Arc<Commands>, roots: &Arc<Roots>) -> Result<(), BusError> {
    type Ask = fn(&Commands, &CValue, &Principal) -> Result<CValue, BusError>;
    let read = |ask: Ask| -> ReadFn {
        let commands = Arc::clone(commands);
        Box::new(move |params, principal| ask(&commands, params, principal))
    };
    let files = ManifestFiles {
        roots: Arc::clone(roots),
        def: fid_registry::query::diff_command_def().map_err(|e| failed(&e))?,
    };
    let mut defs = fid_registry::query::command_defs().map_err(|e| failed(&e))?;
    defs.push(fid_registry::manifest::command_def().map_err(|e| failed(&e))?);
    register(
        set,
        defs,
        vec![
            (LIST_COMMANDS, read(list)),
            (DESCRIBE_COMMAND, read(describe)),
            (fid_registry::query::DIFF_MANIFESTS, Box::new(move |params, principal| files.diff(params, principal))),
            (fid_registry::manifest::SHOW_MANIFEST, read(show)),
        ],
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
        // Without the name that was asked for: no message repeats what came in.
        ContribError::ContributorNotFound { .. } => unknown("no such contributor"),
        ContribError::BadParams { .. } => bad_params(e),
        ContribError::PolicyRefused { .. } => {
            BusError::Policy(PolicyReason::ClassForbidden, Detail::new(&e.to_string()))
        }
        ContribError::OutOfRange { .. }
        | ContribError::SourceKindNotAccepted { .. }
        | ContribError::ContributorInvalid { .. }
        | ContribError::SchemaInvalid { .. }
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
    register(set, defs, vec![(LIST_CONTRIBUTOR, Box::new(contributors)), (SHOW_CONTRIBUTOR, Box::new(contributor))])
}

// ------------------------------------------------------------------ migration sources

fn sources(params: &CValue, _: &Principal) -> Result<CValue, BusError> {
    use fid_mig::src::reg::{run_list_sources, ListError, EMBEDDED};
    run_list_sources(EMBEDDED, params).map_err(|e| match e {
        ListError::BadParams(_) => bad_params(&e),
        ListError::Register(_) => failed(&e),
    })
}

/// A probe has the host's immutable approval snapshot and its command's extension policy.
/// Even a human must supply a handle. The bus resolver repeats its checks on open.
struct SourceProbe {
    roots: Arc<Roots>,
    def: fid_registry::CommandDef,
    sources: fid_mig::src::reg::SourceRegister,
    formats: fid_io_reg::Registry,
}

impl SourceProbe {
    fn check(&self, params: &CValue, principal: &Principal) -> Result<CValue, BusError> {
        use fid_mig::src::gate;
        if !matches!(params, CValue::Obj(o) if o.len() == 1) {
            return Err(bad_params(&gate::BAD_PARAMS));
        }
        let format = match text(params, "format") {
            Some(format) => format,
            None => {
                let value = text(params, "file").ok_or_else(|| bad_params(&gate::BAD_PARAMS))?;
                if !is_handle(&value) {
                    return Err(BusError::Policy(PolicyReason::BadHandle, Detail::new("an import handle is required")));
                }
                let resolved = resolve(principal, &self.def, "file", &value, &self.roots)?;
                let name = resolved
                    .rel_path()
                    .file_name()
                    .and_then(|n| n.to_str())
                    .ok_or_else(|| bad_params(&gate::BAD_PARAMS))?;
                let input = resolved.open_read()?;
                let size = input
                    .metadata()
                    .map_err(|_| {
                        BusError::Internal(InternalReason::Storage, Detail::new("cannot determine import file length"))
                    })?
                    .len();
                gate::detect(&self.sources, &self.formats, input, size, Some(name)).map_err(|e| bad_params(&e))?
            }
        };
        gate::check_format(&self.sources, &format).map_err(|e| bad_params(&e))
    }
}

/// `migrate.generate_coverage@1` over the approved import roots. It writes nothing.
fn coverage(roots: &Roots, params: &CValue, principal: &Principal) -> Result<CValue, BusError> {
    use fid_mig::cover::gen::{command_def, run_generate_coverage, GenError};
    let def = command_def().map_err(|e| failed(&e))?;
    let mut params = params.clone();
    if let CValue::Obj(given) = &mut params {
        for key in ["corpus", "taxonomy", "reports", "check", "check_md"] {
            if let Some(CValue::Str(handle)) = given.get_mut(key) {
                // The bus writes a handle as `root:id/file`, and the reader of files as `root://id/file`.
                let short = handle.replacen("root://", "root:", 1);
                resolve(principal, &def, key, &short, roots)?;
                if let Some(file) = short.strip_prefix("root:") {
                    *handle = format!("root://{file}");
                }
            }
        }
    }
    let who = match principal.kind() {
        PrincipalKind::Human => fid_io_reg::Principal::Human,
        PrincipalKind::Agent => fid_io_reg::Principal::Agent,
        _ => fid_io_reg::Principal::Script,
    };
    run_generate_coverage(&crate::interop::root_set(roots)?, who, &params).map_err(|e| match e {
        // The committed table is not what these inputs give. That is a finding, and no bad call.
        GenError::Drift(_) => BusError::Precondition(PreconditionReason::False, Detail::new(&e.to_string())),
        e => bad_params(&e),
    })
}

/// `fid-mig`: the embedded register and the coverage of a format.
pub(crate) fn mig(set: &mut HandlerSet, roots: &Arc<Roots>) -> Result<(), BusError> {
    use fid_mig::src::{gate, reg};
    let approved = Arc::clone(roots);
    let defs = fid_mig::command_defs().map_err(|e| failed(&e))?;
    let probe = SourceProbe {
        roots: Arc::clone(roots),
        def: gate::command_def().map_err(|e| failed(&e))?,
        sources: reg::embedded().map_err(|_| failed(&"invalid embedded register"))?,
        formats: gate::probe_formats().map_err(|e| failed(&e))?,
    };
    register(
        set,
        defs,
        vec![
            (fid_mig::src::reg::LIST_SOURCES, Box::new(sources)),
            (gate::CHECK_SOURCE, Box::new(move |params, principal| probe.check(params, principal))),
            (fid_mig::cover::gen::GENERATE_COVERAGE, Box::new(move |params, who| coverage(&approved, params, who))),
        ],
    )
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use fid_bus::principal::{Channel, ChannelKind, Identity, PrincipalId, PrincipalRef, SessionId};
    use fid_bus::principal::{SessionKey, SessionTable};

    #[test]
    fn an_approved_point_file_matches_the_fixture_register() {
        use fid_mig::src::{gate, reg};
        let dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap().join("fixtures/mig/src/gate");
        let root = CValue::Obj(std::collections::BTreeMap::from([
            ("id".into(), CValue::Str("qa".into())),
            ("kind".into(), CValue::Str("import".into())),
            ("path".into(), CValue::Str(dir.to_string_lossy().into_owned())),
        ]));
        let probe = SourceProbe {
            roots: Arc::new(Roots::from_value(&CValue::Arr(vec![root])).unwrap()),
            def: gate::command_def().unwrap(),
            sources: reg::load(include_bytes!("../../../fixtures/mig/src/gate/register.json")).unwrap(),
            formats: gate::probe_formats().unwrap(),
        };
        let mut table = SessionTable::new();
        let key = table.open_session(SessionId::new("probe").unwrap()).unwrap();
        let principal = table.derive_principal(&Server(key, PrincipalKind::Agent)).unwrap();
        let params = fid_canon::parse(br#"{"file":"root:qa/points.csv"}"#).unwrap();
        let reply = probe.check(&params, &principal).unwrap();
        assert_eq!(reply, gate::check_format(&probe.sources, "csv-points").unwrap());
        assert_eq!(text(&reply, "register_version").as_deref(), Some("1.2.0"));
        assert_eq!(text(&reply, "status").as_deref(), Some("OPEN_EXPORT_ONLY"));
    }

    /// A server session that acts for someone.
    struct Server(SessionKey, PrincipalKind);

    impl Channel for Server {
        fn kind(&self) -> ChannelKind {
            ChannelKind::ServerSession
        }

        fn authenticated_identity(&self) -> Option<Identity> {
            let mut identity = Identity::new(PrincipalId::new("server").unwrap());
            identity.acting_for = Some(PrincipalRef { kind: self.1, id: PrincipalId::new("client").unwrap() });
            Some(identity)
        }

        fn session(&self) -> &SessionKey {
            &self.0
        }
    }

    /// D-035: whoever acts for an agent is told what the agent may know. No port of this program
    /// makes such a principal yet.
    #[test]
    fn acting_for_an_agent_is_the_audience_of_an_agent() {
        let mut table = SessionTable::new();
        for (kind, want) in [
            (PrincipalKind::Agent, Audience::Agent),
            (PrincipalKind::Human, Audience::Person),
            (PrincipalKind::Script, Audience::Person),
        ] {
            let key = table.open_session(SessionId::new("s").unwrap()).unwrap();
            let principal = table.derive_principal(&Server(key, kind)).unwrap();
            assert_ne!(principal.kind(), PrincipalKind::Agent);
            assert_eq!(audience(&principal), want, "{kind:?}");
        }
    }
}
