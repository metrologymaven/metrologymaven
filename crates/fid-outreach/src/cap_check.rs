//! Capability claims are checked against one release, never the union of several (OUTR.SITE.CLAIM).
#![deny(clippy::todo, clippy::unimplemented, clippy::unreachable)]

mod scan;

use crate::qa::a11y::html::LineIndex;
use crate::site::import;
use fid_canon::CValue;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

const MAX_FILE: u64 = 4 * 1024 * 1024;
const MAX_LINE: usize = 64 * 1024;
const MAX_FINDINGS: usize = 20_000;
const MAX_ID: usize = 64;

#[derive(Default)]
pub struct Parity {
    pub release: String,
    pub(crate) live: BTreeMap<String, bool>,
}

impl Parity {
    pub fn load(path: &Path) -> Result<Self, String> {
        if !metadata(path)?.is_file() {
            return Err(format!("{}: expected a parity file", path.display()));
        }
        let data = import::read_bounded(path, import::MAX_REPORT_BYTES).map_err(|e| e.to_string())?;
        Self::parse(&data).map_err(|e| format!("{}: {e}", path.display()))
    }

    fn parse(data: &[u8]) -> Result<Self, String> {
        let CValue::Obj(mut root) =
            fid_canon::parse_with_budget(data, data.len(), 64, 500_000).map_err(|e| e.to_string())?
        else {
            return Err("invalid parity object".into());
        };
        let (Some(CValue::Str(release)), Some(CValue::Arr(rows))) = (root.remove("release"), root.remove("rows"))
        else {
            return Err("expected release and rows".into());
        };
        if !import::is_tag(&release) {
            return Err("invalid release".into());
        }
        let mut live = BTreeMap::new();
        for row in rows {
            let CValue::Obj(row) = row else { return Err("invalid parity row".into()) };
            let (Some(CValue::Str(id)), Some(CValue::Bool(value))) = (row.get("seed_id"), row.get("live")) else {
                return Err("expected seed_id and live".into());
            };
            if !valid(id) || live.insert(id.clone(), *value).is_some() {
                return Err(format!("invalid or duplicate seed_id {id}"));
            }
        }
        Ok(Self { release, live })
    }
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Finding {
    pub file: String,
    pub line: usize,
    pub id: String,
    pub kind: &'static str,
}

pub struct Report {
    pub release: String,
    pub findings: Vec<Finding>,
}

impl Report {
    pub fn render(&self) -> String {
        self.findings
            .iter()
            .map(|f| format!("{}:{} {} {} ({})\n", f.file, f.line, f.kind, f.id, self.release))
            .collect()
    }

    pub fn to_json(&self) -> Result<Vec<u8>, String> {
        let release = CValue::Str(self.release.clone());
        let findings = self
            .findings
            .iter()
            .map(|f| {
                CValue::Obj(BTreeMap::from([
                    ("file".into(), CValue::Str(f.file.clone())),
                    ("line".into(), CValue::Num(f.line as f64)),
                    ("id".into(), CValue::Str(f.id.clone())),
                    ("kind".into(), CValue::Str(f.kind.into())),
                    ("release".into(), release.clone()),
                ]))
            })
            .collect();
        fid_canon::to_canonical_bytes(&CValue::Obj(BTreeMap::from([
            ("release".into(), release),
            ("findings".into(), CValue::Arr(findings)),
        ])))
        .map_err(|e| e.to_string())
    }
}

fn valid(id: &str) -> bool {
    id.len() <= MAX_ID
        && id.starts_with(|c: char| c.is_ascii_uppercase())
        && id.contains('.')
        && id
            .split('.')
            .all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_'))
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

struct Check<'a> {
    index: &'a BTreeMap<String, bool>,
    book: bool,
    report: Report,
    entries_left: usize,
    bytes_left: usize,
}

impl Check<'_> {
    fn page(&mut self, path: &Path, file: &str, html: bool) -> Result<(), String> {
        let bytes = import::read_bounded(path, MAX_FILE).map_err(|e| e.to_string())?;
        self.bytes_left = self.bytes_left.checked_sub(bytes.len()).ok_or("source tree too large")?;
        let src = std::str::from_utf8(&bytes).map_err(|e| format!("{file}: {e}"))?;
        if src.contains('\0') || src.lines().any(|s| s.len() > MAX_LINE) {
            return Err(format!("{file}: NUL byte or line over {MAX_LINE} bytes"));
        }
        let lines = LineIndex::new(&bytes);
        let mut visit = |offset: usize, id: &str, well_formed: bool| {
            let kind = if !well_formed || !valid(id) {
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
                line: lines.line_of(offset) as usize,
                id: id.chars().take(MAX_ID).collect(),
                kind,
            });
            Ok(())
        };
        if html {
            scan::html(src, &mut visit)
        } else {
            scan::markdown(src, self.book, &mut visit)?;
            if self.book {
                self.check_planned(src, file)?;
            }
            Ok(())
        }
    }

    /// Planned capabilities are allowed only in the handbook, with a visible
    /// availability disclaimer in the same paragraph.
    fn check_planned(&mut self, src: &str, file: &str) -> Result<(), String> {
        const LABEL: &str = "Not yet available in this release.";
        let mut pending = Vec::new();
        for (index, line) in src.lines().enumerate() {
            if line.trim().is_empty() {
                self.report.findings.append(&mut pending);
                continue;
            }
            if line.contains(LABEL) {
                pending.clear();
            }
            for chunk in line.split("<!--").skip(1) {
                let Some(tail) = chunk.trim_start().strip_prefix("cap-planned:") else { continue };
                let (id, after) = tail.split_once("-->").unwrap_or((tail, ""));
                let id = id.trim();
                let malformed = !tail.contains("-->") || !valid(id);
                if !malformed && after.contains(LABEL) {
                    continue;
                }
                if pending.len() + self.report.findings.len() >= MAX_FINDINGS {
                    return Err("too many capability findings".into());
                }
                let mut finding = Finding {
                    file: file.into(),
                    line: index + 1,
                    id: id.chars().take(MAX_ID).collect(),
                    kind: "planned_label_missing",
                };
                if malformed {
                    finding.kind = "malformed_tag";
                    self.report.findings.push(finding);
                } else {
                    pending.push(finding);
                }
            }
        }
        self.report.findings.append(&mut pending);
        Ok(())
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

/// Scan a source tree using the parity of just one published release.
pub fn check(src: &Path, parity: &Parity) -> Result<Report, String> {
    check_sources(src, parity, false)
}

pub(crate) fn check_book(src: &Path, parity: &Parity) -> Result<Report, String> {
    check_sources(src, parity, true)
}

fn check_sources(src: &Path, parity: &Parity, book: bool) -> Result<Report, String> {
    if !metadata(src)?.is_dir() {
        return Err(format!("{}: expected a source directory", src.display()));
    }
    let mut state = Check {
        index: &parity.live,
        book,
        report: Report { release: parity.release.clone(), findings: Vec::new() },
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
