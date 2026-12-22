//! `cargo xtask rel pkg-win`: the Windows packages of the package plan (spec node
//! `ECO.REL.PKG.WIN`).
//!
//! For every Windows entry of the plan: the planned `.msi`, and for `fid` and `fid-verify` a
//! portable `.zip` beside it. The MSI holds the same files as the ZIP and:
//!
//! - installs for the current user by default, without an elevation prompt, below the folder of
//!   `platform/peruser-layout.toml` (`PLAT.DEPLOY.NOADMIN.LAYOUT`); an administrator installs it
//!   for the machine with `ALLUSERS=1 MSIINSTALLPERUSER=""`;
//! - puts the program folder of `fid` and `fid-verify` on `PATH`;
//! - for an app, writes the registration `packaging/registration.toml` names
//!   (`ECO.REL.PKG.REG`) and offers the app for the project files without taking the default;
//! - puts an app into the Start menu unless `FID_SHORTCUTS=0` is given, and takes another install folder
//!   with `INSTALLDIR`, below which each program has its own: the two properties of `PLAT.DEPLOY.SILENT`, the same in every MSI (D-117);
//! - runs no custom action, so nothing in it can use the network.
//!
//! The installer source is generated from `packaging/windows/product.wxs.in` and compiled by the
//! WiX Toolset 3 (`--toolset wix3`, the default on Windows) or by `wixl` of msitools
//! (`--toolset wixl`, the default elsewhere). Product, package and component codes are derived
//! from the package, version and content, so a rebuild gives the same codes; upgrade codes are
//! fixed in `packaging/windows/upgrade-codes.toml`. Signing is `ECO.REL.SIGN.OSSIGN`'s.

use crate::rel::pkg::archive::{below, zip, Node, Tree};
use crate::rel::pkg::{self, fill, read_text, Build, Entry, Kind, Meta};
use crate::rel::sbom::NAMESPACE_URL;
use crate::rel::version::{parse_version, Pre};
use fid_install::install_manifest::InstallKind;
use fid_platform_core::matrix::{Arch, OsFamily};
use fid_uuid::{uuid_v5, Uuid};
use sha2::{Digest as _, Sha256};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

/// The two scope components and when Windows Installer picks them: it clears `ALLUSERS` in a
/// per-user install.
const SCOPES: [(&str, &str); 2] = [("user", "NOT ALLUSERS"), ("machine", "ALLUSERS")];
/// When an app gets its entry in the Start menu.
const SHORTCUT: &str = "FID_SHORTCUTS = \"1\"";

/// `rel pkg-win`.
pub fn cli(args: &[String]) -> ExitCode {
    pkg::run(&pkg::Command { name: "pkg-win", accepts: |os| os == OsFamily::Windows, build }, args)
}

fn build(b: &Build, e: &Entry, registration: &Path) -> Result<Vec<String>, String> {
    let m = pkg::meta(&b.workspace, e)?;
    // The one install manifest in the package names the default, per-user kind.
    let payload = b.payload(e, InstallKind::PerUser)?;
    let mut done = Vec::new();
    if e.kind != Kind::App {
        let name = e.variant(".msi", ".zip")?;
        let folder = e.variant(".msi", "")?;
        b.write(&name, &zip(&below(&folder, payload.clone()), b.time)?)?;
        done.push(name);
    }
    let app = match e.kind {
        Kind::App => Some(pkg::registration(registration, &e.package)?.win_key),
        Kind::Cli | Kind::Verify => None,
    };
    let source = source(b, e, &m, &payload, app.as_deref())?;
    compile(b, e, &payload, &source)?;
    done.insert(0, e.file_name.clone());
    Ok(done)
}

/// `MAJOR.MINOR.PATCH`, within the limits of the Windows Installer version field.
fn msi_version(version: &str) -> Result<String, String> {
    let v = parse_version(version).map_err(|e| e.to_string())?;
    if v.major > 255 || v.minor > 255 || v.patch > 65_535 {
        return Err(format!("{version}: Windows Installer versions go up to 255.255.65535"));
    }
    Ok(format!("{}.{}.{}", v.major, v.minor, v.patch))
}

