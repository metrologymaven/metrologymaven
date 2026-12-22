//! Why a project could not be opened or made, for the start screen (REQ-VIZ.SHELL.DOCK.WINDOW-012): a
//! plain sentence with what the person can do. The code and the detail are for whoever helps them.

/// The kinds of refusal that need words of their own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cause {
    /// The project, or the folder to make it in, is not there.
    Missing,
    /// The folder is there and holds no project that can be recognised.
    NoProject,
    Damaged,
    /// The operating system does not permit it.
    Denied,
    /// The administrator has not approved the folder.
    Unapproved,
    /// The folder is approved for importing only.
    ImportOnly,
    /// Someone has it open.
    InUse,
    /// The name is taken.
    Taken,
    Network,
    Newer,
    Unknown,
}

impl Cause {
    /// Reads a refusal. `import_only` says whether the folder is approved for importing.
    pub(crate) fn of(code: &str, detail: &str, import_only: bool) -> Self {
        let says = |words: &[&str]| words.iter().any(|w| detail.contains(w));
        let broken = ["schema_invalid", "integrity", "corrupt", "malformed", "not a database"];
        match code {
            "locked" | "busy" => Self::InUse,
            "bad_root" if import_only => Self::ImportOnly,
            "bad_root" | "outside_root" => Self::Unapproved,
            "would_overwrite" | "not_empty" => Self::Taken,
            "network_fs_unsupported" => Self::Network,
            "layout_too_new" | "schema_too_new" => Self::Newer,
            "not_a_project" => Self::NoProject,
            "not_found" => Self::Missing,
            // One code of the file policy stands for several things, which only its detail tells apart.
            "false" if says(&["does not exist"]) => Self::Missing,
            "false" if says(&["no valid project format file"]) => Self::NoProject,
            _ if says(&["does not permit", "ermission denied", "ead-only file system"]) => Self::Denied,
            "lock_file_invalid" => Self::Damaged,
            _ if says(&broken) || broken.iter().any(|w| code.contains(w)) => Self::Damaged,
            _ => Self::Unknown,
        }
    }

    /// The end of the message ID for this cause.
    pub(crate) fn words(self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::NoProject => "no_project",
            Self::Damaged => "damaged",
            Self::Denied => "denied",
            Self::Unapproved => "unapproved",
            Self::ImportOnly => "import_only",
            Self::InUse => "in_use",
            Self::Taken => "taken",
            Self::Network => "network",
            Self::Newer => "newer",
            Self::Unknown => "unknown",
        }
    }

    /// Whether the project can perhaps be read all the same.
    pub(crate) fn perhaps_readable(self) -> bool {
        matches!(self, Self::InUse | Self::ImportOnly | Self::Denied | Self::Network)
    }
}

/// The project in words: its approved folder and its name. A path from the command line can hold the
/// name of a person, so only its last part is shown.
pub(crate) fn place(handle: &str) -> String {
    match handle.strip_prefix("root:") {
        Some(place) => place.to_string(),
        None => handle.rsplit(['/', '\\']).find(|p| !p.is_empty()).unwrap_or_default().to_string(),
    }
}

/// The code and detail for whoever helps, up to the first absolute path: that can hold the name of a
/// person, and where a path ends cannot be told, since it can have spaces.
pub(crate) fn support(code: &str, detail: &str) -> (String, bool) {
    let mut before = None;
    let mut cut = None;
    for (at, c) in detail.char_indices() {
        let inside = before.is_some_and(|b: char| b.is_alphanumeric() || ['_', '-', '.', '/', '\\'].contains(&b));
        if ['/', '\\', '~'].contains(&c) && !inside {
            // The letter of a Windows drive stands before the colon.
            let start = detail.get(..at).unwrap_or_default();
            cut = Some(if before == Some(':') { start.trim_end_matches(|c: char| !c.is_whitespace()) } else { start });
            break;
        }
        before = Some(c);
    }
    let kept = cut.unwrap_or(detail).trim();
    let line = if kept.starts_with(code) { kept.to_string() } else { format!("{code}: {kept}") };
    (line, cut.is_some())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn each_refusal_has_its_cause() {
        let cases = [
            ("locked", "locked: held by pid 1 on host a", Cause::InUse),
            ("bad_root", "the root is not configured", Cause::Unapproved),
            ("false", "the folder does not exist", Cause::Missing),
            ("false", "the folder has no valid project format file", Cause::NoProject),
            ("false", "the operating system does not permit this in that folder", Cause::Denied),
            ("io", "io: Permission denied (os error 13)", Cause::Denied),
            ("append_failed", "append_failed: open project: schema_invalid: x", Cause::Damaged),
            ("integrity", "integrity: x", Cause::Damaged),
            ("append_failed", "append_failed: no space left on device", Cause::Unknown),
            ("would_overwrite", "the target already exists; write_root never overwrites", Cause::Taken),
            ("false", "", Cause::Unknown),
        ];
        for (code, detail, cause) in cases {
            assert_eq!(Cause::of(code, detail, false), cause, "{code}: {detail}");
        }
        assert_eq!(Cause::of("bad_root", "", true), Cause::ImportOnly);
        assert!(!Cause::Unapproved.perhaps_readable() && !Cause::Missing.perhaps_readable());
        // The file policy says it in these words. Refused access cannot be tried as an administrator.
        let policy = concat!(env!("CARGO_MANIFEST_DIR"), "/../fid-bus/src/policy/fs.rs");
        assert!(std::fs::read_to_string(policy).unwrap().contains("the operating system does not permit this"));
    }

    #[test]
    fn support_gets_the_code_and_no_path() {
        let cases = [
            ("io: cannot open /home/Ada Lovelace/part: gone", "io: cannot open"),
            (r"io: cannot open C:\Users\Ada\part", "io: cannot open"),
            (r"io: '\\server\Ada'", "io: '"),
            ("io: in ~/part", "io: in"),
            ("io: see docs/cli/first-project.md", "io: see docs/cli/first-project.md"),
        ];
        for (detail, kept) in cases {
            assert_eq!(support("io", detail), (kept.to_string(), kept != detail), "{detail}");
        }
        assert_eq!(support("false", "it is gone").0, "false: it is gone");
        assert_eq!(place("root:work/Part"), "work/Part");
        assert_eq!((place("/home/ada/Part/").as_str(), place(r"C:\Users\Ada\Part").as_str()), ("Part", "Part"));
    }
}
