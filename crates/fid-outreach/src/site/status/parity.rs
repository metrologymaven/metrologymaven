//! Release archive and verbatim, provenance-labelled reports (OUTR.SITE.STATUS.PARITY).
//! No Markdown processing is applied to the reports. Their original bytes remain downloadable.

#![deny(clippy::todo, clippy::unimplemented, clippy::unreachable)]

use crate::site::build::{escape, PageOut, Renderer, Staged};
use crate::site::import::{is_date, is_tag, read_bounded, MAX_MANIFEST_BYTES};
use fid_canon::CValue;
use std::collections::BTreeMap;
use std::path::Path;

pub struct Status;

const REPORTS: [&str; 4] = ["parity.md", "status.md", "COVERAGE.md", "INDEX.md"];
const MAX_REPORT: u64 = 8 * 1024 * 1024;
type Object = BTreeMap<String, CValue>;

fn object(path: &Path) -> Result<Object, String> {
    let bytes = read_bounded(path, MAX_MANIFEST_BYTES).map_err(|e| e.to_string())?;
    match fid_canon::parse(&bytes) {
        Ok(CValue::Obj(row)) => Ok(row),
        _ => Err(format!("STATUS-INPUT {}", path.display())),
    }
}

fn text<'a>(row: &'a Object, key: &str) -> Option<&'a str> {
    match row.get(key) {
        Some(CValue::Str(s)) if !s.is_empty() => Some(s),
        _ => None,
    }
}

fn count(v: &CValue) -> Option<u32> {
    match v {
        CValue::Num(n) if n.fract() == 0.0 && (0.0..=f64::from(u32::MAX)).contains(n) => Some(*n as u32),
        CValue::Str(s) if s.bytes().all(|c| c.is_ascii_digit()) => s.parse().ok(),
        _ => None,
    }
}

pub(in crate::site) fn valid_app_id(id: &str) -> bool {
    (2..=16).contains(&id.len())
        && id.starts_with(|c: char| c.is_ascii_lowercase())
        && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

pub(in crate::site) struct AppRow {
    pub id: String,
    pub status: String,
    pub counts: Option<(u32, u32)>,
    pub gaps: Vec<(String, String)>,
}

pub(in crate::site) fn status_label(id: &str, status: &str) -> Result<&'static str, String> {
    match status {
        "planned" => Ok("pre-alpha"),
        "alpha" => Ok("alpha"),
        "beta" => Ok("beta"),
        "ga" | "stable" => Ok("stable"),
        other => Err(format!("APP-STATUS {id} {other}")),
    }
}

/// Preserve input order. ECO.PARITY.STATUS calls the denominator "in_scope";
/// the site contract also accepts "total". A planned app may have no counts.
pub(in crate::site) fn app_rows(path: &Path, include_gaps: bool) -> Result<Vec<AppRow>, String> {
    let mut json = object(path)?;
    let Some(CValue::Arr(apps)) = json.remove("apps") else { return Err("STATUS-INPUT apps".into()) };
    let mut seen = BTreeMap::new();
    let mut rows = Vec::new();
    for app in apps {
        let CValue::Obj(app) = app else { return Err("STATUS-INPUT app".into()) };
        let id = text(&app, "id").filter(|id| valid_app_id(id)).ok_or("STATUS-INPUT id")?;
        if seen.insert(id.to_owned(), ()).is_some() {
            return Err(format!("STATUS-INPUT duplicate {id}"));
        }
        let status = text(&app, "status").ok_or_else(|| format!("APP-MISSING-STATUS {id}"))?;
        if include_gaps {
            // Report the invalid status before checking its status-specific counts.
            status_label(id, status)?;
        }
        let counts = match (app.get("live"), app.get("total").or_else(|| app.get("in_scope"))) {
            (None, None) if status == "planned" => None,
            (Some(l), Some(t)) => Some(
                count(l).zip(count(t)).filter(|(l, t)| l <= t).ok_or_else(|| format!("STATUS-INPUT {id} counts"))?,
            ),
            _ => return Err(format!("STATUS-INPUT {id} counts")),
        };
        let mut gaps = Vec::new();
        if include_gaps {
            let invalid = || format!("STATUS-INPUT {id} not_live");
            let items = match app.get("not_live") {
                Some(CValue::Arr(items)) => items.as_slice(),
                None if counts.is_none_or(|(live, total)| live == total) => &[],
                _ => return Err(invalid()),
            };
            for item in items {
                let CValue::Obj(item) = item else { return Err(invalid()) };
                gaps.push((
                    text(item, "id").ok_or_else(invalid)?.into(),
                    text(item, "reason").ok_or_else(invalid)?.into(),
                ));
            }
        }
        rows.push(AppRow { id: id.into(), status: status.into(), counts, gaps });
    }
    Ok(rows)
}

