//! Makes drafts and candidates of reference data releases (spec node `UNC.RDL.GEN.MAKE`).

use fid_rdl_gen::make::{candidate, generate, write_draft, MakeError};
use fid_rdl_gen::GeneratedCase;
use std::path::Path;
use std::process::ExitCode;

const USAGE: &str = "\
usage: fid-rdl-make draft --seed <n> --cases <n> [--family <name> ...] --out <dir>
       fid-rdl-make candidate --seed <n> --cases <n> [--family <name> ...] --oracle <file>
                    --name <name> --out <dir>

draft      generates <cases> cases at every grid point of the families named (all if there is none)
           and writes records/ and inputs/. Then run tools/rdl/cross_check.py on <dir>.
candidate  makes the same cases again, enters the results of the cross-check and writes a release
           directory. The name has to be like rdl-release-0.1.0-candidate.1.
The program returns 1 if the work fails and 2 for a wrong command line.";

/// The values of `names` in `args`.
fn options<const N: usize>(args: &[String], names: [&str; N]) -> Result<[Vec<String>; N], String> {
    let mut out = [const { Vec::new() }; N];
    let mut rest = args.iter();
    while let Some(flag) = rest.next() {
        let at = names.iter().position(|n| n == flag).ok_or_else(|| format!("unknown option {flag}"))?;
        let value = rest.next().ok_or_else(|| format!("{flag} needs a value"))?;
        out[at].push(value.clone());
    }
    Ok(out)
}

fn one(values: &[String], name: &str) -> Result<String, String> {
    match values {
        [value] => Ok(value.clone()),
        _ => Err(format!("{name} is needed once")),
    }
}

/// What went wrong: with the command line, or with the work.
enum Failure {
    Usage(String),
    Work(String),
}

impl From<String> for Failure {
    fn from(text: String) -> Self {
        Failure::Usage(text)
    }
}

impl From<MakeError> for Failure {
    fn from(error: MakeError) -> Self {
        let text = error.to_string();
        if error.is_usage() {
            Failure::Usage(text)
        } else {
            Failure::Work(text)
        }
    }
}

fn cases(seed: &[String], cases: &[String], families: &[String]) -> Result<Vec<GeneratedCase>, Failure> {
    let seed = one(seed, "--seed")?.parse().map_err(|_| "--seed is not a whole number".to_string())?;
    let cases = one(cases, "--cases")?.parse().map_err(|_| "--cases is not a whole number".to_string())?;
    if let Some(twice) = families.iter().enumerate().find_map(|(i, f)| families[..i].contains(f).then_some(f)) {
        return Err(Failure::Usage(format!("--family {twice} is there twice")));
    }
    Ok(generate(seed, cases, families)?)
}

fn run(args: &[String]) -> Result<String, Failure> {
    match args.split_first().map(|(command, rest)| (command.as_str(), rest)) {
        Some(("--help" | "-h", [])) => Ok(USAGE.to_string()),
        Some(("draft", rest)) => {
            let [seed, count, families, out] = options(rest, ["--seed", "--cases", "--family", "--out"])?;
            let out = one(&out, "--out")?;
            let made = cases(&seed, &count, &families)?;
            write_draft(Path::new(&out), &made)?;
            Ok(format!("{} records without a cross-check in {out}", made.len()))
        }
        Some(("candidate", rest)) => {
            let names = ["--seed", "--cases", "--family", "--oracle", "--name", "--out"];
            let [seed, count, families, oracle, name, out] = options(rest, names)?;
            let (oracle, name, out) = (one(&oracle, "--oracle")?, one(&name, "--name")?, one(&out, "--out")?);
            let made = candidate(&cases(&seed, &count, &families)?, Path::new(&oracle), &name)?;
            made.write(Path::new(&out))?;
            let r = &made.release;
            Ok(format!("{} with {} data sets, suite digest {}", r.name(), r.members().len(), r.suite_digest()))
        }
        _ => Err(Failure::Usage("expected draft, candidate or --help".to_string())),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(done) => {
            println!("{done}");
            ExitCode::SUCCESS
        }
        Err(Failure::Work(failed)) => {
            eprintln!("fid-rdl-make: {failed}");
            ExitCode::from(1)
        }
        Err(Failure::Usage(wrong)) => {
            eprintln!("fid-rdl-make: {wrong}\n{USAGE}");
            ExitCode::from(2)
        }
    }
}
