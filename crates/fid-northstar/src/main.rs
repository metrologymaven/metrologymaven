//! CLI entrypoint for `fid-northstar` (`PLAT.HW.SUITE.NSTAR`, D-056).
//!
//! Subcommands:
//! - `fid-northstar run [--repo-root DIR] [--targets FILE] [--baseline FILE] [--out DIR] [--json]`
//! - `fid-northstar check [--repo-root DIR] [--targets FILE] [--baseline FILE] [--out DIR] [--json]`
//! - `fid-northstar ratchet [--repo-root DIR] [--targets FILE] --baseline FILE [--out DIR] [--json]`
//! - `fid-northstar audit-ui <artifact-dir> [--out DIR] [--json] [--require-matrix]`

use std::env;
use std::path::PathBuf;
use std::process::ExitCode;

use fid_northstar::audit_ui::{audit_ui_and_write, audit_ui_report_to_canonical_json, AuditUiOptions, AuditUiReport};
use fid_northstar::targets::{ranked_moonshot_gaps, scoreboard_to_canonical_json, NorthStarError, Scoreboard};
use fid_northstar::{run_and_ratchet, run_and_write};

const USAGE: &str = "\
usage: fid-northstar <run|check|ratchet|audit-ui> [options]

Benchmark options (run | check | ratchet):
  --repo-root <dir>     Repository root directory (default: .)
  --targets <file>      Targets TOML file (default: <repo-root>/benchmarks/targets.toml)
  --baseline <file>     Ratcheted baseline JSON (default: <repo-root>/benchmarks/baseline.json)
  --out <dir>           Output directory for scoreboard.json and SCOREBOARD.md (default: <repo-root>/benchmarks)
  --json                Print canonical scoreboard JSON to stdout

UI artifact audit (audit-ui):
  fid-northstar audit-ui <artifact-dir> [--out <dir>] [--json] [--require-matrix]
";

const AUDIT_UI_USAGE: &str = "\
usage: fid-northstar audit-ui <artifact-dir> [--out <dir>] [--json] [--require-matrix]

Options:
  --out <dir>           Write canonical audit-ui.json and AUDIT-UI.md to <dir> (omitted: write zero files)
  --json                Print canonical audit-ui.json report to stdout
  --require-matrix      Require complete 4x4 theme x scale matrix and full layout coverage (NS-ANTI-GAME if missing)
  -h, --help            Show this help message
";

fn sanitize_stderr_line(s: &str) -> String {
    s.chars().map(|ch| if ch.is_control() || (ch as u32) < 0x20 || ch == '\x7f' { '?' } else { ch }).collect()
}

fn main() -> ExitCode {
    match dispatch(env::args().skip(1).collect()) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("{}", sanitize_stderr_line(&err.to_string()));
            ExitCode::from(2)
        }
    }
}

fn dispatch(args: Vec<String>) -> Result<ExitCode, NorthStarError> {
    let Some(cmd) = args.first().map(String::as_str) else {
        eprint!("{USAGE}");
        return Ok(ExitCode::from(2));
    };
    match cmd {
        "-h" | "--help" => {
            print!("{USAGE}");
            Ok(ExitCode::SUCCESS)
        }
        "audit-ui" => dispatch_audit_ui(&args[1..]),
        "run" | "check" | "ratchet" => dispatch_benchmark(cmd, &args[1..]),
        other => Err(NorthStarError::new(
            "NS-CONFIG",
            format!("unknown subcommand '{other}'; expected run, check, ratchet, or audit-ui"),
        )),
    }
}

