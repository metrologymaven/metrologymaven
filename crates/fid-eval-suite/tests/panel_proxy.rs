//! AGENT.HARNESS.PANEL. `fid-eval panel` only runs the `fid-eval-harness` beside it. The stand-in
//! here records what it is given, so the test needs no build of the other crate.
#![cfg(unix)]
#![allow(clippy::unwrap_used)]

use fid_testkit::spawn_new_program;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// A process that one test starts while the other still writes a program inherits the open file, and the system then
/// refuses to start that program (`Text file busy`). So one test writes and starts at a time.
static ONE: Mutex<()> = Mutex::new(());

struct Install(PathBuf, #[allow(dead_code)] MutexGuard<'static, ()>);

impl Install {
    fn new(name: &str) -> Self {
        let alone = ONE.lock().unwrap_or_else(PoisonError::into_inner);
        let dir = std::env::temp_dir().join(format!("fid-eval-proxy-{name}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        fs::copy(env!("CARGO_BIN_EXE_fid-eval"), dir.join("fid-eval")).unwrap();
        Self(dir, alone)
    }

    fn harness(&self, exit: i32) {
        let path = self.0.join("fid-eval-harness");
        fs::write(&path, format!("#!/bin/sh\nprintf '[%s]' \"$@\"\nexit {exit}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        // `fid-eval` starts it without a second try, so it has to be ready before.
        spawn_new_program(Command::new(&path).stdout(Stdio::null())).unwrap().wait().unwrap();
    }

    fn run(&self, args: &[&str]) -> Output {
        let mut c = Command::new(self.0.join("fid-eval"));
        c.args(args).env("PATH", "/usr/bin:/bin").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        spawn_new_program(&mut c).unwrap().wait_with_output().unwrap()
    }
}

impl Drop for Install {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn arguments_output_and_exit_code_pass_through() {
    let install = Install::new("pass");
    for (exit, code) in [(0, 0), (1, 1), (2, 2), (7, 1)] {
        install.harness(exit);
        let out = install.run(&["panel", "report", "--runs", "a dir;x"]);
        assert_eq!(out.status.code(), Some(code), "{out:?}");
        assert_eq!(String::from_utf8_lossy(&out.stdout), "[panel][report][--runs][a dir;x]");
    }
}

#[test]
fn a_missing_harness_is_an_error() {
    let install = Install::new("missing");
    let out = install.run(&["panel", "report"]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("cannot run fid-eval-harness"), "{out:?}");
}
