//! Restorable report views (RPT.MODEL.BLOCKS.VIEW). The stored object pins a
//! NamedView and its capture by digest. Rendering and restoration belong to VIZ.

mod command;
pub mod store;

pub use crate::bind::r#gen::{ViewBlockKind, ViewBlockResolver, VIEW_KIND_ID, VIEW_SCHEMA};
pub use crate::bind::BindError as ViewError;
pub use command::{
    command_defs, execute_set_view_block, invoke_cli, set_view_block, SetViewBlockParams, SetViewBlockResult,
    ViewCmdCtx, CLI_SET_VIEW,
};
pub use store::ViewArtifacts;

use crate::bind::{is_bit_pattern, Binding, Ref};
use crate::doc::model::parse_canonical_uuid;
use crate::doc::{is_v7, Block, BlockKind, CanonicalJson, PayloadError, Text, Untrusted};
use fid_canon::CValue;
use fid_project::Uuid;
use fid_types::Digest;
use std::collections::BTreeMap;

pub const MAX_CAPTION_BYTES: usize = 256;

/// NamedView records have UUIDv7 IDs (VIZ.VIEW.NAMED.STORE).
fn named_view_id(s: &str) -> Result<Uuid, PayloadError> {
    parse_canonical_uuid(s).filter(is_v7).ok_or_else(|| PayloadError::new("/view_id", "invalid_uuid"))
}

fn caption(text: &str) -> Result<Untrusted<Text>, PayloadError> {
    if text.len() > MAX_CAPTION_BYTES {
        return Err(PayloadError::new("/caption", "too_long"));
    }
    // The generic binding engine refuses a literal bit pattern anywhere in a layout.
    if is_bit_pattern(text) {
        return Err(PayloadError::new("/caption", "bit_pattern"));
    }
    Untrusted::text(text).map_err(|_| PayloadError::new("/caption", "invalid_text"))
}

/// Pinned view payload v1. No generic binding or image bytes are stored here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewPayload {
    pub view_id: Uuid,
    pub view_digest: Digest,
    pub snapshot_digest: Digest,
    pub manifest_digest: Digest,
    pub caption: Option<Untrusted<Text>>,
}

impl ViewPayload {
    /// Any pin requires the full, closed schema. A damaged pinned payload
    /// cannot silently fall back to the old reference-only resolution.
    pub(crate) fn is_pinned(value: &CValue) -> bool {
        matches!(value, CValue::Obj(o) if ["view_digest", "snapshot_digest", "manifest_digest"].iter().any(|k| o.contains_key(*k)))
    }

    /// Live additions use the current caption rules even for reference-only
    /// blocks. Historical reference-only documents use the original kind
    /// validator during replay and remain readable.
    pub fn for_add(value: &CValue) -> Result<Option<Self>, PayloadError> {
        if Self::is_pinned(value) {
            return Self::from_value(value).map(Some);
        }
        let CValue::Obj(fields) = value else { return Err(PayloadError::new("", "not_object")) };
        if let Some(CValue::Str(text)) = fields.get("caption") {
            caption(text)?;
        }
        Ok(None)
    }

    /// Preserve the view block's existing string-or-null caption on the wire.
    pub fn to_value(&self) -> CValue {
        CValue::Obj(BTreeMap::from([
            ("schema".into(), CValue::Str(VIEW_SCHEMA.into())),
            ("view_id".into(), CValue::Str(self.view_id.to_string())),
            ("view_digest".into(), CValue::Str(self.view_digest.as_str().into())),
            ("snapshot_digest".into(), CValue::Str(self.snapshot_digest.as_str().into())),
            ("manifest_digest".into(), CValue::Str(self.manifest_digest.as_str().into())),
            (
                "caption".into(),
                self.caption.as_ref().map_or(CValue::Null, |c| CValue::Str(c.untrusted_value().as_str().into())),
            ),
        ]))
    }

    /// Every key is required. Partial captures cannot be mistaken for pinned ones.
    pub fn from_value(v: &CValue) -> Result<Self, PayloadError> {
        let CValue::Obj(o) = v else {
            return Err(PayloadError::new("", "not_object"));
        };
        if o.len() != 6 {
            return Err(PayloadError::new("", "unexpected_keys"));
        }
        if !matches!(o.get("schema"), Some(CValue::Str(s)) if s == VIEW_SCHEMA) {
            return Err(PayloadError::new("/schema", "bad_schema"));
        }
        let Some(CValue::Str(id)) = o.get("view_id") else {
            return Err(PayloadError::new("/view_id", "invalid_uuid"));
        };
        let digest = |key: &str, field: &str| match o.get(key) {
            Some(CValue::Str(s)) => Digest::parse(s).map_err(|_| PayloadError::new(field, "invalid_digest")),
            _ => Err(PayloadError::new(field, "invalid_digest")),
        };
        Ok(Self {
            view_id: named_view_id(id)?,
            view_digest: digest("view_digest", "/view_digest")?,
            snapshot_digest: digest("snapshot_digest", "/snapshot_digest")?,
            manifest_digest: digest("manifest_digest", "/manifest_digest")?,
            caption: match o.get("caption") {
                Some(CValue::Null) => None,
                Some(CValue::Str(s)) => Some(caption(s)?),
                _ => return Err(PayloadError::new("/caption", "expected_string_or_null")),
            },
        })
    }

    pub fn to_canonical(&self) -> Result<CanonicalJson, PayloadError> {
        let value = self.to_value();
        Self::from_value(&value)?;
        CanonicalJson::new(&value).ok_or_else(|| PayloadError::new("", "payload_bounds"))
    }
}

/// The GUI passes this ID to view.restore_view. Older reference-only documents
/// remain openable, provided their binding agrees with the stored target.
pub fn open_target(block: &Block) -> Option<Uuid> {
    if block.kind().as_str() != VIEW_KIND_ID || block.kind_version() != ViewBlockKind.version() {
        return None;
    }
    ViewBlockKind.validate(block.payload()).ok()?;
    let value = block.payload().value();
    let CValue::Obj(o) = value else { return None };
    let CValue::Str(id) = o.get("view_id")? else { return None };
    let target = parse_canonical_uuid(id)?;
    let binding = Binding::of_payload(value).ok()?;
    if binding.refs().iter().any(|r| matches!(r, Ref::NamedView(id) if *id != target)) {
        return None;
    }
    Some(target)
}
