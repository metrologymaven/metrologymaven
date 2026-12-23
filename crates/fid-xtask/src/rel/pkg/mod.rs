//! What the per-OS package builders share (spec nodes `ECO.REL.PKG.LINUX`, `ECO.REL.PKG.WIN` and
//! `ECO.REL.PKG.MAC`): the package plan entries, the installed file tree of one package, the
//! build result records and the command line.
//!
//! Plan (`ECO.REL.PKG.PLAN`): `version`, optional `commit_time`, and `artefacts[]` with
//! `package`, `kind` (`app`, `cli`, `verify`), `os`, `arch`, `target`, `contents` (exactly one
//! binary) and `file_name`. The plan names one primary file per package; the builder of an OS
//! derives its variants (`.deb` and `.rpm` next to the `.tar.gz`, `.zip` next to the `.msi`).
//! Other fields are ignored.
//!
//! Binaries are read from `<bin>/<target>/<name>`. A flat `<bin>/<name>` is accepted only when
//! every selected entry has the same target, so one architecture's program can never end up in
//! another's package; an ELF, PE or Mach-O header that names another architecture is refused.
//!
//! Every file time is the commit time and every archive is sorted, so the same inputs give the
//! same bytes (D1). Nothing here uses the network and nothing is signed.

pub mod archive;
pub mod notices;
mod pe;

use crate::rel::sbom::is_valid_time;
use crate::rel::sums::{hash_file, is_valid_name};
use archive::{Node, Tree};
use fid_canon::{parse_with_limits, to_canonical_bytes, CValue};
use fid_install::install_manifest::{FileEntry, InstallKind, InstallManifest, SUPPORTED_SCHEMA};
use fid_platform_core::matrix::{Arch, OsFamily};
use fid_types::Digest;
use sha2::{Digest as _, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Largest plan or text input read.
pub const MAX_TEXT_BYTES: u64 = 16 << 20;
/// Largest program packaged.
pub const MAX_BINARY_BYTES: u64 = 1 << 30;
/// Most plan entries read.
pub const MAX_ENTRIES: usize = 10_000;
/// Product part of package names and machine-wide paths, as in the plan's file names (D-039).
pub const PRODUCT: &str = "metrologymaven";
/// Product name in titles (D-039).
pub const PRODUCT_TITLE: &str = "Metrology Maven";
/// The install manifest inside the install root (`PLAT.DEPLOY.OFFLINE.BUNDLE`).
pub const INSTALL_MANIFEST: &str = "install-manifest.json";

/// Licence texts and documentation every package carries: (repository path, installed path).
const COMMON_ASSETS: [(&str, &str); 6] = [
    ("LICENSE-MIT", "licences/LICENSE-MIT"),
    ("LICENSE-APACHE", "licences/LICENSE-APACHE"),
    ("LICENSE.md", "licences/LICENSE.md"),
    ("ATTRIBUTION.md", "licences/ATTRIBUTION.md"),
    ("VERIFY.md", "docs/VERIFY.md"),
    ("KEYS.md", "docs/KEYS.md"),
];
/// What the `fid` package also carries: its documentation and the data files `fid doctor` reads.
const CLI_ASSETS: [(&str, &str); 6] = [
    ("docs/cli/exit-codes.md", "docs/exit-codes.md"),
    ("docs/platform/support-matrix.md", "docs/support-matrix.md"),
    ("platform/support-matrix.toml", "platform/support-matrix.toml"),
    ("platform/hw-profiles.toml", "platform/hw-profiles.toml"),
    ("platform/gpu-policy.toml", "platform/gpu-policy.toml"),
    ("platform/gpu-known-bad.toml", "platform/gpu-known-bad.toml"),
];

/// What the `fid` packages for Linux and macOS also carry, for unattended installs
/// (`PLAT.DEPLOY.SILENT.UNIX`).
const UNATTENDED: (&str, &str) = ("packaging/fid-unattended.sh", "docs/fid-unattended.sh");

/// Kind of a planned package.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    App,
    Cli,
    Verify,
}

