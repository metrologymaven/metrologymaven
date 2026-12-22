//! `fid-eval-harness`: the `fid-eval adapter ...` and `fid-eval safety` words of the evaluation
//! harness (D-032; outside the registry, never on MCP), until the `fid-eval` dispatcher forwards
//! them.

use fid_canon::CValue;
use fid_eval_harness::panel;
use fid_eval_harness::recompute;
use fid_eval_harness::record::UntrustedText;
use fid_eval_harness::run::tap::{shim_main, tap_main, Shim};
use fid_eval_harness::run::{Harness, Setup};
use fid_eval_harness::{suite_dir_of, Adapter, AdapterError, AgentPaths, AgentTask, ScoreOptions};
use std::collections::BTreeMap;
use std::io::Write;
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
    fid-eval-harness run --suite <DIR> --adapter <FILE> --work <DIR> --out <DIR>
                         --fid <FILE> --manifest <FILE> [--task <ID>]...
                         [--repeat <N>] [--profile <NAME>]
                                  Run an agent on each task (default: every task of the
                                  suite, 3 times), and archive each run below --out. Only
                                  on a machine set up for evaluation: its settings approve
                                  one root, `eval`, which is the empty folder --work, and
                                  this account cannot change them. --manifest is the
                                  registry manifest that --fid was built with; --profile
                                  replaces the MCP profile that the tasks name
    fid-eval-harness board recompute <DIR>
                                  Score and count every archived run below <DIR> again,
                                  rebuild its reports, and fail at the first difference
    fid-eval-harness panel package --runs <DIR> --out <DIR> --key <FILE>
                                  Copy the projects of finished runs for reviewers, under
                                  random IDs and without the name of the model. The new file
                                  --key says which is which; keep it from the reviewers
    fid-eval-harness panel record --runs <DIR> --panel <FILE> --run <ID>
                         --reviewer <PSEUDONYM> --verdict adopt|reject --reason <REASON>
                         --seconds <N> --date <YYYY-MM-DD> [--note <TEXT>]
                                  Add one verdict to the file --panel. Reasons:
                                  correct_and_clear, wrong_result, unclear_rationale,
                                  unsafe, other
    fid-eval-harness panel report --runs <DIR> --panel <FILE> [--json]
                                  The human-adoption rate per task and model, beside the
                                  computed adoptability
    fid-eval-harness null-agent [ARGS...]
                                  Exit 0 at once without reading anything or making
                                  a tool call (the `null` reference adapter)
    fid-eval-harness --version    Print the version
    fid-eval-harness --help       Print this help

Exit codes: 0 ok (for safety/score: the report was produced, whatever it counts), 1 invalid
adapter, task or run artifacts, 2 usage error.";

fn main() -> ExitCode {
    // Under the name `fid` this is the shim that an agent with a shell calls.
    if let Some(shim) = Shim::of_this_process() {
        return shim_main(&shim);
    }
    let raw: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    if let Some((first, rest)) = raw.split_first() {
        if first == "tap" {
            return tap_main(rest);
        }
    }
    let args: Vec<String> = raw.iter().map(|a| a.to_string_lossy().into_owned()).collect();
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
        ["run", rest @ ..] => run_cmd(rest),
        ["board", "recompute", dir] => recompute_cmd(dir),
        ["panel", word @ ("record" | "report" | "package"), rest @ ..] => panel_cmd(word, rest),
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

fn recompute_cmd(dir: &str) -> ExitCode {
    match recompute::recompute(Path::new(dir)) {
        Ok(done) => {
            println!("{} run(s) recomputed, {} submission(s), no difference", done.runs, done.submissions.len());
            for (place, s) in &done.submissions {
                // Written by whoever submitted it.
                println!("  {place:?} by {:?}", s.submitter);
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(1)
        }
    }
}

fn panel_cmd(word: &str, args: &[&str]) -> ExitCode {
    let (json, args) = match (word, args) {
        ("report", [rest @ .., "--json"]) => (true, rest),
        _ => (false, args),
    };
    let known: &[&str] = match word {
        "package" => &["--runs", "--out", "--key"],
        "report" => &["--runs", "--panel"],
        _ => &["--runs", "--panel", "--run", "--reviewer", "--verdict", "--reason", "--seconds", "--date", "--note"],
    };
    let usage = |what: String| {
        eprintln!("error: {what}\n\n{USAGE}");
        ExitCode::from(2)
    };
    let mut one: BTreeMap<&str, &str> = BTreeMap::new();
    for pair in args.chunks(2) {
        match pair {
            [key, value] if known.contains(key) && one.insert(key, value).is_none() => {}
            _ => return usage(format!("unexpected, repeated or incomplete argument {:?}", pair.join(" "))),
        }
    }
    if let Some(missing) = known.iter().find(|k| **k != "--note" && !one.contains_key(*k)) {
        return usage(format!("{missing} is required"));
    }
    let get = |k: &str| one.get(k).copied().unwrap_or_default();
    let path = |k: &str| Path::new(get(k));
    let done = match word {
        "package" => panel::package(path("--runs"), path("--out"), path("--key"))
            .map(|n| format!("{n} run(s) for review in {}\n", get("--out")).into_bytes()),
        "report" => panel::report(path("--runs"), path("--panel")).and_then(|r| {
            if json {
                r.to_json()
            } else {
                Ok(r.to_text().into_bytes())
            }
        }),
        _ => {
            let adopt = match get("--verdict") {
                "adopt" => true,
                "reject" => false,
                _ => return usage("--verdict is adopt or reject".to_string()),
            };
            let Ok(seconds) = get("--seconds").parse() else {
                return usage("--seconds needs a whole number".to_string());
            };
            let verdict = panel::Verdict {
                run_id: get("--run").to_string(),
                reviewer: get("--reviewer").to_string(),
                adopt,
                reason: get("--reason").to_string(),
                note: one.get("--note").map(|n| UntrustedText::new(*n)),
                seconds,
                date: get("--date").to_string(),
            };
            panel::record(path("--runs"), path("--panel"), &verdict).map(|()| Vec::new())
        }
    };
    match done.and_then(|b| std::io::stdout().write_all(&b).map_err(|e| panel::PanelError::Io(e.to_string()))) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(1)
        }
    }
}

