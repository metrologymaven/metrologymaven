//! Chromium's DevTools pipe is a pair of inherited local file descriptors.
//! The auxiliary Node launcher sets up descriptors 3/4 portably, with no
//! listening port or WebSocket. The Rust client owns the protocol and limits.
use super::{text, Result};
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::SocketAddr,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
    thread,
    time::{Duration, Instant},
};

const MAX_EVENT: u64 = 8 * 1024 * 1024;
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
        PathBuf::from("/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge")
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

// Commands wait for a write acknowledgement. A hung child cannot block
// either an outbound command or the event loop indefinitely.
type CommandFrame = (Vec<u8>, SyncSender<Result<()>>);
struct Pipe {
    commands: SyncSender<CommandFrame>,
    events: Receiver<Result<Value>>,
}

fn read_event(input: &mut impl BufRead) -> Result<Value> {
    let mut bytes = Vec::new();
    input.take(MAX_EVENT + 1).read_until(0, &mut bytes).map_err(|e| e.to_string())?;
    if bytes.pop() != Some(0) {
        return Err("closed, incomplete or oversized DevTools frame".into());
    }
    serde_json::from_slice(&bytes).map_err(|e| e.to_string())
}

impl Pipe {
    fn open(child: &mut Child) -> Result<Self> {
        let mut output = child.stdin.take().ok_or("missing DevTools input")?;
        let mut input = BufReader::new(child.stdout.take().ok_or("missing DevTools output")?);
        let (commands, frames) = mpsc::sync_channel::<CommandFrame>(1);
        let (replies, events) = mpsc::sync_channel(8);
        thread::Builder::new()
            .spawn(move || {
                for (frame, ack) in frames {
                    let written = output.write_all(&frame).map_err(|e| e.to_string());
                    if ack.send(written).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        thread::Builder::new()
            .spawn(move || loop {
                let event = read_event(&mut input);
                let failed = event.is_err();
                if replies.send(event).is_err() || failed {
                    break;
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { commands, events })
    }

    fn write(&self, msg: &Value) -> Result<()> {
        let mut frame = serde_json::to_vec(msg).map_err(|e| e.to_string())?;
        frame.push(0);
        let (ack, written) = mpsc::sync_channel(1);
        self.commands.try_send((frame, ack)).map_err(|_| "DevTools pipe unavailable")?;
        written.recv_timeout(COMMAND).map_err(|_| "DevTools write timeout")?
    }
}

pub(super) struct Browser {
    pipe: Pipe,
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
    pub fn start(path: Option<&Path>, proxy: Option<SocketAddr>, expected: &str) -> Result<Self> {
        if proxy.is_some_and(|addr| !addr.ip().is_loopback()) {
            return Err("non-loopback proxy".into());
        }
        // Even speculative connections must go through the disabled proxy.
        // Tests may substitute their own local trap to observe any leakage.
        let proxy = proxy.map_or_else(|| "qa-proxy.invalid:80".into(), |addr| addr.to_string());
        let profile = tempfile::tempdir().map_err(|e| e.to_string())?;
        let mut command = Command::new("node");
        command.args(["--input-type=commonjs", "-e", include_str!("pipe.cjs"), "--"]).arg(executable(path));
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000).arg("--edge-skip-compat-layer-relaunch");
        }
        let child = command
            .args([
                "--headless=new",
                "--remote-debugging-pipe",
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
                "--host-resolver-rules=MAP * ~NOTFOUND",
                "--proxy-bypass-list=<-loopback>",
                "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
            ])
            .arg(format!("--proxy-server=http://{proxy}"))
            .arg(format!("--user-data-dir={}", profile.path().display()))
            .arg("about:blank")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| format!("cannot start Node.js DevTools launcher: {e}"))?;
        let mut process = Process { child, _profile: profile };
        let pipe = Pipe::open(&mut process.child)?;
        let mut browser = Self { pipe, _process: process, next: 0, version: String::new(), session: None };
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
        self.pipe.write(&msg)?;
        Ok(self.next)
    }
    pub fn receive(&mut self) -> Result<Option<Value>> {
        match self.pipe.events.recv_timeout(POLL) {
            Ok(event) => event.map(Some),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Err("browser closed".into()),
        }
    }
    fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        let id = self.send(method, params)?;
        let until = Instant::now() + if method == "Browser.getVersion" { STARTUP } else { COMMAND };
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_one_bounded_frame_at_a_time() -> Result<()> {
        let mut input = BufReader::with_capacity(3, &b"{\"id\":1}\0{\"id\":2}\0{}"[..]);
        assert_eq!(read_event(&mut input)?["id"], 1);
        assert_eq!(read_event(&mut input)?["id"], 2);
        // A complete JSON value without a frame terminator is truncated.
        assert!(read_event(&mut input).is_err());
        let mut oversized = vec![b' '; MAX_EVENT as usize];
        oversized.extend_from_slice(b"{}\0");
        assert!(read_event(&mut oversized.as_slice()).is_err());
        Ok(())
    }
}
