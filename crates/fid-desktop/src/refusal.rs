//! Why a project could not be opened or made, for the start screen (REQ-VIZ.SHELL.DOCK.WINDOW-012): a
//! plain sentence with what the person can do. The code and the detail are for whoever helps them.

/// The kinds of refusal that need words of their own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cause {
    /// The project, or the folder to make it in, is not there.
    Missing,
    /// Nothing of a project is in the folder.
    NoProject,
    /// Parts of a project are there and others are not.
    PartMissing,
    /// The file that says what the folder is does not read; nothing else was looked at.
    FormatInvalid,
    /// Another program wrote beside the database, or was interrupted there.
    Leftover,
    /// It cannot be looked at now: another program is changing it, or was stopped while it did, or
    /// reading needs a small file that may not be made there. While that is not told apart, nobody is
    /// told to copy it: a copy of a project that is being changed can hold half of a change.
    CannotLook,
    /// Another program is writing to it at this moment.
    Writer,
    /// It was not closed: its last changes are in a file beside it, and taking them in needs writing.
    Unmerged,
    /// It lies where a database cannot be read without writing, as on a network drive.
    OddPlace,
    /// Reading needs a small file in its folder, where this person may not write. Only here is it known
    /// that nobody is changing it, so only this leads to a copy.
    NeedsCopy,
    /// It has a form that this program did not give it. Looking at it with another program is enough for
    /// that, so the project can be sound.
    Changed,
    /// What it holds is certainly not what was written. Only this leads to a copy from the backup.
    Damaged,
    /// The record of what was done does not check out; the project can still be read.
    Broken,
    /// The note of who has it open cannot be read. The project itself may be sound.
    LockUnclear,
    /// The operating system does not permit it.
    Denied,
    /// The administrator has not approved the folder.
    Unapproved,
    /// It was named by a path, which is not a way to open a project.
    ByPath,
    /// It was named in a way that names no folder.
    BadName,
    /// The folder is approved for importing only.
    ImportOnly,
    /// Someone has it open.
    InUse,
    /// The name is taken.
    Taken,
    /// The whole path is longer than the system allows.
    TooLong,
    /// There is no room on the drive.
    Full,
    Network,
    Newer,
    /// Everything else, and whatever a sound project can give too: a folder or a file that may not be
    /// read and an empty folder that a copy left out come as "no project", and a file beside a sound
    /// database as an invalid one.
    Unknown,
}

/// Stands behind the detail of a refusal when changes lie beside the database that are not part of it.
pub(crate) const UNMERGED: &str = "project.db-wal is not empty";

/// What a code of the bus, the store or the journal means, where the code alone tells.
fn known(code: &str, import_only: bool) -> Option<Cause> {
    Some(match code {
        "locked" | "busy" => Cause::InUse,
        "lock_file_invalid" | "lock_mismatch" => Cause::LockUnclear,
        "bad_root" if import_only => Cause::ImportOnly,
        "bad_root" | "outside_root" => Cause::Unapproved,
        "raw_path_refused" => Cause::ByPath,
        "bad_handle" => Cause::BadName,
        "would_overwrite" | "not_empty" => Cause::Taken,
        "network_fs_unsupported" => Cause::Network,
        "layout_too_new" | "schema_too_new" => Cause::Newer,
        "path_too_long" => Cause::TooLong,
        "not_found" => Cause::Missing,
        "chain_invalid" => Cause::Broken,
        "not_a_project" => Cause::NoProject,
        "not_permitted" => Cause::Denied,
        "part_missing" => Cause::PartMissing,
        "format_invalid" => Cause::FormatInvalid,
        "leftover_journal" => Cause::Leftover,
        "read_only_unavailable" => Cause::CannotLook,
        "integrity" | "blob_corrupt" | "corrupt_blob" => Cause::Damaged,
        _ => return None,
    })
}

/// The numbers of the operating system for refused access and for a full drive. Its texts are
/// translated, the numbers are not.
const DENIED: &[i32] = if cfg!(windows) { &[5, 19] } else { &[1, 13, 30] };
const FULL: &[i32] = if cfg!(windows) { &[39, 112] } else { &[28] };

