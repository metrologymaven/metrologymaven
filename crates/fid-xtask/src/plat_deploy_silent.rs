//! `cargo xtask plat-deploy silent-contract [--check]` and `silent-jobs`: the contract of unattended
//! installs (`platform/silent-contract.toml`), its page and its CI jobs (spec node
//! `PLAT.DEPLOY.SILENT.UNIX`, and `PLAT.DEPLOY.SILENT.WIN` for the Windows table).
//!
//! The page `docs/deploy/silent-install.md` is a pure function of the contract (D0). What does the
//! commands and checks them is [`crate::plat_deploy_silent_unix`], and on Windows `packaging/windows/silent.ps1`,
//! which gets the Windows table from `silent-contract --msi-json`.

use crate::rel::pkg::{self, write_file};
use fid_canon::{to_canonical_bytes, CValue};
use fid_platform_core::matrix::{self, EffectiveTier, OsFamily, Phase, Tier, Version};
use std::collections::BTreeSet;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

pub const CONTRACT: &str = "platform/silent-contract.toml";
pub const PAGE: &str = "docs/deploy/silent-install.md";
const RUNNERS: &str = "platform/ci-runners.toml";
const MATRIX: &str = "platform/support-matrix.toml";
const SCHEMA: i64 = 1;

pub const USAGE: &str = "usage: cargo xtask plat-deploy silent-contract [--check] [--contract <file>] [--plan <file>] [--page <file>]\n       \
     cargo xtask plat-deploy silent-contract --msi-json [--contract <file>]\n       \
     cargo xtask plat-deploy silent-jobs --phase <P> [--matrix <file>] [--runners <file>]";

/// What `rel pkg-linux` and `rel pkg-mac` build: OS family and format.
pub const FORMATS: [(&str, &str); 5] =
    [("linux", "deb"), ("linux", "rpm"), ("linux", "tar.gz"), ("macos", "dmg"), ("macos", "tar.gz")];

/// What is wrong with the contract.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContractError {
    /// Not readable, or not of the expected shape.
    Bad(String),
    /// A package format without a command.
    MissingCommand { format: String, kind: &'static str },
    /// The committed page is not the fresh output.
    Drift { file: String },
}

impl fmt::Display for ContractError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ContractError::Bad(why) => write!(f, "{why}"),
            ContractError::MissingCommand { format, kind } => {
                write!(f, "MissingCommand {{ format: {format}, kind: {kind} }}")
            }
            ContractError::Drift { file } => {
                write!(f, "Drift {{ file: {file} }}: run `cargo xtask plat-deploy silent-contract`")
            }
        }
    }
}

/// The commands of one package format.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// `linux` or `macos`.
    pub os: String,
    pub format: String,
    /// Needs the rights of an administrator.
    pub root: bool,
    /// Runs in the unpacked archive.
    pub unpack: bool,
    pub systems: String,
    pub install: Vec<String>,
    pub uninstall: Vec<String>,
}

/// A property of every `.msi`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Property {
    pub name: String,
    pub example: String,
    pub meaning: String,
}

/// An exit code of Windows Installer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MsiCode {
    pub code: u32,
    pub worked: bool,
    pub meaning: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contract {
    pub msi_install: Vec<String>,
    pub msi_uninstall: Vec<String>,
    pub msi_properties: Vec<Property>,
    pub msi_codes: Vec<MsiCode>,
    pub wrapper: Vec<String>,
    pub unpack: Vec<String>,
    pub rows: Vec<Row>,
}

/// The OS family of the contract for one of the support matrix.
pub fn family(os: OsFamily) -> Option<&'static str> {
    match os {
        OsFamily::Windows => None,
        OsFamily::Macos => Some("macos"),
        _ => Some("linux"),
    }
}

type Table = toml::Table;

fn bad(why: impl Into<String>) -> ContractError {
    ContractError::Bad(why.into())
}

fn text(t: &Table, key: &str, at: &str) -> Result<String, ContractError> {
    match t.get(key).and_then(toml::Value::as_str) {
        Some(s) if !s.is_empty() => Ok(s.to_string()),
        _ => Err(bad(format!("{at}: `{key}` must be a text"))),
    }
}

fn flag(t: &Table, key: &str, at: &str) -> Result<bool, ContractError> {
    t.get(key).and_then(toml::Value::as_bool).ok_or_else(|| bad(format!("{at}: `{key}` must be true or false")))
}

