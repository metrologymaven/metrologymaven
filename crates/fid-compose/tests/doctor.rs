//! PLAT.DOCTOR.CMD on the real bus and the real program: AC-1 (a recorded environment through the
//! command bus), AC-5 (the commands exist on every surface) and AC-3 (no file written, no
//! connection, inside the time budget). The command line itself is tested in `fid-doctor`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus::policy::fs::Roots;
use fid_bus_api::PortKind;
use fid_canon::{parse, to_canonical_bytes};
use fid_cli::{resolve_args, ResolveOutcome};
use fid_compose::{unwired_list, workspace_defs, workspace_tree, Composition, InProcessHost, HANDLER_SOURCES};
use fid_doctor::cmd::{run_check, Install, Options};
use fid_doctor::probe::FakeEnv;
use fid_doctor::report::{DoctorReport, Identity, InstallSection, InstallUnknown};
use fid_surface::{ErrorCode, Outcome};
use fid_testkit::spawn_new_program;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

fn plat(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/plat").join(name)
}

fn read(name: &str) -> Vec<u8> {
    std::fs::read(plat(name)).unwrap()
}

/// A folder laid out like an install, with the given matrix and profiles.
fn install(name: &str, matrix: &Path, profiles: &Path) -> PathBuf {
    let root = temp_dir(name);
    std::fs::create_dir_all(root.join("platform")).unwrap();
    std::fs::copy(matrix, root.join("platform/support-matrix.toml")).unwrap();
    std::fs::copy(profiles, root.join("platform/hw-profiles.toml")).unwrap();
    root
}

/// The check of the recorded Windows 11 computer.
fn recorded(options: Options) -> Result<DoctorReport, fid_doctor::report::ReportError> {
    let root = install("doctor-recorded", &plat("matrix/valid.toml"), &plat("hw/profiles-valid.toml"));
    let version = DoctorReport::parse(&read("doctor/report-win11.json")).unwrap().tool_version;
    let env = FakeEnv::from_file(&plat("doctor/env-win11-discrete.json")).unwrap();
    let text = |s: &str| s.to_string();
    run_check(env, &Install { root, version }, options, || {
        Ok(Identity {
            user: text("nobody-7f3a"),
            hosts: vec![text("host-7f3a")],
            home: text("/home/nobody-7f3a"),
            user_dirs: vec![],
            domains: vec![],
        })
    })
}

/// AC-1: `doctor.run_check@1` through the command bus gives the golden report, to a script and to
/// an agent.
#[test]
fn ac1_the_bus_returns_the_golden_report() {
    let mut sources = HANDLER_SOURCES.to_vec();
    let doctor = sources.iter_mut().find(|s| s.krate == "fid-doctor").unwrap();
    doctor.free = Some(|set, _| fid_compose::doctor::register_with(set, recorded));
    let catalogue = fid_registry_build::workspace_catalogue().unwrap();
    for kind in [PortKind::Cli, PortKind::Mcp] {
        let comp =
            Composition::new(workspace_defs().unwrap(), catalogue.clone(), sources.clone(), unwired_list()).unwrap();
        let host = InProcessHost::with_host(plain_host(), kind, Roots::default(), comp).unwrap();
        let env = send(&mut tracker(host.into_transport()), "doctor.run_check@1", obj(&[]));
        assert_eq!(env.outcome, Outcome::Computed, "{env:?}");
        assert_eq!(env.journal_entry_hash, None);
        assert_eq!(to_canonical_bytes(&env.result.unwrap()).unwrap(), read("doctor/report-win11.json"));
    }
}

