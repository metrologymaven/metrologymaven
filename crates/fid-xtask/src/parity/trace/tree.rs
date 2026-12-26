//! Read the subset of tools/scope.py's Markdown format used for parity.
//! Only read data in the supplied tree, never its implementation of the scope tool.

use super::super::{io::read_limited, Seed};
use super::Budget;
use fid_types::CommandId;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

pub(super) struct Leaf {
    pub id: String,
    pub covers: Vec<String>,
    pub commands: BTreeSet<CommandId>,
    pub criteria: BTreeSet<String>,
}

fn entries(dir: &Path, budget: &mut Budget) -> Result<Vec<PathBuf>, String> {
    let error = |_| format!("TRACE-TREE cannot list {}", dir.display());
    let meta = fs::symlink_metadata(dir).map_err(error)?;
    if !meta.is_dir() {
        return Err(format!("TRACE-TREE expected ordinary directory {}", dir.display()));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(format!("TRACE-TREE linked directory {}", dir.display()));
        }
    }
    let mut paths = Vec::new();
    for item in fs::read_dir(dir).map_err(error)? {
        budget.entries = budget.entries.checked_sub(1).ok_or("TRACE-TREE too many directory entries")?;
        let item = item.map_err(error)?;
        let kind = item.file_type().map_err(error)?;
        if kind.is_symlink() {
            return Err(format!("TRACE-TREE linked entry in {}", dir.display()));
        }
        paths.push(item.path());
    }
    paths.sort();
    Ok(paths)
}

fn markdown(path: &Path, budget: &mut Budget) -> Result<String, String> {
    let bytes = read_limited(path, budget.markdown.min(1024 * 1024))
        .map_err(|e| format!("TRACE-TREE cannot read {}: {e}", path.display()))?;
    budget.markdown -= bytes.len();
    String::from_utf8(bytes).map_err(|_| format!("TRACE-TREE invalid UTF-8 in {}", path.display()))
}

fn area(id: &str) -> Option<&str> {
    let (area, row) = id.rsplit_once('.')?;
    let (group, subject) = area.split_once('.')?;
    let letters = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_uppercase());
    (letters(group) && letters(subject) && (2..=3).contains(&row.len()) && row.bytes().all(|b| b.is_ascii_digit()))
        .then_some(area)
}

pub(super) fn seeds(root: &Path, budget: &mut Budget) -> Result<Vec<Seed>, String> {
    let mut seeds = BTreeMap::new();
    let mut excluded = Vec::new();
    for path in entries(&root.join("seeds"), budget)? {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else { continue };
        if !name.ends_with(".md") || name.eq_ignore_ascii_case("README.md") {
            continue;
        }
        for line in markdown(&path, budget)?.lines() {
            let Some((id, rest)) = line.strip_prefix('|').and_then(|s| s.split_once('|')) else { continue };
            if !rest.contains('|') {
                continue;
            }
            let id = id.trim();
            if name == "out-of-scope.md" {
                let pattern = id.trim_matches('`');
                if pattern.starts_with(|c: char| c.is_ascii_uppercase())
                    && pattern.contains('.')
                    && pattern.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || matches!(b, b'.' | b'*'))
                {
                    excluded.push(item(pattern, budget).map_err(|why| format!("TRACE-TREE {why}"))?);
                }
                continue;
            }
            let Some(area) = area(id) else { continue };
            if seeds.len() >= 50_000
                || id.len() > 512
                || name.len() + "seeds/".len() > 512
                || name.chars().any(char::is_control)
            {
                return Err("TRACE-TREE seed count or field limit exceeded".into());
            }
            let seed = Seed {
                id: id.to_owned(),
                file: format!("seeds/{name}"),
                area: area.to_owned(),
                state: "not-live".into(),
                reason: None,
                leaves: Vec::new(),
                commands: Vec::new(),
            };
            if seeds.insert(id.to_owned(), seed).is_some() {
                return Err(format!("TRACE-TREE duplicate seed {id}"));
            }
        }
    }
    if seeds.is_empty() {
        return Err("TRACE-TREE no seed rows".into());
    }
    for seed in seeds.values_mut() {
        if covered(&excluded, &seed.id, budget)? {
            seed.state = "out-of-scope".into();
        }
    }
    Ok(seeds.into_values().collect())
}

pub(super) fn criterion(ac: &str) -> bool {
    ac.strip_prefix("AC-").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

fn item(s: &str, budget: &mut Budget) -> Result<String, &'static str> {
    budget.items = budget.items.checked_sub(1).ok_or("too many list entries")?;
    if s.len() > 512 {
        return Err("list entry too long");
    }
    Ok(s.to_owned())
}

fn list(value: Option<&&str>, budget: &mut Budget) -> Result<Vec<String>, &'static str> {
    let Some(s) = value else { return Ok(Vec::new()) };
    let body = s.strip_prefix('[').and_then(|s| s.strip_suffix(']')).ok_or("malformed list")?;
    body.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| item(s.trim_matches(['\'', '"']), budget))
        .collect()
}

