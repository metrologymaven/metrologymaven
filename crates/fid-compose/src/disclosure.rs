//! AUTO.MCP.DISC adapters over the composition's manifest and authenticated port.

use crate::Composition;
use fid_bus::error::{
    BusError, Detail, InternalReason, NotFoundReason, PolicyReason, PreconditionReason, ValidationReason,
};
use fid_bus::port::to_api_error;
use fid_bus_api::{ApiError, ApiReply, ApiStage, BusCall, BusPort};
use fid_canon::CValue;
use fid_mcp::disclosure::{
    StandaloneDisclosure, CMD_DESCRIBE_TOOL, CMD_ENABLE_TOOLS, CMD_INVOKE_READONLY, CMD_SEARCH_TOOLS,
};
use fid_mcp::profiles::{parse_profile_bytes, resolve_profiles, ProfileIndex, CORE_PROFILE_TOML};
use fid_mcp::session::SessionCatalog;
use fid_surface::inproc::envelope_for;
use fid_surface::{Envelope, ErrorCode};
use fid_types::{CommandId, SideEffect};
use std::collections::BTreeMap;

#[derive(Debug)]
pub(crate) struct Discovery {
    pub(crate) profiles: ProfileIndex,
    pub(crate) catalog: SessionCatalog,
}

impl Discovery {
    pub(crate) fn build(bytes: &[u8]) -> Result<Self, String> {
        let projection = fid_surface::project(bytes).map_err(|e| e.to_string())?;
        let core = parse_profile_bytes("core.toml", CORE_PROFILE_TOML.as_bytes()).map_err(|e| e.to_string())?;
        let profiles = resolve_profiles(&projection, &[core]).map_err(|e| e.to_string())?;
        let manifest = fid_canon::parse(bytes).map_err(|e| e.code().to_owned())?;
        let catalog =
            SessionCatalog::from_projection_and_manifest(&projection, &manifest).map_err(|e| e.to_string())?;
        Ok(Self { profiles, catalog })
    }

    pub(crate) fn read(&self, id: &str, params: &CValue) -> Result<CValue, BusError> {
        let CValue::Obj(mut params) = params.clone() else {
            return Err(invalid("expected an object"));
        };
        let server = match params.remove("server") {
            None => None,
            Some(CValue::Str(name)) => Some(name),
            _ => return Err(invalid("expected a profile name")),
        };
        let runner = StandaloneDisclosure::select(&self.profiles, server.as_deref(), &self.catalog)
            .map_err(|e| invalid(&e.to_string()))?;
        let args = CValue::Obj(params);
        let envelope = match id {
            CMD_SEARCH_TOOLS => runner.search_tools(&args),
            CMD_DESCRIBE_TOOL => runner.describe_tool(&args),
            CMD_ENABLE_TOOLS => runner.enable_tools(&args),
            CMD_INVOKE_READONLY => {
                let (target, mut inner) = runner.prepare_readonly(&args).map_err(|env| failure(*env))?;
                // A CLI/Python port cannot emulate the MCP request-only adapter.
                // Never turn such a target into a direct human or script invocation.
                if target.tool.kind != fid_mcp::ToolKind::Direct {
                    return Err(BusError::Policy(
                        PolicyReason::ClassForbidden,
                        Detail::new(&format!("tool {} is request-only", target.tool.name)),
                    ));
                }
                if matches!(target.tool.command.as_str(), CMD_SEARCH_TOOLS | CMD_DESCRIBE_TOOL) {
                    if let CValue::Obj(fields) = &mut inner {
                        fields.insert("server".into(), CValue::Str(runner.profile().name.clone()));
                    }
                }
                // Do not reenter a locked bus. Only this successful, sanitized handoff
                // can cause the authenticated port to issue a second call below.
                return Ok(CValue::Obj(BTreeMap::from([
                    ("command".into(), CValue::Str(target.tool.command.as_str().to_owned())),
                    ("args".into(), inner),
                ])));
            }
            _ => return Err(invariant()),
        };
        match envelope.result {
            Some(value) => Ok(value),
            None => Err(failure(envelope)),
        }
    }
}

fn invalid(message: &str) -> BusError {
    BusError::Validation(ValidationReason::Schema, Detail::new(message))
}

fn invariant() -> BusError {
    BusError::Internal(InternalReason::InvariantViolated, Detail::new("invalid disclosure reply"))
}

fn failure(env: Envelope) -> BusError {
    let Some(error) = env.error else { return invariant() };
    let detail = Detail::new(&error.message);
    match error.code {
        ErrorCode::NotFound => BusError::NotFound(NotFoundReason::UnknownCommand, detail),
        ErrorCode::NoMcpSession => BusError::Precondition(PreconditionReason::CapabilityMissing, detail),
        ErrorCode::BadCursor => BusError::Validation(ValidationReason::BadToken, detail),
        ErrorCode::PolicyRefused => BusError::Policy(PolicyReason::ClassForbidden, detail),
        ErrorCode::RawPathRefused => BusError::Policy(PolicyReason::RawPathRefused, detail),
        ErrorCode::ValidationError => invalid(&error.message),
        _ => invariant(),
    }
}

/// Recheck the read ceiling against the actual command table. The port retains
/// its own principal, channel, roots and project. Both calls use the bus's
/// normal R0/R1 policy, parameter validation and Activity Log routing.
pub(crate) fn finish_read(
    composition: &Composition,
    port: &mut dyn BusPort,
    reply: ApiReply,
    unavailable: &ApiError,
) -> ApiReply {
    let ApiReply::Computed { result } = reply else { return reply };
    let refuse =
        || ApiReply::Failed(to_api_error(&invariant(), ApiStage::Handler).unwrap_or_else(|_| unavailable.clone()));
    let Some(CValue::Obj(mut data)) = result else { return refuse() };
    let Some(CValue::Str(id)) = data.remove("command") else { return refuse() };
    let Some(params @ CValue::Obj(_)) = data.remove("args") else { return refuse() };
    let Ok(command) = CommandId::parse(&id) else { return refuse() };
    let Some(def) = composition.def(&id) else { return refuse() };
    if id == CMD_INVOKE_READONLY || !matches!(def.side_effect, SideEffect::R0 | SideEffect::R1) {
        return refuse();
    }
    let target = BusCall { command, params, dry_run: false };
    let response = port.call(&target);
    if !matches!(response, ApiReply::Computed { .. }) {
        return match response {
            ApiReply::Failed(_) => response,
            _ => refuse(),
        };
    }
    // The tracker correlates the outer request by command ID. Preserve the
    // target's own complete envelope as the dispatcher result.
    let envelope = envelope_for(&target.command, &response);
    ApiReply::Computed { result: Some(envelope.to_value()) }
}
