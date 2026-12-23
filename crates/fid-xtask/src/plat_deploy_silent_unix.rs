//! `cargo xtask plat-deploy silent-unix --package <file>`: installs and removes one package with the
//! commands of the contract (spec node `PLAT.DEPLOY.SILENT.UNIX`). For a throw-away machine or container.
//!
//! Nobody answers: standard input is a pipe that stays open and never says anything, so a command that asks
//! waits, and one that waits too long is `Blocked`. The checks: exit codes, logs, that something was
//! installed and nothing of it is left, and that the projects and settings of the user and the policy and
//! settings of the machine are the same bytes afterwards. A file of these that is not there yet is made
//! first; for those of the machine that takes an administrator, so for a package that a user installs they
//! have to be there already.
//!
//! Exit 0: passed; 1: a finding; 2: bad usage or input.

use crate::plat_deploy_silent::{command, format_of, load, Contract, Row, CONTRACT};
use sha2::{Digest as _, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, ExitStatus, Stdio};
use std::time::{Duration, Instant};

pub const USAGE: &str = "usage: cargo xtask plat-deploy silent-unix --package <file> --logs <dir> [--contract <file>] \
     [--wrapper <fid-unattended.sh>] [--timeout <seconds>] [--machine-dir <dir>]";
const WRAPPER: &str = "packaging/fid-unattended.sh";
/// REQ-PLAT.DEPLOY.SILENT.UNIX-003.
const TIMEOUT: Duration = Duration::from_secs(600);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Finding {
    /// The command waited for an answer, or for longer than it may.
    Blocked {
        step: &'static str,
        seconds: u64,
    },
    ExitCode {
        step: &'static str,
        code: Option<i32>,
    },
    LogMissing {
        step: &'static str,
    },
    /// The install left no new file.
    NothingInstalled,
    /// A project or a settings file is gone or has other bytes.
    DataChanged {
        step: &'static str,
        path: String,
    },
    PolicyFileRemoved {
        step: &'static str,
    },
    /// Files of the package that a removal left.
    Leftovers {
        paths: Vec<String>,
    },
    /// The test could not be made.
    Setup(String),
}

impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Finding::Blocked { step, seconds } => write!(f, "Blocked {{ step: {step}, seconds: {seconds} }}"),
            Finding::ExitCode { step, code: Some(code) } => write!(f, "ExitCode {{ step: {step}, code: {code} }}"),
            Finding::ExitCode { step, code: None } => write!(f, "ExitCode {{ step: {step}, code: killed }}"),
            Finding::LogMissing { step } => write!(f, "LogMissing {{ step: {step} }}"),
            Finding::NothingInstalled => write!(f, "NothingInstalled"),
            Finding::DataChanged { step, path } => write!(f, "DataChanged {{ step: {step}, path: {path} }}"),
            Finding::PolicyFileRemoved { step } => write!(f, "PolicyFileRemoved {{ step: {step} }}"),
            Finding::Leftovers { paths } => write!(f, "Leftovers {{ {} }}", paths.join(", ")),
            Finding::Setup(why) => write!(f, "{why}"),
        }
    }
}

fn setup(what: &Path, e: impl fmt::Display) -> Finding {
    Finding::Setup(format!("{}: {e}", what.display()))
}

/// What the test needs to know of a package, from its file name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Package {
    /// `linux` or `macos`.
    pub os: &'static str,
    pub format: String,
    /// `metrologymaven-<id>`.
    pub name: String,
    /// The name of an app as people see it.
    pub title: String,
}

/// `metrologymaven-<id>-<version>-<os>-<arch>.<format>`.
pub fn package(file_name: &str) -> Option<Package> {
    let format = format_of(file_name);
    let stem = file_name.strip_suffix(format)?.strip_suffix('.')?;
    let rest = stem.strip_prefix("metrologymaven-")?;
    let digit = |i: &usize| rest.as_bytes().get(i + 1).is_some_and(u8::is_ascii_digit);
    let cut = rest.match_indices('-').map(|(i, _)| i).find(digit)?;
    let id = &rest[..cut];
    let os = match stem.rsplit('-').nth(1)? {
        "macos" => "macos",
        "windows" => return None,
        _ => "linux",
    };
    let first = id.chars().next()?.to_ascii_uppercase();
    Some(Package {
        os,
        format: format.to_string(),
        name: format!("metrologymaven-{id}"),
        title: format!("Metrology Maven {first}{}", &id[1..]),
    })
}

/// Where the test looks.
pub struct Places {
    /// The files of the user and the settings of the machine; `true` is the policy file.
    pub data: Vec<(PathBuf, bool)>,
    /// Folders in which a package may put files.
    pub programs: Vec<PathBuf>,
}

