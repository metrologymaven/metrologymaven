//! Sections of Metrology Maven (spec node `SCAN.SECT`). Pure Rust, `f64` metres and radians,
//! no I/O, no `unsafe`; kernel layer, KNP-1 (no FMA, trigonometry and norms only through
//! `fid-num`, no std `HashMap` or `HashSet`, NaN is an error).
//!
//! Implemented leaves: `SCAN.SECT.DEF` (the [`SectionDef`] type, its validation, its expansion
//! into an ordered list of cutting planes and its canonical digest, see [`def`]);
//! `SCAN.SECT.SLICE` (cloud slabs and their 2D frames, see [`slice`]); the mesh and cloud part of
//! `SCAN.SECT.CUT` and its stored element (see [`cut`]); `SCAN.SECT.WHISK` (section comparison,
//! see [`whisk`]).

mod bytes;
pub mod cad;
pub mod cut;
pub mod def;
pub mod slice;
mod vec3;
pub mod whisk;

pub use def::{
    canonical_json, digest, expand, validate, ElementRef, ElementResolver, FrameId, FromElement, ModelResolver,
    NoElements, Parallel, ParallelSpan, Plane, Radial, RadialSpan, Reason, ResolveError, Resolved, ResolvedGeometry,
    ResolverBuildError, SectError, SectionDef, SectionKind,
};
