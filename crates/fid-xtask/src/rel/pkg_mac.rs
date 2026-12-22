//! `cargo xtask rel pkg-mac`: the macOS packages of the package plan (spec node
//! `ECO.REL.PKG.MAC`).
//!
//! - App: a `.dmg` holding `<title>.app` and a link to the Applications folder. The bundle's
//!   `Info.plist` comes from `packaging/macos/Info.plist.in`; its identifier from
//!   `packaging/registration.toml` (`ECO.REL.PKG.REG`). The disk image is made by macOS's own
//!   `hdiutil`, so app packages build on macOS only.
//! - `fid` and `fid-verify`: a `.tar.gz` of one folder with the program, licences and
//!   documentation, among it `docs/INSTALL.md`. These build on any system.
//!
//! There is no installer script in any package. Signing and notarisation are
//! `ECO.REL.SIGN.OSSIGN`'s.

use crate::rel::pkg::archive::{below, gzip, tar, with_folders, Node, Tree};
use crate::rel::pkg::{self, fill, read_text, Build, Entry, Kind};
use fid_install::install_manifest::InstallKind;
use fid_platform_core::matrix::OsFamily;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

/// `rel pkg-mac`.
pub fn cli(args: &[String]) -> ExitCode {
    pkg::run(&pkg::Command { name: "pkg-mac", accepts: |os| os == OsFamily::Macos, build }, args)
}

fn build(b: &Build, e: &Entry, registration: &Path) -> Result<Vec<String>, String> {
    if e.kind == Kind::App {
        disk_image(b, e, &bundle(b, e, registration)?)?;
    } else {
        b.write(&e.file_name, &archive(b, e)?)?;
    }
    Ok(vec![e.file_name.clone()])
}

fn archive(b: &Build, e: &Entry) -> Result<Vec<u8>, String> {
    let slots = [
        ("TITLE", e.title()),
        ("VERSION", b.plan.version.clone()),
        ("PACKAGE", e.package.clone()),
        ("BINARY", e.binary.clone()),
    ];
    let slots: Vec<(&str, &str)> = slots.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let note = fill(&read_text(&b.workspace.join("packaging/macos/INSTALL.md.in"))?, &slots)?;
    let extra = Tree::from([("docs/INSTALL.md".to_string(), Node::file(0o644, note.into_bytes()))]);
    let tree = b.payload_with(e, InstallKind::PerUser, extra)?;
    let folder = e.variant(".tar.gz", "")?;
    gzip(&tar(&with_folders(below(&folder, tree)), "", b.time)?, b.time)
}

/// The app bundle, below its own folder name.
fn bundle(b: &Build, e: &Entry, registration: &Path) -> Result<Tree, String> {
    let m = pkg::meta(&b.workspace, e)?;
    let reg = pkg::registration(registration, &e.package)?;
    // Only an app that opens files is offered for them.
    let types = match m.opens_files {
        true => read_text(&b.workspace.join("packaging/macos/types.plist.in"))?,
        false => String::new(),
    };
    let slots = [
        // First, since it has a slot of its own.
        ("TYPES", types),
        ("BUNDLE_ID", reg.bundle_id),
        ("TITLE", e.title()),
        ("BINARY", e.binary.clone()),
        ("VERSION", b.plan.version.clone()),
        ("MIN_SYSTEM", min_system(&b.workspace, e)?),
        ("EXTENSION", m.project_extension),
    ];
    let slots: Vec<(&str, &str)> = slots.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let plist = fill(&read_text(&b.workspace.join("packaging/macos/Info.plist.in"))?, &slots)?;
    let notices = pkg::notices::tree(b, e)?;
    // Beside the app too, where it is seen when the image is opened.
    let mark = notices.get(pkg::notices::NOT_FOR_RELEASE).cloned();
    let mut tree = below("Contents/Resources", b.assets(e)?);
    tree.extend(below("Contents/Resources", notices));
    tree.insert("Contents/Resources/app.icns".into(), Node::file(0o644, pkg::icon(&b.workspace, "icns")?));
    tree.insert("Contents/Info.plist".into(), Node::file(0o644, plist.into_bytes()));
    tree.insert(format!("Contents/MacOS/{}", e.binary), Node::file(0o755, b.program(e)?));
    let mut image = below(&format!("{}.app", e.title()), tree);
    image.extend(mark.map(|node| ("NOT-FOR-RELEASE.txt".to_string(), node)));
    Ok(image)
}

/// The oldest macOS version the support matrix lists for the architecture.
fn min_system(ws: &Path, e: &Entry) -> Result<String, String> {
    let path = ws.join("platform/support-matrix.toml");
    let table = pkg::read_toml(&path)?;
    let rows = table.get("row").and_then(toml::Value::as_array).map_or(&[][..], Vec::as_slice);
    let text = |r: &toml::Value, k: &str| r.get(k).and_then(toml::Value::as_str).map(str::to_string);
    let is = |r: &&toml::Value| {
        text(r, "os").as_deref() == Some("macos") && text(r, "arch").as_deref() == Some(e.arch.as_str())
    };
    let versions = rows.iter().filter(is).filter_map(|r| text(r, "version_min"));
    let major = versions.filter_map(|v| v.split('.').next().and_then(|m| m.parse::<u32>().ok())).min();
    major.map(|m| format!("{m}.0")).ok_or_else(|| format!("{}: no macOS row for {}", path.display(), e.arch.as_str()))
}

