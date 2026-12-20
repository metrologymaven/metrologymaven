//! Error and status agreement over corresponding points of the same query.
use crate::{Error, PreviewField, Result};
use fid_scan_cmp::{DevParams, DevStatus, DeviationField};
use serde::Serialize;

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Tolerance {
    pub absolute_m: f64,
    pub relative: f64,
}
impl Default for Tolerance {
    fn default() -> Self {
        Self { absolute_m: 1e-6, relative: 0.01 }
    }
}
#[derive(Debug, Clone, Serialize)]
pub struct Check {
    pub tolerance: Tolerance,
    pub common_valid: usize,
    pub within_tolerance: f64,
    pub status_agreement: f64,
    pub worst_index: Option<usize>,
    pub worst_m: f64,
    pub failures: Vec<usize>,
}
impl Check {
    pub fn passed(&self) -> bool {
        self.common_valid > 0 && self.failures.is_empty()
    }
}
pub fn cross_check(cpu: &DeviationField, gpu: &PreviewField, tol: Tolerance) -> Result<Check> {
    let p = cpu.provenance();
    if cpu.len() != gpu.values().len()
        || cpu.is_empty()
        || p.actual_digest != gpu.actual_digest()
        || p.nominal_digest != gpu.nominal_digest()
        || DevParams::of(p) != gpu.params()
        || ![tol.absolute_m, tol.relative].into_iter().all(|v| v.is_finite() && v >= 0.)
    {
        return Err(Error::InvalidInput);
    }
    let (mut common, mut met, mut agreed) = (0usize, 0usize, 0usize);
    let (mut worst_index, mut worst_m) = (None, 0.);
    let mut failures = Vec::new();
    for (i, (&a, &b)) in cpu.statuses().iter().zip(gpu.status()).enumerate() {
        if a != b {
            failures.push(i);
            continue;
        }
        agreed += 1;
        if a != DevStatus::Valid {
            continue;
        }
        common += 1;
        let actual = cpu.values()[i];
        let d = (actual - f64::from(gpu.values()[i])).abs();
        if worst_index.is_none() || d > worst_m {
            worst_m = d;
            worst_index = Some(i);
        }
        if d <= tol.absolute_m.max(tol.relative * actual.abs()) {
            met += 1;
        } else {
            failures.push(i);
        }
    }
    Ok(Check {
        tolerance: tol,
        common_valid: common,
        within_tolerance: met as f64 / common.max(1) as f64,
        status_agreement: agreed as f64 / cpu.len() as f64,
        worst_index,
        worst_m,
        failures,
    })
}
