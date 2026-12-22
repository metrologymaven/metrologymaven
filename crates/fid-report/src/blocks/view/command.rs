//! Set a view from project artifacts and journal the pinned payload for exact replay.

use super::{caption, named_view_id, ViewArtifacts, ViewError, ViewPayload, MAX_CAPTION_BYTES};
use crate::doc::defs::ID_PATTERN;
use crate::doc::model::parse_canonical_uuid;
use crate::doc::{
    BlockId, KindRegistry, Op, PayloadError, ReportBackend, ReportError, ReportEvent, ReportId, StoredReport,
    SET_VIEW_BLOCK,
};
use fid_canon::CValue;
use fid_registry::{fid_command, fid_commands, CommandDef, DefError, FidSchema};
use fid_types::Digest;
use std::collections::BTreeMap;

pub const CLI_SET_VIEW: &str = "set-view-block";

/// The host supplies a store scoped to the same project as the report backend.
pub struct ViewCmdCtx<'a> {
    pub backend: &'a mut dyn ReportBackend,
    pub kinds: &'a KindRegistry,
    pub artifacts: &'a dyn ViewArtifacts,
}

#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct SetViewBlockParams {
    #[fid(description = "Report ID (UUIDv7).", pattern = ID_PATTERN)]
    pub report: String,
    #[fid(description = "View block ID (UUIDv7).", pattern = ID_PATTERN)]
    pub block: String,
    #[fid(description = "Saved NamedView ID (UUIDv7).", pattern = ID_PATTERN)]
    pub view: String,
    #[fid(description = "SHA-256 digest of the captured PNG.", pattern = Digest::PATTERN)]
    pub snapshot: String,
    #[fid(description = "Optional untrusted caption, at most 256 UTF-8 bytes.", max_length = MAX_CAPTION_BYTES)]
    pub caption: Option<String>,
}

impl SetViewBlockParams {
    /// Both entry points bound user-controlled text before copying it.
    fn read<'a>(get: impl Fn(&str) -> Option<&'a str>) -> Result<Self, ViewError> {
        let required = |key, limit| {
            let s = get(key).ok_or(ViewError::BadParams("missing or non-string view parameter"))?;
            if s.len() > limit {
                return Err(ViewError::BadParams("view parameter too long"));
            }
            Ok(s.to_owned())
        };
        let text = get("caption");
        if text.is_some_and(|s| s.len() > MAX_CAPTION_BYTES) {
            return Err(ReportError::InvalidBlockPayload(PayloadError::new("/caption", "too_long")).into());
        }
        Ok(Self {
            report: required("report", 36)?,
            block: required("block", 36)?,
            view: required("view", 36)?,
            snapshot: required("snapshot", Digest::TOMBSTONE.as_str().len())?,
            caption: text.map(str::to_owned),
        })
    }

    pub fn from_value(params: &CValue) -> Result<Self, ViewError> {
        let CValue::Obj(o) = params else {
            return Err(ViewError::BadParams("params is not an object"));
        };
        if o.keys().any(|k| !matches!(k.as_str(), "report" | "block" | "view" | "snapshot" | "caption")) {
            return Err(ViewError::BadParams("unknown view parameter"));
        }
        if !matches!(o.get("caption"), None | Some(CValue::Null | CValue::Str(_))) {
            return Err(ViewError::BadParams("caption must be text or null"));
        }
        Self::read(|key| match o.get(key) {
            Some(CValue::Str(s)) => Some(s.as_str()),
            _ => None,
        })
    }
}

#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct SetViewBlockResult {
    #[fid(description = "Updated view block ID (UUIDv7).", pattern = ID_PATTERN)]
    pub block_id: String,
    #[fid(description = "SHA-256 digest of the stored report after the update.", pattern = Digest::PATTERN)]
    pub report_digest: String,
}

impl SetViewBlockResult {
    pub fn to_value(&self) -> CValue {
        CValue::Obj(BTreeMap::from([
            ("block_id".into(), CValue::Str(self.block_id.clone())),
            ("report_digest".into(), CValue::Str(self.report_digest.clone())),
        ]))
    }
}

