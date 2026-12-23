//! Loopback listener (REQ-AUTO.CTRL.WIRE-001, -002, -005, -006): one thread per
//! connection, bounded reads with deadlines, and the discovery file's lifetime.
//!
//! Authentication (AUTO.CTRL.AUTH): each connection starts unauthenticated. `hello` gets a
//! fresh server nonce; `auth` consumes it (one attempt per nonce), re-reads the token file
//! with its permission check, verifies the client proof (bound to this instance ID) in
//! constant time and answers with the server proof. Any other operation before that, a wrong
//! or malformed proof, `auth` without a pending nonce, or a second `auth` gets `auth_failed`
//! and the connection closes. A token file that is too open gets `token_permissions` and
//! close, and is replaced by a new token. Authentication must complete
//! within `first_request_timeout` of connecting. Only authenticated requests reach the
//! [`Handler`].

use crate::auth::{self, AuthError, Nonce, AUTH_OP};
use crate::discovery::{self, Discovery};
use crate::error::{StartError, WireError};
use crate::frame::{Frame, LineReader};
use crate::msg::{
    auth_event, auth_params, hello_event, hello_versions, negotiate, parse_request, reply_limit, request_limit, Reply,
    ReplyBody, Request, HELLO_OP, MANIFEST_DIGEST, PROTOCOL_VERSIONS,
};
use crate::token::{Permissions, TokenFile};
use crate::wake;
use fid_canon::CValue;
use std::collections::BTreeMap;
use std::io::{self, ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Default connection limit: 8 [unverified].
pub const DEFAULT_MAX_CONNECTIONS: usize = 8;
/// How long the accept loop sleeps when no connection is waiting.
const ACCEPT_POLL: Duration = Duration::from_millis(5);
/// Most bytes read while discarding input before a close.
const DRAIN_BUDGET: usize = 32 * 1024 * 1024;
/// Concurrent refusals of over-limit connections.
const MAX_REFUSERS: usize = 8;
/// Bytes and time spent discarding a refused peer's input (before and after the reply).
const REFUSE_DRAIN_BYTES: usize = 64 * 1024;
const REFUSE_DRAIN_TIME: Duration = Duration::from_millis(250);

/// Receives the server's log events, as `(code, detail)`.
pub trait Log: Send + Sync {
    fn log(&self, code: &str, detail: &str);
}

/// A log that keeps events in memory (test harnesses, diagnostics).
#[derive(Debug, Default)]
pub struct MemoryLog(Mutex<Vec<(String, String)>>);

impl MemoryLog {
    /// All events so far.
    pub fn entries(&self) -> Vec<(String, String)> {
        lock(&self.0).clone()
    }

    /// True when an event with `code` was logged.
    pub fn contains(&self, code: &str) -> bool {
        lock(&self.0).iter().any(|(c, _)| c == code)
    }
}

impl Log for MemoryLog {
    fn log(&self, code: &str, detail: &str) {
        lock(&self.0).push((code.to_string(), detail.to_string()));
    }
}

/// A log that writes one line per event to standard error.
#[derive(Debug, Default, Clone, Copy)]
pub struct StderrLog;

impl Log for StderrLog {
    fn log(&self, code: &str, detail: &str) {
        eprintln!("fid-ctrl: {code}: {detail}");
    }
}

/// Answers every request other than `hello` (operations live in other nodes).
pub trait Handler: Send + Sync {
    fn handle(&self, req: &Request) -> ReplyBody;

    /// What answers one authenticated connection, if it has state of its own or replies more than
    /// once to a request (AUTO.CTRL.EXEC). Called once, right after the client proof verified; dropped
    /// when the connection ends. `None`: every request goes to [`Handler::handle`].
    ///
    /// `over` is set as soon as the server stops, before anything waits for the connection to end. Work that has not
    /// begun by then must not begin.
    fn connect(&self, _over: &Arc<AtomicBool>) -> Option<Box<dyn Connection>> {
        None
    }

    /// `sha256:` digest of the registry manifest the app runs. Told to a client that has
    /// authenticated, in the reply to its next `hello`.
    fn manifest_digest(&self) -> Option<String> {
        None
    }
}

/// Answers the requests of one authenticated connection. Must not block for long: the next line of
/// the connection is read when this returns.
pub trait Connection: Send {
    fn request(&mut self, req: Request, replies: Replies);

    /// Whether a request still runs, so that a client that says nothing is waiting for its reply and its
    /// connection is not idle.
    fn is_busy(&self) -> bool {
        false
    }
}

/// Where the replies to one request go. May be used from any thread, and after
/// [`Connection::request`] returned; a reply after the connection ended is an error.
#[derive(Debug, Clone)]
pub struct Replies {
    out: Out,
    v: u16,
    id: u64,
    op: String,
}

impl Replies {
    /// Sends one reply, whole, whatever else is being sent on the connection.
    pub fn send(&self, body: ReplyBody) -> io::Result<()> {
        send(&self.out, &Reply { v: self.v, id: Some(self.id), body }, &self.op)
    }
}

/// The writing half of a connection: one line at a time.
#[derive(Debug, Clone)]
struct Out(Arc<Mutex<TcpStream>>);

impl Out {
    fn shutdown(&self, how: Shutdown) {
        let _ = lock(&self.0).shutdown(how);
    }
}

/// Listener configuration.
#[derive(Debug, Clone)]
pub struct Config {
    /// `ctrl.address`: must be `127.0.0.1` or `::1`. The port is always ephemeral.
    pub address: String,
    /// Per-user runtime directory for the discovery file (location per OS: PLAT).
    pub discovery_dir: PathBuf,
    /// The token file (AUTO.CTRL.AUTH; location per OS: PLAT). Created at start if missing.
    pub token_path: PathBuf,
    /// Most concurrent connections.
    pub max_connections: usize,
    /// Longest wait for the first byte of the first request after connecting. Short, so
    /// unauthenticated sockets cannot hold connection slots. Authentication must also
    /// complete within this time of connecting (AUTO.CTRL.WIRE Design note on AUTH).
    pub first_request_timeout: Duration,
    /// Longest wait for the first byte of each later line.
    pub idle_timeout: Duration,
    /// Longest time from the first byte of a line to its newline (stall bound).
    pub line_timeout: Duration,
    /// Longest blocking write of a reply.
    pub write_timeout: Duration,
    /// Longest time spent discarding input before closing a refused connection.
    pub drain_timeout: Duration,
}

impl Config {
    /// Defaults: 8 connections, 10 s to the first request, 300 s idle, 10 s per line,
    /// 10 s per write, 2 s drain (the timeouts are this crate's choice [unverified]).
    pub fn new(address: &str, discovery_dir: &Path, token_path: &Path) -> Self {
        Config {
            address: address.to_string(),
            discovery_dir: discovery_dir.to_path_buf(),
            token_path: token_path.to_path_buf(),
            max_connections: DEFAULT_MAX_CONNECTIONS,
            first_request_timeout: Duration::from_secs(10),
            idle_timeout: Duration::from_secs(300),
            line_timeout: Duration::from_secs(10),
            write_timeout: Duration::from_secs(10),
            drain_timeout: Duration::from_secs(2),
        }
    }
}

/// Accepts only the exact loopback addresses `127.0.0.1` and `::1`.
pub fn loopback_address(s: &str) -> Option<IpAddr> {
    match s.parse::<IpAddr>().ok()? {
        a @ IpAddr::V4(v4) if v4 == Ipv4Addr::LOCALHOST => Some(a),
        a @ IpAddr::V6(v6) if v6 == Ipv6Addr::LOCALHOST => Some(a),
        _ => None,
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    match m.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    }
}

struct Shared {
    config: Config,
    instance_id: String,
    token: TokenFile,
    handler: Arc<dyn Handler>,
    log: Arc<dyn Log>,
    stop: AtomicBool,
    active: AtomicUsize,
    refusing: AtomicUsize,
    next_conn: AtomicU64,
    /// The socket of each connection, and the flag that tells its threads that it is over.
    conns: Mutex<BTreeMap<u64, (TcpStream, Arc<AtomicBool>)>>,
    workers: Mutex<Vec<JoinHandle<()>>>,
}

/// A running control-channel listener. [`Server::stop`] (or drop) closes every
/// connection and deletes the discovery file.
pub struct Server {
    local_addr: SocketAddr,
    discovery_path: PathBuf,
    shared: Arc<Shared>,
    accept: Option<JoinHandle<()>>,
}

impl Server {
    /// Validates the address, replaces the token file with a fresh owner-only token (creating
    /// it and its directory if missing), binds an ephemeral loopback port, writes the discovery
    /// file and starts accepting. A non-loopback address logs `ctrl_non_loopback` and returns
    /// before any socket or file exists. The token is rotated at every start, so no token from
    /// before the start is accepted; a file found too open is also logged as
    /// `token_permissions`. If the rotation fails the start fails (`StartError::Token`).
    pub fn start(config: Config, handler: Arc<dyn Handler>, log: Arc<dyn Log>) -> Result<Server, StartError> {
        let Some(ip) = loopback_address(&config.address) else {
            log.log(WireError::NonLoopback.code(), &format!("refusing to listen on {:?}", config.address));
            return Err(StartError::NonLoopback(config.address));
        };
        let token = TokenFile::ensure(&config.token_path).map_err(StartError::Token)?;
        // A file found too open is reported; the rotation below replaces it like any other.
        if let Ok(Permissions::Wider(_)) = token.permissions() {
            log.log(
                AuthError::TokenPermissions.code(),
                "the token file was too open or not a regular file; it was replaced with a new token",
            );
        }
        // Every start rotates the token (REQ-AUTO.CTRL.AUTH-002): no token from before this
        // start is accepted, whatever happened to the file while the app was not running.
        token.rotate().map_err(StartError::Token)?;
        let listener = TcpListener::bind(SocketAddr::new(ip, 0))?;
        listener.set_nonblocking(true)?;
        let local_addr = listener.local_addr()?;
        let instance_id = new_instance_id(local_addr.port());
        let record = Discovery::new(ip, local_addr.port(), &instance_id);
        let discovery_path = discovery::write(&config.discovery_dir, &record)?;
        log.log("ctrl_listening", &format!("{local_addr} instance {instance_id}"));
        let shared = Arc::new(Shared {
            config,
            instance_id,
            token,
            handler,
            log,
            stop: AtomicBool::new(false),
            active: AtomicUsize::new(0),
            refusing: AtomicUsize::new(0),
            next_conn: AtomicU64::new(0),
            conns: Mutex::new(BTreeMap::new()),
            workers: Mutex::new(Vec::new()),
        });
        let s = Arc::clone(&shared);
        let accept = thread::Builder::new().name("fid-ctrl-accept".into()).spawn(move || accept_loop(&listener, &s));
        let accept = match accept {
            Ok(h) => h,
            Err(e) => {
                let _ = std::fs::remove_file(&discovery_path);
                return Err(StartError::Io(e));
            }
        };
        Ok(Server { local_addr, discovery_path, shared, accept: Some(accept) })
    }

    /// The bound loopback address and port.
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// Path of the discovery file.
    pub fn discovery_path(&self) -> &Path {
        &self.discovery_path
    }

    /// This app instance's ID.
    pub fn instance_id(&self) -> &str {
        &self.shared.instance_id
    }

    /// Connections currently being served.
    pub fn active_connections(&self) -> usize {
        self.shared.active.load(Ordering::SeqCst)
    }

    /// Clean shutdown: stop accepting, close every connection, join every thread and
    /// delete the discovery file.
    pub fn stop(mut self) -> io::Result<()> {
        self.shutdown()
    }

    /// Tells every thread that the server stops. That alone ends each one that reads or waits ([`crate::wake`]). One that
    /// writes to a client that does not read ends by the shutdown of its socket, or by the write timeout.
    fn tell(&self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        for (_, over) in lock(&self.shared.conns).values() {
            over.store(true, Ordering::SeqCst);
        }
    }

    fn shutdown(&mut self) -> io::Result<()> {
        let Some(accept) = self.accept.take() else {
            return Ok(());
        };
        self.tell();
        let _ = accept.join();
        // Again, for a connection that came in between.
        self.tell();
        for (stream, _) in lock(&self.shared.conns).values() {
            let _ = stream.shutdown(Shutdown::Both);
        }
        let workers: Vec<_> = lock(&self.shared.workers).drain(..).collect();
        for w in workers {
            let _ = w.join();
        }
        self.shared.log.log("ctrl_stopped", &self.local_addr.to_string());
        match std::fs::remove_file(&self.discovery_path) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

/// A unique, non-secret instance ID: 32 hex digits of SHA-256 over time, process and a counter.
fn new_instance_id(port: u16) -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let seed = format!("{nanos}:{}:{n}:{port}", std::process::id());
    let d = fid_canon::digest_bytes(seed.as_bytes());
    d.0[..16].iter().map(|b| format!("{b:02x}")).collect()
}

fn accept_loop(listener: &TcpListener, shared: &Arc<Shared>) {
    while !shared.stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, peer)) => admit(stream, peer, shared),
            Err(e) if e.kind() == ErrorKind::WouldBlock || e.kind() == ErrorKind::Interrupted => {
                thread::sleep(ACCEPT_POLL)
            }
            Err(e) => {
                shared.log.log("ctrl_accept_error", &e.to_string());
                thread::sleep(ACCEPT_POLL);
            }
        }
        lock(&shared.workers).retain(|w| !w.is_finished());
    }
}

