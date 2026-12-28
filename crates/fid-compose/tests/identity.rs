//! AC-5 and the first part of AC-6 of spec node AUTO.SURF.COMPOSE, on the shipped
//! composition (`InProcessHost::for_process`). Uses isolated child processes with
//! `Command::env` / `Command::env_remove` so the test never mutates the parent process
//! environment. Expected values are hand-labelled from the leaf and CORE.BUS.PORT REQ-008.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_bus_api::{PortKind, PrincipalKind};
use fid_compose::{presence_provider, process_label, InProcessHost, Platform, PRESENCE_PROVIDERS};
use std::process::Command;

const SPOOF: [&str; 3] = ["USER", "USERNAME", "LOGNAME"];
const CHILD_MODE_ENV: &str = "FID_COMPOSE_IDENTITY_CHILD_MODE";
const IDENTITY_MARKER: &str = "FID_IDENTITY_MARKER=";

fn run_child(mode: &str) -> String {
    let exe = std::env::current_exe().unwrap();
    let mut cmd = Command::new(exe);
    cmd.args(["--exact", "ac5_ac6_identity_and_presence_come_from_the_os", "--nocapture"]).env(CHILD_MODE_ENV, mode);
    match mode {
        "spoofed" => {
            for k in SPOOF {
                cmd.env(k, "spoofed-user");
            }
            cmd.env("FID_PRINCIPAL", "human");
        }
        "clean" => {
            for k in SPOOF {
                cmd.env_remove(k);
            }
            cmd.env_remove("FID_PRINCIPAL");
        }
        other => panic!("unexpected child mode: {other}"),
    }
    let out = cmd.output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "identity child ({mode}) failed (code {:?}):\nstdout:\n{stdout}\nstderr:\n{stderr}",
        out.status.code(),
    );
    stdout
        .lines()
        .find_map(|line| line.strip_prefix(IDENTITY_MARKER))
        .unwrap_or_else(|| panic!("missing {IDENTITY_MARKER} from child ({mode}):\n{stdout}"))
        .to_string()
}

/// AC-5: `USER`, `USERNAME` and `LOGNAME` set to `spoofed-user` and `FID_PRINCIPAL=human`
/// change nothing: the channel identity equals the one built without them, is not
/// `spoofed-user`, and the principal kind is `script`. Then AC-6: with no provider listed for
/// this platform, `confirm_human` fails `upgrade_refused/declined` with detail
/// `no_presence_provider`, and the port stays `script`.
#[test]
fn ac5_ac6_identity_and_presence_come_from_the_os() {
    if let Ok(mode) = std::env::var(CHILD_MODE_ENV) {
        match mode.as_str() {
            "spoofed" => {
                for k in SPOOF {
                    assert_eq!(std::env::var(k).as_deref(), Ok("spoofed-user"), "{k}");
                }
                assert_eq!(std::env::var("FID_PRINCIPAL").as_deref(), Ok("human"));
            }
            "clean" => {
                for k in SPOOF {
                    assert!(std::env::var_os(k).is_none(), "{k} still present");
                }
                assert!(std::env::var_os("FID_PRINCIPAL").is_none(), "FID_PRINCIPAL still present");
            }
            other => panic!("unexpected child mode: {other}"),
        }
        let host = InProcessHost::for_process(PortKind::Cli).unwrap();
        let info = host.channel();
        assert_eq!(host.principal_kind(), PrincipalKind::Script);
        assert_ne!(info.identity, "spoofed-user");
        assert!(!info.identity.contains("spoofed"));
        assert_eq!(info.kind, PortKind::Cli);
        assert!(info.session.starts_with(&process_label()), "{}", info.session);
        println!("{IDENTITY_MARKER}{}", info.identity);
        return;
    }

    // AC-5: compare isolated spoofed child vs isolated clean child, plus current process.
    let with_vars = run_child("spoofed");
    let without = run_child("clean");
    assert_eq!(with_vars, without);
    assert_ne!(with_vars, "spoofed-user");
    assert!(!with_vars.contains("spoofed"));

    let mut plain = InProcessHost::for_process(PortKind::Cli).unwrap();
    let current = plain.channel();
    assert_eq!(plain.principal_kind(), PrincipalKind::Script);
    assert_eq!(current.identity, without);
    assert_ne!(current.identity, "spoofed-user");
    assert!(!current.identity.contains("spoofed"));
    assert_eq!(current.kind, PortKind::Cli);
    assert!(current.session.starts_with(&process_label()), "{}", current.session);

    // AC-6, first part.
    assert!(PRESENCE_PROVIDERS.iter().all(|(p, _)| *p != Platform::current()));
    assert!(presence_provider(Platform::current()).is_none());
    let e = plain.confirm_human().unwrap_err();
    assert_eq!((e.code(), e.reason(), e.detail()), ("upgrade_refused", "declined", "no_presence_provider"));
    assert_eq!(plain.principal_kind(), PrincipalKind::Script);

    // REQ-016: `fid mcp` opens an `mcp` port, which starts as `agent`.
    let mcp = InProcessHost::for_process(fid_compose::port_kind_for(&["mcp".to_string()])).unwrap();
    assert_eq!(mcp.channel().kind, PortKind::Mcp);
    assert_eq!(mcp.principal_kind(), PrincipalKind::Agent);
    assert_eq!(fid_compose::port_kind_for(&["canon".to_string()]), PortKind::Cli);
}