fn code(name: &str) -> Uuid {
    uuid_v5(&NAMESPACE_URL, format!("https://github.com/metrologymaven/metrologymaven/msi/{name}").as_bytes())
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// One folder of the installed tree: its files (name, path in the tree) and its subfolders.
#[derive(Default)]
struct Folder<'a> {
    files: Vec<(&'a str, &'a str)>,
    folders: BTreeMap<&'a str, Folder<'a>>,
}

/// The installer source of one package.
fn source(b: &Build, e: &Entry, m: &Meta, payload: &Tree, win_key: Option<&str>) -> Result<String, String> {
    let ws = &b.workspace;
    let codes = pkg::read_toml(&ws.join("packaging/windows/upgrade-codes.toml"))?;
    let upgrade = codes.get("upgrade_codes").and_then(|t| t.get(&e.package)).and_then(toml::Value::as_str);
    let upgrade =
        upgrade.ok_or_else(|| format!("packaging/windows/upgrade-codes.toml has no code for {}", e.package))?;
    let upgrade = Uuid::parse(upgrade).map_err(|_| format!("bad upgrade code of {}", e.package))?;

    let mut root = Folder::default();
    let mut content = Sha256::new();
    for (path, node) in payload {
        content.update((path.len() as u64).to_be_bytes());
        content.update(path);
        content.update((node.data().len() as u64).to_be_bytes());
        content.update(node.data());
        let (dir, name) = path.rsplit_once('/').map_or(("", path.as_str()), |(d, n)| (d, n));
        let folder = dir.split('/').filter(|s| !s.is_empty()).fold(&mut root, |f, s| f.folders.entry(s).or_default());
        folder.files.push((name, path));
    }
    // Component codes stay the same from version to version, as Windows Installer requires.
    let key = format!("{}/{}", e.package, e.arch.as_str());
    let mut writer = Writer { key: &key, out: String::new(), refs: Vec::new(), folders: 0 };
    writer.folder(&root, 6);
    for (scope, condition) in SCOPES {
        writer.scope(b, e, m, win_key, scope, condition)?;
    }
    if let Some(key) = win_key {
        writer.shortcut(e, key);
    }
    let refs: String = writer.refs.iter().map(|r| format!("      <ComponentRef Id=\"{r}\"/>\n")).collect();

    let id = |what: &str| code(what).to_string().to_uppercase();
    let hex = content.finalize().iter().fold(String::new(), |mut s, x| {
        let _ = write!(s, "{x:02x}");
        s
    });
    let product = format!("{key}/{}", b.plan.version);
    let folder = pkg::install_dir(ws, "windows", "{local_app_data}/Programs/")?;
    // The folder of the program itself, `ProgramDir`, is not in capital letters, so nobody can set it: two
    // programs never share one, and the removal of one leaves the files of the other.
    // `Secure`: an administrator's own process hands them on to the installer service.
    let properties = "    <Property Id=\"INSTALLDIR\" Secure=\"yes\"/>\n    \
         <Property Id=\"FID_SHORTCUTS\" Value=\"1\" Secure=\"yes\"/>";
    // For the list of installed programs; the Start menu names it too.
    let icon = win_key.map_or("", |_| {
        "    <Icon Id=\"app.ico\" SourceFile=\"app.ico\"/>\n    <Property Id=\"ARPPRODUCTICON\" Value=\"app.ico\"/>\n"
    });
    let menu = win_key.map_or("", |_| "\n      <Directory Id=\"ProgramMenuFolder\"/>");
    let slots: [(&str, String); 17] = [
        ("ICON", icon.into()),
        ("PROPERTIES", properties.into()),
        ("MENU", menu.into()),
        ("GUARD", guard(b, e, win_key)?),
        ("PRODUCT_CODE", id(&format!("product/{product}"))),
        ("PACKAGE_CODE", id(&format!("package/{product}/{hex}"))),
        ("UPGRADE_CODE", upgrade.to_string().to_uppercase()),
        ("TITLE", xml(&e.title())),
        ("VENDOR", xml(&m.vendor)),
        ("SUMMARY", xml(&m.summary)),
        ("HOMEPAGE", xml(&m.homepage)),
        ("VERSION", b.plan.version.clone()),
        ("MSI_VERSION", msi_version(&b.plan.version)?),
        ("FOLDER", folder),
        ("PACKAGE", e.package.clone()),
        ("DIRECTORIES", writer.out.trim_end().to_string()),
        ("REFERENCES", refs.trim_end().to_string()),
    ];
    let slots: Vec<(&str, &str)> = slots.iter().map(|(k, v)| (*k, v.as_str())).collect();
    fill(&read_text(&ws.join("packaging/windows/product.wxs.in"))?, &slots)
}

