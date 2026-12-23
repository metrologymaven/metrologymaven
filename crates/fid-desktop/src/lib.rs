//! The Metrology Maven desktop application (spec nodes `VIZ.SHELL.DOCK.PAINT` and
//! `VIZ.SHELL.DOCK.WINDOW`, decision D-068).
//!
//! - [`paint`]: lays out and draws the toolkit-neutral panels of `fid-shell`. The OS window and
//!   the headless image use the same code, so a tested frame is the shown frame.
//! - [`session`]: one open project, reached only through its bus: panels, scene, camera, input.
//! - [`dialog`]: the command palette and the argument forms over the window.
//! - [`details`]: the selected element and the provenance of the project.
//! - [`pointer`]: what the mouse does to the panels, the dialogs and the view.
//! - [`still`]: one frame as an image, with no window; [`window`] and [`present`]: the OS window.
//! - [`a11y`]: the accessibility tree for the platform.
//! - [`view3d`]: the 3D view, drawn again only when what it shows changes.

#![forbid(unsafe_code)]

pub mod a11y;
pub mod chooser;
pub mod details;
pub mod dialog;
pub mod error;
pub mod files;
pub mod findings;
mod fits;
mod guide;
pub mod input;
mod kept;
mod names;
mod notice;
pub mod paint;
mod place;
pub mod plain;
pub mod pointer;
pub mod present;
mod refusal;
pub mod remove;
mod scale;
pub mod session;
pub mod start;
pub mod still;
pub mod system;
mod triad;
pub mod view3d;
pub mod window;
mod worker;
mod worst;

pub use error::DesktopError;
pub use session::Session;
