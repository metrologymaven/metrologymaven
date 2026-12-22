//! Makes the cases of the Open Reference Suites (spec nodes `UNC.ORS.ALN.EXACT`,
//! `UNC.ORS.ALN.BEST` and `UNC.ORS.ALN.CONSTR`).

use fid_ors_gen::aln_exact::{write_draft, Case, GenError};
use fid_ors_gen::{aln_best, aln_constr, aln_exact};
use std::path::Path;
use std::process::ExitCode;

const USAGE: &str = "\
usage: ors-gen <family> draft [--seed <n>] --out <dir>
       ors-gen <family> suite [--seed <n>] --oracle <file> --out <dir>

Families: aln-exact  alignment cases with an exact solution     tools/rdl/align_oracle.py
          aln-best   best fits whose points do not fit exactly  tools/rdl/bestfit_oracle.py
          aln-constr best fits with locks or weights            tools/rdl/constr_oracle.py

draft  writes the records and inputs of the cases. Then run the oracle of the family on <dir>.
suite  makes the same cases again, enters the results of the oracle and writes the suite, together
       with the cases of the families above it.
Without --seed the seed is that of the published cases, 1095519793 to 1095519795.
The program returns 1 if the work fails and 2 for a wrong command line.";

/// A family of cases.
struct Family {
    seed: u64,
    generate: fn(u64) -> Result<Vec<Case>, GenError>,
    write_suite: fn(&Path, &[Case], &Path) -> Result<usize, GenError>,
}

struct Args {
    family: Family,
    suite: bool,
    seed: u64,
    oracle: Option<String>,
    out: String,
}

fn parse(args: &[String]) -> Result<Args, String> {
    let [family, step, rest @ ..] = args else { return Err("the family and the step are needed".into()) };
    let family = match family.as_str() {
        "aln-exact" => {
            Family { seed: aln_exact::SEED, generate: aln_exact::generate, write_suite: aln_exact::write_suite }
        }
        "aln-best" => Family { seed: aln_best::SEED, generate: aln_best::generate, write_suite: aln_best::write_suite },
        "aln-constr" => {
            Family { seed: aln_constr::SEED, generate: aln_constr::generate, write_suite: aln_constr::write_suite }
        }
        _ => return Err(format!("there is no family {family}")),
    };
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
        None => family.seed,
        Some(text) => text.parse().map_err(|_| "--seed is not a whole number".to_owned())?,
    };
    if suite && oracle.is_none() {
        return Err("--oracle is needed".into());
    }
    Ok(Args { family, suite, seed, oracle, out: out.ok_or("--out is needed")? })
}

fn work(args: &Args) -> Result<String, GenError> {
    let cases = (args.family.generate)(args.seed)?;
    let out = Path::new(&args.out);
    match (&args.oracle, args.suite) {
        (Some(oracle), true) => {
            (args.family.write_suite)(out, &cases, Path::new(oracle)).map(|n| format!("{n} cases in {}", args.out))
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
