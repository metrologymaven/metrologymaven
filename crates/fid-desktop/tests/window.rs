//! `VIZ.SHELL.DOCK.WINDOW` AC-3: the real window on a virtual display, against the headless
//! image. It fails where `Xvfb` is missing: a test that did not run is not a pass.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;
use common::Project;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Running(Child);
impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The screen that `Xvfb -fbdir` keeps in an XWD file: 32-bit BGRX rows after the colour table.
fn screen(file: &Path) -> Option<(usize, usize, Vec<[u8; 3]>)> {
    let bytes = std::fs::read(file).ok()?;
    let word = |i: usize| Some(u32::from_be_bytes(bytes.get(i * 4..i * 4 + 4)?.try_into().ok()?) as usize);
    let (header, width, height, stride, colours) = (word(0)?, word(4)?, word(5)?, word(12)?, word(19)?);
    let rows = bytes.get(header + colours * 12..)?;
    let pixel = |x: usize, y: usize| {
        let at = y * stride + x * 4;
        rows.get(at..at + 3).map(|p| [p[2], p[1], p[0]])
    };
    let pixels = (0..height).flat_map(|y| (0..width).map(move |x| (x, y))).map(|(x, y)| pixel(x, y));
    Some((width, height, pixels.collect::<Option<_>>()?))
}

fn png(file: &Path) -> Vec<[u8; 3]> {
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(file).unwrap()));
    let mut reader = decoder.read_info().unwrap();
    let mut bytes = vec![0; reader.output_buffer_size().unwrap()];
    reader.next_frame(&mut bytes).unwrap();
    bytes.chunks_exact(4).map(|p| [p[0], p[1], p[2]]).collect()
}

#[test]
fn ac3_the_window_shows_the_panels_and_the_view() {
    let demo = Path::new(env!("CARGO_BIN_EXE_fid-desktop")).with_file_name("examples").join("demo");
    assert!(demo.exists(), "build the example first: cargo build -p fid-desktop --example demo");
    // An older one shows the window of an earlier version, and passes.
    let made = |path: &Path| std::fs::metadata(path).unwrap().modified().unwrap();
    let mut folders = vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap().map(|e| e.unwrap().path()) {
            if entry.is_dir() {
                folders.push(entry);
            } else {
                assert!(made(&demo) >= made(&entry), "{} is newer: build the example again", entry.display());
            }
        }
    }
    assert!(Command::new("Xvfb").arg("-help").output().is_ok(), "AC-3 needs a virtual display: install Xvfb");
    let project = Project::new("window");
    let folder = &project.0;
    let expected = folder.join("expected.png");
    let headless = |cpu: &[&str]| {
        let mut run = Command::new(&demo);
        run.args(cpu).arg("--headless").arg(&expected).args(["--size", "1280x800"]);
        assert!(run.status().unwrap().success());
        png(&expected)
    };
    for (n, extra) in [&[][..], &["--cpu"]].into_iter().enumerate() {
        let want = headless(extra);
        let display = format!(":{}", 200 + std::process::id() % 5000 + n as u32);
        let mut server = Command::new("Xvfb");
        server.args([&display, "-screen", "0", "1280x800x24", "-fbdir"]).arg(folder);
        let _server = Running(server.stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
        std::thread::sleep(Duration::from_secs(1));
        let mut app = Command::new(&demo);
        app.args(extra).env("DISPLAY", &display).env_remove("WAYLAND_DISPLAY");
        let mut app = Running(app.stderr(Stdio::inherit()).spawn().unwrap());
        // The IDs in the tree and the journal head differ from run to run; the view, the results
        // and the problems do not.
        let same = |got: &[[u8; 3]]| {
            let steady = |i: usize| i % 1280 > 340 && i / 1280 < 760;
            let pairs = got.iter().zip(&want).enumerate().filter(|(i, _)| steady(*i));
            let (mut close, mut all) = (0_usize, 0_usize);
            for (_, (a, b)) in pairs {
                all += 1;
                close += usize::from(a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) <= 4));
            }
            close as f64 / all as f64
        };
        let (start, mut best) = (Instant::now(), 0_f64);
        while best < 0.99 && start.elapsed() < Duration::from_secs(60) {
            assert!(app.0.try_wait().unwrap().is_none(), "the application ended");
            std::thread::sleep(Duration::from_millis(300));
            if let Some((1280, 800, got)) = screen(&folder.join("Xvfb_screen0")) {
                best = best.max(same(&got));
            }
        }
        assert!(best >= 0.99, "{extra:?}: {best}");
    }
}
