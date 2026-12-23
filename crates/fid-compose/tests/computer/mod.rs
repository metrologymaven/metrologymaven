//! The `fid` program as a user runs it, each command a process of its own, on a computer whose approved
//! folders the test chooses.
//!
//! The approved folders are a machine setting, which no variable or flag can move (that would let
//! any caller approve a folder). So the program runs in a mount namespace of its own, in which
//! `/etc` is a temporary folder: the machine's `/etc` is neither read nor written.
#![allow(dead_code)]
use super::common::{temp_dir, text_at};
use fid_canon::CValue;
use fid_surface::{Envelope, ErrorCode};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// A computer of its own: `etc`, a home and the folder to be approved.
pub struct Computer {
    pub base: PathBuf,
    pub unshare: &'static [&'static str],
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
        "this test needs a mount namespace (`unshare -rm`) to show the program approved folders without \
         touching /etc; on a kernel that restricts them, allow unprivileged user namespaces",
    )
}

impl Computer {
    pub fn new(name: &str) -> Computer {
        let base = temp_dir(name);
        for folder in ["etc/fiducial", "home", "work", "in"] {
            std::fs::create_dir_all(base.join(folder)).unwrap();
        }
        // As the system has them, whatever the umask of this user.
        for folder in ["etc", "etc/fiducial"] {
            mode(&base.join(folder), 0o755);
        }
        Computer { base, unshare: namespace() }
    }

    pub fn approve(&self, roots: &[(&str, &str, &Path)]) {
        let roots: Vec<String> = roots
            .iter()
            .map(|(id, kind, path)| format!(r#"{{"id":"{id}","kind":"{kind}","path":"{}"}}"#, path.display()))
            .collect();
        let text = format!(r#"{{"format":"fid-settings/1","values":{{"bus.fs_roots":[{}]}}}}"#, roots.join(","));
        std::fs::write(self.settings(), text).unwrap();
        mode(&self.settings(), 0o644);
    }

    pub fn settings(&self) -> PathBuf {
        self.base.join("etc/fiducial/settings.json")
    }

    /// One `fid` process; `project` is what `FID_PROJECT` names.
    pub fn fid(&self, project: Option<&str>, args: &[&str]) -> (i32, Envelope) {
        let out = Command::new("unshare")
            .args(self.unshare)
            .args(["sh", "-c", r#"mount --bind "$0" /etc && exec "$@""#])
            .arg(self.base.join("etc"))
            .arg(env!("CARGO_BIN_EXE_fid"))
            .args(args)
            .arg("--json")
            .env_remove("FID_PROJECT")
            .env_remove("XDG_CONFIG_HOME")
            .env("HOME", self.base.join("home"))
            .envs(project.map(|p| ("FID_PROJECT", p)))
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        let envelope = Envelope::decode(text.trim_end().as_bytes())
            .unwrap_or_else(|e| panic!("{args:?}: {e:?}\n{text}\n{}", String::from_utf8_lossy(&out.stderr)));
        (out.status.code().unwrap(), envelope)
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
