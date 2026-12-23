//! AC-4 (`CORE.BUS.POL.EGRESS`, `D-059` §5): OS-sandboxed `net_guard_suite` harness and
//! workspace-wide static non-test `std::net`/socket-crate audit.
//!
//! Runs inside a single `#[test] fn net_guard_suite()` (zero `#[ignore]` tests; works under
//! both `cargo test` and `cargo nextest run`):
//! - **Linux:** self-re-executes under `unshare -r -n -- env FID_NET_GUARD_INNER=1 ...` with
//!   automatic fallback to `sudo -n unshare --net -- env FID_NET_GUARD_INNER=1 ...`, verifies
//!   `/proc/net/dev` RX/TX == `(0, 0)` and empty `/proc/net/{tcp,tcp6,udp,udp6}` before and
//!   after, runs a mandatory `ENETUNREACH` negative-control probe, executes all registered
//!   non-X1/I1/D1 (`network: "none"`: `R0`, `R1`, `W1`, `W2`, `W3`, `M1`, `S1`, `A0`) test
//!   commands through real `Bus::execute`, and runs the workspace-wide static socket audit.
//! - **macOS:** self-re-executes under `sandbox-exec -p '(version 1)(allow default)(deny network*)'`
//!   with a mandatory `PermissionDenied` negative-control probe.
//! - **Windows:** executes in-process alongside compile-time `&NetPermit` enforcement and the
//!   workspace-wide static `std::net`/socket-crate audit (`D-059` §5.3).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_bus::error::BusError;
use fid_bus::handler::{Event, EventType, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams};
use fid_bus::pipeline::{Bus, BusEnv, BusParts, Call, CommandResult, Invocation, RecordJournal};
use fid_bus::policy::egress::permits_network;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use fid_bus::policy::egress::{issue_permit_for_tests, PermitScope};
use fid_bus::policy::projection::{
    command_defs as projection_defs, list_requests, RequestBook, RequestId, LIST_REQUESTS,
};
use fid_bus::principal::{Channel, ChannelKind, Identity, OsUser, PrincipalId, SessionId, SessionKey, SessionTable};
use fid_bus::route::SessionRouter;
use fid_bus::validate::{CommandTable, NoRoots};
use fid_canon::{parse, CValue, Digest};
use fid_journal::branch::BranchName;
use fid_journal::stream::{ActivityLog, ActivityLogConfig, Streams};
use fid_journal::{EntryTime, Journal, Manifests, GENESIS_PREV};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use fid_net::connect_tcp;
use fid_registry::{Catalogue, CommandDef, ContextTypes, Network};
use fid_store::{OpenMode, ProjectLocation};
use fid_types::{CommandId, SideEffect};
use fid_uuid::Uuid;
use std::collections::BTreeMap;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::time::Duration;

const INNER_ENV: &str = "FID_NET_GUARD_INNER";
#[cfg(any(target_os = "linux", target_os = "macos"))]
const SANDBOX_ENV: &str = "FID_NET_GUARD_SANDBOX";

#[test]
fn net_guard_suite() {
    if std::env::var_os(INNER_ENV).is_some() {
        run_inner();
        return;
    }

    #[cfg(target_os = "linux")]
    {
        reexec_linux();
    }

    #[cfg(target_os = "macos")]
    {
        reexec_macos();
    }

    #[cfg(target_os = "windows")]
    {
        run_inner();
    }
}

