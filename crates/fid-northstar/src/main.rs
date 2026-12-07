//! CLI entrypoint for `fid-northstar` (`PLAT.HW.SUITE.NSTAR`, D-056).
//!
//! Subcommands:
//! - `fid-northstar run [--repo-root DIR] [--targets FILE] [--baseline FILE] [--out DIR] [--json]`
//! - `fid-northstar check [--repo-root DIR] [--targets FILE] [--baseline FILE] [--out DIR] [--json]`
//! - `fid-northstar ratchet [--repo-root DIR] [--targets FILE] --baseline FILE [--out DIR] [--json]`

use std::env;
use std::path::PathBuf;
use std::process::ExitCode;

use fid_northstar::targets::{ranked_moonshot_gaps, scoreboard_to_canonical_json, NorthStarError, Scoreboard};
use fid_northstar::{run_and_ratchet, run_and_write};

const USAGE: &str = "\
usage: fid-northstar <run|check|ratchet> [options]

Options:
  --repo-root <dir>     Repository root directory (default: .)
  --targets <file>      Targets TOML file (default: <repo-root>/benchmarks/targets.toml)
  --baseline <file>     Ratcheted baseline JSON (default: <repo-root>/benchmarks/baseline.json)
  --out <dir>           Output directory for scoreboard.json and SCOREBOARD.md (default: <repo-root>/benchmarks)
  --json                Print canonical scoreboard JSON to stdout
";

fn main() -> ExitCode {
    match dispatch(env::args().skip(1).collect()) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("{err}");
            ExitCode::from(2)
        }
    }
}

fn dispatch(args: Vec<String>) -> Result<ExitCode, NorthStarError> {
    let Some(cmd) = args.first().map(String::as_str) else {
        eprint!("{USAGE}");
        return Ok(ExitCode::from(2));
    };
    if cmd == "-h" || cmd == "--help" {
        print!("{USAGE}");
        return Ok(ExitCode::SUCCESS);
    }

    let mut repo_root = PathBuf::from(".");
    let mut targets: Option<PathBuf> = None;
    let mut baseline: Option<PathBuf> = None;
    let mut out_dir: Option<PathBuf> = None;
    let mut json_out = false;

    let mut i = 1usize;
    while i < args.len() {
        match args[i].as_str() {
            "--repo-root" => {
                i += 1;
                repo_root = PathBuf::from(req_arg(&args, i, "--repo-root")?);
            }
            "--targets" => {
                i += 1;
                targets = Some(PathBuf::from(req_arg(&args, i, "--targets")?));
            }
            "--baseline" => {
                i += 1;
                baseline = Some(PathBuf::from(req_arg(&args, i, "--baseline")?));
            }
            "--out" => {
                i += 1;
                out_dir = Some(PathBuf::from(req_arg(&args, i, "--out")?));
            }
            "--json" => json_out = true,
            other => {
                return Err(NorthStarError::new("NS-CONFIG", format!("unknown option '{other}'; run with --help")));
            }
        }
        i += 1;
    }

    let targets_path = targets.unwrap_or_else(|| repo_root.join("benchmarks").join("targets.toml"));
    let explicit_baseline = baseline.is_some();
    let baseline_path = baseline.unwrap_or_else(|| repo_root.join("benchmarks").join("baseline.json"));
    let out_path = out_dir.unwrap_or_else(|| repo_root.join("benchmarks"));

    match cmd {
        "run" => {
            let bl_opt = if explicit_baseline || baseline_path.exists() { Some(baseline_path.as_path()) } else { None };
            let board = run_and_write(&repo_root, &targets_path, bl_opt, &out_path)?;
            emit_summary(&board, json_out)?;
            Ok(ExitCode::SUCCESS)
        }
        "check" => {
            let board = run_and_write(&repo_root, &targets_path, Some(&baseline_path), &out_path)?;
            emit_summary(&board, json_out)?;
            if !board.ci_failures.is_empty() {
                eprintln!(
                    "NS-FLOOR-FAIL: {} CI-gated floor violation(s): {}",
                    board.ci_failures.len(),
                    board.ci_failures.join(", ")
                );
                return Ok(ExitCode::from(1));
            }
            Ok(ExitCode::SUCCESS)
        }
        "ratchet" => {
            let (board, tightened) = run_and_ratchet(&repo_root, &targets_path, &baseline_path, &out_path)?;
            emit_summary(&board, json_out)?;
            if !json_out {
                println!("Ratcheted {} metric floor(s).", tightened.len());
                for item in tightened {
                    println!("  tightened: {item}");
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        other => Err(NorthStarError::new(
            "NS-CONFIG",
            format!("unknown subcommand '{other}'; expected run, check, or ratchet"),
        )),
    }
}

fn emit_summary(board: &Scoreboard, json_out: bool) -> Result<(), NorthStarError> {
    if json_out {
        let bytes = scoreboard_to_canonical_json(board)?;
        let s = String::from_utf8(bytes)
            .map_err(|e| NorthStarError::new("NS-IO", format!("non-UTF-8 scoreboard JSON: {e}")))?;
        println!("{s}");
        return Ok(());
    }
    println!(
        "fid-northstar: {}/{} floors met, {}/{} moonshots met, {} CI failures (digest {})",
        board.floors_met,
        board.metrics.len(),
        board.moonshots_met,
        board.metrics.len(),
        board.ci_failures.len(),
        board.digest
    );
    let gaps = ranked_moonshot_gaps(board);
    if !gaps.is_empty() {
        println!("Top Moonshot gaps for autonomous optimization:");
        for (idx, g) in gaps.iter().take(5).enumerate() {
            println!(
                "  {}. [{}] {} = {} {} (floor {}, moonshot {}, gap {:.1}%)",
                idx + 1,
                g.pillar,
                g.id,
                g.value,
                g.unit,
                g.effective_floor,
                g.moonshot,
                g.moonshot_gap_pct
            );
        }
    }
    Ok(())
}

fn req_arg<'a>(args: &'a [String], i: usize, flag: &str) -> Result<&'a str, NorthStarError> {
    args.get(i).map(String::as_str).ok_or_else(|| NorthStarError::new("NS-CONFIG", format!("missing value for {flag}")))
}