/// Where a version stands among those with the same `MAJOR.MINOR.PATCH`: the betas in their order, the
/// nightlies by date, the release. Fits the signed 32-bit numbers of Windows Installer.
fn order(version: &str) -> Result<u32, String> {
    const RELEASE: u32 = 100_000_000;
    match parse_version(version).map_err(|e| e.to_string())?.pre {
        None => Ok(RELEASE),
        Some(Pre::Beta(n)) if n < 10_000_000 => Ok(n),
        Some(Pre::Beta(n)) => Err(format!("{version}: beta {n} is too high for a Windows package")),
        // An eight-digit date, so it lies between the two.
        Some(Pre::Nightly(_)) => {
            let date = version.rsplit('.').next().and_then(|d| d.parse().ok());
            date.filter(|d| (10_000_000..RELEASE).contains(d)).ok_or_else(|| format!("{version}: bad date"))
        }
    }
}

/// Windows Installer compares `MAJOR.MINOR.PATCH` only, so to it a beta and its release are the same
/// version. A pre-release package therefore looks at what the installed package wrote to the registry
/// and refuses to replace a later one of the same number.
fn guard(b: &Build, e: &Entry, win_key: Option<&str>) -> Result<String, String> {
    let release = msi_version(&b.plan.version)?;
    if release == b.plan.version {
        return Ok("    <!-- A release may replace its own betas. -->".into());
    }
    let mut out = String::new();
    let own = order(&b.plan.version)?;
    let mut later = Vec::new();
    for (scope, root) in [("USER", "HKCU"), ("MACHINE", "HKLM")] {
        for (id, name) in [("NUMBER", "number"), ("ORDER", "order")] {
            let _ = writeln!(
                out,
                "    <Property Id=\"{scope}{id}\"><RegistrySearch Id=\"find_{}_{name}\" Root=\"{root}\" Key=\"{}\" \
                 Name=\"{name}\" Type=\"raw\" Win64=\"yes\"/></Property>",
                root.to_lowercase(),
                registry_key(e, win_key),
            );
        }
        later.push(format!("({scope}NUMBER = &quot;{release}&quot; AND {scope}ORDER &gt; {own})"));
    }
    let _ = write!(
        out,
        "    <Condition Message=\"A version of {} newer than this {} is installed.\">Installed OR NOT \
         ({})</Condition>",
        xml(&e.title()),
        b.plan.version,
        later.join(" OR "),
    );
    Ok(out)
}

/// Where the package states its version.
fn registry_key(e: &Entry, win_key: Option<&str>) -> String {
    win_key.map_or_else(|| format!("Software\\Metrology Maven\\Packages\\{}", e.package), str::to_string)
}

struct Writer<'a> {
    key: &'a str,
    out: String,
    refs: Vec<String>,
    folders: usize,
}

