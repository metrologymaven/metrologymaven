//! Makes the cases of the Open Reference Suites (spec node `UNC.ORS.ALN.EXACT`).

use fid_ors_gen::aln_exact::{generate, write_draft, write_suite, GenError, SEED};
use std::path::Path;
use std::process::ExitCode;

const USAGE: &str = "\
usage: ors-gen aln-exact draft [--seed <n>] --out <dir>
       ors-gen aln-exact suite [--seed <n>] --oracle <file> --out <dir>

draft  writes the records and inputs of the alignment cases with an exact solution.
       Then run tools/rdl/align_oracle.py on <dir>.
suite  makes the same cases again, enters the results of the oracle and writes the suite.
Without --seed the seed is that of the published cases, 1095519793.
The program returns 1 if the work fails and 2 for a wrong command line.";

struct Args {
    suite: bool,
    seed: u64,
    oracle: Option<String>,
    out: String,
}

fn parse(args: &[String]) -> Result<Args, String> {
    let [family, step, rest @ ..] = args else { return Err("the family and the step are needed".into()) };
    if family != "aln-exact" {
        return Err(format!("there is no family {family}"));
    }
    let suite = match step.as_str() {
        "draft" => false,
        "suite" => true,
        _ => return Err(format!("there is no step {step}")),
    };
    let (mut seed, mut oracle, mut out) = (None, None, None);
    let mut rest = rest.iter();
    while let Some(flag) = rest.next() {
        let slot = match flag.as_str() {
            "--seed" => &mut seed,
            "--oracle" if suite => &mut oracle,
            "--out" => &mut out,
            _ => return Err(format!("unknown option {flag}")),
        };
        let value = rest.next().ok_or_else(|| format!("{flag} needs a value"))?;
        if slot.replace(value.clone()).is_some() {
            return Err(format!("{flag} is given twice"));
        }
    }
    let seed = match seed {
        None => SEED,
        Some(text) => text.parse().map_err(|_| "--seed is not a whole number".to_owned())?,
    };
    if suite && oracle.is_none() {
        return Err("--oracle is needed".into());
    }
    Ok(Args { suite, seed, oracle, out: out.ok_or("--out is needed")? })
}

fn work(args: &Args) -> Result<String, GenError> {
    let cases = generate(args.seed)?;
    let out = Path::new(&args.out);
    match (&args.oracle, args.suite) {
        (Some(oracle), true) => {
            write_suite(out, &cases, Path::new(oracle)).map(|n| format!("{n} cases in {}", args.out))
        }
        _ => {
            write_draft(out, &cases)?;
            Ok(format!("{} records without a cross-check in {}", cases.len(), args.out))
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match parse(&args).map(|args| work(&args)) {
        Err(wrong) => {
            eprintln!("ors-gen: {wrong}\n{USAGE}");
            ExitCode::from(2)
        }
        Ok(Err(error)) => {
            eprintln!("ors-gen: {error}");
            ExitCode::FAILURE
        }
        Ok(Ok(done)) => {
            println!("{done}");
            ExitCode::SUCCESS
        }
    }
}
