//! Plain words for what the commands say about themselves (REQ-VIZ.SHELL.DOCK.WINDOW-053). Their names,
//! entries and refusals are written for programs too. The window shows them in the words of the person who
//! measures; the original stays in the hint under the pointer, so that it can be found again.
use fid_shell::palette::{FieldKind, FormFieldSpec};
use std::collections::BTreeMap;

/// Technical words and what the window says for them, longer ones first where one is part of the other.
/// Each is matched as a whole word, whatever its capitals. The list grows with what people stumble over.
pub const WORDS: &[(&str, &str)] = &[
    ("dry run", "check without changes"),
    ("dry-run", "check without changes"),
    ("commit nothing", "save nothing"),
    ("uncommitted", "not saved"),
    ("committed", "saved"),
    ("committing", "saving"),
    ("commits", "saves"),
    ("commit", "save"),
    ("checkpointed", "written to the drive"),
    ("checkpoints", "saved states"),
    ("checkpoint", "saved state"),
    ("stage id", "ID of the process step"),
    ("stages", "process steps"),
    ("stage", "process step"),
    ("staged", "prepared"),
    ("divergence window", "steps for the worse before it gives up"),
    ("degrees of freedom", "directions"),
    ("dof locks", "directions held fixed"),
    ("dof", "directions"),
    ("(uuidv7)", ""),
    ("(uuids)", ""),
    ("(uuid)", ""),
    ("a lowercase uuidv7", "written in small letters"),
    ("a uuidv7", "an ID"),
    ("a uuid", "an ID"),
    ("uuidv7", "ID"),
    ("uuids", "IDs"),
    ("uuid", "ID"),
    ("payload", "content"),
    ("canonical", "stored"),
    ("sha-256 digests", "fingerprints"),
    ("sha-256 digest", "fingerprint"),
    ("sha-256", "fingerprint"),
    ("digests", "fingerprints"),
    ("digest", "fingerprint"),
    ("chain of custody", "record of who had it"),
    ("custody", "record of who had it"),
    ("script principal", "program"),
    ("principal kind", "kind of author"),
    ("principals", "authors"),
    ("principal", "author"),
    ("a root:// handle in an import root (a human may give a raw path)", "a file in an approved folder"),
    ("a root:// handle in an export root (a human may give a raw path)", "a file in an approved folder"),
    ("approved import-root file handle", "file in an approved folder"),
    ("approved import-root handle", "file in an approved folder"),
    ("an approved import root handle", "a file in an approved folder"),
    ("import-root handle", "file in an approved folder"),
    ("import handle", "file in an approved folder"),
    ("read-root handle", "file in an approved folder"),
    ("folder handle", "folder"),
    ("file handle", "file"),
    ("handles", "names"),
    ("handle", "name"),
    ("(root://<id>/<rel>)", ""),
    (", as root://<root-id>", ""),
    ("side effect", "what it changes"),
    ("manifests", "tables of contents"),
    ("manifest", "table of contents"),
    ("null", "nothing"),
    ("options schema", "options"),
    ("schemas", "rules"),
    ("schema", "rules"),
];

/// The classes of side effects, which only stand in capitals.
const CLASSES: &[(&str, &str)] = &[
    ("R0", "reading"),
    ("R1", "reading"),
    ("W0", "changing"),
    ("W1", "changing"),
    ("W2", "changing"),
    ("W3", "far-reaching"),
];

/// Whether what stands beside a word makes it a part of something longer, such as a name or a path.
fn joins(c: Option<char>, beyond: Option<char>) -> bool {
    match c {
        Some('_' | '-' | '/' | '\\' | '@') => true,
        Some('.' | ':') => beyond.is_some_and(char::is_alphanumeric),
        Some(c) => c.is_alphanumeric(),
        None => false,
    }
}

/// The name of an entry that a refusal points to, such as `"/max_distance"`, and its length.
fn pointer(rest: &str) -> Option<(String, usize)> {
    let name = rest.strip_prefix("\"/")?.split('"').next()?;
    let is_name = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || ['_', '/'].contains(&c);
    let whole = name.chars().all(is_name) && rest.get(name.len() + 2..).is_some_and(|r| r.starts_with('"'));
    (whole && !name.is_empty()).then(|| (plain(&name.replace('_', " "), &|_| None), name.len() + 3))
}