#[cfg(target_os = "linux")]
fn reexec_linux() {
    let exe = std::env::current_exe().expect("current test executable");

    // 1. Prefer rootless user+network namespace (`unshare -r -n`).
    let rootless = Command::new("unshare")
        .args(["-r", "-n", "--", "env"])
        .arg(format!("{INNER_ENV}=1"))
        .arg(format!("{SANDBOX_ENV}=unshare-rn"))
        .arg(&exe)
        .args(["--exact", "net_guard_suite", "--nocapture"])
        .output();

    if let Ok(out) = rootless {
        if out.status.success() {
            return;
        }
        // Only fall back to `sudo -n unshare --net` when unprivileged userns is restricted.
        let stderr = String::from_utf8_lossy(&out.stderr);
        let fallback = Command::new("sudo")
            .args(["-n", "unshare", "--net", "--", "env"])
            .arg(format!("{INNER_ENV}=1"))
            .arg(format!("{SANDBOX_ENV}=sudo-unshare"))
            .arg(&exe)
            .args(["--exact", "net_guard_suite", "--nocapture"])
            .output();
        match fallback {
            Ok(fb) if fb.status.success() => return,
            Ok(fb) => panic!(
                "AC-4 net_guard_suite failed under both `unshare -r -n` and `sudo -n unshare --net`:\n\
                 --- unshare -r -n (code {:?}) ---\nstdout:\n{}\nstderr:\n{}\n\
                 --- sudo -n unshare --net (code {:?}) ---\nstdout:\n{}\nstderr:\n{}",
                out.status.code(),
                String::from_utf8_lossy(&out.stdout),
                stderr,
                fb.status.code(),
                String::from_utf8_lossy(&fb.stdout),
                String::from_utf8_lossy(&fb.stderr),
            ),
            Err(e) => panic!(
                "AC-4 net_guard_suite failed under `unshare -r -n` (code {:?}, stderr: {stderr}) \
                 and `sudo` fallback could not be spawned: {e}",
                out.status.code()
            ),
        }
    }

    let fb = Command::new("sudo")
        .args(["-n", "unshare", "--net", "--", "env"])
        .arg(format!("{INNER_ENV}=1"))
        .arg(format!("{SANDBOX_ENV}=sudo-unshare"))
        .arg(&exe)
        .args(["--exact", "net_guard_suite", "--nocapture"])
        .output()
        .expect("neither `unshare -r -n` nor `sudo -n unshare --net` could be executed");
    assert!(
        fb.status.success(),
        "AC-4 net_guard_suite failed under `sudo -n unshare --net` (code {:?}):\nstdout:\n{}\nstderr:\n{}",
        fb.status.code(),
        String::from_utf8_lossy(&fb.stdout),
        String::from_utf8_lossy(&fb.stderr),
    );
}

#[cfg(target_os = "macos")]
fn reexec_macos() {
    let exe = std::env::current_exe().expect("current test executable");
    let out = Command::new("sandbox-exec")
        .args(["-p", "(version 1)(allow default)(deny network*)", "env"])
        .arg(format!("{INNER_ENV}=1"))
        .arg(format!("{SANDBOX_ENV}=macos-seatbelt"))
        .arg(&exe)
        .args(["--exact", "net_guard_suite", "--nocapture"])
        .output()
        .expect("failed to execute macOS sandbox-exec");
    assert!(
        out.status.success(),
        "AC-4 net_guard_suite failed under macOS sandbox-exec (code {:?}):\nstdout:\n{}\nstderr:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
}

fn run_inner() {
    #[cfg(target_os = "linux")]
    {
        assert_linux_proc_net_clean("before");
        assert_linux_negative_control();
    }

    #[cfg(target_os = "macos")]
    {
        assert_macos_negative_control();
    }

    run_non_network_bus_commands();

    #[cfg(target_os = "linux")]
    {
        assert_linux_proc_net_clean("after");
    }

    audit_workspace_socket_usage();
}

// ------------------------------------------------------------------ Linux / macOS kernel sandbox probes

#[cfg(target_os = "linux")]
fn assert_linux_proc_net_clean(phase: &str) {
    let dev = std::fs::read_to_string("/proc/net/dev").expect("read /proc/net/dev");
    let mut rx_total: u64 = 0;
    let mut tx_total: u64 = 0;
    for line in dev.lines().skip(2) {
        let Some((_, rest)) = line.split_once(':') else { continue };
        let cols: Vec<&str> = rest.split_whitespace().collect();
        if cols.len() >= 9 {
            rx_total += cols[0].parse::<u64>().unwrap_or(0);
            tx_total += cols[8].parse::<u64>().unwrap_or(0);
        }
    }
    assert_eq!(
        (rx_total, tx_total),
        (0, 0),
        "Linux netns /proc/net/dev counters must be (0, 0) ({phase}), got ({rx_total}, {tx_total})"
    );

    for table in ["/proc/net/tcp", "/proc/net/tcp6", "/proc/net/udp", "/proc/net/udp6"] {
        if let Ok(text) = std::fs::read_to_string(table) {
            let active = text.lines().skip(1).filter(|l| !l.trim().is_empty()).count();
            assert_eq!(active, 0, "{table} must have 0 active sockets ({phase}), found:\n{text}");
        }
    }
}

#[cfg(target_os = "linux")]
fn assert_linux_negative_control() {
    // Raw socket connects to both loopback and documentation public IP MUST fail with ENETUNREACH (101),
    // never ConnectionRefused (proving we are inside an isolated empty network namespace).
    const ENETUNREACH: i32 = 101;
    for addr in [
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 1),
        SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)), 443),
    ] {
        let err = TcpStream::connect_timeout(&addr, Duration::from_millis(200))
            .expect_err("raw socket must be denied in empty Linux netns");
        assert_eq!(
            err.raw_os_error(),
            Some(ENETUNREACH),
            "expected ENETUNREACH (101) for {addr}, got {err:?} (kind={:?})",
            err.kind()
        );
    }

    // Even with a valid X1 permit, fid_net::connect_tcp is blocked by the kernel netns.
    let x1_def = synthetic_def("test.net_probe_x1", "X1", "egress");
    let mut scope = PermitScope::new();
    let permit = issue_permit_for_tests(&x1_def, &mut scope).unwrap();
    let err = connect_tcp(&permit, &SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 1), Duration::from_millis(200))
        .expect_err("connect_tcp must be denied in empty Linux netns");
    assert_eq!(err.raw_os_error(), Some(ENETUNREACH));
}

