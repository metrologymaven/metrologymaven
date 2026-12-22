//! Whether Windows, macOS and `rpm` accept what they are given (spec node `ECO.REL.SIGN.OSSIGN`).
//!
//! 1. `cargo xtask rel os-check` runs on each system and lets its own tool look at every file that needs a
//!    signature there: the package, and every program in it. It writes `os-check-<system>.json`.
//!    - Windows: `Get-AuthenticodeSignature` has to say `Valid`, of this publisher, with a timestamp.
//!    - macOS: `codesign --verify --strict` has to accept it, of this team, with the hardened runtime and a
//!      timestamp, and `codesign --check-notarization` has to find it notarised. It may have no entitlements.
//!    - Linux: `rpmkeys --checksig` with nothing but the packaging key in its list. Without
//!      `_pkgverify_level all` it accepts a package that has no signature.
//! 2. `cargo xtask rel os-readiness` puts these together to `os-readiness.json`, which the gate `os-sign` and
//!    `rel sign` read. It measures every file again: a finding counts for the digest it was made for.
//!
//! Whose signature it has to be is in `release/os-publishers.toml`. In the mode `test` the publisher is given
//! in the call, a timestamp and notarisation are not asked for, and the verdict is never `pass` for a beta,
//! stable or lts release. Nightly builds have no signature of a system, and the verdict says so.
//!
//! What a tool prints is read strictly: an answer that is not understood is a bad signature.

use crate::qual::input;
use crate::rel::same::{self, Differ};
use crate::rel::sign::changes_when_signed;
use crate::rel::version::Channel;
use fid_canon::{digest_bytes, parse_with_limits, to_canonical_bytes, CValue};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

pub const USAGE: &str =
    "usage: cargo xtask rel os-check --system windows|macos|rpm --manifest <release-manifest.json> \
     --artefacts <dir> --mode production --out <dir>\n       \
     cargo xtask rel os-check ... --mode test --publisher <text> [--key <public key of the .rpm>] --out <dir>\n       \
     cargo xtask rel os-readiness --channel nightly|beta|stable|lts --manifest <release-manifest.json> \
     --artefacts <dir> --checks <dir> --out <dir>";
const PUBLISHERS: &str = "release/os-publishers.toml";
const READINESS: &str = "os-readiness.json";

type Obj = BTreeMap<String, CValue>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum System {
    Windows,
    Macos,
    Rpm,
}

impl System {
    const ALL: [System; 3] = [System::Windows, System::Macos, System::Rpm];

    pub fn name(self) -> &'static str {
        match self {
            System::Windows => "windows",
            System::Macos => "macos",
            System::Rpm => "rpm",
        }
    }

    /// Whose tools look at a file of the release.
    pub fn of(name: &str, os: &str) -> Option<System> {
        match os {
            _ if name.ends_with(".spdx.json") || !changes_when_signed(name, os) => None,
            "windows" => Some(System::Windows),
            "macos" => Some(System::Macos),
            _ => Some(System::Rpm),
        }
    }
}

/// What a system has to find.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wanted {
    pub publisher: String,
    /// The public packaging key, for `.rpm`.
    pub key: Option<PathBuf>,
    /// Also a timestamp, and for macOS notarisation and the hardened runtime.
    pub production: bool,
}

// ------------------------------------------------------------------ what the tools say

/// Judges the three lines that [`WINDOWS`] prints: status, publisher, whether there is a timestamp.
pub fn windows_answer(out: &str, wanted: &Wanted) -> Result<(), String> {
    let lines: Vec<&str> = out.lines().map(str::trim_end).collect();
    let [status, publisher, timestamp] = lines.as_slice() else { return Err("no answer of Windows".into()) };
    if *status != "status=Valid" {
        return Err(format!("Windows says {status}"));
    }
    if publisher.strip_prefix("publisher=") != Some(&wanted.publisher) {
        return Err(format!("another {publisher}"));
    }
    if wanted.production && *timestamp != "timestamp=yes" {
        return Err("no timestamp: the signature ends with the certificate".into());
    }
    Ok(())
}

