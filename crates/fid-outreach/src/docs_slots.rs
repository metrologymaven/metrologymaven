//! Registered guide navigation and release-specific verification notes (OUTR.DOCS.FRAME.SLOT).
use crate::{
    content_check::{array, attr, inside, json, parse, relative, release},
    docs_build::{BuildError, NavItem, NavSection, NavTree, Options},
    site::build::{escape, read},
};
use std::{collections::BTreeMap, path::Path};

#[derive(Default)]
pub(crate) struct Slots {
    pub notes: BTreeMap<String, String>,
    pub report: Option<(String, String)>,
}
fn invalid(path: &Path, reason: &str) -> BuildError {
    BuildError::NavParse { path: path.display().to_string(), reason: reason.into() }
}
pub(crate) fn register(
    options: &Options,
    nav: &mut NavTree,
    sources: &mut BTreeMap<String, String>,
) -> Result<Slots, BuildError> {
    let Some(path) = &options.guides else {
        if options.content_status.is_some() {
            return Err(invalid(&options.src, "--content-status requires --guides"));
        }
        return Ok(Slots::default());
    };
    let table = read(path)
        .map_err(|e| BuildError::SourceUnreadable { path: path.display().to_string(), reason: e })?
        .parse::<toml::Table>()
        .map_err(|e| invalid(path, &e.to_string()))?;
    if table.get("version").and_then(toml::Value::as_integer) != Some(1) {
        return Err(invalid(path, "expected version = 1"));
    }
    let mut result = Slots::default();
    let mut markers = BTreeMap::new();
    let mut report = String::new();
    if let Some(status) = &options.content_status {
        let err = |s: &str| invalid(status, &format!("StatusParse {s}"));
        let doc = json(status).map_err(|s| err(&s))?;
        let tag = attr(&doc, "release")
            .filter(|s| release(s) && *s == options.release)
            .ok_or_else(|| err("release mismatch"))?;
        report = format!("repro-{tag}.html");
        if attr(&doc, "report_url") != Some(&report) {
            return Err(err("invalid report_url"));
        }
        for item in array(&doc, "items").map_err(|s| err(&s))? {
            let file = attr(item, "file").filter(|s| relative(s)).ok_or_else(|| err("missing file"))?;
            let marker = match attr(item, "state") {
                Some("current") => None,
                Some("outdated") => Some(
                    attr(item, "marker").filter(|s| !s.is_empty()).ok_or_else(|| err("missing marker"))?.to_owned(),
                ),
                _ => return Err(err("unknown state")),
            };
            if markers.insert(file.to_owned(), marker).is_some() {
                return Err(err("duplicate file"));
            }
        }
    }
    let mut groups: BTreeMap<&str, Vec<NavItem>> = BTreeMap::new();
    let mut summary = String::from("<h1>Journal replay</h1><ul>");
    if let Some(guides) = table.get("guide") {
        for g in guides.as_array().ok_or_else(|| invalid(path, "expected [[guide]]"))? {
            let get = |k: &str| {
                g.get(k)
                    .and_then(toml::Value::as_str)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| invalid(path, &format!("missing {k}")))
            };
            let slot = get("slot")?;
            let kind = match slot {
                "tutorials" => "tutorial",
                "migration" => "migration",
                "videos" => "video",
                _ => return Err(invalid(path, slot)),
            };
            let title = get("title")?;
            let name = get("source")?;
            let invalid_entry = |reason: &str| BuildError::Guide { reason: format!("{reason} {title} ({name})") };
            if !relative(name)
                || !name.ends_with(".md")
                || name.contains(['#', '?', '%'])
                || name.starts_with("ref/")
                || name.starts_with("assets/")
                || sources.contains_key(name)
            {
                return Err(invalid_entry("GuideSourceInvalid"));
            }
            let source = inside(&options.src, name)
                .or_else(|| {
                    inside(path.parent().filter(|dir| !dir.as_os_str().is_empty()).unwrap_or(Path::new(".")), name)
                })
                .ok_or_else(|| invalid_entry("GuideSourceMissing"))?;
            let text = read(&source).map_err(|_| invalid_entry("GuideSourceMissing"))?;
            let manifest = parse(&text).map_err(|s| invalid_entry(&s))?;
            if manifest.kind != kind {
                return Err(invalid_entry("GuideKindMismatch"));
            }
            let output_path =
                crate::docs_build::nav_source_to_output(name).ok_or_else(|| invalid_entry("GuideSourceInvalid"))?;
            if output_path.eq_ignore_ascii_case(&report) || output_path.eq_ignore_ascii_case("search.html") {
                return Err(invalid_entry("GuideSourceInvalid"));
            }
            if let Some(marker) = markers.get(name) {
                let label = marker.as_deref().unwrap_or("Current");
                summary.push_str(&format!("<li>{} — {}</li>", escape(title), escape(label)));
                if let Some(note) = marker {
                    let up = "../".repeat(name.matches('/').count());
                    result.notes.insert(name.into(),format!("<div class=\"outdated\" role=\"note\">{} <a href=\"{up}{report}\">Reproducibility report</a></div>",escape(note)));
                }
            }
            sources.insert(name.into(), manifest.body);
            groups.entry(slot).or_default().push(NavItem {
                title: title.into(),
                source: name.into(),
                output_path,
                children: vec![],
            });
        }
    }
    if !result.notes.is_empty() {
        summary.push_str("</ul>");
        result.report = Some((report, summary))
    }
    for (slot, title) in [("tutorials", "Tutorials"), ("migration", "Migration"), ("videos", "Videos")] {
        if let Some(mut items) = groups.remove(slot) {
            items.sort_by(|a, b| (&a.title, &a.source).cmp(&(&b.title, &b.source)));
            nav.sections.push(NavSection { title: title.into(), items })
        }
    }
    Ok(result)
}