/// What the text begins with, in plain words, and how many bytes that takes.
fn word(before: &str, rest: &str) -> Option<(&'static str, usize)> {
    let is_whole = |len: usize| {
        let (mut back, mut on) = (before.chars().rev(), rest.get(len..).unwrap_or_default().chars());
        // Signs at an end of the entry itself need no space beside them.
        let is_letter = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
        let starts = !is_letter(rest.chars().next()) || !joins(back.next(), back.next());
        starts && (!is_letter(rest.get(..len).and_then(|r| r.chars().last())) || !joins(on.next(), on.next()))
    };
    let says = |w: &str| rest.get(..w.len()).is_some_and(|r| r.eq_ignore_ascii_case(w)) && is_whole(w.len());
    let class = CLASSES.iter().find(|(w, _)| rest.starts_with(w) && is_whole(w.len()));
    let found = class.or_else(|| WORDS.iter().filter(|(w, _)| says(w)).max_by_key(|(w, _)| w.len()));
    found.map(|(w, plain)| (*plain, w.len()))
}

/// The length of a reference to the specification, such as `IO.REG.PROV`, `D-108` or `REQ-IO.REG-004`.
fn reference(before: &str, rest: &str) -> Option<usize> {
    if before.chars().last().is_some_and(|c| c.is_alphanumeric() || "_-./".contains(c)) {
        return None;
    }
    let is_part = |c: char| c.is_ascii_uppercase() || c.is_ascii_digit() || ['.', '-', '_'].contains(&c);
    let end = rest.find(|c| !is_part(c)).unwrap_or(rest.len());
    if rest.get(end..).is_some_and(|r| r.starts_with(char::is_alphanumeric)) {
        return None;
    }
    let token = rest.get(..end)?.trim_end_matches(['.', '-']);
    let numbered = token.strip_prefix("D-").is_some_and(|n| n.len() == 3 && n.bytes().all(|b| b.is_ascii_digit()));
    let letters = |part: &str| part.len() > 1 && part.starts_with(|c: char| c.is_ascii_uppercase());
    let node = token.contains('.') && token.split('.').all(letters);
    (numbered || node || token.starts_with("REQ-")).then_some(token.len())
}

/// The ID of a command at the start of the text, such as `program.list_runs@1`.
fn command(before: &str, rest: &str) -> Option<usize> {
    if joins(before.chars().last(), None) || rest.starts_with(|c: char| !c.is_ascii_lowercase()) {
        return None;
    }
    let (name, after) = rest.split_once('@')?;
    let is_name = |part: &str| {
        part.starts_with(|c: char| c.is_ascii_lowercase())
            && part.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    };
    let digits = after.bytes().take_while(u8::is_ascii_digit).count();
    (digits > 0 && name.contains('.') && name.split('.').all(is_name)).then_some(name.len() + 1 + digits)
}

/// The text in plain words. What stands in quotes is a name or an entry and stays as it is. `title` gives the
/// name of a command.
pub(crate) fn plain(text: &str, title: &dyn Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(text.len());
    let (mut at, mut quote) = (0, None);
    while let Some(c) = text.get(at..).and_then(|r| r.chars().next()) {
        let (before, rest) = text.split_at(at);
        if quote.is_none() {
            if let Some((plain, len)) = word(before, rest) {
                // "The digest" stays small, "Digest of" and "UUIDv7" at the start do not.
                let starts = out.trim_end().is_empty() || out.trim_end().ends_with(['.', ':']);
                let large = starts && c.is_uppercase();
                let mut letters = plain.chars();
                match letters.next().filter(|_| large) {
                    Some(first) => {
                        out.extend(first.to_uppercase());
                        out.push_str(letters.as_str());
                    }
                    None => out.push_str(plain),
                }
                at += len;
                continue;
            }
            if let Some((name, len)) = pointer(rest) {
                out.push_str(&format!("\"{name}\""));
                at += len;
                continue;
            }
            if let Some(len) = reference(before, rest) {
                // Alone in brackets it says nothing to the reader; in a sentence something has to stand there.
                let alone = before.ends_with('(') && rest.get(len..).is_some_and(|r| r.starts_with(')'));
                out.push_str(if alone { "" } else { "the specification" });
                at += len;
                continue;
            }
            if let Some(len) = command(before, rest) {
                let alone = before.ends_with('(') && rest.get(len..).is_some_and(|r| r.starts_with(')'));
                match rest.get(..len).and_then(title) {
                    Some(name) => out.push_str(&format!("\"{name}\"")),
                    None if alone => {}
                    None => out.push_str("another command"),
                }
                at += len;
                continue;
            }
        }
        match quote {
            Some(end) if c == end => quote = None,
            None if ['`', '"'].contains(&c) && rest.get(1..).is_some_and(|r| r.contains(c)) => quote = Some(c),
            _ => {}
        }
        out.push(c);
        at += c.len_utf8();
    }
    // What was left out leaves its brackets and its space.
    for (odd, even) in [
        ("()", ""),
        ("(, ", "("),
        ("  ", " "),
        (" a ID ", " an ID "),
        (" ,", ","),
        (" .", "."),
        (" ;", ";"),
        (" )", ")"),
    ] {
        while out.contains(odd) {
            out = out.replace(odd, even);
        }
    }
    out.trim().to_string()
}