/// The path is given in a variable, so nothing in it is read as a command.
const WINDOWS: &str = "$ErrorActionPreference='Stop'; \
    $s = Get-AuthenticodeSignature -LiteralPath $env:OS_CHECK_FILE; \
    \"status=$($s.Status)\"; \
    \"publisher=$(if ($s.SignerCertificate) { $s.SignerCertificate.Subject })\"; \
    \"timestamp=$(if ($s.TimeStamperCertificate) { 'yes' } else { 'no' })\"";

/// Judges what `codesign -d --verbose=4` writes about a file that it has verified.
pub fn macos_answer(out: &str, wanted: &Wanted) -> Result<(), String> {
    let value = |key: &str| {
        let mut all = out.lines().filter_map(|l| l.strip_prefix(key)?.strip_prefix('='));
        // One of a kind; a second one is not understood.
        all.next().filter(|_| all.next().is_none())
    };
    if !wanted.production && wanted.publisher == "adhoc" {
        return if value("Signature") == Some("adhoc") { Ok(()) } else { Err("not an ad-hoc signature".into()) };
    }
    match value("TeamIdentifier") {
        Some(team) if team == wanted.publisher => {}
        other => return Err(format!("another team: {}", other.unwrap_or("none"))),
    }
    if wanted.production {
        // `CodeDirectory v=20500 size=... flags=0x10000(runtime) hashes=...`
        let directory = out.lines().find(|l| l.starts_with("CodeDirectory "));
        let flags = directory.and_then(|l| l.split(' ').find_map(|w| w.strip_prefix("flags=")));
        let names = flags.and_then(|f| f.split_once('(')?.1.strip_suffix(')'));
        if !names.is_some_and(|n| n.split(',').any(|n| n == "runtime")) {
            return Err("no hardened runtime".into());
        }
        if value("Timestamp").is_none() {
            return Err("no timestamp of Apple".into());
        }
    }
    Ok(())
}

/// Judges what `codesign -d --entitlements - --xml` writes. Entitlements can switch off protections of the
/// system. None is approved, since our programs need none.
pub fn no_entitlements(ok: bool, out: &str) -> Result<(), String> {
    match (ok, out.trim()) {
        (true, "") => Ok(()),
        (true, _) => Err("it has entitlements, and none is approved".into()),
        (false, _) => Err("its entitlements cannot be read".into()),
    }
}

fn run(program: &str, arguments: &[&str], file: &Path) -> Result<(bool, String), String> {
    let mut c = Command::new(program);
    c.args(arguments).env("OS_CHECK_FILE", file).env("LC_ALL", "C");
    // Set by PowerShell 7 for itself; with it Windows PowerShell does not find its own commands.
    c.env_remove("PSModulePath");
    let o = c.output().map_err(|e| format!("{program}: {e}"))?;
    let text = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    Ok((o.status.success(), text))
}

fn first_line(s: &str) -> &str {
    s.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("no answer")
}

/// Lets the system look at one file.
fn look(system: System, file: &Path, wanted: &Wanted, work: &Path) -> Result<(), String> {
    let path = file.to_str().ok_or("a path that is no text")?;
    match system {
        System::Windows => {
            let (ok, out) = run("powershell", &["-NoProfile", "-NonInteractive", "-Command", WINDOWS], file)?;
            if !ok {
                return Err(first_line(&out).to_string());
            }
            windows_answer(&out, wanted)
        }
        System::Macos => {
            let mut check = vec!["--verify", "--strict"];
            if wanted.production {
                check.extend(["--check-notarization", "-R=notarized"]);
            }
            check.push(path);
            let (ok, out) = run("codesign", &check, file)?;
            if !ok {
                return Err(first_line(&out).to_string());
            }
            macos_answer(&run("codesign", &["-d", "--verbose=4", path], file)?.1, wanted)?;
            // Only the entitlements are on standard output.
            let mut c = Command::new("codesign");
            c.args(["-d", "--entitlements", "-", "--xml", path]).env("LC_ALL", "C");
            let o = c.output().map_err(|e| format!("codesign: {e}"))?;
            no_entitlements(o.status.success(), &String::from_utf8_lossy(&o.stdout))
        }
        System::Rpm => {
            let list = work.join("rpm-keys");
            let list = list.to_str().ok_or("a path that is no text")?;
            let (ok, out) =
                run("rpmkeys", &["--dbpath", list, "--define", "_pkgverify_level all", "--checksig", path], file)?;
            if ok {
                Ok(())
            } else {
                Err(first_line(&out).to_string())
            }
        }
    }
}