impl Writer<'_> {
    fn component(&mut self, depth: usize, id: String, name: &str, body: &str) {
        let pad = "  ".repeat(depth);
        let guid = code(&format!("component/{}/{name}", self.key)).to_string().to_uppercase();
        let _ =
            write!(self.out, "{pad}<Component Id=\"{id}\" Guid=\"{guid}\" Win64=\"yes\">\n{body}{pad}</Component>\n");
        self.refs.push(id);
    }

    fn folder(&mut self, f: &Folder<'_>, depth: usize) {
        let pad = "  ".repeat(depth);
        for (name, path) in &f.files {
            let n = self.refs.len();
            let source = path.replace('/', std::path::MAIN_SEPARATOR_STR);
            let body = format!("{pad}  <File Id=\"f{n}\" Name=\"{name}\" Source=\"{source}\" KeyPath=\"yes\"/>\n");
            self.component(depth, format!("c{n}"), path, &body);
        }
        for (name, sub) in &f.folders {
            // On a removal Windows Installer knows the folders that have files of the package, wherever they
            // are, and takes others for the usual ones. So what is undone then names the folder of the program.
            let id = if *name == "bin" && depth == 6 { "BinDir".to_string() } else { format!("d{}", self.folders) };
            let _ = writeln!(self.out, "{pad}<Directory Id=\"{id}\" Name=\"{name}\">");
            self.folders += 1;
            self.folder(sub, depth + 1);
            let _ = writeln!(self.out, "{pad}</Directory>");
        }
    }

    /// What depends on the scope: the registration (`HKMU` is the user's hive in a per-user
    /// install and the machine's otherwise) and the entry in `PATH`.
    fn scope(
        &mut self,
        b: &Build,
        e: &Entry,
        m: &Meta,
        win_key: Option<&str>,
        scope: &str,
        condition: &str,
    ) -> Result<(), String> {
        let exe = format!("[ProgramDir]bin\\{}", e.program());
        let version = &b.plan.version;
        let mut body = format!("              <Condition>{condition}</Condition>\n");
        let mut value = |key: &str, name: Option<&str>, value: &str, main: bool| {
            let name = name.map_or(String::new(), |n| format!(" Name=\"{n}\""));
            let main = if main { " KeyPath=\"yes\"" } else { "" };
            let _ = writeln!(
                body,
                "              <RegistryValue Root=\"HKMU\" Key=\"{key}\"{name} Type=\"string\" Value=\"{}\"{main}/>",
                xml(value)
            );
        };
        let key = &registry_key(e, win_key);
        value(key, Some("version"), version, true);
        // For `guard` of a later package: the version as Windows Installer sees it, and its place there.
        value(key, Some("number"), &msi_version(version)?, false);
        value(key, Some("order"), &order(version)?.to_string(), false);
        value(key, Some("exe"), &exe, false);
        value(key, Some("scope"), scope, false);
        if win_key.is_some() && m.opens_files {
            let class = format!("MetrologyMaven.{}.Project", e.package);
            let classes = "Software\\Classes";
            value(&format!("{classes}\\{class}"), None, "Metrology Maven project", false);
            value(&format!("{classes}\\{class}\\shell\\open\\command"), None, &format!("\"{exe}\" \"%1\""), false);
            value(&format!("{classes}\\.{}\\OpenWithProgids", m.project_extension), Some(&class), "", false);
        } else if win_key.is_none() {
            let system = if scope == "machine" { "yes" } else { "no" };
            let _ = writeln!(
                body,
                "              <Environment Id=\"path_{scope}\" Name=\"PATH\" Value=\"[BinDir]\" \
                 Action=\"set\" Part=\"last\" Permanent=\"no\" System=\"{system}\"/>"
            );
        }
        // Windows Installer removes the package's own folders; the shared one goes when it is empty.
        let _ = writeln!(
            body,
            "              <RemoveFolder Id=\"product_{scope}\" Directory=\"INSTALLDIR\" On=\"uninstall\"/>"
        );
        self.component(6, format!("scope_{scope}"), &format!("scope/{scope}"), &body);
        Ok(())
    }

    /// The entry of an app in the Start menu, for the user or for everybody as the install is.
    fn shortcut(&mut self, e: &Entry, key: &str) {
        let body = format!(
            "              <Condition>{SHORTCUT}</Condition>\n              \
             <Shortcut Id=\"start_menu\" Directory=\"ProgramMenuFolder\" Name=\"{}\" \
             Target=\"[ProgramDir]bin\\{}\" Icon=\"app.ico\"/>\n              \
             <RegistryValue Root=\"HKMU\" Key=\"{key}\" Name=\"shortcut\" Type=\"string\" Value=\"yes\" KeyPath=\"yes\"/>\n",
            xml(&e.title()),
            e.program(),
        );
        self.component(6, "shortcut".into(), "shortcut", &body);
    }
}

/// Removes the work folder when the build ends, however it ends.
struct Work(PathBuf);

