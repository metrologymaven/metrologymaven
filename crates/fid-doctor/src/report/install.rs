//! The `install` section of a report: what the install check found
//! (`PLAT.DOCTOR.HOSTCHK.INSTALL`; the check itself is [`crate::install_check`]).

use super::{fit_detail, Redactor};
use fid_canon::CValue;
use std::collections::BTreeMap;

/// Exit code when files of the install are missing or modified.
pub const EXIT_INSTALL_DAMAGED: i32 = 5;
/// Most paths each list holds; the counts are complete.
pub const MAX_LISTED: usize = 200;
/// Longest path in a list, in characters.
pub(crate) const MAX_PATH_CHARS: usize = 1024;

/// Why an install could not be checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallUnknown {
    /// The install has no `install-manifest.json`.
    NoManifest,
    /// The manifest is not a valid one.
    BadManifest,
    /// The folder of the install could not be read, or holds too many files.
    Unreadable,
}

impl InstallUnknown {
    pub fn as_str(self) -> &'static str {
        match self {
            InstallUnknown::NoManifest => "no_manifest",
            InstallUnknown::BadManifest => "bad_manifest",
            InstallUnknown::Unreadable => "unreadable",
        }
    }

    pub fn from_name(s: &str) -> Option<Self> {
        [Self::NoManifest, Self::BadManifest, Self::Unreadable].into_iter().find(|r| r.as_str() == s)
    }
}

/// The result of an install check. Each list is the complete count and the first [`MAX_LISTED`]
/// paths, relative to the install root and in byte order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallSection {
    Known {
        /// Files the manifest does not list.
        extra: (u32, Vec<String>),
        /// Files the manifest lists and the install does not hold.
        missing: (u32, Vec<String>),
        /// Files whose size or content differs from the manifest.
        modified: (u32, Vec<String>),
    },
    Unknown {
        reason: InstallUnknown,
        detail: String,
    },
}

impl InstallSection {
    /// Whether files of the release are missing or modified. Extra files do no harm.
    pub fn is_damaged(&self) -> bool {
        matches!(self, InstallSection::Known { missing, modified, .. } if missing.0 > 0 || modified.0 > 0)
    }

    pub(super) fn to_cvalue(&self) -> CValue {
        let text = |s: &str| CValue::Str(s.to_string());
        let fields = match self {
            InstallSection::Known { extra, missing, modified } => {
                let lists = [("extra", extra), ("missing", missing), ("modified", modified)];
                let counts = lists.iter().map(|(k, l)| ((*k).to_string(), CValue::Num(f64::from(l.0)))).collect();
                let paths = |l: &(u32, Vec<String>)| CValue::Arr(l.1.iter().map(|p| text(p)).collect());
                let mut out = vec![("counts", CValue::Obj(counts)), ("status", text("known"))];
                out.extend(lists.iter().map(|(k, l)| (*k, paths(l))));
                out
            }
            InstallSection::Unknown { reason, detail } => {
                vec![("detail", text(detail)), ("reason", text(reason.as_str())), ("status", text("unknown"))]
            }
        };
        CValue::Obj(fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect::<BTreeMap<_, _>>())
    }

    /// Files the release did not ship may be named after anything, the user included. The other
    /// two lists hold names of the release.
    pub(super) fn redact(&mut self, redactor: &Redactor) {
        match self {
            InstallSection::Known { extra, .. } => {
                for p in &mut extra.1 {
                    *p = redactor.redact_text(p).chars().take(MAX_PATH_CHARS).collect();
                }
                extra.1.sort();
                extra.1.dedup();
            }
            InstallSection::Unknown { detail, .. } => *detail = fit_detail(redactor.redact_text(detail)),
        }
    }
}
