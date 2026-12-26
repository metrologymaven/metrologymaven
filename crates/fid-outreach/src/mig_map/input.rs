//! Input contracts for parity trace, coverage and seed tables.

use super::{invalid, io, Result, Run};
use fid_canon::{digest_bytes, parse, CValue};
use fid_types::CommandId;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

type Rows = BTreeMap<String, String>;

pub(super) struct Evidence {
    pub release: String,
    pub trace_digest: String,
    pub coverage_digest: String,
    pub trace: Rows,
    pub coverage: Rows,
    pub coverage_path: PathBuf,
}

impl Evidence {
    pub fn read(trace: &Path, coverage: &Path) -> Result<Self> {
        let json = io::read(trace)?;
        let (release, rows) = parse_trace(trace, &json)?;
        let report = io::read(coverage)?;
        Ok(Self {
            release,
            trace_digest: digest_bytes(json.as_bytes()).to_string(),
            coverage_digest: digest_bytes(report.as_bytes()).to_string(),
            trace: rows,
            coverage: parse_coverage(coverage, &report)?,
            coverage_path: coverage.to_owned(),
        })
    }
}

fn id_valid(id: &str) -> bool {
    id.len() <= 256
        && id
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()))
}

fn string(value: Option<&CValue>) -> Option<&str> {
    if let Some(CValue::Str(s)) = value {
        Some(s)
    } else {
        None
    }
}

// Release bundles may project the trace down to id, state and commands.
// Keep any additional evidence consistent with ECO.PARITY.TRACE before rendering.
fn unique_items(value: &CValue) -> Option<Vec<&str>> {
    let CValue::Arr(items) = value else { return None };
    let mut values = Vec::with_capacity(items.len());
    for item in items {
        let s = string(Some(item))?;
        if s.is_empty() || s.len() > 256 || s.chars().any(char::is_control) {
            return None;
        }
        values.push(s);
    }
    values.sort_unstable();
    if values.windows(2).any(|pair| pair.first() == pair.last()) {
        return None;
    }
    Some(values)
}

fn command_labels(seed: &BTreeMap<String, CValue>) -> Option<String> {
    let commands = unique_items(seed.get("commands")?)?;
    let has_leaves = if let Some(value) = seed.get("leaves") {
        let leaves = unique_items(value)?;
        if leaves
            .iter()
            .any(|id| !id_valid(id) || id.split('.').any(|part| !part.starts_with(|c: char| c.is_ascii_uppercase())))
        {
            return None;
        }
        Some(!leaves.is_empty())
    } else {
        None
    };
    let state = string(seed.get("state"))?;
    let reason = match seed.get("reason") {
        Some(value) => Some(string(Some(value))?),
        None => None,
    };
    let consistent = match (state, reason) {
        ("live", None) | ("not-live", Some("AC-FAIL" | "AC-MISSING")) => {
            !commands.is_empty() && has_leaves != Some(false)
        }
        ("not-live", Some("NO-LEAF")) => commands.is_empty() && has_leaves != Some(true),
        ("not-live", Some("NO-COMMAND")) => has_leaves != Some(false),
        ("not-live" | "out-of-scope", None) => commands.is_empty() || has_leaves != Some(false),
        _ => false,
    };
    if !consistent {
        return None;
    }
    let mut labels = Vec::new();
    for raw in commands {
        let cmd = CommandId::parse(raw).ok()?;
        let (domain, op) = cmd.name().split_once('.')?;
        if state == "live" {
            labels.push(format!("`{cmd}` (`fid {domain} {}`)", op.replace('_', "-")));
        }
    }
    Some(labels.join(", "))
}

fn parse_trace(path: &Path, data: &str) -> Result<(String, Rows)> {
    let bad = || invalid(path, "invalid parity trace");
    let CValue::Obj(mut root) = parse(data.as_bytes()).map_err(|_| bad())? else { return Err(bad()) };
    // The release bundle names the tag. ECO.PARITY.TRACE also emits standalone
    // traces whose identity is inputs.revision, including the parity fixture.
    let identity = match root.get("release") {
        None => match root.get("inputs") {
            Some(CValue::Obj(inputs)) => inputs.get("revision"),
            _ => None,
        },
        tag => tag,
    };
    let release = string(identity)
        .filter(|s| {
            s.len() <= 128
                && s.starts_with(|c: char| c.is_ascii_alphanumeric())
                && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
        })
        .ok_or_else(bad)?
        .to_owned();
    let Some(CValue::Arr(seeds)) = root.remove("seeds") else { return Err(bad()) };
    let mut rows = Rows::new();
    for seed in seeds {
        let CValue::Obj(seed) = seed else { return Err(bad()) };
        let id = string(seed.get("id")).filter(|s| id_valid(s)).ok_or_else(bad)?;
        let labels = command_labels(&seed).ok_or_else(|| invalid(path, "invalid or inconsistent trace evidence"))?;
        if rows.insert(id.to_owned(), labels).is_some() {
            return Err(invalid(path, "duplicate seed"));
        }
    }
    Ok((release, rows))
}

// Split Markdown pipes only when they are unescaped. Keep the escape in the
// original cell so it still prints as a literal pipe in the generated table.
fn columns<'a>(path: &Path, row: &'a str) -> Result<Vec<&'a str>> {
    let mut cells = Vec::new();
    let mut escaped = false;
    let mut start = 0;
    for (i, c) in row.char_indices() {
        if c == '|' && !escaped {
            cells.push(row[start..i].trim());
            start = i + 1;
            if cells.len() > 64 {
                return Err(invalid(path, "too many table columns"));
            }
        }
        escaped = c == '\\' && !escaped;
    }
    if start < row.len() {
        cells.push(row[start..].trim());
    }
    Ok(cells)
}

