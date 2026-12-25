//! Clean-room **I++ DME v1.4+** CMM protocol bridge, mandatory **`H1`** cryptographic human
//! motion gate, analytical [`VirtualCmm`] simulator, and replayable `fid-pkg` Result Package
//! exporter (Wave 8.1, `layer: services`).
//!
//! # Safety & Metrology Invariants (`CONSTITUTION H1`, `C1`, `C6`, `D-049`)
//! - **Human motion gate (`H1`):** Every physical CMM motion or probing command (`Home`,
//!   `ChangeTool`, `GoTo`, `PtMeas`, `ScanOnCircle`, `ScanOnLine`) MUST carry a single-use
//!   cryptographic [`MotionGateToken`] bound to `(session_id, command_tag, command_digest,
//!   envelope_digest, operator_id)`. Unauthorized, tampered, or replayed motion fails closed.
//! - **Deterministic collision & envelope interlock:** Every straight-line trajectory (`GoTo`,
//!   approach, touch, retract, circular/linear scan) is verified against the machine working
//!   envelope and all keep-out fixture [`CollisionZone`] AABBs before axis movement.
//! - **Validated `fid-hal-idl` probes & `fid-pkg` replay:** Every tactile measurement emits a
//!   `ProbePoint` validated through `HAL.IDL.CNC.TACT`, selects styli strictly via
//!   `fid_hal_idl::caps::tactile::select_tip`, and exports a byte-exact `D0` `fid-pkg` Result
//!   Package verified by `fid_pkg::reader::PackageReader`.

pub mod cmm;
pub mod error;
pub mod gate;
pub mod package;
pub mod wire;

use fid_types::{Determinism, SideEffect};

pub use cmm::{ControllerProps, SessionState, TranscriptEntry, VirtualCmm, VirtualCmmConfig, TRANSCRIPT_DIGEST_TAG};
pub use error::IppError;
pub use gate::{
    segment_intersects_aabb, CollisionZone, MachineEnvelope, MotionGateAuthority, MotionGateToken, ENVELOPE_DIGEST_TAG,
    MAX_COLLISION_ZONES, MOTION_GATE_MAC_TAG,
};
pub use package::{export_session_package, ExportMetadata};
pub use wire::{
    parse_command_line, CoordSystem, IppCommand, IppResponse, PropKey, TaggedCommand, COMMAND_DIGEST_TAG,
    MAX_ARG_STRING_BYTES, MAX_LINE_BYTES, MAX_SCAN_POINTS,
};

/// Determinism class of virtual CMM simulation and package export (D0).
pub const IPP_DETERMINISM: Determinism = Determinism::D0;
/// Side-effect class of physical CMM motion commands (`M1`, governed by `H1` human motion gate).
pub const IPP_MOTION_SIDE_EFFECT: SideEffect = SideEffect::M1;
