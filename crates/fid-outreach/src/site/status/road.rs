//! Roadmap from the generated spec tree and launch plan (OUTR.SITE.STATUS.ROAD).
//! The launch plan is the only authority for dates on this page.

#![deny(clippy::todo, clippy::unimplemented, clippy::unreachable)]

use super::parity::provenance;
use crate::launch_plan::is_iso_date;
use crate::qa::a11y::html::{self, Node};
use crate::site::build::{escape, frontmatter, markdown, read, PageOut, Renderer, Staged};
use crate::site::pages::app::prose;
use regex::Regex;
use std::collections::BTreeSet;
use std::path::Path;

pub struct Roadmap;

const PHASES: [&str; 7] = ["P0", "P1a", "P1b", "P2", "P3", "P4", "later"];
const STATES: [&str; 5] = ["open", "split", "leaf", "decision", "frozen"];
const MONTHS: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];

struct Entry<'a> {
    id: &'a str,
    title: &'a str,
    phase: &'a str,
    status: &'static str,
}

fn tree(index: &str) -> Result<Vec<Entry<'_>>, String> {
    // The title is greedy because it may contain commas. scope.py uses B for
    // built leaves and appends a Legend line after the final list item.
    let pattern = Regex::new(
        r"^((?:  )*)- \[([ +xB?=])\] \[([A-Z0-9.]+)\]\([^)]*\) (.*), (P0|P1a|P1b|P2|P3|P4|later), (S|M|L|XL|XXL)$",
    )
    .map_err(|e| e.to_string())?;
    let mut nodes = Vec::new();
    let mut inside = false;
    for (i, line) in index.lines().enumerate() {
        if !inside {
            inside = line == "## Tree";
            continue;
        }
        if line.starts_with("## ") || line.starts_with("# ") {
            break;
        }
        if line.is_empty() || line.starts_with("Legend: [ ] open, ") {
            continue;
        }
        let invalid = || format!("ROAD-LINE {}", i + 1);
        if line.len() > 4096 {
            return Err(invalid());
        }
        let captures = pattern.captures(line).ok_or_else(invalid)?;
        let field = |n| captures.get(n).map(|m| m.as_str()).ok_or_else(invalid);
        let status = match field(2)? {
            " " => "open",
            "+" => "split",
            "x" | "B" => "leaf",
            "?" => "decision",
            "=" => "frozen",
            _ => return Err(invalid()),
        };
        if matches!(field(1)?.len(), 2 | 4) {
            nodes.push(Entry { id: field(3)?, title: field(4)?, phase: field(5)?, status });
        }
    }
    if !inside {
        return Err("ROAD-LINE 1 missing Tree section".into());
    }
    Ok(nodes)
}

struct Milestone {
    date: String,
    app: String,
    name: String,
}

fn plan(path: &Path) -> Result<Vec<Milestone>, String> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let table = read(path)?.parse::<toml::Value>().map_err(|e| format!("ROAD-PLAN {}", e.message()))?;
    let entries = table.get("milestone").and_then(toml::Value::as_array).ok_or("ROAD-PLAN expected [[milestone]]")?;
    let mut out = Vec::new();
    for (i, entry) in entries.iter().enumerate() {
        let invalid = |key| format!("ROAD-PLAN milestone {} {key}", i + 1);
        let field = |key| {
            entry.get(key).and_then(toml::Value::as_str).filter(|s| !s.trim().is_empty()).ok_or_else(|| invalid(key))
        };
        field("id")?;
        let app = field("app")?;
        let name = field("name")?;
        let date = match entry.get("date") {
            Some(toml::Value::String(s)) => s.to_owned(),
            Some(toml::Value::Datetime(dt)) => dt.to_string(),
            None => continue,
            _ => return Err(invalid("date")),
        };
        if !is_iso_date(&date) {
            return Err(invalid("date"));
        }
        out.push(Milestone { date, app: app.into(), name: name.into() });
    }
    out.sort_by(|a, b| a.date.cmp(&b.date).then_with(|| a.app.cmp(&b.app)));
    Ok(out)
}

struct DateCheck {
    expressions: Regex,
    allowed: BTreeSet<String>,
}

impl DateCheck {
    fn new(plan: &[Milestone]) -> Result<Self, String> {
        let expressions = Regex::new(concat!(
            r"(?i)\b(?:(?:jan(?:uary)?|feb(?:ruary)?|mar(?:ch)?|apr(?:il)?|may|jun(?:e)?|jul(?:y)?|",
            r"aug(?:ust)?|sep(?:tember)?|oct(?:ober)?|nov(?:ember)?|dec(?:ember)?|q[1-4]|h[12])\.?\s+[0-9]{4}",
            r"|[0-9]{4}-[0-9]{2}(?:-[0-9]{2})?|20[0-9]{2})\b"
        ))
        .map_err(|e| e.to_string())?;
        let mut allowed = BTreeSet::new();
        for row in plan {
            let year = row.date.get(..4).ok_or("ROAD-PLAN year")?;
            let ym = row.date.get(..7).ok_or("ROAD-PLAN year-month")?;
            let month = row.date.get(5..7).and_then(|s| s.parse::<usize>().ok()).ok_or("ROAD-PLAN month")?;
            let zero_based = month.checked_sub(1).ok_or("ROAD-PLAN month")?;
            let name = MONTHS.get(zero_based).ok_or("ROAD-PLAN month")?;
            let short = name.get(..3).ok_or("ROAD-PLAN month")?;
            allowed.extend([
                row.date.clone(),
                ym.to_owned(),
                year.to_owned(),
                format!("{name} {year}"),
                format!("{short} {year}"),
                format!("q{} {year}", 1 + zero_based / 3),
                format!("h{} {year}", 1 + zero_based / 6),
            ]);
        }
        Ok(Self { expressions, allowed })
    }

