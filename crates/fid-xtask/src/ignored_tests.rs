//! The tests that no ordinary run includes, `#[ignore]`: each of them stands in `ci/ignored-tests.txt`: to run
//! every week (`tools/slow_tests.py`), left out on one system only, or with the reason why it never runs by itself. The gate is
//! `tests/ignored_tests.rs`, so that a new one is not forgotten.

use std::collections::BTreeSet;

/// Where a test is and what it is called.
pub type Test = (String, String);

/// The names of the tests with `#[ignore]`, also under a condition, in the text of a source file.
pub fn ignored(source: &str) -> Vec<String> {
    let mut lines = source.lines();
    let mut out = Vec::new();
    while let Some(line) = lines.next() {
        if !is_ignore(line.trim_start()) {
            continue;
        }
        // Other attributes may stand between it and the function.
        let name = lines.by_ref().take(8).find_map(|l| {
            let (_, rest) = l
                .trim_start()
                .split_once("fn ")
                .filter(|(before, _)| before.split_whitespace().all(|w| matches!(w, "pub" | "async" | "pub(crate)")))?;
            Some(rest.split(|c: char| c != '_' && !c.is_alphanumeric()).next()?.to_string())
        });
        out.push(name.unwrap_or_else(|| format!("(no function after `{}`)", line.trim())));
    }
    out
}

fn is_ignore(line: &str) -> bool {
    let word = |rest: &str| rest.strip_prefix("ignore").is_some_and(|r| r.starts_with([']', ')', ',', ' ', '=']));
    let Some(inner) = line.strip_prefix("#[") else { return false };
    word(inner) || (inner.starts_with("cfg_attr(") && inner.split(", ").skip(1).any(word))
}

/// The lines `<weekly|normal|never> | <file> | <test> | <why>` of the list, or what is wrong with it.
pub fn read_list(text: &str) -> Result<BTreeSet<Test>, String> {
    let mut out = BTreeSet::new();
    for (n, line) in (1..).zip(text.lines()).filter(|(_, l)| !l.is_empty() && !l.starts_with('#')) {
        let parts: Vec<&str> = line.split(" | ").map(str::trim).collect();
        let [when @ ("weekly" | "normal" | "never"), file, test, why] = parts[..] else {
            return Err(format!("line {n}: not `<weekly|normal|never> | <file> | <test> | <why>`"));
        };
        if file.is_empty() || test.is_empty() || why.is_empty() {
            return Err(format!("line {n}: something is empty, {when}"));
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
pub fn differences(list: &BTreeSet<Test>, tests: &BTreeSet<Test>) -> Vec<String> {
    let new = tests.difference(list).map(|(file, test)| {
        format!("{file}: {test} has #[ignore], so nobody runs it: add it to ci/ignored-tests.txt, `weekly` if it can")
    });
    let gone = list.difference(tests).map(|(file, test)| {
        format!("{file}: {test} is in ci/ignored-tests.txt and has no #[ignore] there: take the line out")
    });
    new.chain(gone).collect()
}
