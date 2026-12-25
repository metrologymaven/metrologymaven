//! Verified, reproducible static-site build (OUTR.SITE.GEN.BUILD).
#![deny(clippy::todo, clippy::unimplemented, clippy::unreachable)]

mod pipeline;
mod template;
use super::import;
pub use pipeline::build;
use std::fs;
use std::path::{Path, PathBuf};

/// Read-only roots for a single build. Generated inputs are verified before rendering.
pub struct Staged {
    pub site: PathBuf,
    pub stage: PathBuf,
    pub config: toml::Value,
}

impl Staged {
    pub fn input(&self, name: &str) -> PathBuf {
        let verified = self.stage.join("data/inputs").join(name);
        if verified.exists() {
            verified
        } else {
            self.site.join(name)
        }
    }

    pub fn releases(&self) -> Result<Vec<String>, String> {
        let root = self.stage.join("data/inputs");
        let mut names = Vec::new();
        if root.is_dir() {
            for item in fs::read_dir(root).map_err(io)? {
                let item = item.map_err(io)?;
                let name = item.file_name().into_string().map_err(|_| "BUILD-INPUT invalid folder name")?;
                if item.file_type().map_err(io)?.is_dir() && import::is_tag(&name) {
                    names.push(name);
                }
            }
        }
        names.sort();
        Ok(names)
    }
}

/// Raw files (feeds and unaltered reports) bypass the HTML template.
#[derive(Debug, PartialEq, Eq)]
pub struct PageOut {
    pub path: String,
    pub title: String,
    pub body: String,
    pub producer: &'static str,
    pub raw: bool,
}

impl PageOut {
    pub fn page(
        path: impl Into<String>,
        title: impl Into<String>,
        body: impl Into<String>,
        producer: &'static str,
    ) -> Self {
        Self { path: path.into(), title: title.into(), body: body.into(), producer, raw: false }
    }

    pub fn raw(path: impl Into<String>, content: impl Into<String>, producer: &'static str) -> Self {
        Self { raw: true, ..Self::page(path, "", content, producer) }
    }
}

pub trait Renderer {
    fn name(&self) -> &'static str;
    fn render(&self, inputs: &Staged) -> Result<Vec<PageOut>, String>;
}

fn io(e: std::io::Error) -> String {
    format!("BUILD-IO {e}")
}

/// Bound all authored text before parsing. Reports have their own limits and retain exact bytes.
pub fn read(path: &Path) -> Result<String, String> {
    let data = import::read_bounded(path, 1024 * 1024).map_err(|e| format!("BUILD-INPUT {e}"))?;
    String::from_utf8(data)
        .map(|s| s.replace("\r\n", "\n"))
        .map_err(|_| format!("BUILD-INPUT {} invalid UTF-8", path.display()))
}

pub fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

pub fn markdown(text: &str) -> String {
    let mut html = String::new();
    let parser = pulldown_cmark::Parser::new_ext(text, pulldown_cmark::Options::ENABLE_TABLES);
    // Markdown is prose. Raw markup is only accepted in explicit HTML sources.
    use pulldown_cmark::Event;
    let safe = parser.map(|event| match event {
        Event::Html(s) | Event::InlineHtml(s)
            if s.trim_start().starts_with("<!--") && s.trim_end().ends_with("-->") && s.matches("-->").count() == 1 =>
        {
            Event::Html(s)
        }
        Event::Html(s) | Event::InlineHtml(s) => Event::Text(s),
        other => other,
    });
    pulldown_cmark::html::push_html(&mut html, safe);
    html
}

/// Renderer-owned fragments may omit the metadata of a standalone page.
pub fn frontmatter(text: &str) -> Result<(toml::Value, &str), String> {
    let Some(rest) = text.strip_prefix("+++\n") else {
        return Ok((toml::Value::Table(toml::Table::new()), text));
    };
    let (meta, body) = rest
        .split_once("\n+++\n")
        .or_else(|| rest.strip_suffix("\n+++").map(|meta| (meta, "")))
        .ok_or("BUILD-INPUT unterminated front matter")?;
    let value = meta.parse::<toml::Table>().map_err(|e| format!("BUILD-INPUT {}", e.message()))?;
    Ok((toml::Value::Table(value), body))
}

/// Deterministic walk. A symlink could escape the source tree or create a cycle.
pub(crate) fn files(root: &Path) -> Result<Vec<String>, String> {
    let mut stack = vec![String::new()];
    let mut names = Vec::new();
    let mut count = 0;
    while let Some(dir) = stack.pop() {
        let path = root.join(&dir);
        if fs::symlink_metadata(&path).map_err(io)?.is_symlink() {
            return Err(format!("BUILD-INPUT symlink {}", path.display()));
        }
        for item in fs::read_dir(path).map_err(io)? {
            count += 1;
            if count > import::MAX_TREE_ENTRIES {
                return Err("BUILD-INPUT too many entries".into());
            }
            let item = item.map_err(io)?;
            let name = item.file_name().into_string().map_err(|_| "BUILD-INPUT invalid file name")?;
            let rel = format!("{dir}{name}");
            let ty = item.file_type().map_err(io)?;
            if ty.is_dir() {
                stack.push(format!("{rel}/"));
            } else if ty.is_file() {
                names.push(rel);
            } else {
                return Err(format!("BUILD-INPUT not a regular file: {rel}"));
            }
        }
    }
    names.sort();
    Ok(names)
}
