//! ECO.REL.PKG.LINUX: `install.sh` and `uninstall.sh` when something goes wrong: killed at any step, run
//! twice at once, or in the way of files of the user. What they do on a good day is in
//! `rel_pkg_linux.rs`.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const STEM: &str = "metrologymaven-report-1.4.0-beta.1-ubuntu-x86_64";

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

/// The unpacked archive of the stub app, with only two files in its payload so that a test can stop at
/// every step.
fn archive() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("fid-install-script-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let fixtures = repo().join("fixtures/rel");
        let mut c = Command::new(env!("CARGO_BIN_EXE_fid-xtask"));
        c.args(["rel", "pkg-linux", "--package", "report", "--plan"]).arg(fixtures.join("pkglinux/plan.json"));
        c.arg("--bin").arg(fixtures.join("pkglinux/bin")).arg("--out").arg(&dir).arg("--workspace").arg(repo());
        c.arg("--registration").arg(fixtures.join("pkglinux/registration.toml"));
        c.arg("--metadata").arg(fixtures.join("notices/metadata.json"));
        let o = c.output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let tar = Command::new("tar").arg("-xzf").arg(dir.join(format!("{STEM}.tar.gz"))).arg("-C").arg(&dir).status();
        assert!(tar.unwrap().success());
        let root = dir.join(STEM);
        fs::write(root.join("FILES"), "bin/report\ndocs/VERIFY.md\n").unwrap();
        for path in files(&root.join("payload")).into_keys() {
            if !["bin/report", "docs/VERIFY.md"].contains(&path.as_str()) {
                fs::remove_file(root.join("payload").join(path)).unwrap();
            }
        }
        root
    })
}

/// A copy of the archive and an empty home.
struct Case {
    dir: PathBuf,
    home: PathBuf,
    script: PathBuf,
}

