//! Typed desktop host errors and exit codes (`D-070`, CONSTITUTION §8: zero panics).

#![forbid(unsafe_code)]

use std::fmt;

/// Typed failure returned by `fid-desktop-host` operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DesktopError {
    /// Invalid CLI arguments or REPL command syntax (exit code 2).
    Usage(String),
    /// Bounded filesystem or stream I/O failure (exit code 2).
    Io(String),
    /// Geometry import failure (STL, OBJ, PLY, LAS, E57, STEP, glTF/GLB, OFF) (exit code 2).
    Import(String),
    /// Deterministic metrology kernel failure (fit, DRF, GD&T) (exit code 2).
    Metrology(String),
    /// Presentation viewport or PNG encoding failure (exit code 2).
    Render(String),
    /// `fid-shell` state or headless export failure (exit code 2).
    Shell(String),
    /// Native OS window creation or presentation failure (exit code 2).
    Window(String),
    /// Capture policy refusal (`fid-capture` fail-closed) or screenshot write failure (exit code 2).
    Capture(String),
    /// Result Package build or offline verification failure (exit code 1).
    Package(String),
}

impl DesktopError {
    /// Stable machine-readable error code for JSON envelopes.
    pub const fn code(&self) -> &'static str {
        match self {
            DesktopError::Usage(_) => "desktop.usage",
            DesktopError::Io(_) => "desktop.io",
            DesktopError::Import(_) => "desktop.import",
            DesktopError::Metrology(_) => "desktop.metrology",
            DesktopError::Render(_) => "desktop.render",
            DesktopError::Shell(_) => "desktop.shell",
            DesktopError::Window(_) => "desktop.window",
            DesktopError::Capture(_) => "desktop.capture",
            DesktopError::Package(_) => "desktop.package",
        }
    }

    /// Process exit code matching `fid-cli` conventions (`1` = verification/conformance fail, `2` = usage/io/input).
    pub const fn exit_code(&self) -> u8 {
        match self {
            DesktopError::Package(_) => 1,
            DesktopError::Usage(_)
            | DesktopError::Io(_)
            | DesktopError::Import(_)
            | DesktopError::Metrology(_)
            | DesktopError::Render(_)
            | DesktopError::Shell(_)
            | DesktopError::Window(_)
            | DesktopError::Capture(_) => 2,
        }
    }
}

impl fmt::Display for DesktopError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let msg = match self {
            DesktopError::Usage(s)
            | DesktopError::Io(s)
            | DesktopError::Import(s)
            | DesktopError::Metrology(s)
            | DesktopError::Render(s)
            | DesktopError::Shell(s)
            | DesktopError::Window(s)
            | DesktopError::Capture(s)
            | DesktopError::Package(s) => s,
        };
        write!(f, "{}: {}", self.code(), msg)
    }
}

impl std::error::Error for DesktopError {}

impl From<std::io::Error> for DesktopError {
    fn from(e: std::io::Error) -> Self {
        DesktopError::Io(e.to_string())
    }
}

impl From<fid_shell::ShellError> for DesktopError {
    fn from(e: fid_shell::ShellError) -> Self {
        DesktopError::Shell(e.to_string())
    }
}
