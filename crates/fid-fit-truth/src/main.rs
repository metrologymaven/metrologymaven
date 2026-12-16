//! `fid-fit-truth`: a table of how far the kernel's least-squares fits are from the generated
//! references (`KRN.MAN.VAL.TRUTH`). Exit code 1 if a deviation is above its limit.

use std::collections::BTreeMap;
use std::process::ExitCode;

use fid_fit_truth::{cases, compare, Answer, Limits, Parameter, Plan, TruthError};

const USAGE: &str = "\
usage: fid-fit-truth [--cases <n>] [--seed <n>] [--extent <metres>] [--family <start of a name>]
Fits generated points with the kernel and compares with the reference. Prints for each family how
many cases were compared, the largest deviation of each parameter in metres and radians with a !
if one is above its limit, and how many cases the kernel refused.";

#[derive(Default)]
struct Row {
    compared: u32,
    worst: BTreeMap<Parameter, (f64, bool)>,
    refused: BTreeMap<&'static str, u32>,
}

/// Whether every deviation is within its limit.
fn table(plan: &Plan<'_>) -> Result<bool, TruthError> {
    let kernel = fid_kernel::table().map_err(|_| TruthError::Member("kernel table"))?;
    let limits = Limits::load()?;
    let mut rows: BTreeMap<String, Row> = BTreeMap::new();
    for case in cases(plan)? {
        let row = rows.entry(case.group).or_default();
        match compare(&kernel, &case.case)? {
            Answer::Refused(code) => *row.refused.entry(code).or_default() += 1,
            Answer::Compared(found) => {
                row.compared += 1;
                for d in found {
                    let worst = row.worst.entry(d.parameter).or_insert((0.0, true));
                    // So that a NaN shows and stays.
                    if d.value > worst.0 || d.value.is_nan() {
                        worst.0 = d.value;
                    }
                    worst.1 &= limits.hold(&d);
                }
            }
        }
    }
    for (group, row) in &rows {
        let worst = row.worst.iter().map(|(p, (x, ok))| format!(" {}={x:.1e}{}", p.name(), if *ok { "" } else { "!" }));
        let refused = row.refused.iter().map(|(code, n)| format!(" {n} refused ({code})"));
        println!("{group:30} {:4}{}", row.compared, worst.chain(refused).collect::<String>());
    }
    Ok(rows.values().flat_map(|r| r.worst.values()).all(|(_, ok)| *ok))
}

/// The options, or what is wrong with them.
fn options(args: &[String]) -> Result<Plan<'_>, String> {
    let mut plan = Plan { cases: 3, seed: 1, extent: 0.1, family: "" };
    for pair in args.chunks(2) {
        let [flag, value] = pair else { return Err(format!("missing value for {}", pair.concat())) };
        let bad = || format!("{flag} does not take {value:?}");
        match flag.as_str() {
            "--cases" => plan.cases = value.parse().ok().filter(|n| *n > 0).ok_or_else(bad)?,
            "--seed" => plan.seed = value.parse().map_err(|_| bad())?,
            "--extent" => plan.extent = value.parse().map_err(|_| bad())?,
            "--family" => plan.family = value,
            _ => return Err(format!("unknown option: {flag}")),
        }
    }
    Ok(plan)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let plan = match options(&args) {
        Ok(plan) => plan,
        Err(why) => {
            eprintln!("{why}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match table(&plan) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(1)
        }
    }
}
