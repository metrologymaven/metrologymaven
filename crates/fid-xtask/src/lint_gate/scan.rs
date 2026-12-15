//! Token scan of the lint gate: which denied constructs and which lint attributes the shipped
//! code of one file holds.
//!
//! Files are tokenised with proc-macro2 (the lexer under syn), so comments and string literals
//! are never mistaken for code and an attribute may span any number of lines. The scan does not
//! expand macros and does not know types; `unwrap()` and `expect()` calls are left to clippy. What
//! it cannot follow to the source, `include!` and most forms of `#[path]`, it reports. A plain
//! `#[path = ".."] mod name;` it gives to the caller, who knows which files are scanned.

use super::{lints_of, Code, Finding};
use proc_macro2::{Delimiter, TokenStream, TokenTree};
use std::path::{Path, PathBuf};

/// Attributes that lower a lint.
const LIFTS: [&str; 3] = ["allow", "expect", "warn"];
/// Macros that end the program, each denied by the clippy lint of the same name.
const MACROS: [&str; 4] = ["panic", "todo", "unimplemented", "unreachable"];

/// Attributes that rustc takes for `unsafe_code`.
const UNSAFE_ATTRIBUTES: [&str; 4] = ["allow_internal_unsafe", "export_name", "link_section", "no_mangle"];

/// What a finding says of a module whose file is not scanned.
pub(super) const UNFOLLOWED: &str = "a module behind `#[path]`: the scan does not follow it";

/// What [`scan`] found in one file.
#[derive(Debug, Default)]
pub struct Scan {
    pub findings: Vec<Finding>,
    /// Where the files of `#[cfg(test)] mod name;` are, without extension: `<dir>/name` stands
    /// for `<dir>/name.rs` and everything in `<dir>/name/`.
    pub test_modules: Vec<PathBuf>,
    /// The same for `mod name;` that is not test code. A library and a program of one package can
    /// declare the same file, one of them for its tests only.
    pub shipped_modules: Vec<PathBuf>,
    /// The files of `#[path = ".."] mod name;` that is not test code, with the line. The path may
    /// have `..` parts.
    pub linked: Vec<(PathBuf, usize)>,
}

/// Scans the source `text` of `file`, a path relative to the workspace. Text that is not Rust
/// tokens is a finding.
pub fn scan(file: &Path, text: &str) -> Scan {
    let mut s = Scanner { file, out: Scan::default() };
    match text.parse::<TokenStream>() {
        Ok(ts) => s.walk(ts, Some(&child_dir(file))),
        Err(e) => s.find(e.span().start().line, Code::Tool, "", "the file cannot be tokenised".into()),
    }
    // The spans of this file are no longer needed; without this the source of every file scanned
    // stays in memory.
    proc_macro2::extra::invalidate_current_thread_spans();
    s.out
}

/// The directory that holds the files of `mod name;` declared in `file`.
fn child_dir(file: &Path) -> PathBuf {
    let dir = file.parent().unwrap_or(Path::new(""));
    match file.file_stem().and_then(|s| s.to_str()) {
        Some("lib" | "main" | "mod" | "build") | None => dir.to_path_buf(),
        Some(stem) => dir.join(stem),
    }
}

/// The text of an identifier, without `r#`.
fn ident(t: &TokenTree) -> Option<String> {
    match t {
        TokenTree::Ident(i) => {
            let s = i.to_string();
            Some(s.strip_prefix("r#").map(str::to_string).unwrap_or(s))
        }
        _ => None,
    }
}

fn is_ident(t: Option<&TokenTree>, name: &str) -> bool {
    t.and_then(ident).as_deref() == Some(name)
}

fn is_punct(t: Option<&TokenTree>, c: char) -> bool {
    matches!(t, Some(TokenTree::Punct(p)) if p.as_char() == c)
}

fn group(t: Option<&TokenTree>, d: Delimiter) -> Option<TokenStream> {
    match t {
        Some(TokenTree::Group(g)) if g.delimiter() == d => Some(g.stream()),
        _ => None,
    }
}

fn tokens(ts: TokenStream) -> Vec<TokenTree> {
    ts.into_iter().collect()
}

/// Whether `t` is the keyword `name`: `r#unsafe` is a name.
fn is_keyword(t: Option<&TokenTree>, name: &str) -> bool {
    matches!(t, Some(TokenTree::Ident(i)) if i.to_string() == name)
}

