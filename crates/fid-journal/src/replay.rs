//! The registry definitions of `journal.replay_exact@1` and `journal.replay_verify@1` (spec node
//! `CORE.RPL.EXEC.REPORT`). The handler is in `fid-journal-cmd`; what replays a journal is the composition root, the only place
//! that has the handlers of every command.

use fid_canon::CValue;
use fid_registry::{CommandDef, DefError};
use std::collections::BTreeMap;

/// `journal.replay_exact@1`.
pub const REPLAY_EXACT: &str = "journal.replay_exact";
/// `journal.replay_verify@1`.
pub const REPLAY_VERIFY: &str = "journal.replay_verify";
/// What a report says next to its outcome when entries name a person (D-107).
pub const NOT_CHECKED: &str = "The file says a person made these entries. This was not checked. IDENTICAL confirms \
                               the calculation, not an approval.";
/// What a report says when a session ran under another profile than the replay.
pub const OTHER_PROFILE: &str = "A session was recorded under another profile than the one this program runs under. \
                                 No command reads the profile, so this changes no outcome.";
/// What a report says when it names a kernel that was not released (D-128).
pub const UNRELEASED_KERNEL: &str = "The kernels listed under `development` were not released. Nothing that they \
                                     calculated is attested.";
/// What a report says when another version of the program recorded a session.
pub const OTHER_PROGRAM: &str = "Another version of the program than this one recorded entries. Where a result names \
                                 the version, the recorded one was put in, so that this alone is no difference. Any \
                                 other difference can come from a change of the program.";
/// What decides which sentences [`does_not_show`] gives.
#[derive(Debug, Clone, Copy, Default)]
pub struct NotShown {
    /// The journal was checked.
    pub checked: bool,
    /// The check of the journal stopped at damage.
    pub stopped: bool,
    /// The caller named an end of the span.
    pub part: bool,
    /// The entries after the last checkpoint, if the journal is sound.
    pub after: Option<u64>,
    /// The last entry of the journal has the hash that the caller trusts.
    pub whole: bool,
    /// The project is a copy, and this is its first entry of its own.
    pub copied: Option<u64>,
}

/// What came of the entries of a span, for [`summary`].
#[derive(Debug, Clone, Copy, Default)]
pub struct Outcomes {
    /// The aggregate is `IDENTICAL`.
    pub whole: bool,
    pub identical: u64,
    pub divergent: u64,
    pub not_replayable: u64,
    /// Entries that made the project, which are checked and not carried out again.
    pub made_a_project: u64,
    /// Entries with a change that the replay did not come to.
    pub skipped: u64,
    /// Entries of the span on other branches, unless the caller asked for one branch only.
    pub other_branches: u64,
    /// The caller named an end of the span.
    pub part: bool,
    /// The journal was checked to its end.
    pub checked: bool,
    /// Something in the journal was looked at and does not hold.
    pub damaged: bool,
    pub cancelled: bool,
    /// The caller trusts another head than the one that was reached.
    pub other_head: bool,
}

/// The outcome in one paragraph, the worst first (REQ-027). Who sees no `DIVERGENT` must not take that for all being
/// right, so the number of what was not checked is in it.
pub fn summary(of: &Outcomes) -> String {
    let Outcomes { whole, identical, divergent, not_replayable, made_a_project, skipped, .. } = *of;
    let Outcomes { other_branches, part, checked, damaged, cancelled, other_head, .. } = *of;
    let entries = |n: u64| if n == 1 { "1 entry".to_string() } else { format!("{n} entries") };
    let mut out = Vec::new();
    if divergent > 0 {
        out.push(format!("{} came out differently (DIVERGENT).", entries(divergent)));
    }
    if not_replayable > 0 {
        let whose = if not_replayable == 1 { "its" } else { "their" };
        out.push(format!(
            "This program cannot repeat {}; {whose} values were not checked (NOT_REPLAYABLE).",
            entries(not_replayable)
        ));
    }
    if other_head {
        out.push("The last entry is not the one with the trusted hash.".to_string());
    }
    if skipped > 0 {
        let were = if skipped == 1 { "was" } else { "were" };
        out.push(format!("{} with a change {were} skipped or not reached, and not checked.", entries(skipped)));
    }
    if other_branches > 0 {
        let were = if other_branches == 1 { "was" } else { "were" };
        out.push(format!("{} on other branches {were} not checked.", entries(other_branches)));
    }
    // A journal that a newer program wrote on is not damaged (REQ-022).
    if damaged {
        out.push("The journal is damaged.".to_string());
    } else if !checked {
        out.push("The journal was not checked to its end.".to_string());
    }
    if cancelled {
        out.push("The replay was cancelled before its end.".to_string());
    }
    let nothing = identical + divergent + not_replayable + skipped == 0;
    if nothing {
        out.push("There is no change that could be carried out again.".to_string());
    } else if !whole && out.is_empty() {
        out.push("Not everything was checked; the report says what.".to_string());
    }
    if part {
        out.push("Only a part of the journal was replayed.".to_string());
    }
    if !nothing {
        out.push(format!("{} came out the same (IDENTICAL).", entries(identical)));
    }
    if made_a_project > 0 {
        let made = if made_a_project == 1 {
            "The entry that made the project agrees"
        } else {
            "The entries that made the project agree"
        };
        out.push(format!("{made} with it."));
    }
    out.join(" ")
}