impl Kind {
    /// The plan's name of the kind.
    pub fn name(self) -> &'static str {
        match self {
            Kind::App => "app",
            Kind::Cli => "cli",
            Kind::Verify => "verify",
        }
    }
}

/// One planned package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub package: String,
    pub kind: Kind,
    pub os: OsFamily,
    pub arch: Arch,
    pub target: String,
    /// Program name without an extension.
    pub binary: String,
    pub file_name: String,
}

impl Entry {
    /// `metrologymaven-<package>`, the package name for OS package managers.
    pub fn package_name(&self) -> String {
        format!("{PRODUCT}-{}", self.package)
    }

    /// The name people see.
    pub fn title(&self) -> String {
        match self.kind {
            Kind::Cli | Kind::Verify => format!("{PRODUCT_TITLE} {}", self.package),
            Kind::App => {
                let mut c = self.package.chars();
                let first = c.next().map(|f| f.to_ascii_uppercase()).into_iter();
                format!("{PRODUCT_TITLE} {}", first.chain(c).collect::<String>())
            }
        }
    }

    /// File name of the program on the entry's OS.
    pub fn program(&self) -> String {
        if self.os == OsFamily::Windows {
            format!("{}.exe", self.binary)
        } else {
            self.binary.clone()
        }
    }

    /// The planned file name with its extension `from` replaced by `to`.
    pub fn variant(&self, from: &str, to: &str) -> Result<String, String> {
        match self.file_name.strip_suffix(from) {
            Some(stem) if !stem.is_empty() => Ok(format!("{stem}{to}")),
            _ => Err(format!("{}: the planned file name does not end in {from}", self.file_name)),
        }
    }
}

/// The package plan fields the builders read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub version: String,
    pub commit_time: Option<String>,
    pub entries: Vec<Entry>,
}