/// Every token of `ts`, groups opened.
fn flatten(ts: TokenStream, out: &mut Vec<TokenTree>) {
    for t in ts {
        if let TokenTree::Group(g) = &t {
            flatten(g.stream(), out);
        } else {
            out.push(t);
        }
    }
}

/// The parts of `ts` between top-level commas.
fn by_comma(ts: TokenStream) -> Vec<Vec<TokenTree>> {
    tokens(ts).split(|t| is_punct(Some(t), ',')).filter(|p| !p.is_empty()).map(<[TokenTree]>::to_vec).collect()
}

/// Whether a `cfg` predicate holds only in tests: `test`, or `all(..)` with such a part. `any`
/// and `not` are never taken as test-only.
fn test_only(predicate: &[TokenTree]) -> bool {
    match predicate {
        [t] => is_ident(Some(t), "test"),
        [t, g] if is_ident(Some(t), "all") => {
            group(Some(g), Delimiter::Parenthesis).is_some_and(|g| by_comma(g).iter().any(|p| test_only(p)))
        }
        _ => false,
    }
}

/// Whether an attribute makes its item test code: `#[cfg(test)]` or `#[test]`.
fn marks_test(attr: &[TokenTree]) -> bool {
    match attr {
        [t] => is_ident(Some(t), "test"),
        [t, g] if is_ident(Some(t), "cfg") => {
            group(Some(g), Delimiter::Parenthesis).is_some_and(|g| test_only(&tokens(g)))
        }
        _ => false,
    }
}

/// The index after the item that starts at `toks[at]` (its attributes left out). An item ends
/// at its braces or at `;`, a value or an import only at `;`. Anything else (a field, a variant,
/// a match arm) ends at a comma too. Where this is wrong it ends too early, so code is checked
/// that need not be, never the other way round.
fn item_end(toks: &[TokenTree], at: usize) -> usize {
    let mut k = at;
    let mut braces = false;
    let mut item = false;
    // As written: `r#type` is a name and not a keyword.
    while let Some(TokenTree::Ident(word)) = toks.get(k) {
        let name_next = matches!(toks.get(k + 1), Some(TokenTree::Ident(_)));
        match word.to_string().as_str() {
            "pub" => {
                k += 1;
                if group(toks.get(k), Delimiter::Parenthesis).is_some() {
                    k += 1;
                }
                continue;
            }
            "const"
                if name_next && !["fn", "unsafe", "async", "extern"].iter().any(|w| is_ident(toks.get(k + 1), w)) =>
            {
                item = true;
            }
            "const" | "async" | "unsafe" | "default" => {
                k += 1;
                continue;
            }
            "extern" if !is_ident(toks.get(k + 1), "crate") => {
                k += if matches!(toks.get(k + 1), Some(TokenTree::Literal(_))) { 2 } else { 1 };
                braces = true;
                item = true;
                continue;
            }
            "static" | "let" | "use" | "type" | "extern" => item = true,
            "fn" | "mod" | "struct" | "enum" | "impl" | "trait" => {
                braces = true;
                item = true;
            }
            // No keywords: a field may have these names.
            w @ ("union" | "macro_rules") => {
                item = if w == "union" { name_next } else { is_punct(toks.get(k + 1), '!') };
                braces = item;
            }
            _ => {}
        }
        break;
    }
    for (i, t) in toks.iter().enumerate().skip(k) {
        let ends = is_punct(Some(t), ';')
            || (!item && is_punct(Some(t), ','))
            || ((braces || !item) && group(Some(t), Delimiter::Brace).is_some());
        if ends {
            return i + 1;
        }
    }
    toks.len()
}

/// The inner attributes that `toks` starts with, each without its brackets.
fn inner_attributes(toks: &[TokenTree]) -> Vec<Vec<TokenTree>> {
    toks.chunks(3)
        .map_while(|c| {
            let inner = is_punct(c.first(), '#') && is_punct(c.get(1), '!');
            group(c.get(2), Delimiter::Bracket).filter(|_| inner).map(tokens)
        })
        .collect()
}

/// The name in `mod name;` at `toks[at]`, behind a visibility.
fn module_file(toks: &[TokenTree], at: usize) -> Option<String> {
    let mut k = at;
    if is_keyword(toks.get(k), "pub") {
        k += 1;
        if group(toks.get(k), Delimiter::Parenthesis).is_some() {
            k += 1;
        }
    }
    (is_keyword(toks.get(k), "mod") && is_punct(toks.get(k + 2), ';'))
        .then(|| toks.get(k + 1).and_then(ident))
        .flatten()
}

struct Scanner<'a> {
    file: &'a Path,
    out: Scan,
}

