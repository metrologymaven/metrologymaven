//! An isolated Chromium profile, with a loopback-only debugging transport.
//! The proxy is a local deny sink as a second barrier behind Fetch interception.
use super::{text, Result};
use serde_json::{json, Value};
use std::{
    io::ErrorKind,
    net::{SocketAddr, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use tungstenite::{Message, WebSocket};

const STARTUP: Duration = Duration::from_secs(20);
const COMMAND: Duration = Duration::from_secs(5);
const POLL: Duration = Duration::from_millis(75);

fn executable(path: Option<&Path>) -> PathBuf {
    if let Some(path) = path {
        return path.to_path_buf();
    }
    if let Some(path) = std::env::var_os("FID_QA_BROWSER") {
        return path.into();
    }
    #[cfg(windows)]
    for var in ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"] {
        if let Some(base) = std::env::var_os(var) {
            let exe = PathBuf::from(base).join("Microsoft/Edge/Application/msedge.exe");
            if exe.is_file() {
                return exe;
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        return PathBuf::from("/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge");
    }
    #[cfg(not(target_os = "macos"))]
    PathBuf::from("microsoft-edge")
}

struct Process {
    child: Child,
    _profile: tempfile::TempDir,
}
impl Drop for Process {
    fn drop(&mut self) {
        let limit = Instant::now() + Duration::from_millis(750);
        while Instant::now() < limit {
            if self.child.try_wait().ok().flatten().is_some() {
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub(super) struct Browser {
    socket: WebSocket<TcpStream>,
    _process: Process,
    next: u64,
    pub version: String,
    session: Option<String>,
}
impl Drop for Browser {
    fn drop(&mut self) {
        self.session = None;
        let _ = self.send("Browser.close", json!({}));
    }
}
impl Browser {
    pub fn start(path: Option<&Path>, proxy: SocketAddr, expected: &str) -> Result<Self> {
        if !proxy.ip().is_loopback() {
            return Err("non-loopback proxy".into());
        }
        let profile = tempfile::tempdir().map_err(|e| e.to_string())?;
        let mut command = Command::new(executable(path));
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // Edge's Windows compatibility launcher otherwise detaches and exits
            // successfully before writing DevToolsActivePort. Keep ownership of
            // the process so the profile can be closed even on startup failure.
            command.creation_flags(0x08000000).arg("--edge-skip-compat-layer-relaunch");
        }
        let child = command
            .args([
                "--headless=new",
                "--remote-debugging-port=0",
                "--remote-debugging-address=127.0.0.1",
                "--no-first-run",
                "--no-default-browser-check",
                "--disable-component-update",
                "--disable-sync",
                "--disable-background-networking",
                "--disable-extensions",
                "--disable-default-apps",
                "--disable-quic",
                "--disable-breakpad",
                "--disable-features=Translate,MediaRouter,OptimizationHints",
                "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1",
                "--proxy-bypass-list=127.0.0.1",
            ])
            .arg(format!("--proxy-server=http://{proxy}"))
            .arg(format!("--user-data-dir={}", profile.path().display()))
            .arg("about:blank")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
        let active = profile.path().join("DevToolsActivePort");
        let mut process = Process { child, _profile: profile };
        let until = Instant::now() + STARTUP;
        let (port, path) = loop {
            if let Ok(data) = std::fs::read_to_string(&active) {
                let mut lines = data.lines();
                if let (Some(p), Some(path)) = (lines.next().and_then(|n| n.parse::<u16>().ok()), lines.next()) {
                    if path.starts_with("/devtools/browser/") {
                        break (p, path.to_string());
                    }
                }
            }
            if let Some(status) = process.child.try_wait().map_err(|e| e.to_string())? {
                if !status.success() {
                    return Err(format!("browser exited before startup ({status})"));
                }
            }
            if Instant::now() > until {
                return Err("timed out waiting for DevToolsActivePort".into());
            }
            thread::sleep(Duration::from_millis(50));
        };
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        let stream = TcpStream::connect_timeout(&addr, COMMAND).map_err(|e| e.to_string())?;
        stream.set_read_timeout(Some(COMMAND)).map_err(|e| e.to_string())?;
        stream.set_write_timeout(Some(COMMAND)).map_err(|e| e.to_string())?;
        let (socket, _) = tungstenite::client(format!("ws://{addr}{path}"), stream).map_err(|e| e.to_string())?;
        socket.get_ref().set_read_timeout(Some(POLL)).map_err(|e| e.to_string())?;
        let mut browser = Self { socket, _process: process, next: 0, version: String::new(), session: None };
        let info = browser.call("Browser.getVersion", json!({}))?;
        let product = text(&info["product"]);
        let version = product.rsplit('/').next().unwrap_or("");
        if version != expected {
            return Err(format!("expected {expected}, found {product}"));
        }
        browser.version = version.into();
        Ok(browser)
    }
    pub fn send(&mut self, method: &str, params: Value) -> Result<u64> {
        self.next += 1;
        let mut msg = json!({"id":self.next,"method":method,"params":params});
        if let Some(s) = &self.session {
            msg["sessionId"] = json!(s);
        }
        self.socket.send(Message::Text(msg.to_string().into())).map_err(|e| e.to_string())?;
        Ok(self.next)
    }
    pub fn receive(&mut self) -> Result<Option<Value>> {
        match self.socket.read() {
            Ok(Message::Text(t)) => serde_json::from_str(&t).map(Some).map_err(|e| e.to_string()),
            Ok(Message::Close(_)) => Err("browser closed".into()),
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                Ok(None)
            }
            Err(e) => Err(e.to_string()),
            _ => Ok(None),
        }
    }
    fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        let id = self.send(method, params)?;
        let until = Instant::now() + COMMAND;
        while Instant::now() < until {
            let Some(mut reply) = self.receive()? else { continue };
            if reply["id"] == id {
                if reply.get("error").is_some() {
                    return Err(format!("{method} {}", reply["error"]));
                }
                return Ok(reply["result"].take());
            }
        }
        Err(format!("{method} timeout"))
    }
    pub fn open(&mut self) -> Result<String> {
        let context =
            self.call("Target.createBrowserContext", json!({"disposeOnDetach":true}))?["browserContextId"].take();
        let page = self.call("Target.createTarget", json!({"url":"about:blank","browserContextId":context}))?
            ["targetId"]
            .take();
        let session = self.call("Target.attachToTarget", json!({"targetId":page,"flatten":true}))?;
        self.session = Some(text(&session["sessionId"]).into());
        self.call("Page.enable", json!({}))?;
        self.call("Network.enable", json!({}))?;
        self.call("Network.setCacheDisabled", json!({"cacheDisabled":true}))?;
        self.call("Network.setBypassServiceWorker", json!({"bypass":true}))?;
        self.call("Fetch.enable", json!({"patterns":[{"urlPattern":"*","requestStage":"Request"}]}))?;
        Ok(text(&context).into())
    }
    pub fn close(&mut self, context: &str) -> Result<()> {
        self.session = None;
        self.call("Target.disposeBrowserContext", json!({"browserContextId":context}))?;
        Ok(())
    }
}