/// What the outcome of a replay does not show, in words for its report (REQ-018).
pub fn does_not_show(of: &NotShown) -> Vec<String> {
    let NotShown { checked, stopped, part, after, whole, copied } = *of;
    let looked_at = if checked {
        "Only the journal, its payloads, blobs, checkpoints and heads were looked at. The tables for settings, \
         idempotency, snapshots and anchors were not, but for whether what they name is there."
    } else {
        "The journal was not checked, and so nothing in this project was."
    };
    let mut out = vec![
        "What a command read from outside its project (the context, observed values, files, times and random \
         numbers) is copied from the recording. The replay does not show that it was true."
            .to_string(),
        looked_at.to_string(),
        "No signature was checked. Whoever can write the project can also have written the whole journal anew, \
         and that can be IDENTICAL."
            .to_string(),
    ];
    if part {
        out.push(
            "Only the span was replayed. Of the entries before it, the journal was checked and not the calculation; \
             those after it are not replayed either."
                .to_string(),
        );
    }
    if stopped {
        out.push(
            "The check of the journal stopped at the damage, so what comes after it was not looked at. The list of \
             projects may lack this one, if it is a copy."
                .to_string(),
        );
    }
    if let Some(from) = copied {
        out.push(format!(
            "This project is a copy. Its own journal starts at entry {from}. The entries before were recorded in \
             another project; this one holds them, but whether that one still does was not looked at."
        ));
    }
    if !whole {
        let after = match after {
            Some(n) => format!("{n} entries follow the last checkpoint"),
            None => "how many entries follow the last checkpoint is not known".to_string(),
        };
        out.push(format!(
            "Entries that were cut from the end are only noticed if a checkpoint after them is left ({after}). \
             Replay the whole branch with the hash of the last entry as trusted_head to know that none is missing."
        ));
    }
    out
}

/// The value of `schema` in the result.
pub const REPORT_SCHEMA: &str = "replay-report@1";

fn text(s: &str) -> CValue {
    CValue::Str(s.to_string())
}

fn obj<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    CValue::Obj(BTreeMap::from(pairs.map(|(k, v)| (k.to_string(), v))))
}

fn strs(items: &[&str]) -> CValue {
    CValue::Arr(items.iter().map(|s| text(s)).collect())
}

fn string(description: &str) -> CValue {
    obj([("type", text("string")), ("description", text(description))])
}

fn number(description: &str) -> CValue {
    obj([("type", text("string")), ("pattern", text("^(0|[1-9][0-9]{0,19})$")), ("description", text(description))])
}

fn flag(description: &str) -> CValue {
    obj([("type", text("boolean")), ("description", text(description))])
}

fn object(required: &[&str], properties: CValue) -> CValue {
    obj([
        ("type", text("object")),
        ("additionalProperties", CValue::Bool(false)),
        ("required", strs(required)),
        ("properties", properties),
    ])
}

fn list(description: &str, items: CValue) -> CValue {
    obj([("type", text("array")), ("items", items), ("description", text(description))])
}

fn outcome(description: &str) -> CValue {
    obj([
        ("type", text("string")),
        ("enum", strs(&["IDENTICAL", "EQUIVALENT", "NOT_REPLAYABLE", "DIVERGENT"])),
        ("description", text(description)),
    ])
}

fn status(values: &[&str], description: &str) -> CValue {
    obj([("type", text("string")), ("enum", strs(values)), ("description", text(description))])
}