/// Decrements the active count and unregisters the connection when its thread ends.
struct Slot {
    shared: Arc<Shared>,
    id: u64,
}

impl Drop for Slot {
    fn drop(&mut self) {
        lock(&self.shared.conns).remove(&self.id);
        self.shared.active.fetch_sub(1, Ordering::SeqCst);
    }
}

fn admit(stream: TcpStream, peer: SocketAddr, shared: &Arc<Shared>) {
    // Accepted sockets may inherit non-blocking mode (Windows, BSD); serve them blocking.
    if stream.set_nonblocking(false).is_err() || stream.set_write_timeout(Some(shared.config.write_timeout)).is_err() {
        return;
    }
    if !peer.ip().is_loopback() {
        shared.log.log(WireError::NonLoopback.code(), &format!("dropping peer {peer}"));
        return;
    }
    if shared.active.load(Ordering::SeqCst) >= shared.config.max_connections {
        shared.log.log(WireError::TooManyConnections.code(), &peer.to_string());
        // Refuse off the accept thread, so a refused peer cannot stall accepting. At
        // most MAX_REFUSERS refusals run at once; beyond that the socket is just dropped.
        if shared.refusing.fetch_add(1, Ordering::SeqCst) >= MAX_REFUSERS {
            shared.refusing.fetch_sub(1, Ordering::SeqCst);
            return;
        }
        let s = Arc::clone(shared);
        let spawned = thread::Builder::new().name("fid-ctrl-refuse".into()).spawn(move || {
            refuse(stream);
            s.refusing.fetch_sub(1, Ordering::SeqCst);
        });
        if spawned.is_err() {
            shared.refusing.fetch_sub(1, Ordering::SeqCst);
        }
        return;
    }
    let Ok(registered) = stream.try_clone() else {
        return;
    };
    let id = shared.next_conn.fetch_add(1, Ordering::SeqCst);
    shared.active.fetch_add(1, Ordering::SeqCst);
    let over = Arc::new(AtomicBool::new(false));
    lock(&shared.conns).insert(id, (registered, Arc::clone(&over)));
    let slot = Slot { shared: Arc::clone(shared), id };
    let worker = thread::Builder::new().name(format!("fid-ctrl-conn-{id}")).spawn(move || {
        let slot = slot;
        serve(stream, &slot.shared, &over);
    });
    // On spawn failure the closure (and its Slot) is dropped, which unregisters it.
    if let Ok(w) = worker {
        lock(&shared.workers).push(w);
    }
}

