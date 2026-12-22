//! `cargo xtask rel pkg-linux`: the Linux packages of the package plan (spec node
//! `ECO.REL.PKG.LINUX`).
//!
//! For every Linux entry of the plan three files are written, named after the planned `.tar.gz`:
//!
//! - `.tar.gz`: one folder with `install.sh`, `uninstall.sh`, `FILES` (the payload's file list),
//!   `payload/` and, for an app, `integration/` (desktop entry and MIME type). `install.sh`
//!   installs for the current user, without root and without network;
//! - `.deb` and `.rpm`: the payload below `/opt/metrologymaven/<package>/` with a link in
//!   `/usr/bin`, and for an app the desktop entry, MIME type and registration below `/usr/share`.
//!   Neither has a maintainer script.
//!
//! The per-user program folder comes from `platform/peruser-layout.toml`
//! (`PLAT.DEPLOY.NOADMIN.LAYOUT`), the app registration from `packaging/registration.toml`
//! (`ECO.REL.PKG.REG`), names and dependencies from `packaging/package.toml`, scripts and entries
//! from `packaging/linux/`. The `fid-verify` packages install
//! the program, licences and documentation only.
//!
//! The `.deb` and `.rpm` writers are part of this module: `dpkg-deb` and `rpmbuild` put build
//! times or host names into their output and exist only on some build machines.

mod rpm;

use crate::rel::pkg::archive::{ar, below, gzip, tar, with_folders, Node, Tree};
use crate::rel::pkg::{self, fill, read_text, Build, Command, Entry, Kind, Meta, PRODUCT};
use fid_install::install_manifest::InstallKind;
use fid_platform_core::matrix::{Arch, OsFamily};
use std::path::Path;
use std::process::ExitCode;

const TEMPLATES: &str = "packaging/linux";

/// `rel pkg-linux`.
pub fn cli(args: &[String]) -> ExitCode {
    pkg::run(&Command { name: "pkg-linux", accepts: is_linux, build }, args)
}

fn is_linux(os: OsFamily) -> bool {
    !matches!(os, OsFamily::Windows | OsFamily::Macos)
}

/// The per-user program folder below the XDG data root, for example `fiducial/app`.
fn app_dir(ws: &Path) -> Result<String, String> {
    pkg::install_dir(ws, "ubuntu", "{home}/.local/share/")
}

/// SemVer orders `1.4.0-beta.1` before `1.4.0`; both package managers write that `1.4.0~beta.1`.
fn os_version(version: &str) -> String {
    version.replacen('-', "~", 1).replace('-', ".")
}

/// The desktop integration files of an app: the desktop entry with an `@EXE@` slot, and the MIME
/// type. The file name of the MIME definition is the app's own, so two apps never share a file.
struct Integration {
    desktop_file: String,
    mime_file: String,
    desktop: String,
    mime: String,
}

fn integration(b: &Build, e: &Entry, m: &Meta, registration: &Path) -> Result<Option<Integration>, String> {
    if e.kind != Kind::App {
        return Ok(None);
    }
    let reg = pkg::registration(registration, &e.package)?;
    let dir = b.workspace.join(TEMPLATES);
    let slots = [("TITLE", e.title()), ("SUMMARY", m.summary.clone()), ("EXTENSION", m.project_extension.clone())];
    let slots: Vec<(&str, &str)> = slots.iter().map(|(k, v)| (*k, v.as_str())).collect();
    Ok(Some(Integration {
        mime_file: format!("{}.xml", reg.bundle_id),
        desktop_file: reg.desktop_file,
        desktop: fill(&read_text(&dir.join("app.desktop.in"))?, &slots)?,
        mime: fill(&read_text(&dir.join("mime.xml.in"))?, &slots)?,
    }))
}

fn build(b: &Build, e: &Entry, registration: &Path) -> Result<Vec<String>, String> {
    let m = pkg::meta(&b.workspace, e.kind)?;
    let desk = integration(b, e, &m, registration)?;
    let (deb_name, rpm_name) = (e.variant(".tar.gz", ".deb")?, e.variant(".tar.gz", ".rpm")?);
    b.write(&e.file_name, &portable(b, e, desk.as_ref())?)?;
    let system = system_tree(b, e, &m, desk.as_ref())?;
    b.write(&deb_name, &deb(b, e, &m, &system)?)?;
    b.write(&rpm_name, &rpm_package(b, e, &m, system)?)?;
    Ok(vec![e.file_name.clone(), deb_name, rpm_name])
}