fn params(verify: bool) -> CValue {
    let seq =
        |d: &str| obj([("type", text("string")), ("pattern", text("^[1-9][0-9]{0,19}$")), ("description", text(d))]);
    let digest =
        |d: &str| obj([("type", text("string")), ("pattern", text("^sha256:[0-9a-f]{64}$")), ("description", text(d))]);
    let mut properties = BTreeMap::from(
        [
            (
                "branch",
                string(
                    "The branch to replay. When omitted it is main, and an entry of the span on another branch then \
                     keeps the outcome from being IDENTICAL.",
                ),
            ),
            ("from_seq", seq("First sequence to replay (decimal); the first entry of the branch when omitted.")),
            ("to_seq", seq("Last sequence to replay (decimal); the head of the branch when omitted.")),
            (
                "trusted_head",
                digest(
                    "Hash that the last entry must have, taken from somewhere else than the project. The report says \
                     whether it is the same.",
                ),
            ),
        ]
        .map(|(k, v)| (k.to_string(), v)),
    );
    if verify {
        let kernel = digest(
            "Kernel manifest to replay with. Without a program that has it, every entry is NOT_REPLAYABLE; the \
             program's own when omitted.",
        );
        properties.insert("kernel".to_string(), kernel);
    }
    object(&[], CValue::Obj(properties))
}