/// A list for `rpmkeys` with the packaging key and no other. The fingerprint is that of the key.
fn rpm_keys(wanted: &Wanted, work: &Path) -> Result<(), String> {
    let key = wanted.key.as_deref().ok_or("no packaging key")?;
    let (_, shown) = run("gpg", &["--batch", "--show-keys", "--with-colons", key.to_str().unwrap_or("")], key)?;
    let keys = shown.lines().filter(|l| l.starts_with("pub:")).count();
    let first = shown.lines().find_map(|l| l.strip_prefix("fpr:")).map(|l| l.trim_matches(':'));
    if keys != 1 || first != Some(wanted.publisher.as_str()) {
        return Err(format!("{} is not the key {}", key.display(), wanted.publisher));
    }
    let list = work.join("rpm-keys");
    std::fs::create_dir(&list).map_err(|e| e.to_string())?;
    let list = list.to_str().ok_or("a path that is no text")?;
    match run("rpmkeys", &["--dbpath", list, "--import", key.to_str().unwrap_or("")], key)? {
        (true, _) => Ok(()),
        (false, out) => Err(format!("rpmkeys --import: {}", first_line(&out))),
    }
}

// ------------------------------------------------------------------ files

fn object(path: &Path) -> Result<Obj, String> {
    match parse_with_limits(&input::read(path)?, input::MAX_INPUT_BYTES, 32) {
        Ok(CValue::Obj(o)) => Ok(o),
        Ok(_) => Err(format!("{}: not an object", path.display())),
        Err(e) => Err(format!("{}: {}", path.display(), e.code())),
    }
}

fn text<'a>(o: &'a Obj, key: &str) -> Option<&'a str> {
    match o.get(key) {
        Some(CValue::Str(s)) => Some(s),
        _ => None,
    }
}

fn row(rows: &[(&str, &str)]) -> Obj {
    rows.iter().map(|(k, v)| (k.to_string(), CValue::Str(v.to_string()))).collect()
}