/// Sends `too_many_connections` and closes. Bytes the peer already sent (a `hello`, say)
/// are read and discarded first, bounded in size and time, so closing does not reset
/// the connection and destroy the reply (Windows resets on close with unread data).
fn refuse(mut stream: TcpStream) {
    discard_briefly(&mut stream);
    if let Ok(line) = Reply::error(None, WireError::TooManyConnections, "connection limit reached").encode() {
        let _ = stream.write_all(&line);
    }
    let _ = stream.shutdown(Shutdown::Write);
    discard_briefly(&mut stream);
}

/// Polls in non-blocking mode (no receive timeouts, which leave a Windows socket in an
/// undefined state), then restores blocking mode for the write.
fn discard_briefly(stream: &mut TcpStream) {
    if stream.set_nonblocking(true).is_err() {
        return;
    }
    let end = Instant::now() + REFUSE_DRAIN_TIME;
    let mut buf = [0u8; 4096];
    let mut seen = 0usize;
    while seen < REFUSE_DRAIN_BYTES && Instant::now() < end {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => seen += n,
            Err(e) if e.kind() == ErrorKind::WouldBlock || e.kind() == ErrorKind::Interrupted => {
                thread::sleep(ACCEPT_POLL)
            }
            Err(_) => break,
        }
    }
    let _ = stream.set_nonblocking(false);
}

