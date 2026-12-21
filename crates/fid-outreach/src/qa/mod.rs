//! Static-site quality gates (spec node `OUTR.SITE.QA`).

pub mod a11y;
pub mod crawl;

pub mod run;

/// Stable RFC 8785 serialization with a bounded conversion.
pub fn canonical(value: &serde_json::Value) -> Result<Vec<u8>, String> {
    let bytes = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    let parsed = fid_canon::parse_with_limits(&bytes, 64 * 1024 * 1024, 24).map_err(|e| e.to_string())?;
    fid_canon::to_canonical_bytes(&parsed).map_err(|e| e.to_string())
}