#[cfg(target_os = "macos")]
fn assert_macos_negative_control() {
    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 1);
    let err = TcpStream::connect_timeout(&addr, Duration::from_millis(200))
        .expect_err("socket must be denied under macOS Seatbelt (deny network*)");
    assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied, "expected PermissionDenied (EPERM), got {err:?}");

    // Even with a valid X1 permit, fid_net::connect_tcp is blocked by macOS Seatbelt.
    let x1_def = synthetic_def("test.net_probe_x1", "X1", "egress");
    let mut scope = PermitScope::new();
    let permit = issue_permit_for_tests(&x1_def, &mut scope).unwrap();
    let err = connect_tcp(&permit, &addr, Duration::from_millis(200))
        .expect_err("connect_tcp must be denied under macOS Seatbelt (deny network*)");
    assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied, "expected PermissionDenied (EPERM), got {err:?}");
}

// ------------------------------------------------------------------ real Bus::execute sweep of all non-X1/I1/D1 classes

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let p = std::env::temp_dir().join(format!(
            "fid-net-guard-{tag}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        TempDir(p)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct TestChannel {
    identity: Identity,
    session: SessionKey,
}

impl Channel for TestChannel {
    fn kind(&self) -> ChannelKind {
        ChannelKind::Gui
    }
    fn authenticated_identity(&self) -> Option<Identity> {
        Some(self.identity.clone())
    }
    fn session(&self) -> &SessionKey {
        &self.session
    }
}

struct TestEnv(AtomicU64);

impl BusEnv for TestEnv {
    fn now(&self) -> EntryTime {
        let n = self.0.fetch_add(1, Ordering::SeqCst);
        EntryTime {
            utc: format!("2026-12-02T12:00:{:02}Z", (n % 59) + 1),
            mono_ns: 1_000_000 + n * 1_000_000,
            sync: "ntp".into(),
        }
    }
    fn seed(&self) -> u64 {
        42
    }
    fn request_id(&self) -> Result<RequestId, BusError> {
        let n = self.0.fetch_add(1, Ordering::SeqCst);
        let uuid = Uuid::parse(&format!("0193a5b0-1c2d-7e3f-8a4b-{n:012x}")).unwrap();
        RequestId::from_uuid(uuid)
    }
}

struct NoOpHandler {
    event: Option<&'static str>,
}

impl Handler for NoOpHandler {
    fn run(&self, _view: &dyn StateView, _params: &ValidParams, _ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        match self.event {
            None => Ok(Vec::new()),
            Some(ev) => Ok(vec![Event::new(EventType::new(ev).unwrap(), CValue::Obj(BTreeMap::new()))]),
        }
    }
}

struct ListRequestsHandler {
    book: Arc<RequestBook>,
}

impl Handler for ListRequestsHandler {
    fn run(&self, view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(view, params, ctx).map(|(e, _)| e)
    }

    fn run_with_result(
        &self,
        _view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        let out = list_requests(&self.book, ctx.principal(), params.value()).map_err(HandlerError::Refused)?;
        Ok((Vec::new(), Some(out)))
    }
}

fn synthetic_def(id: &str, class: &str, network: &str) -> CommandDef {
    let (projection, effects, undo) = match class {
        "R0" | "R1" => ("exposed", "[]", "not_undoable"),
        "W1" => ("exposed", "[\"GuardW1\"]", "not_undoable"),
        "W2" => ("exposed", "[\"GuardW2\"]", "head_move"),
        "W3" => ("request_only", "[\"GuardW3\"]", "not_undoable"),
        "X1" => ("request_only", "[\"GuardX1\"]", "not_undoable"),
        "M1" => ("never", "[\"GuardM1\"]", "not_undoable"),
        "S1" => ("never", "[\"GuardS1\"]", "not_undoable"),
        "A0" => ("never", "[\"GuardA0\"]", "not_undoable"),
        other => panic!("unexpected class {other}"),
    };
    let text = format!(
        r#"{{"id":"{id}","major":1,"title":"Guard {class}","description":"AC-4 net_guard_suite command.",
        "params_schema":{{"type":"object","additionalProperties":false,"properties":{{}}}},
        "result_schema":{{"type":"object"}},
        "side_effect":"{class}","mcp_projection":"{projection}","determinism":"D0","idempotency":"none",
        "fs_effect":"none","undo":"{undo}","preconditions":[],"effects":{effects},"algorithms":[],
        "exposure":["cli","gui"],"lifecycle":{{"state":"active","since":"2026-11-20"}},"human_only":false,
        "network":"{network}","web":"available","cli_bare":false}}"#
    );
    CommandDef::from_value(parse(text.as_bytes()).unwrap()).unwrap()
}

