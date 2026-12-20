//! Digest-pinned, bounded font resolution. The rendering layer alone parses programs.
use fid_store::cas::{BlobStore, CasError};
use fid_types::Digest;
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FontRef {
    pub family: String,
    pub style: String,
    #[serde(with = "super::wire_digest")]
    pub digest: Digest,
}
pub struct BundledFont {
    pub family: &'static str,
    pub style: &'static str,
    pub digest: &'static str,
    pub bytes: &'static [u8],
}
pub fn bundled() -> &'static [BundledFont] {
    &[
        BundledFont {
            family: env!("REPORT_FONT_0_FAMILY"),
            style: env!("REPORT_FONT_0_STYLE"),
            digest: env!("REPORT_FONT_0_DIGEST"),
            bytes: include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/", env!("REPORT_FONT_0_ASSET"))),
        },
        BundledFont {
            family: env!("REPORT_FONT_1_FAMILY"),
            style: env!("REPORT_FONT_1_STYLE"),
            digest: env!("REPORT_FONT_1_DIGEST"),
            bytes: include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/", env!("REPORT_FONT_1_ASSET"))),
        },
        BundledFont {
            family: env!("REPORT_FONT_2_FAMILY"),
            style: env!("REPORT_FONT_2_STYLE"),
            digest: env!("REPORT_FONT_2_DIGEST"),
            bytes: include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/", env!("REPORT_FONT_2_ASSET"))),
        },
        BundledFont {
            family: env!("REPORT_FONT_3_FAMILY"),
            style: env!("REPORT_FONT_3_STYLE"),
            digest: env!("REPORT_FONT_3_DIGEST"),
            bytes: include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/", env!("REPORT_FONT_3_ASSET"))),
        },
    ]
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FontError {
    Missing { family: String, style: String },
    TooLarge,
}
impl FontError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Missing { .. } => "report.font_missing",
            Self::TooLarge => "report.font_too_large",
        }
    }
}
fn missing(family: &str, style: &str) -> FontError {
    FontError::Missing { family: family.into(), style: style.into() }
}
pub fn reference(family: &str, style: &str) -> Result<FontRef, FontError> {
    let f = bundled().iter().find(|f| f.family == family && f.style == style).ok_or_else(|| missing(family, style))?;
    Ok(FontRef {
        family: family.into(),
        style: style.into(),
        digest: Digest::parse(f.digest).map_err(|_| missing(family, style))?,
    })
}
pub fn resolve(r: &FontRef, store: Option<&BlobStore>) -> Result<Vec<u8>, FontError> {
    let absent = || missing(&r.family, &r.style);
    if let Some(f) =
        bundled().iter().find(|v| v.digest == r.digest.as_str() && v.family == r.family && v.style == r.style)
    {
        return Ok(f.bytes.to_vec());
    }
    let bytes = store.ok_or_else(absent)?.read_object(&r.digest, super::font_check::MAX).map_err(|e| match e {
        CasError::OutOfRange { .. } => FontError::TooLarge,
        _ => absent(),
    })?;
    if Digest::from_bytes(fid_canon::digest_bytes(&bytes).0) != r.digest {
        return Err(absent());
    }
    Ok(bytes)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::style::font_check::check;
    use fid_store::cas::PutOpts;
    #[test]
    fn bundled_and_missing() {
        for f in bundled() {
            let mut r = reference(f.family, f.style).unwrap();
            assert_eq!(resolve(&r, None).unwrap(), f.bytes);
            assert!(check(&["MIT"], "LicenseRef-Proprietary", f.digest, f.bytes).is_err());
            assert!(check(&["MIT"], "MIT", f.digest, b"wrong").is_err());
            r.digest = Digest::from_bytes([1; 32]);
            assert_eq!(resolve(&r, None), Err(missing(f.family, f.style)));
        }
        let default_module = include_str!("defaults.rs");
        assert!(!default_module.contains("pt\"") && !default_module.contains("\"#"));
    }
    #[test]
    fn actual_blob_store() {
        let dir = std::env::temp_dir().join(format!("print-fonts-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let store = BlobStore::open(&dir).unwrap();
        let mut r = FontRef {
            family: "Project".into(),
            style: "Regular".into(),
            digest: store.put_bytes(b"never parsed", PutOpts { durable: false }).unwrap().digest(),
        };
        assert_eq!(resolve(&r, Some(&store)).unwrap(), b"never parsed");
        let blob = store.put_bytes(&vec![7; 40 * 1024 * 1024], PutOpts { durable: false }).unwrap();
        r.digest = blob.digest();
        assert_eq!(resolve(&r, Some(&store)), Err(FontError::TooLarge));
        drop(store);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
