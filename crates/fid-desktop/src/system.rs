//! What a window needs from the system (REQ-VIZ.SHELL.DOCK.WINDOW-017). On Linux the windowing library
//! loads its system libraries while the program runs, and ends the program with a fault where one is
//! missing. So they are asked for before that, and a sentence says which one and how to install it.
use crate::DesktopError;

/// The window system to open on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    X11,
    Wayland,
    /// Of Windows or macOS, where there is one only.
    Own,
}

/// Finds the window system that a window can be opened on, as far as that can be told before. It is asked
/// once.
pub fn ready() -> Result<Screen, DesktopError> {
    static FOUND: std::sync::OnceLock<Result<Screen, DesktopError>> = std::sync::OnceLock::new();
    FOUND.get_or_init(find).clone()
}

fn find() -> Result<Screen, DesktopError> {
    #[cfg(target_os = "linux")]
    {
        let value = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
        let release = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
        let wayland = value("WAYLAND_SOCKET").is_some()
            || value("WAYLAND_DISPLAY").is_some_and(|name| linux::answers(&name, value("XDG_RUNTIME_DIR")));
        let x11 = value("DISPLAY").is_some();
        // A setting can be left over from a session that has ended, and then the other one is right.
        let mut said = None;
        for screen in [(Screen::Wayland, wayland), (Screen::X11, x11)].into_iter().filter(|s| s.1).map(|s| s.0) {
            let missing = linux::missing(screen, &linux::is_there);
            let lacks = if missing.is_empty() {
                if screen == Screen::X11 {
                    linux::check_server().err()
                } else {
                    None
                }
            } else {
                Some(DesktopError::System(linux::sentence(&missing, &release)))
            };
            match lacks {
                None => return Ok(screen),
                // A library that is missing can be installed; that the other one has no screen says less.
                Some(why) if said.is_none() || !missing.is_empty() => said = Some(why),
                Some(_) => {}
            }
        }
        Err(said.unwrap_or_else(|| no_screen("")))
    }
    #[cfg(not(target_os = "linux"))]
    Ok(Screen::Own)
}

/// There is no screen, or it does not answer.
pub(crate) fn no_screen(detail: &str) -> DesktopError {
    let mut said = "There is no screen here that the window could open on. Start the program from the desktop \
                    of this computer. With --headless FILE.png it writes a picture without a screen."
        .to_string();
    if !detail.is_empty() {
        said.push_str(&format!(" Details for support: {detail}"));
    }
    DesktopError::System(said)
}

/// Shows a folder in the program of the system for files. Returns whether one started.
pub(crate) fn show_folder(folder: &std::path::Path) -> bool {
    let program = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let quiet = std::process::Stdio::null;
    let mut run = std::process::Command::new(program);
    run.arg(folder).stdin(quiet()).stdout(quiet()).stderr(quiet()).spawn().is_ok()
}

