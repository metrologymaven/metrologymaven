//! Read-only MIG.PROJ.PROFILE and MIG.SRC.GATE build checks.
use fid_mig::{
    cover::taxo,
    proj::profile,
    src::{gate, reg},
};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    process::ExitCode,
};

const USAGE: &str = "usage: cargo xtask mig profile-check --profiles <dir> --taxonomies <dir> --sources <json>\n\
       cargo xtask mig sources-gate-check --register <json> --manifest <json>";

fn read(p: &Path, max: usize) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    File::open(p)
        .and_then(|f| f.take(max as u64 + 1).read_to_end(&mut bytes))
        .map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(bytes)
}

fn json_files(p: &Path) -> Result<Vec<PathBuf>, String> {
    let mut files = Vec::new();
    for entry in fs::read_dir(p).map_err(|e| format!("{}: {e}", p.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        if entry.file_type().map_err(|e| e.to_string())?.is_file()
            && entry.path().extension().is_some_and(|e| e == "json")
        {
            if files.len() >= 1024 {
                return Err("too many migration files".into());
            }
            files.push(entry.path());
        }
    }
    if files.is_empty() {
        return Err(format!("{}: no JSON files", p.display()));
    }
    files.sort();
    Ok(files)
}

fn check(args: &[String]) -> Result<Vec<String>, String> {
    let (task, options) = args.split_first().ok_or(USAGE)?;
    let mut paths = BTreeMap::new();
    for pair in options.chunks(2) {
        let [key, value] = pair else {
            return Err(USAGE.into());
        };
        if paths.insert(key.as_str(), Path::new(value)).is_some() {
            return Err(USAGE.into());
        }
    }
    let profile_check = task == "profile-check";
    let register = paths.remove(if profile_check { "--sources" } else { "--register" }).ok_or(USAGE)?;
    let sources = read(register, reg::MAX_REGISTER_BYTES)?;
    let reg = match reg::load(&sources) {
        Ok(reg) => reg,
        Err(errors) => return Ok(errors.iter().map(ToString::to_string).collect()),
    };
    if !profile_check {
        let manifest = paths.remove("--manifest").ok_or(USAGE)?;
        if !paths.is_empty() {
            return Err(USAGE.into());
        }
        return Ok(gate::check(&reg, &read(manifest, reg::MAX_MANIFEST_BYTES)?, gate::MIG_COMMAND_INPUTS)
            .unwrap_or_else(|e| vec![e.to_owned()]));
    }
    let profiles = paths.remove("--profiles").ok_or(USAGE)?;
    let taxonomies = paths.remove("--taxonomies").ok_or(USAGE)?;
    if !paths.is_empty() {
        return Err(USAGE.into());
    }
    let mut tables = BTreeMap::new();
    let mut errors = Vec::new();
    for p in json_files(taxonomies)? {
        let name = p.display().to_string();
        let (tax, findings) = taxo::parse_taxonomy(&name, &read(&p, taxo::MAX_TAXONOMY_BYTES)?);
        if let Some(tax) = tax.filter(|_| findings.is_empty()) {
            if tables.insert(tax.format_id.clone(), tax).is_some() {
                errors.push(format!("PROFILE-CONSTRUCT duplicate {name}"));
            }
        } else {
            errors.push(format!("PROFILE-CONSTRUCT malformed {name}"));
        }
    }
    for p in json_files(profiles)? {
        match profile::load(&read(&p, profile::MAX_BYTES)?, &reg) {
            Err(e) => errors.push(format!("{e} {}", p.display())),
            Ok(profile) => match tables.get(&profile.format_id) {
                None => errors.push(format!("PROFILE-CONSTRUCT {} {}", profile.id, profile.format_id)),
                Some(tax) => {
                    if let Err(e) = profile::check(&profile, tax) {
                        errors.push(e);
                    }
                }
            },
        }
    }
    Ok(errors)
}

pub(super) fn run(args: &[String]) -> ExitCode {
    match check(args) {
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(2)
        }
        Ok(errors) => {
            for e in &errors {
                println!("{e}");
            }
            println!("{}: {} findings", args.first().map_or("mig", String::as_str), errors.len());
            if errors.is_empty() {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
    }
}
