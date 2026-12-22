//! Datum reference frames (spec node `GDT.DRF`). Today it holds [`build`] (`GDT.DRF.BUILD`):
//! assembling a DRF from one to three simulated datums and its degree-of-freedom bookkeeping,
//! [`plane_sim`], the measured planar path of the same leaf (certified tangential planes from
//! measured points, in precedence order), and [`cyl_sim`], the measured path with planar and
//! cylindrical datum features (certified minimum circumscribed cylinders and, for a bore, the largest
//! inscribed ones of [`bore_sim`]), and
//! [`targets`], the datum target coverage check (`GDT.DRF.COMMON.COVER`).

pub mod bore_sim;
pub mod build;
pub mod check;
pub mod cyl_sim;
pub mod nominal;
pub mod plane_sim;
pub mod targets;
