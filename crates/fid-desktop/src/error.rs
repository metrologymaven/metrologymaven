//! Typed errors of the desktop application.
use std::fmt;

/// Why the application could not start, read its project or draw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DesktopError {
    /// A bundled font could not be read.
    Font(String),
    /// A window or image size that cannot be drawn.
    Size { width: u32, height: u32 },
    /// The project could not be opened: the bus or storage code and its detail.
    Open { code: String, detail: String },
    /// A shell panel, token or accessibility-tree error.
    Shell(String),
    /// The 3D view could not be drawn.
    Render(String),
    /// The scene itself cannot be drawn, on any device: too large, or not finite.
    Scene(String),
    /// The OS window or its surface failed.
    Window(String),
    /// The system lacks something that the window needs: a whole sentence for the person.
    System(String),
    /// A file could not be written.
    Io(String),
    /// Wrong command-line arguments.
    Usage(String),
}

impl DesktopError {
    /// Stable machine-readable code.
    pub fn code(&self) -> &str {
        match self {
            Self::Font(_) => "font",
            Self::Size { .. } => "size",
            Self::Open { code, .. } => code,
            Self::Shell(_) => "shell",
            Self::Render(_) => "render",
            Self::Scene(_) => "scene",
            Self::Window(_) => "window",
            Self::System(_) => "system",
            Self::Io(_) => "io",
            Self::Usage(_) => "usage",
        }
    }
}

impl fmt::Display for DesktopError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            // Storage errors begin with their code already.
            Self::Open { code, detail } if detail.starts_with(&format!("{code}:")) => f.write_str(detail),
            Self::Open { code, detail } => write!(f, "{code}: {detail}"),
            Self::System(said) => f.write_str(said),
            Self::Size { width, height } => write!(f, "size: {width}x{height} cannot be drawn"),
            Self::Font(d)
            | Self::Shell(d)
            | Self::Render(d)
            | Self::Scene(d)
            | Self::Window(d)
            | Self::Io(d)
            | Self::Usage(d) => {
                write!(f, "{}: {d}", self.code())
            }
        }
    }
}

impl std::error::Error for DesktopError {}

impl From<fid_shell::ShellError> for DesktopError {
    fn from(e: fid_shell::ShellError) -> Self {
        Self::Shell(e.to_string())
    }
}
impl From<fid_shell::DockError> for DesktopError {
    fn from(e: fid_shell::DockError) -> Self {
        Self::Shell(e.to_string())
    }
}
impl From<fid_shell::AxTreeError> for DesktopError {
    fn from(e: fid_shell::AxTreeError) -> Self {
        Self::Shell(e.to_string())
    }
}
