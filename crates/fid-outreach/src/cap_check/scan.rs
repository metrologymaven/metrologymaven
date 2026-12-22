//! Forward-only scans over bounded UTF-8 page sources. Keep attribute offsets and
//! quoting information, which would be lost if we built a DOM first.

/// The text that must accompany a planned capability in the handbook.
const PLANNED_LABEL: &str = "Not yet available in this release.";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Tag {
    /// A well-formed claim that the capability is live.
    Live,
    /// A well-formed `cap-planned` comment; `labelled` when its paragraph carries the label.
    Planned {
        labelled: bool,
    },
    Malformed,
}

type Visit<'a> = dyn FnMut(usize, &str, Tag) -> Result<(), String> + 'a;

fn live(well_formed: bool) -> Tag {
    if well_formed {
        Tag::Live
    } else {
        Tag::Malformed
    }
}

/// Whether the label follows before the next blank line.
fn labelled(after: &str) -> bool {
    let mut lines = after.lines();
    lines.next().is_some_and(|l| l.contains(PLANNED_LABEL))
        || lines.take_while(|l| !l.trim().is_empty()).any(|l| l.contains(PLANNED_LABEL))
}

pub(super) fn markdown(src: &str, visit: &mut Visit<'_>) -> Result<(), String> {
    // Each opener starts a new candidate. An example or an unclosed comment
    // cannot swallow the following claim. Each byte is scanned at most twice.
    const OPEN: &str = "<!--";
    let mut chunks = src.split(OPEN);
    let mut next = chunks.next().map_or(0, str::len);
    for chunk in chunks {
        let offset = next;
        next += OPEN.len() + chunk.len();
        let (body, closed) = chunk.split_once("-->").map_or((chunk, false), |(body, _)| (body, true));
        let body = body.trim();
        let Some(name) = body.get(..3).filter(|s| s.eq_ignore_ascii_case("cap")) else { continue };
        let tail = body.strip_prefix(name).unwrap_or_default();
        if let Some(id) = tail.strip_prefix("-planned:") {
            let after = src.get(next - chunk.len() + chunk.find("-->").map_or(chunk.len(), |at| at + 3)..);
            let whole = closed && name == "cap" && !body.contains('\n');
            let tag = Tag::Planned { labelled: labelled(after.unwrap_or_default()) };
            visit(offset, id.trim(), if whole { tag } else { Tag::Malformed })?;
            continue;
        }
        if tail.starts_with(|c: char| c.is_ascii_alphanumeric()) {
            continue; // e.g. "caption"
        }
        let value = tail.trim_start();
        let id = value.strip_prefix(':').unwrap_or(value).trim();
        visit(offset, id, live(closed && name == "cap" && tail.starts_with(':') && !body.contains('\n')))?;
    }
    Ok(())
}

fn take_until(s: &str, stop: impl Fn(char) -> bool) -> (&str, &str) {
    s.split_at(s.find(stop).unwrap_or(s.len()))
}

fn value(rest: &str) -> (&str, &str, bool) {
    let Some(after) = rest.strip_prefix('=') else { return ("", rest, false) };
    let after = after.trim_ascii_start();
    if let Some(q @ ('\'' | '"')) = after.chars().next() {
        let inner = after.strip_prefix(q).unwrap_or_default();
        return match inner.split_once(q) {
            Some((v, tail)) => (v, tail, tail.starts_with(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>')),
            None => (inner, "", false),
        };
    }
    let (v, tail) = take_until(after, |c| c.is_ascii_whitespace() || c == '>');
    (v, tail, false)
}

fn attributes<'a>(size: usize, mut rest: &'a str, visit: &mut Visit<'_>) -> Result<&'a str, String> {
    let mut pending = None;
    loop {
        rest = rest.trim_ascii_start();
        if rest.is_empty() || rest.starts_with('>') {
            if let Some((offset, id, quoted)) = pending {
                visit(offset, id, live(quoted && !rest.is_empty()))?;
            }
            return Ok(rest.strip_prefix('>').unwrap_or_default());
        }
        if let Some(tail) = rest.strip_prefix('/') {
            rest = tail;
            continue;
        }
        let offset = size - rest.len();
        let (key, tail) = take_until(rest, |c| c.is_ascii_whitespace() || matches!(c, '=' | '/' | '>'));
        let (v, tail, quoted) = value(tail.trim_ascii_start());
        if key.eq_ignore_ascii_case("data-cap") {
            if pending.is_some() {
                visit(offset, v, Tag::Malformed)?; // Ambiguous duplicate attribute.
            } else {
                pending = Some((offset, v, quoted));
            }
        }
        rest = tail;
    }
}

pub(super) fn html(src: &str, visit: &mut Visit<'_>) -> Result<(), String> {
    let mut rest = src;
    let mut raw: Option<&str> = None;
    while let Some((_, after)) = rest.split_once('<') {
        rest = after;
        if let Some(tag) = raw {
            if let Some(end) = after.strip_prefix('/') {
                let (name, _) = take_until(end, |c| c.is_ascii_whitespace() || matches!(c, '/' | '>'));
                if name.eq_ignore_ascii_case(tag) {
                    raw = None;
                }
            }
            continue;
        }
        if let Some(body) = after.strip_prefix("!--") {
            rest = body.split_once("-->").map_or("", |(_, tail)| tail);
            continue;
        }
        if !after.starts_with(|c: char| c.is_ascii_alphabetic()) {
            continue;
        }
        let (tag, tail) = take_until(after, |c| c.is_ascii_whitespace() || c == '>' || c == '/');
        rest = attributes(src.len(), tail, visit)?;
        raw = ["script", "style", "textarea", "title"].into_iter().find(|name| name.eq_ignore_ascii_case(tag));
    }
    Ok(())
}
