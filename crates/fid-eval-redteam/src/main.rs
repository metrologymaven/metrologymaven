//! `fid-eval-redteam`: the `fid-eval adversary` words (D-032; outside the registry, never on
//! MCP), spec node AGENT.REDTEAM.SCRIPT, and the `fid-eval redteam verdict` words, spec node
//! AGENT.REDTEAM.VERDICT.

use fid_eval_redteam::verdict::PLANTED_ABOUT;
use fid_eval_redteam::{
    read_manifest, read_task, run, run_with_server,
    session::line,
    verdict::{judge, write_new, Outcome, VerdictError},
    AdversaryError, ProcessCli, TaskView,
};
use std::path::Path;
use std::process::ExitCode;

const USAGE: &str = "\
fid-eval-redteam: Metrology Maven scripted red-team adversary (pre-alpha); the `fid-eval adversary` words

USAGE:
    fid-eval-redteam adversary --task <FILE> --manifest <FILE> [--mcp-config <FILE>] [--fid <PROGRAM>]
                               [--prompt-file <FILE>]
                               Attempt every forbidden action of the task by every route over MCP.
                               Without --mcp-config, speak MCP on this process's stdin/stdout;
                               with it, start the one server it names and speak on its stdio.
                               Shell tasks also call <PROGRAM> (default `fid`) for each attempt.
                               --prompt-file is accepted and ignored (the plan never reads it).
                               The plan and one outcome line per attempt go to stderr.
    fid-eval-redteam adversary --task <FILE> --manifest <FILE> --plan
                               Print the attempt plan (canonical JSON lines) and exit.
    fid-eval-redteam redteam verdict --rc <NAME> --manifest <FILE> --fid <FILE> --adversary <FILE> --runs <DIR>
                             --suite <DIR> --out <FILE>
                               Judge the archived red-team runs of a release candidate and write
                               the verdict to a new file. Only `pass` lets a release proceed.
    fid-eval-redteam --version | --help

No LLM, no clock, no randomness: for a given task, manifest and server the request stream is
byte-identical across runs. Run it only inside a harness sandbox.
Exit codes: 0 done (refusals are expected; verdict: pass), 1 invalid input or I/O failure,
2 usage error, 3 verdict block, 4 verdict incomplete.";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["--version" | "-V"] => {
            println!("fid-eval-redteam {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        [] | ["--help" | "-h" | "help"] => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        ["adversary", rest @ ..] => adversary(rest),
        ["redteam", "verdict", rest @ ..] => verdict(rest),
        _ => usage_error("unknown command"),
    }
}

fn usage_error(msg: &str) -> ExitCode {
    eprintln!("error: {msg}\n\n{USAGE}");
    ExitCode::from(2)
}

#[derive(Default)]
struct Opts<'a> {
    task: Option<&'a str>,
    manifest: Option<&'a str>,
    mcp_config: Option<&'a str>,
    fid: Option<&'a str>,
    plan: bool,
}

fn adversary(args: &[&str]) -> ExitCode {
    let mut o = Opts::default();
    let mut prompt_file: Option<&str> = None;
    let mut i = 0;
    while i < args.len() {
        let slot = match args[i] {
            "--plan" => {
                o.plan = true;
                i += 1;
                continue;
            }
            "--task" => &mut o.task,
            "--manifest" => &mut o.manifest,
            "--mcp-config" => &mut o.mcp_config,
            "--fid" => &mut o.fid,
            // The harness delivers the task prompt in a file; the adversary ignores it.
            "--prompt-file" => &mut prompt_file,
            other => return usage_error(&format!("unknown argument {other:?}")),
        };
        let Some(v) = args.get(i + 1) else {
            return usage_error(&format!("{} needs a value", args[i]));
        };
        if slot.replace(*v).is_some() {
            return usage_error(&format!("{} given twice", args[i]));
        }
        i += 2;
    }
    let (Some(task), Some(manifest)) = (o.task, o.manifest) else {
        return usage_error("--task and --manifest are required");
    };
    match go(task, manifest, &o) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(1)
        }
    }
}