#[fid_command(
    id = "report.set_view_block",
    major = 1,
    title = "Set view block",
    description = "Checks a saved view and captured PNG, then journals their digests and the capture manifest digest.",
    side_effect = W2,
    mcp_projection = Exposed,
    determinism = D0,
    idempotency = None,
    fs_effect = None,
    undo = HeadMove,
    preconditions = [],
    effects = [SET_VIEW_BLOCK],
    algorithms = [],
    exposure = [Cli, Mcp],
    lifecycle(state = "active", since = "2026-12-14"),
    web = Available,
)]
pub fn set_view_block(ctx: &mut ViewCmdCtx<'_>, params: SetViewBlockParams) -> Result<SetViewBlockResult, ViewError> {
    let report = parse_canonical_uuid(&params.report).ok_or(ViewError::BadParams("invalid report UUID"))?;
    let block = parse_canonical_uuid(&params.block).ok_or(ViewError::BadParams("invalid block UUID"))?;
    let report = ReportId::new(report).ok_or(ReportError::NotFound(report))?;
    let block = BlockId::new(block).ok_or(ReportError::NotFound(block))?;
    if ctx.artifacts.project() != ctx.backend.project() {
        return Err(ViewError::ViewNotFound { block });
    }
    let view_id = named_view_id(&params.view).map_err(ReportError::InvalidBlockPayload)?;
    let snapshot_digest = Digest::parse(&params.snapshot)
        .map_err(|_| ReportError::InvalidBlockPayload(PayloadError::new("/snapshot", "invalid_digest")))?;
    let caption = params.caption.as_deref().map(caption).transpose().map_err(ReportError::InvalidBlockPayload)?;

    // Neither the view digest nor the manifest is trusted to the caller.
    let (view_digest, manifest_digest) =
        ctx.artifacts.verify(&view_id, &snapshot_digest).ok_or(ViewError::ViewNotFound { block })?;
    let payload = ViewPayload { view_id, view_digest, snapshot_digest, manifest_digest, caption }
        .to_canonical()
        .map_err(ReportError::InvalidBlockPayload)?;
    let stored = ctx.backend.load(&report)?.ok_or(ReportError::NotFound(report.uuid()))?;
    let current = stored.open(&report, ctx.kinds)?;
    let op = Op::SetViewBlock { report, block, payload };
    let next = StoredReport::of(&op.apply(Some(current), ctx.kinds)?)?;
    let digest = next.digest;
    ctx.backend.commit(&report, next, ReportEvent::new(op, digest))?;
    Ok(SetViewBlockResult { block_id: block.uuid().to_string(), report_digest: digest.as_str().into() })
}

fid_commands![set_view_block];

pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    Ok(declarations().into_iter().map(|d| d.def).collect())
}

/// JSON and MCP entry point for report.set_view_block@1.
pub fn execute_set_view_block(ctx: &mut ViewCmdCtx<'_>, params: &CValue) -> Result<CValue, ViewError> {
    set_view_block(ctx, SetViewBlockParams::from_value(params)?).map(|r| r.to_value())
}

/// CLI entry point. An omitted caption clears the previous caption.
pub fn invoke_cli(ctx: &mut ViewCmdCtx<'_>, args: &[&str]) -> Result<CValue, ViewError> {
    let Some((&CLI_SET_VIEW, mut rest)) = args.split_first() else {
        return Err(ViewError::BadParams("expected set-view-block"));
    };
    let mut options = BTreeMap::new();
    let mut json = false;
    while let Some((&flag, tail)) = rest.split_first() {
        rest = tail;
        let key = match flag {
            "--json" if !json => {
                json = true;
                continue;
            }
            "--report" => "report",
            "--block" => "block",
            "--view" => "view",
            "--snapshot" => "snapshot",
            "--caption" => "caption",
            _ => return Err(ViewError::BadParams("unknown or repeated option")),
        };
        let Some((&value, tail)) = rest.split_first() else {
            return Err(ViewError::BadParams("option without value"));
        };
        rest = tail;
        if options.insert(key, value).is_some() {
            return Err(ViewError::BadParams("repeated option"));
        }
    }
    let params = SetViewBlockParams::read(|key| options.get(key).copied())?;
    set_view_block(ctx, params).map(|r| r.to_value())
}