    fn check(&self, value: &str, file: &str) -> Result<(), String> {
        for m in self.expressions.find_iter(value) {
            // Ignore numeric components of dotted spec IDs and release versions.
            let before = value.get(..m.start()).unwrap_or_default();
            let after = value.get(m.end()..).unwrap_or_default();
            if m.as_str().len() == 4
                && (before.strip_suffix('.').is_some_and(|s| s.ends_with(|c: char| c.is_ascii_alphanumeric()))
                    || after.strip_prefix('.').is_some_and(|s| s.starts_with(|c: char| c.is_ascii_alphanumeric())))
            {
                continue;
            }
            let normalized =
                m.as_str().split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase().replace('.', "");
            if !self.allowed.contains(&normalized) {
                let line = 1 + before.bytes().filter(|b| *b == b'\n').count();
                return Err(format!("ROAD-DATE \"{}\" {file}:{line}", m.as_str()));
            }
        }
        Ok(())
    }
}

/// The source check alone misses dates formed by inline formatting and HTML
/// character references. Reassemble visible text, keeping block boundaries.
fn visible(body: &str) -> Result<String, String> {
    let doc = html::parse(body)?;
    let mut stack = vec![0];
    let mut text = String::new();
    while let Some(id) = stack.pop() {
        match doc.nodes.get(id) {
            Some(Node::Text { text: s, .. }) => text.push_str(s),
            Some(Node::Element(e)) => {
                if e.attr("data-src") == Some("index") || matches!(e.name.as_str(), "code" | "pre") {
                    text.push(' ');
                    continue;
                }
                if matches!(e.name.as_str(), "p" | "li" | "h2" | "h3" | "td" | "th" | "br" | "div") {
                    text.push('\n');
                }
                stack.extend(e.children.iter().rev().copied());
            }
            None => (),
        }
    }
    Ok(text)
}

fn phase_sections(nodes: &[Entry<'_>], html: &mut String) {
    for phase in PHASES {
        let group: Vec<_> = nodes.iter().filter(|e| e.phase == phase).collect();
        html.push_str(&format!("<section id=\"phase-{phase}\"><h2>{phase}</h2>\n"));
        let counts: Vec<_> = STATES
            .iter()
            .map(|state| {
                let count = group.iter().filter(|e| e.status == *state).count();
                format!("{count} {state}")
            })
            .collect();
        html.push_str(&format!("<p>{}</p>\n", counts.join(" · ")));
        if group.is_empty() {
            html.push_str("<p>No nodes</p>\n");
        } else {
            html.push_str("<ul>\n");
            for entry in group {
                html.push_str(&format!(
                    "<li><code>{}</code> <span data-src=\"index\">{}</span> ({})</li>\n",
                    entry.id,
                    escape(entry.title),
                    entry.status
                ));
            }
            html.push_str("</ul>\n");
        }
        html.push_str("</section>\n");
    }
}

impl Renderer for Roadmap {
    fn name(&self) -> &'static str {
        "roadmap"
    }

    fn render(&self, inputs: &Staged) -> Result<Vec<PageOut>, String> {
        let path = inputs.site.join("pages/roadmap.md");
        if !path.exists() {
            return Ok(Vec::new());
        }
        let source = read(&path)?;
        let root = inputs.stage.join("data/inputs");
        let file = ["INDEX.md", "spec/INDEX.md", "generated/INDEX.md"]
            .into_iter()
            .find(|p| root.join(p).is_file())
            .ok_or("ROAD-INPUT INDEX.md")?;
        let index = read(&root.join(file))?;
        let nodes = tree(&index)?;
        let manifest = provenance(inputs)?;
        let revision = manifest
            .get(&format!("inputs/{file}"))
            .and_then(|s| s.revision.as_deref())
            .ok_or("ROAD-INPUT INDEX.md source revision")?;
        // A hand-written milestones file outside the verified stage must never
        // authorise an otherwise unsupported date.
        let plan = plan(&root.join("milestones.toml"))?;
        let dates = DateCheck::new(&plan)?;
        dates.check(&prose(&source), "pages/roadmap.md")?;
        let (meta, intro) = frontmatter(&source)?;
        let title = meta.get("title").and_then(toml::Value::as_str).unwrap_or("Roadmap");
        let mut body = markdown(intro);
        body.push_str(&format!("<p>Spec tree revision <code>{}</code></p>\n", escape(revision)));
        phase_sections(&nodes, &mut body);
        if !plan.is_empty() {
            body.push_str("<section id=\"milestones\"><h2>Milestones</h2>\n<ol>\n");
            for row in plan {
                body.push_str(&format!(
                    "<li><time>{}</time> · {} · {}</li>\n",
                    row.date,
                    escape(&row.app),
                    escape(&row.name)
                ));
            }
            body.push_str("</ol>\n</section>\n");
        }
        dates.check(&visible(&body)?, "roadmap/index.html")?;
        Ok(vec![PageOut::page("roadmap/index.html", title, body, self.name())])
    }
}
