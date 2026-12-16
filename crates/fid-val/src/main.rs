//! CLI entry point for `fid-val` (`KRN.MAN.VAL.RUN`, `KRN.MAN.VAL.RPT`).

use fid_val::rpt::{self, ReportInput, SetVersion, ValidationReport};
use fid_val::{
    load_criteria_dir, load_mapping_table, load_release, run_validation, CommandArtifactRunner, CriteriaSet,
    RunResults, ValError,
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

const USAGE: &str = "\
usage: fid-val run    <harness> [--out <file>]
       fid-val report <harness> --artifact-file <file> --kernel-semver <version>
                      --cards <dir> [--cards <dir> ...] --out <dir>
                      [--publish <set>@<version> ...] [--check]
harness: --release <release.json> --mappings <mappings.toml> --criteria <criteria-dir>
         --artifact <program> [--arg <arg> ...] [--timeout-ms <n>]

run      writes the results as JSON. Exit code 1 if a case fails.
report   runs the cases and writes the report of a kernel release, its page and the evidence of
         the spec cards below --out. With --check it writes nothing and exits with 1 if the files
         there differ. Cases that fail are in the report and do not change the exit code.
         --artifact-file is the kernel artifact whose digest the report names. It has to be the
         program or one of its arguments. That the program uses it is not checked, and neither is
         --kernel-semver: the report says what you say here.
         --artifact has to be the path of a file. It is not looked up on PATH.
         Deviations are withheld, except of the sets named with --publish.";

/// Options that take a value, and whether they may be given more than once.
const VALUES: [(&str, bool); 12] = [
    ("--release", false),
    ("--mappings", false),
    ("--criteria", false),
    ("--artifact", false),
    ("--arg", true),
    ("--timeout-ms", false),
    ("--out", false),
    ("--artifact-file", false),
    ("--kernel-semver", false),
    ("--cards", true),
    ("--publish", true),
    ("--check", false),
];
const REPORT_ONLY: [&str; 5] = ["--artifact-file", "--kernel-semver", "--cards", "--publish", "--check"];

enum Failure {
    Usage(String),
    Run(ValError),
}

impl From<ValError> for Failure {
    fn from(e: ValError) -> Self {
        Failure::Run(e)
    }
}

struct Options(BTreeMap<String, Vec<String>>);

impl Options {
    fn parse(args: &[String], report: bool) -> Result<Self, Failure> {
        let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut rest = args.iter();
        while let Some(flag) = rest.next() {
            let known = VALUES.iter().find(|(f, _)| f == flag).filter(|(f, _)| report || !REPORT_ONLY.contains(f));
            let Some((_, many)) = known else {
                return Err(Failure::Usage(format!("unknown option: {flag}")));
            };
            let value = match rest.as_slice().first() {
                _ if flag == "--check" => String::new(),
                None => return Err(Failure::Usage(format!("missing value for {flag}"))),
                // An option without its value would swallow the next one.
                Some(v) if v.starts_with("--") && flag != "--arg" => {
                    return Err(Failure::Usage(format!("missing value for {flag} before {v}")));
                }
                Some(v) => {
                    rest.next();
                    v.clone()
                }
            };
            let values = out.entry(flag.clone()).or_default();
            if !values.is_empty() && !many {
                return Err(Failure::Usage(format!("{flag} is there twice")));
            }
            values.push(value);
        }
        Ok(Options(out))
    }

    fn all(&self, flag: &str) -> &[String] {
        self.0.get(flag).map_or(&[], Vec::as_slice)
    }

    fn one(&self, flag: &str) -> Result<&str, Failure> {
        let value = self.all(flag).first().map(String::as_str);
        value.ok_or_else(|| Failure::Usage(format!("{flag} is missing")))
    }
}

fn harness(opts: &Options, program: String) -> Result<(RunResults, CriteriaSet), Failure> {
    let timeout = match opts.all("--timeout-ms").first() {
        None => 30_000,
        Some(v) => v.parse().map_err(|_| Failure::Usage(format!("invalid --timeout-ms: {v}")))?,
    };
    let mut runner =
        CommandArtifactRunner { program, args: opts.all("--arg").to_vec(), timeout: Duration::from_millis(timeout) };
    let (release, mappings) = (opts.one("--release")?, opts.one("--mappings")?);
    let criteria = Path::new(opts.one("--criteria")?);
    let release = load_release(Path::new(release))?;
    let mappings = load_mapping_table(Path::new(mappings))?;
    let criteria = load_criteria_dir(criteria)?;
    Ok((run_validation(&release, &mappings, &criteria, &mut runner)?, criteria))
}

fn run(opts: &Options) -> Result<ExitCode, Failure> {
    let (results, _) = harness(opts, opts.one("--artifact")?.to_string())?;
    let bytes = results.to_canonical_json()?;
    let written = match opts.all("--out").first() {
        Some(out) => std::fs::write(out, &bytes).map_err(|e| format!("cannot write {out}: {e}")),
        None => std::io::Write::write_all(&mut std::io::stdout(), &bytes).map_err(|e| format!("stdout: {e}")),
    };
    written.map_err(ValError::Io)?;
    let any_failed = results.summaries.iter().any(|s| s.failed > 0);
    Ok(if any_failed { ExitCode::from(1) } else { ExitCode::SUCCESS })
}

/// `<set>@<version>`.
fn set_version(s: &String) -> Result<SetVersion, Failure> {
    match s.split_once('@') {
        Some((set, version)) if !set.is_empty() && !version.is_empty() => Ok((set.to_string(), version.to_string())),
        _ => Err(Failure::Usage(format!("--publish takes <set>@<version>, not {s:?}"))),
    }
}

/// The program of a report by its full path, so that what starts is the file whose digest can be
/// taken: a bare name would be looked up on PATH, and Windows also tries a name with `.exe` added.
fn program_file(given: &str) -> Result<String, Failure> {
    let full = std::fs::canonicalize(given).ok().filter(|p| p.is_file());
    let full = full.and_then(|p| p.to_str().map(str::to_string));
    match full {
        Some(p) if p.to_ascii_lowercase().ends_with(std::env::consts::EXE_SUFFIX) => Ok(p),
        _ => Err(Failure::Usage(format!("--artifact {given:?} is not the path of a program file"))),
    }
}

fn report(opts: &Options) -> Result<ExitCode, Failure> {
    let (file, given) = (opts.one("--artifact-file")?, opts.one("--artifact")?);
    let program = program_file(given)?;
    if given != file && !opts.all("--arg").iter().any(|a| a == file) {
        return Err(Failure::Usage("--artifact-file is neither the program nor one of its arguments".into()));
    }
    let (out, kernel_semver) = (Path::new(opts.one("--out")?), opts.one("--kernel-semver")?);
    opts.one("--cards")?;
    let publish = opts.all("--publish").iter().map(set_version).collect::<Result<BTreeSet<_>, _>>()?;
    let dirs: Vec<PathBuf> = opts.all("--cards").iter().map(PathBuf::from).collect();
    let cards = rpt::load_cards(&dirs)?;

    let artifact_sha256 = rpt::file_digest(Path::new(file))?;
    let (results, criteria) = harness(opts, program)?;
    if rpt::file_digest(Path::new(file))? != artifact_sha256 {
        return Err(ValError::ReportInvalid(format!("{file} changed during the run")).into());
    }
    let input = ReportInput { kernel_semver, artifact_sha256, cards: &cards, publish: &publish };
    let report = ValidationReport::build(&results, &criteria, &input)?;
    let outputs = report.outputs()?;
    if opts.all("--check").is_empty() {
        rpt::write_outputs(out, &outputs)?;
    } else {
        rpt::check_outputs(out, &outputs)?;
    }
    println!("{}", report.digest()?);
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let done = match args.split_first() {
        Some((cmd, rest)) if cmd == "run" => Options::parse(rest, false).and_then(|o| run(&o)),
        Some((cmd, rest)) if cmd == "report" => Options::parse(rest, true).and_then(|o| report(&o)),
        _ => Err(Failure::Usage("the first argument is run or report".into())),
    };
    match done {
        Ok(code) => code,
        Err(Failure::Usage(why)) => {
            eprintln!("{why}\n{USAGE}");
            ExitCode::from(2)
        }
        Err(Failure::Run(e)) => {
            eprintln!("{e}");
            ExitCode::from(1)
        }
    }
}