/// Shows a message to a person who started the program from a menu and sees no terminal. A program of the
/// desktop does that, since this one cannot open a window; nobody waits for it. Returns whether one started.
pub fn show(message: &str) -> bool {
    use std::io::IsTerminal;
    if std::io::stderr().is_terminal() {
        return false;
    }
    let title = "Metrology Maven";
    // The text goes there in the environment, so that nothing in it is read as a command.
    let windows = "Add-Type -AssemblyName System.Windows.Forms; \
                   [void][System.Windows.Forms.MessageBox]::Show($env:FID_MESSAGE, 'Metrology Maven')";
    let mac = "display alert \"Metrology Maven\" message (system attribute \"FID_MESSAGE\")";
    let ways = if cfg!(windows) {
        vec![("powershell", vec!["-NoProfile", "-WindowStyle", "Hidden", "-Command", windows])]
    } else if cfg!(target_os = "macos") {
        vec![("osascript", vec!["-e", mac])]
    } else {
        vec![
            ("zenity", vec!["--error", "--no-markup", "--title", title, "--text", message]),
            ("kdialog", vec!["--title", title, "--error", message]),
            ("xmessage", vec!["-center", message]),
            ("notify-send", vec!["--urgency=critical", title, message]),
        ]
    };
    let quiet = std::process::Stdio::null;
    ways.into_iter().any(|(program, args)| {
        let mut run = std::process::Command::new(program);
        run.env("FID_MESSAGE", message).args(args).stdin(quiet()).stdout(quiet()).stderr(quiet()).spawn().is_ok()
    })
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{no_screen, DesktopError, Screen};
    use x11rb::protocol::xproto::ConnectionExt;

    /// Whether a Wayland session listens under this name.
    pub fn answers(name: &str, folder: Option<String>) -> bool {
        let path = match folder {
            _ if name.starts_with('/') => std::path::PathBuf::from(name),
            Some(folder) => std::path::Path::new(&folder).join(name),
            None => return false,
        };
        std::os::unix::net::UnixStream::connect(path).is_ok()
    }

    /// What the windowing library takes for granted in an X server; without one it ends the program.
    const EXTENSIONS: [&str; 3] = ["RANDR", "XInputExtension", "XKEYBOARD"];

    /// Whether the X server answers and can do what the window needs.
    pub fn check_server() -> Result<(), DesktopError> {
        let name = std::env::var("DISPLAY").unwrap_or_default();
        let Some(place) = place(&name) else { return Err(no_screen(&format!("DISPLAY is {name}"))) };
        // A server that was stopped, or whose tunnel is gone, takes the connection and never answers.
        let (tell, answer) = std::sync::mpsc::channel();
        let asking = std::thread::Builder::new().name("screen".into()).spawn(move || tell.send(ask(&place)));
        asking.map_err(|e| no_screen(&e.to_string()))?;
        answer.recv_timeout(PATIENCE).unwrap_or_else(|_| Err(no_screen(&format!("no answer from {name}"))))
    }

    /// How long the X server may take to answer.
    const PATIENCE: std::time::Duration = std::time::Duration::from_secs(10);

    /// The place of a screen as the library for it reads it. `unix:0` is the same as `:0`.
    fn place(name: &str) -> Option<String> {
        let name = name.strip_prefix("unix:").map_or_else(|| name.to_string(), |rest| format!(":{rest}"));
        // Its ports begin at 6000, and the library adds without a look at the largest one.
        let number = name.rsplit(':').next()?.split('.').next()?.parse::<u32>().ok()?;
        (name.contains(':') && number <= u32::from(u16::MAX) - 6000).then_some(name)
    }

    fn ask(place: &str) -> Result<(), DesktopError> {
        let (server, _) = x11rb::connect(Some(place)).map_err(|e| no_screen(&e.to_string()))?;
        let mut lacks = Vec::new();
        for name in EXTENSIONS {
            let asked = server.query_extension(name.as_bytes()).map_err(|e| no_screen(&e.to_string()))?;
            if !asked.reply().map_err(|e| no_screen(&e.to_string()))?.present {
                lacks.push(name);
            }
        }
        if lacks.is_empty() {
            return Ok(());
        }
        Err(DesktopError::System(format!(
            "The window of Metrology Maven cannot open, because the screen server lacks what it needs: {}. An \
             old server for remote screens can be the cause: use a newer one, or the screen of this computer.",
            lacks.join(", ")
        )))
    }

    /// A library and its package in Debian, Fedora and Arch and what is made from them.
    #[derive(Debug, PartialEq, Eq)]
    pub struct Library {
        pub file: &'static str,
        packages: [&'static str; 3],
        screens: &'static [Screen],
    }
    use Screen::{Wayland, X11};
    const LIBRARIES: &[Library] = &[
        Library { file: "libX11.so.6", packages: ["libx11-6", "libX11", "libx11"], screens: &[X11] },
        Library { file: "libX11-xcb.so.1", packages: ["libx11-xcb1", "libX11-xcb", "libx11"], screens: &[X11] },
        Library { file: "libXcursor.so.1", packages: ["libxcursor1", "libXcursor", "libxcursor"], screens: &[X11] },
        Library { file: "libXi.so.6", packages: ["libxi6", "libXi", "libxi"], screens: &[X11] },
        Library {
            file: "libxkbcommon-x11.so.0",
            packages: ["libxkbcommon-x11-0", "libxkbcommon-x11", "libxkbcommon-x11"],
            screens: &[X11],
        },
        Library {
            file: "libxkbcommon.so.0",
            packages: ["libxkbcommon0", "libxkbcommon", "libxkbcommon"],
            screens: &[X11, Wayland],
        },
        Library {
            file: "libwayland-client.so.0",
            packages: ["libwayland-client0", "libwayland-client", "wayland"],
            screens: &[Wayland],
        },
    ];

    /// Asks the crates that load a library, so the answer is the one that they will get.
    pub fn is_there(file: &str) -> bool {
        match file {
            "libX11.so.6" => x11_dl::xlib::Xlib::open().is_ok(),
            "libX11-xcb.so.1" => x11_dl::xlib_xcb::Xlib_xcb::open().is_ok(),
            "libXcursor.so.1" => x11_dl::xcursor::Xcursor::open().is_ok(),
            "libXi.so.6" => x11_dl::xinput2::XInput2::open().is_ok(),
            "libxkbcommon-x11.so.0" => xkbcommon_dl::x11::xkbcommon_x11_option().is_some(),
            "libxkbcommon.so.0" => {
                xkbcommon_dl::xkbcommon_option().is_some() && xkbcommon_dl::xkbcommon_compose_option().is_some()
            }
            "libwayland-client.so.0" => wayland_sys::client::is_lib_available(),
            _ => true,
        }
    }

    pub fn missing(screen: Screen, is_there: &dyn Fn(&str) -> bool) -> Vec<&'static Library> {
        LIBRARIES.iter().filter(|l| l.screens.contains(&screen) && !is_there(l.file)).collect()
    }

    /// `release` is the text of `/etc/os-release`.
    pub fn sentence(missing: &[&Library], release: &str) -> String {
        let files = missing.iter().map(|l| l.file).collect::<Vec<_>>().join(", ");
        let what = if missing.len() == 1 { "a system library is" } else { "system libraries are" };
        let value = |key: &str| {
            let line = release.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('='));
            line.unwrap_or_default().trim_matches('"').to_string()
        };
        let family = format!("{} {}", value("ID"), value("ID_LIKE"));
        let is = |names: &[&str]| family.split_whitespace().any(|word| names.contains(&word));
        let known = if is(&["debian", "ubuntu"]) {
            Some((0, "sudo apt install --reinstall"))
        } else if is(&["fedora", "rhel"]) {
            Some((1, "sudo dnf install"))
        } else if is(&["arch"]) {
            Some((2, "sudo pacman -S"))
        } else {
            None
        };
        let how = match known {
            Some((which, command)) => {
                let mut packages: Vec<_> = missing.iter().filter_map(|l| l.packages.get(which).copied()).collect();
                packages.dedup();
                let packages = packages.join(" ");
                // A library that is there and does not load has to be fetched again. The other two
                // commands do that anyway.
                let again = if which == 1 {
                    format!(", or if that changes nothing: sudo dnf reinstall {packages}")
                } else {
                    String::new()
                };
                format!("Install with: {command} {packages}{again}")
            }
            None => "Install with the package manager of this computer, or ask its administrator to.".into(),
        };
        format!("The window of Metrology Maven cannot open, because {what} missing or too old: {files}. {how}")
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_screen_can_be_named_in_several_ways() {
            let same = [(":0", ":0"), ("unix:0", ":0"), ("unix:1.0", ":1.0"), ("host:10.0", "host:10.0")];
            for (name, is) in same {
                assert_eq!(place(name).as_deref(), Some(is));
            }
            for name in ["", "0", "nothing", ":", ":x", ":59536", "host:"] {
                assert_eq!(place(name), None, "{name}");
            }
        }

        #[test]
        fn what_is_missing_is_named_with_the_command_that_installs_it() {
            let without = |gone: &'static [&'static str]| move |file: &str| !gone.contains(&file);
            let one = missing(X11, &without(&["libxkbcommon-x11.so.0", "libwayland-client.so.0"]));
            assert_eq!(
                sentence(&one, "NAME=\"Ubuntu\"\nID=ubuntu\nID_LIKE=debian\n"),
                "The window of Metrology Maven cannot open, because a system library is missing or too old: \
                 libxkbcommon-x11.so.0. Install with: sudo apt install --reinstall libxkbcommon-x11-0"
            );
            let two = missing(X11, &without(&["libX11.so.6", "libX11-xcb.so.1"]));
            assert!(sentence(&two, "ID=\"rocky\"\nID_LIKE=\"rhel centos fedora\"")
                .ends_with("Install with: sudo dnf install libX11 libX11-xcb, or if that changes nothing: sudo dnf reinstall libX11 libX11-xcb"));
            assert!(sentence(&two, "ID=manjaro\nID_LIKE=arch").ends_with("sudo pacman -S libx11"));
            assert!(sentence(&two, "").ends_with("or ask its administrator to."));
            let files: Vec<_> = missing(Wayland, &|_| false).iter().map(|l| l.file).collect();
            assert_eq!(files, ["libxkbcommon.so.0", "libwayland-client.so.0"]);
            assert!(missing(X11, &|_| true).is_empty());
        }
    }
}