fn node<'a>(text: &'a str, budget: &mut Budget) -> Result<(&'a str, Option<Leaf>), &'static str> {
    let mut lines = text.lines().map(str::trim);
    if lines.next() != Some("---") {
        return Err("missing frontmatter");
    }
    let mut fields = BTreeMap::new();
    loop {
        let line = lines.next().ok_or("unterminated frontmatter")?;
        if line == "---" {
            break;
        }
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, val) = line.split_once(':').ok_or("invalid frontmatter line")?;
        if fields.insert(key.trim(), val.trim()).is_some() {
            return Err("duplicate frontmatter key");
        }
    }
    let scalar = |k: &str| fields.get(k).map(|s| s.trim_matches(['\'', '"'])).filter(|s| !s.is_empty());
    let id = scalar("id").ok_or("missing node ID")?;
    if id.len() > 256
        || !id.split('.').all(|part| {
            part.starts_with(|c: char| c.is_ascii_uppercase())
                && part.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        })
    {
        return Err("invalid node ID");
    }
    match scalar("status") {
        Some("leaf") => {}
        Some("open" | "split" | "decision" | "frozen") => return Ok((id, None)),
        _ => return Err("bad node status"),
    }
    let covers = list(fields.get("covers"), budget)?;
    if covers.is_empty() {
        return Ok((id, None));
    }
    // Journals can also name events such as device.event. Only command IDs carry a major.
    let commands = list(fields.get("journal"), budget)?
        .iter()
        .filter(|s| s.contains('@'))
        .map(|s| {
            if s.len() > 256 {
                return Err("journal command too long");
            }
            CommandId::parse(s).map_err(|_| "invalid journal command")
        })
        .collect::<Result<_, _>>()?;
    let criteria = lines
        .skip_while(|line| *line != "## Acceptance criteria")
        .skip(1)
        .take_while(|line| !line.starts_with("## "))
        .flat_map(|line| line.split("**AC-").skip(1))
        .filter_map(|suffix| suffix.split_once("**"))
        .map(|(n, _)| format!("AC-{n}"))
        .filter(|ac| criterion(ac))
        .map(|ac| item(&ac, budget))
        .collect::<Result<_, _>>()?;
    Ok((id, Some(Leaf { id: id.to_owned(), covers, commands, criteria })))
}

#[test]
fn journal_events_are_distinct_from_broken_command_references() {
    let source = "---\nid: X\nstatus: leaf\ncovers: [X.A.*]\njournal: [device.event, a.run@1]\n---\n";
    assert!(matches!(node(source, &mut Budget::default()), Ok((_, Some(leaf))) if leaf.commands.len() == 1));
    assert!(node(&source.replace("@1", "@bogus"), &mut Budget::default()).is_err());
}

pub(super) fn leaves(root: &Path, budget: &mut Budget) -> Result<Vec<Leaf>, String> {
    let mut nodes = BTreeSet::new();
    let mut leaves = Vec::new();
    let mut pending = vec![root.join("spec")];
    while let Some(dir) = pending.pop() {
        if dir.components().count() > root.components().count() + 64 {
            return Err("TRACE-TREE excessive directory depth".into());
        }
        for path in entries(&dir, budget)? {
            if path.is_dir() {
                pending.push(path);
            } else if path.file_name().is_some_and(|n| n == "NODE.md") {
                let text = markdown(&path, budget)?;
                let (id, leaf) = node(&text, budget).map_err(|why| format!("TRACE-TREE {}: {why}", path.display()))?;
                if !nodes.insert(id.to_owned()) {
                    return Err(format!("TRACE-TREE duplicate node {id}"));
                }
                if let Some(leaf) = leaf {
                    leaves.push(leaf);
                }
            }
        }
    }
    leaves.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(leaves)
}

pub(super) fn covered(patterns: &[String], id: &str, budget: &mut Budget) -> Result<bool, String> {
    for pattern in patterns {
        if matches(pattern, id, budget)? {
            return Ok(true);
        }
    }
    Ok(false)
}

// Case-sensitive fnmatch over ASCII seed IDs. Only the most recent star can
// require backtracking, so patterns with many stars cannot cause recursive blowup.
pub(super) fn matches(pattern: &str, id: &str, budget: &mut Budget) -> Result<bool, String> {
    // Account for each scan, including retries over a wildcard suffix.
    let mut scan = |len: usize| -> Result<(), String> {
        budget.match_work = budget.match_work.checked_sub(1 + len).ok_or("TRACE-TREE match work limit")?;
        Ok(())
    };
    scan(pattern.len())?;
    if !pattern.contains(['*', '?', '[']) {
        return Ok(pattern == id);
    }
    let (mut p, mut text) = (pattern.as_bytes(), id.as_bytes());
    let mut star = None;
    while let Some((&ch, more)) = text.split_first() {
        let matched = match p {
            [b'*', rest @ ..] => {
                star = Some((rest, more));
                p = rest;
                continue;
            }
            [b'[', rest @ ..] => class(rest, ch),
            [byte, rest @ ..] if *byte == b'?' || *byte == ch => Some(rest),
            _ => None,
        };
        if let Some(rest) = matched {
            p = rest;
            text = more;
        } else if let Some((rest, retry)) = star {
            scan(rest.len())?;
            p = rest;
            text = retry;
            star = retry.get(1..).map(|shorter| (rest, shorter));
        } else {
            return Ok(false);
        }
    }
    Ok(p.iter().all(|&b| b == b'*'))
}

fn class(raw: &[u8], ch: u8) -> Option<&[u8]> {
    let negated = raw.starts_with(b"!");
    let members = &raw[usize::from(negated)..];
    // The first ']' in a class is a literal.
    let end = members.get(1..)?.iter().position(|&b| b == b']')? + 1;
    let mut items = &members[..end];
    let mut found = false;
    while let Some((&first, more)) = items.split_first() {
        if let [b'-', last, rest @ ..] = more {
            found |= (first..=*last).contains(&ch);
            items = rest;
        } else {
            found |= ch == first;
            items = more;
        }
    }
    (found != negated).then_some(&members[end + 1..])
}
