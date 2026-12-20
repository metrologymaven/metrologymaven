//! Entry points forwarded by cargo xtask plat-hw.
use fid_platform::{
    bench_compare::{self, Release},
    bench_schema, hw_profile, matrix,
    os_eol::Date,
    plat_hw_suite, ref_machines,
};
use std::{collections::BTreeMap, fs, io::Read, path::Path, process::ExitCode};

fn read(path: impl AsRef<Path>, max: usize) -> Result<Vec<u8>, String> {
    let path = path.as_ref();
    let mut bytes = vec![];
    fs::File::open(path)
        .and_then(|f| f.take(max as u64 + 1).read_to_end(&mut bytes))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if bytes.len() > max {
        return Err(format!("{} exceeds {max} bytes", path.display()));
    }
    Ok(bytes)
}

pub fn cli(cmd: &str, args: &[String]) -> ExitCode {
    match run(cmd, args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
fn run(cmd: &str, args: &[String]) -> Result<(), String> {
    let mut flags = BTreeMap::new();
    let mut it = args.iter().map(String::as_str);
    while let Some(k) = it.next() {
        let v = if k == "--check" {
            ""
        } else {
            it.next().filter(|s| !s.starts_with("--")).ok_or("expected flag value")?
        };
        if flags.insert(k, v).is_some() {
            return Err(format!("duplicate flag {k}"));
        }
    }
    let allowed: &[&str] = match cmd {
        "compare" => &["--machines", "--suite", "--previous", "--current", "--threshold", "--out"],
        "check-suite" => &["--suite", "--catalogue", "--previous"],
        "machines-page" => &["--machines", "--out", "--check", "--profiles"],
        "validate-machines" => &["--machines", "--profiles"],
        _ => return Err("unknown plat-hw command".into()),
    };
    if let Some(k) = flags.keys().find(|k| !allowed.contains(k)) {
        return Err(format!("unknown flag {k}"));
    }
    let suite =
        |path: &str| bench_schema::parse_suite(&read(path, bench_schema::MAX_BYTES)?).map_err(|e| e.to_string());
    let suite_path = flags.get("--suite").copied().unwrap_or(bench_schema::SUITE_DEFAULT_PATH);
    if cmd == "check-suite" {
        let prev = flags.get("--previous").map(|s| suite(s)).transpose()?;
        let cat = read(flags.get("--catalogue").copied().unwrap_or("datasets.toml"), bench_schema::MAX_BYTES)?;
        let budget = plat_hw_suite::check_suite(&suite(suite_path)?, &cat, prev.as_ref())?;
        println!("{budget} / 900 seconds");
        return Ok(());
    }
    let reg = ref_machines::parse(&read(
        flags.get("--machines").copied().unwrap_or("platform/ref-machines.toml"),
        ref_machines::MAX_BYTES,
    )?)?;
    if cmd == "compare" {
        let current = release(Path::new(flags.get("--current").ok_or("expected --current")?))?;
        let previous = release(Path::new(flags.get("--previous").ok_or("expected --previous")?))?;
        let threshold =
            flags.get("--threshold").copied().unwrap_or("0.10").parse().map_err(|_| "expected numeric threshold")?;
        let bytes = bench_compare::compare(&current, &previous, &reg, &suite(suite_path)?, threshold)?;
        return fs::write(flags.get("--out").copied().unwrap_or("bench-regressions.json"), bytes)
            .map_err(|e| e.to_string());
    }
    let profiles = hw_profile::parse(&read(
        flags.get("--profiles").copied().unwrap_or(hw_profile::DEFAULT_PATH),
        hw_profile::MAX_BYTES,
    )?)
    .map_err(|e| e.to_string())?;
    let matrix = matrix::parse(include_bytes!("../../../platform/support-matrix.toml")).map_err(|e| e.to_string())?;
    reg.validate(&profiles, &matrix)?;
    if cmd == "machines-page" {
        let path = flags.get("--out").copied().unwrap_or("docs/benchmarks/reference-machines.md");
        let page = reg.page();
        if flags.contains_key("--check") {
            if read(path, 1024 * 1024)? != page.as_bytes() {
                return Err(format!("stale machines page {path}"));
            }
        } else {
            fs::write(path, page).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

fn release(dir: &Path) -> Result<Release, String> {
    let date_bytes = read(dir.join("release-date.txt"), 64)?;
    let date = Date::parse(std::str::from_utf8(&date_bytes).map_err(|e| e.to_string())?.trim())
        .ok_or("invalid release-date.txt")?;
    let mut results = Vec::new();
    let mut budget = 64 * 1024 * 1024;
    for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
        let path = entry.map_err(|e| e.to_string())?.path();
        if !path.extension().is_some_and(|ext| ext == "json")
            || path.ends_with("bench-regressions.json")
            || path.ends_with("bench-runs.json")
        {
            continue;
        }
        if results.len() >= 1024 {
            return Err("too many results".into());
        }
        let bytes = read(&path, bench_schema::MAX_BYTES.min(budget))?;
        budget -= bytes.len();
        results.push(bench_schema::validate_result(&bytes).map_err(|e| format!("{}: {e}", path.display()))?);
    }
    Ok(Release { date, results })
}
