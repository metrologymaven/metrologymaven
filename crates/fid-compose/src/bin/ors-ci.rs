//! Runs reference suites in CI within a budget of time, and puts shards together (`UNC.ORS.RUN`).

use fid_compose::suites::{load_dir, BusSuites};
use fid_compose::Composition;
use fid_ors::run::{run, CaseOutcome, RunError, RunRecord, Verdict, WithBudget, MAX_RECORD_BYTES};
use fid_types::Digest;
use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, Instant};

const USAGE: &str = "\
usage: ors-ci run --suite <dir> ... [--dmt <file> ...] [--shard <i>/<n>] [--budget-seconds <s>]
                  [--kernel-manifest-digest <sha256:...>] --record <file> [--stats <file>]
       ors-ci merge [--one-build] --record <file> [--stats <file>] <shard record> ...

run    runs the suites in the directories with the commands of this program and writes the record.
       A case that rests on a decision table needs that table.
       It stops with budget_exceeded after 600 seconds, or the number given.
       This program does not know the release manifest of its kernel. Without its digest the record names
       no kernel, and the shards of different builds cannot be told apart.
merge  puts the records of all shards together. The result is that of one run. Shards that name no
       kernel are refused, unless --one-build says that one build made them all.
Both print the statistics of each suite, made from the record, and write them to --stats. An older
file of these names is removed first. The program returns 0 if the suites pass, 1 if not or if there
is no record, and 2 for a wrong command line. A shard passes if none of its cases fails.";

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
    let (mut kernel, mut stats) = (None, None);
    let mut rest = rest.iter();
    let mut one_build = false;
    while let Some(arg) = rest.next() {
        if arg == "--one-build" && step == "merge" {
            one_build = true;
            continue;
        }
        if !arg.starts_with("--") && step == "merge" {
            records.push(arg);
            continue;
        }
        let value = rest.next().ok_or_else(|| Failure::Usage(format!("{arg} needs a value")))?;
        match (arg.as_str(), step.as_str()) {
            ("--record", _) => out = Some(value),
            ("--stats", _) => stats = Some(value),
            ("--kernel-manifest-digest", "run") => {
                let digest = Digest::parse(value);
                kernel = Some(digest.map_err(|_| usage("--kernel-manifest-digest is not sha256:<64 hex digits>"))?);
            }
            ("--suite", "run") => suites.push(value),
            ("--dmt", "run") => tables.push(value),
            ("--shard", "run") => part = Some(shard(value).ok_or_else(|| usage("--shard is not <i>/<n>"))?),
            ("--budget-seconds", "run") => {
                budget = value.parse().map_err(|_| usage("--budget-seconds is not a whole number"))?;
            }
            _ => return Err(Failure::Usage(format!("unknown option {arg}"))),
        }
    }
    if !["run", "merge"].contains(&step.as_str()) {
        return Err(Failure::Usage(format!("there is no step {step}")));
    }
    let out = out.ok_or_else(|| usage("--record is needed"))?;
    if step == "run" && suites.is_empty() {
        return Err(usage("--suite is needed"));
    }
    // The shards are read before anything is removed, and none of them is written over.
    let read = |path: &&String| -> Result<RunRecord, Failure> {
        let error = |e: &dyn std::fmt::Display| Failure::Work(format!("{path}: {e}"));
        let long = std::fs::metadata(path).map_err(|e| error(&e))?.len() > MAX_RECORD_BYTES as u64;
        if long {
            return Err(error(&"too large"));
        }
        RunRecord::from_canonical_bytes(&std::fs::read(path).map_err(|e| error(&e))?).map_err(|e| error(&e))
    };
    // The same file can have several names. One that is not there yet has the directory it will be in.
    let real = |path: &String| {
        std::fs::canonicalize(path).unwrap_or_else(|_| {
            let path = Path::new(path);
            let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
            let dir = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.into());
            path.file_name().map_or(dir.clone(), |name| dir.join(name))
        })
    };
    let inputs: Vec<_> = records.iter().chain(&tables).chain(&suites).map(|p| real(p)).collect();
    let results: Vec<_> = [Some(out), stats].into_iter().flatten().map(real).collect();
    // A suite is a directory, and nothing is written into it.
    if results.iter().any(|p| inputs.iter().any(|input| p.starts_with(input)))
        || matches!(results.as_slice(), [a, b] if a == b)
    {
        return Err(usage("a file is named twice, or is in a suite"));
    }
    let shards = records.iter().map(read).collect::<Result<Vec<_>, _>>();
    // A record from before is not taken for that of a run that failed.
    for file in [Some(out), stats].into_iter().flatten() {
        match std::fs::remove_file(file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(Failure::Work(format!("{file}: {e}"))),
            _ => {}
        }
    }
    let record = match step.as_str() {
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
            let host = BusSuites::new(Composition::workspace().map_err(bus)?).map_err(bus)?.of_kernel(kernel);
            let budget = Duration::from_secs(budget);
            run(&WithBudget { host: &host, elapsed: &|| start.elapsed(), budget }, &store, None, part)?
        }
        _ if one_build => RunRecord::merge_of_one_build(&shards?)?,
        _ => RunRecord::merge(&shards?)?,
    };
    std::fs::write(out, record.to_canonical_bytes()?).map_err(|e| Failure::Work(format!("{out}: {e}")))?;
    if let Some(file) = stats {
        let bytes = fid_canon::to_canonical_bytes(&record.stats_document()?);
        let bytes = bytes.map_err(|_| Failure::Work("no canonical form".to_owned()))?;
        std::fs::write(file, bytes).map_err(|e| Failure::Work(format!("{file}: {e}")))?;
    }
    if record.kernel_manifest_digest.is_none() {
        println!("{}", fid_rdl::selftest::NOT_RELEASED);
    }
    for (suite, s) in record.stats() {
        println!(
            "{suite}: {} cases, {} passed, {} failed, {} errors, {} not applicable",
            s.cases, s.passed, s.failed, s.errors, s.not_applicable
        );
    }
    let missing = |c: &&CaseOutcome| matches!(&c.verdict, Verdict::Error(e) if e == "input_missing");
    for case in record.cases.iter().filter(missing) {
        // Large inputs are not in the repository.
        println!(
            "{} {}: its input is not in the directory of the suite; for the alignment suites \
             `ors-gen aln-best suite` or `ors-gen aln-constr suite` writes all of them",
            case.suite, case.case
        );
    }
    // A shard can be without a case that passes; the merged record is what counts.
    let bad = record.stats().values().any(|s| s.failed + s.errors > 0);
    Ok(if record.shard.is_some() { !bad } else { record.passed() })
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
