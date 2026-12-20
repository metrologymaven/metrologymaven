//! Local announcement preflight (OUTR.LAUNCH.ANN) and the three launch checks' shared report.
//! No posting operation. The only publication evidence is the supplied pair of built trees.
#![deny(clippy::todo, clippy::unimplemented, clippy::unreachable)]

use crate::cli_util::{lint_with, Args};
use crate::launch_plan::{self, Level};
use crate::qa::a11y::html;
use crate::{kit_check, launch_gate, review_due, site};
use fid_canon::CValue;
use fid_vocab::{RuleSet, Severity};
use pulldown_cmark::{Event, Parser, Tag};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::path::Path;
use std::process::ExitCode;

/// First two fields define the required (draft, code) ordering.
#[derive(Eq, Ord, PartialEq, PartialOrd)]
struct Finding {
    subject: String,
    code: String,
    line: Option<u32>,
    detail: String,
}

#[derive(Default)]
pub(crate) struct Report {
    findings: Vec<Finding>,
    pub(crate) reviewed: BTreeSet<String>,
}

impl Report {
    pub(crate) fn extend(&mut self, other: Report) -> Result<(), String> {
        if self.findings.len() + other.findings.len() > 8192 {
            return Err("InputParse: launch report exceeds limits".into());
        }
        self.findings.extend(other.findings);
        Ok(())
    }

    pub(crate) fn ok(&self) -> bool {
        self.findings.is_empty()
    }

    pub(crate) fn add(&mut self, file: &str, code: &str, detail: &str, line: Option<u32>) -> Result<(), String> {
        if self.findings.len() >= 8192 || file.len() + code.len() + detail.len() > 4096 {
            return Err("InputParse: launch report exceeds limits".into());
        }
        self.findings.push(Finding { subject: file.into(), code: code.into(), line, detail: detail.into() });
        Ok(())
    }

    pub(crate) fn lint(&mut self, name: &str, text: &str, rules: &RuleSet) -> Result<(), String> {
        let report = lint_with(name, text, rules).map_err(|e| format!("InputParse: {e}"))?;
        for f in report.findings.iter().filter(|f| f.severity == Severity::Error) {
            self.add(name, &f.rule, &f.message, Some(f.line))?;
        }
        Ok(())
    }

    fn json(&self, command: &str) -> CValue {
        let findings = self
            .findings
            .iter()
            .map(|f| {
                let (subject, detail) = match (command, f.code.as_str()) {
                    ("ann-check", _) => ("draft", "detail"),
                    (_, "review_overdue") => ("milestone", "announced"),
                    _ => ("file", "detail"),
                };
                let mut obj = BTreeMap::from([
                    ("code".into(), CValue::Str(f.code.clone())),
                    (subject.into(), CValue::Str(f.subject.clone())),
                    (detail.into(), CValue::Str(f.detail.clone())),
                ]);
                if let Some(line) = f.line {
                    obj.insert("line".into(), CValue::Num(line.into()));
                }
                CValue::Obj(obj)
            })
            .collect();
        let mut result =
            BTreeMap::from([("findings".into(), CValue::Arr(findings)), ("ok".into(), CValue::Bool(self.ok()))]);
        if command == "review-due" {
            result.insert("reviewed".into(), CValue::Arr(self.reviewed.iter().cloned().map(CValue::Str).collect()));
        }
        CValue::Obj(result)
    }
}

fn dispatch(cmd: &str, args: &[String]) -> Result<Report, String> {
    let keys: &[&str] = match cmd {
        "ann-check" => {
            &["--milestone", "--release", "--plan", "--channels", "--gate", "--criteria", "--site", "--docs", "--rules"]
        }
        "kit-check" => &["--kit", "--rules", "--roster", "--checklist", "--author"],
        "review-due" => &["--criteria", "--reviews", "--rules", "--today"],
        _ => return Err(format!("Usage: unknown command {cmd}")),
    };
    let flags: &[&str] = if cmd == "kit-check" { &["--json", "--run"] } else { &["--json"] };
    let a = Args::parse(args, keys, flags, &[])?;
    for key in keys {
        a.required(key)?;
    }
    let rules = fid_vocab::claims::load_rules(Path::new(a.required("--rules")?), &[])
        .map_err(|e| format!("InputUnreadable: {e}"))?;
    let mut report = match cmd {
        "kit-check" => kit_check::check(&a, &rules),
        "review-due" => review_due::check(&a, &rules),
        _ => check(&a, &rules),
    }?;
    report.findings.sort();
    report.findings.dedup();
    Ok(report)
}

fn write_json(value: &CValue) -> bool {
    let Ok(mut bytes) = fid_canon::to_canonical_bytes(value) else { return false };
    bytes.push(b'\n');
    std::io::stdout().lock().write_all(&bytes).is_ok()
}