impl Drop for Work {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn compile(b: &Build, e: &Entry, payload: &Tree, source: &str) -> Result<(), String> {
    let work = Work(b.out.join(format!(".pkg-win-{}-{}", e.package, std::process::id())));
    let io = |err: std::io::Error| format!("{}: {err}", work.0.display());
    for (path, node) in payload {
        if let Node::File { data, .. } = node {
            let to = work.0.join(path);
            to.parent().map_or(Ok(()), fs::create_dir_all).map_err(io)?;
            fs::write(&to, data).map_err(io)?;
            let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(u64::from(b.time));
            fs::File::options().write(true).open(&to).and_then(|f| f.set_modified(time)).map_err(io)?;
        }
    }
    fs::write(work.0.join("product.wxs"), source).map_err(io)?;
    if e.kind == Kind::App {
        fs::write(work.0.join("app.ico"), pkg::icon(&b.workspace, "ico")?).map_err(io)?;
    }
    let arch = match e.arch {
        Arch::X86_64 => "x64",
        Arch::Aarch64 => "arm64",
    };
    let run = |program: PathBuf, args: &[&str]| {
        let out = Command::new(&program).args(args).current_dir(&work.0).output();
        match out {
            Ok(o) if o.status.success() => Ok(()),
            Ok(o) => Err(format!(
                "{}: {}\n{}{}",
                program.display(),
                o.status,
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            )),
            Err(err) => Err(format!("cannot run {}: {err}", program.display())),
        }
    };
    let default = if cfg!(windows) { "wix3" } else { "wixl" };
    match b.toolset.as_deref().unwrap_or(default) {
        "wixl" => {
            // wixl knows neither component conditions nor PATH entries, and writes a wrong number
            // for the per-user-or-machine registry root (-1): set all three in the database.
            let plain = |l: &&str| !l.contains("<Condition>") && !l.contains("<Environment ");
            let plain: String = source.lines().filter(plain).map(|l| format!("{l}\n")).collect();
            fs::write(work.0.join("product.wxs"), plain).map_err(io)?;
            run("wixl".into(), &["-a", arch, "-o", "package.msi", "product.wxs"])?;
            let mut sql = vec!["UPDATE `Registry` SET `Root` = -1 WHERE `Root` = 4".to_string()];
            for (scope, condition) in SCOPES {
                sql.push(format!(
                    "UPDATE `Component` SET `Condition` = '{condition}' WHERE `Component` = 'scope_{scope}'"
                ));
            }
            if source.contains("<Shortcut ") {
                sql.push(format!("UPDATE `Component` SET `Condition` = '{SHORTCUT}' WHERE `Component` = 'shortcut'"));
            }
            if source.contains("<Environment ") {
                sql.push(
                    "CREATE TABLE `Environment` (`Environment` CHAR(72) NOT NULL, `Name` CHAR(255) NOT NULL \
                     LOCALIZABLE, `Value` CHAR(255) LOCALIZABLE, `Component_` CHAR(72) NOT NULL \
                     PRIMARY KEY `Environment`)"
                        .into(),
                );
                // `=` sets, `-` removes on uninstall, `*` is the machine environment, `[~];` appends.
                for ((scope, _), prefix) in SCOPES.iter().zip(["=-", "=-*"]) {
                    sql.push(format!(
                        "INSERT INTO `Environment` (`Environment`, `Name`, `Value`, `Component_`) VALUES \
                         ('path_{scope}', '{prefix}PATH', '[~];[BinDir]', 'scope_{scope}')"
                    ));
                }
                for (action, at) in [("RemoveEnvironmentStrings", 3300), ("WriteEnvironmentStrings", 5200)] {
                    sql.push(format!(
                        "INSERT INTO `InstallExecuteSequence` (`Action`, `Sequence`) VALUES ('{action}', {at})"
                    ));
                }
            }
            for q in &sql {
                run("msibuild".into(), &["package.msi", "-q", q])?;
            }
        }
        "wix3" => {
            // The WiX 3 installer sets WIX to its folder; else the tools must be on PATH.
            let tool = |name: &str| match std::env::var_os("WIX") {
                Some(dir) if !dir.is_empty() => Path::new(&dir).join("bin").join(name),
                _ => PathBuf::from(name),
            };
            run(tool("candle.exe"), &["-nologo", "-arch", arch, "-o", "product.wixobj", "product.wxs"])?;
            // These two checks want a shortcut that belongs to one user. Ours belongs to whom the install does.
            let silent = ["-sice:ICE43", "-sice:ICE57"];
            let args = [&["-nologo", "-spdb"][..], &silent, &["-o", "package.msi", "product.wixobj"]].concat();
            run(tool("light.exe"), &args)?;
        }
        other => return Err(format!("unknown --toolset {other}: use wix3 or wixl")),
    }
    fs::rename(work.0.join("package.msi"), b.out.join(&e.file_name)).map_err(io)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    fn inputs(package: &str) -> Result<(Build, Entry), String> {
        let ws = repo();
        let plan = pkg::parse_plan(&pkg::read(&ws.join("fixtures/rel/pkgwin/plan.json"), 1 << 20)?)?;
        let windows = |e: &&Entry| e.os == OsFamily::Windows && e.package == package;
        let entry = plan.entries.iter().find(windows).cloned().ok_or("no such entry")?;
        Ok((Build::for_tests(plan, ws, PathBuf::from("fixtures/rel/pkgwin/bin")), entry))
    }

