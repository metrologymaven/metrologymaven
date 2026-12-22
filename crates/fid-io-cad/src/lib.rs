//! CAD import commands. Today one: `import.cad_step@1` (spec node `IO.CAD.STEP.CMD`).
//!
//! [`step::prepare`] reads a STEP file through the import skeleton of `IO.REG.ENV` and returns
//! what a commit needs: the events of the element tree, the encoded bodies, the bytes of the file
//! and the answer. It changes nothing; the caller (the composition root) stores the objects and
//! commits.

pub mod step;

pub use step::{command_defs, prepare, StepImport};