fn summary(path: &Path) -> Result<String, String> {
    let mut html = String::from(
        "<table><caption>App status</caption><thead><tr><th scope=\"col\">App</th>\
         <th scope=\"col\">Status</th><th scope=\"col\">Live</th><th scope=\"col\">Total</th></tr></thead>\n<tbody>\n",
    );
    for row in app_rows(path, false)? {
        let id = row.id;
        let (live, total) = match row.counts {
            Some((l, t)) => (l.to_string(), t.to_string()),
            None => ("—".into(), "—".into()),
        };
        html.push_str(&format!(
            "<tr id=\"app-{id}\"><th scope=\"row\">{id}</th><td>{}</td><td>{live}</td><td>{total}</td></tr>\n",
            escape(&row.status)
        ));
    }
    html.push_str("</tbody></table>\n");
    Ok(html)
}

pub(super) struct Source {
    pub revision: Option<String>,
    release: Option<String>,
    date: String,
}

/// Key by the complete lock path. File names alone are ambiguous across releases.
pub(super) fn provenance(inputs: &Staged) -> Result<BTreeMap<String, Source>, String> {
    let mut json = object(&inputs.stage.join("build-manifest.json"))?;
    let Some(CValue::Arr(files)) = json.remove("inputs") else { return Err("STATUS-PROVENANCE inputs".into()) };
    let mut sources = BTreeMap::new();
    for file in files {
        let CValue::Obj(file) = file else { return Err("STATUS-PROVENANCE entry".into()) };
        let path = text(&file, "path").ok_or("STATUS-PROVENANCE path")?;
        let date = text(&file, "date").filter(|s| is_date(s)).ok_or_else(|| format!("STATUS-PROVENANCE {path}"))?;
        let source = Source {
            revision: text(&file, "source_rev").map(str::to_owned),
            release: text(&file, "release").map(str::to_owned),
            date: date.to_owned(),
        };
        if sources.insert(path.to_owned(), source).is_some() {
            return Err(format!("STATUS-PROVENANCE duplicate {path}"));
        }
    }
    Ok(sources)
}

fn report(path: &Path, name: &str) -> Result<String, String> {
    if std::fs::metadata(path).map_err(|e| e.to_string())?.len() > MAX_REPORT {
        return Err(format!("STATUS-SIZE {name}"));
    }
    let text = String::from_utf8(read_bounded(path, MAX_REPORT).map_err(|e| e.to_string())?)
        .map_err(|_| format!("STATUS-INPUT {name}"))?;
    // An HTML parser replaces NUL. Refuse an input we cannot represent exactly.
    if text.contains('\0') {
        return Err(format!("STATUS-INPUT {name}"));
    }
    Ok(text)
}

fn release_date(dir: &Path, fallback: &str) -> Result<String, String> {
    let path = dir.join("release-manifest.json");
    if path.is_file() {
        let release = object(&path)?;
        if let Some(day) = text(&release, "release_date")
            .or_else(|| text(&release, "date"))
            .and_then(|s| s.get(..10))
            .filter(|s| is_date(s))
        {
            return Ok(day.into());
        }
    }
    Ok(fallback.into())
}