/// The places on this system. `machine` is the folder of `PLAT.DEPLOY.MCONF`.
pub fn places(os: &str, home: &Path, machine: Option<&Path>) -> Places {
    let mac = os == "macos";
    let (settings, default) = if mac {
        (home.join("Library/Application Support/Fiducial"), "/Library/Application Support/Fiducial")
    } else {
        (home.join(".config/fiducial"), "/etc/fiducial")
    };
    let machine = machine.unwrap_or(Path::new(default));
    let programs: &[&str] = if mac { &["/Applications", "/opt", "/usr/local"] } else { &["/opt", "/usr", "/etc"] };
    let mut programs: Vec<PathBuf> = programs.iter().map(PathBuf::from).collect();
    // The rest of a home folder changes by itself, on macOS above all.
    programs.extend([".local", ".config", "Applications", "projects"].iter().map(|d| home.join(d)));
    Places {
        data: vec![
            (home.join("projects/unattended-test/project.json"), false),
            (settings.join("settings.json"), false),
            (machine.join("settings.json"), false),
            (machine.join("policy.toml"), true),
        ],
        programs,
    }
}

fn files(roots: &[PathBuf]) -> Result<BTreeSet<PathBuf>, Finding> {
    let mut out = BTreeSet::new();
    let mut folders: Vec<PathBuf> = roots.iter().filter(|r| r.is_dir()).cloned().collect();
    while let Some(dir) = folders.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            // Not readable for this user, so not written by it either.
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => continue,
            Err(e) => return Err(setup(&dir, e)),
        };
        for entry in entries {
            let entry = entry.map_err(|e| setup(&dir, e))?;
            // Of the entry itself: a link is not followed. An app is one thing, with up to hundreds of
            // thousands of files.
            let app = entry.path().extension().is_some_and(|x| x == "app");
            if entry.file_type().map_err(|e| setup(&entry.path(), e))?.is_dir() && !app {
                folders.push(entry.path());
            } else {
                out.insert(entry.path());
            }
        }
    }
    Ok(out)
}

/// Makes the files of the user and the machine that are not there, and takes the digest of all.
fn data(places: &Places) -> Result<BTreeMap<PathBuf, Vec<u8>>, Finding> {
    let mut out = BTreeMap::new();
    for (path, _) in &places.data {
        if !path.exists() {
            let make = || {
                path.parent().map_or(Ok(()), fs::create_dir_all)?;
                fs::write(path, "{}\n")
            };
            make().map_err(|e| setup(path, format!("cannot make it, so it has to be there before the test: {e}")))?;
        }
        out.insert(path.clone(), digest(path).map_err(|e| setup(path, e))?);
    }
    Ok(out)
}

fn digest(path: &Path) -> std::io::Result<Vec<u8>> {
    Ok(Sha256::digest(fs::read(path)?).to_vec())
}

fn unchanged(places: &Places, before: &BTreeMap<PathBuf, Vec<u8>>, step: &'static str) -> Result<(), Finding> {
    for (path, policy) in &places.data {
        if *policy && !path.exists() {
            return Err(Finding::PolicyFileRemoved { step });
        }
        if digest(path).ok().as_ref() != before.get(path) {
            return Err(Finding::DataChanged { step, path: path.display().to_string() });
        }
    }
    Ok(())
}

/// Runs a command that gets no answer; `None` when it did not end in time and was stopped, with everything
/// that it had started.
fn unattended(words: &[String], timeout: Duration) -> std::io::Result<Option<ExitStatus>> {
    let (program, args) = words.split_first().ok_or(std::io::ErrorKind::InvalidInput)?;
    let mut cmd = Command::new(program);
    cmd.args(args).stdin(Stdio::piped());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    // The pipe stays open as long as `child` has it: `try_wait` does not close it.
    let mut child = cmd.spawn()?;
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        if start.elapsed() >= timeout {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let group = child.id().to_string();
    let _ = Command::new("sh").args(["-c", "kill -s KILL -- \"-$1\"", "sh", &group]).status();
    let _ = child.kill();
    child.wait()?;
    Ok(None)
}

/// Everything about one run.
pub struct Test<'a> {
    pub contract: &'a Contract,
    pub package: &'a Path,
    pub wrapper: &'a Path,
    pub logs: &'a Path,
    pub home: &'a Path,
    pub machine: Option<&'a Path>,
    pub timeout: Duration,
}

