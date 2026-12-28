//! Forward-only scans over bounded UTF-8 page sources. Keep attribute offsets and
//! quoting information, which would be lost if we built a DOM first.

type Visit<'a> = dyn FnMut(usize, &str, bool) -> Result<(), String> + 'a;

pub(super) fn markdown(src: &str, book: bool, visit: &mut Visit<'_>) -> Result<(), String> {
    // Each opener starts a new candidate. An example or an unclosed comment
    // cannot swallow the following claim. Each byte is scanned at most twice.
    const OPEN: &str = "<!--";
    let mut chunks = src.split(OPEN);
    let mut next = chunks.next().map_or(0, str::len);
    for chunk in chunks {
        let offset = next;
        next += OPEN.len() + chunk.len();
        let (body, closed) = chunk.split_once("-->").map_or((chunk, false), |(body, _)| (body, true));
        // Preserve line breaks that trim() would otherwise discard. The book
        // label pass works line by line, so it cannot see an opener on a prior line.
        let single_line = !body.contains(['\r', '\n']);
        let leading = body.strip_suffix(body.trim_start()).unwrap_or_default();
        let body = body.trim();
        if let Some(id) = body.strip_prefix("cap-planned:").filter(|_| book) {
            if leading.contains(['\r', '\n']) {
                visit(offset, id.trim(), false)?;
            }
            continue;
        }
        let Some(name) = body.get(..3).filter(|s| s.eq_ignore_ascii_case("cap")) else { continue };
        let tail = body.strip_prefix(name).unwrap_or_default();
        if tail.starts_with(|c: char| c.is_ascii_alphanumeric()) {
            continue; // e.g. "caption"
        }
        let value = tail.trim_start();
        let id = value.strip_prefix(':').unwrap_or(value).trim();
        visit(offset, id, closed && name == "cap" && tail.starts_with(':') && single_line)?;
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
                visit(offset, id, quoted && !rest.is_empty())?;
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
                visit(offset, v, false)?; // Ambiguous duplicate attribute.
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
    // Track namespace transitions rather than treating every title as HTML
    // RCDATA. In particular a self-closing SVG title cannot consume the page.
    let mut contexts: Vec<(&str, bool)> = Vec::new();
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
        let foreign = contexts.last().is_some_and(|(_, foreign)| *foreign);
        if foreign {
            if let Some(cdata) = after.strip_prefix("![CDATA[") {
                rest = cdata.split_once("]]>").map_or("", |(_, tail)| tail);
                continue;
            }
        }
        if let Some(end) = after.strip_prefix('/') {
            let (tag, _) = take_until(end, |c| c.is_ascii_whitespace() || matches!(c, '/' | '>'));
            if contexts.last().is_some_and(|(name, _)| tag.eq_ignore_ascii_case(name)) {
                contexts.pop();
            }
            continue;
        }
        if !after.starts_with(|c: char| c.is_ascii_alphabetic()) {
            continue;
        }
        let (tag, tail) = take_until(after, |c| c.is_ascii_whitespace() || c == '>' || c == '/');
        rest = attributes(src.len(), tail, visit)?;
        let starts_foreign = tag.eq_ignore_ascii_case("svg") || tag.eq_ignore_ascii_case("math");
        let integration = foreign
            && ["foreignObject", "desc", "title", "mi", "mo", "mn", "ms", "mtext"]
                .iter()
                .any(|name| name.eq_ignore_ascii_case(tag));
        if starts_foreign || integration {
            if tail.get(..tail.len().saturating_sub(rest.len())).is_none_or(|tag_end| !tag_end.ends_with("/>")) {
                if contexts.len() >= 64 {
                    return Err("HTML namespace nesting too deep".into());
                }
                contexts.push((tag, starts_foreign));
            }
        } else if !foreign {
            raw = ["script", "style", "textarea", "title"].into_iter().find(|name| name.eq_ignore_ascii_case(tag));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn book_opener_on_a_prior_line_cannot_hide_a_planned_claim() -> Result<(), String> {
        let mut findings = Vec::new();
        let src = "<!--\ncap-planned: XX.YY.99 -->\n<!-- cap: XX.YY.98\n-->\n<!-- cap-planned: XX.YY.97 -->";
        markdown(src, true, &mut |_, id, ok| {
            findings.push((id.to_owned(), ok));
            Ok(())
        })?;
        assert_eq!(findings, [("XX.YY.99".to_owned(), false), ("XX.YY.98".to_owned(), false)]);
        Ok(())
    }
}
