//! Runs reference suites in CI within a budget of time, and puts shards together (`UNC.ORS.RUN`).

use fid_compose::suites::{load_dir, BusSuites};
use fid_compose::Composition;
use fid_ors::run::{run, RunError, RunRecord, WithBudget, MAX_RECORD_BYTES};
use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, Instant};

const USAGE: &str = "\
usage: ors-ci run --suite <dir> ... [--dmt <file> ...] [--shard <i>/<n>] [--budget-seconds <s>] --record <file>
       ors-ci merge --record <file> <shard record> ...

run    runs the suites in the directories with the commands of this program and writes the record.
       A case that rests on a decision table needs that table.
       It stops with budget_exceeded after 600 seconds, or the number given.
merge  puts the records of all shards together. The result is that of one run.
Both print the statistics of each suite, made from the record. The program returns 0 if the suites
pass, 1 if not or if there is no record, and 2 for a wrong command line.";

enum Failure {
    Usage(String),
    Work(String),
}

impl From<RunError> for Failure {
    fn from(e: RunError) -> Self {
        Failure::Work(e.to_string())
    }
}

fn usage(text: &str) -> Failure {
    Failure::Usage(text.to_owned())
}

fn shard(text: &str) -> Option<(u32, u32)> {
    let (index, count) = text.split_once('/')?;
    Some((index.parse().ok()?, count.parse().ok()?))
}

fn work(args: &[String]) -> Result<bool, Failure> {
    let [step, rest @ ..] = args else { return Err(usage("run or merge is needed")) };
    let (mut tables, mut suites, mut part, mut budget, mut out, mut records) =
        (Vec::new(), Vec::new(), None, 600, None, Vec::new());
    let mut rest = rest.iter();
    while let Some(arg) = rest.next() {
        if !arg.starts_with("--") && step == "merge" {
            records.push(arg);
            continue;
        }
        let value = rest.next().ok_or_else(|| Failure::Usage(format!("{arg} needs a value")))?;
        match (arg.as_str(), step.as_str()) {
            ("--record", _) => out = Some(value),
            ("--suite", "run") => suites.push(value),
            ("--dmt", "run") => tables.push(value),
            ("--shard", "run") => part = Some(shard(value).ok_or_else(|| usage("--shard is not <i>/<n>"))?),
            ("--budget-seconds", "run") => {
                budget = value.parse().map_err(|_| usage("--budget-seconds is not a whole number"))?;
            }
            _ => return Err(Failure::Usage(format!("unknown option {arg}"))),
        }
    }
    let out = out.ok_or_else(|| usage("--record is needed"))?;
    let record = match step.as_str() {
        "run" if suites.is_empty() => return Err(usage("--suite is needed")),
        "run" => {
            let start = Instant::now();
            let mut store = fid_ors::SuiteStore::new();
            for path in tables {
                let error = |e: &dyn std::fmt::Display| Failure::Work(format!("{path}: {e}"));
                store.load_dmt(&std::fs::read(path).map_err(|e| error(&e))?).map_err(|e| error(&e))?;
            }
            for dir in suites {
                load_dir(&mut store, Path::new(dir)).map_err(Failure::Work)?;
            }
            let bus = |e: fid_bus::error::BusError| Failure::Work(e.to_string());
            let host = BusSuites::new(Composition::workspace().map_err(bus)?).map_err(bus)?;
            let budget = Duration::from_secs(budget);
            run(&WithBudget { host: &host, elapsed: &|| start.elapsed(), budget }, &store, None, part)?
        }
        "merge" => {
            let read = |path: &&String| -> Result<RunRecord, Failure> {
                let error = |e: &dyn std::fmt::Display| Failure::Work(format!("{path}: {e}"));
                let long = std::fs::metadata(path).map_err(|e| error(&e))?.len() > MAX_RECORD_BYTES as u64;
                if long {
                    return Err(error(&"too large"));
                }
                RunRecord::from_canonical_bytes(&std::fs::read(path).map_err(|e| error(&e))?).map_err(|e| error(&e))
            };
            RunRecord::merge(&records.iter().map(read).collect::<Result<Vec<_>, _>>()?)?
        }
        _ => return Err(Failure::Usage(format!("there is no step {step}"))),
    };
    std::fs::write(out, record.to_canonical_bytes()?).map_err(|e| Failure::Work(format!("{out}: {e}")))?;
    for (suite, s) in record.stats() {
        println!(
            "{suite}: {} cases, {} passed, {} failed, {} errors, {} not applicable",
            s.cases, s.passed, s.failed, s.errors, s.not_applicable
        );
    }
    // A shard can be without a case that passes; the merged record is what counts.
    Ok(record.passed() || (record.shard.is_some() && record.cases.is_empty()))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match work(&args) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(Failure::Work(e)) => {
            eprintln!("ors-ci: {e}");
            ExitCode::FAILURE
        }
        Err(Failure::Usage(e)) => {
            eprintln!("ors-ci: {e}\n{USAGE}");
            ExitCode::from(2)
        }
    }
}
