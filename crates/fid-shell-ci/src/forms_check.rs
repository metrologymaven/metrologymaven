//! Manifest-wide schema-to-form CI completeness check (`VIZ.SHELL.PALETTE.FORMS`, `REQ-003`, `AC-1`).
//!
//! Verifies that EVERY command in a canonical `CORE.REG.MAN` manifest compiles cleanly through
//! `fid_shell::palette::forms::check_manifest_forms` with zero unsupported-construct placeholders.

use fid_shell::{
    check_manifest_forms, FormError, ManifestFormAudit, QuantityCatalog, MAX_MANIFEST_BYTES,
    MAX_QUANTITY_CATALOGUE_BYTES,
};
use std::fmt;
use std::fs::{self, File};
use std::io::Read as _;
use std::path::Path;

/// Typed errors returned by `forms-check` when inputs cannot be read or fail manifest/catalogue checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormsCheckError {
    /// Manifest or catalogue file could not be read, was a symlink, or exceeded byte limits.
    Io(String),
    /// Quantity catalogue failed validation.
    InvalidCatalogue(String),
    /// Registry manifest failed canonical validation or digest verification.
    InvalidManifest(String),
    /// JSON serialization error.
    Serialization(String),
}

impl FormsCheckError {
    /// Stable machine-readable error code.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Io(_) => "Io",
            Self::InvalidCatalogue(_) => "InvalidCatalogue",
            Self::InvalidManifest(_) => "InvalidManifest",
            Self::Serialization(_) => "Serialization",
        }
    }
}

impl fmt::Display for FormsCheckError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(msg) => write!(f, "Io: {msg}"),
            Self::InvalidCatalogue(msg) => write!(f, "InvalidCatalogue: {msg}"),
            Self::InvalidManifest(msg) => write!(f, "InvalidManifest: {msg}"),
            Self::Serialization(msg) => write!(f, "Serialization: {msg}"),
        }
    }
}

impl std::error::Error for FormsCheckError {}

fn read_regular_file_bounded(path: &Path, limit: usize) -> Result<Vec<u8>, FormsCheckError> {
    let meta = fs::symlink_metadata(path)
        .map_err(|e| FormsCheckError::Io(format!("cannot inspect {}: {e}", path.display())))?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(FormsCheckError::Io(format!("{} must be a regular file (symlinks refused)", path.display())));
    }
    if meta.len() > limit as u64 {
        return Err(FormsCheckError::Io(format!(
            "{} ({} bytes) exceeds {} byte limit",
            path.display(),
            meta.len(),
            limit
        )));
    }
    let file = File::open(path).map_err(|e| FormsCheckError::Io(format!("cannot open {}: {e}", path.display())))?;
    let mut buf = Vec::with_capacity(usize::try_from(meta.len()).unwrap_or(0).min(limit));
    let mut reader = file.take((limit as u64).saturating_add(1));
    reader.read_to_end(&mut buf).map_err(|e| FormsCheckError::Io(format!("cannot read {}: {e}", path.display())))?;
    if buf.len() > limit {
        return Err(FormsCheckError::Io(format!("{} exceeded {} byte limit while reading", path.display(), limit)));
    }
    Ok(buf)
}

/// Loads an optional `fid-quantity-catalogue/1` (or defaults to `QuantityCatalog::geo_frame()`)
/// and audits EVERY command in `manifest_path`.
pub fn run_forms_check_on_file(
    manifest_path: &Path,
    catalogue_path: Option<&Path>,
) -> Result<ManifestFormAudit, FormsCheckError> {
    let catalogue = match catalogue_path {
        Some(path) => {
            let bytes = read_regular_file_bounded(path, MAX_QUANTITY_CATALOGUE_BYTES)?;
            QuantityCatalog::from_catalogue_json(&bytes)
                .map_err(|e| FormsCheckError::InvalidCatalogue(e.to_string()))?
        }
        None => QuantityCatalog::geo_frame(),
    };
    let manifest_bytes = read_regular_file_bounded(manifest_path, MAX_MANIFEST_BYTES)?;
    run_forms_check_on_bytes(&manifest_bytes, &catalogue)
}

/// Audits EVERY command in canonical `CORE.REG.MAN` `manifest_bytes` against `catalogue`.
pub fn run_forms_check_on_bytes(
    manifest_bytes: &[u8],
    catalogue: &QuantityCatalog,
) -> Result<ManifestFormAudit, FormsCheckError> {
    check_manifest_forms(manifest_bytes, catalogue).map_err(|e| match e {
        FormError::InvalidCatalogue(msg) => FormsCheckError::InvalidCatalogue(msg),
        FormError::Serialization(msg) => FormsCheckError::Serialization(msg),
        other => FormsCheckError::InvalidManifest(other.to_string()),
    })
}
