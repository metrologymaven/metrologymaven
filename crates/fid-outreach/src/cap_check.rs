//! OUTR.SITE.CLAIM. Check explicit page claims against individual published parity rows.
//! A missing or inconsistent input prevents publication of a report.

mod scan;

use crate::qa::a11y::html::LineIndex;
use crate::site::import::read_bounded;
use fid_canon::{parse_with_budget, to_canonical_bytes, CValue};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

const MAX_FILE: u64 = 4 * 1024 * 1024;
const MAX_LINE: usize = 64 * 1024;
const MAX_PARITY: usize = 16 * 1024 * 1024;
const MAX_FINDINGS: usize = 20_000;
const MAX_ID: usize = 64;

/// A finding's natural order is also the report order. Keep repeated claims.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Finding {
    pub file: String,
    pub line: u32,
    pub id: String,
    pub kind: &'static str,
    pub release: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub release: String,
    pub findings: Vec<Finding>,
}

impl Report {
    pub fn exit_code(&self) -> u8 {
        u8::from(!self.findings.is_empty())
    }

    pub fn to_json(&self) -> Result<Vec<u8>, String> {
        let rows = self.findings.iter().map(|f| {
            CValue::Obj(BTreeMap::from([
                ("file".into(), CValue::Str(f.file.clone())),
                ("line".into(), CValue::Num(f64::from(f.line))),
                ("id".into(), CValue::Str(f.id.clone())),
                ("kind".into(), CValue::Str(f.kind.into())),
                ("release".into(), CValue::Str(f.release.clone())),
            ]))
        });
        to_canonical_bytes(&CValue::Obj(BTreeMap::from([
            ("release".into(), CValue::Str(self.release.clone())),
            ("findings".into(), CValue::Arr(rows.collect())),
        ])))
        .map_err(|e| e.to_string())
    }
}

// Same syntax as seeds/README.md and tools/scope.py's SEED_RE.
fn seed_id(s: &str) -> bool {
    if s.len() > MAX_ID {
        return false;
    }
    let mut parts = s.split('.');
    let upper = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_uppercase());
    parts.next().is_some_and(upper)
        && parts.next().is_some_and(upper)
        && parts.next().is_some_and(|n| (2..=3).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit()))
        && parts.next().is_none()
}

fn parse(data: &[u8]) -> Result<(String, BTreeMap<String, bool>), String> {
    let CValue::Obj(mut doc) = parse_with_budget(data, MAX_PARITY, 64, 500_000).map_err(|e| e.to_string())? else {
        return Err("expected an object".into());
    };
    let Some(CValue::Str(release)) = doc.remove("release") else { return Err("invalid release".into()) };
    if release.trim().is_empty() || release.len() > 256 || release.chars().any(char::is_control) {
        return Err("invalid release".into());
    }
    let Some(CValue::Arr(rows)) = doc.remove("rows") else { return Err("invalid rows".into()) };
    let mut index = BTreeMap::new();
    for row in rows {
        let CValue::Obj(mut fields) = row else { return Err("invalid row".into()) };
        let Some(CValue::Str(id)) = fields.remove("seed_id") else { return Err("invalid seed_id".into()) };
        let Some(CValue::Bool(live)) = fields.remove("live") else { return Err("invalid live flag".into()) };
        if !seed_id(&id) || index.insert(id, live).is_some() {
            return Err("invalid or duplicate seed_id".into());
        }
    }
    Ok((release, index))
}

fn metadata(path: &Path) -> Result<fs::Metadata, String> {
    let m = fs::symlink_metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    #[cfg(windows)]
    let linked = std::os::windows::fs::MetadataExt::file_attributes(&m) & 0x400 != 0;
    #[cfg(not(windows))]
    let linked = m.is_symlink();
    if linked {
        return Err(format!("{}: refusing linked input", path.display()));
    }
    Ok(m)
}

struct Check {
    index: BTreeMap<String, bool>,
    report: Report,
    entries_left: usize,
    bytes_left: usize,
}