/// The files that need a signature of a system, by the manifest.
fn needing(manifest: &Path) -> Result<Vec<(String, System)>, String> {
    let o = object(manifest)?;
    let Some(CValue::Arr(rows)) = o.get("artefacts") else { return Err(format!("{}: no files", manifest.display())) };
    let mut out = Vec::new();
    for r in rows {
        let CValue::Obj(r) = r else { return Err(format!("{}: a file is not an object", manifest.display())) };
        let name = text(r, "name").filter(|n| crate::rel::sums::is_valid_name(n)).ok_or("a file without a name")?;
        out.extend(System::of(name, text(r, "os").unwrap_or("")).map(|s| (name.to_string(), s)));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

/// Looks at one file of the release and at every program in it. The answer is why it is bad.
fn check_file(
    system: System,
    name: &str,
    file: &Path,
    bytes: &[u8],
    wanted: &Wanted,
    work: &Path,
) -> Result<(), String> {
    // Archives carry no signature of their own.
    if !name.ends_with(".zip") && !name.ends_with(".tar.gz") {
        look(system, file, wanted, work)?;
    }
    if system == System::Rpm {
        return Ok(());
    }
    let programs = same::programs(name, bytes).map_err(|e: Differ| e.to_string())?;
    if programs.is_empty() {
        return Err("there is no program in it".into());
    }
    for (i, (inside, program)) in programs.iter().enumerate() {
        if system == System::Macos {
            // As our own reader sees it, whatever the tool says.
            same::check_macos_signature(program).map_err(|e| format!("{inside}: {e}"))?;
        }
        // The name of a file decides how Windows reads it.
        let at = work.join(format!("{i}{}", if system == System::Windows { ".exe" } else { "" }));
        std::fs::write(&at, program).map_err(|e| e.to_string())?;
        look(system, &at, wanted, work).map_err(|e| format!("{inside}: {e}"))?;
        std::fs::remove_file(&at).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// A folder of its own, removed at the end.
struct Work(PathBuf);

impl Work {
    fn new() -> Result<Work, String> {
        let time = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("fid-os-check-{}-{time}", std::process::id()));
        std::fs::create_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        Ok(Work(dir))
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// What a system finds of its files in `artefacts`.
pub fn check(system: System, manifest: &Path, artefacts: &Path, wanted: &Wanted) -> Result<Vec<u8>, String> {
    let work = Work::new()?;
    if system == System::Rpm {
        rpm_keys(wanted, &work.0)?;
    }
    let mut files = Vec::new();
    for (name, _) in needing(manifest)?.into_iter().filter(|(_, s)| *s == system) {
        let file = artefacts.join(&name);
        let bytes = std::fs::read(&file).map_err(|e| format!("{name}: {e}"))?;
        let found = check_file(system, &name, &file, &bytes, wanted, &work.0);
        let mut r = row(&[("name", &name), ("sha256", digest_bytes(&bytes).to_string().trim_start_matches("sha256:"))]);
        r.insert("signature".into(), CValue::Str(if found.is_ok() { "verified" } else { "bad" }.into()));
        if let Err(why) = found {
            r.insert("reason".into(), CValue::Str(why));
        }
        files.push(CValue::Obj(r));
    }
    let mode = if wanted.production { "production" } else { "test" };
    let mut o = row(&[("mode", mode), ("publisher", &wanted.publisher), ("system", system.name())]);
    o.insert("files".into(), CValue::Arr(files));
    to_canonical_bytes(&CValue::Obj(o)).map_err(|e| e.to_string())
}

/// `os-readiness.json` of a release, and whether it passes.
pub fn readiness(
    channel: Channel,
    manifest: &Path,
    artefacts: &Path,
    checks: &Path,
) -> Result<(Vec<u8>, bool), String> {
    let needing = needing(manifest)?;
    let mut o = row(&[("channel", channel.name())]);
    if channel == Channel::Nightly {
        // Nobody signs these; the gate does not ask, and people are told.
        o.extend(row(&[("mode", "test"), ("verdict", "pass")]));
        o.insert("unsigned_os".into(), CValue::Bool(true));
        o.insert("files".into(), CValue::Arr(Vec::new()));
        return Ok((to_canonical_bytes(&CValue::Obj(o)).map_err(|e| e.to_string())?, true));
    }
    let (mut rows, mut reasons, mut production) = (Vec::new(), Vec::new(), true);
    for system in System::ALL {
        let mine: Vec<&String> = needing.iter().filter(|(_, s)| *s == system).map(|(n, _)| n).collect();
        let path = checks.join(format!("os-check-{}.json", system.name()));
        let mut all = true;
        let report = if path.is_file() { object(&path)? } else { Obj::new() };
        let of_system = text(&report, "system") == Some(system.name());
        if !mine.is_empty() && !of_system {
            reasons.push(format!("nobody looked at the files of {}", system.name()));
            all = false;
        }
        if of_system {
            production &= text(&report, "mode") == Some("production");
        }
        let empty = Vec::new();
        let found = match report.get("files") {
            Some(CValue::Arr(rows)) if of_system => rows,
            _ => &empty,
        };
        for name in &mine {
            let bytes = std::fs::read(artefacts.join(name)).map_err(|e| format!("{name}: {e}"))?;
            let digest = digest_bytes(&bytes).to_string();
            let sha256 = digest.trim_start_matches("sha256:");
            let answers: Vec<&Obj> = found
                .iter()
                .filter_map(|r| if let CValue::Obj(r) = r { Some(r) } else { None })
                .filter(|r| text(r, "name") == Some(name) && text(r, "sha256") == Some(sha256))
                .collect();
            let good = !answers.is_empty() && answers.iter().all(|r| text(r, "signature") == Some("verified"));
            if !good {
                let why = answers.iter().find_map(|r| text(r, "reason")).unwrap_or("nobody looked at this file");
                reasons.push(format!("{name}: {why}"));
                all = false;
            }
            let signature = if good { "verified" } else { "bad" };
            rows.push(CValue::Obj(row(&[("name", name), ("sha256", sha256), ("signature", signature)])));
        }
        let found = match (mine.is_empty(), all) {
            (true, _) => "none",
            (false, true) => "verified",
            (false, false) => "bad",
        };
        o.insert(format!("{}_signatures", system.name()), CValue::Str(found.into()));
        if mine.is_empty() {
            reasons.push(format!("the release has no file for {}", system.name()));
        }
    }
    if !production {
        reasons.push("signed with test certificates".into());
    }
    let pass = reasons.is_empty();
    o.extend(row(&[
        ("mode", if production { "production" } else { "test" }),
        ("verdict", if pass { "pass" } else { "block" }),
    ]));
    o.insert("files".into(), CValue::Arr(rows));
    o.insert("reasons".into(), CValue::Arr(reasons.into_iter().map(CValue::Str).collect()));
    Ok((to_canonical_bytes(&CValue::Obj(o)).map_err(|e| e.to_string())?, pass))
}

/// The entry of a system in `release/os-publishers.toml`.
pub fn published(file: &Path, system: System) -> Result<Wanted, String> {
    let bytes = input::read(file)?;
    let toml: toml::Table = String::from_utf8_lossy(&bytes).parse().map_err(|e| format!("{}: {e}", file.display()))?;
    let get = |key: &str| toml.get(system.name())?.get(key)?.as_str().map(str::trim).filter(|s| !s.is_empty());
    let publisher = get("publisher").ok_or_else(|| {
        format!("{} names no publisher for {}: the project has no certificate yet", file.display(), system.name())
    })?;
    let key = match system {
        System::Rpm => Some(PathBuf::from(get("key").ok_or("no packaging key is named")?)),
        _ => None,
    };
    Ok(Wanted { publisher: publisher.to_string(), key, production: true })
}

/// `rel os-check` and `rel os-readiness`; `args` begins with the subcommand.
pub fn cli(args: &[String]) -> ExitCode {
    let usage = || {
        eprintln!("{USAGE}");
        ExitCode::from(2)
    };
    let mut o: BTreeMap<&str, &str> = BTreeMap::new();
    let mut it = args.iter().skip(1).map(String::as_str);
    while let Some(key) = it.next() {
        match it.next() {
            Some(v) if key.starts_with("--") && !v.is_empty() && o.insert(key, v).is_none() => {}
            _ => return usage(),
        }
    }
    let only = |known: &[&str]| o.keys().all(|k| known.contains(k));
    let (Some(manifest), Some(artefacts), Some(out)) = (o.get("--manifest"), o.get("--artefacts"), o.get("--out"))
    else {
        return usage();
    };
    let (manifest, artefacts, out) = (Path::new(manifest), Path::new(artefacts), Path::new(out));
    let done = if args.first().map(String::as_str) == Some("os-check") {
        let system = System::ALL.into_iter().find(|s| Some(&s.name()) == o.get("--system"));
        let (Some(system), true) =
            (system, only(&["--system", "--manifest", "--artefacts", "--mode", "--publisher", "--key", "--out"]))
        else {
            return usage();
        };
        let wanted = match (o.get("--mode").copied(), o.get("--publisher")) {
            (Some("production"), None) if !o.contains_key("--key") => published(Path::new(PUBLISHERS), system),
            (Some("test"), Some(p)) => {
                Ok(Wanted { publisher: p.to_string(), key: o.get("--key").map(PathBuf::from), production: false })
            }
            _ => return usage(),
        };
        wanted.and_then(|w| check(system, manifest, artefacts, &w)).map(|b| {
            let good = !String::from_utf8_lossy(&b).contains("\"signature\":\"bad\"");
            (format!("os-check-{}.json", system.name()), b, good)
        })
    } else {
        let channel = o.get("--channel").and_then(|c| Channel::parse(c));
        let (Some(channel), Some(checks), true) =
            (channel, o.get("--checks"), only(&["--channel", "--manifest", "--artefacts", "--checks", "--out"]))
        else {
            return usage();
        };
        readiness(channel, manifest, artefacts, Path::new(checks)).map(|(b, pass)| (READINESS.to_string(), b, pass))
    };
    match done.and_then(|(name, bytes, good)| {
        println!("{}", String::from_utf8_lossy(&bytes));
        input::write_files(out, &[(&name, bytes)]).map(|()| good)
    }) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("OSSIGN-INPUT {e}");
            ExitCode::from(2)
        }
    }
}