impl wake::Waits for TcpStream {
    fn wait(&self, up_to: Duration) -> io::Result<usize> {
        self.set_read_timeout(Some(up_to))?;
        self.peek(&mut [0])
    }
}

/// A socket reader with a deadline: `idle` until the first byte of a line, then `line`,
/// never later than `cap` (the authentication deadline, while unauthenticated).
struct Deadline {
    stream: TcpStream,
    idle: Duration,
    line: Duration,
    deadline: Instant,
    in_line: bool,
    cap: Option<Instant>,
    /// The connection is over, whatever the socket says.
    over: Arc<AtomicBool>,
}

impl Deadline {
    fn arm(&mut self, in_line: bool) {
        self.in_line = in_line;
        let d = Instant::now() + if in_line { self.line } else { self.idle };
        self.deadline = match self.cap {
            Some(c) if c < d => c,
            _ => d,
        };
    }
}

impl Read for Deadline {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = wake::read(&mut self.stream, buf, Some(self.deadline), &self.over)?;
        if n > 0 && !self.in_line {
            self.arm(true);
        }
        Ok(n)
    }
}

enum Next {
    Continue,
    Close,
}

/// A connection's authentication state. The server nonce is held only until one `auth`.
enum AuthState {
    /// No `hello` yet, or the last nonce was used.
    Fresh,
    /// `hello` sent this nonce; the next `auth` consumes it.
    Challenged(Nonce),
    /// Both proofs exchanged.
    Authenticated,
}

