//! Sensor and probe capability packages (`HAL.IDL.SENS` and `HAL.IDL.CNC`).
//!
//! - [`stream`]: the shared streaming template every sensor package is built with, the
//!   vendor-extension rule and the `Stream-common@1` conformance profile
//!   (`HAL.IDL.SENS.STREAM`).
//! - [`linescan`]: the `LineScan@1` package, its columnar profile batches and the
//!   `LineScan-core@1` conformance profile (`HAL.IDL.SENS.LINE`).
//! - [`gauge`] and [`environment`]: the `Gauge@1` and `Environment@1` packages, their
//!   readings and the `Gauge-core@1` and `Environment-core@1` conformance profiles, with
//!   [`reading`], the error type and reading batches they share (`HAL.IDL.SENS.GAUENV`).
//! - [`rotary`]: read-only axis angle reports (`HAL.IDL.CNC.ROT`).
//! - [`tactile`]: probe tip selection, touch points and scans (`HAL.IDL.CNC.TACT`).

pub mod environment;
pub mod gauge;
pub mod linescan;
pub mod reading;
pub mod rotary;
pub mod stream;
pub mod tactile;
