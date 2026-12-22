//! `VIZ.SHELL.DOCK.WINDOW` AC-16 and AC-17: how the program starts where something is missing, and that
//! it can be asked for its first picture only.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};

struct Screen(Child, String, PathBuf);
impl Drop for Screen {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
        let _ = std::fs::remove_dir_all(&self.2);
    }
}
fn screen(n: u32, more: &[&str]) -> Screen {
    let folder = std::env::temp_dir().join(format!("fid-desktop-system-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let name = format!(":{}", 6000 + std::process::id() % 5000 + n);
    let mut server = Command::new("Xvfb");
    // Without -noreset it starts anew when the last program leaves, and refuses the next one meanwhile.
    server
        .args([&name, "-screen", "0", "1280x800x24", "-noreset"])
        .args(more)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let server = server.spawn().expect("AC-17 needs a virtual display: install Xvfb");
    let socket = PathBuf::from(format!("/tmp/.X11-unix/X{}", &name[1..]));
    let started = std::time::Instant::now();
    while std::os::unix::net::UnixStream::connect(&socket).is_err() {
        assert!(started.elapsed() < std::time::Duration::from_secs(60), "the virtual display does not start");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    Screen(server, name, folder)
}
/// The program with no settings of the person who runs the test, and no messages of their desktop.
fn program() -> Command {
    let mut run = Command::new(env!("CARGO_BIN_EXE_fid-desktop"));
    for name in ["DISPLAY", "WAYLAND_DISPLAY", "WAYLAND_SOCKET"] {
        run.env_remove(name);
    }
    run.env("PATH", "/nonexistent");
    run
}
fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}
fn no_fault(out: &Output) {
    let said = text(&out.stderr);
    assert!(!said.contains("panicked") && !said.contains("RUST_BACKTRACE"), "{said}");
}

#[test]
fn without_a_screen_a_sentence_says_so() {
    for display in [None, Some(":59000"), Some(":99999"), Some("nothing")] {
        let mut run = program();
        run.envs(display.map(|d| ("DISPLAY", d)));
        let out = run.output().unwrap();
        no_fault(&out);
        assert_eq!(out.status.code(), Some(1));
        let said = text(&out.stderr);
        assert!(said.starts_with("fid-desktop: There is no screen here that the window could open on."), "{said}");
    }
}

#[test]
fn a_screen_server_that_lacks_something_is_named() {
    let screen = screen(2, &["-extension", "RANDR"]);
    let out = program().env("DISPLAY", &screen.1).output().unwrap();
    no_fault(&out);
    let said = text(&out.stderr);
    assert!(out.status.code() == Some(1) && said.contains("lacks what it needs: RANDR."), "{said}");
}

/// A server that was stopped takes the connection and says nothing.
#[test]
fn a_screen_that_never_answers_is_given_up() {
    let silent = (59_000..59_500).find_map(|n| Some((n, std::net::TcpListener::bind(("127.0.0.1", n)).ok()?)));
    let (port, _silent) = silent.unwrap();
    let started = std::time::Instant::now();
    let out = program().env("DISPLAY", format!("127.0.0.1:{}", port - 6000)).output().unwrap();
    no_fault(&out);
    let said = text(&out.stderr);
    assert!(out.status.code() == Some(1) && said.contains("There is no screen here"), "{said}");
    assert!(started.elapsed() < std::time::Duration::from_secs(60), "{:?}", started.elapsed());
}

#[test]
fn it_says_its_version_without_a_screen() {
    let out = program().arg("--version").output().unwrap();
    assert!(out.status.success() && out.stderr.is_empty());
    assert_eq!(text(&out.stdout), format!("fid-desktop {}\n", env!("CARGO_PKG_VERSION")));
}

#[test]
fn it_can_end_with_its_first_picture_also_without_a_graphics_driver() {
    let screen = screen(1, &[]);
    for driver in [None, Some("/nonexistent")] {
        let mut run = program();
        // A Wayland session that has ended leaves its name behind.
        run.envs(driver.map(|_| ("WAYLAND_DISPLAY", "wayland-77")));
        // Both name the same screen; the second is what a container is often given.
        let name = driver.map_or_else(|| screen.1.clone(), |_| format!("unix{}", screen.1));
        run.env("DISPLAY", name).arg("--exit-after-first-frame");
        // Settings and recent projects of whoever runs the test stay out of it.
        run.env("HOME", &screen.2).env("XDG_CONFIG_HOME", &screen.2).env("XDG_DATA_HOME", &screen.2);
        for name in ["VK_DRIVER_FILES", "VK_ICD_FILENAMES"] {
            run.envs(driver.map(|d| (name, d)));
        }
        let out = run.output().unwrap();
        no_fault(&out);
        assert!(out.status.success(), "{driver:?}: {}", text(&out.stderr));
        let said = text(&out.stdout);
        let time = said.strip_prefix("first frame after ").and_then(|t| t.trim().strip_suffix(" ms"));
        assert!(time.is_some_and(|t| t.parse::<u64>().is_ok()), "{said}");
    }
}