/// A command; none when it is missing or empty.
fn argv(t: &Table, key: &str, at: &str) -> Result<Option<Vec<String>>, ContractError> {
    let Some(value) = t.get(key) else { return Ok(None) };
    let words = value.as_array().and_then(|a| a.iter().map(|w| w.as_str().map(str::to_string)).collect());
    let words: Vec<String> = words.ok_or_else(|| bad(format!("{at}: `{key}` must be a list of texts")))?;
    Ok(Some(words).filter(|w| w.first().is_some_and(|p| !p.is_empty())))
}

fn only(t: &Table, keys: &[&str], at: &str) -> Result<(), ContractError> {
    match t.keys().find(|k| !keys.contains(&k.as_str())) {
        Some(k) => Err(bad(format!("{at}: unknown key `{k}`"))),
        None => Ok(()),
    }
}

fn table<'a>(t: &'a Table, key: &str) -> Result<&'a Table, ContractError> {
    t.get(key).and_then(toml::Value::as_table).ok_or_else(|| bad(format!("`[{key}]` is missing")))
}

fn rows<'a>(t: &'a Table, key: &str, at: &str) -> Result<Vec<&'a Table>, ContractError> {
    let rows = t.get(key).and_then(toml::Value::as_array);
    let rows = rows.and_then(|a| a.iter().map(toml::Value::as_table).collect::<Option<Vec<_>>>());
    rows.filter(|r| !r.is_empty()).ok_or_else(|| bad(format!("`[[{at}.{key}]]` is missing")))
}

