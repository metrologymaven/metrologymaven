//! The `fid` program as a user runs it, each command a process of its own, on a computer whose allowed
//! folders the test chooses.
//!
//! [`Computer::new`] has them in the settings of a user with a home of their own, which needs no right at
//! all. The settings of the administrator are no matter of a variable or a flag, so a test about them takes
//! [`Computer::administered`]: there the program runs in a mount namespace of its own, in which `/etc` is a
//! temporary folder. Both leave `/etc` alone; the first one obeys it, if this computer has settings there.
#![allow(dead_code)]
use super::common::{temp_dir, text_at};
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