/// Removes the work folder when the build ends, however it ends.
struct Work(PathBuf);

impl Drop for Work {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn disk_image(b: &Build, e: &Entry, tree: &Tree) -> Result<(), String> {
    if !cfg!(target_os = "macos") {
        return Err("a disk image can be made on macOS only".into());
    }
    let work = Work(b.out.join(format!(".pkg-mac-{}-{}", e.package, std::process::id())));
    let io = |err: std::io::Error| format!("{}: {err}", work.0.display());
    let image = work.0.join("image");
    for (path, node) in tree {
        let to = image.join(path);
        to.parent().map_or(Ok(()), fs::create_dir_all).map_err(io)?;
        fs::write(&to, node.data()).map_err(io)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&to, fs::Permissions::from_mode(node.mode())).map_err(io)?;
        }
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink("/Applications", image.join("Applications")).map_err(io)?;
    let done = Command::new("hdiutil")
        .args(["create", "-quiet", "-format", "UDZO", "-fs", "HFS+", "-volname", &e.title(), "-srcfolder"])
        .arg(&image)
        .arg(work.0.join("package.dmg"))
        .output()
        .map_err(|err| format!("cannot run hdiutil: {err}"))?;
    if !done.status.success() {
        return Err(format!("hdiutil: {}\n{}", done.status, String::from_utf8_lossy(&done.stderr)));
    }
    fs::rename(work.0.join("package.dmg"), b.out.join(&e.file_name)).map_err(io)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inputs(package: &str) -> Result<(Build, Entry), String> {
        let ws = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let plan = pkg::parse_plan(&pkg::read(&ws.join("fixtures/rel/pkgmac/plan.json"), 1 << 20)?)?;
        let entry = plan.entries.iter().find(|e| e.package == package).cloned().ok_or("no such entry")?;
        let bin = ws.join("fixtures/rel/pkgmac/bin");
        Ok((Build::for_tests(plan, ws, bin), entry))
    }

    /// AC-3: identifier, versions and document type of the bundle.
    #[test]
    fn the_bundle_says_what_the_registration_says() -> Result<(), String> {
        let (b, e) = inputs("report")?;
        let tree = bundle(&b, &e, &b.workspace.join("fixtures/rel/pkgmac/registration.toml"))?;
        let plist = tree.get("Metrology Maven Report.app/Contents/Info.plist").ok_or("no Info.plist")?;
        let plist = String::from_utf8_lossy(plist.data()).into_owned();
        let value = |key: &str| {
            let rest = plist.split(&format!("<key>{key}</key>")).nth(1)?;
            Some(rest.split("<string>").nth(1)?.split("</string>").next()?.to_string())
        };
        assert_eq!(value("CFBundleIdentifier").as_deref(), Some("io.metrologymaven.report"));
        assert_eq!(value("CFBundleShortVersionString").as_deref(), Some("1.4.0"));
        assert_eq!(value("CFBundleVersion").as_deref(), Some("1.4.0"));
        assert_eq!(value("LSItemContentTypes").as_deref(), Some("io.metrologymaven.project"));
        assert_eq!(value("LSMinimumSystemVersion").as_deref(), Some("15.0"));
        assert!(tree.contains_key("Metrology Maven Report.app/Contents/MacOS/report"));
        // Of the software of others, as in every other package.
        for notice in [pkg::notices::THIRD_PARTY, pkg::notices::STANDARD_LIBRARY] {
            assert!(tree.contains_key(&format!("Metrology Maven Report.app/Contents/Resources/{notice}")), "{notice}");
        }
        assert!(!tree.contains_key("NOT-FOR-RELEASE.txt"));
        Ok(())
    }

    /// An app that takes no file is not offered for any, and has an icon as every app.
    #[test]
    fn an_app_that_opens_no_files_does_not_say_it_does() -> Result<(), String> {
        let (b, mut e) = inputs("report")?;
        let of = |b: &Build, e: &Entry| -> Result<(String, bool), String> {
            let tree = bundle(b, e, &b.workspace.join("packaging/registration.toml"))?;
            let app = format!("{}.app/Contents", e.title());
            let plist = tree.get(&format!("{app}/Info.plist")).ok_or("no Info.plist")?;
            let icon = tree.contains_key(&format!("{app}/Resources/app.icns"));
            Ok((String::from_utf8_lossy(plist.data()).into_owned(), icon))
        };
        let (plist, icon) = of(&b, &e)?;
        assert!(plist.contains("CFBundleDocumentTypes") && icon);
        e.package = "inspect".into();
        let (plist, icon) = of(&b, &e)?;
        assert!(!plist.contains("DocumentTypes") && !plist.contains("UTExported") && icon, "{plist}");
        Ok(())
    }

    /// AC-4: the verifier's archive holds the program, licences and documentation.
    #[test]
    fn the_verifier_archive_holds_only_the_verifier() -> Result<(), String> {
        let (b, e) = inputs("fid-verify")?;
        let tree = b.payload_with(&e, InstallKind::PerUser, Tree::new())?;
        for f in tree.keys() {
            assert!(f == "bin/fid-verify" || f.starts_with("licences/") || f.starts_with("docs/"), "{f}");
        }
        assert_eq!(archive(&b, &e)?, archive(&b, &e)?);
        Ok(())
    }
}