fn run_non_network_bus_commands() {
    let non_net_classes: [(&str, SideEffect, Option<&'static str>); 8] = [
        ("R0", SideEffect::R0, None),
        ("R1", SideEffect::R1, None),
        ("W1", SideEffect::W1, Some("GuardW1")),
        ("W2", SideEffect::W2, Some("GuardW2")),
        ("W3", SideEffect::W3, Some("GuardW3")),
        ("M1", SideEffect::M1, Some("GuardM1")),
        ("S1", SideEffect::S1, Some("GuardS1")),
        ("A0", SideEffect::A0, Some("GuardA0")),
    ];

    let mut defs = projection_defs().unwrap();
    for (wire, se, _) in non_net_classes {
        assert!(!permits_network(se), "{wire} must never permit network");
        defs.push(synthetic_def(&format!("guard.run_{}", wire.to_ascii_lowercase()), wire, "none"));
    }

    let manifest = Digest([0x33; 32]);
    let manifests = Manifests { registry: manifest, kernel: Digest([0x44; 32]), kernel_state: None };
    let catalogue = Catalogue::geo_frame().unwrap();
    let table = Arc::new(CommandTable::build(manifest, defs.clone(), catalogue, &ContextTypes::new()).unwrap());
    let book = Arc::new(RequestBook::new());

    let mut handlers = HandlerSet::new();
    for def in &defs {
        if def.id == LIST_REQUESTS {
            handlers.register(def.clone(), Box::new(ListRequestsHandler { book: Arc::clone(&book) })).unwrap();
        } else if def.id.starts_with("guard.run_") {
            let ev = non_net_classes.iter().find(|(_, se, _)| *se == def.side_effect).map(|(_, _, e)| *e).unwrap();
            handlers.register(def.clone(), Box::new(NoOpHandler { event: ev })).unwrap();
        }
    }

    let dir = TempDir::new("proj");
    let proj = dir.0.join("p");
    drop(fid_store::Store::create(&proj).unwrap());
    let (loc, lock) = ProjectLocation::open(&proj, OpenMode::Write).unwrap();
    let journal = Arc::new(Journal::open(loc, lock.unwrap(), "record").unwrap());
    let activity = Arc::new(ActivityLog::new(dir.0.join("activity"), ActivityLogConfig::default(), manifests));
    let bus = Bus::new(BusParts {
        table,
        handlers,
        router: Arc::new(SessionRouter::new(BranchName::parse("main").unwrap())),
        journal: journal.clone(),
        streams: Streams::new(activity),
        env: Arc::new(TestEnv(AtomicU64::new(1))),
        stream: "record".into(),
        manifests,
    });

    let mut sessions = SessionTable::new();
    let mut identity = Identity::new(PrincipalId::new("alice").unwrap());
    identity.os_user = Some(OsUser::new("alice").unwrap());
    let session = sessions.open_session(SessionId::new("gui-alice").unwrap()).unwrap();
    let ch = TestChannel { identity, session };

    // Execute every registered non-X1/I1/D1 (network: "none") command through Bus::execute!
    let mut executed = 0usize;
    for def in &defs {
        if def.network != Network::None || permits_network(def.side_effect) {
            continue;
        }
        if def.id != LIST_REQUESTS && !def.id.starts_with("guard.run_") {
            continue;
        }
        let head = journal.branch_head("main").unwrap().unwrap_or(GENESIS_PREV);
        let view = book.view(head);
        let call = Call { sessions: &sessions, channel: &ch, view: &view, roots: &NoRoots };
        let cid = CommandId::parse(&format!("{}@{}", def.id, def.major)).unwrap();
        let inv = Invocation::new(cid, CValue::Obj(BTreeMap::new()));
        let res = bus.execute(&call, &inv).unwrap_or_else(|e| panic!("command {} failed: {e}", def.id));
        assert!(matches!(res, CommandResult::Done { .. }), "command {} returned {res:?}", def.id);
        executed += 1;
    }
    assert_eq!(executed, 9, "must execute request.list_requests@1 + all 8 non-network classes (R0..A0)");
}

// ------------------------------------------------------------------ Workspace-wide static non-test std::net audit

const ALL_SOCKET_TOKENS: [&str; 5] = ["std::net", "TcpListener", "TcpStream", "UdpSocket", "ToSocketAddrs"];
const SOCKET_ENDPOINT_TOKENS: [&str; 4] = ["TcpListener", "TcpStream", "UdpSocket", "ToSocketAddrs"];

fn is_ident_continue(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Attempts to match a Rust char or byte literal starting at `quote_idx` (pointing at `'`).
/// Returns the byte offset immediately past the closing `'`, or `None` for lifetimes (`'a`,
/// `'static`, `'_`, `'label:`).
fn match_char_or_byte_literal_end(src: &str, quote_idx: usize) -> Option<usize> {
    let b = src.as_bytes();
    if quote_idx >= b.len() || b[quote_idx] != b'\'' {
        return None;
    }
    let next = quote_idx + 1;
    if next >= b.len() {
        return None;
    }
    if b[next] == b'\\' {
        // Escaped char/byte literal (`'\''`, `'\"'`, `'\\'`, `'\x22'`, `'\u{22}'`, etc.).
        // Rust lifetimes can never start with `\`.
        let mut j = next + 1;
        if j >= b.len() {
            return None;
        }
        let esc_len = src[j..].chars().next().map_or(1, char::len_utf8);
        j += esc_len;
        while j < b.len() {
            if b[j] == b'\'' {
                return Some(j + 1);
            }
            if b[j] == b'\n' || b[j] == b'\r' {
                return None;
            }
            let clen = src[j..].chars().next().map_or(1, char::len_utf8);
            j += clen;
        }
        return None;
    }
    if b[next] == b'\'' || b[next] == b'\n' || b[next] == b'\r' {
        return None;
    }
    let ch = src[next..].chars().next()?;
    let after_ch = next + ch.len_utf8();
    if after_ch < b.len() && b[after_ch] == b'\'' {
        Some(after_ch + 1)
    } else {
        None
    }
}

/// Strips Rust `//` line comments, nested `/* */` block comments, raw/normal/byte/C string
/// literals, and char/byte literals (without confusing Rust lifetimes) so lint rule names
/// and quote literals do not cause false positives or blind spots.
fn strip_comments_and_strings(src: &str) -> String {
    let b = src.as_bytes();
    let mut out = String::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        // Line comment
        if i + 1 < b.len() && b[i] == b'/' && b[i + 1] == b'/' {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            out.push('\n');
            continue;
        }
        // Block comment (nested)
        if i + 1 < b.len() && b[i] == b'/' && b[i + 1] == b'*' {
            let mut depth = 1usize;
            i += 2;
            while i + 1 < b.len() && depth > 0 {
                if b[i] == b'/' && b[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else if b[i] == b'*' && b[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            if depth > 0 {
                i = b.len();
            }
            out.push(' ');
            continue;
        }
        let at_token_start = i == 0 || !is_ident_continue(b[i - 1]);
        // Raw string literal: r"...", r#"..."#, br#"..."#, cr#"..."#
        if at_token_start && (b[i] == b'r' || ((b[i] == b'b' || b[i] == b'c') && i + 1 < b.len() && b[i + 1] == b'r')) {
            let start_r = if b[i] == b'r' { i } else { i + 1 };
            let mut j = start_r + 1;
            let mut hashes = 0usize;
            while j < b.len() && b[j] == b'#' {
                hashes += 1;
                j += 1;
            }
            if j < b.len() && b[j] == b'"' {
                j += 1;
                while j < b.len() {
                    if b[j] == b'"' {
                        let mut k = j + 1;
                        let mut matched = 0usize;
                        while matched < hashes && k < b.len() && b[k] == b'#' {
                            matched += 1;
                            k += 1;
                        }
                        if matched == hashes {
                            j = k;
                            break;
                        }
                    }
                    j += 1;
                }
                i = j;
                out.push(' ');
                continue;
            }
        }
        // Byte literal: b'...'
        if at_token_start && b[i] == b'b' && i + 1 < b.len() && b[i + 1] == b'\'' {
            if let Some(end) = match_char_or_byte_literal_end(src, i + 1) {
                i = end;
                out.push(' ');
                continue;
            }
        }
        // Char literal: '...' (distinguished from lifetimes like 'a, 'static, '_)
        if b[i] == b'\'' {
            if let Some(end) = match_char_or_byte_literal_end(src, i) {
                i = end;
                out.push(' ');
                continue;
            }
        }
        // Byte/C string literal: b"...", c"..."
        let quote_pos = if b[i] == b'"' {
            Some(i)
        } else if at_token_start && (b[i] == b'b' || b[i] == b'c') && i + 1 < b.len() && b[i + 1] == b'"' {
            Some(i + 1)
        } else {
            None
        };
        if let Some(q) = quote_pos {
            i = q + 1;
            while i < b.len() {
                if b[i] == b'\\' {
                    if i + 1 < b.len() {
                        let esc_len = src[i + 1..].chars().next().map_or(1, char::len_utf8);
                        i += 1 + esc_len;
                    } else {
                        i = b.len();
                    }
                    continue;
                }
                if b[i] == b'"' {
                    i += 1;
                    break;
                }
                i += 1;
            }
            out.push(' ');
            continue;
        }
        let ch = src[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn tokenize_spans(code: &str) -> Vec<(usize, usize)> {
    let bytes = code.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i].is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if is_ident_continue(bytes[i]) {
            let start = i;
            while i < bytes.len() && is_ident_continue(bytes[i]) {
                i += 1;
            }
            spans.push((start, i));
            continue;
        }
        let ch_len = code[i..].chars().next().map_or(1, char::len_utf8);
        spans.push((i, i + ch_len));
        i += ch_len;
    }
    spans
}

fn close_of(code: &str, tokens: &[(usize, usize)], open: usize) -> usize {
    let opener = &code[tokens[open].0..tokens[open].1];
    let closer = match opener {
        "(" => ")",
        "[" => "]",
        _ => "}",
    };
    let mut depth = 0usize;
    let mut i = open;
    while i < tokens.len() {
        let t = &code[tokens[i].0..tokens[i].1];
        if t == opener {
            depth += 1;
        } else if t == closer {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return i + 1;
            }
        }
        i += 1;
    }
    tokens.len()
}

fn cfg_test_at(code: &str, tokens: &[(usize, usize)], i: usize) -> bool {
    let want = ["#", "[", "cfg", "(", "test", ")", "]"];
    want.iter().enumerate().all(|(k, w)| tokens.get(i + k).is_some_and(|&(s, e)| &code[s..e] == *w))
}

fn item_end(code: &str, tokens: &[(usize, usize)], mut i: usize) -> usize {
    while i < tokens.len()
        && &code[tokens[i].0..tokens[i].1] == "#"
        && tokens.get(i + 1).is_some_and(|&(s, e)| &code[s..e] == "[")
    {
        i = close_of(code, tokens, i + 1);
    }
    while i < tokens.len() {
        let t = &code[tokens[i].0..tokens[i].1];
        if t == ";" {
            return i + 1;
        }
        if t == "{" {
            return close_of(code, tokens, i);
        }
        if t == "(" || t == "[" {
            i = close_of(code, tokens, i);
            continue;
        }
        i += 1;
    }
    tokens.len()
}

/// Removes only actual `#[cfg(test)]`-attributed items (each balanced `{ ... }` block or
/// `;`-terminated statement) from already comment/string-stripped Rust code, preserving all
/// surrounding production items.
fn strip_cfg_test_items(code: &str) -> String {
    let tokens = tokenize_spans(code);
    let mut out = String::with_capacity(code.len());
    let mut cursor = 0usize;
    let mut i = 0usize;
    while i < tokens.len() {
        if cfg_test_at(code, &tokens, i) {
            let skip_start = tokens[i].0;
            out.push_str(&code[cursor..skip_start]);
            out.push(' ');
            let next_i = item_end(code, &tokens, i + 7);
            cursor = if next_i > i { tokens[next_i - 1].1 } else { code.len() };
            i = next_i;
        } else {
            i += 1;
        }
    }
    out.push_str(&code[cursor..]);
    out
}

fn audit_source_for_sockets(rel: &str, raw: &str) -> Vec<String> {
    let mut violations = Vec::new();
    let stripped = strip_comments_and_strings(raw);

    // Hard invariant: crates/fid-bus/src/ has ZERO std::net imports/types anywhere (even under #[cfg(test)]).
    if rel.starts_with("crates/fid-bus/src/") {
        for tok in ALL_SOCKET_TOKENS {
            if stripped.contains(tok) {
                violations.push(format!("{rel}: forbidden socket token {tok} inside fid-bus"));
            }
        }
        return violations;
    }

    // Strip comments/strings FIRST, then remove only actual #[cfg(test)] items so doc-comments
    // mentioning #[cfg(test)] (e.g. fid-compose/src/presence.rs:6) or mid-file test helpers
    // never truncate auditing of subsequent production code.
    let code = strip_cfg_test_items(&stripped);

    if rel.starts_with("crates/fid-net/src/")
        || rel == "crates/fid-ctrl/src/server.rs"
        || rel == "crates/fid-ctrl/src/client.rs"
    {
        return violations;
    }

    // D-059 §4: crates/fid-ctrl/src/discovery.rs may import non-socket std::net types (IpAddr),
    // but MUST NEVER reference socket types or resolvers.
    if rel == "crates/fid-ctrl/src/discovery.rs" {
        for tok in SOCKET_ENDPOINT_TOKENS {
            if code.contains(tok) {
                violations.push(format!("{rel}: forbidden socket token `{tok}` inside fid-ctrl/src/discovery.rs"));
            }
        }
        return violations;
    }

    for tok in ALL_SOCKET_TOKENS {
        if code.contains(tok) {
            violations.push(format!("{rel}: unreviewed socket token `{tok}` outside fid-net / fid-ctrl (D-059 §4)"));
        }
    }
    violations
}

fn verify_socket_audit_scanner() {
    // 1. Comment containing `#[cfg(test)]` must NOT hide subsequent production socket usage.
    let v = audit_source_for_sockets("crates/fid-demo/src/lib.rs", "// #[cfg(test)]\nuse std::net::TcpStream;\n");
    assert!(!v.is_empty(), "scanner must catch socket usage after `// #[cfg(test)]` comment");

    // 2. Mid-file `#[cfg(test)]` item must NOT hide subsequent production items.
    let v = audit_source_for_sockets(
        "crates/fid-demo/src/lib.rs",
        "#[cfg(test)] mod t { use std::net::TcpStream; }\nfn prod() { let _ = std::net::TcpStream::connect; }\n",
    );
    assert!(!v.is_empty(), "scanner must catch production code after a mid-file #[cfg(test)] module");

    // 3. Double-quote char and byte literals (`'"'`, `b'"'`, escapes) must NOT invert string mode.
    for sample in [
        r#"fn f() { let q = '"'; let _ = std::net::TcpStream::connect; }"#,
        r#"fn f() { let b = b'"'; let _ = std::net::TcpStream::connect; }"#,
        r#"fn f() { let a = '\''; let b = '\x22'; let c = '\u{22}'; let d = 'a'; let _ = std::net::TcpStream::connect; }"#,
    ] {
        let v = audit_source_for_sockets("crates/fid-demo/src/lib.rs", sample);
        assert!(!v.is_empty(), "scanner must catch socket usage after char/byte literal: {sample}");
    }

    // 4. Rust lifetimes (`'a`, `'static`, `'_`) must NOT be confused with char literals.
    for sample in [
        "fn f<'a>(x: &'a str) { let _ = std::net::TcpStream::connect; }",
        "fn g(x: &'static str, _: &'_ str) { let _ = std::net::TcpStream::connect; }",
    ] {
        let v = audit_source_for_sockets("crates/fid-demo/src/lib.rs", sample);
        assert!(!v.is_empty(), "scanner must catch socket usage after Rust lifetime: {sample}");
    }

    // 5. Clean `#[cfg(test)]` module must be ignored (including extra outer attributes & `[u8; N]` types).
    for clean in [
        "#[cfg(test)] mod tests { use std::net::TcpStream; }",
        "#[cfg(test)] #[allow(dead_code)] mod tests { fn h(_: [u8; 4]) { let _ = std::net::TcpStream::connect; } }",
    ] {
        let v = audit_source_for_sockets("crates/fid-demo/src/lib.rs", clean);
        assert!(v.is_empty(), "scanner must ignore clean #[cfg(test)] item: {clean}; got {v:?}");
    }

    // 6. `crates/fid-ctrl/src/discovery.rs` allows `std::net::IpAddr` only, forbidding socket types.
    assert!(audit_source_for_sockets("crates/fid-ctrl/src/discovery.rs", "use std::net::IpAddr;\n").is_empty());
    for bad in [
        "use std::net::TcpStream;",
        "use std::net::TcpListener;",
        "use std::net::UdpSocket;",
        "use std::net::ToSocketAddrs;",
    ] {
        let v = audit_source_for_sockets("crates/fid-ctrl/src/discovery.rs", bad);
        assert!(!v.is_empty(), "discovery.rs must reject `{bad}`");
    }

    // 7. `crates/fid-bus/src/` rejects `std::net` even inside `#[cfg(test)]`.
    assert!(!audit_source_for_sockets("crates/fid-bus/src/example.rs", "#[cfg(test)] mod t { use std::net::IpAddr; }")
        .is_empty());
}

#[test]
fn socket_audit_scanner_self_tests() {
    verify_socket_audit_scanner();
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            collect_rs_files(&p, out);
        } else if p.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(p);
        }
    }
}

fn audit_workspace_socket_usage() {
    verify_socket_audit_scanner();

    let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let crates_dir = workspace_root.join("crates");
    let mut files = Vec::new();
    for entry in std::fs::read_dir(&crates_dir).expect("read crates/") {
        let p = entry.unwrap().path();
        if p.is_dir() {
            let src = p.join("src");
            if src.is_dir() {
                collect_rs_files(&src, &mut files);
            }
        }
    }
    assert!(files.len() > 50, "expected workspace crates/*/src/*.rs files, found {}", files.len());

    let mut violations = Vec::new();
    for file in &files {
        let rel = file.strip_prefix(&workspace_root).unwrap().to_string_lossy().replace('\\', "/");
        let raw = std::fs::read_to_string(file).unwrap();
        violations.extend(audit_source_for_sockets(&rel, &raw));
    }

    assert!(
        violations.is_empty(),
        "Workspace non-test socket audit failed (D-059 §4 / REQ-004 / REQ-011):\n{}",
        violations.join("\n")
    );

    // Verify D-059 §4 loopback-only guards remain intact in fid-ctrl.
    let ctrl_server = std::fs::read_to_string(workspace_root.join("crates/fid-ctrl/src/server.rs")).unwrap();
    assert!(ctrl_server.contains("loopback_address") && ctrl_server.contains("is_loopback"));
    let ctrl_client = std::fs::read_to_string(workspace_root.join("crates/fid-ctrl/src/client.rs")).unwrap();
    assert!(ctrl_client.contains("is_allowed_address") && ctrl_client.contains("peer_addr"));
}
