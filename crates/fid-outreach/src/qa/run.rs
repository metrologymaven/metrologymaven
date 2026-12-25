//! A configuration-driven run of all four gates. Gate failures never
//! short-circuit independent work. A missing crawl makes size unavailable.
use super::{a11y, crawl};
use crate::site::host;
use fid_vocab::claims;
use glob::{MatchOptions, Pattern};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};
type Result<T> = std::result::Result<T, String>;

struct Config {
    digest: String,
    root: PathBuf,
    public_origin: String,
    pages: Vec<Pattern>,
    budget: u64,
    overrides: BTreeMap<String, (u64, String)>,
    sources: Vec<String>,
    rules: PathBuf,
    benchmark: String,
    tokens: PathBuf,
    suppressions: PathBuf,
}
fn bad(key: &str) -> String {
    format!("QA-CONFIG {key}")
}
fn string<'a>(t: &'a toml::Table, k: &str) -> Result<&'a str> {
    t.get(k).and_then(toml::Value::as_str).filter(|s| !s.trim().is_empty()).ok_or_else(|| bad(k))
}
fn strings(t: &toml::Table, k: &str) -> Result<Vec<String>> {
    let list = t.get(k).and_then(toml::Value::as_array).filter(|a| !a.is_empty()).ok_or_else(|| bad(k))?;
    list.iter()
        .map(|v| {
            let s = v.as_str().filter(|s| !s.is_empty()).ok_or_else(|| bad(k))?;
            Pattern::new(s).map_err(|_| bad(k))?;
            Ok(s.to_string())
        })
        .collect()
}
fn budget(t: &toml::Table, k: &str) -> Result<u64> {
    t.get(k)
        .and_then(toml::Value::as_integer)
        .filter(|&v| (1..=9_007_199_254_740).contains(&v))
        .map(|v| v as u64)
        .ok_or_else(|| bad(k))
}

fn load(path: &Path) -> Result<Config> {
    let base = path.parent().ok_or_else(|| bad("config"))?;
    let raw = host::read(path).map_err(|_| bad("config"))?;
    let t = raw.parse::<toml::Table>().map_err(|e| format!("QA-CONFIG config {e}"))?;
    let digest = fid_types::Digest::from_bytes(fid_canon::digest_bytes(raw.as_bytes()).0);
    let root = base.join(string(&t, "root")?);
    let public_origin = crawl::origin(string(&t, "public_origin")?).map_err(|_| bad("public_origin"))?;
    let patterns = if t.contains_key("pages") { strings(&t, "pages")? } else { vec!["**/*.html".into()] };
    let pages = patterns
        .iter()
        .map(|s| Pattern::new(s.trim_start_matches('/')).map_err(|_| bad("pages")))
        .collect::<Result<_>>()?;
    let mut overrides = BTreeMap::new();
    let key = "size_overrides";
    for item in t.get(key).and_then(toml::Value::as_array).ok_or_else(|| bad(key))? {
        let row = item.as_table().ok_or_else(|| bad(key))?;
        let page = string(row, "page").map_err(|_| bad(key))?.trim_start_matches('/').to_owned();
        let kb = budget(row, "budget_kb").map_err(|_| bad(key))?;
        let reason = string(row, "reason").map_err(|_| bad(key))?;
        if page.is_empty() || overrides.insert(page, (kb, reason.into())).is_some() {
            return Err(bad(key));
        }
    }
    let sources =
        strings(&t, "lint_sources")?.into_iter().map(|s| base.join(s).to_string_lossy().replace('\\', "/")).collect();
    Ok(Config {
        digest: digest.as_str().into(),
        root,
        public_origin,
        pages,
        budget: budget(&t, "size_budget_kb")?,
        overrides,
        sources,
        rules: base.join(string(&t, "lint_rules")?),
        benchmark: string(&t, "lint_benchmark_prefix")?.into(),
        tokens: base.join(string(&t, "tokens")?),
        suppressions: base.join(string(&t, "a11y_suppressions")?),
    })
}

