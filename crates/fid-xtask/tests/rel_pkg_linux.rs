//! ECO.REL.PKG.LINUX: the Linux packages of a package plan.
//!
//! AC-2 (per-user install, run, entries), AC-4 (uninstall) and the script part of AC-5 run here on
//! any Linux machine. The container runs of AC-2 to AC-4 on each Tier 1 distribution without a
//! network, and `shellcheck`, are `packaging/linux/smoke.sh` and the `packages` workflow.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const STEM: &str = "metrologymaven-report-1.4.0-beta.1-ubuntu-x86_64";

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

fn fixture(name: &str) -> PathBuf {
    repo().join("fixtures/rel/pkglinux").join(name)
}

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Temp {
        let dir = std::env::temp_dir().join(format!("fid-pkg-linux-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Temp(dir)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn build_with(out: &Path, plan: &Path, bin: &Path, extra: &[&str]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_fid-xtask"));
    c.args(["rel", "pkg-linux", "--plan"]).arg(plan).arg("--bin").arg(bin).arg("--out").arg(out);
    c.arg("--workspace").arg(repo()).arg("--registration").arg(fixture("registration.toml"));
    c.arg("--metadata").arg(repo().join("fixtures/rel/notices/metadata.json")).args(extra);
    c.output().unwrap()
}

