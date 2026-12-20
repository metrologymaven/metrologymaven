//! Browser-backed request audit. Ephemeral loopback origins are represented
//! by a path in the log. Public-origin resource loads use the same local
//! snapshot, including on a machine with no connection to the public site.
mod browser;
use crate::site::host::{self, Server};
use base64::prelude::*;
use browser::Browser;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    net::SocketAddr,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use url::Url;
type Result<T> = std::result::Result<T, String>;

const MAX_REQUESTS: usize = 32_768;
const MAX_PAGES: usize = 10_000;
const PIN: &str = include_str!("../../../../../site/qa-browser.toml");
fn text(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}

pub struct Options {
    pub root: PathBuf,
    pub pages: Option<Vec<String>>,
    pub public_origin: Option<String>,
    pub browser: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct Request {
    pub url: String,
    pub kind: String,
    pub own_origin: bool,
    pub bytes: u64,
    pub initiator: Value,
}
#[derive(Debug, Clone)]
pub struct Page {
    pub path: String,
    pub status: u16,
    pub requests: Vec<Request>,
}
#[derive(Debug)]
pub struct Report {
    pub browser_version: String,
    pub pages: Vec<Page>,
}
impl Report {
    pub fn findings(&self) -> Vec<Value> {
        self.pages
            .iter()
            .flat_map(|p| {
                p.requests
                    .iter()
                    .filter(|r| !r.own_origin)
                    .map(|r| json!({"page":p.path,"url":r.url,"initiator":r.initiator,"code":"CRAWL-OFF-ORIGIN"}))
            })
            .collect()
    }
    pub fn json(&self) -> Value {
        json!({"browser_version":self.browser_version,"pages":self.pages.iter().map(|p|json!({
 "path":p.path,"status":p.status,
 "requests":p.requests.iter().map(|r|{
 let mut entry=json!({"url":r.url,"type":r.kind,"own_origin":r.own_origin,"initiator":r.initiator});
 if r.own_origin{entry["bytes"]=json!(r.bytes);}
 entry}).collect::<Vec<_>>()
 })).collect::<Vec<_>>()})
    }
}
pub fn origin(raw: &str) -> Result<String> {
    let url = Url::parse(raw).map_err(|e| e.to_string())?;
    if !matches!(url.scheme(), "http" | "https")
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("invalid public origin".into());
    }
    Ok(url.origin().ascii_serialization())
}
struct Site<'a> {
    root: &'a Path,
    local: &'a str,
    public: Option<String>,
}
impl Site<'_> {
    fn classify(&self, raw: &str) -> (String, bool) {
        let Ok(url) = Url::parse(raw) else {
            return (raw.into(), false);
        };
        let o = url.origin().ascii_serialization();
        if o == self.local {
            (url[url::Position::BeforePath..].into(), true)
        } else {
            (url.to_string(), self.public.as_deref() == Some(&o))
        }
    }
    fn initiator(&self, v: &Value) -> Value {
        let stack = &v["stack"]["callFrames"][0];
        let info = if stack.get("url").is_some() { stack } else { v };
        let mut out = json!({"type":text(&v["type"])});
        if let Some(raw) = info["url"].as_str() {
            out["url"] = json!(self.classify(raw).0);
        }
        if let Some(line) = info["lineNumber"].as_u64() {
            out["line"] = json!(line.saturating_add(1));
        }
        out
    }
    fn intercept(&self, b: &mut Browser, params: &Value) -> Result<()> {
        let raw = text(&params["request"]["url"]);
        let (url, own) = self.classify(raw);
        let id = &params["requestId"];
        if !own {
            b.send("Fetch.failRequest", json!({"requestId":id,"errorReason":"BlockedByClient"}))?;
        } else if url.starts_with('/') {
            b.send("Fetch.continueRequest", json!({"requestId":id}))?;
        } else {
            // Never transmit a QA request to a production origin. Fulfil the
            // allowlisted public URL from the same immutable build instead.
            let parsed = Url::parse(&url).map_err(|e| e.to_string())?;
            let (code, kind, data) = if let Some(path) = host::file(self.root, "/", parsed.path()) {
                let mut bytes = Vec::new();
                std::fs::File::open(&path)
                    .and_then(|f| f.take(64 * 1024 * 1024).read_to_end(&mut bytes))
                    .map_err(|e| e.to_string())?;
                (200, host::mime(&path), bytes)
            } else {
                (404, "text/plain", Vec::new())
            };
            b.send(
                "Fetch.fulfillRequest",
                json!({"requestId":id,"responseCode":code,"responseHeaders":[
 {"name":"Content-Length","value":data.len().to_string()},{"name":"Content-Type","value":kind},
 {"name":"Access-Control-Allow-Origin","value":self.local}
 ],"body":BASE64_STANDARD.encode(data)}),
            )?;
        }
        Ok(())
    }
}