fn serve(stream: TcpStream, shared: &Arc<Shared>, over: &Arc<AtomicBool>) {
    let Ok(read_half) = stream.try_clone() else {
        return;
    };
    let cfg = &shared.config;
    let writer = Out(Arc::new(Mutex::new(stream)));
    let mut connection: Option<Box<dyn Connection>> = None;
    let mut reader = LineReader::new(Deadline {
        stream: read_half,
        idle: cfg.first_request_timeout,
        line: cfg.line_timeout,
        deadline: Instant::now(),
        in_line: false,
        cap: Some(Instant::now() + cfg.first_request_timeout),
        over: Arc::clone(over),
    });
    let mut state = AuthState::Fresh;
    loop {
        if shared.stop.load(Ordering::SeqCst) {
            return;
        }
        let pending = reader.has_pending();
        reader.get_mut().arm(pending);
        match reader.next_line(request_limit("")) {
            Ok(Frame::Line(line)) => {
                reader.get_mut().idle = cfg.idle_timeout;
                if let Next::Close = on_line(&line, &writer, shared, over, &mut state, &mut connection) {
                    close(&mut reader, &writer, cfg.drain_timeout);
                    return;
                }
                if let AuthState::Authenticated = state {
                    reader.get_mut().cap = None;
                }
            }
            Ok(Frame::TooLarge) => {
                shared.log.log(WireError::MessageTooLarge.code(), "request line over the bound");
                let _ = send(&writer, &Reply::error(None, WireError::MessageTooLarge, "line exceeds 1 MiB"), "");
                reader.get_mut().line = cfg.drain_timeout;
                reader.get_mut().arm(true);
                let _ = reader.discard_line(DRAIN_BUDGET);
                close(&mut reader, &writer, cfg.drain_timeout);
                return;
            }
            Ok(Frame::Eof) => return,
            Ok(Frame::PartialEof) => {
                shared.log.log("ctrl_partial_frame", "peer closed mid-line");
                return;
            }
            // Not idle: the client waits for the end of what it asked for.
            Err(e)
                if e.kind() == ErrorKind::TimedOut
                    && !reader.has_pending()
                    && connection.as_ref().is_some_and(|c| c.is_busy()) => {}
            Err(e) if e.kind() == ErrorKind::TimedOut => {
                shared.log.log(WireError::ReadTimeout.code(), "line or idle deadline passed");
                let _ = send(&writer, &Reply::error(None, WireError::ReadTimeout, "read deadline passed"), "");
                close(&mut reader, &writer, cfg.drain_timeout);
                return;
            }
            Err(_) => return,
        }
    }
}