fn build(out: &Path) {
    let o = build_with(out, &fixture("plan.json"), &fixture("bin"), &[]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
}

fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for e in fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            let rel = p.strip_prefix(root).unwrap().to_string_lossy().into_owned();
            if p.is_symlink() {
                out.insert(rel, fs::read_link(&p).unwrap().to_string_lossy().into_owned().into_bytes());
            } else if p.is_dir() {
                walk(root, &p, out);
            } else {
                out.insert(rel, fs::read(&p).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

fn unpack(archive: &Path, to: &Path) {
    let s = Command::new("tar").arg("-xzf").arg(archive).arg("-C").arg(to).status().unwrap();
    assert!(s.success());
}

/// Runs a script or program with `home` as the user's home and only the core utilities on PATH.
fn run(home: &Path, xdg: Option<&Path>, program: &Path, args: &[&str]) -> Output {
    let mut c = Command::new(program);
    c.args(args).env_clear().env("HOME", home).env("PATH", "/usr/bin:/bin");
    if let Some(x) = xdg {
        c.env("XDG_DATA_HOME", x);
    }
    c.output().unwrap()
}

fn ok(o: &Output) {
    assert!(o.status.success(), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
}

/// AC-1: every planned file exists with its planned name, its `.deb` and `.rpm` beside it, and one
/// result record per package; the Windows entry of the plan is not built.
#[test]
fn every_planned_file_is_built() {
    let t = Temp::new("ac1");
    build(&t.0);
    let mut want = Vec::new();
    for p in ["fid", "fid-verify", "report"] {
        for ext in ["deb", "rpm", "tar.gz"] {
            want.push(format!("metrologymaven-{p}-1.4.0-beta.1-ubuntu-x86_64.{ext}"));
        }
        want.push(format!("results/ubuntu-x86_64-{p}.json"));
    }
    want.sort();
    let built = files(&t.0);
    assert_eq!(built.keys().cloned().collect::<Vec<_>>(), want);
    assert_eq!(
        built["results/ubuntu-x86_64-report.json"],
        br#"{"arch":"x86_64","os":"ubuntu","package":"report","status":"success","version":"1.4.0-beta.1"}"#
    );
}

/// D1: the same inputs give the same bytes.
#[test]
fn builds_are_reproducible() {
    let (a, b) = (Temp::new("repro-a"), Temp::new("repro-b"));
    build(&a.0);
    build(&b.0);
    assert!(files(&a.0) == files(&b.0));
}

/// AC-2 and AC-4, on this machine: install, self-check, entries, upgrade, uninstall.
#[test]
fn install_run_upgrade_and_uninstall_as_a_user() {
    let t = Temp::new("ac2");
    build(&t.0);
    // A home folder with a space, and once with a data folder of its own.
    for (name, xdg) in [("home one", None), ("home two", Some("own data"))] {
        let home = t.0.join(name);
        let data = xdg.map_or_else(|| home.join(".local/share"), |x| home.join(x));
        fs::create_dir_all(home.join("projects/fixture")).unwrap();
        fs::write(home.join("projects/fixture/format"), "a project").unwrap();
        fs::create_dir_all(data.join("fiducial/catalog")).unwrap();
        fs::write(data.join("fiducial/catalog/catalog.sqlite"), "the user's catalogue").unwrap();
        let before = files(&home);
        let unpacked = t.0.join(format!("unpacked {name}"));
        fs::create_dir(&unpacked).unwrap();
        unpack(&t.0.join(format!("{STEM}.tar.gz")), &unpacked);
        let dir = unpacked.join(STEM);
        let xdg = xdg.map(|_| data.as_path());

        ok(&run(&home, xdg, &dir.join("install.sh"), &[]));
        let exe = home.join(".local/bin/report");
        let o = run(&home, xdg, &exe, &["--self-check"]);
        ok(&o);
        assert_eq!(o.stdout, b"report: self-check passed\n");
        let desktop = fs::read_to_string(data.join("applications/io.metrologymaven.report.desktop")).unwrap();
        assert!(desktop.contains(&format!("\nExec=\"{}\" %f\n", exe.display())), "{desktop}");
        assert!(desktop.contains("\nMimeType=application/x-metrologymaven-project;\n"));
        let entry: toml::Table =
            fs::read_to_string(data.join("metrologymaven/apps.d/report.toml")).unwrap().parse().unwrap();
        let get = |k: &str| entry[k].as_str().unwrap().to_string();
        assert_eq!([get("id"), get("version"), get("scope")], ["report", "1.4.0-beta.1", "user"]);
        assert_eq!(get("exe"), exe.display().to_string());

        // The install manifest lists exactly what is installed.
        let root = data.join("fiducial/app/report");
        let bytes = fs::read(root.join("install-manifest.json")).unwrap();
        let m = fid_install::install_manifest::parse_install_manifest(&bytes, "m").unwrap();
        let mut listed: Vec<String> = m.files.iter().map(|f| f.relpath.clone()).collect();
        listed.push("install-manifest.json".into());
        listed.sort();
        assert_eq!(files(&root).into_keys().collect::<Vec<_>>(), listed);

        // A second run replaces the installed version, and a file the user added survives it.
        let installed = files(&home);
        ok(&run(&home, xdg, &dir.join("install.sh"), &[]));
        assert!(files(&home) == installed);
        fs::write(root.join("bin/mine.txt"), "mine").unwrap();
        ok(&run(&home, xdg, &dir.join("install.sh"), &[]));
        fs::remove_file(root.join("bin/mine.txt")).unwrap();
        assert!(files(&home) == installed);

        ok(&run(&home, xdg, &data.join("fiducial/app/receipts/report/uninstall.sh"), &[]));
        assert!(files(&home) == before);
        assert!(!data.join("fiducial/app").exists());
    }
}

/// An older version replaces a newer one only on request, and a beta counts as older than its
/// release.
#[test]
fn a_downgrade_has_to_be_asked_for() {
    let t = Temp::new("downgrade");
    let plan = fs::read_to_string(fixture("plan.json")).unwrap();
    let (home, mut scripts) = (t.0.join("home"), Vec::new());
    fs::create_dir(&home).unwrap();
    for version in ["1.4.0-beta.1", "1.4.0-beta.10", "1.4.0", "1.10.0"] {
        let dir = t.0.join(version);
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("plan.json"), plan.replace("1.4.0-beta.1", version)).unwrap();
        let o = build_with(&dir, &dir.join("plan.json"), &fixture("bin"), &["--package", "report"]);
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let stem = format!("metrologymaven-report-{version}-ubuntu-x86_64");
        unpack(&dir.join(format!("{stem}.tar.gz")), &dir);
        scripts.push(dir.join(stem).join("install.sh"));
    }
    for script in &scripts {
        ok(&run(&home, None, script, &[]));
    }
    let installed = files(&home);
    for script in &scripts[..3] {
        let o = run(&home, None, script, &[]);
        assert_eq!(o.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&o.stderr).contains("--downgrade"));
        assert!(files(&home) == installed);
    }
    ok(&run(&home, None, &scripts[2], &["--downgrade"]));
    assert_eq!(run(&home, None, &scripts[1], &[]).status.code(), Some(1), "a beta over its release");
    assert_eq!(run(&home, None, &scripts[2], &["--force"]).status.code(), Some(1));
}

/// `install.sh` replaces nothing it did not write, and changes nothing when it refuses.
#[test]
fn a_foreign_file_stops_the_install() {
    let t = Temp::new("foreign");
    build(&t.0);
    unpack(&t.0.join(format!("{STEM}.tar.gz")), &t.0);
    let script = t.0.join(STEM).join("install.sh");
    let home = t.0.join("home");
    fs::create_dir_all(home.join(".local/bin")).unwrap();
    fs::write(home.join(".local/bin/report"), "another program").unwrap();
    let before = files(&home);
    let o = run(&home, None, &script, &[]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("belongs to something else"));
    assert!(files(&home) == before);
    // A home folder whose name would break the desktop entry is refused as well.
    let odd = t.0.join("ho\"me");
    fs::create_dir(&odd).unwrap();
    assert_eq!(run(&odd, None, &script, &[]).status.code(), Some(1));
    assert!(files(&odd).is_empty());
}

/// An unpacked per-user package and an empty home.
fn unpacked(name: &str) -> (Temp, PathBuf, PathBuf) {
    let t = Temp::new(name);
    build(&t.0);
    unpack(&t.0.join(format!("{STEM}.tar.gz")), &t.0);
    let (home, script) = (t.0.join("home"), t.0.join(STEM).join("install.sh"));
    fs::create_dir(&home).unwrap();
    (t, home, script)
}

fn refused(home: &Path, script: &Path, why: &str) {
    let before = files(home);
    let o = run(home, None, script, &[]);
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert_eq!(o.status.code(), Some(1), "{err}");
    assert!(err.contains(why), "{err}");
    assert!(files(home) == before);
}

/// Desktop, type and registration entries of the user stay, also behind a link.
#[test]
fn entries_of_the_user_are_not_replaced() {
    let (_t, home, script) = unpacked("entries");
    let share = home.join(".local/share");
    for entry in [
        "applications/io.metrologymaven.report.desktop",
        "mime/packages/io.metrologymaven.report.xml",
        "metrologymaven/apps.d/report.toml",
    ] {
        let path = share.join(entry);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "mine").unwrap();
        refused(&home, &script, "was not made by this installer");
        fs::rename(&path, home.join("mine.txt")).unwrap();
        std::os::unix::fs::symlink(home.join("mine.txt"), &path).unwrap();
        refused(&home, &script, "was not made by this installer");
        fs::remove_file(&path).unwrap();
    }
    ok(&run(&home, None, &script, &[]));
}

/// A folder of the program that the user replaced by a link: nothing behind the link is touched.
#[test]
fn a_linked_folder_is_not_followed() {
    let (_t, home, script) = unpacked("linked");
    ok(&run(&home, None, &script, &[]));
    let app = home.join(".local/share/fiducial/app");
    let docs = home.join("mydocs");
    fs::rename(app.join("report/docs"), &docs).unwrap();
    std::os::unix::fs::symlink(&docs, app.join("report/docs")).unwrap();
    let mine = files(&docs);
    assert!(!mine.is_empty());
    refused(&home, &script, "was replaced by something else");
    ok(&run(&home, None, &app.join("receipts/report/uninstall.sh"), &[]));
    assert!(files(&docs) == mine);
    assert!(!home.join(".local/bin/report").is_symlink());
}

/// A step that fails or a kill at any step leaves the installed version, or nothing where there was
/// none, and the next run works.
#[test]
fn an_upgrade_that_stops_halfway_is_undone() {
    let (t, home, script) = unpacked("halfway");
    let tools = t.0.join("tools");
    fs::create_dir(&tools).unwrap();
    // The n-th `mv` fails (`fail`), or the installer is killed before or after it.
    let mv = "#!/bin/sh\nc=$(cat \"$T/count\"); c=$((c + 1)); echo $c >\"$T/count\"\n\
              [ $c -eq \"$N\" ] || exec /usr/bin/mv \"$@\"\ncase $MODE in\nfail) exit 1 ;;\n\
              before) kill -9 $PPID ;;\nafter) /usr/bin/mv \"$@\"; kill -9 $PPID ;;\nesac\n";
    fs::write(tools.join("mv"), mv).unwrap();
    let status = Command::new("chmod").arg("+x").arg(tools.join("mv")).status().unwrap();
    assert!(status.success());
    let stop = |mode: &str, n: usize| {
        fs::write(tools.join("count"), "0").unwrap();
        let mut c = Command::new(&script);
        c.env_clear().env("HOME", &home).env("PATH", format!("{}:/usr/bin:/bin", tools.display()));
        c.env("T", &tools).env("N", n.to_string()).env("MODE", mode);
        c.output().unwrap().status.success()
    };
    let share = home.join(".local/share");
    for installed in [false, true] {
        if installed {
            ok(&run(&home, None, &script, &[]));
            fs::write(share.join("fiducial/app/report/bin/mine.txt"), "mine").unwrap();
        }
        let before = files(&home);
        for mode in ["fail", "before", "after"] {
            let mut n = 1;
            while !stop(mode, n) {
                if mode == "fail" {
                    assert!(files(&home) == before, "{installed} {mode} {n}");
                }
                // The next run undoes what is left before it looks at anything. Here it then stops,
                // since its archive is incomplete.
                let (list, away) = (script.with_file_name("FILES"), t.0.join("FILES"));
                fs::rename(&list, &away).unwrap();
                assert_eq!(run(&home, None, &script, &[]).status.code(), Some(1));
                fs::rename(&away, &list).unwrap();
                assert!(files(&home) == before, "{installed} {mode} {n}");
                n += 1;
            }
            // Six paths, each put in place, and moved away first when there is an installed version.
            assert_eq!(n, if installed { 13 } else { 7 }, "{mode}");
            if !installed {
                ok(&run(&home, None, &share.join("fiducial/app/receipts/report/uninstall.sh"), &[]));
                assert!(files(&home) == before);
            }
        }
    }
}

/// A trailing slash in `XDG_DATA_HOME`: the user's empty data folder stays.
#[test]
fn a_trailing_slash_changes_nothing() {
    let (_t, home, script) = unpacked("slash");
    let data = home.join("own/data");
    fs::create_dir_all(&data).unwrap();
    let xdg = PathBuf::from(format!("{}//", data.display()));
    ok(&run(&home, Some(&xdg), &script, &[]));
    ok(&run(&home, Some(&xdg), &data.join("fiducial/app/receipts/report/uninstall.sh"), &[]));
    assert!(data.is_dir() && files(&data).is_empty());
}

/// AC-5: no network tool in any script a package carries (`shellcheck` runs in CI).
#[test]
fn scripts_use_no_network_tool() {
    for name in ["install.sh", "uninstall.sh"] {
        let text = fs::read_to_string(repo().join("packaging/linux").join(name)).unwrap();
        assert!(text.starts_with("#!/bin/sh\n"));
        for word in text.split(|c: char| !c.is_ascii_alphanumeric()) {
            assert!(!["curl", "wget", "nc", "ncat", "ssh", "ftp", "python", "bash"].contains(&word), "{name}: {word}");
        }
    }
}

/// REQ-005: what `fid-verify` installs is the program, licences and documentation; REQ-004: no
/// maintainer script. Read back with the system's `tar` and `ar`-free parsing of the `.deb`.
#[test]
fn the_verifier_package_holds_only_the_verifier() {
    let t = Temp::new("verify");
    build(&t.0);
    let stem = "metrologymaven-fid-verify-1.4.0-beta.1-ubuntu-x86_64";
    unpack(&t.0.join(format!("{stem}.tar.gz")), &t.0);
    for f in files(&t.0.join(stem).join("payload")).keys() {
        assert!(f == "bin/fid-verify" || f.starts_with("licences/") || f.starts_with("docs/"), "{f}");
    }
    let deb = fs::read(t.0.join(format!("{stem}.deb"))).unwrap();
    let (mut at, mut names) = (8, Vec::new());
    while at < deb.len() {
        let field = |r: std::ops::Range<usize>| String::from_utf8(deb[at + r.start..at + r.end].to_vec()).unwrap();
        let (name, size) = (field(0..16).trim().to_string(), field(48..58).trim().parse::<usize>().unwrap());
        fs::write(t.0.join(&name), &deb[at + 60..at + 60 + size]).unwrap();
        names.push(name);
        at += 60 + size + size % 2;
    }
    assert_eq!(names, ["debian-binary", "control.tar.gz", "data.tar.gz"]);
    let (control, data) = (t.0.join("c"), t.0.join("d"));
    fs::create_dir(&control).unwrap();
    fs::create_dir(&data).unwrap();
    unpack(&t.0.join("control.tar.gz"), &control);
    unpack(&t.0.join("data.tar.gz"), &data);
    assert_eq!(files(&control).into_keys().collect::<Vec<_>>(), ["control"]);
    for f in files(&data).keys() {
        let ok = ["opt/metrologymaven/fid-verify/licences/", "opt/metrologymaven/fid-verify/docs/", "usr/share/doc/"];
        let program = ["opt/metrologymaven/fid-verify/bin/fid-verify", "usr/bin/fid-verify"];
        assert!(program.contains(&f.as_str()) || ok.iter().any(|p| f.starts_with(p)), "{f}");
    }
}

/// A package whose program is missing or built for another architecture fails with a record; the
/// others are built. A bad plan is exit 2.
#[test]
fn failures_are_recorded_per_package() {
    let t = Temp::new("fail");
    let bin = t.0.join("bin");
    fs::create_dir(&bin).unwrap();
    fs::copy(fixture("bin/report"), bin.join("report")).unwrap();
    let mut elf = b"\x7fELF".to_vec();
    elf.resize(64, 0);
    elf[18] = 183;
    fs::write(bin.join("fid"), elf).unwrap();
    let out = t.0.join("out");
    let o = build_with(&out, &fixture("plan.json"), &bin, &[]);
    assert_eq!(o.status.code(), Some(1));
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(err.contains("built for aarch64") && err.contains("fid-verify"), "{err}");
    let results = files(&out.join("results"));
    let failed = results.iter().filter(|(_, v)| String::from_utf8_lossy(v).contains("\"failed\"")).count();
    assert_eq!((results.len(), failed), (3, 2));
    assert!(out.join(format!("{STEM}.rpm")).exists());

    fs::write(t.0.join("bad.json"), "{}").unwrap();
    assert_eq!(build_with(&out, &t.0.join("bad.json"), &bin, &[]).status.code(), Some(2));
    assert_eq!(build_with(&out, &fixture("plan.json"), &bin, &["--arch", "aarch64"]).status.code(), Some(2));
}