impl Check {
    fn page(&mut self, path: &Path, file: &str, html: bool) -> Result<(), String> {
        let bytes = read_bounded(path, MAX_FILE).map_err(|e| e.to_string())?;
        self.bytes_left = self.bytes_left.checked_sub(bytes.len()).ok_or("source tree too large")?;
        let src = std::str::from_utf8(&bytes).map_err(|e| format!("{file}: {e}"))?;
        if src.contains('\0') || src.lines().any(|s| s.len() > MAX_LINE) {
            return Err(format!("{file}: NUL byte or line over {MAX_LINE} bytes"));
        }
        let lines = LineIndex::new(&bytes);
        let mut visit = |offset: usize, id: &str, well_formed: bool| {
            let kind = if !well_formed || !seed_id(id) {
                "malformed_tag"
            } else {
                match self.index.get(id) {
                    Some(true) => return Ok(()),
                    Some(false) => "not_live",
                    None => "unknown_capability",
                }
            };
            if self.report.findings.len() >= MAX_FINDINGS {
                return Err("too many capability findings".to_owned());
            }
            self.report.findings.push(Finding {
                file: file.to_owned(),
                line: lines.line_of(offset),
                id: id.chars().take(MAX_ID).collect(),
                kind,
                release: self.report.release.clone(),
            });
            Ok(())
        };
        if html {
            scan::html(src, &mut visit)
        } else {
            scan::markdown(src, &mut visit)
        }
    }

    fn walk(&mut self, root: &Path, prefix: &str, depth: usize) -> Result<(), String> {
        if depth > 64 {
            return Err(format!("{prefix}: source tree nested too deeply"));
        }
        let mut files = Vec::new();
        for entry in fs::read_dir(root).map_err(|e| format!("{prefix}: {e}"))? {
            self.entries_left = self.entries_left.checked_sub(1).ok_or("too many source entries")?;
            let entry = entry.map_err(|e| format!("{prefix}: {e}"))?;
            files.push(entry.path());
        }
        files.sort();
        for path in files {
            let name = path.file_name().and_then(|n| n.to_str()).ok_or("invalid source path")?;
            let file = format!("{prefix}/{name}");
            if file.len() > 1024 || file.chars().any(char::is_control) {
                return Err("invalid source path".into());
            }
            let m = metadata(&path)?;
            if m.is_dir() {
                self.walk(&path, &file, depth + 1)?;
            } else if !m.is_file() {
                return Err(format!("{file}: expected a regular file"));
            } else if let Some(ext) = path.extension().and_then(|s| s.to_str()) {
                let html = ext.eq_ignore_ascii_case("html");
                if html || ext.eq_ignore_ascii_case("md") {
                    self.page(&path, &file, html)?;
                }
            }
        }
        Ok(())
    }
}

/// Scan a source tree. Paths in the report start with the source directory's basename.
pub fn check(parity: &Path, src: &Path) -> Result<Report, String> {
    if !metadata(parity)?.is_file() {
        return Err(format!("{}: expected a parity file", parity.display()));
    }
    if !metadata(src)?.is_dir() {
        return Err(format!("{}: expected a source directory", src.display()));
    }
    let bytes = read_bounded(parity, MAX_PARITY as u64).map_err(|e| e.to_string())?;
    let (release, index) = parse(&bytes).map_err(|e| format!("{}: {e}", parity.display()))?;
    let mut state = Check {
        index,
        report: Report { release, findings: Vec::new() },
        entries_left: 100_000,
        bytes_left: 256 * 1024 * 1024,
    };
    let source = src.canonicalize().map_err(|e| format!("{}: {e}", src.display()))?;
    let prefix = source.file_name().and_then(|s| s.to_str()).ok_or("invalid source directory name")?;
    state.walk(src, prefix, 0)?;
    state.report.findings.sort();
    Ok(state.report)
}

/// Publish complete JSON beside the destination. Never replace an input file.
pub fn write_report(path: &Path, parity: &Path, src: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind, Write};
    match fs::symlink_metadata(path) {
        Ok(m) => {
            let target = path.canonicalize()?;
            let page = target
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.eq_ignore_ascii_case("html") || s.eq_ignore_ascii_case("md"));
            if !m.is_file() || target == parity.canonicalize()? || (page && target.starts_with(src.canonicalize()?)) {
                return Err(Error::new(ErrorKind::InvalidInput, "refusing to replace an input or non-file"));
            }
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let tmp = path.with_file_name(format!(".cap-check-{}.tmp", std::process::id()));
    let mut file = fs::File::create_new(&tmp)?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let result = written.and_then(|()| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}
