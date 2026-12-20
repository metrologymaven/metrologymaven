//! Home cards and app pages (OUTR.SITE.PAGES.APP). Editorial copy is separate
//! from the status and gap data supplied by the release.

#![deny(clippy::todo, clippy::unimplemented, clippy::unreachable)]

use crate::site::build::{escape, files, frontmatter, markdown, read, PageOut, Renderer, Staged};
use crate::site::import::is_tag;
use crate::site::status::parity::{app_rows, valid_app_id, AppRow};
use pulldown_cmark::{Event, Parser, Tag, TagEnd};
use regex::Regex;
use std::collections::BTreeMap;

pub struct Apps;

struct App<'a> {
    id: &'a str,
    name: String,
    phase: &'a str,
    job: &'a str,
}

/// Keep offsets and newlines intact for diagnostics, including multi-line code spans.
pub(in crate::site) fn prose(source: &str) -> String {
    let mut out = source.as_bytes().to_vec();
    let mut block = false;
    for (event, span) in Parser::new(source).into_offset_iter() {
        match event {
            Event::Start(Tag::CodeBlock(_)) => block = true,
            Event::End(TagEnd::CodeBlock) => block = false,
            Event::Code(_) => (),
            _ if !block => continue,
            _ => (),
        }
        if let Some(bytes) = out.get_mut(span) {
            for b in bytes.iter_mut().filter(|b| **b != b'\n') {
                *b = b' ';
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn app_list<'a>(list: &'a toml::Value, config: &toml::Value) -> Result<Vec<App<'a>>, String> {
    let entries = list.get("app").and_then(toml::Value::as_array).ok_or("APP-LIST missing [[app]]")?;
    let mut apps = Vec::new();
    let mut seen = BTreeMap::new();
    for entry in entries {
        let field = |key| {
            entry
                .get(key)
                .and_then(toml::Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| format!("APP-LIST missing {key}"))
        };
        let id = field("id")?;
        if !valid_app_id(id) || seen.insert(id, ()).is_some() {
            return Err(format!("APP-LIST invalid or duplicate id {id}"));
        }
        let name = match config.get("app_names").and_then(|v| v.get(id)) {
            Some(v) => v.as_str().filter(|s| !s.trim().is_empty()).ok_or_else(|| format!("APP-NAME {id}"))?.to_owned(),
            None => {
                let mut name = id.to_owned();
                if let Some(first) = name.get_mut(..1) {
                    first.make_ascii_uppercase();
                }
                name
            }
        };
        apps.push(App { id, name, phase: field("phase")?, job: field("job")? });
    }
    Ok(apps)
}

fn check_sources(inputs: &Staged, apps: &[App<'_>]) -> Result<(), String> {
    let dir = inputs.site.join("pages/apps");
    for app in apps {
        if !dir.join(format!("{}.md", app.id)).is_file() {
            return Err(format!("APP-NO-PAGE {}", app.id));
        }
    }
    if !dir.exists() {
        return Ok(());
    }
    let expected: BTreeMap<_, _> = apps.iter().map(|app| (app.id, ())).collect();
    for name in files(&dir)? {
        if !name.strip_suffix(".md").is_some_and(|id| expected.contains_key(id)) {
            return Err(format!("APP-UNKNOWN pages/apps/{name}"));
        }
    }
    Ok(())
}

fn label(row: Option<&AppRow>) -> Result<&'static str, String> {
    let Some(row) = row else { return Ok("pre-alpha") };
    match row.status.as_str() {
        "planned" => Ok("pre-alpha"),
        "alpha" => Ok("alpha"),
        "beta" => Ok("beta"),
        "ga" | "stable" => Ok("stable"),
        other => Err(format!("APP-STATUS {} {other}", row.id)),
    }
}

fn status_block(app: &App<'_>, release: &str, status: &str, row: Option<&AppRow>) -> String {
    let mut html = format!(
        "<section aria-labelledby=\"app-status\"><h2 id=\"app-status\">Release status</h2>\n\
         <dl><dt>Phase</dt><dd>{}</dd><dt>Status</dt><dd>{status}</dd>",
        escape(app.phase)
    );
    if let Some(row) = row {
        if let Some((live, total)) = row.counts {
            html.push_str(&format!("<dt>Live capabilities</dt><dd>{live}/{total}</dd>"));
        }
        html.push_str("</dl>\n");
        if !row.gaps.is_empty() {
            html.push_str("<h3>Known gaps</h3>\n<ol>\n");
            for (id, reason) in &row.gaps {
                html.push_str(&format!("<li><code>{}</code> — {}</li>\n", escape(id), escape(reason)));
            }
            html.push_str("</ol>\n");
        }
        html.push_str(&format!(
            "<p><a href=\"../../status/{release}/index.html#app-{}\">Full status for {release}</a></p>\n",
            app.id
        ));
    } else {
        html.push_str("</dl>\n<p>No release yet</p>\n");
    }
    html.push_str("</section>\n");
    html
}

impl Renderer for Apps {
    fn name(&self) -> &'static str {
        "apps"
    }

    fn render(&self, inputs: &Staged) -> Result<Vec<PageOut>, String> {
        let pages = inputs.site.join("pages");
        let root = inputs.stage.join("data/inputs");
        let list = root.join("apps.toml");
        let list = if list.is_file() { list } else { root.join("apps/apps.toml") };
        if !list.exists() && !pages.join("home.md").exists() && !pages.join("apps").exists() {
            return Ok(Vec::new());
        }
        let table = read(&list)?.parse::<toml::Value>().map_err(|e| format!("APP-LIST {}", e.message()))?;
        let apps = app_list(&table, &inputs.config)?;
        check_sources(inputs, &apps)?;
        let release = inputs
            .config
            .get("current_release")
            .and_then(toml::Value::as_str)
            .ok_or("APP-RELEASE missing current_release")?;
        let rows = if release == "none" {
            BTreeMap::new()
        } else {
            if !is_tag(release) {
                return Err(format!("APP-RELEASE {release}"));
            }
            let rows = app_rows(&root.join(release).join("status.json"), true)?;
            let mut by_id = BTreeMap::new();
            for row in rows {
                label(Some(&row))?;
                by_id.insert(row.id.clone(), row);
            }
            by_id
        };
        let home = read(&pages.join("home.md"))?;
        let (meta, intro) = frontmatter(&home)?;
        let mut cards = markdown(intro);
        let mut out = Vec::new();
        let words = Regex::new(r"(?i)\b(?:pre-alpha|alpha|beta|stable|1\.0|ga)\b").map_err(|e| e.to_string())?;
        let tagged = Regex::new(r"<!--\s*cap:\s*[A-Z0-9.]+\s*-->").map_err(|e| e.to_string())?;
        for app in apps {
            let id = app.id;
            let path = format!("pages/apps/{id}.md");
            let source = read(&inputs.site.join(&path))?;
            for (n, line) in prose(&source).lines().enumerate() {
                if line.len() > 4096 {
                    return Err(format!("APP-LINE {path}:{}", n + 1));
                }
                if words.is_match(line) && !tagged.is_match(line) {
                    return Err(format!("APP-STATUS-WORD {path}:{}", n + 1));
                }
            }
            let row = rows.get(id);
            if release != "none" && row.is_none() {
                return Err(format!("APP-MISSING-STATUS {id}"));
            }
            let status = label(row)?;
            let link = format!("apps/{id}/index.html");
            let note = if row.is_some() { "" } else { "<p>No release yet</p>" };
            cards.push_str(&format!(
                "<article><h2><a href=\"{link}\">{}</a></h2>\n<p>{}</p><p>{status}</p>{note}</article>\n",
                escape(&app.name),
                escape(app.job)
            ));
            let mut body = markdown(frontmatter(&source)?.1);
            body.push_str(&status_block(&app, release, status, row));
            out.push(PageOut::page(link, app.name, body, self.name()));
        }
        let title = meta.get("title").and_then(toml::Value::as_str).unwrap_or("Metrology Maven");
        out.push(PageOut::page("index.html", title, cards, self.name()));
        out.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(out)
    }
}