fn result() -> CValue {
    let entry = object(
        &["seq", "entry", "command", "outcome", "events_compared"],
        obj([
            ("seq", number("Sequence of the entry.")),
            ("entry", string("Hash of the entry.")),
            ("command", string("The command that was recorded.")),
            (
                "outcome",
                outcome(
                    "What the replay of this entry gave. IDENTICAL: consistent with the recorded inputs, bit by bit.",
                ),
            ),
            ("reason", string("Why the outcome is not IDENTICAL.")),
            ("events_compared", flag("The events were compared with the recorded ones, bit by bit.")),
            ("events_differ", flag("The compared events differ.")),
            (
                "ids_from_events",
                number(
                    "Only for an entry of an older version that kept no inputs: how many new IDs were taken from its \
                     events. Everything else was calculated again.",
                ),
            ),
        ]),
    );
    let other = || {
        object(
            &["seq", "kind"],
            obj([("seq", number("Sequence of the entry.")), ("kind", string("Kind of the entry, or its command."))]),
        )
    };
    let digests = |what: &str| {
        object(
            &["recorded", "used"],
            obj([
                (
                    "recorded",
                    list(&format!("Every {what} manifest digest in the replayed entries."), string("Digest.")),
                ),
                ("used", string(&format!("The {what} manifest digest of this program."))),
            ]),
        )
    };
    let mut kernel = digests("kernel");
    if let CValue::Obj(k) = &mut kernel {
        if let Some(CValue::Obj(p)) = k.get_mut("properties") {
            p.insert(
                "attested".to_string(),
                flag("Recording and replay ran under one released kernel. False for every unreleased build."),
            );
            p.insert(
                "development".to_string(),
                list("Those of the recorded and used kernels that were not released, if any.", string("Digest.")),
            );
            p.insert("note".to_string(), string("That a kernel was not released, and what that means."));
        }
        k.insert("required".to_string(), strs(&["attested", "recorded", "used"]));
    }
    object(
        &[
            "schema",
            "mode",
            "branch",
            "head",
            "from_seq",
            "to_seq",
            "registry",
            "kernel",
            "program",
            "profile",
            "signature",
            "trusted_head",
            "journal",
            "does_not_show",
            "summary",
            "recorded_by",
            "aggregate",
            "cancelled",
            "entries",
            "skipped",
            "no_change",
            "checked",
            "projects",
            "other_branches",
            "counts",
        ],
        obj([
            ("schema", obj([("type", text("string")), ("enum", strs(&[REPORT_SCHEMA]))])),
            ("mode", obj([("type", text("string")), ("enum", strs(&["exact", "verify"]))])),
            ("branch", string("The branch.")),
            ("head", string("Hash of the last entry of the branch that the replay reached.")),
            ("from_seq", number("First sequence of the span.")),
            ("to_seq", number("Last sequence of the span.")),
            ("registry", digests("registry")),
            ("kernel", kernel),
            (
                "program",
                object(
                    &["recorded", "used"],
                    obj([
                        (
                            "recorded",
                            list(
                                "The version of the program in every session in which an entry of the span was \
                                 recorded, as its header names it.",
                                string("Version."),
                            ),
                        ),
                        ("used", string("The version of this program.")),
                        ("note", string("That another version recorded entries, and what that means.")),
                    ]),
                ),
            ),
            (
                "profile",
                object(
                    &["recorded"],
                    obj([
                        (
                            "recorded",
                            list(
                                "The profile of every session in which an entry of the span was recorded, if its \
                                 header names one. An empty list says that none was recorded, not that there was none.",
                                string("Digest."),
                            ),
                        ),
                        ("used", string("The profile under which this program runs, if it knows.")),
                        ("note", string("That a recorded profile is not the one in use.")),
                    ]),
                ),
            ),
            (
                "signature",
                status(
                    &["not_checked", "valid", "invalid", "none"],
                    "Whether a signature over the head of the journal was checked, and with what result. Without \
                     one, whoever can write the project can also have made up what was recorded.",
                ),
            ),
            (
                "trusted_head",
                status(
                    &["not_checked", "same", "other"],
                    "Whether the head is the one that the reader has from another source and trusts.",
                ),
            ),
            (
                "journal",
                object(
                    &["state"],
                    obj([
                        (
                            "state",
                            status(
                                &["sound", "damaged", "not_checked"],
                                "Whether the whole journal is sound up to its last entry: its chain, every payload, \
                                 blob and checkpoint. The outcome is only IDENTICAL if it is.",
                            ),
                        ),
                        ("reason", string("What is damaged first, or why it was not checked.")),
                        ("seq", number("Sequence of the first damaged entry.")),
                        ("entries", number("Entries that were checked.")),
                        ("last_checkpoint", number("Sequence of the last checkpoint.")),
                        (
                            "after_checkpoint",
                            number(
                                "Entries after the last checkpoint. Nothing in the project tells whether others \
                                 followed and were removed.",
                            ),
                        ),
                    ]),
                ),
            ),
            (
                "summary",
                string("The outcome in words, the worst first, with the number of the entries that were not checked."),
            ),
            ("does_not_show", list("What the outcome does not show.", string("One sentence or two."))),
            (
                "recorded_by",
                object(
                    &["kinds"],
                    obj([
                        ("kinds", list("The kinds of principal that the entries name. Not checked.", string("Kind."))),
                        ("note", string("What that means for the outcome, if a person is among them.")),
                    ]),
                ),
            ),
            (
                "aggregate",
                outcome(
                    "IDENTICAL only if the whole journal is sound and every entry of the span was visited, carried \
                     out again and came out the same. DIVERGENT if sound inputs gave another result. NOT_REPLAYABLE \
                     in every other case.",
                ),
            ),
            (
                "reason",
                string("Why the aggregate is NOT_REPLAYABLE, if nothing in the lists says it."),
            ),
            ("cancelled", flag("The replay was cancelled, so later entries are missing.")),
            ("first_divergence", number("Sequence of the first DIVERGENT entry.")),
            (
                "os_network_denial",
                flag(
                    "In mode verify: the process that replayed had no network interface but the loopback. False if \
                     that is not known.",
                ),
            ),
            ("entries", list("One item for each entry that changes the project.", entry)),
            (
                "skipped",
                list(
                    "Entries with a change that nothing here can replay. With one, the aggregate is no match.",
                    other(),
                ),
            ),
            (
                "other_branches",
                list(
                    "Entries of the span on other branches. This replay did not visit them.",
                    object(
                        &["seq", "branch", "kind"],
                        obj([
                            ("seq", number("Sequence of the entry.")),
                            ("branch", string("Its branch.")),
                            ("kind", string("Kind of the entry.")),
                        ]),
                    ),
                ),
            ),
            (
                "counts",
                object(
                    &["identical", "divergent", "not_replayable", "checked", "skipped", "other_branches"],
                    obj([
                        ("identical", number("Entries that came out the same.")),
                        ("divergent", number("Entries that came out different.")),
                        ("not_replayable", number("Entries that could not be carried out again.")),
                        ("checked", number("Entries in the list checked.")),
                        ("skipped", number("Entries in the list skipped.")),
                        ("other_branches", number("Entries in the list other_branches.")),
                    ]),
                ),
            ),
            (
                "checked",
                list(
                    "Entries that made this project or a copy of it. Nothing runs them again: their parameters, their \
                     record and the project they name were compared with what the project holds, and agree.",
                    other(),
                ),
            ),
            (
                "projects",
                list(
                    "The projects that the journal comes from, this one last: more than one if it is a copy. It \
                     ends where the check of the journal stopped.",
                    object(
                        &["from_seq", "project"],
                        obj([
                            ("from_seq", number("The first entry that was recorded in the project.")),
                            ("project", string("ID of the project.")),
                        ]),
                    ),
                ),
            ),
            (
                "no_change",
                list("Entries without a change: the header of a session, and an entry that claims the confirmation of a person.", other()),
            ),
        ]),
    )
}

