//! Holistic zero-human North Star benchmark, perceptual visual readability oracle, prose/report
//! auditor, metrology truth verifier, and Floor-vs-Moonshot ratchet harness
//! (spec node `PLAT.HW.SUITE.NSTAR`, decision `D-056`).
//!
//! Pure safe Rust (`#![forbid(unsafe_code)]`, zero `unwrap`/`expect`/`panic`, `BTreeMap` only).
//! Tool-layer crate: links only non-`tool` crates (`LAYER-TOOL`) and reads `design/` and
//! repository documents as artifacts.

pub mod audit_ui;
pub mod p1_speed;
pub mod p2_visual;
pub mod p3_readability;
pub mod p4_ergonomics;
pub mod p5_truth;
pub mod p6_hygiene;
pub mod render3d;
pub mod targets;

use std::fs;
use std::path::Path;

use crate::targets::{
    baseline_to_canonical_json, evaluate_scoreboard, load_baseline_or_empty, load_baseline_strict, load_targets,
    ratchet_baseline, render_scoreboard_markdown, scoreboard_to_canonical_json, Baseline, NorthStarError, RawMetric,
    Scoreboard,
};

/// Executes all six measured zero-human pillars (P1–P6) against `repo_root`.
pub fn run_all_pillars(repo_root: &Path) -> Result<Vec<RawMetric>, NorthStarError> {
    let mut raw = Vec::new();
    raw.extend(p1_speed::run_p1_speed()?);
    raw.extend(p2_visual::run_p2_visual(repo_root)?);
    {
        let r3d = render3d::run_render3d_suite(repo_root)?;
        raw.extend(r3d.p1_metrics);
        raw.extend(r3d.p2_metrics);
    }
    raw.extend(p3_readability::run_p3_readability(repo_root)?);
    raw.extend(p4_ergonomics::run_p4_ergonomics(repo_root)?);
    raw.extend(p5_truth::run_p5_truth()?);
    raw.extend(p6_hygiene::run_p6_hygiene(repo_root)?);
    Ok(raw)
}

/// Runs all pillars, evaluates against `targets_path` + optional `baseline_path` (failing closed
/// when `baseline_path` is `Some` and unreadable/missing), and writes `scoreboard.json` and
/// `SCOREBOARD.md` into `out_dir`.
pub fn run_and_write(
    repo_root: &Path,
    targets_path: &Path,
    baseline_path: Option<&Path>,
    out_dir: &Path,
) -> Result<Scoreboard, NorthStarError> {
    let targets = load_targets(targets_path)?;
    let baseline = match baseline_path {
        Some(p) => load_baseline_strict(p)?,
        None => Baseline::default(),
    };
    let raw = run_all_pillars(repo_root)?;
    let board = evaluate_scoreboard(&targets, &raw, &baseline)?;

    fs::create_dir_all(out_dir)
        .map_err(|e| NorthStarError::new("NS-IO", format!("cannot create '{}': {e}", out_dir.display())))?;

    let json_bytes = scoreboard_to_canonical_json(&board)?;
    let md = render_scoreboard_markdown(&board);

    fs::write(out_dir.join("scoreboard.json"), &json_bytes)
        .map_err(|e| NorthStarError::new("NS-IO", format!("cannot write scoreboard.json: {e}")))?;
    fs::write(out_dir.join("SCOREBOARD.md"), md.as_bytes())
        .map_err(|e| NorthStarError::new("NS-IO", format!("cannot write SCOREBOARD.md: {e}")))?;

    Ok(board)
}

/// Evaluates all pillars and ratchets `baseline_path` monotonically when improved (creating the
/// file if it does not yet exist).
pub fn run_and_ratchet(
    repo_root: &Path,
    targets_path: &Path,
    baseline_path: &Path,
    out_dir: &Path,
) -> Result<(Scoreboard, Vec<String>), NorthStarError> {
    let targets = load_targets(targets_path)?;
    let current = load_baseline_or_empty(baseline_path)?;
    let raw = run_all_pillars(repo_root)?;
    let board = evaluate_scoreboard(&targets, &raw, &current)?;

    let (next_baseline, tightened) = ratchet_baseline(&targets, &board, &current)?;
    if let Some(parent) = baseline_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| NorthStarError::new("NS-IO", format!("cannot create '{}': {e}", parent.display())))?;
    }
    let baseline_json = baseline_to_canonical_json(&next_baseline)?;
    fs::write(baseline_path, baseline_json)
        .map_err(|e| NorthStarError::new("NS-IO", format!("cannot write '{}': {e}", baseline_path.display())))?;

    // Re-evaluate against the newly ratcheted baseline so written scoreboard matches.
    let updated_board = evaluate_scoreboard(&targets, &raw, &next_baseline)?;
    fs::create_dir_all(out_dir)
        .map_err(|e| NorthStarError::new("NS-IO", format!("cannot create '{}': {e}", out_dir.display())))?;
    fs::write(out_dir.join("scoreboard.json"), scoreboard_to_canonical_json(&updated_board)?)
        .map_err(|e| NorthStarError::new("NS-IO", format!("cannot write scoreboard.json: {e}")))?;
    fs::write(out_dir.join("SCOREBOARD.md"), render_scoreboard_markdown(&updated_board).as_bytes())
        .map_err(|e| NorthStarError::new("NS-IO", format!("cannot write SCOREBOARD.md: {e}")))?;

    Ok((updated_board, tightened))
}