/// Half-closes, discards what the peer still sends (bounded), then drops the socket, so
/// the peer reads the last reply instead of a connection reset.
fn close(reader: &mut LineReader<Deadline>, writer: &Out, drain_timeout: Duration) {
    writer.shutdown(Shutdown::Write);
    let d = reader.get_mut();
    d.line = drain_timeout;
    d.idle = drain_timeout;
    d.arm(false);
    let _ = reader.drain(DRAIN_BUDGET);
}

fn send(writer: &Out, reply: &Reply, op: &str) -> io::Result<()> {
    let line = match reply.encode() {
        Ok(l) if l.len().saturating_sub(1) <= reply_limit(op) => l,
        Ok(_) => Reply::error(reply.id, WireError::MessageTooLarge, "reply exceeds its bound")
            .encode()
            .map_err(|e| io::Error::new(ErrorKind::InvalidData, e.code()))?,
        Err(e) => Reply::error(reply.id, e, "reply could not be encoded")
            .encode()
            .map_err(|e| io::Error::new(ErrorKind::InvalidData, e.code()))?,
    };
    let mut writer = lock(&writer.0);
    writer.write_all(&line)?;
    writer.flush()
}

fn on_line(
    line: &[u8],
    writer: &Out,
    shared: &Arc<Shared>,
    over: &Arc<AtomicBool>,
    state: &mut AuthState,
    connection: &mut Option<Box<dyn Connection>>,
) -> Next {
    let ok = |r: io::Result<()>| if r.is_ok() { Next::Continue } else { Next::Close };
    let req = match parse_request(line) {
        Ok(r) => r,
        Err(m) => {
            shared.log.log(WireError::MalformedMessage.code(), &m.reason);
            return ok(send(writer, &Reply::error(m.id, WireError::MalformedMessage, &m.reason), ""));
        }
    };
    if !PROTOCOL_VERSIONS.contains(&req.v) {
        shared.log.log(WireError::VersionUnsupported.code(), &format!("request v {}", req.v));
        let _ = send(writer, &Reply::error(Some(req.id), WireError::VersionUnsupported, "unsupported v"), "");
        return Next::Close;
    }
    if req.op.as_str() == HELLO_OP {
        let versions = match hello_versions(&req) {
            Ok(v) => v,
            Err(m) => {
                shared.log.log(WireError::MalformedMessage.code(), &m.reason);
                return ok(send(writer, &Reply::error(m.id, WireError::MalformedMessage, &m.reason), ""));
            }
        };
        let Some(v) = negotiate(&versions) else {
            shared.log.log(WireError::VersionUnsupported.code(), &format!("client versions {versions:?}"));
            let msg = "no common protocol version";
            let _ = send(writer, &Reply::error(Some(req.id), WireError::VersionUnsupported, msg), "");
            return Next::Close;
        };
        let nonce = match state {
            AuthState::Authenticated => None,
            _ => match Nonce::random() {
                Ok(n) => Some(n),
                Err(e) => return refuse_auth(writer, shared, req.id, e, "no server nonce"),
            },
        };
        let hex = nonce.map(|n| n.to_hex());
        if let Some(n) = nonce {
            *state = AuthState::Challenged(n);
        }
        let mut event = hello_event(v, &shared.instance_id, hex.as_deref());
        if let (AuthState::Authenticated, CValue::Obj(o), Some(digest)) =
            (&*state, &mut event, shared.handler.manifest_digest())
        {
            o.insert(MANIFEST_DIGEST.to_string(), CValue::Str(digest));
        }
        let reply = Reply { v, id: Some(req.id), body: ReplyBody::Event(event) };
        return ok(send(writer, &reply, HELLO_OP));
    }
    if req.op.as_str() == AUTH_OP {
        let next = authenticate(&req, writer, shared, state);
        if let AuthState::Authenticated = state {
            *connection = shared.handler.connect(over);
        }
        return next;
    }
    if !matches!(state, AuthState::Authenticated) {
        return refuse_auth(writer, shared, req.id, AuthError::AuthFailed, "not authenticated");
    }
    if let Some(connection) = connection {
        let replies = Replies { out: writer.clone(), v: req.v, id: req.id, op: req.op.as_str().to_string() };
        connection.request(req, replies);
        return Next::Continue;
    }
    let body = shared.handler.handle(&req);
    ok(send(writer, &Reply { v: req.v, id: Some(req.id), body }, req.op.as_str()))
}