/// Run a launch check. An unreadable input is distinct from a completed check with findings.
pub fn cli(cmd: &str, args: &[String]) -> ExitCode {
    let json = args.iter().any(|a| a == "--json");
    let report = match dispatch(cmd, args) {
        Ok(r) => r,
        Err(e) => {
            if json {
                let (code, detail) = e.split_once(": ").unwrap_or(("Usage", &e));
                let err = CValue::Obj(BTreeMap::from([
                    ("code".into(), CValue::Str(code.into())),
                    ("detail".into(), CValue::Str(detail.into())),
                ]));
                write_json(&CValue::Obj(BTreeMap::from([("error".into(), err)])));
            } else {
                let _ = writeln!(std::io::stderr().lock(), "{cmd}: {e}");
            }
            return ExitCode::from(2);
        }
    };
    if json {
        if !write_json(&report.json(cmd)) {
            return ExitCode::from(2);
        }
    } else {
        let mut out = std::io::stdout().lock();
        for f in &report.findings {
            let at = f.line.map(|n| format!(":{n}")).unwrap_or_default();
            if writeln!(out, "{} {}{at} {}", f.code, f.subject, f.detail).is_err() {
                return ExitCode::from(2);
            }
        }
        if writeln!(out, "{cmd}: {} findings", report.findings.len()).is_err() {
            return ExitCode::from(2);
        }
    }
    ExitCode::from(u8::from(!report.ok()))
}

fn table(path: &str) -> Result<toml::Table, String> {
    let text = launch_plan::read_text(Path::new(path)).map_err(|e| e.to_string())?;
    launch_plan::parse_toml(&text, path).map_err(|e| e.to_string())
}

fn field<'a>(value: &'a toml::Value, key: &str) -> Result<&'a str, String> {
    value
        .get(key)
        .and_then(toml::Value::as_str)
        .filter(|s| !s.trim().is_empty() && !s.chars().any(char::is_control))
        .ok_or_else(|| format!("InputParse: missing or invalid {key}"))
}

/// A portable relative path. Forbid drive names, NTFS streams, dot components and separators
/// that switch meaning between Windows and Unix. The caller also rejects links on disk.
pub(crate) fn relative(name: &str) -> bool {
    name.len() <= 512
        && !name.contains(['\\', ':'])
        && !name.chars().any(char::is_control)
        && name.split('/').all(|s| !s.is_empty() && !s.ends_with(['.', ' ']))
}

fn regular(path: &Path) -> Result<bool, String> {
    match path.symlink_metadata() {
        Ok(m) if m.is_file() => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        _ => Err(format!("InputUnreadable: expected regular file {}", path.display())),
    }
}

fn ready(path: &Path, milestone: &str, tag: &str) -> Result<bool, String> {
    if !regular(path)? {
        return Ok(false);
    }
    let max = launch_gate::MAX_JSON_BYTES;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(max as u64 + 1).read_to_end(&mut bytes))
        .map_err(|e| format!("InputUnreadable: {}: {e}", path.display()))?;
    let value = fid_canon::parse_with_budget(&bytes, max, launch_gate::MAX_JSON_DEPTH, 500_000)
        .map_err(|e| format!("InputParse: {}: {e}", path.display()))?;
    let CValue::Obj(obj) = value else { return Err("InputParse: gate must be an object".into()) };
    Ok([("release", tag), ("milestone", milestone), ("result", "ready")]
        .iter()
        .all(|(key, expected)| matches!(obj.get(*key), Some(CValue::Str(s)) if s == expected)))
}

fn html_links(source: &str, links: &mut BTreeSet<String>) -> Result<(), String> {
    let doc = html::parse(source).map_err(|e| format!("InputParse: {e}"))?;
    for (_, element) in doc.elements().filter(|(_, e)| e.name == "a") {
        if let Some(href) = element.attr("href") {
            links.insert(href.into());
        }
    }
    Ok(())
}

fn links(name: &str, source: &str) -> Result<BTreeSet<String>, String> {
    let mut links = BTreeSet::new();
    if fid_vocab::claims::format_of(Path::new(name)) == fid_vocab::claims::Format::Html {
        html_links(source, &mut links)?;
    } else {
        for event in Parser::new(source) {
            match event {
                Event::Start(Tag::Link { dest_url, .. }) => {
                    links.insert(dest_url.into_string());
                }
                Event::Html(html) | Event::InlineHtml(html) => html_links(&html, &mut links)?,
                _ => {}
            }
        }
    }
    // Accept local links and absolute links to the origin in the site's configuration.
    Ok(links
        .into_iter()
        .map(|s| {
            s.strip_prefix("https://metrologymaven.io/")
                .or_else(|| s.strip_prefix('/'))
                .or_else(|| s.strip_prefix("./"))
                .unwrap_or(&s)
                .to_owned()
        })
        .collect())
}