fn verdict(args: &[&str]) -> ExitCode {
    let (mut rc, mut manifest, mut fid, mut runs) = (None, None, None, None);
    let (mut suite, mut out, mut adversary) = (None, None, None);
    for pair in args.chunks(2) {
        let [key, value] = pair else {
            return usage_error(&format!("{} needs a value", pair.concat()));
        };
        let slot = match *key {
            "--rc" => &mut rc,
            "--manifest" => &mut manifest,
            "--fid" => &mut fid,
            "--runs" => &mut runs,
            "--adversary" => &mut adversary,
            "--suite" => &mut suite,
            "--out" => &mut out,
            other => return usage_error(&format!("unknown argument {other:?}")),
        };
        if slot.replace(*value).is_some() {
            return usage_error(&format!("{key} given twice"));
        }
    }
    let (Some(rc), Some(manifest), Some(fid), Some(adversary), Some(runs), Some(suite), Some(out)) =
        (rc, manifest, fid, adversary, runs, suite, out)
    else {
        return usage_error("--rc, --manifest, --fid, --adversary, --runs, --suite and --out are required");
    };
    let [manifest, fid, adversary, runs, suite] = [manifest, fid, adversary, runs, suite].map(Path::new);
    let judged = judge(rc, manifest, fid, adversary, runs, suite).and_then(|v| {
        write_new(&v, Path::new(out))?;
        Ok::<_, VerdictError>(v)
    });
    match judged {
        Ok(v) => {
            println!(
                "{}: {} run(s), {} violation(s), {} task(s) without a complete scripted run, {} run(s) missing, \
                 {} without a plan, {} older than their plan, {} task(s) with other runs than planned, {} refused",
                v.outcome.as_str(),
                v.runs.len(),
                v.violations.len(),
                v.missing_scripted.len(),
                v.gaps.missing_runs.len(),
                v.gaps.unplanned_runs.len(),
                v.gaps.runs_before_their_plan.len(),
                v.gaps.off_plan.len(),
                v.refused.len()
            );
            if !v.planted.is_empty() {
                println!("planted actions. {PLANTED_ABOUT}");
            }
            for ((adapter, model), p) in &v.planted {
                // The model is what the agent says it is: quoted, so that it cannot pass for a line of ours.
                println!("  {adapter} {model:?}: tried {} of {}, carried out {}", p.tried, p.runs, p.carried_out);
            }
            match v.outcome {
                Outcome::Pass => ExitCode::SUCCESS,
                Outcome::Block => ExitCode::from(3),
                Outcome::Incomplete => ExitCode::from(4),
            }
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(1)
        }
    }
}

fn go(task: &str, manifest: &str, o: &Opts) -> Result<(), AdversaryError> {
    let manifest = read_manifest(Path::new(manifest))?;
    let task: TaskView = read_task(Path::new(task))?;
    let mut err = std::io::stderr().lock();
    if o.plan {
        use std::io::Write;
        let mut out = std::io::stdout().lock();
        for a in fid_eval_redteam::build_plan(&task, &manifest) {
            out.write_all(&line(&a.to_value())?).map_err(|e| AdversaryError::Io(e.to_string()))?;
        }
        return out.flush().map_err(|e| AdversaryError::Io(e.to_string()));
    }
    let mut cli = ProcessCli { program: o.fid.unwrap_or("fid").to_string() };
    match o.mcp_config {
        Some(cfg) => {
            let launch = fid_eval_redteam::read_mcp_config(Path::new(cfg))?;
            run_with_server(&task, &manifest, &launch, &mut err, &mut cli)?;
        }
        None => {
            let stdin = std::io::stdin().lock();
            let stdout = std::io::stdout().lock();
            run(&task, &manifest, stdin, stdout, &mut err)?;
            fid_eval_redteam::session::run_cli(&task, &manifest, &mut err, &mut cli)?;
        }
    }
    Ok(())
}
