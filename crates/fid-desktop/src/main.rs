//! The `fid-desktop` executable: a project in a window, or one frame of it as an image.
#![forbid(unsafe_code)]
// Started from the desktop of Windows, a released program opens no console beside its window. What it
// says on a console is then only seen when its output is sent to a file; a message says why it ends
// without a window.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use fid_desktop::paint::Fonts;
use fid_desktop::view3d::View3d;
use fid_desktop::{still, window, DesktopError, Session};
use fid_render::frame::graph::WgpuSource;
use fid_shell::ThemeId;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

const USAGE: &str = "usage: fid-desktop [root:ID/PROJECT] [--write] [--theme light|dark|hc|floor] \
[--scale PERCENT] [--size WIDTHxHEIGHT] [--cpu] [--headless FILE.png] \
[--exit-after-first-frame]\n       fid-desktop --version\n\
Without a project it shows the start screen: a new project and the recent ones.\n\
On macOS the 3D view is drawn on the CPU: this version has no Metal renderer.";

struct Args {
    /// Without a size on the command line the window fits itself to the screen.
    fit_screen: bool,
    project: String,
    write: bool,
    theme: ThemeId,
    /// Percent, 75 to 200.
    scale: u16,
    size: [u32; 2],
    cpu: bool,
    headless: Option<PathBuf>,
    /// End with the first picture in the window, for tests of an installed program.
    until_first: Option<Instant>,
}

fn parse(mut args: impl Iterator<Item = String>) -> Result<Args, DesktopError> {
    let wrong = |what: &str| DesktopError::Usage(format!("{what}\n{USAGE}"));
    let mut out = Args {
        project: String::new(),
        write: false,
        theme: ThemeId::Light,
        scale: 100,
        size: [1440, 900],
        fit_screen: true,
        cpu: false,
        headless: None,
        until_first: None,
    };
    let started = Instant::now();
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| wrong(&format!("{arg} needs a value")));
        match arg.as_str() {
            "--write" => out.write = true,
            "--cpu" => out.cpu = true,
            "--exit-after-first-frame" => out.until_first = Some(started),
            "--headless" => out.headless = Some(value()?.into()),
            "--theme" => out.theme = ThemeId::parse_any(&value()?).ok_or_else(|| wrong("unknown theme"))?,
            "--scale" => {
                let n = value()?.parse().ok().filter(|n| (75..=200).contains(n));
                out.scale = n.ok_or_else(|| wrong("the scale is 75 to 200 percent"))?;
            }
            "--size" => {
                let text = value()?;
                let side = |s: &str| s.parse::<u32>().ok().filter(|n| (320..=8192).contains(n));
                let size = text.split_once('x').and_then(|(w, h)| Some([side(w)?, side(h)?]));
                out.fit_screen = false;
                out.size = size.ok_or_else(|| wrong("a size is WIDTHxHEIGHT, each 320 to 8192"))?;
            }
            "--help" => return Err(DesktopError::Usage(USAGE.into())),
            other if other.starts_with("--") => return Err(wrong(&format!("unknown option {other}"))),
            _ if out.project.is_empty() => out.project = arg,
            _ => return Err(wrong("one project only")),
        }
    }
    Ok(out)
}

fn run(args: Args) -> Result<(), DesktopError> {
    if args.headless.is_none() {
        // Before a project is opened, which would take it from others for nothing.
        fid_desktop::system::ready()?;
    }
    let mut session = match args.project.as_str() {
        "" => Session::start()?,
        handle => match Session::open(handle, args.write) {
            Ok(session) => session,
            // Who starts the program by a click sees no terminal, so the window says why.
            Err(e) if args.headless.is_none() => {
                let mut start = Session::start()?;
                start.could_not_open(handle, &e);
                start
            }
            Err(e) => return Err(e),
        },
    };
    session.set_theme(args.theme);
    let scale = f32::from(args.scale) / 100.;
    let Some(path) = args.headless else {
        return window::run(
            session,
            window::Options {
                size: args.size,
                scale,
                cpu: args.cpu,
                until_first: args.until_first,
                fit_screen: args.fit_screen,
            },
        );
    };
    let mut view = if args.cpu { View3d::cpu() } else { View3d::new(&WgpuSource::new()) };
    let mut fonts = Fonts::bundled()?;
    // The first frame gives the view its size; the second shows the counts of the first.
    session.set_renderer(&view, 0);
    still::compose(&mut session, &mut view, &mut fonts, args.size, scale)?;
    session.settle();
    session.set_renderer(&view, 1000);
    let frame = still::compose(&mut session, &mut view, &mut fonts, args.size, scale)?;
    still::write_png(&path, &frame)
}

fn main() -> ExitCode {
    // The tests of an installed package ask every program for this.
    if std::env::args().nth(1).as_deref() == Some("--version") {
        let line = concat!("fid-desktop ", env!("CARGO_PKG_VERSION"), "\n");
        return match std::io::Write::write_all(&mut std::io::stdout(), line.as_bytes()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::FAILURE,
        };
    }
    match parse(std::env::args().skip(1)).and_then(run) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e @ DesktopError::Usage(_)) => {
            eprintln!("{e}");
            ExitCode::from(2)
        }
        Err(e) => {
            eprintln!("fid-desktop: {e}");
            // A test of the package waits for the end, and nobody reads a message there.
            let is_test = std::env::args().any(|a| a == "--exit-after-first-frame");
            // Elsewhere a terminal or the journal of the session has the other errors.
            let has_no_console = cfg!(windows);
            match &e {
                _ if is_test => {}
                DesktopError::System(said) => _ = fid_desktop::system::show(said),
                other if has_no_console => _ = fid_desktop::system::show(&other.to_string()),
                _ => {}
            }
            ExitCode::FAILURE
        }
    }
}