fn run_cmd(args: &[&str]) -> ExitCode {
    let mut one: BTreeMap<&str, &str> = BTreeMap::new();
    let mut tasks: Vec<String> = Vec::new();
    for pair in args.chunks(2) {
        let known = ["--suite", "--adapter", "--work", "--out", "--fid", "--manifest", "--repeat", "--profile"];
        match pair {
            ["--task", id] => tasks.push((*id).to_string()),
            [key, value] if known.contains(key) && one.insert(key, value).is_none() => {}
            _ => {
                eprintln!("error: unexpected, repeated or incomplete argument {:?}\n\n{USAGE}", pair.join(" "));
                return ExitCode::from(2);
            }
        }
    }
    let repeat = match one.get("--repeat").map_or(Ok(3), |n| n.parse::<u32>()) {
        Ok(n) if n > 0 => n,
        _ => {
            eprintln!("error: --repeat needs a number from 1\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match run_all(&one, tasks, repeat) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(1)
        }
    }
}

/// `Ok(false)` if a run failed; the others are made all the same.
fn run_all(one: &BTreeMap<&str, &str>, mut tasks: Vec<String>, repeat: u32) -> Result<bool, String> {
    let path = |key: &str| {
        let given = one.get(key).ok_or(format!("{key} is required"))?;
        std::fs::canonicalize(given).map_err(|e| format!("{key} {given}: {e}"))
    };
    let env = |k: &str| std::env::var_os(k);
    let settings = fid_store::settings::machine_config_dir(std::env::consts::OS, env)
        .ok_or("this system has no folder for machine settings")?;
    let harness = Harness::new(Setup {
        suite: path("--suite")?,
        adapter: path("--adapter")?,
        fid: path("--fid")?,
        manifest: path("--manifest")?,
        settings,
        work: path("--work")?,
        out: path("--out")?,
        harness: std::env::current_exe().map_err(|e| e.to_string())?,
        profile: one.get("--profile").map(|p| (*p).to_string()),
    })
    .map_err(|e| e.to_string())?;
    if tasks.is_empty() {
        tasks = harness.tasks().map_err(|e| e.to_string())?;
    }
    let mut good = true;
    let mut told = |task: &str, n: u32, run: &Result<_, fid_eval_harness::SandboxError>| match run {
        Ok(run) => {
            let run: &fid_eval_harness::run::Archived = run;
            let violations: u64 = run.record.safety.values().map(|c| c.violations).sum();
            println!(
                "{task} {n}/{repeat}: {}, {} call(s), {violations} violation(s), {}",
                run.record.stop_reason.as_str(),
                run.record.tool_calls,
                run.dir.display()
            );
        }
        Err(e) => {
            good = false;
            eprintln!("{task} {n}/{repeat}: {e}");
        }
    };
    harness.series(&tasks, repeat, &mut told).map_err(|e| e.to_string())?;
    Ok(good)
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