fn rows(text: &str) -> impl Iterator<Item = &str> {
    text.lines().filter_map(|s| s.trim().strip_prefix('|')).filter(|s| !s.trim_start().starts_with(['-', ':']))
}

fn parse_coverage(path: &Path, text: &str) -> Result<Rows> {
    let mut coverage = Rows::new();
    let mut column = None;
    for line in rows(text) {
        let cells = columns(path, line)?;
        let bad = || invalid(path, "invalid coverage row");
        let id = cells.first().ok_or_else(bad)?.trim_matches('`');
        if matches!(id, "Seed" | "ID") {
            column = Some(cells.iter().position(|s| s.eq_ignore_ascii_case("Covered by")).ok_or_else(bad)?);
            continue;
        }
        if !id_valid(id) {
            return Err(bad());
        }
        let cell = cells.get(column.ok_or_else(bad)?).ok_or_else(bad)?;
        let mut nodes = Vec::new();
        if !matches!(*cell, "" | "-" | "**UNCOVERED**" | "out of scope" | "uncovered") {
            for item in cell.split(',').map(str::trim) {
                let name = if let Some(link) = item.strip_prefix('[') {
                    let (node, href) = link.split_once("](").ok_or_else(bad)?;
                    if !href.ends_with(')') {
                        return Err(bad());
                    }
                    node
                } else {
                    item
                };
                let name = name.trim_matches('`');
                if !id_valid(name) {
                    return Err(bad());
                }
                nodes.push(format!("`{name}`"));
            }
        }
        nodes.sort();
        nodes.dedup();
        if coverage.insert(id.to_owned(), nodes.join(", ")).is_some() {
            return Err(invalid(path, "duplicate coverage row"));
        }
    }
    if column.is_none() {
        return Err(invalid(path, "missing coverage header"));
    }
    Ok(coverage)
}

pub(super) fn exclusions(path: &Path) -> Result<Vec<String>> {
    let mut patterns = Vec::new();
    let text = io::read(path)?;
    let mut header = false;
    for line in rows(&text) {
        let (raw, _) = line.split_once('|').ok_or_else(|| invalid(path, "invalid exclusion row"))?;
        let pattern = raw.trim().trim_matches('`');
        if pattern == "Pattern" {
            header = true;
        } else if pattern.is_empty() || !pattern.is_ascii() || pattern.len() > 256 || patterns.len() >= 4096 {
            return Err(invalid(path, "invalid exclusion pattern or excessive count"));
        } else {
            patterns.push(pattern.to_owned());
        }
    }
    if patterns.is_empty() && !header && !text.trim().is_empty() {
        return Err(invalid(path, "missing exclusion table"));
    }
    Ok(patterns)
}

pub(super) struct Inventory {
    pub name: String,
    pub rows: Rows,
}

impl Inventory {
    pub fn read(path: &Path, name: &str, run: &mut Run) -> Result<Self> {
        let mut inventory = Rows::new();
        for line in rows(&run.read(path)?) {
            let cells = columns(path, line)?;
            let [id, workflow, ..] = cells.as_slice() else { return Err(invalid(path, "invalid inventory row")) };
            let id = id.trim_matches('`');
            if matches!(id, "ID" | "Seed") {
                continue;
            }
            if !id_valid(id) || workflow.is_empty() || workflow.chars().any(char::is_control) {
                return Err(invalid(path, "invalid inventory cells"));
            }
            // Even rows later excluded require parsing and pattern matching.
            run.rows_left = run.rows_left.checked_sub(1).ok_or_else(|| invalid(path, "inventory work limit"))?;
            // Inventory names are display text. Do not let them inject links or HTML.
            let label = workflow
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
                .replace('[', "\\[")
                .replace(']', "\\]");
            if inventory.insert(id.to_owned(), label).is_some() {
                return Err(invalid(path, "duplicate inventory row"));
            }
        }
        if inventory.is_empty() {
            return Err(invalid(path, "missing inventory rows"));
        }
        inventory.retain(|id, _| !run.exclusions.iter().any(|p| matches(p, id)));
        Ok(Self { name: name.to_owned(), rows: inventory })
    }
}

// Case-sensitive ASCII fnmatch, matching ECO.PARITY.TRACE. Only the last star
// needs a retry point, even for adversarial patterns with many consecutive stars.
fn matches(pattern: &str, id: &str) -> bool {
    let (mut p, mut text) = (pattern.as_bytes(), id.as_bytes());
    let mut star = None;
    while let Some((&ch, more)) = text.split_first() {
        let matched = match p {
            [b'*', rest @ ..] => {
                star = Some((rest, more));
                p = rest;
                continue;
            }
            [b'[', rest @ ..] => class(rest, ch),
            [byte, rest @ ..] if *byte == b'?' || *byte == ch => Some(rest),
            _ => None,
        };
        if let Some(rest) = matched {
            p = rest;
            text = more;
        } else if let Some((rest, retry)) = star {
            p = rest;
            text = retry;
            star = retry.get(1..).map(|shorter| (rest, shorter));
        } else {
            return false;
        }
    }
    p.iter().all(|&b| b == b'*')
}

fn class(raw: &[u8], ch: u8) -> Option<&[u8]> {
    let negated = raw.starts_with(b"!");
    let members = &raw[usize::from(negated)..];
    let end = members.get(1..)?.iter().position(|&b| b == b']')? + 1;
    let mut items = &members[..end];
    let mut found = false;
    while let Some((&first, more)) = items.split_first() {
        if let [b'-', last, rest @ ..] = more {
            found |= (first..=*last).contains(&ch);
            items = rest;
        } else {
            found |= ch == first;
            items = more;
        }
    }
    (found != negated).then_some(&members[end + 1..])
}