    fn payload(b: &Build, e: &Entry) -> Tree {
        let mut t = Tree::from([(format!("bin/{}", e.program()), Node::file(0o755, b"stub".to_vec()))]);
        t.extend(b.assets(e).unwrap_or_default());
        t
    }

    #[test]
    fn versions_fit_windows_installer() {
        assert_eq!(msi_version("1.4.0-beta.1").as_deref(), Ok("1.4.0"));
        assert!(msi_version("256.0.0").is_err());
        let order = |pre: &str| order(&format!("1.4.0{pre}"));
        let sorted = ["-beta.1", "-beta.2", "-beta.10", "-nightly.20261101", "-nightly.20261102", ""].map(order);
        assert!(sorted.iter().all(Result::is_ok) && sorted.is_sorted(), "{sorted:?}");
        assert!(order("-beta.10000000").is_err());
    }

    /// AC-5: the verifier's files are the program, licences and documentation.
    #[test]
    fn the_verifier_package_holds_only_the_verifier() -> Result<(), String> {
        let (b, e) = inputs("fid-verify")?;
        for f in payload(&b, &e).keys() {
            assert!(f == "bin/fid-verify.exe" || f.starts_with("licences/") || f.starts_with("docs/"), "{f}");
        }
        Ok(())
    }

    /// REQ-002, 004, 007: per user by default, no custom action, numeric and full version; the
    /// source names every file once and is the same for the same input.
    #[test]
    fn the_installer_source_says_what_the_node_asks() -> Result<(), String> {
        let (b, e) = inputs("fid")?;
        let m = pkg::meta(&b.workspace, &e)?;
        let tree = payload(&b, &e);
        let text = source(&b, &e, &m, &tree, None)?;
        assert_eq!(text, source(&b, &e, &m, &tree, None)?);
        for want in [
            "<Property Id=\"ALLUSERS\" Value=\"2\" Secure=\"yes\"/>",
            "<Property Id=\"MSIINSTALLPERUSER\" Value=\"1\" Secure=\"yes\"/>",
            "<Property Id=\"FULLVERSION\" Value=\"1.4.0-beta.1\"/>",
            "<Property Id=\"INSTALLDIR\" Secure=\"yes\"/>",
            "<Property Id=\"FID_SHORTCUTS\" Value=\"1\" Secure=\"yes\"/>",
            " Version=\"1.4.0\" ",
            "<Directory Id=\"INSTALLDIR\" Name=\"Fiducial\">",
            "Name=\"PATH\" Value=\"[BinDir]\" Action=\"set\" Part=\"last\" Permanent=\"no\" System=\"no\"/>",
        ] {
            assert!(text.contains(want), "{want}\n{text}");
        }
        // A program for the command line is not in the Start menu.
        assert!(!text.contains("CustomAction") && !text.contains("Shortcut ") && !text.contains("ProgramMenu"));
        // The settings of the machine are beside the packages (D-101): not in them, and with no rights,
        // removal of files or folders with contents that could touch them.
        for not in ["settings.json", "Permission", "RemoveFile", "RemoveFolderEx", "CreateFolder"] {
            assert!(!text.contains(not), "{not}");
        }
        // A beta refuses to replace its release or a later beta; a release has nothing to refuse.
        assert_eq!(text.matches("<RegistrySearch ").count(), 4);
        assert!(text.contains("(USERNUMBER = &quot;1.4.0&quot; AND USERORDER &gt; 1)"), "{text}");
        assert_eq!(text.matches("<File ").count(), tree.len());
        assert_eq!(text.matches("<Component ").count(), text.matches("<ComponentRef ").count());
        Ok(())
    }

