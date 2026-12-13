//! The metadata record of an export: which report it shows, and what made it.
//!
//! It holds no time, host or user, so the same resolved report and renderer give the same bytes
//! (`REQ-RPT.OUTPUT.META-002`).

use crate::sink::ExportError;
use fid_canon::{to_canonical_bytes, CValue};
use fid_report::bind::{FormatterVersion, ResolvedReport};
use fid_types::Digest;

/// The `schema` member of the record.
pub const EXPORT_META_SCHEMA: &str = "export_meta@1";

/// Most bytes of a renderer ID or version.
const MAX_RENDERER_BYTES: usize = 64;

/// The renderer that made the file, such as `pdf` at `1.0.0`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RendererVersion {
    id: String,
    version: String,
}

impl RendererVersion {
    /// Each is 1 to 64 ASCII letters, digits, `.`, `_`, `-` and `+`. They are constants of the exporter:
    /// nothing about the time, the computer or the person belongs here (REQ-RPT.OUTPUT.META-002).
    pub fn new(id: &str, version: &str) -> Result<RendererVersion, ExportError> {
        for text in [id, version] {
            if text.is_empty()
                || text.len() > MAX_RENDERER_BYTES
                || !text.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-+".contains(&b))
            {
                return Err(ExportError::RendererInvalid);
            }
        }
        Ok(RendererVersion { id: id.to_owned(), version: version.to_owned() })
    }
}

/// The metadata record (`REQ-RPT.OUTPUT.META-001`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportMeta {
    report_digest: Digest,
    /// Template ID and version.
    template: Option<(String, u32)>,
    kernel_version: String,
    /// Sorted, each once.
    formatters: Vec<FormatterVersion>,
    renderer: RendererVersion,
}

impl ExportMeta {
    pub fn new(resolved: &ResolvedReport, renderer: RendererVersion) -> ExportMeta {
        let from = &resolved.provenance;
        let mut formatters = from.formatters.clone();
        formatters.sort();
        formatters.dedup();
        ExportMeta {
            report_digest: resolved.digest,
            template: from.template.as_ref().map(|t| (t.id.to_string(), t.version)),
            kernel_version: from.kernel_version.clone(),
            formatters,
            renderer,
        }
    }

    /// The record as RFC 8785 canonical JSON.
    pub fn to_canonical_bytes(&self) -> Result<Vec<u8>, ExportError> {
        let text = |s: &str| CValue::Str(s.to_owned());
        let version = |id: &str, version: &str| object([("id", text(id)), ("version", text(version))]);
        let template = self.template.as_ref().map(|(id, v)| version(id, &v.to_string()));
        let record = object([
            ("formatters", CValue::Arr(self.formatters.iter().map(FormatterVersion::to_value).collect())),
            ("kernel_version", text(&self.kernel_version)),
            ("renderer", version(&self.renderer.id, &self.renderer.version)),
            ("report_digest", text(self.report_digest.as_str())),
            ("schema", text(EXPORT_META_SCHEMA)),
            ("template", template.unwrap_or(CValue::Null)),
        ]);
        to_canonical_bytes(&record).map_err(|_| ExportError::Io { kind: "canonical_json" })
    }
}

fn object<const N: usize>(members: [(&str, CValue); N]) -> CValue {
    CValue::Obj(members.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}
