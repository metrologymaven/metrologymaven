//! The `fid` program as a user runs it, each command a process of its own, on a computer whose allowed
//! folders the test chooses.
//!
//! [`Computer::new`] has them in the settings of a user with a home of their own, which needs no right at
//! all. The settings of the administrator are no matter of a variable or a flag, so a test about them takes
//! [`Computer::administered`]: there the program runs in a mount namespace of its own, in which `/etc` is a
//! temporary folder. Both leave `/etc` alone; the first one obeys it, if this computer has settings there.
#![allow(dead_code)]
use crate::common::{temp_dir, text_at};
use fid_canon::CValue;
use fid_surface::{Envelope, ErrorCode};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The settings of the user, below the home.
pub const USER_SETTINGS: &str =
    if cfg!(target_os = "macos") { "Library/Application Support/fiducial" } else { ".config/fiducial" };

/// A computer of its own: a home, the folders `work` and `in`, and `etc` if there is an administrator.
pub struct Computer {
    pub base: PathBuf,
    /// How this user gets a mount namespace, if there is an administrator.
    pub unshare: Option<&'static [&'static str]>,
    /// What the shell starts the program with.
    pub start: &'static str,
}

/// The options with which this user gets a mount namespace.
fn namespace() -> &'static [&'static str] {
    let options: [&[&str]; 2] = [&["-m"], &["-r", "-m"]];
    let works = |o: &&&[&str]| {
        let mount = ["sh", "-c", "mount --bind /tmp /mnt"];
        let ran = Command::new("unshare").args(**o).args(mount).stderr(Stdio::null()).status();
        ran.is_ok_and(|s| s.success())
    };
    options.iter().find(works).copied().expect(
        "this test needs a mount namespace (`unshare -rm`) to show the program the settings of an \
         administrator without touching /etc; on a kernel that restricts them, allow unprivileged user namespaces",
    )
}

impl Computer {
    pub fn new(name: &str) -> Computer {
        let base = temp_dir(name);
        for folder in ["home", "work", "in"] {
            std::fs::create_dir_all(base.join(folder)).unwrap();
        }
        Computer { base, unshare: None, start: "exec" }
    }

    /// With settings of an administrator, which [`Self::approve`] writes. Only on Linux.
    pub fn administered(name: &str) -> Computer {
        let mut computer = Computer::new(name);
        std::fs::create_dir_all(computer.base.join("etc/fiducial")).unwrap();
        // As the system has them, whatever the umask of this user.
        for folder in ["etc", "etc/fiducial"] {
            mode(&computer.base.join(folder), 0o755);
        }
        computer.unshare = Some(namespace());
        computer
    }

