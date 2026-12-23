//! The metadata record of an export: which report it shows, and what made it.
//!
//! It holds no time, host or user, so the same resolved report and renderer give the same bytes
//! (`REQ-RPT.OUTPUT.META-002`).

use crate::sink::ExportError;
use fid_canon::{to_canonical_bytes, CValue};
use fid_report::bind::{FormatterVersion, ResolvedReport};
use fid_types::Digest;
use std::collections::BTreeMap;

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

/// A file that an export of several files wrote beside its record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportedFile {
    pub name: String,
    pub bytes: u64,
    pub sha256: Digest,
}

impl ExportedFile {
    /// A file as the metadata record names it, or as the receipt in the journal does.
    pub fn from_value(file: &CValue) -> Option<ExportedFile> {
        let CValue::Obj(file) = file else { return None };
        let text = |key: &str| if let Some(CValue::Str(s)) = file.get(key) { Some(s.as_str()) } else { None };
        let bytes = match file.get("bytes")? {
            CValue::U64(bytes) => *bytes,
            _ => text("bytes")?.parse().ok()?,
        };
        Some(ExportedFile { name: text("name")?.to_owned(), bytes, sha256: Digest::parse(text("sha256")?).ok()? })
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
    /// Of an export of several files.
    files: Vec<ExportedFile>,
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
            files: vec![],
        }
    }

    /// Names the `files` that the export writes beside the record, so that a later one knows its own again.
    pub fn with_files(mut self, files: Vec<ExportedFile>) -> ExportMeta {
        self.files = files;
        self
    }

    /// The files that the record `bytes` names. None if it is no record of an export or an older one, which does not
    /// say what it wrote.
    pub fn files_in(bytes: &[u8]) -> Option<Vec<ExportedFile>> {
        let CValue::Obj(record) = fid_canon::parse(bytes).ok()? else { return None };
        if record.get("schema") != Some(&CValue::Str(EXPORT_META_SCHEMA.to_owned())) {
            return None;
        }
        let Some(CValue::Arr(files)) = record.get("files") else { return None };
        files.iter().map(ExportedFile::from_value).collect()
    }

    /// The record as RFC 8785 canonical JSON.
    pub fn to_canonical_bytes(&self) -> Result<Vec<u8>, ExportError> {
        let text = |s: &str| CValue::Str(s.to_owned());
        let version = |id: &str, version: &str| object([("id", text(id)), ("version", text(version))]);
        let template = self.template.as_ref().map(|(id, v)| version(id, &v.to_string()));
        let mut record = BTreeMap::from([
            ("formatters", CValue::Arr(self.formatters.iter().map(FormatterVersion::to_value).collect())),
            ("kernel_version", text(&self.kernel_version)),
            ("renderer", version(&self.renderer.id, &self.renderer.version)),
            ("report_digest", text(self.report_digest.as_str())),
            ("schema", text(EXPORT_META_SCHEMA)),
            ("template", template.unwrap_or(CValue::Null)),
        ]);
        let file = |f: &ExportedFile| {
            let bytes = f.bytes.to_string();
            object([("bytes", text(&bytes)), ("name", text(&f.name)), ("sha256", text(f.sha256.as_str()))])
        };
        if !self.files.is_empty() {
            record.insert("files", CValue::Arr(self.files.iter().map(file).collect()));
        }
        let record = CValue::Obj(record.into_iter().map(|(key, value)| (key.to_owned(), value)).collect());
        to_canonical_bytes(&record).map_err(|_| ExportError::Io { kind: "canonical_json" })
    }
}

fn object<const N: usize>(members: [(&str, CValue); N]) -> CValue {
    CValue::Obj(members.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}