/// Puts the entries of a form into plain words. Returns for each name that is shown what stood there.
pub(crate) fn form(
    root: &mut FormFieldSpec,
    title: &dyn Fn(&str) -> Option<String>,
    was: &mut BTreeMap<String, String>,
) {
    let mut open = vec![root];
    while let Some(field) = open.pop() {
        let label = plain(&field.fallback_label, title);
        let purpose = field.description.as_deref().map(|d| plain(d, title));
        if label != field.fallback_label || purpose != field.description {
            let original: Vec<&str> =
                [Some(field.fallback_label.as_str()), field.description.as_deref()].into_iter().flatten().collect();
            was.insert(label.clone(), original.join(": "));
        }
        (field.fallback_label, field.description) = (label, purpose);
        match &mut field.kind {
            FieldKind::Enum { labels, .. } => labels.iter_mut().for_each(|l| *l = plain(l, title)),
            FieldKind::Object { fields, additional_properties, pattern_properties, .. } => {
                open.extend(fields.iter_mut());
                open.extend(additional_properties.iter_mut().map(|f| &mut **f));
                open.extend(pattern_properties.iter_mut().map(|(_, f)| f));
            }
            FieldKind::Map { value_spec, .. } => open.push(value_spec),
            FieldKind::Array { item_spec, prefix_items, .. } => {
                open.extend(item_spec.iter_mut().map(|f| &mut **f));
                open.extend(prefix_items.iter_mut());
            }
            FieldKind::Nullable { inner } => open.push(inner),
            FieldKind::Union { variants, .. } => {
                for v in variants {
                    v.label = plain(&v.label, title);
                    open.push(&mut v.field);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn technical_words_become_plain_ones() {
        let title = |id: &str| (id == "program.list_runs@1").then(|| "List runs".to_string());
        for (from, to) in [
            ("Dry run", "Check without changes"),
            ("Read and report only; commit nothing.", "Read and report only; save nothing."),
            ("Expected digest", "Expected fingerprint"),
            ("Report ID (UUIDv7).", "Report ID."),
            ("omit it to get a new UUIDv7.", "omit it to get a new ID."),
            (
                "The length unit, when the file declares none (IO.REG.PROV).",
                "The length unit, when the file declares none.",
            ),
            ("As D-108 says.", "As the specification says."),
            (
                "The run: run_id in the answer of program.list_runs@1.",
                "The run: run_id in the answer of \"List runs\".",
            ),
            ("The rule (decide.list_rule@1).", "The rule."),
            ("checkpointed: true", "written to the drive: true"),
            ("DOF locks", "Directions held fixed"),
            ("the script principal may not", "the program may not"),
            ("A W3 command", "A far-reaching command"),
            ("pattern at \"/stage\": it does not match", "pattern at \"process step\": it does not match"),
            ("minimum at \"/max_distance\"", "minimum at \"max distance\""),
            ("Give a stage ID or label.", "Give an ID of the process step or label."),
            ("Ümlaut: stage", "Ümlaut: process step"),
        ] {
            assert_eq!(plain(from, &title), to, "{from}");
        }
    }

    /// Names, paths and entries of the person are not touched.
    #[test]
    fn names_stay_as_they_are() {
        let same = [
            "the element `Stage 2` is not there",
            "no file \"digest W3.stl\"",
            "root://scans/stage/commit.stl",
            "stage_2 and W3-bracket and commit.stl",
            "0.25 mm",
            "A. B. and U.S. units",
            "backstage",
            "STL",
        ];
        for text in same {
            assert_eq!(plain(text, &|_| None), text);
        }
    }
}
