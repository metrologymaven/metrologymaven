//! Acceptance criteria of spec node PLAT.DOCTOR.CMD over recorded environments. The bus and surface
//! criteria (AC-1 through the command bus, AC-5) and the real program (AC-3) are in
//! `crates/fid-compose/tests/doctor.rs`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_doctor::cmd::{self, cli_with, Install};
use fid_doctor::probe::{Arch, CpuInfo, Env, FakeEnv, GpuSelection, OsInfo, Probed, RamInfo, VolumeInfo};
use fid_doctor::report::{Identity, ReportError};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/plat").join(name)
}

fn read(name: &str) -> Vec<u8> {
    std::fs::read(fixture(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// A folder laid out like an install, with the fixture matrix and profiles.
struct Tree(PathBuf);

impl Tree {
    fn new(name: &str) -> Tree {
        let root = std::env::temp_dir().join(format!("fid-doctor-cmd-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("platform")).unwrap();
        std::fs::write(root.join("platform/support-matrix.toml"), read("matrix/valid.toml")).unwrap();
        std::fs::write(root.join("platform/hw-profiles.toml"), read("hw/profiles-valid.toml")).unwrap();
        Tree(root)
    }

    fn install(&self) -> Install {
        let golden = fid_doctor::report::DoctorReport::parse(&read("doctor/report-win11.json")).unwrap();
        Install { root: self.0.clone(), version: golden.tool_version }
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn nobody() -> Result<Identity, ReportError> {
    let text = |s: &str| s.to_string();
    Ok(Identity {
        user: text("nobody-7f3a"),
        hosts: vec![text("host-7f3a")],
        home: text("/home/nobody-7f3a"),
        user_dirs: vec![],
        domains: vec![],
    })
}

struct Ran {
    code: u8,
    out: String,
    err: String,
}

fn run_env<E: Env>(tree: &Tree, env: E, args: &[&str], stdin: &[u8]) -> Ran {
    let args: Vec<String> = std::iter::once("doctor").chain(args.iter().copied()).map(str::to_string).collect();
    assert!(cmd::is_cli(&args));
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = cli_with(&args, &tree.install(), env, nobody, &mut &stdin[..], &mut out, &mut err);
    Ran { code, out: String::from_utf8(out).unwrap(), err: String::from_utf8(err).unwrap() }
}

fn run(tree: &Tree, env: &str, args: &[&str]) -> Ran {
    run_env(tree, FakeEnv::from_file(&fixture(&format!("doctor/{env}"))).unwrap(), args, b"")
}

/// AC-1 (the report): JSON on stdout equals the golden report, and nothing else is printed.
#[test]
fn ac1_run_check_prints_the_golden_report() {
    let t = Tree::new("ac1");
    for args in [&["run-check", "--json"][..], &["--json"]] {
        let r = run(&t, "env-win11-discrete.json", args);
        assert_eq!((r.code, r.err.as_str()), (0, ""));
        assert_eq!(r.out.as_bytes(), read("doctor/report-win11.json"));
    }
    assert_eq!(run(&t, "env-win11-discrete.json", &[]).out.as_bytes(), read("doctor/report-win11.txt"));
}

/// AC-2: the exit code is the outcome's.
#[test]
fn ac2_exit_codes_follow_the_outcome() {
    let t = Tree::new("ac2");
    for (env, code) in [("env-ubuntu-vm-software.json", 2), ("env-freebsd.json", 3), ("env-unknown-ram.json", 4)] {
        assert_eq!(run(&t, env, &["run-check"]).code, code, "{env}");
    }
}

struct SlowGpu(FakeEnv);

impl Env for SlowGpu {
    fn probe_os(&self) -> Probed<OsInfo> {
        self.0.probe_os()
    }
    fn probe_arch(&self) -> Probed<Arch> {
        self.0.probe_arch()
    }
    fn probe_cpu(&self) -> Probed<CpuInfo> {
        self.0.probe_cpu()
    }
    fn probe_ram(&self) -> Probed<RamInfo> {
        self.0.probe_ram()
    }
    fn probe_storage(&self) -> Probed<Vec<VolumeInfo>> {
        self.0.probe_storage()
    }
    fn probe_display(&self, _: Duration) -> Probed<(u32, u32)> {
        self.0.probe_display(Duration::from_secs(1))
    }
    fn probe_gpu(&self, deadline: Duration) -> Probed<GpuSelection> {
        std::thread::sleep(Duration::from_secs(20));
        self.0.probe_gpu(deadline)
    }
}

/// AC-4: a probe that hangs is reported as timed out, within the budget.
#[test]
fn ac4_a_hanging_probe_times_out() {
    let t = Tree::new("ac4");
    let env = SlowGpu(FakeEnv::from_file(&fixture("doctor/env-win11-discrete.json")).unwrap());
    let start = Instant::now();
    let r = run_env(&t, env, &["run-check", "--json"], b"");
    assert!(start.elapsed() < Duration::from_secs(10));
    assert_eq!(r.code, 4);
    assert!(r.out.contains(r#""gpu":{"detail":"probe exceeded deadline","reason":"timeout","status":"unknown"}"#));
}

/// A screen that takes a while to be found, as in the first PowerShell after a Windows computer was
/// switched on.
struct SlowDisplay(FakeEnv, Duration);

impl Env for SlowDisplay {
    fn probe_os(&self) -> Probed<OsInfo> {
        self.0.probe_os()
    }
    fn probe_arch(&self) -> Probed<Arch> {
        self.0.probe_arch()
    }
    fn probe_cpu(&self) -> Probed<CpuInfo> {
        self.0.probe_cpu()
    }
    fn probe_ram(&self) -> Probed<RamInfo> {
        self.0.probe_ram()
    }
    fn probe_storage(&self) -> Probed<Vec<VolumeInfo>> {
        self.0.probe_storage()
    }
    fn probe_display(&self, _: Duration) -> Probed<(u32, u32)> {
        std::thread::sleep(self.1);
        self.0.probe_display(Duration::from_secs(1))
    }
    fn probe_gpu(&self, d: Duration) -> Probed<GpuSelection> {
        self.0.probe_gpu(d)
    }
}

/// The screen has longer than the other probes, a person is told that it goes on, and `--json` says nothing.
#[test]
fn a_slow_screen_is_waited_for() {
    let t = Tree::new("slow-screen");
    let slow = |seconds| {
        let env = FakeEnv::from_file(&fixture("doctor/env-win11-discrete.json")).unwrap();
        SlowDisplay(env, Duration::from_secs(seconds))
    };
    let quick = run_env(&t, slow(0), &["run-check"], b"");
    let late = run_env(&t, slow(3), &["run-check"], b"");
    assert_eq!((late.code, late.out), (quick.code, quick.out));
    assert_eq!(quick.err, "");
    assert_eq!(late.err, "still looking for the screen; this can take a few seconds\n");
    assert_eq!(run_env(&t, slow(3), &["run-check", "--json"], b"").err, "");
    let start = Instant::now();
    let never = run_env(&t, slow(30), &["run-check", "--json"], b"");
    assert!(start.elapsed() < Duration::from_secs(10));
    assert!(never
        .out
        .contains(r#""display":{"detail":"probe exceeded deadline","reason":"timeout","status":"unknown"}"#));
}

/// AC-6: show-report renders a report from a file or standard input; a schema it does not know and
/// input it cannot read are exit 64.
#[test]
fn ac6_show_report_renders_or_refuses() {
    let t = Tree::new("ac6");
    let env = || FakeEnv::from_file(&fixture("doctor/env-freebsd.json")).unwrap();
    let json = read("doctor/report-win11.json");
    let text = String::from_utf8(read("doctor/report-win11.txt")).unwrap();
    let r = run_env(&t, env(), &["show-report", "-"], &json);
    assert_eq!((r.code, r.out, r.err.as_str()), (0, text, ""));
    let path = fixture("doctor/report-win11.json");
    let r = run_env(&t, env(), &["show-report", path.to_str().unwrap(), "--json"], b"");
    assert_eq!((r.code, r.out.as_bytes()), (0, &json[..]));
    let r = run_env(&t, env(), &["show-report", "-"], &read("doctor/report-schema99.json"));
    assert_eq!((r.code, r.out.as_str()), (64, ""));
    assert!(r.err.contains("unsupported_schema"), "{}", r.err);
    assert_eq!(run_env(&t, env(), &["show-report", "/no/such/file"], b"").code, 64);
    assert_eq!(run_env(&t, env(), &["show-report", "-"], &vec![b' '; 2 << 20]).code, 64);
}

/// AC-7: without a usable matrix the report says so and the exit code is 4; the same for the
/// profiles.
#[test]
fn ac7_a_missing_or_broken_matrix_is_reported() {
    let t = Tree::new("ac7");
    let file = t.0.join("platform/support-matrix.toml");
    std::fs::write(&file, "schema_version = 99").unwrap();
    for _ in ["broken", "missing"] {
        let r = run(&t, "env-win11-discrete.json", &["--json"]);
        assert_eq!(r.code, 4);
        assert!(r.out.contains(r#""reason":"no_matrix","status":"unknown""#), "{}", r.out);
        // The report still reads back.
        let back = run_env(
            &t,
            FakeEnv::from_file(&fixture("doctor/env-freebsd.json")).unwrap(),
            &["show-report", "-"],
            r.out.as_bytes(),
        );
        assert_eq!(back.code, 0, "{}", back.err);
        let _ = std::fs::remove_file(&file);
    }
    let t = Tree::new("ac7-profiles");
    std::fs::remove_file(t.0.join("platform/hw-profiles.toml")).unwrap();
    let r = run(&t, "env-win11-discrete.json", &["--json"]);
    assert_eq!(r.code, 4);
    assert!(r.out.contains(r#""reason":"no_profiles""#));
}

/// REQ-006: redacted by default, as measured only on request; REQ-004: usage errors are 64.
#[test]
fn identifying_text_is_kept_only_on_request() {
    let t = Tree::new("redact");
    assert!(run(&t, "env-win11-discrete.json", &["--json"]).out.contains(r#""redacted":true"#));
    let r = run(&t, "env-win11-discrete.json", &["--json", "--include-identifying"]);
    assert_eq!(r.code, 0);
    assert!(r.out.contains(r#""redacted":false"#));
    for bad in
        [&["--nope"][..], &["run-check", "extra"], &["show-report"], &["show-report", "-", "--include-identifying"]]
    {
        let r = run(&t, "env-win11-discrete.json", bad);
        assert_eq!((r.code, r.out.as_str()), (64, ""), "{bad:?}");
    }
    assert!(!cmd::is_cli(&["doctor".into(), "run-benchmark".into()]));
    assert!(!cmd::is_cli(&["align".into()]));
}

/// Without a user name the report is refused, and the message says what helps.
#[test]
fn a_missing_user_name_names_the_remedy() {
    let t = Tree::new("no-user");
    let args = ["doctor".to_string()];
    let env = FakeEnv::from_file(&fixture("doctor/env-win11-discrete.json")).unwrap();
    let nobody = || Err(ReportError::IdentityUnavailable { item: "user" });
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = cli_with(&args, &t.install(), env, nobody, &mut &b""[..], &mut out, &mut err);
    let err = String::from_utf8(err).unwrap();
    assert_eq!((code, out.len()), (70, 0));
    assert!(err.starts_with("error: identity_unavailable: user: ") && err.contains("--include-identifying"), "{err}");
}
