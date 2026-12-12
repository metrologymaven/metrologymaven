//! Pillar P6: Anti-Bloat & Workspace Hygiene Auditor (D-056, `PLAT.HW.SUITE.NSTAR`).
//!
//! Zero-`unsafe` workspace audit:
//! - Verifies every crate under `crates/*/Cargo.toml` (outside the single D-048 exception
//!   `fid-ctrl-acl`) inherits `[lints] workspace = true` (`unsafe_code = "forbid"`, no panics)
//! - Tracks active `deny.toml` advisory ignore count (D-044 retirement tracker: Floor 4 -> Moonshot 0)
//! - Reads process peak resident set size (`VmHWM`) safely from `/proc/self/status` on Linux

use std::fs;
use std::path::Path;

use fid_canon::digest_bytes;

use crate::targets::{read_bounded_utf8, round2, NorthStarError, RawMetric};

/// Single named workspace exception permitted to customise `[lints]` (decision D-048).
const LINT_EXCEPTION_CRATE: &str = "fid-ctrl-acl";

/// Runs Pillar P6 workspace hygiene and memory footprint checks.
pub fn run_p6_hygiene(repo_root: &Path) -> Result<Vec<RawMetric>, NorthStarError> {
    let mut metrics = Vec::new();

    // 1. Scan crates/*/Cargo.toml for `[lints] workspace = true` (bounded reads; fail closed if 0 scanned).
    let crates_dir = repo_root.join("crates");
    let entries = fs::read_dir(&crates_dir)
        .map_err(|e| NorthStarError::new("NS-IO", format!("cannot list '{}': {e}", crates_dir.display())))?;
    let mut scanned = 0usize;
    let mut missing_lints = Vec::new();
    for entry_res in entries {
        let entry = entry_res.map_err(|e| NorthStarError::new("NS-IO", format!("error reading crates dir: {e}")))?;
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let manifest = path.join("Cargo.toml");
        if !manifest.exists() {
            continue;
        }
        let crate_name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
        scanned += 1;
        if crate_name == LINT_EXCEPTION_CRATE {
            continue;
        }
        let text = read_bounded_utf8(&manifest, "Cargo.toml")?;
        let table: toml::Table = text.parse().map_err(|e| {
            NorthStarError::new("NS-CONFIG", format!("invalid Cargo.toml '{}': {e}", manifest.display()))
        })?;
        let has_ws_lints = table
            .get("lints")
            .and_then(toml::Value::as_table)
            .and_then(|t| t.get("workspace"))
            .and_then(toml::Value::as_bool)
            .unwrap_or(false);
        if !has_ws_lints {
            missing_lints.push(crate_name.to_owned());
        }
    }
    if scanned == 0 {
        return Err(NorthStarError::new(
            "NS-ANTI-GAME",
            format!("zero workspace crates found under '{}'", crates_dir.display()),
        ));
    }
    missing_lints.sort();
    metrics.push(RawMetric {
        id: "p6.hygiene.workspace_lint_gaps".to_owned(),
        value: missing_lints.len() as f64,
        unit: "count".to_owned(),
        digest: digest_bytes(format!("lints:{scanned}:{}", missing_lints.join(",")).as_bytes()).to_string(),
        detail: format!("{scanned} workspace crates audited ({} missing workspace lints)", missing_lints.len()),
    });

    // 2. Count active `deny.toml` [advisories].ignore entries (fail closed if [advisories] absent).
    let deny_path = repo_root.join("deny.toml");
    let deny_text = read_bounded_utf8(&deny_path, "deny.toml")?;
    let deny_table: toml::Table =
        deny_text.parse().map_err(|e| NorthStarError::new("NS-CONFIG", format!("cannot parse deny.toml: {e}")))?;
    let advisories = deny_table
        .get("advisories")
        .and_then(toml::Value::as_table)
        .ok_or_else(|| NorthStarError::new("NS-CONFIG", "deny.toml missing [advisories] table"))?;
    let ignore_count = advisories.get("ignore").and_then(toml::Value::as_array).map_or(0, Vec::len);
    metrics.push(RawMetric {
        id: "p6.hygiene.deny_advisory_ignores".to_owned(),
        value: ignore_count as f64,
        unit: "count".to_owned(),
        digest: digest_bytes(deny_text.as_bytes()).to_string(),
        detail: format!("{ignore_count} active ignore entries in deny.toml (target 0 after D-055 GPUI swap)"),
    });

    // 3. Safe process peak RSS (VmHWM in MiB via /proc/self/status on Linux; stretch/non-CI-gated).
    let (peak_mib, rss_note) = match read_peak_rss_mib() {
        Some(mib) => (mib, format!("process VmHWM={mib:.2} MiB after 100k-point suite")),
        None => (0.0, "VmHWM unavailable on non-Linux host (stretch metric)".to_owned()),
    };
    metrics.push(RawMetric {
        id: "p6.memory.peak_rss_mib".to_owned(),
        value: round2(peak_mib),
        unit: "MiB".to_owned(),
        digest: digest_bytes(format!("rss:{peak_mib:.2}").as_bytes()).to_string(),
        detail: rss_note,
    });

    Ok(metrics)
}

/// Reads process peak RSS (`VmHWM`) in MiB using safe file I/O (Linux `/proc/self/status`).
pub fn read_peak_rss_mib() -> Option<f64> {
    let text = fs::read_to_string("/proc/self/status").ok()?;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("VmHWM:") {
            let kb_str = rest.split_whitespace().next()?;
            let kb = kb_str.parse::<f64>().ok()?;
            if kb.is_finite() {
                return Some(kb / 1024.0);
            }
        }
    }
    None
}
