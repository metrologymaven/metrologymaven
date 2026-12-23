//! The registered commands that have no handler yet: the `UNWIRED` table of fid-compose, read from
//! the tree that is traced. The manifest lists them like any other command, but calling one fails.

use fid_types::CommandId;
use proc_macro2::{Delimiter, TokenStream, TokenTree};
use std::collections::BTreeSet;
use std::path::Path;

const SOURCE: &str = "crates/fid-compose/src/sources.rs";
const LIMIT: u64 = 1 << 20;

/// The table of the tree at `root`. A tree without a `crates` folder is a specification only
/// (the fixtures) and has no table: `None`. In any other tree a missing or unreadable table is an error,
/// since the trace would otherwise report commands as live that no user can run.
pub(super) fn read(root: &Path) -> Result<Option<BTreeSet<CommandId>>, String> {
    if !root.join("crates").exists() {
        return Ok(None);
    }
    let path = root.join(SOURCE);
    let meta = std::fs::metadata(&path).map_err(|_| format!("TRACE-TREE cannot read {SOURCE}"))?;
    if meta.len() > LIMIT {
        return Err(format!("TRACE-TREE {SOURCE} is too large"));
    }
    let source = std::fs::read_to_string(&path).map_err(|_| format!("TRACE-TREE cannot read {SOURCE}"))?;
    parse(&source).map(Some).ok_or_else(|| format!("TRACE-TREE cannot find the UNWIRED table in {SOURCE}"))
}

/// The first string of every `("name@major", "reason")` row of `const UNWIRED ... = &[...]`.
fn parse(source: &str) -> Option<BTreeSet<CommandId>> {
    let tokens: TokenStream = source.parse().ok()?;
    let mut tokens = tokens.into_iter().skip_while(|t| !matches!(t, TokenTree::Ident(i) if i == "UNWIRED"));
    // The type also holds brackets, so start after the equals sign.
    let table = tokens
        .by_ref()
        .skip_while(|t| !matches!(t, TokenTree::Punct(p) if p.as_char() == '='))
        .take_while(|t| !matches!(t, TokenTree::Punct(p) if p.as_char() == ';'))
        .find_map(|t| match t {
            TokenTree::Group(g) if g.delimiter() == Delimiter::Bracket => Some(g.stream()),
            _ => None,
        })?;
    let mut ids = BTreeSet::new();
    for token in table {
        match token {
            TokenTree::Group(row) if row.delimiter() == Delimiter::Parenthesis => {
                let first = row.stream().into_iter().next()?.to_string();
                let id = first.strip_prefix('"')?.strip_suffix('"')?;
                if !ids.insert(CommandId::parse(id).ok()?) {
                    return None;
                }
            }
            TokenTree::Punct(p) if p.as_char() == ',' => {}
            _ => return None,
        }
    }
    Some(ids)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_read_and_anything_else_is_refused() {
        let ids = |s: &str| parse(s).map(|set| set.iter().map(|id| id.as_str().to_owned()).collect::<Vec<_>>());
        let table = r#"/// UNWIRED [a] = b
            pub const UNWIRED: &[(&str, &str)] = &[("a.run_one@1", "why, (not)"), ("b.run_two@2", "x"),];
            const OTHER: &[&str] = &["c.run_three@1"];"#;
        assert_eq!(ids(table), Some(vec!["a.run_one@1".into(), "b.run_two@2".into()]));
        assert_eq!(ids("const UNWIRED: &[(&str, &str)] = &[];"), Some(Vec::new()));
        for bad in [
            "const OTHER: &[u8] = &[];",
            "const UNWIRED: &[(&str, &str)] = &rows();",
            "const UNWIRED: &[(&str, &str)] = &[ROW];",
            r#"const UNWIRED: &[(&str, &str)] = &[("not an id", "x")];"#,
        ] {
            assert_eq!(ids(bad), None, "{bad}");
        }
    }

    #[test]
    fn this_repository_has_a_table() -> Result<(), String> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert!(read(&root)?.is_some_and(|ids| !ids.is_empty()));
        assert!(read(Path::new(env!("CARGO_MANIFEST_DIR"))).is_ok_and(|ids| ids.is_none()));
        Ok(())
    }
}
