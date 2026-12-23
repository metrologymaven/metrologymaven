//! The numbers that a scan command uses for a parameter without an entry, in one place, so that a
//! window can show them.
use super::{args::Args, Result};

const ALL: &[(&str, &str, f64)] = &[
    ("cloud.estimate_normals", "rank_threshold", 1e-6),
    ("cloud.orient_normals", "k", 12.),
    ("cloud.subsample_curvature", "k", 16.),
    ("compare.surface_actual", "min_valid_normal_fraction", 0.95),
    ("compare.surface_cad", "min_valid_normal_fraction", 0.95),
    ("mesh.polygonize_cloud", "max_invalid_normal_fraction", 0.05),
    ("mesh.smooth", "iterations", 10.),
    ("mesh.smooth", "lambda", 0.5),
    ("mesh.smooth", "mu", -0.53),
];

/// What a command, by its name without a version, uses for a parameter without an entry.
pub fn default_number(command: &str, parameter: &str) -> Option<f64> {
    ALL.iter().find(|(c, p, _)| *c == command && *p == parameter).map(|(_, _, value)| *value)
}

impl Args<'_> {
    /// The number of a parameter, or what the command uses without one.
    pub fn num_or_default(&self, command: &str, k: &str) -> Result<f64> {
        self.num(k).or_else(|e| default_number(command, k).ok_or(e))
    }
}
