use super::{files, frontmatter, import, io, markdown, read, template, PageOut, Staged};
use crate::cap_check::{self, Parity};
use crate::site::renderers;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

type Nav = Vec<(i64, String, String)>;

fn claims(staged: &Staged) -> Result<(), String> {
    let root = staged.stage.join("data/inputs");
    let current = match staged.config.get("current_release") {
        Some(toml::Value::String(tag)) if import::is_tag(tag) => tag.as_str(),
        None => "none",
        _ => return Err("BUILD-INPUT invalid current_release".into()),
    };
    let parity = if current != "none" {
        let p = Parity::load(&root.join(current).join("parity.json")).map_err(|e| format!("BUILD-INPUT {e}"))?;
        if p.release != current {
            return Err(format!("BUILD-CLAIM expected {current}, found {}", p.release));
        }
        p
    } else {
        Parity { release: "none".into(), ..Parity::default() }
    };
    for dir in ["pages", "blog"] {
        let source = staged.site.join(dir);
        if source.is_dir() {
            let report = cap_check::check(&source, &parity).map_err(|e| format!("BUILD-INPUT {e}"))?;
            if !report.findings.is_empty() {
                return Err(format!("BUILD-CLAIM {}\n{}", report.findings.len(), report.render()));
            }
        }
    }
    Ok(())
}

fn authored(pages: &Path, nav: &mut Nav) -> Result<Vec<PageOut>, String> {
    let mut out = Vec::new();
    if !pages.is_dir() {
        return Ok(out);
    }
    for name in files(pages)? {
        if matches!(name.as_str(), "home.md" | "roadmap.md") || name.starts_with("apps/") {
            continue;
        }
        let Some((stem, ext)) = name.rsplit_once('.') else { return Err(format!("BUILD-EXT pages/{name}")) };
        if !matches!(ext, "md" | "html") {
            return Err(format!("BUILD-EXT pages/{name}"));
        }
        let source = read(&pages.join(&name))?;
        let (meta, body) = frontmatter(&source).map_err(|e| format!("{e} pages/{name}"))?;
        let title = meta
            .get("title")
            .and_then(toml::Value::as_str)
            .filter(|t| !t.trim().is_empty())
            .ok_or_else(|| format!("BUILD-INPUT pages/{name} missing title"))?;
        let path = format!("{stem}.html");
        let label = match meta.get("nav") {
            Some(toml::Value::String(label)) => Some(label.as_str()),
            Some(toml::Value::Boolean(true)) => Some(title),
            None | Some(toml::Value::Boolean(false)) => None,
            _ => return Err(format!("BUILD-INPUT pages/{name} invalid nav")),
        };
        if let Some(label) = label {
            let order = match meta.get("order") {
                Some(toml::Value::Integer(order)) => *order,
                None => 0,
                _ => return Err(format!("BUILD-INPUT pages/{name} invalid order")),
            };
            nav.push((order, path.clone(), label.to_string()));
        }
        let content = if ext == "md" { markdown(body) } else { body.to_string() };
        let producer = if ext == "md" { "Markdown" } else { "HTML" };
        out.push(PageOut::page(path, title, content, producer));
    }
    Ok(out)
}

fn render(staged: &Staged) -> Result<(Vec<PageOut>, Nav), String> {
    let mut nav = Vec::new();
    let mut pages = authored(&staged.site.join("pages"), &mut nav)?;
    for renderer in renderers::all() {
        pages.extend(renderer.render(staged)?);
    }
    pages.sort_by(|a, b| a.path.cmp(&b.path));
    for (i, (path, label)) in [
        ("index.html", "Home"),
        ("status/index.html", "Status"),
        ("roadmap/index.html", "Roadmap"),
        ("download/index.html", "Downloads"),
        ("blog/index.html", "Blog"),
    ]
    .into_iter()
    .enumerate()
    {
        if pages.iter().any(|p| p.path == path) && !nav.iter().any(|(_, p, _)| p == path) {
            nav.push((i as i64, path.into(), label.into()));
        }
    }
    nav.sort();
    Ok((pages, nav))
}

/// All producers, including raw files and assets, share one portable output namespace.
struct Output {
    root: PathBuf,
    paths: BTreeMap<String, String>,
}

