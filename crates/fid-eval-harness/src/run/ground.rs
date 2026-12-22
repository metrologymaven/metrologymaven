//! Where runs may happen: the evaluation machine (spec node `AGENT.HARNESS.RUN`).
//!
//! `fid` opens projects only below roots that an administrator approved in the machine's settings.
//! The harness needs one such root, its work folder, and nothing else may be approved: an agent under
//! test could reach it. The approval belongs to the image of the machine. The harness only looks at it,
//! and refuses to start if it is not exactly as expected, if this account could change it, or if it
//! cannot tell.

use crate::{read_bounded, ErrorCode, SandboxError};
use fid_canon::CValue;
use std::path::{Path, PathBuf};

/// The ID of the approved root.
pub const ROOT_ID: &str = "eval";
/// The setting that holds the approved roots.
const ROOTS_KEY: &str = "bus.fs_roots";

fn refuse(why: impl std::fmt::Display) -> SandboxError {
    SandboxError::new(ErrorCode::Ground, why.to_string())
}

/// An approved, empty work folder and the place for finished runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ground {
    pub work: PathBuf,
    pub out: PathBuf,
}

impl Ground {
    /// Checks the machine `settings` file, the work folder and the folder for finished runs.
    pub fn check(settings: &Path, work: &Path, out: &Path) -> Result<Ground, SandboxError> {
        let ground = Ground::approved(settings, work, out)?;
        out_of_reach(settings, &ground.out)?;
        Ok(ground)
    }

    /// The same without the question who could change the approval. `fid-eval run` never uses this; it is
    /// for tests, which can write no file that they could not change.
    pub fn approved(settings: &Path, work: &Path, out: &Path) -> Result<Ground, SandboxError> {
        let real = |p: &Path| std::fs::canonicalize(p).map_err(|e| refuse(format!("{}: {e}", p.display())));
        let (work, out) = (real(work)?, real(out)?);
        if work.starts_with(&out) || out.starts_with(&work) {
            return Err(refuse("the folder for finished runs and the work folder lie in each other"));
        }
        only_root(settings, &work)?;
        if std::fs::read_dir(&work).map_err(refuse)?.next().is_some() {
            return Err(refuse(format!("{}: the work folder is not empty", work.display())));
        }
        Ok(Ground { work, out })
    }

    /// The handle of a path below the work folder, given with `/`.
    pub fn handle(rel: &str) -> String {
        format!("root:{ROOT_ID}/{rel}")
    }
}

/// Refuses if this account could change or replace the approval, or if that cannot be told: it owns the
/// file or a folder on the way to it, or others than their owners may write there. Root always could.
#[cfg(unix)]
fn out_of_reach(settings: &Path, out: &Path) -> Result<(), SandboxError> {
    use std::os::unix::fs::MetadataExt;
    const GROUP: u32 = 0o020;
    const OTHERS: u32 = 0o002;
    const STICKY: u32 = 0o1000;
    let mine = |p: &Path| refuse(format!("{}: this account can change the approval", p.display()));
    let meta = |p: &Path| std::fs::symlink_metadata(p).map_err(|e| refuse(format!("{}: {e}", p.display())));
    // Opened, not guessed from the mode: access lists count too.
    if std::fs::OpenOptions::new().append(true).open(settings).is_ok() {
        return Err(mine(settings));
    }
    // Whose account this is shows on a new file; the standard library does not say.
    let probe = out.join(format!(".account-{}", std::process::id()));
    std::fs::OpenOptions::new().write(true).create_new(true).open(&probe).map_err(refuse)?;
    let account = meta(&probe).map(|m| m.uid());
    std::fs::remove_file(&probe).map_err(refuse)?;
    let account = account?;
    let real = std::fs::canonicalize(settings).map_err(refuse)?;
    // Links on the way are given up: whoever could turn one could replace the approval.
    if real != settings {
        return Err(refuse(format!("{}: reached through a link", settings.display())));
    }
    for (n, p) in real.ancestors().enumerate() {
        let m = meta(p)?;
        let open = m.mode() & (GROUP | OTHERS) != 0 && !(n > 0 && m.mode() & STICKY != 0);
        if account == 0 || m.uid() == account || open {
            return Err(mine(p));
        }
    }
    Ok(())
}

/// Who may change a file cannot be told here with the standard library alone.
#[cfg(not(unix))]
fn out_of_reach(settings: &Path, _: &Path) -> Result<(), SandboxError> {
    Err(refuse(format!("{}: whether this account can change the approval cannot be told here", settings.display())))
}

fn only_root(settings: &Path, work: &Path) -> Result<(), SandboxError> {
    let here = |why: &str| refuse(format!("{}: {why}", settings.display()));
    let bytes = read_bounded(settings, ErrorCode::Ground)?;
    let doc = fid_canon::parse_with_limits(&bytes, 4 * 1024 * 1024, 32).map_err(|e| here(&e.to_string()))?;
    let CValue::Obj(doc) = doc else { return Err(here("not an object")) };
    let Some(CValue::Obj(values)) = doc.get("values") else { return Err(here("no values")) };
    let Some(CValue::Arr(roots)) = values.get(ROOTS_KEY) else { return Err(here("no approved roots")) };
    let [CValue::Obj(root)] = roots.as_slice() else {
        return Err(here("exactly one root has to be approved, the work folder"));
    };
    let text = |k: &str| match root.get(k) {
        Some(CValue::Str(s)) => Some(s.as_str()),
        _ => None,
    };
    let approved = text("path").and_then(|p| std::fs::canonicalize(p).ok());
    if text("id") != Some(ROOT_ID) || approved.as_deref() != Some(work) {
        return Err(here(&format!("the approved root is not `{ROOT_ID}` at {}", work.display())));
    }
    Ok(())
}
