//! Acceptance application command bindings. Project selection and capabilities
//! are fixed by the host, independent of untrusted CLI and MCP parameters.
use crate::{
    fixes, gate,
    package::JobPackage,
    study::{ImportRoot, StudyStore},
    values::{fields, text},
};
use fid_bus::principal::Principal;
use fid_canon::CValue as V;
use fid_registry::{CommandDef, DefError};
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    fid_registry_build::accept_defs()
}
pub struct Project<'a> {
    pub history: &'a crate::report::AcceptanceStore,
    pub imports: &'a fid_bus::policy::fs::Roots,
    pub release: &'a str,
    pub today: &'a str,
    pub packages: &'a [JobPackage],
}
#[derive(Debug, PartialEq, Eq)]
pub struct CommandError {
    pub code: &'static str,
    pub field: Option<String>,
}
impl From<&'static str> for CommandError {
    fn from(code: &'static str) -> Self {
        Self { code, field: None }
    }
}
impl From<crate::study::StudyError> for CommandError {
    fn from(e: crate::study::StudyError) -> Self {
        Self { code: e.code, field: Some(e.field) }
    }
}
#[derive(Debug)]
pub struct Reply {
    pub exit_code: i32,
    pub result: V,
}
impl Project<'_> {
    pub fn invoke(&self, actor: &Principal, command: &str, params: &V) -> Result<Reply, CommandError> {
        let fields = fields(params).ok_or("invalid_params")?;
        let mut exit_code = 0;
        let result = match command {
            fixes::COMMAND if fields.is_empty() => {
                let check = fixes::check_fixes()?;
                exit_code = check.exit_code();
                check.result
            }
            crate::study::records::IMPORT if fields.len() == 1 => {
                let handle = fields.get("source").and_then(text).ok_or("invalid_params")?;
                if actor.kind() != fid_types::PrincipalKind::Human {
                    return Err("human_only".into());
                }
                StudyStore::open(self.history)?.import_timing(
                    actor.kind(),
                    &Approved { actor, roots: self.imports },
                    handle,
                )?
            }
            crate::study::records::SHOW => {
                if fields.iter().any(|(k, v)| !matches!(k.as_str(), "job" | "release") || text(v).is_none()) {
                    return Err("invalid_params".into());
                }
                StudyStore::open(self.history)?
                    .show_study(fields.get("job").and_then(text), fields.get("release").and_then(text))?
            }
            gate::COMMAND => {
                let history = gate::nights(self.history)?;
                let aggregates = StudyStore::open(self.history)?
                    .aggregates(None, Some(self.release))
                    .iter()
                    .map(|v| v.to_value())
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|_| "GATE-STUDY-FORMAT")?;
                let evidence = gate::Evidence {
                    history: &history,
                    aggregates: &aggregates,
                    packages: self.packages,
                    today: self.today,
                    release: self.release,
                };
                gate::evaluate(&evidence, params)?
            }
            _ => return Err("invalid_params".into()),
        };
        Ok(Reply { exit_code, result })
    }
}

/// A live reader using the same approved import roots and extension policy
/// as every other file-backed bus command.
pub struct Approved<'a> {
    pub actor: &'a Principal,
    pub roots: &'a fid_bus::policy::fs::Roots,
}
impl ImportRoot for Approved<'_> {
    fn read(&self, handle: &str, max_bytes: usize) -> Result<Vec<u8>, crate::study::StudyError> {
        use std::io::Read;
        let bad = || crate::study::StudyError { code: "study.import_handle", field: "source".into() };
        let def =
            command_defs().map_err(|_| bad())?.into_iter().find(|d| d.id == "accept.import_timing").ok_or_else(bad)?;
        let path = fid_bus::policy::fs::resolve(self.actor, &def, "source", handle, self.roots).map_err(|_| bad())?;
        let mut bytes = Vec::new();
        path.open_read().map_err(|_| bad())?.take(max_bytes as u64 + 1).read_to_end(&mut bytes).map_err(|_| bad())?;
        if bytes.len() > max_bytes {
            return Err(bad());
        }
        Ok(bytes)
    }
}
