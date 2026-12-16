//! `fid-fit-truth`: a table of how far the kernel's least-squares fits are from the generated
//! references (`KRN.MAN.VAL.TRUTH`). Exit code 1 if a deviation is above its limit.

use std::process::ExitCode;

use fid_fit_truth::{cases, compare, Limits, Plan, Table, TruthError};

const USAGE: &str = "\
usage: fid-fit-truth [--cases <n>] [--seed <n>] [--extent <metres>] [--family <start of a name>]
                     [--limits <file>]
Fits generated points with the kernel and compares with the reference. Prints for each family how
many cases were compared, the largest deviation of each parameter in metres and radians with a !
if one is above its limit, and how many cases the kernel refused. The limits are the project's own,
or those of a file like crates/fid-fit-truth/limits.toml.";

/// Prints the table and says whether every deviation is within its limit.
fn table(plan: &Plan<'_>, limits: Limits) -> Result<bool, TruthError> {
    let kernel = fid_kernel::table().map_err(|_| TruthError::Member("kernel table"))?;
    let mut table = Table::new(limits);
    for case in cases(plan)? {
        table.add(&case.group, compare(&kernel, &case.case)?);
    }
    print!("{table}");
    Ok(table.holds())
}

/// The options, or what is wrong with them.
fn options(args: &[String]) -> Result<(Plan<'_>, Limits), String> {
    let mut limits = Limits::load().map_err(|e| e.to_string())?;
    let mut plan = Plan { cases: 3, seed: 1, extent: 0.1, family: "" };
    for pair in args.chunks(2) {
        let [flag, value] = pair else { return Err(format!("missing value for {}", pair.concat())) };
        let bad = || format!("{flag} does not take {value:?}");
        match flag.as_str() {
            "--cases" => plan.cases = value.parse().ok().filter(|n| *n > 0).ok_or_else(bad)?,
            "--seed" => plan.seed = value.parse().map_err(|_| bad())?,
            "--extent" => plan.extent = value.parse().map_err(|_| bad())?,
            "--family" => plan.family = value,
            "--limits" => {
                let text = std::fs::read_to_string(value).map_err(|e| format!("cannot read {value}: {e}"))?;
                limits = Limits::parse(&text).map_err(|e| format!("{value}: {e}"))?;
            }
            _ => return Err(format!("unknown option: {flag}")),
        }
    }
    Ok((plan, limits))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (plan, limits) = match options(&args) {
        Ok(options) => options,
        Err(why) => {
            eprintln!("{why}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match table(&plan, limits) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(1)
        }
    }
}