fn release_page(
    tag: &str,
    dir: &Path,
    sources: &BTreeMap<String, Source>,
    out: &mut Vec<PageOut>,
) -> Result<String, String> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.to_ascii_lowercase().ends_with(".md") {
            files.push(name);
        }
    }
    files.sort();
    if let Some(bad) = files.iter().find(|name| !REPORTS.contains(&name.as_str())) {
        return Err(format!("STATUS-NAME {bad}"));
    }
    let mut page = String::from("<p><a href=\"../index.html\">All releases</a></p>\n");
    let status = dir.join("status.json");
    if status.is_file() {
        page.push_str(&summary(&status)?);
    }
    let mut date = None;
    for name in REPORTS {
        let path = dir.join(name);
        if !path.is_file() {
            continue;
        }
        let source = sources
            .get(&format!("inputs/{tag}/{name}"))
            .filter(|s| s.release.as_deref().is_none_or(|r| r == tag))
            .ok_or_else(|| format!("STATUS-PROVENANCE {name}"))?;
        if name == "parity.md" {
            date = Some(release_date(dir, &source.date)?);
        }
        let revision = source
            .revision
            .as_deref()
            .map(|r| format!("source revision <code>{}</code>", escape(r)))
            .unwrap_or_else(|| "source revision not recorded".into());
        let bytes = report(&path, name)?;
        page.push_str(&format!(
            "<section><h2>{name}</h2>\n<p>Release {tag} · {revision} · {} · <a href=\"{name}\">Download {name}</a></p>\n\
             <pre class=\"report\" data-file=\"{name}\">\n", source.date
        ));
        // HTML strips one initial LF after <pre> and normalises literal CRs before
        // tokenisation. The extra LF and character reference preserve both cases.
        for ch in bytes.chars() {
            match ch {
                '&' => page.push_str("&amp;"),
                '<' => page.push_str("&lt;"),
                '>' => page.push_str("&gt;"),
                '\r' => page.push_str("&#13;"),
                _ => page.push(ch),
            }
        }
        page.push_str("</pre></section>\n");
        out.push(PageOut::raw(format!("status/{tag}/{name}"), bytes, "status"));
    }
    out.push(PageOut::page(format!("status/{tag}/index.html"), format!("Release status for {tag}"), page, "status"));
    date.ok_or_else(|| format!("STATUS-PROVENANCE {tag}/parity.md"))
}

impl Renderer for Status {
    fn name(&self) -> &'static str {
        "status"
    }

    fn render(&self, inputs: &Staged) -> Result<Vec<PageOut>, String> {
        let mut out = Vec::new();
        let mut releases = Vec::new();
        let sources = provenance(inputs)?;
        let root = inputs.stage.join("data/inputs");
        for tag in inputs.releases()? {
            let dir = root.join(&tag);
            if !dir.join("parity.md").is_file() {
                continue;
            }
            if !is_tag(&tag) {
                return Err(format!("STATUS-NAME {tag}"));
            }
            releases.push((release_page(&tag, &dir, &sources, &mut out)?, tag));
        }
        let mut html = String::new();
        if releases.is_empty() {
            html.push_str("<p>No release has been published yet</p>\n");
            if let Some(path) = ["COVERAGE.md", "spec/COVERAGE.md", "generated/COVERAGE.md"]
                .iter()
                .map(|p| root.join(p))
                .find(|p| p.is_file())
            {
                out.push(PageOut::raw("status/COVERAGE.md", report(&path, "COVERAGE.md")?, self.name()));
                html.push_str("<p><a href=\"COVERAGE.md\">Current spec coverage</a></p>\n");
            }
        } else {
            releases.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
            html.push_str("<ol>\n");
            for (date, tag) in releases {
                html.push_str(&format!("<li><a href=\"{tag}/index.html\">{tag}</a> · <time>{date}</time></li>\n"));
            }
            html.push_str("</ol>\n");
        }
        out.push(PageOut::page("status/index.html", "Release status", html, self.name()));
        out.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(out)
    }
}