    /// A new version keeps the upgrade and component codes and gets new product and package codes.
    #[test]
    fn codes_follow_windows_installer_rules() -> Result<(), String> {
        let (mut b, e) = inputs("fid")?;
        let m = pkg::meta(&b.workspace, &e)?;
        let tree = payload(&b, &e);
        let old = source(&b, &e, &m, &tree, None)?;
        b.plan.version = "1.4.1".into();
        let new = source(&b, &e, &m, &tree, None)?;
        assert!(!new.contains("<RegistrySearch "));
        let all = |s: &str, key: &str| -> Vec<String> {
            s.split(&format!(" {key}=\"")).skip(1).filter_map(|r| r.split('"').next()).map(str::to_string).collect()
        };
        assert_eq!(all(&old, "Guid"), all(&new, "Guid"));
        assert_eq!(all(&old, "UpgradeCode"), all(&new, "UpgradeCode"));
        assert_ne!(all(&old, "Id")[..2], all(&new, "Id")[..2]);
        Ok(())
    }

    /// An app gets its registration (ECO.REL.PKG.REG) and an entry in "Open with", and no PATH.
    #[test]
    fn an_app_is_registered() -> Result<(), String> {
        let (b, e) = inputs("report")?;
        let m = pkg::meta(&b.workspace, &e)?;
        let reg = pkg::registration(&repo().join("fixtures/rel/pkgwin/registration.toml"), "report")?;
        let text = source(&b, &e, &m, &payload(&b, &e), Some(&reg.win_key))?;
        for want in [
            "Key=\"Software\\Metrology Maven\\Apps\\report\" Name=\"exe\" Type=\"string\" Value=\"[ProgramDir]bin\\report.exe\"",
            "Key=\"Software\\Classes\\.fid\\OpenWithProgids\" Name=\"MetrologyMaven.report.Project\"",
            "Value=\"&quot;[ProgramDir]bin\\report.exe&quot; &quot;%1&quot;\"",
        ] {
            assert!(text.contains(want), "{want}\n{text}");
        }
        assert!(!text.contains("<Environment "));
        assert_eq!(text.matches("<Shortcut ").count(), 1);
        assert!(text.contains("<Condition>FID_SHORTCUTS = \"1\"</Condition>"));
        assert!(text.contains("Name=\"Metrology Maven Report\" Target=\"[ProgramDir]bin\\report.exe\""), "{text}");
        Ok(())
    }

    /// An app that takes no file is not offered for any, and is not in `PATH` either.
    #[test]
    fn an_app_that_opens_no_files_does_not_say_it_does() -> Result<(), String> {
        let (b, mut e) = inputs("report")?;
        e.package = "inspect".into();
        let m = pkg::meta(&b.workspace, &e)?;
        let reg = pkg::registration(&repo().join("packaging/registration.toml"), "inspect")?;
        let text = source(&b, &e, &m, &payload(&b, &e), Some(&reg.win_key))?;
        assert!(!text.contains("OpenWithProgids") && !text.contains("Software\\Classes") && !text.contains("PATH"));
        assert!(text.contains("<Icon Id=\"app.ico\"") && text.contains(" Icon=\"app.ico\"/>"), "{text}");
        assert!(m.summary.contains("3MF") && !m.summary.contains("CAD"), "{}", m.summary);
        Ok(())
    }
}