impl Scanner<'_> {
    fn find(&mut self, line: usize, code: Code, lint: &str, text: String) {
        self.out.findings.push(Finding { file: self.file.to_path_buf(), line, code, lint: lint.to_string(), text });
    }

    /// Walks `ts`. `dir` is where `mod name;` of this level would be, when `ts` is the content
    /// of a file or of a module in it.
    fn walk(&mut self, ts: TokenStream, dir: Option<&Path>) {
        let toks = tokens(ts);
        // `#![cfg(test)]` before the first item of a file or module: all of it is test code.
        // Elsewhere, as in the braces of a macro call, it may belong to one item of many.
        if dir.is_some() && inner_attributes(&toks).iter().any(|a| marks_test(a)) {
            return;
        }
        let mut i = 0;
        // Where the attributes before the token at `i` start, and whether one marks test code.
        let mut attrs: Option<(usize, bool)> = None;
        // One of them if it is `#[path = ..]`: then the file is not where the name says.
        let mut path: Option<Vec<TokenTree>> = None;
        while let Some(t) = toks.get(i) {
            let inner = is_punct(toks.get(i + 1), '!');
            let at = if inner { i + 2 } else { i + 1 };
            let attr = if is_punct(Some(t), '#') { group(toks.get(at), Delimiter::Bracket) } else { None };
            if let Some(a) = attr {
                if !inner {
                    let direct = tokens(a.clone());
                    let test = marks_test(&direct);
                    let (start, before) = attrs.unwrap_or((self.out.findings.len(), false));
                    if is_ident(direct.first(), "path") {
                        path = Some(direct);
                    }
                    attrs = Some((start, before || test));
                }
                self.attribute(a, t.span().start().line);
                i = at + 1;
                continue;
            }
            if let Some((start, true)) = attrs.take() {
                // The other attributes of a test item are test code as well.
                self.out.findings.truncate(start);
                if let (Some(dir), Some(name), None) = (dir, module_file(&toks, i), &path) {
                    self.out.test_modules.push(dir.join(name));
                }
                path = None;
                i = item_end(&toks, i);
                continue;
            }
            if is_keyword(Some(t), "mod") {
                let line = t.span().start().line;
                if let Some(attr) = &path {
                    match self.linked_file(attr, dir).filter(|_| module_file(&toks, i).is_some()) {
                        Some(file) => self.out.linked.push((file, line)),
                        None => self.find(line, Code::Unscanned, "", UNFOLLOWED.into()),
                    }
                } else if let (Some(dir), Some(name)) = (dir, module_file(&toks, i)) {
                    self.out.shipped_modules.push(dir.join(name));
                }
            }
            // `pub` and `pub(crate)` may stand between the attributes and `mod`.
            let after_pub = i.checked_sub(1).is_some_and(|k| is_keyword(toks.get(k), "pub"));
            path = path.filter(|_| {
                is_keyword(Some(t), "pub") || (after_pub && group(Some(t), Delimiter::Parenthesis).is_some())
            });
            self.token(&toks, i, dir);
            i += 1;
        }
    }

    /// The file that `path = ".."` names, for a module at the top of a file. In a module written out
    /// in the file the path would start elsewhere.
    fn linked_file(&self, attr: &[TokenTree], dir: Option<&Path>) -> Option<PathBuf> {
        let text = match attr {
            [_, eq, TokenTree::Literal(l)] if is_punct(Some(eq), '=') => l.to_string(),
            _ => return None,
        };
        let name = text.strip_prefix('"')?.strip_suffix('"')?;
        let plain = !name.contains('\\') && dir == Some(child_dir(self.file).as_path());
        plain.then(|| self.file.parent().unwrap_or(Path::new("")).join(name))
    }

    fn token(&mut self, toks: &[TokenTree], i: usize, dir: Option<&Path>) {
        let Some(t) = toks.get(i) else { return };
        let line = t.span().start().line;
        if let TokenTree::Group(g) = t {
            // `mod name { .. }` looks for its files one directory further down.
            let module = match (i.checked_sub(2).and_then(|k| toks.get(k)), i.checked_sub(1).and_then(|k| toks.get(k)))
            {
                (m, Some(name)) if is_ident(m, "mod") => ident(name),
                _ => None,
            };
            let below = match (dir, module) {
                (Some(dir), Some(name)) => Some(dir.join(name)),
                _ => None,
            };
            self.walk(g.stream(), below.as_deref());
            return;
        }
        let Some(word) = ident(t) else { return };
        let called = is_punct(toks.get(i + 1), '!') && matches!(toks.get(i + 2), Some(TokenTree::Group(_)));
        if called && MACROS.contains(&word.as_str()) {
            let lint = format!("clippy::{word}");
            self.find(line, Code::Denied, &lint, format!("`{word}!` in shipped code"));
        }
        if called && word == "include" {
            self.find(line, Code::Unscanned, "", "`include!`: the scan does not follow it".into());
        }
        if called && word == "global_asm" {
            self.find(line, Code::Denied, "unsafe_code", "`global_asm!` in shipped code".into());
        }
        if is_keyword(Some(t), "unsafe") {
            self.find(line, Code::Denied, "unsafe_code", "`unsafe` in shipped code".into());
        }
        // `use core::panic as boom;`. A bound `use<'a>` is no import.
        if is_keyword(Some(t), "use") && !is_punct(toks.get(i + 1), '<') {
            let mut names = Vec::new();
            let import = toks.iter().skip(i + 1).take_while(|t| !is_punct(Some(t), ';'));
            flatten(import.cloned().collect(), &mut names);
            for pair in names.windows(2) {
                let name = pair.first().and_then(ident).unwrap_or_default();
                if MACROS.contains(&name.as_str()) && is_keyword(pair.get(1), "as") {
                    let lint = format!("clippy::{name}");
                    self.find(line, Code::Denied, &lint, format!("`{name}!` imported under another name"));
                }
            }
        }
        // `m!(allow, clippy::panic)`: an attribute put together by a macro.
        if word == "clippy" && is_punct(toks.get(i + 1), ':') && is_punct(toks.get(i + 2), ':') {
            self.lowered(toks.get(i..=i + 3).unwrap_or_default(), line, "a name outside an attribute");
        }
        // Names that are common words are looked for only next to a level: `m!(allow, warnings)`.
        if called {
            let arguments = group(toks.get(i + 2), Delimiter::Parenthesis).map(tokens).unwrap_or_default();
            if arguments.iter().any(|t| LIFTS.iter().any(|l| is_ident(Some(t), l))) {
                for name in
                    arguments.chunks(1).filter(|t| ["unsafe_code", "warnings"].iter().any(|n| is_ident(t.first(), n)))
                {
                    self.lowered(name, line, "a macro call with a level");
                }
            }
        }
    }

    /// Checks one attribute, `content` being what its brackets hold.
    fn attribute(&mut self, content: TokenStream, line: usize) {
        let direct = tokens(content.clone());
        // Each attribute that a `cfg_attr` adds stands for itself. `cfg_attr(test, ..)` adds it to
        // tests only.
        if is_ident(direct.first(), "cfg_attr") {
            let parts = group(direct.get(1), Delimiter::Parenthesis).map(by_comma).unwrap_or_default();
            if !parts.first().is_some_and(|p| test_only(p)) {
                for part in parts.into_iter().skip(1) {
                    self.attribute(part.into_iter().collect(), line);
                }
            }
            return;
        }
        // `#[unsafe(no_mangle)]` too.
        if let Some(name) =
            direct.first().and_then(ident).filter(|n| n == "unsafe" || UNSAFE_ATTRIBUTES.contains(&n.as_str()))
        {
            self.find(line, Code::Denied, "unsafe_code", format!("the attribute `{name}` in shipped code"));
        }
        let mut all = Vec::new();
        flatten(content, &mut all);
        let level = LIFTS.iter().find(|l| all.iter().any(|t| is_ident(Some(t), l)));
        if let Some(how) = level {
            self.lowered(&all, line, &format!("`{how}`"));
        } else if all.iter().any(|t| is_punct(Some(t), '$')) {
            self.lowered(&all, line, "a macro variable");
        }
    }

    /// The denied lints that `toks` names, lowered by `how`.
    fn lowered(&mut self, toks: &[TokenTree], line: usize, how: &str) {
        for (k, name) in toks.iter().enumerate().filter_map(|(k, t)| Some((k, ident(t)?))) {
            let of_clippy = k >= 3
                && is_punct(toks.get(k - 1), ':')
                && is_punct(toks.get(k - 2), ':')
                && is_ident(toks.get(k - 3), "clippy");
            let full = if of_clippy { format!("clippy::{name}") } else { name };
            for lint in lints_of(&full) {
                let text = if *lint == full {
                    format!("{how} on {lint} in shipped code")
                } else {
                    format!("{how} on {full} in shipped code, which lowers {lint}")
                };
                self.find(line, Code::LocalAllow, lint, text);
            }
        }
    }
}