impl Output {
    fn reserve(&mut self, name: &str, producer: &str) -> Result<PathBuf, String> {
        if !import::is_input_path(&format!("inputs/{name}"))
            || name.contains(['?', '#', '%', '<', '>', '|', '*'])
            || name.split('/').any(|c| c.ends_with([' ', '.']))
        {
            return Err(format!("BUILD-PATH {name}"));
        }
        if !matches!(
            name.rsplit_once('.').map(|(_, ext)| ext),
            Some(
                "html"
                    | "css"
                    | "svg"
                    | "png"
                    | "jpg"
                    | "webp"
                    | "woff2"
                    | "json"
                    | "md"
                    | "xml"
                    | "txt"
                    | "mp4"
                    | "webm"
            )
        ) {
            return Err(format!("BUILD-EXT {name}"));
        }
        if let Some(prev) = self.paths.insert(name.to_lowercase(), producer.into()) {
            return Err(format!("BUILD-COLLISION {name}: {prev} and {producer}"));
        }
        let path = self.root.join(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(io)?;
        }
        Ok(path)
    }

    fn asset(&mut self, path: &Path, name: &str) -> Result<(), String> {
        let out = self.reserve(name, "assets")?;
        if name.ends_with(".html") {
            return Err(format!("BUILD-HTML {name} use pages/"));
        }
        if name.ends_with(".css") {
            let css = read(path)?;
            template::validate_css(name, &css)?;
            fs::write(out, css).map_err(io)?;
        } else {
            fs::copy(path, out).map_err(io)?;
        }
        Ok(())
    }

    fn populate(&mut self, staged: &Staged, revision: &str) -> Result<(), String> {
        let (pages, nav) = render(staged)?;
        let lock = read(&staged.site.join(import::LOCK_FILE))?;
        let (entries, _) = import::parse_lock(&lock, import::LOCK_FILE).map_err(|e| format!("BUILD-INPUT {e}"))?;
        let css = template::stylesheet(staged, &entries)?;
        fs::write(self.reserve("assets/site.css", "template")?, css).map_err(io)?;
        fs::copy(staged.stage.join("build-manifest.json"), self.reserve("build-manifest.json", "import")?)
            .map_err(io)?;
        for entry in entries.iter().filter(|e| e.kind == "brand_asset") {
            let rel = entry.path.strip_prefix("inputs/").unwrap_or(&entry.path);
            let name = format!("assets/{}", rel.strip_prefix("assets/").unwrap_or(rel));
            self.asset(&staged.stage.join("data").join(&entry.path), &name)?;
        }
        let assets = staged.site.join("assets");
        if assets.is_dir() {
            for name in files(&assets)? {
                self.asset(&assets.join(&name), &format!("assets/{name}"))?;
            }
        }
        for page in pages {
            let path = self.reserve(&page.path, page.producer)?;
            let bytes = if page.raw { page.body } else { template::frame(&page, &nav, revision)? };
            fs::write(path, bytes).map_err(io)?;
        }
        Ok(())
    }
}

/// Only a completed tree is renamed into place. Refuse to replace any existing destination.
pub fn build(site: &Path, out: &Path, revision: &str, revision_date: &str) -> Result<(), String> {
    if out.try_exists().map_err(io)? {
        return Err(format!("BUILD-OUTPUT {} already exists", out.display()));
    }
    let parent = out.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    fs::create_dir_all(parent).map_err(io)?;
    let temp = tempfile::Builder::new().prefix(".fid-site-").tempdir_in(parent).map_err(io)?;
    let stage = temp.path().join("stage");
    let config_path = site.join("site.toml");
    let config = if config_path.exists() {
        read(&config_path)?.parse::<toml::Value>().map_err(|e| format!("BUILD-INPUT site.toml {}", e.message()))?
    } else {
        toml::Value::Table(toml::Table::new())
    };
    if site.join("inputs").exists() {
        files(&site.join("inputs"))?;
    }
    // An empty lock still publishes a manifest, even with no files to copy.
    fs::create_dir_all(&stage).map_err(io)?;
    let findings = import::verify_and_stage(&import::VerifyArgs { site, stage: &stage, revision, revision_date })
        .map_err(|e| format!("BUILD-INPUT {e}"))?;
    if !findings.is_empty() {
        return Err(findings.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n"));
    }
    let staged = Staged { site: site.into(), stage, config };
    claims(&staged)?;
    let mut output = Output { root: temp.path().join("public"), paths: BTreeMap::new() };
    output.populate(&staged, revision)?;
    fs::rename(output.root, out).map_err(io)
}