fn crawl_site(c: &Config) -> Result<crawl::Report> {
    let opts =
        MatchOptions { case_sensitive: true, require_literal_separator: true, require_literal_leading_dot: false };
    let pages = host::list(&c.root)?
        .into_iter()
        .filter(|s| s.ends_with(".html") && c.pages.iter().any(|pat| pat.matches_with(s, opts)))
        .collect();
    crawl::run(&crawl::Options {
        root: c.root.clone(),
        pages: Some(pages),
        public_origin: Some(c.public_origin.clone()),
        browser: None,
    })
}
fn accessible(c: &Config) -> Result<(bool, Vec<Value>)> {
    let report = a11y::run(&a11y::Options {
        root: c.root.clone(),
        tokens: c.tokens.clone(),
        config: Some(c.suppressions.clone()),
    })
    .map_err(|e| e.to_string())?;
    let mut findings = report
        .violations
        .iter()
        .map(|v| json!({"page":v.page,"line":v.line,"rule":v.rule,"element":v.element,"detail":v.detail}))
        .collect::<Vec<_>>();
    findings
        .extend(report.unmatched.iter().map(|s| json!({"page":s.page,"rule":s.rule,"detail":"unmatched suppression"})));
    Ok((report.exit_code() != 0, findings))
}
fn lint(c: &Config) -> Result<(bool, Vec<Value>)> {
    let mut files = BTreeSet::new();
    for pattern in &c.sources {
        for entry in glob::glob(pattern).map_err(|e| e.to_string())? {
            let file = entry.map_err(|e| e.to_string())?;
            if file.is_file() {
                files.insert(file);
            }
            if files.len() > 100_000 {
                return Err("too many lint sources".into());
            }
        }
    }
    if files.is_empty() {
        return Err("no lint sources".into());
    }
    let rules = claims::load_rules(&c.rules, std::slice::from_ref(&c.benchmark)).map_err(|e| e.to_string())?;
    let report = claims::lint_paths(&rules, &files.into_iter().collect::<Vec<_>>()).map_err(|e| e.to_string())?;
    let findings = report
        .findings
        .iter()
        .map(|f| json!({"file":f.file,"line":f.line,"col":f.col,"rule":f.rule,"message":f.message}))
        .collect();
    Ok((report.exit_code() != 0, findings))
}
fn size(c: &Config, report: &crawl::Report) -> Result<(bool, Vec<Value>)> {
    let mut findings = Vec::new();
    for page in &report.pages {
        let budget = c.overrides.get(&page.path).map_or(c.budget, |(kb, _)| *kb);
        let mut bytes = c.root.join(&page.path).metadata().map_err(|e| e.to_string())?.len();
        let mut counted = BTreeSet::new();
        for r in &page.requests {
            if r.own_origin
                && matches!(r.kind.to_ascii_lowercase().as_str(), "stylesheet" | "script" | "font" | "fetch" | "xhr")
                && counted.insert(&r.url)
            {
                bytes = bytes.checked_add(r.bytes).ok_or("size overflow")?;
            }
        }
        if bytes > budget * 1000 {
            findings.push(json!({"page":page.path,"bytes":bytes,"budget_kb":budget}));
        }
    }
    Ok((!findings.is_empty(), findings))
}

pub struct Report {
    pub value: Value,
    pub exit: u8,
}
pub fn run(path: &Path) -> Result<Report> {
    let c = load(path)?;
    let mut gates = Vec::new();
    let mut exit = 0;
    let mut gate = |name: &str, outcome: Result<(bool, Vec<Value>)>| {
        let (code, status, findings) = match outcome {
            Ok((false, v)) => (0, "pass", v),
            Ok((true, v)) => (1, "fail", v),
            Err(e) => (2, "not_run", vec![json!({"error":e})]),
        };
        exit = exit.max(code);
        gates.push(json!({"name":name,"status":status,"findings":findings}));
    };
    let crawled = crawl_site(&c);
    gate(
        "crawl",
        crawled.as_ref().map_err(Clone::clone).map(|r| {
            let failures = r.findings();
            (!failures.is_empty(), failures)
        }),
    );
    gate("a11y", accessible(&c));
    gate("lint", lint(&c));
    gate("size", crawled.as_ref().map_err(|_| "crawl unavailable".to_string()).and_then(|r| size(&c, r)));
    let overrides = c
        .overrides
        .iter()
        .map(|(page, (kb, reason))| json!({"page":page,"budget_kb":kb,"reason":reason}))
        .collect::<Vec<_>>();
    Ok(Report { exit, value: json!({"config_sha256":c.digest,"gates":gates,"overrides":overrides}) })
}
