//! What a window needs from the system (REQ-VIZ.SHELL.DOCK.WINDOW-017). On Linux the windowing library
//! loads its system libraries while the program runs, and ends the program with a fault where one is
//! missing. So they are asked for before that, and a sentence says which one and how to install it.
use crate::DesktopError;

/// Whether a window can be opened here, as far as that can be told before.
pub fn ready() -> Result<(), DesktopError> {
    #[cfg(target_os = "linux")]
    {
        let set = |name: &str| std::env::var(name).is_ok_and(|v| !v.is_empty());
        // The windowing library decides in the same order.
        let screen = if set("WAYLAND_DISPLAY") || set("WAYLAND_SOCKET") {
            linux::Screen::Wayland
        } else if set("DISPLAY") {
            linux::Screen::X11
        } else {
            return Err(no_screen(""));
        };
        let release = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
        let missing = linux::missing(screen, &linux::is_there);
        if !missing.is_empty() {
            return Err(DesktopError::System(linux::sentence(&missing, &release)));
        }
    }
    Ok(())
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

/// Shows a message to a person who started the program from a menu and sees no terminal. A program of the
/// desktop does that, since this one cannot open a window. Returns whether one did.
pub fn show(message: &str) -> bool {
    use std::io::IsTerminal;
    if !cfg!(target_os = "linux") || std::io::stderr().is_terminal() {
        return false;
    }
    let title = "Metrology Maven";
    let ways = [
        ("zenity", vec!["--error", "--no-markup", "--title", title, "--text", message]),
        ("kdialog", vec!["--title", title, "--error", message]),
        ("xmessage", vec!["-center", message]),
        ("notify-send", vec!["--urgency=critical", title, message]),
    ];
    let quiet = std::process::Stdio::null;
    ways.into_iter().any(|(program, args)| {
        let mut run = std::process::Command::new(program);
        run.args(args).stdin(quiet()).stdout(quiet()).stderr(quiet()).status().is_ok_and(|s| s.success())
    })
}

#[cfg(target_os = "linux")]
mod linux {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Screen {
        X11,
        Wayland,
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
            Some((0, "sudo apt install"))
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
                format!("Install with: {command} {}", packages.join(" "))
            }
            None => "Install with the package manager of this computer, or ask its administrator to.".into(),
        };
        format!("The window of Metrology Maven cannot open, because {what} missing: {files}. {how}")
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn what_is_missing_is_named_with_the_command_that_installs_it() {
            let without = |gone: &'static [&'static str]| move |file: &str| !gone.contains(&file);
            let one = missing(X11, &without(&["libxkbcommon-x11.so.0", "libwayland-client.so.0"]));
            assert_eq!(
                sentence(&one, "NAME=\"Ubuntu\"\nID=ubuntu\nID_LIKE=debian\n"),
                "The window of Metrology Maven cannot open, because a system library is missing: \
                 libxkbcommon-x11.so.0. Install with: sudo apt install libxkbcommon-x11-0"
            );
            let two = missing(X11, &without(&["libX11.so.6", "libX11-xcb.so.1"]));
            assert!(sentence(&two, "ID=\"rocky\"\nID_LIKE=\"rhel centos fedora\"")
                .ends_with("libX11.so.6, libX11-xcb.so.1. Install with: sudo dnf install libX11 libX11-xcb"));
            assert!(sentence(&two, "ID=manjaro\nID_LIKE=arch").ends_with("sudo pacman -S libx11"));
            assert!(sentence(&two, "").ends_with("or ask its administrator to."));
            let files: Vec<_> = missing(Wayland, &|_| false).iter().map(|l| l.file).collect();
            assert_eq!(files, ["libxkbcommon.so.0", "libwayland-client.so.0"]);
            assert!(missing(X11, &|_| true).is_empty());
        }
    }
}