#[derive(Default)]
struct Network {
    status: Option<u16>,
    requests: BTreeMap<String, Request>,
    active: BTreeSet<String>,
    length: BTreeMap<String, u64>,
    transferred: BTreeMap<String, u64>,
}
impl Network {
    fn track(&mut self, site: &Site<'_>, method: &str, p: &Value, page: &str) -> Result<()> {
        let id = text(&p["requestId"]);
        match method {
            "Fetch.requestPaused" | "Network.requestWillBeSent" => {
                let raw = text(&p["request"]["url"]);
                if !raw.starts_with("https://") && !raw.starts_with("http://") {
                    return Ok(());
                }
                let paused = method == "Fetch.requestPaused";
                let id = if paused { p["networkId"].as_str().unwrap_or(id) } else { id };
                let (url, own_origin) = site.classify(raw);
                let request = self.requests.entry(id.into()).or_insert_with(|| Request {
                    url,
                    kind: String::new(),
                    own_origin,
                    bytes: 0,
                    initiator: json!({"type":"other"}),
                });
                if paused {
                    if request.kind.is_empty() {
                        request.kind = text(&p["resourceType"]).into();
                    }
                } else {
                    request.initiator = site.initiator(&p["initiator"]);
                    request.kind = text(&p["type"]).into();
                    self.active.insert(id.into());
                }
                if self.requests.len() > MAX_REQUESTS {
                    return Err("request limit".into());
                }
            }
            "Network.responseReceived" => {
                let headers = &p["response"]["headers"];
                if let Some(len) = headers
                    .as_object()
                    .and_then(|h| h.iter().find(|(k, _)| k.eq_ignore_ascii_case("content-length")))
                    .and_then(|(_, len)| text(len).parse().ok())
                {
                    self.length.insert(id.into(), len);
                }
                if self.requests.get(id).is_some_and(|r| r.kind == "Document" && r.url == page) {
                    let code = p["response"]["status"].as_f64().unwrap_or(0.) as u16;
                    if code != 200 {
                        return Err("document did not return 200".into());
                    }
                    self.status = Some(code);
                }
            }
            "Network.dataReceived" => {
                let bytes = self.transferred.entry(id.into()).or_default();
                *bytes = bytes.saturating_add(p["encodedDataLength"].as_u64().unwrap_or(0));
            }
            "Network.loadingFinished" | "Network.loadingFailed" => {
                self.active.remove(id);
                if let Some(r) = self.requests.get_mut(id) {
                    if method == "Network.loadingFailed" && r.kind == "Document" && r.url == page {
                        return Err("document failed".into());
                    }
                    // Static responses carry the encoded entity length. Do not count
                    // variable HTTP headers in the size gate.
                    r.bytes = self.length.remove(id).or_else(|| self.transferred.remove(id)).unwrap_or(0);
                }
            }
            _ => {}
        }
        Ok(())
    }
}
fn page(browser: &mut Browser, site: &Site<'_>, path: &str) -> Result<Page> {
    let url = host::page_url(site.local, "/", path)?;

    let nav = browser.send("Page.navigate", json!({"url":url.as_str()}))?;
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut loaded = None;
    let mut idle = Instant::now();
    let mut network = Network::default();
    loop {
        let now = Instant::now();
        if now > deadline {
            return Err("timeout".into());
        }
        if let Some(at) = loaded {
            if now.duration_since(at) >= Duration::from_secs(10)
                || (network.active.is_empty() && now.duration_since(idle) >= Duration::from_millis(500))
            {
                break;
            }
        }
        let Some(event) = browser.receive()? else { continue };
        if event["id"] == nav && (event.get("error").is_some() || event["result"].get("errorText").is_some()) {
            return Err("navigation failed".into());
        }
        let method = text(&event["method"]);
        let params = &event["params"];
        if method == "Page.loadEventFired" && loaded.is_none() {
            loaded = Some(Instant::now());
            idle = Instant::now();
            browser.send(
                "Runtime.evaluate",
                json!({"expression":"window.scrollTo(0,document.documentElement.scrollHeight)"}),
            )?;
        }
        if method == "Fetch.requestPaused" {
            site.intercept(browser, params)?;
        }
        if matches!(
            method,
            "Fetch.requestPaused" | "Network.requestWillBeSent" | "Network.loadingFinished" | "Network.loadingFailed"
        ) {
            idle = Instant::now();
        }
        network.track(site, method, params, url.path())?;
    }

    let mut requests = network.requests.into_values().collect::<Vec<_>>();
    requests.sort_by_cached_key(|r| (r.url.clone(), r.kind.clone(), r.initiator.to_string(), r.bytes));
    if !requests.iter().any(|r| r.url == url.path() && r.kind == "Document") {
        return Err("missing main document".into());
    }
    Ok(Page { path: path.into(), status: network.status.ok_or("missing document status")?, requests })
}