fn is_id(s: &str) -> bool {
    s.len() <= 64
        && s.starts_with(|c: char| c.is_ascii_lowercase())
        && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Parses the package plan, keeping the entries of every OS.
pub fn parse_plan(bytes: &[u8]) -> Result<Plan, String> {
    let value = parse_with_limits(bytes, MAX_TEXT_BYTES as usize, 16).map_err(|e| format!("plan: {e}"))?;
    let CValue::Obj(top) = value else { return Err("plan: not an object".into()) };
    let text = |m: &BTreeMap<String, CValue>, key: &str, at: &str| match m.get(key) {
        Some(CValue::Str(s)) => Ok(s.clone()),
        _ => Err(format!("plan: {at}`{key}` must be a string")),
    };
    let version = text(&top, "version", "")?;
    crate::rel::version::parse_version(&version).map_err(|e| format!("plan: `version`: {e}"))?;
    let commit_time = match top.get("commit_time") {
        None | Some(CValue::Null) => None,
        Some(_) => Some(text(&top, "commit_time", "")?),
    };
    let Some(CValue::Arr(rows)) = top.get("artefacts") else {
        return Err("plan: `artefacts` must be an array".into());
    };
    if rows.len() > MAX_ENTRIES {
        return Err(format!("plan: more than {MAX_ENTRIES} artefacts"));
    }
    let (mut names, mut ids) = (BTreeSet::new(), BTreeSet::new());
    let mut entries = Vec::with_capacity(rows.len());
    for (i, row) in rows.iter().enumerate() {
        let at = format!("artefacts[{i}]: ");
        let bad = |what: &str| format!("plan: {at}{what}");
        let CValue::Obj(m) = row else { return Err(bad("not an object")) };
        let package = text(m, "package", &at)?;
        let kind = match text(m, "kind", &at)?.as_str() {
            "app" => Kind::App,
            "cli" => Kind::Cli,
            "verify" => Kind::Verify,
            _ => return Err(bad("`kind` is not app, cli or verify")),
        };
        let os = OsFamily::from_name(&text(m, "os", &at)?).ok_or_else(|| bad("unknown `os`"))?;
        let arch = Arch::from_name(&text(m, "arch", &at)?).ok_or_else(|| bad("unknown `arch`"))?;
        let target = text(m, "target", &at)?;
        let file_name = text(m, "file_name", &at)?;
        let binary = match m.get("contents") {
            Some(CValue::Arr(c)) => match c.as_slice() {
                [CValue::Str(b)] => b.clone(),
                _ => return Err(bad("`contents` must name exactly one binary")),
            },
            _ => return Err(bad("`contents` must be an array")),
        };
        if !is_id(&package) || !is_id(&binary) {
            return Err(bad("`package` and the binary must be [a-z][a-z0-9-]*"));
        }
        // REQ-ECO.REL.PKG.PLAN-002: the verifier's package holds the verifier and nothing else.
        if kind == Kind::Verify && binary != "fid-verify" {
            return Err(format!("PLAN-VERIFY-CONTENTS {file_name}"));
        }
        if !is_valid_name(&target) || !is_valid_name(&file_name) {
            return Err(bad("`target` and `file_name` must be [A-Za-z0-9._+-]"));
        }
        // The notices are those of the target, so another one would give the list of another system.
        if crate::rel::pkgplan::matrix::target(os.as_str(), arch.as_str()).as_ref() != Ok(&target) {
            return Err(bad(&format!("`target` {target} is not that of {} {}", os.as_str(), arch.as_str())));
        }
        if !names.insert(file_name.clone()) || !ids.insert((os, arch, package.clone())) {
            return Err(bad("listed twice"));
        }
        entries.push(Entry { package, kind, os, arch, target, binary, file_name });
    }
    Ok(Plan { version, commit_time, entries })
}

/// Seconds since 1970 of a UTC time `YYYY-MM-DDThh:mm:ssZ`.
pub fn epoch(time: &str) -> Result<u32, String> {
    let bad = || format!("commit time {time:?} is not YYYY-MM-DDThh:mm:ssZ between 1980 and 2100");
    if !is_valid_time(time) {
        return Err(bad());
    }
    let num = |r: std::ops::Range<usize>| time.get(r).and_then(|x| x.parse::<i64>().ok()).ok_or_else(bad);
    let (y, m, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    if !(1980..2100).contains(&y) {
        return Err(bad());
    }
    // Days from the civil date, counting years from March.
    let (yy, mm) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let days = 365 * yy + yy / 4 - yy / 100 + yy / 400 + (153 * mm + 2) / 5 + d - 1 - 719_468;
    let secs = days * 86_400 + num(11..13)? * 3_600 + num(14..16)? * 60 + num(17..19)?;
    u32::try_from(secs).map_err(|_| bad())
}

/// Reads a regular file of at most `cap` bytes.
pub fn read(path: &Path, cap: u64) -> Result<Vec<u8>, String> {
    let io = |e: std::io::Error| format!("{}: {e}", path.display());
    let meta = fs::metadata(path).map_err(io)?;
    if !meta.is_file() {
        return Err(format!("{}: not a file", path.display()));
    }
    let mut out = Vec::new();
    File::open(path).map_err(io)?.take(cap + 1).read_to_end(&mut out).map_err(io)?;
    if out.len() as u64 > cap {
        return Err(format!("{}: larger than {cap} bytes", path.display()));
    }
    Ok(out)
}

/// Reads a UTF-8 text file with LF line ends.
pub fn read_text(path: &Path) -> Result<String, String> {
    let s = String::from_utf8(read(path, MAX_TEXT_BYTES)?).map_err(|_| format!("{}: not UTF-8", path.display()))?;
    Ok(s.replace("\r\n", "\n"))
}

/// Fills `@NAME@` slots. A slot that stays is an error, so a template and its builder cannot
/// drift apart.
pub fn fill(template: &str, slots: &[(&str, &str)]) -> Result<String, String> {
    let mut out = template.to_string();
    for (name, value) in slots {
        out = out.replace(&format!("@{name}@"), value);
    }
    let mut rest = out.as_str();
    while let Some(i) = rest.find('@') {
        rest = &rest[i + 1..];
        let name: &str = rest.split('@').next().unwrap_or("");
        let is_slot = !name.is_empty()
            && name.len() < rest.len()
            && name != "EXE"
            && name.bytes().all(|b| b.is_ascii_uppercase() || b == b'_');
        if is_slot {
            return Err(format!("template slot @{name}@ is not filled"));
        }
    }
    Ok(out)
}

/// Inputs of one build.
#[derive(Debug)]
pub struct Build {
    pub plan: Plan,
    pub workspace: PathBuf,
    pub bin: PathBuf,
    pub out: PathBuf,
    /// Commit time, seconds since 1970.
    pub time: u32,
    /// `--toolset`.
    pub toolset: Option<String>,
    /// `--metadata`: the output of `cargo metadata` to use instead of asking Cargo, for packages of
    /// programs that are not in the workspace, such as the stubs of the tests.
    pub metadata: Option<PathBuf>,
    /// `--require-signed yes`: refuse a Windows program without an Authenticode signature.
    pub require_signed: bool,
    /// `--not-for-release yes`: a package for a test may lack a licence text, and says so.
    pub not_for_release: bool,
    /// One target only, so a flat `--bin` folder is unambiguous.
    single_target: bool,
}

/// What a program header says about the architecture; `None` for anything else (a script).
fn header_arch(b: &[u8]) -> Option<Result<Arch, ()>> {
    let le16 = |i: usize| Some(u16::from_le_bytes([*b.get(i)?, *b.get(i + 1)?]));
    let le32 = |i: usize| Some(u32::from(le16(i)?) | (u32::from(le16(i + 2)?) << 16));
    if b.starts_with(b"\x7fELF") {
        return Some(match le16(18) {
            Some(62) => Ok(Arch::X86_64),
            Some(183) => Ok(Arch::Aarch64),
            _ => Err(()),
        });
    }
    if b.starts_with(b"MZ") {
        let pe = usize::try_from(le32(0x3c)?).ok()?;
        return Some(match (le32(pe), le16(pe.checked_add(4)?)) {
            (Some(0x4550), Some(0x8664)) => Ok(Arch::X86_64),
            (Some(0x4550), Some(0xaa64)) => Ok(Arch::Aarch64),
            _ => Err(()),
        });
    }
    if le32(0) == Some(0xfeed_facf) {
        return Some(match le32(4) {
            Some(0x0100_0007) => Ok(Arch::X86_64),
            Some(0x0100_000c) => Ok(Arch::Aarch64),
            _ => Err(()),
        });
    }
    None
}

impl Build {
    /// The program of `entry`.
    pub fn program(&self, entry: &Entry) -> Result<Vec<u8>, String> {
        let name = entry.program();
        let by_target = self.bin.join(&entry.target).join(&name);
        let flat = self.bin.join(&name);
        let path = if self.single_target && !by_target.exists() { flat } else { by_target };
        let bytes = read(&path, MAX_BINARY_BYTES)?;
        match header_arch(&bytes) {
            Some(Ok(a)) if a != entry.arch => Err(format!("{}: built for {}", path.display(), a.as_str())),
            Some(Err(())) => Err(format!("{}: unknown architecture", path.display())),
            _ if entry.os == OsFamily::Windows => {
                pe::check(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
                if self.require_signed && !pe::is_signed(&bytes) {
                    return Err(format!("PKG-UNSIGNED {}: sign the programs before they are packaged", path.display()));
                }
                Ok(bytes)
            }
            _ => Ok(bytes),
        }
    }

    /// Licence texts, documentation and data files of `entry`.
    pub fn assets(&self, entry: &Entry) -> Result<Tree, String> {
        let cli: &[(&str, &str)] = if entry.kind == Kind::Cli { &CLI_ASSETS } else { &[] };
        let mut tree = Tree::new();
        let unattended = (entry.kind == Kind::Cli && entry.os != OsFamily::Windows).then_some(&UNATTENDED);
        for (from, to) in COMMON_ASSETS.iter().chain(cli).chain(unattended) {
            let text = read_text(&self.workspace.join(from))?;
            tree.insert((*to).to_string(), Node::file(0o644, text.into_bytes()));
        }
        Ok(tree)
    }

    #[cfg(test)]
    pub(crate) fn for_tests(plan: Plan, workspace: PathBuf, bin: PathBuf) -> Build {
        let metadata = Some(workspace.join("fixtures/rel/notices/metadata.json"));
        let out = PathBuf::new();
        Build {
            plan,
            workspace,
            bin,
            out,
            time: 951_827_696,
            toolset: None,
            metadata,
            require_signed: false,
            not_for_release: false,
            single_target: true,
        }
    }

    /// The files of `entry` below its install root: `bin/`, `licences/`, `docs/`, for `fid` also
    /// `platform/`, and (except for the verifier, whose package holds only the program, licences
    /// and documentation) `install-manifest.json`, which `fid doctor --check-install` reads.
    pub fn payload(&self, entry: &Entry, kind: InstallKind) -> Result<Tree, String> {
        self.payload_with(entry, kind, Tree::new())
    }

    /// [`Build::payload`] with `extra` files, which the install manifest lists too.
    pub fn payload_with(&self, entry: &Entry, kind: InstallKind, extra: Tree) -> Result<Tree, String> {
        let mut tree = extra;
        tree.insert(format!("bin/{}", entry.program()), Node::file(0o755, self.program(entry)?));
        tree.extend(self.assets(entry)?);
        tree.extend(notices::tree(self, entry)?);
        if entry.kind != Kind::Verify {
            let files = tree.iter().filter_map(|(p, n)| match n {
                Node::File { data, .. } => Some(FileEntry {
                    relpath: p.clone(),
                    sha256: Digest::from_bytes(Sha256::digest(data).into()),
                    size: data.len() as u64,
                }),
                _ => None,
            });
            let manifest = InstallManifest {
                schema_version: SUPPORTED_SCHEMA,
                release: self.plan.version.clone(),
                os: entry.os,
                arch: entry.arch,
                kind,
                files: files.collect(),
            };
            let json = manifest.to_json().map_err(|e| e.to_string())?;
            tree.insert(INSTALL_MANIFEST.to_string(), Node::file(0o644, json));
        }
        Ok(tree)
    }

    /// Writes one package file through a temporary name.
    pub fn write(&self, name: &str, bytes: &[u8]) -> Result<(), String> {
        write_file(&self.out, name, bytes)
    }
}

/// Writes `dir/name` through a temporary file in `dir`.
pub fn write_file(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), String> {
    let io = |e: std::io::Error| format!("{}: {e}", dir.join(name).display());
    fs::create_dir_all(dir).map_err(io)?;
    let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    let done = fs::write(&tmp, bytes).and_then(|()| fs::rename(&tmp, dir.join(name)));
    if let Err(e) = done {
        let _ = fs::remove_file(&tmp);
        return Err(io(e));
    }
    Ok(())
}

/// The registration of one app (`ECO.REL.PKG.REG`, `packaging/registration.toml`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Registration {
    pub bundle_id: String,
    pub win_key: String,
    pub desktop_file: String,
}

/// Reads the registration of app `id`. Whether the whole file is consistent is `rel reg-check`'s
/// job; here every value must be usable as a name.
pub fn registration(path: &Path, id: &str) -> Result<Registration, String> {
    let at = path.display();
    let table = read_toml(path)?;
    let rows = table.get("app").and_then(toml::Value::as_array).ok_or_else(|| format!("{at}: no [[app]]"))?;
    let row = rows
        .iter()
        .find(|r| r.get("id").and_then(toml::Value::as_str) == Some(id))
        .ok_or_else(|| format!("REG-MISSING-APP {id}"))?;
    let get = |key: &str, extra: &[u8]| match row.get(key).and_then(toml::Value::as_str) {
        Some(s)
            if !s.is_empty()
                && s.len() <= 200
                && s.bytes().all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b) || extra.contains(&b)) =>
        {
            Ok(s.to_string())
        }
        _ => Err(format!("{at}: bad `{key}` of app {id}")),
    };
    Ok(Registration {
        bundle_id: get("bundle_id", b"")?,
        win_key: get("win_key", b"\\ ")?,
        desktop_file: get("desktop_file", b"")?,
    })
}