    /// Allows these folders, each with its ID and kind, and no other.
    pub fn approve(&self, roots: &[(&str, &str, &Path)]) {
        let roots: Vec<String> = roots
            .iter()
            .map(|(id, kind, path)| format!(r#"{{"id":"{id}","kind":"{kind}","path":"{}"}}"#, path.display()))
            .collect();
        let key = if self.unshare.is_some() { "bus.fs_roots" } else { "bus.own_folders" };
        let text = format!(r#"{{"format":"fid-settings/1","values":{{"{key}":[{}]}}}}"#, roots.join(","));
        std::fs::create_dir_all(self.settings().parent().unwrap()).unwrap();
        std::fs::write(self.settings(), text).unwrap();
        mode(&self.settings(), 0o644);
    }

    /// The settings that name the folders: the administrator's, or the user's.
    pub fn settings(&self) -> PathBuf {
        let folder = match self.unshare {
            Some(_) => self.base.join("etc/fiducial"),
            None => self.base.join("home").join(USER_SETTINGS),
        };
        folder.join("settings.json")
    }

    /// `fid` on this computer.
    pub fn program(&self, args: &[&str]) -> Command {
        let mut command = match self.unshare {
            Some(options) => {
                let mut command = Command::new("unshare");
                let script = format!(r#"mount --bind "$0" /etc && {} "$@""#, self.start);
                command.args(options).args(["sh", "-c", &script]).arg(self.base.join("etc"));
                command
            }
            None => {
                let mut command = Command::new("sh");
                command.args(["-c", &format!(r#"{} "$@""#, self.start), "sh"]);
                command
            }
        };
        command.arg(env!("CARGO_BIN_EXE_fid")).args(args).env("HOME", self.base.join("home"));
        for name in ["FID_PROJECT", "XDG_CONFIG_HOME", "FID_CTRL_RUNTIME_DIR", "FID_CTRL_TOKEN_FILE"] {
            command.env_remove(name);
        }
        command
    }

    /// `fid mcp` with the lines that a client sends: how it ends, its answers and what it says to the person.
    pub fn mcp(&self, args: &[&str], lines: &[&str]) -> (i32, String, String) {
        let mut command = self.program(&[&["mcp"], args].concat());
        command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = command.spawn().unwrap();
        // A program that has refused to start reads nothing.
        let _ = child.stdin.take().unwrap().write_all((lines.join("\n") + "\n").as_bytes());
        let out = child.wait_with_output().unwrap();
        let utf8 = |b: Vec<u8>| String::from_utf8(b).unwrap();
        (out.status.code().unwrap(), utf8(out.stdout), utf8(out.stderr))
    }

    /// Writes a file of the administrator.
    pub fn administer(&self, name: &str, text: &str) {
        let path = self.base.join("etc/fiducial").join(name);
        std::fs::write(&path, text).unwrap();
        mode(&path, 0o644);
    }

    fn process(&self, project: Option<&str>, args: &[&str]) -> std::process::Output {
        self.command(project, args).output().unwrap()
    }

    fn command(&self, project: Option<&str>, args: &[&str]) -> Command {
        let mut command = self.program(args);
        command.envs(project.map(|p| ("FID_PROJECT", p))).stdin(Stdio::null());
        command
    }

    /// What the test `name` of this test program prints on that computer, where `variable` is set.
    pub fn beside(&self, name: &str, variable: &str) -> String {
        let out = Command::new("unshare")
            .args(self.unshare.unwrap())
            .args(["sh", "-c", r#"mount --bind "$0" /etc && exec "$@""#])
            .arg(self.base.join("etc"))
            .arg(std::env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture"])
            .env(variable, "1")
            .env_remove("XDG_CONFIG_HOME")
            .env("HOME", self.base.join("home"))
            .output()
            .unwrap();
        format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
    }

    /// The result of a command of a user without a home.
    pub fn homeless(&self, args: &[&str]) -> CValue {
        let out = self.command(None, &[args, &["--json"]].concat()).env_remove("HOME").output().unwrap();
        let envelope = Envelope::decode(String::from_utf8(out.stdout).unwrap().trim_end().as_bytes()).unwrap();
        assert!(envelope.error.is_none(), "{args:?}: {:?}", envelope.error);
        envelope.result.unwrap()
    }

    /// One `fid` process; `project` is what `FID_PROJECT` names.
    pub fn fid(&self, project: Option<&str>, args: &[&str]) -> (i32, Envelope) {
        let (code, envelope, _) = self.fid_with_messages(project, args);
        (code, envelope)
    }

    /// Also with what the process wrote to stderr.
    pub fn fid_with_messages(&self, project: Option<&str>, args: &[&str]) -> (i32, Envelope, String) {
        let out = self
            .program(args)
            .arg("--json")
            .envs(project.map(|p| ("FID_PROJECT", p)))
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let (text, messages) = (String::from_utf8(out.stdout).unwrap(), String::from_utf8(out.stderr).unwrap());
        let envelope = Envelope::decode(text.trim_end().as_bytes())
            .unwrap_or_else(|e| panic!("{args:?}: {e:?}\n{text}\n{messages}"));
        (out.status.code().unwrap(), envelope, messages)
    }

    pub fn done(&self, project: Option<&str>, args: &[&str]) -> (Envelope, CValue) {
        let (code, envelope) = self.fid(project, args);
        assert_eq!(code, 0, "{args:?}: {:?}", envelope.error);
        let result = envelope.result.clone().unwrap_or(CValue::Null);
        (envelope, result)
    }

    pub fn refused(&self, project: Option<&str>, args: &[&str]) -> (ErrorCode, String) {
        let (code, envelope) = self.fid(project, args);
        assert_ne!(code, 0, "{args:?}");
        let e = envelope.error.unwrap();
        (e.code, e.message)
    }
}

impl Drop for Computer {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

pub fn mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

pub fn items<'a>(v: &'a CValue, key: &str) -> &'a [CValue] {
    let CValue::Obj(o) = v else { panic!("{v:?}") };
    let Some(CValue::Arr(items)) = o.get(key) else { panic!("{key}: {v:?}") };
    items
}

pub fn text(v: &CValue, key: &str) -> String {
    text_at(v, &[key]).unwrap_or_else(|| panic!("{key}: {v:?}"))
}

impl Computer {
    /// One with the folders `work` (export) and `in` (import) of an administrator and the project `root:work/p`.
    pub fn with_project(name: &str) -> Computer {
        let pc = Computer::administered(name);
        pc.approve(&[("work", "export", &pc.base.join("work")), ("in", "import", &pc.base.join("in"))]);
        pc.done(None, &["project", "create-project", "--target", "root:work/p", "--label", "P"]);
        pc
    }

    /// The result of a command on that project.
    pub fn run(&self, args: &[&str]) -> CValue {
        self.done(Some("root:work/p"), args).1
    }

    /// What a person reads of a command on that project.
    pub fn read(&self, args: &[&str]) -> String {
        let out = self.process(Some("root:work/p"), args);
        let (text, err) = (String::from_utf8(out.stdout).unwrap(), String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success(), "{args:?}: {text}{err}");
        text
    }

    fn with_document(&self, document: &str, args: &[&str]) -> std::process::Output {
        use std::io::Write;
        let mut command = self.command(Some("root:work/p"), &[args, &["--params", "-"]].concat());
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(document.as_bytes()).unwrap();
        child.wait_with_output().unwrap()
    }

    /// [`Computer::read`] of a command whose `--params -` reads `document`.
    pub fn read_with(&self, document: &str, args: &[&str]) -> String {
        let out = self.with_document(document, args);
        let (text, err) = (String::from_utf8(out.stdout).unwrap(), String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success(), "{args:?}: {text}{err}");
        text
    }

    /// What such a command prints and what it says beside it.
    pub fn said_with(&self, document: &str, args: &[&str]) -> (String, String) {
        let out = self.with_document(document, args);
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        (String::from_utf8(out.stdout).unwrap(), String::from_utf8(out.stderr).unwrap())
    }

    /// What such a command says that is refused.
    pub fn refused_with(&self, document: &str, args: &[&str]) -> String {
        let out = self.with_document(document, args);
        assert!(!out.status.success(), "{args:?}");
        format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
    }

    /// The parameters of the one call in the project whose text has `part`, as the journal keeps them,
    /// without the IDs and salts of the entry, which are new in each project.
    pub fn kept(&self, part: &str) -> String {
        fn walk(dir: &Path, found: &mut Vec<String>, part: &str) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(&path, found, part);
                } else {
                    let text = String::from_utf8_lossy(&std::fs::read(&path).unwrap()).into_owned();
                    let call = fid_canon::parse(text.as_bytes()).ok();
                    let args = call.and_then(|c| if let CValue::Obj(mut c) = c { c.remove("args") } else { None });
                    let args = args.map(|a| String::from_utf8(fid_canon::to_canonical_bytes(&a).unwrap()).unwrap());
                    found.extend(args.filter(|t| t.contains(part)));
                }
            }
        }
        let mut found = vec![];
        walk(&self.base.join("work/p/blobs"), &mut found, part);
        assert_eq!(found.len(), 1, "{found:?}");
        found.remove(0)
    }

    /// What a person sees of a command on that project at a terminal of 110 columns.
    pub fn at_a_terminal(&self, args: &[&str]) -> String {
        let quoted = |a: &&str| format!("'{}'", a.replace('\'', r"'\''"));
        let typed: Vec<String> = [env!("CARGO_BIN_EXE_fid")].iter().chain(args).map(quoted).collect();
        let line = format!("stty cols 110; {}", typed.join(" "));
        let out = Command::new("unshare")
            .args(self.unshare)
            .args(["sh", "-c", r#"mount --bind "$0" /etc && exec script -qec "$1" /dev/null"#])
            .arg(self.base.join("etc"))
            .arg(line)
            .env("FID_PROJECT", "root:work/p")
            .env_remove("XDG_CONFIG_HOME")
            .env("HOME", self.base.join("home"))
            .stdin(Stdio::null())
            .output()
            .expect("this test needs `script` of util-linux");
        String::from_utf8(out.stdout).unwrap().replace('\r', "")
    }

    /// What the program prints without a session, whatever it thinks of it.
    pub fn shown(&self, args: &[&str]) -> String {
        String::from_utf8(self.process(None, args).stdout).unwrap()
    }

    /// What the program prints and what it says beside it, whatever it thinks of it.
    pub fn said(&self, args: &[&str]) -> (String, String) {
        let out = self.process(None, args);
        (String::from_utf8(out.stdout).unwrap(), String::from_utf8(out.stderr).unwrap())
    }

    /// [`Computer::said`] of a command on the project.
    pub fn said_on_project(&self, args: &[&str]) -> (String, String) {
        let out = self.process(Some("root:work/p"), args);
        (String::from_utf8(out.stdout).unwrap(), String::from_utf8(out.stderr).unwrap())
    }

    /// What a command without a project says beside its result.
    pub fn warned(&self, args: &[&str]) -> String {
        let out = self.process(None, args);
        assert!(out.status.success(), "{args:?}");
        String::from_utf8(out.stderr).unwrap()
    }

    /// The refusal of a command on that project.
    pub fn no(&self, args: &[&str]) -> (ErrorCode, String) {
        self.refused(Some("root:work/p"), args)
    }

    /// How many entries its journal has; the journal is verified for it.
    pub fn entries(&self) -> usize {
        let checked = self.run(&["journal", "verify-chain"]);
        text_at(&checked, &["checked", "entries"]).unwrap().parse().unwrap()
    }
}

pub fn items<'a>(v: &'a CValue, key: &str) -> &'a [CValue] {
    let CValue::Obj(o) = v else { panic!("{v:?}") };
    let Some(CValue::Arr(items)) = o.get(key) else { panic!("{key}: {v:?}") };
    items
}

pub fn text(v: &CValue, key: &str) -> String {
    text_at(v, &[key]).unwrap_or_else(|| panic!("{key}: {v:?}"))
}
