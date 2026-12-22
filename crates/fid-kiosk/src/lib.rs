//! The kiosk an operator uses at a station, without its window (spec node `VIZ.KIOSK`): what is on
//! the screen and what a touch may do. The host that draws it, plays its sounds and owns the
//! project session lives in the desktop app.
//!
//! - [`progpick`]: the released programs of the station, and the part serial.
//! - [`form`]: one operator step as fields a person fills in.
//! - [`host`]: which screen is shown, which controls it has, and nothing else gets through.
//! - [`status`]: the one big status of a cycle.
//! - [`cycle`]: "part 3 of 8", the end of a cycle, and a failure that waits for a supervisor.
//! - [`size`]: millimetres on the real display.
//!
//! The kiosk decides nothing about a part and holds no authority. The bus judges every command
//! the host sends; the allow-list here only keeps the screen honest.
//!
//! Everything is D0: no clock, no randomness, no toolkit state.

pub mod cycle;
pub mod form;
pub mod host;
pub mod progpick;
pub mod size;
pub mod status;
