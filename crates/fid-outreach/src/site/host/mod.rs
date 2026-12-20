//! A deliberately plain loopback file server for checking generated sites.
//! No redirects, fallback routes, rewrites, content negotiation or network proxy.
mod refs;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread::{self, JoinHandle},
    time::Duration,
};
use url::Url;

const MAX_FILES: usize = 100_000;
const MAX_BODY: u64 = 64 * 1024 * 1024;
const MAX_URL: usize = 8192;
const DEADLINE: Duration = Duration::from_secs(4);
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
pub(crate) fn file(root: &Path, prefix: &str, target: &str) -> Option<PathBuf> {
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

pub(crate) fn mime(path: &Path) -> &'static str {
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
fn response(mut stream: TcpStream, root: &Path, prefix: &str) -> std::io::Result<()> {
    stream.set_read_timeout(Some(DEADLINE))?;
    stream.set_write_timeout(Some(DEADLINE))?;
    let mut header = [0u8; 16384];
    let mut n = 0;
    let start = std::time::Instant::now();
    while n < header.len() && start.elapsed() < DEADLINE {
        let r = stream.read(&mut header[n..])?;
        if r == 0 {
            return Ok(());
        }
        n += r;
        if header[..n].windows(4).any(|s| s == b"\r\n\r\n") {
            break;
        }
    }
    let mut request =
        std::str::from_utf8(&header[..n]).unwrap_or("").lines().next().unwrap_or("").split_ascii_whitespace();
    let method = request.next().unwrap_or("");
    let target = request.next().unwrap_or("");
    let path = if matches!(method, "GET" | "HEAD") && n < header.len() && target.len() <= MAX_URL {
        file(root, prefix, target)
    } else {
        None
    };
    if let Some(path) = path {
        let body = fs::File::open(&path)?;
        let len = body.metadata()?.len().min(MAX_BODY);
        write!(stream,"HTTP/1.1 200 OK\r\nContent-Length: {len}\r\nContent-Type: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n",mime(&path))?;
        if method == "GET" {
            std::io::copy(&mut body.take(len), &mut stream)?;
        }
    } else {
        stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
    }
    Ok(())
}

pub struct Server {
    pub(crate) addr: SocketAddr,
    pub origin: String,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}
impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(100));
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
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
        let root = Arc::new(root.canonicalize().map_err(|e| e.to_string())?);
        if !root.is_dir() {
            return Err("root is not a directory".into());
        }
        let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|e| e.to_string())?;
        let addr = listener.local_addr().map_err(|e| e.to_string())?;
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let worker = thread::Builder::new()
            .spawn(move || {
                let mut workers = Vec::<JoinHandle<()>>::new();
                for accepted in listener.incoming() {
                    if stopped.load(Ordering::Acquire) {
                        break;
                    }
                    let Ok(stream) = accepted else { break };
                    workers.retain(|job| !job.is_finished());
                    if workers.len() >= 16 {
                        let _ = workers.remove(0).join();
                    }
                    let (base, path) = (Arc::clone(&root), prefix.clone());
                    if let Ok(job) = thread::Builder::new().spawn(move || {
                        let _ = response(stream, &base, &path);
                    }) {
                        workers.push(job);
                    }
                }
                for job in workers {
                    let _ = job.join();
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { addr, origin: format!("http://{addr}"), stop, worker: Some(worker) })
    }
    fn status(&self, target: &str) -> Result<u16> {
        if target.len() > MAX_URL {
            return Ok(414);
        }
        let mut conn = TcpStream::connect_timeout(&self.addr, DEADLINE).map_err(|e| e.to_string())?;
        conn.set_read_timeout(Some(DEADLINE)).map_err(|e| e.to_string())?;
        conn.set_write_timeout(Some(DEADLINE)).map_err(|e| e.to_string())?;
        write!(conn, "GET {target} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n", self.addr)
            .map_err(|e| e.to_string())?;
        let mut data = [0; 12];
        conn.read_exact(&mut data).map_err(|e| e.to_string())?;
        let code = std::str::from_utf8(&data)
            .ok()
            .and_then(|s| s.split_ascii_whitespace().nth(1))
            .and_then(|s| s.parse().ok())
            .ok_or("invalid HTTP response")?;
        std::io::copy(&mut conn.take(MAX_BODY + 16384), &mut std::io::sink()).map_err(|e| e.to_string())?;
        Ok(code)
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
                    let s = server.status(target)?;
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
