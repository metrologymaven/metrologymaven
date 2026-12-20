//! An in-process static file server for mirror checks and the browser crawl.
//! D-059 permits no listener here. Both clients dispatch requests directly.
//! No redirects, fallback routes, rewrites, content negotiation or network proxy.
mod refs;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    hash::{BuildHasher, RandomState},
    io::{Read, Write},
    path::{Path, PathBuf},
};
use url::Url;

const MAX_FILES: usize = 100_000;
const MAX_BODY: u64 = 64 * 1024 * 1024;
const MAX_URL: usize = 8192;
type Result<T> = std::result::Result<T, String>;

fn decode(path: &str) -> Option<String> {
    let mut source = path.as_bytes().iter().copied();
    let mut bytes = Vec::new();
    while let Some(c) = source.next() {
        if c == b'%' {
            let hi = char::from(source.next()?).to_digit(16)?;
            let lo = char::from(source.next()?).to_digit(16)?;
            bytes.push((hi * 16 + lo) as u8);
        } else {
            bytes.push(c);
        }
    }
    String::from_utf8(bytes).ok()
}
fn safe(part: &str) -> bool {
    !matches!(part, "." | "..")
        && !part.contains(['\\', ':'])
        && !part.chars().any(char::is_control)
        && !part.ends_with(['.', ' '])
}
fn file(root: &Path, prefix: &str, target: &str) -> Option<PathBuf> {
    let url = decode(target.split('?').next()?)?;
    let suffix = url.strip_prefix(prefix)?;
    let mut path = root.to_path_buf();
    for part in suffix.split('/') {
        if !safe(part) {
            return None;
        }
        path.push(part);
        if path.symlink_metadata().ok()?.file_type().is_symlink() {
            return None;
        }
    }
    if path.is_dir() {
        path.push("index.html");
    } else if suffix.ends_with('/') {
        return None;
    }
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_BODY || !path.canonicalize().ok()?.starts_with(root) {
        return None;
    }
    Some(path)
}