impl Case {
    fn new(name: &str) -> Case {
        let dir = std::env::temp_dir().join(format!("fid-install-case-{name}-{}", std::process::id()));
        writable(&dir);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("home")).unwrap();
        let copy = Command::new("cp").arg("-R").arg(archive()).arg(dir.join("archive")).status().unwrap();
        assert!(copy.success());
        Case { home: dir.join("home"), script: dir.join("archive/install.sh"), dir }
    }

    fn command(&self, script: &Path) -> Command {
        let mut c = Command::new(script);
        c.env_clear().env("HOME", &self.home).env("PATH", "/usr/bin:/bin:/usr/sbin").stdin(Stdio::null());
        c
    }

    fn install(&self) -> Output {
        self.command(&self.script).output().unwrap()
    }

    fn uninstall(&self) -> Output {
        self.command(&self.app().join("receipts/report/uninstall.sh")).output().unwrap()
    }

    fn app(&self) -> PathBuf {
        self.home.join(".local/share/fiducial/app")
    }

    fn link(&self) -> PathBuf {
        self.home.join(".local/bin/report")
    }

    /// Runs the installer with a `tool` that stops it at its `n`-th call. False when there were fewer.
    fn stop(&self, script: &Path, mode: &str, n: usize) -> (bool, Output) {
        let tools = self.dir.join("tools");
        if !tools.exists() {
            fs::create_dir(&tools).unwrap();
            for tool in ["mv", "cp", "rm", "mkdir", "ln"] {
                let text = format!(
                    "#!/bin/sh\n{{ read -r c <\"$T/count\"; }} 2>/dev/null; c=$((c + 1)); echo $c >\"$T/count\"\n\
                     [ $c -eq \"$N\" ] || exec /usr/bin/{tool} \"$@\"\n: >\"$T/hit\"\ncase $MODE in\nfail) exit 1 ;;\n\
                     before) kill -9 $PPID ;;\nafter) /usr/bin/{tool} \"$@\"; kill -9 $PPID ;;\nesac\n"
                );
                fs::write(tools.join(tool), text).unwrap();
                fs::set_permissions(tools.join(tool), fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        fs::write(tools.join("count"), "0\n").unwrap();
        let _ = fs::remove_file(tools.join("hit"));
        let mut c = self.command(script);
        c.env("PATH", format!("{}:/usr/bin:/bin:/usr/sbin", tools.display()));
        c.env("T", &tools).env("N", n.to_string()).env("MODE", mode);
        let o = c.output().unwrap();
        (tools.join("hit").exists(), o)
    }
}

impl Drop for Case {
    fn drop(&mut self) {
        writable(&self.dir);
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn writable(dir: &Path) {
    if dir.is_dir() {
        let _ = Command::new("chmod").args(["-R", "u+rwX"]).arg(dir).status();
    }
}

fn ok(o: &Output) {
    assert!(o.status.success(), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
}

/// Files with their text, links with their target. Folders do not count.
fn files(dir: &Path) -> BTreeMap<String, String> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, String>) {
        for e in fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            let rel = p.strip_prefix(root).unwrap().to_string_lossy().into_owned();
            if p.is_symlink() {
                out.insert(rel, format!("-> {}", fs::read_link(&p).unwrap().display()));
            } else if p.is_dir() {
                walk(root, &p, out);
            } else {
                out.insert(rel, String::from_utf8_lossy(&fs::read(&p).unwrap()).into_owned());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

fn put(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// Two upgrades, or an upgrade and a removal, at the same time.
#[test]
fn two_at_once_take_turns() {
    let t = Case::new("twice");
    for round in 0..15 {
        ok(&t.install());
        let mine = t.app().join("report/bin/mine.txt");
        put(&mine, "mine");
        let installed = files(&t.home);
        let mut both = [t.command(&t.script), t.command(&t.script)]
            .map(|mut c| c.stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
        assert!(both.iter_mut().all(|c| c.wait().unwrap().success()), "{round}");
        assert_eq!(files(&t.home), installed, "{round}");

        let remove = t.app().join("receipts/report/uninstall.sh");
        let mut both = [t.command(&t.script), t.command(&remove)]
            .map(|mut c| c.stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
        both.iter_mut().for_each(|c| assert!(c.wait().unwrap().code().is_some()));
        let left = files(&t.home);
        assert_eq!(fs::read_to_string(&mine).unwrap(), "mine");
        if left.len() != 1 {
            assert_eq!(left, installed, "{round}");
            ok(&t.uninstall());
        }
        fs::remove_file(&mine).unwrap();
        let _ = fs::remove_dir_all(t.home.join(".local"));
    }
}

/// A step that fails, or a kill before or after any step: the next run first undoes what is left, so
/// the installed version is back, or nothing where there was none. Only an install that was complete
/// stays. Files of the user stay throughout.
#[test]
fn an_install_that_stops_at_any_step_is_undone() {
    std::thread::scope(|s| {
        for installed in [false, true] {
            for mode in ["fail", "before", "after"] {
                s.spawn(move || stop_everywhere(installed, mode));
            }
        }
    });
}

fn stop_everywhere(installed: bool, mode: &str) {
    let t = Case::new(&format!("stop-{installed}-{mode}"));
    // Another version: one file less, one more, one changed.
    let old = t.dir.join("old");
    assert!(Command::new("cp").arg("-R").arg(t.dir.join("archive")).arg(&old).status().unwrap().success());
    fs::write(old.join("FILES"), "bin/report\ndocs/old/old.txt\n").unwrap();
    put(&old.join("payload/docs/old/old.txt"), "old");
    fs::write(old.join("payload/bin/report"), "#!/bin/sh\necho old\n").unwrap();
    let reset = || {
        if installed {
            ok(&t.command(&old.join("install.sh")).output().unwrap());
        } else if t.link().is_symlink() {
            ok(&t.uninstall());
        }
        files(&t.home)
    };
    if installed {
        reset();
        put(&t.app().join("report/docs/mine.txt"), "mine");
        put(&t.app().join("report/own/mine.txt"), "mine too");
    }
    ok(&t.install());
    let after = files(&t.home);
    let before = reset();
    assert_ne!(before, after);
    let list = t.dir.join("archive/FILES");
    let mut n = 1;
    let mut undone = 0;
    loop {
        let (hit, o) = t.stop(&t.script, mode, n);
        let at = format!("installed {installed}, {mode}, step {n}");
        if !hit {
            ok(&o);
            break;
        }
        if mode == "fail" {
            let mut now = files(&t.home);
            if o.status.success() {
                // Only the cleaning up may have failed; the next run does it.
                now.retain(|path, _| !path.starts_with(".local/share/fiducial/app/.new-report/"));
            }
            assert_eq!(now, if o.status.success() { after.clone() } else { before.clone() }, "{at}");
        }
        // The next run undoes what is left before it finds that its archive is incomplete.
        fs::rename(&list, t.dir.join("FILES")).unwrap();
        assert_eq!(t.install().status.code(), Some(1));
        fs::rename(t.dir.join("FILES"), &list).unwrap();
        let mut now = files(&t.home);
        now.remove(".local/share/fiducial/app/.lock-report");
        let mut complete = after.clone();
        complete.remove(".local/share/fiducial/app/.lock-report");
        if now == complete {
            assert_eq!(reset(), before, "{at}");
        } else {
            let mut before = before.clone();
            before.remove(".local/share/fiducial/app/.lock-report");
            assert_eq!(now, before, "{at}");
            undone += 1;
        }
        n += 1;
        assert!(n < 400);
    }
    assert!(undone > 20, "{undone} of {n} steps");
}

/// The new version of a file may differ in its rights alone; undoing brings the old ones back.
#[test]
fn undoing_brings_the_old_rights_back() {
    let t = Case::new("rights");
    let shipped = t.dir.join("archive/payload/docs/VERIFY.md");
    let placed = t.app().join("report/docs/VERIFY.md");
    let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
    fs::set_permissions(&shipped, fs::Permissions::from_mode(0o600)).unwrap();
    ok(&t.install());
    assert_eq!(mode(&placed), 0o600);
    let (list, away) = (t.dir.join("archive/FILES"), t.dir.join("FILES"));
    let mut changed = 0;
    for n in 1.. {
        fs::set_permissions(&shipped, fs::Permissions::from_mode(0o644)).unwrap();
        let (hit, _) = t.stop(&t.script, "after", n);
        if !hit {
            break;
        }
        changed += usize::from(mode(&placed) == 0o644);
        let complete = t.app().join(".new-report/done").exists() || !t.app().join(".new-report/items").exists();
        fs::rename(&list, &away).unwrap();
        assert_eq!(t.install().status.code(), Some(1));
        fs::rename(&away, &list).unwrap();
        if !complete {
            assert_eq!(mode(&placed), 0o600, "{n}");
        }
        fs::set_permissions(&shipped, fs::Permissions::from_mode(0o600)).unwrap();
        ok(&t.install());
    }
    assert_eq!(mode(&placed), 0o644);
    assert!(changed > 5, "{changed}");
}

/// An upgrade that was killed at any step, and then a removal: the files of the user stay.
#[test]
fn a_removal_after_a_killed_upgrade_keeps_the_files_of_the_user() {
    let t = Case::new("killed-removal");
    let mut n = 1;
    loop {
        ok(&t.install());
        let mine = [t.app().join("report/docs/mine.txt"), t.app().join("report/own/mine.txt")];
        mine.iter().for_each(|m| put(m, "mine"));
        let (hit, _) = t.stop(&t.script, "after", n);
        // The copy in the archive does it as well as the one kept with the receipt.
        let kept = t.app().join("receipts/report/uninstall.sh");
        let script = if n % 2 == 0 && kept.exists() { kept } else { t.dir.join("archive/uninstall.sh") };
        ok(&t.command(&script).output().unwrap());
        let left = files(&t.home);
        assert_eq!(left.values().collect::<Vec<_>>(), ["mine", "mine"], "{n}: {left:?}");
        let _ = fs::remove_dir_all(t.home.join(".local"));
        if !hit {
            break;
        }
        n += 1;
    }
    assert!(n > 10, "{n} steps");
}

/// A first install was killed, and then the user puts something in one of its places.
#[test]
fn what_the_user_put_there_after_a_kill_stays() {
    let t = Case::new("after-kill");
    let (mut n, mut undone) = (1, 0);
    loop {
        let (hit, _) = t.stop(&t.script, "after", n);
        if !hit {
            break;
        }
        let entry = t.home.join(".local/share/applications/io.metrologymaven.report.desktop");
        for own in [t.link(), entry, t.app().join("report/notes.txt")] {
            if own.is_symlink() || own.exists() {
                fs::remove_file(&own).unwrap();
            }
            put(&own, "mine");
        }
        t.install();
        let left = files(&t.home);
        assert_eq!(left.values().filter(|v| *v == "mine").count(), 3, "{n}: {:?}", left.keys());
        // Nothing else, unless the install was complete.
        if !t.app().join("receipts/report/files").exists() {
            assert_eq!(left.len(), 3, "{n}: {:?}", left.keys());
            undone += 1;
        }
        let _ = fs::remove_dir_all(t.home.join(".local"));
        n += 1;
    }
    assert!(undone > 20, "{undone} of {n} steps");
}

/// What a killed installer left is found whoever has its process number now.
#[test]
fn a_process_number_that_is_used_again_changes_nothing() {
    let t = Case::new("number");
    ok(&t.install());
    // Kill it as late as it leaves something behind.
    let mut n = 1;
    let left = |t: &Case| -> Vec<PathBuf> {
        let all = fs::read_dir(t.app()).unwrap().map(|e| e.unwrap().path());
        all.filter(|p| p.is_dir() && p.file_name().unwrap().to_string_lossy().starts_with(".new-")).collect()
    };
    while t.stop(&t.script, "after", n).0 && left(&t).is_empty() {
        n += 1;
    }
    (0..4).for_each(|i| drop(t.stop(&t.script, "after", n + 8 + i)));
    let mut alive = Command::new("sleep").arg("60").spawn().unwrap();
    for dir in left(&t) {
        if dir.to_string_lossy().ends_with(|c: char| c.is_ascii_digit()) {
            let _ = fs::rename(&dir, t.app().join(format!(".new-report-{}", alive.id())));
        }
    }
    ok(&t.install());
    put(&t.app().join("report/docs/mine.txt"), "mine");
    alive.kill().unwrap();
    alive.wait().unwrap();
    let before = files(&t.home);
    ok(&t.install());
    assert_eq!(files(&t.home), before);
}

/// From some step on nothing can be moved any more, so the undoing fails as well. Then it says so and
/// keeps the replaced files, and the next run brings them back.
#[test]
fn a_failed_undo_keeps_the_replaced_files() {
    let t = Case::new("no-undo");
    ok(&t.install());
    put(&t.app().join("report/docs/mine.txt"), "mine");
    let before = files(&t.home);
    fs::write(t.dir.join("archive/payload/bin/report"), "#!/bin/sh\necho new\n").unwrap();
    let tools = t.dir.join("no-mv");
    let mv = "#!/bin/sh\nc=$(($(cat \"$T/count\") + 1)); echo $c >\"$T/count\"\n[ $c -lt \"$N\" ] || exit 1\n\
              exec /usr/bin/mv \"$@\"\n";
    put(&tools.join("mv"), mv);
    fs::set_permissions(tools.join("mv"), fs::Permissions::from_mode(0o755)).unwrap();
    let (list, away) = (t.dir.join("archive/FILES"), t.dir.join("FILES"));
    let mut kept = 0;
    for n in 1.. {
        fs::write(tools.join("count"), "0\n").unwrap();
        let mut c = t.command(&t.script);
        c.env("PATH", format!("{}:/usr/bin:/bin:/usr/sbin", tools.display())).env("T", &tools).env("N", n.to_string());
        let o = c.output().unwrap();
        if o.status.success() {
            break;
        }
        let err = String::from_utf8_lossy(&o.stderr).into_owned();
        if err.contains("could not be undone") {
            assert!(!err.contains("is undone") && t.app().join(".new-report/old").is_dir(), "{n}: {err}");
            kept += 1;
        } else {
            assert_eq!(files(&t.home), before, "{n}: {err}");
        }
        fs::rename(&list, &away).unwrap();
        assert_eq!(t.install().status.code(), Some(1));
        fs::rename(&away, &list).unwrap();
        assert_eq!(files(&t.home), before, "{n}");
    }
    assert!(kept > 5, "{kept}");
}

/// Links where the installer keeps its own files lead into files of somebody else.
#[test]
fn a_link_in_place_of_the_lock_or_the_work_folder_is_refused() {
    let t = Case::new("own-links");
    put(&t.home.join("precious/items"), "mine");
    for name in [".lock-report", ".new-report"] {
        for target in ["precious/items", "precious", "missing"] {
            fs::create_dir_all(t.app()).unwrap();
            symlink(t.home.join(target), t.app().join(name)).unwrap();
            for script in [t.script.clone(), t.dir.join("archive/uninstall.sh")] {
                let mut c = Command::new("timeout");
                c.arg("10").arg(script).env_clear().env("HOME", &t.home).env("PATH", "/usr/bin:/bin:/usr/sbin");
                let o = c.output().unwrap();
                assert_eq!(o.status.code(), Some(1), "{name} {target}");
                assert!(String::from_utf8_lossy(&o.stderr).contains("is a link"), "{name} {target}");
                assert_eq!(fs::read_to_string(t.home.join("precious/items")).unwrap(), "mine");
                assert!(!t.home.join("missing").exists());
            }
            fs::remove_file(t.app().join(name)).unwrap();
        }
    }
    ok(&t.install());
}

/// The cleaning up after a complete upgrade is killed when it has deleted only the mark that says so.
#[test]
fn a_kill_while_cleaning_up_does_not_undo_the_upgrade() {
    let t = Case::new("cleaning");
    ok(&t.install());
    fs::write(t.dir.join("archive/payload/bin/report"), "#!/bin/sh\necho new\n").unwrap();
    let tools = t.dir.join("rm-only");
    put(
        &tools.join("rm"),
        "#!/bin/sh\ncase \"$*\" in\n\"-rf -- \"*/.new-report) /usr/bin/rm -f \"$3/done\"; kill -9 $PPID ;;\n\
         *) exec /usr/bin/rm \"$@\" ;;\nesac\n",
    );
    fs::set_permissions(tools.join("rm"), fs::Permissions::from_mode(0o755)).unwrap();
    let mut c = t.command(&t.script);
    c.env("PATH", format!("{}:/usr/bin:/bin:/usr/sbin", tools.display()));
    assert!(!c.output().unwrap().status.success());
    // The next run only cleans up: its archive is incomplete.
    fs::remove_file(t.dir.join("archive/FILES")).unwrap();
    assert_eq!(t.install().status.code(), Some(1));
    assert!(fs::read_to_string(t.app().join("report/bin/report")).unwrap().contains("echo new"));
    assert!(!t.app().join(".new-report").exists());
}

/// A folder of the user in the program folder that cannot be written is none of the installer's business.
#[test]
fn a_read_only_folder_of_the_user_is_left_alone() {
    let t = Case::new("read-only");
    ok(&t.install());
    let own = t.app().join("report/own");
    put(&own.join("mine.txt"), "mine");
    fs::set_permissions(&own, fs::Permissions::from_mode(0o555)).unwrap();
    let before = files(&t.home);
    for round in 0..3 {
        ok(&t.install());
        assert_eq!(files(&t.home), before, "{round}");
    }
    ok(&t.uninstall());
    assert_eq!(files(&t.home).into_values().collect::<Vec<_>>(), ["mine"]);
    // And installing again does not mind it.
    ok(&t.install());
    assert_eq!(files(&t.home), before);
}

/// The payload may hold a file the list does not name; it is not installed, least of all through a link.
#[test]
fn only_listed_files_are_installed() {
    let t = Case::new("unlisted");
    ok(&t.install());
    put(&t.home.join("elsewhere.txt"), "mine");
    symlink(t.home.join("elsewhere.txt"), t.app().join("report/docs/extra.txt")).unwrap();
    put(&t.dir.join("archive/payload/docs/extra.txt"), "not listed");
    ok(&t.install());
    assert_eq!(fs::read_to_string(t.home.join("elsewhere.txt")).unwrap(), "mine");
    assert!(t.app().join("report/docs/extra.txt").is_symlink());
}

/// Lines that name no file below the program folder.
#[test]
fn a_bad_list_is_refused_at_once() {
    let t = Case::new("list");
    for line in ["", "/etc/passwd", "../x", "docs/../../x", "docs/..", "docs/", "docs//x", ".", "./docs/VERIFY.md"] {
        fs::write(t.dir.join("archive/FILES"), format!("bin/report\n{line}\ndocs/VERIFY.md\n")).unwrap();
        let mut child = t.command(&t.script).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        let start = Instant::now();
        let status = loop {
            if let Some(s) = child.try_wait().unwrap() {
                break s.code();
            }
            if start.elapsed() > Duration::from_secs(10) {
                child.kill().unwrap();
                child.wait().unwrap();
                break None;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(status, Some(1), "{line:?}");
        assert!(files(&t.home).is_empty(), "{line:?}: {:?}", files(&t.home));
    }
}

/// Nobody can read the last lines, but the program is installed, and that is what counts.
#[test]
fn a_full_output_is_no_failed_install() {
    let t = Case::new("full");
    for _ in 0..2 {
        let full = fs::OpenOptions::new().write(true).open("/dev/full").unwrap();
        let o = t.command(&t.script).stdout(full).output().unwrap();
        let err = String::from_utf8_lossy(&o.stderr).into_owned();
        assert!(o.status.success() && !err.contains("undone"), "{err}");
        assert!(t.link().exists());
    }
    ok(&t.uninstall());
    assert!(files(&t.home).is_empty());
}