fn dispatch_audit_ui(args: &[String]) -> Result<ExitCode, NorthStarError> {
    let mut artifact_dir: Option<PathBuf> = None;
    let mut out_dir: Option<PathBuf> = None;
    let mut json_out = false;
    let mut require_matrix = false;
    let mut after_dashdash = false;

    let mut i = 0usize;
    while i < args.len() {
        let arg = args[i].as_str();
        if after_dashdash {
            if artifact_dir.is_some() {
                return Err(NorthStarError::new(
                    "NS-CONFIG",
                    format!("unexpected extra positional argument '{arg}'; expected single <artifact-dir>"),
                ));
            }
            artifact_dir = Some(PathBuf::from(arg));
            i += 1;
            continue;
        }
        match arg {
            "-h" | "--help" => {
                print!("{AUDIT_UI_USAGE}");
                return Ok(ExitCode::SUCCESS);
            }
            "--" => {
                after_dashdash = true;
            }
            "--out" => {
                i += 1;
                let val = req_arg(args, i, "--out")?;
                if val.is_empty() || val.starts_with('-') {
                    return Err(NorthStarError::new(
                        "NS-CONFIG",
                        format!("invalid value '{val}' for --out; expected an output directory path"),
                    ));
                }
                out_dir = Some(PathBuf::from(val));
            }
            "--json" => json_out = true,
            "--require-matrix" => require_matrix = true,
            other if other.starts_with('-') => {
                return Err(NorthStarError::new(
                    "NS-CONFIG",
                    format!("unknown option '{other}'; run `fid-northstar audit-ui --help`"),
                ));
            }
            positional => {
                if artifact_dir.is_some() {
                    return Err(NorthStarError::new(
                        "NS-CONFIG",
                        format!("unexpected extra positional argument '{positional}'; expected single <artifact-dir>"),
                    ));
                }
                artifact_dir = Some(PathBuf::from(positional));
            }
        }
        i += 1;
    }

    let Some(dir) = artifact_dir else {
        return Err(NorthStarError::new(
            "NS-CONFIG",
            "missing required <artifact-dir>; run `fid-northstar audit-ui --help`",
        ));
    };

    let report = audit_ui_and_write(&dir, out_dir.as_deref(), AuditUiOptions { require_matrix })?;
    emit_audit_ui_summary(&report, json_out)?;

    if !report.passed {
        eprintln!(
            "NS-AUDIT-FAIL: {} UI audit finding(s) (vis={}, lay={}, cvd={}, a11y={})",
            report.findings.len(),
            report.finding_counts.get("vis").copied().unwrap_or(0),
            report.finding_counts.get("lay").copied().unwrap_or(0),
            report.finding_counts.get("cvd").copied().unwrap_or(0),
            report.finding_counts.get("a11y").copied().unwrap_or(0),
        );
        return Ok(ExitCode::from(1));
    }
    Ok(ExitCode::SUCCESS)
}

fn emit_audit_ui_summary(report: &AuditUiReport, json_out: bool) -> Result<(), NorthStarError> {
    if json_out {
        let bytes = audit_ui_report_to_canonical_json(report)?;
        let s = String::from_utf8(bytes)
            .map_err(|e| NorthStarError::new("NS-IO", format!("non-UTF-8 audit-ui JSON: {e}")))?;
        println!("{s}");
        return Ok(());
    }
    let verdict = if report.passed { "PASS" } else { "FAIL" };
    println!(
        "fid-northstar audit-ui: {verdict} (suite={}, frames={}, matrix_complete={}, layouts={}, cvd_pairs={}, a11y={:.2}%, findings={}, digest={})",
        report.suite,
        report.frames_audited,
        report.matrix_complete,
        report.layouts_audited,
        report.cvd_pairs_audited,
        report.a11y_completeness_pct,
        report.findings.len(),
        report.digest
    );
    if !report.passed {
        for f in report.findings.iter().take(20) {
            println!("  [{}] {} ({}): {}", f.category.as_str(), f.code, f.subject, f.detail);
        }
        if report.findings.len() > 20 {
            println!("  ... and {} more finding(s)", report.findings.len() - 20);
        }
    }
    Ok(())
}

fn dispatch_benchmark(cmd: &str, args: &[String]) -> Result<ExitCode, NorthStarError> {
    let mut repo_root = PathBuf::from(".");
    let mut targets: Option<PathBuf> = None;
    let mut baseline: Option<PathBuf> = None;
    let mut out_dir: Option<PathBuf> = None;
    let mut json_out = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--repo-root" => {
                i += 1;
                repo_root = PathBuf::from(req_arg(args, i, "--repo-root")?);
            }
            "--targets" => {
                i += 1;
                targets = Some(PathBuf::from(req_arg(args, i, "--targets")?));
            }
            "--baseline" => {
                i += 1;
                baseline = Some(PathBuf::from(req_arg(args, i, "--baseline")?));
            }
            "--out" => {
                i += 1;
                out_dir = Some(PathBuf::from(req_arg(args, i, "--out")?));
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
            format!("unknown subcommand '{other}'; expected run, check, ratchet, or audit-ui"),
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
