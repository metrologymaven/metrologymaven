//! The `fid` program as a user runs it: a process for each step, on a computer of its own. The
//! approved folders are a machine setting that no variable or flag can move, so the program runs in
//! a mount namespace in which `/etc` is a temporary folder (see `first_project.rs`).
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::common::temp_dir;
use fid_canon::CValue;
use fid_surface::Envelope;
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// Has the folders `work` (approved for export, as `root:work/`) and `in` (for import, `root:src/`).
pub struct Computer {
    pub base: PathBuf,
    unshare: &'static [&'static str],
}

fn namespace() -> &'static [&'static str] {
    let options: [&[&str]; 2] = [&["-m"], &["-r", "-m"]];
    let works = |o: &&&[&str]| {
        let mount = ["sh", "-c", "mount --bind /tmp /mnt"];
        let ran = Command::new("unshare").args(**o).args(mount).stderr(Stdio::null()).status();
        ran.is_ok_and(|s| s.success())
    };
    options.iter().find(works).copied().expect("this test needs a mount namespace (`unshare -rm`)")
}

impl Computer {
    pub fn new(name: &str) -> Computer {
        let base = temp_dir(name);
        for folder in ["etc/fiducial", "home", "work", "in"] {
            std::fs::create_dir_all(base.join(folder)).unwrap();
        }
        let root = |id: &str, kind: &str, folder: &str| {
            format!(r#"{{"id":"{id}","kind":"{kind}","path":"{}"}}"#, base.join(folder).display())
        };
        let roots = [root("work", "export", "work"), root("src", "import", "in")].join(",");
        let text = format!(r#"{{"format":"fid-settings/1","values":{{"bus.fs_roots":[{roots}]}}}}"#);
        std::fs::write(base.join("etc/fiducial/settings.json"), text).unwrap();
        Computer { base, unshare: namespace() }
    }

    /// One `fid` process on the project `root:work/p`: its exit code and its answer.
    pub fn try_fid(&self, args: &[&str]) -> (i32, Envelope) {
        self.run(args, Stdio::null())
    }

    fn run(&self, args: &[&str], input: Stdio) -> (i32, Envelope) {
        let out = Command::new("unshare")
            .args(self.unshare)
            .args(["sh", "-c", r#"mount --bind "$0" /etc && exec "$@""#])
            .arg(self.base.join("etc"))
            .arg(env!("CARGO_BIN_EXE_fid"))
            .args(args)
            .arg("--json")
            .env_remove("XDG_CONFIG_HOME")
            .env("HOME", self.base.join("home"))
            .env("FID_PROJECT", "root:work/p")
            .stdin(input)
            .output()
            .unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        let envelope = Envelope::decode(text.trim_end().as_bytes())
            .unwrap_or_else(|e| panic!("{args:?}: {e:?}\n{text}\n{}", String::from_utf8_lossy(&out.stderr)));
        (out.status.code().unwrap(), envelope)
    }

    /// The result of a step that must succeed.
    pub fn fid(&self, args: &[&str]) -> CValue {
        let (code, envelope) = self.try_fid(args);
        assert_eq!(code, 0, "{args:?}: {envelope:?}");
        envelope.result.unwrap_or(CValue::Null)
    }

    /// Imports a table that nobody described: the first step shows how it is read, the second one stores it by
    /// that reading.
    pub fn store(&self, args: &[&str]) -> CValue {
        let seen = self.fid(args);
        let step = |v: CValue, key: &str| if let CValue::Obj(mut o) = v { o.remove(key) } else { None };
        let reading = ["metadata", "reading", "text"].into_iter().try_fold(seen.clone(), step);
        let Some(CValue::Str(reading)) = reading else { panic!("{args:?} shows no reading: {seen:?}") };
        self.fid(&[args, &["--reading", &reading]].concat())
    }

    /// The program at a terminal, where a person types `keys` once the question stands there: its exit code and
    /// what the terminal shows.
    pub fn at_a_terminal(&self, line: &str, keys: &str) -> (i32, String) {
        self.typing(line, "", keys)
    }

    /// The same with keys that are typed before the program asks.
    pub fn typing(&self, line: &str, before: &str, keys: &str) -> (i32, String) {
        let fid = env!("CARGO_BIN_EXE_fid");
        let mut child = Command::new("unshare")
            .args(self.unshare)
            .args(["sh", "-c", r#"mount --bind "$0" /etc && exec "$@""#])
            .arg(self.base.join("etc"))
            .args(["script", "-qec", &format!("{fid} {line}"), "/dev/null"])
            .env_remove("XDG_CONFIG_HOME")
            .env("HOME", self.base.join("home"))
            .env("FID_PROJECT", "root:work/p")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let (mut typed, mut shown) = (child.stdin.take().unwrap(), child.stdout.take().unwrap());
        std::io::Write::write_all(&mut typed, before.as_bytes()).unwrap();
        let (mut screen, mut typed) = (Vec::new(), Some(typed));
        let mut some = [0; 4096];
        loop {
            let n = std::io::Read::read(&mut shown, &mut some).unwrap();
            if n == 0 {
                break;
            }
            screen.extend_from_slice(&some[..n]);
            if String::from_utf8_lossy(&screen).contains("[y/N] ") {
                if let Some(mut typed) = typed.take() {
                    std::io::Write::write_all(&mut typed, keys.as_bytes()).unwrap();
                }
            }
        }
        let code = child.wait().unwrap().code().unwrap();
        (code, String::from_utf8_lossy(&screen).into_owned())
    }

    /// The result of a step that takes its parameters as JSON.
    pub fn fid_with(&self, args: &[&str], params: &str) -> CValue {
        let (code, envelope) = self.try_fid_with(args, params);
        assert_eq!(code, 0, "{args:?}: {envelope:?}");
        envelope.result.unwrap_or(CValue::Null)
    }

    /// The same, for a step that may be refused.
    pub fn try_fid_with(&self, args: &[&str], params: &str) -> (i32, Envelope) {
        let file = self.base.join("params.json");
        std::fs::write(&file, params).unwrap();
        let input = std::fs::File::open(file).unwrap();
        self.run(&[args, &["--params", "-"]].concat(), input.into())
    }

    /// The project `root:work/p`.
    pub fn create_project(&self) {
        let (code, made) = self.try_fid(&["project", "create-project", "--target", "root:work/p", "--label", "P"]);
        assert_eq!(code, 0, "{made:?}");
    }

    pub fn write(&self, name: &str, text: &str) {
        std::fs::write(self.base.join("in").join(name), text).unwrap();
    }
}

impl Drop for Computer {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}
