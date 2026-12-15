//! Token scan of the lint gate: which denied constructs and which lint attributes the shipped
//! code of one file holds.
//!
//! Files are tokenised with proc-macro2 (the lexer under syn), so comments and string literals
//! are never mistaken for code and an attribute may span any number of lines. The scan does not
//! expand macros and does not know types; `unwrap()` and `expect()` calls are left to clippy.

use super::{lint_of, Code, Finding, DENIED};
use proc_macro2::{Delimiter, TokenStream, TokenTree};
use std::path::{Path, PathBuf};

/// Attributes that lower a lint.
const LIFTS: [&str; 3] = ["allow", "expect", "warn"];
/// Macros that end the program, each denied by the clippy lint of the same name.
const MACROS: [&str; 4] = ["panic", "todo", "unimplemented", "unreachable"];

/// What [`scan`] found in one file.
#[derive(Debug, Default)]
pub struct Scan {
    pub findings: Vec<Finding>,
    /// Where the files of `#[cfg(test)] mod name;` are, without extension: `<dir>/name` stands
    /// for `<dir>/name.rs` and everything in `<dir>/name/`.
    pub test_modules: Vec<PathBuf>,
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
        // `#![cfg(test)]`: all of this level is test code.
        let inner_test = toks.windows(3).any(|w| {
            is_punct(w.first(), '#')
                && is_punct(w.get(1), '!')
                && group(w.get(2), Delimiter::Bracket).is_some_and(|a| marks_test(&tokens(a)))
        });
        if inner_test {
            return;
        }
        let mut i = 0;
        // Where the attributes before the token at `i` start, and whether one marks test code.
        let mut attrs: Option<(usize, bool)> = None;
        // Whether one of them is `#[path = ..]`: then the file is not where the name says.
        let mut path = false;
        while let Some(t) = toks.get(i) {
            let inner = is_punct(toks.get(i + 1), '!');
            let at = if inner { i + 2 } else { i + 1 };
            let attr = if is_punct(Some(t), '#') { group(toks.get(at), Delimiter::Bracket) } else { None };
            if let Some(a) = attr {
                if !inner {
                    let test = marks_test(&tokens(a.clone()));
                    let (start, before) = attrs.unwrap_or((self.out.findings.len(), false));
                    path = (attrs.is_some() && path) || is_ident(a.clone().into_iter().next().as_ref(), "path");
                    attrs = Some((start, before || test));
                }
                self.attribute(a, t.span().start().line);
                i = at + 1;
                continue;
            }
            if let Some((start, true)) = attrs.take() {
                // The other attributes of a test item are test code as well.
                self.out.findings.truncate(start);
                if let (Some(dir), false) = (dir, path) {
                    self.test_module(&toks, i, dir);
                }
                i = item_end(&toks, i);
                continue;
            }
            self.token(&toks, i, dir);
            i += 1;
        }
    }

    /// Notes the files of the module declared by `mod name;` at `toks[at]`, behind a visibility.
    fn test_module(&mut self, toks: &[TokenTree], at: usize, dir: &Path) {
        let mut k = at;
        if is_ident(toks.get(k), "pub") {
            k += 1;
            if group(toks.get(k), Delimiter::Parenthesis).is_some() {
                k += 1;
            }
        }
        if is_ident(toks.get(k), "mod") && is_punct(toks.get(k + 2), ';') {
            if let Some(name) = toks.get(k + 1).and_then(ident) {
                self.out.test_modules.push(dir.join(name));
            }
        }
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
        if word == "unsafe" {
            self.find(line, Code::Denied, "unsafe_code", "`unsafe` in shipped code".into());
        }
        // `m!(allow, clippy::panic)`: an attribute put together by a macro.
        if word == "clippy" && is_punct(toks.get(i + 1), ':') && is_punct(toks.get(i + 2), ':') {
            if let Some(lint) = toks.get(i + 3).and_then(ident).and_then(|l| lint_of(&format!("clippy::{l}"))) {
                self.find(line, Code::LocalAllow, lint, format!("names {lint} outside an attribute"));
            }
        }
    }

    /// Checks one attribute, `content` being what its brackets hold.
    fn attribute(&mut self, content: TokenStream, line: usize) {
        let direct = tokens(content.clone());
        // `cfg_attr(test, ..)` applies to tests only.
        if is_ident(direct.first(), "cfg_attr") {
            if let Some(g) = group(direct.get(1), Delimiter::Parenthesis) {
                if by_comma(g).first().is_some_and(|p| test_only(p)) {
                    return;
                }
            }
        }
        let mut all = Vec::new();
        flatten(content, &mut all);
        let names: Vec<String> = all.iter().filter_map(ident).collect();
        let lifted = LIFTS.iter().find(|l| names.iter().any(|n| n == *l));
        let built = all.iter().any(|t| is_punct(Some(t), '$'));
        if lifted.is_none() && !built {
            return;
        }
        let how = lifted.copied().unwrap_or("a macro variable");
        for (k, name) in all.iter().enumerate().filter_map(|(k, t)| Some((k, ident(t)?))) {
            let of_clippy = k >= 3
                && is_punct(all.get(k - 1), ':')
                && is_punct(all.get(k - 2), ':')
                && is_ident(all.get(k - 3), "clippy");
            if of_clippy && name == "restriction" {
                // The group that holds every denied clippy lint.
                for lint in DENIED.iter().filter(|l| l.starts_with("clippy::")) {
                    self.find(
                        line,
                        Code::LocalAllow,
                        lint,
                        format!("`{how}` on clippy::restriction, which holds {lint}"),
                    );
                }
                continue;
            }
            let full = if of_clippy { format!("clippy::{name}") } else { name };
            if let Some(lint) = lint_of(&full) {
                self.find(line, Code::LocalAllow, lint, format!("`{how}` on {lint} in shipped code"));
            }
        }
    }
}
