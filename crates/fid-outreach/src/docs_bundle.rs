//! OUTR.DOCS.FRAME.BUNDLE. Deterministic, single-edition offline archives.

use crate::docs_build;
use crate::qa::a11y::html;
use crate::search_index::{MAX_PAGE_BYTES, MAX_TOTAL_INPUT_BYTES};
use flate2::{write::DeflateEncoder, Compression};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;

const ALLOW: [&str; 13] =
    ["html", "css", "js", "json", "svg", "png", "jpg", "webp", "woff2", "vtt", "txt", "webm", "mp4"];

#[derive(Debug)]
pub enum Error {
    Refused(String),
    Unreadable(String),
    Output(std::io::Error),
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::Output(e)
    }
}

impl From<docs_build::BuildError> for Error {
    fn from(e: docs_build::BuildError) -> Self {
        Self::Unreadable(e.to_string())
    }
}

fn absolute(value: &str, external_link: bool) -> bool {
    let value = value.trim().replace(['\t', '\r', '\n'], "");
    if value.starts_with(['/', '\\']) {
        return true;
    }
    // Readers may follow ordinary external links, but no resource may require a network.
    match url::Url::parse(&value) {
        Ok(url) => {
            !external_link
                || !matches!(url.scheme(), "https" | "http" | "mailto")
                || url.host_str().is_some_and(|host| host.trim_end_matches('.') == "docs.metrologymaven.io")
        }
        Err(url::ParseError::RelativeUrlWithoutBase) => false,
        Err(_) => true,
    }
}

fn validate_html(rel: &str, data: &[u8]) -> Result<(), Error> {
    let text = std::str::from_utf8(data).map_err(|e| Error::Unreadable(format!("{rel}: {e}")))?;
    let doc = html::parse(text).map_err(|e| Error::Unreadable(format!("{rel}: {e:?}")))?;
    for (_, el) in doc.elements() {
        for attr in ["href", "src"] {
            if el.attr(attr).is_some_and(|v| absolute(v, el.name == "a" && attr == "href")) {
                return Err(Error::Refused(format!("absolute_link {rel}:{}", el.line)));
            }
        }
    }
    Ok(())
}

// One fixed ZIP32 layout. The writer checks every variable-size field and never
// serializes local paths, clocks, filesystem modes, extra fields or comments.
#[derive(Default)]
struct Archive {
    data: Vec<u8>,
    directory: Vec<u8>,
    entries: u16,
}

fn too_large() -> Error {
    Error::Refused("edition exceeds the ZIP32 size or entry limit".into())
}

fn length(data: &[u8]) -> Result<[u8; 4], Error> {
    Ok(u32::try_from(data.len()).map_err(|_| too_large())?.to_le_bytes())
}

impl Archive {
    fn add(&mut self, name: &str, bytes: &[u8]) -> Result<(), Error> {
        self.entries = self.entries.checked_add(1).filter(|&n| n < u16::MAX).ok_or_else(too_large)?;
        let n = u16::try_from(name.len()).map_err(|_| too_large())?;
        let offset = length(&self.data)?;
        let mut compressor = DeflateEncoder::new(Vec::new(), Compression::new(6));
        compressor.write_all(bytes)?;
        let compressed = compressor.finish()?;

        let mut header = Vec::with_capacity(26);
        // Version 2.0, UTF-8 flag, deflate, midnight, 1980-01-01 (DOS date).
        for field in [20_u16, 0x0800, 8, 0, 0x21] {
            header.extend(field.to_le_bytes());
        }
        header.extend(crc32fast::hash(bytes).to_le_bytes());
        header.extend(length(&compressed)?);
        header.extend(length(bytes)?);
        header.extend(n.to_le_bytes());
        header.extend([0; 2]); // no extra field

        self.data.extend(b"PK\x03\x04");
        self.data.extend_from_slice(&header);
        self.data.extend(name.as_bytes());
        self.data.extend(compressed);

        self.directory.extend(b"PK\x01\x02");
        self.directory.extend([20, 3]); // made by Unix 2.0
        self.directory.extend(header);
        self.directory.extend([0; 6]); // no comment, disk number or internal attributes
        self.directory.extend((0o100644_u32 << 16).to_le_bytes());
        self.directory.extend(offset);
        self.directory.extend(name.as_bytes());
        Ok(())
    }

    fn finish(mut self) -> Result<Vec<u8>, Error> {
        let start = length(&self.data)?;
        let size = length(&self.directory)?;
        self.data.extend(self.directory);
        self.data.extend(b"PK\x05\x06");
        self.data.extend([0; 4]);
        self.data.extend(self.entries.to_le_bytes());
        self.data.extend(self.entries.to_le_bytes());
        self.data.extend(size);
        self.data.extend(start);
        self.data.extend([0; 2]);
        Ok(self.data)
    }
}

/// Validate and pack before creating any output, including the destination directory.
pub fn run(edition: &Path, out: &Path) -> Result<String, Error> {
    let release = edition
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| crate::ref_pages::valid_release(s))
        .ok_or_else(|| Error::Unreadable("invalid edition folder name".into()))?;
    docs_build::ensure_real_dir(edition)?;
    let mut files = BTreeMap::new();
    docs_build::walk_files(edition, "", 0, &mut 0, &mut files)?;
    for name in files.keys() {
        if !name.rsplit_once('.').is_some_and(|(_, ext)| ALLOW.contains(&ext.to_ascii_lowercase().as_str())) {
            return Err(Error::Refused(format!("not_static {name}")));
        }
    }
    if !files.contains_key("index.html") {
        return Err(Error::Refused("missing index.html".into()));
    }

    let root = format!("docs-{release}");
    let mut zip = Archive::default();
    let mut remaining = MAX_TOTAL_INPUT_BYTES as usize;
    for (rel, path) in files {
        let html = rel.to_ascii_lowercase().ends_with(".html");
        let limit = if html { remaining.min(MAX_PAGE_BYTES) } else { remaining };
        let data = docs_build::read_bytes_bounded(&path, limit)?;
        remaining -= data.len();
        if html {
            validate_html(&rel, &data)?;
        }
        zip.add(&format!("{root}/{rel}"), &data)?;
    }
    let bytes = zip.finish()?;
    let name = format!("{root}.zip");
    let checksum = format!("{:x}  {name}\n", Sha256::digest(&bytes));
    std::fs::create_dir_all(out)?;
    docs_build::ensure_real_dir(out)?;
    docs_build::publish(&out.join(&name), &bytes)?;
    docs_build::publish(&out.join(format!("{name}.sha256")), checksum.as_bytes())?;
    Ok(checksum)
}
