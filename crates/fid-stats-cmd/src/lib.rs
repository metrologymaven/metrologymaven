//! Statistical command adapters (RPT.STATS.SPC.LIM). The data-set reader supplies the
//! ordered observations. JSON and registry dependencies stay outside the statistics kernel.

pub mod analysis;
pub mod chart;
pub mod compare;
pub mod control;
pub mod dashboard;
mod dashboard_format;
pub mod dataset;
pub mod definition;
pub mod dispatch;
pub mod freeze;
pub mod invoke;
mod registry;
mod save;
pub mod stored;
pub mod view;

pub use fid_stats::COMPUTE_LIMITS;
pub use registry::command_defs;

/// Subcommand of `fid stats`.
pub const CLI_COMPUTE_LIMITS: &str = "compute-limits";
/// Exposed MCP tool.
pub const MCP_COMPUTE_LIMITS: &str = "stats_compute_limits";
