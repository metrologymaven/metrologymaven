//! `fid-view`: view state and transient camera navigation for Metrology Maven (spec node
//! `VIZ.VIEW`).
//!
//! - [`state`] (spec leaf `VIZ.VIEW.STATE`): the single serialisable description of what a
//!   viewport shows, with validation, its RFC 8785 canonical form and its SHA-256 digest.
//! - [`nav`] (spec leaf `VIZ.VIEW.CAMERA.NAV`): transient camera navigation (`CameraController`),
//!   standard orientations relative to the active `GEO.FRAME` frame, deterministic f64 fit-to-view,
//!   reduced-motion transitions and keyboard palette bindings.
//!
//! The crate is side-effect class R0 and determinism class D0 for end cameras: no I/O, no clock,
//! no randomness, no hash maps. Nothing here panics (CONSTITUTION §8).

//! - [`camera`] (spec leaf `VIZ.VIEW.CAMERA.SET`): `view.set_camera@1` (W2) and
//!   `view.fly_to@1` (R1) registry commands, proposal tag for agent principals, Activity Log
//!   records and exact replay.

pub mod camera;
pub mod clip;
#[cfg(not(target_arch = "wasm32"))]
pub mod edit;
pub mod hilite;
#[cfg(not(target_arch = "wasm32"))]
pub mod interaction;
pub mod multi;
pub mod named;
pub mod nav;
pub mod transp;
pub mod visib;
pub use fid_view_state::{draw, state};