impl Cause {
    /// Reads a refusal. `import_only` says whether the folder is approved for importing.
    pub(crate) fn of(code: &str, detail: &str, import_only: bool) -> Self {
        let Some(detail) = detail.strip_suffix(UNMERGED).map(|d| d.trim_end_matches("; ")) else {
            return Self::of_merged(code, detail, import_only);
        };
        match Self::of_merged(code, detail, import_only) {
            // The changes may belong to another state of the database, which is sound then.
            Self::Damaged => Self::Leftover,
            cause => cause,
        }
    }
    fn of_merged(code: &str, detail: &str, import_only: bool) -> Self {
        let says = |words: &[&str]| words.iter().any(|w| detail.contains(w));
        if code == "read_only_unavailable" || says(&["read_only_unavailable: "]) {
            // One code for four causes; a text that is not known says nothing for certain.
            let causes = [
                ("another program is writing", Self::Writer),
                ("was not closed cleanly", Self::Unmerged),
                ("a project on this path", Self::OddPlace),
                ("does not permit this user to write in the project folder", Self::NeedsCopy),
            ];
            return causes.into_iter().find(|(words, _)| says(&[words])).map_or(Self::CannotLook, |(_, cause)| cause);
        }
        // Texts from before these causes had codes of their own: the code alone says too much.
        if says(&["leftover rollback journal"]) {
            return Self::Leftover;
        }
        if says(&["not_a_project: no project.db"]) {
            return Self::PartMissing;
        }
        if says(&[
            "not_a_project: missing ",
            "not_a_project: no format file",
            "not_a_project: format: ",
            "malformed database schema",
        ]) {
            return Self::Unknown;
        }
        // One error wraps another, each with its code before a colon; the innermost names the cause.
        let inner = detail.rsplit(": ").find_map(|part| match part.trim() {
            // The project is there; a record of its own was not found.
            "not_found" if code != "not_found" => Some(Self::Unknown),
            part => known(part, import_only),
        });
        if let Some(cause) = inner.or_else(|| known(code, import_only)) {
            return cause;
        }
        let number = |all: &[i32]| all.iter().any(|n| detail.contains(&format!("(os error {n})")));
        if number(FULL) || says(&["database or disk is full"]) {
            Self::Full
        } else if number(DENIED) || says(&["does not permit", "cannot be written", "readonly database"]) {
            Self::Denied
        } else if says(&["does not exist", "root is not available"]) {
            Self::Missing
        } else if says(&[
            "image is malformed",
            "is not a database",
            "database is corrupt: ",
            "quick_check: ",
            "has no root page",
        ]) {
            Self::Damaged
        } else if says(&["schema_invalid: "]) || code == "schema_invalid" {
            Self::Changed
        } else {
            Self::Unknown
        }
    }

