//! Makes drafts and candidates of reference data releases (spec node `UNC.RDL.GEN.MAKE`).

use fid_rdl_gen::make::{candidate, generate, write_draft};
use std::path::Path;
use std::process::ExitCode;

const USAGE: &str = "\
usage: fid-rdl-make draft --seed <n> --cases <n> [--family <name> ...] --out <dir>
       fid-rdl-make candidate --draft <dir> --oracle <file> --name <name> --out <dir>

draft      generates <cases> cases at every grid point of the families named (all if there is none)
           and writes records/ and inputs/. Then run tools/rdl/cross_check.py on <dir>.
candidate  enters the cross-checks and writes a release directory. The name needs a pre-release
           part, such as rdl-release-0.1.0-draft.1.";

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

/// `Err` holds what is wrong with the command line, `Ok(Err)` why the work failed.
fn run(args: &[String]) -> Result<Result<String, String>, String> {
    match args.split_first().map(|(command, rest)| (command.as_str(), rest)) {
        Some(("draft", rest)) => {
            let [seed, cases, families, out] = options(rest, ["--seed", "--cases", "--family", "--out"])?;
            let seed = one(&seed, "--seed")?.parse().map_err(|_| "--seed is not a whole number".to_string())?;
            let cases = one(&cases, "--cases")?.parse().map_err(|_| "--cases is not a whole number".to_string())?;
            let out = one(&out, "--out")?;
            let made = generate(seed, cases, &families);
            let written = made.and_then(|made| write_draft(Path::new(&out), &made).map(|()| made.len()));
            Ok(written.map(|n| format!("{n} records without a cross-check in {out}")).map_err(|e| e.to_string()))
        }
        Some(("candidate", rest)) => {
            let [draft, oracle, name, out] = options(rest, ["--draft", "--oracle", "--name", "--out"])?;
            let (draft, oracle) = (one(&draft, "--draft")?, one(&oracle, "--oracle")?);
            let (name, out) = (one(&name, "--name")?, one(&out, "--out")?);
            let made = candidate(Path::new(&draft), Path::new(&oracle), &name);
            let written = made.and_then(|made| made.write(Path::new(&out)).map(|()| made.release));
            Ok(written
                .map(|r| {
                    format!("{} with {} data sets, suite digest {}", r.name(), r.members().len(), r.suite_digest())
                })
                .map_err(|e| e.to_string()))
        }
        _ => Err("expected draft or candidate".to_string()),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(Ok(done)) => {
            println!("{done}");
            ExitCode::SUCCESS
        }
        Ok(Err(failed)) => {
            eprintln!("fid-rdl-make: {failed}");
            ExitCode::from(1)
        }
        Err(usage) => {
            eprintln!("fid-rdl-make: {usage}\n{USAGE}");
            ExitCode::from(2)
        }
    }
}