/// The two definitions.
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    let exact = "Runs every recorded change of a branch again, with its recorded inputs and from the state it started \
                 from, and compares the whole entry bit by bit with the recording. Writes nothing. An entry that \
                 cannot be replayed is reported as NOT_REPLAYABLE, never as a match.";
    let verify =
        "Replays a branch like journal.replay_exact, in a process of its own that only reads the project and, \
                  where the system allows it, has no network. For a project that somebody else sent. It checks the \
                  calculation, not who made the entries nor that anybody approved them.";
    Ok(vec![
        definition(REPLAY_EXACT, "Replay journal exactly", exact, params(false))?,
        definition(REPLAY_VERIFY, "Verify journal by replay", verify, with_example(params(true)))?,
    ])
}

/// `examples` of a parameter schema, which `--help` shows.
fn with_example(schema: CValue) -> CValue {
    let CValue::Obj(mut o) = schema else { return schema };
    o.insert("examples".to_string(), CValue::Arr(vec![obj([("branch", text("main"))])]));
    CValue::Obj(o)
}

fn definition(id: &str, title: &str, description: &str, params: CValue) -> Result<CommandDef, DefError> {
    let def = obj([
        ("id", text(id)),
        ("major", CValue::Num(1.0)),
        ("title", text(title)),
        ("description", text(description)),
        ("params_schema", params),
        ("result_schema", result()),
        ("side_effect", text("R1")),
        ("mcp_projection", text("exposed")),
        ("determinism", text("D0")),
        ("idempotency", text("natural")),
        ("fs_effect", text("none")),
        ("undo", text("not_undoable")),
        ("preconditions", CValue::Arr(Vec::new())),
        ("effects", CValue::Arr(Vec::new())),
        ("algorithms", CValue::Arr(Vec::new())),
        ("exposure", strs(&["cli", "mcp"])),
        ("lifecycle", obj([("state", text("active")), ("since", text("2026-12-22"))])),
        ("human_only", CValue::Bool(false)),
        ("network", text("none")),
        ("web", text("unavailable")),
        ("web_note", text("Needs the project's own storage: desktop and server only.")),
        ("cli_bare", CValue::Bool(false)),
    ]);
    CommandDef::from_value(def)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// REQ-027: the worst first, and nothing that was not seen: a journal that could not be read to its end is not
    /// called damaged (REQ-022).
    #[test]
    fn the_summary_says_the_worst_first_and_no_more_than_is_known() {
        let sound = Outcomes { checked: true, identical: 13, ..Outcomes::default() };
        assert_eq!(summary(&Outcomes { whole: true, ..sound }), "13 entries came out the same (IDENTICAL).");
        assert_eq!(
            summary(&Outcomes { not_replayable: 1, ..sound }),
            "This program cannot repeat 1 entry; its values were not checked (NOT_REPLAYABLE). 13 entries came out the \
             same (IDENTICAL)."
        );
        let worst = summary(&Outcomes { divergent: 2, not_replayable: 6, damaged: true, ..sound });
        assert!(
            worst.starts_with("2 entries came out differently (DIVERGENT). This program cannot repeat 6"),
            "{worst}"
        );
        assert!(worst.contains("The journal is damaged."), "{worst}");
        let newer = summary(&Outcomes { skipped: 1, ..Outcomes::default() });
        assert!(newer.starts_with("1 entry with a change was skipped or not reached, and not checked."), "{newer}");
        assert!(newer.contains("not checked to its end") && !newer.contains("damage"), "{newer}");
        assert!(summary(&sound).starts_with("Not everything was checked"), "{}", summary(&sound));
        assert!(summary(&Outcomes { other_head: true, ..sound }).starts_with("The last entry is not the one"));
        let agents = Outcomes { divergent: 1, other_branches: 40, ..sound };
        assert!(summary(&agents).contains("40 entries on other branches were not checked."), "{}", summary(&agents));
        let begun = Outcomes { checked: true, made_a_project: 1, ..Outcomes::default() };
        assert_eq!(
            summary(&begun),
            "There is no change that could be carried out again. The entry that made the project agrees with it."
        );
        assert!(summary(&Outcomes { part: true, whole: true, ..sound }).contains("Only a part of the journal"));
    }
}