impl Test<'_> {
    fn step(&self, step: &'static str, row: &Row, p: &Package, words: &[String]) -> Result<(), Finding> {
        let log = self.logs.join(format!("{}-{}-{step}.log", p.name, p.format));
        match fs::remove_file(&log) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(setup(&log, e)),
            _ => {}
        }
        let of = |path: &Path| path.to_str().map(str::to_string).ok_or_else(|| setup(path, "not a Unicode path"));
        let (file, log_text, wrapper) = (of(self.package)?, of(&log)?, of(self.wrapper)?);
        let words: Vec<String> = command(self.contract, row, words)
            .iter()
            .map(|w| match w.as_str() {
                "fid-unattended.sh" => wrapper.clone(),
                w => w
                    .replace("{log}", &log_text)
                    .replace("{file}", &file)
                    .replace("{name}", &p.name)
                    .replace("{title}", &p.title),
            })
            .collect();
        let status =
            unattended(&words, self.timeout).map_err(|e| Finding::Setup(format!("{}: {e}", words.join(" "))))?;
        let status = status.ok_or(Finding::Blocked { step, seconds: self.timeout.as_secs() })?;
        // A log says how it ended also when it failed.
        let said = fs::read_to_string(&log).map_err(|_| Finding::LogMissing { step })?;
        if !status.success() {
            eprintln!("{said}");
            return Err(Finding::ExitCode { step, code: status.code() });
        }
        if !said.lines().last().is_some_and(|l| l.ends_with(" exit code 0")) {
            return Err(Finding::LogMissing { step });
        }
        Ok(())
    }

    /// Installs, removes and checks. The number of files that the package installed.
    pub fn run(&self) -> Result<usize, Finding> {
        let name = self.package.file_name().and_then(|n| n.to_str());
        let p =
            name.and_then(package).ok_or_else(|| setup(self.package, "not the name of a Linux or macOS package"))?;
        let row = self.contract.rows.iter().find(|r| r.os == p.os && r.format == p.format);
        let row = row.ok_or_else(|| setup(self.package, "the contract has no row for this format"))?;
        let places = places(p.os, self.home, self.machine);
        let before_data = data(&places)?;
        let before = files(&places.programs)?;
        self.step("install", row, &p, &row.install)?;
        let installed = files(&places.programs)?.difference(&before).count();
        if installed == 0 {
            return Err(Finding::NothingInstalled);
        }
        unchanged(&places, &before_data, "install")?;
        self.step("uninstall", row, &p, &row.uninstall)?;
        unchanged(&places, &before_data, "uninstall")?;
        let left = files(&places.programs)?;
        let paths: Vec<String> = left.difference(&before).map(|p| p.display().to_string()).collect();
        if !paths.is_empty() {
            return Err(Finding::Leftovers { paths });
        }
        Ok(installed)
    }
}

/// `plat-deploy silent-unix`.
pub fn cli(args: &[String]) -> ExitCode {
    let mut opts: BTreeMap<&str, &str> = BTreeMap::new();
    let mut ok = args.len().is_multiple_of(2);
    for pair in args.chunks_exact(2) {
        let known = ["--package", "--logs", "--contract", "--wrapper", "--timeout", "--machine-dir"];
        ok &= known.contains(&pair[0].as_str()) && opts.insert(&pair[0], &pair[1]).is_none();
    }
    let timeout = opts.get("--timeout").map_or(Some(TIMEOUT), |s| s.parse().ok().map(Duration::from_secs));
    let (Some(file), Some(logs), Some(timeout), true) = (opts.get("--package"), opts.get("--logs"), timeout, ok) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    let run = || -> Result<usize, Finding> {
        if cfg!(not(unix)) {
            return Err(Finding::Setup("this test is for Linux and macOS".into()));
        }
        let absolute = |p: &str| fs::canonicalize(p).map_err(|e| setup(Path::new(p), e));
        let contract = load(Path::new(opts.get("--contract").unwrap_or(&CONTRACT)), None);
        let contract =
            contract.map_err(|e| Finding::Setup(e.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n")))?;
        let home = std::env::var_os("HOME").map(PathBuf::from).filter(|h| h.is_absolute());
        Test {
            contract: &contract,
            package: &absolute(file)?,
            wrapper: &absolute(opts.get("--wrapper").unwrap_or(&WRAPPER))?,
            logs: &absolute(logs)?,
            home: &home.ok_or_else(|| Finding::Setup("HOME is not set".into()))?,
            machine: opts.get("--machine-dir").map(Path::new),
            timeout,
        }
        .run()
    };
    match run() {
        Ok(n) => {
            println!(
                "silent-unix: {file}: {n} files or apps installed and removed, nothing of the user or the machine changed"
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            println!("silent-unix: {file}: {e}");
            ExitCode::from(if matches!(e, Finding::Setup(_)) { 2 } else { 1 })
        }
    }
}