/// Reads the contract. Every one of `formats` has to have both commands.
pub fn parse(source: &str, formats: &BTreeSet<(String, String)>) -> Result<Contract, Vec<ContractError>> {
    let one = |e: ContractError| vec![e];
    let doc: Table = source.parse().map_err(|e: toml::de::Error| one(bad(e.message())))?;
    only(&doc, &["schema_version", "msi", "unix"], "the contract").map_err(one)?;
    if doc.get("schema_version").and_then(toml::Value::as_integer) != Some(SCHEMA) {
        return Err(one(bad(format!("`schema_version` must be {SCHEMA}"))));
    }
    let need = |t: &Table, key: &'static str, at: &str, format: &str| {
        argv(t, key, at)?.ok_or_else(|| ContractError::MissingCommand { format: format.to_string(), kind: key })
    };
    let msi = table(&doc, "msi").map_err(one)?;
    only(msi, &["install", "uninstall", "exit_code", "property"], "msi").map_err(one)?;
    let mut properties = Vec::new();
    for row in rows(msi, "property", "msi").map_err(one)? {
        only(row, &["name", "example", "meaning"], "msi.property").map_err(one)?;
        let field = |key: &str| text(row, key, "msi.property").map_err(one);
        let p = Property { name: field("name")?, example: field("example")?, meaning: field("meaning")? };
        // Windows Installer takes only those in capital letters from a command line.
        let public = p.name.bytes().all(|b| b.is_ascii_uppercase() || b == b'_');
        if !public || !p.example.starts_with(&format!("{}=", p.name)) {
            return Err(one(bad(format!("msi.property: {} is not a public property with an example", p.name))));
        }
        properties.push(p);
    }
    let mut codes = Vec::new();
    for row in rows(msi, "exit_code", "msi").map_err(one)? {
        only(row, &["code", "worked", "meaning"], "msi.exit_code").map_err(one)?;
        let code = row.get("code").and_then(toml::Value::as_integer).and_then(|c| u32::try_from(c).ok());
        codes.push(MsiCode {
            code: code.ok_or_else(|| one(bad("msi.exit_code: `code` must be a number")))?,
            worked: flag(row, "worked", "msi.exit_code").map_err(one)?,
            meaning: text(row, "meaning", "msi.exit_code").map_err(one)?,
        });
    }
    let unix = table(&doc, "unix").map_err(one)?;
    only(unix, &["wrapper", "unpack", "row"], "unix").map_err(one)?;
    let mut errors = Vec::new();
    let mut out: Vec<Row> = Vec::new();
    for row in rows(unix, "row", "unix").map_err(one)? {
        only(row, &["os", "format", "root", "unpack", "systems", "install", "uninstall"], "unix.row").map_err(one)?;
        let (os, format) = (text(row, "os", "unix.row").map_err(one)?, text(row, "format", "unix.row").map_err(one)?);
        let at = format!("{os} {format}");
        if !matches!(os.as_str(), "linux" | "macos") {
            return Err(one(bad(format!("{at}: the os is `linux` or `macos`"))));
        }
        if out.iter().any(|r| r.os == os && r.format == format) {
            return Err(one(bad(format!("{at}: listed twice"))));
        }
        let mut command = |key: &'static str| match need(row, key, &at, &at) {
            Ok(words) => words,
            Err(e) => {
                errors.push(e);
                Vec::new()
            }
        };
        let (install, uninstall) = (command("install"), command("uninstall"));
        out.push(Row {
            root: flag(row, "root", &at).map_err(one)?,
            unpack: flag(row, "unpack", &at).map_err(one)?,
            systems: text(row, "systems", &at).map_err(one)?,
            os,
            format,
            install,
            uninstall,
        });
    }
    for (os, format) in formats {
        if !out.iter().any(|r| r.os == *os && r.format == *format) {
            for kind in ["install", "uninstall"] {
                errors.push(ContractError::MissingCommand { format: format!("{os} {format}"), kind });
            }
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    let words = |t: &Table, key: &'static str, at: &str| need(t, key, at, at).map_err(one);
    let wrapper = words(unix, "wrapper", "unix")?;
    if !wrapper.iter().any(|w| w == "{log}") {
        return Err(one(bad("unix: `wrapper` has no {log}")));
    }
    Ok(Contract {
        msi_install: words(msi, "install", "windows msi")?,
        msi_uninstall: words(msi, "uninstall", "windows msi")?,
        msi_properties: properties,
        msi_codes: codes,
        wrapper,
        unpack: words(unix, "unpack", "unix")?,
        rows: out,
    })
}

/// The formats that need commands: what the package builders make, and the files of `plan` for Linux and
/// macOS.
pub fn formats(plan: Option<&Path>) -> Result<BTreeSet<(String, String)>, ContractError> {
    let mut out: BTreeSet<_> = FORMATS.iter().map(|(os, f)| (os.to_string(), f.to_string())).collect();
    if let Some(path) = plan {
        let plan = pkg::parse_plan(&pkg::read(path, pkg::MAX_TEXT_BYTES).map_err(bad)?).map_err(bad)?;
        for e in &plan.entries {
            if let Some(os) = family(e.os) {
                out.insert((os.to_string(), format_of(&e.file_name).to_string()));
            }
        }
    }
    Ok(out)
}

/// `tar.gz`, or what follows the last dot.
pub fn format_of(file_name: &str) -> &str {
    if file_name.ends_with(".tar.gz") {
        return "tar.gz";
    }
    file_name.rsplit_once('.').map_or("", |(_, ext)| ext)
}

/// The words of the whole command for a row: the wrapper, then what it runs.
pub fn command(c: &Contract, row: &Row, words: &[String]) -> Vec<String> {
    let mut all = c.wrapper.clone();
    if row.unpack {
        all.extend(c.unpack.iter().cloned());
    }
    all.push("--".into());
    all.extend(words.iter().cloned());
    all
}

/// One word as a POSIX shell needs it.
fn quoted(word: &str) -> String {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"_@%+=:,./-".contains(&b);
    if !word.is_empty() && word.bytes().all(plain) {
        return word.to_string();
    }
    format!("'{}'", word.replace('\'', "'\\''"))
}

fn shell_line(c: &Contract, row: &Row, words: &[String], log: &str) -> String {
    let words: Vec<String> = command(c, row, words)
        .iter()
        .map(|w| match w.as_str() {
            // What the reader fills in.
            "{file}" => format!("<file>.{}", row.format),
            "{log}" => log.to_string(),
            "{name}" => "metrologymaven-<program>".to_string(),
            "{title}" => "\"<app>\"".to_string(),
            w if w.contains("{title}") => format!("\"{}\"", w.replace("{title}", "<app>")),
            w => quoted(w),
        })
        .collect();
    format!("{}{}", if row.root { "sudo " } else { "" }, words.join(" "))
}

/// The page.
pub fn render(c: &Contract) -> String {
    let mut out = String::from(
        "<!-- Generated by `cargo xtask plat-deploy silent-contract` from platform/silent-contract.toml. Do not edit. -->\n\n\
         # Installing without anybody at the computer\n\n\
         For administrators who install on many computers. Every command here asks nothing, uses no network, ends \
         with exit code 0 when it worked and with another one when it did not, and writes a log to the file you name. \
         Installing for yourself is simpler: see [Installing the command line](install.md).\n\n\
         Projects and settings stay as they are, on an upgrade and on a removal. That includes what an administrator \
         wrote for the whole computer.\n\n\
         ## Windows\n\n",
    );
    let msi = |words: &[String], file: &str, log: &str| words.join(" ").replace("{file}", file).replace("{log}", log);
    out.push_str(
        "Every program has its own `.msi`. Which programs a computer gets is chosen by which files you roll out, and \
         each one is upgraded and removed by itself. In a batch file, run as an administrator, this installs or \
         upgrades two programs and then removes one of them; the other goes on working:\n\n```text\n",
    );
    for (words, file, log) in [
        (&c.msi_install, "<fid file>.msi", "fid.log"),
        (&c.msi_install, "<fid-verify file>.msi", "verify.log"),
        (&c.msi_uninstall, "<fid-verify file>.msi", "remove.log"),
    ] {
        out.push_str(&format!("{}\n", msi(words, file, log)));
    }
    out.push_str(
        "```\n\n\
         A batch file waits until one line is done; two installations at once are refused. PowerShell and a command \
         prompt do not wait for `msiexec`: start it with `Start-Process msiexec -Wait -PassThru` in PowerShell and read \
         `ExitCode` of the result.\n\n\
         Two options can be added to the line that installs. Give them again when you upgrade; the installer does \
         not remember them.\n\n\
         | Option, for example | Meaning |\n|---|---|\n",
    );
    for p in &c.msi_properties {
        out.push_str(&format!("| `{}` | {} |\n", p.example, p.meaning));
    }
    out.push_str("\n| Exit code | Meaning |\n|---|---|\n");
    for c in &c.msi_codes {
        out.push_str(&format!("| {} | {} |\n", c.code, c.meaning));
    }
    out.push_str(
        "\n## Linux and macOS\n\n\
         The commands run through `fid-unattended.sh`, a small script without a network command that writes the log. \
         It is in `docs` of every `fid` package for Linux and macOS; unpack the `.tar.gz` to get it first. Its exit \
         code is the one of the command, or 2 when it could not start it, for example because it cannot write the \
         log.\n\n\
         `<program>` is `fid` or `fid-verify`, and `<app>` the name of an app as people see it.\n\n\
         An app also needs libraries of the window system. `dpkg` and `rpm` do not fetch them. Install an app with \
         `apt-get install -y ./<file>.deb` or `dnf install -y ./<file>.rpm` after the `--`; these use the network if \
         a library is missing.\n",
    );
    for (os, title) in [("linux", "Linux"), ("macos", "macOS")] {
        for row in c.rows.iter().filter(|r| r.os == os) {
            out.push_str(&format!("\n### {title}: `.{}`\n\n{}.", row.format, row.systems));
            out.push_str(if row.root { " As an administrator:\n\n" } else { " As that user:\n\n" });
            let (install, remove) =
                (shell_line(c, row, &row.install, "install.log"), shell_line(c, row, &row.uninstall, "remove.log"));
            out.push_str(&format!("```sh\n{install}\n{remove}\n```\n"));
        }
    }
    out.push_str(
        "\nThe first command of each pair installs, the second removes. On Linux the first one also upgrades. On macOS \
         it stops when the program is there already: remove the old version first.\n",
    );
    out
}

/// The Windows table for `packaging/windows/silent.ps1`: the commands, the names of the properties and the
/// exit codes of success.
pub fn msi_json(c: &Contract) -> Result<Vec<u8>, String> {
    let list = |words: &[String]| CValue::Arr(words.iter().cloned().map(CValue::Str).collect());
    let names: Vec<String> = c.msi_properties.iter().map(|p| p.name.clone()).collect();
    let worked = c.msi_codes.iter().filter(|c| c.worked).map(|c| CValue::Num(f64::from(c.code))).collect();
    let rows = [
        ("install", list(&c.msi_install)),
        ("uninstall", list(&c.msi_uninstall)),
        ("properties", list(&names)),
        ("worked", CValue::Arr(worked)),
    ];
    let doc = CValue::Obj(rows.into_iter().map(|(k, v)| (k.to_string(), v)).collect());
    to_canonical_bytes(&doc).map_err(|e| e.code().to_string())
}

/// One CI job per Tier 1 row, in the form of `plat-matrix jobs`, so that
/// `plat-matrix gate` blocks a release when one did not pass.
pub fn jobs(matrix: &[u8], runners: &str, phase: Phase) -> Result<Vec<u8>, String> {
    let matrix = matrix::parse(matrix).map_err(|e| format!("{e:?}"))?;
    let runners: Table = runners.parse().map_err(|e: toml::de::Error| e.message().to_string())?;
    let runners = runners.get("runner").and_then(toml::Value::as_array).ok_or("no [[runner]]")?;
    let mut out = Vec::new();
    for row in &matrix.rows {
        if row.effective(phase) != EffectiveTier::Tier(Tier::Tier1) {
            continue;
        }
        let field = |r: &toml::Value, k: &str| r.get(k).and_then(toml::Value::as_str).map(str::to_string);
        let found = runners.iter().find_map(|r| {
            let version = field(r, "version_min")?;
            let same = field(r, "os")? == row.os.as_str()
                && field(r, "arch")? == row.arch.as_str()
                && Version::parse(&version) == Some(row.version_min);
            same.then_some((version, field(r, "runner")?))
        });
        let (os, arch) = (row.os.as_str(), row.arch.as_str());
        let (version, runner) = found.ok_or_else(|| format!("MissingRunner {{ os: {os}, arch: {arch} }}"))?;
        let kind = if row.os == OsFamily::Windows { "silent-msi" } else { "silent-unattended" };
        let id = format!("{os}-{version}-{arch}-{kind}");
        let fields = [
            ("arch", arch),
            ("id", &id),
            ("kind", kind),
            ("os", os),
            ("runner", &runner),
            ("tier", Tier::Tier1.as_str()),
            ("version_min", &version),
        ];
        out.push((
            id.clone(),
            CValue::Obj(fields.into_iter().map(|(k, v)| (k.to_string(), CValue::Str(v.to_string()))).collect()),
        ));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    to_canonical_bytes(&CValue::Arr(out.into_iter().map(|(_, j)| j).collect())).map_err(|e| e.code().to_string())
}

/// Reads the contract file.
pub fn load(path: &Path, plan: Option<&Path>) -> Result<Contract, Vec<ContractError>> {
    let formats = formats(plan).map_err(|e| vec![e])?;
    parse(&pkg::read_text(path).map_err(|e| vec![bad(e)])?, &formats)
}

fn contract_run(contract: &Path, plan: Option<&Path>, page: &Path, check: bool) -> Result<String, Vec<ContractError>> {
    let c = load(contract, plan)?;
    let fresh = render(&c);
    let one = |e: String| vec![bad(e)];
    if check {
        if pkg::read_text(page).map_err(one)? != fresh {
            return Err(vec![ContractError::Drift { file: page.display().to_string() }]);
        }
        return Ok(format!("silent-contract: {} formats, the page is up to date", c.rows.len()));
    }
    let name = page.file_name().and_then(|n| n.to_str()).ok_or_else(|| one("--page: not a file name".into()))?;
    let dir = page.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    write_file(dir, name, fresh.as_bytes()).map_err(one)?;
    Ok(format!("silent-contract: {} written", page.display()))
}

/// `plat-deploy silent-contract` and `plat-deploy silent-jobs`. Exit 0: fine; 1: findings; 2: usage.
pub fn cli(cmd: &str, args: &[String]) -> ExitCode {
    let usage = || {
        eprintln!("{USAGE}");
        ExitCode::from(2)
    };
    let (mut contract, mut page) = (PathBuf::from(CONTRACT), PathBuf::from(PAGE));
    let (mut matrix, mut runners) = (PathBuf::from(MATRIX), PathBuf::from(RUNNERS));
    let (mut plan, mut phase, mut check, mut for_msi) = (None, None, false, false);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if cmd == "silent-contract" && a == "--check" {
            check = true;
            continue;
        }
        if cmd == "silent-contract" && a == "--msi-json" {
            for_msi = true;
            continue;
        }
        match (cmd, a.as_str(), it.next()) {
            ("silent-contract", "--contract", Some(v)) => contract = v.into(),
            ("silent-contract", "--page", Some(v)) => page = v.into(),
            ("silent-contract", "--plan", Some(v)) => plan = Some(PathBuf::from(v)),
            ("silent-jobs", "--matrix", Some(v)) => matrix = v.into(),
            ("silent-jobs", "--runners", Some(v)) => runners = v.into(),
            ("silent-jobs", "--phase", Some(v)) => phase = Phase::from_name(v),
            _ => return usage(),
        }
    }
    let done = if for_msi {
        let json = |c: &Contract| {
            msi_json(c).and_then(|b| String::from_utf8(b).map_err(|e| e.to_string())).map_err(|e| vec![bad(e)])
        };
        load(&contract, None).and_then(|c| json(&c))
    } else if cmd == "silent-contract" {
        contract_run(&contract, plan.as_deref(), &page, check)
    } else {
        let Some(phase) = phase else { return usage() };
        let read = || {
            let bytes = pkg::read(&matrix, pkg::MAX_TEXT_BYTES)?;
            String::from_utf8(jobs(&bytes, &pkg::read_text(&runners)?, phase)?).map_err(|e| e.to_string())
        };
        read().map_err(|e| vec![bad(e)])
    };
    match done {
        Ok(said) => {
            println!("{said}");
            ExitCode::SUCCESS
        }
        Err(errors) => {
            for e in errors {
                println!("plat-deploy {cmd}: {e}");
            }
            ExitCode::from(1)
        }
    }
}
