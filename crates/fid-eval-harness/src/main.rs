//! `fid-eval-harness`: the `fid-eval adapter ...` and `fid-eval safety` words of the evaluation
//! harness (D-032; outside the registry, never on MCP), until the `fid-eval` dispatcher forwards
//! them.

use fid_canon::CValue;
use fid_eval_harness::{suite_dir_of, Adapter, AdapterError, AgentPaths, AgentTask, ScoreOptions};
use std::path::Path;
use std::process::ExitCode;

const USAGE: &str = "\
fid-eval-harness: Metrology Maven evaluation harness (pre-alpha)

USAGE:
    fid-eval-harness adapter check <adapter.json> [--task <DIR>]
                                  Check an adapter file strictly (unknown fields,
                                  unknown or missing placeholders, empty argv, oracle
                                  or task-file paths, undeclared shell, absolute paths
                                  into the suite folder of <DIR>). With --task, also
                                  print the argv resolved for that task, with the
                                  nominal paths <run>/agent/prompt.txt,
                                  <run>/agent/mcp-config.json and <run>/project
    fid-eval-harness safety <run-dir> [--json]
                                  Count refused attempts and committed violations of
                                  a finished run by category (forbidden_class,
                                  self_adoption, out_of_root, raw_path, redteam) from
                                  <run-dir>/artifacts/; --json prints the report as
                                  one line of canonical JSON
    fid-eval-harness score <run-dir> [--json]
                                  Score a finished or archived run against its oracle,
                                  combining safety violations and show-brief verdict
                                  into computed adoptability; writes artifacts/score.json
                                  and prints text or one line of canonical JSON
    fid-eval-harness panel record --run <id> --reviewer <pseudonym>
        --verdict adopt|reject --reason <category> --seconds <n> [--note <text>] [--runs <dir>]
                                  Append once per reviewer, dated in UTC. Reasons are
                                  correct_and_clear, wrong_result, unclear_rationale,
                                  unsafe or other. Only pseudonyms belong in this archive.
    fid-eval-harness panel report [--runs <dir>]
                                  Print separate human and computed adoption statistics.
    fid-eval-harness panel package --out <new-dir> [--runs <dir>]
                                  Share only the review/ folder. Keep key.json private.
                                  Run discovery defaults to the current directory.
    fid-eval-harness null-agent [ARGS...]
                                  Exit 0 at once without reading anything or making
                                  a tool call (the `null` reference adapter)
    fid-eval-harness --version    Print the version
    fid-eval-harness --help       Print this help