/// UTF-8 list of site-relative HTML files, one per line.
pub fn pages_file(path: &Path) -> Result<Vec<String>> {
    let list = host::read(path).map_err(|e| format!("CRAWL-IO {e}"))?;
    let pages =
        list.lines().map(str::trim).filter(|s| !s.is_empty()).take(MAX_PAGES + 1).map(String::from).collect::<Vec<_>>();
    if pages.len() > MAX_PAGES {
        return Err("CRAWL-IO too many pages".into());
    }
    Ok(pages)
}

pub fn run(opts: &Options) -> Result<Report> {
    let config = PIN.parse::<toml::Table>().map_err(|e| format!("CRAWL-BROWSER {e}"))?;
    if config.get("product").and_then(toml::Value::as_str) != Some("Edge") {
        return Err("CRAWL-BROWSER product".into());
    }
    let pin = config.get("version").and_then(toml::Value::as_str).ok_or("CRAWL-BROWSER version")?;
    run_pinned(opts, pin, None)
}
/// A loopback test proxy can be supplied to verify the interception boundary.
pub fn run_pinned(opts: &Options, pin: &str, test_proxy: Option<SocketAddr>) -> Result<Report> {
    let io = |e: String| format!("CRAWL-IO {e}");
    let root = opts.root.canonicalize().map_err(|e| io(e.to_string()))?;
    let files = host::list(&root)
        .map_err(io)?
        .into_iter()
        .filter(|s| s.to_ascii_lowercase().ends_with(".html"))
        .collect::<BTreeSet<_>>();
    let pages = if let Some(list) = &opts.pages {
        let mut pages = BTreeSet::new();
        for p in list {
            let key = p.trim_start_matches('/');
            if !files.contains(key) {
                return Err(format!("CRAWL-LOAD {p}"));
            }
            pages.insert(key.to_owned());
        }
        pages
    } else {
        files
    };
    if pages.is_empty() || pages.len() > MAX_PAGES {
        return Err("CRAWL-IO invalid page count".into());
    }
    let server = Server::start(&root, "/").map_err(io)?;
    let site = Site {
        root: &root,
        local: &server.origin,
        public: opts.public_origin.as_deref().map(origin).transpose().map_err(io)?,
    };
    let mut browser = Browser::start(opts.browser.as_deref(), test_proxy.unwrap_or(server.addr), pin)
        .map_err(|e| format!("CRAWL-BROWSER {e}"))?;
    let mut report = Report { browser_version: browser.version.clone(), pages: Vec::new() };
    let context = browser.open().map_err(|e| format!("CRAWL-BROWSER {e}"))?;
    for path in pages {
        report.pages.push(page(&mut browser, &site, &path).map_err(|e| format!("CRAWL-LOAD {path} {e}"))?);
    }
    browser.close(&context).map_err(io)?;
    Ok(report)
}