    /// The end of the message ID for this cause.
    pub(crate) fn words(self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::NoProject => "no_project",
            Self::PartMissing => "part_missing",
            Self::FormatInvalid => "format_invalid",
            Self::Leftover => "leftover",
            Self::CannotLook => "cannot_look",
            Self::Writer => "writer",
            Self::Unmerged => "unmerged",
            Self::OddPlace => "odd_place",
            Self::NeedsCopy => "needs_copy",
            Self::Changed => "changed",
            Self::Damaged => "damaged",
            Self::Broken => "broken",
            Self::LockUnclear => "lock_unclear",
            Self::Denied => "denied",
            Self::Unapproved => "unapproved",
            Self::ByPath => "by_path",
            Self::BadName => "bad_name",
            Self::ImportOnly => "import_only",
            Self::InUse => "in_use",
            Self::Taken => "taken",
            Self::TooLong => "too_long",
            Self::Full => "full",
            Self::Network => "network",
            Self::Newer => "newer",
            Self::Unknown => "unknown",
        }
    }

    /// Whether the project can perhaps be read all the same.
    pub(crate) fn perhaps_readable(self) -> bool {
        use Cause::*;
        matches!(self, InUse | LockUnclear | ImportOnly | Denied | Full | Network | Broken)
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
    // The name of the computer that has it open can name a person.
    let detail = detail.split_once(" on host ").map_or(detail, |(kept, _)| kept);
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
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use fid_canon::CValue;

    #[test]
    fn each_refusal_has_its_cause() {
        // As the bus, the store and the journal give them.
        let system = |n: i32, text: &str| format!("the folder cannot be written: io: {text} (os error {n})");
        let (denied, full) = (system(DENIED[1], "Zugriff verweigert"), format!("io: x (os error {})", FULL[0]));
        let journal = |inner: &str| format!("append_failed: open project: {inner}");
        let cases = [
            ("locked", "locked: held by pid 1 on host a", Cause::InUse),
            ("append_failed", &journal("busy: the database stayed locked by another connection"), Cause::InUse),
            ("lock_file_invalid", "lock_file_invalid: lock file is not readable", Cause::LockUnclear),
            ("bad_root", "the root is not configured", Cause::Unapproved),
            ("raw_path_refused", "a path is given", Cause::ByPath),
            ("bad_handle", "malformed root ID", Cause::BadName),
            ("false", "the folder does not exist", Cause::Missing),
            ("false", "the approved root is not available", Cause::Missing),
            ("false", "the folder has no valid project format file", Cause::Unknown),
            ("false", "the operating system does not permit this in that folder", Cause::Denied),
            ("false", &denied, Cause::Denied),
            ("append_failed", &journal("sqlite: attempt to write a readonly database"), Cause::Denied),
            ("io", &full, Cause::Full),
            ("false", "network_fs_unsupported: write opens need a local disk", Cause::Network),
            ("append_failed", &journal("schema_too_new: database is at version 9"), Cause::Newer),
            ("layout_too_new", "layout_too_new: layout 9, this build supports up to 3", Cause::Newer),
            ("append_failed", &journal("schema_invalid: x"), Cause::Changed),
            (
                "append_failed",
                &journal("schema_invalid: leftover rollback journal project.db-journal"),
                Cause::Leftover,
            ),
            (
                "append_failed",
                &journal("schema_invalid: unexpected table sqlite_stat1 (expected the schema of version 3)"),
                Cause::Changed,
            ),
            ("append_failed", &journal("schema_invalid: quick_check: row 4 missing"), Cause::Damaged),
            ("append_failed", &journal("schema_invalid: database is corrupt: x"), Cause::Damaged),
            ("not_a_project", "not_a_project: missing tmp/", Cause::Unknown),
            ("not_a_project", "not_a_project: neither format nor project.db is there", Cause::NoProject),
            ("append_failed", &journal("not_a_project: no project.db"), Cause::PartMissing),
            ("false", "not_permitted: the file format may not be read", Cause::Denied),
            ("append_failed", &journal("not_permitted: project.db (os error 13)"), Cause::Denied),
            ("part_missing", "part_missing: project.db", Cause::PartMissing),
            ("format_invalid", "format_invalid: the first line is another one", Cause::FormatInvalid),
            ("append_failed", &journal("leftover_journal: project.db-journal"), Cause::Leftover),
            ("read_only_unavailable", "read_only_unavailable: a file is needed", Cause::CannotLook),
            (
                "false",
                "read_only_unavailable: another program is writing to the project; wait until it has finished",
                Cause::Writer,
            ),
            ("false", "read_only_unavailable: the project was not closed cleanly, so its last", Cause::Unmerged),
            ("false", "read_only_unavailable: a project on this path cannot be read", Cause::OddPlace),
            (
                "false",
                "read_only_unavailable: reading a project needs a small file beside its database, and the operating \
                 system does not permit this user to write in the project folder; copy the project",
                Cause::NeedsCopy,
            ),
            ("integrity", &format!("integrity: sha256:0a; {UNMERGED}"), Cause::Leftover),
            ("append_failed", &journal(&format!("sqlite: file is not a database; {UNMERGED}")), Cause::Leftover),
            ("locked", &format!("locked: held by pid 1; {UNMERGED}"), Cause::InUse),
            ("something_new", "something_new: a later version says this", Cause::Unknown),
            ("integrity", "integrity: sha256:0a", Cause::Damaged),
            ("append_failed", &journal("sqlite: database disk image is malformed"), Cause::Damaged),
            ("storage", "payload sha256:0a: not_found: sha256:0a", Cause::Unknown),
            ("not_found", "not_found: it is gone", Cause::Missing),
            ("append_failed", &journal("sqlite: malformed database schema (x)"), Cause::Unknown),
            ("chain_invalid", "chain_invalid: entry 4", Cause::Broken),
            ("storage", "path_too_long: 300 characters, limit 240", Cause::TooLong),
            ("would_overwrite", "the target already exists; write_root never overwrites", Cause::Taken),
            ("append_failed", "append_failed: no reason", Cause::Unknown),
            ("false", "", Cause::Unknown),
        ];
        for (code, detail, cause) in cases {
            assert_eq!(Cause::of(code, detail, false), cause, "{code}: {detail}");
        }
        assert_eq!(Cause::of("bad_root", "", true), Cause::ImportOnly);
        for never in [Cause::Unapproved, Cause::Missing, Cause::Newer, Cause::ByPath] {
            assert!(!never.perhaps_readable(), "{never:?}");
        }
        // Refused access and a lost drive cannot be tried here, so their words are looked up.
        let policy = concat!(env!("CARGO_MANIFEST_DIR"), "/../fid-bus/src/policy/fs.rs");
        let policy = std::fs::read_to_string(policy).unwrap();
        for words in ["the operating system does not permit this", "the approved root is not available"] {
            assert!(policy.contains(words), "{words}");
        }
    }

    /// Every cause has a sentence of its own, and only certain damage leads to a copy from the backup.
    #[test]
    fn each_cause_has_its_sentence() {
        let CValue::Obj(all) = fid_canon::parse(include_bytes!("../l10n/catalog-en.json")).unwrap() else { panic!() };
        let Some(CValue::Obj(messages)) = all.get("messages") else { panic!("{:?}", all.keys()) };
        let sentence = |cause: Cause| match messages.get(&format!("desktop.start.open_{}", cause.words())) {
            Some(CValue::Str(said)) => said.clone(),
            other => panic!("{cause:?}: {other:?}"),
        };
        let expected = [
            (Cause::NoProject, "There is no project in {place}."),
            (Cause::Denied, "it says nothing about the state of the project"),
            (Cause::PartMissing, "perhaps an incomplete copy"),
            (Cause::FormatInvalid, "nothing else in the folder was checked"),
            (Cause::Leftover, "Keep that file with the project"),
            (Cause::CannotLook, "Wait a little and open it again"),
            (Cause::Writer, "Wait until it has finished"),
            (Cause::Unmerged, "was not closed"),
            (Cause::OddPlace, "a folder on this computer"),
            (Cause::NeedsCopy, "Copy the whole folder"),
            (Cause::Changed, "This project may be sound"),
            (Cause::Damaged, "If it is still being copied, wait until that is done"),
            (Cause::Damaged, "Rename its folder to keep it"),
            (Cause::Unknown, "This project may be sound. Leave it as it is"),
        ];
        for (cause, words) in expected {
            let said = sentence(cause);
            assert!(said.contains(words), "{cause:?}: {said}");
            assert_eq!(said.contains("backup"), cause == Cause::Damaged, "{said}");
            assert_eq!(said.contains("Copy the whole folder"), cause == Cause::NeedsCopy, "{said}");
        }
        for (id, said) in messages {
            let CValue::Str(said) = said else { continue };
            let is_other = id.starts_with("desktop.start.") && id != "desktop.start.open_damaged";
            assert!(!is_other || !said.contains("backup"), "{id}: {said}");
        }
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
        assert_eq!(support("locked", "locked: held by pid 7 on host adas-pc").0, "locked: held by pid 7");
        assert_eq!(support("false", "it is gone").0, "false: it is gone");
        assert_eq!(place("root:work/Part"), "work/Part");
        assert_eq!((place("/home/ada/Part/").as_str(), place(r"C:\Users\Ada\Part").as_str()), ("Part", "Part"));
    }
}