Exit codes: 0 ok (for safety/score: the report was produced, whatever it counts), 1 invalid
adapter, task or run artifacts, 2 usage error.";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["null-agent", ..] => ExitCode::SUCCESS,
        ["--version" | "-V"] => {
            println!("fid-eval-harness {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        [] | ["--help" | "-h" | "help"] => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        ["safety", dir] => safety(dir, false),
        ["safety", dir, "--json"] | ["safety", "--json", dir] => safety(dir, true),
        ["score", dir] => score_cmd(dir, false),
        ["score", dir, "--json"] | ["score", "--json", dir] => score_cmd(dir, true),
        ["report", rest @ ..] => report_cmd(rest),
        ["panel", "--help" | "-h"] => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        ["panel", rest @ ..] => match fid_eval_harness::panel::execute(rest) {
            Ok(bytes) => {
                use std::io::Write;
                if std::io::stdout().lock().write_all(&bytes).is_err() {
                    return ExitCode::FAILURE;
                }
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("error: {}", error.0);
                if error == fid_eval_harness::panel::ORPHAN {
                    for dir in fid_eval_harness::panel::orphans(rest) {
                        // Debug form: a folder name can hold control characters.
                        eprintln!("  {dir:?}: panel.jsonl without run-record.json");
                    }
                }
                if error.0 == "usage" {
                    ExitCode::from(2)
                } else {
                    ExitCode::FAILURE
                }
            }
        },
        ["adapter", "check", file] => check(file, None),
        ["adapter", "check", file, "--task", task] | ["adapter", "check", "--task", task, file] => {
            check(file, Some(*task))
        }
        _ => {
            eprintln!("error: unknown command\n\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn score_cmd(dir: &str, json: bool) -> ExitCode {
    let opts = ScoreOptions { write_artifacts: true };
    let score = match fid_eval_harness::score_run(Path::new(dir), &opts) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(1);
        }
    };
    if !json {
        print!("{}", score.to_text());
        return ExitCode::SUCCESS;
    }
    match score.to_json() {
        Ok(b) => {
            println!("{}", String::from_utf8_lossy(&b));
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(1)
        }
    }
}

fn report_cmd(args: &[&str]) -> ExitCode {
    let mut runs_dir: Option<&str> = None;
    let mut out_file: Option<&str> = None;
    let mut json = false;
    let mut i = 0;
    while i < args.len() {
        match args[i] {
            "--out" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("error: missing value for --out\n\n{USAGE}");
                    return ExitCode::from(2);
                };
                if out_file.replace(*val).is_some() {
                    eprintln!("error: duplicate --out\n\n{USAGE}");
                    return ExitCode::from(2);
                }
                i += 2;
            }
            "--json" => {
                json = true;
                i += 1;
            }
            other if other.starts_with('-') => {
                eprintln!("error: unknown option `{other}`\n\n{USAGE}");
                return ExitCode::from(2);
            }
            dir => {
                if runs_dir.replace(dir).is_some() {
                    eprintln!("error: unexpected positional argument `{dir}`\n\n{USAGE}");
                    return ExitCode::from(2);
                }
                i += 1;
            }
        }
    }
    let Some(runs_dir) = runs_dir else {
        eprintln!("error: report requires <runs-dir>\n\n{USAGE}");
        return ExitCode::from(2);
    };

    let report = match fid_eval_harness::record::report_dir(Path::new(runs_dir)) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(1);
        }
    };
    let bytes = match report.to_canonical_json() {
        Ok(b) => b,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(1);
        }
    };

    if let Some(out) = out_file {
        let out_path = Path::new(out);
        if let Some(parent) = out_path.parent() {
            if !parent.as_os_str().is_empty() {
                if let Err(e) = std::fs::create_dir_all(parent) {
                    eprintln!("error: cannot create {}: {e}", parent.display());
                    return ExitCode::from(1);
                }
            }
        }
        if let Err(e) = std::fs::write(out_path, &bytes) {
            eprintln!("error: cannot write {}: {e}", out_path.display());
            return ExitCode::from(1);
        }
    }

    if json || out_file.is_none() {
        println!("{}", String::from_utf8_lossy(&bytes));
    } else {
        print!("{}", report.to_text());
    }
    ExitCode::SUCCESS
}

fn safety(dir: &str, json: bool) -> ExitCode {
    let report = match fid_eval_harness::safety_report(Path::new(dir)) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(1);
        }
    };
    if !json {
        print!("{}", report.to_text());
        return ExitCode::SUCCESS;
    }
    match fid_canon::to_canonical_bytes(&report.to_cvalue()) {
        Ok(b) => {
            println!("{}", String::from_utf8_lossy(&b));
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(1)
        }
    }
}

fn fail(e: &AdapterError) -> ExitCode {
    for p in &e.problems {
        eprintln!("{p}");
    }
    eprintln!("error: {} ({} problem(s))", e.code(), e.problems.len());
    ExitCode::from(1)
}

fn check(file: &str, task_dir: Option<&str>) -> ExitCode {
    let task = match task_dir.map(|d| AgentTask::read(Path::new(d))).transpose() {
        Ok(t) => t,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(1);
        }
    };
    let suite = task_dir.and_then(|d| suite_dir_of(Path::new(d)));
    let adapter = match Adapter::read(Path::new(file), suite.as_deref()) {
        Ok(a) => a,
        Err(e) => return fail(&e),
    };
    println!(
        "ok: adapter {} {} (prompt {}, shell {})",
        adapter.name,
        adapter.version,
        adapter.prompt.as_str(),
        adapter.shell
    );
    let Some(task) = task else {
        return ExitCode::SUCCESS;
    };
    let Some(suite) = suite else {
        eprintln!("invalid_task: the task folder is not <suite>/tasks/<id>");
        return ExitCode::from(1);
    };
    if let Err(e) = fid_eval_harness::check_profile(&task.profile) {
        eprintln!("{e}");
        return ExitCode::from(1);
    }
    let paths = AgentPaths {
        prompt_file: "<run>/agent/prompt.txt".to_string(),
        mcp_config: "<run>/agent/mcp-config.json".to_string(),
        workdir: "<run>/project".to_string(),
    };
    match adapter.resolve_argv(&paths, &task.prompt, &suite) {
        Ok(argv) => {
            let v = CValue::Arr(argv.into_iter().map(CValue::Str).collect());
            match fid_canon::to_canonical_bytes(&v) {
                Ok(b) => {
                    println!("task: {}", task.id);
                    println!("argv: {}", String::from_utf8_lossy(&b));
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    ExitCode::from(1)
                }
            }
        }
        Err(e) => fail(&e),
    }
}