/// The icon of an app for each system (`packaging/icon/make_icon.py`).
pub fn icon(ws: &Path, kind: &str) -> Result<Vec<u8>, String> {
    read(&ws.join(format!("packaging/icon/app.{kind}")), 1 << 20)
}

/// `packaging/package.toml`, for one package.
#[derive(Debug, Clone)]
pub struct Meta {
    pub vendor: String,
    pub contact: String,
    pub homepage: String,
    pub licence: String,
    /// Extension of the project files the apps open, without the dot.
    pub project_extension: String,
    pub summary: String,
    pub description: String,
    pub depends_deb: Vec<String>,
    pub depends_rpm: Vec<String>,
    pub recommends_deb: Vec<String>,
    pub recommends_rpm: Vec<String>,
    /// Whether the program takes the path of a project, so that the system may offer it for one.
    pub opens_files: bool,
}

/// Reads `packaging/package.toml`. Values are one line and hold no character that XML, a Debian
/// control file or a desktop entry would read as markup (only `contact` may hold `<` and `>`).
pub fn meta(ws: &Path, entry: &Entry) -> Result<Meta, String> {
    let kind = entry.kind;
    let path = ws.join("packaging/package.toml");
    let table = read_toml(&path)?;
    let bad = |key: &str| format!("{}: bad `{key}`", path.display());
    let line = |t: Option<&toml::Value>, key: &str| match t.and_then(toml::Value::as_str) {
        Some(s)
            if !s.is_empty()
                && !s.contains(|c: char| c.is_control() || matches!(c, '"' | '&'))
                && (key == "contact" || !s.contains('<')) =>
        {
            Ok(s.to_string())
        }
        _ => Err(bad(key)),
    };
    let top = |key: &str| line(table.get(key), key);
    let by_kind = |key: &str| line(table.get(key).and_then(|t| t.get(kind.name())), key);
    let list = |key: &str| {
        let items = table.get(key).and_then(toml::Value::as_array).ok_or_else(|| bad(key))?;
        items.iter().map(|v| line(Some(v), key)).collect::<Result<Vec<_>, _>>()
    };
    // An app needs what every program needs, and more.
    let for_app = |every: Option<&str>, app: &str| -> Result<Vec<String>, String> {
        let mut all = every.map_or(Ok(Vec::new()), list)?;
        if kind == Kind::App {
            all.extend(list(app)?);
        }
        Ok(all)
    };
    // An app says what it is for.
    let own = table.get("summary_of").and_then(|t| t.get(&entry.package)).filter(|_| kind == Kind::App);
    let summary = match own {
        Some(_) => line(own, "summary_of")?,
        None => by_kind("summary")?,
    };
    let project_extension = top("project_extension")?;
    if !project_extension.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(bad("project_extension"));
    }
    Ok(Meta {
        vendor: top("vendor")?,
        contact: top("contact")?,
        homepage: top("homepage")?,
        licence: top("licence")?,
        project_extension,
        summary,
        description: by_kind("description")?,
        depends_deb: for_app(Some("depends_deb"), "depends_app_deb")?,
        depends_rpm: for_app(Some("depends_rpm"), "depends_app_rpm")?,
        recommends_deb: for_app(None, "recommends_app_deb")?,
        recommends_rpm: for_app(None, "recommends_app_rpm")?,
        opens_files: kind == Kind::App && list("opens_files")?.contains(&entry.package),
    })
}