/// Sends an authentication error and closes. The message is fixed text: never token bytes.
fn refuse_auth(writer: &Out, shared: &Arc<Shared>, id: u64, code: AuthError, why: &str) -> Next {
    shared.log.log(code.code(), why);
    let _ = send(writer, &Reply::auth_error(Some(id), code, why), "");
    Next::Close
}

/// One `auth` attempt: consumes the pending server nonce whatever the outcome.
fn authenticate(req: &Request, writer: &Out, shared: &Arc<Shared>, state: &mut AuthState) -> Next {
    let pending = std::mem::replace(state, AuthState::Fresh);
    let server_nonce = match pending {
        AuthState::Challenged(n) => n,
        AuthState::Fresh => return refuse_auth(writer, shared, req.id, AuthError::AuthFailed, "auth without a hello"),
        AuthState::Authenticated => {
            return refuse_auth(writer, shared, req.id, AuthError::AuthFailed, "already authenticated")
        }
    };
    let Some((client_nonce, proof)) = auth_params(req) else {
        return refuse_auth(writer, shared, req.id, AuthError::AuthFailed, "auth params must be {nonce, proof}");
    };
    let token = match shared.token.load() {
        Ok(t) => t,
        Err(AuthError::TokenPermissions) => {
            let why = "the token file was too open or not a regular file; it was replaced with a new token";
            return refuse_auth(writer, shared, req.id, AuthError::TokenPermissions, why);
        }
        Err(e) => return refuse_auth(writer, shared, req.id, e, "the token file cannot be read"),
    };
    if !auth::verify_client_proof(&token, &shared.instance_id, &server_nonce, &client_nonce, &proof) {
        return refuse_auth(writer, shared, req.id, AuthError::AuthFailed, "wrong proof");
    }
    let server = auth::server_proof(&token, &shared.instance_id, &client_nonce, &server_nonce);
    drop(token);
    let reply = Reply { v: req.v, id: Some(req.id), body: ReplyBody::Event(auth_event(&server.to_hex())) };
    if send(writer, &reply, AUTH_OP).is_err() {
        return Next::Close;
    }
    *state = AuthState::Authenticated;
    shared.log.log("ctrl_authenticated", "client proof verified");
    Next::Continue
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]
    use super::*;
    use crate::client::{self, Target};
    use crate::exec::{ExecHandler, ExecHost, ExecSession};
    use fid_surface::jobs::{
        uuid_v7, BusEvent, BusRequest, BusTransport, InstantClock, SendError, SystemKeySource, Tracker,
    };
    use fid_surface::{project, Envelope, Outcome};
    use fid_types::{CommandId, PrincipalKind};
    use std::collections::VecDeque;

    /// How long one call holds the session.
    const HELD: Duration = Duration::from_millis(500);
    const CALLS: usize = 20;

    /// A session that runs a command inside the send, and counts those it has begun.
    struct Slow(Arc<AtomicUsize>, VecDeque<BusEvent>);

    impl BusTransport for Slow {
        fn send(&mut self, r: &BusRequest) -> Result<(), SendError> {
            let job = uuid_v7(1, self.0.fetch_add(1, Ordering::SeqCst) as u128);
            thread::sleep(HELD);
            let envelope = Box::new(Envelope::bare(r.command.as_str(), Outcome::Computed));
            self.1.push_back(BusEvent::Accepted { key: r.key, job });
            self.1.push_back(BusEvent::Finished { key: r.key, job, envelope });
            Ok(())
        }

        fn recv(&mut self) -> Option<BusEvent> {
            self.1.pop_front()
        }
    }

    impl ExecSession for Slow {
        fn principal_kind(&self) -> PrincipalKind {
            PrincipalKind::Agent
        }
    }

    struct Host(Arc<AtomicUsize>);

    impl ExecHost for Host {
        fn open(&self) -> Result<Box<dyn ExecSession>, String> {
            Ok(Box::new(Slow(Arc::clone(&self.0), VecDeque::new())))
        }
    }

    /// The shutdown of a socket need not wake the read that waits in it (Windows), and a client that stays does not
    /// close its side. So the server is only told to stop here, and no socket is touched: the calls that wait must not
    /// begin, and the connection must end.
    #[test]
    fn a_stop_that_wakes_no_read_still_begins_nothing_more() {
        let root = std::env::temp_dir().join(format!("fid-ctrl-tell-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let token_path = root.join("profile").join("ctrl.token");
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/manifest/min-classes.json");
        let projection = project(&std::fs::read(manifest).unwrap()).unwrap();
        let begun = Arc::new(AtomicUsize::new(0));
        let handler = Arc::new(ExecHandler::new(Arc::new(Host(Arc::clone(&begun))), projection));
        let config = Config::new("127.0.0.1", &root.join("run"), &token_path);
        let server = Server::start(config, handler, Arc::new(MemoryLog::default())).unwrap();
        let limit = Duration::from_secs(20);
        let target = Target { runtime_dir: root.join("run"), token_path, instance_id: None, timeout: limit };
        let mut client = Tracker::new(client::connect(&target).unwrap(), InstantClock::new(), SystemKeySource::new());
        let command = CommandId::parse("align.run_bestfit@2").unwrap();
        for _ in 0..CALLS {
            client.submit(command.clone(), CValue::Obj(BTreeMap::new()), limit).unwrap();
        }
        let start = Instant::now();
        while begun.load(Ordering::SeqCst) == 0 {
            assert!(start.elapsed() < limit, "no call begins");
            thread::sleep(Duration::from_millis(1));
        }
        server.tell();
        let before = begun.load(Ordering::SeqCst);
        while server.active_connections() > 0 {
            assert!(start.elapsed() < limit, "the connection outlives the stop of its server");
            thread::sleep(Duration::from_millis(1));
        }
        // One may have passed the look at the flag just before it was set.
        let after = begun.load(Ordering::SeqCst);
        assert!(
            after <= before + 1,
            "{} of {CALLS} calls were begun after the server had been stopped",
            after - before
        );
        drop(client);
        server.stop().unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }
}
