//! Material thickness to the nominal opposite side, definition `thk.material.v1` (spec node
//! `SCAN.THK.MAT`).
//!
//! The deviation `d` of a measured point from the nominal faces of the other side is computed by the
//! SCAN.CMP.DEV primitive. The point lies on the material side of those faces, where `d` is negative,
//! so the thickness is `-d`. A point without a deviation, with `-d` below zero or with `-d` above the
//! maximum thickness is `NO_MATCH`.

use crate::field::ThicknessFieldBuilder;
use crate::ThkError;
use fid_scan_cmp::{DevStatus, DeviationField};

/// Turns a deviation field into thickness.
pub fn material_thickness(
    deviation: &DeviationField,
    max_thickness: f64,
    out: &mut ThicknessFieldBuilder,
) -> Result<(), ThkError> {
    if !(max_thickness.is_finite() && max_thickness > 0.0) {
        return Err(ThkError::BadParameter("max_thickness"));
    }
    for i in 0..deviation.len() {
        match (deviation.status(i), deviation.value(i)) {
            (_, Some(d)) if d <= 0.0 && 0.0 - d <= max_thickness => out.valid(i, 0.0 - d)?,
            (Some(DevStatus::Excluded), _) => out.excluded(i)?,
            _ => out.no_match(i)?,
        }
    }
    Ok(())
}