/// The per-user archive.
fn portable(b: &Build, e: &Entry, desk: Option<&Integration>) -> Result<Vec<u8>, String> {
    let payload = b.payload(e, InstallKind::PerUser)?;
    let list: String = payload.keys().map(|p| format!("{p}\n")).collect();
    let mut tree = below("payload", payload);
    tree.insert("FILES".into(), Node::file(0o644, list.into_bytes()));
    let title = e.title();
    let app_dir = app_dir(&b.workspace)?;
    let reg_dir = format!("{PRODUCT}/apps.d");
    let common = read_text(&b.workspace.join(TEMPLATES).join("common.sh"))?;
    let slots = [
        // First, since it has slots of its own.
        ("COMMON", common.trim_end()),
        ("TITLE", title.as_str()),
        ("VERSION", &b.plan.version),
        ("PACKAGE", &e.package),
        ("BINARY", &e.binary),
        ("APP_DIR", &app_dir),
        ("REG_DIR", &reg_dir),
        ("DESKTOP", desk.map_or("", |d| &d.desktop_file)),
        ("MIME", desk.map_or("", |d| &d.mime_file)),
    ];
    for script in ["install.sh", "uninstall.sh"] {
        let text = fill(&read_text(&b.workspace.join(TEMPLATES).join(script))?, &slots)?;
        tree.insert(script.into(), Node::file(0o755, text.into_bytes()));
    }
    if let Some(d) = desk {
        tree.insert("integration/app.desktop".into(), Node::file(0o644, d.desktop.clone().into_bytes()));
        tree.insert("integration/mime.xml".into(), Node::file(0o644, d.mime.clone().into_bytes()));
    }
    let folder = e.variant(".tar.gz", "")?;
    gzip(&tar(&with_folders(below(&folder, tree)), "", b.time)?, b.time)
}

/// The machine-wide file tree, relative to `/`.
fn system_tree(b: &Build, e: &Entry, m: &Meta, desk: Option<&Integration>) -> Result<Tree, String> {
    let root = format!("opt/{PRODUCT}/{}", e.package);
    let mut tree = below(&root, b.payload(e, InstallKind::Machine)?);
    let exe = format!("/usr/bin/{}", e.binary);
    tree.insert(exe[1..].to_string(), Node::Link(format!("/{root}/bin/{}", e.binary)));
    if let Some(d) = desk {
        let desktop = fill(&d.desktop, &[])?.replace("@EXE@", &exe);
        let entry =
            format!("id = \"{}\"\nversion = \"{}\"\nexe = \"{exe}\"\nscope = \"machine\"\n", e.package, b.plan.version);
        let share = [
            (format!("applications/{}", d.desktop_file), desktop),
            (format!("mime/packages/{}", d.mime_file), d.mime.clone()),
            (format!("{PRODUCT}/apps.d/{}.toml", e.package), entry),
        ];
        for (path, text) in share {
            tree.insert(format!("usr/share/{path}"), Node::file(0o644, text.into_bytes()));
        }
    }
    let copyright = format!(
        "Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/\nUpstream-Name: {}\nSource: {}\n\n\
         Files: *\nCopyright: {}\nLicense: {}\n The full texts are in /{root}/licences/.\n",
        e.title(),
        m.homepage,
        m.vendor,
        m.licence.replace(" OR ", " or "),
    );
    tree.insert(format!("usr/share/doc/{}/copyright", e.package_name()), Node::file(0o644, copyright.into_bytes()));
    Ok(tree)
}

fn deb(b: &Build, e: &Entry, m: &Meta, system: &Tree) -> Result<Vec<u8>, String> {
    let arch = match e.arch {
        Arch::X86_64 => "amd64",
        Arch::Aarch64 => "arm64",
    };
    let kib = system.values().map(|n| n.data().len().div_ceil(1024)).sum::<usize>();
    let control = format!(
        "Package: {}\nVersion: {}\nArchitecture: {arch}\nMaintainer: {}\nInstalled-Size: {kib}\nDepends: {}\n\
         Section: science\nPriority: optional\nHomepage: {}\nDescription: {}\n {}\n",
        e.package_name(),
        os_version(&b.plan.version),
        m.contact,
        m.depends_deb.join(", "),
        m.homepage,
        m.summary,
        m.description,
    );
    let pack = |t: Tree| gzip(&tar(&with_folders(t), "./", b.time)?, b.time);
    let control = pack(Tree::from([("control".to_string(), Node::file(0o644, control.into_bytes()))]))?;
    let members =
        [("debian-binary", b"2.0\n".to_vec()), ("control.tar.gz", control), ("data.tar.gz", pack(system.clone())?)];
    Ok(ar(&members, b.time))
}

fn rpm_package(b: &Build, e: &Entry, m: &Meta, system: Tree) -> Result<Vec<u8>, String> {
    // The package owns its folders below /opt and in the documentation, never a folder of the system.
    let own = [format!("opt/{PRODUCT}"), format!("usr/share/{PRODUCT}"), format!("usr/share/doc/{}", e.package_name())];
    let files: Tree = with_folders(system)
        .into_iter()
        .filter(|(p, n)| *n != Node::Dir || own.iter().any(|o| p.starts_with(o)))
        .collect();
    let name = e.package_name();
    let version = os_version(&b.plan.version);
    let meta = rpm::Meta {
        name: &name,
        version: &version,
        arch: e.arch.as_str(),
        summary: &m.summary,
        description: &m.description,
        licence: &m.licence,
        homepage: &m.homepage,
        vendor: &m.vendor,
        requires: &m.depends_rpm,
        time: b.time,
    };
    rpm::build(&meta, &files)
}

#[cfg(test)]
mod tests {
    use super::os_version;

    #[test]
    fn a_pre_release_sorts_before_its_release() {
        assert_eq!(os_version("1.4.0"), "1.4.0");
        assert_eq!(os_version("1.4.0-beta.1"), "1.4.0~beta.1");
    }
}
