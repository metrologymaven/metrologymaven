//! Static blog pages and an Atom feed sharing a single publication order (OUTR.SITE.PAGES.BLOG).

#![deny(clippy::todo, clippy::unimplemented, clippy::unreachable)]

use crate::site::build::{escape, files, frontmatter, markdown, read, PageOut, Renderer, Staged};
use crate::site::dl;
use crate::site::import::{is_date, is_tag};
use std::collections::BTreeSet;
use std::path::Path;
use url::Url;

pub struct Blog;

struct Post {
    slug: String,
    date: String,
    title: String,
    summary: String,
    release: Option<String>,
    body: String,
}

fn post(root: &Path, name: &str, releases: &BTreeSet<String>) -> Result<Post, String> {
    let file = format!("blog/{name}");
    let bad_name = || format!("BLOG-NAME {file}");
    let date = name.get(..10).filter(|d| is_date(d)).ok_or_else(bad_name)?;
    let slug = name
        .get(10..)
        .and_then(|s| s.strip_prefix('-'))
        .and_then(|s| s.strip_suffix(".md"))
        .filter(|s| {
            (1..=60).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
        .ok_or_else(bad_name)?;
    let src = read(&root.join(name))?;
    let (meta, md) = frontmatter(&src).map_err(|e| format!("BLOG-FRONT {file} {e}"))?;
    let field = |key: &str| {
        meta.get(key)
            .and_then(toml::Value::as_str)
            .filter(|s| {
                !s.trim().is_empty()
                    && !s.contains(['\u{fffe}', '\u{ffff}'])
                    && !s.chars().any(|c| c < ' ' && !matches!(c, '\n' | '\r' | '\t'))
            })
            .ok_or_else(|| format!("BLOG-FRONT {file} {key}"))
    };
    let recorded = match meta.get("date") {
        Some(toml::Value::Datetime(d)) => d.to_string(),
        _ => field("date")?.to_owned(),
    };
    if recorded != date {
        return Err(format!("BLOG-DATE {file}"));
    }
    let release = match field("kind")? {
        "news" if meta.get("release").is_none() => None,
        kind @ ("release_notes" | "news") => {
            let tag = meta.get("release").and_then(toml::Value::as_str).unwrap_or_default();
            if kind == "news" || !is_tag(tag) || !releases.contains(tag) {
                return Err(format!("BLOG-RELEASE {file} {tag}"));
            }
            Some(tag.to_owned())
        }
        other => return Err(format!("BLOG-KIND {file} {other}")),
    };
    Ok(Post {
        slug: slug.to_owned(),
        date: date.to_owned(),
        title: field("title")?.to_owned(),
        summary: field("summary")?.to_owned(),
        release,
        body: markdown(md),
    })
}

fn posts(inputs: &Staged) -> Result<Vec<Post>, String> {
    let root = inputs.site.join("blog");
    if !root.try_exists().map_err(|e| format!("BUILD-INPUT blog {e}"))? {
        return Ok(Vec::new());
    }
    let releases = dl::manifest_tags(inputs)?.into_iter().collect();
    let mut items = Vec::new();
    let mut total = 0u64;
    for name in files(&root)? {
        if !name.ends_with(".md") || name.contains('/') {
            continue;
        }
        let size = root.join(&name).metadata().map_err(|e| format!("BUILD-INPUT blog/{name} {e}"))?.len();
        total = total.saturating_add(size);
        if total > 64 * 1024 * 1024 || items.len() >= 10_000 {
            return Err("BUILD-INPUT blog exceeds 64 MiB or 10,000 posts".into());
        }
        items.push(post(&root, &name, &releases)?);
    }
    items.sort_by(|a, b| b.date.cmp(&a.date).then(a.slug.cmp(&b.slug)));
    Ok(items)
}

impl Renderer for Blog {
    fn name(&self) -> &'static str {
        "blog"
    }

    fn render(&self, inputs: &Staged) -> Result<Vec<PageOut>, String> {
        let posts = posts(inputs)?;
        let Some(newest) = posts.first() else { return Ok(Vec::new()) };
        let base = inputs
            .config
            .get("base_url")
            .and_then(toml::Value::as_str)
            .filter(|s| s.len() <= 2048)
            .and_then(|s| Url::parse(s).ok())
            .filter(|u| {
                matches!(u.scheme(), "https" | "http")
                    && u.host_str().is_some()
                    && u.query().is_none()
                    && u.fragment().is_none()
                    && u.username().is_empty()
                    && u.password().is_none()
            })
            .ok_or("BLOG-FRONT site.toml base_url")?;
        let url = escape(&format!("{}/blog/", base.as_str().trim_end_matches('/')));
        let mut feed = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<feed xmlns=\"http://www.w3.org/2005/Atom\">\n\
             <id>{url}</id>\n<title>Metrology Maven blog</title>\n<author><name>Metrology Maven</name></author>\n\
             <updated>{}T00:00:00Z</updated>\n<link rel=\"self\" href=\"{url}feed.xml\"/>\n",
            newest.date
        );
        let mut index = String::from("<p><a href=\"feed.xml\">Atom feed</a></p>\n<ol>\n");
        let mut pages = Vec::new();
        for p in posts {
            let path = format!("{}-{}/", p.date, p.slug);
            let title = escape(&p.title);
            let summary = escape(&p.summary);
            let time = format!("<time>{}</time>", p.date);
            let mut body = format!("<p>{time}</p>\n");
            let kind = if let Some(tag) = p.release {
                body.push_str(&format!(
                    "<p><a href=\"../../download/index.html#{}\">Download {tag}</a></p>\n",
                    dl::anchor(&tag)
                ));
                "Release notes"
            } else {
                "News"
            };
            body.push_str(&p.body);
            pages.push(PageOut::page(format!("blog/{path}index.html"), p.title, body, self.name()));
            index.push_str(&format!(
                "<li><a href=\"{path}index.html\">{title}</a> · {time} · {kind}<p>{summary}</p></li>\n"
            ));
            feed.push_str(&format!(
                "<entry>\n<id>{url}{path}</id>\n<title>{title}</title>\n<link href=\"{url}{path}\"/>\n\
                 <updated>{}T00:00:00Z</updated>\n<summary>{summary}</summary>\n</entry>\n",
                p.date
            ));
        }
        index.push_str("</ol>\n");
        feed.push_str("</feed>\n");
        pages.push(PageOut::page("blog/index.html", "Blog", index, self.name()));
        pages.push(PageOut::raw("blog/feed.xml", feed, self.name()));
        pages.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(pages)
    }
}