/// Reads a TOML file.
pub fn read_toml(path: &Path) -> Result<toml::Table, String> {
    read_text(path)?.parse().map_err(|e: toml::de::Error| format!("{}: {e}", path.display()))
}

/// The per-user program folder of an OS (`platform/peruser-layout.toml`,
/// `PLAT.DEPLOY.NOADMIN.LAYOUT`) below `base`.
pub fn install_dir(ws: &Path, os: &str, base: &str) -> Result<String, String> {
    let path = ws.join("platform/peruser-layout.toml");
    let table = read_toml(&path)?;
    let dir = table.get("os").and_then(|t| t.get(os)).and_then(|t| t.get("install_dir"));
    let dir = dir.and_then(toml::Value::as_str).and_then(|d| d.strip_prefix(base));
    let plain = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b));
    match dir {
        Some(d) if d.split('/').all(plain) => Ok(d.to_string()),
        _ => Err(format!("{}: os.{os}.install_dir is not below {base}", path.display())),
    }
}

/// The command line of one builder.
pub struct Command<'a> {
    /// `pkg-linux`, `pkg-win` or `pkg-mac`.
    pub name: &'a str,
    pub accepts: fn(OsFamily) -> bool,
    /// Builds every file of one entry and returns their names.
    pub build: fn(&Build, &Entry, &Path) -> Result<Vec<String>, String>,
}

