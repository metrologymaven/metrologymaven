//! Public interpretation discussions (OUTR.GDTC.GUARD). No case text is retained.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unimplemented,
    clippy::todo,
    clippy::unreachable
)]
use crate::{
    cli_util::Args,
    content_check::{array, attr, canonical, emit, findings, issue, json, obj, Issues},
    launch_plan::is_iso_date,
    site::build,
};
use fid_canon::CValue as V;
use regex::Regex;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::ExitCode,
};

const REPLY: &str = include_str!("../../../../community/gdt/routing-reply.md");
const RULES: &str = include_str!("../../../../community/gdt/gdt-text-rules.toml");
const PRODUCTS: &str = include_str!("../../../fid-brand-lint/rules/incumbents.txt");

struct Lint {
    designator: Regex,
    quote: Regex,
    product: Regex,
    suppression: Regex,
    fields: BTreeSet<String>,
    list: Issues,
}
impl Lint {
    fn new() -> Result<Self, String> {
        let table = RULES.parse::<toml::Table>().map_err(|e| e.to_string())?;
        let re = |p: &str| Regex::new(p).map_err(|e| e.to_string());
        let products = PRODUCTS
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.starts_with('#'))
            .map(regex::escape)
            .collect::<Vec<_>>()
            .join("|");
        Ok(Self {
            designator: re(table.get("designator").and_then(toml::Value::as_str).ok_or("no designators")?)?,
            quote: re(r#"(?im)"[^"]+"|“[^”]+”|‘[^’]+’|(?:^|\s)'[^']+'|«[^»]+»|^\s*>[^\n]*|<blockquote\b"#)?,
            product: re(&format!(r"(?i)\b(?:{products})\b"))?,
            suppression: re(r"(?i)(?:suppress|allow|ignore|lint:)[^\n]*\bGS00[13]\b")?,
            fields: table
                .get("free_text")
                .and_then(toml::Value::as_array)
                .ok_or("no fields")?
                .iter()
                .filter_map(toml::Value::as_str)
                .map(String::from)
                .collect(),
            list: vec![],
        })
    }
    fn record(&mut self, file: &str, line: usize, text: &str) -> Result<(), String> {
        if self.designator.is_match(text) {
            for _ in self.quote.find_iter(text) {
                issue(&mut self.list, file, line, "GS001", "")
            }
        }
        if self.suppression.is_match(text) {
            issue(&mut self.list, file, line, "suppression_not_allowed", "")
        }
        let sentences = fid_vocab::claims::extract(text, fid_vocab::claims::Format::Markdown).map_err(|e| e.reason)?;
        for s in sentences.sentences {
            let words: String = s.chars.iter().map(|ch| ch.c).collect();
            if self.product.is_match(&words) {
                issue(&mut self.list, file, line + s.line.saturating_sub(1) as usize, "GS003", "")
            }
        }
        Ok(())
    }
    fn data(&mut self, file: &str, value: &V, key: &str) -> Result<(), String> {
        match value {
            V::Obj(map) => {
                let mut record = String::new();
                for (k, v) in map {
                    if let V::Str(s) = v {
                        record.push_str(s);
                        record.push('\n');
                        if self.fields.contains(k) && s.chars().count() > 280 {
                            issue(&mut self.list, file, 1, "GS002", k)
                        }
                    } else {
                        self.data(file, v, k)?
                    }
                }
                self.record(file, 1, &record)?
            }
            V::Arr(rows) => {
                for row in rows {
                    self.data(file, row, key)?
                }
            }
            V::Str(s) => {
                if self.fields.contains(key) && s.chars().count() > 280 {
                    issue(&mut self.list, file, 1, "GS002", key)
                }
                self.record(file, 1, s)?
            }
            _ => (),
        }
        Ok(())
    }
    fn file(&mut self, path: &Path) -> Result<(), String> {
        let file = path.to_string_lossy().replace('\\', "/");
        let text = build::read(path)?;
        match path.extension().and_then(|s| s.to_str()) {
            Some("json") => self.data(&file, &fid_canon::parse(text.as_bytes()).map_err(|e| e.to_string())?, "")?,
            Some("toml") => {
                let data = text.parse::<toml::Table>().map_err(|e| e.to_string())?;
                self.data(&file, &strings(toml::Value::Table(data)), "")?
            }
            Some("md" | "markdown") => {
                let mut n = 1;
                let mut paragraph = String::new();
                for (i, line) in text.lines().chain(std::iter::once("")).enumerate() {
                    if line.trim().is_empty() {
                        if !paragraph.is_empty() {
                            self.record(&file, n, &paragraph)?;
                            paragraph.clear()
                        }
                        n = i + 2;
                    } else {
                        paragraph.push_str(line);
                        paragraph.push('\n')
                    }
                }
            }
            _ => return Err("expected Markdown, TOML or JSON".into()),
        }
        Ok(())
    }
}
fn strings(t: toml::Value) -> V {
    match t {
        toml::Value::String(s) => V::Str(s),
        toml::Value::Table(t) => V::Obj(t.into_iter().map(|(k, v)| (k, strings(v))).collect()),
        toml::Value::Array(a) => V::Arr(a.into_iter().map(strings).collect()),
        _ => V::Null,
    }
}
fn day(s: &str) -> Result<i64, String> {
    if !is_iso_date(s) {
        return Err(format!("invalid date {s}"));
    }
    let mut parts = s.split('-').filter_map(|p| p.parse::<i64>().ok());
    let (Some(y), Some(m), Some(d)) = (parts.next(), parts.next(), parts.next()) else {
        return Err("invalid date".into());
    };
    let year = y - i64::from(m <= 2);
    let month = if m > 2 { m - 3 } else { m + 9 };
    Ok(year * 365 + year / 4 - year / 100 + year / 400 + (153 * month + 2) / 5 + d - 1)
}
fn date(v: &toml::Value, key: &str) -> Result<i64, String> {
    match v.get(key) {
        Some(toml::Value::String(s)) => day(s),
        Some(toml::Value::Datetime(d)) => day(&d.to_string()),
        _ => Err(format!("missing date {key}")),
    }
}
fn overdue(args: &[String]) -> Result<u8, String> {
    let a = Args::parse(args, &["--as-of", "--status", "--governance"], &["--json"], &[])?;
    let today = day(a.required("--as-of")?)?;
    let doc = json(Path::new(a.required("--status")?))?;
    let governance =
        build::read(Path::new(a.required("--governance")?))?.parse::<toml::Table>().map_err(|e| e.to_string())?;
    let mut changes = BTreeMap::new();
    for entry in array(&doc, "entries")? {
        let id = attr(entry, "rule").ok_or("missing rule")?;
        let mut record = |time: &str| -> Result<(), String> {
            let t = day(time.get(..10).ok_or("invalid timestamp")?)?;
            if t <= today {
                let d = changes.entry(id).or_insert(t);
                *d = (*d).max(t)
            }
            Ok(())
        };
        record(attr(entry, "revised_at").ok_or("missing revised_at")?)?;
        for approval in array(entry, "approvals")? {
            record(attr(approval, "at").ok_or("missing approval date")?)?
        }
    }
    let mut seen = BTreeSet::new();
    let mut output = BTreeMap::new();
    for row in governance.get("rule").and_then(toml::Value::as_array).ok_or("missing [[rule]]")? {
        let id = row.get("id").and_then(toml::Value::as_str).ok_or("missing rule id")?;
        if !seen.insert(id) {
            return Err(format!("duplicate rule {id}"));
        }
        let set = date(row, "deadline_set")?;
        let deadline = date(row, "deadline")?;
        if set > today || changes.get(id).is_some_and(|&t| t > set) {
            continue;
        }
        let mut extensions = 0;
        if let Some(notes) = row.get("note") {
            for note in notes.as_array().ok_or("invalid notes")? {
                if note
                    .get("text")
                    .and_then(toml::Value::as_str)
                    .and_then(|s| s.strip_prefix("extended:"))
                    .is_some_and(|s| !s.trim().is_empty())
                    && date(note, "date").is_ok_and(|t| t >= set && t <= today)
                {
                    extensions += 1
                }
            }
        }
        let original = if row.get("original_deadline").is_some() { date(row, "original_deadline")? } else { deadline };
        let days = today - if extensions == 0 { original } else { deadline };
        if days <= 0 && extensions < 2 {
            continue;
        }
        let (state, action) = if days > 7 || extensions > 1 {
            ("escalated", "A maintainer other than the owner opens a D-003 RFC.")
        } else {
            ("due", "The owner decides or records one extension with a reason. A second extension triggers escalation.")
        };
        if !a.flag("--json") {
            println!("{id} {state} {} days. {action}", days.max(0))
        }
        output.insert(
            id,
            obj([
                ("id", V::Str(id.into())),
                ("state", V::Str(state.into())),
                ("days", V::Num(days.max(0) as f64)),
                ("action", V::Str(action.into())),
            ]),
        );
    }
    let code = u8::from(!output.is_empty());
    if a.flag("--json") {
        emit(&canonical(&obj([("overdue", V::Arr(output.into_values().collect())), ("proposal", V::Bool(true))]))?)?
    }
    Ok(code)
}
fn route(args: &[String]) -> Result<u8, String> {
    let a = Args::parse(args, &["--kind", "--id", "--channel", "--date"], &["--json"], &[])?;
    let (id, channel, date) = (a.required("--id")?, a.required("--channel")?, a.required("--date")?);
    day(date)?;
    if !matches!(a.required("--kind")?, "post" | "case")
        || ![id, channel].iter().all(|s| {
            s.len() <= 128
                && s.starts_with(|c: char| c.is_ascii_alphanumeric())
                && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
        })
    {
        return Err("invalid kind or identifier".into());
    }
    let path = Path::new("community/gdt");
    fs::create_dir_all(path).map_err(|e| e.to_string())?;
    let mut log = fs::OpenOptions::new()
        .create(true)
        .read(true)
        .append(true)
        .open(path.join("routing.csv"))
        .map_err(|e| e.to_string())?;
    log.lock().map_err(|e| e.to_string())?;
    let header = if log.metadata().map_err(|e| e.to_string())?.len() == 0 { "date,channel,id\n" } else { "" };
    log.write_all(format!("{header}{date},{channel},{id}\n").as_bytes()).map_err(|e| e.to_string())?;
    if a.flag("--json") {
        emit(&canonical(&obj([("reply", V::Str(REPLY.into()))]))?)?
    } else {
        emit(REPLY.as_bytes())?
    }
    Ok(0)
}
fn execute(cmd: &str, args: &[String]) -> Result<u8, String> {
    if cmd == "gdt-overdue" {
        return overdue(args);
    }
    if cmd == "gdt-route" {
        return route(args);
    }
    let json = args.iter().any(|s| s == "--json");
    let paths = args.iter().filter(|s| s.as_str() != "--json").map(PathBuf::from).collect::<BTreeSet<_>>();
    if paths.is_empty() {
        return Err("missing input".into());
    }
    let mut lint = Lint::new()?;
    for path in paths {
        if cmd == "gdt-template-check" {
            let s = build::read(&path)?;
            let file = path.to_string_lossy();
            if !s.lines().any(|l| l.starts_with("- [ ] ") && l.contains("not about a specific customer part")) {
                issue(&mut lint.list, &file, 1, "confirmation_missing", "")
            }
            if !s.contains("[paid support](support.md)") {
                issue(&mut lint.list, &file, 1, "support_link_missing", "")
            }
        } else if path.is_dir() {
            for name in build::files(&path)?
                .into_iter()
                .filter(|n| [".toml", ".json", ".md", ".markdown"].iter().any(|s| n.ends_with(s)))
            {
                lint.file(&path.join(name))?
            }
        } else {
            lint.file(&path)?
        }
    }
    findings(lint.list, json, false)
}
pub fn cli(cmd: &str, args: &[String]) -> ExitCode {
    match execute(cmd, args) {
        Ok(n) => ExitCode::from(n),
        Err(e) => {
            eprintln!("{cmd}: {e}");
            ExitCode::from(2)
        }
    }
}
