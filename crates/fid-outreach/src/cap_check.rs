//! Capability claims are checked against one release, never the union of several (OUTR.SITE.CLAIM).
#![deny(clippy::todo, clippy::unimplemented, clippy::unreachable)]

use crate::site::{build, import};
use fid_canon::CValue;
use regex::Regex;
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Default)]
pub struct Parity {
    pub release: String,
    pub(crate) live: BTreeMap<String, bool>,
}

impl Parity {
    pub fn load(path: &Path) -> Result<Self, String> {
        let data = import::read_bounded(path, import::MAX_REPORT_BYTES).map_err(|e| e.to_string())?;
        Self::parse(&data).map_err(|e| format!("{}: {e}", path.display()))
    }

    fn parse(data: &[u8]) -> Result<Self, String> {
        let CValue::Obj(mut root) = fid_canon::parse(data).map_err(|e| e.to_string())? else {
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
            if id.is_empty() || live.insert(id.clone(), *value).is_some() {
                return Err(format!("empty or duplicate seed_id {id}"));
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
    id.len() <= 64
        && id.starts_with(|c: char| c.is_ascii_uppercase())
        && id.contains('.')
        && id
            .split('.')
            .all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_'))
}

/// Scan every marker (including broken ones), then require its complete syntax on that line.
pub fn check(src: &Path, parity: &Parity) -> Result<Report, String> {
    scan(src, parity, false)
}
pub(crate) fn check_book(src: &Path, parity: &Parity) -> Result<Report, String> {
    scan(src, parity, true)
}
fn scan(src: &Path, parity: &Parity, book: bool) -> Result<Report, String> {
    let md = Regex::new(r"(?i)<!--\s*cap\b").map_err(|e| e.to_string())?;
    let html = Regex::new(r"(?i)(?:^|\s)data-cap\b").map_err(|e| e.to_string())?;
    let mut findings = Vec::new();
    let base = src.file_name().and_then(|s| s.to_str()).unwrap_or("pages");
    for name in build::files(src)? {
        let marker = if name.ends_with(".md") {
            &md
        } else if name.ends_with(".html") {
            &html
        } else {
            continue;
        };
        let text = build::read(&src.join(&name))?;
        const PLANNED_LABEL: &str = "Not yet available in this release.";
        let mut unlabelled = Vec::new();
        for (i, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                findings.append(&mut unlabelled)
            } else if line.contains(PLANNED_LABEL) {
                unlabelled.clear()
            }
            if line.len() > 64 * 1024 {
                return Err(format!("{name}:{} line too long", i + 1));
            }
            for m in marker.find_iter(line) {
                let tail = line[m.end()..].trim_start();
                if book && name.ends_with(".md") {
                    if let Some((id, after)) = tail
                        .strip_prefix("-planned:")
                        .and_then(|s| s.split_once("-->"))
                        .filter(|(id, _)| valid(id.trim()))
                    {
                        if !after.contains(PLANNED_LABEL) {
                            unlabelled.push(Finding {
                                file: format!("{base}/{name}"),
                                line: i + 1,
                                id: id.trim().into(),
                                kind: "planned_label_missing",
                            })
                        }
                        continue;
                    }
                }
                let tag = if name.ends_with(".md") {
                    tail.strip_prefix(':').and_then(|s| s.trim_start().split_once("-->")).map(|(id, _)| id.trim_end())
                } else {
                    tail.strip_prefix('=').and_then(|s| {
                        let t = s.trim_start();
                        let q = t.chars().next().filter(|c| matches!(c, '"' | '\''))?;
                        let (id, after) = t.strip_prefix(q)?.split_once(q)?;
                        (after.is_empty() || after.starts_with(|c: char| c.is_whitespace() || matches!(c, '>' | '/')))
                            .then_some(id)
                    })
                };
                let id = tag.unwrap_or_default();
                let kind = match (valid(id), parity.live.get(id)) {
                    (false, _) => "malformed_tag",
                    (true, None) => "unknown_capability",
                    (true, Some(false)) => "not_live",
                    (true, Some(true)) => continue,
                };
                findings.push(Finding {
                    file: format!("{base}/{name}"),
                    line: i + 1,
                    id: id.chars().take(65).collect(),
                    kind,
                });
            }
        }
        findings.append(&mut unlabelled);
    }
    findings.sort();
    Ok(Report { release: parity.release.clone(), findings })
}