fn mime(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase().as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "gif" => "image/gif",
        "jpg" | "jpeg" => "image/jpeg",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "wasm" => "application/wasm",
        "webp" => "image/webp",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

pub(crate) struct Response {
    pub status: u16,
    pub mime: &'static str,
    pub length: u64,
}

pub struct Server {
    root: PathBuf,
    prefix: String,
    pub origin: String,
}
impl Server {
    pub fn start(root: &Path, prefix: &str) -> Result<Self> {
        if !prefix.starts_with('/')
            || !prefix.ends_with('/')
            || prefix.contains("//")
            || !prefix.split('/').all(safe)
            || !prefix.bytes().all(|b| b.is_ascii_alphanumeric() || b"/._-~".contains(&b))
        {
            return Err("invalid prefix".into());
        }
        let prefix = prefix.to_owned();
        let root = root.canonicalize().map_err(|e| e.to_string())?;
        if !root.is_dir() {
            return Err("root is not a directory".into());
        }
        // Each crawl gets a fresh virtual origin. No browser request for
        // this address is ever continued onto the network.
        let port = 49152 + RandomState::new().hash_one(&root) % 16384;
        Ok(Self { root, prefix, origin: format!("http://127.0.0.1:{port}") })
    }

    pub(crate) fn serve(&self, method: &str, target: &str, mut body: impl Write) -> Result<Response> {
        let empty = |status| Response { status, mime: "text/plain", length: 0 };
        if target.len() > MAX_URL {
            return Ok(empty(414));
        }
        if !matches!(method, "GET" | "HEAD") {
            return Ok(empty(405));
        }
        let Some(path) = file(&self.root, &self.prefix, target) else {
            return Ok(empty(404));
        };
        let input = fs::File::open(&path).map_err(|e| e.to_string())?;
        let length = input.metadata().map_err(|e| e.to_string())?.len();
        if length > MAX_BODY {
            return Err("input too large".into());
        }
        if method == "GET" {
            let copied = std::io::copy(&mut input.take(length), &mut body).map_err(|e| e.to_string())?;
            if copied != length {
                return Err("incomplete file".into());
            }
        }
        Ok(Response { status: 200, mime: mime(&path), length })
    }
}

pub(crate) fn list(root: &Path) -> Result<Vec<String>> {
    let mut todo = vec![root.to_path_buf()];
    let mut files = Vec::new();
    let mut count = 0;
    while let Some(dir) = todo.pop() {
        for item in fs::read_dir(dir).map_err(|e| e.to_string())? {
            count += 1;
            if count > MAX_FILES {
                return Err("too many site entries".into());
            }
            let entry = item.map_err(|e| e.to_string())?;
            let kind = entry.file_type().map_err(|e| e.to_string())?;
            let path = entry.path();
            if kind.is_symlink() {
                return Err("site links are not supported".into());
            }
            if kind.is_dir() {
                todo.push(path);
            } else if kind.is_file() {
                let relative = path
                    .strip_prefix(root)
                    .ok()
                    .and_then(|p| p.to_str())
                    .ok_or("invalid file name")?
                    .replace('\\', "/");
                files.push(relative);
            }
        }
    }
    files.sort();
    Ok(files)
}
pub(crate) fn read(path: &Path) -> Result<String> {
    let mut s = String::new();
    fs::File::open(path)
        .map_err(|e| e.to_string())?
        .take(MAX_BODY + 1)
        .read_to_string(&mut s)
        .map_err(|e| e.to_string())?;
    if s.len() as u64 > MAX_BODY {
        return Err("input too large".into());
    }
    Ok(s)
}
pub(crate) fn page_url(origin: &str, prefix: &str, file: &str) -> Result<Url> {
    let mut base = Url::parse(origin).map_err(|e| e.to_string())?;
    base.set_path(&format!("{prefix}{}", file.replace('%', "%25")));
    Ok(base)
}

#[derive(Debug, PartialEq, Eq)]
pub struct Report {
    pub checked: usize,
    pub failures: Vec<(String, String, u16)>,
}
impl Report {
    pub fn json(&self) -> Value {
        json!({"checked":self.checked,"failures":self.failures.iter().map(|(file,reference,status)|json!({"file":file,"reference":reference,"status":status})).collect::<Vec<_>>()})
    }
    pub fn exit(&self) -> u8 {
        u8::from(!self.failures.is_empty())
    }
}
pub fn serve_check(root: &Path, prefix: &str) -> Result<Report> {
    let server = Server::start(root, prefix)?;
    let mut cache = BTreeMap::new();
    let mut failures = BTreeSet::new();
    for name in list(root)? {
        let lower = name.to_ascii_lowercase();
        let css = lower.ends_with(".css");
        if !css && !lower.ends_with(".html") && !lower.ends_with(".htm") {
            continue;
        }
        let base = page_url(&server.origin, prefix, &name)?;
        let data = read(&root.join(&name))?;
        for reference in refs::collect(&data, css)? {
            let raw = reference.trim();
            if raw.starts_with('#') || raw.starts_with("//") || Url::parse(raw).is_ok() {
                continue;
            }
            let Ok(mut url) = base.join(raw) else {
                failures.insert((name.clone(), reference, 400));
                continue;
            };
            if url.origin() != base.origin() {
                failures.insert((name.clone(), reference, 400));
                continue;
            }
            url.set_fragment(None);
            let target = &url[url::Position::BeforePath..];
            if cache.len() >= MAX_FILES && !cache.contains_key(target) {
                return Err("too many references".into());
            }
            let status = match cache.get(target) {
                Some(&s) => s,
                None => {
                    let s = server.serve("GET", target, std::io::sink())?.status;
                    cache.insert(target.to_owned(), s);
                    s
                }
            };
            if status != 200 {
                failures.insert((name.clone(), reference, status));
            }
        }
    }
    Ok(Report { checked: cache.len(), failures: failures.into_iter().collect() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_response_preserves_headers_and_limits() -> Result<()> {
        let root = tempfile::tempdir().map_err(|e| e.to_string())?;
        fs::write(root.path().join("index.html"), b"site").map_err(|e| e.to_string())?;
        let server = Server::start(root.path(), "/mirror/")?;
        let mut body = Vec::new();
        let head = server.serve("HEAD", "/mirror/?a=1", &mut body)?;
        assert_eq!((head.status, head.length, head.mime), (200, 4, "text/html; charset=utf-8"));
        assert!(body.is_empty());
        let get = server.serve("GET", "/mirror/", &mut body)?;
        assert_eq!((get.status, get.length, get.mime), (head.status, head.length, head.mime));
        assert_eq!(body, b"site");
        for path in ["/index.html", "/mirror/../index.html", "/mirror/%2e%2e/index.html"] {
            assert_eq!(server.serve("GET", path, &mut body)?.status, 404);
        }
        assert_eq!(server.serve("POST", "/mirror/", &mut body)?.status, 405);
        assert_eq!(server.serve("GET", &"x".repeat(MAX_URL + 1), &mut body)?.status, 414);
        assert_eq!(body, b"site");
        Ok(())
    }
}