/// Runs a builder: `--plan <json> --bin <dir> --out <dir>`, optionally `--workspace <dir>`,
/// `--registration <toml>`, `--results <dir>` (default `<out>/results`), `--commit-time <time>`,
/// `--arch <arch>`, `--package <id>` and `--toolset <name>` (Windows: `wix3` or
/// `wixl`), `--metadata <json>` (see [`Build::metadata`]) and, on Windows entries, `--require-signed yes`; for tests
/// `--not-for-release yes` (see [`Build::not_for_release`]). Writes one result record per package. Exit 0: all built;
/// 1: a package failed; 2: bad usage or input.
pub fn run(cmd: &Command<'_>, args: &[String]) -> ExitCode {
    match try_run(cmd, args) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("rel {}: {e}", cmd.name);
            ExitCode::from(2)
        }
    }
}

const FLAGS: [&str; 13] = [
    "--plan",
    "--bin",
    "--out",
    "--workspace",
    "--registration",
    "--results",
    "--commit-time",
    "--arch",
    "--package",
    "--toolset",
    "--metadata",
    "--require-signed",
    "--not-for-release",
];

fn try_run(cmd: &Command<'_>, args: &[String]) -> Result<bool, String> {
    let mut opts: BTreeMap<&str, &str> = BTreeMap::new();
    let mut it = args.iter().map(String::as_str);
    while let Some(key) = it.next() {
        let value = it.next().filter(|v| !v.is_empty()).ok_or_else(|| format!("{key} needs a value"))?;
        if !FLAGS.contains(&key) || opts.insert(key, value).is_some() {
            return Err(format!("unknown or repeated option {key}; options: {}", FLAGS.join(" ")));
        }
    }
    let need = |key: &str| opts.get(key).copied().ok_or_else(|| format!("missing {key}"));
    let workspace = PathBuf::from(opts.get("--workspace").copied().unwrap_or("."));
    let plan = parse_plan(&read(Path::new(need("--plan")?), MAX_TEXT_BYTES)?)?;
    let time = opts.get("--commit-time").map(|s| (*s).to_string()).or_else(|| plan.commit_time.clone());
    let time = epoch(&time.ok_or("no commit time: set `commit_time` in the plan or --commit-time")?)?;
    let arch = match opts.get("--arch") {
        None => None,
        Some(a) => Some(Arch::from_name(a).ok_or_else(|| format!("unknown --arch {a}"))?),
    };
    let entries: Vec<Entry> = plan
        .entries
        .iter()
        .filter(|e| (cmd.accepts)(e.os) && arch.is_none_or(|a| a == e.arch))
        .filter(|e| opts.get("--package").is_none_or(|p| *p == e.package))
        .cloned()
        .collect();
    if entries.is_empty() {
        return Err("the plan has no package for this builder and selection".into());
    }
    let targets: BTreeSet<&str> = entries.iter().map(|e| e.target.as_str()).collect();
    let out = PathBuf::from(need("--out")?);
    let results = opts.get("--results").map_or_else(|| out.join("results"), PathBuf::from);
    let registration =
        opts.get("--registration").map_or_else(|| workspace.join("packaging/registration.toml"), PathBuf::from);
    let toolset = opts.get("--toolset").map(|s| (*s).to_string());
    let single_target = targets.len() == 1;
    let metadata = opts.get("--metadata").map(PathBuf::from);
    let require_signed = match opts.get("--require-signed").copied() {
        None => false,
        Some("yes") if entries.iter().all(|e| e.os == OsFamily::Windows) => true,
        Some(_) => return Err("--require-signed takes yes, and only for Windows packages".into()),
    };
    let not_for_release = match opts.get("--not-for-release").copied() {
        None => false,
        Some("yes") if !require_signed => true,
        Some(_) => return Err("--not-for-release takes yes, and not together with --require-signed".into()),
    };
    let bin = PathBuf::from(need("--bin")?);
    let build =
        Build { plan, workspace, bin, out, time, toolset, metadata, require_signed, not_for_release, single_target };
    let mut all = true;
    for e in &entries {
        let done = (cmd.build)(&build, e, &registration).and_then(|files| {
            let digest = |f: String| match hash_file(&build.out.join(&f)) {
                Ok((digest, _)) => Ok((f, CValue::Str(digest.to_string()))),
                Err(why) => Err(format!("{f}: {why}")),
            };
            files.into_iter().map(digest).collect::<Result<BTreeMap<_, _>, _>>()
        });
        let status = match &done {
            Ok(files) => {
                files.keys().for_each(|f| println!("{f}"));
                // The gate of a release counts a "success" only. With `--metadata` the notices are not those of
                // the workspace.
                if build.not_for_release || build.metadata.is_some() {
                    "not_for_release"
                } else {
                    "success"
                }
            }
            Err(why) => {
                all = false;
                eprintln!("rel {}: {} {} {}: {why}", cmd.name, e.package, e.os.as_str(), e.arch.as_str());
                "failed"
            }
        };
        let text = |s: &str| CValue::Str(s.to_string());
        let record = CValue::Obj(BTreeMap::from([
            ("arch".to_string(), text(e.arch.as_str())),
            // `rel pkg-gate` compares them with the files that are to be released.
            ("files".to_string(), CValue::Obj(done.unwrap_or_default())),
            ("os".to_string(), text(e.os.as_str())),
            ("package".to_string(), text(&e.package)),
            ("status".to_string(), text(status)),
            // `rel pkg-gate` counts a success only for the release it names.
            ("version".to_string(), text(&build.plan.version)),
        ]));
        let bytes = to_canonical_bytes(&record).map_err(|e| e.to_string())?;
        write_file(&results, &format!("{}-{}-{}.json", e.os.as_str(), e.arch.as_str(), e.package), &bytes)?;
    }
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn epochs() {
        assert_eq!(epoch("1980-01-01T00:00:00Z"), Ok(315_532_800));
        assert_eq!(epoch("2000-02-29T12:34:56Z"), Ok(951_827_696));
        assert_eq!(epoch("2026-11-17T09:30:00Z"), Ok(1_794_907_800));
        assert!(epoch("1979-12-31T23:59:59Z").is_err());
        assert!(epoch("2026-02-30T00:00:00Z").is_err());
    }

    #[test]
    fn unfilled_slots_are_errors() {
        assert_eq!(fill("a @X@ b@c.d", &[("X", "1")]).as_deref(), Ok("a 1 b@c.d"));
        assert!(fill("@X@ @Y@", &[("X", "1")]).is_err());
    }

    #[test]
    fn headers_name_the_architecture() {
        let mut elf = b"\x7fELF".to_vec();
        elf.resize(64, 0);
        elf[18] = 183;
        assert_eq!(header_arch(&elf), Some(Ok(Arch::Aarch64)));
        elf[18] = 3;
        assert_eq!(header_arch(&elf), Some(Err(())));
        assert_eq!(header_arch(b"#!/bin/sh\n"), None);
        assert_eq!(header_arch(b"MZ"), None);
    }

    #[test]
    fn a_verifier_package_holds_only_the_verifier() {
        let plan = |bin: &str| {
            format!(
                r#"{{"version":"1.0.0","artefacts":[{{"package":"fid-verify","kind":"verify","os":"ubuntu","arch":"x86_64","target":"x86_64-unknown-linux-gnu","contents":["{bin}"],"file_name":"v.tar.gz"}}]}}"#
            )
        };
        assert!(parse_plan(plan("fid-verify").as_bytes()).is_ok());
        assert_eq!(parse_plan(plan("fid").as_bytes()), Err("PLAN-VERIFY-CONTENTS v.tar.gz".to_string()));
    }
}