/// PLAT.DOCTOR.HOSTCHK.INSTALL AC-5: an agent may ask for the install check, and sees relative
/// paths only.
#[test]
fn an_agent_may_check_the_install() {
    let ask = |params: &str| {
        let transport = host(plain_host(), PortKind::Mcp, Roots::default()).into_transport();
        send(&mut tracker(transport), "doctor.run_check@1", parse(params.as_bytes()).unwrap())
    };
    let report = |params: &str| {
        let env = ask(params);
        assert_eq!(env.outcome, Outcome::Computed, "{env:?}");
        DoctorReport::parse(&to_canonical_bytes(&env.result.unwrap()).unwrap()).unwrap()
    };
    assert_eq!(report("{}").install, None);
    // The test program is no install, so the section says that there is no manifest.
    let section = report(r#"{"check_install":true}"#).install.unwrap();
    let expected = InstallUnknown::NoManifest;
    assert!(
        matches!(&section, InstallSection::Unknown { reason, detail } if *reason == expected && !detail.contains('/'))
    );
    assert_eq!(ask(r#"{"include_identifying":true}"#).outcome, Outcome::Failed);
}

/// `doctor.show_report@1` through the bus: the text view of the document, or a refusal.
#[test]
fn the_bus_shows_a_report() {
    let ask = |file: &str| {
        let params = obj(&[("report", parse(&read(file)).unwrap())]);
        send(
            &mut tracker(host(plain_host(), PortKind::Mcp, Roots::default()).into_transport()),
            "doctor.show_report@1",
            params,
        )
    };
    let shown = ask("doctor/report-win11.json");
    assert_eq!(shown.outcome, Outcome::Computed, "{shown:?}");
    let text = text_at(&shown.result.unwrap(), &["text"]).unwrap();
    assert_eq!(text.as_bytes(), read("doctor/report-win11.txt"));
    let refused = ask("doctor/report-schema99.json");
    assert_eq!(refused.outcome, Outcome::Failed);
    let error = refused.error.unwrap();
    assert_eq!(error.code, ErrorCode::ValidationError);
    assert!(error.message.contains("unsupported_schema"), "{}", error.message);
}

/// AC-5: the commands are on the command line and on MCP, and an agent is not offered
/// `include_identifying`.
#[test]
fn ac5_the_commands_are_on_both_surfaces() {
    let tree = workspace_tree().unwrap();
    for verb in ["run-check", "show-report"] {
        let args = ["doctor".to_string(), verb.to_string()];
        assert!(matches!(resolve_args(&tree, &args), ResolveOutcome::Invoke { .. }), "{verb}");
    }
    let run_check = workspace_defs().unwrap().into_iter().find(|d| d.id == "doctor.run_check").unwrap();
    assert!(run_check.cli_bare);
    let catalogue = fid_registry_build::workspace_catalogue().unwrap();
    let manifest = fid_registry_build::build_workspace(&catalogue).unwrap().bytes;
    let tools = fid_mcp::tools(&fid_surface::projection::project(&manifest).unwrap()).unwrap();
    let tool = |name: &str| tools.iter().find(|t| t.name == name).unwrap_or_else(|| panic!("no {name}"));
    tool("doctor_show_report");
    let schema = to_canonical_bytes(&tool("doctor_run_check").input_schema).unwrap();
    assert!(!String::from_utf8(schema).unwrap().contains("include_identifying"));
}

fn fid(program: &Path, home: &Path, args: &[&str]) -> Output {
    let mut c = Command::new(program);
    c.args(args)
        .current_dir(home)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("USER", "doctor-test-user")
        .env("USERNAME", "doctor-test-user")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    spawn_new_program(&mut c).unwrap().wait_with_output().unwrap()
}

/// Everything below `folder`, with the size of each file.
fn below(folder: &Path) -> Vec<(PathBuf, u64)> {
    let (mut found, mut folders) = (Vec::new(), vec![folder.to_path_buf()]);
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap().map(Result::unwrap) {
            let folder = entry.file_type().unwrap().is_dir();
            if folder {
                folders.push(entry.path());
            }
            found.push((entry.path(), if folder { 0 } else { entry.metadata().unwrap().len() }));
        }
    }
    found.sort();
    found
}

/// AC-3 on this machine: the installed program answers in its own folder layout, inside the budget,
/// and writes nothing. That no connection is attempted is `net_guard_suite`'s to prove: it runs
/// every wired command, these among them, in a sandbox without a network.
#[test]
fn ac3_the_program_checks_this_machine_and_writes_nothing() {
    let platform = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../platform");
    let root = install("doctor-real", &platform.join("support-matrix.toml"), &platform.join("hw-profiles.toml"));
    std::fs::create_dir(root.join("bin")).unwrap();
    let program = root.join("bin").join(format!("fid{}", std::env::consts::EXE_SUFFIX));
    std::fs::copy(env!("CARGO_BIN_EXE_fid"), &program).unwrap();
    let home = temp_dir("doctor-home");
    if cfg!(windows) {
        // Every home folder of Windows has these; the test is about what comes to them.
        std::fs::create_dir_all(home.join("AppData/Roaming")).unwrap();
        std::fs::create_dir_all(home.join("AppData/Local")).unwrap();
    }
    let before = below(&home);
    let start = Instant::now();
    let run = fid(&program, &home, &["doctor", "--json"]);
    assert!(start.elapsed() < Duration::from_secs(10), "{:?}", start.elapsed());
    let report = DoctorReport::parse(&run.stdout).unwrap();
    assert_eq!(run.status.code(), Some(report.assessment.exit_code()));
    assert_eq!(report.to_json().unwrap(), run.stdout);
    assert!(run.stderr.is_empty(), "{}", String::from_utf8_lossy(&run.stderr));
    assert!(report.redacted && !String::from_utf8_lossy(&run.stdout).contains("doctor-test-user"));
    let after = below(&home);
    assert_eq!(after, before, "the home folder was written to");
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 2);
    let text = fid(&program, &home, &["doctor"]);
    assert!(String::from_utf8_lossy(&text.stdout).starts_with("Metrology Maven doctor report\n"));
    assert_eq!(fid(&program, &home, &["doctor", "--nope"]).status.code(), Some(64));
    let help = fid(&program, &home, &["doctor", "--help"]);
    assert_eq!(help.status.code(), Some(0));
    // The doctor looks at no project, so it says what does.
    assert!(String::from_utf8(help.stdout).unwrap().contains("fid journal verify-chain --project <handle>"));
    // It has a copy of the whole program.
    std::fs::remove_dir_all(&root).unwrap();
}