struct Published {
    downloads: [(String, bool); 2],
    edition: String,
    docs: bool,
}

impl Published {
    fn read(site: &Path, docs: &Path, tag: &str) -> Result<Self, String> {
        let download = |page: &str, id: String| -> Result<_, String> {
            let path = site.join(page);
            let linked = if regular(&path)? {
                let text = fid_vocab::claims::read_input(&path).map_err(|e| format!("InputUnreadable: {e}"))?;
                let doc = html::parse(&text).map_err(|e| format!("InputParse: {e}"))?;
                let found = doc.elements().any(|(_, e)| e.attr("id") == Some(&id));
                found
            } else {
                false
            };
            Ok((format!("{page}#{id}"), linked))
        };
        let edition = format!("{tag}/index.html");
        Ok(Self {
            // Both the original announcement format and the current OUTR.SITE.DL renderer.
            downloads: [
                download("download.html", tag.replace('.', "-"))?,
                download("download/index.html", site::dl::anchor(tag))?,
            ],
            docs: regular(&docs.join(&edition))?,
            edition,
        })
    }

    fn check(&self, name: &str, links: &BTreeSet<String>, out: &mut Report) -> Result<(), String> {
        let mut linked = false;
        for (target, published) in &self.downloads {
            if links.contains(target) {
                linked = true;
                if !published {
                    out.add(name, "target_unpublished", target, None)?;
                }
            }
        }
        if !linked {
            out.add(name, "link_missing", &self.downloads[0].0, None)?;
        }
        let doc = format!("docs/{}", self.edition);
        if !links.contains(&doc) && !links.contains(&self.edition) {
            out.add(name, "link_missing", &doc, None)?;
        } else if !self.docs {
            out.add(name, "target_unpublished", &doc, None)?;
        }
        Ok(())
    }
}

fn check(args: &Args, rules: &RuleSet) -> Result<Report, String> {
    let id = args.required("--milestone")?;
    let tag = args.required("--release")?;
    if !launch_gate::is_release_tag(tag) {
        return Err("InputParse: invalid release".into());
    }
    let plan_path = args.required("--plan")?;
    let dir = Path::new(plan_path).parent().ok_or("InputParse: invalid plan path")?;
    let plan = table(plan_path)?;
    if plan.get("version").and_then(toml::Value::as_integer) != Some(1)
        || plan.get("milestone").and_then(toml::Value::as_str) != Some(id)
    {
        return Err("InputParse: announcement version or milestone mismatch".into());
    }
    let posts = plan
        .get("post")
        .and_then(toml::Value::as_array)
        .filter(|a| !a.is_empty())
        .ok_or("InputParse: expected at least one post")?;
    let criteria = launch_gate::read_criteria(Path::new(args.required("--criteria")?)).map_err(|e| e.to_string())?;
    let m = criteria.milestones.iter().find(|m| m.id == id).ok_or("InputParse: unknown milestone")?;
    let level = match m.level {
        Level::Alpha => "alpha",
        Level::Beta => "beta",
        Level::One => "1.0",
    };
    let display = format!("{} {level}", m.app.to_lowercase());
    let inventory = table(args.required("--channels")?)?;
    let mut channels = BTreeSet::new();
    if let Some(entries) = inventory.get("channel") {
        for e in entries.as_array().ok_or("InputParse: bad channel inventory")? {
            channels.insert(field(e, "id")?);
        }
    }
    let ready = ready(Path::new(args.required("--gate")?), id, tag)?;
    let published = Published::read(Path::new(args.required("--site")?), Path::new(args.required("--docs")?), tag)?;
    let mut out = Report::default();
    let mut seen = BTreeSet::new();
    let timing = regex::Regex::new(r"^release([+-][0-9]+[dhm])?$").map_err(|e| e.to_string())?;
    for post in posts {
        let channel = field(post, "channel")?;
        let draft = field(post, "draft")?;
        field(post, "owner")?;
        if !timing.is_match(field(post, "timing")?) || !relative(draft) || draft.contains('/') {
            return Err("InputParse: expected a sibling draft and release-relative timing".into());
        }
        if !channels.contains(channel) {
            out.add(draft, "unknown_channel", channel, None)?;
        }
        if !seen.insert(draft) {
            continue;
        }
        let path = dir.join(draft);
        if !regular(&path)? {
            out.add(draft, "draft_missing", draft, None)?;
            continue;
        }
        let text = launch_plan::read_text(&path).map_err(|e| e.to_string())?;
        out.lint(draft, &text, rules)?;
        if !ready && text.to_lowercase().contains(&display) {
            out.add(draft, "gate_not_ready", &format!("{id} {tag}"), None)?;
        }
        published.check(draft, &links(draft, &text)?, &mut out)?;
    }
    Ok(out)
}
