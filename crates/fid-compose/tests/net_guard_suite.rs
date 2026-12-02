//! AC-4 (`CORE.BUS.POL.EGRESS`, `D-059` §5): Workspace-wide OS-sandboxed `net_guard_suite`
//! executing every wired non-X1/I1/D1 (`network: "none"`) command in `Composition::workspace()`
//! through the real `Bus::execute` pipeline inside a socket-denying kernel sandbox.
//!
//! - **Linux:** `unshare -r -n -- env FID_COMPOSE_NET_GUARD_INNER=1 ...` with automatic
//!   fallback to `sudo -n unshare --net -- env FID_COMPOSE_NET_GUARD_INNER=1 ...`, mandatory
//!   `ENETUNREACH` negative-control probe, `/proc/net/dev == (0, 0)`, and empty
//!   `/proc/net/{tcp,tcp6,udp,udp6}` before and after executing all wired commands.
//! - **macOS:** `sandbox-exec -p '(version 1)(allow default)(deny network*)'` with mandatory
//!   `PermissionDenied` negative-control probe.
//! - **Windows:** executes in-process (complementing compile-time `&NetPermit` and the static
//!   workspace socket audit in `fid-net`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_bus::policy::egress::permits_network;
use fid_bus::port::SessionHost;
use fid_bus::principal::SessionId;
use fid_bus_api::{ApiReply, BusCall, BusPort, PortKind};
use fid_canon::CValue;
use fid_compose::{process_os_user, Composition, OpenedProject, SystemUpgradeClock};
use fid_registry::Network;
use fid_store::{OpenMode, Store};
use fid_types::CommandId;
use std::collections::{BTreeMap, BTreeSet};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::time::Duration;

const INNER_ENV: &str = "FID_COMPOSE_NET_GUARD_INNER";
#[cfg(any(target_os = "linux", target_os = "macos"))]
const SANDBOX_ENV: &str = "FID_COMPOSE_NET_GUARD_SANDBOX";

