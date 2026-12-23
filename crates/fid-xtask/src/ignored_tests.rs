//! The tests that no ordinary run includes, `#[ignore]`: each of them stands in `ci/ignored-tests.txt`: to run
//! every week (`tools/slow_tests.py`), left out on one system only, or with the reason why it never runs by itself.
//! The gate is `tests/ignored_tests.rs`, so that a new one is not forgotten.
//!
//! The sources are read as tokens, so the form of the attribute, its lines and comments do not matter.

use proc_macro2::{Delimiter, TokenStream, TokenTree};
use std::collections::BTreeSet;

/// Where a test is and what it is called.
pub type Test = (String, String);

/// The names of the functions with `#[ignore]`, also under a condition, in the text of a source file. A name that is
/// there twice comes twice.
pub fn ignored(source: &str) -> Result<Vec<String>, String> {
    proc_macro2::extra::invalidate_current_thread_spans();
    let tokens = source.parse::<TokenStream>().map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    walk(tokens, &mut out);
    Ok(out)
}

fn walk(tokens: TokenStream, out: &mut Vec<String>) {
    let mut found = false;
    let mut tokens = tokens.into_iter().peekable();
    while let Some(token) = tokens.next() {
        match token {
            TokenTree::Punct(p) if p.as_char() == '#' => {
                // `#![...]` belongs to what is around it.
                if let Some(TokenTree::Group(g)) = tokens.next_if(|t| matches!(t, TokenTree::Group(_))) {
                    found |= g.delimiter() == Delimiter::Bracket && is_ignore(g.stream());
                }
            }
            TokenTree::Ident(word) if word == "fn" => {
                let name = tokens.peek().map_or_else(String::new, ToString::to_string);
                if std::mem::take(&mut found) {
                    out.push(name);
                }
            }
            TokenTree::Group(g) => {
                // The end of an item without a function, such as a module, takes its attributes with it.
                if g.delimiter() == Delimiter::Brace && std::mem::take(&mut found) {
                    out.push("(not a function)".into());
                }
                walk(g.stream(), out);
            }
            TokenTree::Punct(p) if p.as_char() == ';' && std::mem::take(&mut found) => {
                out.push("(not a function)".into());
            }
            _ => {}
        }
    }
}

/// `ignore`, or `cfg_attr` with an `ignore` among what it adds.
fn is_ignore(attribute: TokenStream) -> bool {
    let mut tokens = attribute.into_iter();
    match (tokens.next(), tokens.next()) {
        (Some(TokenTree::Ident(name)), _) if name == "ignore" => true,
        (Some(TokenTree::Ident(name)), Some(TokenTree::Group(g))) if name == "cfg_attr" => {
            let mut rest = g.stream().into_iter();
            // Behind the condition, at the start of each attribute.
            while rest.any(|t| matches!(t, TokenTree::Punct(ref p) if p.as_char() == ',')) {
                let added: TokenStream = rest.clone().collect();
                if is_ignore(added) {
                    return true;
                }
            }
            false
        }
        _ => false,
    }
}

/// The lines `<weekly|normal|never> | <file> | <test> | <why>` of the list, or what is wrong with it.
pub fn read_list(text: &str) -> Result<BTreeSet<Test>, String> {
    let mut out = BTreeSet::new();
    for (n, line) in (1..).zip(text.lines()).filter(|(_, l)| !l.is_empty() && !l.starts_with('#')) {
        let parts: Vec<&str> = line.split(" | ").collect();
        let ["weekly" | "normal" | "never", file, test, why] = parts[..] else {
            return Err(format!("line {n}: not `<weekly|normal|never> | <file> | <test> | <why>`"));
        };
        // `tools/slow_tests.py` reads it as it stands.
        if [file, test, why].iter().any(|p| p.is_empty() || p.trim() != *p) {
            return Err(format!("line {n}: a part is empty, or has a blank too many"));
        }
        let key = (file.to_string(), test.to_string());
        if out.last().is_some_and(|last| last >= &key) {
            return Err(format!("line {n}: not sorted by file and test, or twice"));
        }
        out.insert(key);
    }
    Ok(out)
}

/// What the list and the tests do not have in common, for the person who has to put it right.
pub fn differences(list: &BTreeSet<Test>, tests: &[Test]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let new = tests.iter().filter_map(|t| {
        let (file, test) = t;
        if !seen.insert(t) {
            return Some(format!("{file}: two tests with #[ignore] are called {test}: give one another name"));
        }
        (!list.contains(t)).then(|| {
            format!(
                "{file}: {test} has #[ignore], so nobody runs it: add it to ci/ignored-tests.txt, `weekly` if it can"
            )
        })
    });
    let mut wrong: Vec<String> = new.collect();
    wrong.extend(list.iter().filter(|t| !seen.contains(t)).map(|(file, test)| {
        format!("{file}: {test} is in ci/ignored-tests.txt and has no #[ignore] there: take the line out")
    }));
    wrong
}
