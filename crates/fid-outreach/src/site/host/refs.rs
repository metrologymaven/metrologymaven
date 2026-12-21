//! Extract URL tokens while skipping comments, escaped strings and data URLs.
use super::Result;
use crate::qa::a11y::html;
use std::collections::BTreeSet;

fn srcset(mut text: &str, out: &mut BTreeSet<String>) {
    while !text.is_empty() {
        text = text.trim_start_matches(|c: char| c == ',' || c.is_ascii_whitespace());
        let end = text.find(char::is_whitespace).unwrap_or(text.len());
        let (url, tail) = text.split_at(end);
        if !url.is_empty() {
            out.insert(url.trim_end_matches(',').into());
        }
        // A comma in an unbroken URL (in particular a data URI) is part of it.
        text = if url.ends_with(',') { tail } else { tail.split_once(',').map(|(_, s)| s).unwrap_or("") };
    }
}
fn quoted(text: &str, delimiter: char) -> (String, &str) {
    let mut value = String::new();
    let mut it = text.char_indices();
    while let Some((i, c)) = it.next() {
        if c == delimiter {
            return (value, &text[i + c.len_utf8()..]);
        }
        if c == '\\' {
            if let Some((_, escaped)) = it.next() {
                value.push(escaped);
            }
        } else {
            value.push(c);
        }
    }
    (value, "")
}
fn trim(mut s: &str) -> &str {
    loop {
        s = s.trim_start();
        if let Some(comment) = s.strip_prefix("/*") {
            s = comment.split_once("*/").map(|(_, v)| v).unwrap_or("");
        } else {
            return s;
        }
    }
}
fn css(mut s: &str, out: &mut BTreeSet<String>) {
    loop {
        s = trim(s);
        let Some(c) = s.chars().next() else { break };
        if c == '\'' || c == '"' {
            s = quoted(&s[1..], c).1;
            continue;
        }
        let n = s.bytes().take_while(|b| b.is_ascii_alphanumeric() || b"@_-".contains(b)).count();
        if n == 0 {
            s = &s[c.len_utf8()..];
            continue;
        }
        let (name, rest) = s.split_at(n);
        s = trim(rest);
        let is_url = name.eq_ignore_ascii_case("url") && s.starts_with('(');
        if is_url {
            s = trim(&s[1..]);
        } else if !name.eq_ignore_ascii_case("@import") {
            continue;
        }
        match s.chars().next() {
            Some(d @ ('\'' | '"')) => {
                let (value, next) = quoted(&s[1..], d);
                out.insert(value);
                s = next;
            }
            Some(_) if is_url => {
                let (value, next) = quoted(s, ')');
                out.insert(value.trim().into());
                s = next;
            }
            _ => {}
        }
    }
}
pub(super) fn collect(text: &str, style: bool) -> Result<BTreeSet<String>> {
    let mut out = BTreeSet::new();
    if style {
        css(text, &mut out);
    } else {
        let page = html::parse(text)?;
        for (id, el) in page.elements() {
            for (key, v) in &el.attrs {
                match key.as_str() {
                    "href" | "src" => {
                        out.insert(v.clone());
                    }
                    "srcset" => srcset(v, &mut out),
                    "style" => css(v, &mut out),
                    _ => {}
                }
            }
            if el.name == "style" {
                css(&page.text_content(id), &mut out);
            }
        }
    }
    Ok(out)
}