fn temp_dir(name: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let raw = std::env::temp_dir().join(format!(
        "fid-compose-{name}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&raw);
    std::fs::create_dir_all(&raw).unwrap();
    let p = std::fs::canonicalize(&raw).unwrap();
    #[cfg(windows)]
    let p = PathBuf::from(p.to_string_lossy().trim_start_matches(r"\\?\"));
    p
}

fn new_project(base: &Path) -> PathBuf {
    let dir = base.join("p");
    drop(Store::create(&dir).unwrap());
    dir
}

fn plain_host() -> Arc<SessionHost> {
    let user = process_os_user().unwrap();
    Arc::new(SessionHost::new(user, None, Box::new(SystemUpgradeClock)).unwrap())
}

fn obj(pairs: &[(&str, CValue)]) -> CValue {
    CValue::Obj(pairs.iter().map(|(k, v)| ((*k).to_string(), v.clone())).collect())
}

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
                "fid-compose AC-4 net_guard_suite failed under both `unshare -r -n` and `sudo -n unshare --net`:\n\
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
                "fid-compose AC-4 net_guard_suite failed under `unshare -r -n` (code {:?}, stderr: {stderr}) \
                 and `sudo` fallback failed to spawn: {e}",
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
        "fid-compose AC-4 net_guard_suite failed under `sudo -n unshare --net` (code {:?}):\nstdout:\n{}\nstderr:\n{}",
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
        "fid-compose AC-4 net_guard_suite failed under macOS sandbox-exec (code {:?}):\nstdout:\n{}\nstderr:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
}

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
    assert_eq!((rx_total, tx_total), (0, 0), "/proc/net/dev must be (0, 0) ({phase})");

    for table in ["/proc/net/tcp", "/proc/net/tcp6", "/proc/net/udp", "/proc/net/udp6"] {
        if let Ok(text) = std::fs::read_to_string(table) {
            let active = text.lines().skip(1).filter(|l| !l.trim().is_empty()).count();
            assert_eq!(active, 0, "{table} must be empty ({phase})");
        }
    }
}

#[cfg(target_os = "linux")]
fn assert_linux_negative_control() {
    const ENETUNREACH: i32 = 101;
    let err =
        TcpStream::connect_timeout(&SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 1), Duration::from_millis(200))
            .expect_err("raw socket must fail in empty Linux netns");
    assert_eq!(err.raw_os_error(), Some(ENETUNREACH), "expected ENETUNREACH (101), got {err:?}");
}

#[cfg(target_os = "macos")]
fn assert_macos_negative_control() {
    let err =
        TcpStream::connect_timeout(&SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 1), Duration::from_millis(200))
            .expect_err("raw socket must fail under macOS Seatbelt");
    assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied, "expected PermissionDenied, got {err:?}");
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

    let comp = Composition::workspace().unwrap();
    let wired = comp.wired().unwrap();
    let non_net_wired: BTreeSet<String> = wired
        .into_iter()
        .filter(|id| {
            let d = comp.def(id).unwrap();
            d.network == Network::None && !permits_network(d.side_effect)
        })
        .collect();
    assert!(
        non_net_wired.len() >= 6,
        "expected at least 6 wired non-network workspace commands, found {}",
        non_net_wired.len()
    );

    let base = temp_dir("net-guard");
    let proj_dir = new_project(&base);
    let opened = OpenedProject::open(&proj_dir, OpenMode::Write).unwrap();
    let (bus, guard) = comp.compose_project(opened).unwrap().into_parts();
    let host = plain_host();
    let mut port = host.open(PortKind::Cli, SessionId::new("net-guard/cli").unwrap(), Arc::clone(&bus)).unwrap();

    // Execute every known wired hierarchy & query command with valid parameters through Bus::execute.
    let part_id = "0193a5b0-1c2d-7e3f-8a4b-000000000001";
    let rev_id = "0193a5b0-1c2d-7e3f-8a4b-000000000002";
    let plan_id = "0193a5b0-1c2d-7e3f-8a4b-000000000003";
    let run_id = "0193a5b0-1c2d-7e3f-8a4b-000000000004";

    let scripted: [(&str, CValue, bool); 6] = [
        (
            "project.create_part@1",
            obj(&[("id", CValue::Str(part_id.into())), ("label", CValue::Str("Part-Guard".into()))]),
            true,
        ),
        (
            "project.create_revision@1",
            obj(&[
                ("id", CValue::Str(rev_id.into())),
                ("label", CValue::Str("Rev-1".into())),
                ("part", CValue::Str(part_id.into())),
            ]),
            true,
        ),
        (
            "project.create_plan@1",
            obj(&[
                ("id", CValue::Str(plan_id.into())),
                ("label", CValue::Str("Plan-1".into())),
                ("revision", CValue::Str(rev_id.into())),
            ]),
            true,
        ),
        (
            "project.create_run@1",
            obj(&[
                ("id", CValue::Str(run_id.into())),
                ("label", CValue::Str("Run-1".into())),
                ("plan", CValue::Str(plan_id.into())),
                ("revision", CValue::Str(rev_id.into())),
            ]),
            true,
        ),
        ("project.list_elements@1", obj(&[]), true),
        ("project.describe_element@1", obj(&[("id", CValue::Str(part_id.into()))]), false),
    ];

    let mut covered = BTreeSet::new();
    for (cmd_str, params, must_succeed) in scripted {
        if !non_net_wired.contains(cmd_str) {
            continue;
        }
        let cid = CommandId::parse(cmd_str).unwrap();
        let reply = port.call(&BusCall { command: cid, params, dry_run: false });
        if must_succeed {
            assert!(
                matches!(reply, ApiReply::Committed { .. } | ApiReply::Computed { .. }),
                "{cmd_str} unexpectedly failed inside socket-denying sandbox: {reply:?}"
            );
        } else {
            // `project.describe_element@1` on a container (not an element-tree node) executes the
            // handler and returns `not_found/unknown_entity`, proving zero socket access.
            let ok = matches!(reply, ApiReply::Computed { .. })
                || matches!(&reply, ApiReply::Failed(e) if e.code() == "not_found");
            assert!(ok, "{cmd_str} returned unexpected error inside sandbox: {reply:?}");
        }
        covered.insert(cmd_str.to_string());
    }

    // Dynamically exercise any additional wired non-network command added to Composition::workspace().
    for cmd_str in &non_net_wired {
        if covered.contains(cmd_str) {
            continue;
        }
        let cid = CommandId::parse(cmd_str).unwrap();
        let reply = port.call(&BusCall { command: cid, params: CValue::Obj(BTreeMap::new()), dry_run: true });
        assert!(
            !matches!(&reply, ApiReply::Failed(e) if e.code() == "internal"),
            "wired non-network command {cmd_str} hit internal error inside sandbox: {reply:?}"
        );
        covered.insert(cmd_str.clone());
    }
    assert_eq!(covered, non_net_wired, "every wired non-network workspace command must be swept");

    // Also exercise the no-project bus inside the socket-denying sandbox.
    let no_proj_bus = comp.no_project_bus().unwrap();
    let mut no_proj_port = host.open(PortKind::Cli, SessionId::new("net-guard/no-proj").unwrap(), no_proj_bus).unwrap();
    let reply = no_proj_port.call(&BusCall {
        command: CommandId::parse("project.list_elements@1").unwrap(),
        params: obj(&[]),
        dry_run: false,
    });
    assert!(matches!(&reply, ApiReply::Failed(e) if e.code() == "precondition"), "{reply:?}");

    drop(no_proj_port);
    drop(port);
    drop(bus);
    drop(guard);
    let _ = std::fs::remove_dir_all(&base);

    #[cfg(target_os = "linux")]
    {
        assert_linux_proc_net_clean("after");
    }
}
