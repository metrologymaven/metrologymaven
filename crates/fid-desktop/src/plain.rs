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
    ("bytes of utf-8, no nul", "plain letters"),
    ("bytes of utf-8 (maxlength counts characters; the handler checks bytes)", "plain letters"),
    ("bytes of utf-8", "plain letters"),
    ("utf-8 bytes", "plain letters"),
    (
        "untrusted name, 0 to 256 characters, no control or bidi control, nfc (else validation/name). need not be unique",
        "a name of at most 256 characters. Others may have the same",
    ),
    ("(untrusted text)", ""),
    ("untrusted title", "title"),
    ("untrusted", "free"),
    ("(maxlength)", ""),
    ("null", "nothing"),
    ("major.minor.patch", "such as 1.4.0"),
    ("options schema", "options"),
    ("schemas", "rules"),
    ("schema", "rules"),
];

/// Words of the trade with a technical word in them, which stay.
const TRADE: &[&str] =
    &["principal axes", "principal axis", "principal curvature", "principal direction", "principal moment"];

/// The areas of the specification, with which its references begin.
const AREAS: &[&str] = &[
    "AGENT", "ALN", "AUTO", "CAL", "CMM", "CORE", "ECO", "ENT", "FLOW", "GDT", "GEO", "HAL", "I18N", "IND", "IO",
    "KRN", "LVM", "MIG", "OUTR", "PLAT", "QUAL", "RPT", "SCAN", "SURF", "TRUST", "UNC", "UX", "VIZ",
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

/// What the text begins with, in plain words, and how many bytes that takes. In a `refusal` a word that could be a name
/// stays: one in capitals, or alone in a list.
fn word(before: &str, rest: &str, refusal: bool) -> Option<(&'static str, usize)> {
    let is_whole = |len: usize| {
        let (mut back, mut on) = (before.chars().rev(), rest.get(len..).unwrap_or_default().chars());
        // Signs at an end of the entry itself need no space beside them.
        let is_letter = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
        let starts = !is_letter(rest.chars().next()) || !joins(back.next(), back.next());
        starts && (!is_letter(rest.get(..len).and_then(|r| r.chars().last())) || !joins(on.next(), on.next()))
    };
    let lone = |len: usize| {
        let ends = |c: Option<char>| c.is_none_or(|c| ",;:.".contains(c));
        ends(before.trim_end().chars().last()) && ends(rest.get(len..).unwrap_or_default().trim_start().chars().next())
    };
    // An acronym is always written in the same way; nobody calls a part so.
    let is_written = |w: &str, r: &str| r == w || (["uuid", "uuids", "uuidv7", "sha-256"].contains(&w));
    let says = |w: &str| {
        rest.get(..w.len()).is_some_and(|r| r.eq_ignore_ascii_case(w) && (!refusal || is_written(w, r)))
            && is_whole(w.len())
            && !(refusal && lone(w.len()))
    };
    let of_class = |len: usize| rest.get(len..).is_some_and(|r| r.starts_with(" command") || r.starts_with(" call"));
    let class =
        CLASSES.iter().find(|(w, _)| rest.starts_with(w) && is_whole(w.len()) && (!refusal || of_class(w.len())));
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
    let node = token.split('.').count() > 1
        && token.split('.').all(letters)
        && token.split('.').next().is_some_and(|area| AREAS.contains(&area));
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

/// Where names and files stand in a refusal. It often has them without quotes, and a name can be any word.
fn names_in(text: &str, names: &[String]) -> Vec<std::ops::Range<usize>> {
    let mut out = Vec::new();
    for name in names.iter().filter(|n| !n.is_empty()) {
        out.extend(text.match_indices(name.as_str()).map(|(at, _)| at..at + name.len()));
    }
    // A handle can have spaces, so it goes on to the next sign that ends a part of the sentence.
    let ends = [": ", "; ", ", "];
    let part_end = |from: usize| {
        let rest = text.get(from..).unwrap_or_default();
        ends.iter().filter_map(|e| rest.find(e)).min().map_or(text.len(), |n| from + n)
    };
    for sign in ["root:", "/", "\\"] {
        out.extend(text.match_indices(sign).map(|(at, _)| at..part_end(at)));
    }
    // So can the name of a file: all before its ending can belong to it.
    let mut start = 0;
    while start < text.len() {
        let end = part_end(start);
        let part = text.get(start..end).unwrap_or_default();
        let is_ending = |e: &str| (1..=5).contains(&e.len()) && e.chars().all(char::is_alphanumeric);
        let mut words = part
            .split_whitespace()
            .map(|w| w.trim_start_matches(['(', '"', '`', '\'']).trim_end_matches(['.', '"', '`', '\'', ')']));
        let file = words.rfind(|w| w.rsplit_once('.').is_some_and(|(n, e)| !n.is_empty() && is_ending(e)));
        if let Some(at) = file.filter(|w| reference("", w).is_none()).and_then(|w| part.rfind(w).map(|at| at + w.len()))
        {
            out.push(start..start + at);
        }
        start = end + 2;
    }
    out
}

/// A refusal in plain words. Names of the person stay as they are, wherever one can be recognised; where that is not
/// certain, so does the word.
pub(crate) fn refusal(text: &str, names: &[String], title: &dyn Fn(&str) -> Option<String>) -> String {
    said(text, title, Some(&names_in(text, names)))
}

/// What a command says about itself, in plain words. What stands in quotes is an entry and stays as it is. `title`
/// gives the name of a command.
pub(crate) fn plain(text: &str, title: &dyn Fn(&str) -> Option<String>) -> String {
    said(text, title, None)
}

fn said(text: &str, title: &dyn Fn(&str) -> Option<String>, names: Option<&[std::ops::Range<usize>]>) -> String {
    let mut out = String::with_capacity(text.len());
    let (mut at, mut quote) = (0, None);
    while let Some(c) = text.get(at..).and_then(|r| r.chars().next()) {
        let (before, rest) = text.split_at(at);
        let name_end = names.iter().flat_map(|all| all.iter()).filter(|r| r.contains(&at)).map(|r| r.end).max();
        if let Some(name) = name_end.and_then(|end| text.get(at..end)).filter(|_| quote.is_none()) {
            out.push_str(name);
            at += name.len();
            continue;
        }
        if let Some(w) = TRADE.iter().find(|w| rest.starts_with(**w)) {
            out.push_str(w);
            at += w.len();
            continue;
        }
        if quote.is_none() {
            if let Some((plain, len)) = word(before, rest, names.is_some()) {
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
            let told = |len: &usize| {
                names.is_none() || before.ends_with('(') || rest.get(..*len).is_some_and(|r| r.split('.').count() > 2)
            };
            if let Some(len) = reference(before, rest).filter(told) {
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
            None if c == '\''
                && !before.ends_with(char::is_alphanumeric)
                && rest.get(1..).is_some_and(|r| r.contains(c)) =>
            {
                quote = Some(c)
            }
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
            ("Along the principal axes of ISO.GPS", "Along the principal axes of ISO.GPS"),
            ("the principal directions and principal curvatures", "the principal directions and principal curvatures"),
            ("the principal moments", "the principal moments"),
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
            assert_eq!(refusal(text, &[], &|_| None), text);
        }
        // Most refusals have names without quotes, with spaces, and written in any way.
        let names = ["stage one".to_string(), "flange digest".to_string()];
        let same = [
            "no definition RPS.MAIN; saved: Stage, W1, DATUM.AB",
            "no definition a; saved: stage, payload, commit",
            "root:work/BLOCK V2.STL is not the file",
            "root:work/commit stage 2/BLOCK.STL: not found",
            "cannot read Flange Stage 2.3mf",
            "cannot read flange stage 2.3mf",
            "the element stage one is not there",
            "flange digest: it has no value",
            "Stage 2 is not there",
            "D-108 has no scan",
            "ISO.GPS is no standard of this version",
            "the part W3 has no scan",
            "the principal axes are not known",
            "'digest of stage' is taken",
        ];
        for text in same {
            assert_eq!(refusal(text, &names, &|_| None), text);
        }
        for (from, to) in [
            ("the active stage has no value (IO.REG.PROV)", "the active process step has no value"),
            ("block.3mf: the payload is too large", "block.3mf: the content is too large"),
            ("a W3 command is not allowed here", "a far-reaching command is not allowed here"),
            ("the UUID is not known", "the ID is not known"),
        ] {
            assert_eq!(refusal(from, &names, &|_| None), to);
        }
    }
}
